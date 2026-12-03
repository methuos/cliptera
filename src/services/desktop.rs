//! What the application asks of the desktop it runs on.

use std::path::Path;

/// They return at once; a desktop that can't do it ignores them.
pub trait Desktop {
    /// Shows a file in the file manager.
    fn show_in_folder(&self, path: &Path);
    /// Tells the user something while Cliptera isn't in front.
    fn notify(&self, title: &str, text: &str);
    /// While there is a reason, the computer doesn't go to sleep by itself:
    /// a recording, a download or a graphics card that is put to sleep doesn't
    /// go on where it was.
    fn keep_awake(&self, why: Option<&str>);
    /// Opens a link (`mailto:`, `https:`) in the program the desktop uses for
    /// it.
    fn open_link(&self, link: &str);
}

/// A desktop that does nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDesktop;

impl Desktop for NoDesktop {
    fn show_in_folder(&self, _path: &Path) {}
    fn notify(&self, _title: &str, _text: &str) {}
    fn keep_awake(&self, _why: Option<&str>) {}
    fn open_link(&self, _link: &str) {}
}
