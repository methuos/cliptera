//! Private, package-manager-backed media tools. No system packages are changed.
//! A shared lock lives as long as the app; updates require exclusive access.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use directories::ProjectDirs;
use fs2::FileExt;
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::process::{ProcessGroup, ProcessSpec};

const DAY: u64 = 24 * 60 * 60;
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

pub struct ManagedTools {
    // Prevent another process replacing libraries while this app uses them.
    _lock: File,
    pub bin_dirs: Vec<PathBuf>,
    pub library: PathBuf,
    /// A daily update is due but was deferred so it does not slow startup.
    /// Run [`spawn_background_update`] once the app no longer needs the tools.
    pub update_due: bool,
}

impl ManagedTools {
    /// Runs Cliptera in a process of its own that has the tools, and waits
    /// for it to end: whether it ended well. `None` in that process.
    pub fn launch_with_runtime(&self) -> Result<Option<bool>, String> {
        if std::env::var_os("CLIPTERA_MANAGED_CHILD").as_deref() == Some(self.library.as_os_str()) {
            return Ok(None);
        }
        self.start(false)?.wait().map(Some)
    }

    /// Starts Cliptera in a process of its own that has the tools. With
    /// `tell_shown`, [`Started::shown`] tells when its window is shown.
    pub fn start(&self, tell_shown: bool) -> Result<Started, String> {
        // The loader must see the managed libraries before Slint/system GUI
        // dependencies are mapped. The parent keeps the runtime read-locked.
        let mut command =
            std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command.args(std::env::args_os().skip(1));
        runtime_environment(&mut command, &self.bin_dirs, &self.library)?;
        command.env("CLIPTERA_MANAGED_CHILD", &self.library);
        let started = spawn(&mut command, tell_shown)?;
        super::signals::forward_to(started.child.id());
        Ok(started)
    }

    /// Call before creating threads or loading libmpv.
    pub fn activate(&self) -> Result<(), String> {
        let mut dirs = self.bin_dirs.clone();
        dirs.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        std::env::set_var(
            "PATH",
            std::env::join_paths(dirs).map_err(|e| e.to_string())?,
        );
        std::env::set_var("CLIPTERA_MPV_LIBRARY", &self.library);
        Ok(())
    }
}

/// Names a file that the Cliptera [`ManagedTools::start`] started removes
/// once its window is shown, for the window shown until then to go.
const SHOWN_SIGNAL: &str = "CLIPTERA_SHOWN_SIGNAL";

/// A Cliptera started with the media tools.
pub struct Started {
    child: std::process::Child,
    /// There until its window is shown.
    signal: Option<tempfile::TempPath>,
}

impl Started {
    /// Whether its window is shown, or never will be: it has ended.
    pub fn shown(&mut self) -> bool {
        self.signal.as_ref().is_none_or(|file| !file.exists()) || self.ended()
    }

    /// Whether it has ended.
    pub fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits for it to end: whether it ended well.
    pub fn wait(mut self) -> Result<bool, String> {
        self.child
            .wait()
            .map(|status| status.success())
            .map_err(|e| e.to_string())
    }
}

fn spawn(command: &mut std::process::Command, tell_shown: bool) -> Result<Started, String> {
    let signal = if tell_shown {
        let file = tempfile::Builder::new()
            .prefix("cliptera-opening-")
            .tempfile()
            .map_err(|e| e.to_string())?
            .into_temp_path();
        command.env(SHOWN_SIGNAL, file.as_os_str());
        Some(file)
    } else {
        command.env_remove(SHOWN_SIGNAL);
        None
    };
    let child = command.spawn().map_err(|e| e.to_string())?;
    Ok(Started { child, signal })
}

/// In a Cliptera that [`ManagedTools::start`] started to tell when its
/// window is shown: what to call then.
pub fn shown_signal() -> Option<impl FnOnce()> {
    let file = std::env::var_os(SHOWN_SIGNAL)?;
    Some(move || {
        if let Err(error) = fs::remove_file(&file) {
            tracing::warn!("Could not tell that the window is shown: {error}");
        }
    })
}

/// Whether the media tools have been installed, as far as can be told at once.
pub fn installed() -> bool {
    tools_root().is_ok_and(|root| root.join("checked-at").is_file() && layout(&root).is_ok())
}

/// Makes the private media tools available.
///
/// A missing or broken runtime is installed before the app starts (it cannot
/// run without it). A *routine* daily update of a working runtime is not done
/// here when `defer_due_update` is set: solving and downloading packages is
/// CPU and network heavy, and the app should open immediately. The caller
/// then runs [`spawn_background_update`] after the app exits.
///
/// While another process installs or updates the tools, it waits for that
/// to end; [`prepare_unless_busy`] doesn't.
pub fn prepare(force: bool, defer_due_update: bool) -> Result<ManagedTools, String> {
    prepare_in(&tools_root()?, force, defer_due_update, true)?
        .ok_or_else(|| "The media tools are being updated".to_owned())
}

/// As [`prepare`] with a due update put off, but `None` at once where that
/// would wait for another process installing or updating the tools: most
/// often the Cliptera closed a moment ago, updating them.
pub fn prepare_unless_busy() -> Result<Option<ManagedTools>, String> {
    prepare_in(&tools_root()?, false, true, false)
}

/// [`prepare`] in `root`, waiting for another process installing or
/// updating the tools only if `wait`; `None` where it would.
fn prepare_in(
    root: &Path,
    force: bool,
    defer_due_update: bool,
    wait: bool,
) -> Result<Option<ManagedTools>, String> {
    let platform = platform(std::env::consts::OS, std::env::consts::ARCH)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("runtime.lock"))
        .map_err(|e| e.to_string())?;
    let exclusive = match lock.try_lock_exclusive() {
        Ok(()) => true,
        Err(e) if contended(&e) => {
            // A running instance uses these tools, or another process
            // installs or updates them: that one holds them on its own.
            match FileExt::try_lock_shared(&lock) {
                Ok(()) => {}
                Err(e) if !contended(&e) => return Err(e.to_string()),
                Err(_) if !wait => return Ok(None),
                Err(_) => FileExt::lock_shared(&lock).map_err(|e| e.to_string())?,
            }
            false
        }
        Err(e) => return Err(e.to_string()),
    };
    let mut deferred = false;
    if exclusive {
        let stamp = fs::read_to_string(root.join("checked-at"))
            .ok()
            .and_then(|s| s.parse().ok());
        let installed = stamp.is_some() && layout(root).is_ok();
        let due = update_due(stamp, now());
        if !force && installed && due && defer_due_update {
            tracing::info!("Media tool update check deferred until Cliptera closes");
            deferred = true;
        } else if force || layout(root).is_err() || due {
            tracing::info!(
                "Preparing Cliptera's media tools; the first download may take several minutes"
            );
            let had_runtime = stamp.is_some() && layout(root).is_ok();
            let env = root.join("env");
            let result = install(root, platform, force || !had_runtime).or_else(|error| {
                if had_runtime || !env.exists() {
                    return Err(error);
                }
                // What an interrupted setup left can't always be continued.
                tracing::warn!("Starting the tool setup over: {error}");
                fs::remove_dir_all(&env).map_err(|e| e.to_string())?;
                install(root, platform, true)
            });
            if let Err(error) = result {
                if force || !had_runtime {
                    return Err(error);
                }
                // Never label a partially installed/broken runtime as usable.
                verify_in_child(root)?;
                tracing::warn!("Tool update unavailable; keeping installed tools: {error}");
            }
            crate::utils::fs::atomic_write(&root.join("checked-at"), now().to_string().as_bytes())
                .map_err(|e| e.to_string())?;
        }
        FileExt::unlock(&lock).map_err(|e| e.to_string())?;
        FileExt::lock_shared(&lock).map_err(|e| e.to_string())?;
    } else if force {
        return Err("Close other Cliptera instances before updating tools".into());
    }
    let (bin_dirs, library) = layout(root)?;
    Ok(Some(ManagedTools {
        _lock: lock,
        bin_dirs,
        library,
        update_due: deferred,
    }))
}

