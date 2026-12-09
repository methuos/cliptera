//! Convey on real tools: FFmpeg measures the audio and renders the edited
//! video, whisper.cpp transcribes it locally.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use super::encoder::{Tries, VideoEncoder};
use super::output::{self, OutputWorkspace};
use super::process::{ProcessGroup, ProcessSpec};
use super::session;
use super::speech;
use crate::domain::auto_edit::{
    in_order, join, length, passages, pieces, place, snap, split, words_within, Span, PIECE,
};
use crate::domain::captions::ass;
use crate::domain::correction;
use crate::domain::transcript::{languages, said, Detected};
use crate::domain::{CutMode, Heard, Loudness, SubtitleLanguage, Word};
use crate::services::auto_edit::{
    part_name, AutoEditBackend, AutoEditReporter, AutoEditUpdate, EditRequest, EditSummary,
    PreciseTools, SpeechSetup, SpeechTools, Subtitles, Transcript,
};
use crate::services::background::BoxFuture;

const RATE: usize = 8_000;
const STEP: f64 = 0.05;
const LISTENING: &str = "Listening to the audio";
/// Pieces of speech recognised by one process.
const PIECES_AT_ONCE: usize = 24;
/// A part of a word is noticed in the middle of its sound. Measured against
/// the pauses between words, in seconds.
const NOTICED_AFTER: f64 = 0.1;
const OVER_AFTER: f64 = 0.22;
/// Keeps audio on the video's clock when it starts late or has gaps.
const ALIGN: &str = "aresample=async=1:first_pts=0";
/// Filter graphs get slow with many cuts, so the video is rendered in parts.
const CUTS_PER_PART: usize = 16;
const ANALYZE_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const RENDER_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, Default)]
pub struct AutoEdit;

impl AutoEditBackend for AutoEdit {
    fn speech(&self) -> Option<SpeechTools> {
        speech::locate()
    }

    fn speech_setup(&self) -> SpeechSetup {
        SpeechSetup {
            size: speech::setup_size().to_owned(),
            better: speech::replaces_simpler(),
        }
    }

