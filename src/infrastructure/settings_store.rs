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
    use crate::services::settings::SettingsService;

    #[test]
    fn missing_file_loads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSettingsStore::new(dir.path().join("settings.json"));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn save_then_load_keeps_what_the_settings_page_sets() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonSettingsStore::new(dir.path().join("sub/settings.json"));
        let settings = Settings {
            theme: ThemeMode::Light,
            output: OutputSettings {
                directory: Some("/v".into()),
                default_mode: RenderMode::Accurate,
            },
            ..Settings::default()
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load().unwrap(), Some(settings.kept()));
    }

    #[test]
    fn a_file_from_an_older_version_is_rewritten_once_without_what_isnt_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"schema_version": 3, "theme": "light",
                "window": {"size": [900.0, 600.0]},
                "recent": [{"target": "https://kick.com/a", "title": "A"}]}"#,
        )
        .unwrap();
        let service = SettingsService::new(Box::new(JsonSettingsStore::new(path.clone())));
        let loaded = service.load_or_default();
        assert_eq!(loaded.theme, ThemeMode::Light);
        assert!(loaded.recent.is_empty());
        let written = fs::read_to_string(&path).unwrap();
        assert!(
            !written.contains("window") && !written.contains("kick.com"),
            "{written}"
        );
        assert!(written.contains(&format!("\"schema_version\": {}", Settings::SCHEMA_VERSION)));
        // Up to date now: loading again writes nothing.
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(service.load_or_default(), loaded);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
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
