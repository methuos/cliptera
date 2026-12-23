//! Looks through the cameras' files: lines them up, hears who speaks when,
//! and sees whose mouth goes with it. Everything runs on this computer.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::models::Files;
use super::tones::RATE;
use super::voices;
use super::watcher::{Picture, Sound, Watcher, RATE_SEEN};
use crate::domain::director::synchronization::{line_up, SURE_ENOUGH};
use crate::domain::director::voices::{turns, Heard, VoiceSpace};
use crate::domain::director::{Camera, Clock, Seen, Synced};
use crate::infrastructure::cutout::{read_whole, start, Running};
use crate::infrastructure::managed_tools::STOPPED;
use crate::infrastructure::process::ProcessSpec;
use crate::services::director::{
    AnalyzeRequest, DirectorReporter, Found, LookRequest, LookedAt, Stage, Tools,
};

/// The longer side of the pictures that are looked at. Larger ones show
/// small faces hardly better and take much longer.
const SIDE: u32 = 1280;
/// Sound is lined up with half of what the voices need.
const SYNC_RATE: usize = RATE / 2;
/// So many cameras are looked through at once.
const AT_ONCE: usize = 2;

/// What a camera's file was when it was looked through, with what sound.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    path: PathBuf,
    size: u64,
    changed: Option<SystemTime>,
    sound: (PathBuf, usize),
    clock: Clock,
}

/// The last analysis, so that changing one thing doesn't repeat the rest.
#[derive(Default)]
pub struct Kept {
    heard: Option<(Key, Arc<Vec<Heard>>)>,
    seen: Vec<(Key, Seen)>,
}

fn key(camera: &Camera, master: &Camera) -> Key {
    let file = std::fs::metadata(&camera.path).ok();
    Key {
        path: camera.path.clone(),
        size: file.as_ref().map_or(0, std::fs::Metadata::len),
        changed: file.and_then(|f| f.modified().ok()),
        sound: (master.path.clone(), master.track),
        clock: camera.clock,
    }
}

/// How much of a stage is done, told once per percent.
struct Progress<'a> {
    report: &'a DirectorReporter,
    stage: Stage,
    all: f64,
    done: AtomicU64,
    told: AtomicUsize,
}

impl<'a> Progress<'a> {
    fn new(report: &'a DirectorReporter, stage: Stage, all: f64) -> Self {
        report.progress(stage, Some(0.0));
        Self {
            report,
            stage,
            all: all.max(1.0),
            done: AtomicU64::new(0),
            told: AtomicUsize::new(0),
        }
    }

    /// So many more are done.
    fn more(&self, count: u64) {
        let done = self.done.fetch_add(count, Ordering::Relaxed) + count;
        let percent = ((done as f64 / self.all).min(1.0) * 100.0) as usize;
        if self.told.fetch_max(percent, Ordering::Relaxed) < percent {
            let share = percent as f32 / 100.0;
            self.report.progress(self.stage, Some(share));
        }
    }

    fn finish(&self) {
        self.report.progress(self.stage, Some(1.0));
    }
}

fn goes_on(stop: &AtomicBool) -> Result<(), String> {
    match stop.load(Ordering::Relaxed) {
        true => Err(STOPPED.into()),
        false => Ok(()),
    }
}

fn ffmpeg(tools: &Tools) -> ProcessSpec {
    ProcessSpec::new(&tools.ffmpeg).args(["-hide_banner", "-nostdin", "-loglevel", "error"])
}

