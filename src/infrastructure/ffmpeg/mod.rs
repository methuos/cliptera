//! FFmpeg integration: builds real clipping commands (direct argument
//! vectors, never a shell string), runs them, parses `-progress` output for
//! a live percentage, supports cancellation, and verifies the result.

mod progress;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::domain::media::Rational;
use crate::domain::{Clip, JobId, Progress, RenderMode, Timecode};
use crate::infrastructure::ffprobe::{parse_output, Ffprobe};
use crate::infrastructure::process::{self, ProcessSpec};
use crate::services::background::{BoxFuture, EventSink, ServiceEvent};
use crate::services::render::{RenderBackend, RenderEvent};

use super::encoder::{Tries, VideoEncoder};
use super::output::{self, OutputWorkspace};
use progress::ProgressLine;

/// Generous safety net against a hung FFmpeg process; not a real limit on
/// clip length.
const RENDER_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
/// Verifying the output only needs the container header.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);
/// An exact clip may still differ by this much: sound is stored in blocks and
/// a cut falls on a whole frame. In seconds.
const EXACT: f64 = 0.25;
/// Keyframes are never further apart than this in a usable video, in seconds.
const LONGEST_LEAD: f64 = 300.0;

#[derive(Debug, Clone)]
pub struct Ffmpeg {
    binary: PathBuf,
}

impl Ffmpeg {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// `ffmpeg -hide_banner -version`, used to verify a configured binary.
    pub fn version_command(&self) -> ProcessSpec {
        ProcessSpec::new(&self.binary).args(["-hide_banner", "-version"])
    }

    /// Builds the clipping command for one concrete encode mode (`Auto`
    /// isn't one; the backend resolves it to a mode before calling this).
    ///
    /// `-ss` before `-i` seeks to (or just before, for stream copy) the cut
    /// point before decoding starts, which is fast; FFmpeg's default
    /// `-accurate_seek` then decodes forward to the exact point when the
    /// stream is re-encoded, so `Accurate` still lands on the right frame.
    /// Video and audio are mapped explicitly (matching what Cliptera reads
    /// with ffprobe); other stream kinds (subtitles, data) are dropped
    /// rather than copied into a mode that can't carry them.
    fn clip_command(
        &self,
        clip: &Clip,
        mode: RenderMode,
        rate: Option<Rational>,
        encoder: &VideoEncoder,
    ) -> ProcessSpec {
        let webm = webm(&clip.output);
        let encoder = if webm || mode != RenderMode::Accurate {
            &VideoEncoder::Processor
        } else {
            encoder
        };
        let spec = ProcessSpec::new(&self.binary)
            .args(encoder.global_args())
            .args([
                "-hide_banner",
                "-y",
                "-nostdin",
                "-loglevel",
                "error",
                "-progress",
                "pipe:1",
                "-nostats",
                "-ss",
                &seconds(clip.range.start()),
            ]);
        let spec = spec
            .arg("-i")
            .arg(&clip.source)
            .args(["-t", &seconds(clip.range.duration())])
            .args(["-map", "0:v:0?", "-map", "0:a:0?"]);
        let spec = match mode {
            RenderMode::StreamCopy | RenderMode::Auto => spec.args(["-c", "copy"]),
            RenderMode::Accurate => {
                let spec = spec.args(output::keep_rate(rate));
                // WebM holds neither H.264 nor AAC.
                if webm {
                    spec.args([
                        "-c:v",
                        "libvpx-vp9",
                        "-crf",
                        "28",
                        "-b:v",
                        "0",
                        "-deadline",
                        "realtime",
                        "-cpu-used",
                        "5",
                        "-row-mt",
                        "1",
                        "-pix_fmt",
                        "yuv420p",
                        "-c:a",
                        "libopus",
                        "-b:a",
                        "160k",
                    ])
                } else {
                    let spec = match encoder.upload() {
                        Some(upload) => spec.args(["-vf", upload]),
                        None => spec,
                    };
                    spec.args(encoder.codec_args())
                        .args(["-c:a", "aac", "-b:a", "192k"])
                }
            }
        };
        spec.args(["-avoid_negative_ts", "make_zero"])
            .arg(&clip.output)
    }
}