/// Whether locking failed only because another process holds the lock.
fn contended(error: &std::io::Error) -> bool {
    error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

pub(crate) fn tools_root() -> Result<PathBuf, String> {
    std::env::var_os("CLIPTERA_TOOLS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            ProjectDirs::from("app", "Cliptera", "Cliptera")
                .map(|d| d.data_local_dir().join("tools"))
        })
        .ok_or_else(|| "Cannot locate the per-user data folder".to_owned())
}

/// Starts `cliptera --background-tool-update` as a detached, low-priority
/// process and returns immediately. Call it after dropping [`ManagedTools`]
/// (its shared lock would block the update). Output goes to
/// `tools/background-update.log`.
pub fn spawn_background_update() -> Result<(), String> {
    let root = tools_root()?;
    let log = File::create(root.join("background-update.log")).map_err(|e| e.to_string())?;
    let mut command =
        std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("--background-tool-update")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only async-signal-safe libc calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                // New session: survives the terminal/launcher closing; lowest
                // CPU priority so it never competes with the desktop.
                libc::setsid();
                libc::nice(19);
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const IDLE_PRIORITY_CLASS: u32 = 0x0000_0040;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(DETACHED_PROCESS | IDLE_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Entry point of `--background-tool-update`: updates only if no Cliptera
/// instance holds the runtime, and never disturbs a running instance.
pub fn run_background_update() -> Result<(), String> {
    let platform = platform(std::env::consts::OS, std::env::consts::ARCH)?;
    let root = tools_root()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("runtime.lock"))
        .map_err(|e| e.to_string())?;
    if lock.try_lock_exclusive().is_err() {
        // Another instance started meanwhile; the next launch retries.
        return Ok(());
    }
    let stamp = fs::read_to_string(root.join("checked-at"))
        .ok()
        .and_then(|s| s.parse().ok());
    if !update_due(stamp, now()) {
        return Ok(());
    }
    match install(&root, platform, layout(&root).is_err()) {
        Ok(()) => {}
        Err(error) => {
            // Keep the working runtime; only a verified one is ever used.
            verify_in_child(&root)?;
            tracing::warn!("Tool update unavailable; keeping installed tools: {error}");
        }
    }
    crate::utils::fs::atomic_write(&root.join("checked-at"), now().to_string().as_bytes())
        .map_err(|e| e.to_string())
}

fn platform(os: &str, arch: &str) -> Result<&'static str, String> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("linux-64"),
        ("linux", "aarch64") => Ok("linux-aarch64"),
        ("windows", "x86_64") => Ok("win-64"),
        _ => Err(format!(
            "Automatic tools are not available for {os}/{arch}; use system tools"
        )),
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn update_due(stamp: Option<u64>, now: u64) -> bool {
    stamp.is_none_or(|stamp| now < stamp || now.saturating_sub(stamp) >= DAY)
}

#[derive(Deserialize)]
struct Release {
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}
fn release(client: &Client, repo: &str) -> Result<Release, String> {
    let mut request = client
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .timeout(Duration::from_secs(20));
    // Anonymous requests share a small hourly allowance per address, which
    // CI machines use up. Only sent to the GitHub API, and only when set.
    if let Some(token) = std::env::var("CLIPTERA_GITHUB_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
    {
        request = request.bearer_auth(token);
    }
    request
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| e.to_string())
}
fn download(client: &Client, asset: &Asset, destination: &Path) -> Result<(), String> {
    let hash = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Release asset has no valid SHA-256 digest")?;
    if !asset
        .browser_download_url
        .starts_with("https://github.com/")
    {
        return Err("Release asset is not hosted on the approved HTTPS origin".into());
    }
    download_verified(client, &asset.browser_download_url, hash, destination)
}

fn download_verified(
    client: &Client,
    url: &str,
    hash: &str,
    destination: &Path,
) -> Result<(), String> {
    download_checked(client, url, hash, destination, &|_, _| {})
}

/// Downloads `url` to `destination` unless a file with the SHA-256 `hash` is
/// already there. Nothing is kept unless the whole download matches `hash`.
/// `progress` hears the bytes received so far and, if known, the total.
pub(crate) fn download_checked(
    client: &Client,
    url: &str,
    hash: &str,
    destination: &Path,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<(), String> {
    if let Ok(mut installed) = File::open(destination) {
        let mut digest = Sha256::new();
        std::io::copy(&mut installed, &mut digest).map_err(|e| e.to_string())?;
        if format!("{:x}", digest.finalize()) == hash.to_ascii_lowercase() {
            return Ok(());
        }
    }
    let response = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let size = response.content_length();
    let mut response = response.take(MAX_DOWNLOAD + 1);
    let mut file = tempfile::NamedTempFile::new_in(destination.parent().ok_or("Missing parent")?)
        .map_err(|e| e.to_string())?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = response.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_DOWNLOAD {
            return Err("Download exceeds the size limit".into());
        }
        digest.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        progress(total, size);
    }
    if format!("{:x}", digest.finalize()) != hash.to_ascii_lowercase() {
        return Err("Download failed SHA-256 verification".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(destination).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn https_client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .user_agent("Cliptera media runtime")
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .https_only(true)
        .build()
        .map_err(|e| e.to_string())
}

/// A big file whose content is compiled into the app.
pub(crate) struct BigFile<'a> {
    pub url: &'a str,
    pub sha256: &'a str,
    pub size: u64,
}

/// What a step that was asked to stop answers.
pub(crate) const STOPPED: &str = "Cancelled";

/// Downloads a big file, going on where an earlier attempt stopped. `progress`
/// receives the share that is there and answers whether to go on.
pub(crate) fn download_big(
    file: &BigFile,
    destination: &Path,
    progress: &dyn Fn(f64) -> bool,
) -> Result<(), String> {
    if is_file_with(destination, file) {
        return Ok(());
    }
    // For every single read, not for the whole file.
    let client = https_client(Duration::from_secs(60))?;
    download_with(&client, Duration::from_secs(2), file, destination, progress)
}

fn download_with(
    client: &Client,
    pause: Duration,
    file: &BigFile,
    destination: &Path,
    progress: &dyn Fn(f64) -> bool,
) -> Result<(), String> {
    const ATTEMPTS: u32 = 8;
    let mut name = destination.as_os_str().to_owned();
    name.push(".part");
    let part = PathBuf::from(name);
    let mut problem = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tracing::warn!("The download was interrupted: {problem}");
            std::thread::sleep(pause * attempt.min(5));
        }
        match fetch_rest(client, file, &part, progress) {
            Ok(()) if is_file_with(&part, file) => {
                return fs::rename(&part, destination).map_err(|e| e.to_string());
            }
            Ok(()) => {
                fs::remove_file(&part).map_err(|e| e.to_string())?;
                problem = "the file arrived damaged".into();
            }
            Err(error) if error == STOPPED => return Err(error),
            Err(error) => problem = error,
        }
    }
    Err(format!("The download failed: {problem}"))
}

