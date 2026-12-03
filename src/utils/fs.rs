//! Small filesystem helpers.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Writes `contents` to `path` atomically: the data goes to a sibling
/// temporary file which is then renamed over the target, so a crash never
/// leaves a half-written file behind. Parent directories are created.
pub fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    // Each writer owns a unique sibling. A fixed .tmp name lets two app
    // instances truncate or rename the same file during concurrent saves.
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    // Close the temporary file before renaming it. On Windows an open
    // handle can keep a replaced destination pending deletion and make a
    // concurrent replacement fail with AccessDenied/SharingViolation.
    let mut temporary = file.into_temp_path();
    let mut retries = 0;
    loop {
        match temporary.persist(path) {
            Ok(()) => return Ok(()),
            Err(err)
                if cfg!(windows)
                    && matches!(err.error.raw_os_error(), Some(5 | 32 | 33))
                    && retries < 50 =>
            {
                temporary = err.path;
                retries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(err) => return Err(err.error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_writers_never_share_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::thread::scope(|scope| {
            for value in 0..8u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        atomic_write(path, &vec![value; 4096]).unwrap();
                    }
                });
            }
        });
        let data = fs::read(path).unwrap();
        assert_eq!(data.len(), 4096);
        assert!(data.iter().all(|byte| *byte == data[0]));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn writes_and_replaces_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/dir/file.json");
        atomic_write(&path, b"first").unwrap();
        atomic_write(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(!path.with_file_name("file.json.tmp").exists());
    }
}