/// WebM holds neither H.264 nor AAC; VP9 is encoded on the processor.
fn webm(output: &Path) -> bool {
    output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("webm"))
}

/// Formats a timecode as the fractional-seconds string FFmpeg's `-ss`/`-t`
/// take, with no precision lost (microsecond resolution).
fn seconds(t: Timecode) -> String {
    format!(
        "{}.{:06}",
        t.as_micros() / 1_000_000,
        t.as_micros() % 1_000_000
    )
}

/// [`RenderBackend`] implementation that runs a real `ffmpeg` executable.
#[derive(Debug, Clone, Default)]
pub struct FfmpegRenderer;

impl RenderBackend for FfmpegRenderer {
    fn render(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        job: JobId,
        clip: Clip,
        mode: RenderMode,
        sink: EventSink,
    ) -> BoxFuture<()> {
        let ffmpeg = Ffmpeg::new(ffmpeg.to_path_buf());
        let ffprobe = ffprobe.to_path_buf();
        Box::pin(async move {
            run_job(&ffmpeg, &ffprobe, job, clip, mode, &sink).await;
        })
    }
}

async fn run_job(
    ffmpeg: &Ffmpeg,
    ffprobe: &Path,
    job: JobId,
    clip: Clip,
    mode: RenderMode,
    sink: &EventSink,
) {
    let work = match OutputWorkspace::new(clip.output.parent().unwrap_or(Path::new("."))) {
        Ok(work) => work,
        Err(error) => return fail(job, error, sink),
    };
    let requested = clip.output.clone();
    let mut clip = clip;
    clip.output = work.path(
        requested
            .file_name()
            .unwrap_or_default()
            .to_str()
            .unwrap_or("clip.mp4"),
    );
    sink.send(ServiceEvent::Render(RenderEvent::Started { job }));

    let first = match mode {
        // Exact as it is, or not at all.
        RenderMode::Auto => Attempt::ExactCopy,
        RenderMode::StreamCopy => Attempt::Copy,
        RenderMode::Accurate => Attempt::Encode,
    };
    let mut outcome = run_attempt(ffmpeg, ffprobe, job, &clip, first, sink).await;
    if let (Attempt::ExactCopy, Err(reason)) = (first, &outcome) {
        tracing::info!("The clip can't be copied exactly ({reason}); encoding it");
        outcome = run_attempt(ffmpeg, ffprobe, job, &clip, Attempt::Encode, sink).await;
    }
    match outcome {
        Ok(note) => {
            if let Some(line) = note {
                sink.send(ServiceEvent::Render(RenderEvent::Output { job, line }));
            }
            publish(job, &clip, &work, &requested, sink);
        }
        Err(reason) => fail(job, reason, sink),
    }
}

/// How a clip is made once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    /// Without encoding, wherever the keyframes are.
    Copy,
    /// Without encoding, only if that is where it was asked for.
    ExactCopy,
    Encode,
}

fn publish(job: JobId, clip: &Clip, work: &OutputWorkspace, requested: &Path, sink: &EventSink) {
    match work.publish(&clip.output, requested) {
        Ok(output) => sink.send(ServiceEvent::Render(RenderEvent::Finished { job, output })),
        Err(reason) => fail(job, reason, sink),
    }
}

fn fail(job: JobId, reason: String, sink: &EventSink) {
    sink.send(ServiceEvent::Render(RenderEvent::Failed { job, reason }));
}

