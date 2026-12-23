//! Updates of Cliptera itself: which published release is newer than the
//! one running, which of its files installs it here, and how far an update
//! has got.

use std::path::PathBuf;
use std::time::SystemTime;

use semver::Version;

use super::feedback::REPOSITORY;

/// Automatic checks look at most this often.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

/// The media tools, when Cliptera installed them and keeps them up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MediaTools {
    /// When they were last found to be the newest there are.
    pub newest_at: Option<SystemTime>,
}

/// A release as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// `v0.1.0`.
    pub tag: String,
    pub draft: bool,
    /// The release page, for "What's new".
    pub page: String,
    pub assets: Vec<PublishedAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedAsset {
    pub name: String,
    pub url: String,
    /// `sha256:…`, computed by GitHub.
    pub digest: Option<String>,
}

/// The file of a release that updates this Cliptera from inside the app.
/// Which one depends on how Cliptera was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    /// The Windows installer. It runs once Cliptera has closed.
    WindowsSetup,
    /// The Debian package (Ubuntu, Debian, Linux Mint). apt installs it,
    /// after asking for the password, before Cliptera restarts.
    Deb,
    /// The Linux archive. It is unpacked over the folder Cliptera runs from
    /// before Cliptera restarts.
    Archive,
}

impl Package {
    /// The file's name for `version`, as the build scripts write it.
    pub fn file_name(self, version: &str) -> String {
        let arch = std::env::consts::ARCH;
        match self {
            Package::WindowsSetup => format!("Cliptera-{version}-windows-x64-setup.exe"),
            Package::Deb => format!("cliptera_{version}_{}.deb", debian_arch(arch)),
            Package::Archive => format!("cliptera-{version}-linux-{arch}.tar.gz"),
        }
    }

    /// Whether it is installed while Cliptera is still open, just before it
    /// restarts. The Windows installer can only replace Cliptera once it
    /// has closed.
    pub fn installs_before_restart(self) -> bool {
        self != Package::WindowsSetup
    }
}

/// Debian's name for a processor architecture.
fn debian_arch(arch: &str) -> &str {
    match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// A newer Cliptera that can be offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `0.1.0`.
    pub version: String,
    pub page: String,
    /// The file that installs it here, when the release has a usable one.
    pub installer: Option<Installer>,
}

/// A release's file that installs it: the Windows installer, the .deb or
/// the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    pub name: String,
    pub url: String,
    /// Lowercase hex.
    pub sha256: String,
}

/// Where an update of Cliptera stands.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        release: Release,
        /// 0.0 to 1.0, when the size is known.
        fraction: Option<f32>,
    },
    /// Downloaded and checked. The Windows installer runs when Cliptera
    /// closes; a Linux package is installed by Restart to update.
    Ready {
        release: Release,
        installer: PathBuf,
    },
    /// A Linux package is being installed, before Cliptera restarts.
    Installing {
        release: Release,
        installer: PathBuf,
    },
    /// Installed: `program` is the new Cliptera, started when this one
    /// restarts.
    Installed {
        release: Release,
        program: PathBuf,
    },
    Failed(String),
}

impl UpdateStatus {
    /// The release this status is about, if any.
    pub fn release(&self) -> Option<&Release> {
        match self {
            UpdateStatus::Available(release)
            | UpdateStatus::Downloading { release, .. }
            | UpdateStatus::Ready { release, .. }
            | UpdateStatus::Installing { release, .. }
            | UpdateStatus::Installed { release, .. } => Some(release),
            _ => None,
        }
    }
}

/// The newest release above `current`, or `None` if `current` is the newest.
/// With a `package`, releases without a usable file of that kind are passed
/// over: they can't be installed from inside the app. Without one, any newer
/// release is offered, to open its page.
pub fn newest(current: &str, published: &[Published], package: Option<Package>) -> Option<Release> {
    let current = Version::parse(current).ok()?;
    published
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = Version::parse(release.tag.strip_prefix('v')?).ok()?;
            Some((version, release))
        })
        .filter(|(version, _)| *version > current)
        .map(|(version, release)| {
            let version_text = version.to_string();
            let installer =
                package.and_then(|package| installer_in(package, &version_text, &release.assets));
            (
                version,
                Release {
                    version: version_text,
                    page: release.page.clone(),
                    installer,
                },
            )
        })
        .filter(|(_, release)| package.is_none() || release.installer.is_some())
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, release)| release)
}

