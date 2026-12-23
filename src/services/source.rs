//! Online source inspection: validating a URL by asking an extractor
//! (yt-dlp) what is behind it.
//!
//! [`OnlineSourceBackend`] is the port implemented by
//! `infrastructure::ytdlp`. [`SourceService::inspect`] returns immediately.
//! The result arrives later as a [`SourceEvent`] through the service event
//! channel. Only one inspection runs at a time: starting a new one, or
//! [`SourceService::cancel`], aborts the previous task, which kills its
//! process.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::operation::{CachedCut, Operation, OperationControl};
use super::playback::CopySource;
use super::thumbnails::SmallCopy;
use thiserror::Error;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, ServiceEvent};
use crate::domain::source::{RemoteMediaInfo, SourceUrl, UrlError};
use crate::domain::{
    Anchor, BroadcastInfo, JobId, StudioComposition, TimeRange, Timecode, VideoQuality,
};

/// How often a broadcast that is followed is looked at again.
const FOLLOW: Duration = Duration::from_secs(10);
/// Links to it stop working after some hours: after this many looks in a row
/// that failed it is looked for anew.
const LOST_AFTER: u32 = 6;

/// Inspects an online video without downloading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnlineOperationKind {
    Download,
    Record,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineTransferRequest {
    pub kind: OnlineOperationKind,
    pub output_dir: PathBuf,
    /// File name of a recording, without extension. Downloads take theirs from
    /// the site.
    pub name: String,
    pub quality: VideoQuality,
    pub audio_only: bool,
    pub vertical: bool,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OnlineClipRequest {
    pub output: PathBuf,
    pub range: TimeRange,
    pub quality: VideoQuality,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: PathBuf,
    /// Composes the clip in 9:16.
    pub studio: Option<StudioComposition>,
}

/// What a download or a recording saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFile {
    pub path: PathBuf,
    /// A downloaded video whose file has no sound, as its site sent it.
    /// Recordings aren't looked at.
    pub silent: bool,
}

/// A clip to be made from footage copied out of the player, or from a file of
/// the user's, which is only read.
pub struct LiveClipRequest {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub input: PathBuf,
    pub output: PathBuf,
    pub studio: Option<StudioComposition>,
    pub vertical: bool,
    /// Starts and ends at the very frames selected, which takes encoding it;
    /// otherwise its footage is copied as it is, from keyframe to keyframe.
    pub exact: bool,
    pub expected: crate::domain::Timecode,
    pub cut: Option<CachedCut>,
}

/// A part of a live stream's broadcast to save, in the broadcast's own time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BroadcastClipRequest {
    pub range: TimeRange,
    pub output: PathBuf,
    pub vertical: bool,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// Told of a small copy that can be used.
pub type CopyReady = Box<dyn Fn(SmallCopy) + Send + Sync>;

pub trait OnlineSourceBackend: Send + Sync {
    fn resolve_preview(
        &self,
        _tool: &Path,
        _url: &SourceUrl,
        _quality: VideoQuality,
        _live: bool,
    ) -> BoxFuture<Result<super::playback::PreviewMedia, SourceError>> {
        Box::pin(async {
            Err(SourceError::Unsupported(
                "Preview extraction unavailable".into(),
            ))
        })
    }

    /// Copies the small version of an online video to this computer. `ready`
    /// is given the copy, and maybe a better one later.
    fn copy_small(
        &self,
        _tool: &Path,
        _from: CopySource,
        _ready: CopyReady,
    ) -> BoxFuture<Result<(), SourceError>> {
        Box::pin(async { Err(SourceError::Unsupported("No copies here".into())) })
    }

    /// Finds the whole broadcast behind a live link, where its site keeps it.
    fn find_broadcast(
        &self,
        _tool: &Path,
        _url: &SourceUrl,
        _quality: VideoQuality,
    ) -> BoxFuture<Result<BroadcastInfo, SourceError>> {
        Box::pin(async { Err(SourceError::Unsupported("No broadcasts here".into())) })
    }

    /// What is kept by now of the broadcast found as `id`.
    fn refresh_broadcast(&self, _id: u64) -> BoxFuture<Result<BroadcastInfo, SourceError>> {
        Box::pin(async { Err(SourceError::Unsupported("No broadcasts here".into())) })
    }

    /// The broadcast from `at` on, to play, and where its clock stands.
    fn watch_broadcast(
        &self,
        _id: u64,
        _at: Timecode,
    ) -> BoxFuture<Result<(super::playback::PreviewMedia, Anchor), SourceError>> {
        Box::pin(async { Err(SourceError::Unsupported("No broadcasts here".into())) })
    }