    fn edit(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()> {
        Box::pin(async move {
            let result = edit(request, &report).await;
            report.send(AutoEditUpdate::Finished(result));
        })
    }

    fn transcribe(&self, request: EditRequest, report: AutoEditReporter) -> BoxFuture<()> {
        Box::pin(async move {
            let result = write_subtitles(request, &report).await;
            report.send(AutoEditUpdate::Written(result));
        })
    }

    fn install_speech(&self, report: AutoEditReporter) -> BoxFuture<()> {
        Box::pin(async move {
            let progress = report.clone();
            let stop = StopWhenDropped::default();
            let stopped = stop.0.clone();
            let result = tokio::task::spawn_blocking(move || {
                speech::install(&speech::Setup {
                    progress: &|text, share| progress.progress(text, share),
                    stop: &stopped,
                })
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            report.send(AutoEditUpdate::SpeechInstalled(result));
        })
    }
}

/// Work on another thread doesn't end when nobody waits for it any more.
#[derive(Default)]
struct StopWhenDropped(Arc<AtomicBool>);

impl Drop for StopWhenDropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Only the subtitles, to be checked before the video is cut: how many words
/// were heard.
pub async fn write_subtitles(
    request: EditRequest,
    report: &AutoEditReporter,
) -> Result<usize, String> {
    let (Subtitles::Transcribe(tools) | Subtitles::Fit { tools, .. }) = &request.subtitles else {
        return Err("Set up subtitles first".into());
    };
    report.progress(LISTENING, Some(0.0));
    let loudness = tokio::time::timeout(ANALYZE_TIMEOUT, measure(&request, report))
        .await
        .map_err(|_| "Audio analysis timed out".to_owned())??;
    let transcript = transcribe_all(&request, tools, &loudness, report).await?;
    let words = transcript.words.len();
    report.send(AutoEditUpdate::Transcribed(transcript));
    Ok(words)
}

pub async fn edit(
    mut request: EditRequest,
    report: &AutoEditReporter,
) -> Result<EditSummary, String> {
    let by_time = request.settings.cut == CutMode::ByTime;
    let whole = request.settings.cut == CutMode::Whole;
    let subtitles = std::mem::replace(&mut request.subtitles, Subtitles::Off);
    // Only cutting out pauses needs the sound, apart from finding speech.
    let listens = matches!(subtitles, Subtitles::Transcribe(_) | Subtitles::Fit { .. });
    let loudness = if !(by_time || whole) || listens {
        report.progress(LISTENING, Some(0.0));
        tokio::time::timeout(ANALYZE_TIMEOUT, measure(&request, report))
            .await
            .map_err(|_| "Audio analysis timed out".to_owned())??
    } else {
        Loudness::default()
    };
    let words = match subtitles {
        Subtitles::Off => None,
        Subtitles::Ready(words) => Some(words),
        Subtitles::Transcribe(tools) => {
            let transcript = transcribe_all(&request, &tools, &loudness, report).await?;
            report.send(AutoEditUpdate::Transcribed(transcript.clone()));
            Some(transcript.words)
        }
        // The words really said, every one, timed by the voice.
        Subtitles::Fit { tools, text } => {
            let transcript = transcribe_all(&request, &tools, &loudness, report).await?;
            report.send(AutoEditUpdate::Transcribed(transcript.clone()));
            let span = (0.0, request.duration);
            Some(correction::timed(&transcript.words, &text, span).words)
        }
    };
    if by_time {
        return cut_by_time(&request, words, report).await;
    }
    let kept = match whole {
        true => vec![(0.0, request.duration)],
        false => loudness.keep(request.duration),
    };
    let placed = words.as_deref().map(|words| place(words, &kept));
    let total = length(&kept).max(0.1);
    let show = |seconds: f64| {
        let fraction = (seconds / total).clamp(0.0, 1.0);
        report.progress(
            format!("Rendering {:.0}%", fraction * 100.0),
            Some(fraction as f32),
        );
    };
    let words = placed.as_deref().unwrap_or(&[]);
    let mut tries = Tries::start(&request.ffmpeg).await;
    let output = loop {
        let made = render(
            &request,
            &kept,
            words,
            &request.output,
            &show,
            tries.encoder(),
        )
        .await;
        if !tries.again(&made) {
            break made;
        }
    }?;
    let outer = usize::from(kept.first().is_some_and(|s| s.0 > 0.0))
        + usize::from(kept.last().is_some_and(|s| s.1 < request.duration));
    Ok(EditSummary {
        files: vec![output.clone()],
        output,
        cuts: kept.len() - 1 + outer,
        before: request.duration,
        after: length(&kept),
        words: placed.map(|w| w.len()),
    })
}

/// Splits the whole video into parts in a new folder; nothing is removed.
async fn cut_by_time(
    request: &EditRequest,
    words: Option<Vec<Word>>,
    report: &AutoEditReporter,
) -> Result<EditSummary, String> {
    let every = f64::from(request.settings.part_seconds);
    let parts = split(
        request.duration,
        every,
        request.frame_rate.map(|r| r.as_f64()),
    );
    let total = parts.len();
    let folder = new_folder(&request.output)?;
    let mut files = Vec::with_capacity(total);
    for (n, part) in parts.iter().enumerate() {
        let show = |seconds: f64| {
            report.progress(
                format!("Cutting part {} of {total}", n + 1),
                Some(((part.0 + seconds) / request.duration).clamp(0.0, 1.0) as f32),
            );
        };
        show(0.0);
        let span = [*part];
        let mine = place(&words_within(words.as_deref().unwrap_or(&[]), *part), &span);
        let target = folder.join(part_name(&request.source, n + 1, total));
        let mut tries = Tries::start(&request.ffmpeg).await;
        let made = loop {
            let made = render(request, &span, &mine, &target, &show, tries.encoder()).await;
            if !tries.again(&made) {
                break made;
            }
        };
        match made {
            Ok(file) => files.push(file),
            Err(error) => {
                // Finished parts stay; an empty folder is of no use.
                let _ = std::fs::remove_dir(&folder);
                return Err(format!("Part {} of {total}: {error}", n + 1));
            }
        }
    }
    Ok(EditSummary {
        files,
        output: folder,
        cuts: total,
        before: request.duration,
        after: request.duration,
        words: words.map(|w| w.len()),
    })
}

/// Never mixes new parts into an earlier run's folder.
fn new_folder(wanted: &Path) -> Result<PathBuf, String> {
    let name = wanted
        .file_name()
        .ok_or("Output needs a folder name")?
        .to_string_lossy()
        .into_owned();
    if let Some(parent) = wanted.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create output folder: {e}"))?;
    }
    for n in 0..10_000 {
        let folder = if n == 0 {
            wanted.to_path_buf()
        } else {
            wanted.with_file_name(format!("{name} ({n})"))
        };
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create output folder: {e}")),
        }
    }
    Err("Too many folders with this name".into())
}

/// Decides between Arabic and English from up to three stretches of speech.
async fn detect(
    request: &EditRequest,
    tools: &SpeechTools,
    chunks: &[Span],
    report: &AutoEditReporter,
) -> Result<SubtitleLanguage, String> {
    const SAMPLE: f64 = 30.0;
    let (mut arabic, mut english) = (0.0, 0.0);
    // The middle first: intros are often music.
    let mut samples: Vec<Span> = Vec::new();
    for at in [0.5, 0.2, 0.8] {
        let mut left = length(chunks) * at;
        for (from, to) in chunks {
            if left < to - from {
                let from = (from + left).min(to - SAMPLE).max(*from);
                samples.push((from, to.min(from + SAMPLE)));
                break;
            }
            left -= to - from;
        }
    }
    samples.dedup();
    for (n, span) in samples.iter().enumerate() {
        report.progress(
            format!("Detecting the language {}/{}", n + 1, samples.len()),
            None,
        );
        let dir = session::scratch().map_err(|e| e.to_string())?;
        let wav = dir.path().join("speech.wav");
        extract(request, *span, &wav).await?;
        let spec = ProcessSpec::new(&tools.binary)
            .arg("-m")
            .arg(speech::arg(&tools.model))
            .arg("-f")
            .arg(speech::arg_in(dir.path(), "speech.wav"))
            .args(["-t", &threads(), "-l", "auto", "-dl"]);
        let mut command = spec.to_command();
        speech::environment(&mut command, &tools.binary);
        let mut heard = None;
        execute(&mut Command::from(command), SPEECH_TIMEOUT, |line| {
            heard = detected(line).or(heard.take());
        })
        .await?;
        match heard {
            Some((code, p)) if code == "ar" => arabic += p,
            Some((code, p)) if code == "en" => english += p,
            _ => {}
        }
        // One clear answer is enough; listening takes long.
        if (arabic - english).abs() >= 0.7 {
            break;
        }
    }
    if arabic == english {
        Err(UNKNOWN_LANGUAGE.to_owned())
    } else if arabic > english {
        Ok(SubtitleLanguage::Arabic)
    } else {
        Ok(SubtitleLanguage::English)
    }
}

const UNKNOWN_LANGUAGE: &str =
    "The speech doesn't sound like Arabic or English. Choose the language.";

/// The pieces of the stretches with sound to recognise, and what each is
/// spoken in, after the main language.
async fn what_is_said_where(
    request: &EditRequest,
    tools: &SpeechTools,
    precise: &PreciseTools,
    sound: &[Span],
    loudness: &Loudness,
    report: &AutoEditReporter,
) -> Result<(SubtitleLanguage, Vec<(Span, SubtitleLanguage)>), String> {
    let quietest = |from, to| loudness.quietest(from, to);
    let all_in = |language: SubtitleLanguage| {
        let pieces = pieces(sound, request.duration, quietest).into_iter();
        (language, pieces.map(|span| (span, language)).collect())
    };
    let requested = request.settings.language;
    if requested != SubtitleLanguage::Auto || sound.is_empty() {
        return Ok(all_in(requested));
    }
    let short = passages(sound, request.duration, quietest);
    let found = detect_each(request, tools, precise, &short, report).await?;
    let (main, each) = languages(&short, &found).ok_or(UNKNOWN_LANGUAGE)?;
    if each.iter().all(|language| *language == main) {
        return Ok(all_in(main));
    }
    let short: Vec<_> = short.into_iter().zip(each).collect();
    Ok((main, join(&short, PIECE)))
}

/// What is spoken in each piece.
async fn detect_each(
    request: &EditRequest,
    tools: &SpeechTools,
    precise: &PreciseTools,
    pieces: &[Span],
    report: &AutoEditReporter,
) -> Result<Vec<Option<Detected>>, String> {
    const AT_ONCE: usize = 100;
    let mut found = vec![None; pieces.len()];
    for (n, batch) in pieces.chunks(AT_ONCE).enumerate() {
        let before = n * AT_ONCE;
        let show = |done: usize| {
            let fraction = (before + done) as f32 / pieces.len() as f32;
            let text = format!("Detecting the language {:.0}%", fraction * 100.0);
            report.progress(text, Some(fraction));
        };
        show(0);
        let dir = session::scratch().map_err(|e| e.to_string())?;
        let mut spec = ProcessSpec::new(&tools.binary)
            .arg("-m")
            .arg(speech::arg(&precise.language_model))
            .args(["-t", &threads(), "-l", "auto", "-dl"]);
        for (i, span) in batch.iter().enumerate() {
            let name = format!("{i}.wav");
            extract(request, *span, &dir.path().join(&name)).await?;
            spec = spec.arg("-f").arg(speech::arg_in(dir.path(), &name));
        }
        let mut current = 0;
        run_whisper(&spec, tools, |line| {
            if let Some(piece) = processed_piece(line) {
                current = piece;
                show(piece);
            } else if let (Some((code, p)), true) = (detected(line), current < batch.len()) {
                let language = [SubtitleLanguage::Arabic, SubtitleLanguage::English]
                    .into_iter()
                    .find(|language| language.code() == code);
                found[before + current] = language.map(|language| (language, p));
            }
        })
        .await?;
    }
    Ok(found)
}

/// `main: processing '/tmp/x/7.wav' (432000 samples, 27.0 sec), 6 threads, ...`
fn processed_piece(line: &str) -> Option<usize> {
    let (_, rest) = line.split_once("processing '")?;
    let (path, _) = rest.split_once(".wav' (")?;
    path.rsplit(['/', '\\']).next()?.parse().ok()
}

/// `whisper_full_with_state: auto-detected language: ar (p = 0.978132)`
fn detected(line: &str) -> Option<(String, f64)> {
    let (_, rest) = line.split_once("auto-detected language: ")?;
    let (code, rest) = rest.split_once(" (p = ")?;
    Some((code.to_owned(), rest.trim_end_matches(')').parse().ok()?))
}

fn threads() -> String {
    std::thread::available_parallelism()
        .map_or(4, |n| (n.get() / 2).clamp(1, 8))
        .to_string()
}

async fn extract(request: &EditRequest, (from, to): Span, wav: &Path) -> Result<(), String> {
    let spec = ffmpeg(request)
        .args(["-ss", &format!("{from:.3}")])
        .args(["-t", &format!("{:.3}", to - from), "-i"])
        .arg(&request.source)
        .args(["-map", "0:a:0", "-vn", "-af", ALIGN])
        .args(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(wav);
    execute(
        &mut Command::from(spec.to_command()),
        SPEECH_TIMEOUT,
        |_| {},
    )
    .await
}

async fn transcribe_all(
    request: &EditRequest,
    tools: &SpeechTools,
    loudness: &Loudness,
    report: &AutoEditReporter,
) -> Result<Transcript, String> {
    let requested = request.settings.language;
    let mut sound = None;
    let (spoken, chunks) = match &tools.precise {
        Some(precise) => {
            // Everything with sound is heard, not only what a voice detector
            // takes for speech: those hear singing, or shouting over a game, as
            // noise. What the model makes up over noise is dropped by `said`.
            let found = loudness.sound(request.duration);
            let chunks =
                what_is_said_where(request, tools, precise, &found, loudness, report).await?;
            sound = Some(found);
            chunks
        }
        None => {
            let chunks = loudness.speech_chunks(request.duration);
            let language = match requested {
                // Without any speech there is nothing to decide.
                SubtitleLanguage::Auto if !chunks.is_empty() => {
                    detect(request, tools, &chunks, report).await?
                }
                language => language,
            };
            let chunks = chunks.into_iter().map(|span| (span, language));
            (language, chunks.collect::<Vec<_>>())
        }
    };
    let mixed = chunks.iter().any(|(_, language)| *language != spoken);
    let languages = match (chunks.is_empty(), mixed) {
        (true, _) => "nothing to hear".to_owned(),
        (false, true) => "Arabic and English".to_owned(),
        (false, false) => spoken.label().to_owned(),
    };
    tracing::info!("Convey: {} pieces to transcribe, {languages}", chunks.len());
    let seconds: Vec<Span> = chunks.iter().map(|(span, _)| *span).collect();
    let total = length(&seconds).max(0.1);
    let at_once = match sound {
        Some(_) => PIECES_AT_ONCE,
        None => 1,
    };
    let started = std::time::Instant::now();
    let mut heard = Vec::new();
    let mut done = 0.0;
    for language in [SubtitleLanguage::Arabic, SubtitleLanguage::English] {
        let these = chunks.iter().filter(|(_, l)| *l == language);
        let these: Vec<Span> = these.map(|(span, _)| *span).collect();
        for batch in these.chunks(at_once) {
            let show = |seconds: f64| {
                let fraction = ((done + seconds) / total).clamp(0.0, 1.0);
                let mut text = format!(
                    "Writing {} subtitles {:.0}%",
                    language.label(),
                    fraction * 100.0
                );
                let passed = started.elapsed().as_secs_f64();
                if fraction > 0.03 && fraction < 0.99 && passed > 10.0 {
                    let left = passed / fraction * (1.0 - fraction);
                    text.push_str(&format!(" · {} left", rough_time(left)));
                }
                report.progress(text, Some(fraction as f32));
            };
            show(0.0);
            heard.extend(transcribe(request, tools, language, batch, show).await?);
            done += length(batch);
        }
    }
    let begins = |line: &Heard| line.words.first().map_or(0.0, |w| w.start);
    heard.sort_by(|a, b| begins(a).total_cmp(&begins(b)));
    let mut words = said(heard);
    if let Some(sound) = &sound {
        snap(&mut words, sound);
    }
    in_order(&mut words);
    Ok(Transcript {
        requested,
        spoken,
        mixed,
        words,
    })
}

/// `40 s`, `6 min`
fn rough_time(seconds: f64) -> String {
    match seconds {
        s if s < 60.0 => format!("{:.0} s", (s / 10.0).ceil() * 10.0),
        s => format!("{:.0} min", (s / 60.0).ceil()),
    }
}

/// Streams the audio through FFmpeg; nothing is written to disk.
async fn measure(request: &EditRequest, report: &AutoEditReporter) -> Result<Loudness, String> {
    let spec = ProcessSpec::new(&request.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(&request.source)
        .args(["-map", "0:a:0", "-vn", "-af", ALIGN, "-ac", "1", "-ar"])
        .arg(RATE.to_string())
        .args(["-f", "s16le", "pipe:1"]);
    let mut child = spawn(&mut Command::from(spec.to_command()))?;
    let _group = ProcessGroup::new(child.id());
    let mut stdout = child.stdout.take().ok_or("No audio pipe")?;
    let stderr = child.stderr.take().ok_or("No error pipe")?;
    let read = async {
        let bucket = (RATE as f64 * STEP) as usize * 2;
        let mut buffer = vec![0u8; bucket];
        let mut db = Vec::new();
        loop {
            let mut filled = 0;
            while filled < bucket {
                match stdout.read(&mut buffer[filled..]).await {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) => return Err(e.to_string()),
                }
            }
            if filled < 2 {
                return Ok(db);
            }
            db.push(rms_db(&buffer[..filled & !1]));
            if db.len() % 1200 == 0 {
                let seconds = db.len() as f64 * STEP;
                report.progress(
                    LISTENING,
                    Some((seconds / request.duration).clamp(0.0, 1.0) as f32),
                );
            }
            if filled < bucket {
                return Ok(db);
            }
        }
    };
    let (db, errors, status) = tokio::join!(read, tail(stderr, |_| {}), child.wait());
    let status = status.map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("Could not read the audio: {errors}"));
    }
    Ok(Loudness {
        step: STEP,
        db: db?,
    })
}

