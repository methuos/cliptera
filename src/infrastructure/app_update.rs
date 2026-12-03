//! Updates of Cliptera from its GitHub releases: listing them, fetching a
//! Windows installer, and starting it once Cliptera has closed.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use directories::ProjectDirs;
use serde::Deserialize;

use super::managed_tools::{download_checked, https_client};
use crate::domain::feedback::REPOSITORY;
use crate::domain::update::{Installer, Published, PublishedAsset};
use crate::services::background::BoxFuture;
use crate::services::update::{UpdateReporter, Updater};

/// Left in the updates folder while an installer replaces Cliptera.
const INSTALLING: &str = "installing";

/// Where downloaded installers wait: `…/Cliptera/data/updates`.
pub fn updates_dir() -> Option<PathBuf> {
    ProjectDirs::from("app", "Cliptera", "Cliptera").map(|d| d.data_local_dir().join("updates"))
}

pub struct GitHubUpdater {
    dir: PathBuf,
}

impl GitHubUpdater {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl Updater for GitHubUpdater {
    fn releases(&self) -> BoxFuture<Result<Vec<Published>, String>> {
        Box::pin(async {
            tokio::task::spawn_blocking(list_releases)
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
        })
    }

    fn download(
        &self,
        installer: Installer,
        report: UpdateReporter,
    ) -> BoxFuture<Result<PathBuf, String>> {
        let dir = self.dir.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || fetch(&dir, &installer, &report))
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
        })
    }
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn list_releases() -> Result<Vec<Published>, String> {
    let client = https_client(Duration::from_secs(30))?;
    let body = client
        .get(format!(
            "https://api.github.com/repos/{REPOSITORY}/releases?per_page=30"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    parse_releases(&body)
}

fn parse_releases(json: &str) -> Result<Vec<Published>, String> {
    let releases: Vec<GitHubRelease> =
        serde_json::from_str(json).map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    Ok(releases
        .into_iter()
        .map(|release| Published {
            tag: release.tag_name,
            draft: release.draft,
            page: release.html_url,
            assets: release
                .assets
                .into_iter()
                .map(|asset| PublishedAsset {
                    name: asset.name,
                    url: asset.browser_download_url,
                    digest: asset.digest,
                })
                .collect(),
        })
        .collect())
}

fn fetch(dir: &Path, installer: &Installer, report: &UpdateReporter) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let client = https_client(Duration::from_secs(15 * 60))?;
    let destination = dir.join(&installer.name);
    let reported = std::cell::Cell::new(-1i32);
    download_checked(
        &client,
        &installer.url,
        &installer.sha256,
        &destination,
        &|done, total| {
            let fraction = total
                .filter(|total| *total > 0)
                .map(|total| done as f32 / total as f32);
            // Whole percents only: one event per percent at most.
            let percent = fraction.map_or(-1, |f| (f * 100.0) as i32);
            if percent != reported.get() {
                reported.set(percent);
                report.progress(fraction);
            }
        },
    )?;
    Ok(destination)
}

/// Starts `installer` to replace this Cliptera. It runs without questions
/// (`/S`), waits until every Cliptera process has closed (`/UPDATE`) and,
/// with `restart`, starts the new one (`/RESTART`).
pub fn start_installer(installer: &Path, restart: bool) -> Result<(), String> {
    if let Some(dir) = installer.parent() {
        let _ = std::fs::write(dir.join(INSTALLING), b"");
    }
    let mut command = std::process::Command::new(installer);
    command
        .args(["/S", "/UPDATE"])
        .args(restart.then_some("/RESTART"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(drop).map_err(|e| e.to_string())
}

/// Whether an installer was started in the last few minutes: nothing else
/// may hold on to Cliptera's program file meanwhile.
pub fn installing() -> bool {
    updates_dir().is_some_and(|dir| installing_in(&dir, SystemTime::now()))
}

fn installing_in(dir: &Path, now: SystemTime) -> bool {
    std::fs::metadata(dir.join(INSTALLING))
        .and_then(|meta| meta.modified())
        .is_ok_and(|started| {
            now.duration_since(started)
                .is_ok_and(|age| age < Duration::from_secs(10 * 60))
        })
}

/// Removes installers left from earlier updates, one file at a time. A
/// file still in use (the installer that just ran) stays until next time.
pub fn clean_up(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ours =
            name == INSTALLING || (name.starts_with("Cliptera-") && name.ends_with("-setup.exe"));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_release_lists_are_read() {
        let json = r#"[
          {"tag_name":"v0.1.0-beta.2","draft":false,"prerelease":true,
           "html_url":"https://github.com/methuos/cliptera/releases/tag/v0.1.0-beta.2",
           "assets":[{"name":"Cliptera-0.1.0-beta.2-windows-x64-setup.exe",
             "browser_download_url":"https://github.com/methuos/cliptera/releases/download/v0.1.0-beta.2/Cliptera-0.1.0-beta.2-windows-x64-setup.exe",
             "digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","size":9200000}]},
          {"tag_name":"v0.1.0-beta.1","html_url":"https://github.com/methuos/cliptera/releases/tag/v0.1.0-beta.1"}
        ]"#;
        let releases = parse_releases(json).unwrap();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].tag, "v0.1.0-beta.2");
        assert_eq!(
            releases[0].assets[0].digest.as_deref().map(str::len),
            Some(71)
        );
        assert!(releases[1].assets.is_empty());
        let offered = crate::domain::update::newest("0.1.0-beta.1", &releases, true).unwrap();
        assert_eq!(offered.version, "0.1.0-beta.2");
        assert!(parse_releases("{\"message\":\"Not Found\"}").is_err());
    }

    #[test]
    fn only_old_installers_and_the_marker_are_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "Cliptera-0.1.0-beta.1-windows-x64-setup.exe",
            INSTALLING,
            "notes.txt",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let now = SystemTime::now();
        assert!(installing_in(dir.path(), now));
        assert!(!installing_in(
            dir.path(),
            now + Duration::from_secs(11 * 60)
        ));
        clean_up(dir.path());
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, ["notes.txt"]);
        assert!(!installing_in(dir.path(), now));
    }
}
