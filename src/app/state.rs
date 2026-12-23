//! The single source of truth for what the application currently holds.
//!
//! `AppState` is plain data owned by the [`super::AppController`]; it is only
//! mutated through actions and never shared globally.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::director::DirectorState;
use super::editor::EditorState;
use super::project::ProjectState;
use crate::domain::correction::{self, Line};
use crate::domain::source::{RemoteMediaSource, SourceUrl, UrlError};
use crate::domain::update::{MediaTools, UpdateStatus};
use crate::domain::{
    Broadcast, JobId, Media, MediaSource, Playback, Progress, Settings, StudioComposition,
    TimeRange, Timecode,
};
use crate::services::auto_edit::{SpeechSetup, Transcript};
use crate::services::cutout::Still;
use crate::services::media::{MediaLoadError, MediaRequestId};
use crate::services::playback::VideoFrame;
use crate::services::source::{SourceError, SourceRequestId};
use crate::services::tools::{ToolAvailability, ToolKind, ToolStatus};

/// Cliptera's pages: the top-level creator tools, then Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppMode {
    #[default]
    Clip,
    Download,
    Record,
    Studio,
    Auto,
    /// Keeps its own cameras and project.
    Director,
    Edit,
    /// Shows no source: what plays there waits, as on Cuts & Subtitles and Edit.
    Settings,
}

impl AppMode {
    /// Pages that open videos. Each keeps its own: what is opened on one is
    /// not shown on another. Speaker View, Edit and Settings show none.
    pub fn opens_sources(self) -> bool {
        !matches!(self, Self::Director | Self::Edit | Self::Settings)
    }

    pub const ALL: [AppMode; 8] = [
        AppMode::Clip,
        AppMode::Download,
        AppMode::Record,
        AppMode::Studio,
        AppMode::Auto,
        AppMode::Director,
        AppMode::Edit,
        AppMode::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AppMode::Clip => "Clip",
            AppMode::Download => "Download",
            AppMode::Record => "Record",
            AppMode::Studio => "Vertical",
            AppMode::Auto => "Cuts & Subtitles",
            AppMode::Director => "Speaker View",
            AppMode::Edit => "Edit",
            AppMode::Settings => "Settings",
        }
    }

    pub fn is_available(self) -> bool {
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Saved,
    Problem,
}

/// Something worth telling whatever page is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub title: String,
    pub detail: String,
    /// The file that was saved.
    pub path: Option<PathBuf>,
    /// It is waiting in Edit.
    pub in_edit: bool,
}

/// What would be lost, or cut short, by closing Cliptera now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfinished {
    pub recording: bool,
    /// e.g. "a download".
    pub others: Vec<&'static str>,
}

