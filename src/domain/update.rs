//! Updates of Cliptera itself: which published release is newer than the
//! one running, and how far an update has got.

use std::path::PathBuf;

use semver::Version;

use super::feedback::REPOSITORY;

/// Automatic checks look at most this often.
pub const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;

/// A release as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// `v0.1.0-beta.2`.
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

/// A newer Cliptera that can be offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `0.1.0-beta.2`.
    pub version: String,
    pub page: String,
    /// The Windows installer, when the release has a usable one.
    pub installer: Option<Installer>,
}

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
    /// Downloaded and checked: installs when Cliptera closes.
    Ready {
        release: Release,
        installer: PathBuf,
    },
    Failed(String),
}

impl UpdateStatus {
    /// The release this status is about, if any.
    pub fn release(&self) -> Option<&Release> {
        match self {
            UpdateStatus::Available(release)
            | UpdateStatus::Downloading { release, .. }
            | UpdateStatus::Ready { release, .. } => Some(release),
            _ => None,
        }
    }
}

/// The Windows installer's name for `version`, as the build script writes it.
pub fn installer_name(version: &str) -> String {
    format!("Cliptera-{version}-windows-x64-setup.exe")
}

/// The newest release above `current`, or `None` if `current` is the newest.
/// With `need_installer`, releases without a usable Windows installer are
/// passed over: they can't be installed from inside the app.
pub fn newest(current: &str, published: &[Published], need_installer: bool) -> Option<Release> {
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
            let installer = installer_in(&version_text, &release.assets);
            (
                version,
                Release {
                    version: version_text,
                    page: release.page.clone(),
                    installer,
                },
            )
        })
        .filter(|(_, release)| !need_installer || release.installer.is_some())
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, release)| release)
}

/// The release's Windows installer, if it is named, hosted and checksummed
/// as Cliptera's own.
fn installer_in(version: &str, assets: &[PublishedAsset]) -> Option<Installer> {
    let name = installer_name(version);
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

    fn release(tag: &str, with_installer: bool) -> Published {
        let version = tag.trim_start_matches('v');
        let name = installer_name(version);
        Published {
            tag: tag.into(),
            draft: false,
            page: format!("https://github.com/methuos/cliptera/releases/tag/{tag}"),
            assets: if with_installer {
                vec![PublishedAsset {
                    url: format!(
                        "https://github.com/methuos/cliptera/releases/download/{tag}/{name}"
                    ),
                    name,
                    digest: Some(format!("sha256:{SUM}")),
                }]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn the_highest_newer_version_is_offered() {
        let list = [
            release("v0.1.0-beta.1", true),
            release("v0.1.0-beta.10", true),
            release("v0.1.0-beta.2", true),
        ];
        let offered = newest("0.1.0-beta.1", &list, true).unwrap();
        assert_eq!(offered.version, "0.1.0-beta.10");
        assert_eq!(offered.installer.unwrap().sha256, SUM);
        // A final release comes after its betas.
        let list = [release("v0.1.0-beta.3", true), release("v0.1.0", true)];
        assert_eq!(
            newest("0.1.0-beta.2", &list, true).unwrap().version,
            "0.1.0"
        );
    }

    #[test]
    fn the_same_or_an_older_version_is_not_offered() {
        let list = [release("v0.1.0-beta.1", true), release("v0.0.9", true)];
        assert_eq!(newest("0.1.0-beta.1", &list, true), None);
        assert_eq!(
            newest("0.1.0", &[release("v0.1.0-beta.5", true)], true),
            None
        );
    }

    #[test]
    fn drafts_and_odd_tags_are_passed_over() {
        let mut draft = release("v0.2.0", true);
        draft.draft = true;
        let list = [
            draft,
            release("nightly", true),
            release("v0.1.0-beta.2", true),
        ];
        assert_eq!(
            newest("0.1.0-beta.1", &list, true).unwrap().version,
            "0.1.0-beta.2"
        );
    }

    #[test]
    fn only_a_checksummed_installer_from_this_repository_is_used() {
        let bare = release("v0.1.0-beta.2", false);
        assert_eq!(
            newest("0.1.0-beta.1", std::slice::from_ref(&bare), true),
            None
        );
        // Without an installer it can still be shown, to open its page.
        let shown = newest("0.1.0-beta.1", &[bare], false).unwrap();
        assert_eq!(shown.installer, None);

        let mut elsewhere = release("v0.1.0-beta.2", true);
        elsewhere.assets[0].url = "https://example.com/setup.exe".into();
        let mut unsummed = release("v0.1.0-beta.2", true);
        unsummed.assets[0].digest = None;
        let mut renamed = release("v0.1.0-beta.2", true);
        renamed.assets[0].name = "setup.exe".into();
        for odd in [elsewhere, unsummed, renamed] {
            assert_eq!(newest("0.1.0-beta.1", &[odd], true), None);
        }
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
