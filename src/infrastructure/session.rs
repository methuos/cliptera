//! A session: Cliptera from start to close. Nothing a session leaves behind
//! outlives it, so every start is clean:
//!
//! - Edit's links to its media and the cache of online videos are emptied;
//! - scratch folders in the system's temporary folder are removed;
//! - in the output folders, the folders of downloads, renders and live
//!   clips that a closed Cliptera left are removed. A recording's is left
//!   for the start that saves the recording;
//! - files that older versions kept between sessions are removed.
//!
//! This happens when Cliptera closes, and again at the next start for what
//! a crash left. Several Cliptera windows can run at once: each holds a
//! shared lock on `session.lock`, and only a session that can take it alone
//! clears anything, so one never removes the files of another.
//!
//! Only Cliptera's own files go: those with its names, directly in the
//! folders above. Links are removed, never followed, and nothing is removed
//! on another drive mounted inside one of its folders.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use fs2::FileExt;

/// Begins the names of Cliptera's scratch folders in the temporary folder.
const SCRATCH_PREFIX: &str = ".cliptera-scratch-";
/// A download, render or recording being made in an output folder.
const JOB_PREFIX: &str = ".cliptera-job-";
/// A live clip being copied out of the cache of online videos.
const LIVE_CLIP_PREFIX: &str = ".cliptera-cache-";
/// A recording's folder holds one of these. Its footage is saved at the
/// next start.
const RECORDING: &[&str] = &["recording.json", "recording.mkv"];
/// A folder nothing was written to for this long belongs to no running
/// Cliptera: an older version, which takes no lock, may still be running.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// Deeper than this, a folder isn't one of Cliptera's.
const MAX_DEPTH: usize = 4;
/// Marks, in the state folder, that a session is decoding video on the
/// graphics card. The session's process ID follows; the mark holds the run
/// of the system it was written in (see [`system_run`]).
const DECODING_PREFIX: &str = "decoding-";
const LOCK_FILE: &str = "session.lock";

/// A scratch folder in the system's temporary folder. It is removed when it
/// is dropped or, if Cliptera stops before that, at the next start.
pub fn scratch() -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new().prefix(SCRATCH_PREFIX).tempdir()
}

/// A scratch folder in `parent`, the cache of online videos: for what may be
/// too large for the temporary folder, which is often in memory.
pub fn scratch_in(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(SCRATCH_PREFIX)
        .tempdir_in(parent)
}

/// Where a session's files are.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// Holds the lock and the decoding marks.
    pub state: PathBuf,
    /// Edit's links to the files on its timeline.
    pub edit_media: PathBuf,
    /// Online videos, kept on disk while they play.
    pub online_cache: PathBuf,
    /// Files older versions kept between sessions.
    pub stale: Vec<PathBuf>,
    /// The system's temporary folder.
    pub temp: PathBuf,
    /// Where downloads, renders and recordings are made.
    pub outputs: Vec<PathBuf>,
}

impl Places {
    /// The user's folders, with `output`, the chosen output folder.
    /// `None` without a home folder.
    pub fn for_user(output: Option<&Path>) -> Option<Self> {
        let dirs = directories::ProjectDirs::from("app", "Cliptera", "Cliptera")?;
        let cache = std::env::var_os("CLIPTERA_CACHE_DIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| dirs.cache_dir().to_path_buf(), PathBuf::from);
        let downloads = directories::UserDirs::new()
            .and_then(|user| user.download_dir().map(Path::to_path_buf));
        let mut outputs: Vec<PathBuf> = output.map(Path::to_path_buf).into_iter().collect();
        outputs.extend(downloads.filter(|downloads| !outputs.contains(downloads)));
        Some(Self {
            state: dirs.data_local_dir().to_path_buf(),
            edit_media: dirs.data_local_dir().join("edit_media"),
            online_cache: cache.join("live"),
            // Edit's project, which earlier versions kept between starts.
            stale: vec![dirs.config_dir().join("edit_project.json")],
            temp: std::env::temp_dir(),
            outputs,
        })
    }
}

/// The session that is running: it holds the lock until it ends.
#[derive(Debug)]
pub struct Session {
    places: Places,
    lock: Option<File>,
    decoder_crashed: bool,
}

impl Session {
    /// Starts a session. When no other Cliptera is running, what earlier
    /// sessions left is cleared first.
    pub fn start(places: Places) -> Self {
        let lock = open_lock(&places.state);
        let system = system_run();
        let mut decoder_crashed = false;
        if let Some(file) = &lock {
            if file.try_lock_exclusive().is_ok() {
                decoder_crashed = clear_decoding_marks(&places.state, system.as_deref());
                let removed = clean(&places);
                if removed > 0 {
                    tracing::info!(target: "cliptera::session", "Removed {removed} files an earlier session left");
                }
                let _ = file.unlock();
            } else {
                tracing::info!(target: "cliptera::session", "Another Cliptera is running: its files stay");
            }
            // Waits only while another Cliptera that is starting clears.
            if let Err(error) = file.lock_shared() {
                tracing::warn!(target: "cliptera::session", "The session is not locked: {error}");
            }
        }
        let _ = DECODING_MARK.set(Mark {
            path: places
                .state
                .join(format!("{DECODING_PREFIX}{}", std::process::id())),
            system: system.unwrap_or_default(),
        });
        Self {
            places,
            lock,
            decoder_crashed,
        }
    }