/// Runs FFmpeg once and verifies the result; says what is worth knowing about
/// it. On any failure the (possibly partial) output file is removed, so a retry
/// or a later look at the output folder never finds a broken file.
async fn run_attempt(
    ffmpeg: &Ffmpeg,
    ffprobe: &Path,
    job: JobId,
    clip: &Clip,
    attempt: Attempt,
    sink: &EventSink,
) -> Result<Option<String>, String> {
    let mode = match attempt {
        Attempt::Copy | Attempt::ExactCopy => RenderMode::StreamCopy,
        Attempt::Encode => RenderMode::Accurate,
    };
    let rate = output::probe(ffprobe, &clip.source)
        .await
        .ok()
        .and_then(|media| media.frame_rate());
    let once = async |encoder: &VideoEncoder| {
        let result = match render_once(ffmpeg, rate, job, clip, mode, encoder, sink).await {
            Ok(()) => measure_output(ffprobe, clip).await.and_then(|length| {
                let frame = rate.map_or(0.0, |rate| 1.0 / rate.as_f64());
                judge(length, clip.range.duration().as_secs_f64(), attempt, frame)
            }),
            Err(err) => Err(err),
        };
        if result.is_err() {
            let _ = tokio::fs::remove_file(&clip.output).await;
        }
        result
    };
    if mode == RenderMode::Accurate && !webm(&clip.output) {
        let mut tries = Tries::start(ffmpeg.binary()).await;
        loop {
            let made = once(tries.encoder()).await;
            if !tries.again(&made) {
                break made;
            }
        }
    } else {
        once(&VideoEncoder::Processor).await
    }
}

/// Whether a clip of `length` seconds is what was asked for, and what to tell
/// about it if it isn't quite.
fn judge(length: f64, wanted: f64, attempt: Attempt, frame: f64) -> Result<Option<String>, String> {
    let extra = length - wanted;
    if extra.abs() <= EXACT + 1.5 * frame {
        return Ok(None);
    }
    if attempt == Attempt::ExactCopy {
        return Err(format!("it would be {:.1} s off", extra.abs()));
    }
    if extra > 0.0 && attempt == Attempt::Copy && extra <= LONGEST_LEAD {
        return Ok(Some(format!(
            "Fast Copy cuts only at keyframes, so the clip starts {extra:.1} s early. \
             Choose Auto for an exact cut."
        )));
    }
    // The end of a file, or a gap in a recording. What is there is worth
    // keeping.
    if extra < 0.0 && -extra <= f64::max(1.5, wanted * 0.1) {
        return Ok(Some(format!(
            "The clip is {:.1} s shorter than selected: the source has no more there.",
            -extra
        )));
    }
    Err(format!(
        "the output is {length:.1} s long, expected {wanted:.1} s"
    ))
}

async fn render_once(
    ffmpeg: &Ffmpeg,
    rate: Option<Rational>,
    job: JobId,
    clip: &Clip,
    mode: RenderMode,
    encoder: &VideoEncoder,
    sink: &EventSink,
) -> Result<(), String> {
    let spec = ffmpeg.clip_command(clip, mode, rate, encoder);
    tracing::debug!(command = %spec.display(), "Running FFmpeg");
    let total_micros = clip.range.duration().as_micros();

    let outcome = tokio::time::timeout(RENDER_TIMEOUT, async {
        let mut command = Command::from(spec.to_command());
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|err| format!("could not start FFmpeg: {err}"))?;
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");

        let progress_task = read_progress(stdout, total_micros, job, sink);
        let stderr_task = read_all_lines(stderr);
        let (_, stderr_lines, status) = tokio::join!(progress_task, stderr_task, child.wait());
        let status = status.map_err(|err| format!("FFmpeg exited abnormally: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            let detail = stderr_lines.join(" | ");
            Err(if detail.is_empty() {
                format!("FFmpeg failed ({})", exit_label(status.code()))
            } else {
                format!("FFmpeg failed ({}): {detail}", exit_label(status.code()))
            })
        }
    })
    .await;

    match outcome {
        Ok(result) => result,
        Err(_) => Err(format!(
            "FFmpeg did not finish within {} s and was stopped",
            RENDER_TIMEOUT.as_secs()
        )),
    }
}

