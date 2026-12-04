//! Updates of Cliptera from its GitHub releases: listing them, fetching the
//! file that installs one, and installing it. The Windows installer runs
//! once Cliptera has closed. On Linux, before Cliptera restarts, apt
//! installs the .deb (pkexec asks for the password), or the archive is
//! unpacked over the folder Cliptera runs from.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use directories::ProjectDirs;
use serde::Deserialize;

use super::managed_tools::{download_checked, https_client, without_runtime};
use crate::domain::feedback::REPOSITORY;
use crate::domain::update::{Installer, Package, Published, PublishedAsset};
use crate::services::background::BoxFuture;
use crate::services::update::{UpdateReporter, Updater};

/// Left in the updates folder while an update replaces Cliptera.
const INSTALLING: &str = "installing";

/// Marks a folder unpacked from Cliptera's Linux archive: Cliptera may
/// update the files in it. The build script writes it; the .deb has none.
pub const ARCHIVE_MARK: &str = ".cliptera-archive";

const DPKG_INFO: &str = "/var/lib/dpkg/info";
const PKEXEC: &str = "/usr/bin/pkexec";
const APT_GET: &str = "/usr/bin/apt-get";

/// How the running Cliptera was installed, where it can update itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installation {
    /// By the Windows installer.
    WindowsSetup,
    /// From the .deb package. `program` is the installed `/usr/bin/cliptera`.
    Deb { program: PathBuf },
    /// Unpacked from the Linux archive into `root`, which holds
    /// `bin/cliptera`.
    Archive { root: PathBuf },
}

impl Installation {
    /// The file of a release that updates this installation.
    pub fn package(&self) -> Package {
        match self {
            Installation::WindowsSetup => Package::WindowsSetup,
            Installation::Deb { .. } => Package::Deb,
            Installation::Archive { .. } => Package::Archive,
        }
    }
}