fn rms_db(bytes: &[u8]) -> f32 {
    let mut sum = 0.0f64;
    for pair in bytes.as_chunks::<2>().0 {
        let v = f64::from(i16::from_le_bytes(*pair)) / 32_768.0;
        sum += v * v;
    }
    let rms = (sum / (bytes.len() / 2).max(1) as f64).sqrt();
    (20.0 * rms.max(1e-5).log10()) as f32
}

/// Recognises stretches of the video, all by one process. `on_seconds` hears
/// how much is done.
async fn transcribe(
    request: &EditRequest,
    tools: &SpeechTools,
    language: SubtitleLanguage,
    spans: &[Span],
    mut on_seconds: impl FnMut(f64) + Send,
) -> Result<Vec<Heard>, String> {
    let dir = session::scratch().map_err(|e| e.to_string())?;
    let mut spec = ProcessSpec::new(&tools.binary)
        .arg("-m")
        .arg(speech::arg(&tools.model))
        .args(["-t", &threads(), "-l", language.code()])
        // No carried context: a mistake would repeat through the video.
        .args(["-mc", "0"])
        // No [Music]-style annotations; confidence for every token.
        .args(["-sns", "-ojf", "-pp"]);
    spec = match &tools.precise {
        Some(precise) => {
            let times = ["-dtw", precise.word_times, "-nfa"];
            spec.args(["-bs", "5", "-bo", "5"]).args(times)
        }
        // As little work as possible. No fallback: over music it guesses again
        // at random until something looks like a sentence.
        None => spec.args(["-bs", "1", "-bo", "1", "-nf", "-np"]),
    };
    for (n, span) in spans.iter().enumerate() {
        let name = format!("{n}.wav");
        extract(request, *span, &dir.path().join(&name)).await?;
        spec = spec
            .arg("-f")
            .arg(speech::arg_in(dir.path(), &name))
            .arg("-of")
            .arg(speech::arg_in(dir.path(), &n.to_string()));
    }
    let mut finished = 0;
    let before = |count: usize| length(&spans[..count.min(spans.len())]);
    run_whisper(&spec, tools, |line| {
        // Counted by name: a piece may be recognised again.
        if let Some(piece) = processed_piece(line) {
            finished = piece;
            on_seconds(before(finished));
        } else if let Some(percent) = whisper_percent(line) {
            let here = before(finished + 1) - before(finished);
            on_seconds(before(finished) + here * percent / 100.0);
        }
    })
    .await?;
    let mut heard = Vec::new();
    let mut written = 0;
    for (n, (from, _)) in spans.iter().enumerate() {
        // Nothing is written about a piece without any sound.
        if let Ok(json) = tokio::fs::read(dir.path().join(format!("{n}.json"))).await {
            heard.extend(parse_transcript(&json, *from)?);
            written += 1;
        }
    }
    match written {
        0 => Err("No transcript was written".into()),
        _ => Ok(heard),
    }
}

