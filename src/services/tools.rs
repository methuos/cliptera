//! Discovery and verification of the external tools Cliptera depends on.
//!
//! Discovery has two steps:
//!
//! 1. **Locate** (synchronous, a few `stat` calls): find the executable on
//!    `PATH` or at the path configured in settings. Found tools start in
//!    [`ToolAvailability::Checking`].
//! 2. **Verify** (background): actually run `<tool> -version`. Only a tool
//!    that runs and identifies itself correctly becomes
//!    [`ToolAvailability::Available`].

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::background::{Background, BoxFuture, ServiceEvent};
use crate::domain::settings::ToolPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Ffmpeg,
    Ffprobe,
    YtDlp,
    Libmpv,
}

impl ToolKind {
    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Ffmpeg => "FFmpeg",
            ToolKind::Ffprobe => "ffprobe",
            ToolKind::YtDlp => "yt-dlp",
            ToolKind::Libmpv => "libmpv",
        }
    }

    /// Executable base name (without platform extension), for tools that
    /// are separate programs.
    pub fn executable(self) -> Option<&'static str> {
        match self {
            ToolKind::Ffmpeg => Some("ffmpeg"),
            ToolKind::Ffprobe => Some("ffprobe"),
            ToolKind::YtDlp => Some("yt-dlp"),
            ToolKind::Libmpv => None,
        }
    }
}

/// Where a tool's path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolSource {
    /// Found by searching `PATH`.
    SystemPath,
    /// A custom path from the user's settings.
    Configured,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolAvailability {
    /// Located; the `-version` check is running in the background.
    Checking { path: PathBuf, source: ToolSource },
    /// Located and verified by running it.
    Available {
        path: PathBuf,
        source: ToolSource,
        version: String,
    },
    /// Not found, or found but not runnable.
    Unavailable { source: ToolSource, reason: String },
    /// Cliptera has no integration for this dependency yet, so nothing was
    /// looked up. Never reported as available.
    NotIntegrated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub kind: ToolKind,
    pub availability: ToolAvailability,
}

impl ToolStatus {
    /// Verified by actually running the tool.
    pub fn is_available(&self) -> bool {
        matches!(self.availability, ToolAvailability::Available { .. })
    }

    /// The path to use, if the tool was located and hasn't failed its check.
    pub fn usable_path(&self) -> Option<&Path> {
        match &self.availability {
            ToolAvailability::Checking { path, .. } | ToolAvailability::Available { path, .. } => {
                Some(path)
            }
            _ => None,
        }
    }

    pub fn source(&self) -> Option<ToolSource> {
        match &self.availability {
            ToolAvailability::Checking { source, .. }
            | ToolAvailability::Available { source, .. }
            | ToolAvailability::Unavailable { source, .. } => Some(*source),
            ToolAvailability::NotIntegrated => None,
        }
    }
}

impl fmt::Display for ToolStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.kind.label();
        let custom = if self.source() == Some(ToolSource::Configured) {
            " (custom path)"
        } else {
            ""
        };
        match &self.availability {
            ToolAvailability::Checking { path, .. } => {
                write!(f, "{name} found at {}{custom}; checking", path.display())
            }
            ToolAvailability::Available { path, version, .. } => {
                write!(
                    f,
                    "{name} available at {}{custom}: {version}",
                    path.display()
                )
            }
            ToolAvailability::Unavailable { reason, .. } => {
                write!(f, "{name} unavailable{custom}: {reason}")
            }
            ToolAvailability::NotIntegrated => write!(f, "{name} integration not built yet"),
        }
    }
}

/// Resolves an executable name to a path. Implemented in infrastructure.
pub trait ExecutableLocator {
    /// `explicit` is a user-configured path which, when present, is the only
    /// candidate considered. Returns `None` unless the file exists and is
    /// executable.
    fn locate(&self, name: &str, explicit: Option<&Path>) -> Option<PathBuf>;
}

