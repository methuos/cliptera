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
mod frame_textures;
pub mod i18n;
mod loading;
pub mod setup;
pub mod waiting;

pub use bridge::App;
pub use generated::{
    AppModeKind, AppWindow, AutoOptionsView, CropSnapView, DockView, DownloadBoxView, DownloadView,
    EditAssetView, EditChoice, EditClipProps, EditClipView, EditCommand, EditHookView, EditKind,
    EditLayerProps, EditLayerView, EditMomentView, EditMusicView, EditNumber, EditOnTopView,
    EditOverlayView, EditTextProps, EditTextView, EditUi, FontView, LoadingView, Metrics,
    NoticeView, QuitView, SettingsSection, SetupWindow, SourceStateKind, SourceView, StudioCamView,
    StudioDragView, StudioHitView, StudioRectView, SubtitleCheck, SubtitleLineView, Theme,
    ThemeMode, UiState, UpdateStage, UpdateView, WaitWindow,
};

/// The name Linux desktops know Cliptera's windows by (the Wayland app ID,
/// the X11 window class). The dock and the window switcher show the name and
/// icon of the applications-menu entry of the same name, `cliptera.desktop`.
/// A window without it shows as "Unknown" with a blank icon.
pub const APP_ID: &str = "cliptera";

/// Gives Cliptera's windows [`APP_ID`]. Call it after creating the first
/// window and before showing it: Slint drops the name while its platform
/// isn't set up (creating a window sets it up), and a window takes the name
/// when it is shown.
fn name_windows() {
    if let Err(error) = slint::set_xdg_app_id(APP_ID) {
        tracing::warn!("The desktop may not show Cliptera's name and icon: {error}");
    }
}