/// Where the tools need the graphics card, they stop as soon as it can't be
/// used: without it they would take days.
/// Where the tools need the graphics card, they stop as soon as it can't be
/// used: without it they would take days. A card that the computer's sleep
/// interrupted never finishes its work, so that is started again.
async fn run_whisper(
    spec: &ProcessSpec,
    tools: &SpeechTools,
    mut on_line: impl FnMut(&str) + Send,
) -> Result<(), String> {
    const ATTEMPTS: usize = 3;
    for attempt in 1.. {
        let result = run_whisper_once(spec, tools, &mut on_line).await;
        match result {
            Err(error) if error == INTERRUPTED && attempt < ATTEMPTS => {
                tracing::warn!("Speech recognition was interrupted; it starts that part again");
            }
            Err(error) if error == INTERRUPTED => return Err(KEPT_INTERRUPTING.into()),
            result => return result,
        }
    }
    unreachable!("the attempts end in a return")
}

const INTERRUPTED: &str = "interrupted";
const KEPT_INTERRUPTING: &str = "Speech recognition stopped responding several times. \
    Keep the computer from sleeping while subtitles are written, then try again.";

async fn run_whisper_once(
    spec: &ProcessSpec,
    tools: &SpeechTools,
    on_line: &mut (impl FnMut(&str) + Send),
) -> Result<(), String> {
    let mut command = spec.to_command();
    speech::environment(&mut command, &tools.binary);
    let on_card = tools.precise.is_some();
    let mut problem = None;
    let heard_from = Mutex::new(std::time::Instant::now());
    let mut command = Command::from(command);
    let run = execute_while(&mut command, SPEECH_TIMEOUT, |line| {
        if let Ok(mut heard) = heard_from.lock() {
            *heard = std::time::Instant::now();
        }
        // "[00:00:01.000 --> 00:00:02.000]  ..." is what was said.
        if !line.starts_with('[') {
            if on_card {
                problem = problem.or(card_problem(line));
            }
            on_line(line);
        }
        problem.is_none()
    });
    let result = match on_card {
        true => tokio::select! {
            result = run => result,
            () = stuck(&heard_from) => Err(INTERRUPTED.to_owned()),
        },
        false => run.await,
    };
    match problem {
        Some(problem) => Err(problem.to_owned()),
        None => result,
    }
}

