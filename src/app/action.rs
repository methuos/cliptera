//! Actions (inputs) and updates (outputs) of the application controller.
//!
//! The UI never mutates state directly: it translates user input into an
//! [`Action`], hands it to the controller, and re-renders whatever the
//! returned [`Update`] says has changed.

use std::path::PathBuf;

use super::editor::EditAction;
use crate::domain::{
    AutoEditSettings, LogEvent, RenderMode, ThemeMode, Timecode, VideoQuality, WindowSettings,
};
use crate::services::background::ServiceEvent;

use super::state::AppMode;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    SetTheme(ThemeMode),
    /// From the welcome screen; empty removes the name.
    SetUsername(String),
    /// The welcome screen was closed without changing the name.
    SkipUsername,
    SetDefaultRenderMode(RenderMode),
    SetVideoQuality(VideoQuality),
    SetAudioOnly(bool),
    SetVertical(bool),
    /// Re-run external tool discovery.
    RefreshTools,
    SetToolPath(crate::services::tools::ToolKind, Option<PathBuf>),
    /// Stops the recording gracefully and saves it (remux, no re-encode).
    StopRecording,
    /// Discards the running recording only.
    CancelRecording,
    CancelLiveClip,
    /// A log event arrived from the logging infrastructure.
    AppendLog(LogEvent),
    ClearLog,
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
    /// Switch between Clip / Download / Record / 9:16 / Auto Cut / Edit.
    SetMode(AppMode),
    /// The Source URL text changed. Detection is offline and immediate.
    UrlEdited(String),
    /// Inspect the URL currently in the field with yt-dlp.
    ValidateUrl,
    /// Clears the current source and resets mode-specific source state.
    ClearSource,
    /// Download's live link, taken to Record.
    RecordLink,
    /// Reconnects an already validated live source at the current live edge.
    RefreshLive,
    StartDownload,
    StartRecording,
    CancelOnlineOperation,
    /// Selects the streamer webcam/face-cam rectangle from the watched frame.
    SetStudioCrop {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    /// The next longer (`true`) or shorter Studio range.
    StepStudioRange(bool),
    /// Saves the latest live seconds, as long as the Studio range, as a 9:16
    /// composition. The range is taken now, at the playhead.
    SaveStudioClip,
    /// Where rendered clips are saved; `None` means next to the source.
    SetOutputDirectory(Option<PathBuf>),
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
    /// Handle drag; a fraction (0..1) of the active source's duration.
    SetSelectionStartFraction(f32),
    SetSelectionEndFraction(f32),
    /// Typed into the exact-time fields.
    SelectionStartEdited(String),
    SelectionEndEdited(String),
    /// What an exact-time field holds while it is being typed.
    SelectionTyped {
        text: String,
        start: bool,
    },
    /// The keyboard left an exact-time field.
    SelectionFieldLeft {
        start: bool,
    },
    /// Loads an online preview again that failed.
    RetryPreview,
    /// Keyboard `I`: set the selection start to the current playback position.
    MarkSelectionStart,
    /// Keyboard `O`: set the selection end to the current playback position.
    MarkSelectionEnd,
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
    /// Creates the selected clip from a local file or validated online VOD.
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
    /// What the Real words box holds: the subtitles say exactly these words,
    /// timed by the voice. Empty, they say what was heard.
    SetRealText(String),
    CancelAutoEdit,
    InstallSpeech,
    Edit(EditAction),
    DismissNotice,
    /// Shows a saved file in the file manager.
    ShowInFolder(PathBuf),
    /// Opens the beta feedback form in the browser.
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
    /// The window is about to close, like this.
    RememberWindow(WindowSettings),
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
    /// The clip range selection changed.
    Selection,
    /// The active render changed.
    Render,
    /// Auto Cut state.
    Auto,
    /// Edit: anything but the playhead.
    Edit,
    /// Edit: the playhead or export progress.
    EditPosition,
    Notice,
    /// Where an update of Cliptera stands.
    AppUpdate,
    /// The new Cliptera is installed: close the window, asking first about
    /// work that closing would interrupt, so that it starts.
    RestartForUpdate,
    /// One event was appended; `evicted` is true if the oldest was dropped.
    LogAppended {
        evicted: bool,
    },
    LogCleared,
}
