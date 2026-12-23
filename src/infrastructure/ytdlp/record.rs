//! Live recording. Packets are copied to disk while the stream plays; when it
//! drops, recording goes on in another part as soon as the stream is back.
//! Stop and save joins the parts without encoding. Captured footage is deleted
//! only when the user cancels: after a failure or a crash it stays on disk and
//! is saved the next time Cliptera starts.

use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use super::{classify_error, processing_start, video_options, DEFAULT_TIMEOUT, TRANSFER_TIMEOUT};
use crate::domain::media::Rational;
use crate::domain::source::SourceUrl;
use crate::domain::Media;
use crate::infrastructure::encoder::VideoEncoder;
use crate::infrastructure::job_process;
use crate::infrastructure::output::{self, OutputWorkspace};
use crate::infrastructure::process::{self, Lines, ProcessError, ProcessGroup, ProcessSpec};
use crate::services::operation::OperationControl;
use crate::services::source::{OnlineTransferRequest, SourceError};
use crate::utils::format;

/// Says what is being recorded; locked while it is.
const MARKER: &str = "recording.json";
const JOB_PREFIX: &str = ".cliptera-job-";
/// Less than this is a header without any footage, in bytes.
const SMALLEST_PART: u64 = 16 * 1024;
/// A part this short after a stream ended properly is its end played again.
const REPEAT: Duration = Duration::from_secs(30);
/// Reconnecting without getting anything, in a row.
const MOST_EMPTY_PARTS: u32 = 5;
/// Job folders without a marker come from earlier versions; one nobody has
/// written to for this long is abandoned.
const ABANDONED: Duration = Duration::from_secs(10 * 60);

/// How patient recording is with a stream that drops.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    /// Between two attempts to get it back.
    pub pause: Duration,
    /// Without the stream for this long, the recording is finished.
    pub give_up: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            pause: Duration::from_secs(4),
            give_up: Duration::from_secs(10 * 60),
        }
    }
}

/// What the recording becomes once it is finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// File name without extension.
    pub name: String,
    pub audio_only: bool,
    pub vertical: bool,
}

/// A recording's folder. Unless it was saved or cancelled, what was captured
/// outlives it.
struct Session {
    // Released before the folder goes away.
    _lock: File,
    work: Option<OutputWorkspace>,
    discard: Arc<AtomicBool>,
}

impl Session {
    fn new(folder: &Path, plan: &Plan, discard: Arc<AtomicBool>) -> Result<Self, String> {
        let work = OutputWorkspace::new(folder)?;
        let marker =
            File::create(work.path(MARKER)).map_err(|e| format!("Cannot record here: {e}"))?;
        serde_json::to_writer(&marker, plan).map_err(|e| e.to_string())?;
        // Where locks don't work recovery can't tell either, and leaves it.
        let _ = marker.try_lock_exclusive();
        Ok(Self {
            _lock: marker,
            work: Some(work),
            discard,
        })
    }

    fn folder(&self) -> &Path {
        self.work
            .as_ref()
            .expect("kept until dropped")
            .directory
            .path()
    }

    /// The recording is saved: its folder is no longer needed.
    fn done(&self) {
        self.discard.store(true, Ordering::SeqCst);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.discard.load(Ordering::SeqCst) && !footage(self.folder()).is_empty() {
            if let Some(work) = self.work.take() {
                let folder = work.directory.keep();
                tracing::warn!(
                    "The unfinished recording stays in {} and is saved when Cliptera starts again",
                    folder.display()
                );
            }
        }
    }
}

/// The parts captured in a job folder, in order.
fn footage(folder: &Path) -> Vec<PathBuf> {
    let mut parts: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            (name.starts_with("part") || name == "recording.mkv") && name.ends_with(".mkv")
        })
        .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.len() >= SMALLEST_PART))
        .collect();
    parts.sort();
    parts
}

struct Input {
    url: String,
    /// Audio that comes apart from the video, as on YouTube.
    audio: Option<String>,
    headers: String,
}

enum Unavailable {
    /// There is nothing more to record.
    Over(SourceError),
    Unreachable(SourceError),
}