/// Returns when the computer slept, or when nothing was heard from the tool
/// for long; the card's work is lost either way. A piece takes seconds.
async fn stuck(heard_from: &Mutex<std::time::Instant>) {
    let awake = Awake::now();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let silent = heard_from.lock().map_or(Duration::ZERO, |at| at.elapsed());
        if awake.lost_work(silent) {
            tracing::warn!("Speech recognition stopped: silent for {silent:?}");
            return;
        }
    }
}

/// Tells whether the computer slept since `now`: its clock went on, but the
/// one that counts only the time it was awake didn't.
struct Awake {
    clock: std::time::SystemTime,
    awake: std::time::Instant,
}

impl Awake {
    fn now() -> Self {
        Self {
            clock: std::time::SystemTime::now(),
            awake: std::time::Instant::now(),
        }
    }

    fn slept(&self) -> bool {
        let passed = self.clock.elapsed().unwrap_or_default();
        passed.saturating_sub(self.awake.elapsed()) > Duration::from_secs(10)
    }

    /// After a tool that works on the card was `silent` for so long.
    fn lost_work(&self, silent: Duration) -> bool {
        self.slept() || silent > Duration::from_secs(5 * 60)
    }
}

fn card_problem(line: &str) -> Option<&'static str> {
    if line.contains("no GPU found") {
        Some(CARD_MISSING)
    } else if line.contains("out of memory") {
        Some(CARD_FULL)
    } else {
        None
    }
}

const CARD_MISSING: &str = "The graphics card can't be used right now. \
    Restart the computer if its driver was just updated, then try again.";
const CARD_FULL: &str = "The graphics card has too little free memory. \
    Close games and other programs that use it, then try again.";

/// `whisper_print_progress_callback: progress =  35%`
fn whisper_percent(line: &str) -> Option<f64> {
    let (_, value) = line.split_once("progress =")?;
    value.trim().strip_suffix('%')?.trim().parse().ok()
}

#[derive(Deserialize)]
struct WhisperOutput {
    transcription: Vec<WhisperEntry>,
}
#[derive(Deserialize)]
struct WhisperEntry {
    tokens: Vec<WhisperToken>,
}
#[derive(Deserialize)]
struct WhisperToken {
    text: String,
    offsets: WhisperOffsets,
    /// The model's confidence, `0..=1`.
    p: f64,
    /// When it is heard, in hundredths of a second; -1 if that isn't known.
    #[serde(default = "unknown_time")]
    t_dtw: i64,
}
#[derive(Deserialize)]
struct WhisperOffsets {
    from: i64,
    to: i64,
}

fn unknown_time() -> i64 {
    -1
}

