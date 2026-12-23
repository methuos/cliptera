//! Webcams without their background, with the real model on a real clip.
//!
//! `CLIPTERA_TOOLS_DIR`: a folder with `cutout` set up in it, or where it can
//! be set up. `CLIPTERA_CUTOUT_SAMPLE`: a video of a stream with a person's
//! webcam. `CLIPTERA_CUTOUT_CROP`: where that is, as fractions of the
//! picture: left, top, width, height; `CLIPTERA_CUTOUT_CHARACTER`: the same of a
//! character drawn over the gameplay, if there is one. `CLIPTERA_CUTOUT_SAVE`: keeps the clip.
//! `CLIPTERA_CUTOUT_SECONDS`: how long that is, 3 if unset.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use cliptera::domain::{
    CamCorners, StudioComposition, StudioCrop, StudioLayout, TimeRange, Timecode,
};
use cliptera::infrastructure::cutout::Cutout;
use cliptera::infrastructure::ytdlp::{export_cached, Shape};
use cliptera::services::background::{Background, ServiceEvent};
use cliptera::services::cutout::{CutoutBackend, Picture};
use cliptera::services::operation::{CachedCut, Operation, OperationControl};
use cliptera::services::source::SourceEvent;

fn sample() -> (PathBuf, StudioCrop) {
    let path = std::env::var_os("CLIPTERA_CUTOUT_SAMPLE").expect("CLIPTERA_CUTOUT_SAMPLE");
    let crop = std::env::var("CLIPTERA_CUTOUT_CROP").expect("CLIPTERA_CUTOUT_CROP");
    (path.into(), parse(&crop))
}

fn parse(crop: &str) -> StudioCrop {
    let crop: Vec<f32> = crop.split(',').map(|n| n.trim().parse().unwrap()).collect();
    StudioCrop::new(crop[0], crop[1], crop[2], crop[3])
}

/// How long Cliptera itself has used a core, in seconds.
fn worked() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: filled by the call.
        let mut used: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut used) };
        let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        seconds(used.ru_utime) + seconds(used.ru_stime)
    }
    #[cfg(not(unix))]
    0.0
}

/// The frame at `at` seconds, in RGBA.
fn frame(path: &Path, at: &str, size: &str) -> Vec<u8> {
    let shot = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", at, "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-s", size, "-pix_fmt", "rgba"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(!shot.stdout.is_empty());
    shot.stdout
}

