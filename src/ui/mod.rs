//! UI layer: the Slint window (compiled from `ui/*.slint` by `build.rs`) and
//! the bridge that connects it to the [`crate::app::AppController`].
//!
//! Nothing in this module runs processes, touches files, or holds domain
//! logic; it translates between Slint types and application types, and
//! shows native dialogs that return a path for the controller to open.

#[allow(clippy::all)]
mod generated {
    slint::include_modules!();
}

mod bridge;
mod convert;
mod dialogs;
pub mod setup;

pub use bridge::App;
pub use generated::{
    AppModeKind, AppWindow, AutoOptionsView, CropSnapView, DockView, EditAssetView, EditChoice,
    EditClipProps, EditClipView, EditCommand, EditKind, EditMusicView, EditNumber, EditOverlayView,
    EditTextProps, EditTextView, EditUi, NoticeView, QuitView, SetupWindow, SubtitleCheck,
    SubtitleLineView, Theme, ThemeMode, UiState, UpdateStage, UpdateView,
};