async fn resolve(tool: &Path, url: &SourceUrl, format: &str) -> Result<Input, Unavailable> {
    let target = super::tiktok::target(url)
        .await
        .map_err(|error| match error {
            SourceError::NotLive(_) => Unavailable::Over(error),
            _ => Unavailable::Unreachable(error),
        })?;
    let spec = super::program(tool)
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "--skip-download",
            "--dump-single-json",
            "--socket-timeout",
            "20",
            "-f",
        ])
        .arg(format)
        .arg("--")
        .arg(target);
    let result = process::run(&spec, DEFAULT_TIMEOUT)
        .await
        .map_err(|error| {
            Unavailable::Unreachable(match error {
                ProcessError::TimedOut { timeout, .. } => SourceError::TimedOut(timeout.as_secs()),
                other => SourceError::Launch(other.to_string()),
            })
        })?;
    if !result.status.success() {
        let error = classify_error(&result.stderr_text(), result.status.code());
        return Err(match error {
            SourceError::NotLive(_)
            | SourceError::Unavailable(_)
            | SourceError::NeedsLogin(_)
            | SourceError::Unsupported(_) => Unavailable::Over(error),
            _ => Unavailable::Unreachable(error),
        });
    }
    parse_input(&result.stdout)
}

fn parse_input(json: &[u8]) -> Result<Input, Unavailable> {
    let invalid = |e: String| Unavailable::Unreachable(SourceError::InvalidOutput(e));
    let unreachable = |reason: &str| Unavailable::Unreachable(SourceError::Transfer(reason.into()));
    let data: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| invalid(e.to_string()))?;
    let ended = data["is_live"].as_bool() == Some(false)
        || matches!(
            data["live_status"].as_str(),
            Some("was_live" | "post_live" | "not_live" | "is_upcoming")
        );
    if ended {
        let ended = SourceError::NotLive("the stream has ended".into());
        return Err(Unavailable::Over(ended));
    }
    // Video and audio may come apart.
    let part = |video: bool| {
        data["requested_formats"].as_array().and_then(|formats| {
            formats.iter().find(|format| {
                let has = |codec: &str| format[codec].as_str().is_some_and(|c| c != "none");
                // YouTube's live audio doesn't name its codec.
                if video {
                    has("vcodec")
                } else {
                    !has("vcodec") && format["acodec"] != "none"
                }
            })
        })
    };
    let (url, audio) = match data["url"].as_str() {
        Some(url) => (url, None),
        None => (
            part(true)
                .and_then(|format| format["url"].as_str())
                .ok_or_else(|| unreachable("No recordable stream is available at this quality"))?,
            part(false).and_then(|format| format["url"].as_str()),
        ),
    };
    for url in std::iter::once(url).chain(audio) {
        let parsed = url::Url::parse(url).map_err(|e| invalid(e.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(unreachable("Recording requires an HTTP(S) media stream"));
        }
    }
    let headers = (!super::refuses_headers(url))
        .then_some(&data["http_headers"])
        .and_then(serde_json::Value::as_object)
        .or_else(|| {
            part(true)
                .filter(|_| !super::refuses_headers(url))
                .and_then(|format| format["http_headers"].as_object())
        })
        .map(|headers| {
            headers
                .iter()
                .filter_map(|(key, value)| Some((key.as_str(), value.as_str()?)))
                .filter(|(key, value)| {
                    !key.contains(['\r', '\n', ':']) && !value.contains(['\r', '\n'])
                })
                .map(|(key, value)| format!("{key}: {value}\r\n"))
                .collect()
        })
        .unwrap_or_default();
    Ok(Input {
        url: url.to_owned(),
        audio: audio.map(str::to_owned),
        headers,
    })
}

/// Copies the live stream's packets to Matroska, which stays readable if the
/// process is interrupted before it can write its index.
pub fn capture_command(
    ffmpeg: &Path,
    input: &str,
    audio: Option<&str>,
    headers: &str,
    output: &Path,
) -> ProcessSpec {
    let mut spec = ProcessSpec::new(ffmpeg).args([
        "-hide_banner",
        "-n",
        "-loglevel",
        "warning",
        "-stats_period",
        "0.5",
        "-progress",
        "pipe:1",
    ]);
    for input in std::iter::once(input).chain(audio) {
        spec = spec.args(["-rw_timeout", "15000000"]);
        if !headers.is_empty() {
            spec = spec.arg("-headers").arg(headers);
        }
        spec = spec.arg("-i").arg(input);
    }
    let sound = if audio.is_some() { "1:a:0" } else { "0:a:0?" };
    // A live playlist is joined near its end but timed from its beginning;
    // the file has to start at zero or its length is wrong.
    spec.args(["-map", "0:v:0?", "-map", sound])
        .args([
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
            "-f",
            "matroska",
        ])
        .arg(output)
}