/// How this Cliptera can update itself. `None` where it can't: a build
/// from source, a folder it may not write to, or a Linux without pkexec to
/// ask for the password. An update then opens its release page.
pub fn installation() -> Option<Installation> {
    if cfg!(windows) {
        return Some(Installation::WindowsSetup);
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let program = std::env::current_exe().ok()?;
    if installed_by_dpkg(&program, Path::new(DPKG_INFO)) {
        let usable = Path::new(PKEXEC).is_file() && Path::new(APT_GET).is_file();
        return usable.then_some(Installation::Deb { program });
    }
    unpacked_archive(&program).map(|root| Installation::Archive { root })
}

/// Whether dpkg lists `program` as a file of the `cliptera` package.
fn installed_by_dpkg(program: &Path, info: &Path) -> bool {
    std::fs::read_to_string(info.join("cliptera.list"))
        .is_ok_and(|files| files.lines().any(|file| Path::new(file) == program))
}

/// The folder Cliptera's archive was unpacked to, if `program` runs from
/// one that the user may change.
fn unpacked_archive(program: &Path) -> Option<PathBuf> {
    let bin = program.parent()?;
    let root = bin.parent()?;
    let ours = bin.file_name()? == "bin" && root.join(ARCHIVE_MARK).is_file();
    (ours && writable(root) && writable(bin)).then(|| root.to_path_buf())
}

fn writable(dir: &Path) -> bool {
    tempfile::tempfile_in(dir).is_ok()
}

/// Where downloaded installers wait: `…/Cliptera/data/updates`.
pub fn updates_dir() -> Option<PathBuf> {
    ProjectDirs::from("app", "Cliptera", "Cliptera").map(|d| d.data_local_dir().join("updates"))
}

pub struct GitHubUpdater {
    dir: PathBuf,
    installation: Option<Installation>,
}

impl GitHubUpdater {
    /// Keeps downloads in `dir`, and updates `installation` (see
    /// [`installation`]); without one, it only says that there is a newer
    /// version.
    pub fn new(dir: PathBuf, installation: Option<Installation>) -> Self {
        Self { dir, installation }
    }
}

impl Updater for GitHubUpdater {
    fn package(&self) -> Option<Package> {
        self.installation.as_ref().map(Installation::package)
    }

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

    fn install(&self, file: PathBuf) -> BoxFuture<Result<PathBuf, String>> {
        let installation = self.installation.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || match installation {
                Some(Installation::Deb { program }) => {
                    install_deb(Path::new(PKEXEC), Path::new(APT_GET), &file).map(|()| program)
                }
                Some(Installation::Archive { root }) => install_archive(&file, &root),
                _ => Err("This update installs once Cliptera has closed.".to_owned()),
            })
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

/// Installs the downloaded .deb with apt. That needs root, so pkexec asks
/// for the password in a window of the desktop's own. Another package
/// manager at work (an automatic update) is waited for.
fn install_deb(pkexec: &Path, apt_get: &Path, deb: &Path) -> Result<(), String> {
    let output = Command::new(pkexec)
        .arg(apt_get)
        .args(["install", "--yes", "-o", "DPkg::Lock::Timeout=120"])
        .arg(deb)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't ask for the password to install it: {e}"))?;
    match output.status.code() {
        Some(0) => Ok(()),
        // pkexec's answers: the password window was closed, or the password
        // couldn't be asked for or wasn't accepted.
        Some(126) => {
            Err("The password window was closed. Restart to update asks again.".to_owned())
        }
        Some(127) => Err(format!(
            "Cliptera wasn't allowed to install it: {}",
            reason(&output.stderr)
        )),
        _ => Err(format!(
            "apt couldn't install it: {}",
            reason(&output.stderr)
        )),
    }
}

/// What a failed command says about why: apt's last error line, or else
/// the first line it wrote.
fn reason(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines()
        .rev()
        .find_map(|line| line.strip_prefix("E: "))
        .or_else(|| lines().next())
        .unwrap_or("no reason given")
        .to_owned()
}

/// Unpacks the downloaded archive over the folder Cliptera runs from, and
/// answers with the new program. Each file replaces its old copy at once,
/// and the program comes last, so until then the old Cliptera is whole.
/// Files the new version no longer has stay.
pub fn install_archive(archive: &Path, root: &Path) -> Result<PathBuf, String> {
    // Unpacked next to where it goes, so that every file only moves.
    let staging = tempfile::Builder::new()
        .prefix(".cliptera-update-")
        .tempdir_in(root)
        .map_err(|e| format!("Couldn't write to {}: {e}", root.display()))?;
    let output = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(staging.path())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't start tar to unpack it: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "It couldn't be unpacked: {}",
            reason(&output.stderr)
        ));
    }
    // One folder: cliptera-<version>-linux-<arch>.
    let mut folders = std::fs::read_dir(staging.path())
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let (Some(unpacked), None) = (folders.next(), folders.next()) else {
        return Err("It isn't an archive of Cliptera.".to_owned());
    };
    let unpacked = unpacked.path();
    let program = Path::new("bin").join("cliptera");
    if !unpacked.join(&program).is_file() {
        return Err("The archive has no Cliptera in it.".to_owned());
    }
    let mut files = Vec::new();
    files_below(&unpacked, Path::new(""), &mut files)?;
    files.sort_by_key(|file| *file == program);
    for file in &files {
        let destination = root.join(file);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::rename(unpacked.join(file), &destination)
            .map_err(|e| format!("Couldn't replace {}: {e}", destination.display()))?;
    }
    Ok(root.join(program))
}

/// Every file below `dir`, as a path from the archive's folder.
fn files_below(dir: &Path, from: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = from.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            files_below(&entry.path(), &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// Starts `program`, the Cliptera just installed, as the desktop would
/// start it: without what this one added to its environment.
pub fn start_program(program: &Path) -> Result<(), String> {
    if let Some(dir) = updates_dir() {
        mark_installing(&dir);
    }
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    without_runtime(&mut command);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // What stops this Cliptera, such as Ctrl+C in a terminal, leaves it.
        command.process_group(0);
    }
    command.spawn().map(drop).map_err(|e| e.to_string())
}

/// Says that an update is replacing Cliptera, for [`installing`].
fn mark_installing(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(INSTALLING), b"");
}