fn fetch_rest(
    client: &Client,
    file: &BigFile,
    part: &Path,
    progress: &dyn Fn(f64) -> bool,
) -> Result<(), String> {
    let mut have = fs::metadata(part).map_or(0, |m| m.len());
    if have > file.size {
        have = 0;
    }
    if have < file.size {
        let mut response = client
            .get(file.url)
            .header("Range", format!("bytes={have}-"))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        let mut out = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(part)
            .map_err(|e| e.to_string())?;
        // A server that doesn't continue sends everything.
        if response.status().as_u16() != 206 {
            have = 0;
        }
        out.set_len(have).map_err(|e| e.to_string())?;
        std::io::Seek::seek(&mut out, std::io::SeekFrom::End(0)).map_err(|e| e.to_string())?;
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let n = response.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            have += n as u64;
            if have > file.size {
                return Err("the file is larger than expected".into());
            }
            out.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            if !progress(have as f64 / file.size as f64) {
                return Err(STOPPED.into());
            }
        }
        out.sync_all().map_err(|e| e.to_string())?;
    }
    if have < file.size {
        return Err("the connection was lost".into());
    }
    Ok(())
}

fn is_file_with(path: &Path, expected: &BigFile) -> bool {
    if fs::metadata(path).map_or(0, |m| m.len()) != expected.size {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).is_ok()
        && format!("{:x}", digest.finalize()) == expected.sha256
}

/// Creates or updates a private environment holding one conda-forge package,
/// separate from the media runtime the app has loaded. Only with `card` it may
/// be a build for NVIDIA graphics cards.
/// `progress` receives how many bytes were downloaded so far and answers
/// whether to go on.
pub(crate) fn create_environment(
    env: &Path,
    package: &str,
    card: bool,
    progress: &dyn Fn(u64) -> bool,
) -> Result<(), String> {
    let platform = platform(std::env::consts::OS, std::env::consts::ARCH)?;
    let root = tools_root()?;
    let client = https_client(Duration::from_secs(180))?;
    let manager = package_manager(&client, &root, platform)?;
    let downloads = root.join("cache/pkgs");
    let before = archives_size(&downloads);
    let run = |verb: &str| {
        let spec = ProcessSpec::new(&manager)
            .args(["--no-rc", "--root-prefix"])
            .arg(root.join("cache"))
            .arg(verb)
            .args(["--yes", "--prefix"])
            .arg(env)
            .args(["--override-channels", "--channel", "conda-forge"])
            .args(["--strict-channel-priority", package]);
        let mut command = spec.to_command();
        if !card {
            // Without this a machine with an NVIDIA driver gets gigabytes of CUDA.
            command.env("CONDA_OVERRIDE_CUDA", "");
        }
        run_command_while(&mut command, Duration::from_secs(4 * 60 * 60), &|| {
            progress(archives_size(&downloads).saturating_sub(before))
        })
    };
    let verb = environment_verb(env);
    if verb == "create" && env.exists() {
        // Not an environment: nothing in it can be used.
        fs::remove_dir_all(env).map_err(|e| e.to_string())?;
    }
    match run(verb) {
        Err(error) if verb == "install" && error != STOPPED => {
            // What a cancelled setup left can't always be finished: the
            // packages already downloaded are kept in the cache.
            tracing::warn!("Setting up {} again: {error}", env.display());
            fs::remove_dir_all(env).map_err(|e| e.to_string())?;
            run("create")
        }
        result => result,
    }
}

/// A setup that was stopped leaves an environment with nothing or only part
/// of its package in it. `update` refuses a package that isn't there yet;
/// `install` adds what is missing and leaves what is complete.
fn environment_verb(env: &Path) -> &'static str {
    if env.join("conda-meta").is_dir() {
        "install"
    } else {
        "create"
    }
}

/// How much there is of downloaded packages, unpacked copies aside. They lie
/// in folders named after where they come from
/// (`https/conda.anaconda.org/conda-forge/linux-64/x.conda`), each unpacked
/// one in a folder with `info` in it.
fn archives_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut size = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            size += meta.len();
        } else if meta.is_dir() && !entry.path().join("info").is_dir() {
            size += archives_size(&entry.path());
        }
    }
    size
}

fn package_manager(client: &Client, root: &Path, platform: &str) -> Result<PathBuf, String> {
    let manager = root.join(if cfg!(windows) {
        "micromamba.exe"
    } else {
        "micromamba"
    });
    let name = format!(
        "micromamba-{platform}{}",
        if cfg!(windows) { ".exe" } else { "" }
    );
    let release = release(client, "mamba-org/micromamba-releases")?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == name)
        .ok_or("No installer for this platform")?;
    download(client, asset, &manager)?;
    Ok(manager)
}

