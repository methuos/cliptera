//! yt-dlp integration: inspects online video URLs without downloading.

mod broadcast;
mod json;
pub(crate) mod outline;
mod preview;
pub mod record;
pub mod section;
mod small;
mod stamps;
mod tiktok;
mod youtube_live;

use std::path::{Path, PathBuf};
use std::time::Duration;

pub use json::{classify_error, parse_info};

use super::{
    cutout::{self, Footage},
    encoder::{Tries, VideoEncoder},
    job_process,
    output::{self, OutputWorkspace},
};
use crate::domain::media::Rational;
use crate::domain::source::{RemoteMediaInfo, SourcePlatform, SourceUrl};
use crate::domain::studio::Masks;
use crate::domain::{Anchor, BroadcastInfo, StudioComposition, Timecode};
use crate::infrastructure::process::{self, ProcessError, ProcessSpec};
use crate::services::background::BoxFuture;
use crate::services::operation::{CachedCut, OperationControl};
use crate::services::playback::CopySource;
use crate::services::source::{
    BroadcastClipRequest, CopyReady, OnlineClipRequest, OnlineOperationKind, OnlineSourceBackend,
    OnlineTransferRequest, SavedFile, SourceError,
};

/// How long an inspection may take before yt-dlp is killed. It needs the
/// network, and some extractors make several requests.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(90);

/// Per-connection timeout passed to yt-dlp, so a dead host fails fast.
const SOCKET_TIMEOUT_SECS: &str = "20";
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, Clone)]
pub struct YtDlp {
    binary: PathBuf,
}

/// What a download reports, read by [`job_process`].
const PROGRESS: &str =
    "download:CLIPTERA_PROGRESS:%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s";

/// How it writes the names of files. Left to itself, on Windows it takes an
/// encoding that lacks most of the world's letters, and leaves them out.
const ENCODING: &str = "utf-8";

/// Starts `tool`, which is yt-dlp. The one conda-forge has for Windows is a
/// small program that only starts Python, and passes everything on in the
/// system's code page: a folder named in letters it lacks becomes another
/// one. Python knows them all, so it is started without that program.
pub(crate) fn program(tool: &Path) -> ProcessSpec {
    let script = tool.with_file_name("yt-dlp-script.py");
    let python = tool.ancestors().nth(2).map(|env| env.join("python.exe"));
    match python {
        Some(python) if python.is_file() && script.is_file() => {
            ProcessSpec::new(python).arg(script)
        }
        _ => ProcessSpec::new(tool),
    }
}

impl YtDlp {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// ```text
    /// yt-dlp --ignore-config --dump-single-json --skip-download
    ///        --no-playlist --flat-playlist --no-warnings --no-progress
    ///        --socket-timeout 20 -- <url>
    /// ```
    ///
    /// * `--dump-single-json --skip-download` prints the info dict as one
    ///   JSON document and downloads nothing.
    /// * `--ignore-config` keeps a user's yt-dlp config (output templates,
    ///   `--print`, …) from changing the machine-readable output.
    /// * `--no-playlist` inspects just the video when a link carries a
    ///   playlist. `--flat-playlist` keeps a pure playlist or channel link
    ///   from resolving every entry; it's then reported as not a video.
    /// * `--` ends option parsing, so the URL is never read as an option.
    pub fn inspect_command(&self, url: &str) -> ProcessSpec {
        program(&self.binary)
            .args([
                "--ignore-config",
                "--dump-single-json",
                "--skip-download",
                "--no-playlist",
                "--flat-playlist",
                "--no-warnings",
                "--no-progress",
                "--socket-timeout",
                SOCKET_TIMEOUT_SECS,
                "--",
            ])
            .arg(url)
    }

    /// `yt-dlp --version`, used to verify the binary runs.
    pub fn version_command(&self) -> ProcessSpec {
        program(&self.binary).args(["--ignore-config", "--version"])
    }