impl Unfinished {
    /// Why the computer shouldn't sleep now.
    pub fn reason(&self) -> String {
        let mut work = Vec::new();
        if self.recording {
            work.push("a recording");
        }
        work.extend(&self.others);
        let work = match work.as_slice() {
            [] => String::new(),
            [only] => (*only).to_owned(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        format!("Cliptera is working on {work}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoTask {
    Editing,
    /// Only the subtitles, to be checked before cutting.
    Writing,
    Installing,
}

/// A transcript kept for the video it was made from, with the corrections
/// typed into it.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptTranscript {
    pub source: PathBuf,
    pub transcript: Transcript,
    /// What the subtitle list shows. Made once, when the transcript arrives,
    /// so correcting one line never moves the others.
    pub lines: Vec<Line>,
    /// The video's time, from 0 to its end.
    pub span: (f64, f64),
    /// The lines as heard (and corrected) while a song's lyrics are shown in
    /// their place; back when the box is emptied or Podcast is chosen.
    pub before_paste: Option<Vec<Line>>,
    /// How the lyrics were timed, shown under them: a sentence each.
    pub paste_note: Vec<String>,
    /// The lyrics the lines show, if any.
    pub matched_text: Option<String>,
}

impl KeptTranscript {
    pub fn new(source: PathBuf, transcript: Transcript, duration: f64) -> Self {
        let lines = correction::lines(&transcript.words);
        Self {
            source,
            transcript,
            lines,
            span: (0.0, duration),
            before_paste: None,
            paste_note: Vec::new(),
            matched_text: None,
        }
    }

    /// Every word, as heard or as corrected.
    pub fn words(&self) -> Vec<crate::domain::Word> {
        correction::words(&self.lines)
    }
}

#[derive(Debug, Clone, Default)]
pub struct AutoEditState {
    pub task: Option<AutoTask>,
    pub status: String,
    /// `None` while the running task's size is unknown.
    pub progress: Option<f32>,
    pub failed: bool,
    /// What the last cut saved first.
    pub output: Option<PathBuf>,
    /// The video being cut. Another one can be opened meanwhile.
    pub source: Option<PathBuf>,
    /// Its length, in seconds.
    pub duration: f64,
    /// The last video's transcript, kept so that changing the look or the
    /// cuts doesn't transcribe it again.
    pub transcript: Option<KeptTranscript>,
    /// The part length being typed while it isn't a valid length.
    pub part_text: Option<String>,
    /// A song's lyrics, pasted or typed: with Song chosen, the subtitles
    /// show exactly them, timed by the voice.
    pub real_text: String,
    /// The video they were written for, if one was open: another one doesn't
    /// get them.
    pub real_for: Option<PathBuf>,
    pub speech_ready: bool,
    pub speech_setup: SpeechSetup,
}

/// Taking the background away behind the people in Vertical's webcams.
#[derive(Debug, Clone, Default)]
pub struct CutoutState {
    pub ready: bool,
    /// What the running setup does, e.g. "Downloading… — 42%".
    pub setup: Option<String>,
    /// What the webcams last looked like without it.
    pub stills: Vec<Still>,
    /// Counts them, so the window shows each once.
    pub stills_count: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum LiveClipTransform {
    #[default]
    None,
    /// Cut at the frames selected.
    Exact,
    Vertical,
    /// As laid out when it was saved.
    Studio(StudioComposition),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum LiveClipState {
    #[default]
    Idle,
    Saving {
        output: PathBuf,
        temp: Option<PathBuf>,
        transform: LiveClipTransform,
        range: TimeRange,
    },
    Saved {
        output: PathBuf,
    },
    Failed {
        message: String,
    },
}

/// Downloads that may run at once: one per box on the Download page.
pub const MAX_DOWNLOADS: usize = 3;

/// One of Download's link boxes: what is typed into it, and what it does.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadBox {
    pub text: String,
    /// The link, being checked before it downloads.
    pub checking: Option<(SourceRequestId, SourceUrl)>,
    /// The download running from it.
    pub download: Option<u64>,
    /// Why its link couldn't be downloaded.
    pub problem: Option<String>,
}

impl DownloadBox {
    pub fn busy(&self) -> bool {
        self.checking.is_some() || self.download.is_some()
    }

    /// Whether its Download button can be pressed.
    pub fn can_start(&self) -> bool {
        !self.busy() && !self.text.trim().is_empty()
    }
}
/// Downloads listed, running or ended; the oldest ended ones go first.
pub const LISTED_DOWNLOADS: usize = 8;

/// A video being downloaded, or one that was. Each runs on its own, beside
/// the others, whatever the Download page shows meanwhile.
#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    /// The service's operation number.
    pub id: u64,
    pub url: SourceUrl,
    pub title: String,
    pub state: DownloadState,
    /// Saved without sound, as its site sent it: said, lest the sound look
    /// lost by Cliptera.
    pub silent: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadState {
    /// What it is doing, e.g. "Downloading… — 42%".
    Running {
        progress: String,
    },
    Finished {
        output: PathBuf,
    },
    Failed {
        error: SourceError,
    },
}

impl Download {
    pub fn is_running(&self) -> bool {
        matches!(self.state, DownloadState::Running { .. })
    }
}

/// A live recording. It is independent of the source shown in the UI: it
/// keeps its own URL, output folder, progress and cancellation, so browsing,
/// validating another source or clipping never stops or retargets it.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum RecordingState {
    #[default]
    Idle,
    Running {
        /// What is being recorded (title or URL), fixed at start.
        title: String,
        url: SourceUrl,
    },
    Finished {
        output: PathBuf,
    },
    Failed {
        error: SourceError,
    },
}

impl RecordingState {
    pub fn is_running(&self) -> bool {
        matches!(self, RecordingState::Running { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum RenderState {
    #[default]
    Idle,
    Running {
        job: JobId,
        output: PathBuf,
        progress: Progress,
    },
    Finished {
        output: PathBuf,
    },
    Failed {
        reason: String,
    },
    Cancelled,
}

/// The link field: the raw text and what offline parsing made of it.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlField {
    pub text: String,
    pub parsed: Result<SourceUrl, UrlError>,
}

impl Default for UrlField {
    fn default() -> Self {
        Self {
            text: String::new(),
            parsed: Err(UrlError::Empty),
        }
    }
}

impl UrlField {
    pub fn new(text: String) -> Self {
        let parsed = SourceUrl::parse(&text);
        Self { text, parsed }
    }
}

/// Lifecycle of validating an online source.
///
/// ```text
/// Idle ─validate─► Validating ─ok──► Ready(source)
///   ▲                   └──error──► Failed
///   └── a local file is opened (any state; a running inspection is cancelled)
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub enum RemoteStatus {
    #[default]
    Idle,
    Validating {
        request: SourceRequestId,
        url: SourceUrl,
    },
    Ready(Box<RemoteMediaSource>),
    Failed {
        /// The text that was validated.
        input: String,
        error: SourceError,
    },
}

impl RemoteStatus {
    pub fn pending_request(&self) -> Option<SourceRequestId> {
        match self {
            RemoteStatus::Validating { request, .. } => Some(*request),
            _ => None,
        }
    }
}

/// Overall state shown in the sidebar's status block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemStatusKind {
    Ready,
    Loading,
    Inspecting,
    MissingDependency,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemStatus {
    pub kind: SystemStatusKind,
    pub headline: String,
    pub detail: String,
}

impl SystemStatus {
    fn new(kind: SystemStatusKind, headline: &str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            headline: headline.to_owned(),
            detail: detail.into(),
        }
    }
}

/// How far Cliptera has got with checking its tools since it started: each
/// one it found is run once to see that it works. The loading screen waits
/// for this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Startup {
    /// Tools whose check is over, whatever it found.
    pub checked: usize,
    pub tools: usize,
}

impl Startup {
    /// 0 to 1.
    pub fn fraction(self) -> f32 {
        if self.tools == 0 {
            return 1.0;
        }
        self.checked as f32 / self.tools as f32
    }

    pub fn finished(self) -> bool {
        self.checked >= self.tools
    }
}

/// Position in Cliptera's core workflow:
/// OPEN → SELECT → CLIP → RENDER → DONE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkflowStage {
    Open,
    Select,
    Clip,
    Render,
    Done,
}

impl WorkflowStage {
    pub const ALL: [WorkflowStage; 5] = [
        WorkflowStage::Open,
        WorkflowStage::Select,
        WorkflowStage::Clip,
        WorkflowStage::Render,
        WorkflowStage::Done,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            WorkflowStage::Open => "Open",
            WorkflowStage::Select => "Select",
            WorkflowStage::Clip => "Clip",
            WorkflowStage::Render => "Render",
            WorkflowStage::Done => "Done",
        }
    }
}

/// Lifecycle of the (single) source file.
///
/// ```text
/// Empty ─open─► Opening ─validated─► Inspecting ─ok──► Ready(media)
///                  │                     └──────error─► Failed
///                  └──────────────────────────error────► Failed
/// ```
///
/// Opening another file from any state starts a new request; results for
/// the old request are ignored.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum MediaStatus {
    #[default]
    Empty,
    /// Checking that the path is a readable file.
    Opening {
        request: MediaRequestId,
        path: PathBuf,
    },
    /// ffprobe is running.
    Inspecting {
        request: MediaRequestId,
        path: PathBuf,
    },
    Ready(Media),
    Failed {
        path: PathBuf,
        error: MediaLoadError,
    },
}

impl MediaStatus {
    /// The request currently in flight, if any.
    pub fn pending_request(&self) -> Option<MediaRequestId> {
        match self {
            MediaStatus::Opening { request, .. } | MediaStatus::Inspecting { request, .. } => {
                Some(*request)
            }
            _ => None,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            MediaStatus::Empty => None,
            MediaStatus::Opening { path, .. }
            | MediaStatus::Inspecting { path, .. }
            | MediaStatus::Failed { path, .. } => Some(path),
            MediaStatus::Ready(media) => Some(&media.path),
        }
    }
}

/// What a page had open while another page was shown.
#[derive(Debug, Clone, Default)]
pub struct PageSource {
    pub media: MediaStatus,
    pub remote: RemoteStatus,
    pub url: UrlField,
    pub output_name: String,
    pub selection: Option<TimeRange>,
    pub selection_notice: Option<String>,
    pub download_notice: Option<String>,
    pub preview_error: Option<String>,
    /// Where a video from this computer was left.
    pub position: Timecode,
}

/// Where the user looks on the Clip Range of a video on this computer: with
/// the pointer over it, or dragging its mark or a handle.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// There are pictures of it, though the first may still be on its way.
    pub active: bool,
    /// The time there.
    pub at: Timecode,
    /// The preview stands there: its own picture is shown above the pointer,
    /// and none is taken for it.
    pub here: bool,
    /// The best one so far, shown above the pointer.
    pub picture: Option<Arc<VideoFrame>>,
    /// Something is dragged: the preview follows it, with these pictures. The
    /// player's frames are of where it still is.
    pub dragging: bool,
    /// Shown as the preview until the player has its own of the place.
    pub preview: Option<Arc<VideoFrame>>,
    /// Where the player is going, until its picture of it comes.
    pub going_to: Option<Timecode>,
}