/// Installs the media tools, or updates them. With `full`, as when they are
/// set up, mended or updated on request, everything is fetched again where
/// there is anything newer. Otherwise, in the daily update of tools that
/// work, conda-forge's packages are updated only once there is a newer
/// yt-dlp, the one that has to keep up with the sites, and the big Windows
/// builds of FFmpeg and libmpv are kept for 30 days: most days there is
/// nothing to do, which takes a second or two.
fn install(root: &Path, platform: &str, full: bool) -> Result<(), String> {
    // Each step is logged: the Windows installer shows these lines while it
    // waits, and a terminal shows where a slow setup is.
    let client = https_client(Duration::from_secs(180))?;
    let env = root.join("env");
    let existing = env.join("conda-meta/history").exists();
    let mut changed = false;
    if full || !existing || newer_yt_dlp(&client, &env) {
        tracing::info!("Media tools: getting the package manager");
        let manager = package_manager(&client, root, platform)?;
        tracing::info!(
            "Media tools: {} {} from conda-forge (several minutes)",
            if existing { "updating" } else { "installing" },
            if cfg!(windows) {
                "yt-dlp"
            } else {
                "FFmpeg and yt-dlp"
            }
        );
        let mut spec = ProcessSpec::new(&manager)
            .args(["--no-rc", "--root-prefix"])
            .arg(root.join("cache"))
            .arg(if existing { "update" } else { "create" })
            .args(["--yes", "--prefix"])
            .arg(&env)
            .args([
                "--override-channels",
                "--channel",
                "conda-forge",
                "--strict-channel-priority",
                "yt-dlp",
            ]);
        // conda-forge's Windows FFmpeg has no libass; FFmpeg comes from
        // `install_windows_ffmpeg` there. libmpv needs vulkan-1.dll, which
        // only some graphics drivers install.
        spec = if cfg!(windows) {
            spec.args(["7zip", "libvulkan-loader"])
        } else {
            spec.args(["ffmpeg[build=gpl*]", "mpv"])
        };
        run(&spec, Duration::from_secs(15 * 60))?;
        changed = true;
    }
    #[cfg(windows)]
    {
        changed |= install_windows_ffmpeg(&client, root, full)?;
        changed |= install_windows_mpv(&client, root, full)?;
    }
    if !changed && !full {
        tracing::info!("Media tools: nothing to update");
        return Ok(());
    }
    tracing::info!("Media tools: checking FFmpeg, ffprobe, yt-dlp and mpv");
    let (bins, library) = layout(root)?;
    for (name, args) in [
        ("ffmpeg", "-version"),
        ("ffprobe", "-version"),
        ("yt-dlp", "--version"),
    ] {
        let executable = find_executable(&bins, name).ok_or_else(|| format!("Missing {name}"))?;
        let mut command = ProcessSpec::new(executable).arg(args).to_command();
        runtime_environment(&mut command, &bins, &library)?;
        run_command(&mut command, Duration::from_secs(30))?;
    }
    draws_subtitles(&bins, &library)?;
    verify_in_child(root)?;
    tracing::info!("Cliptera media tools are installed and verified");
    Ok(())
}

/// Whether conda-forge may have a newer yt-dlp than the one in `env`. Asking
/// takes a second; updating to find out took about ten.
fn newer_yt_dlp(client: &Client, env: &Path) -> bool {
    let Some(installed) = installed_version(env, "yt-dlp") else {
        return true;
    };
    match newest_version(client, "yt-dlp") {
        Ok(newest) if newest == installed => {
            tracing::info!("Media tools: yt-dlp {installed} is the newest");
            false
        }
        Ok(newest) => {
            tracing::info!("Media tools: yt-dlp {newest} is out, {installed} is installed");
            true
        }
        Err(error) => {
            tracing::warn!("Could not ask conda-forge for the newest yt-dlp: {error}");
            true
        }
    }
}

/// The version of `package` installed in `env`, as its record in
/// `conda-meta` is named: `yt-dlp-2026.12.6-pyh5ded981_0.json`.
fn installed_version(env: &Path, package: &str) -> Option<String> {
    fs::read_dir(env.join("conda-meta"))
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let rest = name.strip_prefix(package)?.strip_prefix('-')?;
            let (version, _build) = rest.strip_suffix(".json")?.rsplit_once('-')?;
            // Not another package named like it: yt-dlp-ejs-0.9.0-….
            (!version.contains('-')).then(|| version.to_owned())
        })
}

/// The newest version of `package` on conda-forge.
fn newest_version(client: &Client, package: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Package {
        latest_version: String,
    }
    client
        .get(format!(
            "https://api.anaconda.org/package/conda-forge/{package}"
        ))
        .timeout(Duration::from_secs(30))
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.json::<Package>())
        .map(|package| package.latest_version)
        .map_err(|e| e.to_string())
}

/// Subtitles, Edit texts and Studio names are drawn by FFmpeg's `ass` filter.
fn draws_subtitles(bins: &[PathBuf], library: &Path) -> Result<(), String> {
    let ffmpeg = find_executable(bins, "ffmpeg").ok_or("Missing ffmpeg")?;
    let mut command = ProcessSpec::new(ffmpeg)
        .args(["-hide_banner", "-filters"])
        .to_command();
    runtime_environment(&mut command, bins, library)?;
    let output = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if has_filter(&String::from_utf8_lossy(&output.stdout), "ass") {
        Ok(())
    } else {
        Err("This FFmpeg cannot draw subtitles (it was built without libass)".into())
    }
}

/// Whether `ffmpeg -filters` lists `name`: ` .. ass   V->V   Render ASS…`.
fn has_filter(listing: &str, name: &str) -> bool {
    listing
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(name))
}

/// Takes out of `command`'s environment what [`ManagedTools::launch_with_runtime`]
/// and [`ManagedTools::activate`] added to this process's, so that the
/// program starts as it would from the desktop: the new Cliptera after an
/// update. It then sets up the tools itself.
pub(crate) fn without_runtime(command: &mut std::process::Command) {
    command.env_remove("CLIPTERA_MANAGED_CHILD");
    command.env_remove(SHOWN_SIGNAL);
    let Ok(root) = tools_root() else {
        return;
    };
    for key in ["PATH", "LD_LIBRARY_PATH", "CLIPTERA_MPV_LIBRARY"] {
        if let Some(value) = std::env::var_os(key) {
            match outside(&value, &root) {
                Some(kept) => command.env(key, kept),
                None => command.env_remove(key),
            };
        }
    }
}

/// The paths of `list` that aren't inside `root`, or `None` if none is.
fn outside(list: &std::ffi::OsStr, root: &Path) -> Option<std::ffi::OsString> {
    let kept: Vec<PathBuf> = std::env::split_paths(list)
        .filter(|path| !path.starts_with(root))
        .collect();
    if kept.is_empty() {
        return None;
    }
    std::env::join_paths(kept).ok()
}

fn runtime_environment(
    command: &mut std::process::Command,
    bins: &[PathBuf],
    library: &Path,
) -> Result<(), String> {
    let dirs = bins
        .iter()
        .cloned()
        .chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ))
        .collect::<Vec<_>>();
    command.env(
        "PATH",
        std::env::join_paths(dirs).map_err(|e| e.to_string())?,
    );
    command.env("CLIPTERA_MPV_LIBRARY", library);
    if cfg!(unix) {
        let key = "LD_LIBRARY_PATH";
        let dirs = std::iter::once(
            library
                .parent()
                .ok_or("Library directory missing")?
                .to_path_buf(),
        )
        .chain(std::env::split_paths(
            &std::env::var_os(key).unwrap_or_default(),
        ))
        .collect::<Vec<_>>();
        command.env(key, std::env::join_paths(dirs).map_err(|e| e.to_string())?);
    }
    Ok(())
}
fn verify_in_child(root: &Path) -> Result<(), String> {
    let (bins, library) = layout(root)?;
    let spec = ProcessSpec::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("--verify-managed-library");
    let mut command = spec.to_command();
    runtime_environment(&mut command, &bins, &library)?;
    run_command(&mut command, Duration::from_secs(30))
}
/// Internal setup probe, executed in a clean loader environment.
pub fn verify_current_library() -> Result<(), String> {
    let library =
        std::env::var_os("CLIPTERA_MPV_LIBRARY").ok_or("No managed library configured")?;
    // SAFETY: the launcher selected a verified package/release library.
    unsafe {
        let lib = libloading::Library::new(library).map_err(|e| e.to_string())?;
        let version: libloading::Symbol<unsafe extern "C" fn() -> u64> = lib
            .get(b"mpv_client_api_version\0")
            .map_err(|e| e.to_string())?;
        if version() >> 16 != 2 {
            return Err("Installed libmpv has an incompatible client API".into());
        }
    }
    Ok(())
}