/// How one capture came to its end.
enum Ended {
    /// The user stopped it.
    Stopped,
    /// The stream said it was over.
    Cleanly,
    Dropped(String),
}

/// What has been recorded so far, for the status line.
#[derive(Default)]
struct Tally {
    time: Duration,
    bytes: u64,
}

impl Tally {
    fn text(&self, time: Duration, bytes: u64) -> String {
        let seconds = (self.time + time).as_secs();
        format!(
            "Recording · {}:{:02}:{:02} · {}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            format::bytes(self.bytes + bytes)
        )
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        if stop.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// FFmpeg's complaints that mean the stream was lost rather than finished.
fn is_trouble(line: &str) -> bool {
    [
        "Failed to reload playlist",
        "Failed to open segment",
        "HTTP error",
        "Connection",
        "timed out",
        "I/O error",
        "Input/output error",
        "Network is unreachable",
        "Broken pipe",
        "Server returned",
    ]
    .iter()
    .any(|needle| line.contains(needle))
}

async fn capture(
    spec: &ProcessSpec,
    control: &OperationControl,
    tally: &mut Tally,
) -> Result<Ended, String> {
    let mut child = tokio::process::Command::from(spec.to_command())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Could not start media tool: {e}"))?;
    let _group = ProcessGroup::new(child.id());
    let stdout = child.stdout.take().ok_or("No output pipe")?;
    let stderr = child.stderr.take().ok_or("No error pipe")?;
    let mut stdin = child.stdin.take();
    let mut stop = control.stop.clone();

    let progress = async {
        let mut lines = Lines::of(stdout);
        let mut first = None;
        let mut bytes = 0;
        while let Ok(Some(line)) = lines.next().await {
            let size = line
                .strip_prefix("total_size=")
                .and_then(|size| size.trim().parse::<u64>().ok());
            if let Some(size) = size.filter(|size| *size > 0) {
                bytes = size;
                let since = *first.get_or_insert_with(Instant::now);
                control.report(tally.text(since.elapsed(), bytes), None);
            }
        }
        (first.map_or(Duration::ZERO, |since| since.elapsed()), bytes)
    };
    let complaints = async {
        let mut lines = Lines::of(stderr);
        let mut last: VecDeque<String> = VecDeque::new();
        while let Ok(Some(line)) = lines.next().await {
            tracing::debug!("Recording: {line}");
            if last.len() == 12 {
                last.pop_front();
            }
            last.push_back(line);
        }
        last
    };
    let wait = async {
        tokio::select! {
            status = child.wait() => (status, false),
            () = stopped(&mut stop) => {
                control.report("Finishing recording…", None);
                if let Some(stdin) = &mut stdin {
                    let _ = stdin.write_all(b"q\n").await;
                }
                let end = tokio::time::timeout(Duration::from_secs(30), child.wait()).await;
                let status = match end {
                    Ok(status) => status,
                    // It hangs; what it has written is usable without it.
                    Err(_) => {
                        let _ = child.start_kill();
                        child.wait().await
                    }
                };
                (status, true)
            }
        }
    };
    let ((time, bytes), complaints, (status, stopped)) = tokio::join!(progress, complaints, wait);
    tally.time += time;
    tally.bytes += bytes;
    if stopped {
        return Ok(Ended::Stopped);
    }
    let status = status.map_err(|e| e.to_string())?;
    let trouble = complaints.iter().rev().find(|line| is_trouble(line));
    Ok(match (status.success(), trouble) {
        (true, None) => Ended::Cleanly,
        (true, Some(line)) => Ended::Dropped(line.clone()),
        (false, _) => Ended::Dropped(format!(
            "media tool failed ({status}): {}",
            complaints.into_iter().collect::<Vec<_>>().join(" | ")
        )),
    })
}

/// Sleeps unless the user stops the recording; whether they did.
async fn pause(control: &OperationControl, duration: Duration) -> bool {
    let mut stop = control.stop.clone();
    tokio::select! {
        () = stopped(&mut stop) => true,
        () = tokio::time::sleep(duration) => false,
    }
}

/// Records until the user stops or the stream is over.
#[allow(clippy::too_many_arguments)]
async fn capture_all(
    tool: &Path,
    url: &SourceUrl,
    format: &str,
    ffmpeg: &Path,
    folder: &Path,
    control: &OperationControl,
    patience: Patience,
) -> Result<(), String> {
    let mut input = match resolve(tool, url, format).await {
        Ok(input) => input,
        Err(Unavailable::Over(error) | Unavailable::Unreachable(error)) => {
            tracing::warn!("The stream can't be recorded: {error}");
            return Err(error.reason());
        }
    };
    let mut tally = Tally::default();
    let mut number = 0;
    let mut empty = 0;
    let mut ended_before = false;
    loop {
        if *control.stop.borrow() {
            return match footage(folder).is_empty() {
                true => Err("Recording stopped before any media was received".into()),
                false => Ok(()),
            };
        }
        number += 1;
        let part = folder.join(format!("part{number:04}.mkv"));
        let spec = capture_command(
            ffmpeg,
            &input.url,
            input.audio.as_deref(),
            &input.headers,
            &part,
        );
        let started = Instant::now();
        let ended = capture(&spec, control, &mut tally).await?;
        let got = std::fs::metadata(&part).is_ok_and(|m| m.len() >= SMALLEST_PART);
        if !got {
            let _ = std::fs::remove_file(&part);
        }
        let reason = match ended {
            Ended::Stopped => return Ok(()),
            Ended::Cleanly => {
                if ended_before && got && started.elapsed() < REPEAT {
                    // The end of the stream again, not more of it.
                    let _ = std::fs::remove_file(&part);
                    return Ok(());
                }
                ended_before = true;
                None
            }
            Ended::Dropped(reason) => {
                ended_before = false;
                Some(reason)
            }
        };
        if footage(folder).is_empty() {
            return Err(reason.unwrap_or_else(|| "The stream sent nothing to record".into()));
        }
        empty = if got { 0 } else { empty + 1 };
        if empty >= MOST_EMPTY_PARTS {
            tracing::warn!("The stream sends nothing more; saving the recording");
            return Ok(());
        }
        match &reason {
            Some(reason) => tracing::warn!("The stream dropped ({reason}); reconnecting"),
            None => tracing::info!("The stream ended or paused; checking whether it goes on"),
        }
        let lost = Instant::now();
        loop {
            control.report(
                format!(
                    "{} · reconnecting…",
                    tally
                        .text(Duration::ZERO, 0)
                        .replace("Recording", "Connection lost")
                ),
                None,
            );
            if pause(control, patience.pause).await {
                return Ok(());
            }
            match resolve(tool, url, format).await {
                Ok(next) => {
                    input = next;
                    break;
                }
                Err(Unavailable::Over(reason)) => {
                    tracing::info!("The stream is over ({reason}); saving the recording");
                    return Ok(());
                }
                Err(Unavailable::Unreachable(reason)) if lost.elapsed() >= patience.give_up => {
                    tracing::warn!("The stream didn't come back ({reason}); saving the recording");
                    return Ok(());
                }
                Err(Unavailable::Unreachable(reason)) => {
                    tracing::debug!("The stream can't be reached yet: {reason}");
                }
            }
        }
        tracing::info!("Recording goes on");
    }
}

pub async fn record(
    tool: &Path,
    url: &SourceUrl,
    request: &OnlineTransferRequest,
    ffmpeg: &Path,
    control: &OperationControl,
    patience: Patience,
) -> Result<PathBuf, String> {
    control.report("Connecting to live stream…", None);
    let format = if request.audio_only {
        "bestaudio/best"
    } else {
        request.quality.mpv_live_format()
    };
    let plan = Plan {
        name: request.name.clone(),
        audio_only: request.audio_only,
        vertical: request.vertical,
    };
    let session = Session::new(&request.output_dir, &plan, control.discard.clone())?;
    let folder = session.folder();
    let captured = capture_all(tool, url, format, ffmpeg, folder, control, patience).await;
    let parts = footage(folder);
    if parts.is_empty() {
        return Err(captured
            .err()
            .unwrap_or_else(|| "Nothing was recorded".into()));
    }
    if let Err(reason) = captured {
        tracing::warn!("Recording was interrupted ({reason}); saving the captured part");
    }
    let saved = finish(
        ffmpeg,
        &request.ffprobe,
        &parts,
        &plan,
        Some(control),
        folder,
        &request.output_dir,
    )
    .await
    .map_err(|reason| {
        format!(
            "{reason}. What was recorded is kept in {} and Cliptera tries again when it starts",
            folder.display()
        )
    })?;
    session.done();
    Ok(saved)
}

/// How a captured live recording becomes the published file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Finish {
    /// Stream copy into MP4: no decoding, no encoding.
    Remux,
    /// Audio-only with an AAC stream: copy it into M4A.
    AudioCopy,
    /// Audio-only with another codec: encode the audio track only.
    AudioEncode,
    /// A 9:16 frame was requested, which needs a real encode.
    Vertical,
}

impl Finish {
    fn new(plan: &Plan, media: &Media) -> Self {
        match (plan.audio_only, plan.vertical && media.has_video()) {
            (true, _) if !media.has_audio() => Self::Remux,
            (true, _) if media.audio_codec() == Some("aac") => Self::AudioCopy,
            (true, _) => Self::AudioEncode,
            (false, true) => Self::Vertical,
            (false, false) => Self::Remux,
        }
    }