#[derive(Debug)]
pub struct AppState {
    pub settings: Settings,
    pub mode: AppMode,
    /// The page whose source the fields below hold: the page shown, or the
    /// last one that opens videos while Edit or Settings is shown.
    pub source_page: AppMode,
    /// What the other pages have open.
    pub parked: Vec<(AppMode, PageSource)>,
    /// Local file lifecycle (ffprobe).
    pub media: MediaStatus,
    /// Online source lifecycle (yt-dlp). At most one of `media` and
    /// `remote` holds a source at a time; the controller clears the other
    /// when either starts.
    pub remote: RemoteStatus,
    pub url: UrlField,
    /// Optional output file name typed by the user.
    pub output_name: String,
    /// The range selected on the timeline, validated against the media.
    pub selection: Option<TimeRange>,
    /// Set by "Play Selection": pause once playback reaches this position.
    pub play_until: Option<Timecode>,
    pub render_state: RenderState,
    pub next_render_id: u64,
    pub playback: Playback,
    pub look: Look,
    /// The live stream open on Clip, from its start on, and the part of it
    /// chosen there.
    pub broadcast: Broadcast,
    pub live_clip: LiveClipState,
    /// Downloads, newest last; recordings live in [`Self::recording`].
    pub downloads: Vec<Download>,
    /// Download's link boxes.
    pub download_boxes: [DownloadBox; MAX_DOWNLOADS],
    pub recording: RecordingState,
    pub recording_progress: String,
    /// Shown when Download refuses an active live stream.
    pub download_notice: Option<String>,
    /// Why the last recent-range selection was shortened or rejected, or
    /// why the part chosen can't be clipped yet; cleared by the next
    /// successful selection.
    pub selection_notice: Option<String>,
    /// Index into [`STUDIO_RANGE_SECONDS`].
    pub studio_range: usize,
    pub auto: AutoEditState,
    pub edit: EditorState,
    /// The file Edit's project is saved in.
    pub project: ProjectState,
    pub director: DirectorState,
    pub cutout: CutoutState,
    pub live_progress: String,
    /// What to know about the last clip made from a live stream or a file.
    pub live_note: Option<String>,
    pub remote_progress: String,
    pub recording_stopping: bool,
    pub live_cancelling: bool,
    /// The player is handing over cached footage: it must keep its stream.
    pub live_copying: bool,
    /// Shown on every page until it is dismissed or a moment passes.
    pub notice: Option<Notice>,
    /// Counts notices, so each one is shown for its full time.
    pub notice_count: u64,
    /// What to know about the last finished clip.
    pub render_note: Option<String>,
    /// The clip being made, or the last one, is for Vertical.
    pub render_vertical: bool,
    /// Why the online preview doesn't play.
    pub preview_error: Option<String>,
    /// Close once the recording is saved.
    pub quit_when_saved: bool,
    /// Where an update of Cliptera stands.
    pub app_update: UpdateStatus,
    /// The update card was put away for this run.
    pub update_dismissed: bool,
    /// The media tools, unless the system's are used.
    pub media_tools: Option<MediaTools>,
    /// Why embedded playback is unavailable, if it is.
    pub player_unavailable: Option<String>,
    pub tools: Vec<ToolStatus>,
}

