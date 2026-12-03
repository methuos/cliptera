//! Top-level application error.
//!
//! Each layer defines its own precise error type (e.g.
//! [`crate::domain::time::RangeError`], [`SettingsStoreError`]);
//! [`AppError`] wraps them at the application boundary.

use thiserror::Error;

use crate::domain::time::{RangeError, TimecodeError};
use crate::infrastructure::logging::LoggingInitError;
use crate::services::media::{MediaLoadError, ProbeError};
use crate::services::playback::PlaybackError;
use crate::services::render::RenderError;
use crate::services::settings::SettingsStoreError;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Timecode(#[from] TimecodeError),
    #[error(transparent)]
    Range(#[from] RangeError),
    #[error(transparent)]
    Settings(#[from] SettingsStoreError),
    #[error(transparent)]
    Probe(#[from] ProbeError),
    #[error(transparent)]
    MediaLoad(#[from] MediaLoadError),
    #[error(transparent)]
    Playback(#[from] PlaybackError),
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Logging(#[from] LoggingInitError),
    #[error("could not start the background runtime: {0}")]
    Runtime(String),
    #[error("media tool setup failed: {0}")]
    ToolSetup(String),
    #[error("user interface error: {0}")]
    Ui(String),
}

pub type AppResult<T> = Result<T, AppError>;