    pub fn transfer_command(&self, url: &str, request: &OnlineTransferRequest) -> ProcessSpec {
        let mut spec = program(&self.binary)
            .args([
                "--ignore-config",
                "--no-playlist",
                "--newline",
                "--progress",
                "--progress-delta",
                "0.5",
                "--progress-template",
                PROGRESS,
                "--progress-template",
                "postprocess:CLIPTERA_PHASE:processing",
                "--no-warnings",
                "--encoding",
                ENCODING,
                // Streams come in many small pieces.
                "--concurrent-fragments",
                "4",
                "--print",
                "after_move:filepath",
                "-P",
            ])
            .arg(&request.output_dir)
            .args(["-o", "%(title).150B [%(id)s].%(ext)s"]);

        if request.audio_only {
            spec = spec.args(["-f", "bestaudio/best", "-x", "--audio-format", "m4a"]);
        } else {
            // Always make the requested quality explicit. When yt-dlp needs
            // separate video/audio formats it merges them to MP4 through
            // FFmpeg instead of leaving quality selection ambiguous.
            if let Some(format) = request.quality.yt_dlp_format() {
                spec = spec.args(["-f", format]);
            }
            spec = spec.args(["--merge-output-format", "mp4"]);
        }

        if request.kind == OnlineOperationKind::Record {
            // MPEG-TS fragments are resilient to interruption while a live
            // recording is in progress.
            spec = spec.arg("--hls-use-mpegts");
        }

        if let Some(ffmpeg) = &request.ffmpeg {
            spec = spec.arg("--ffmpeg-location").arg(ffmpeg);
        }
        spec.arg("--").arg(url)
    }

    pub fn clip_command(
        &self,
        url: &str,
        request: &OnlineClipRequest,
        way: &section::Way,
    ) -> ProcessSpec {
        let section = format!(
            "*{}-{}",
            request.range.start().to_hms_millis(),
            request.range.end().to_hms_millis()
        );
        let container = request
            .output
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("mp4");

        let mut spec = program(&self.binary)
            .args([
                "--ignore-config",
                "--no-playlist",
                "--newline",
                "--progress",
                "--progress-delta",
                "0.5",
                "--progress-template",
                PROGRESS,
                "--progress-template",
                "postprocess:CLIPTERA_PHASE:processing",
                "--no-warnings",
                "--encoding",
                ENCODING,
                "--force-overwrites",
                "--download-sections",
            ])
            .arg(section)
            .arg("--force-keyframes-at-cuts")
            .args(["--print", "after_move:filepath"]);

        if let Some(ffmpeg) = &request.ffmpeg {
            spec = spec.arg("--ffmpeg-location").arg(ffmpeg);
        }
        if let Some(format) = request.quality.yt_dlp_format() {
            spec = spec.args(["-f", format]);
        }
        spec = way.apply(spec, &request.output, request.studio.is_some());
        spec = spec
            .arg("--merge-output-format")
            .arg(container)
            .arg("--remux-video")
            .arg(container)
            .arg("-o")
            .arg(&request.output)
            .arg("--")
            .arg(url);
        spec
    }
}

/// [`OnlineSourceBackend`] that runs a real yt-dlp executable.
#[derive(Debug, Clone)]
pub struct YtDlpBackend {
    timeout: Duration,
}

impl YtDlpBackend {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl Default for YtDlpBackend {
    fn default() -> Self {
        Self::new(DEFAULT_TIMEOUT)
    }
}

/// YouTube refuses the pieces of a live stream asked for with the browser
/// headers yt-dlp gives (400 Bad Request); asked for plainly, they come.
fn refuses_headers(media: &str) -> bool {
    url::Url::parse(media)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| host.ends_with(".googlevideo.com"))
        })
        .unwrap_or(false)
}

impl OnlineSourceBackend for YtDlpBackend {
    fn resolve_preview(
        &self,
        tool: &Path,
        url: &SourceUrl,
        quality: crate::domain::VideoQuality,
        live: bool,
    ) -> BoxFuture<Result<crate::services::playback::PreviewMedia, SourceError>> {
        let format = if live {
            quality.mpv_live_format()
        } else {
            quality.mpv_vod_format()
        };
        let spec = program(tool).args([
            "--ignore-config",
            "--dump-single-json",
            "--skip-download",
            "--no-playlist",
            "--no-warnings",
            "--no-progress",
            "--socket-timeout",
            SOCKET_TIMEOUT_SECS,
            "--format",
            format,
            "--",
        ]);
        let url = url.clone();
        let timeout = self.timeout;
        Box::pin(async move {
            let spec = spec.arg(tiktok::target(&url).await?);
            let output = process::run(&spec, timeout).await.map_err(|e| match e {
                ProcessError::TimedOut { timeout, .. } => SourceError::TimedOut(timeout.as_secs()),
                other => SourceError::Launch(other.to_string()),
            })?;
            if !output.status.success() {
                return Err(classify_error(&output.stderr_text(), output.status.code()));
            }
            let mut media = preview::parse(&output.stdout)?;
            if media.whole_playlist {
                match youtube_live::relay(&media.video_url, media.audio_url.as_deref()).await {
                    Ok((video, audio)) => {
                        media.video_url = video;
                        media.audio_url = audio;
                    }
                    Err(reason) => {
                        tracing::warn!("YouTube live stream played as YouTube gives it: {reason}")
                    }
                }
            }
            Ok(media)
        })
    }

