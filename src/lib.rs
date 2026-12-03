//! Cliptera: a native desktop video clipping application.
//!
//! Layering (dependencies only point downwards):
//!
//! ```text
//! ui              Slint window + bridge (src/ui, ui/*.slint)
//!   ↓
//! app             AppState, Action/Update, AppController
//!   ↓
//! domain          Media, Clip, RenderId/Progress, Playback, LogEvent, Settings
//!   ↑
//! services        ports (traits) the app depends on
//!   ↑
//! infrastructure  ffmpeg, ffprobe, mpv, settings file, logging, PATH lookup
//! ```

pub mod app;
pub mod domain;
pub mod error;
pub mod infrastructure;
pub mod services;
pub mod ui;
pub mod utils;

pub use error::{AppError, AppResult};
