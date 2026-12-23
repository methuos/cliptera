//! Small filesystem helpers.

use std::fs;
use std::io::{self, Write};
#[cfg(any(windows, test))]
use std::path::Component;
use std::path::{Path, PathBuf};

/// Writes `contents` to `path` atomically: the data goes to a sibling
/// temporary file which is then renamed over the target, so a crash never
/// leaves a half-written file behind. Parent directories are created. Only
/// the user can read the file.
pub fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    write(path, contents, false)
}

/// As [`atomic_write`], for a file the user keeps among their own: others can
/// read it as they could the one it replaces, or else as any new file.
pub fn atomic_write_document(path: &Path, contents: &[u8]) -> io::Result<()> {
    write(path, contents, true)
}

/// A new file in `folder`, to be renamed to `path`.
fn sibling(folder: &Path, path: &Path, document: bool) -> io::Result<tempfile::NamedTempFile> {
    #[cfg(unix)]
    if document {
        use std::os::unix::fs::PermissionsExt;
        let any = fs::Permissions::from_mode(0o666);
        // Less than that, as the system takes off what the user wants off.
        let file = tempfile::Builder::new()
            .permissions(any)
            .tempfile_in(folder)?;
        if let Ok(before) = fs::metadata(path) {
            // Some drives know no permissions.
            let _ = file.as_file().set_permissions(before.permissions());
        }
        return Ok(file);
    }
    // Elsewhere a file is as open as its folder.
    let _ = (path, document);
    tempfile::NamedTempFile::new_in(folder)
}

/// `path` as a program can open it that runs in `folder` and reads names in
/// the system's code page, which on Windows has no room for most letters of
/// other languages. Where both are in a folder named in them, such as a
/// Windows user's, it is the way from the one to the other. Else that folder
/// goes by the short name Windows has for it, all ASCII; not every volume has
/// short names. Any other path is given as it is.
pub fn plain_path(path: &Path, folder: &Path) -> PathBuf {
    #[cfg(windows)]
    if !path.as_os_str().is_ascii() {
        return way(folder, path)
            .filter(|way| way.as_os_str().is_ascii())
            .unwrap_or_else(|| by_short_names(path));
    }
    let _ = folder;
    path.to_owned()
}

/// How to get to `path` from `folder`. `None` if it is on another drive.
#[cfg(any(windows, test))]
fn way(folder: &Path, path: &Path) -> Option<PathBuf> {
    let (mut from, mut to) = (folder.components().peekable(), path.components().peekable());
    let mut same = false;
    while to.peek().is_some() && to.peek() == from.peek() {
        same = true;
        from.next();
        to.next();
    }
    same.then(|| from.map(|_| Component::ParentDir).chain(to).collect())
}

#[cfg(windows)]
fn by_short_names(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        let long = plain.join(part);
        match short_name(&long) {
            Some(name) => plain.push(name),
            None => plain = long,
        }
    }
    plain
}

/// The 8.3 name of the file or folder at `path`, if its own isn't ASCII and
/// that is.
#[cfg(windows)]
fn short_name(path: &Path) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    if path.file_name()?.is_ascii() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated string; with no buffer it answers the size
    // needed, NUL included.
    let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: the buffer holds `needed` characters; it answers how many it
    // wrote, NUL left out.
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    buffer.truncate(written as usize);
    let short = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
    let name = short.file_name()?;
    name.is_ascii().then(|| name.to_owned())
}

fn write(path: &Path, contents: &[u8], document: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    // Each writer owns a unique sibling. A fixed .tmp name lets two app
    // instances truncate or rename the same file during concurrent saves.
    let mut file = sibling(parent, path, document)?;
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
    fn a_program_finds_the_way_out_of_a_folder_named_in_other_letters() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("أحمد");
        let (speech, work) = (user.join("Cliptera/speech"), user.join("Temp/.tmp1"));
        fs::create_dir_all(&speech).unwrap();
        fs::create_dir_all(&work).unwrap();
        let model = speech.join("model.bin");
        fs::write(&model, b"model").unwrap();
        assert_eq!(way(&speech, &model).unwrap(), Path::new("model.bin"));
        let there = Path::new("../../Cliptera/speech/model.bin");
        assert_eq!(way(&work, &model).unwrap(), there);
        assert_eq!(way(&work, Path::new("model.bin")), None);

        let opened = |folder: &Path| {
            let plain = plain_path(&model, folder);
            assert_eq!(fs::read(folder.join(&plain)).unwrap(), b"model");
            plain
        };
        let (near, far) = (opened(&work), opened(dir.path()));
        if cfg!(windows) {
            assert_eq!(near, there);
            // By short names, where the volume has them, as by default.
            assert!(far == model || far.as_os_str().is_ascii(), "{far:?}");
        } else {
            assert_eq!((near, far), (model.clone(), model.clone()));
        }
        let ascii = dir.path().ancestors().last().unwrap().join("a");
        assert_eq!(plain_path(&ascii, &work), ascii);
    }

    #[cfg(unix)]
    #[test]
    fn a_document_is_as_open_to_others_as_the_user_has_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let ordinary = dir.path().join("ordinary");
        fs::write(&ordinary, b"").unwrap();
        let document = dir.path().join("document");
        atomic_write_document(&document, b"one").unwrap();
        assert_eq!(mode(&document), mode(&ordinary));
        fs::set_permissions(&document, fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write_document(&document, b"two").unwrap();
        assert_eq!(
            (mode(&document), fs::read(&document).unwrap()),
            (0o640, b"two".to_vec())
        );
        // Settings are nobody else's.
        let private = dir.path().join("settings.json");
        atomic_write(&private, b"{}").unwrap();
        assert_eq!(mode(&private), 0o600);
    }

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