/// What was recognised in a stretch that begins at `offset`.
fn parse_transcript(json: &[u8], offset: f64) -> Result<Vec<Heard>, String> {
    // A character can be split across tokens, which isn't valid UTF-8 until
    // they are joined: carry each byte as one char until then.
    let carried: String = json.iter().map(|b| char::from(*b)).collect();
    let bytes = |text: &str| -> Vec<u8> {
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect()
    };
    let parsed: WhisperOutput =
        serde_json::from_str(&carried).map_err(|e| format!("Unreadable transcript: {e}"))?;
    let mut lines = Vec::new();
    for entry in parsed.transcription {
        let tokens: Vec<WhisperToken> = entry
            .tokens
            .into_iter()
            .filter(|t| !t.text.starts_with("[_") && !t.text.starts_with("<|"))
            .collect();
        let exact = !tokens.is_empty() && tokens.iter().all(|t| t.t_dtw >= 0);
        // Each token's own time, from and to.
        let times = |token: &WhisperToken| match exact {
            true => {
                let at = token.t_dtw as f64 / 100.0;
                ((at - NOTICED_AFTER).max(0.0), at + OVER_AFTER)
            }
            false => (
                token.offsets.from.max(0) as f64 / 1000.0,
                token.offsets.to.max(0) as f64 / 1000.0,
            ),
        };
        let confidence: Vec<f64> = tokens.iter().map(|t| t.p).collect();
        let mut pieces: Vec<(Vec<u8>, f64, f64)> = Vec::new();
        for token in &tokens {
            let (from, to) = times(token);
            match pieces.last_mut() {
                Some(word) if !token.text.starts_with(' ') => {
                    word.0.extend(bytes(&token.text));
                    word.2 = to.max(word.2);
                }
                _ => pieces.push((bytes(&token.text), from, to.max(from))),
            }
        }
        let mut words: Vec<Word> = pieces
            .into_iter()
            .map(|(text, from, to)| Word {
                text: String::from_utf8_lossy(&text).trim().to_owned(),
                start: offset + from,
                end: offset + to,
            })
            .filter(|word| !word.text.is_empty())
            .collect();
        if !exact {
            share_time(&mut words);
        }
        lines.push(Heard { words, confidence });
    }
    Ok(lines)
}

/// Whisper gives the first words of a segment no duration and the next one all
/// of it; share that time between them.
fn share_time(words: &mut [Word]) {
    let mut i = 0;
    while i < words.len() {
        let from = i;
        while i + 1 < words.len() && words[i].end - words[i].start < 0.02 {
            i += 1;
        }
        if i > from {
            let (start, end) = (words[from].start, words[i].end);
            let each = (end - start).max(0.0) / (i - from + 1) as f64;
            for (n, word) in words[from..=i].iter_mut().enumerate() {
                word.start = start + n as f64 * each;
                word.end = word.start + each;
            }
        }
        i += 1;
    }
}

async fn render(
    request: &EditRequest,
    kept: &[Span],
    words: &[Word],
    target: &Path,
    on_seconds: &(dyn Fn(f64) + Sync),
    encoder: &VideoEncoder,
) -> Result<PathBuf, String> {
    let settings = &request.settings;
    let size = settings.layout.size(request.resolution);
    let total = length(kept).max(0.1);
    let work = OutputWorkspace::new(target.parent().unwrap_or(Path::new(".")))?;
    // Outside the output folder, whose name is the user's and goes nowhere
    // near a filter graph.
    let scratch = session::scratch().map_err(|e| e.to_string())?;
    if !words.is_empty() {
        // The two fonts of the subtitles, beside their documents.
        super::fonts::write(scratch.path(), &request.look.fonts.faces())
            .map_err(|e| format!("Cannot write the subtitles' fonts: {e}"))?;
    }
    let mut list = String::from("ffconcat version 1.0\n");
    let mut done = 0.0;
    for (n, part) in kept.chunks(CUTS_PER_PART).enumerate() {
        let seconds = length(part);
        let mine: Vec<Word> = words
            .iter()
            .filter(|w| w.start >= done && w.start < done + seconds)
            .map(|w| Word {
                text: w.text.clone(),
                start: w.start - done,
                end: w.end - done,
            })
            .collect();
        // Without subtitles there are no words.
        let subtitles = match ass(&mine, settings.captions, request.look, size) {
            Some(text) => {
                let path = scratch.path().join(format!("{n}.ass"));
                tokio::fs::write(&path, text)
                    .await
                    .map_err(|e| e.to_string())?;
                Some(path)
            }
            None => None,
        };
        let name = format!("part{n}.mkv");
        let (start, end) = (part[0].0, part[part.len() - 1].1);
        let mut graph = filter_graph(request, part, subtitles.as_deref());
        let video = encoder.finish_graph(&mut graph);
        let mut spec = ffmpeg(request)
            .args(encoder.global_args())
            .args(["-progress", "pipe:1", "-nostats"])
            .args(["-ss", &format!("{start:.6}")])
            .args(["-t", &format!("{:.6}", end - start), "-i"])
            .arg(&request.source)
            .arg("-filter_complex")
            .arg(graph)
            .args(["-map", video])
            .args(encoder.codec_args())
            .args(output::keep_rate(request.frame_rate));
        if request.has_audio {
            spec = spec.args(["-map", "[a]", "-c:a", "pcm_s16le"]);
        }
        let spec = spec.arg(work.path(&name));
        tracing::debug!(command = %spec.display(), "Rendering edited video");
        execute(
            &mut Command::from(spec.to_command()),
            RENDER_TIMEOUT,
            |line| {
                if let Some(seconds) = rendered_seconds(line) {
                    on_seconds(done + seconds);
                }
            },
        )
        .await?;
        list.push_str(&format!("file {name}\n"));
        done += seconds;
    }

    // The sound is levelled and encoded once over the whole video, so the
    // seams between parts are inaudible.
    tokio::fs::write(work.path("parts.txt"), list)
        .await
        .map_err(|e| e.to_string())?;
    let staged = work.path("edited.mp4");
    let sound = if settings.normalize_audio {
        "aresample=async=1,loudnorm=I=-14:TP=-1.5:LRA=11,aresample=48000"
    } else {
        "aresample=async=1,aresample=48000"
    };
    // Run inside the folder with bare names: the concat reader treats its
    // list's path as a URL, so `#` or `?` in a folder name would break it.
    let mut spec = ffmpeg(request)
        .args(["-f", "concat", "-i", "parts.txt"])
        .args(["-map", "0:v:0", "-c:v", "copy"]);
    if request.has_audio {
        spec = spec
            .args(["-map", "0:a:0", "-af", sound])
            .args(["-c:a", "aac", "-b:a", "192k"]);
    }
    let spec = spec.args(["-movflags", "+faststart", "edited.mp4"]);
    let mut command = Command::from(spec.to_command());
    command.current_dir(work.directory.path());
    execute(&mut command, RENDER_TIMEOUT, |_| {}).await?;
    let media = output::verify(&request.ffprobe, &staged, None, false).await?;
    if media.resolution() != Some(size) {
        return Err(format!(
            "The edited video is not {}×{} as requested",
            size.0, size.1
        ));
    }
    if request.has_audio && !media.has_audio() {
        return Err("The edited video has no sound".into());
    }
    // Every cut may round to a whole frame.
    let allowed = 1.5 + kept.len() as f64 * 0.1;
    let actual = media.duration.map_or(0.0, |d| d.as_secs_f64());
    if (actual - total).abs() > allowed {
        return Err(format!(
            "The edited video is {actual:.1} s long, expected {total:.1} s"
        ));
    }
    work.publish(&staged, target)
}