    /// Saves exactly the asked part of the broadcast.
    fn clip_broadcast(
        &self,
        _id: u64,
        _request: BroadcastClipRequest,
        _control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>> {
        Box::pin(async { Err(SourceError::Unsupported("No broadcasts here".into())) })
    }

    /// Runs the extractor at `tool` against `url`. Must not block; the
    /// future is polled on the background runtime.
    fn inspect(
        &self,
        tool: &Path,
        url: &SourceUrl,
    ) -> BoxFuture<Result<RemoteMediaInfo, SourceError>>;

    /// Downloads or records one online source. The backend returns the final
    /// output. Implementations must use direct argv and never a shell.
    fn transfer(
        &self,
        tool: &Path,
        url: &SourceUrl,
        request: OnlineTransferRequest,
        _control: OperationControl,
    ) -> BoxFuture<Result<SavedFile, SourceError>>;

    /// Saves recordings that an earlier run was interrupted in.
    fn recover(
        &self,
        _ffmpeg: &Path,
        _ffprobe: &Path,
        _folder: PathBuf,
    ) -> BoxFuture<Vec<PathBuf>> {
        Box::pin(async { Vec::new() })
    }

    /// Downloads only the requested range from a non-live online source.
    fn clip(
        &self,
        tool: &Path,
        url: &SourceUrl,
        request: OnlineClipRequest,
        _control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>>;

    /// `exact`: from the first frame selected to the last.
    fn finalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        exact: bool,
        control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>>;

    /// Converts a cached live clip to a vertical 9:16 MP4.
    fn verticalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        _control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>>;

    /// Builds a 9:16 streamer clip from the watched stream itself: the
    /// selected face-cam crop is placed above a centered gameplay crop.
    fn studio_verticalize_live_clip(
        &self,
        ffmpeg: &Path,
        ffprobe: &Path,
        input: PathBuf,
        output: PathBuf,
        studio: StudioComposition,
        _control: OperationControl,
    ) -> BoxFuture<Result<PathBuf, SourceError>>;
}

/// Why a source couldn't be validated. `Display` gives technical detail for
/// logs; [`Self::user_message`] gives plain UI text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SourceError {
    #[error("{0}")]
    InvalidUrl(UrlError),
    #[error("{0}")]
    ToolUnavailable(String),
    #[error("could not run yt-dlp: {0}")]
    Launch(String),
    #[error("yt-dlp did not finish within {0} s")]
    TimedOut(u64),
    #[error("unsupported source: {0}")]
    Unsupported(String),
    #[error("the link is a {0}, not a single video")]
    NotAVideo(String),
    #[error("video unavailable: {0}")]
    Unavailable(String),
    #[error("not live: {0}")]
    NotLive(String),
    #[error("sign-in required: {0}")]
    NeedsLogin(String),
    #[error("refused by the site: {0}")]
    Refused(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("yt-dlp failed ({}): {message}", exit_label(*.exit_code))]
    Failed {
        exit_code: Option<i32>,
        message: String,
    },
    #[error("unable to parse yt-dlp output: {0}")]
    InvalidOutput(String),
    #[error("online media transfer failed: {0}")]
    Transfer(String),
}

fn exit_label(code: Option<i32>) -> String {
    code.map_or_else(
        || "terminated by signal".to_owned(),
        |c| format!("exit code {c}"),
    )
}

impl SourceError {
    /// One-line headline shown in the UI.
    pub const TITLE: &'static str = "This link couldn't be opened";

    /// Message shown when yt-dlp is missing.
    pub const YT_DLP_REQUIRED: &'static str = "yt-dlp is needed to open links.";

    /// Plain-language explanation for the UI.
    pub fn user_message(&self) -> String {
        match self {
            SourceError::InvalidUrl(err) => format!("That isn't a usable link: {err}."),
            SourceError::ToolUnavailable(_) => Self::YT_DLP_REQUIRED.to_owned(),
            SourceError::Launch(_) => "yt-dlp couldn't be started.".into(),
            SourceError::TimedOut(_) => {
                "Checking the link took too long. Check your connection and try again.".into()
            }
            SourceError::Unsupported(_) => "This link isn't supported. Paste a link to a single \
                 video from YouTube, Twitch, Kick, TikTok, Instagram or Facebook."
                .into(),
            SourceError::NotAVideo(kind) => {
                format!("This link is a {kind}. Paste a link to a single video.")
            }
            SourceError::Unavailable(_) => {
                "Nothing can be played at this link. The video may be private, removed or \
                 region-locked."
                    .into()
            }
            SourceError::NotLive(_) => {
                "This channel or stream isn't live right now. Try again once it is.".into()
            }
            SourceError::NeedsLogin(_) => {
                "The site shows this only to signed-in users or members, which Cliptera can't be."
                    .into()
            }
            SourceError::Refused(_) => {
                "The site refused the request. Wait a few minutes and try again.".into()
            }
            SourceError::Network(_) => {
                "Couldn't reach the site. Check your internet connection.".into()
            }
            SourceError::Failed { .. } => "yt-dlp couldn't read this link.".into(),
            SourceError::InvalidOutput(_) => {
                "yt-dlp returned information Cliptera couldn't understand.".into()
            }
            SourceError::Transfer(_) => "The download or recording could not be completed.".into(),
        }
    }

