//! Native file dialogs.
//!
//! `rfd` shows the platform dialog (xdg-desktop-portal or zenity on Linux,
//! the system dialog on Windows). Its async API runs the dialog
//! without blocking the Slint event loop, so the window keeps repainting
//! while the dialog is open.

use std::path::{Path, PathBuf};

use slint::winit_030::WinitWindowAccessor;

use crate::domain::media::{AUDIO_EXTENSIONS, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};

/// Asks the user for one video file. `None` if the dialog was cancelled.
pub async fn pick_video(parent: &slint::Window, start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Open video")
        .add_filter("Video files", VIDEO_EXTENSIONS)
        .add_filter("All files", &["*"]);
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    // Parent the dialog to Cliptera's window where the backend exposes it.
    let dialog = match parent.with_winit_window(|window| dialog.clone().set_parent(window)) {
        Some(parented) => parented,
        None => dialog,
    };
    dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

/// Asks the user for videos to edit. Empty if the dialog was cancelled.
pub async fn pick_videos(parent: &slint::Window) -> Vec<PathBuf> {
    pick_media(parent, "Add media").await
}

/// Asks the user for videos, pictures or GIFs to put on top of the video.
pub async fn pick_layers(parent: &slint::Window) -> Vec<PathBuf> {
    pick_media(parent, "Put on top of the video").await
}

async fn pick_media(parent: &slint::Window, title: &str) -> Vec<PathBuf> {
    let media: Vec<&str> = VIDEO_EXTENSIONS
        .iter()
        .chain(IMAGE_EXTENSIONS)
        .copied()
        .collect();
    let dialog = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter("Videos and pictures", &media)
        .add_filter("Pictures and GIFs", IMAGE_EXTENSIONS)
        .add_filter("All files", &["*"]);
    let dialog = match parent.with_winit_window(|window| dialog.clone().set_parent(window)) {
        Some(parented) => parented,
        None => dialog,
    };
    let picked = dialog.pick_files().await.unwrap_or_default();
    picked.iter().map(|h| h.path().to_path_buf()).collect()
}

/// Asks the user for a song, or a video whose sound to use.
pub async fn pick_music(parent: &slint::Window) -> Vec<PathBuf> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Choose music")
        .add_filter("Sound files", AUDIO_EXTENSIONS)
        .add_filter("All files", &["*"]);
    let dialog = match parent.with_winit_window(|window| dialog.clone().set_parent(window)) {
        Some(parented) => parented,
        None => dialog,
    };
    let picked = dialog.pick_file().await;
    picked.iter().map(|h| h.path().to_path_buf()).collect()
}

/// Asks the user for a folder. `None` if the dialog was cancelled.
pub async fn pick_folder(parent: &slint::Window, start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("Choose output folder");
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    let dialog = match parent.with_winit_window(|window| dialog.clone().set_parent(window)) {
        Some(parented) => parented,
        None => dialog,
    };
    dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_path_buf())
}
