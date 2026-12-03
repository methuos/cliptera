//! JSON-file implementation of [`SettingsStore`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

use crate::domain::Settings;
use crate::services::settings::{SettingsStore, SettingsStoreError};
use crate::utils::fs::atomic_write;

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone)]
pub struct JsonSettingsStore {
    path: PathBuf,
}

impl JsonSettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// The platform's per-user config location, e.g.
    /// `~/.config/cliptera/settings.json` on Linux. `None` if the platform
    /// has no home directory.
    pub fn default_location() -> Option<Self> {
        ProjectDirs::from("app", "Cliptera", "Cliptera")
            .map(|dirs| Self::new(dirs.config_dir().join(FILE_NAME)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SettingsStore for JsonSettingsStore {
    fn load(&self) -> Result<Option<Settings>, SettingsStoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(SettingsStoreError::Io {
                    path: self.path.clone(),
                    source,
                })
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|source| SettingsStoreError::Parse {
                path: self.path.clone(),
                source,
            })
    }

    fn save(&self, settings: &Settings) -> Result<(), SettingsStoreError> {
        let mut json =
            serde_json::to_vec_pretty(settings).map_err(SettingsStoreError::Serialize)?;
        json.push(b'\n');
        atomic_write(&self.path, &json).map_err(|source| SettingsStoreError::Io {
            path: self.path.clone(),
            source,
        })
    }

    fn describe(&self) -> String {
        self.path.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::settings::OutputSettings;
    use crate::domain::{RenderMode, ThemeMode};

    #[test]
    fn missing_file_loads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSettingsStore::new(dir.path().join("settings.json"));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSettingsStore::new(dir.path().join("sub/settings.json"));
        let settings = Settings {
            theme: ThemeMode::Dark,
            output: OutputSettings {
                default_mode: RenderMode::Accurate,
                ..OutputSettings::default()
            },
            ..Settings::default()
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load().unwrap(), Some(settings));
    }

    #[test]
    fn corrupt_file_is_a_parse_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, b"{ not json").unwrap();
        let store = JsonSettingsStore::new(path);
        assert!(matches!(
            store.load(),
            Err(SettingsStoreError::Parse { .. })
        ));
    }
}