    /// Why work that was going on stopped: what the tool that did it says,
    /// such as a full drive, or the plain explanation.
    pub fn reason(&self) -> String {
        match self {
            SourceError::Transfer(detail) => detail.clone(),
            _ => self.user_message(),
        }
    }
}

/// Identifies one inspection, so a superseded result can be recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceRequestId(u64);

impl SourceRequestId {
    /// For tests that need to fabricate a stale result.
    #[cfg(test)]
    pub(crate) fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

impl fmt::Display for SourceRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceEvent {
    PreviewResolved {
        request: SourceRequestId,
        url: SourceUrl,
        result: Result<super::playback::PreviewMedia, SourceError>,
    },
    /// A small copy of the video at `url` is there, or a better one.
    SmallCopied {
        url: SourceUrl,
        result: Result<Arc<SmallCopy>, SourceError>,
    },
    Inspected {
        request: SourceRequestId,
        result: Result<RemoteMediaInfo, SourceError>,
    },
    /// A link typed into one of Download's boxes was checked.
    BoxInspected {
        slot: usize,
        request: SourceRequestId,
        url: SourceUrl,
        result: Result<RemoteMediaInfo, SourceError>,
    },
    Progress {
        operation: Operation,
        phase: String,
        fraction: Option<f32>,
    },
    /// What to know about a clip once it is saved.
    Note { operation: Operation, text: String },
    TransferFinished {
        operation: Operation,
        kind: OnlineOperationKind,
        result: Result<SavedFile, SourceError>,
    },
    ClipFinished {
        job: JobId,
        result: Result<PathBuf, SourceError>,
    },
    LiveClipProcessed {
        operation: Operation,
        result: Result<PathBuf, SourceError>,
    },
    /// The broadcast of the live stream followed was found, or has grown.
    Broadcast {
        request: SourceRequestId,
        result: Result<BroadcastInfo, SourceError>,
    },
    /// An earlier part of it is ready to play.
    BroadcastReady {
        request: SourceRequestId,
        result: Result<(super::playback::PreviewMedia, Anchor), SourceError>,
    },
    /// Recordings interrupted in an earlier run were saved.
    Recovered { outputs: Vec<PathBuf> },
}

pub struct SourceService {
    backend: Arc<dyn OnlineSourceBackend>,
    background: Background,
    next_request: u64,
    running: Option<AbortHandle>,
    preview: Option<AbortHandle>,
    preview_id: Option<SourceRequestId>,
    /// Small copies being made, by the link of their video.
    copies: Vec<(SourceUrl, AbortHandle)>,
    /// Downloads run side by side, each in its own slot.
    transfers: Vec<(Operation, AbortHandle)>,
    /// Links of Download's boxes being checked, each on its own.
    checks: Vec<(SourceRequestId, AbortHandle)>,
    clip: Option<AbortHandle>,
    live_clip_process: Option<AbortHandle>,
    clip_id: Option<Operation>,
    live_id: Option<Operation>,
    followed: Option<(SourceRequestId, AbortHandle)>,
    record: Option<AbortHandle>,
    record_id: Option<Operation>,
    stop_recording: Option<watch::Sender<bool>>,
    discard_recording: Option<Arc<AtomicBool>>,
}

impl SourceService {
    pub fn new(backend: Arc<dyn OnlineSourceBackend>, background: Background) -> Self {
        Self {
            backend,
            background,
            next_request: 0,
            running: None,
            preview: None,
            preview_id: None,
            copies: Vec::new(),
            transfers: Vec::new(),
            checks: Vec::new(),
            clip: None,
            live_clip_process: None,
            clip_id: None,
            live_id: None,
            followed: None,
            record: None,
            record_id: None,
            stop_recording: None,
            discard_recording: None,
        }
    }