    fn file(self, name: &str) -> String {
        match self {
            Self::Remux => format!("{name}.mp4"),
            Self::AudioCopy | Self::AudioEncode => format!("{name}.m4a"),
            Self::Vertical => format!("{name}_vertical.mp4"),
        }
    }

    fn phase(self) -> &'static str {
        match self {
            Self::Remux | Self::AudioCopy => "Saving recording (no re-encode)",
            Self::AudioEncode => "Encoding audio",
            Self::Vertical => "Encoding 9:16 recording",
        }
    }

    /// Command that turns what was captured into the final file.
    fn command(self, spec: ProcessSpec, output: &Path, rate: Option<Rational>) -> ProcessSpec {
        match self {
            // `-c copy` keeps the original packets and their timestamps; MP4
            // needs no further conversion for H.264/HEVC/AAC from HLS or DASH.
            Self::Remux => spec.args([
                "-map",
                "0:v:0?",
                "-map",
                "0:a:0?",
                "-c",
                "copy",
                "-dn",
                "-sn",
                "-movflags",
                "+faststart",
            ]),
            Self::AudioCopy => spec.args(["-vn", "-map", "0:a:0", "-c:a", "copy"]),
            Self::AudioEncode => spec.args(["-vn", "-map", "0:a:0", "-c:a", "aac", "-b:a", "192k"]),
            // A live recording can't be made again if the card fails, so
            // the processor encodes it.
            Self::Vertical => video_options(spec, None, true, rate, &VideoEncoder::Processor),
        }
        .arg(output)
    }
}