    fn copy_small(
        &self,
        tool: &Path,
        from: CopySource,
        ready: CopyReady,
    ) -> BoxFuture<Result<(), SourceError>> {
        let tool = tool.to_owned();
        Box::pin(async move { small::copy(&tool, &from, &ready).await })
    }

    fn find_broadcast(
        &self,
        tool: &Path,
        url: &SourceUrl,
        quality: crate::domain::VideoQuality,
    ) -> BoxFuture<Result<BroadcastInfo, SourceError>> {
        Box::pin(broadcast::find(
            tool.to_owned(),
            url.clone(),
            quality,
            self.timeout,
        ))
    }

    fn refresh_broadcast(&self, id: u64) -> BoxFuture<Result<BroadcastInfo, SourceError>> {
        Box::pin(broadcast::refresh(id))
    }

    fn watch_broadcast(
        &self,
        id: u64,
        at: Timecode,
    ) -> BoxFuture<Result<(crate::services::playback::PreviewMedia, Anchor), SourceError>> {
        Box::pin(broadcast::watch(id, at))
    }

    fn clip_broadcast(
        &self,
        id: u64,
        request: BroadcastClipRequest,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        Box::pin(async move {
            broadcast::clip(id, request, &control)
                .await
                .map_err(SourceError::Transfer)
        })
    }

    fn inspect(
        &self,
        tool: &Path,
        url: &SourceUrl,
    ) -> BoxFuture<Result<RemoteMediaInfo, SourceError>> {
        let yt_dlp = YtDlp::new(tool.to_path_buf());
        let url = url.clone();
        let timeout = self.timeout;
        Box::pin(async move {
            let spec = yt_dlp.inspect_command(&tiktok::target(&url).await?);
            tracing::info!("Inspecting source with yt-dlp");
            tracing::debug!(command = %spec.display(), "Running yt-dlp");
            let result = run_inspection(&spec, timeout).await;
            match &result {
                Ok(_) => tracing::debug!("yt-dlp finished"),
                Err(err) => tracing::error!("{err}"),
            }
            result
        })
    }