fn ffmpeg(request: &EditRequest) -> ProcessSpec {
    ProcessSpec::new(&request.ffmpeg).args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
}

/// `out_time_us=1500000`
pub(super) fn rendered_seconds(line: &str) -> Option<f64> {
    let micros: f64 = line.strip_prefix("out_time_us=")?.parse().ok()?;
    Some(micros / 1e6)
}

/// Cuts, joins, reframes and subtitles one part, whose input starts at its
/// first span.
fn filter_graph(request: &EditRequest, part: &[Span], subtitles: Option<&Path>) -> String {
    let start = part[0].0;
    let count = part.len();
    let audio = request.has_audio;
    let mut graph = format!("[0:v:0]split={count}");
    for i in 0..count {
        graph.push_str(&format!("[s{i}]"));
    }
    if audio {
        // Sound that ends before the picture is continued with silence.
        let seconds = part[count - 1].1 - start;
        graph.push_str(&format!(
            ";[0:a:0]{ALIGN},apad=whole_dur={seconds:.6},asplit={count}"
        ));
        for i in 0..count {
            graph.push_str(&format!("[t{i}]"));
        }
    }
    for (i, (from, to)) in part.iter().enumerate() {
        let (from, to) = (from - start, to - start);
        graph.push_str(&format!(
            ";[s{i}]trim=start={from:.6}:end={to:.6},setpts=PTS-STARTPTS[v{i}]"
        ));
        if audio {
            graph.push_str(&format!(
                ";[t{i}]atrim=start={from:.6}:end={to:.6},asetpts=PTS-STARTPTS[a{i}]"
            ));
        }
    }
    graph.push(';');
    for i in 0..count {
        graph.push_str(&format!("[v{i}]"));
        if audio {
            graph.push_str(&format!("[a{i}]"));
        }
    }
    graph.push_str(&format!(
        "concat=n={count}:v=1:a={}[joined]{};",
        u8::from(audio),
        if audio { "[a]" } else { "" }
    ));
    let framed = if subtitles.is_some() { "framed" } else { "v" };
    graph.push_str(&request.settings.layout.filter("joined", framed));
    if let Some(path) = subtitles {
        // The fonts lie beside the document.
        let fonts = path.parent().unwrap_or(Path::new("."));
        graph.push_str(&format!(
            ";[framed]ass=filename={}:fontsdir={}[v]",
            filter_path(path),
            filter_path(fonts)
        ));
    }
    graph
}

/// Escapes a path for use as a filter option: once for the option parser and
/// once for the graph parser.
pub(super) fn filter_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    };
    let escape = |text: &str, special: &[char]| {
        let mut out = String::new();
        for c in text.chars() {
            if special.contains(&c) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let option = escape(&text, &['\\', '\'', ':']);
    escape(&option, &['\\', '\'', '[', ']', ',', ';'])
}

fn spawn(command: &mut Command) -> Result<tokio::process::Child, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Could not start media tool: {e}"))
}

pub(super) async fn execute(
    command: &mut Command,
    timeout: Duration,
    mut on_line: impl FnMut(&str) + Send,
) -> Result<(), String> {
    execute_while(command, timeout, |line| {
        on_line(line);
        true
    })
    .await
}

/// Like [`execute`], but stops the tool as soon as `on_line` returns `false`.
async fn execute_while(
    command: &mut Command,
    timeout: Duration,
    on_line: impl FnMut(&str) -> bool + Send,
) -> Result<(), String> {
    let mut child = spawn(command)?;
    let _group = ProcessGroup::new(child.id());
    let stdout = child.stdout.take().ok_or("No output pipe")?;
    let stderr = child.stderr.take().ok_or("No error pipe")?;
    // FFmpeg reports progress on stdout, whisper.cpp on stderr.
    let on_line = Mutex::new(on_line);
    let enough = tokio::sync::Notify::new();
    let each = |line: &str| {
        if let Ok(mut on_line) = on_line.lock() {
            if !(*on_line)(line) {
                enough.notify_one();
            }
        }
    };
    let run = async { tokio::join!(tail(stdout, each), tail(stderr, each), child.wait()) };
    let finished = async {
        tokio::select! {
            done = run => Ok(done),
            () = enough.notified() => Err("The media tool was stopped".to_owned()),
        }
    };
    let (_, errors, status) = tokio::time::timeout(timeout, finished)
        .await
        .map_err(|_| "The media tool did not finish in time".to_owned())??;
    let status = status.map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Media tool failed ({status}): {errors}"))
    }
}