fn run(spec: &ProcessSpec, timeout: Duration) -> Result<(), String> {
    run_command(&mut spec.to_command(), timeout)
}
pub(crate) fn run_command(
    command: &mut std::process::Command,
    timeout: Duration,
) -> Result<(), String> {
    run_command_while(command, timeout, &|| true)
}

/// Like [`run_command`], but ended when `each_second` answers `false`.
fn run_command_while(
    command: &mut std::process::Command,
    timeout: Duration,
    each_second: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut child = command
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| e.to_string())?;
    let _group = ProcessGroup::new(Some(child.id()));
    let start = std::time::Instant::now();
    let mut told = start;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("Tool setup exited with {status}"))
            };
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Tool setup timed out".into());
        }
        if told.elapsed() >= Duration::from_secs(1) {
            if !each_second() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(STOPPED.into());
            }
            told = std::time::Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
fn find_executable(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    dirs.iter().map(|dir| dir.join(&name)).find(|p| p.is_file())
}
fn layout(root: &Path) -> Result<(Vec<PathBuf>, PathBuf), String> {
    let env = root.join("env");
    let dirs = if cfg!(windows) {
        vec![
            root.join("ffmpeg/bin"),
            env.join("Library/bin"),
            env.join("Scripts"),
            env.clone(),
            root.join("mpv"),
        ]
    } else {
        vec![env.join("bin")]
    };
    for name in ["ffmpeg", "ffprobe", "yt-dlp"] {
        if find_executable(&dirs, name).is_none() {
            return Err(format!("Managed {name} is not installed"));
        }
    }
    // Earlier versions used conda-forge's FFmpeg, which can't draw subtitles.
    if cfg!(windows) && find_executable(&dirs[..1], "ffmpeg").is_none() {
        return Err("Managed FFmpeg with subtitles is not installed".into());
    }
    let library = if cfg!(windows) {
        root.join("mpv/libmpv-2.dll")
    } else {
        env.join("lib/libmpv.so.2")
    };
    if !library.is_file() {
        return Err(format!("Managed libmpv not found at {}", library.display()));
    }
    Ok((dirs, library))
}

/// libmpv, from the Windows builds linked by mpv.io; see [`kept_build`].
/// Whether it changed.
#[cfg(windows)]
fn install_windows_mpv(client: &Client, root: &Path, full: bool) -> Result<bool, String> {
    let target = root.join("mpv");
    let installed = match due_build(&target, &["libmpv-2.dll"], full, now()) {
        Due::Keep => {
            tracing::info!("Media tools: keeping the mpv player library for now");
            return Ok(false);
        }
        Due::Look(installed) => installed,
    };
    // The Windows player-only packages don't include libmpv. The dev build
    // linked by mpv.io includes the embeddable DLL and its license files.
    let release = release(client, "shinchiro/mpv-winbuild-cmake")?;
    let asset = release
        .assets
        .iter()
        .find(|a| {
            a.name.starts_with("mpv-dev-x86_64-")
                && !a.name.contains("-v3-")
                && a.name.ends_with(".7z")
        })
        .ok_or("Missing Windows libmpv build")?;
    let digest = asset.digest.clone().unwrap_or_default();
    if installed.is_some_and(|build| build.digest == digest) {
        tracing::info!("Media tools: the mpv player library is up to date");
        write_build(&target, &digest, now())?;
        return Ok(false);
    }
    tracing::info!("Media tools: downloading the mpv player library");
    let archive = root.join("mpv.7z");
    download(client, asset, &archive)?;
    let stage = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
    extract(root, &archive, stage.path())?;
    if !stage.path().join("libmpv-2.dll").is_file() {
        return Err("Archive contains no libmpv-2.dll".into());
    }
    write_build(stage.path(), &digest, now())?;
    replace_folder(stage.path(), &target)?;
    let _ = fs::remove_file(archive);
    Ok(true)
}

/// FFmpeg with libass, from the Windows builds linked by ffmpeg.org; see
/// [`kept_build`]. Whether it changed.
#[cfg(windows)]
fn install_windows_ffmpeg(client: &Client, root: &Path, full: bool) -> Result<bool, String> {
    let target = root.join("ffmpeg");
    let programs = ["bin/ffmpeg.exe", "bin/ffprobe.exe"];
    let installed = match due_build(&target, &programs, full, now()) {
        Due::Keep => {
            tracing::info!("Media tools: keeping FFmpeg for now");
            return Ok(false);
        }
        Due::Look(installed) => installed,
    };
    let release = release(client, FFMPEG_BUILDS)?;
    let asset = windows_ffmpeg(&release.assets).ok_or("Missing Windows FFmpeg build")?;
    let digest = asset.digest.clone().unwrap_or_default();
    if installed.is_some_and(|build| build.digest == digest) {
        tracing::info!("Media tools: FFmpeg is up to date");
        write_build(&target, &digest, now())?;
        return Ok(false);
    }
    tracing::info!("Media tools: downloading FFmpeg");
    let archive = root.join("ffmpeg.zip");
    download(client, asset, &archive)?;
    let stage = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
    extract(root, &archive, stage.path())?;
    // The archive holds one folder, named like itself.
    let folder = fs::read_dir(stage.path())
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|dir| programs.iter().all(|program| dir.join(program).is_file()))
        .ok_or("Archive contains no ffmpeg.exe")?;
    write_build(&folder, &digest, now())?;
    replace_folder(&folder, &target)?;
    let _ = fs::remove_file(archive);
    Ok(true)
}

/// Where the Windows builds of FFmpeg come from: BtbN's, which moved there.
#[cfg(windows)]
const FFMPEG_BUILDS: &str = "FFmpeg-Builds/FFmpeg-Builds";

/// New builds of FFmpeg and libmpv for Windows come out nearly every day,
/// and each is a big download, about 90 and 30 MB. The one installed is kept
/// this long before a newer one is looked for: yt-dlp is what has to keep up
/// with the sites.
#[cfg(any(windows, test))]
const KEEP_BUILD: u64 = 30 * DAY;

/// Names, in the folder of a build downloaded for Windows, the archive it
/// came from and when that was last found to be the newest.
#[cfg(any(windows, test))]
const BUILD_FILE: &str = "cliptera-build";