    /// Starts inspecting `url` with the extractor at `tool`, cancelling any
    /// inspection still running. Returns immediately.
    pub fn inspect(&mut self, url: SourceUrl, tool: PathBuf) -> SourceRequestId {
        self.cancel();
        self.next_request += 1;
        let request = SourceRequestId(self.next_request);
        let inspection = self.backend.inspect(&tool, &url);
        let sink = self.background.sink();
        self.running = Some(self.background.spawn(async move {
            let result = inspection.await;
            sink.send(ServiceEvent::Source(SourceEvent::Inspected {
                request,
                result,
            }));
        }));
        request
    }

    /// Checks the link typed into Download's box `slot`, beside any other
    /// check: none replaces another.
    pub fn inspect_for_box(
        &mut self,
        slot: usize,
        url: SourceUrl,
        tool: PathBuf,
    ) -> SourceRequestId {
        self.next_request += 1;
        let request = SourceRequestId(self.next_request);
        let inspection = self.backend.inspect(&tool, &url);
        let sink = self.background.sink();
        let handle = self.background.spawn(async move {
            let result = inspection.await;
            sink.send(ServiceEvent::Source(SourceEvent::BoxInspected {
                slot,
                request,
                url,
                result,
            }));
        });
        self.checks.push((request, handle));
        request
    }

    /// Stops checking a box's link; nothing is sent for it.
    pub fn cancel_check(&mut self, request: SourceRequestId) {
        if let Some(at) = self.checks.iter().position(|(id, _)| *id == request) {
            self.checks.swap_remove(at).1.abort();
        }
    }

    /// Forgets a box's check that ended.
    pub fn finish_check(&mut self, request: SourceRequestId) {
        self.checks.retain(|(id, _)| *id != request);
    }