/// Seconds of footage in a capture. Earlier versions wrote captures that don't
/// start at zero, whose stated length is too long.
async fn length(ffprobe: &Path, path: &Path) -> Option<f64> {
    let spec = ProcessSpec::new(ffprobe)
        .args(["-v", "error", "-of", "json", "-show_entries"])
        .args(["format=start_time,duration", "-i"])
        .arg(path);
    let out = process::run(&spec, Duration::from_secs(60)).await.ok()?;
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let value = |key: &str| json["format"][key].as_str()?.parse::<f64>().ok();
    Some(value("duration")? - value("start_time").unwrap_or(0.0).max(0.0))
}

/// Turns captured parts into one published file. If that can't be done the
/// parts themselves are published, so nothing captured is lost.
pub async fn finish(
    ffmpeg: &Path,
    ffprobe: &Path,
    parts: &[PathBuf],
    plan: &Plan,
    control: Option<&OperationControl>,
    folder: &Path,
    target: &Path,
) -> Result<PathBuf, String> {
    let report = |phase: &str, fraction: Option<f32>| {
        if let Some(control) = control {
            control.report(phase, fraction);
        }
    };
    report("Checking captured media…", None);
    let mut media = Vec::new();
    let mut usable = Vec::new();
    let mut unusable = None;
    // Unknown for a part that was cut off.
    let mut total = Some(0.0);
    for part in parts {
        match output::probe(ffprobe, part).await {
            Ok(found) => {
                total = match (total, length(ffprobe, part).await) {
                    (Some(total), Some(length)) => Some(total + length),
                    _ => None,
                };
                media.push(found);
                usable.push(part.clone());
            }
            Err(reason) => {
                tracing::warn!("A captured part can't be read: {reason}");
                unusable = Some(reason);
            }
        }
    }
    let Some(first) = media.first() else {
        return Err(unusable.unwrap_or_else(|| "Nothing was recorded".into()));
    };
    let kind = Finish::new(plan, first);
    let name = match plan.name.trim() {
        "" => "recording",
        name => name,
    };
    report(kind.phase(), Some(0.0));
    let finished = folder.join(format!(
        "finished.{}",
        if kind.file("").ends_with("m4a") {
            "m4a"
        } else {
            "mp4"
        }
    ));
    // Left over from an attempt that was interrupted.
    let _ = std::fs::remove_file(&finished);
    let made = async {
        let start = processing_start(ffmpeg);
        let spec = match usable.as_slice() {
            [only] => start.arg("-i").arg(only),
            several => {
                let list: String = several
                    .iter()
                    .filter_map(|part| Some(part.file_name()?.to_string_lossy().into_owned()))
                    .map(|part| format!("file {part}\n"))
                    .collect();
                tokio::fs::write(
                    folder.join("parts.txt"),
                    format!("ffconcat version 1.0\n{list}"),
                )
                .await
                .map_err(|e| e.to_string())?;
                // With bare names: the concat reader takes its list's path for
                // a URL, so `#` or `?` in a folder name would break it.
                start
                    .args(["-f", "concat", "-i", "parts.txt"])
                    .in_directory(folder)
            }
        };
        let spec = kind.command(spec, &finished, first.frame_rate());
        match control {
            Some(control) => {
                job_process::run(&spec, control, total, false, TRANSFER_TIMEOUT).await?;
            }
            None => {
                let out = process::run(&spec, TRANSFER_TIMEOUT)
                    .await
                    .map_err(|e| e.to_string())?;
                if !out.status.success() {
                    return Err(out.stderr_text());
                }
            }
        }
        report("Verifying output…", None);
        output::verify(ffprobe, &finished, None, kind == Finish::Vertical).await?;
        let made = length(ffprobe, &finished).await.unwrap_or(0.0);
        match total {
            Some(total) if made < total * 0.9 - 2.0 => Err(format!(
                "only {made:.0} s of {total:.0} s could be converted"
            )),
            _ => Ok(()),
        }
    }
    .await;
    match made {
        Ok(()) => output::publish(&finished, &target.join(kind.file(name))),
        Err(reason) => {
            tracing::warn!("The recording is saved as it was captured: {reason}");
            let mut saved = None;
            for (n, part) in usable.iter().enumerate() {
                let file = match usable.len() {
                    1 => format!("{name}.mkv"),
                    _ => format!("{name} part {}.mkv", n + 1),
                };
                let published = output::publish(part, &target.join(file))?;
                tracing::info!("Saved {}", published.display());
                saved.get_or_insert(published);
            }
            saved.ok_or(reason)
        }
    }
}