/// The release's file of the `package` kind, if it is named, hosted and
/// checksummed as Cliptera's own.
fn installer_in(package: Package, version: &str, assets: &[PublishedAsset]) -> Option<Installer> {
    let name = package.file_name(version);
    let origin = format!("https://github.com/{REPOSITORY}/releases/download/");
    let asset = assets.iter().find(|asset| asset.name == name)?;
    let sha256 = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    let valid = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    (valid && asset.url.starts_with(&origin)).then(|| Installer {
        name,
        url: asset.url.clone(),
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// Whether an automatic check is due: never if switched off, at most once
/// a day, and again if the clock went back.
pub fn check_due(automatic: bool, last_check: Option<u64>, now: u64) -> bool {
    automatic && last_check.is_none_or(|last| now < last || now - last >= CHECK_EVERY_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUM: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    const WINDOWS: Option<Package> = Some(Package::WindowsSetup);

    fn asset(tag: &str, package: Package) -> PublishedAsset {
        let name = package.file_name(tag.trim_start_matches('v'));
        PublishedAsset {
            url: format!("https://github.com/methuos/cliptera/releases/download/{tag}/{name}"),
            name,
            digest: Some(format!("sha256:{SUM}")),
        }
    }

    fn release(tag: &str, with_installer: bool) -> Published {
        Published {
            tag: tag.into(),
            draft: false,
            page: format!("https://github.com/methuos/cliptera/releases/tag/{tag}"),
            assets: if with_installer {
                vec![asset(tag, Package::WindowsSetup)]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn the_highest_newer_version_is_offered() {
        let list = [
            release("v0.1.0", true),
            release("v0.10.0", true),
            release("v0.2.0", true),
        ];
        let offered = newest("0.1.0", &list, WINDOWS).unwrap();
        assert_eq!(offered.version, "0.10.0");
        assert_eq!(offered.installer.unwrap().sha256, SUM);
        // An update of a pre-release comes after it, and before the next one.
        let list = [release("v0.2.0-rc.1.1", true)];
        let offered = newest("0.2.0-rc.1", &list, WINDOWS).unwrap();
        assert_eq!(offered.version, "0.2.0-rc.1.1");
        let list = [release("v0.2.0-rc.1.1", true)];
        assert_eq!(newest("0.2.0-rc.2", &list, WINDOWS), None);
        let list = [
            release("v0.2.0-rc.1.1", true),
            release("v0.2.0-rc.1.2", true),
        ];
        let offered = newest("0.2.0-rc.1.1", &list, WINDOWS).unwrap();
        assert_eq!(offered.version, "0.2.0-rc.1.2");
        // A final release comes after its pre-releases.
        let list = [release("v0.2.0-rc.3", true), release("v0.2.0", true)];
        assert_eq!(
            newest("0.2.0-rc.2", &list, WINDOWS).unwrap().version,
            "0.2.0"
        );
    }

    #[test]
    fn the_same_or_an_older_version_is_not_offered() {
        let list = [release("v0.1.0", true), release("v0.0.9", true)];
        assert_eq!(newest("0.1.0", &list, WINDOWS), None);
        assert_eq!(
            newest("0.2.0", &[release("v0.2.0-rc.5", true)], WINDOWS),
            None
        );
    }

    #[test]
    fn drafts_and_odd_tags_are_passed_over() {
        let mut draft = release("v0.3.0", true);
        draft.draft = true;
        let list = [draft, release("nightly", true), release("v0.2.0", true)];
        assert_eq!(newest("0.1.0", &list, WINDOWS).unwrap().version, "0.2.0");
    }

    #[test]
    fn only_a_checksummed_installer_from_this_repository_is_used() {
        let bare = release("v0.2.0", false);
        assert_eq!(newest("0.1.0", std::slice::from_ref(&bare), WINDOWS), None);
        // Without an installer it can still be shown, to open its page.
        let shown = newest("0.1.0", &[bare], None).unwrap();
        assert_eq!(shown.installer, None);

        let mut elsewhere = release("v0.2.0", true);
        elsewhere.assets[0].url = "https://example.com/setup.exe".into();
        let mut unsummed = release("v0.2.0", true);
        unsummed.assets[0].digest = None;
        let mut renamed = release("v0.2.0", true);
        renamed.assets[0].name = "setup.exe".into();
        for odd in [elsewhere, unsummed, renamed] {
            assert_eq!(newest("0.1.0", &[odd], WINDOWS), None);
        }
    }

    #[test]
    fn each_kind_of_installation_takes_its_own_file() {
        let mut all = release("v0.2.0", true);
        all.assets.push(asset("v0.2.0", Package::Deb));
        all.assets.push(asset("v0.2.0", Package::Archive));
        for package in [Package::WindowsSetup, Package::Deb, Package::Archive] {
            let offered = newest("0.1.0", std::slice::from_ref(&all), Some(package));
            let installer = offered.and_then(|release| release.installer).unwrap();
            assert_eq!(installer.name, package.file_name("0.2.0"));
            assert!(installer.url.ends_with(&installer.name));
        }
        // A release with only the Windows installer can't update Linux.
        let windows_only = release("v0.2.0", true);
        for package in [Package::Deb, Package::Archive] {
            assert_eq!(
                newest("0.1.0", std::slice::from_ref(&windows_only), Some(package)),
                None
            );
        }
        assert!(!Package::WindowsSetup.installs_before_restart());
        assert!(Package::Deb.installs_before_restart());
        assert!(Package::Archive.installs_before_restart());
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn package_names_match_the_build_scripts() {
        assert_eq!(
            Package::WindowsSetup.file_name("0.2.0"),
            "Cliptera-0.2.0-windows-x64-setup.exe"
        );
        assert_eq!(Package::Deb.file_name("0.2.0"), "cliptera_0.2.0_amd64.deb");
        assert_eq!(
            Package::Archive.file_name("0.2.0"),
            "cliptera-0.2.0-linux-x86_64.tar.gz"
        );
        // A pre-release keeps its hyphen in the file name; only the .deb's
        // own Version field spells it with a tilde (build-linux.sh).
        assert_eq!(
            Package::Deb.file_name("0.2.0-rc.1"),
            "cliptera_0.2.0-rc.1_amd64.deb"
        );
        assert_eq!(debian_arch("aarch64"), "arm64");
    }

    #[test]
    fn automatic_checks_run_once_a_day_and_can_be_switched_off() {
        assert!(check_due(true, None, 1_000));
        assert!(!check_due(true, Some(1_000), 1_000 + CHECK_EVERY_SECS - 1));
        assert!(check_due(true, Some(1_000), 1_000 + CHECK_EVERY_SECS));
        assert!(check_due(true, Some(5_000), 1_000), "the clock went back");
        assert!(!check_due(false, None, 1_000));
    }
}