    pub fn resolve_preview(
        &mut self,
        url: SourceUrl,
        tool: PathBuf,
        quality: VideoQuality,
        live: bool,
    ) {
        self.cancel_preview();
        self.next_request += 1;
        let request = SourceRequestId(self.next_request);
        self.preview_id = Some(request);
        let task = self.backend.resolve_preview(&tool, &url, quality, live);
        let sink = self.background.sink();
        self.preview = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Source(SourceEvent::PreviewResolved {
                request,
                url,
                result,
            }));
        }));
    }

    pub fn accept_preview(&mut self, request: SourceRequestId) -> bool {
        if self.preview_id != Some(request) {
            return false;
        }
        self.preview_id = None;
        self.preview = None;
        true
    }

    /// A preview is being looked up.
    pub fn previewing(&self) -> bool {
        self.preview_id.is_some()
    }

    pub fn cancel_preview(&mut self) {
        self.preview_id = None;
        if let Some(task) = self.preview.take() {
            task.abort();
        }
    }

    /// Copies the small version of the video at `url`.
    pub fn copy_small(&mut self, url: SourceUrl, tool: &Path, from: CopySource) {
        self.forget_copies(|copied| *copied != url);
        let (sink, page) = (self.background.sink(), url.clone());
        let tell = move |result| {
            let url = page.clone();
            sink.send(ServiceEvent::Source(SourceEvent::SmallCopied {
                url,
                result,
            }));
        };
        let ready = tell.clone();
        let ready: CopyReady = Box::new(move |copy| ready(Ok(Arc::new(copy))));
        let task = self.backend.copy_small(tool, from, ready);
        let handle = self.background.spawn(async move {
            if let Err(error) = task.await {
                tell(Err(error));
            }
        });
        self.copies.push((url, handle));
    }

    /// Stops the copies of videos `keep` doesn't want.
    pub fn forget_copies(&mut self, keep: impl Fn(&SourceUrl) -> bool) {
        self.copies.retain(|(url, task)| {
            let kept = keep(url);
            if !kept {
                task.abort();
            }
            kept
        });
    }

    /// Looks for the broadcast behind a live link, then goes on telling how
    /// far it is kept.
    pub fn follow_broadcast(&mut self, url: SourceUrl, tool: PathBuf, quality: VideoQuality) {
        self.leave_broadcast();
        self.next_request += 1;
        let request = SourceRequestId(self.next_request);
        let backend = self.backend.clone();
        let sink = self.background.sink();
        let tell = move |result| {
            sink.send(ServiceEvent::Source(SourceEvent::Broadcast {
                request,
                result,
            }));
        };
        let task = self.background.spawn(async move {
            let found = backend.find_broadcast(&tool, &url, quality).await;
            let mut last = found.as_ref().ok().copied();
            tell(found);
            let mut failed = 0;
            while let Some(known) = last {
                tokio::time::sleep(FOLLOW).await;
                let mut looked = backend.refresh_broadcast(known.id).await;
                if looked.is_err() {
                    failed += 1;
                    if failed % LOST_AFTER == 0 {
                        looked = backend.find_broadcast(&tool, &url, quality).await;
                    }
                }
                if let Ok(info) = looked {
                    failed = 0;
                    if last != Some(info) {
                        last = Some(info);
                        tell(Ok(info));
                    }
                }
            }
        });
        self.followed = Some((request, task));
    }

    pub fn follows(&self, request: SourceRequestId) -> bool {
        self.followed.as_ref().is_some_and(|(id, _)| *id == request)
    }

    pub fn leave_broadcast(&mut self) {
        if let Some((_, task)) = self.followed.take() {
            task.abort();
        }
    }

    /// Gets an earlier part of the broadcast to play, in place of any
    /// preview being looked up.
    pub fn watch_broadcast(&mut self, id: u64, at: Timecode) {
        self.cancel_preview();
        self.next_request += 1;
        let request = SourceRequestId(self.next_request);
        self.preview_id = Some(request);
        let task = self.backend.watch_broadcast(id, at);
        let sink = self.background.sink();
        self.preview = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Source(SourceEvent::BroadcastReady {
                request,
                result,
            }));
        }));
    }

    /// Saves a part of the broadcast, as [`Self::process_live_clip`] does a
    /// clip of cached footage.
    pub fn clip_broadcast(&mut self, id: u64, request: BroadcastClipRequest) {
        let (operation, control) = self.live_operation();
        let task = self.backend.clip_broadcast(id, request, control);
        self.make_live_clip(operation, task);
    }

    fn live_operation(&mut self) -> (Operation, OperationControl) {
        self.cancel_live_clip();
        self.next_request += 1;
        let operation = Operation::Live(self.next_request);
        self.live_id = Some(operation);
        (operation, self.control(operation))
    }

    fn make_live_clip(
        &mut self,
        operation: Operation,
        task: BoxFuture<Result<PathBuf, SourceError>>,
    ) {
        let sink = self.background.sink();
        self.live_clip_process = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Source(SourceEvent::LiveClipProcessed {
                operation,
                result,
            }));
        }));
    }

    fn control(&mut self, operation: Operation) -> OperationControl {
        let (stop, control) = OperationControl::new(operation, self.background.sink());
        if matches!(operation, Operation::Record(_)) {
            self.stop_recording = Some(stop);
            self.discard_recording = Some(control.discard.clone());
        }
        control
    }
    pub fn is_current(&self, operation: Operation) -> bool {
        match operation {
            Operation::Transfer(_) => self.transfers.iter().any(|(id, _)| *id == operation),
            Operation::Record(_) => self.record_id == Some(operation),
            Operation::Clip(_) => self.clip_id == Some(operation),
            Operation::Live(_) => self.live_id == Some(operation),
        }
    }
    /// Starts a download or a recording. A download goes beside those
    /// running; a new recording replaces the one there was. Neither touches
    /// the other kind.
    pub fn transfer(
        &mut self,
        url: SourceUrl,
        tool: PathBuf,
        request: OnlineTransferRequest,
    ) -> Operation {
        let kind = request.kind;
        self.next_request += 1;
        let operation = match kind {
            OnlineOperationKind::Download => Operation::Transfer(self.next_request),
            OnlineOperationKind::Record => {
                self.cancel_recording();
                self.record_id = Some(Operation::Record(self.next_request));
                Operation::Record(self.next_request)
            }
        };
        let control = self.control(operation);
        let transfer = self.backend.transfer(&tool, &url, request, control);
        let sink = self.background.sink();
        let handle = self.background.spawn(async move {
            let result = transfer.await;
            sink.send(ServiceEvent::Source(SourceEvent::TransferFinished {
                operation,
                kind,
                result,
            }));
        });
        match kind {
            OnlineOperationKind::Download => self.transfers.push((operation, handle)),
            OnlineOperationKind::Record => self.record = Some(handle),
        }
        operation
    }
    pub fn stop_recording(&self) {
        if let Some(stop) = &self.stop_recording {
            let _ = stop.send(true);
        }
    }
    pub fn clip(&mut self, job: JobId, url: SourceUrl, tool: PathBuf, request: OnlineClipRequest) {
        self.cancel_clip();
        let operation = Operation::Clip(job);
        self.clip_id = Some(operation);
        let control = self.control(operation);
        let task = self.backend.clip(&tool, &url, request, control);
        let sink = self.background.sink();
        self.clip = Some(self.background.spawn(async move {
            let result = task.await;
            sink.send(ServiceEvent::Source(SourceEvent::ClipFinished {
                job,
                result,
            }));
        }));
    }
    pub fn process_live_clip(&mut self, request: LiveClipRequest) {
        let LiveClipRequest {
            ffmpeg,
            ffprobe,
            input,
            output,
            studio,
            vertical,
            exact,
            expected,
            cut,
        } = request;
        let (operation, mut control) = self.live_operation();
        control.expected_duration = Some(expected);
        control.cut = cut;
        let task = if let Some(studio) = studio {
            self.backend
                .studio_verticalize_live_clip(&ffmpeg, &ffprobe, input, output, studio, control)
        } else if vertical {
            self.backend
                .verticalize_live_clip(&ffmpeg, &ffprobe, input, output, control)
        } else {
            self.backend
                .finalize_live_clip(&ffmpeg, &ffprobe, input, output, exact, control)
        };
        self.make_live_clip(operation, task);
    }
    pub fn live_processing(&self) -> bool {
        self.live_id.is_some()
    }
    pub fn cancel_live_clip(&mut self) {
        self.live_id = None;
        if let Some(task) = self.live_clip_process.take() {
            task.abort();
        }
    }

    /// Stops the running inspection, if any, killing its process. No event
    /// is sent for a cancelled inspection.
    pub fn cancel(&mut self) {
        self.cancel_preview();
        if let Some(handle) = self.running.take() {
            handle.abort();
        }
    }

    /// Cancels one download; the others go on.
    pub fn cancel_transfer(&mut self, operation: Operation) {
        if let Some(at) = self.transfers.iter().position(|(id, _)| *id == operation) {
            self.transfers.swap_remove(at).1.abort();
        }
    }

    /// Cancels every download, and every box's check.
    pub fn cancel_transfers(&mut self) {
        for (_, handle) in self.transfers.drain(..) {
            handle.abort();
        }
        for (_, handle) in self.checks.drain(..) {
            handle.abort();
        }
    }

    /// Discards the running recording only (the unpublished job folder is
    /// removed when the aborted task drops it).
    pub fn cancel_recording(&mut self) {
        if let Some(discard) = self.discard_recording.take() {
            discard.store(true, Ordering::SeqCst);
        }
        self.leave_recording();
    }

    /// Stops the running recording where it is. What was captured stays on
    /// disk, to be recovered when Cliptera starts again.
    pub fn leave_recording(&mut self) {
        self.record_id = None;
        self.stop_recording = None;
        self.discard_recording = None;
        if let Some(handle) = self.record.take() {
            handle.abort();
        }
    }

    /// Finishes recordings an earlier run left in `folder`.
    pub fn recover_recordings(&self, folder: PathBuf, ffmpeg: PathBuf, ffprobe: PathBuf) {
        let task = self.backend.recover(&ffmpeg, &ffprobe, folder);
        let sink = self.background.sink();
        self.background.spawn(async move {
            let outputs = task.await;
            if !outputs.is_empty() {
                sink.send(ServiceEvent::Source(SourceEvent::Recovered { outputs }));
            }
        });
    }

    /// Forgets a finished recording's slot without aborting anything.
    pub fn finish_recording(&mut self) {
        self.record_id = None;
        self.stop_recording = None;
        self.discard_recording = None;
        self.record = None;
    }

    /// Forgets a finished download's slot without aborting anything.
    pub fn finish_transfer(&mut self, operation: Operation) {
        self.transfers.retain(|(id, _)| *id != operation);
    }

    pub fn cancel_clip(&mut self) {
        self.clip_id = None;
        if let Some(handle) = self.clip.take() {
            handle.abort();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::services::background::tests::background;

    /// Returns a fixed result, or never finishes when `hang` is set.
    pub(crate) struct FakeBackend {
        pub result: Result<RemoteMediaInfo, SourceError>,
        pub hang: bool,
        pub calls: Arc<AtomicUsize>,
        /// What an earlier run left.
        pub left: Vec<PathBuf>,
        /// Its downloads come without sound.
        pub silent: bool,
        /// The site keeps this of a live stream.
        pub broadcast: Option<BroadcastInfo>,
        pub broadcast_clips: Arc<std::sync::Mutex<Vec<BroadcastClipRequest>>>,
        /// The versions small copies were asked for of.
        pub copies: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl FakeBackend {
        pub(crate) fn returning(result: Result<RemoteMediaInfo, SourceError>) -> Self {
            Self {
                result,
                hang: false,
                calls: Arc::new(AtomicUsize::new(0)),
                left: Vec::new(),
                silent: false,
                broadcast: None,
                broadcast_clips: Arc::default(),
                copies: Arc::default(),
            }
        }

        pub(crate) fn hanging() -> Self {
            Self {
                hang: true,
                ..Self::returning(Err(SourceError::TimedOut(0)))
            }
        }
    }

    impl OnlineSourceBackend for FakeBackend {
        fn copy_small(
            &self,
            _tool: &Path,
            from: CopySource,
            ready: CopyReady,
        ) -> BoxFuture<Result<(), SourceError>> {
            let format = from.whole.map(|version| version.format);
            self.copies.lock().unwrap().extend(format);
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("small.mp4");
            std::fs::write(&path, "small").unwrap();
            Box::pin(async move {
                let footage = super::super::thumbnails::Footage::File(path);
                ready(SmallCopy::new(footage, Arc::new(folder)));
                Ok(())
            })
        }

        fn find_broadcast(
            &self,
            _tool: &Path,
            _url: &SourceUrl,
            _quality: VideoQuality,
        ) -> BoxFuture<Result<BroadcastInfo, SourceError>> {
            let found = self.broadcast;
            Box::pin(async move { found.ok_or(SourceError::Unsupported("none kept".into())) })
        }

        /// Served from the whole ten seconds before `at`, its first picture
        /// ten seconds in.
        fn watch_broadcast(
            &self,
            id: u64,
            at: Timecode,
        ) -> BoxFuture<Result<(super::super::playback::PreviewMedia, Anchor), SourceError>>
        {
            let media = super::super::playback::PreviewMedia {
                video_url: format!("window {id}"),
                audio_url: None,
                headers: Vec::new(),
                live: true,
                whole_playlist: false,
                from_start: true,
                own_clock: true,
                by_piece: false,
                small: None,
            };
            let anchor = Anchor {
                player: Timecode::from_millis(10_000),
                broadcast: Timecode::from_millis(at.as_micros() / 10_000_000 * 10_000),
            };
            Box::pin(async move { Ok((media, anchor)) })
        }

        fn clip_broadcast(
            &self,
            _id: u64,
            request: BroadcastClipRequest,
            _control: OperationControl,
        ) -> BoxFuture<Result<PathBuf, SourceError>> {
            let output = request.output.clone();
            self.broadcast_clips.lock().unwrap().push(request);
            Box::pin(async move { Ok(output) })
        }

        fn recover(
            &self,
            _ffmpeg: &Path,
            _ffprobe: &Path,
            folder: PathBuf,
        ) -> BoxFuture<Vec<PathBuf>> {
            let left = self.left.iter().map(|name| folder.join(name)).collect();
            Box::pin(async move { left })
        }

        fn inspect(
            &self,
            _tool: &Path,
            _url: &SourceUrl,
        ) -> BoxFuture<Result<RemoteMediaInfo, SourceError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let result = self.result.clone();
            let hang = self.hang;
            Box::pin(async move {
                if hang {
                    std::future::pending::<()>().await;
                }
                result
            })
        }

        fn transfer(
            &self,
            _tool: &Path,
            _url: &SourceUrl,
            request: OnlineTransferRequest,
            _control: OperationControl,
        ) -> BoxFuture<Result<SavedFile, SourceError>> {
            let name = match request.kind {
                OnlineOperationKind::Download => "download.mp4",
                OnlineOperationKind::Record => "recording.mp4",
            };
            let path = request.output_dir.join(name);
            let record = request.kind == OnlineOperationKind::Record;
            let silent = self.silent && !record;
            let mut stop = _control.stop.clone();
            Box::pin(async move {
                // Like the real recorder, a recording runs until Stop and save.
                if record {
                    while !*stop.borrow() {
                        if stop.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                }
                Ok(SavedFile { path, silent })
            })
        }

        fn clip(
            &self,
            _tool: &Path,
            _url: &SourceUrl,
            request: OnlineClipRequest,
            _control: OperationControl,
        ) -> BoxFuture<Result<PathBuf, SourceError>> {
            Box::pin(async move { Ok(request.output) })
        }

        fn finalize_live_clip(
            &self,
            _ffmpeg: &Path,
            _ffprobe: &Path,
            _input: PathBuf,
            output: PathBuf,
            _exact: bool,
            _control: OperationControl,
        ) -> BoxFuture<Result<PathBuf, SourceError>> {
            Box::pin(async move { Ok(output) })
        }

        fn verticalize_live_clip(
            &self,
            _ffmpeg: &Path,
            _ffprobe: &Path,
            input: PathBuf,
            output: PathBuf,
            _control: OperationControl,
        ) -> BoxFuture<Result<PathBuf, SourceError>> {
            Box::pin(async move {
                let _ = input;
                Ok(output)
            })
        }

        fn studio_verticalize_live_clip(
            &self,
            _ffmpeg: &Path,
            _ffprobe: &Path,
            input: PathBuf,
            output: PathBuf,
            _studio: StudioComposition,
            _control: OperationControl,
        ) -> BoxFuture<Result<PathBuf, SourceError>> {
            Box::pin(async move {
                let _ = input;
                Ok(output)
            })
        }
    }

    pub(crate) fn sample_info() -> RemoteMediaInfo {
        RemoteMediaInfo {
            id: Some("abc".into()),
            title: Some("Some Video Title".into()),
            extractor: Some("Youtube".into()),
            duration: Some(crate::domain::Timecode::from_millis(5_534_000)),
            width: Some(1920),
            height: Some(1080),
            ..RemoteMediaInfo::default()
        }
    }

    fn url() -> SourceUrl {
        SourceUrl::parse("https://youtu.be/abc").unwrap()
    }

    #[test]
    fn inspection_reports_its_result() {
        let (_rt, bg, events) = background();
        let mut service =
            SourceService::new(Arc::new(FakeBackend::returning(Ok(sample_info()))), bg);
        let request = service.inspect(url(), PathBuf::from("yt-dlp"));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Some(ServiceEvent::Source(SourceEvent::Inspected {
                request,
                result: Ok(sample_info())
            }))
        );
    }

    #[test]
    fn preview_results_are_rejected_after_replacement_or_cancellation() {
        let (_rt, bg, events) = background();
        let mut service =
            SourceService::new(Arc::new(FakeBackend::returning(Ok(sample_info()))), bg);
        service.resolve_preview(url(), "yt-dlp".into(), VideoQuality::Best, true);
        let first = match events.recv_timeout(Duration::from_secs(5)).unwrap() {
            ServiceEvent::Source(SourceEvent::PreviewResolved { request, .. }) => request,
            other => panic!("{other:?}"),
        };
        service.resolve_preview(url(), "yt-dlp".into(), VideoQuality::Best, true);
        assert!(!service.accept_preview(first));
        let second = match events.recv_timeout(Duration::from_secs(5)).unwrap() {
            ServiceEvent::Source(SourceEvent::PreviewResolved { request, .. }) => request,
            other => panic!("{other:?}"),
        };
        service.cancel_preview();
        assert!(!service.accept_preview(second));
    }

    #[test]
    fn cancelled_inspections_send_nothing() {
        let (_rt, bg, events) = background();
        let mut service = SourceService::new(Arc::new(FakeBackend::hanging()), bg);
        let first = service.inspect(url(), PathBuf::from("yt-dlp"));
        let second = service.inspect(url(), PathBuf::from("yt-dlp"));
        assert_ne!(first, second);
        service.cancel();
        assert!(events.recv_timeout(Duration::from_millis(200)).is_none());
    }

    #[test]
    fn vertical_live_clip_processing_reports_final_output() {
        let (_rt, bg, events) = background();
        let mut service =
            SourceService::new(Arc::new(FakeBackend::returning(Ok(sample_info()))), bg);
        let output = PathBuf::from("/tmp/vertical.mp4");
        service.process_live_clip(LiveClipRequest {
            ffmpeg: PathBuf::from("/usr/bin/ffmpeg"),
            ffprobe: PathBuf::from("/usr/bin/ffprobe"),
            input: PathBuf::from("/tmp/cache.mkv"),
            output: output.clone(),
            studio: None,
            vertical: true,
            exact: false,
            expected: crate::domain::Timecode::from_millis(1_000),
            cut: None,
        });
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Some(ServiceEvent::Source(SourceEvent::LiveClipProcessed {
                operation: Operation::Live(1),
                result: Ok(output)
            }))
        );
    }

    #[test]
    fn errors_have_user_and_technical_text() {
        let err = SourceError::ToolUnavailable("yt-dlp unavailable: not found on PATH".into());
        assert_eq!(err.user_message(), SourceError::YT_DLP_REQUIRED);
        assert_eq!(err.to_string(), "yt-dlp unavailable: not found on PATH");

        let err = SourceError::Failed {
            exit_code: Some(1),
            message: "[youtube] abc: boom".into(),
        };
        assert_eq!(
            err.to_string(),
            "yt-dlp failed (exit code 1): [youtube] abc: boom"
        );
        assert!(SourceError::Unsupported("x".into())
            .user_message()
            .contains("isn't supported"));
        assert!(SourceError::InvalidUrl(UrlError::Empty)
            .user_message()
            .contains("no URL"));
    }
}
