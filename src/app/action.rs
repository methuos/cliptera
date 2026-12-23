//! Actions (inputs) and updates (outputs) of the application controller.
//!
//! The UI never mutates state directly: it translates user input into an
//! [`Action`], hands it to the controller, and re-renders whatever the
//! returned [`Update`] says has changed.

use std::path::PathBuf;

use super::director::DirectorAction;
use super::editor::EditAction;
use super::project::ProjectAction;
use crate::domain::{
    Arrangement, AutoEditSettings, EditSettings, Place, RenderMode, StudioBox, StudioCrop,
    StudioSettings, SubtitleSettings, ThemeMode, Timecode, VideoQuality,
};
use crate::services::background::ServiceEvent;

use super::state::AppMode;

// One action at a time is dispatched by value and none is kept, so the size
// of the service events doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    SetTheme(ThemeMode),
    /// The window's language.
    SetLanguage(crate::domain::Language),
    SetDefaultRenderMode(RenderMode),
    SetVideoQuality(VideoQuality),
    SetAudioOnly(bool),
    SetVertical(bool),
    /// Record: play the live stream while it is recorded.
    SetWatch(bool),
    /// Re-run external tool discovery.
    RefreshTools,
    SetToolPath(crate::services::tools::ToolKind, Option<PathBuf>),
    /// Stops the recording gracefully and saves it (remux, no re-encode).
    StopRecording,
    /// Discards the running recording only.
    CancelRecording,
    CancelLiveClip,
    /// The user chose a file (e.g. in the open dialog).
    OpenMedia(PathBuf),
    /// Something opened before: a path or a link.
    OpenRecent(String),
    ForgetRecent,
    /// Files were dropped on the window. The current single-media workflow
    /// opens the first supported one.
    OpenDroppedFiles(Vec<PathBuf>),
    /// Background work reported a result.
    Service(ServiceEvent),
    /// Switch between Clip / Download / Record / Vertical / Cuts & Subtitles /
    /// Speaker View / Edit.
    SetMode(AppMode),
    /// The text of the link field changed. Detection is offline and immediate.
    UrlEdited(String),
    /// Inspect the URL currently in the field with yt-dlp.
    ValidateUrl,
    /// Clears the current source and resets mode-specific source state.
    ClearSource,
    /// Download's live link, taken to Record.
    RecordLink,
    /// Reconnects an already validated live source at the current live edge.
    GoToLive,
    /// Downloads the link of every free box on Download that has one.
    StartDownload,
    /// What is typed into Download's box `slot`.
    DownloadBoxEdited {
        slot: usize,
        text: String,
    },
    /// Checks and downloads the link in Download's box `slot`.
    StartBox(usize),
    /// Stops what Download's box `slot` is checking or downloading.
    CancelBox(usize),
    StartRecording,
    /// Cancels every running download; a recording has its own Cancel.
    CancelOnlineOperation,
    /// Cancels one download, by its number; the others go on.
    CancelDownload(u64),
    /// Takes the downloads that ended off the list.
    ClearDownloads,
    /// The part of the watched video webcam `cam` is, as fractions of the
    /// frame.
    SetStudioCrop {
        cam: usize,
        crop: StudioCrop,
    },
    /// A box of the 9:16 frame moved or resized by hand.
    PlaceStudioBox {
        which: StudioBox,
        place: Place,
    },
    /// Only the person in webcam `cam` is shown, without their background.
    SetStudioCutOut {
        cam: usize,
        on: bool,
    },
    /// The watched video's picture, to see its webcams without their
    /// background.
    LookAtPeople(crate::services::cutout::Picture),
    AddStudioCam,
    RemoveStudioCam(usize),
    /// Lays the 9:16 frame out in a ready-made way.
    ArrangeStudio(Arrangement),
    /// The watched video's width over its height, from its pictures.
    SetStudioSourceAspect(f32),
    /// Settings → Vertical.
    SetStudioSettings(StudioSettings),
    /// Settings → Edit.
    SetEditSettings(EditSettings),
    /// Settings → Cuts & Subtitles.
    SetSubtitleSettings(SubtitleSettings),
    /// The next longer (`true`) or shorter Studio range.
    StepStudioRange(bool),
    /// Saves the latest live seconds, as long as the Studio range, as a 9:16
    /// composition. The range is taken now, at the playhead.
    SaveStudioClip,
    /// Where rendered clips are saved; `None` means next to the source.
    SetOutputDirectory(Option<PathBuf>),
    /// Video is decoded on the graphics card where it can be (`true`).
    SetHardwareDecoding(bool),
    /// Exports encode video on the graphics card where it can (`true`).
    SetHardwareEncoding(bool),
    /// The optional output file name changed.
    OutputNameEdited(String),
    /// Plays, or pauses if playing. Restarts from the beginning at the end.
    TogglePlay,
    SeekTo(Timecode),
    /// Seconds, forward or back.
    SeekBy(f64),
    /// Volume in `0.0..=1.0`.
    SetVolume(f32),
    ToggleMute,
    /// Set from a track click or handle drag; a fraction (0..1) of the
    /// active source's duration.
    SeekFraction(f32),
    /// The pointer is over the Clip Range at this fraction of it, or drags
    /// its mark or a handle there: a picture of the place is shown.
    LookAt {
        fraction: f32,
        dragging: bool,
    },
    /// The pointer left the Clip Range.
    LookAway,
    /// Handle drag; a fraction (0..1) of the active source's duration.
    SetSelectionStartFraction(f32),
    SetSelectionEndFraction(f32),
    /// Loads an online preview again that failed.
    RetryPreview,
    /// Keyboard `I`: the Clip Range starts at the playhead.
    MarkSelectionStart,
    /// Keyboard `O`: the Clip Range ends at the playhead.
    MarkSelectionEnd,
    /// A time typed as the start or the end of a live stream's Clip Range,
    /// e.g. `1:02:03.250`; empty for none.
    TypeSelectionStart(String),
    TypeSelectionEnd(String),
    /// Moves the start or the end of a live stream's Clip Range by so many
    /// seconds and shows the frame there.
    NudgeSelectionStart(f64),
    NudgeSelectionEnd(f64),
    /// Shows the picture at the Clip Range's start or end.
    ShowSelectionStart,
    ShowSelectionEnd,
    /// Select the trailing N seconds ending at the current playhead. This is
    /// optimized for creator workflows where an event just happened.
    SelectRecent(u32),
    /// Save the last stretch of a live stream ending at the playhead, as
    /// typed: minutes (`1`, `2.5`) or with a unit (`90s`, `1:30`).
    ClipLast(String),
    /// Reset the selection to the full seekable source, or the current
    /// rolling live window.
    ResetSelection,
    /// Seeks to the selection start and plays; pauses again at the end.
    PlaySelection,
    /// Saves the selected recent interval from an online live stream.
    SaveLiveClip,
    /// Creates the selected clip from a local file, an online VOD or a live
    /// stream's broadcast.
    StartClip,
    /// Cancels the running render, if any.
    CancelClip,
    SetAutoEditSettings(AutoEditSettings),
    /// Text of the part length field, e.g. `1:30`.
    SetPartLength(String),
    /// Cuts and subtitles the open local video.
    StartAutoEdit,
    /// Writes the open video's subtitles without cutting it, to check them.
    WriteSubtitles,
    /// Text typed into a line of the subtitle list.
    CorrectSubtitle {
        line: usize,
        text: String,
    },
    /// What the Lyrics box holds: the subtitles say exactly these words,
    /// timed by the voice. Empty, they say what was heard.
    SetRealText(String),
    CancelAutoEdit,
    InstallSpeech,
    Edit(EditAction),
    /// The project Edit's work is saved in.
    Project(ProjectAction),
    Director(DirectorAction),
    DismissNotice,
    /// Shows a saved file in the file manager.
    ShowInFolder(PathBuf),
    /// Opens the feedback form in the browser.
    SendFeedback,
    /// Looks for a newer Cliptera. `automatic` checks run only when due and
    /// switched on; asked for, it always looks.
    CheckForUpdates {
        automatic: bool,
    },
    /// Fetches the newer Cliptera's installer, or opens its page where it
    /// can't be installed from inside the app.
    InstallUpdate,
    /// Hides the update card until the next start.
    DismissUpdate,
    /// The downloaded update installs once Cliptera has closed.
    RestartToUpdate,
    /// Opens the newer release's page.
    ShowReleaseNotes,
    SetAutomaticUpdates(bool),
    /// Close Cliptera once the running recording is saved.
    SaveAndQuit,
    /// The user decided to keep Cliptera open after all.
    StayOpen,
}

/// What changed as a result of an action, so the UI can update narrowly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Update {
    Nothing,
    Settings,
    Tools,
    /// The local media status (loading / ready / failed) changed.
    Media,
    /// The URL field or the online source status changed.
    Source,
    /// Both local and online source state changed (one replaced the other).
    AllSources,
    Mode,
    OutputName,
    Playback,
    /// Only the picture of where the user looks on the Clip Range.
    Look,
    /// The clip range selection changed.
    Selection,
    /// The active render changed.
    Render,
    /// Cuts & Subtitles state.
    Auto,
    /// Edit: anything but the playhead.
    Edit,
    /// Edit: the playhead or export progress.
    EditPosition,
    /// Speaker View: anything but the playhead.
    Director,
    /// Speaker View: the playhead or how much is rendered.
    DirectorPosition,
    Notice,
    /// Where an update of Cliptera stands.
    AppUpdate,
    /// The new Cliptera is installed: close the window, asking first about
    /// work that closing would interrupt, so that it starts.
    RestartForUpdate,
}
