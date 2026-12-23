//! The small copy of an online video its pictures along the Clip Range are
//! taken from. Reading them over the network takes up to seconds each, and a
//! drag needs dozens; the copy is there in a few seconds, once.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{preview::LARGEST_COPY, SOCKET_TIMEOUT_SECS};
use crate::infrastructure::process::{self, ProcessSpec};
use crate::infrastructure::session;
use crate::services::playback::{CopySource, Version};
use crate::services::source::{CopyReady, SourceError};
use crate::services::thumbnails::{Footage, SmallCopy};

/// On a slow connection it goes on beside the preview; without it the
/// pictures are read over the network.
const TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub(super) fn failed(error: impl std::fmt::Display) -> SourceError {
    SourceError::Transfer(format!("small copy: {error}"))
}

fn command(tool: &Path, info: &Path, folder: &Path, format: &str) -> ProcessSpec {
    super::program(tool)
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "--no-progress",
            "--quiet",
            "--socket-timeout",
            SOCKET_TIMEOUT_SECS,
            // The preview needs the connection, too.
            "--concurrent-fragments",
            "2",
            "--max-filesize",
        ])
        .arg(LARGEST_COPY.to_string())
        // mpv reads it as it comes.
        .args(["--fixup", "never", "--load-info-json"])
        .arg(info)
        .arg(format!("--format={format}"))
        .arg("-P")
        .arg(folder)
        .args(["-o", "small.%(ext)s"])
}

/// A long video's outline, or else all of the small version.
pub(super) async fn copy(
    tool: &Path,
    from: &CopySource,
    ready: &CopyReady,
) -> Result<(), SourceError> {
    let outline = match &from.pieces {
        Some(pieces) => super::outline::copy(pieces, ready).await,
        None => Err(failed("it doesn't come in pieces")),
    };
    match (outline, &from.whole) {
        (Err(reason), Some(version)) => {
            if from.pieces.is_some() {
                tracing::info!("Copied whole instead: {reason}");
            }
            whole(tool, version).await.map(ready)
        }
        (outline, _) => outline,
    }
}

/// A new folder for a copy, which goes with it.
pub(super) fn folder() -> Result<tempfile::TempDir, SourceError> {
    let cache = crate::infrastructure::online_cache_dir()
        .ok_or_else(|| failed("no folder with enough room"))?;
    session::scratch_in(&cache).map_err(failed)
}

async fn whole(tool: &Path, from: &Version) -> Result<SmallCopy, SourceError> {
    let folder = folder()?;
    let info = folder.path().join("info.json");
    tokio::fs::write(&info, from.info.as_slice())
        .await
        .map_err(failed)?;
    let spec = command(tool, &info, folder.path(), &from.format);
    let output = process::run(&spec, TIMEOUT).await.map_err(failed)?;
    let _ = tokio::fs::remove_file(&info).await;
    if !output.status.success() {
        return Err(failed(output.stderr_text().trim()));
    }
    // One that is too large is left out without an error.
    let path = copied(folder.path()).ok_or_else(|| failed("nothing was copied"))?;
    Ok(SmallCopy::new(Footage::File(path), folder.into()))
}

fn copied(folder: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(folder).ok()?.flatten();
    files.map(|file| file.path()).find(|path| {
        path.file_stem().is_some_and(|stem| stem == "small")
            && std::fs::metadata(path).is_ok_and(|file| file.len() > 0)
    })
}