/// Saves the recordings an earlier run left in `folder`.
pub async fn recover(ffmpeg: &Path, ffprobe: &Path, folder: &Path) -> Vec<PathBuf> {
    let mut saved = Vec::new();
    let jobs: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_dir() && !path.is_symlink())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(JOB_PREFIX))
        })
        .collect();
    for job in jobs {
        let Some((plan, lock)) = abandoned(&job) else {
            continue;
        };
        let parts = footage(&job);
        if parts.is_empty() && !idle_for(&job.join(MARKER), ABANDONED) {
            // May have just been made.
            continue;
        }
        if !parts.is_empty() {
            tracing::info!("Saving an interrupted recording from {}", job.display());
            match finish(ffmpeg, ffprobe, &parts, &plan, None, &job, folder).await {
                Ok(output) => {
                    tracing::info!("Interrupted recording saved: {}", output.display());
                    saved.push(output);
                }
                Err(reason) => {
                    tracing::error!("The recording in {} stays there: {reason}", job.display());
                    continue;
                }
            }
        }
        drop(lock);
        // Only what a recording leaves; anything else keeps the folder.
        for part in parts {
            let _ = std::fs::remove_file(part);
        }
        for name in [MARKER, "parts.txt", "finished.mp4", "finished.m4a"] {
            let _ = std::fs::remove_file(job.join(name));
        }
        let _ = std::fs::remove_dir(&job);
    }
    saved
}