    fn transfer(
        &self,
        tool: &Path,
        url: &SourceUrl,
        request: OnlineTransferRequest,
        control: OperationControl,
    ) -> BoxFuture<Result<SavedFile, SourceError>> {
        let tool = tool.to_owned();
        let url = url.clone();
        Box::pin(async move {
            transfer(&tool, &url, request, &control)
                .await
                .map_err(SourceError::Transfer)
        })
    }
    fn recover(&self, ffmpeg: &Path, ffprobe: &Path, folder: PathBuf) -> BoxFuture<Vec<PathBuf>> {
        let (ffmpeg, ffprobe) = (ffmpeg.to_owned(), ffprobe.to_owned());
        Box::pin(async move { record::recover(&ffmpeg, &ffprobe, &folder).await })
    }
    fn clip(
        &self,
        tool: &Path,
        url: &SourceUrl,
        mut request: OnlineClipRequest,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        let tool = tool.to_owned();
        let url = url.clone();
        Box::pin(async move {
            let work = OutputWorkspace::new(request.output.parent().unwrap_or(Path::new(".")))
                .map_err(SourceError::Transfer)?;
            let target = request.output.clone();
            request.output = work.path(
                target
                    .file_name()
                    .unwrap_or_default()
                    .to_str()
                    .unwrap_or("clip.mp4"),
            );
            control.report("Downloading selected range…", None);
            let ffmpeg = request.ffmpeg.clone().unwrap_or_else(|| "ffmpeg".into());
            let tries = Tries::start(&ffmpeg).await;
            let ways = section::Way::all(
                tries.encoder(),
                tries.falls_back(),
                url.platform() == SourcePlatform::YouTube,
                &request.output,
            );
            make_section(&YtDlp::new(tool), &url, &request, &ways, &control)
                .await
                .map_err(SourceError::Transfer)?;
            control.report("Verifying clip…", None);
            output::verify(
                &request.ffprobe,
                &request.output,
                Some(request.range.duration()),
                false,
            )
            .await
            .map_err(SourceError::Transfer)?;
            if let Some(studio) = request.studio {
                let mut control = control;
                control.expected_duration = Some(request.range.duration());
                return export_cached(
                    &ffmpeg,
                    &request.ffprobe,
                    request.output,
                    target,
                    Shape::Studio(studio),
                    &control,
                )
                .await
                .map_err(SourceError::Transfer);
            }
            work.publish(&request.output, &target)
                .map_err(SourceError::Transfer)
        })
    }
    fn finalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        exact: bool,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        let (ffmpeg, ffprobe) = (ffmpeg.to_owned(), ffprobe.to_owned());
        let shape = if exact { Shape::Exact } else { Shape::Copied };
        Box::pin(async move {
            export_cached(&ffmpeg, &ffprobe, input, output, shape, &control)
                .await
                .map_err(SourceError::Transfer)
        })
    }
    fn verticalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        let (ffmpeg, ffprobe) = (ffmpeg.to_owned(), ffprobe.to_owned());
        Box::pin(async move {
            export_cached(&ffmpeg, &ffprobe, input, output, Shape::Vertical, &control)
                .await
                .map_err(SourceError::Transfer)
        })
    }
    fn studio_verticalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        studio: StudioComposition,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        let (ffmpeg, ffprobe) = (ffmpeg.to_owned(), ffprobe.to_owned());
        Box::pin(async move {
            export_cached(
                &ffmpeg,
                &ffprobe,
                input,
                output,
                Shape::Studio(studio),
                &control,
            )
            .await
            .map_err(SourceError::Transfer)
        })
    }
}
/// Has yt-dlp make the clip, in the first of `ways` that works.
async fn make_section(
    tool: &YtDlp,
    url: &SourceUrl,
    request: &OnlineClipRequest,
    ways: &[section::Way],
    control: &OperationControl,
) -> Result<(), String> {
    let mut ways = ways.iter().peekable();
    while let Some(way) = ways.next() {
        let spec = tool.clip_command(url.as_str(), request, way);
        match job_process::run(&spec, control, None, false, TRANSFER_TIMEOUT).await {
            Ok(_) => {
                tracing::info!("The clip was encoded on {}", way.describe());
                return Ok(());
            }
            // The card isn't given up for good, as `Tries` would: a site that
            // stopped answering looks the same from here.
            Err(error) if ways.peek().is_some() && section::another_may_work(&error) => {
                tracing::warn!("Encoding the clip on {} failed: {error}", way.describe());
            }
            Err(error) => return Err(error),
        }
    }
    Err("There is no way to encode the clip".into())
}

async fn transfer(
    tool: &Path,
    url: &SourceUrl,
    mut request: OnlineTransferRequest,
    control: &OperationControl,
) -> Result<SavedFile, String> {
    let ffmpeg = request
        .ffmpeg
        .clone()
        .ok_or("FFmpeg is required for downloads and recording")?;
    if request.kind == OnlineOperationKind::Record {
        let patience = record::Patience::default();
        let path = record::record(tool, url, &request, &ffmpeg, control, patience).await?;
        return Ok(SavedFile {
            path,
            silent: false,
        });
    }
    let target_dir = request.output_dir.clone();
    let work = OutputWorkspace::new(&target_dir)?;
    request.output_dir = work.directory.path().to_owned();
    control.report("Downloading…", None);
    let spec = YtDlp::new(tool.to_owned()).transfer_command(url.as_str(), &request);
    let lines = job_process::run(&spec, control, None, false, TRANSFER_TIMEOUT).await?;
    let staged = lines
        .iter()
        .rev()
        .find(|line| Path::new(line).is_file())
        .map(PathBuf::from)
        .ok_or("Downloader did not produce a readable file")?;
    if !staged.starts_with(work.directory.path()) {
        return Err("Downloader reported an output outside its job folder".into());
    }
    control.report("Verifying captured media…", None);
    let media = output::verify(&request.ffprobe, &staged, None, false).await?;
    // Some sites send a video with no sound at all, as Instagram does some
    // posts; yt-dlp then saves the picture alone.
    let silent = media.has_video() && !media.has_audio();
    if silent {
        tracing::warn!("The site sent this video without sound");
    }
    let needs_encode = request.vertical && !request.audio_only;
    let (final_path, name) = if needs_encode {
        // Named after the video, as every other download is.
        let stem = staged.file_stem().unwrap_or_default().to_string_lossy();
        let name = format!("{stem}_vertical.mp4");
        let transformed = work.path("vertical.mp4");
        control.report("Converting to 9:16…", None);
        let mut tries = Tries::start(&ffmpeg).await;
        loop {
            let spec = video_options(
                processing_command(&ffmpeg, &staged),
                None,
                true,
                media.frame_rate(),
                tries.encoder(),
            )
            .arg(&transformed);
            // What a failed try left; FFmpeg never overwrites here.
            let _ = tokio::fs::remove_file(&transformed).await;
            let made = job_process::run(
                &spec,
                control,
                media.duration.map(|d| d.as_secs_f64()),
                false,
                TRANSFER_TIMEOUT,
            )
            .await;
            if !tries.again(&made) {
                break made;
            }
        }?;
        (transformed, name)
    } else {
        let name = staged
            .file_name()
            .ok_or("Missing output file name")?
            .to_string_lossy()
            .into_owned();
        (staged, name)
    };
    control.report("Verifying output…", None);
    output::verify(&request.ffprobe, &final_path, media.duration, needs_encode).await?;
    let path = work.publish(&final_path, &target_dir.join(name))?;
    Ok(SavedFile { path, silent })
}