/// Runs a located tool to prove it works. Implemented in infrastructure.
pub trait ToolVerifier: Send + Sync {
    /// Resolves to the tool's version line, or a reason it isn't usable.
    fn verify(&self, kind: ToolKind, path: &Path) -> BoxFuture<Result<String, String>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolEvent {
    Verified {
        kind: ToolKind,
        path: PathBuf,
        result: Result<String, String>,
    },
}

#[cfg(test)]
impl ToolEvent {
    pub(crate) fn test_event() -> Self {
        ToolEvent::Verified {
            kind: ToolKind::Ffprobe,
            path: PathBuf::from("/bin/ffprobe"),
            result: Ok("ffprobe version test".into()),
        }
    }
}

pub struct ToolService {
    locator: Box<dyn ExecutableLocator>,
    verifier: Arc<dyn ToolVerifier>,
    background: Background,
}

impl ToolService {
    pub fn new(
        locator: Box<dyn ExecutableLocator>,
        verifier: Arc<dyn ToolVerifier>,
        background: Background,
    ) -> Self {
        Self {
            locator,
            verifier,
            background,
        }
    }

    /// Locates every tool and starts background verification of those
    /// found. Returns immediately.
    pub fn discover(&self, paths: &ToolPaths) -> Vec<ToolStatus> {
        [
            (ToolKind::Ffmpeg, paths.ffmpeg.as_deref()),
            (ToolKind::Ffprobe, paths.ffprobe.as_deref()),
            (ToolKind::YtDlp, paths.yt_dlp.as_deref()),
            (ToolKind::Libmpv, None),
        ]
        .into_iter()
        .map(|(kind, configured)| {
            let availability = self.locate(kind, configured);
            if let ToolAvailability::Checking { path, .. } = &availability {
                self.verify_in_background(kind, path.clone());
            }
            ToolStatus { kind, availability }
        })
        .collect()
    }

    fn locate(&self, kind: ToolKind, configured: Option<&Path>) -> ToolAvailability {
        let Some(name) = kind.executable() else {
            return ToolAvailability::NotIntegrated;
        };
        let source = if configured.is_some() {
            ToolSource::Configured
        } else {
            ToolSource::SystemPath
        };
        match (self.locator.locate(name, configured), configured) {
            (Some(path), _) => ToolAvailability::Checking { path, source },
            (None, Some(configured)) => ToolAvailability::Unavailable {
                source,
                reason: format!(
                    "configured path {} is not an executable file",
                    configured.display()
                ),
            },
            (None, None) => ToolAvailability::Unavailable {
                source,
                reason: "not found on PATH".into(),
            },
        }
    }

    fn verify_in_background(&self, kind: ToolKind, path: PathBuf) {
        let check = self.verifier.verify(kind, &path);
        let sink = self.background.sink();
        self.background.spawn(async move {
            let result = check.await;
            sink.send(ServiceEvent::Tool(ToolEvent::Verified {
                kind,
                path,
                result,
            }));
        });
    }