/// Lengths the Studio range box steps through.
pub const STUDIO_RANGE_SECONDS: [u32; 5] = [15, 30, 60, 120, 180];

impl AppState {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            mode: AppMode::default(),
            source_page: AppMode::default(),
            parked: Vec::new(),
            media: MediaStatus::Empty,
            remote: RemoteStatus::Idle,
            url: UrlField::default(),
            output_name: String::new(),
            selection: None,
            play_until: None,
            render_state: RenderState::Idle,
            next_render_id: 0,
            playback: Playback::new(),
            look: Look::default(),
            broadcast: Broadcast::default(),
            live_clip: LiveClipState::Idle,
            downloads: Vec::new(),
            download_boxes: Default::default(),
            recording: RecordingState::Idle,
            recording_progress: String::new(),
            download_notice: None,
            selection_notice: None,
            studio_range: 0,
            auto: AutoEditState::default(),
            edit: EditorState::default(),
            project: ProjectState::default(),
            director: DirectorState::default(),
            cutout: CutoutState::default(),
            live_progress: String::new(),
            live_note: None,
            remote_progress: String::new(),
            recording_stopping: false,
            live_cancelling: false,
            live_copying: false,
            notice: None,
            notice_count: 0,
            render_note: None,
            render_vertical: false,
            preview_error: None,
            quit_when_saved: false,
            app_update: UpdateStatus::default(),
            update_dismissed: false,
            media_tools: None,
            player_unavailable: None,
            tools: Vec::new(),
        }
    }

    /// Puts the source shown away for `page`.
    pub fn park_source(&mut self, page: AppMode) {
        let source = PageSource {
            media: std::mem::take(&mut self.media),
            remote: std::mem::take(&mut self.remote),
            url: std::mem::take(&mut self.url),
            output_name: std::mem::take(&mut self.output_name),
            selection: self.selection.take(),
            selection_notice: self.selection_notice.take(),
            download_notice: self.download_notice.take(),
            preview_error: self.preview_error.take(),
            position: self.playback.position,
        };
        self.parked.retain(|(owner, _)| *owner != page);
        self.parked.push((page, source));
    }

    /// Takes back what `page` had open, if anything.
    pub fn unpark_source(&mut self, page: AppMode) -> PageSource {
        let Some(at) = self.parked.iter().position(|(owner, _)| *owner == page) else {
            return PageSource::default();
        };
        self.parked.swap_remove(at).1
    }

    pub fn downloading(&self) -> bool {
        self.downloads.iter().any(Download::is_running)
    }

    pub fn running_downloads(&self) -> usize {
        self.downloads.iter().filter(|d| d.is_running()).count()
    }

    /// Whether `url` is being downloaded now.
    pub fn downloading_url(&self, url: &SourceUrl) -> bool {
        self.downloads
            .iter()
            .any(|d| d.is_running() && d.url == *url)
    }

    pub fn saving_live(&self) -> bool {
        matches!(self.live_clip, LiveClipState::Saving { .. })
    }

    /// Anything that runs the media tools. Each keeps its own source and
    /// settings, so the user works on meanwhile; only the tools can't change.
    pub fn working(&self) -> bool {
        self.unfinished().is_some()
    }

    /// What is running, if anything.
    pub fn unfinished(&self) -> Option<Unfinished> {
        let others: Vec<&'static str> = [
            (self.running_downloads() == 1, "a download"),
            (self.running_downloads() > 1, "downloads"),
            (self.running_render_id().is_some(), "a clip"),
            (self.saving_live(), "a live clip"),
            (
                self.auto.task == Some(AutoTask::Editing),
                "a video in Cuts & Subtitles",
            ),
            (self.auto.task == Some(AutoTask::Writing), "subtitles"),
            (
                self.auto.task == Some(AutoTask::Installing),
                "the subtitle setup",
            ),
            (self.cutout.setup.is_some(), "the background removal setup"),
            (self.edit.export.is_some(), "an export"),
            (self.director.setup.is_some(), "the Speaker View setup"),
            (self.director.analyzing(), "an analysis in Speaker View"),
            (self.director.rendering.is_some(), "a video in Speaker View"),
        ]
        .into_iter()
        .filter_map(|(running, name)| running.then_some(name))
        .collect();
        let recording = self.recording.is_running();
        (recording || !others.is_empty()).then_some(Unfinished { recording, others })
    }
    /// Length of the Studio range in seconds.
    pub fn studio_seconds(&self) -> u32 {
        STUDIO_RANGE_SECONDS[self.studio_range.min(STUDIO_RANGE_SECONDS.len() - 1)]
    }
    /// Of a live stream Vertical takes what is cached when saving; of a video the
    /// selected part.
    pub fn can_save_studio(&self) -> bool {
        let ready = match self.active_source() {
            Some(MediaSource::Local(media)) => {
                self.selection.is_some() && media.has_video() && !self.saving_live()
            }
            Some(MediaSource::Remote(source)) if !source.metadata.is_live() => {
                self.selection.is_some() && self.running_render_id().is_none()
            }
            Some(_) => self.playback.live_bounds().is_some() && !self.saving_live(),
            None => false,
        };
        ready && self.export_tools_ready()
    }
    /// Whether the Clip Range shown is a live stream's, from its start on.
    pub fn live_range(&self) -> bool {
        self.mode == AppMode::Clip && self.active_source().is_some_and(|s| s.is_live())
    }

    pub(crate) fn export_tools_ready(&self) -> bool {
        [ToolKind::Ffmpeg, ToolKind::Ffprobe]
            .iter()
            .all(|k| self.tool(*k).is_some_and(|t| t.is_available()))
    }
    pub fn can_save_live(&self) -> bool {
        let valid = match (self.selection, self.playback.live_bounds()) {
            (Some(range), Some((start, end))) => range.start() >= start && range.end() <= end,
            _ => false,
        };
        valid && !self.saving_live() && self.export_tools_ready()
    }

    /// The loaded media, once inspection has succeeded.
    pub fn loaded_media(&self) -> Option<&Media> {
        match &self.media {
            MediaStatus::Ready(media) => Some(media),
            _ => None,
        }
    }

    /// The source being worked on, local or online, once it is ready.
    pub fn active_source(&self) -> Option<MediaSource> {
        match (&self.media, &self.remote) {
            (MediaStatus::Ready(media), _) => Some(MediaSource::Local(media.clone())),
            (_, RemoteStatus::Ready(remote)) => Some(MediaSource::Remote((**remote).clone())),
            _ => None,
        }
    }

    pub fn tool(&self, kind: ToolKind) -> Option<&ToolStatus> {
        self.tools.iter().find(|status| status.kind == kind)
    }

    pub fn running_render_id(&self) -> Option<JobId> {
        match self.render_state {
            RenderState::Running { job, .. } => Some(job),
            _ => None,
        }
    }

    /// The overall status shown in the sidebar, derived from real state.
    /// Work in progress wins, then source errors, then dependency problems.
    pub fn system_status(&self) -> SystemStatus {
        use SystemStatusKind as Kind;
        if let LiveClipState::Saving { .. } = &self.live_clip {
            return SystemStatus::new(Kind::Loading, "Saving clip", "Writing clip output");
        }
        if matches!(self.render_state, RenderState::Running { .. }) {
            return SystemStatus::new(Kind::Loading, "Rendering", "Writing clip output");
        }
        if self.edit.export.is_some() {
            return SystemStatus::new(Kind::Loading, "Exporting", "Writing the edited video");
        }
        if self.auto.task.is_some() {
            return SystemStatus::new(Kind::Loading, "Cuts & Subtitles", self.auto.status.clone());
        }
        match self.running_downloads() {
            0 => {}
            1 => {
                return SystemStatus::new(Kind::Loading, "Downloading", "1 download in progress");
            }
            n => {
                return SystemStatus::new(
                    Kind::Loading,
                    "Downloading",
                    format!("{n} downloads in progress"),
                );
            }
        }
        if let RecordingState::Running { title, .. } = &self.recording {
            return SystemStatus::new(
                Kind::Loading,
                if self.recording_stopping {
                    "Saving recording"
                } else {
                    "Recording"
                },
                // One of them, so that the progress can be translated.
                if self.recording_progress.is_empty() {
                    title.clone()
                } else {
                    self.recording_progress.clone()
                },
            );
        }
        match (&self.media, &self.remote) {
            (MediaStatus::Opening { path, .. }, _) => {
                return SystemStatus::new(Kind::Loading, "Loading", file_label(path));
            }
            (MediaStatus::Inspecting { path, .. }, _) => {
                return SystemStatus::new(Kind::Inspecting, "Inspecting", file_label(path));
            }
            (_, RemoteStatus::Validating { url, .. }) => {
                return SystemStatus::new(
                    Kind::Inspecting,
                    "Inspecting",
                    format!("Checking {}", url.host()),
                );
            }
            (MediaStatus::Failed { .. }, _) => {
                return SystemStatus::new(Kind::Error, "Error", MediaLoadError::TITLE);
            }
            (_, RemoteStatus::Failed { .. }) => {
                return SystemStatus::new(Kind::Error, "Error", SourceError::TITLE);
            }
            _ => {}
        }

        let required = [ToolKind::Ffmpeg, ToolKind::Ffprobe, ToolKind::YtDlp];
        let missing = required
            .iter()
            .filter_map(|kind| self.tool(*kind))
            .any(|status| matches!(status.availability, ToolAvailability::Unavailable { .. }));
        if missing {
            // Short: the sidebar shows one line. The URL status and the log
            // explain the consequences.
            return SystemStatus::new(
                Kind::MissingDependency,
                "Missing dependency",
                "One or more required tools are unavailable",
            );
        }
        let checking = self
            .tools
            .iter()
            .any(|status| matches!(status.availability, ToolAvailability::Checking { .. }));
        if checking || self.tools.is_empty() {
            return SystemStatus::new(Kind::Loading, "Loading", "Checking dependencies");
        }
        SystemStatus::new(Kind::Ready, "Ready", "Everything is ready")
    }

    /// How far the tool checks are; see [`Startup`].
    pub fn startup(&self) -> Startup {
        let checking =
            |status: &&ToolStatus| matches!(status.availability, ToolAvailability::Checking { .. });
        Startup {
            checked: self.tools.len() - self.tools.iter().filter(checking).count(),
            tools: self.tools.len(),
        }
    }

    /// Derives the current workflow stage from the state.
    pub fn stage(&self) -> WorkflowStage {
        if matches!(self.render_state, RenderState::Running { .. }) {
            WorkflowStage::Render
        } else if matches!(self.render_state, RenderState::Finished { .. })
            && self.selection.is_none()
        {
            WorkflowStage::Done
        } else if self.active_source().is_none() {
            WorkflowStage::Open
        } else if self.selection.is_none() {
            WorkflowStage::Select
        } else {
            WorkflowStage::Clip
        }
    }
}

