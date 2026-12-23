//! The application controller: applies [`Action`]s to [`AppState`] and
//! coordinates services. Contains no UI code and performs no blocking I/O:
//! long-running work is started through services and its results come back
//! as [`Action::Service`] events.

mod auto_edit;
mod broadcast;
mod cutout;
mod director;
mod downloads;
mod editor;
mod look;
mod online;
mod players;
mod project;
mod update;

pub use director::{thumb_key, DirectorParts, DirectorPlayerFactory};
pub use editor::{EditPlayers, EditPlayersFactory, EditorParts, LayerPlayerFactory, LayerSinks};
pub use players::PlayerFactory;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::live_recovery::LiveRecovery;

use crate::domain::clip::{safe_file_stem, validate_output_name, with_output_extension};
use crate::domain::feedback;
use crate::domain::media::{file_name_lossy, has_video_extension};
use crate::domain::source::{RemoteMediaSource, SourcePlatform, SourceUrl};
use crate::domain::update::MediaTools;
use crate::domain::{
    Anchor, Clip, JobId, Media, MediaSource, Playback, PlaybackStatus, Recent, Settings,
    StudioComposition, TimeRange, Timecode, VideoQuality,
};
use crate::services::auto_edit::AutoEditService;
use crate::services::background::ServiceEvent;
use crate::services::cutout::CutoutService;
use crate::services::desktop::Desktop;
use crate::services::encoding;
use crate::services::media::{MediaEvent, MediaLoadError, MediaService};
use crate::services::operation::CachedCut;
use crate::services::playback::{
    CaptureSink, FrameSink, PlaybackBackend, PlaybackError, PlaybackEvent, PreviewMedia,
};
use crate::services::render::{RenderEvent, RenderService};
use crate::services::settings::SettingsService;
use crate::services::source::{
    LiveClipRequest, OnlineClipRequest, OnlineOperationKind, OnlineTransferRequest, SavedFile,
    SourceError, SourceEvent, SourceService,
};
use crate::services::tools::{ToolAvailability, ToolKind, ToolService, ToolSource};

use super::action::{Action, Update};
use super::project::ProjectAction;
use super::state::{
    AppMode, AppState, Download, DownloadBox, DownloadState, LiveClipState, LiveClipTransform,
    MediaStatus, Notice, NoticeKind, RecordingState, RemoteStatus, RenderState, UrlField,
    LISTED_DOWNLOADS, MAX_DOWNLOADS, STUDIO_RANGE_SECONDS,
};

const MIN_SELECTION_MICROS: u64 = 10_000;
/// Copying five minutes of footage out of memory takes a second or two.
const LONGEST_COPY: Duration = Duration::from_secs(60);
const LIVE_DOWNLOAD_NOTICE: &str =
    "This is an active live stream. Download is for finished videos; use Record to capture a live stream.";

pub struct AppController {
    state: AppState,
    settings: SettingsService,
    tools: ToolService,
    media: MediaService,
    sources: SourceService,
    player: Option<Box<dyn PlaybackBackend>>,
    /// The Clip Range's pictures; none in tests that don't ask.
    thumbnails: Option<crate::services::thumbnails::Thumbnails>,
    /// The small versions of the online videos that are open.
    small: Vec<look::Small>,
    trail: online::Trail,
    render: RenderService,
    auto_edit: AutoEditService,
    /// Takes webcams' backgrounds away; none in tests that don't ask.
    cutout: Option<CutoutService>,
    /// Speaker View; none in tests that don't ask.
    director: Option<DirectorParts>,
    remote_clip_job: Option<JobId>,
    live_cache: Option<tempfile::TempDir>,
    live_recovery: LiveRecovery,
    /// The broadcast of the live stream open on Clip.
    followed: broadcast::Followed,
    /// When the player began copying footage for a live clip.
    live_copy_started: Option<Instant>,
    /// The player plays on, sound only, for a page that doesn't show it.
    picture_hidden: bool,
    /// Paused for Edit's preview: it plays again when its page is back.
    resume_on_show: bool,
    /// The players of pages not shown, each with its video.
    parked_players: Vec<players::ParkedPlayer>,
    /// Players with nothing loaded, for pages that need one.
    spare_players: Vec<Box<dyn PlaybackBackend>>,
    /// Makes a player for a page that has none; without it the pages share one.
    new_player: Option<PlayerFactory>,
    /// Where every player's frames go.
    frame_sink: Option<std::sync::Arc<FrameSink>>,
    /// A page with a source of its own, shown once the player has handed
    /// over the live footage it is copying.
    next_page: Option<AppMode>,
    /// Recordings left by an earlier run have been looked for.
    recovered: bool,
    editor: EditorParts,
    /// Saves and opens projects; none in tests that don't ask.
    projects: Option<project::Projects>,
    desktop: Box<dyn Desktop>,
    /// Why the computer is kept awake.
    awake_for: Option<String>,
    /// Looks for newer versions of Cliptera; none in tests that don't ask.
    updates: Option<crate::services::update::UpdateService>,
    /// The running update check started by itself, so failing is no news.
    update_quietly: bool,
}