fn processing_command(ffmpeg: &Path, input: &Path) -> ProcessSpec {
    processing_start(ffmpeg).arg("-i").arg(input)
}
fn processing_start(ffmpeg: &Path) -> ProcessSpec {
    ProcessSpec::new(ffmpeg).in_background().args([
        "-hide_banner",
        "-n",
        "-nostdin",
        "-loglevel",
        "error",
        "-stats_period",
        "0.5",
        "-progress",
        "pipe:1",
    ])
}
/// A cut begins this long before its first frame, whose time is rounded on
/// its way to FFmpeg.
const BEFORE_FRAME: f64 = 0.001;
/// The slowest video's frames are shown no longer than this.
const LONGEST_FRAME: f64 = 0.25;

/// Where the selection starts in a copied cache file and how long it is, in
/// seconds. `None` when
/// the copy already is the selection or its start is unknown.
async fn exact_cut(
    ffprobe: &Path,
    input: &Path,
    copied: Timecode,
    expected: Timecode,
    cut: Option<CachedCut>,
) -> Option<(f64, f64)> {
    let copied = copied.as_secs_f64();
    let expected = expected.as_secs_f64();
    let unknown = |why: &str| {
        if copied - expected > 0.5 {
            tracing::warn!("Saving {:.1}s more than selected: {why}", copied - expected);
        }
        None
    };
    let Some(cut) = cut else {
        return unknown("the player did not report where its copy starts");
    };
    if cut.of_file {
        return Some((cut.lead.as_secs_f64(), expected));
    }
    // mpv announces the last frame's time, a little before the real end. More
    // than that and it copied something else than it announced.
    if (copied - cut.copied.as_secs_f64()).abs() > 1.0 {
        return unknown("the copy differs from what the player announced");
    }
    let Some(video) = video_start(ffprobe, input).await else {
        return unknown("the copy's first frame could not be read");
    };
    let start = video + cut.lead.as_secs_f64();
    if start + expected > copied + 0.5 {
        return unknown("the copy ends before the selection");
    }
    // On a frame, if one starts there as it should.
    let on_frame = async {
        let (_, file) = start_times(ffprobe, input).await?;
        let frame = first_frame(ffprobe, input.as_os_str(), start + file).await? - file;
        // Its end stays where it was chosen.
        let length = expected - (frame - start);
        (frame - start < LONGEST_FRAME && length > 0.0)
            .then_some(((frame - BEFORE_FRAME).max(0.0), length))
    };
    Some(on_frame.await.unwrap_or((start, expected)))
}

/// When the first frame at or after `from` is shown, by `input`'s own times:
/// cut between two frames, FFmpeg would show the first one twice. `input` is
/// read whole, so it is a short file or a piece of a stream.
async fn first_frame(ffprobe: &Path, input: &std::ffi::OsStr, from: f64) -> Option<f64> {
    let spec = ProcessSpec::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"])
        .args(["-show_entries", "packet=pts_time", "-i"])
        .arg(input);
    let output = process::run(&spec, Duration::from_secs(90)).await.ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse::<f64>().ok())
        .filter(|time| *time >= from - BEFORE_FRAME)
        .min_by(f64::total_cmp)
}

/// Seconds from the start of a file to its first video frame.
async fn video_start(ffprobe: &Path, input: &Path) -> Option<f64> {
    let (video, file) = start_times(ffprobe, input).await?;
    Some((video - file).max(0.0))
}

