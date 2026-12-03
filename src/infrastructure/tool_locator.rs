//! Finds executables on disk by searching `PATH`.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::services::tools::ExecutableLocator;

/// Searches a `PATH`-style list of directories.
#[derive(Debug, Clone)]
pub struct PathLocator {
    search_path: Option<OsString>,
}

impl PathLocator {
    /// Uses the process's `PATH` environment variable.
    pub fn from_env() -> Self {
        Self {
            search_path: env::var_os("PATH"),
        }
    }

    /// Uses an explicit search path (useful for tests).
    pub fn with_search_path(search_path: impl Into<OsString>) -> Self {
        Self {
            search_path: Some(search_path.into()),
        }
    }
}

impl ExecutableLocator for PathLocator {
    fn locate(&self, name: &str, explicit: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = explicit {
            return is_executable(path).then(|| path.to_path_buf());
        }
        let search_path = self.search_path.as_ref()?;
        env::split_paths(search_path)
            .flat_map(|dir| candidate_names(name).map(move |file| dir.join(file)))
            .find(|candidate| is_executable(candidate))
    }
}

fn candidate_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let extensions: &[&str] = if cfg!(windows) { &[".exe", ""] } else { &[""] };
    extensions.iter().map(move |ext| format!("{name}{ext}"))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn finds_executables_in_search_path() {
        let empty = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        make_executable(&bin.path().join("ffprobe"));
        std::fs::write(bin.path().join("ffmpeg"), b"not executable").unwrap();

        let search = env::join_paths([empty.path(), bin.path()]).unwrap();
        let locator = PathLocator::with_search_path(search);
        assert_eq!(
            locator.locate("ffprobe", None),
            Some(bin.path().join("ffprobe"))
        );
        assert_eq!(locator.locate("ffmpeg", None), None);
        assert_eq!(locator.locate("mpv", None), None);
    }

    #[test]
    fn missing_explicit_path_is_not_found() {
        let locator = PathLocator::with_search_path("");
        assert_eq!(
            locator.locate("ffmpeg", Some(Path::new("/definitely/not/here/ffmpeg"))),
            None
        );
    }
}