fn frames(path: &Path) -> u32 {
    let counted = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-count_packets"])
        .args(["-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&counted.stdout).into_owned();
    text.trim().trim_matches(',').parse().unwrap()
}

#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn a_person_is_cut_out_of_a_real_clip() {
    let (input, crop) = sample();
    is_cut_out(
        input,
        crop,
        &[
            ("the room's left", (0.0, 0.0), (0.25, 0.5), "gameplay"),
            ("the room's right", (0.88, 0.0), (1.0, 0.6), "gameplay"),
            ("the face", (0.58, 0.5), (0.68, 0.7), "webcam"),
            ("the shirt", (0.5, 0.9), (0.8, 1.0), "webcam"),
        ],
    );
}

/// A peanut with a hat, in a box far wider than it. Where its parts are is
/// only so in one clip.
#[test]
#[ignore = "needs a clip of a stream with a character"]
fn a_character_is_cut_out_whole() {
    let (input, _) = sample();
    let crop = std::env::var("CLIPTERA_CUTOUT_CHARACTER").expect("CLIPTERA_CUTOUT_CHARACTER");
    is_cut_out(
        input,
        parse(&crop),
        &[
            ("the game on the right", (0.7, 0.0), (1.0, 1.0), "gameplay"),
            ("and on the left", (0.0, 0.0), (0.15, 0.5), "gameplay"),
            ("the hat", (0.3, 0.13), (0.42, 0.2), "webcam"),
            ("the face", (0.35, 0.3), (0.5, 0.4), "webcam"),
            ("the body", (0.2, 0.7), (0.4, 0.95), "webcam"),
        ],
    );
}

type Part = (&'static str, (f32, f32), (f32, f32), &'static str);

/// Saves a part of the clip, and looks at what `parts` of the webcam show.
fn is_cut_out(input: PathBuf, crop: StudioCrop, parts: &[Part]) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let dir = tempfile::tempdir().unwrap();
    let mut layout = StudioLayout::default();
    layout.set_crop(0, crop);
    layout.set_cut_out(0, true);
    let seconds = std::env::var("CLIPTERA_CUTOUT_SECONDS").map_or(3, |n| n.parse().unwrap());
    let end = Timecode::from_millis(2_000 + seconds * 1_000);
    let range = TimeRange::new(Timecode::from_millis(2_000), end).unwrap();
    let whole = Timecode::from_millis(3_000 + seconds * 1_000);
    let save = |layout: &StudioLayout, name: &str| {
        let (_stop, mut control) = OperationControl::new(Operation::Live(1), background.sink());
        control.expected_duration = Some(range.duration());
        control.cut = Some(CachedCut::of_file(whole, range));
        let (started, before) = (std::time::Instant::now(), worked());
        let saved = runtime
            .block_on(export_cached(
                Path::new("ffmpeg"),
                Path::new("ffprobe"),
                input.clone(),
                dir.path().join(name),
                Shape::Studio(StudioComposition {
                    layout: layout.clone(),
                    corners: CamCorners::Rounded,
                }),
                &control,
            ))
            .unwrap();
        println!(
            "{name}: {:.1} s, {:.1} s of one core",
            started.elapsed().as_secs_f32(),
            worked() - before
        );
        saved
    };
    let cut = save(&layout, "cut.mp4");
    let mut boxed = layout.clone();
    boxed.cams[0].cut_out = false;
    let boxed = save(&boxed, "boxed.mp4");
    let mut bare = layout.clone();
    bare.cams[0].cut_out = false;
    // Out of sight, as good as it gets.
    bare.cams[0].place = cliptera::domain::Place::new(0.0, 0.0, 0.06, 0.02);
    let bare = save(&bare, "bare.mp4");
    if let Some(keep) = std::env::var_os("CLIPTERA_CUTOUT_SAVE") {
        std::fs::copy(&cut, keep).unwrap();
    }

    assert_eq!(frames(&cut), frames(&boxed));
    let shots = [&cut, &boxed, &bare].map(|clip| frame(clip, "1.5", "1080x1920"));
    let (x, y, w, h) = layout.cams[0].place.pixels();
    // Which of the two the cut-out looks like in a part of the webcam's box.
    let like = |from: (f32, f32), to: (f32, f32)| {
        let mut far = [0u64; 2];
        for py in (from.1 * h as f32) as u32..(to.1 * h as f32) as u32 {
            for px in (from.0 * w as f32) as u32..(to.0 * w as f32) as u32 {
                let i = ((y + py) * 1080 + x + px) as usize * 4;
                for c in 0..3 {
                    far[0] += u64::from(shots[0][i + c].abs_diff(shots[1][i + c]));
                    far[1] += u64::from(shots[0][i + c].abs_diff(shots[2][i + c]));
                }
            }
        }
        if far[0] < far[1] {
            "webcam"
        } else {
            "gameplay"
        }
    };
    for (name, from, to, what) in parts {
        assert_eq!(like(*from, *to), *what, "{name}");
    }

    let told: Vec<String> = events
        .drain()
        .into_iter()
        .filter_map(|event| match event {
            ServiceEvent::Source(SourceEvent::Progress {
                phase, fraction, ..
            }) if fraction.is_some() => Some(phase),
            ServiceEvent::Source(SourceEvent::Note { text, .. }) => panic!("{text}"),
            _ => None,
        })
        .collect();
    let removing = told.iter().filter(|p| *p == "Removing the background");
    assert!(removing.count() > 20, "{told:?}");
}

#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn a_still_shows_the_person() {
    let (input, crop) = sample();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let picture = Picture {
        width: 1920,
        height: 1080,
        rgba: Arc::new(frame(&input, "3", "1920x1080")),
    };
    let cutout = Cutout::default();
    for _ in 0..6 {
        let (started, before) = (std::time::Instant::now(), worked());
        let stills = runtime
            .block_on(cutout.stills(picture.clone(), vec![crop]))
            .unwrap();
        println!(
            "stills: {:?}, {:.2} s of one core",
            started.elapsed(),
            worked() - before
        );
        let person = stills[0].person.as_ref().expect("the person");
        let alpha = |x: f32, y: f32| {
            let (x, y) = (x * person.width as f32, y * person.height as f32);
            person.rgba[(y as usize * person.width as usize + x as usize) * 4 + 3]
        };
        assert!(alpha(0.1, 0.2) < 8);
        assert!(alpha(0.6, 0.95) > 247);
    }
}