/// Whether nothing has been written to `file` for this long.
fn idle_for(file: &Path, duration: Duration) -> bool {
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|written| SystemTime::now().duration_since(written).ok())
        .is_some_and(|idle| idle >= duration)
}

/// What was being recorded in a job folder nobody is using. The lock keeps
/// another Cliptera from recovering it at the same time.
fn abandoned(job: &Path) -> Option<(Plan, Option<File>)> {
    let marker = job.join(MARKER);
    let Ok(file) = File::options().read(true).write(true).open(&marker) else {
        // Recorded by a version without markers.
        let legacy = job.join("recording.mkv");
        let plan = Plan {
            name: "recovered recording".into(),
            audio_only: false,
            vertical: false,
        };
        return idle_for(&legacy, ABANDONED).then_some((plan, None));
    };
    file.try_lock_exclusive().ok()?;
    let plan: Plan = serde_json::from_reader(&file).ok()?;
    // Encoding can take long and is best asked for again.
    let plan = Plan {
        vertical: false,
        ..plan
    };
    Some((plan, Some(file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            name: "Streamer 2026-12-01".into(),
            audio_only: false,
            vertical: true,
        }
    }

    #[test]
    fn footage_outlives_everything_but_a_cancellation_or_a_saved_file() {
        let dir = tempfile::tempdir().unwrap();
        let start = |bytes: usize| {
            let discard = Arc::new(AtomicBool::new(false));
            let session = Session::new(dir.path(), &plan(), discard.clone()).unwrap();
            let folder = session.folder().to_owned();
            std::fs::write(folder.join("part0001.mkv"), vec![1; bytes]).unwrap();
            (session, folder, discard)
        };
        // A crash, or the app closing.
        let (session, folder, _) = start(50_000);
        assert!(abandoned(&folder).is_none(), "in use");
        drop(session);
        assert!(folder.join("part0001.mkv").exists());
        // A process that another test starts right now has the marker open for
        // an instant, too.
        let (found, _lock) = (0..100)
            .find_map(|_| {
                let found = abandoned(&folder);
                if found.is_none() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                found
            })
            .unwrap();
        assert_eq!(found.name, plan().name);
        assert!(!found.vertical);
        // Cancelled by the user.
        let (session, folder, discard) = start(50_000);
        discard.store(true, Ordering::SeqCst);
        drop(session);
        assert!(!folder.exists());
        // Saved.
        let (session, folder, _) = start(50_000);
        session.done();
        drop(session);
        assert!(!folder.exists());
        // Nothing but a file header.
        let (session, folder, _) = start(100);
        drop(session);
        assert!(!folder.exists());
    }

    #[test]
    fn recovery_leaves_other_folders_and_recordings_in_use_alone() {
        let dir = tempfile::tempdir().unwrap();
        let discard = Arc::new(AtomicBool::new(false));
        let session = Session::new(dir.path(), &plan(), discard).unwrap();
        let part = session.folder().join("part0001.mkv");
        std::fs::write(&part, vec![1; 50_000]).unwrap();
        // Another job, and a fresh capture by an earlier version.
        let other = dir.path().join(".cliptera-job-other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("clip.mp4"), b"x").unwrap();
        let legacy = dir.path().join(".cliptera-job-legacy");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("recording.mkv"), vec![1; 50_000]).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let saved = runtime.block_on(recover(
            Path::new("/no/ffmpeg"),
            Path::new("/no/ffprobe"),
            dir.path(),
        ));
        assert!(saved.is_empty());
        assert!(part.exists() && other.join("clip.mp4").exists());
        assert!(legacy.join("recording.mkv").exists());
    }

    #[test]
    fn a_stream_that_is_over_is_told_from_one_that_dropped() {
        let parse = |json: &str| match parse_input(json.as_bytes()) {
            Ok(input) => format!("{} {:?}", input.url, input.headers),
            Err(Unavailable::Over(_)) => "over".into(),
            Err(Unavailable::Unreachable(_)) => "unreachable".into(),
        };
        assert_eq!(
            parse(
                r#"{"is_live":true,"url":"https://a.b/x.m3u8","http_headers":{"A":"b","C":"d\r\ne"}}"#
            ),
            r#"https://a.b/x.m3u8 "A: b\r\n""#
        );
        assert_eq!(parse(r#"{"is_live":false,"url":"https://a.b/x"}"#), "over");
        assert_eq!(
            parse(r#"{"live_status":"was_live","url":"https://a.b/x"}"#),
            "over"
        );
        assert_eq!(parse(r#"{"is_live":true}"#), "unreachable");
        assert_eq!(parse(r#"{"url":"file:///etc/passwd"}"#), "unreachable");
        // YouTube's live video and audio come apart.
        let apart = parse_input(
            br#"{"is_live":true,"requested_formats":[
                {"url":"https://a.b/v.m3u8","vcodec":"avc1","acodec":"none","http_headers":{"A":"b"}},
                {"url":"https://a.b/a.m3u8","vcodec":"none","acodec":"mp4a"}]}"#,
        )
        .ok()
        .unwrap();
        assert_eq!(apart.url, "https://a.b/v.m3u8");
        assert_eq!(apart.audio.as_deref(), Some("https://a.b/a.m3u8"));
        assert_eq!(apart.headers, "A: b\r\n");
        let youtube = parse_input(
            br#"{"is_live":true,"http_headers":{"User-Agent":"x"},"requested_formats":[
                {"url":"https://manifest.googlevideo.com/v.m3u8","vcodec":"avc1","acodec":"none"},
                {"url":"https://manifest.googlevideo.com/a.m3u8","vcodec":"none","acodec":null}]}"#,
        )
        .ok()
        .unwrap();
        assert_eq!(
            youtube.audio.as_deref(),
            Some("https://manifest.googlevideo.com/a.m3u8")
        );
        assert_eq!(youtube.headers, "");
        assert_eq!(
            parse(r#"{"is_live":true,"requested_formats":[{"url":"file:///x","vcodec":"avc1"}]}"#),
            "unreachable"
        );
        assert!(is_trouble("[in#0/hls @ 0x1] Failed to reload playlist 0"));
        assert!(!is_trouble("[matroska @ 0x1] Non-monotonic DTS"));
    }

    #[test]
    fn plans_choose_the_cheapest_way_to_finish() {
        use crate::domain::media::{AudioStream, VideoStream};
        let mut media = crate::domain::media::tests::bare_media("x.mkv", 1_000);
        media.video = vec![VideoStream {
            index: 0,
            codec: Some("h264".into()),
            codec_long_name: None,
            profile: None,
            width: None,
            height: None,
            pixel_format: None,
            frame_rate: None,
            bit_rate: None,
        }];
        media.audio = vec![AudioStream {
            index: 1,
            codec: Some("aac".into()),
            codec_long_name: None,
            sample_rate: None,
            channels: None,
            channel_layout: None,
            bit_rate: None,
        }];
        let kind = |audio_only, vertical, media: &Media| {
            Finish::new(
                &Plan {
                    name: "n".into(),
                    audio_only,
                    vertical,
                },
                media,
            )
        };
        assert_eq!(kind(false, false, &media), Finish::Remux);
        assert_eq!(kind(false, true, &media), Finish::Vertical);
        assert_eq!(kind(true, true, &media), Finish::AudioCopy);
        media.audio[0].codec = Some("opus".into());
        assert_eq!(kind(true, false, &media), Finish::AudioEncode);
        // A stream without sound can't become a sound file.
        media.audio.clear();
        assert_eq!(kind(true, false, &media), Finish::Remux);
        assert_eq!(Finish::Remux.file("a"), "a.mp4");
        assert_eq!(Finish::Vertical.file("a"), "a_vertical.mp4");
        assert_eq!(Finish::AudioCopy.file("a"), "a.m4a");
    }

    #[test]
    fn the_status_line_counts_over_all_parts() {
        let tally = Tally {
            time: Duration::from_secs(3_590),
            bytes: 1_000_000,
        };
        assert_eq!(
            tally.text(Duration::from_secs(15), 500_000),
            "Recording · 1:00:05 · 1.5 MB"
        );
    }
}