/// Feeds each line to `on_line` and returns the last few.
async fn tail(reader: impl tokio::io::AsyncRead + Unpin, mut on_line: impl FnMut(&str)) -> String {
    let mut reader = BufReader::new(reader);
    let mut last = std::collections::VecDeque::new();
    let mut raw = Vec::new();
    // Bytes, not `lines()`: tools may print text that isn't valid UTF-8.
    while matches!(reader.read_until(b'\n', &mut raw).await, Ok(n) if n > 0) {
        let line = String::from_utf8_lossy(&raw).trim().to_owned();
        raw.clear();
        on_line(&line);
        if last.len() == 8 {
            last.pop_front();
        }
        last.push_back(line);
    }
    last.into_iter().collect::<Vec<_>>().join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcripts_are_offset_cleaned_and_zero_length_words_share_time() {
        let json = br#"{"transcription":[
            {"tokens":[{"text":"[_BEG_]","offsets":{"from":0,"to":0},"p":0.9},
                {"text":" Wa","offsets":{"from":1000,"to":1000},"p":0.9},
                {"text":"it","offsets":{"from":1000,"to":1000},"p":0.9},
                {"text":",","offsets":{"from":1000,"to":1000},"p":0.9},
                {"text":" what","offsets":{"from":1000,"to":2900},"p":0.9},
                {"text":"?","offsets":{"from":2900,"to":3000},"p":0.3}]},
            {"tokens":[{"text":" [Music]","offsets":{"from":3000,"to":3200},"p":0.9}]},
            {"tokens":[{"text":" you","offsets":{"from":3000,"to":3200},"p":0.07}]},
            {"tokens":[{"text":" ok","offsets":{"from":3200,"to":3400},"p":0.8}]}]}"#;
        let words = said(parse_transcript(json, 100.0).unwrap());
        let shown: Vec<_> = words
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect();
        assert_eq!(
            shown,
            vec![
                ("Wait,", 101.0, 102.0),
                ("what?", 102.0, 103.0),
                ("ok", 103.2, 103.4)
            ]
        );
        assert!(parse_transcript(b"{}", 0.0).is_err());
    }

    #[test]
    fn characters_split_across_tokens_are_joined() {
        // The two bytes of one Arabic letter, in two tokens.
        let mut json = br#"{"transcription":[{"tokens":[{"text":" "#.to_vec();
        json.push(0xD9);
        json.extend(br#"","offsets":{"from":0,"to":100},"p":0.9},{"text":""#);
        json.push(0x85);
        json.extend("نعم".as_bytes());
        json.extend(br#"","offsets":{"from":100,"to":500},"p":0.9}]}]}"#);
        let words = said(parse_transcript(&json, 0.0).unwrap());
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].text, "منعم");
        assert_eq!((words[0].start, words[0].end), (0.0, 0.5));
    }

    #[test]
    fn exact_word_times_are_used_where_they_are_known() {
        let token = |text: &str, dtw: i64| {
            format!(r#"{{"text":"{text}","offsets":{{"from":0,"to":9000}},"p":0.9,"t_dtw":{dtw}}}"#)
        };
        let json = format!(
            r#"{{"transcription":[{{"tokens":[{},{},{},{}]}}]}}"#,
            token("[_BEG_]", -1),
            token(" one", 52),
            token(" two", 72),
            token(" far", 400),
        );
        let lines = parse_transcript(json.as_bytes(), 10.0).unwrap();
        let shown: Vec<_> = lines[0]
            .words
            .iter()
            .map(|w| {
                (
                    w.text.as_str(),
                    (w.start * 100.0).round(),
                    (w.end * 100.0).round(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("one", 1042.0, 1074.0),
                ("two", 1062.0, 1094.0),
                ("far", 1390.0, 1422.0)
            ]
        );
    }

    #[test]
    fn sleep_is_told_from_the_clocks() {
        let now = Awake::now();
        assert!(!now.slept());
        let earlier = Awake {
            clock: std::time::SystemTime::now() - Duration::from_secs(3600),
            awake: std::time::Instant::now() - Duration::from_secs(60),
        };
        assert!(earlier.slept());
    }

    #[test]
    fn work_on_the_card_is_given_up_after_sleep_or_minutes_of_silence() {
        let now = Awake::now();
        assert!(!now.lost_work(Duration::from_secs(90)));
        assert!(now.lost_work(Duration::from_secs(6 * 60)));
        let slept = Awake {
            clock: std::time::SystemTime::now() - Duration::from_secs(3600),
            awake: std::time::Instant::now(),
        };
        assert!(slept.lost_work(Duration::ZERO));
    }

    #[test]
    fn what_whisper_works_on_is_read() {
        let line = "main: processing '/tmp/.tmpX1/17.wav' (432000 samples, 27.0 sec), 6 threads";
        assert_eq!(processed_piece(line), Some(17));
        assert_eq!(processed_piece("main: processing 'a.wav' (1 samples"), None);
        assert_eq!(
            card_problem("whisper_backend_init_gpu: no GPU found"),
            Some(CARD_MISSING)
        );
        assert_eq!(card_problem("main: processing"), None);
    }

    #[test]
    fn the_time_left_is_rounded() {
        assert_eq!(rough_time(8.0), "10 s");
        assert_eq!(rough_time(61.0), "2 min");
    }

    #[test]
    fn filter_paths_are_escaped_for_both_parsers() {
        assert_eq!(filter_path(Path::new("/tmp/a.ass")), "/tmp/a.ass");
        assert_eq!(
            filter_path(Path::new("/t/it's,b.ass")),
            "/t/it\\\\\\'s\\,b.ass"
        );
    }

    #[test]
    fn detected_languages_are_read() {
        let line = "whisper_full_with_state: auto-detected language: ar (p = 0.978132)";
        assert_eq!(detected(line), Some(("ar".to_owned(), 0.978132)));
        assert_eq!(detected("detecting language"), None);
    }

    #[test]
    fn progress_lines_are_read_and_others_ignored() {
        let line = "whisper_print_progress_callback: progress =  35%";
        assert_eq!(whisper_percent(line), Some(35.0));
        assert_eq!(whisper_percent("progress"), None);
        assert_eq!(rendered_seconds("out_time_us=1500000"), Some(1.5));
        assert_eq!(rendered_seconds("out_time_us=N/A"), None);
    }

    #[test]
    fn silence_and_full_scale_levels() {
        assert_eq!(rms_db(&[0; 64]), -100.0);
        let loud: Vec<u8> = std::iter::repeat_n(i16::MAX.to_le_bytes(), 32)
            .flatten()
            .collect();
        assert!(rms_db(&loud).abs() < 0.1);
    }
}