    /// Whether video was being decoded on the graphics card when Cliptera
    /// last stopped without closing while the system kept running: its
    /// decoder may have taken it down.
    pub fn decoder_crashed(&self) -> bool {
        self.decoder_crashed
    }

    /// Ends the session. What it used is cleared, unless another Cliptera
    /// is still running.
    pub fn end(mut self) {
        if let Some(mark) = DECODING_MARK.get() {
            let _ = fs::remove_file(&mark.path);
        }
        let Some(file) = self.lock.take() else {
            return;
        };
        let _ = file.unlock();
        if file.try_lock_exclusive().is_ok() {
            let removed = clean(&self.places);
            tracing::debug!(target: "cliptera::session", "Removed {removed} files the session used");
        }
    }
}

fn open_lock(state: &Path) -> Option<File> {
    let opened = fs::create_dir_all(state).and_then(|()| {
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join(LOCK_FILE))
    });
    opened
        .inspect_err(|error| {
            tracing::warn!(target: "cliptera::session", "No session lock in {}: {error}", state.display());
        })
        .ok()
}

/// Clears what sessions that have ended left behind. How many files went.
fn clean(places: &Places) -> usize {
    for file in &places.stale {
        if remove(file) {
            tracing::info!(target: "cliptera::session", "Removed {}, kept by an older version", file.display());
        }
    }
    let mut removed = 0;
    for folder in [&places.edit_media, &places.online_cache] {
        removed += empty(folder);
    }
    removed += remove_folders(&places.online_cache, SCRATCH_PREFIX, |_| true);
    removed += remove_folders(&places.temp, SCRATCH_PREFIX, idle);
    for output in &places.outputs {
        removed += remove_folders(output, JOB_PREFIX, |job| {
            !RECORDING.iter().any(|name| job.join(name).exists()) && idle(job)
        });
        removed += remove_folders(output, LIVE_CLIP_PREFIX, idle);
    }
    removed
}

/// Removes the files directly in `folder`. How many there were.
fn empty(folder: &Path) -> usize {
    entries(folder)
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()))
        .filter(|entry| remove(&entry.path()))
        .count()
}

/// Removes the folders directly in `parent` whose names begin with
/// `prefix` and that `abandoned` allows. How many files they held.
fn remove_folders(parent: &Path, prefix: &str, abandoned: impl Fn(&Path) -> bool) -> usize {
    entries(parent)
        .into_iter()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|folder| abandoned(folder))
        .map(|folder| remove_tree(&folder))
        .sum()
}

/// Whether nothing in `folder`, or directly in it, has changed for
/// [`IDLE`].
fn idle(folder: &Path) -> bool {
    let changed = |path: &Path| {
        fs::symlink_metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    let newest = entries(folder)
        .iter()
        .filter_map(|entry| changed(&entry.path()))
        .chain(changed(folder))
        .max();
    newest
        .and_then(|newest| SystemTime::now().duration_since(newest).ok())
        .is_some_and(|age| age >= IDLE)
}

/// Removes `folder` and what it holds, on its own drive only. How many
/// files went. A folder that keeps something stays.
fn remove_tree(folder: &Path) -> usize {
    let Ok(meta) = fs::symlink_metadata(folder) else {
        return 0;
    };
    remove_within(folder, device(&meta), 0)
}

/// [`remove_tree`] for a folder `depth` folders down, on `drive`.
fn remove_within(folder: &Path, drive: Option<u64>, depth: usize) -> usize {
    if depth > MAX_DEPTH {
        return 0;
    }
    let mut removed = 0;
    for entry in entries(folder) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        // A link is a file: removing it leaves what it points to.
        if !meta.is_dir() {
            removed += usize::from(remove(&path));
        } else if device(&meta) == drive {
            removed += remove_within(&path, drive, depth + 1);
        }
    }
    if let Err(error) = fs::remove_dir(folder) {
        tracing::debug!(target: "cliptera::session", "{} stays: {error}", folder.display());
    }
    removed
}