impl AppController {
    /// Loads settings and starts tool discovery; always succeeds (problems
    /// are logged and defaults are used).
    // Called once, by the composition root.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: SettingsService,
        tools: ToolService,
        media: MediaService,
        sources: SourceService,
        player: Result<Box<dyn PlaybackBackend>, PlaybackError>,
        render: RenderService,
        auto_edit: AutoEditService,
        editor: EditorParts,
        desktop: Box<dyn Desktop>,
    ) -> Self {
        let mut state = AppState::new(settings.load_or_default());
        state.edit = editor::editor_state();
        let player = match player {
            Ok(player) => Some(player),
            Err(err) => {
                tracing::warn!("Embedded playback is unavailable: {err}");
                state.player_unavailable = Some(err.to_string());
                None
            }
        };
        let mut controller = Self {
            state,
            settings,
            tools,
            media,
            sources,
            player,
            thumbnails: None,
            small: Vec::new(),
            trail: online::Trail::default(),
            render,
            auto_edit,
            cutout: None,
            director: None,
            remote_clip_job: None,
            live_cache: None,
            live_recovery: LiveRecovery::default(),
            followed: broadcast::Followed::default(),
            live_copy_started: None,
            picture_hidden: false,
            resume_on_show: false,
            parked_players: Vec::new(),
            spare_players: Vec::new(),
            new_player: None,
            frame_sink: None,
            next_page: None,
            recovered: false,
            editor,
            projects: None,
            desktop,
            awake_for: None,
            updates: None,
            update_quietly: false,
        };
        controller.refresh_tools();
        controller.refresh_speech();
        controller.apply_hardware_decoding();
        encoding::allow_card(controller.state.settings.hardware_encoding);
        controller
    }

    /// Cliptera runs with media tools it keeps up to date itself.
    pub fn set_media_tools(&mut self, tools: MediaTools) {
        self.state.media_tools = Some(tools);
    }

    /// Cliptera stopped while the graphics card decoded video last time.
    /// Its decoder may be what took Cliptera down, so the processor decodes
    /// from now on, until the user switches the card back on.
    pub fn decoder_crashed(&mut self) {
        if !self.state.settings.hardware_decoding {
            return;
        }
        self.update_settings(|s| s.hardware_decoding = false);
        self.apply_hardware_decoding();
        self.problem(
            "Cliptera closed unexpectedly last time",
            "It happened while the graphics card was decoding video, so the processor decodes it now. You can switch the graphics card back on in Settings.",
        );
    }

    /// Asks the player for the current frame at full resolution.
    pub fn capture_frame(&mut self, sink: CaptureSink) -> Result<(), PlaybackError> {
        match &mut self.player {
            Some(player) => player.capture_frame(sink),
            None => Err(PlaybackError::Unavailable(
                "playback is not available".into(),
            )),
        }
    }

    /// Releases the player. Called once when the UI closes.
    pub fn shutdown(&mut self) {
        if let Some(job) = self.state.running_render_id() {
            let _ = self.render.cancel(job);
        }
        self.auto_edit.cancel();
        if let Some(cutout) = &mut self.cutout {
            cutout.cancel_setup();
        }
        self.leave_project();
        self.editor.shutdown();
        if let Some(director) = &mut self.director {
            director.shutdown();
        }
        self.sources.cancel();
        self.sources.cancel_clip();
        self.sources.cancel_transfers();
        // What was recorded stays on disk and is saved the next time.
        self.sources.leave_recording();
        self.sources.cancel_live_clip();
        self.sources.leave_broadcast();
        self.remote_clip_job = None;
        // The other pages' players too: one may still be playing its sound.
        self.new_player = None;
        self.parked_players.clear();
        self.spare_players.clear();
        if let Some(mut thumbnails) = self.thumbnails.take() {
            thumbnails.shutdown();
        }
        self.small.clear();
        self.sources.forget_copies(|_| false);
        if self.player.take().is_some() {
            tracing::debug!("Player shut down");
            self.live_cache = None;
        }
        if self.awake_for.take().is_some() {
            self.desktop.keep_awake(None);
        }
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn settings_location(&self) -> String {
        self.settings.location()
    }

    pub fn dispatch(&mut self, action: Action) -> Update {
        let mut update = self.handle(action);
        if !self.state.live_copying {
            if let Some(page) = self.next_page.take() {
                update = match self.set_mode(page) {
                    Update::Nothing => update,
                    _ => Update::Mode,
                };
            }
        }
        self.settle_broadcast();
        self.forget_small();
        self.keep_awake();
        // The playhead moving changes nothing that is saved.
        if !matches!(
            update,
            Update::Nothing | Update::EditPosition | Update::Look
        ) {
            self.settle_project();
        }
        update
    }

    /// The computer stays awake while something runs that sleep would break.
    fn keep_awake(&mut self) {
        let why = self.state.unfinished().map(|work| work.reason());
        if why != self.awake_for {
            self.desktop.keep_awake(why.as_deref());
            self.awake_for = why;
        }
    }

    fn handle(&mut self, action: Action) -> Update {
        // A project dropped on the window, or chosen among videos, is opened.
        if let Action::OpenDroppedFiles(paths) = &action {
            if let Some(project) = self.project_among(paths) {
                return self.on_project_action(ProjectAction::Open(project));
            }
        }
        if let (AppMode::Edit, Action::OpenDroppedFiles(paths)) = (self.state.mode, &action) {
            // Adds to the edit; the open source stays.
            return self.drop_into_edit(paths.clone());
        }
        if let (AppMode::Director, Action::OpenDroppedFiles(paths)) = (self.state.mode, &action) {
            return self.drop_into_director(paths.clone());
        }
        // Settings and Download show no video: one opened from there (Ctrl+O,
        // or dropped on the window) is shown on Clip.
        if matches!(self.state.mode, AppMode::Settings | AppMode::Download)
            && matches!(
                &action,
                Action::OpenMedia(_) | Action::OpenRecent(_) | Action::OpenDroppedFiles(_)
            )
        {
            self.set_mode(AppMode::Clip);
            if self.state.mode != AppMode::Clip {
                // Clip waits for the live clip being copied.
                return self.problem(
                    "One moment",
                    "The live clip is still being copied from the stream",
                );
            }
            self.handle(action);
            return Update::Mode;
        }
        if self.state.live_copying
            && matches!(
                &action,
                Action::OpenMedia(_)
                    | Action::OpenRecent(_)
                    | Action::OpenDroppedFiles(_)
                    | Action::ValidateUrl
                    | Action::ClearSource
                    | Action::GoToLive
                    | Action::SetVideoQuality(_)
            )
        {
            return self.problem(
                "One moment",
                "The live clip is still being copied from the stream",
            );
        }
        // Whatever runs goes on with the tools it started with.
        if self.state.working()
            && matches!(&action, Action::SetToolPath(_, _) | Action::RefreshTools)
        {
            return self.problem("Not now", "Finish or cancel what is running first");
        }
        match action {
            Action::SetToolPath(kind, path) => {
                self.update_settings(|s| match kind {
                    ToolKind::Ffmpeg => s.tools.ffmpeg = path,
                    ToolKind::Ffprobe => s.tools.ffprobe = path,
                    ToolKind::YtDlp => s.tools.yt_dlp = path,
                    ToolKind::Libmpv => {}
                });
                self.refresh_tools();
                Update::Settings
            }
            Action::StopRecording => {
                if self.state.recording.is_running() && !self.state.recording_stopping {
                    self.sources.stop_recording();
                    self.state.recording_stopping = true;
                    self.state.recording_progress = "Finishing recording…".into();
                    Update::Source
                } else {
                    Update::Nothing
                }
            }
            Action::CancelRecording => {
                if !self.state.recording.is_running() {
                    return Update::Nothing;
                }
                self.sources.cancel_recording();
                tracing::warn!("Recording cancelled");
                self.state.recording = RecordingState::Idle;
                self.state.recording_stopping = false;
                self.state.recording_progress = "Recording cancelled".into();
                Update::Source
            }
            Action::CancelLiveClip => self.cancel_live_clip(),
            Action::SetTheme(theme) => self.update_settings(|s| s.theme = theme),
            Action::SetLanguage(language) => self.update_settings(|s| s.language = language),
            Action::SetDefaultRenderMode(mode) => {
                self.update_settings(|s| s.output.default_mode = mode)
            }
            Action::SetVideoQuality(quality) => {
                let update = self.update_settings(|s| s.download.quality = quality);
                if update != Update::Nothing {
                    if let RemoteStatus::Ready(source) = &self.state.remote {
                        if self.previews_on(self.state.mode, source.metadata.is_live()) {
                            let source = (**source).clone();
                            self.load_remote_into_player(&source);
                        }
                    }
                }
                update
            }
            Action::SetAudioOnly(enabled) => {
                self.update_settings(|s| s.download.audio_only = enabled)
            }
            Action::SetVertical(enabled) => self.update_settings(|s| s.download.vertical = enabled),
            Action::SetWatch(watch) => self.set_watch(watch),
            Action::RefreshTools => {
                self.refresh_tools();
                Update::Tools
            }
            Action::OpenMedia(path) => self.open_media(path),
            Action::OpenRecent(target) => self.open_recent(target),
            Action::ForgetRecent => self.update_settings(|s| s.recent.clear()),
            Action::OpenDroppedFiles(paths) => self.open_dropped(paths),
            Action::Service(ServiceEvent::AutoEdit(event)) => self.on_auto_edit_event(event),
            Action::Service(ServiceEvent::Cutout(event)) => self.on_cutout_event(event),
            Action::Service(ServiceEvent::Editor(event)) => self.on_editor_event(event),
            Action::Service(ServiceEvent::EditPlayback(event)) => self.on_edit_playback(event),
            Action::Service(ServiceEvent::Director(event)) => self.on_director_event(*event),
            Action::Service(ServiceEvent::DirectorPlayback(event)) => {
                self.on_director_playback(event)
            }
            Action::Service(ServiceEvent::Project(event)) => self.on_project_event(*event),
            Action::Service(ServiceEvent::Media(event)) => self.on_media_event(event),
            Action::Service(ServiceEvent::Source(event)) => self.on_source_event(event),
            Action::Service(ServiceEvent::Playback(event)) => {
                let update = self.on_playback_event(event);
                self.settle_look();
                update
            }
            Action::Service(ServiceEvent::Render(event)) => self.on_render_event(event),
            Action::Service(ServiceEvent::Update(event)) => self.on_update_event(event),
            Action::Service(ServiceEvent::Thumbnail(thumbnail)) => self.on_thumbnail(thumbnail),
            Action::LookAt { fraction, dragging } => self.look_at(fraction, dragging),
            Action::LookAway => self.look_away(),
            Action::Service(ServiceEvent::Tool(event)) => {
                match ToolService::apply(&mut self.state.tools, event) {
                    Some(status) if status.is_available() => tracing::info!("{status}"),
                    Some(status) => tracing::warn!("{status}"),
                    None => return Update::Nothing,
                }
                self.recover_recordings();
                // A project opened before the tools were checked.
                self.request_thumbs();
                Update::Tools
            }
            Action::SetMode(mode) => self.set_mode(mode),
            Action::UrlEdited(text) => {
                if text == self.state.url.text {
                    return Update::Nothing;
                }
                self.state.url = UrlField::new(text);
                Update::Source
            }
            Action::ValidateUrl => self.validate_url(),
            Action::ClearSource => self.clear_source(),
            Action::RecordLink => self.record_link(),
            Action::GoToLive => self.go_to_live(),
            Action::StartDownload => self.start_all_boxes(),
            Action::DownloadBoxEdited { slot, text } => self.edit_box(slot, text),
            Action::StartBox(slot) => self.start_box(slot),
            Action::CancelBox(slot) => self.cancel_box(slot),
            Action::StartRecording => self.start_recording(),
            Action::CancelOnlineOperation => {
                // Downloads only; a recording has its own Cancel.
                let running: Vec<u64> = self
                    .state
                    .downloads
                    .iter()
                    .filter(|d| d.is_running())
                    .map(|d| d.id)
                    .collect();
                let checking = self.cancel_box_checks();
                if running.is_empty() {
                    return if checking {
                        Update::Source
                    } else {
                        Update::Nothing
                    };
                }
                for id in running {
                    self.cancel_download(id);
                }
                Update::Source
            }
            Action::CancelDownload(id) => {
                if self.cancel_download(id) {
                    Update::Source
                } else {
                    Update::Nothing
                }
            }
            Action::ClearDownloads => {
                let before = self.state.downloads.len();
                self.state.downloads.retain(Download::is_running);
                if self.state.downloads.len() == before {
                    Update::Nothing
                } else {
                    Update::Source
                }
            }
            Action::SetStudioCrop { cam, crop } => self.update_settings(|s| {
                s.studio_layout.set_crop(cam, crop);
            }),
            Action::PlaceStudioBox { which, place } => self.update_settings(|s| {
                s.studio_layout.place(which, place);
            }),
            Action::AddStudioCam => self.update_settings(|s| {
                s.studio_layout.add_cam();
            }),
            Action::SetStudioCutOut { cam, on } => self.set_cut_out(cam, on),
            Action::LookAtPeople(picture) => self.look_at_people(picture),
            Action::RemoveStudioCam(cam) => {
                let update = self.update_settings(|s| {
                    s.studio_layout.remove_cam(cam);
                });
                self.settle_cutout();
                update
            }
            Action::ArrangeStudio(arrangement) => self.update_settings(|s| {
                s.studio_layout.arrange(arrangement);
            }),
            Action::SetStudioSourceAspect(aspect) => self.update_settings(|s| {
                s.studio_layout.set_source_aspect(aspect);
            }),
            Action::SetStudioSettings(studio) => self.update_settings(|s| s.studio = studio),
            Action::SetEditSettings(edit) => self.update_settings(|s| s.edit = edit),
            Action::SetSubtitleSettings(subtitles) => {
                self.update_settings(|s| s.subtitles = subtitles)
            }
            Action::StepStudioRange(longer) => {
                let last = STUDIO_RANGE_SECONDS.len() - 1;
                let next = match longer {
                    true => (self.state.studio_range + 1).min(last),
                    false => self.state.studio_range.saturating_sub(1),
                };
                if next == self.state.studio_range {
                    return Update::Nothing;
                }
                self.state.studio_range = next;
                Update::Playback
            }
            Action::SaveStudioClip => self.save_vertical(),
            Action::SetOutputDirectory(directory) => {
                match &directory {
                    Some(dir) => tracing::info!("Output location set to {}", dir.display()),
                    None => tracing::info!("Output location reset to the source folder"),
                }
                self.update_settings(|s| s.output.directory = directory)
            }
            Action::OutputNameEdited(name) => {
                if name == self.state.output_name {
                    return Update::Nothing;
                }
                self.state.output_name = name;
                Update::OutputName
            }
            Action::TogglePlay => self.toggle_play(),
            Action::SeekTo(position) => {
                if !self.state.playback.has_media() {
                    return Update::Nothing;
                }
                // Looked elsewhere: it no longer stops at the clip's end.
                self.state.play_until = None;
                self.go_to("seek", position);
                Update::Playback
            }
            Action::SeekBy(seconds) => self.seek_by(seconds),
            Action::SetVolume(volume) => {
                self.with_player("set the volume", |p| p.set_volume(volume));
                Update::Nothing
            }
            Action::ToggleMute => {
                let muted = !self.state.playback.muted;
                self.with_player("mute", |p| p.set_muted(muted));
                Update::Nothing
            }
            Action::SeekFraction(fraction) if self.state.live_range() => self.seek_live(fraction),
            Action::SeekFraction(fraction) => {
                let Some(position) = self.fraction_to_timecode(fraction) else {
                    return Update::Nothing;
                };
                self.state.play_until = None;
                if self.live_source() {
                    self.with_player("seek", |p| p.seek(position));
                    return Update::Nothing;
                }
                self.go_to("seek", position);
                Update::Playback
            }
            Action::SetSelectionStartFraction(fraction) if self.state.live_range() => {
                self.drag_live(true, fraction)
            }
            Action::SetSelectionEndFraction(fraction) if self.state.live_range() => {
                self.drag_live(false, fraction)
            }
            Action::TypeSelectionStart(text) => self.type_live(true, &text),
            Action::TypeSelectionEnd(text) => self.type_live(false, &text),
            Action::NudgeSelectionStart(seconds) => self.nudge_live(true, seconds),
            Action::NudgeSelectionEnd(seconds) => self.nudge_live(false, seconds),
            Action::ShowSelectionStart => self.show_selection_edge(true),
            Action::ShowSelectionEnd => self.show_selection_edge(false),
            Action::SetSelectionStartFraction(fraction) => {
                let Some(position) = self.fraction_to_timecode(fraction) else {
                    return Update::Nothing;
                };
                self.set_selection_start(position)
            }
            Action::SetSelectionEndFraction(fraction) => {
                let Some(position) = self.fraction_to_timecode(fraction) else {
                    return Update::Nothing;
                };
                self.set_selection_end(position)
            }
            Action::DismissNotice => {
                self.state.notice = None;
                Update::Notice
            }
            Action::ShowInFolder(path) => {
                self.desktop.show_in_folder(&path);
                Update::Nothing
            }
            Action::SendFeedback => {
                self.desktop.open_link(&feedback::form_link(
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                ));
                Update::Nothing
            }
            Action::CheckForUpdates { automatic } => self.check_for_updates(automatic),
            Action::InstallUpdate => self.install_update(),
            Action::DismissUpdate => {
                self.state.update_dismissed = true;
                Update::AppUpdate
            }
            Action::RestartToUpdate => self.restart_to_update(),
            Action::ShowReleaseNotes => self.show_release_notes(),
            Action::SetAutomaticUpdates(on) => self.set_automatic_updates(on),
            Action::SetHardwareDecoding(on) => {
                let update = self.update_settings(|s| s.hardware_decoding = on);
                self.apply_hardware_decoding();
                update
            }
            Action::SetHardwareEncoding(on) => {
                let update = self.update_settings(|s| s.hardware_encoding = on);
                encoding::allow_card(on);
                update
            }
            Action::SaveAndQuit => {
                self.state.quit_when_saved = true;
                if self.state.recording.is_running() && !self.state.recording_stopping {
                    self.sources.stop_recording();
                    self.state.recording_stopping = true;
                    self.state.recording_progress = "Finishing recording…".into();
                }
                Update::Source
            }
            Action::StayOpen => {
                self.state.quit_when_saved = false;
                self.stay_without_restarting();
                Update::Source
            }
            Action::RetryPreview => self.retry_preview(),
            Action::MarkSelectionStart if self.state.live_range() => self.mark_live(true),
            Action::MarkSelectionEnd if self.state.live_range() => self.mark_live(false),
            Action::MarkSelectionStart => {
                if !self.has_clip_range() {
                    return Update::Nothing;
                }
                self.set_selection_start(self.state.playback.position)
            }
            Action::MarkSelectionEnd => {
                if !self.has_clip_range() {
                    return Update::Nothing;
                }
                self.set_selection_end(self.state.playback.position)
            }
            Action::SelectRecent(seconds) => self.select_recent(seconds),
            Action::ClipLast(text) => self.clip_last(&text),
            Action::ResetSelection if self.state.live_range() => self.forget_live_part(),
            Action::ResetSelection => self.reset_selection(),
            Action::PlaySelection if self.state.live_range() => self.play_live_part(),
            Action::PlaySelection => self.play_selection(),
            Action::SaveLiveClip => {
                self.begin_live_save(if self.state.settings.download.vertical {
                    LiveClipTransform::Vertical
                } else {
                    LiveClipTransform::None
                })
            }
            Action::StartClip => self.start_clip(),
            Action::CancelClip => self.cancel_clip(),
            Action::SetAutoEditSettings(settings) => self.set_auto_edit_settings(settings),
            Action::SetPartLength(text) => self.set_part_length(text),
            Action::StartAutoEdit => self.start_auto_edit(),
            Action::WriteSubtitles => self.write_subtitles(),
            Action::CorrectSubtitle { line, text } => self.correct_subtitle(line, &text),
            Action::SetRealText(text) => self.set_real_text(text),
            Action::CancelAutoEdit => self.cancel_auto(),
            Action::InstallSpeech => self.install_speech(),
            Action::Edit(action) => self.on_edit_action(action),
            Action::Project(action) => self.on_project_action(action),
            Action::Director(action) => self.on_director_action(action),
        }
    }

    fn notify(&mut self, notice: Notice) {
        if self.state.notice.as_ref() == Some(&notice) {
            return;
        }
        self.state.notice = Some(notice);
        self.state.notice_count += 1;
    }

    /// Says that something didn't work, or can't be done now.
    fn problem(&mut self, title: &str, detail: &str) -> Update {
        tracing::warn!("{title}: {detail}");
        self.notify(Notice {
            kind: NoticeKind::Problem,
            title: title.to_owned(),
            detail: detail.to_owned(),
            path: None,
            in_edit: false,
        });
        Update::Notice
    }

    /// [`Self::problem`], unless one of `pages` is open and shows it anyway.
    fn problem_elsewhere(&mut self, pages: &[AppMode], title: &str, detail: &str) {
        if !pages.contains(&self.state.mode) {
            self.problem(title, detail);
        }
    }

    /// Tells the desktop about the current notice, for a user who is looking
    /// at something else, in the language `translate` puts it in.
    pub fn notify_desktop(&self, translate: impl Fn(&str) -> String) {
        if let Some(notice) = &self.state.notice {
            self.desktop
                .notify(&translate(&notice.title), &translate(&notice.detail));
        }
    }

    /// Closes what is open. What is being made from it goes on.
    fn clear_source(&mut self) -> Update {
        self.sources.cancel();
        self.state.media = MediaStatus::Empty;
        self.state.remote = RemoteStatus::Idle;
        self.state.url = UrlField::default();
        self.state.output_name.clear();
        self.forget_selection();
        if self.state.running_render_id().is_none() {
            self.state.render_state = RenderState::Idle;
            self.state.render_note = None;
        }
        self.state.download_notice = None;
        self.state.preview_error = None;
        self.forget_auto_result();
        self.stop_player();
        if let Some(thumbnails) = &mut self.thumbnails {
            thumbnails.close();
        }
        self.bring_source_back();

        tracing::info!("Source cleared");
        Update::AllSources
    }

    /// Saves recordings an earlier run was interrupted in, once the tools for
    /// it are known to work.
    fn recover_recordings(&mut self) {
        if self.recovered {
            return;
        }
        let (Ok(ffmpeg), Ok(ffprobe)) = (
            self.checked_tool(ToolKind::Ffmpeg),
            self.checked_tool(ToolKind::Ffprobe),
        ) else {
            return;
        };
        self.recovered = true;
        self.sources
            .recover_recordings(self.online_folder(), ffmpeg, ffprobe);
    }

    fn checked_tool(&self, kind: ToolKind) -> Result<PathBuf, String> {
        match self.state.tool(kind) {
            Some(status) if status.is_available() => self.tool_path(kind),
            _ => Err("not checked yet".into()),
        }
    }

    /// Where videos that come from no folder are saved.
    fn online_folder(&self) -> PathBuf {
        self.state
            .settings
            .output
            .directory
            .clone()
            .or_else(|| {
                directories::UserDirs::new()
                    .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn go_to_live(&mut self) -> Update {
        if self.state.mode == AppMode::Download {
            tracing::warn!("{LIVE_DOWNLOAD_NOTICE}");
            return Update::Nothing;
        }
        let source = match &self.state.remote {
            RemoteStatus::Ready(source) if source.metadata.is_live() => (**source).clone(),
            _ => {
                tracing::warn!("Going to live requires a validated live source");
                return Update::Nothing;
            }
        };

        if self.show_newest() {
            return Update::Playback;
        }
        tracing::info!("Loading the live preview at the current live edge");
        self.load_remote_into_player(&source);
        Update::Source
    }

    fn live_output_path(&self) -> Result<PathBuf, String> {
        let source = match &self.state.remote {
            RemoteStatus::Ready(source) if source.metadata.is_live() => source.as_ref(),
            _ => return Err("no live stream is open".into()),
        };

        let typed = self.state.output_name.trim();
        let name = if typed.is_empty() || validate_output_name(typed).is_err() {
            crate::domain::clip::suggest_output_name(
                &crate::domain::MediaSource::Remote(source.clone()).title(),
            )
        } else {
            typed.to_owned()
        };
        let name = with_output_extension(&name);

        let directory = self.online_folder();
        std::fs::create_dir_all(&directory)
            .map_err(|err| format!("could not create output folder: {err}"))?;
        Ok(directory.join(name))
    }

    /// Saves the selected part of what the player keeps of a live stream.
    fn begin_live_save(&mut self, transform: LiveClipTransform) -> Update {
        if !self.state.can_save_live() {
            tracing::warn!(
                "Select a range still present in the live cache; FFmpeg and ffprobe are required"
            );
            return Update::Nothing;
        }
        if let Some(range) = self.state.selection {
            self.copy_live(range, transform);
        }
        Update::Playback
    }

    /// Has the player copy `range` of what it keeps, to be made a clip.
    fn copy_live(&mut self, range: TimeRange, transform: LiveClipTransform) {
        let result = (|| -> Result<(), String> {
            let mut output = self.live_output_path()?;
            match transform {
                LiveClipTransform::None => {}
                LiveClipTransform::Exact => output = self.encoded_live_output()?,
                LiveClipTransform::Vertical => {
                    output.set_extension("mp4");
                }
                LiveClipTransform::Studio(_) => {
                    let title = self.state.active_source().map(|s| s.title());
                    let name = self.vertical_file_name(&title.unwrap_or_default());
                    output.set_file_name(name);
                }
            }
            let cache = tempfile::Builder::new()
                .prefix(".cliptera-cache-")
                .tempdir_in(output.parent().unwrap_or(Path::new(".")))
                .map_err(|e| e.to_string())?;
            let temp = cache.path().join("cache.mkv");
            self.player
                .as_mut()
                .ok_or("Playback is unavailable")?
                .save_cached_range(range.start(), range.end(), &temp)
                .map_err(|e| e.to_string())?;
            self.live_cache = Some(cache);
            self.state.live_copying = true;
            self.live_copy_started = Some(Instant::now());
            self.state.live_cancelling = false;
            self.state.live_progress = "Saving selected packets…".into();
            self.state.live_note = None;
            self.state.live_clip = LiveClipState::Saving {
                output,
                temp: Some(temp),
                transform,
                range,
            };
            Ok(())
        })();
        if let Err(message) = result {
            self.state.live_clip = LiveClipState::Failed { message };
        }
    }

    /// A 9:16 clip of the latest live seconds, or of the selected part of a
    /// video.
    fn save_vertical(&mut self) -> Update {
        if !self.state.can_save_studio() {
            tracing::warn!("Nothing to save yet: footage, FFmpeg and ffprobe are required");
            return Update::Nothing;
        }
        if self.state.settings.studio_layout.cuts_out() && !self.state.cutout.ready {
            return self.problem(
                "One moment",
                "Background removal is still being set up. Save the clip when it is done.",
            );
        }
        match self.state.active_source() {
            Some(MediaSource::Local(media)) => self.save_vertical_file(&media),
            Some(MediaSource::Remote(source)) if !source.metadata.is_live() => {
                self.state.render_note = None;
                self.start_remote_clip(&source, true)
            }
            _ => {
                if self.select_recent(self.state.studio_seconds()) != Update::Selection {
                    return Update::Nothing;
                }
                self.begin_live_save(LiveClipTransform::Studio(self.composition()));
                Update::Selection
            }
        }
    }

    /// The 9:16 frame as laid out now.
    fn composition(&self) -> StudioComposition {
        StudioComposition {
            layout: self.state.settings.studio_layout.clone(),
            corners: self.state.settings.studio.corners,
        }
    }

    fn save_vertical_file(&mut self, media: &Media) -> Update {
        let (Some(range), Some(duration)) = (self.state.selection, media.duration) else {
            return Update::Nothing;
        };
        let (ffmpeg, ffprobe) = match (
            self.tool_path(ToolKind::Ffmpeg),
            self.tool_path(ToolKind::Ffprobe),
        ) {
            (Ok(ffmpeg), Ok(ffprobe)) => (ffmpeg, ffprobe),
            (Err(reason), _) | (_, Err(reason)) => {
                return self.problem("The vertical clip wasn't saved", &reason)
            }
        };
        let output = self
            .folder_beside(&media.path)
            .join(self.vertical_file_name(&media.file_name()));
        tracing::info!(
            "Composing {} → {} in 9:16 into {}",
            range.start(),
            range.end(),
            output.display()
        );
        self.state.live_progress = "Starting…".into();
        self.state.live_note = None;
        self.state.live_cancelling = false;
        self.state.live_clip = LiveClipState::Saving {
            output: output.clone(),
            temp: None,
            transform: LiveClipTransform::Studio(self.composition()),
            range,
        };
        self.sources.process_live_clip(LiveClipRequest {
            ffmpeg,
            ffprobe,
            input: media.path.clone(),
            output,
            studio: Some(self.composition()),
            vertical: false,
            exact: false,
            expected: range.duration(),
            cut: Some(CachedCut::of_file(duration, range)),
        });
        Update::Playback
    }

    /// Where something made from a local file is saved.
    fn folder_beside(&self, file: &Path) -> PathBuf {
        self.state
            .settings
            .output
            .directory
            .clone()
            .or_else(|| file.parent().map(Path::to_path_buf))
            .unwrap_or_default()
    }

    /// The typed name, or `<title>_clip_9x16.mp4`.
    fn vertical_file_name(&self, title: &str) -> String {
        let name = PathBuf::from(self.clip_output_file_name(title));
        let typed = self.state.output_name.trim();
        if !typed.is_empty() && validate_output_name(typed).is_ok() {
            return name.with_extension("mp4").to_string_lossy().into_owned();
        }
        let stem = name.file_stem().unwrap_or_default().to_string_lossy();
        format!("{stem}_9x16.mp4")
    }

    /// Nothing more comes from the player for the clip being saved.
    fn live_copy_failed(&mut self, message: String) {
        self.live_cache = None;
        self.state.live_copying = false;
        self.state.live_clip = if std::mem::take(&mut self.state.live_cancelling) {
            LiveClipState::Idle
        } else {
            self.problem("The live clip wasn't saved", &message);
            LiveClipState::Failed { message }
        };
        self.settle_player();
    }

    /// A player that never answers must not lock the app.
    fn check_live_copy(&mut self, now: Instant) -> Update {
        let late = self
            .live_copy_started
            .is_some_and(|started| now.duration_since(started) >= LONGEST_COPY);
        if !self.state.live_copying || !late {
            return Update::Nothing;
        }
        self.with_player("stop copying", |p| p.cancel_cached_range());
        self.live_copy_failed("the player didn't hand over the footage".into());
        Update::Playback
    }

    fn cancel_live_clip(&mut self) -> Update {
        if !matches!(self.state.live_clip, LiveClipState::Saving { .. }) {
            return Update::Nothing;
        }
        if self.sources.live_processing() {
            self.sources.cancel_live_clip();
            self.live_cache = None;
            self.state.live_clip = LiveClipState::Idle;
        } else {
            self.with_player("cancel cache export", |p| p.cancel_cached_range());
            // Keep the cache directory alive until mpv acknowledges cancellation.
            self.state.live_cancelling = true;
        }
        self.state.live_progress = "Export cancelled".into();
        Update::Playback
    }

    /// Builds a local-file clip from the current selection and output settings.
    fn build_local_clip(&self, media: &Media) -> Result<Clip, String> {
        let selection = self
            .state
            .selection
            .ok_or_else(|| "no clip range is selected".to_owned())?;
        let output = self
            .folder_beside(&media.path)
            .join(self.clip_output_file_name(&media.file_name()));
        Clip::new(media, selection.start(), selection.end(), output).map_err(|err| err.to_string())
    }

    fn clip_output_file_name(&self, title: &str) -> String {
        let typed = self.state.output_name.trim();
        let name = if typed.is_empty() || validate_output_name(typed).is_err() {
            crate::domain::clip::suggest_output_name(title)
        } else {
            typed.to_owned()
        };
        with_output_extension(&name)
    }

    fn remote_clip_output_path(&self, source: &RemoteMediaSource) -> PathBuf {
        let directory = self.online_folder();
        directory.join(self.clip_output_file_name(&MediaSource::Remote(source.clone()).title()))
    }

    /// Renders a selected local file or downloads only the selected range
    /// from a validated online VOD, or of a live stream's broadcast.
    fn start_clip(&mut self) -> Update {
        if self.render.is_busy() || self.remote_clip_job.is_some() {
            tracing::warn!("Cannot start a clip: a render is already running");
            return Update::Nothing;
        }
        if let Err(error) = validate_output_name(self.state.output_name.trim()) {
            return self.problem("Nothing was clipped", &error.to_string());
        }
        self.state.render_note = None;

        let Some(source) = self.state.active_source() else {
            tracing::warn!("Cannot start a clip: no source is loaded");
            return Update::Nothing;
        };

        match source {
            MediaSource::Local(media) => self.start_local_clip(&media),
            MediaSource::Remote(remote) if remote.metadata.is_live() => {
                match self.state.live_range() {
                    true => self.clip_live_part(),
                    false => Update::Nothing,
                }
            }
            MediaSource::Remote(remote) => self.start_remote_clip(&remote, false),
        }
    }

    fn start_local_clip(&mut self, media: &Media) -> Update {
        let clip = match self.build_local_clip(media) {
            Ok(clip) => clip,
            Err(reason) => return self.problem("Nothing was clipped", &reason),
        };
        let mode = self.state.settings.output.default_mode;
        let ffmpeg = match self.tool_path(ToolKind::Ffmpeg) {
            Ok(path) => path,
            Err(reason) => {
                tracing::error!("Cannot start a clip: {reason}");
                self.state.render_state = RenderState::Failed { reason };
                return Update::Render;
            }
        };
        let ffprobe = match self.tool_path(ToolKind::Ffprobe) {
            Ok(path) => path,
            Err(reason) => {
                tracing::error!("Cannot start a clip: {reason}");
                self.state.render_state = RenderState::Failed { reason };
                return Update::Render;
            }
        };

        self.state.next_render_id += 1;
        let job = JobId::new(self.state.next_render_id);
        let output = clip.output.clone();
        tracing::info!("Rendering {} ({})", output.display(), mode.label());
        self.state.remote_progress.clear();
        self.state.render_vertical = false;

        match self.render.start(job, clip, mode, ffmpeg, ffprobe) {
            Ok(()) => {
                self.state.render_state = RenderState::Running {
                    job,
                    output,
                    progress: crate::domain::Progress::new(0.0),
                };
                Update::Render
            }
            Err(err) => {
                let reason = err.to_string();
                tracing::error!("Cannot start a clip: {reason}");
                self.state.render_state = RenderState::Failed { reason };
                Update::Render
            }
        }
    }

    fn start_remote_clip(&mut self, source: &RemoteMediaSource, vertical: bool) -> Update {
        if self.render.is_busy() || self.remote_clip_job.is_some() {
            return Update::Nothing;
        }
        let Some(range) = self.state.selection else {
            tracing::warn!("Cannot start a clip: no clip range is selected");
            return Update::Nothing;
        };
        let yt_dlp = match self.tool_path(ToolKind::YtDlp) {
            Ok(path) => path,
            Err(reason) => {
                tracing::error!("Cannot start online clip: {reason}");
                self.state.render_state = RenderState::Failed { reason };
                return Update::Render;
            }
        };
        let ffmpeg = match self.tool_path(ToolKind::Ffmpeg) {
            Ok(path) => path,
            Err(reason) => {
                tracing::error!("Cannot start online clip: {reason}");
                self.state.render_state = RenderState::Failed { reason };
                return Update::Render;
            }
        };
        let ffprobe = match self.tool_path(ToolKind::Ffprobe) {
            Ok(path) => path,
            Err(reason) => {
                self.state.render_state = RenderState::Failed { reason };
                return Update::Render;
            }
        };
        self.state.remote_progress = "Preparing online clip…".into();
        let mut output = self.remote_clip_output_path(source);
        if vertical {
            let title = MediaSource::Remote(source.clone()).title();
            output.set_file_name(self.vertical_file_name(&title));
        }
        self.state.render_vertical = vertical;

        self.state.next_render_id += 1;
        let job = JobId::new(self.state.next_render_id);
        tracing::info!(
            "Clipping online VOD {} → {} into {}",
            range.start(),
            range.end(),
            output.display()
        );
        self.sources.clip(
            job,
            source.url.clone(),
            yt_dlp,
            OnlineClipRequest {
                ffprobe,
                output: output.clone(),
                range,
                quality: self.state.settings.download.quality,
                ffmpeg: Some(ffmpeg),
                studio: vertical.then(|| self.composition()),
            },
        );
        self.remote_clip_job = Some(job);
        self.state.render_state = RenderState::Running {
            job,
            output,
            progress: crate::domain::Progress::new(0.0),
        };
        Update::Render
    }

    fn cancel_clip(&mut self) -> Update {
        let Some(job) = self.state.running_render_id() else {
            return Update::Nothing;
        };

        if self.remote_clip_job == Some(job) {
            self.sources.cancel_clip();
            self.remote_clip_job = None;

            self.state.render_state = RenderState::Cancelled;
            tracing::warn!("Online clip cancelled");
            return Update::Render;
        }

        if let Err(err) = self.render.cancel(job) {
            tracing::warn!("Cannot cancel: {err}");
            return Update::Nothing;
        }
        // Invalidate the job immediately: a completion can already be queued
        // ahead of the cancellation acknowledgement from the background thread.
        self.state.render_state = RenderState::Cancelled;
        Update::Render
    }

    /// A usable path for `kind`, or a message explaining why there isn't
    /// one.
    fn tool_path(&self, kind: ToolKind) -> Result<PathBuf, String> {
        self.state
            .tool(kind)
            .and_then(|status| status.usable_path().map(Path::to_path_buf))
            .ok_or_else(|| {
                self.state
                    .tool(kind)
                    .map_or_else(|| "not detected".to_owned(), ToString::to_string)
            })
    }

    fn on_render_event(&mut self, event: RenderEvent) -> Update {
        let job = match &event {
            RenderEvent::Started { job }
            | RenderEvent::Progress { job, .. }
            | RenderEvent::Output { job, .. }
            | RenderEvent::Finished { job, .. }
            | RenderEvent::Failed { job, .. }
            | RenderEvent::Cancelled { job } => *job,
        };
        if self.state.running_render_id() != Some(job) {
            return Update::Nothing;
        }
        match event {
            RenderEvent::Started { job } => {
                tracing::debug!("Render {job} started");
                Update::Nothing
            }
            RenderEvent::Progress { job, progress } => match &mut self.state.render_state {
                RenderState::Running {
                    job: active,
                    progress: current,
                    ..
                } if *active == job => {
                    *current = progress;
                    Update::Render
                }
                _ => Update::Nothing,
            },
            RenderEvent::Output { line, .. } => {
                tracing::info!("{line}");
                self.state.render_note = Some(line);
                Update::Render
            }
            RenderEvent::Finished { job, output } => {
                self.render.clear_finished(job);
                if self.state.running_render_id() == Some(job) {
                    self.state.render_state = RenderState::Finished {
                        output: output.clone(),
                    };
                }
                tracing::info!("Clip rendered: {}", output.display());
                self.saved_to_edit(&[output]);
                Update::Render
            }
            RenderEvent::Failed { job, reason } => {
                self.render.clear_finished(job);
                if self.state.running_render_id() == Some(job) {
                    self.state.render_state = RenderState::Failed {
                        reason: reason.clone(),
                    };
                }
                tracing::error!("Rendering failed: {reason}");
                self.problem_elsewhere(&[AppMode::Clip], "The clip wasn't saved", &reason);
                Update::Render
            }
            RenderEvent::Cancelled { job } => {
                self.render.clear_finished(job);
                let partial = match &self.state.render_state {
                    RenderState::Running {
                        job: active,
                        output,
                        ..
                    } if *active == job => Some(output.clone()),
                    _ => None,
                };
                if partial.is_some() {
                    self.state.render_state = RenderState::Cancelled;
                }
                tracing::warn!("Rendering cancelled");
                Update::Render
            }
        }
    }

    /// Seekable bounds used by the Clip Range. Fixed media uses 0..duration.
    /// Live playback uses the continuous cached interval at the playhead,
    /// capped at five minutes.
    fn selection_bounds(&self) -> Option<(Timecode, Timecode)> {
        let source = self.state.active_source()?;
        if source.is_live() {
            self.state.playback.live_bounds()
        } else {
            source.duration().map(|end| (Timecode::ZERO, end))
        }
    }

    fn show_selection_edge(&mut self, start: bool) -> Update {
        if self.state.live_range() {
            self.show_edge(start);
            return Update::Playback;
        }
        let Some(range) = self.state.selection else {
            return self.look_away();
        };
        let edge = if start { range.start() } else { range.end() };
        if self.live_source() {
            self.with_player("show the clip's edge", |p| p.seek(edge));
            return Update::Nothing;
        }
        self.go_to("show the clip's edge", edge);
        Update::Playback
    }

    /// Whether the open source has a Clip Range with a fixed length: a video
    /// or a file that plays. A live stream's is in `broadcast`.
    fn has_clip_range(&self) -> bool {
        self.state.playback.has_media() && !self.live_source()
    }

    fn fraction_to_timecode(&self, fraction: f32) -> Option<Timecode> {
        let (start, end) = self.selection_bounds()?;
        let span = end.as_micros().saturating_sub(start.as_micros());
        let fraction = f64::from(fraction.clamp(0.0, 1.0));
        let offset = (span as f64 * fraction).round() as u64;
        Some(Timecode::from_micros(
            start.as_micros().saturating_add(offset),
        ))
    }

    /// Moves the start handle without letting it cross the end handle.
    /// Clamping instead of rejecting makes dragging feel continuous.
    fn set_selection_start(&mut self, position: Timecode) -> Update {
        let Some((lower, upper)) = self.selection_bounds() else {
            return Update::Nothing;
        };
        let end = self.state.selection.map_or(upper, |r| r.end().min(upper));
        if end.as_micros() <= lower.as_micros().saturating_add(MIN_SELECTION_MICROS) {
            return Update::Nothing;
        }
        let max_start = Timecode::from_micros(end.as_micros() - MIN_SELECTION_MICROS);
        let start = Timecode::from_micros(
            position
                .as_micros()
                .clamp(lower.as_micros(), max_start.as_micros()),
        );
        self.apply_selection(start, end, upper)
    }

    /// Moves the end handle without letting it cross the start handle.
    fn set_selection_end(&mut self, position: Timecode) -> Update {
        let Some((lower, upper)) = self.selection_bounds() else {
            return Update::Nothing;
        };
        let start = self.state.selection.map_or(lower, |r| r.start().max(lower));
        if upper.as_micros() <= start.as_micros().saturating_add(MIN_SELECTION_MICROS) {
            return Update::Nothing;
        }
        let min_end = Timecode::from_micros(start.as_micros() + MIN_SELECTION_MICROS);
        let end = Timecode::from_micros(
            position
                .as_micros()
                .clamp(min_end.as_micros(), upper.as_micros()),
        );
        self.apply_selection(start, end, upper)
    }

    fn forget_selection(&mut self) {
        self.state.selection = None;
        self.state.play_until = None;
        self.state.selection_notice = None;
    }

    fn apply_selection(&mut self, start: Timecode, end: Timecode, upper: Timecode) -> Update {
        match TimeRange::within(start, end, upper) {
            Ok(range) => {
                self.state.selection = Some(range);
                self.state.play_until = None;
                self.state.selection_notice = None;
                Update::Selection
            }
            Err(err) => {
                tracing::warn!("Cannot set clip range: {err}");
                Update::Nothing
            }
        }
    }

    /// Creator shortcut: select the last N seconds ending at the playhead.
    ///
    /// Each call computes a fresh range from the *current* playhead and the
    /// continuous cached interval containing it, and replaces the previous
    /// selection; it never extends it (15s then 30s gives the latest 30s,
    /// not 45s). Missing cache is never bridged or invented: with less
    /// history than requested, the available part is selected and the
    /// shortfall is reported.
    fn select_recent(&mut self, seconds: u32) -> Update {
        match recent_range(
            self.selection_bounds(),
            self.state.playback.position,
            Timecode::from_micros(u64::from(seconds) * 1_000_000),
        ) {
            Ok((range, shortfall)) => {
                let update = self.apply_selection(range.start(), range.end(), range.end());
                if update == Update::Selection {
                    self.state.selection_notice = shortfall.map(|available| {
                        format!(
                            "Only {:.1}s of continuous cached footage is available; selected {:.1}s instead of {}",
                            available.as_secs_f64(),
                            available.as_secs_f64(),
                            recent_label(seconds)
                        )
                    });
                }
                update
            }
            Err(reason) => {
                tracing::warn!("Cannot select the last {}: {reason}", recent_label(seconds));
                self.state.selection_notice = Some(reason);
                Update::Selection
            }
        }
    }

    /// Saves the last stretch of a live stream, as typed, ending at the
    /// playhead. Asked for more than is kept, it saves what is and says so.
    fn clip_last(&mut self, text: &str) -> Update {
        if !self
            .state
            .active_source()
            .is_some_and(|source| source.is_live())
        {
            return Update::Nothing;
        }
        let Some(length) = crate::domain::clip::clip_length(text) else {
            self.state.selection_notice =
                Some("Type how many minutes to clip, for example 1 or 2.5".into());
            return Update::Selection;
        };
        if self.state.saving_live() {
            self.state.selection_notice =
                Some("A clip is being saved; wait until it's done".into());
            return Update::Selection;
        }
        if let Some(update) = self.clip_last_of_broadcast(length) {
            return update;
        }
        let (range, kept) = match recent_range(
            self.selection_bounds(),
            self.state.playback.position,
            length,
        ) {
            Ok(found) => found,
            Err(reason) => {
                tracing::warn!("Cannot clip the last {}: {reason}", clock(length));
                self.state.selection_notice = Some(format!("Nothing to clip yet: {reason}"));
                return Update::Selection;
            }
        };
        if self.apply_selection(range.start(), range.end(), range.end()) != Update::Selection {
            return Update::Nothing;
        }
        if !self.state.can_save_live() {
            self.state.selection_notice = Some("Saving a clip needs FFmpeg and ffprobe".into());
            return Update::Selection;
        }
        self.begin_live_save(if self.state.settings.download.vertical {
            LiveClipTransform::Vertical
        } else {
            LiveClipTransform::None
        });
        self.state.selection_notice = match &self.state.live_clip {
            LiveClipState::Failed { message } => {
                Some(format!("The clip couldn't be saved: {message}"))
            }
            _ => kept.map(|kept| {
                format!(
                    "Only {} of the stream was kept, so that was saved instead of {}",
                    clock(kept),
                    clock(length)
                )
            }),
        };
        Update::Selection
    }

    fn reset_selection(&mut self) -> Update {
        if self
            .state
            .active_source()
            .is_some_and(|source| source.is_live())
        {
            if self.state.selection.is_some() {
                self.forget_selection();
                return Update::Selection;
            }
            return Update::Nothing;
        }

        let Some((start, end)) = self.selection_bounds() else {
            return Update::Nothing;
        };
        self.apply_selection(start, end, end)
    }

    /// Forward or back, within what can be played.
    fn seek_by(&mut self, seconds: f64) -> Update {
        if let Some(update) = self.seek_live_by(seconds) {
            return update;
        }
        let playback = &self.state.playback;
        if !playback.has_media() {
            return Update::Nothing;
        }
        let bounds = match self.state.active_source() {
            Some(source) if source.is_live() => playback.live_bounds(),
            _ => playback.duration.map(|end| (Timecode::ZERO, end)),
        };
        let Some((lower, upper)) = bounds else {
            return Update::Nothing;
        };
        let target = (playback.position.as_secs_f64() + seconds)
            .clamp(lower.as_secs_f64(), upper.as_secs_f64());
        let Ok(target) = Timecode::from_secs_f64(target) else {
            return Update::Nothing;
        };
        if self.live_source() {
            self.with_player("seek", |p| p.seek(target));
            return Update::Nothing;
        }
        self.step_to(target);
        Update::Playback
    }

    /// Seeks to the selection start and plays; the position handler pauses
    /// again once playback reaches the selection end.
    fn play_selection(&mut self) -> Update {
        let Some(selection) = self.state.selection else {
            return Update::Nothing;
        };
        if !self.has_clip_range() {
            return Update::Nothing;
        }
        self.pause_the_others();
        self.go_to("seek to the clip start", selection.start());
        self.with_player("play the selection", |p| p.play());
        self.state.play_until = Some(selection.end());
        Update::Playback
    }

    /// Runs a player command. Failures are logged; the state only changes
    /// when the player reports back.
    fn with_player(
        &mut self,
        what: &str,
        command: impl FnOnce(&mut dyn PlaybackBackend) -> Result<(), PlaybackError>,
    ) {
        if let Some(player) = &mut self.player {
            if let Err(err) = command(player.as_mut()) {
                tracing::error!("Could not {what}: {err}");
            }
        }
    }

    fn toggle_play(&mut self) -> Update {
        match self.state.playback.status {
            PlaybackStatus::Empty => {}
            PlaybackStatus::Playing => self.with_player("pause", |p| p.pause()),
            PlaybackStatus::Paused => {
                self.pause_the_others();
                self.with_player("play", |p| p.play());
            }
            PlaybackStatus::Ended => {
                self.pause_the_others();
                self.with_player("play", |p| {
                    p.seek(Timecode::ZERO)?;
                    p.play()
                });
            }
        }
        Update::Nothing
    }

    /// Loads a newly inspected local file into the player, paused.
    fn load_into_player(&mut self, media: &Media) {
        self.sources.cancel_preview();
        self.state.preview_error = None;
        self.renew_thumbnails(media);
        let Some(player) = &mut self.player else {
            return;
        };
        match player.load(&media.path) {
            Ok(()) => {
                self.state.playback = Playback {
                    status: PlaybackStatus::Paused,
                    position: Timecode::ZERO,
                    duration: media.duration,
                    cache_ranges: Vec::new(),
                    ..self.state.playback
                };
                // The previous selection may not fit the new file.
                self.forget_selection();
            }
            Err(err) => {
                tracing::error!("Could not load {} for playback: {err}", media.file_name());
                self.state.preview_error = Some(err.to_string());
            }
        }
    }

    fn load_remote_into_player(&mut self, source: &RemoteMediaSource) {
        self.live_recovery = LiveRecovery::default();
        self.trail = online::Trail::default();
        self.follow_broadcast(source);
        self.state.preview_error = None;
        let quality = self.state.settings.download.quality;
        if self
            .player
            .as_ref()
            .is_some_and(|p| p.needs_resolved_preview())
        {
            let Some(tool) = self
                .state
                .tool(ToolKind::YtDlp)
                .and_then(|status| status.usable_path().map(Path::to_path_buf))
            else {
                tracing::error!("yt-dlp is required for preview playback");
                self.state.preview_error = Some("yt-dlp is missing".into());
                return;
            };
            self.stop_player();
            self.state.playback.status = PlaybackStatus::Paused;
            self.state.playback.duration = source.metadata.duration;
            self.forget_selection();
            tracing::info!("Resolving preview media with yt-dlp");
            self.sources.resolve_preview(
                source.url.clone(),
                tool,
                quality,
                source.metadata.is_live(),
            );
            return;
        }
        let Some(player) = &mut self.player else {
            return;
        };
        if let Err(err) = player.set_ytdlp_path(self.state.settings.tools.yt_dlp.as_deref()) {
            tracing::error!("Could not set preview downloader: {err}");
            return;
        }
        let live = source.metadata.is_live();
        if let Err(err) = player.set_online_quality(quality, live) {
            tracing::error!("Could not set online quality {}: {err}", quality.label());
            return;
        }
        if let Err(err) = player.load_url(source.url.as_str()) {
            tracing::error!("Could not play online source: {err}");
            self.state.preview_error = Some(err.to_string());
            return;
        }
        // Online sources act like a creator preview: once validated, start
        // real playback immediately. The player event stream remains the
        // source of truth for the Playing state.
        // It only reports a change, and it may have been playing before.
        let started = player.play();
        self.pause_the_others();
        let status = match started {
            Ok(()) => PlaybackStatus::Playing,
            Err(err) => {
                tracing::error!("Could not start online playback: {err}");
                PlaybackStatus::Paused
            }
        };
        self.state.playback = Playback {
            status,
            position: Timecode::ZERO,
            duration: source.metadata.duration,
            cache_ranges: Vec::new(),
            ..self.state.playback
        };
        self.forget_live_result();
        self.forget_selection();
    }

    /// Unloads the player's file, if any.
    fn stop_player(&mut self) {
        self.sources.cancel_preview();
        self.rest_thumbnails();
        if self.state.playback.has_media() {
            self.with_player("stop playback", |p| p.stop());
        }
        self.state.playback = Playback {
            status: PlaybackStatus::Empty,
            position: Timecode::ZERO,
            duration: None,
            cache_ranges: Vec::new(),
            ..self.state.playback
        };
        self.forget_live_result();
        self.state.play_until = None;
    }

    /// A clip still being made from copied footage goes on.
    fn forget_live_result(&mut self) {
        if !self.state.saving_live() {
            self.state.live_clip = LiveClipState::Idle;
            self.state.live_progress.clear();
        }
    }

    /// The preview can't go on; says why where it would be.
    fn preview_failed(&mut self, reason: String) {
        self.stop_player();
        self.state.preview_error = Some(reason);
    }

    fn retry_preview(&mut self) -> Update {
        match self.state.active_source() {
            Some(MediaSource::Remote(source)) => self.load_remote_into_player(&source),
            Some(MediaSource::Local(media)) => self.load_into_player(&media),
            None => return Update::Nothing,
        }
        Update::Source
    }

    fn check_live_playback(&mut self, now: Instant) -> Update {
        let eligible = matches!(&self.state.remote,
            RemoteStatus::Ready(source) if source.metadata.is_live())
            && matches!(
                self.state.playback.status,
                PlaybackStatus::Playing | PlaybackStatus::Ended
            )
            && !self.earlier_shown()
            && !self.state.live_copying;
        if self
            .live_recovery
            .poll(now, self.state.playback.position, eligible)
        {
            tracing::warn!(
                "Live preview stopped advancing for 30 seconds; reconnecting ({}/3)",
                self.live_recovery.attempts()
            );
            let recovery = self.live_recovery.clone();
            let update = self.go_to_live();
            // Automatic reconnects must not reset the retry budget.
            self.live_recovery = recovery;
            return update;
        }
        Update::Nothing
    }

    fn on_playback_event(&mut self, event: PlaybackEvent) -> Update {
        if event == PlaybackEvent::Poll {
            if let Some(thumbnails) = &mut self.thumbnails {
                thumbnails.tend(Instant::now());
            }
            return match self.check_live_copy(Instant::now()) {
                Update::Nothing => self.check_live_playback(Instant::now()),
                update => update,
            };
        }
        let playback = &mut self.state.playback;
        let loaded = playback.has_media();
        let moved = matches!(
            event,
            PlaybackEvent::Position(_) | PlaybackEvent::EndReached(true)
        );
        match event {
            PlaybackEvent::Poll => unreachable!("handled above"),
            PlaybackEvent::Volume(volume) => playback.volume = volume,
            PlaybackEvent::Muted(muted) => playback.muted = muted,
            PlaybackEvent::AudioOutput(Some(name)) => {
                tracing::info!("Audio output: {name}");
                return Update::Nothing;
            }
            PlaybackEvent::AudioOutput(None) => return Update::Nothing,
            PlaybackEvent::CacheDumpFinished {
                output: dumped,
                copied,
            } => {
                if !self.state.live_copying {
                    return Update::Nothing;
                }
                if let LiveClipState::Saving {
                    output,
                    temp: Some(temp),
                    transform,
                    range,
                } = self.state.live_clip.clone()
                {
                    // Of a copy that was given up on.
                    if dumped != temp {
                        return Update::Nothing;
                    }
                    self.state.live_copying = false;
                    if std::mem::take(&mut self.state.live_cancelling) {
                        self.live_cache = None;
                        self.state.live_clip = LiveClipState::Idle;
                        self.settle_player();
                        return Update::Playback;
                    }
                    match (
                        self.tool_path(ToolKind::Ffmpeg),
                        self.tool_path(ToolKind::Ffprobe),
                    ) {
                        (Ok(ffmpeg), Ok(ffprobe)) => {
                            self.sources.process_live_clip(LiveClipRequest {
                                ffmpeg,
                                ffprobe,
                                input: temp,
                                output,
                                vertical: transform == LiveClipTransform::Vertical,
                                exact: transform == LiveClipTransform::Exact,
                                // As laid out when it was saved.
                                studio: match transform {
                                    LiveClipTransform::Studio(composition) => Some(composition),
                                    _ => None,
                                },
                                expected: range.duration(),
                                cut: copied.and_then(|copied| CachedCut::new(copied, range)),
                            })
                        }
                        _ => {
                            self.live_cache = None;
                            self.state.live_clip = LiveClipState::Failed {
                                message: "FFmpeg and ffprobe are required".into(),
                            };
                        }
                    }
                }
                self.settle_player();
                return Update::Playback;
            }
            PlaybackEvent::CacheDumpFailed(message) => {
                if !self.state.live_copying {
                    return Update::Nothing;
                }
                self.live_copy_failed(message);
                return Update::Playback;
            }
            PlaybackEvent::Failed(message) => {
                tracing::error!("The preview stopped: {message}");
                if !loaded {
                    return Update::Nothing;
                }
                if let Some(update) = self.earlier_failed(&message) {
                    return update;
                }
                if let Some(update) = self.refused_online(&message) {
                    return update;
                }
                let live = self.state.active_source().is_some_and(|s| s.is_live());
                if live && !self.live_recovery.exhausted() {
                    // Reconnects by itself.
                    self.state.playback.status = PlaybackStatus::Ended;
                } else {
                    self.preview_failed(match message.as_str() {
                        "loading failed" => "the video couldn't be loaded".to_owned(),
                        "unrecognized file format" => "this kind of video can't be played".into(),
                        "no audio or video data played" => "nothing in it can be played".into(),
                        _ => message,
                    });
                }
                return Update::Source;
            }
            PlaybackEvent::Error(message) => {
                tracing::error!("Playback error: {message}");
                return Update::Nothing;
            }
            // The rest describes the loaded file; after a stop it is stale.
            _ if !loaded => return Update::Nothing,
            // mpv reports the demuxer cache several times per second even
            // when nothing changed; re-syncing the UI for those is wasted
            // layout work.
            PlaybackEvent::CacheRanges(ranges) => {
                if playback.cache_ranges == ranges {
                    return Update::Nothing;
                }
                playback.cache_ranges = ranges;
            }
            PlaybackEvent::Position(position) => {
                if playback.position == position {
                    return Update::Nothing;
                }
                playback.position = position;
            }
            PlaybackEvent::Duration(duration) => {
                playback.duration = Some(duration);
                // Some sites don't say how long a video is.
                if let RemoteStatus::Ready(source) = &mut self.state.remote {
                    let info = &mut source.metadata;
                    if info.duration.is_none() && !info.is_live() && duration > Timecode::ZERO {
                        info.duration = Some(duration);
                        return Update::Source;
                    }
                }
            }
            PlaybackEvent::Paused(paused) => {
                if playback.status != PlaybackStatus::Ended || !paused {
                    playback.status = if paused {
                        PlaybackStatus::Paused
                    } else {
                        PlaybackStatus::Playing
                    };
                }
            }
            PlaybackEvent::EndReached(true) => playback.status = PlaybackStatus::Ended,
            PlaybackEvent::EndReached(false) => {
                if playback.status == PlaybackStatus::Ended {
                    playback.status = PlaybackStatus::Paused;
                }
            }
        }
        if let Some(update) = moved.then(|| self.follow_online(Instant::now())).flatten() {
            return update;
        }
        if self.state.source_page == AppMode::Clip {
            self.broadcast_played();
        }
        if let Some(end) = self.state.play_until {
            // Until the player is at the part, its position is another's.
            let there =
                self.state.broadcast.going_to.is_none() || self.state.source_page != AppMode::Clip;
            if there && self.state.playback.position >= end {
                self.state.play_until = None;
                self.with_player("pause at the clip end", |p| p.pause());
            }
        }
        Update::Playback
    }

    fn set_mode(&mut self, mode: AppMode) -> Update {
        // The last page chosen is the one shown.
        self.next_page = None;
        if mode == self.state.mode {
            return Update::Nothing;
        }
        let other_source = mode.opens_sources() && mode != self.state.source_page;
        // The stream is needed a moment longer: the page follows.
        if other_source && self.state.live_copying {
            self.next_page = Some(mode);
            return Update::Nothing;
        }
        let left = std::mem::replace(&mut self.state.mode, mode);
        self.rest_thumbnails();
        if left == AppMode::Edit {
            self.leave_edit();
        }
        if mode == AppMode::Edit {
            self.enter_edit();
        }
        if left == AppMode::Director {
            self.leave_director();
        }
        if mode == AppMode::Director {
            self.enter_director();
        }
        if other_source {
            self.show_source_of(mode);
        }
        match mode {
            AppMode::Edit | AppMode::Auto | AppMode::Director | AppMode::Settings => {
                self.set_source_aside()
            }
            _ => self.bring_source_back(),
        }
        if mode == AppMode::Download && self.live_source() {
            self.state.download_notice = Some(LIVE_DOWNLOAD_NOTICE.into());
        }
        self.settle_player();
        if !self.state.playback.has_media() && self.state.preview_error.is_none() {
            if let RemoteStatus::Ready(source) = &self.state.remote {
                if self.previews_on(mode, source.metadata.is_live()) {
                    let source = (**source).clone();
                    self.load_remote_into_player(&source);
                }
            }
        }
        Update::Mode
    }

    fn live_source(&self) -> bool {
        matches!(&self.state.remote, RemoteStatus::Ready(source) if source.metadata.is_live())
    }

    /// Shows Record with the link open here, unless it has it already.
    fn record_link(&mut self) -> Update {
        let RemoteStatus::Ready(source) = &self.state.remote else {
            return self.set_mode(AppMode::Record);
        };
        let link = source.url.clone();
        let update = self.set_mode(AppMode::Record);
        let known = match &self.state.remote {
            RemoteStatus::Ready(source) => source.url == link,
            RemoteStatus::Validating { url, .. } => *url == link,
            _ => false,
        };
        if self.state.mode != AppMode::Record || known {
            return update;
        }
        self.state.url = UrlField::new(link.to_string());
        self.validate_url();
        Update::Mode
    }

    /// Each page keeps what was opened on it: puts the source shown away and
    /// brings back what `page` had, where it was left.
    fn show_source_of(&mut self, page: AppMode) {
        // An inspection still running starts again when its page is back.
        if self.state.remote.pending_request().is_some() {
            self.sources.cancel();
        }
        // Paused for Edit, it plays again on its own page, not here.
        let resume = std::mem::take(&mut self.resume_on_show);
        self.bring_source_back();
        let live = self.live_source();
        let owner = std::mem::replace(&mut self.state.source_page, page);
        self.state.park_source(owner);
        self.park_player(owner, live, resume);
        self.live_recovery = LiveRecovery::default();
        let back = self.state.unpark_source(page);
        self.state.media = back.media;
        self.state.remote = back.remote;
        self.state.url = back.url;
        self.state.output_name = back.output_name;
        self.state.download_notice = back.download_notice;
        self.state.preview_error = back.preview_error;
        let kept = self.unpark_player(page);
        match (&self.state.media, &self.state.remote) {
            // Its player kept the video, where it was.
            _ if kept => {}
            (MediaStatus::Ready(media), _) => {
                let media = media.clone();
                self.load_into_player(&media);
                if back.position > Timecode::ZERO && self.state.playback.has_media() {
                    self.with_player("seek", |p| p.seek(back.position));
                    self.state.playback.position = back.position;
                }
            }
            (MediaStatus::Opening { path, .. } | MediaStatus::Inspecting { path, .. }, _) => {
                let path = path.clone();
                self.start_local(path);
            }
            (_, RemoteStatus::Validating { .. }) => {
                self.validate_url();
            }
            (_, RemoteStatus::Ready(source))
                if self.previews_on(page, source.metadata.is_live())
                    && self.state.preview_error.is_none() =>
            {
                let source = (**source).clone();
                self.load_remote_into_player(&source);
            }
            _ => {}
        }
        // A live stream's times are gone with what was played of it.
        if !self.live_source() {
            self.state.selection = back.selection;
            self.state.selection_notice = back.selection_notice;
        }
    }

    /// Download is for prerecorded media: never keep a live preview decoding
    /// in the background there. A running recording is a separate process and
    /// is unaffected. Footage being copied is waited for.
    fn settle_player(&mut self) {
        if self.state.mode == AppMode::Download && self.live_source() && !self.state.live_copying {
            self.sources.cancel_preview();
            if self.state.playback.has_media() {
                self.stop_player();
            }
        }
    }

    /// Stops any online inspection and forgets the online source. Returns
    /// whether anything changed.
    fn clear_remote(&mut self) -> bool {
        if self.state.remote.pending_request().is_some() {
            self.sources.cancel();
            tracing::info!("Cancelled the running online source inspection");
        }
        self.state.preview_error = None;
        let changed = self.state.remote != RemoteStatus::Idle;
        self.state.remote = RemoteStatus::Idle;
        changed
    }

    /// Forgets the local source. A running ffprobe finishes on its own and
    /// its result is ignored as stale. Returns whether anything changed.
    fn clear_local(&mut self) -> bool {
        if self.state.media.pending_request().is_some() {
            tracing::debug!("Local inspection superseded; its result will be ignored");
        }
        let changed = self.state.media != MediaStatus::Empty;
        self.state.media = MediaStatus::Empty;
        self.forget_auto_result();
        self.stop_player();
        changed
    }

    fn validate_url(&mut self) -> Update {
        let url = match &self.state.url.parsed {
            Ok(url) => url.clone(),
            Err(err) => {
                // The field already explains the problem; nothing to inspect,
                // and a loaded source stays loaded.
                tracing::warn!("Cannot validate source URL: {err}");
                return Update::Nothing;
            }
        };
        let same = matches!(&self.state.remote, RemoteStatus::Ready(source) if source.url == url);
        if !same {
            self.forget_output_name();
        }
        let replaced_local = self.clear_local();
        self.forget_selection();
        self.bring_source_back();
        self.state.preview_error = None;

        tracing::info!("Validating URL: {url}");
        match url.platform() {
            SourcePlatform::Unknown => {
                tracing::info!("Platform: not recognised ({}); asking yt-dlp", url.host())
            }
            platform => tracing::info!("Platform detected: {platform}"),
        }

        let tool = self
            .state
            .tool(ToolKind::YtDlp)
            .and_then(|status| status.usable_path().map(|p| p.to_path_buf()));
        let Some(tool) = tool else {
            let reason = self
                .state
                .tool(ToolKind::YtDlp)
                .map_or_else(|| "yt-dlp not detected".to_owned(), ToString::to_string);
            let error = SourceError::ToolUnavailable(reason);
            tracing::error!("{} {error}", SourceError::YT_DLP_REQUIRED);
            self.clear_remote();
            self.state.remote = RemoteStatus::Failed {
                input: url.to_string(),
                error,
            };
            return if replaced_local {
                Update::AllSources
            } else {
                Update::Source
            };
        };

        let request = self.sources.inspect(url.clone(), tool);
        tracing::debug!("Source request {request} started");
        self.state.remote = RemoteStatus::Validating { request, url };
        if replaced_local {
            Update::AllSources
        } else {
            Update::Source
        }
    }

    fn on_source_event(&mut self, event: SourceEvent) -> Update {
        match event {
            SourceEvent::PreviewResolved {
                request,
                url,
                result,
            } => {
                if !self.sources.accept_preview(request)
                    || !matches!(&self.state.remote, RemoteStatus::Ready(source) if source.url == url)
                {
                    return Update::Nothing;
                }
                if self.state.mode == AppMode::Download && self.live_source() {
                    // Loaded again on a page that shows it.
                    self.stop_player();
                    return Update::Source;
                }
                match result {
                    Ok(mut media) => {
                        // Clip's live stream can be found in its broadcast.
                        media.own_clock = media.live && self.state.source_page == AppMode::Clip;
                        let small = media.small.take();
                        self.pause_the_others();
                        let Some(player) = &mut self.player else {
                            return Update::Nothing;
                        };
                        match player.load_resolved(&media) {
                            Ok(()) => {
                                self.keep_small(&url, small);
                                // The player only reports a change, and it may
                                // have been playing before.
                                self.state.playback.status = PlaybackStatus::Playing;
                                if self.go_on_online() {
                                    self.with_player("play", |p| p.play());
                                } else {
                                    self.state.playback.status = PlaybackStatus::Paused;
                                }
                            }
                            Err(error) => {
                                tracing::error!("Could not start resolved preview: {error}");
                                self.preview_failed(error.to_string());
                            }
                        }
                        if matches!(
                            self.state.mode,
                            AppMode::Edit | AppMode::Auto | AppMode::Director
                        ) {
                            self.set_source_aside();
                        }
                    }
                    Err(error) => {
                        tracing::error!("Could not resolve preview: {error}");
                        self.preview_failed(error.user_message());
                    }
                }
                Update::Source
            }
            SourceEvent::SmallCopied { url, result } => self.on_small_copy(&url, result),
            SourceEvent::BoxInspected {
                slot,
                request,
                url,
                result,
            } => self.box_inspected(slot, request, url, result),
            SourceEvent::Inspected { request, result } => {
                let url = match &self.state.remote {
                    RemoteStatus::Validating {
                        request: pending,
                        url,
                    } if *pending == request => url.clone(),
                    _ => {
                        tracing::debug!("Ignoring result of superseded source request {request}");
                        return Update::Nothing;
                    }
                };
                match result {
                    Ok(info) => {
                        let source = RemoteMediaSource::new(url, info);
                        log_remote_details(&source);
                        self.remember(source.url.to_string(), lasting_name(&source));
                        self.state.download_notice = None;
                        if self.state.mode == AppMode::Download && source.metadata.is_live() {
                            tracing::warn!("{LIVE_DOWNLOAD_NOTICE}");
                            self.state.download_notice = Some(LIVE_DOWNLOAD_NOTICE.into());
                        }
                        if self.previews_on(self.state.mode, source.metadata.is_live()) {
                            self.load_remote_into_player(&source);
                        }
                        self.state.remote = RemoteStatus::Ready(Box::new(source));
                    }
                    Err(error) => {
                        tracing::error!("Unable to inspect {url}: {error}");
                        self.state.remote = RemoteStatus::Failed {
                            input: url.to_string(),
                            error,
                        };
                    }
                }
                Update::Source
            }
            SourceEvent::Progress {
                operation,
                phase,
                fraction,
            } => {
                if !self.sources.is_current(operation) {
                    return Update::Nothing;
                }
                let text = match fraction {
                    Some(n) => format!("{phase} — {:.0}%", n * 100.0),
                    None => phase,
                };
                match operation {
                    crate::services::operation::Operation::Transfer(id) => {
                        let Some(download) = self.state.downloads.iter_mut().find(|d| d.id == id)
                        else {
                            return Update::Nothing;
                        };
                        download.state = DownloadState::Running { progress: text };
                        Update::Source
                    }
                    crate::services::operation::Operation::Record(_) => {
                        // Late "captured" ticks must not hide finalization.
                        if !self.state.recording_stopping || !text.starts_with("Recording") {
                            self.state.recording_progress = text;
                        }
                        Update::Source
                    }
                    crate::services::operation::Operation::Live(_) => {
                        self.state.live_progress = text;
                        Update::Playback
                    }
                    crate::services::operation::Operation::Clip(_) => {
                        self.state.remote_progress = text;
                        if let (Some(n), RenderState::Running { progress, .. }) =
                            (fraction, &mut self.state.render_state)
                        {
                            *progress = crate::domain::Progress::new(n);
                        }
                        Update::Render
                    }
                }
            }
            SourceEvent::Note { operation, text } => {
                if !self.sources.is_current(operation) {
                    return Update::Nothing;
                }
                match operation {
                    crate::services::operation::Operation::Live(_) => {
                        self.state.live_note = Some(text);
                        Update::Playback
                    }
                    _ => {
                        self.state.render_note = Some(text);
                        Update::Render
                    }
                }
            }
            SourceEvent::TransferFinished {
                operation,
                kind,
                result,
            } => {
                if !self.sources.is_current(operation) {
                    return Update::Nothing;
                }
                if kind == OnlineOperationKind::Record {
                    self.sources.finish_recording();
                    self.state.recording_stopping = false;
                    self.state.recording_progress.clear();
                    self.state.recording = match result {
                        Ok(SavedFile { path: output, .. }) => {
                            tracing::info!("Recording saved: {}", output.display());
                            self.saved_to_edit(std::slice::from_ref(&output));
                            RecordingState::Finished { output }
                        }
                        Err(error) => {
                            tracing::error!("Recording failed: {error}");
                            // Not before the user has read it.
                            self.state.quit_when_saved = false;
                            self.problem("The recording wasn't saved", &error.reason());
                            RecordingState::Failed { error }
                        }
                    };
                    return Update::Source;
                }
                self.sources.finish_transfer(operation);
                let crate::services::operation::Operation::Transfer(id) = operation else {
                    return Update::Nothing;
                };
                let (state, silent) = match result {
                    Ok(SavedFile {
                        path: output,
                        silent,
                    }) => {
                        tracing::info!("Online media saved: {}", output.display());
                        self.saved_to_edit(std::slice::from_ref(&output));
                        self.free_box(id, None);
                        (DownloadState::Finished { output }, silent)
                    }
                    Err(error) => {
                        tracing::error!("Download failed: {error}");
                        self.problem_elsewhere(
                            &[AppMode::Download],
                            "The download failed",
                            &error.reason(),
                        );
                        self.free_box(id, Some(error.user_message()));
                        (DownloadState::Failed { error }, false)
                    }
                };
                if let Some(download) = self.state.downloads.iter_mut().find(|d| d.id == id) {
                    download.state = state;
                    download.silent = silent;
                }
                Update::Source
            }
            SourceEvent::ClipFinished { job, result } => {
                if self.remote_clip_job != Some(job) {
                    tracing::debug!("Ignoring result of superseded online clip {job}");
                    return Update::Nothing;
                }
                self.remote_clip_job = None;
                self.sources.cancel_clip();
                match result {
                    Ok(output) => {
                        tracing::info!("Online clip saved: {}", output.display());
                        self.saved_to_edit(std::slice::from_ref(&output));
                        self.state.render_state = RenderState::Finished { output };
                    }
                    Err(error) => {
                        tracing::error!("Online clip failed: {error}");
                        let reason = error.reason();
                        let page = match self.state.render_vertical {
                            true => AppMode::Studio,
                            false => AppMode::Clip,
                        };
                        self.problem_elsewhere(&[page], "The clip wasn't saved", &reason);
                        self.state.render_state = RenderState::Failed { reason };
                    }
                }
                Update::Render
            }
            SourceEvent::Broadcast { request, result } => self.broadcast_found(request, result),
            SourceEvent::BroadcastReady { request, result } => {
                self.broadcast_ready(request, result)
            }
            SourceEvent::Recovered { outputs } => {
                self.saved_to_edit(&outputs);
                if let (Some(notice), false) = (&mut self.state.notice, outputs.is_empty()) {
                    notice.title = "An interrupted recording was saved".into();
                }
                Update::Source
            }
            SourceEvent::LiveClipProcessed { operation, result } => {
                if !self.sources.is_current(operation) {
                    return Update::Nothing;
                }
                self.sources.cancel_live_clip();
                self.live_cache = None;
                match result {
                    Ok(output) => {
                        tracing::info!("Clip saved: {}", output.display());
                        self.saved_to_edit(std::slice::from_ref(&output));
                        self.state.live_clip = LiveClipState::Saved { output };
                    }
                    Err(error) => {
                        tracing::error!("Live clip failed: {error}");
                        let message = error.reason();
                        self.problem_elsewhere(
                            &[AppMode::Clip, AppMode::Studio],
                            "The live clip wasn't saved",
                            &message,
                        );
                        self.state.live_clip = LiveClipState::Failed { message };
                    }
                }
                Update::Playback
            }
        }
    }

    /// Stops download `id` and takes it off the list. Returns whether it
    /// was running.
    fn cancel_download(&mut self, id: u64) -> bool {
        let Some(at) = self
            .state
            .downloads
            .iter()
            .position(|d| d.id == id && d.is_running())
        else {
            return false;
        };
        self.sources
            .cancel_transfer(crate::services::operation::Operation::Transfer(id));
        let download = self.state.downloads.remove(at);
        tracing::warn!("Download cancelled: {}", download.url);
        // Its box keeps the link, to start it again.
        for entry in &mut self.state.download_boxes {
            if entry.download == Some(id) {
                entry.download = None;
            }
        }
        true
    }

    /// What yt-dlp is given to download or record `source`, or why it can't.
    fn transfer_request(
        &self,
        source: &RemoteMediaSource,
        kind: OnlineOperationKind,
    ) -> Result<(PathBuf, OnlineTransferRequest), &'static str> {
        let tool = self
            .state
            .tool(ToolKind::YtDlp)
            .and_then(|status| status.usable_path().map(Path::to_path_buf))
            .ok_or("yt-dlp is required for online download and recording")?;
        let (Ok(ffmpeg), Ok(ffprobe)) = (
            self.tool_path(ToolKind::Ffmpeg),
            self.tool_path(ToolKind::Ffprobe),
        ) else {
            return Err("FFmpeg and ffprobe are required");
        };
        let request = OnlineTransferRequest {
            ffprobe,
            kind,
            output_dir: self.online_folder(),
            name: recording_name(source),
            quality: self.state.settings.download.quality,
            audio_only: self.state.settings.download.audio_only,
            vertical: self.state.settings.download.vertical,
            ffmpeg: Some(ffmpeg),
        };
        Ok((tool, request))
    }

    /// Downloads `source` beside the downloads running. Returns its number,
    /// or why it can't start.
    pub(super) fn start_download(
        &mut self,
        source: &RemoteMediaSource,
    ) -> Result<u64, &'static str> {
        if self.state.running_downloads() >= MAX_DOWNLOADS {
            return Err("Three downloads are running; wait for one to end");
        }
        let (tool, request) = self.transfer_request(source, OnlineOperationKind::Download)?;
        tracing::info!("Starting download: {}", source.url);
        let crate::services::operation::Operation::Transfer(id) =
            self.sources.transfer(source.url.clone(), tool, request)
        else {
            unreachable!("a download is a transfer");
        };
        let downloads = &mut self.state.downloads;
        // The oldest that ended make room.
        while downloads.len() >= LISTED_DOWNLOADS {
            let Some(at) = downloads.iter().position(|d| !d.is_running()) else {
                break;
            };
            downloads.remove(at);
        }
        downloads.push(Download {
            id,
            title: MediaSource::Remote(source.clone()).title(),
            url: source.url.clone(),
            state: DownloadState::Running {
                progress: "Starting…".into(),
            },
            // Known once its file is.
            silent: false,
        });
        Ok(id)
    }

    fn start_recording(&mut self) -> Update {
        let source = match &self.state.remote {
            RemoteStatus::Ready(source) => (**source).clone(),
            _ => {
                tracing::warn!("Open a link first");
                return Update::Nothing;
            }
        };
        if self.state.recording.is_running() {
            tracing::warn!("A recording is already running");
            return Update::Nothing;
        }
        if !source.metadata.is_live() {
            tracing::warn!("Record is for live sources; this source is not live");
            return Update::Nothing;
        }
        let (tool, request) = match self.transfer_request(&source, OnlineOperationKind::Record) {
            Ok(both) => both,
            Err(why) => {
                tracing::error!("{why}");
                return Update::Nothing;
            }
        };
        tracing::info!("Starting recording: {}", source.url);
        self.sources.transfer(source.url.clone(), tool, request);
        self.state.recording = RecordingState::Running {
            title: MediaSource::Remote(source.clone()).title(),
            url: source.url.clone(),
        };
        self.state.recording_stopping = false;
        self.state.recording_progress = "Connecting to live stream…".into();
        Update::Source
    }

    /// Applies `change` and persists the result if anything changed. A
    /// failed save keeps the in-memory change and is reported in the log.
    fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) -> Update {
        let mut next = self.state.settings.clone();
        change(&mut next);
        if next == self.state.settings {
            return Update::Nothing;
        }
        // The other pages' choices are kept only while Cliptera runs.
        let saved = next.kept() != self.state.settings.kept();
        self.state.settings = next;
        if saved {
            match self.settings.save(&self.state.settings) {
                Ok(()) => tracing::debug!(target: "cliptera::settings", "Settings saved"),
                Err(err) => {
                    tracing::error!(target: "cliptera::settings", "Could not save settings: {err}")
                }
            }
        }
        Update::Settings
    }

    fn refresh_tools(&mut self) {
        self.state.tools = self.tools.discover(&self.state.settings.tools);
        // libmpv is a library, not an executable: its status is whether the
        // player could be created.
        if let Some(status) = self
            .state
            .tools
            .iter_mut()
            .find(|t| t.kind == ToolKind::Libmpv)
        {
            status.availability = match (&self.player, &self.state.player_unavailable) {
                (Some(player), _) => {
                    let info = player.info();
                    ToolAvailability::Available {
                        path: info.library,
                        source: ToolSource::SystemPath,
                        version: info.version,
                    }
                }
                (None, reason) => ToolAvailability::Unavailable {
                    source: ToolSource::SystemPath,
                    reason: reason.clone().unwrap_or_else(|| "not loaded".into()),
                },
            };
        }
        for status in &self.state.tools {
            match status.usable_path() {
                Some(_) => tracing::debug!("{status}"),
                None => tracing::warn!("{status}"),
            }
        }
    }

    fn open_media(&mut self, path: PathBuf) -> Update {
        if self.state.media.path() != Some(path.as_path()) {
            self.forget_output_name();
        }
        let replaced_remote = self.clear_remote();
        self.start_local(path);
        if replaced_remote {
            Update::AllSources
        } else {
            Update::Media
        }
    }

    fn open_recent(&mut self, target: String) -> Update {
        if !(Recent {
            target: target.clone(),
            ..Default::default()
        })
        .is_link()
        {
            return self.open_media(target.into());
        }
        self.state.url = UrlField::new(target);
        match self.validate_url() {
            // The field shows it in any case.
            Update::Nothing => Update::Source,
            update => update,
        }
    }

    fn remember(&mut self, target: String, title: String) {
        self.update_settings(|s| s.remember(Recent { target, title }));
    }

    /// A name typed for one video isn't meant for the next one.
    fn forget_output_name(&mut self) {
        if self.state.active_source().is_some() {
            self.state.output_name.clear();
        }
    }

    fn start_local(&mut self, path: PathBuf) {
        tracing::info!("Opening video: {}", file_name_lossy(&path));
        self.forget_selection();
        self.forget_auto_result();
        self.stop_player();
        self.state.preview_error = None;
        // Only a live stream is muted on pages that don't show it.
        self.bring_source_back();

        let ffprobe = self
            .state
            .tool(ToolKind::Ffprobe)
            .and_then(|status| status.usable_path().map(|p| p.to_path_buf()));
        let Some(ffprobe) = ffprobe else {
            let reason = self
                .state
                .tool(ToolKind::Ffprobe)
                .map_or_else(|| "not detected".to_owned(), ToString::to_string);
            let error = MediaLoadError::ToolUnavailable(reason);
            tracing::error!("Unable to open video: {error}");
            self.state.media = MediaStatus::Failed { path, error };
            return;
        };

        let request = self.media.open(path.clone(), ffprobe);
        tracing::debug!("Media request {request} started");
        self.state.media = MediaStatus::Opening { request, path };
    }

    fn open_dropped(&mut self, paths: Vec<PathBuf>) -> Update {
        let (supported, rejected): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|p| has_video_extension(p));
        for path in &rejected {
            tracing::warn!(
                "Ignoring dropped file {}: not a supported video file type",
                file_name_lossy(path)
            );
        }
        let mut supported = supported.into_iter();
        let Some(first) = supported.next() else {
            return Update::Nothing;
        };
        let ignored = supported.count();
        if ignored > 0 {
            tracing::info!(
                "Cliptera opens one video at a time; ignoring {ignored} other dropped video(s)"
            );
        }
        self.open_media(first)
    }

    fn on_media_event(&mut self, event: MediaEvent) -> Update {
        let (request, pending) = match &event {
            MediaEvent::Validated { request } | MediaEvent::Finished { request, .. } => {
                (*request, self.state.media.pending_request())
            }
        };
        if pending != Some(request) {
            tracing::debug!("Ignoring result of superseded media request {request}");
            return Update::Nothing;
        }
        let path = self
            .state
            .media
            .path()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();

        match event {
            MediaEvent::Validated { request } => {
                self.state.media = MediaStatus::Inspecting { request, path };
            }
            MediaEvent::Finished {
                result: Ok(media), ..
            } => {
                log_media_details(&media);
                self.load_into_player(&media);
                // Only links are listed to open again.
                self.state.media = MediaStatus::Ready(media);
            }
            MediaEvent::Finished {
                result: Err(error), ..
            } => {
                tracing::error!("Unable to read {}: {error}", file_name_lossy(&path));
                self.state.media = MediaStatus::Failed { path, error };
            }
        }
        Update::Media
    }
}