/// When a file's video starts, and the file itself.
async fn start_times(ffprobe: &Path, input: &Path) -> Option<(f64, f64)> {
    let spec = ProcessSpec::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-of", "json"])
        .args(["-show_entries", "stream=start_time:format=start_time", "-i"])
        .arg(input);
    let output = process::run(&spec, Duration::from_secs(30)).await.ok()?;
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let time = |value: &serde_json::Value| value["start_time"].as_str()?.parse::<f64>().ok();
    Some((time(&json["streams"][0])?, time(&json["format"])?))
}

/// `studio` lays out the 9:16 frame: webcams and gameplay, with the masks of
/// those shown without their background.
fn video_options(
    mut spec: ProcessSpec,
    studio: Option<(&StudioComposition, Option<&Masks>)>,
    vertical: bool,
    rate: Option<Rational>,
    encoder: &VideoEncoder,
) -> ProcessSpec {
    spec = spec.args(encoder.global_args());
    if let Some((studio, masks)) = studio {
        let mut graph = studio.filter_with("0:v", "v", masks);
        let video = encoder.finish_graph(&mut graph);
        spec = spec
            .arg("-filter_complex")
            .arg(graph)
            .args(["-map", video, "-map", "0:a:0?"]);
    } else {
        spec = spec.args(["-map", "0:v:0?", "-map", "0:a:0?"]);
        let chain = encoder.finish_chain(if vertical {
            "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,setsar=1"
        } else {
            ""
        });
        if !chain.is_empty() {
            spec = spec.args(["-vf", &chain]);
        }
    }
    spec.args(output::keep_rate(rate))
        .args(encoder.codec_args())
        .args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"])
}
/// What becomes of footage copied from the player.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// As it is, from keyframe to keyframe.
    Copied,
    /// Cut at the frames selected, which takes encoding it, as the rest do.
    Exact,
    /// Its middle, in 9:16.
    Vertical,
    /// 9:16 as laid out: webcams and gameplay.
    Studio(StudioComposition),
}
pub async fn export_cached(
    ffmpeg: &Path,
    ffprobe: &Path,
    input: PathBuf,
    target: PathBuf,
    shape: Shape,
    control: &OperationControl,
) -> Result<PathBuf, String> {
    let encoded = shape != Shape::Copied;
    let vertical = matches!(shape, Shape::Vertical | Shape::Studio(_));
    let studio = match &shape {
        Shape::Studio(studio) => Some(studio),
        _ => None,
    };
    let work = OutputWorkspace::new(target.parent().unwrap_or(Path::new(".")))?;
    control.report("Verifying cached clip…", None);
    let media = output::verify(ffprobe, &input, None, false).await?;
    let copied = media.duration.unwrap_or(Timecode::ZERO);
    // A copy reaches from keyframe to keyframe, so it may be longer than the
    // selection but not shorter.
    if let Some(expected) = control.expected_duration {
        if copied.as_micros() + 1_500_000 < expected.as_micros() {
            return Err(format!(
                "The stream's cache held only {copied} of the selected {expected}"
            ));
        }
    }
    let trim = match control.expected_duration {
        Some(expected) if encoded => exact_cut(ffprobe, &input, copied, expected, control.cut)
            .await
            .and_then(|(start, length)| Some((start, Timecode::from_secs_f64(length).ok()?))),
        _ => None,
    };
    let result = trim.map_or(media.duration, |(_, expected)| Some(expected));
    let path = work.path(
        target
            .file_name()
            .unwrap_or_default()
            .to_str()
            .unwrap_or("clip.mp4"),
    );
    let (masks, people) = match studio.filter(|studio| studio.layout.cuts_out()) {
        Some(studio) => {
            let footage = Footage {
                ffmpeg,
                input: &input,
                part: trim.map(|(start, length)| (start, length.as_secs_f64())),
                length: result.map(|d| d.as_secs_f64()),
                resolution: media.resolution(),
                rate: media.frame_rate().unwrap_or(Rational {
                    numerator: 30,
                    denominator: 1,
                }),
            };
            control.report("Removing the background", None);
            let folder = work.directory.path();
            let (masks, people) = cutout::masks(&footage, &studio.layout, folder, control).await?;
            (Some(masks), people)
        }
        None => (None, Vec::new()),
    };
    let studio = studio.map(|studio| (studio, masks.as_ref()));
    let process = async |encoder: &VideoEncoder| {
        let spec = if encoded {
            let spec = match trim {
                // Before the input: FFmpeg then decodes up to the exact frame.
                Some((start, length)) => processing_start(ffmpeg).args([
                    "-ss",
                    &format!("{start:.6}"),
                    "-t",
                    &format!("{:.6}", length.as_secs_f64()),
                ]),
                None => processing_start(ffmpeg),
            };
            let spec = people
                .iter()
                .fold(spec.arg("-i").arg(&input), |spec, video| {
                    spec.arg("-i").arg(video)
                });
            video_options(spec, studio, vertical, media.frame_rate(), encoder)
        } else {
            processing_command(ffmpeg, &input)
                .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy"])
        }
        .arg(&path);
        // What a failed try left; FFmpeg never overwrites here.
        let _ = tokio::fs::remove_file(&path).await;
        job_process::run(
            &spec,
            control,
            result.map(|d| d.as_secs_f64()),
            false,
            TRANSFER_TIMEOUT,
        )
        .await
    };
    control.report("Processing video…", None);
    if encoded {
        let mut tries = Tries::start(ffmpeg).await;
        loop {
            let made = process(tries.encoder()).await;
            if !tries.again(&made) {
                break made;
            }
        }?;
    } else {
        process(&VideoEncoder::Processor).await?;
    }
    control.report("Verifying output…", None);
    output::verify(ffprobe, &path, result, vertical).await?;
    work.publish(&path, &target)
}
pub async fn run_inspection(
    spec: &ProcessSpec,
    timeout: Duration,
) -> Result<RemoteMediaInfo, SourceError> {
    let output = process::run(spec, timeout).await.map_err(|err| match err {
        ProcessError::TimedOut { timeout, .. } => SourceError::TimedOut(timeout.as_secs()),
        other => SourceError::Launch(other.to_string()),
    })?;
    if !output.status.success() {
        return Err(classify_error(&output.stderr_text(), output.status.code()));
    }
    parse_info(&output.stdout)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn inspect_command_ends_options_before_the_url() {
        let spec = YtDlp::new(PathBuf::from("/usr/bin/yt-dlp"))
            .inspect_command("https://www.youtube.com/watch?v=x&list=y");
        let args: Vec<_> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.last().unwrap(),
            "https://www.youtube.com/watch?v=x&list=y"
        );
        assert_eq!(args[args.len() - 2], "--");
        for required in [
            "--dump-single-json",
            "--skip-download",
            "--no-playlist",
            "--ignore-config",
        ] {
            assert!(args.iter().any(|a| a == required), "missing {required}");
        }
        assert!(!spec.args.contains(&OsString::from("--enable-file-urls")));
    }

    #[test]
    fn conda_forges_yt_dlp_for_windows_is_started_by_its_python() {
        let env = tempfile::tempdir().unwrap();
        let scripts = env.path().join("Scripts");
        std::fs::create_dir(&scripts).unwrap();
        let tool = scripts.join("yt-dlp.exe");
        let started = |tool: &Path| {
            let spec = YtDlp::new(tool.to_owned()).version_command();
            (spec.program, spec.args)
        };
        let options = ["--ignore-config", "--version"].map(OsString::from);
        // A yt-dlp of the user's own.
        assert_eq!(started(&tool), (tool.clone(), options.to_vec()));
        let bare = PathBuf::from("yt-dlp");
        assert_eq!(started(&bare), (bare.clone(), options.to_vec()));
        let python = env.path().join("python.exe");
        std::fs::write(&python, "").unwrap();
        assert_eq!(started(&tool), (tool.clone(), options.to_vec()));
        let script = scripts.join("yt-dlp-script.py");
        std::fs::write(&script, "").unwrap();
        let args = [&[script.into_os_string()], &options[..]].concat();
        assert_eq!(started(&tool), (python, args));
    }

    #[test]
    fn transfer_command_applies_quality_and_audio_modes() {
        let tool = YtDlp::new(PathBuf::from("/usr/bin/yt-dlp"));
        let video = OnlineTransferRequest {
            kind: OnlineOperationKind::Download,
            output_dir: PathBuf::from("/tmp/out"),
            name: String::new(),
            quality: crate::domain::VideoQuality::P720p,
            audio_only: false,
            vertical: false,
            ffmpeg: None,
            ffprobe: PathBuf::from("ffprobe"),
        };
        let args: Vec<String> = tool
            .transfer_command("https://youtu.be/x", &video)
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a.contains("height<=720")));
        assert!(args.contains(&"--merge-output-format".to_owned()));
        assert!(args.contains(&"mp4".to_owned()));
        assert_eq!(args.last().unwrap(), "https://youtu.be/x");

        let audio = OnlineTransferRequest {
            audio_only: true,
            ..video
        };
        let args: Vec<String> = tool
            .transfer_command("https://youtu.be/x", &audio)
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"-x".to_owned()));
        assert!(args.contains(&"m4a".to_owned()));
    }

    #[test]
    fn clip_command_uses_download_sections_and_exact_output() {
        let tool = YtDlp::new(PathBuf::from("/usr/bin/yt-dlp"));
        let request = OnlineClipRequest {
            output: PathBuf::from("/tmp/out/clip.mp4"),
            range: crate::domain::TimeRange::new(
                crate::domain::Timecode::from_millis(90_500),
                crate::domain::Timecode::from_millis(221_000),
            )
            .unwrap(),
            quality: crate::domain::VideoQuality::P1080p,
            ffmpeg: Some(PathBuf::from("/usr/bin/ffmpeg")),
            ffprobe: PathBuf::from("ffprobe"),
            studio: None,
        };
        let args: Vec<String> = tool
            .clip_command("https://youtu.be/x", &request, &section::Way::processor())
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--download-sections".to_owned()));
        assert!(args.contains(&"*00:01:30.500-00:03:41.000".to_owned()));
        assert!(args.contains(&"--force-keyframes-at-cuts".to_owned()));
        assert!(args.contains(&"/tmp/out/clip.mp4".to_owned()));
        assert_eq!(args.last().unwrap(), "https://youtu.be/x");
    }

    #[cfg(unix)]
    #[test]
    fn a_clip_the_card_fails_is_made_another_way() {
        use crate::services::background::Background;
        use crate::services::operation::Operation;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        // A yt-dlp whose FFmpeg fails on the card, and one that can't have
        // the video at all; both note how often they were asked.
        let attempts = |name: &str, script: &str| {
            let (tool, asked) = (
                dir.path().join(name),
                dir.path().join(format!("{name}.log")),
            );
            let script = format!("#!/bin/sh\necho x >> '{}'\n{script}\n", asked.display());
            std::fs::write(&tool, script).unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            let request = OnlineClipRequest {
                output: dir.path().join("clip.mp4"),
                range: crate::domain::TimeRange::new(Timecode::ZERO, Timecode::from_millis(1000))
                    .unwrap(),
                quality: crate::domain::VideoQuality::Best,
                ffmpeg: None,
                ffprobe: "ffprobe".into(),
                studio: None,
            };
            let ways = section::Way::all(&VideoEncoder::Nvenc, true, true, &request.output);
            let (background, _events) = Background::new(runtime.handle().clone());
            let (_stop, control) = OperationControl::new(Operation::Transfer(9), background.sink());
            let url = SourceUrl::parse("https://youtu.be/x").unwrap();
            let tool = YtDlp::new(tool);
            let made = runtime.block_on(make_section(&tool, &url, &request, &ways, &control));
            let asked = std::fs::read_to_string(asked).unwrap().lines().count();
            (made, asked)
        };
        let failing = "case \"$*\" in *h264_nvenc*) echo 'ERROR: ffmpeg exited with code 69' >&2; exit 1;; esac";
        assert_eq!(attempts("card-fails", failing), (Ok(()), 3));
        let (made, asked) = attempts(
            "site-refuses",
            "echo 'ERROR: [youtube] x: Video unavailable' >&2; exit 1",
        );
        assert!(made.unwrap_err().contains("Video unavailable"));
        assert_eq!(asked, 1);
    }

    #[test]
    fn missing_tool_is_a_launch_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let url = SourceUrl::parse("https://youtu.be/x").unwrap();
        let err = runtime
            .block_on(YtDlpBackend::default().inspect(Path::new("/definitely/not/yt-dlp"), &url))
            .unwrap_err();
        assert!(matches!(err, SourceError::Launch(_)));
    }

    #[cfg(unix)]
    #[test]
    fn failing_tool_is_classified_from_stderr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // `false` stands in for a yt-dlp that fails without output.
        let url = SourceUrl::parse("https://youtu.be/x").unwrap();
        let err = runtime
            .block_on(YtDlpBackend::default().inspect(Path::new("false"), &url))
            .unwrap_err();
        assert!(matches!(
            err,
            SourceError::Failed {
                exit_code: Some(1),
                ..
            }
        ));
    }
}