/// Starts `installer` to replace this Cliptera. It runs without questions
/// (`/S`), waits until every Cliptera process has closed (`/UPDATE`) and,
/// with `restart`, starts the new one (`/RESTART`).
pub fn start_installer(installer: &Path, restart: bool) -> Result<(), String> {
    if let Some(dir) = installer.parent() {
        mark_installing(dir);
    }
    let mut command = Command::new(installer);
    command
        .args(["/S", "/UPDATE"])
        .args(restart.then_some("/RESTART"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The new Cliptera it starts gets the same.
    without_runtime(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(drop).map_err(|e| e.to_string())
}

/// Whether an update was started in the last few minutes: nothing else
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

/// Removes files left from earlier updates, one file at a time. A file
/// still in use (the installer that just ran) stays until next time, and
/// so does a fresh mark: the Cliptera that started the update may still be
/// closing.
pub fn clean_up(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let fresh = installing_in(dir, SystemTime::now());
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ours = (name == INSTALLING && !fresh)
            || (name.starts_with("Cliptera-") && name.ends_with("-setup.exe"))
            || (name.starts_with("cliptera_") && name.ends_with(".deb"))
            || (name.starts_with("cliptera-") && name.ends_with(".tar.gz"));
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
        let offered =
            crate::domain::update::newest("0.1.0-beta.1", &releases, Some(Package::WindowsSetup))
                .unwrap();
        assert_eq!(offered.version, "0.1.0-beta.2");
        assert!(parse_releases("{\"message\":\"Not Found\"}").is_err());
    }

    #[test]
    fn only_old_updates_and_a_stale_mark_are_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "Cliptera-0.1.0-beta.1-windows-x64-setup.exe",
            "cliptera_0.1.0-beta.1_amd64.deb",
            "cliptera-0.1.0-beta.1-linux-x86_64.tar.gz",
            INSTALLING,
            "notes.txt",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let left = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let now = SystemTime::now();
        assert!(installing_in(dir.path(), now));
        assert!(!installing_in(
            dir.path(),
            now + Duration::from_secs(11 * 60)
        ));
        // The Cliptera that started the update may still be closing.
        clean_up(dir.path());
        assert_eq!(left(), [INSTALLING, "notes.txt"]);
        let mark = std::fs::File::options()
            .write(true)
            .open(dir.path().join(INSTALLING))
            .unwrap();
        mark.set_modified(now - Duration::from_secs(11 * 60))
            .unwrap();
        clean_up(dir.path());
        assert_eq!(left(), ["notes.txt"]);
        assert!(!installing_in(dir.path(), now));
    }

    #[test]
    fn a_deb_installation_is_told_by_dpkg() {
        let info = tempfile::tempdir().unwrap();
        let program = Path::new("/usr/bin/cliptera");
        assert!(!installed_by_dpkg(program, info.path()));
        std::fs::write(
            info.path().join("cliptera.list"),
            "/.\n/usr\n/usr/bin\n/usr/bin/cliptera\n/usr/share/applications/cliptera.desktop\n",
        )
        .unwrap();
        assert!(installed_by_dpkg(program, info.path()));
        assert!(!installed_by_dpkg(
            Path::new("/home/me/cliptera/target/release/cliptera"),
            info.path()
        ));
    }

    #[test]
    fn only_a_marked_archive_folder_is_updated_in_place() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("bin/cliptera");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, b"old").unwrap();
        // Unmarked, like a build from source.
        assert_eq!(unpacked_archive(&program), None);
        std::fs::write(root.path().join(ARCHIVE_MARK), b"").unwrap();
        assert_eq!(unpacked_archive(&program), Some(root.path().to_path_buf()));
        // Not in a bin folder.
        assert_eq!(unpacked_archive(&root.path().join("cliptera")), None);
    }

    /// An archive as the build script makes it, with `program` as Cliptera.
    #[cfg(target_os = "linux")]
    fn archive(dir: &Path, program: &str) -> PathBuf {
        let folder = dir.join("pack/cliptera-9.0.0-linux-x86_64");
        for (file, text) in [
            ("bin/cliptera", program),
            ("README.md", "new readme"),
            ("share/applications/cliptera.desktop", "new desktop"),
            (ARCHIVE_MARK, ""),
        ] {
            let path = folder.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                folder.join("bin/cliptera"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let file = dir.join("cliptera-9.0.0-linux-x86_64.tar.gz");
        let made = Command::new("tar")
            .arg("-czf")
            .arg(&file)
            .arg("-C")
            .arg(dir.join("pack"))
            .arg("cliptera-9.0.0-linux-x86_64")
            .status()
            .unwrap();
        assert!(made.success());
        file
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_archive_is_unpacked_over_the_running_folder() {
        use std::os::unix::fs::PermissionsExt;
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("installed");
        for (file, text) in [
            ("bin/cliptera", "old program"),
            ("README.md", "old readme"),
            ("notes.txt", "the user's"),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        // The running program keeps what it was started from.
        let running = std::fs::File::open(root.join("bin/cliptera")).unwrap();

        let program = install_archive(&archive(work.path(), "new program"), &root).unwrap();
        assert_eq!(program, root.join("bin/cliptera"));
        let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
        assert_eq!(read("bin/cliptera"), "new program");
        assert_eq!(read("README.md"), "new readme");
        assert_eq!(read("share/applications/cliptera.desktop"), "new desktop");
        assert_eq!(read("notes.txt"), "the user's");
        assert!(root.join(ARCHIVE_MARK).is_file());
        let mode = std::fs::metadata(&program).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "{mode:o}");
        assert_eq!(std::io::read_to_string(running).unwrap(), "old program");
        // Nothing is left over.
        let mut names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [ARCHIVE_MARK, "README.md", "bin", "notes.txt", "share"]
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_broken_archive_changes_nothing() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("installed");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/cliptera"), "old program").unwrap();
        let broken = work.path().join("broken.tar.gz");
        std::fs::write(&broken, b"not an archive").unwrap();
        assert!(install_archive(&broken, &root).is_err());
        // One without Cliptera in it.
        let empty = work.path().join("empty.tar.gz");
        std::fs::create_dir_all(work.path().join("pack/other")).unwrap();
        std::fs::write(work.path().join("pack/other/README.md"), "x").unwrap();
        let made = Command::new("tar")
            .arg("-czf")
            .arg(&empty)
            .arg("-C")
            .arg(work.path().join("pack"))
            .arg("other")
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(
            install_archive(&empty, &root),
            Err("The archive has no Cliptera in it.".to_owned())
        );
        assert_eq!(
            std::fs::read_to_string(root.join("bin/cliptera")).unwrap(),
            "old program"
        );
        let names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, ["bin"]);
    }

    /// A stand-in for apt-get, run by `sh` in pkexec's place: it notes what
    /// it was asked and answers `code`, saying `said` on stderr. (A script
    /// started directly could still be open for writing in another test's
    /// child process.)
    #[cfg(unix)]
    fn fake_apt(dir: &Path, code: i32, said: &str) -> PathBuf {
        let script = dir.join(format!("apt-get-{code}"));
        std::fs::write(
            &script,
            format!(
                "printf '%s\\n' \"$0\" \"$@\" > '{}'\nprintf '{said}' >&2\nexit {code}\n",
                dir.join("asked").display()
            ),
        )
        .unwrap();
        script
    }

    #[test]
    #[cfg(unix)]
    fn apt_installs_the_deb_after_pkexec_asks_for_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let deb = dir.path().join("cliptera_9.0.0_amd64.deb");
        let sh = Path::new("/bin/sh");
        let apt = fake_apt(dir.path(), 0, "");
        assert_eq!(install_deb(sh, &apt, &deb), Ok(()));
        let asked = std::fs::read_to_string(dir.path().join("asked")).unwrap();
        assert_eq!(
            asked.lines().collect::<Vec<_>>(),
            [
                apt.to_str().unwrap(),
                "install",
                "--yes",
                "-o",
                "DPkg::Lock::Timeout=120",
                deb.to_str().unwrap()
            ]
        );

        let closed = fake_apt(dir.path(), 126, "");
        assert_eq!(
            install_deb(sh, &closed, &deb),
            Err("The password window was closed. Restart to update asks again.".to_owned())
        );
        let refused = fake_apt(
            dir.path(),
            127,
            "Error executing command as another user: Not authorized\\n\\nThis incident has been reported.\\n",
        );
        assert_eq!(
            install_deb(sh, &refused, &deb),
            Err("Cliptera wasn't allowed to install it: Error executing command as another user: Not authorized".to_owned())
        );
        let failed = fake_apt(
            dir.path(),
            100,
            "W: something minor\\nE: Could not get lock /var/lib/dpkg/lock-frontend\\nE: Unable to acquire the dpkg frontend lock\\n",
        );
        assert_eq!(
            install_deb(sh, &failed, &deb),
            Err("apt couldn't install it: Unable to acquire the dpkg frontend lock".to_owned())
        );
    }
}