/// A build downloaded for Windows, as its [`BUILD_FILE`] tells.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
struct Build {
    /// The archive's digest, as GitHub gives it.
    digest: String,
    /// Seconds since 1970; 0 where it isn't known.
    checked: u64,
}

#[cfg(any(windows, test))]
fn read_build(folder: &Path) -> Option<Build> {
    let text = fs::read_to_string(folder.join(BUILD_FILE)).ok()?;
    let mut lines = text.lines();
    let digest = lines.next().filter(|digest| !digest.is_empty())?.to_owned();
    // Earlier versions wrote only the digest.
    let checked = lines.next().and_then(|line| line.parse().ok()).unwrap_or(0);
    Some(Build { digest, checked })
}

#[cfg(any(windows, test))]
fn write_build(folder: &Path, digest: &str, checked: u64) -> Result<(), String> {
    fs::write(folder.join(BUILD_FILE), format!("{digest}\n{checked}\n")).map_err(|e| e.to_string())
}

/// What to do about a build downloaded for Windows.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
enum Due {
    /// Keep it, without looking for a newer one.
    Keep,
    /// Look for a newer one than this, if there is one that works.
    Look(Option<Build>),
}

/// Whether to look for a newer build than the one `folder` holds, `now`: a
/// working one is kept for [`KEEP_BUILD`], unless `full`.
#[cfg(any(windows, test))]
fn due_build(folder: &Path, files: &[&str], full: bool, now: u64) -> Due {
    let build = read_build(folder).filter(|_| files.iter().all(|file| folder.join(file).is_file()));
    match build {
        // A clock put back counts as time to look.
        Some(kept) if !full && now >= kept.checked && now - kept.checked < KEEP_BUILD => Due::Keep,
        build => Due::Look(build),
    }
}

/// The newest release build, as programs and their DLLs:
/// `ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip`. Each day's builds come
/// out first as a dated release, which GitHub calls the latest until the
/// one tagged latest is renewed, an hour or two later; there the same build
/// is `ffmpeg-n9.1-10-g918444b930-win64-gpl-shared-9.1.zip`.
#[cfg(any(windows, test))]
fn windows_ffmpeg(assets: &[Asset]) -> Option<&Asset> {
    assets
        .iter()
        .filter_map(|asset| {
            let name = asset.name.strip_prefix("ffmpeg-n")?.strip_suffix(".zip")?;
            let (build, version) = name.split_once("-win64-gpl-shared-")?;
            // 9.1-latest or 9.1-10-g918444b930 for 9.1, 8.1.4-3-gdda796fddf
            // for 8.1.
            let rest = build.strip_prefix(version)?;
            if !rest.starts_with(['-', '.']) {
                return None;
            }
            let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
            let key = (parts.next()??, parts.next().unwrap_or(Some(0))?);
            parts.next().is_none().then_some((key, asset))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, asset)| asset)
}