fn exit_label(code: Option<i32>) -> String {
    code.map_or_else(
        || "terminated by signal".to_owned(),
        |c| format!("exit code {c}"),
    )
}

/// Reads FFmpeg's `-progress pipe:1` key=value lines, sending a
/// [`RenderEvent::Progress`] each time a new position is reported.
async fn read_progress(
    stdout: impl tokio::io::AsyncRead + Unpin,
    total_micros: u64,
    job: JobId,
    sink: &EventSink,
) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            _ => break,
        };
        if let Some(position) = ProgressLine::parse(&line) {
            if total_micros > 0 {
                let fraction = (position as f64 / total_micros as f64) as f32;
                sink.send(ServiceEvent::Render(RenderEvent::Progress {
                    job,
                    progress: Progress::new(fraction),
                }));
            }
        }
    }
}

async fn read_all_lines(reader: impl tokio::io::AsyncRead + Unpin) -> Vec<String> {
    let mut lines = BufReader::new(reader).lines();
    let mut out = std::collections::VecDeque::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if !line.trim().is_empty() {
            if out.len() == 30 {
                out.pop_front();
            }
            out.push_back(line);
        }
    }
    out.into_iter().collect()
}

/// Length of the finished clip in seconds.
async fn measure_output(ffprobe: &Path, clip: &Clip) -> Result<f64, String> {
    let metadata = tokio::fs::metadata(&clip.output)
        .await
        .map_err(|err| format!("no output file was produced: {err}"))?;
    if metadata.len() == 0 {
        return Err("the output file is empty".into());
    }

    let spec = Ffprobe::new(ffprobe.to_path_buf()).inspect_command(&clip.output);
    let output = process::run(&spec, VERIFY_TIMEOUT)
        .await
        .map_err(|err| format!("could not verify the output: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "could not verify the output: ffprobe failed: {}",
            output.stderr_text()
        ));
    }
    let media = parse_output(&output.stdout, &clip.output)
        .map_err(|err| format!("could not verify the output: {err}"))?;
    media
        .duration
        .map(|duration| duration.as_secs_f64())
        .ok_or_else(|| "the output's duration couldn't be read".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::time::TimeRange;

    fn clip() -> Clip {
        Clip {
            source: PathBuf::from("in.mp4"),
            range: TimeRange::new(Timecode::from_millis(1_500), Timecode::from_millis(4_000))
                .unwrap(),
            output: PathBuf::from("out.mp4"),
        }
    }

    #[tokio::test]
    async fn failed_render_diagnostics_keep_only_the_recent_lines() {
        let text = (0..1000)
            .map(|n| format!("error {n}\n"))
            .collect::<String>();
        let lines = read_all_lines(text.as_bytes()).await;
        assert_eq!(lines.len(), 30);
        assert_eq!(lines.first().unwrap(), "error 970");
        assert_eq!(lines.last().unwrap(), "error 999");
    }

    #[test]
    fn copies_are_kept_unless_an_exact_clip_was_asked_for() {
        let frame = 1.0 / 30.0;
        for attempt in [Attempt::Copy, Attempt::ExactCopy, Attempt::Encode] {
            assert_eq!(judge(10.2, 10.0, attempt, frame), Ok(None));
        }
        // The keyframe before the start is 3.5 s away.
        let note = judge(13.5, 10.0, Attempt::Copy, frame).unwrap().unwrap();
        assert!(note.contains("3.5 s early"), "{note}");
        assert!(judge(13.5, 10.0, Attempt::ExactCopy, frame).is_err());
        assert!(judge(13.5, 10.0, Attempt::Encode, frame).is_err());
        assert!(judge(400.0, 10.0, Attempt::Copy, frame).is_err());
        // The source ends a little before the selection does.
        for attempt in [Attempt::Copy, Attempt::Encode] {
            let note = judge(58.0, 60.0, attempt, frame).unwrap().unwrap();
            assert!(note.contains("2.0 s shorter"), "{note}");
            assert!(judge(20.0, 60.0, attempt, frame).is_err());
        }
        // One frame of a very slow video is long.
        assert_eq!(judge(11.4, 10.0, Attempt::Encode, 1.0), Ok(None));
    }

    #[test]
    fn webm_is_encoded_with_codecs_it_can_hold() {
        let ffmpeg = Ffmpeg::new(PathBuf::from("/usr/bin/ffmpeg"));
        let clip = Clip {
            output: PathBuf::from("out.WebM"),
            ..clip()
        };
        // Not even where the card encodes H.264.
        let spec = ffmpeg.clip_command(&clip, RenderMode::Accurate, None, &VideoEncoder::Nvenc);
        assert!(spec.args.iter().any(|a| a == "libvpx-vp9"));
        assert!(!spec
            .args
            .iter()
            .any(|a| a == "libx264" || a == "aac" || a == "h264_nvenc"));
    }

    #[test]
    fn seconds_keep_microsecond_precision() {
        assert_eq!(seconds(Timecode::from_micros(1_500_250)), "1.500250");
        assert_eq!(seconds(Timecode::ZERO), "0.000000");
    }

    #[test]
    fn stream_copy_never_re_encodes() {
        let ffmpeg = Ffmpeg::new(PathBuf::from("/usr/bin/ffmpeg"));
        let vaapi = VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128"));
        let spec = ffmpeg.clip_command(&clip(), RenderMode::StreamCopy, None, &vaapi);
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"copy".to_owned()));
        assert!(!args.iter().any(|a| a == "libx264" || a.contains("vaapi")));
        // The clip's own paths are passed as single, unmodified arguments.
        assert!(args.iter().any(|a| a == "in.mp4"));
        assert!(args.iter().any(|a| a == "out.mp4"));
        assert!(args.contains(&"1.500000".to_owned()));
        assert!(args.contains(&"2.500000".to_owned()));
    }

    #[test]
    fn accurate_mode_re_encodes_video_and_audio() {
        let ffmpeg = Ffmpeg::new(PathBuf::from("/usr/bin/ffmpeg"));
        let rate = Rational::new(60, 1);
        let spec = ffmpeg.clip_command(
            &clip(),
            RenderMode::Accurate,
            rate,
            &VideoEncoder::Processor,
        );
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"libx264".to_owned()));
        assert!(args.contains(&"aac".to_owned()));
        assert!(args.windows(2).any(|a| a == ["-r", "60/1"]));
    }

    #[test]
    fn the_card_encodes_at_the_same_frame_rate() {
        let ffmpeg = Ffmpeg::new(PathBuf::from("/usr/bin/ffmpeg"));
        let rate = Rational::new(60, 1);
        let args = |encoder: &VideoEncoder| -> Vec<String> {
            let spec = ffmpeg.clip_command(&clip(), RenderMode::Accurate, rate, encoder);
            spec.args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let nvenc = args(&VideoEncoder::Nvenc);
        assert!(nvenc.contains(&"h264_nvenc".to_owned()));
        assert!(!nvenc.contains(&"libx264".to_owned()));
        assert!(nvenc.windows(2).any(|a| a == ["-r", "60/1"]));
        let vaapi = args(&VideoEncoder::Vaapi(PathBuf::from("/dev/dri/renderD128")));
        let input = vaapi.iter().position(|a| a == "-i").unwrap();
        let device = vaapi.iter().position(|a| a == "-vaapi_device").unwrap();
        assert!(device < input, "{vaapi:?}");
        assert!(vaapi
            .windows(2)
            .any(|a| a == ["-vf", "format=nv12,hwupload"]));
        assert!(vaapi.windows(2).any(|a| a == ["-r", "60/1"]));
    }
}
