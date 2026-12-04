//! Settings persistence port and service.

use std::cell::Cell;
use std::path::PathBuf;

use thiserror::Error;

use crate::domain::Settings;

#[derive(Debug, Error)]
pub enum SettingsStoreError {
    #[error("could not read or write settings at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("settings file {path} is invalid: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not serialize settings: {0}")]
    Serialize(#[source] serde_json::Error),
}

/// Where settings live. Implemented by infrastructure (a JSON file) and by
/// [`MemorySettingsStore`] for tests or when no config directory exists.
pub trait SettingsStore {
    /// Returns `Ok(None)` when nothing has been saved yet.
    fn load(&self) -> Result<Option<Settings>, SettingsStoreError>;
    fn save(&self, settings: &Settings) -> Result<(), SettingsStoreError>;
    /// Human-readable location, shown in the UI and logs.
    fn describe(&self) -> String;
}

/// Loads and saves [`Settings`] through a [`SettingsStore`].
pub struct SettingsService {
    store: Box<dyn SettingsStore>,
    unreadable: Cell<bool>,
}

impl SettingsService {
    pub fn new(store: Box<dyn SettingsStore>) -> Self {
        Self {
            store,
            unreadable: Cell::new(false),
        }
    }

    /// There are saved settings, but they could not be read. Only the user
    /// changing something may replace them.
    pub fn unreadable(&self) -> bool {
        self.unreadable.get()
    }

    /// Loads saved settings, falling back to defaults when none exist or the
    /// file is unreadable. A broken file is reported but never overwritten
    /// until the user changes a setting.
    pub fn load_or_default(&self) -> Settings {
        match self.store.load() {
            Ok(Some(mut settings)) => {
                let outdated = settings.schema_version < Settings::SCHEMA_VERSION;
                settings.migrate();
                tracing::info!(target: "cliptera::settings", "Loaded settings from {}", self.store.describe());
                // Older tool-path UI accepted source URLs. They cannot name
                // executables; ignore them so PATH discovery can work again.
                for (name, path) in [
                    ("FFmpeg", &mut settings.tools.ffmpeg),
                    ("ffprobe", &mut settings.tools.ffprobe),
                    ("yt-dlp", &mut settings.tools.yt_dlp),
                ] {
                    if path.as_ref().is_some_and(|p| {
                        let text = p.to_string_lossy().trim().to_ascii_lowercase();
                        text.starts_with("https:") || text.starts_with("http:")
                    }) {
                        tracing::warn!(target: "cliptera::settings", "Ignoring a URL saved as the {name} executable path; using PATH discovery");
                        *path = None;
                    }
                }
                // What an older version saved and this one doesn't keep (the
                // other pages' choices, the window, what was opened) leaves
                // the file now rather than at the next change.
                if outdated {
                    match self.store.save(&settings) {
                        Ok(()) => {
                            tracing::info!(target: "cliptera::settings", "Settings brought up to date")
                        }
                        Err(err) => {
                            tracing::warn!(target: "cliptera::settings", "Could not bring the settings up to date: {err}")
                        }
                    }
                }
                settings
            }
            Ok(None) => {
                tracing::info!(
                    target: "cliptera::settings",
                    "No saved settings at {}; using defaults",
                    self.store.describe()
                );
                Settings::default()
            }
            Err(err) => {
                self.unreadable.set(true);
                tracing::warn!(target: "cliptera::settings", "{err}; using defaults");
                Settings::default()
            }
        }
    }

    pub fn save(&self, settings: &Settings) -> Result<(), SettingsStoreError> {
        self.store.save(settings)?;
        self.unreadable.set(false);
        Ok(())
    }

    pub fn location(&self) -> String {
        self.store.describe()
    }
}

/// In-memory store. Nothing survives a restart.
#[derive(Debug, Default)]
pub struct MemorySettingsStore {
    saved: std::cell::RefCell<Option<Settings>>,
}

impl MemorySettingsStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SettingsStore for MemorySettingsStore {
    fn load(&self) -> Result<Option<Settings>, SettingsStoreError> {
        Ok(self.saved.borrow().clone())
    }

    fn save(&self, settings: &Settings) -> Result<(), SettingsStoreError> {
        // Like the settings file: the other pages' choices aren't kept.
        *self.saved.borrow_mut() = Some(settings.kept());
        Ok(())
    }

    fn describe(&self) -> String {
        "memory (settings will not persist)".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ThemeMode;

    #[test]
    fn legacy_source_url_is_not_used_as_an_executable_path() {
        let store = MemorySettingsStore::new();
        let mut settings = Settings::default();
        settings.tools.yt_dlp = Some("https://www.twitch.tv/shroud".into());
        settings.tools.ffmpeg = Some("/opt/media tools/ffmpeg".into());
        settings.download.audio_only = true;
        store.save(&settings).unwrap();
        let service = SettingsService::new(Box::new(store));
        let loaded = service.load_or_default();
        assert!(loaded.tools.yt_dlp.is_none());
        assert_eq!(loaded.tools.ffmpeg, settings.tools.ffmpeg);
        assert!(!loaded.download.audio_only, "a page's choice is not kept");
    }

    #[test]
    fn falls_back_to_defaults_then_persists() {
        let service = SettingsService::new(Box::new(MemorySettingsStore::new()));
        assert_eq!(service.load_or_default(), Settings::default());
        let settings = Settings {
            theme: ThemeMode::Light,
            ..Settings::default()
        };
        service.save(&settings).unwrap();
        assert_eq!(service.load_or_default(), settings);
    }
}