/// The drive a file is on, where the system says.
fn device(meta: &fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(meta.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn entries(folder: &Path) -> Vec<fs::DirEntry> {
    fs::read_dir(folder)
        .map(|entries| entries.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// Removes a file or a link. Whether it was there to remove.
fn remove(file: &Path) -> bool {
    match fs::remove_file(file) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::debug!(target: "cliptera::session", "{} stays: {error}", file.display());
            false
        }
    }
}

/// This session's decoding mark.
static DECODING_MARK: OnceLock<Mark> = OnceLock::new();
/// How many of this session's players decode on the graphics card.
static DECODING: Mutex<usize> = Mutex::new(0);

/// A decoding mark: where it goes, and what it holds.
struct Mark {
    path: PathBuf,
    /// The run of the system it is written in.
    system: String,
}

/// A player started (`true`) or stopped decoding video on the graphics
/// card. While any does, the session's mark says so: found at the next
/// start, Cliptera stopped while the card decoded, and may have been taken
/// down by its decoder.
pub fn card_decoding(started: bool) {
    let mut players = DECODING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = *players;
    *players = if started {
        before + 1
    } else {
        before.saturating_sub(1)
    };
    let Some(mark) = DECODING_MARK.get() else {
        return;
    };
    match (before, *players) {
        (0, 1) => {
            if let Err(error) = fs::write(&mark.path, &mark.system) {
                tracing::debug!(target: "cliptera::session", "{}: {error}", mark.path.display());
            }
        }
        (1, 0) => {
            remove(&mark.path);
        }
        _ => {}
    }
}

/// Removes the decoding marks of sessions that have ended. Whether one was
/// written in `system`, this run of the system: that session stopped while
/// the graphics card decoded, and wasn't stopped by a shutdown.
fn clear_decoding_marks(state: &Path, system: Option<&str>) -> bool {
    let mut crashed = false;
    for entry in entries(state) {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(DECODING_PREFIX)
        {
            continue;
        }
        let path = entry.path();
        let written_in = fs::read_to_string(&path).unwrap_or_default();
        if remove(&path) && system.is_some_and(|system| written_in == system) {
            crashed = true;
        }
    }
    crashed
}

/// Which run of the system this is: on Linux from start to shutdown and
/// from login to logout, on Windows from sign-in to sign-out, which every
/// shutdown includes, even with Fast Startup. A mark from another run was
/// left by a shutdown, a power cut or a sign-out, not by a crash. `None`
/// where it can't be told; then nothing is taken for a crash.
fn system_run() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        // Where the system numbers logins.
        let login = fs::read_to_string("/proc/self/sessionid").unwrap_or_default();
        Some(format!("{} {}", boot.trim(), login.trim()))
    }
    #[cfg(windows)]
    {
        windows_sign_in()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

/// The number Windows gave the user's sign-in. Each sign-in gets a new one.
#[cfg(windows)]
fn windows_sign_in() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenStatistics, TOKEN_QUERY, TOKEN_STATISTICS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: the token is used only if it opened, and closed once; the
    // statistics are plain data, zero is valid for each field, and their
    // size is passed along.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut statistics: TOKEN_STATISTICS = std::mem::zeroed();
        let mut length = 0;
        let read = GetTokenInformation(
            token,
            TokenStatistics,
            (&raw mut statistics).cast(),
            std::mem::size_of_val(&statistics) as u32,
            &mut length,
        ) != 0;
        CloseHandle(token);
        let sign_in = statistics.AuthenticationId;
        read.then(|| format!("{:08x}{:08x}", sign_in.HighPart, sign_in.LowPart))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(root: &Path) -> Places {
        Places {
            state: root.join("state"),
            edit_media: root.join("state/edit_media"),
            online_cache: root.join("cache/live"),
            stale: vec![root.join("config/edit_project.json")],
            temp: root.join("temp"),
            outputs: vec![root.join("out")],
        }
    }

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    /// Makes `path`, a file or a folder, look untouched for longer than
    /// [`IDLE`].
    fn age(path: &Path) {
        let old = SystemTime::now() - IDLE - Duration::from_secs(60);
        let mut options = File::options();
        options.read(true);
        // Windows opens a folder only when asked to, and sets dates only
        // through a handle opened to change them.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            options
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        options.open(path).unwrap().set_modified(old).unwrap();
    }

    #[test]
    fn a_start_clears_what_ended_sessions_left_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let places = places(root);
        let left = [
            root.join("config/edit_project.json"),
            root.join("state/edit_media/1.mp4"),
            root.join("cache/live/mpv-cache"),
            root.join("cache/live/.cliptera-scratch-c/small.mp4"),
            root.join("temp/.cliptera-scratch-a/names/names.ass"),
            root.join("out/.cliptera-job-old/video.part"),
            root.join("out/.cliptera-cache-old/cache.mkv"),
        ];
        let kept = [
            root.join("config/settings.json"),
            root.join("temp/someone-else/file"),
            root.join("out/My clip.mp4"),
            root.join("out/.cliptera-job-recording/recording.json"),
            root.join("out/.cliptera-job-recording/part001.mkv"),
            // Still being written to.
            root.join("out/.cliptera-job-new/video.part"),
        ];
        for file in left.iter().chain(&kept) {
            write(file);
        }
        for old in [
            "temp/.cliptera-scratch-a/names/names.ass",
            "temp/.cliptera-scratch-a/names",
            "temp/.cliptera-scratch-a",
            "out/.cliptera-job-old/video.part",
            "out/.cliptera-job-old",
            "out/.cliptera-cache-old/cache.mkv",
            "out/.cliptera-cache-old",
            "out/.cliptera-job-recording/recording.json",
            "out/.cliptera-job-recording/part001.mkv",
            "out/.cliptera-job-recording",
        ] {
            age(&root.join(old));
        }

        let session = Session::start(places);
        for file in &left {
            assert!(!file.exists(), "{} was left", file.display());
        }
        for folder in [
            "cache/live/.cliptera-scratch-c",
            "temp/.cliptera-scratch-a",
            "out/.cliptera-job-old",
            "out/.cliptera-cache-old",
        ] {
            assert!(!root.join(folder).exists(), "{folder} was left");
        }
        for file in &kept {
            assert!(file.exists(), "{} was removed", file.display());
        }
        assert!(!session.decoder_crashed());
        session.end();
    }

    #[test]
    fn nothing_is_cleared_while_another_session_runs() {
        let dir = tempfile::tempdir().unwrap();
        let places = places(dir.path());
        let first = Session::start(places.clone());
        let link = places.edit_media.join("1.mp4");
        write(&link);
        let second = Session::start(places.clone());
        assert!(
            link.exists(),
            "the first session's link went at the second's start"
        );
        second.end();
        assert!(
            link.exists(),
            "the first session's link went at the second's end"
        );
        first.end();
        assert!(!link.exists(), "the last session to end clears");
    }

    #[test]
    fn links_are_removed_without_touching_what_they_point_to() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let precious = root.join("precious/video.mp4");
        write(&precious);
        let scratch = root.join("temp/.cliptera-scratch-b");
        write(&scratch.join("names/names.ass"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.join("precious"), scratch.join("folder")).unwrap();
            symlink(&precious, scratch.join("names/file")).unwrap();
        }
        remove_tree(&scratch);
        assert!(precious.exists());
        assert!(!scratch.exists());
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn a_stop_while_the_card_decoded_is_found_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let places = places(dir.path());
        fs::create_dir_all(&places.state).unwrap();
        let system = system_run().expect("Linux and Windows tell their runs apart");
        assert_eq!(system_run().as_deref(), Some(system.as_str()));
        // A session that stopped without closing while the system kept
        // running.
        fs::write(places.state.join("decoding-4242"), &system).unwrap();
        let session = Session::start(places.clone());
        assert!(session.decoder_crashed());
        session.end();
        assert!(!Session::start(places).decoder_crashed(), "told once");
    }

    #[test]
    fn a_shutdown_while_the_card_decoded_is_no_crash() {
        let dir = tempfile::tempdir().unwrap();
        let places = places(dir.path());
        fs::create_dir_all(&places.state).unwrap();
        // Left by a shutdown or a power cut, and by a mark that holds
        // nothing.
        let marks = [
            places.state.join("decoding-4242"),
            places.state.join("decoding-4343"),
        ];
        fs::write(&marks[0], "an earlier run of the system").unwrap();
        fs::write(&marks[1], "").unwrap();
        let session = Session::start(places.clone());
        assert!(!session.decoder_crashed());
        for mark in &marks {
            assert!(!mark.exists(), "{} was left", mark.display());
        }
        session.end();
    }

    #[test]
    fn scratch_folders_are_named_to_be_found() {
        let scratch = scratch().unwrap();
        let name = scratch.path().file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(SCRATCH_PREFIX), "{name}");
    }
}