/// Durations offered by the recent-range shortcuts.
pub const RECENT_RANGE_SECONDS: [u32; 7] = [15, 30, 60, 120, 180, 240, 300];

/// What a source can be recognised by later: a live stream's title changes, its
/// channel doesn't.
fn lasting_name(source: &RemoteMediaSource) -> String {
    let info = &source.metadata;
    let channel = info.channel.clone().or_else(|| info.uploader.clone());
    channel
        .filter(|name| info.is_live() && !name.trim().is_empty())
        .unwrap_or_else(|| MediaSource::Remote(source.clone()).title())
}

/// `Streamer 2026-12-01 16-25-03`: whose stream it is and when it was recorded.
fn recording_name(source: &RemoteMediaSource) -> String {
    let info = &source.metadata;
    let who = info
        .channel
        .as_deref()
        .or(info.uploader.as_deref())
        .or(info.title.as_deref())
        .map(safe_file_stem)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "recording".to_owned());
    format!("{who} {}", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"))
}

/// `1:05`, or `1:02:05` from an hour.
pub(crate) fn clock(time: Timecode) -> String {
    let seconds = (time.as_micros() + 500_000) / 1_000_000;
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

pub(crate) fn recent_label(seconds: u32) -> String {
    if seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/// The most recent `seconds` ending at the playhead, inside `bounds` (one
/// continuous seekable/cached interval). Returns the range and, when less
/// history exists than requested, the duration actually available.
fn recent_range(
    bounds: Option<(Timecode, Timecode)>,
    playhead: Timecode,
    length: Timecode,
) -> Result<(TimeRange, Option<Timecode>), String> {
    let (lower, upper) = bounds.ok_or_else(|| {
        "no continuous cached footage is available at the playhead yet".to_owned()
    })?;
    let end = if playhead > lower && playhead <= upper {
        playhead
    } else {
        upper
    };
    if end.as_micros() <= lower.as_micros().saturating_add(MIN_SELECTION_MICROS) {
        return Err("not enough cached footage before the playhead".into());
    }
    let wanted_start = end.as_micros().saturating_sub(length.as_micros());
    let start = Timecode::from_micros(wanted_start.max(lower.as_micros()));
    let range = TimeRange::new(start, end).map_err(|e| e.to_string())?;
    // Measured, not from `wanted_start`: that stops at 0 on a timeline
    // starting there.
    let shortfall = (range.duration() < length).then(|| range.duration());
    Ok((range, shortfall))
}

fn log_remote_details(source: &RemoteMediaSource) {
    let info = &source.metadata;
    tracing::info!(
        "Source detected: {}",
        info.title.as_deref().unwrap_or("untitled")
    );
    tracing::info!("Platform: {}", source.platform);
    if info.is_live() {
        tracing::info!("Live stream: the duration grows while it is live");
    } else {
        match info.duration {
            Some(duration) => tracing::info!("Duration: {duration}"),
            None => tracing::warn!("Duration: unavailable"),
        }
    }
    if let Some((w, h)) = info.resolution() {
        tracing::info!("Resolution: {w}x{h}");
    }
    tracing::info!("Source ready: {}", source.url);
}

fn log_media_details(media: &Media) {
    match media.resolution() {
        Some((w, h)) => tracing::info!("Media detected: {w}x{h}"),
        None if media.has_video() => tracing::info!("Media detected: resolution unavailable"),
        None => tracing::info!("Media detected: audio only, no video stream"),
    }
    match media.duration {
        Some(duration) => tracing::info!("Duration: {duration}"),
        None => tracing::warn!("Duration: unavailable"),
    }
    if media.has_video() {
        tracing::info!(
            "Video codec: {}",
            media.video_codec().unwrap_or("unavailable")
        );
    }
    if media.has_audio() {
        tracing::info!(
            "Audio codec: {}",
            media.audio_codec().unwrap_or("unavailable")
        );
    }
    tracing::info!("Media ready: {}", media.file_name());
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::app::state::AutoTask;

    /// Types `url` into Download's box `slot` and presses its button.
    fn type_into_box(h: &mut Harness, slot: usize, url: &str) -> Update {
        h.controller.dispatch(Action::DownloadBoxEdited {
            slot,
            text: url.into(),
        });
        h.controller.dispatch(Action::StartBox(slot))
    }

    /// A download said to be running.
    pub(super) fn running_download(id: u64, url: &str) -> Download {
        Download {
            id,
            url: crate::domain::source::SourceUrl::parse(url).unwrap(),
            title: "A video".into(),
            state: DownloadState::Running {
                progress: "Downloading… — 10%".into(),
            },
            silent: false,
        }
    }
    use crate::domain::media::tests::bare_media;
    use crate::domain::{RenderMode, ThemeMode};
    use crate::services::auto_edit::tests::FakeAutoEdit;
    use crate::services::background::tests::background;
    use crate::services::background::{Background, ServiceEvents};
    use crate::services::editor::tests::FakeEditor;
    use crate::services::editor::{EditorService, KeepNothing};
    use crate::services::media::tests::FakeProbe;
    use crate::services::media::ProbeError;
    use crate::services::playback::tests::FakePlayer;
    use crate::services::render::tests::FakeBackend as FakeRenderBackend;
    use crate::services::render::{RenderBackend, RenderService};
    use crate::services::settings::{MemorySettingsStore, SettingsStore, SettingsStoreError};
    use crate::services::source::tests::{sample_info, FakeBackend};
    use crate::services::source::OnlineSourceBackend;
    use crate::services::tools::tests::{FakeLocator, FakeVerifier};

    mod anything;
    mod broadcast;
    mod cutout;
    mod director;
    mod dragging;
    mod editing;
    mod look;
    mod players;
    mod projects;

    use std::cell::RefCell;
    use std::rc::Rc;

    /// What the desktop was asked for.
    #[derive(Clone, Default)]
    struct FakeDesktop(Rc<RefCell<Vec<String>>>);

    impl Desktop for FakeDesktop {
        fn show_in_folder(&self, path: &Path) {
            self.0.borrow_mut().push(format!("show {}", path.display()));
        }
        fn notify(&self, title: &str, text: &str) {
            self.0.borrow_mut().push(format!("{title}: {text}"));
        }
        fn keep_awake(&self, why: Option<&str>) {
            self.0.borrow_mut().push(format!("awake: {why:?}"));
        }
        fn open_link(&self, link: &str) {
            self.0.borrow_mut().push(format!("open {link}"));
        }
    }

    struct Harness {
        desktop: FakeDesktop,
        auto_edit: Arc<FakeAutoEdit>,
        controller: AppController,
        events: ServiceEvents,
        edit_player: FakePlayer,
        /// Every video on top's player.
        layer_player: FakePlayer,
        background: Background,
        _runtime: tokio::runtime::Runtime,
    }

    impl Harness {
        fn new(tools: Vec<&'static str>, probe: Result<Media, ProbeError>) -> Self {
            Self::with_store(tools, probe, Box::new(MemorySettingsStore::new()))
        }

        fn with_store(
            tools: Vec<&'static str>,
            probe: Result<Media, ProbeError>,
            store: Box<dyn SettingsStore>,
        ) -> Self {
            Self::build(
                tools,
                probe,
                store,
                Arc::new(FakeBackend::returning(Ok(sample_info()))),
                Err(PlaybackError::Unavailable("libmpv not found".into())),
                Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
            )
        }

        fn with_backend(
            tools: Vec<&'static str>,
            probe: Result<Media, ProbeError>,
            backend: Arc<dyn OnlineSourceBackend>,
        ) -> Self {
            Self::build(
                tools,
                probe,
                Box::new(MemorySettingsStore::new()),
                backend,
                Err(PlaybackError::Unavailable("libmpv not found".into())),
                Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
            )
        }

        fn with_player(probe: Result<Media, ProbeError>, player: FakePlayer) -> Self {
            Self::build(
                vec!["ffprobe"],
                probe,
                Box::new(MemorySettingsStore::new()),
                Arc::new(FakeBackend::returning(Ok(sample_info()))),
                Ok(Box::new(player)),
                Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
            )
        }

        fn with_render_backend(
            probe: Result<Media, ProbeError>,
            player: FakePlayer,
            render_backend: Arc<dyn RenderBackend>,
        ) -> Self {
            Self::build(
                vec!["ffprobe", "ffmpeg"],
                probe,
                Box::new(MemorySettingsStore::new()),
                Arc::new(FakeBackend::returning(Ok(sample_info()))),
                Ok(Box::new(player)),
                render_backend,
            )
        }

        fn build(
            tools: Vec<&'static str>,
            probe: Result<Media, ProbeError>,
            store: Box<dyn SettingsStore>,
            backend: Arc<dyn OnlineSourceBackend>,
            player: Result<Box<dyn PlaybackBackend>, PlaybackError>,
            render_backend: Arc<dyn RenderBackend>,
        ) -> Self {
            let (runtime, bg, events) = background();
            let auto_edit = Arc::new(FakeAutoEdit::with_speech());
            let edit_player = FakePlayer::default();
            let layer_player = FakePlayer::default();
            let desktop = FakeDesktop::default();
            let controller = AppController::new(
                SettingsService::new(store),
                tool_service(tools, bg.clone()),
                MediaService::new(Arc::new(FakeProbe(probe)), bg.clone()),
                SourceService::new(backend, bg.clone()),
                player,
                RenderService::new(render_backend, bg.clone()),
                AutoEditService::new(auto_edit.clone(), bg.clone()),
                editor_parts(bg.clone(), &edit_player, &layer_player),
                Box::new(desktop.clone()),
            );
            Self {
                desktop,
                auto_edit,
                controller,
                events,
                edit_player,
                layer_player,
                background: bg,
                _runtime: runtime,
            }
        }

        /// Feeds the next background event to the controller, as the UI
        /// thread's event pump does.
        fn pump_one(&mut self) -> Update {
            loop {
                let event = self
                    .events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("background event");
                // What Edit does with a saved file comes at any time.
                let aside = matches!(event, ServiceEvent::Editor(_));
                let update = self.controller.dispatch(Action::Service(event));
                if !aside {
                    return update;
                }
            }
        }

        /// Processes tool verification events so tools become available.
        fn settle_tools(&mut self, count: usize) {
            for _ in 0..count {
                self.pump_one();
            }
        }
    }

    fn editor_parts(bg: Background, player: &FakePlayer, layer: &FakePlayer) -> EditorParts {
        let (player, layer) = (player.clone(), layer.clone());
        EditorParts::new(
            EditorService::new(Arc::new(FakeEditor), bg),
            Box::new(KeepNothing),
            Box::new(move || {
                let layer = layer.clone();
                Ok(EditPlayers {
                    preview: Box::new(player.clone()),
                    music: None,
                    layer: Some(Box::new(move || Ok(Box::new(layer.clone())))),
                })
            }),
        )
    }

    fn tool_service(found: Vec<&'static str>, bg: Background) -> ToolService {
        ToolService::new(
            Box::new(FakeLocator(found)),
            Arc::new(FakeVerifier(vec![])),
            bg,
        )
    }

    fn video_file(dir: &tempfile::TempDir, name: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, b"not really a video; the probe is faked").unwrap();
        path
    }

    #[test]
    fn the_graphics_card_decodes_until_a_crash_or_settings_say_otherwise() {
        let player = FakePlayer::default();
        let card = player.1.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        assert_eq!(card.get(), Some(true), "on from the start");

        h.controller.decoder_crashed();
        assert_eq!(card.get(), Some(false));
        assert!(!h.controller.state.settings.hardware_decoding);
        let notice = h.controller.state.notice.clone().unwrap();
        assert_eq!(notice.kind, NoticeKind::Problem);
        assert!(notice.detail.contains("Settings"), "{notice:?}");
        // Already off: nothing new to tell.
        let told = h.controller.state.notice_count;
        h.controller.decoder_crashed();
        assert_eq!(h.controller.state.notice_count, told);

        assert_eq!(
            h.controller.dispatch(Action::SetHardwareDecoding(true)),
            Update::Settings
        );
        assert_eq!(card.get(), Some(true));
        assert!(h.controller.state.settings.hardware_decoding);
    }

    #[test]
    fn live_eof_recovers_without_interrupting_pauses_or_exports() {
        use crate::domain::source::{LiveStatus, SourceUrl};
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        let mut info = sample_info();
        info.live_status = LiveStatus::IsLive;
        h.controller.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
            SourceUrl::parse("https://www.twitch.tv/danucd").unwrap(),
            info,
        )));
        let now = Instant::now();
        h.controller.state.playback.status = PlaybackStatus::Paused;
        h.controller.check_live_playback(now);
        h.controller
            .check_live_playback(now + Duration::from_secs(60));
        assert!(commands.borrow().is_empty());
        h.controller.state.playback.status = PlaybackStatus::Ended;
        // An export from the preview cache inhibits reconnecting.
        h.controller.state.live_clip = LiveClipState::Saving {
            output: PathBuf::from("clip.mp4"),
            temp: None,
            transform: LiveClipTransform::None,
            range: TimeRange::new(Timecode::ZERO, Timecode::from_millis(1_000)).unwrap(),
        };
        h.controller
            .check_live_playback(now + Duration::from_secs(120));
        assert!(commands.borrow().is_empty());
        h.controller.state.live_clip = LiveClipState::Idle;
        for attempt in 0..4 {
            let tick = now + Duration::from_secs(180 + attempt * 40);
            h.controller.state.playback.status = PlaybackStatus::Ended;
            h.controller.check_live_playback(tick);
            h.controller
                .check_live_playback(tick + Duration::from_secs(31));
        }
        assert_eq!(
            commands
                .borrow()
                .iter()
                .filter(|c| c.starts_with("load-url "))
                .count(),
            3
        );
        assert_eq!(h.controller.live_recovery.attempts(), 3);
    }

    fn live_source(url: &str) -> RemoteMediaSource {
        use crate::domain::source::{LiveStatus, SourceUrl};
        let mut info = sample_info();
        info.live_status = LiveStatus::IsLive;
        info.duration = None;
        info.title = Some(format!("Live {url}"));
        RemoteMediaSource::new(SourceUrl::parse(url).unwrap(), info)
    }

    fn next_source_event(h: &mut Harness) -> SourceEvent {
        loop {
            match h.events.recv_timeout(Duration::from_secs(5)) {
                Some(ServiceEvent::Source(event)) => return event,
                Some(other) => {
                    h.controller.dispatch(Action::Service(other));
                }
                None => panic!("expected a source event"),
            }
        }
    }

    #[test]
    fn stop_waits_for_finalization_and_cancel_ignores_stale_completion() {
        use crate::services::operation::Operation;
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        assert_eq!(
            h.controller.dispatch(Action::StartRecording),
            Update::Source
        );
        h.controller.dispatch(Action::StopRecording);
        assert!(h.controller.state.recording_stopping);
        assert!(
            h.controller.state.recording.is_running(),
            "saving is not done yet"
        );
        // Cancelling the (absent) download must not touch the recording.
        assert_eq!(
            h.controller.dispatch(Action::CancelOnlineOperation),
            Update::Nothing
        );
        assert!(h.controller.state.recording_stopping);
        let finished = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(finished)));
        assert!(matches!(
            &h.controller.state.recording,
            RecordingState::Finished { output } if output.ends_with("recording.mp4")
        ));
        let stale = SourceEvent::TransferFinished {
            operation: Operation::Record(999),
            kind: OnlineOperationKind::Record,
            result: Ok(SavedFile {
                path: PathBuf::from("old.mp4"),
                silent: false,
            }),
        };
        assert_eq!(
            h.controller
                .dispatch(Action::Service(ServiceEvent::Source(stale))),
            Update::Nothing
        );
        let stale = SourceEvent::Progress {
            operation: Operation::Record(999),
            phase: "old".into(),
            fraction: Some(0.5),
        };
        assert_eq!(
            h.controller
                .dispatch(Action::Service(ServiceEvent::Source(stale))),
            Update::Nothing
        );
    }

    #[test]
    fn recording_runs_independently_of_navigation_new_sources_and_downloads() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        let live = live_source("https://www.twitch.tv/streamer");
        h.controller.dispatch(Action::SetMode(AppMode::Record));
        h.controller.state.remote = RemoteStatus::Ready(Box::new(live.clone()));
        assert_eq!(
            h.controller.dispatch(Action::StartRecording),
            Update::Source
        );
        assert!(h.controller.state.unfinished().is_some_and(|u| u.recording));

        // Every tab stays reachable while recording.
        for mode in [
            AppMode::Clip,
            AppMode::Studio,
            AppMode::Download,
            AppMode::Director,
            AppMode::Edit,
            AppMode::Record,
        ] {
            assert_eq!(h.controller.dispatch(Action::SetMode(mode)), Update::Mode);
        }
        // A second recording is refused; the first is untouched.
        assert_eq!(
            h.controller.dispatch(Action::StartRecording),
            Update::Nothing
        );

        // A video downloads from one of Download's boxes meanwhile.
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        assert_eq!(
            type_into_box(&mut h, 0, "https://youtu.be/abc"),
            Update::Source
        );
        let inspected = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(inspected)));
        assert!(h.controller.state.downloading());
        let downloaded = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(downloaded)));
        assert!(matches!(
            h.controller.state.downloads.as_slice(),
            [Download {
                state: DownloadState::Finished { .. },
                ..
            }]
        ));

        // The recording still targets the original live URL.
        assert_eq!(
            h.controller.state.recording,
            RecordingState::Running {
                title: MediaSource::Remote(live.clone()).title(),
                url: live.url.clone(),
            }
        );
        // Clearing the shown source doesn't stop it either.
        h.controller.dispatch(Action::ClearSource);
        assert!(h.controller.state.recording.is_running());

        h.controller.dispatch(Action::StopRecording);
        let saved = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(saved)));
        assert!(matches!(
            h.controller.state.recording,
            RecordingState::Finished { .. }
        ));
    }

    #[test]
    fn three_boxes_download_at_once_each_on_its_own() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        let boxes = |h: &Harness| h.controller.state.download_boxes.clone();
        // An empty box doesn't start; what isn't a link says so.
        assert_eq!(h.controller.dispatch(Action::StartBox(0)), Update::Nothing);
        assert_eq!(type_into_box(&mut h, 0, "not a link"), Update::Source);
        assert!(boxes(&h)[0].problem.is_some() && !boxes(&h)[0].busy());

        // Download all starts every box with a link; the same video in two
        // boxes downloads once.
        for (slot, url) in [
            (0, "https://youtu.be/a"),
            (1, "https://youtu.be/b"),
            (2, "https://youtu.be/a"),
        ] {
            h.controller.dispatch(Action::DownloadBoxEdited {
                slot,
                text: url.into(),
            });
        }
        assert_eq!(h.controller.dispatch(Action::StartDownload), Update::Source);
        let now = boxes(&h);
        assert!(now[0].checking.is_some() && now[1].checking.is_some());
        assert!(now[2].checking.is_none(), "{:?}", now[2]);
        assert!(now[2]
            .problem
            .as_deref()
            .is_some_and(|p| p.contains("box 1")));
        // A link being checked stays as it is.
        assert_eq!(
            h.controller.dispatch(Action::DownloadBoxEdited {
                slot: 0,
                text: "https://youtu.be/z".into()
            }),
            Update::Nothing
        );
        assert_eq!(
            type_into_box(&mut h, 2, "https://youtu.be/c"),
            Update::Source
        );

        // Checked, each box downloads, all three at once. What the downloads
        // report waits, to see them running together.
        let mut later = Vec::new();
        while boxes(&h).iter().any(|b| b.checking.is_some()) {
            match next_source_event(&mut h) {
                event @ SourceEvent::BoxInspected { .. } => {
                    h.controller
                        .dispatch(Action::Service(ServiceEvent::Source(event)));
                }
                event => later.push(event),
            }
        }
        assert_eq!(h.controller.state.running_downloads(), 3);
        let ids: Vec<u64> = boxes(&h).iter().map(|b| b.download.unwrap()).collect();

        // Each reports in its own box.
        h.controller.dispatch(Action::Service(ServiceEvent::Source(
            SourceEvent::Progress {
                operation: crate::services::operation::Operation::Transfer(ids[1]),
                phase: "Downloading…".into(),
                fraction: Some(0.5),
            },
        )));
        let progress = |h: &Harness, id: u64| {
            h.controller
                .state
                .downloads
                .iter()
                .find(|d| d.id == id)
                .map(|d| d.state.clone())
        };
        assert_eq!(
            progress(&h, ids[1]),
            Some(DownloadState::Running {
                progress: "Downloading… — 50%".into()
            })
        );
        assert_eq!(
            progress(&h, ids[0]),
            Some(DownloadState::Running {
                progress: "Starting…".into()
            })
        );

        // Cancelling box 1 stops only its download, and keeps its link.
        assert_eq!(h.controller.dispatch(Action::CancelBox(0)), Update::Source);
        assert_eq!(h.controller.state.running_downloads(), 2);
        assert_eq!(boxes(&h)[0].download, None);
        assert_eq!(boxes(&h)[0].text, "https://youtu.be/a");

        // The others end; a saved one empties its box. What the cancelled
        // one may have reported is let go.
        for event in later {
            h.controller
                .dispatch(Action::Service(ServiceEvent::Source(event)));
        }
        while h.controller.state.downloading() {
            let event = next_source_event(&mut h);
            h.controller
                .dispatch(Action::Service(ServiceEvent::Source(event)));
        }
        while let Some(ServiceEvent::Source(event)) =
            h.events.recv_timeout(Duration::from_millis(200))
        {
            h.controller
                .dispatch(Action::Service(ServiceEvent::Source(event)));
        }
        let now = boxes(&h);
        assert!(now.iter().all(|b| !b.busy()), "{now:?}");
        assert_eq!(
            now.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(),
            ["https://youtu.be/a", "", ""]
        );
        let urls: Vec<&str> = h
            .controller
            .state
            .downloads
            .iter()
            .map(|d| {
                assert!(matches!(d.state, DownloadState::Finished { .. }), "{d:?}");
                d.url.as_str()
            })
            .collect();
        assert_eq!(urls, ["https://youtu.be/b", "https://youtu.be/c"]);

        // Ended ones can be taken off the list.
        assert_eq!(
            h.controller.dispatch(Action::ClearDownloads),
            Update::Source
        );
        assert!(h.controller.state.downloads.is_empty());
    }

    #[test]
    fn a_box_refuses_a_live_stream_and_keeps_its_link() {
        let mut info = sample_info();
        info.live_status = crate::domain::source::LiveStatus::IsLive;
        info.duration = None;
        let mut h = online_harness(FakeBackend::returning(Ok(info)));
        assert_eq!(
            type_into_box(&mut h, 1, "https://kick.com/someone"),
            Update::Source
        );
        let inspected = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(inspected)));
        let entry = &h.controller.state.download_boxes[1];
        assert!(entry
            .problem
            .as_deref()
            .is_some_and(|p| p.contains("Record")));
        assert_eq!(entry.text, "https://kick.com/someone");
        assert!(!entry.busy() && h.controller.state.downloads.is_empty());
    }

    /// Downloads `url` from box 0 with the backend's answers, to the end.
    fn download_in_box(h: &mut Harness, url: &str) -> Download {
        type_into_box(h, 0, url);
        let inspected = next_source_event(h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(inspected)));
        let downloaded = next_source_event(h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(downloaded)));
        h.controller.state.downloads.last().cloned().unwrap()
    }

    #[test]
    fn a_video_its_site_sends_without_sound_says_so() {
        // As yt-dlp finds some Instagram posts: every format silent, and so
        // is the file saved.
        let mut info = sample_info();
        info.extractor = Some("Instagram".into());
        info.sound = Some(false);
        let mut h = online_harness(FakeBackend {
            silent: true,
            ..FakeBackend::returning(Ok(info))
        });
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        let reel = "https://www.instagram.com/reel/Cx0Ab1Cd2Ef/";

        // Only its sound: there is none, which the box says at once.
        h.controller.dispatch(Action::SetAudioOnly(true));
        type_into_box(&mut h, 0, reel);
        let inspected = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(inspected)));
        let entry = &h.controller.state.download_boxes[0];
        assert_eq!(
            entry.problem.as_deref(),
            Some("Instagram sends this video without sound, so there is none to save")
        );
        assert_eq!(entry.text, reel, "the link stays, to save the video");
        assert!(!entry.busy() && h.controller.state.downloads.is_empty());

        // The video is saved, without sound, and that is said.
        h.controller.dispatch(Action::SetAudioOnly(false));
        h.controller.dispatch(Action::StartBox(0));
        let inspected = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(inspected)));
        assert_eq!(h.controller.state.download_boxes[0].problem, None);
        let downloaded = next_source_event(&mut h);
        h.controller
            .dispatch(Action::Service(ServiceEvent::Source(downloaded)));
        let [download] = h.controller.state.downloads.as_slice() else {
            panic!("{:?}", h.controller.state.downloads)
        };
        assert!(download.silent);
        assert!(matches!(download.state, DownloadState::Finished { .. }));
        assert_eq!(h.controller.state.download_boxes[0].text, "");
    }

    #[test]
    fn only_a_site_that_sends_no_sound_is_refused_for_sound_only() {
        for sound in [Some(true), None] {
            let mut info = sample_info();
            info.sound = sound;
            let mut h = online_harness(FakeBackend::returning(Ok(info)));
            h.controller.dispatch(Action::SetAudioOnly(true));
            let download = download_in_box(&mut h, "https://youtu.be/abc");
            assert_eq!(h.controller.state.download_boxes[0].problem, None);
            assert!(
                matches!(download.state, DownloadState::Finished { .. }),
                "{sound:?}: {download:?}"
            );
            assert!(!download.silent, "{sound:?}");
        }
    }

    #[test]
    fn what_is_said_of_a_saved_video_is_what_its_file_holds() {
        // Marked silent, but the file has sound: nothing is said of it.
        let mut info = sample_info();
        info.sound = Some(false);
        let mut h = online_harness(FakeBackend::returning(Ok(info)));
        assert!(!download_in_box(&mut h, "https://youtu.be/abc").silent);
        // Not marked, but the file has none: that is said.
        let mut h = online_harness(FakeBackend {
            silent: true,
            ..FakeBackend::returning(Ok(sample_info()))
        });
        assert!(download_in_box(&mut h, "https://youtu.be/abc").silent);
    }

    #[test]
    fn cancel_affects_only_its_own_operation() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.dispatch(Action::StartRecording);
        // Cancelling a download leaves the recording alone.
        h.controller
            .state
            .downloads
            .push(running_download(7, "https://youtu.be/abc"));
        assert_eq!(
            h.controller.dispatch(Action::CancelOnlineOperation),
            Update::Source
        );
        assert!(h.controller.state.downloads.is_empty());
        assert!(h.controller.state.recording.is_running());
        assert!(!h.controller.state.recording_stopping);

        // Cancelling the recording leaves a finished download alone.
        h.controller.state.downloads.push(Download {
            state: DownloadState::Finished {
                output: PathBuf::from("video.mp4"),
            },
            ..running_download(8, "https://youtu.be/abc")
        });
        assert_eq!(
            h.controller.dispatch(Action::CancelRecording),
            Update::Source
        );
        assert_eq!(h.controller.state.recording, RecordingState::Idle);
        assert!(matches!(
            h.controller.state.downloads[0].state,
            DownloadState::Finished { .. }
        ));
        // The aborted recording never reports back.
        assert!(h
            .events
            .recv_timeout(Duration::from_millis(200))
            .is_none_or(|e| !matches!(
                e,
                ServiceEvent::Source(SourceEvent::TransferFinished { .. })
            )));
    }

    #[test]
    fn download_refuses_live_links_and_stops_their_preview() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        // A live link opened on Download, which is shown again.
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        h.controller.dispatch(Action::SetMode(AppMode::Settings));
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.recording = RecordingState::Running {
            title: "other".into(),
            url: crate::domain::source::SourceUrl::parse("https://kick.com/b").unwrap(),
        };

        h.controller.dispatch(Action::SetMode(AppMode::Download));
        assert!(commands.borrow().iter().any(|c| c == "stop"));
        assert!(!h.controller.state.playback.has_media());
        assert!(h
            .controller
            .state
            .download_notice
            .as_deref()
            .is_some_and(|n| n.contains("Record")));
        // Download downloads from its boxes, not from the link opened there.
        assert_eq!(
            h.controller.dispatch(Action::StartDownload),
            Update::Nothing
        );
        assert!(h.controller.state.downloads.is_empty());
        // No reconnect/preview in Download.
        let loads = commands
            .borrow()
            .iter()
            .filter(|c| c.starts_with("load"))
            .count();
        assert_eq!(h.controller.dispatch(Action::GoToLive), Update::Nothing);
        assert_eq!(
            commands
                .borrow()
                .iter()
                .filter(|c| c.starts_with("load"))
                .count(),
            loads
        );
        assert!(
            h.controller.state.recording.is_running(),
            "recording untouched"
        );
    }

    #[test]
    fn what_one_page_opens_is_not_shown_on_another() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://kick.com/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        // Clip's stream is put away; Cuts & Subtitles has nothing open.
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        assert_eq!(*commands.borrow(), ["stop"]);
        assert!(!h.controller.state.playback.has_media());
        assert_eq!(h.controller.state.active_source(), None);
        h.controller.dispatch(Action::StartAutoEdit);
        assert_eq!(h.controller.state.auto.task, None);
        assert!(h.controller.state.auto.failed);
        // Edit shows none and changes nothing.
        h.controller.dispatch(Action::SetMode(AppMode::Edit));
        assert_eq!(*commands.borrow(), ["stop"]);
        for page in [AppMode::Record, AppMode::Download, AppMode::Studio] {
            h.controller.dispatch(Action::SetMode(page));
            assert_eq!(h.controller.state.active_source(), None, "{page:?}");
        }

        // Back on Clip, its stream plays again.
        commands.borrow_mut().clear();
        h.controller.dispatch(Action::SetMode(AppMode::Clip));
        assert!(
            matches!(&h.controller.state.remote, RemoteStatus::Ready(s) if s.url.as_str().contains("kick.com/a"))
        );
        assert!(commands.borrow().iter().any(|c| c.starts_with("load")));
    }

    #[test]
    fn download_takes_a_live_link_to_record() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        let live = live_source("https://www.twitch.tv/streamer");
        h.controller.state.remote = RemoteStatus::Ready(Box::new(live.clone()));
        assert_eq!(h.controller.dispatch(Action::RecordLink), Update::Mode);
        assert_eq!(h.controller.state.mode, AppMode::Record);
        assert!(matches!(
            &h.controller.state.remote,
            RemoteStatus::Validating { url, .. } if *url == live.url
        ));
        // Download keeps it.
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        assert!(matches!(&h.controller.state.remote, RemoteStatus::Ready(s) if s.url == live.url));
        // A link Record has already isn't checked again.
        h.controller.dispatch(Action::SetMode(AppMode::Record));
        h.controller.state.remote = RemoteStatus::Ready(Box::new(live.clone()));
        h.controller.dispatch(Action::SetMode(AppMode::Download));
        assert_eq!(h.controller.dispatch(Action::RecordLink), Update::Mode);
        assert!(matches!(
            &h.controller.state.remote,
            RemoteStatus::Ready(s) if s.url == live.url
        ));
    }

    #[test]
    fn a_video_opened_on_auto_cut_stays_there_where_it_was_left() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("a.mp4", 20_000)), player);
        h.settle_tools(1);
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "a.mp4");
        h.controller.dispatch(Action::OpenMedia(file));
        h.pump_one();
        h.pump_one();
        let path = h.controller.state.loaded_media().unwrap().path.clone();
        // Where the player says it is.
        h.controller.state.playback.position = Timecode::from_millis(4_000);
        for page in [AppMode::Clip, AppMode::Studio, AppMode::Settings] {
            h.controller.dispatch(Action::SetMode(page));
            assert_eq!(h.controller.state.loaded_media(), None, "{page:?}");
        }
        commands.borrow_mut().clear();
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        assert_eq!(
            h.controller.state.loaded_media().map(|m| m.path.clone()),
            Some(path)
        );
        assert!(commands.borrow().iter().any(|c| c == "seek 4000"));
        assert_eq!(
            h.controller.state.playback.position,
            Timecode::from_millis(4_000)
        );
    }

    #[test]
    fn an_online_video_plays_on_unseen_on_pages_that_dont_show_it() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.controller.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
            crate::domain::source::SourceUrl::parse("https://youtu.be/abc").unwrap(),
            sample_info(),
        )));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        // Its sound goes on; its picture isn't even decoded.
        h.controller.dispatch(Action::SetMode(AppMode::Edit));
        assert_eq!(*commands.borrow(), ["hide picture"]);
        assert_eq!(h.controller.state.playback.status, PlaybackStatus::Playing);
        // Still loaded: nothing is fetched again, the picture is back.
        h.controller.dispatch(Action::SetMode(AppMode::Clip));
        assert_eq!(*commands.borrow(), ["hide picture", "picture"]);
    }

    #[test]
    fn what_plays_goes_on_unseen_while_settings_are_open() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.controller.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
            crate::domain::source::SourceUrl::parse("https://youtu.be/abc").unwrap(),
            sample_info(),
        )));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        assert_eq!(
            h.controller.dispatch(Action::SetMode(AppMode::Settings)),
            Update::Mode
        );
        assert_eq!(*commands.borrow(), ["hide picture"]);
        assert!(h.controller.state.playback.has_media(), "still loaded");
        h.controller.dispatch(Action::SetMode(AppMode::Clip));
        assert_eq!(*commands.borrow(), ["hide picture", "picture"]);
        assert!(matches!(h.controller.state.remote, RemoteStatus::Ready(_)));

        // A live stream's picture is still decoded, so that its recent
        // footage can be clipped afterwards.
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://kick.com/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        commands.borrow_mut().clear();
        h.controller.dispatch(Action::SetMode(AppMode::Settings));
        assert_eq!(*commands.borrow(), ["hide picture, decoding"]);
        h.controller.dispatch(Action::SetMode(AppMode::Clip));
        assert_eq!(*commands.borrow(), ["hide picture, decoding", "picture"]);
    }

    #[test]
    fn a_video_opened_from_settings_or_download_is_shown_on_clip() {
        let dir = tempfile::tempdir().unwrap();
        for page in [AppMode::Settings, AppMode::Download] {
            let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 20_000)));
            h.settle_tools(1);
            h.controller.dispatch(Action::SetMode(page));
            let file = video_file(&dir, "a.mp4");
            assert_eq!(
                h.controller.dispatch(Action::OpenMedia(file.clone())),
                Update::Mode,
                "{page:?}"
            );
            assert_eq!(h.controller.state().mode, AppMode::Clip);
            assert!(matches!(
                &h.controller.state().media,
                MediaStatus::Opening { path, .. } if *path == file
            ));

            // So is one dropped on the window.
            h.controller.dispatch(Action::SetMode(page));
            let other = video_file(&dir, "b.mkv");
            assert_eq!(
                h.controller
                    .dispatch(Action::OpenDroppedFiles(vec![other.clone()])),
                Update::Mode,
                "{page:?}"
            );
            assert_eq!(h.controller.state().mode, AppMode::Clip);
            assert!(matches!(
                &h.controller.state().media,
                MediaStatus::Opening { path, .. } if *path == other
            ));
        }
    }

    #[test]
    fn a_video_opened_from_settings_waits_for_a_live_clip_being_copied() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 20_000)));
        h.settle_tools(1);
        // Vertical copies a live clip; Settings is shown meanwhile.
        h.controller.dispatch(Action::SetMode(AppMode::Studio));
        h.controller.dispatch(Action::SetMode(AppMode::Settings));
        h.controller.state.live_copying = true;
        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "a.mp4");
        // Clip can't be shown yet: said so, and nothing is opened.
        assert_eq!(
            h.controller.dispatch(Action::OpenMedia(file)),
            Update::Notice
        );
        assert_eq!(h.controller.state().mode, AppMode::Settings);
        assert!(matches!(h.controller.state().media, MediaStatus::Empty));
        assert!(h
            .controller
            .state()
            .notice
            .as_ref()
            .is_some_and(|n| n.title == "One moment"));
    }

    #[test]
    fn a_video_opened_where_a_live_stream_was_hidden_is_seen() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://kick.com/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.dispatch(Action::SetMode(AppMode::Settings));
        // Another page's video isn't left hidden.
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        assert_eq!(
            *commands.borrow(),
            ["hide picture, decoding", "picture", "stop"]
        );
        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "a.mp4");
        h.controller.dispatch(Action::OpenMedia(file));
        assert_eq!(
            commands
                .borrow()
                .iter()
                .filter(|c| c.contains("picture"))
                .count(),
            2
        );
    }

    #[test]
    fn a_preview_that_fails_says_why_and_can_be_tried_again() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let failed = |text: &str| {
            Action::Service(ServiceEvent::Playback(PlaybackEvent::Failed(text.into())))
        };
        assert_eq!(
            h.controller.dispatch(failed("unrecognized file format")),
            Update::Source
        );
        let state = h.controller.state();
        assert_eq!(
            state.preview_error.as_deref(),
            Some("this kind of video can't be played")
        );
        assert!(!state.playback.has_media());
        // Reported once: nothing is loaded any more.
        assert_eq!(h.controller.dispatch(failed("again")), Update::Nothing);
        commands.borrow_mut().clear();
        assert_eq!(h.controller.dispatch(Action::RetryPreview), Update::Source);
        assert!(commands.borrow()[0].starts_with("load"));
        assert_eq!(h.controller.state().preview_error, None);

        // A live stream reconnects by itself, until it has tried enough.
        h.controller.state.media = MediaStatus::Empty;
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://kick.com/a")));
        h.controller.dispatch(failed("gone"));
        assert_eq!(h.controller.state().preview_error, None);
        assert_eq!(h.controller.state().playback.status, PlaybackStatus::Ended);
        let start = Instant::now();
        for n in 0..3u64 {
            let at = |seconds| start + Duration::from_secs(n * 100 + seconds);
            h.controller.state.playback.status = PlaybackStatus::Ended;
            h.controller.check_live_playback(at(0));
            h.controller.check_live_playback(at(31));
        }
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.dispatch(failed("gone"));
        assert_eq!(h.controller.state().preview_error.as_deref(), Some("gone"));
    }

    #[test]
    fn a_length_the_site_didnt_report_comes_from_the_player() {
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), FakePlayer::default());
        let mut info = sample_info();
        info.duration = None;
        h.controller.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
            crate::domain::source::SourceUrl::parse("https://kick.com/a/videos/1").unwrap(),
            info,
        )));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.5));
        assert_eq!(h.controller.state().selection, None);
        let length = Timecode::from_millis(90_000);
        assert_eq!(
            h.controller
                .dispatch(Action::Service(ServiceEvent::Playback(
                    PlaybackEvent::Duration(length)
                ))),
            Update::Source
        );
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.5));
        assert_eq!(
            h.controller.state().selection,
            Some(TimeRange::new(Timecode::from_millis(45_000), length).unwrap())
        );
    }

    #[test]
    fn what_was_opened_can_be_opened_again() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        enter_url(&mut h, "https://youtu.be/abc");
        h.controller.dispatch(Action::ValidateUrl);
        h.pump_one();
        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "a b.mkv");
        h.controller.dispatch(Action::OpenMedia(file.clone()));
        h.pump_one();
        h.pump_one();
        // Only links are listed; a file is opened from its folder.
        let kept = h.controller.state().settings.recent.clone();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(kept[0].is_link());
        h.controller.dispatch(Action::ClearSource);
        h.controller
            .dispatch(Action::OpenRecent(kept[0].target.clone()));
        assert!(h.controller.state().url.parsed.is_ok());
        assert!(matches!(
            h.controller.state().remote,
            RemoteStatus::Validating { .. }
        ));
        h.controller.dispatch(Action::ForgetRecent);
        assert!(h.controller.state().settings.recent.is_empty());

        // Named by what stays the same.
        let mut live = live_source("https://www.twitch.tv/a");
        live.metadata.title = Some("Ranked all night".into());
        live.metadata.channel = Some("Streamer".into());
        assert_eq!(lasting_name(&live), "Streamer");
        live.metadata.channel = None;
        live.metadata.uploader = Some("  ".into());
        assert_eq!(lasting_name(&live), "Ranked all night");
        let mut video = live;
        video.metadata = sample_info();
        video.metadata.channel = Some("Streamer".into());
        assert_eq!(
            lasting_name(&video),
            MediaSource::Remote(video.clone()).title()
        );
    }

    #[test]
    fn an_interrupted_recording_is_saved_once_the_tools_are_there() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            output: crate::domain::settings::OutputSettings {
                directory: Some(dir.path().to_path_buf()),
                ..Default::default()
            },
            ..Default::default()
        };
        let store = MemorySettingsStore::new();
        store.save(&settings).unwrap();
        let mut h = Harness::build(
            vec!["ffprobe", "ffmpeg"],
            Ok(bare_media("ignored", 20_000)),
            Box::new(store),
            Arc::new(FakeBackend {
                left: vec!["Streamer 1.mp4".into()],
                ..FakeBackend::returning(Ok(sample_info()))
            }),
            Err(PlaybackError::Unavailable("libmpv not found".into())),
            Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
        );
        h.pump_until(|s| s.notice.is_some());
        let notice = h.controller.state().notice.clone().unwrap();
        assert!(notice.title.contains("interrupted"), "{}", notice.title);
        assert_eq!(notice.detail, "Streamer 1.mp4");
        assert_eq!(notice.path, Some(dir.path().join("Streamer 1.mp4")));
        assert!(h.controller.recovered, "looked for once");
    }

    #[test]
    fn nothing_is_clipped_under_a_name_that_cant_be_used() {
        let mut h = Harness::with_render_backend(
            Ok(bare_media("ignored", 20_000)),
            FakePlayer::default(),
            Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
        );
        h.settle_tools(2);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.5));
        h.controller
            .dispatch(Action::OutputNameEdited("a/b.mp4".into()));
        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Notice);
        h.controller.dispatch(Action::OutputNameEdited("  ".into()));
        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
    }

    #[test]
    fn closing_waits_for_the_recording_if_asked_to() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        assert_eq!(h.controller.state().unfinished(), None);
        h.controller.dispatch(Action::StartRecording);
        let unfinished = h.controller.state().unfinished().unwrap();
        assert!(unfinished.recording && unfinished.others.is_empty());
        h.controller.dispatch(Action::SaveAndQuit);
        assert!(h.controller.state().quit_when_saved);
        assert!(h.controller.state().recording_stopping);
        // Changing one's mind keeps the app open; the recording is saved.
        h.controller.dispatch(Action::StayOpen);
        assert!(!h.controller.state().quit_when_saved);
        h.pump_until(|s| matches!(s.recording, RecordingState::Finished { .. }));
        assert_eq!(h.controller.state().unfinished(), None);
    }

    #[test]
    fn notices_reach_the_desktop_and_lead_to_the_file() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        h.controller.notify_desktop(str::to_owned);
        assert!(h.desktop.0.borrow().is_empty());
        h.controller.saved_to_edit(&["/v/clip.mp4".into()]);
        h.controller.notify_desktop(|text| match text {
            "Saved" => "حُفظ".to_owned(),
            name => name.to_owned(),
        });
        h.controller
            .dispatch(Action::ShowInFolder("/v/clip.mp4".into()));
        assert_eq!(*h.desktop.0.borrow(), ["حُفظ: clip.mp4", "show /v/clip.mp4"]);
        let count = h.controller.state().notice_count;
        assert_eq!(h.controller.dispatch(Action::DismissNotice), Update::Notice);
        assert_eq!(h.controller.state().notice, None);
        // Saving the same file again is told again.
        h.controller.saved_to_edit(&["/v/clip.mp4".into()]);
        assert_eq!(h.controller.state().notice_count, count + 1);
    }

    #[test]
    fn feedback_is_a_form_that_names_this_version() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        assert_eq!(h.controller.dispatch(Action::SendFeedback), Update::Nothing);
        let asked = h.desktop.0.borrow();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(
            asked[0].starts_with(
                "open https://github.com/methuos/cliptera/issues/new?template=bug-report.yml"
            ),
            "{asked:?}"
        );
        let version = format!("&version={}&", env!("CARGO_PKG_VERSION"));
        assert!(asked[0].contains(&version), "{asked:?}");
    }

    /// Never answers by itself: each test sends the updater's events.
    struct SilentUpdater(Option<crate::domain::update::Package>);

    impl crate::services::update::Updater for SilentUpdater {
        fn package(&self) -> Option<crate::domain::update::Package> {
            self.0
        }
        fn releases(
            &self,
        ) -> crate::services::background::BoxFuture<
            Result<Vec<crate::domain::update::Published>, String>,
        > {
            Box::pin(std::future::pending())
        }
        fn download(
            &self,
            _installer: crate::domain::update::Installer,
            _report: crate::services::update::UpdateReporter,
        ) -> crate::services::background::BoxFuture<Result<PathBuf, String>> {
            Box::pin(std::future::pending())
        }
        fn install(
            &self,
            _file: PathBuf,
        ) -> crate::services::background::BoxFuture<Result<PathBuf, String>> {
            Box::pin(std::future::pending())
        }
    }

    const WINDOWS: Option<crate::domain::update::Package> =
        Some(crate::domain::update::Package::WindowsSetup);

    fn update_harness(
        package: Option<crate::domain::update::Package>,
    ) -> (
        Harness,
        crate::services::update::PendingInstall,
        tokio::runtime::Runtime,
    ) {
        use crate::services::update::{PendingInstall, UpdateService};
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        let (runtime, bg, _events) = background();
        let pending = PendingInstall::default();
        h.controller.set_updates(UpdateService::new(
            Arc::new(SilentUpdater(package)),
            bg,
            pending.clone(),
        ));
        (h, pending, runtime)
    }

    fn update_event(h: &mut Harness, event: crate::services::update::UpdateEvent) -> Update {
        h.controller
            .dispatch(Action::Service(ServiceEvent::Update(event)))
    }

    /// Releases with the files for every kind of installation.
    fn listed(h: &mut Harness, tags: &[&str]) -> Update {
        use crate::domain::update::{Package, Published, PublishedAsset};
        let published = tags
            .iter()
            .map(|tag| Published {
                tag: (*tag).into(),
                draft: false,
                page: format!("https://github.com/methuos/cliptera/releases/tag/{tag}"),
                assets: [Package::WindowsSetup, Package::Deb, Package::Archive]
                    .into_iter()
                    .map(|package| {
                        let name = package.file_name(tag.trim_start_matches('v'));
                        PublishedAsset {
                            url: format!(
                                "https://github.com/methuos/cliptera/releases/download/{tag}/{name}"
                            ),
                            name,
                            digest: Some(format!("sha256:{}", "ab".repeat(32))),
                        }
                    })
                    .collect(),
            })
            .collect();
        update_event(
            h,
            crate::services::update::UpdateEvent::Listed(Ok(published)),
        )
    }

    #[test]
    fn a_newer_cliptera_is_fetched_and_installs_when_it_closes() {
        use crate::domain::update::UpdateStatus;
        use crate::services::update::UpdateEvent;
        let (mut h, pending, _runtime) = update_harness(WINDOWS);
        assert_eq!(
            h.controller
                .dispatch(Action::CheckForUpdates { automatic: false }),
            Update::AppUpdate
        );
        assert_eq!(h.controller.state().app_update, UpdateStatus::Checking);
        assert!(h.controller.state().settings.updates.last_check.is_some());

        assert_eq!(listed(&mut h, &["v0.0.1", "v9.0.0"]), Update::AppUpdate);
        let UpdateStatus::Available(release) = &h.controller.state().app_update else {
            panic!("{:?}", h.controller.state().app_update);
        };
        assert_eq!(release.version, "9.0.0");
        assert!(release
            .installer
            .as_ref()
            .is_some_and(|file| file.name.ends_with("-setup.exe")));

        assert_eq!(
            h.controller.dispatch(Action::InstallUpdate),
            Update::AppUpdate
        );
        update_event(&mut h, UpdateEvent::Progress(Some(0.5)));
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Downloading { fraction: Some(f), .. } if f == 0.5
        ));
        assert!(!h.controller.update_pending());

        update_event(&mut h, UpdateEvent::Downloaded(Ok("setup.exe".into())));
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Ready { .. }
        ));
        // Put away or not, it installs once Cliptera closes.
        let installs = |restart| {
            Some(crate::services::update::Pending::Installer {
                installer: "setup.exe".into(),
                restart,
            })
        };
        assert_eq!(pending.get(), installs(false));
        assert_eq!(
            h.controller.dispatch(Action::DismissUpdate),
            Update::AppUpdate
        );
        assert!(h.controller.state().update_dismissed);
        assert_eq!(
            h.controller.dispatch(Action::RestartToUpdate),
            Update::AppUpdate
        );
        assert_eq!(pending.get(), installs(true));
        assert!(h.controller.update_pending());
        // Nothing is checked again meanwhile.
        assert_eq!(
            h.controller
                .dispatch(Action::CheckForUpdates { automatic: false }),
            Update::Nothing
        );
        // Kept open after all (work was running): it still installs when
        // Cliptera closes, but doesn't start it again.
        h.controller.dispatch(Action::StayOpen);
        assert_eq!(pending.get(), installs(false));
    }

    #[test]
    fn on_linux_the_update_is_installed_before_cliptera_restarts() {
        use crate::domain::update::{Package, UpdateStatus};
        use crate::services::update::{Pending, UpdateEvent};
        let (mut h, pending, _runtime) = update_harness(Some(Package::Deb));
        h.controller
            .dispatch(Action::CheckForUpdates { automatic: false });
        listed(&mut h, &["v9.0.0"]);
        let UpdateStatus::Available(release) = &h.controller.state().app_update else {
            panic!("{:?}", h.controller.state().app_update);
        };
        assert_eq!(
            release.installer.as_ref().map(|file| file.name.as_str()),
            Some(Package::Deb.file_name("9.0.0").as_str())
        );
        h.controller.dispatch(Action::InstallUpdate);
        update_event(&mut h, UpdateEvent::Downloaded(Ok("cliptera.deb".into())));
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Ready { .. }
        ));
        // Closing doesn't install it: that may ask for the password.
        assert_eq!(pending.get(), None);

        assert_eq!(
            h.controller.dispatch(Action::RestartToUpdate),
            Update::AppUpdate
        );
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Installing { .. }
        ));
        assert!(!h.controller.update_pending(), "not before it is installed");
        assert_eq!(
            h.controller
                .dispatch(Action::CheckForUpdates { automatic: false }),
            Update::Nothing
        );

        assert_eq!(
            update_event(
                &mut h,
                UpdateEvent::Installed(Ok("/usr/bin/cliptera".into()))
            ),
            Update::RestartForUpdate
        );
        let restart = Some(Pending::Restart {
            program: "/usr/bin/cliptera".into(),
        });
        assert_eq!(pending.get(), restart);
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Installed { .. }
        ));
        // Kept open after all: no restart when it closes later; Restart
        // asks again.
        h.controller.dispatch(Action::StayOpen);
        assert_eq!(pending.get(), None);
        assert_eq!(
            h.controller.dispatch(Action::RestartToUpdate),
            Update::AppUpdate
        );
        assert_eq!(pending.get(), restart);
    }

    #[test]
    fn a_linux_update_that_is_not_installed_says_why_and_can_be_tried_again() {
        use crate::domain::update::{Package, UpdateStatus};
        use crate::services::update::UpdateEvent;
        let (mut h, pending, _runtime) = update_harness(Some(Package::Archive));
        h.controller
            .dispatch(Action::CheckForUpdates { automatic: false });
        listed(&mut h, &["v9.0.0"]);
        h.controller.dispatch(Action::InstallUpdate);
        update_event(
            &mut h,
            UpdateEvent::Downloaded(Ok("cliptera.tar.gz".into())),
        );
        h.controller.dispatch(Action::DismissUpdate);
        h.controller.dispatch(Action::RestartToUpdate);
        let why = "Couldn't replace /opt/cliptera/bin/cliptera: Permission denied";
        assert_eq!(
            update_event(&mut h, UpdateEvent::Installed(Err(why.into()))),
            Update::AppUpdate
        );
        let UpdateStatus::Ready { installer, .. } = &h.controller.state().app_update else {
            panic!("{:?}", h.controller.state().app_update);
        };
        assert_eq!(installer, &PathBuf::from("cliptera.tar.gz"));
        assert!(!h.controller.state().update_dismissed, "the card is back");
        let notice = h.controller.state().notice.clone().unwrap();
        assert_eq!(notice.kind, NoticeKind::Problem);
        assert_eq!(notice.title, "Cliptera 9.0.0 wasn't installed");
        assert_eq!(notice.detail, why);
        assert_eq!(pending.get(), None);
        h.controller.dispatch(Action::RestartToUpdate);
        assert!(matches!(
            h.controller.state().app_update,
            UpdateStatus::Installing { .. }
        ));
    }

    #[test]
    fn the_newest_cliptera_is_not_offered_anything() {
        use crate::domain::update::UpdateStatus;
        let (mut h, pending, _runtime) = update_harness(WINDOWS);
        h.controller
            .dispatch(Action::CheckForUpdates { automatic: false });
        listed(
            &mut h,
            &["v0.0.1", &format!("v{}", env!("CARGO_PKG_VERSION"))],
        );
        assert_eq!(h.controller.state().app_update, UpdateStatus::UpToDate);
        assert_eq!(
            h.controller.dispatch(Action::InstallUpdate),
            Update::Nothing
        );
        assert_eq!(
            h.controller.dispatch(Action::RestartToUpdate),
            Update::Nothing
        );
        assert_eq!(pending.get(), None);
    }

    #[test]
    fn where_cliptera_cannot_install_itself_the_release_page_opens() {
        let (mut h, pending, _runtime) = update_harness(None);
        h.controller
            .dispatch(Action::CheckForUpdates { automatic: false });
        listed(&mut h, &["v9.0.0"]);
        assert_eq!(
            h.controller.dispatch(Action::InstallUpdate),
            Update::Nothing
        );
        assert_eq!(
            h.controller.dispatch(Action::ShowReleaseNotes),
            Update::Nothing
        );
        let page = "open https://github.com/methuos/cliptera/releases/tag/v9.0.0";
        assert_eq!(*h.desktop.0.borrow(), [page, page]);
        assert_eq!(pending.get(), None);
    }

    #[test]
    fn automatic_checks_are_daily_quiet_and_can_be_switched_off() {
        use crate::domain::update::UpdateStatus;
        use crate::services::update::UpdateEvent;
        let (mut h, _pending, _runtime) = update_harness(WINDOWS);
        let automatic = Action::CheckForUpdates { automatic: true };
        assert_eq!(h.controller.dispatch(automatic.clone()), Update::AppUpdate);
        // Offline at start: nothing to tell.
        update_event(&mut h, UpdateEvent::Listed(Err("offline".into())));
        assert_eq!(h.controller.state().app_update, UpdateStatus::Idle);
        // Once a day.
        assert_eq!(h.controller.dispatch(automatic.clone()), Update::Nothing);
        // Asked for, it looks, and says when it can't.
        h.controller
            .dispatch(Action::CheckForUpdates { automatic: false });
        update_event(&mut h, UpdateEvent::Listed(Err("offline".into())));
        assert_eq!(
            h.controller.state().app_update,
            UpdateStatus::Failed("offline".into())
        );

        assert_eq!(
            h.controller.dispatch(Action::SetAutomaticUpdates(false)),
            Update::AppUpdate
        );
        assert!(!h.controller.state().settings.updates.automatic);

        // Switched off, a start never looks, even the first one.
        let (mut h, _pending, _runtime) = update_harness(WINDOWS);
        h.controller.dispatch(Action::SetAutomaticUpdates(false));
        assert_eq!(h.controller.state().settings.updates.last_check, None);
        assert_eq!(h.controller.dispatch(automatic), Update::Nothing);
    }

    #[test]
    fn without_an_updater_nothing_is_checked() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        assert_eq!(
            h.controller
                .dispatch(Action::CheckForUpdates { automatic: false }),
            Update::Nothing
        );
        assert!(!h.controller.updates_install_themselves());
    }

    #[test]
    fn the_keyboard_seeks_within_what_can_be_played() {
        let player = FakePlayer::default();
        let commands = player.0.clone();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        assert_eq!(h.controller.dispatch(Action::SeekBy(5.0)), Update::Nothing);
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        commands.borrow_mut().clear();
        for (at, by) in [(8_000, 5.0), (3_000, -5.0), (18_000, 5.0)] {
            h.controller.state.playback.position = Timecode::from_millis(at);
            h.controller.dispatch(Action::SeekBy(by));
        }
        let seeks = commands.borrow().join(" | ");
        assert_eq!(seeks.matches("seek").count(), 3, "{seeks}");
        for wanted in ["seek 13000", "seek 0", "seek 20000"] {
            assert!(seeks.contains(wanted), "{wanted} not in {seeks}");
        }
    }

    #[test]
    fn typed_minutes_save_the_end_of_a_live_stream_at_once() {
        let seconds = |n: u64| Timecode::from_millis(n * 1000);
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        let dir = tempfile::tempdir().unwrap();
        h.controller.state.settings.output.directory = Some(dir.path().to_path_buf());
        assert_eq!(
            h.controller.dispatch(Action::ClipLast("1".into())),
            Update::Nothing
        );
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.playback.position = seconds(1000);
        // Longer than five minutes: all of it counts.
        h.controller.state.playback.cache_ranges =
            vec![TimeRange::new(seconds(100), seconds(1000)).unwrap()];
        let notice = |h: &Harness| h.controller.state.selection_notice.clone();

        h.controller.dispatch(Action::ClipLast("soon".into()));
        assert_eq!(
            notice(&h).as_deref(),
            Some("Type how many minutes to clip, for example 1 or 2.5")
        );
        h.controller.dispatch(Action::ClipLast("10".into()));
        assert_eq!(
            notice(&h).as_deref(),
            Some("Saving a clip needs FFmpeg and ffprobe")
        );
        for tool in &mut h.controller.state.tools {
            tool.availability = crate::services::tools::ToolAvailability::Available {
                path: "/bin/true".into(),
                source: crate::services::tools::ToolSource::SystemPath,
                version: "1".into(),
            };
        }
        assert_eq!(
            h.controller.dispatch(Action::ClipLast("10".into())),
            Update::Selection
        );
        assert_eq!(
            h.controller.state.selection,
            Some(TimeRange::new(seconds(400), seconds(1000)).unwrap())
        );
        assert!(h.controller.state.saving_live());
        assert_eq!(notice(&h), None);
        assert!(player
            .0
            .borrow()
            .iter()
            .any(|c| c.starts_with("dump-cache 400000 1000000 ")));
        // Not while one is being saved.
        h.controller.dispatch(Action::ClipLast("1".into()));
        assert_eq!(
            notice(&h).as_deref(),
            Some("A clip is being saved; wait until it's done")
        );

        // More than was kept saves what was.
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), FakePlayer::default());
        h.controller.state.settings.output.directory = Some(dir.path().to_path_buf());
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.playback.position = seconds(460);
        h.controller.state.playback.cache_ranges =
            vec![TimeRange::new(seconds(100), seconds(460)).unwrap()];
        for tool in &mut h.controller.state.tools {
            tool.availability = crate::services::tools::ToolAvailability::Available {
                path: "/bin/true".into(),
                source: crate::services::tools::ToolSource::SystemPath,
                version: "1".into(),
            };
        }
        h.controller.dispatch(Action::ClipLast("10".into()));
        assert_eq!(
            h.controller.state.selection,
            Some(TimeRange::new(seconds(100), seconds(460)).unwrap())
        );
        assert!(h.controller.state.saving_live());
        assert_eq!(
            notice(&h).as_deref(),
            Some("Only 6:00 of the stream was kept, so that was saved instead of 10:00")
        );
        assert_eq!(clock(seconds(3725)), "1:02:05");
    }

    #[test]
    fn recent_ranges_replace_the_selection_and_never_bridge_gaps() {
        let seconds = |n: u64| Timecode::from_millis(n * 1000);
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), FakePlayer::default());
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.playback.position = seconds(400);
        h.controller.state.playback.cache_ranges =
            vec![TimeRange::new(seconds(0), seconds(400)).unwrap()];
        let selected = |h: &Harness| h.controller.state.selection.unwrap();

        h.controller.dispatch(Action::SelectRecent(15));
        assert_eq!(
            selected(&h),
            TimeRange::new(seconds(385), seconds(400)).unwrap()
        );
        h.controller.dispatch(Action::SelectRecent(30));
        assert_eq!(
            selected(&h),
            TimeRange::new(seconds(370), seconds(400)).unwrap()
        );
        assert_eq!(selected(&h).duration(), seconds(30), "30s, never 45s");
        for n in RECENT_RANGE_SECONDS {
            h.controller.dispatch(Action::SelectRecent(n));
            assert_eq!(selected(&h).duration(), seconds(u64::from(n)));
            assert_eq!(selected(&h).end(), seconds(400));
            assert_eq!(h.controller.state.selection_notice, None);
        }
        // Recomputed from the current playhead, not the old selection.
        h.controller.state.playback.position = seconds(390);
        h.controller.dispatch(Action::SelectRecent(15));
        assert_eq!(
            selected(&h),
            TimeRange::new(seconds(375), seconds(390)).unwrap()
        );

        // A cache gap: only the continuous part before the playhead counts.
        h.controller.state.playback.cache_ranges = vec![
            TimeRange::new(seconds(0), seconds(360)).unwrap(),
            TimeRange::new(seconds(380), seconds(400)).unwrap(),
        ];
        h.controller.dispatch(Action::SelectRecent(60));
        assert_eq!(
            selected(&h),
            TimeRange::new(seconds(380), seconds(390)).unwrap()
        );
        assert!(h
            .controller
            .state
            .selection_notice
            .as_deref()
            .is_some_and(|n| n.contains("instead of 1m")));

        // Playhead outside any cached range: nothing is invented.
        h.controller.state.playback.position = seconds(370);
        h.controller.dispatch(Action::SelectRecent(30));
        assert!(h.controller.state.selection_notice.is_some());
        assert_eq!(
            selected(&h),
            TimeRange::new(seconds(380), seconds(390)).unwrap()
        );
    }

    #[test]
    fn the_studio_range_steps_and_is_taken_when_saving() {
        let seconds = |n: u64| Timecode::from_millis(n * 1000);
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        let dir = tempfile::tempdir().unwrap();
        h.controller.state.settings.output.directory = Some(dir.path().to_path_buf());
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.playback.position = seconds(300);
        h.controller.state.playback.cache_ranges =
            vec![TimeRange::new(seconds(0), seconds(400)).unwrap()];
        for tool in &mut h.controller.state.tools {
            tool.availability = crate::services::tools::ToolAvailability::Available {
                path: "/bin/true".into(),
                source: crate::services::tools::ToolSource::SystemPath,
                version: "1".into(),
            };
        }
        let c = &mut h.controller;
        // Stepping only changes the length, stops at both ends and never
        // selects anything, however often it is pressed.
        assert_eq!(c.state.studio_seconds(), 15);
        assert_eq!(c.dispatch(Action::StepStudioRange(false)), Update::Nothing);
        for expected in [30, 60, 120, 180] {
            c.dispatch(Action::StepStudioRange(true));
            assert_eq!(c.state.studio_seconds(), expected);
        }
        assert_eq!(c.dispatch(Action::StepStudioRange(true)), Update::Nothing);
        assert_eq!(c.state.selection, None);
        for _ in 0..3 {
            c.dispatch(Action::StepStudioRange(false));
        }
        // Taken at the playhead at the moment of saving.
        c.state.playback.position = seconds(350);
        assert!(c.state.can_save_studio());
        c.dispatch(Action::SaveStudioClip);
        match &c.state.live_clip {
            LiveClipState::Saving { range, .. } => {
                assert_eq!((range.start(), range.end()), (seconds(320), seconds(350)))
            }
            other => panic!("{other:?}"),
        }
        assert!(!c.state.can_save_studio(), "busy");
        // While saving, pressing again changes nothing.
        let before = c.state.live_clip.clone();
        c.dispatch(Action::SaveStudioClip);
        assert_eq!(c.state.live_clip, before);
    }

    #[test]
    fn recent_range_math_is_pure_and_bounded() {
        let s = |n: u64| Timecode::from_millis(n * 1000);
        let (range, short) = recent_range(Some((s(0), s(100))), s(100), s(30)).unwrap();
        assert_eq!((range.start(), range.end(), short), (s(70), s(100), None));
        let (range, short) = recent_range(Some((s(90), s(100))), s(100), s(30)).unwrap();
        assert_eq!((range.start(), short), (s(90), Some(s(10))));
        // A stream whose timeline starts at 0, played for less than asked.
        let (range, short) = recent_range(Some((s(0), s(100))), s(8), s(60)).unwrap();
        assert_eq!((range.start(), short), (s(0), Some(s(8))));
        let (_, short) = recent_range(Some((s(0), s(100))), s(60), s(60)).unwrap();
        assert_eq!(short, None);
        assert!(recent_range(None, s(5), s(15)).is_err());
    }

    #[test]
    fn tool_paths_apply_and_reset() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        let path = PathBuf::from("/custom/ffmpeg");
        h.controller
            .dispatch(Action::SetToolPath(ToolKind::Ffmpeg, Some(path.clone())));
        assert_eq!(h.controller.state.settings.tools.ffmpeg, Some(path));
        h.settle_tools(3);
        h.controller
            .dispatch(Action::SetToolPath(ToolKind::Ffmpeg, None));
        h.settle_tools(3);
        assert_eq!(h.controller.state.settings.tools.ffmpeg, None);
    }
    #[test]
    fn construction_discovers_and_verifies_tools() {
        let mut h = Harness::new(vec!["ffmpeg", "ffprobe"], Err(ProbeError::NoMediaStreams));
        let state = h.controller.state();
        assert_eq!(state.tools.len(), 4);
        assert!(state.tools[0].usable_path().is_some());
        assert!(!state.tools[0].is_available(), "not verified yet");
        assert_eq!(state.settings, Settings::default());

        assert_eq!(h.pump_one(), Update::Tools);
        assert_eq!(h.pump_one(), Update::Tools);
        assert!(h.controller.state().tools[0].is_available());
        assert!(h.controller.state().tools[1].is_available());
    }

    #[test]
    fn settings_actions_update_state() {
        let mut h = Harness::new(vec![], Err(ProbeError::NoMediaStreams));
        let c = &mut h.controller;
        // Dark is where everyone starts.
        assert_eq!(
            c.dispatch(Action::SetTheme(ThemeMode::Dark)),
            Update::Nothing
        );
        for theme in ThemeMode::ALL.into_iter().rev() {
            assert_eq!(c.dispatch(Action::SetTheme(theme)), Update::Settings);
            assert_eq!(c.state().settings.theme, theme);
        }
        assert_eq!(
            c.dispatch(Action::SetTheme(ThemeMode::Light)),
            Update::Nothing
        );
        // English until Arabic is chosen.
        assert_eq!(
            c.state().settings.language,
            crate::domain::Language::English
        );
        assert_eq!(
            c.dispatch(Action::SetLanguage(crate::domain::Language::Arabic)),
            Update::Settings
        );
        assert_eq!(c.state().settings.language, crate::domain::Language::Arabic);
        assert_eq!(
            c.dispatch(Action::SetDefaultRenderMode(RenderMode::Accurate)),
            Update::Settings
        );
        assert_eq!(c.state().settings.output.default_mode, RenderMode::Accurate);
    }

    #[test]
    fn the_9_16_layout_survives_closing_the_source() {
        use crate::domain::{Arrangement, Place, StudioBox, StudioCrop};
        let mut h = Harness::new(vec![], Err(ProbeError::NoMediaStreams));
        let c = &mut h.controller;
        let crop = StudioCrop::new(0.5, 0.25, 0.25, 0.5);
        c.dispatch(Action::SetStudioSourceAspect(4.0 / 3.0));
        let set = Action::SetStudioCrop { cam: 0, crop };
        assert_eq!(c.dispatch(set.clone()), Update::Settings);
        assert_eq!(c.dispatch(set), Update::Nothing);
        c.dispatch(Action::AddStudioCam);
        c.dispatch(Action::PlaceStudioBox {
            which: StudioBox::Gameplay,
            place: Place::new(0.0, 0.5, 1.0, 0.5),
        });
        c.dispatch(Action::ClearSource);
        let layout = &c.state().settings.studio_layout;
        assert_eq!(layout.cams.len(), 2);
        assert_eq!(layout.cams[0].crop, crop);
        assert_eq!(layout.source_aspect, 4.0 / 3.0);
        assert_eq!(layout.gameplay, Place::new(0.0, 0.5, 1.0, 0.5));
        assert_eq!(layout.arrangement, None, "moved by hand");
        // Never more than a clip shows, never fewer than one.
        for _ in 0..6 {
            c.dispatch(Action::AddStudioCam);
        }
        assert_eq!(c.state().settings.studio_layout.cams.len(), 4);
        for _ in 0..6 {
            c.dispatch(Action::RemoveStudioCam(0));
        }
        assert_eq!(c.state().settings.studio_layout.cams.len(), 1);
        c.dispatch(Action::ArrangeStudio(Arrangement::Over));
        let layout = &c.state().settings.studio_layout;
        assert_eq!(layout.arrangement, Some(Arrangement::Over));
        assert_eq!(layout.gameplay, Place::FULL);
    }

    #[test]
    fn settings_changes_are_persisted() {
        struct Shared(std::rc::Rc<MemorySettingsStore>);
        impl SettingsStore for Shared {
            fn load(&self) -> Result<Option<Settings>, SettingsStoreError> {
                self.0.load()
            }
            fn save(&self, s: &Settings) -> Result<(), SettingsStoreError> {
                self.0.save(s)
            }
            fn describe(&self) -> String {
                self.0.describe()
            }
        }
        let store = std::rc::Rc::new(MemorySettingsStore::new());
        let mut h = Harness::with_store(
            vec![],
            Err(ProbeError::NoMediaStreams),
            Box::new(Shared(store.clone())),
        );
        h.controller.dispatch(Action::SetTheme(ThemeMode::Light));
        assert_eq!(store.load().unwrap().unwrap().theme, ThemeMode::Light);

        // Each section's own settings.
        use crate::domain::fonts::{ArabicFont, Fonts, LatinFont};
        use crate::domain::{
            CamCorners, CaptionBackground, EditSettings, StudioSettings, SubtitleSettings,
        };
        let c = &mut h.controller;
        let studio = StudioSettings {
            corners: CamCorners::Rounded,
        };
        let edit = EditSettings {
            fonts: Fonts {
                latin: LatinFont::Poppins,
                arabic: ArabicFont::Tajawal,
            },
            text_color: 0xFFE52C,
        };
        let subtitles = SubtitleSettings {
            background: CaptionBackground::Dark,
            fonts: Fonts::default(),
            text_color: Some(0x5AA9FF),
        };
        assert_eq!(
            c.dispatch(Action::SetStudioSettings(studio)),
            Update::Settings
        );
        assert_eq!(c.dispatch(Action::SetEditSettings(edit)), Update::Settings);
        assert_eq!(
            c.dispatch(Action::SetSubtitleSettings(subtitles)),
            Update::Settings
        );
        assert_eq!(c.dispatch(Action::SetEditSettings(edit)), Update::Nothing);
        let saved = store.load().unwrap().unwrap();
        assert_eq!(
            (saved.studio, saved.edit, saved.subtitles),
            (studio, edit, subtitles)
        );
        // 9:16 clips are drawn with the corners chosen.
        assert_eq!(c.composition().corners, CamCorners::Rounded);
    }

    #[test]
    fn opening_media_goes_through_loading_states_to_ready() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 2_538_240)));
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "recording.mkv");

        assert_eq!(
            h.controller.dispatch(Action::OpenMedia(file.clone())),
            Update::Media
        );
        assert!(matches!(
            &h.controller.state().media,
            MediaStatus::Opening { path, .. } if *path == file
        ));

        assert_eq!(h.pump_one(), Update::Media);
        assert!(matches!(
            &h.controller.state().media,
            MediaStatus::Inspecting { path, .. } if *path == file
        ));

        assert_eq!(h.pump_one(), Update::Media);
        let media = h.controller.state().loaded_media().expect("media ready");
        assert_eq!(media.path, file);
        assert_eq!(media.duration.unwrap().to_string(), "00:42:18.240");
        assert_eq!(
            h.controller.state().stage(),
            crate::app::WorkflowStage::Select
        );
    }

    #[test]
    fn invalid_paths_fail_without_probing() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        h.settle_tools(1);
        let missing = PathBuf::from("/definitely/not/here.mp4");
        h.controller.dispatch(Action::OpenMedia(missing.clone()));
        assert_eq!(h.pump_one(), Update::Media);
        assert_eq!(
            h.controller.state().media,
            MediaStatus::Failed {
                path: missing.clone(),
                error: MediaLoadError::NotFound(missing),
            }
        );

        let dir = tempfile::tempdir().unwrap();
        h.controller
            .dispatch(Action::OpenMedia(dir.path().to_path_buf()));
        h.pump_one();
        assert!(matches!(
            h.controller.state().media,
            MediaStatus::Failed {
                error: MediaLoadError::NotAFile(_),
                ..
            }
        ));
    }

    #[test]
    fn probe_errors_become_failed_state() {
        let mut h = Harness::new(
            vec!["ffprobe"],
            Err(ProbeError::InvalidOutput("bad".into())),
        );
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        h.controller
            .dispatch(Action::OpenMedia(video_file(&dir, "broken.mp4")));
        h.pump_one(); // validated
        h.pump_one(); // finished
        assert!(matches!(
            &h.controller.state().media,
            MediaStatus::Failed {
                error: MediaLoadError::Probe(ProbeError::InvalidOutput(_)),
                ..
            }
        ));
    }

    #[test]
    fn missing_ffprobe_fails_immediately() {
        let mut h = Harness::new(vec![], Ok(bare_media("ignored", 1_000)));
        let dir = tempfile::tempdir().unwrap();
        h.controller
            .dispatch(Action::OpenMedia(video_file(&dir, "a.mp4")));
        assert!(matches!(
            h.controller.state().media,
            MediaStatus::Failed {
                error: MediaLoadError::ToolUnavailable(_),
                ..
            }
        ));
        assert!(h.events.recv_timeout(Duration::from_millis(200)).is_none());
    }

    #[test]
    fn superseded_requests_are_ignored() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        let first = video_file(&dir, "first.mp4");
        let second = video_file(&dir, "second.mp4");
        h.controller.dispatch(Action::OpenMedia(first));
        h.controller.dispatch(Action::OpenMedia(second.clone()));

        // Four events arrive (two per request); only the second request's count.
        let mut updates = Vec::new();
        for _ in 0..4 {
            updates.push(h.pump_one());
        }
        assert_eq!(updates.iter().filter(|u| **u == Update::Media).count(), 2);
        assert_eq!(
            h.controller
                .state()
                .loaded_media()
                .map(|m| m.path.as_path()),
            Some(second.as_path())
        );
    }

    #[test]
    fn dropped_files_open_the_first_supported_video() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        let video = video_file(&dir, "b.MOV");
        let update = h.controller.dispatch(Action::OpenDroppedFiles(vec![
            dir.path().join("notes.txt"),
            video.clone(),
            dir.path().join("other.mp4"),
        ]));
        assert_eq!(update, Update::Media);
        assert_eq!(h.controller.state().media.path(), Some(video.as_path()));
    }

    #[test]
    fn dropping_only_unsupported_files_changes_nothing() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        h.settle_tools(1);
        let update = h.controller.dispatch(Action::OpenDroppedFiles(vec![
            PathBuf::from("/a/readme.txt"),
            PathBuf::from("/a/photo.png"),
        ]));
        assert_eq!(update, Update::Nothing);
        assert_eq!(h.controller.state().media, MediaStatus::Empty);
        assert_eq!(h.controller.state().media.path(), None::<&Path>);
    }

    // ----- Online sources (Phase 2.5) -----

    const ALL_TOOLS: [&str; 3] = ["ffmpeg", "ffprobe", "yt-dlp"];

    fn online_harness(backend: FakeBackend) -> Harness {
        let mut h = Harness::with_backend(
            ALL_TOOLS.to_vec(),
            Ok(bare_media("ignored", 1_000)),
            Arc::new(backend),
        );
        h.settle_tools(3);
        h
    }

    fn enter_url(h: &mut Harness, text: &str) -> Update {
        h.controller.dispatch(Action::UrlEdited(text.to_owned()))
    }

    #[test]
    fn editing_the_url_detects_the_platform_offline() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        assert_eq!(
            enter_url(&mut h, "https://www.twitch.tv/videos/1"),
            Update::Source
        );
        let parsed = h.controller.state().url.parsed.as_ref().unwrap();
        assert_eq!(parsed.platform(), SourcePlatform::Twitch);
        assert_eq!(
            h.controller.state().remote,
            RemoteStatus::Idle,
            "detection is not validation"
        );
        assert_eq!(
            enter_url(&mut h, "https://www.twitch.tv/videos/1"),
            Update::Nothing
        );
        assert!(h.events.recv_timeout(Duration::from_millis(100)).is_none());
    }

    #[test]
    fn invalid_urls_are_not_validated() {
        let backend = FakeBackend::returning(Ok(sample_info()));
        let calls = backend.calls.clone();
        let mut h = online_harness(backend);
        enter_url(&mut h, "not a url");
        assert_eq!(h.controller.dispatch(Action::ValidateUrl), Update::Nothing);
        assert_eq!(h.controller.state().remote, RemoteStatus::Idle);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn validation_without_yt_dlp_explains_what_is_missing() {
        let mut h = Harness::new(vec!["ffmpeg", "ffprobe"], Ok(bare_media("ignored", 1_000)));
        h.settle_tools(2);
        enter_url(&mut h, "https://youtu.be/abc");
        assert_eq!(h.controller.dispatch(Action::ValidateUrl), Update::Source);
        match &h.controller.state().remote {
            RemoteStatus::Failed { error, .. } => {
                assert!(matches!(error, SourceError::ToolUnavailable(_)));
                assert_eq!(error.user_message(), "yt-dlp is needed to open links.");
            }
            other => panic!("unexpected {other:?}"),
        }
        let status = h.controller.state().system_status();
        assert_eq!(status.kind, crate::app::state::SystemStatusKind::Error);
    }

    #[test]
    fn successful_validation_makes_the_url_the_active_source() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        enter_url(&mut h, "https://youtu.be/abc");
        assert_eq!(h.controller.dispatch(Action::ValidateUrl), Update::Source);
        assert!(matches!(
            h.controller.state().remote,
            RemoteStatus::Validating { .. }
        ));
        assert_eq!(
            h.controller.state().system_status().kind,
            crate::app::state::SystemStatusKind::Inspecting
        );

        assert_eq!(h.pump_one(), Update::Source);
        let source = h.controller.state().active_source().expect("remote source");
        assert_eq!(source.platform(), Some(SourcePlatform::YouTube));
        assert_eq!(source.title(), "Some Video Title");
        assert_eq!(source.duration().unwrap().to_string(), "01:32:14.000");
        assert_eq!(
            h.controller.state().stage(),
            crate::app::WorkflowStage::Select
        );
        assert_eq!(
            h.controller.state().system_status().kind,
            crate::app::state::SystemStatusKind::Ready
        );
    }

    #[test]
    fn start_clip_works_for_validated_online_vod() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        enter_url(&mut h, "https://youtu.be/abc");
        assert_eq!(h.controller.dispatch(Action::ValidateUrl), Update::Source);
        assert_eq!(h.pump_one(), Update::Source);

        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.25));
        h.controller.dispatch(Action::SetSelectionEndFraction(0.5));

        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Running { .. }
        ));

        assert_eq!(h.pump_one(), Update::Render);
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Finished { .. }
        ));
    }

    #[test]
    fn unsupported_sources_fail_with_a_clear_error() {
        let mut h = online_harness(FakeBackend::returning(Err(SourceError::Unsupported(
            "Unsupported URL: https://example.com/".into(),
        ))));
        enter_url(&mut h, "https://example.com/");
        h.controller.dispatch(Action::ValidateUrl);
        h.pump_one();
        match &h.controller.state().remote {
            RemoteStatus::Failed { input, error } => {
                assert_eq!(input, "https://example.com/");
                assert!(error.user_message().contains("isn't supported"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(h.controller.state().active_source().is_none());
    }

    #[test]
    fn stale_url_validation_results_are_ignored() {
        let mut h = online_harness(FakeBackend::hanging());
        enter_url(&mut h, "https://youtu.be/first");
        h.controller.dispatch(Action::ValidateUrl);
        let first = h.controller.state().remote.pending_request().unwrap();
        enter_url(&mut h, "https://youtu.be/second");
        h.controller.dispatch(Action::ValidateUrl);
        let second = h.controller.state().remote.pending_request().unwrap();
        assert_ne!(first, second);

        // A result for the first request (e.g. one that raced the cancel).
        let stale = Action::Service(ServiceEvent::Source(SourceEvent::Inspected {
            request: first,
            result: Ok(sample_info()),
        }));
        assert_eq!(h.controller.dispatch(stale), Update::Nothing);
        assert!(matches!(
            &h.controller.state().remote,
            RemoteStatus::Validating { url, .. } if url.as_str() == "https://youtu.be/second"
        ));
    }

    #[test]
    fn opening_a_local_file_during_validation_cancels_it() {
        let mut h = online_harness(FakeBackend::hanging());
        enter_url(&mut h, "https://youtu.be/abc");
        h.controller.dispatch(Action::ValidateUrl);
        assert!(h.controller.state().remote.pending_request().is_some());

        let dir = tempfile::tempdir().unwrap();
        let file = video_file(&dir, "local.mkv");
        assert_eq!(
            h.controller.dispatch(Action::OpenMedia(file.clone())),
            Update::AllSources
        );
        assert_eq!(h.controller.state().remote, RemoteStatus::Idle);
        assert!(matches!(
            h.controller.state().media,
            MediaStatus::Opening { .. }
        ));

        // Only the local file's events arrive; the inspection was aborted.
        h.pump_one();
        h.pump_one();
        assert_eq!(
            h.controller.state().active_source().map(|s| s.title()),
            Some("local.mkv".to_owned())
        );
        assert!(h.events.recv_timeout(Duration::from_millis(200)).is_none());
    }

    #[test]
    fn validating_a_url_replaces_a_local_file() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        let dir = tempfile::tempdir().unwrap();
        h.controller
            .dispatch(Action::OpenMedia(video_file(&dir, "local.mkv")));
        h.pump_one();
        h.pump_one();
        assert!(h.controller.state().loaded_media().is_some());

        enter_url(&mut h, "https://kick.com/someone/videos/1");
        assert_eq!(
            h.controller.dispatch(Action::ValidateUrl),
            Update::AllSources
        );
        assert_eq!(h.controller.state().media, MediaStatus::Empty);
        h.pump_one();
        let source = h.controller.state().active_source().unwrap();
        assert!(matches!(source, crate::domain::MediaSource::Remote(_)));
    }

    #[test]
    fn a_local_result_after_switching_to_a_url_is_ignored() {
        let mut h = online_harness(FakeBackend::hanging());
        let dir = tempfile::tempdir().unwrap();
        h.controller
            .dispatch(Action::OpenMedia(video_file(&dir, "local.mkv")));
        enter_url(&mut h, "https://youtu.be/abc");
        h.controller.dispatch(Action::ValidateUrl);

        // The local probe still reports, but it no longer owns the source.
        assert_eq!(h.pump_one(), Update::Nothing);
        assert_eq!(h.pump_one(), Update::Nothing);
        assert_eq!(h.controller.state().media, MediaStatus::Empty);
        assert!(matches!(
            h.controller.state().remote,
            RemoteStatus::Validating { .. }
        ));
    }

    fn auto_harness(dir: &tempfile::TempDir) -> Harness {
        let mut media = bare_media("stream.mp4", 10_000);
        media.path = dir.path().join("stream.mp4");
        media.video = vec![crate::domain::media::VideoStream {
            index: 0,
            codec: None,
            codec_long_name: None,
            profile: None,
            width: Some(1920),
            height: Some(1080),
            pixel_format: None,
            frame_rate: None,
            bit_rate: None,
        }];
        media.audio = vec![crate::domain::media::AudioStream {
            index: 1,
            codec: None,
            codec_long_name: None,
            sample_rate: None,
            channels: None,
            channel_layout: None,
            bit_rate: None,
        }];
        let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(media));
        h.settle_tools(2);
        // Opened where it is cut: each page has its own.
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        let file = video_file(dir, "stream.mp4");
        h.controller.dispatch(Action::OpenMedia(file));
        h.pump_one();
        h.pump_one();
        h
    }

    #[test]
    fn auto_edit_runs_and_reuses_its_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        assert_eq!(h.controller.dispatch(Action::StartAutoEdit), Update::Auto);
        assert_eq!(h.controller.state().auto.task, Some(AutoTask::Editing));
        // A long edit never traps the user on the page.
        assert_eq!(
            h.controller.dispatch(Action::SetMode(AppMode::Record)),
            Update::Mode
        );
        h.controller.dispatch(Action::SetMode(AppMode::Auto));
        h.pump_one();
        h.pump_one();
        let auto = &h.controller.state().auto;
        assert_eq!(auto.task, None);
        assert!(auto.status.contains("stream_edited.mp4"), "{}", auto.status);
        assert!(auto.status.contains("3 pauses cut"), "{}", auto.status);
        assert!(auto.transcript.is_some());

        // Same language: one event only, nothing is transcribed again.
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_one();
        assert_eq!(h.controller.state().auto.task, None);
        // The language Auto found needs nothing new either.
        let mut settings = h.controller.state().settings.auto_edit;
        settings.language = crate::domain::SubtitleLanguage::English;
        h.controller.dispatch(Action::SetAutoEditSettings(settings));
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_one();
        assert_eq!(h.controller.state().auto.task, None);
        // Another language needs a new transcript.
        let mut settings = h.controller.state().settings.auto_edit;
        settings.language = crate::domain::SubtitleLanguage::Arabic;
        h.controller.dispatch(Action::SetAutoEditSettings(settings));
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_one();
        assert_eq!(h.controller.state().auto.task, Some(AutoTask::Editing));
        h.pump_one();
        assert_eq!(h.controller.state().auto.task, None);
    }

    #[test]
    fn subtitles_can_be_checked_and_corrected_before_cutting() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        assert_eq!(h.controller.dispatch(Action::WriteSubtitles), Update::Auto);
        let state = h.controller.state();
        assert_eq!(state.auto.task, Some(AutoTask::Writing));
        assert_eq!(state.unfinished().unwrap().others, ["subtitles"]);
        // One task at a time.
        assert_eq!(
            h.controller.dispatch(Action::StartAutoEdit),
            Update::Nothing
        );
        h.pump_until(|s| s.auto.task.is_none());
        let auto = &h.controller.state().auto;
        assert!(!auto.failed, "{}", auto.status);
        assert_eq!(
            auto.status,
            "1 word written. Check them, then press Cut pauses."
        );
        // Nothing was saved.
        assert!(auto.output.is_none());
        let kept = auto.transcript.clone().unwrap();
        assert_eq!(kept.lines.len(), 1);
        assert_eq!(kept.lines[0].text(), "hi");

        let correct = |h: &mut Harness, line: usize, text: &str| {
            h.controller.dispatch(Action::CorrectSubtitle {
                line,
                text: text.into(),
            })
        };
        assert_eq!(correct(&mut h, 0, "hello there"), Update::Auto);
        assert_eq!(correct(&mut h, 0, "hello there"), Update::Nothing);
        assert_eq!(correct(&mut h, 3, "no such line"), Update::Nothing);

        // The cut gets the corrected words, said when the heard one was, and
        // nothing is transcribed again.
        h.controller.dispatch(Action::StartAutoEdit);
        assert_eq!(correct(&mut h, 0, "too late"), Update::Nothing);
        h.pump_until(|s| s.auto.task.is_none());
        let given = h.auto_edit.given.lock().unwrap().clone();
        assert_eq!(given.len(), 1);
        let words: Vec<(&str, f64, f64)> = given[0]
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect();
        assert_eq!(words.len(), 2);
        assert_eq!((words[0].0, words[1].0), ("hello", "there"));
        assert_eq!((words[0].1, words[1].2), (0.0, 1.0));
        let auto = &h.controller.state().auto;
        assert!(auto.status.starts_with("Saved"), "{}", auto.status);
        assert_eq!(
            auto.transcript.as_ref().unwrap().lines[0].text(),
            "hello there"
        );
    }

    /// A song's subtitles: what Cuts & Subtitles shows with Song chosen.
    fn song_harness(dir: &tempfile::TempDir) -> Harness {
        let mut h = auto_harness(dir);
        let settings = crate::domain::AutoEditSettings {
            kind: crate::domain::SubtitleKind::Song,
            ..h.controller.state().settings.auto_edit
        };
        h.controller.dispatch(Action::SetAutoEditSettings(settings));
        h
    }

    #[test]
    fn a_song_s_lyrics_are_its_subtitles_timed_by_the_voice() {
        let texts = |words: &[crate::domain::Word]| {
            let texts = words.iter().map(|w| w.text.trim_end().to_owned());
            texts.collect::<Vec<_>>()
        };
        let kept = |h: &Harness| h.controller.state().auto.transcript.clone().unwrap();
        let shown = |h: &Harness| kept(h).lines.iter().map(|l| l.text()).collect::<Vec<_>>();

        // Written first: the list shows every word of the lyrics as soon as
        // they are pasted, a line of the text to a line, and the cut shows
        // them so.
        let dir = tempfile::tempdir().unwrap();
        let mut h = song_harness(&dir);
        h.controller.dispatch(Action::WriteSubtitles);
        h.pump_until(|s| s.auto.task.is_none());
        let real = "Hi there\nAnd goodbye";
        assert_eq!(
            h.controller.dispatch(Action::SetRealText(real.into())),
            Update::Auto
        );
        assert_eq!(shown(&h), ["Hi there", "And goodbye"]);
        let note = kept(&h).paste_note;
        assert!(
            note[0].starts_with("The subtitles show your 4 words"),
            "{note:?}"
        );
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        let given = h.auto_edit.given.lock().unwrap().clone();
        assert_eq!(texts(&given[0]), ["Hi", "there", "And", "goodbye"]);
        // Heard as "hi", the first keeps its time.
        assert_eq!((given[0][0].start, given[0][0].end), (0.0, 1.0));
        // Emptied, the box gives back what was heard.
        h.controller.dispatch(Action::SetRealText(String::new()));
        assert_eq!(shown(&h), ["hi"]);
        assert!(kept(&h).paste_note.is_empty());
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        assert_eq!(texts(&h.auto_edit.given.lock().unwrap()[1]), ["hi"]);

        // Pasted before the video was heard: the cut times them, and the
        // list shows them as it did.
        let dir = tempfile::tempdir().unwrap();
        let mut h = song_harness(&dir);
        let real = "Hi! And goodbye";
        assert_eq!(
            h.controller.dispatch(Action::SetRealText(real.into())),
            Update::Nothing
        );
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        let given = h.auto_edit.given.lock().unwrap().clone();
        assert_eq!(texts(&given[0]), ["Hi!", "And", "goodbye"]);
        assert_eq!(shown(&h), ["Hi!", "And goodbye"]);
        // Cut again unchanged, the same words.
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        assert_eq!(h.auto_edit.given.lock().unwrap()[1], given[0]);

        // They were that video's: another one opened doesn't get them.
        let other = video_file(&dir, "other.mp4");
        h.controller.dispatch(Action::OpenMedia(other));
        assert_eq!(h.controller.state().auto.real_text, "");

        // What a lyrics page adds is left out, and the note says so.
        let dir = tempfile::tempdir().unwrap();
        let mut h = song_harness(&dir);
        h.controller.dispatch(Action::WriteSubtitles);
        h.pump_until(|s| s.auto.task.is_none());
        let page = "3 Contributors\n[Verse 1]\nHi there\nYou might also like\n\
                    Song A\nSome Band\nSong B\nSome Band\nBye now5Embed";
        h.controller.dispatch(Action::SetRealText(page.into()));
        assert_eq!(shown(&h), ["Hi there", "Bye now"]);
        let note = kept(&h).paste_note;
        assert!(
            note.contains(&"Left out what the lyrics page added: “3 Contributors”, “[Verse 1]”, “You might also like”, “Song A” and 4 more.".to_owned()),
            "{note:?}"
        );
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        let given = h.auto_edit.given.lock().unwrap().clone();
        assert_eq!(texts(&given[0]), ["Hi", "there", "Bye", "now"]);
        // Nothing but the page: what was heard.
        h.controller
            .dispatch(Action::SetRealText("[Chorus]\n12Embed".into()));
        assert_eq!(shown(&h), ["hi"]);
        assert!(kept(&h).paste_note[0].starts_with("Nothing in it is sung"));

        // Pasted before writing: the lines show them once written.
        let dir = tempfile::tempdir().unwrap();
        let mut h = song_harness(&dir);
        h.controller.dispatch(Action::SetRealText("Hi!".into()));
        h.controller.dispatch(Action::WriteSubtitles);
        h.pump_until(|s| s.auto.task.is_none());
        assert_eq!(shown(&h), ["Hi!"]);
        // Nothing changes while a cut runs.
        h.controller.dispatch(Action::StartAutoEdit);
        assert_eq!(
            h.controller.dispatch(Action::SetRealText("Bye".into())),
            Update::Nothing
        );
        h.pump_until(|s| s.auto.task.is_none());
        assert_eq!(shown(&h), ["Hi!"]);
    }

    #[test]
    fn a_podcast_s_subtitles_are_what_is_said() {
        let kept = |h: &Harness| h.controller.state().auto.transcript.clone().unwrap();
        let shown = |h: &Harness| kept(h).lines.iter().map(|l| l.text()).collect::<Vec<_>>();
        let kind = |h: &mut Harness, kind: crate::domain::SubtitleKind| {
            let settings = crate::domain::AutoEditSettings {
                kind,
                ..h.controller.state().settings.auto_edit
            };
            h.controller.dispatch(Action::SetAutoEditSettings(settings));
        };
        let dir = tempfile::tempdir().unwrap();
        let mut h = song_harness(&dir);
        h.controller.dispatch(Action::WriteSubtitles);
        h.pump_until(|s| s.auto.task.is_none());
        h.controller
            .dispatch(Action::SetRealText("Hi there".into()));
        assert_eq!(shown(&h), ["Hi there"]);
        // A podcast shows what was heard; the lyrics stay for a song.
        kind(&mut h, crate::domain::SubtitleKind::Podcast);
        assert_eq!(shown(&h), ["hi"]);
        assert!(kept(&h).paste_note.is_empty());
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        let given = h.auto_edit.given.lock().unwrap().clone();
        let texts: Vec<&str> = given[0].iter().map(|w| w.text.trim_end()).collect();
        assert_eq!(texts, ["hi"]);
        // Typed meanwhile, they wait for a song too.
        assert_eq!(
            h.controller.dispatch(Action::SetRealText("Bye now".into())),
            Update::Nothing
        );
        assert_eq!(shown(&h), ["hi"]);
        kind(&mut h, crate::domain::SubtitleKind::Song);
        assert_eq!(shown(&h), ["Bye now"]);
        assert_eq!(h.controller.state().auto.real_text, "Bye now");
    }

    #[test]
    fn cutting_by_time_needs_a_valid_length_and_reports_its_parts() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        let mut settings = h.controller.state().settings.auto_edit;
        settings.cut = crate::domain::CutMode::ByTime;
        settings.subtitles = false;
        h.controller.dispatch(Action::SetAutoEditSettings(settings));
        for bad in ["", "abc", "0", "0:00", "1:75", "2.5"] {
            h.controller.dispatch(Action::SetPartLength(bad.into()));
            h.controller.dispatch(Action::StartAutoEdit);
            let state = h.controller.state();
            assert!(state.auto.failed && state.auto.task.is_none(), "{bad}");
            assert_eq!(state.settings.auto_edit.part_seconds, 60, "{bad}");
        }
        h.controller.dispatch(Action::SetPartLength("1:30".into()));
        assert_eq!(h.controller.state().settings.auto_edit.part_seconds, 90);
        h.controller.dispatch(Action::SetPartLength("4".into()));
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_one();
        let auto = &h.controller.state().auto;
        assert!(auto.status.contains("3 parts"), "{}", auto.status);
        assert!(auto.status.contains("stream_parts"), "{}", auto.status);
    }

    #[test]
    fn another_video_can_be_opened_while_one_is_being_cut() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        h.controller.dispatch(Action::StartAutoEdit);
        assert_eq!(
            h.controller.dispatch(Action::ClearSource),
            Update::AllSources
        );
        h.controller.dispatch(Action::SetMode(AppMode::Clip));
        assert_eq!(h.controller.state().auto.task, Some(AutoTask::Editing));
        // One at a time.
        assert_eq!(
            h.controller.dispatch(Action::StartAutoEdit),
            Update::Nothing
        );
        h.pump_until(|s| s.auto.task.is_none());
        let state = h.controller.state();
        assert!(state.auto.status.contains("stream_edited.mp4"));
        assert!(state.auto.output.is_some());
        // It belongs to the video it was made from.
        let kept = state.auto.transcript.clone().unwrap();
        assert_eq!(kept.source, dir.path().join("stream.mp4"));
        let notice = state.notice.clone().unwrap();
        assert!(notice.in_edit && notice.kind == NoticeKind::Saved);
    }

    #[test]
    fn the_computer_stays_awake_while_something_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        let asked = |h: &Harness| -> Vec<String> {
            let asked = h.desktop.0.borrow();
            asked
                .iter()
                .filter(|a| a.starts_with("awake"))
                .cloned()
                .collect()
        };
        assert!(asked(&h).is_empty());
        h.controller.dispatch(Action::StartAutoEdit);
        assert_eq!(
            asked(&h),
            [r#"awake: Some("Cliptera is working on a video in Cuts & Subtitles")"#]
        );
        // Asked once, not for every step.
        h.pump_until(|s| s.auto.task.is_none());
        assert_eq!(asked(&h).len(), 2);
        assert_eq!(asked(&h)[1], "awake: None");
    }

    #[test]
    fn the_subtitle_setup_can_be_cancelled_and_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        h.controller.dispatch(Action::InstallSpeech);
        let state = h.controller.state();
        assert_eq!(state.auto.task, Some(AutoTask::Installing));
        assert_eq!(state.unfinished().unwrap().others, ["the subtitle setup"]);
        h.controller.dispatch(Action::CancelAutoEdit);
        // What it still reports is about nothing any more.
        while let Some(event) = h.events.recv_timeout(Duration::from_millis(200)) {
            h.controller.dispatch(Action::Service(event));
        }
        let auto = &h.controller.state().auto;
        assert!(auto.task.is_none() && !auto.failed);
        assert!(auto.status.starts_with("Cancelled."), "{}", auto.status);
        assert_eq!(
            h.controller.dispatch(Action::CancelAutoEdit),
            Update::Nothing
        );
        h.controller.dispatch(Action::InstallSpeech);
        h.pump_until(|s| s.auto.task.is_none());
        let auto = &h.controller.state().auto;
        assert!(auto.failed && auto.status.contains("offline"));
    }

    #[test]
    fn cancelled_edits_are_ignored_and_a_transcript_belongs_to_its_video() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = auto_harness(&dir);
        h.controller.dispatch(Action::StartAutoEdit);
        h.controller.dispatch(Action::CancelAutoEdit);
        while let Some(event) = h.events.recv_timeout(Duration::from_millis(200)) {
            h.controller.dispatch(Action::Service(event));
        }
        assert_eq!(h.controller.state().auto.status, "Cancelled");
        assert!(h.controller.state().auto.transcript.is_none());

        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_one();
        assert!(h.controller.state().auto.transcript.is_some());
        h.pump_one();
        // Another video is transcribed itself.
        let next = video_file(&dir, "next.mp4");
        h.controller.dispatch(Action::OpenMedia(next.clone()));
        let mut media = h.controller.state().loaded_media().cloned();
        while media.is_none() {
            h.pump_one();
            media = h.controller.state().loaded_media().cloned();
        }
        let mut media = media.unwrap();
        media.path = next.clone();
        h.controller.state.media = MediaStatus::Ready(media);
        h.controller.dispatch(Action::StartAutoEdit);
        h.pump_until(|s| s.auto.task.is_none());
        let kept = h.controller.state().auto.transcript.clone().unwrap();
        assert_eq!(kept.source, next);
    }

    #[test]
    fn all_modes_are_available() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        assert_eq!(h.controller.state().mode, AppMode::Clip);
        assert_eq!(
            h.controller.dispatch(Action::SetMode(AppMode::Studio)),
            Update::Mode
        );
        assert_eq!(h.controller.state().mode, AppMode::Studio);
        assert_eq!(
            h.controller.dispatch(Action::SetMode(AppMode::Studio)),
            Update::Nothing
        );
        assert!(AppMode::Studio.is_available());
        assert!(AppMode::Download.is_available());
        assert!(AppMode::Record.is_available());
        assert!(AppMode::Clip.is_available());
    }

    #[test]
    fn output_settings_are_kept() {
        let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
        let dir = PathBuf::from("/tmp/clips");
        assert_eq!(
            h.controller
                .dispatch(Action::SetOutputDirectory(Some(dir.clone()))),
            Update::Settings
        );
        assert_eq!(h.controller.state().settings.output.directory, Some(dir));
        assert_eq!(
            h.controller
                .dispatch(Action::OutputNameEdited("my_clip.mp4".into())),
            Update::OutputName
        );
        assert_eq!(h.controller.state().output_name, "my_clip.mp4");
    }

    fn open_with_player(h: &mut Harness, dir: &tempfile::TempDir, name: &str) {
        let file = video_file(dir, name);
        h.controller.dispatch(Action::OpenMedia(file));
        h.pump_one();
        h.pump_one();
    }

    #[test]
    fn inspected_media_is_loaded_into_the_player_paused() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");

        assert_eq!(*player.0.borrow(), ["load a.mkv"]);
        let playback = h.controller.state().playback.clone();
        assert_eq!(playback.status, PlaybackStatus::Paused);
        assert_eq!(playback.duration, Some(Timecode::from_millis(20_000)));
        assert!(h.controller.state().tools[3].is_available());
    }

    #[test]
    fn playback_state_follows_player_events() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;

        c.dispatch(Action::TogglePlay);
        assert_eq!(player.0.borrow().last().unwrap(), "play");
        // Nothing changes until the player reports it.
        assert_eq!(c.state().playback.status, PlaybackStatus::Paused);
        let event = |e| Action::Service(ServiceEvent::Playback(e));
        assert_eq!(
            c.dispatch(event(PlaybackEvent::Paused(false))),
            Update::Playback
        );
        assert_eq!(c.state().playback.status, PlaybackStatus::Playing);

        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(1_500))));
        assert_eq!(c.state().playback.position, Timecode::from_millis(1_500));
        c.dispatch(Action::TogglePlay);
        assert_eq!(player.0.borrow().last().unwrap(), "pause");

        c.dispatch(Action::SeekTo(Timecode::from_millis(5_000)));
        c.dispatch(Action::SetVolume(0.5));
        c.dispatch(Action::ToggleMute);
        assert_eq!(
            player.0.borrow()[3..],
            ["seek 5000", "volume 0.5", "mute true"]
        );
        c.dispatch(event(PlaybackEvent::Volume(0.5)));
        c.dispatch(event(PlaybackEvent::Muted(true)));
        assert_eq!(c.state().playback.volume, 0.5);
        assert!(c.state().playback.muted);

        // At the end mpv also pauses; the state stays "ended" and playing
        // again restarts from the beginning.
        c.dispatch(event(PlaybackEvent::EndReached(true)));
        c.dispatch(event(PlaybackEvent::Paused(true)));
        assert_eq!(c.state().playback.status, PlaybackStatus::Ended);
        c.dispatch(Action::TogglePlay);
        assert_eq!(player.0.borrow()[6..], ["seek 0", "play"]);
    }

    #[test]
    fn switching_videos_stops_the_previous_one() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        open_with_player(&mut h, &dir, "b.mkv");
        assert_eq!(*player.0.borrow(), ["load a.mkv", "stop", "load b.mkv"]);

        // Switching to an online source unloads the local file, and events
        // still in flight for it are ignored.
        let c = &mut h.controller;
        c.dispatch(Action::UrlEdited("https://example.com/v".into()));
        c.dispatch(Action::ValidateUrl);
        assert_eq!(player.0.borrow().last().unwrap(), "stop");
        assert_eq!(c.state().playback.status, PlaybackStatus::Empty);
        let stale = PlaybackEvent::Position(Timecode::from_millis(9_000));
        assert_eq!(
            c.dispatch(Action::Service(ServiceEvent::Playback(stale))),
            Update::Nothing
        );
    }

    #[test]
    fn missing_player_is_reported_not_fatal() {
        let mut h = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        let state = h.controller.state();
        assert_eq!(
            state.player_unavailable.as_deref(),
            Some("playback backend is not available: libmpv not found")
        );
        assert!(!state.tools[3].is_available());
        h.controller.dispatch(Action::TogglePlay);
        assert_eq!(h.controller.state().playback.status, PlaybackStatus::Empty);
    }

    #[test]
    fn selection_fractions_build_a_valid_range() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;

        assert_eq!(
            c.dispatch(Action::SetSelectionStartFraction(0.25)),
            Update::Selection
        );
        assert_eq!(
            c.state().selection.unwrap().start(),
            Timecode::from_millis(5_000)
        );
        assert_eq!(
            c.dispatch(Action::SetSelectionEndFraction(0.75)),
            Update::Selection
        );
        let range = c.state().selection.unwrap();
        assert_eq!(range.start(), Timecode::from_millis(5_000));
        assert_eq!(range.end(), Timecode::from_millis(15_000));
        // Range dragging is state-only; the UI seeks once on release so
        // high-frequency mouse movement cannot flood mpv.
        assert_eq!(*player.0.borrow(), ["load a.mkv"]);

        // Dragging one handle past the other clamps it instead of making
        // the range jump across the file.
        assert_eq!(
            c.dispatch(Action::SetSelectionStartFraction(0.9)),
            Update::Selection
        );
        let range = c.state().selection.unwrap();
        assert_eq!(range.start(), Timecode::from_micros(14_990_000));
        assert_eq!(range.end(), Timecode::from_millis(15_000));
    }

    #[test]
    fn recent_clip_shortcuts_follow_the_playhead() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 120_000)), player);
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;

        c.dispatch(Action::Service(ServiceEvent::Playback(
            PlaybackEvent::Position(Timecode::from_millis(75_000)),
        )));
        assert_eq!(c.dispatch(Action::SelectRecent(30)), Update::Selection);
        let range = c.state().selection.unwrap();
        assert_eq!(range.start(), Timecode::from_millis(45_000));
        assert_eq!(range.end(), Timecode::from_millis(75_000));

        assert_eq!(c.dispatch(Action::ResetSelection), Update::Selection);
        let range = c.state().selection.unwrap();
        assert_eq!(range.start(), Timecode::ZERO);
        assert_eq!(range.end(), Timecode::from_millis(120_000));
    }

    #[test]
    fn a_press_on_the_track_is_shown_while_the_clip_plays() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;
        c.dispatch(Action::SetSelectionEndFraction(0.25));
        let chosen = c.state().selection;
        assert!(chosen.is_some());
        c.dispatch(Action::PlaySelection);
        assert!(c.state().play_until.is_some());

        // Past the clip's end: it plays there and the clip is the same.
        c.dispatch(Action::SeekFraction(0.75));
        assert_eq!(c.state().play_until, None);
        assert_eq!(c.state().selection, chosen);
    }

    #[test]
    fn keyboard_marks_use_the_current_playback_position() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;

        let event = |e| Action::Service(ServiceEvent::Playback(e));
        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(3_000))));
        assert_eq!(c.dispatch(Action::MarkSelectionStart), Update::Selection);
        assert_eq!(
            c.state().selection.unwrap().start(),
            Timecode::from_millis(3_000)
        );

        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(9_000))));
        assert_eq!(c.dispatch(Action::MarkSelectionEnd), Update::Selection);
        let range = c.state().selection.unwrap();
        assert_eq!(range.start(), Timecode::from_millis(3_000));
        assert_eq!(range.end(), Timecode::from_millis(9_000));

        // No media loaded: marking is a no-op, not a panic.
        let mut empty = Harness::new(vec!["ffprobe"], Ok(bare_media("ignored", 1_000)));
        assert_eq!(
            empty.controller.dispatch(Action::MarkSelectionStart),
            Update::Nothing
        );
    }

    #[test]
    fn a_live_stream_has_no_clip_range_to_mark_or_play() {
        let seconds = |n: u64| Timecode::from_millis(n * 1000);
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.controller.state.remote =
            RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
        h.controller.state.playback.status = PlaybackStatus::Playing;
        h.controller.state.playback.position = seconds(900);
        h.controller.state.playback.cache_ranges =
            vec![TimeRange::new(seconds(100), seconds(1000)).unwrap()];
        // What Vertical's range box chose is kept.
        let chosen = TimeRange::new(seconds(970), seconds(1000)).unwrap();
        h.controller.state.selection = Some(chosen);
        for action in [
            Action::MarkSelectionStart,
            Action::MarkSelectionEnd,
            Action::PlaySelection,
        ] {
            assert_eq!(h.controller.dispatch(action), Update::Nothing);
        }
        assert_eq!(h.controller.state().selection, Some(chosen));
        assert!(player.0.borrow().is_empty(), "{:?}", player.0.borrow());
    }

    #[test]
    fn play_selection_seeks_plays_and_pauses_at_the_end() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        let c = &mut h.controller;

        c.dispatch(Action::SetSelectionStartFraction(0.25));
        c.dispatch(Action::SetSelectionEndFraction(0.5));
        // Dragging seeks; clear the log before the assertions that matter.
        player.0.borrow_mut().clear();

        // The mark is there at once.
        assert_eq!(c.dispatch(Action::PlaySelection), Update::Playback);
        assert_eq!(c.state().playback.position, Timecode::from_millis(5_000));
        assert_eq!(*player.0.borrow(), ["seek 5000", "play"]);

        let event = |e| Action::Service(ServiceEvent::Playback(e));
        c.dispatch(event(PlaybackEvent::Paused(false)));
        assert_eq!(c.state().playback.status, PlaybackStatus::Playing);
        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(9_000))));
        assert_eq!(player.0.borrow().last().unwrap(), "play");

        // Reaching the end pauses automatically, once.
        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(
            10_000,
        ))));
        assert_eq!(player.0.borrow().last().unwrap(), "pause");
        player.0.borrow_mut().clear();
        c.dispatch(event(PlaybackEvent::Position(Timecode::from_millis(
            11_000,
        ))));
        assert!(player.0.borrow().is_empty(), "pause is only sent once");
    }

    #[test]
    fn loading_another_file_clears_the_selection() {
        let player = FakePlayer::default();
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player.clone());
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.25));
        assert!(h.controller.state().selection.is_some());

        open_with_player(&mut h, &dir, "b.mkv");
        assert!(h.controller.state().selection.is_none());
    }

    #[test]
    fn start_clip_needs_a_selection_and_the_render_tools() {
        let player = FakePlayer::default();
        let mut h = Harness::with_render_backend(
            Ok(bare_media("ignored", 20_000)),
            player,
            Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
        );
        h.settle_tools(2);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");

        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Notice);
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Idle
        ));

        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.1));
        h.controller.dispatch(Action::SetSelectionEndFraction(0.5));

        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Running { .. }
        ));

        assert_eq!(h.pump_one(), Update::Nothing); // Started
        assert_eq!(h.pump_one(), Update::Render); // Finished
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Finished { .. }
        ));

        // A finished render frees the renderer, so another clip can start.
        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
    }

    #[test]
    fn ffmpeg_missing_blocks_start_clip() {
        let player = FakePlayer::default();
        // Only ffprobe is configured; ffmpeg is missing.
        let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
        h.settle_tools(1);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.1));
        h.controller.dispatch(Action::SetSelectionEndFraction(0.5));

        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Failed { .. }
        ));
    }

    #[test]
    fn cancel_stops_the_running_render() {
        let player = FakePlayer::default();
        let mut h = Harness::with_render_backend(
            Ok(bare_media("ignored", 20_000)),
            player,
            Arc::new(FakeRenderBackend::hanging()),
        );
        h.settle_tools(2);
        let dir = tempfile::tempdir().unwrap();
        open_with_player(&mut h, &dir, "a.mkv");
        h.controller
            .dispatch(Action::SetSelectionStartFraction(0.1));
        h.controller.dispatch(Action::SetSelectionEndFraction(0.5));

        assert_eq!(h.controller.dispatch(Action::StartClip), Update::Render);
        assert_eq!(h.pump_one(), Update::Nothing); // Started
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Running { .. }
        ));

        let job = h.controller.state().running_render_id().unwrap();
        assert_eq!(h.controller.dispatch(Action::CancelClip), Update::Render);
        // Simulate a successful completion queued just before the abort.
        assert_eq!(
            h.controller.on_render_event(RenderEvent::Finished {
                job,
                output: PathBuf::from("late.mp4"),
            }),
            Update::Nothing
        );
        assert_eq!(h.pump_one(), Update::Nothing); // stale cancellation acknowledgement
        assert!(matches!(
            h.controller.state().render_state,
            RenderState::Cancelled
        ));
        assert!(h.controller.state().running_render_id().is_none());
    }
}