/// Downloads about 100 MB into `CLIPTERA_TOOLS_DIR`.
#[test]
#[ignore = "downloads the model and what runs it"]
fn it_sets_itself_up() {
    use cliptera::services::cutout::{CutoutEvent, CutoutService};
    assert!(std::env::var_os("CLIPTERA_TOOLS_DIR").is_some());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let mut service = CutoutService::new(Arc::new(Cutout::default()), background);
    let started = std::time::Instant::now();
    service.set_up();
    let mut last = None;
    loop {
        match events.recv_timeout(std::time::Duration::from_secs(90)) {
            Some(ServiceEvent::Cutout(CutoutEvent::Progress { text, fraction })) => {
                last = Some((text, fraction));
            }
            Some(ServiceEvent::Cutout(CutoutEvent::SetUp(result))) => {
                result.unwrap();
                break;
            }
            other => panic!("{other:?} after {last:?}"),
        }
    }
    println!("set up in {:?}, last {last:?}", started.elapsed());
    assert!(service.ready());
}

#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn cancelling_leaves_nothing_behind() {
    let (input, crop) = sample();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Live(1), background.sink());
    let dir = tempfile::tempdir().unwrap();
    let mut layout = StudioLayout::default();
    layout.set_crop(0, crop);
    layout.set_cut_out(0, true);
    let output = dir.path().join("cancelled.mp4");
    let task = runtime.spawn(async move {
        export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input,
            output,
            Shape::Studio(StudioComposition {
                layout,
                corners: CamCorners::Sharp,
            }),
            &control,
        )
        .await
    });
    let told = |wanted: &dyn Fn(Option<f32>) -> bool| loop {
        match events.recv_timeout(std::time::Duration::from_secs(30)) {
            Some(ServiceEvent::Source(SourceEvent::Progress {
                phase, fraction, ..
            })) if phase == "Removing the background" && wanted(fraction) => break,
            Some(_) => {}
            None => panic!("it did not start"),
        }
    };
    told(&|done| done.is_some_and(|done| done > 0.01));
    task.abort();
    assert!(runtime.block_on(task).unwrap_err().is_cancelled());
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // What was told before it stopped, and then nothing more.
    events.drain();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(events.drain().is_empty(), "it goes on");
}

#[test]
#[ignore = "needs the models"]
fn a_webcam_with_nobody_in_it_keeps_its_background() {
    let made = tempfile::tempdir().unwrap();
    let input = made.path().join("empty.mkv");
    let empty = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("gradients=s=1280x720:r=30:d=9:c0=0x203040:c1=0x506070:n=2:speed=0.001")
        .args(["-f", "lavfi", "-i", "anullsrc=d=9", "-c:v", "ffv1"])
        .arg(&input)
        .status()
        .unwrap();
    assert!(empty.success());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let (_stop, mut control) = OperationControl::new(Operation::Live(1), background.sink());
    let range = TimeRange::new(Timecode::from_millis(2_000), Timecode::from_millis(3_000));
    control.cut = Some(CachedCut::of_file(
        Timecode::from_millis(9_000),
        range.unwrap(),
    ));
    let dir = tempfile::tempdir().unwrap();
    let mut layout = StudioLayout::default();
    layout.set_crop(0, StudioCrop::new(0.3, 0.02, 0.15, 0.15));
    layout.set_cut_out(0, true);
    let saved = runtime
        .block_on(export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input,
            dir.path().join("nobody.mp4"),
            Shape::Studio(StudioComposition {
                layout,
                corners: CamCorners::Sharp,
            }),
            &control,
        ))
        .unwrap();
    assert!(frames(&saved) > 20);
    let notes: Vec<String> = events
        .drain()
        .into_iter()
        .filter_map(|event| match event {
            ServiceEvent::Source(SourceEvent::Note { text, .. }) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        notes,
        ["Nobody was found in webcam 1, so its background stays"]
    );
}

