//! Native file dialogs, in the window's language.
//!
//! `rfd` shows the platform dialog (xdg-desktop-portal or zenity on Linux,
//! the system dialog on Windows). Its async API runs the dialog
//! without blocking the Slint event loop, so the window keeps repainting
//! while the dialog is open.

use std::path::{Path, PathBuf};

use rfd::AsyncFileDialog;
use slint::winit_030::WinitWindowAccessor;

use super::i18n::translate;
use crate::domain::media::{AUDIO_EXTENSIONS, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};
use crate::domain::project::{with_extension, EXTENSION};

/// The files a dialog lists: what they are called, and their extensions.
type Kind<'a> = (&'a str, &'a [&'a str]);

const VIDEOS: Kind = ("Video files", VIDEO_EXTENSIONS);
const SOUNDS: Kind = ("Sound files", AUDIO_EXTENSIONS);
const PICTURES: Kind = ("Pictures and GIFs", IMAGE_EXTENSIONS);
const PROJECTS: Kind = ("Cliptera projects", &[EXTENSION]);
const ANY: Kind = ("All files", &["*"]);

/// A dialog called `title` that opens in `folder` and lists `kinds`, the
/// first of them at first.
fn dialog(title: &str, folder: Option<&Path>, kinds: &[Kind]) -> AsyncFileDialog {
    let mut dialog = AsyncFileDialog::new().set_title(translate(title));
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    kinds.iter().fold(dialog, |dialog, (name, extensions)| {
        let extensions: Vec<String> = extensions.iter().map(|e| in_any_case(e)).collect();
        dialog.add_filter(translate(name), &extensions)
    })
}

/// `extension` as a dialog finds it in capitals too, as cameras write it.
/// Linux's tell them from small letters; to Windows they are the same.
fn in_any_case(extension: &str) -> String {
    let letter = |c: char| match c.is_ascii_alphabetic() && cfg!(target_os = "linux") {
        true => format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()),
        false => c.to_string(),
    };
    extension.chars().map(letter).collect()
}

/// `dialog` over the window, where the backend can do that.
fn over(parent: &slint::Window, dialog: AsyncFileDialog) -> AsyncFileDialog {
    match parent.with_winit_window(|window| dialog.clone().set_parent(window)) {
        Some(parented) => parented,
        None => dialog,
    }
}

/// The file chosen. `None` if the dialog was cancelled.
async fn one(parent: &slint::Window, dialog: AsyncFileDialog) -> Option<PathBuf> {
    let picked = over(parent, dialog).pick_file().await;
    picked.map(|handle| handle.path().to_path_buf())
}

/// The files chosen. Empty if the dialog was cancelled.
async fn several(parent: &slint::Window, dialog: AsyncFileDialog) -> Vec<PathBuf> {
    let picked = over(parent, dialog).pick_files().await.unwrap_or_default();
    picked.iter().map(|h| h.path().to_path_buf()).collect()
}

/// Asks the user for one video file.
pub async fn pick_video(parent: &slint::Window, folder: Option<&Path>) -> Option<PathBuf> {
    one(parent, dialog("Open video", folder, &[VIDEOS, ANY])).await
}

/// Asks the user for videos to edit.
pub async fn pick_videos(parent: &slint::Window) -> Vec<PathBuf> {
    pick_media(parent, "Add media").await
}

/// Asks the user for videos to open in Edit.
pub async fn open_videos(parent: &slint::Window) -> Vec<PathBuf> {
    pick_media(parent, "Open a file to edit").await
}

/// Asks the user for videos, pictures or GIFs to put on top of the video.
pub async fn pick_layers(parent: &slint::Window) -> Vec<PathBuf> {
    pick_media(parent, "Put on top of the video").await
}

async fn pick_media(parent: &slint::Window, title: &str) -> Vec<PathBuf> {
    let media = [VIDEO_EXTENSIONS, IMAGE_EXTENSIONS].concat();
    let kinds = [("Videos and pictures", &media[..]), PICTURES, ANY];
    several(parent, dialog(title, None, &kinds)).await
}

/// Asks the user for the videos of a podcast, one for each camera.
pub async fn pick_cameras(parent: &slint::Window, all: bool) -> Vec<PathBuf> {
    if all {
        return several(parent, dialog("Add cameras", None, &[VIDEOS, ANY])).await;
    }
    let picked = one(parent, dialog("Open a podcast", None, &[VIDEOS, ANY])).await;
    picked.into_iter().collect()
}

/// Asks the user for a song, or a video whose sound to use.
pub async fn pick_music(parent: &slint::Window) -> Option<PathBuf> {
    one(parent, dialog("Choose music", None, &[SOUNDS, ANY])).await
}

/// Asks the user for a folder. `None` if the dialog was cancelled.
pub async fn pick_folder(parent: &slint::Window, folder: Option<&Path>) -> Option<PathBuf> {
    let dialog = dialog("Choose output folder", folder, &[]);
    let picked = over(parent, dialog).pick_folder().await;
    picked.map(|handle| handle.path().to_path_buf())
}

/// Asks the user for a saved project.
pub async fn open_project(parent: &slint::Window, folder: Option<&Path>) -> Option<PathBuf> {
    one(parent, dialog("Open project", folder, &[PROJECTS, ANY])).await
}

/// Asks the user where to save the project, as `name` at first. `None` if
/// the dialog was cancelled.
pub async fn save_project(
    parent: &slint::Window,
    folder: Option<&Path>,
    name: &str,
) -> Option<PathBuf> {
    let name = with_extension(Path::new(name));
    let (kind, extensions) = PROJECTS;
    // The plain extension: a dialog may end the name with it.
    let dialog = dialog("Save project as", folder, &[])
        .add_filter(translate(kind), extensions)
        .set_file_name(name.to_string_lossy());
    let picked = over(parent, dialog).save_file().await;
    picked.map(|handle| handle.path().to_path_buf())
}

/// Asks the user where the media `name` is now.
pub async fn find_media(
    parent: &slint::Window,
    folder: Option<&Path>,
    name: &str,
) -> Option<PathBuf> {
    let media = [VIDEO_EXTENSIONS, IMAGE_EXTENSIONS, AUDIO_EXTENSIONS].concat();
    let kinds = [("Videos, pictures and sound", &media[..]), ANY];
    one(parent, dialog(&format!("Find {name}"), folder, &kinds)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Language;
    use crate::ui::i18n;

    #[test]
    fn every_dialog_is_in_arabic() {
        let code = include_str!("dialogs.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or_default();
        let texts = code.split('"').skip(1).step_by(2);
        // What the user reads, and no path or pattern.
        let said = texts.filter(|text| text.starts_with(|c: char| c.is_ascii_uppercase()));
        let said: Vec<String> = said.map(|text| text.replace("{name}", "a.mp4")).collect();
        assert!(said.len() > 12, "{said:?}");
        i18n::set(Language::Arabic);
        let english: Vec<&String> = said.iter().filter(|s| translate(s) == **s).collect();
        i18n::set(Language::English);
        assert!(english.is_empty(), "not in Arabic: {english:#?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_named_in_capitals_is_listed() {
        assert_eq!(in_any_case("mp4"), "[mM][pP]4");
        assert_eq!(in_any_case("m2ts"), "[mM]2[tT][sS]");
        assert_eq!(in_any_case("*"), "*");
    }
}