    /// Applies a verification result to `statuses`. Results for a tool
    /// that has since been re-located elsewhere are ignored. Returns the
    /// updated status, if any.
    pub fn apply(statuses: &mut [ToolStatus], event: ToolEvent) -> Option<&ToolStatus> {
        let ToolEvent::Verified { kind, path, result } = event;
        let status = statuses.iter_mut().find(|s| s.kind == kind)?;
        let source = match &status.availability {
            ToolAvailability::Checking {
                path: checking,
                source,
            } if *checking == path => *source,
            _ => return None,
        };
        status.availability = match result {
            Ok(version) => ToolAvailability::Available {
                path,
                source,
                version,
            },
            Err(reason) => ToolAvailability::Unavailable {
                source,
                reason: format!("{} failed its version check: {reason}", path.display()),
            },
        };
        Some(status)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use super::*;
    use crate::services::background::tests::background;

    /// Locator that "finds" only the listed names, under `/fake/bin`, and
    /// any configured path that doesn't contain "missing".
    pub(crate) struct FakeLocator(pub Vec<&'static str>);

    impl ExecutableLocator for FakeLocator {
        fn locate(&self, name: &str, explicit: Option<&Path>) -> Option<PathBuf> {
            if let Some(path) = explicit {
                return (!path.to_string_lossy().contains("missing")).then(|| path.to_path_buf());
            }
            self.0
                .contains(&name)
                .then(|| PathBuf::from("/fake/bin").join(name))
        }
    }

    /// Verifier that succeeds for every tool except the listed kinds.
    pub(crate) struct FakeVerifier(pub Vec<ToolKind>);

    impl ToolVerifier for FakeVerifier {
        fn verify(&self, kind: ToolKind, _path: &Path) -> BoxFuture<Result<String, String>> {
            let result = if self.0.contains(&kind) {
                Err("exit code 127".to_owned())
            } else {
                Ok(format!("{} version test", kind.label()))
            };
            Box::pin(async move { result })
        }
    }

    fn collect_events(
        events: &crate::services::background::ServiceEvents,
        count: usize,
    ) -> Vec<ToolEvent> {
        (0..count)
            .filter_map(|_| match events.recv_timeout(Duration::from_secs(5)) {
                Some(ServiceEvent::Tool(event)) => Some(event),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn located_tools_start_checking_and_get_verified() {
        let (_rt, bg, events) = background();
        let service = ToolService::new(
            Box::new(FakeLocator(vec!["ffmpeg", "ffprobe"])),
            Arc::new(FakeVerifier(vec![ToolKind::Ffmpeg])),
            bg,
        );
        let mut statuses = service.discover(&ToolPaths::default());
        assert!(matches!(
            statuses[0].availability,
            ToolAvailability::Checking {
                source: ToolSource::SystemPath,
                ..
            }
        ));
        assert_eq!(statuses[3].kind, ToolKind::Libmpv);
        assert_eq!(statuses[3].availability, ToolAvailability::NotIntegrated);

        for event in collect_events(&events, 2) {
            ToolService::apply(&mut statuses, event);
        }
        assert!(
            matches!(&statuses[0].availability, ToolAvailability::Unavailable { reason, .. } if reason.contains("failed its version check")),
            "a tool that fails to run is unavailable: {:?}",
            statuses[0]
        );
        assert!(statuses[1].is_available());
        assert_eq!(
            statuses[1].usable_path(),
            Some(Path::new("/fake/bin/ffprobe"))
        );
    }

    #[test]
    fn missing_tools_are_unavailable_without_a_check() {
        let (_rt, bg, events) = background();
        let service = ToolService::new(
            Box::new(FakeLocator(vec![])),
            Arc::new(FakeVerifier(vec![])),
            bg,
        );
        let statuses = service.discover(&ToolPaths::default());
        assert_eq!(
            statuses[1].availability,
            ToolAvailability::Unavailable {
                source: ToolSource::SystemPath,
                reason: "not found on PATH".into()
            }
        );
        assert_eq!(statuses[1].usable_path(), None);
        assert!(events.recv_timeout(Duration::from_millis(200)).is_none());
    }

    #[test]
    fn configured_paths_are_reported_as_custom() {
        let (_rt, bg, _events) = background();
        let service = ToolService::new(
            Box::new(FakeLocator(vec![])),
            Arc::new(FakeVerifier(vec![])),
            bg,
        );
        let paths = ToolPaths {
            ffmpeg: Some(PathBuf::from("/opt/missing/ffmpeg")),
            ffprobe: Some(PathBuf::from("/opt/ffprobe")),
            yt_dlp: None,
        };
        let statuses = service.discover(&paths);
        assert!(matches!(
            &statuses[0].availability,
            ToolAvailability::Unavailable { source: ToolSource::Configured, reason } if reason.contains("/opt/missing/ffmpeg")
        ));
        assert_eq!(
            statuses[1].availability,
            ToolAvailability::Checking {
                path: PathBuf::from("/opt/ffprobe"),
                source: ToolSource::Configured
            }
        );
        assert!(statuses[1].to_string().contains("custom path"));
    }

    #[test]
    fn stale_verification_results_are_ignored() {
        let mut statuses = vec![ToolStatus {
            kind: ToolKind::Ffprobe,
            availability: ToolAvailability::Checking {
                path: PathBuf::from("/new/ffprobe"),
                source: ToolSource::SystemPath,
            },
        }];
        let stale = ToolEvent::Verified {
            kind: ToolKind::Ffprobe,
            path: PathBuf::from("/old/ffprobe"),
            result: Ok("ffprobe version x".into()),
        };
        assert!(ToolService::apply(&mut statuses, stale).is_none());
        assert!(!statuses[0].is_available());
    }
}