/// Edit: a part of the video without its background, by itself and on top of
/// the video it is from. `CLIPTERA_CUTOUT_SAVE`: a folder that keeps them.
#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn a_part_in_edit_is_saved_without_its_background() {
    use cliptera::domain::editor::EditProject;
    use cliptera::infrastructure::editor::{export, import};
    use cliptera::services::editor::{EditorEvent, ExportReporter, ExportRequest, ImportRequest};

    let (input, crop) = sample();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let asset = runtime
        .block_on(import(&ImportRequest {
            id: 1,
            path: input.clone(),
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        }))
        .unwrap();
    let mut project = EditProject {
        assets: vec![asset],
        next_id: 1,
        ..Default::default()
    };
    // Two pieces, the second one faster.
    let clip = project.append(1).unwrap();
    project.trim(clip, 0.21, 0.0);
    let total = project.timeline.length();
    project.split(total / 2.0).unwrap();
    project.timeline.clips[1].speed = 1.25;
    let id = project.cut_part(crop, 0.1).unwrap();
    project.timeline.layers[0].part.as_mut().unwrap().cut_out = true;
    (project.timeline.layers[0].x, project.timeline.layers[0].y) = (0.3, 0.6);

    let dir = tempfile::tempdir().unwrap();
    let save = |project: &EditProject, part: Option<u32>, name: &str| {
        let (background, events) = Background::new(runtime.handle().clone());
        let started = std::time::Instant::now();
        let made = runtime.block_on(export(
            &ExportRequest {
                ffmpeg: "ffmpeg".into(),
                ffprobe: "ffprobe".into(),
                project: project.clone(),
                fonts: Default::default(),
                part,
                output: dir.path().join(name),
            },
            &ExportReporter::new(1, background.sink()),
        ));
        println!("{name}: {:.1} s", started.elapsed().as_secs_f32());
        for event in events.drain() {
            if let ServiceEvent::Editor(EditorEvent::Note { text, .. }) = event {
                panic!("{text}");
            }
        }
        let made = made.unwrap();
        if let Some(keep) = std::env::var_os("CLIPTERA_CUTOUT_SAVE") {
            std::fs::copy(&made, Path::new(&keep).join(name)).unwrap();
        }
        made
    };
    let clear = save(&project, Some(id), "clear.mov");
    let whole = save(&project, None, "whole.mp4");
    project.timeline.layers[0]
        .part
        .as_mut()
        .unwrap()
        .see_through = false;
    let green = save(&project, Some(id), "green.mp4");
    project.timeline.layers[0].part.as_mut().unwrap().cut_out = false;
    let boxed = save(&project, Some(id), "boxed.mp4");
    let counts = [&clear, &whole, &green, &boxed].map(|path| frames(path));
    assert_eq!(counts, [counts[0]; 4]);

    const SIDE: usize = 200;
    for at in ["0.2", "0.8", "1.1"] {
        let [clear, green, boxed] = [&clear, &green, &boxed].map(|path| frame(path, at, "200x200"));
        let alpha: Vec<u8> = clear.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        let shown = alpha.iter().filter(|a| **a > 127).count() * 100 / alpha.len();
        assert!((15..85).contains(&shown), "{at}: {shown} %");
        // Inside the person the picture is as it was; elsewhere there is
        // nothing, or green.
        let (mut kept, mut taken) = ((0, 0u64), (0, 0));
        for i in 0..SIDE * SIDE {
            let p = |shot: &[u8], c: usize| shot[i * 4 + c];
            if alpha[i] > 250 {
                let far = |shot: &[u8]| {
                    let off = |c| u64::from(p(shot, c).abs_diff(p(&boxed, c)));
                    off(0) + off(1) + off(2)
                };
                kept = (kept.0 + 2, kept.1 + far(&clear) + far(&green));
            } else if alpha[i] < 5 {
                taken.0 += 1;
                taken.1 += usize::from(p(&green, 1) > 150 && p(&green, 0) < 90);
            }
        }
        assert!(kept.1 / kept.0 < 24, "{at}: {kept:?}");
        assert!(taken.1 * 100 > taken.0 * 97, "{at}: {taken:?}");
    }
}