/// One of a file's sound tracks, all of it, from the file's start.
fn sound(
    tools: &Tools,
    camera: &Camera,
    rate: usize,
    stop: &AtomicBool,
    more: &dyn Fn(f64),
) -> Result<Vec<i16>, String> {
    let spec = ffmpeg(tools)
        .arg("-i")
        .arg(&camera.path)
        .args(["-map", &format!("0:a:{}", camera.track), "-vn"])
        .args(["-af", "aresample=async=1:first_pts=0"])
        .args(["-ac", "1", "-ar", &rate.to_string(), "-f", "s16le", "-"]);
    let mut reader = start(&spec, Stdio::null(), Stdio::piped())?;
    let mut from = reader.0.stdout.take().ok_or("FFmpeg has no output")?;
    let mut samples = Vec::with_capacity((camera.duration * rate as f64) as usize + rate);
    let mut part = vec![0u8; rate * 2];
    loop {
        goes_on(stop)?;
        let mut got = 0;
        while got < part.len() {
            match std::io::Read::read(&mut from, &mut part[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let pairs = part[..got].as_chunks::<2>().0.iter();
        samples.extend(pairs.map(|b| i16::from_le_bytes(*b)));
        if got < part.len() {
            break;
        }
        more(samples.len() as f64 / rate as f64);
    }
    let ended = reader.0.wait().map_err(|e| e.to_string())?;
    if samples.is_empty() || !ended.success() {
        return Err(format!("the sound of {} can't be read", name(&camera.path)));
    }
    Ok(samples)
}

fn name(path: &Path) -> String {
    crate::domain::media::file_name_lossy(path)
}

/// Half as many samples.
fn halved(samples: &[i16]) -> Vec<i16> {
    let pairs = samples.as_chunks::<2>().0.iter();
    pairs
        .map(|[a, b]| ((i32::from(*a) + i32::from(*b)) / 2) as i16)
        .collect()
}

/// The size the pictures are looked at in.
fn looked_at((width, height): (u32, u32)) -> (u32, u32) {
    let share = (f64::from(SIDE) / f64::from(width.max(height))).min(1.0);
    let even = |side: u32| (((f64::from(side) * share) / 4.0).round() as u32 * 4).max(64);
    (even(width), even(height))
}

/// Looks through a stretch of a camera's file, or all of it.
#[allow(clippy::too_many_arguments)]
fn look(
    files: &Files,
    tools: &Tools,
    camera: &Camera,
    samples: &[i16],
    span: Option<(f64, f64)>,
    threads: usize,
    progress: &Progress,
    stop: &AtomicBool,
) -> Result<Seen, String> {
    let mut models = files.eyes(threads)?;
    let (width, height) = looked_at(camera.size);
    let mut spec = ffmpeg(tools);
    if let Some((from, to)) = span {
        let (from, length) = (format!("{from:.6}"), format!("{:.6}", to - from));
        spec = spec.args(["-ss", &from, "-t", &length]);
    }
    let spec = spec
        .args(["-threads", &threads.to_string(), "-i"])
        .arg(&camera.path)
        .args(["-map", "0:v:0", "-an", "-sn", "-vf"])
        .arg(format!(
            "fps={RATE_SEEN}:start_time=0,\
             scale={width}:{height}:flags=area:out_range=pc,format=yuv420p"
        ))
        .args(["-f", "rawvideo", "-"]);
    let mut reader = start(&spec, Stdio::null(), Stdio::piped())?;
    let mut pictures = reader.0.stdout.take().ok_or("FFmpeg has no output")?;
    let sound = Sound {
        samples,
        clock: camera.clock,
        first: span.map_or(0.0, |s| s.0),
    };
    let mut watcher = Watcher::new(&mut models, sound);
    let (width, height) = (width as usize, height as usize);
    let failed = |e: ort::Error| format!("the faces in {}: {e}", name(&camera.path));
    let mut count = 0u64;
    loop {
        goes_on(stop)?;
        let mut data = vec![0u8; Picture::bytes(width, height)];
        if !read_whole(&mut pictures, &mut data)? {
            break;
        }
        let picture = Picture {
            width,
            height,
            data,
        };
        watcher.see(picture).map_err(failed)?;
        count += 1;
        progress.more(1);
    }
    let Running(child) = &mut reader;
    let ended = child.wait().map_err(|e| e.to_string())?;
    if count == 0 || !ended.success() {
        return Err(format!(
            "the pictures of {} can't be read",
            name(&camera.path)
        ));
    }
    let mut seen = watcher.finish().map_err(failed)?;
    goes_on(stop)?;
    exact_cuts(tools, camera, &mut seen.cuts, stop);
    Ok(seen)
}

/// The pictures are looked at 25 times a second, whatever the file has. A cut
/// has to be known to the very picture, or one of the old shot is shown with
/// the new one's crop.
fn exact_cuts(tools: &Tools, camera: &Camera, cuts: &mut [f64], stop: &AtomicBool) {
    let next = AtomicUsize::new(0);
    let found: Vec<Mutex<f64>> = cuts.iter().map(|cut| Mutex::new(*cut)).collect();
    std::thread::scope(|scope| {
        for _ in 0..4.min(found.len()) {
            scope.spawn(|| {
                while let Some(cut) = found.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut cut = cut.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(exact) = exact_cut(tools, camera, *cut) {
                        *cut = exact;
                    }
                }
            });
        }
    });
    for (cut, found) in cuts.iter_mut().zip(found) {
        *cut = found.into_inner().unwrap_or_else(|p| p.into_inner());
    }
}

fn exact_cut(tools: &Tools, camera: &Camera, about: f64) -> Option<f64> {
    const AROUND: f64 = 0.16;
    const SIZE: usize = 64 * 36;
    let from = (about - AROUND).max(0.0);
    let spec = ProcessSpec::new(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "info"])
        .args(["-ss", &format!("{from:.6}"), "-i"])
        .arg(&camera.path)
        .args(["-t", &format!("{:.3}", AROUND * 2.0), "-map", "0:v:0"])
        .args(["-vf", "scale=64:36:flags=area,format=gray,showinfo"])
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-"]);
    let out = spec.to_command().output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let times: Vec<f64> = text
        .lines()
        .filter(|line| line.contains("Parsed_showinfo"))
        .filter_map(|line| {
            let time = line.split("pts_time:").nth(1)?;
            time.split_whitespace().next()?.parse().ok()
        })
        .collect();
    let pictures = out.stdout.as_chunks::<SIZE>().0;
    let off = |pair: &[[u8; SIZE]]| -> u64 {
        let both = pair[0].iter().zip(&pair[1]);
        both.map(|(a, b)| u64::from(a.abs_diff(*b))).sum()
    };
    let steps = pictures.windows(2).map(off).enumerate();
    let (before, most) = steps.max_by_key(|(_, off)| *off)?;
    // Something really changed there.
    (most > 6 * SIZE as u64).then_some(())?;
    Some(from + times.get(before + 1)?)
}

fn listen(
    files: &Files,
    samples: &[i16],
    threads: usize,
    progress: &Progress,
    stop: &AtomicBool,
) -> Result<(Vec<Heard>, VoiceSpace), String> {
    let (mut listener, space) = files.ears(threads)?;
    let mut heard = Vec::new();
    for start in voices::starts(samples.len()) {
        goes_on(stop)?;
        let window = listener.listen(samples, start);
        heard.push(window.map_err(|e| format!("the voices: {e}"))?);
        progress.more(1);
    }
    Ok((heard, space))
}

/// How one camera's time goes with the master's.
fn sync(
    tools: &Tools,
    camera: &Camera,
    master: (&Camera, &[i16]),
    stop: &AtomicBool,
) -> Result<(Clock, Synced, f32), String> {
    // What the user said counts.
    if camera.synced == Synced::ByHand {
        return Ok((camera.clock, Synced::ByHand, 1.0));
    }
    let by_time = camera.timecode.zip(master.0.timecode).map(|(own, its)| {
        let apart = own - its;
        // One may have started before midnight.
        const DAY: f64 = 24.0 * 60.0 * 60.0;
        [apart, apart - DAY, apart + DAY]
            .into_iter()
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(apart)
    });
    // Two clocks set to other times say nothing.
    let by_time =
        by_time.filter(|start| *start < master.0.duration - 1.0 && start + camera.duration > 1.0);
    let heard = match camera.sounds.is_empty() {
        true => None,
        // A track that can't be read is as good as none.
        false => match sound(tools, camera, SYNC_RATE, stop, &|_| {}) {
            Ok(own) => line_up(master.1, &own, SYNC_RATE, by_time),
            Err(error) if error == STOPPED => return Err(error),
            Err(error) => {
                tracing::warn!("Speaker View: {error}");
                None
            }
        },
    };
    goes_on(stop)?;
    let plain = |start| Clock { start, pace: 1.0 };
    Ok(match (by_time, heard) {
        (Some(_), Some(heard)) if heard.sure >= SURE_ENOUGH => {
            (heard.clock, Synced::Timecode, heard.sure.max(0.9))
        }
        // To the picture, if the cameras' clocks were set alike.
        (Some(start), _) => (plain(start), Synced::Timecode, 0.7),
        (None, Some(heard)) if heard.sure >= SURE_ENOUGH => {
            (heard.clock, Synced::Sound, heard.sure)
        }
        (None, Some(heard)) => (heard.clock, Synced::Unsure, heard.sure),
        (None, None) if camera.sounds.is_empty() => (Clock::default(), Synced::NoSound, 0.0),
        (None, None) => (Clock::default(), Synced::Unsure, 0.0),
    })
}

/// How many threads a model may use while two kinds of them run at once. All
/// together keep well below what the processor has: more of them only made it
/// hot, then slow, and took longer.
fn threads() -> usize {
    let all = std::thread::available_parallelism().map_or(4, usize::from);
    (all / 4).clamp(1, 4)
}

/// Blocking.
pub fn analyze(
    files: &Files,
    request: &AnalyzeRequest,
    kept: &Mutex<Kept>,
    report: &DirectorReporter,
    stop: &AtomicBool,
) -> Result<Found, String> {
    let AnalyzeRequest {
        tools,
        master,
        people,
        ..
    } = request;
    let mut cameras = request.cameras.clone();
    let main = cameras.get(*master).ok_or("There is no video")?.clone();
    if main.sounds.is_empty() {
        return Err(
            "The video with the sound has none. Choose another one as the master sound.".into(),
        );
    }
    report.progress(Stage::Sound, Some(0.0));
    let percent = AtomicUsize::new(0);
    let samples = sound(tools, &main, RATE, stop, &|seconds| {
        let now = (seconds / main.duration * 100.0).min(100.0) as usize;
        if percent.swap(now, Ordering::Relaxed) != now {
            report.progress(Stage::Sound, Some(now as f32 / 100.0));
        }
    })?;
    report.progress(Stage::Sound, Some(1.0));

    let mut synced = vec![(Clock::default(), Synced::Master, 1.0); cameras.len()];
    if cameras.len() > 1 {
        let progress = Progress::new(report, Stage::Syncing, (cameras.len() - 1) as f64);
        let half = halved(&samples);
        for (number, camera) in cameras.iter_mut().enumerate() {
            if number == *master {
                camera.clock = Clock::default();
                continue;
            }
            synced[number] = sync(tools, camera, (&main, &half), stop)?;
            (camera.clock, camera.synced, camera.sync_sure) = synced[number];
            progress.more(1);
        }
        progress.finish();
    }
    cameras[*master].synced = Synced::Master;

    let keys: Vec<Key> = cameras.iter().map(|camera| key(camera, &main)).collect();
    let lock = || kept.lock().unwrap_or_else(|p| p.into_inner());
    let known_voices = lock()
        .heard
        .as_ref()
        .filter(|(known, _)| *known == keys[*master])
        .map(|(_, heard)| heard.clone());
    let known = |key: &Key| {
        let kept = lock();
        let found = kept.seen.iter().find(|(known, _)| known == key);
        found.map(|(_, seen)| seen.clone())
    };
    // A camera that isn't in time can't be judged by its sound; it waits.
    let wanted: Vec<usize> = (0..cameras.len())
        .filter(|n| cameras[*n].synced.usable())
        .collect();
    let already: Vec<Option<Seen>> = keys.iter().map(known).collect();
    let length = |n: &usize| cameras[*n].duration * RATE_SEEN as f64;
    let all: f64 = wanted
        .iter()
        .filter(|n| already[**n].is_none())
        .map(length)
        .sum();
    let windows = voices::starts(samples.len()).len();
    let voices_progress = Progress::new(report, Stage::Voices, windows as f64);
    let faces_progress = Progress::new(report, Stage::Faces, all);
    let seen: Vec<Mutex<Option<Seen>>> = already.into_iter().map(Mutex::new).collect();
    let threads = threads();
    // One that fails stops the others.
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let fail = |error: String| {
        let mut failed = failed.lock().unwrap_or_else(|p| p.into_inner());
        if failed.is_none() {
            *failed = Some(error);
        }
        stop.store(true, Ordering::Relaxed);
    };
    let next = AtomicUsize::new(0);
    let (heard, space) = std::thread::scope(|scope| {
        let ears = scope.spawn(|| match known_voices {
            Some(heard) => files.ears(1).map(|(_, space)| (heard, space)),
            None => listen(files, &samples, threads, &voices_progress, stop)
                .map(|(heard, space)| (Arc::new(heard), space)),
        });
        for _ in 0..AT_ONCE.min(wanted.len()) {
            scope.spawn(|| {
                while let Some(number) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let place = &seen[*number];
                    let there = place.lock().is_ok_and(|seen| seen.is_some());
                    if there {
                        continue;
                    }
                    let camera = &cameras[*number];
                    let found = look(
                        files,
                        tools,
                        camera,
                        &samples,
                        None,
                        threads,
                        &faces_progress,
                        stop,
                    );
                    match found {
                        Ok(found) => *place.lock().unwrap_or_else(|p| p.into_inner()) = Some(found),
                        Err(error) => return fail(error),
                    }
                }
                faces_progress.finish();
            });
        }
        let heard = ears
            .join()
            .unwrap_or_else(|_| Err("hearing the voices stopped unexpectedly".into()));
        heard.map_or_else(
            |error| {
                fail(error);
                (Arc::default(), None)
            },
            |(heard, space)| (heard, Some(space)),
        )
    });
    if let Some(error) = failed.into_inner().unwrap_or_else(|p| p.into_inner()) {
        return Err(error);
    }
    goes_on(stop)?;
    let space = space.ok_or("the model of voices is missing")?;
    voices_progress.finish();
    report.progress(Stage::Deciding, None);
    let wanted_people = (*people > 0).then_some(usize::from(*people));
    let turns = turns(&heard, &space, wanted_people);
    let seen: Vec<Seen> = seen
        .into_iter()
        .map(|seen| seen.into_inner().ok().flatten().unwrap_or_default())
        .collect();
    let mut kept = lock();
    kept.heard = Some((keys[*master].clone(), heard));
    kept.seen = wanted
        .iter()
        .map(|n| (keys[*n].clone(), seen[*n].clone()))
        .collect();
    Ok(Found {
        synced,
        turns,
        seen,
    })
}

/// Blocking. Looks at a stretch of some cameras again.
pub fn look_again(
    files: &Files,
    request: &LookRequest,
    report: &DirectorReporter,
    stop: &AtomicBool,
) -> Result<Vec<LookedAt>, String> {
    let main = request
        .cameras
        .get(request.master)
        .ok_or("There is no video")?;
    report.progress(Stage::Sound, Some(0.0));
    let samples = sound(&request.tools, main, RATE, stop, &|_| {})?;
    report.progress(Stage::Sound, Some(1.0));
    let all = request.spans.iter().map(|(_, (from, to))| to - from);
    let progress = Progress::new(report, Stage::Faces, all.sum::<f64>() * RATE_SEEN as f64);
    let mut looked = Vec::new();
    for (number, span) in &request.spans {
        let camera = request
            .cameras
            .get(*number)
            .ok_or("There is no such video")?;
        // Alone, it may use more of the processor.
        let threads = threads() * 2;
        looked.push(LookedAt {
            camera: *number,
            span: *span,
            seen: look(
                files,
                &request.tools,
                camera,
                &samples,
                Some(*span),
                threads,
                &progress,
                stop,
            )?,
        });
    }
    progress.finish();
    Ok(looked)
}