fn file_label(path: &Path) -> String {
    crate::domain::media::file_name_lossy(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::media::tests::bare_media;
    use crate::domain::{ThemeMode, Timecode};

    #[test]
    fn new_state_is_empty_and_keeps_settings() {
        let settings = Settings {
            theme: ThemeMode::Dark,
            ..Settings::default()
        };
        let state = AppState::new(settings.clone());
        assert_eq!(state.settings, settings);
        assert_eq!(state.media, MediaStatus::Empty);
        assert!(state.loaded_media().is_none());
        assert!(state.selection.is_none());
        assert!(!state.playback.has_media());
        assert_eq!(state.stage(), WorkflowStage::Open);
    }

    #[test]
    fn media_status_accessors() {
        let failed = MediaStatus::Failed {
            path: PathBuf::from("/x.mp4"),
            error: MediaLoadError::NotFound(PathBuf::from("/x.mp4")),
        };
        assert_eq!(failed.path(), Some(Path::new("/x.mp4")));
        assert_eq!(failed.pending_request(), None);
        assert_eq!(MediaStatus::Empty.path(), None);
        let ready = MediaStatus::Ready(bare_media("/y.mkv", 1_000));
        assert_eq!(ready.path(), Some(Path::new("/y.mkv")));
    }

    #[test]
    fn stage_follows_the_workflow() {
        let mut state = AppState::new(Settings::default());
        state.media = MediaStatus::Ready(bare_media("in.mp4", 10_000));
        assert_eq!(state.stage(), WorkflowStage::Select);

        state.selection = Some(TimeRange::new(Timecode::ZERO, Timecode::from_millis(500)).unwrap());
        assert_eq!(state.stage(), WorkflowStage::Clip);

        state.render_state = RenderState::Running {
            job: JobId::new(1),
            output: PathBuf::from("out.mp4"),
            progress: Progress::default(),
        };
        assert_eq!(state.stage(), WorkflowStage::Render);

        state.render_state = RenderState::Finished {
            output: PathBuf::from("out.mp4"),
        };
        state.selection = None;
        assert_eq!(state.stage(), WorkflowStage::Done);
    }

    #[test]
    fn stage_indices_match_order() {
        for (i, stage) in WorkflowStage::ALL.iter().enumerate() {
            assert_eq!(stage.index(), i);
        }
    }

    mod system_status {
        use super::*;
        use crate::domain::source::{RemoteMediaInfo, SourceUrl};
        use crate::services::source::SourceRequestId;
        use crate::services::tools::ToolSource;

        fn tool(kind: ToolKind, availability: ToolAvailability) -> ToolStatus {
            ToolStatus { kind, availability }
        }

        fn available(kind: ToolKind) -> ToolStatus {
            tool(
                kind,
                ToolAvailability::Available {
                    path: PathBuf::from("/bin/x"),
                    source: ToolSource::SystemPath,
                    version: "x".into(),
                },
            )
        }

        fn missing(kind: ToolKind) -> ToolStatus {
            tool(
                kind,
                ToolAvailability::Unavailable {
                    source: ToolSource::SystemPath,
                    reason: "not found on PATH".into(),
                },
            )
        }

        fn ready_state() -> AppState {
            let mut state = AppState::new(Settings::default());
            state.tools = vec![
                available(ToolKind::Ffmpeg),
                available(ToolKind::Ffprobe),
                available(ToolKind::YtDlp),
                tool(ToolKind::Libmpv, ToolAvailability::NotIntegrated),
            ];
            state
        }

        #[test]
        fn new_state_defaults() {
            let state = AppState::new(Settings::default());
            assert_eq!(state.mode, AppMode::Clip);
            assert_eq!(state.remote, RemoteStatus::Idle);
            assert_eq!(state.url, UrlField::default());
            assert!(state.active_source().is_none());
            assert_eq!(state.system_status().kind, SystemStatusKind::Loading);
        }

        #[test]
        fn ready_when_every_required_tool_works() {
            let status = ready_state().system_status();
            assert_eq!(status.kind, SystemStatusKind::Ready);
            assert_eq!(status.detail, "Everything is ready");
        }

        #[test]
        fn missing_dependencies_use_generic_ui_text() {
            let mut state = ready_state();
            state.tools[2] = missing(ToolKind::YtDlp);
            let status = state.system_status();
            assert_eq!(status.kind, SystemStatusKind::MissingDependency);
            assert_eq!(status.detail, "One or more required tools are unavailable");

            state.tools[0] = missing(ToolKind::Ffmpeg);
            assert_eq!(
                state.system_status().detail,
                "One or more required tools are unavailable"
            );
        }

        #[test]
        fn work_in_progress_and_errors_take_priority() {
            let mut state = ready_state();
            state.tools[0] = missing(ToolKind::Ffmpeg);
            state.remote = RemoteStatus::Validating {
                request: SourceRequestId::from_raw(1),
                url: SourceUrl::parse("https://youtu.be/x").unwrap(),
            };
            assert_eq!(state.system_status().kind, SystemStatusKind::Inspecting);

            state.remote = RemoteStatus::Failed {
                input: "https://youtu.be/x".into(),
                error: SourceError::Network("down".into()),
            };
            assert_eq!(state.system_status().kind, SystemStatusKind::Error);

            state.remote = RemoteStatus::Idle;
            state.media = MediaStatus::Opening {
                request: crate::services::media::tests::request_id(1),
                path: PathBuf::from("/v/a.mkv"),
            };
            let status = state.system_status();
            assert_eq!(status.kind, SystemStatusKind::Loading);
            assert_eq!(status.detail, "a.mkv");
        }

        #[test]
        fn startup_is_over_when_no_tool_is_being_checked() {
            let mut state = ready_state();
            assert_eq!(
                state.startup(),
                Startup {
                    checked: 4,
                    tools: 4
                }
            );
            assert!(state.startup().finished());
            for status in &mut state.tools[..2] {
                status.availability = ToolAvailability::Checking {
                    path: PathBuf::from("/bin/x"),
                    source: ToolSource::SystemPath,
                };
            }
            let startup = state.startup();
            assert_eq!(
                startup,
                Startup {
                    checked: 2,
                    tools: 4
                }
            );
            assert!(!startup.finished());
            assert_eq!(startup.fraction(), 0.5);
            // A tool that doesn't work has been checked all the same.
            state.tools[0] = missing(ToolKind::Ffmpeg);
            state.tools[1] = available(ToolKind::Ffprobe);
            assert!(state.startup().finished());
            assert_eq!(state.startup().fraction(), 1.0);
            // Nothing to check.
            state.tools.clear();
            assert!(state.startup().finished());
            assert_eq!(state.startup().fraction(), 1.0);
        }

        #[test]
        fn remote_ready_is_the_active_source() {
            let mut state = ready_state();
            state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
                SourceUrl::parse("https://kick.com/a").unwrap(),
                RemoteMediaInfo::default(),
            )));
            assert!(matches!(
                state.active_source(),
                Some(MediaSource::Remote(_))
            ));
            assert_eq!(state.stage(), WorkflowStage::Select);
        }
    }
}
