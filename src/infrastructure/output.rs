//! Verify in a private job directory, then publish without replacing files.
use super::{
    ffprobe::{parse_output, Ffprobe},
    process,
};
use crate::domain::media::Rational;
use crate::domain::{Media, Timecode};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub struct OutputWorkspace {
    pub directory: tempfile::TempDir,
}
impl OutputWorkspace {
    pub fn new(parent: &Path) -> Result<Self, String> {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create output folder: {e}"))?;
        Ok(Self {
            directory: tempfile::Builder::new()
                .prefix(".cliptera-job-")
                .tempdir_in(parent)
                .map_err(|e| format!("Cannot write to output folder: {e}"))?,
        })
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }
    pub fn publish(&self, staged: &Path, requested: &Path) -> Result<PathBuf, String> {
        publish(staged, requested)
    }
}

/// Gives a finished file its name, or a free one like it.
pub fn publish(staged: &Path, requested: &Path) -> Result<PathBuf, String> {
    let stem = requested
        .file_stem()
        .ok_or("Output needs a file name")?
        .to_string_lossy();
    let extension = requested.extension().map(|s| s.to_string_lossy());
    for n in 0..10_000 {
        let target = if n == 0 {
            requested.to_path_buf()
        } else {
            let suffix = extension
                .as_ref()
                .map(|s| format!(".{s}"))
                .unwrap_or_default();
            requested.with_file_name(format!("{stem} ({n}){suffix}"))
        };
        // Atomic, no-clobber publication on the same filesystem. Drives
        // without hard links (exFAT, FAT) get the file moved instead.
        match std::fs::hard_link(staged, &target).or_else(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Err(e),
            _ => move_into_place(staged, &target),
        }) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot save {}: {e}", target.display())),
        }
    }
    Err("Too many files with this name; choose a different output name".into())
}
/// Moves `staged` to a name nothing else has. The name is claimed first, so an
/// existing file is never replaced.
fn move_into_place(staged: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(target)?;
    std::fs::rename(staged, target).inspect_err(|_| {
        // Still the empty file just created.
        let _ = std::fs::remove_file(target);
    })
}

/// Encoder options that give the output exactly the source's frame rate. With
/// none FFmpeg guesses, and filters can change its guess.
pub fn keep_rate(source: Option<Rational>) -> Vec<String> {
    source
        .filter(|rate| (1.0..=1000.0).contains(&rate.as_f64()))
        .map(|rate| vec!["-r".to_owned(), rate.ratio()])
        .unwrap_or_default()
}

/// Reads what a (possibly unfinished) capture contains. Unlike [`verify`] a
/// missing container duration is allowed: a recording interrupted by a crash
/// or network loss has no index yet but its packets are still usable.
pub async fn probe(ffprobe: &Path, path: &Path) -> Result<Media, String> {
    if tokio::fs::metadata(path)
        .await
        .map_err(|e| e.to_string())?
        .len()
        == 0
    {
        return Err("No media was captured".into());
    }
    let result = process::run(
        &Ffprobe::new(ffprobe.to_owned()).inspect_command(path),
        Duration::from_secs(30),
    )
    .await
    .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(format!(
            "Captured media is unreadable: {}",
            result.stderr_text()
        ));
    }
    let media = parse_output(&result.stdout, path).map_err(|e| e.to_string())?;
    if !media.has_video() && !media.has_audio() {
        return Err("Captured media contains no video or audio".into());
    }
    Ok(media)
}

pub async fn verify(
    ffprobe: &Path,
    path: &Path,
    expected: Option<Timecode>,
    vertical: bool,
) -> Result<Media, String> {
    if tokio::fs::metadata(path)
        .await
        .map_err(|e| e.to_string())?
        .len()
        == 0
    {
        return Err("The output file is empty".into());
    }
    let result = process::run(
        &Ffprobe::new(ffprobe.to_owned()).inspect_command(path),
        Duration::from_secs(30),
    )
    .await
    .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(format!(
            "Output verification failed: {}",
            result.stderr_text()
        ));
    }
    let media = parse_output(&result.stdout, path).map_err(|e| e.to_string())?;
    let duration = media
        .duration
        .filter(|d| d.as_micros() > 0)
        .ok_or("Output has no readable duration")?;
    if !media.has_video() && !media.has_audio() {
        return Err("Output contains no video or audio".into());
    }
    if let Some(expected) = expected {
        if duration.as_micros().abs_diff(expected.as_micros()) > 1_500_000 {
            return Err(format!(
                "Output duration is {duration}, expected {expected}"
            ));
        }
    }
    if vertical && media.resolution() != Some((1080, 1920)) {
        return Err("Vertical output is not 1080×1920".into());
    }
    Ok(media)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publishing_preserves_existing_files_and_cleans_work() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("clip.mp4");
        std::fs::write(&target, b"original").unwrap();
        let work = OutputWorkspace::new(dir.path()).unwrap();
        let staged = work.path("clip.mp4");
        std::fs::write(&staged, b"new").unwrap();
        let published = work.publish(&staged, &target).unwrap();
        assert_eq!(published.file_name().unwrap(), "clip (1).mp4");
        drop(work);
        assert!(!staged.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
        assert_eq!(std::fs::read(published).unwrap(), b"new");
    }

    #[test]
    fn drives_without_hard_links_never_replace_a_file_either() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged.mp4");
        std::fs::write(&staged, b"new").unwrap();
        let taken = dir.path().join("taken.mp4");
        std::fs::write(&taken, b"original").unwrap();
        let error = move_into_place(&staged, &taken).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&taken).unwrap(), b"original");
        let free = dir.path().join("free.mp4");
        move_into_place(&staged, &free).unwrap();
        assert_eq!(std::fs::read(&free).unwrap(), b"new");
        // A failed move leaves nothing behind under the claimed name.
        assert!(move_into_place(&staged, &dir.path().join("gone.mp4")).is_err());
        assert!(!dir.path().join("gone.mp4").exists());
    }
}