/// Unpacks with the 7-Zip installed alongside yt-dlp.
#[cfg(windows)]
fn extract(root: &Path, archive: &Path, into: &Path) -> Result<(), String> {
    let env = root.join("env");
    let extractor = [
        env.join("Library/bin/7z.exe"),
        env.join("Library/bin/7za.exe"),
        env.join("bin/7z.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .ok_or("7zip executable missing")?;
    run(
        &ProcessSpec::new(extractor)
            .args(["x", "-y"])
            .arg(archive)
            .arg(format!("-o{}", into.display())),
        Duration::from_secs(120),
    )
}

/// Puts `new` in place of `target`, keeping the old one if that fails.
#[cfg(windows)]
fn replace_folder(new: &Path, target: &Path) -> Result<(), String> {
    let mut old = target.as_os_str().to_owned();
    old.push("-old");
    let old = PathBuf::from(old);
    if old.exists() {
        fs::remove_dir_all(&old).map_err(|e| e.to_string())?;
    }
    if target.exists() {
        fs::rename(target, &old).map_err(|e| e.to_string())?;
    }
    if let Err(error) = fs::rename(new, target) {
        if old.exists() {
            let _ = fs::rename(&old, target);
        }
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restarted_cliptera_leaves_the_tools_runtime_out() {
        let root = Path::new("/home/me/.local/share/cliptera/tools");
        let path = std::env::join_paths([
            "/home/me/.local/share/cliptera/tools/env/bin",
            "/usr/local/bin",
            "/usr/bin",
        ])
        .unwrap();
        assert_eq!(
            outside(&path, root),
            Some(std::env::join_paths(["/usr/local/bin", "/usr/bin"]).unwrap())
        );
        assert_eq!(
            outside(
                std::ffi::OsStr::new("/home/me/.local/share/cliptera/tools/env/lib/libmpv.so.2"),
                root
            ),
            None
        );
        // A folder that only starts with the same letters stays.
        assert_eq!(
            outside(
                std::ffi::OsStr::new("/home/me/.local/share/cliptera/tools-old"),
                root
            ),
            Some("/home/me/.local/share/cliptera/tools-old".into())
        );
    }

    #[test]
    fn the_newest_windows_ffmpeg_release_build_is_chosen() {
        let assets: Vec<Asset> = [
            "ffmpeg-master-latest-win64-gpl-shared.zip",
            "ffmpeg-n8.1-latest-win64-gpl-shared-8.1.zip",
            "ffmpeg-n9.1-latest-win64-gpl-9.1.zip",
            "ffmpeg-n10.0-latest-win64-gpl-shared-9.1.zip",
            "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip",
            "ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip",
            "ffmpeg-n9.1-latest-linux64-gpl-shared-9.1.tar.xz",
        ]
        .map(|name| Asset {
            name: name.into(),
            browser_download_url: String::new(),
            digest: None,
        })
        .into();
        assert_eq!(
            windows_ffmpeg(&assets).map(|a| a.name.as_str()),
            Some("ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip")
        );
        assert!(windows_ffmpeg(&assets[..3]).is_some_and(|a| a.name.contains("n8.1")));
        assert!(windows_ffmpeg(&assets[..1]).is_none());

        // The dated release of 2026-12-05, before the latest was renewed.
        let dated: Vec<Asset> = [
            "ffmpeg-N-129547-gf9808ae2ce-win64-gpl-shared.zip",
            "ffmpeg-n8.1.4-3-gdda796fddf-win64-gpl-shared-8.1.zip",
            "ffmpeg-n9.10-1-g0123456789-win64-gpl-shared-9.1.zip",
            "ffmpeg-n9.1-10-g918444b930-win64-gpl-shared-9.1.zip",
            "ffmpeg-n9.1-10-g918444b930-win64-lgpl-shared-9.1.zip",
        ]
        .map(|name| Asset {
            name: name.into(),
            browser_download_url: String::new(),
            digest: None,
        })
        .into();
        assert_eq!(
            windows_ffmpeg(&dated).map(|a| a.name.as_str()),
            Some("ffmpeg-n9.1-10-g918444b930-win64-gpl-shared-9.1.zip")
        );
        assert!(windows_ffmpeg(&dated[..3]).is_some_and(|a| a.name.contains("n8.1.4")));
    }

    #[test]
    fn a_big_windows_build_is_kept_for_a_month() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("ffmpeg");
        let programs = ["bin/ffmpeg.exe", "bin/ffprobe.exe"];
        let now = 100 * DAY;
        // Nothing there yet.
        assert_eq!(due_build(&folder, &programs, false, now), Due::Look(None));
        fs::create_dir_all(folder.join("bin")).unwrap();
        for program in programs {
            fs::write(folder.join(program), "").unwrap();
        }
        // As earlier versions left it: when it was got isn't known.
        fs::write(folder.join(BUILD_FILE), "sha256:old").unwrap();
        let old = Build {
            digest: "sha256:old".into(),
            checked: 0,
        };
        assert_eq!(read_build(&folder), Some(old));
        assert!(matches!(
            due_build(&folder, &programs, false, now),
            Due::Look(Some(_))
        ));

        write_build(&folder, "sha256:new", now).unwrap();
        let new = || Build {
            digest: "sha256:new".into(),
            checked: now,
        };
        assert_eq!(read_build(&folder), Some(new()));
        assert_eq!(due_build(&folder, &programs, false, now + DAY), Due::Keep);
        assert_eq!(
            due_build(&folder, &programs, false, now + 29 * DAY),
            Due::Keep
        );
        assert_eq!(
            due_build(&folder, &programs, false, now + 30 * DAY),
            Due::Look(Some(new()))
        );
        // Asked to update, or with a clock put back, it looks at once.
        assert_eq!(
            due_build(&folder, &programs, true, now + DAY),
            Due::Look(Some(new()))
        );
        assert_eq!(
            due_build(&folder, &programs, false, now - DAY),
            Due::Look(Some(new()))
        );
        // One that lost a file is got again.
        fs::remove_file(folder.join("bin/ffprobe.exe")).unwrap();
        assert_eq!(
            due_build(&folder, &programs, false, now + DAY),
            Due::Look(None)
        );
    }

    #[test]
    fn the_installed_yt_dlp_is_read_from_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path();
        assert_eq!(installed_version(env, "yt-dlp"), None);
        let records = env.join("conda-meta");
        fs::create_dir_all(&records).unwrap();
        for name in [
            "yt-dlp-ejs-0.9.0-pyh5ded981_0.json",
            "python-3.14.10-heae1dce_101_cp314.json",
            "history",
        ] {
            fs::write(records.join(name), "{}").unwrap();
        }
        assert_eq!(installed_version(env, "yt-dlp"), None, "only yt-dlp-ejs");
        fs::write(records.join("yt-dlp-2026.12.6-pyh5ded981_0.json"), "{}").unwrap();
        assert_eq!(
            installed_version(env, "yt-dlp").as_deref(),
            Some("2026.12.6")
        );
        assert_eq!(
            installed_version(env, "yt-dlp-ejs").as_deref(),
            Some("0.9.0")
        );
    }

    #[test]
    fn subtitle_drawing_is_found_in_the_filter_list() {
        let listing = " T.. adelay   A->A   Delay one or more audio channels.\n \
                       ... ass       V->V   Render ASS subtitles onto input video.\n";
        assert!(has_filter(listing, "ass"));
        assert!(!has_filter(listing, "subtitles"));
        assert!(!has_filter(" ... assi  V->V  x", "ass"));
    }
    #[test]
    fn checksumless_downloads_are_rejected_before_network_access() {
        let client = Client::new();
        let dir = tempfile::tempdir().unwrap();
        let asset = Asset {
            name: "test".into(),
            browser_download_url: "https://github.com/test".into(),
            digest: None,
        };
        assert!(download(&client, &asset, &dir.path().join("tool"))
            .unwrap_err()
            .contains("SHA-256"));
        assert!(!dir.path().join("tool").exists());
    }
    /// Answers one connection after the other; each sends `limit` bytes at most
    /// of what was asked for. Returns the address and what was asked for.
    fn unreliable_server(
        content: Vec<u8>,
        limits: Vec<usize>,
        ranges: bool,
    ) -> (String, std::thread::JoinHandle<Vec<usize>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/model.bin", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for limit in limits {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap().to_lowercase();
                let from = request
                    .split_once("range: bytes=")
                    .and_then(|(_, rest)| rest.split_once('-'))
                    .and_then(|(from, _)| from.parse().ok())
                    .filter(|_| ranges)
                    .unwrap_or(0);
                asked.push(from);
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let rest = &content[from..];
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                // The other side may hang up early.
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&rest[..limit.min(rest.len())]);
            }
            asked
        });
        (address, served)
    }

    fn sha256(content: &[u8]) -> String {
        format!("{:x}", Sha256::digest(content))
    }

    #[test]
    fn a_big_download_goes_on_where_it_stopped() {
        let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("model.bin");
        let limits = vec![100_000, 100_000, usize::MAX];
        let (url, served) = unreliable_server(content.clone(), limits, true);
        let file = BigFile {
            url: &url,
            sha256: &sha256(&content),
            size: content.len() as u64,
        };
        let shares = std::cell::RefCell::new(Vec::new());
        download_with(&Client::new(), Duration::ZERO, &file, &target, &|share| {
            shares.borrow_mut().push(share);
            true
        })
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), content);
        assert!(!dir.path().join("model.bin.part").exists());
        let asked = served.join().unwrap();
        assert_eq!(asked[0], 0);
        assert!(asked[1] > 0 && asked[2] > asked[1], "{asked:?}");
        let shares = shares.into_inner();
        assert!(shares.is_sorted() && shares.last() == Some(&1.0));
        // What is there isn't downloaded again: nobody would answer.
        download_big(&file, &target, &|_| panic!("downloaded")).unwrap();
    }

    #[test]
    fn a_big_download_can_be_stopped_and_goes_on_later() {
        let content: Vec<u8> = (0..2_000_000u32).map(|i| (i % 249) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("model.bin");
        let limits = vec![usize::MAX; 2];
        let (url, served) = unreliable_server(content.clone(), limits, true);
        let file = BigFile {
            url: &url,
            sha256: &sha256(&content),
            size: content.len() as u64,
        };
        let client = Client::new();
        let stopped = download_with(&client, Duration::ZERO, &file, &target, &|share| {
            share < 0.3
        });
        assert_eq!(stopped.unwrap_err(), STOPPED);
        assert!(!target.exists());
        download_with(&client, Duration::ZERO, &file, &target, &|_| true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), content);
        let asked = served.join().unwrap();
        assert!(asked[1] >= 600_000, "{asked:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_running_setup_can_be_stopped() {
        let mut command = std::process::Command::new("sleep");
        let started = std::time::Instant::now();
        let stopped =
            run_command_while(command.arg("60"), Duration::from_secs(120), &|| false).unwrap_err();
        assert_eq!(stopped, STOPPED);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_damaged_or_endless_download_is_not_used() {
        let content = vec![7u8; 5_000];
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("model.bin");
        // The content is another one, so it is tried again from the start.
        let (url, served) = unreliable_server(vec![8; 5_000], vec![usize::MAX; 8], true);
        let wanted = sha256(&content);
        let file = BigFile {
            url: &url,
            sha256: &wanted,
            size: 5_000,
        };
        let client = Client::new();
        let error = download_with(&client, Duration::ZERO, &file, &target, &|_| true).unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        assert_eq!(served.join().unwrap(), [0; 8]);
        // More than expected never lands on the disk.
        let (url, served) = unreliable_server(vec![7; 900_000], vec![usize::MAX; 8], false);
        let file = BigFile { url: &url, ..file };
        let error = download_with(&client, Duration::ZERO, &file, &target, &|_| true).unwrap_err();
        assert!(error.contains("larger"), "{error}");
        drop(served);
        assert!(!target.exists());
        assert!(fs::metadata(dir.path().join("model.bin.part")).map_or(0, |m| m.len()) <= 5_000);
        // A server that can't go on in the middle sends everything again.
        let (url, served) = unreliable_server(content.clone(), vec![3_000, usize::MAX], false);
        let file = BigFile { url: &url, ..file };
        download_with(&client, Duration::ZERO, &file, &target, &|_| true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), content);
        served.join().unwrap();
    }

    #[test]
    fn downloaded_packages_are_counted_wherever_they_lie() {
        let dir = tempfile::tempdir().unwrap();
        let subdir = dir
            .path()
            .join("https/conda.anaconda.org/conda-forge/linux-64");
        fs::create_dir_all(subdir.join("libx-1.0-h0/info")).unwrap();
        fs::write(subdir.join("libx-1.0-h0.conda"), [0u8; 700]).unwrap();
        fs::write(subdir.join("liby-2.0-h0.conda.partial"), [0u8; 200]).unwrap();
        // Unpacked, it isn't downloaded twice.
        fs::write(subdir.join("libx-1.0-h0/lib.so"), [0u8; 5000]).unwrap();
        fs::write(subdir.join("libx-1.0-h0/info/index.json"), [0u8; 50]).unwrap();
        fs::write(dir.path().join("urls.txt"), [0u8; 10]).unwrap();
        assert_eq!(archives_size(dir.path()), 910);
        assert_eq!(archives_size(&dir.path().join("missing")), 0);
    }

    #[test]
    fn running_app_lock_blocks_an_updater() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runtime.lock");
        let app = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        let updater = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        FileExt::lock_shared(&app).unwrap();
        assert!(updater.try_lock_exclusive().is_err());
        FileExt::unlock(&app).unwrap();
        updater.try_lock_exclusive().unwrap();
    }

    /// The files [`layout`] looks for, checked a moment ago.
    fn installed_tools(root: &Path) {
        let (bins, library) = if cfg!(windows) {
            (root.join("ffmpeg/bin"), root.join("mpv/libmpv-2.dll"))
        } else {
            (root.join("env/bin"), root.join("env/lib/libmpv.so.2"))
        };
        fs::create_dir_all(&bins).unwrap();
        for name in ["ffmpeg", "ffprobe", "yt-dlp"] {
            let file = bins.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            fs::write(file, "").unwrap();
        }
        fs::create_dir_all(library.parent().unwrap()).unwrap();
        fs::write(&library, "").unwrap();
        fs::write(root.join("checked-at"), now().to_string()).unwrap();
        assert!(layout(root).is_ok());
    }

    #[test]
    fn a_new_cliptera_is_told_when_it_would_wait_for_an_update() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        installed_tools(root);
        let ready = |wait| prepare_in(root, false, true, wait).unwrap();

        // Another Cliptera using the tools doesn't keep a new one waiting.
        let running = ready(false).expect("nothing else holds them");
        assert!(!running.update_due);
        let another = ready(false).expect("shared with the one running");
        drop((running, another));

        // While they are updated it would wait: it says so instead.
        let updater = OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("runtime.lock"))
            .unwrap();
        // A process another test starts meanwhile holds what this one had
        // open until it runs its program.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while updater.try_lock_exclusive().is_err() {
            assert!(std::time::Instant::now() < deadline, "still held");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready(false).is_none());
        // Or waits, and has them once the update is done.
        let root_owned = root.to_owned();
        let waiting = std::thread::spawn(move || prepare_in(&root_owned, false, true, true));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waiting.is_finished());
        FileExt::unlock(&updater).unwrap();
        let tools = waiting.join().unwrap().unwrap().expect("waited");
        assert!(!tools.update_due);
        // Holding them, it keeps an updater out.
        assert!(updater.try_lock_exclusive().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_started_cliptera_tells_when_its_window_is_shown() {
        // It removes the file named to it once its window is shown.
        let mut command = std::process::Command::new("sh");
        command.args([
            "-c",
            &format!("sleep 0.3; rm \"${SHOWN_SIGNAL}\"; sleep 30"),
        ]);
        let mut started = spawn(&mut command, true).unwrap();
        let file = started.signal.as_ref().unwrap().to_path_buf();
        assert!(file.exists() && !started.shown());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !started.shown() {
            assert!(std::time::Instant::now() < deadline, "not told");
            std::thread::sleep(Duration::from_millis(20));
        }
        started.child.kill().unwrap();
        assert!(!started.wait().unwrap());

        // One that ends without a window won't show one; nothing is left.
        let mut started = spawn(&mut std::process::Command::new("true"), true).unwrap();
        let file = started.signal.as_ref().unwrap().to_path_buf();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !started.shown() {
            assert!(std::time::Instant::now() < deadline, "not told");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(started.wait().unwrap());
        assert!(!file.exists());

        // Started as usual, it isn't asked, even if this process was.
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", &format!("test -z \"${SHOWN_SIGNAL}\"")])
            .env(SHOWN_SIGNAL, "/nonexistent");
        assert!(spawn(&mut command, false).unwrap().wait().unwrap());
    }

    #[test]
    fn a_cancelled_environment_is_finished_rather_than_updated() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("env-card");
        assert_eq!(environment_verb(&env), "create");
        // What micromamba leaves when it is stopped before linking anything.
        fs::create_dir_all(env.join("conda-meta")).unwrap();
        fs::write(env.join("conda-meta/history"), "").unwrap();
        assert_eq!(environment_verb(&env), "install");
    }

    #[test]
    fn supported_platforms_are_explicit() {
        assert_eq!(platform("windows", "x86_64").unwrap(), "win-64");
        assert_eq!(platform("linux", "aarch64").unwrap(), "linux-aarch64");
        assert!(platform("windows", "aarch64").is_err());
    }
    #[test]
    fn daily_check_handles_missing_stamp_and_clock_rollback() {
        assert!(update_due(None, 10));
        assert!(!update_due(Some(10), 11));
        assert!(update_due(Some(10), 10 + DAY));
        assert!(update_due(Some(10), 9));
    }
    #[test]
    fn missing_runtime_is_never_reported_as_installed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(layout(dir.path()).is_err());
    }
}
