//! Media ingestion: validating a path and inspecting it in the background.
//!
//! [`MediaProbe`] is the port implemented by `infrastructure::ffprobe`.
//! [`MediaService::open`] returns immediately; the result arrives later as
//! [`MediaEvent`]s through the service event channel.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;

use super::background::{Background, BoxFuture, ServiceEvent};
use crate::domain::Media;

/// Inspects a media file with an external tool.
pub trait MediaProbe: Send + Sync {
    /// Runs the inspector at `tool` against `media`. Must not block: the
    /// returned future is polled on the background runtime.
    fn probe(&self, tool: &Path, media: &Path) -> BoxFuture<Result<Media, ProbeError>>;
}

/// Why inspecting a file with ffprobe failed. Carries the technical detail
/// for the log; see [`MediaLoadError::user_message`] for UI text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProbeError {
    #[error("could not run ffprobe: {0}")]
    Launch(String),
    #[error("ffprobe did not finish within {0} s")]
    TimedOut(u64),
    #[error("ffprobe failed ({}): {message}{}", exit_label(*.exit_code), stderr_suffix(.stderr))]
    Failed {
        exit_code: Option<i32>,
        message: String,
        stderr: String,
    },
    #[error("unable to parse media information: {0}")]
    InvalidOutput(String),
    #[error("the file contains no audio or video streams")]
    NoMediaStreams,
    #[error("unsupported media: {0}")]
    Unsupported(String),
}

fn exit_label(code: Option<i32>) -> String {
    code.map_or_else(
        || "terminated by signal".to_owned(),
        |c| format!("exit code {c}"),
    )
}

fn stderr_suffix(stderr: &str) -> String {
    if stderr.is_empty() {
        String::new()
    } else {
        format!(" [stderr: {}]", stderr.replace('\n', " | "))
    }
}

/// Why a file could not be opened. `Display` gives technical detail for
/// logs and diagnostics; [`Self::user_message`] gives plain UI text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaLoadError {
    #[error("{} does not exist", .0.display())]
    NotFound(PathBuf),
    #[error("{} is not a regular file", .0.display())]
    NotAFile(PathBuf),
    #[error("permission denied reading {}", .0.display())]
    PermissionDenied(PathBuf),
    #[error("could not read {}: {detail}", path.display())]
    Unreadable { path: PathBuf, detail: String },
    #[error("{0}")]
    ToolUnavailable(String),
    #[error(transparent)]
    Probe(#[from] ProbeError),
}

impl MediaLoadError {
    /// One-line headline shown in the UI.
    pub const TITLE: &'static str = "Unable to read this video";

    /// Plain-language explanation for the UI.
    pub fn user_message(&self) -> String {
        match self {
            MediaLoadError::NotFound(_) => {
                "The file doesn't exist. It may have been moved or deleted.".into()
            }
            MediaLoadError::NotAFile(_) => "That's a folder, not a video file.".into(),
            MediaLoadError::PermissionDenied(_) => {
                "You don't have permission to read this file.".into()
            }
            MediaLoadError::Unreadable { .. } => "The file couldn't be read from disk.".into(),
            MediaLoadError::ToolUnavailable(_) => {
                "ffprobe isn't available, so Cliptera can't inspect videos. Install FFmpeg \
                 (which includes ffprobe) or fix the configured ffprobe path, then restart \
                 Cliptera."
                    .into()
            }
            MediaLoadError::Probe(probe) => match probe {
                ProbeError::Launch(_) => "ffprobe couldn't be started.".into(),
                ProbeError::TimedOut(_) => "Reading the media information took too long.".into(),
                ProbeError::Failed { .. } => {
                    "This file isn't a video Cliptera can read, or it is damaged.".into()
                }
                ProbeError::InvalidOutput(_) => {
                    "ffprobe returned media information Cliptera couldn't understand.".into()
                }
                ProbeError::NoMediaStreams => "The file doesn't contain any video or audio.".into(),
                ProbeError::Unsupported(reason) => format!("This file isn't supported: {reason}."),
            },
        }
    }
}

/// Identifies one open request, so results for a file the user has since
/// replaced can be recognised and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaRequestId(u64);

impl fmt::Display for MediaRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaEvent {
    /// The path exists, is a regular file, and can be opened; inspection is
    /// starting.
    Validated { request: MediaRequestId },
    Finished {
        request: MediaRequestId,
        result: Result<Media, MediaLoadError>,
    },
}

pub struct MediaService {
    probe: Arc<dyn MediaProbe>,
    background: Background,
    next_request: u64,
}

impl MediaService {
    pub fn new(probe: Arc<dyn MediaProbe>, background: Background) -> Self {
        Self {
            probe,
            background,
            next_request: 0,
        }
    }

    /// Starts validating and inspecting `path` with the ffprobe at `tool`.
    /// Returns immediately.
    pub fn open(&mut self, path: PathBuf, tool: PathBuf) -> MediaRequestId {
        self.next_request += 1;
        let request = MediaRequestId(self.next_request);
        let probe = Arc::clone(&self.probe);
        let sink = self.background.sink();

        self.background.spawn(async move {
            let result = async {
                validate_path(&path).await?;
                sink.send(ServiceEvent::Media(MediaEvent::Validated { request }));
                Ok(probe.probe(&tool, &path).await?)
            }
            .await;
            sink.send(ServiceEvent::Media(MediaEvent::Finished {
                request,
                result,
            }));
        });
        request
    }
}

/// Checks that `path` is an existing, readable regular file.
pub async fn validate_path(path: &Path) -> Result<(), MediaLoadError> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|err| io_error(path, &err))?;
    if !metadata.is_file() {
        return Err(MediaLoadError::NotAFile(path.to_path_buf()));
    }
    tokio::fs::File::open(path)
        .await
        .map_err(|err| io_error(path, &err))?;
    Ok(())
}

fn io_error(path: &Path, err: &io::Error) -> MediaLoadError {
    match err.kind() {
        io::ErrorKind::NotFound => MediaLoadError::NotFound(path.to_path_buf()),
        io::ErrorKind::PermissionDenied => MediaLoadError::PermissionDenied(path.to_path_buf()),
        _ => MediaLoadError::Unreadable {
            path: path.to_path_buf(),
            detail: err.to_string(),
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use super::*;
    use crate::domain::media::tests::bare_media;
    use crate::services::background::tests::background;

    pub(crate) fn request_id(raw: u64) -> MediaRequestId {
        MediaRequestId(raw)
    }

    /// Returns a fixed result for every probe.
    pub(crate) struct FakeProbe(pub Result<Media, ProbeError>);

    impl MediaProbe for FakeProbe {
        fn probe(&self, _tool: &Path, media: &Path) -> BoxFuture<Result<Media, ProbeError>> {
            let result = self.0.clone().map(|mut m| {
                m.path = media.to_path_buf();
                m
            });
            Box::pin(async move { result })
        }
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn validate_rejects_missing_paths_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.mp4");
        assert_eq!(
            block_on(validate_path(&missing)),
            Err(MediaLoadError::NotFound(missing.clone()))
        );
        assert_eq!(
            block_on(validate_path(dir.path())),
            Err(MediaLoadError::NotAFile(dir.path().to_path_buf()))
        );
        let file = dir.path().join("clip.mp4");
        std::fs::write(&file, b"data").unwrap();
        assert_eq!(block_on(validate_path(&file)), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn validate_reports_permission_errors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("locked.mp4");
        std::fs::write(&file, b"data").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root can read anything, so the check is only meaningful otherwise.
        if std::fs::File::open(&file).is_err() {
            assert_eq!(
                block_on(validate_path(&file)),
                Err(MediaLoadError::PermissionDenied(file.clone()))
            );
        }
    }

    fn next_events(events: &crate::services::background::ServiceEvents) -> Vec<MediaEvent> {
        let mut out = Vec::new();
        while let Some(ServiceEvent::Media(event)) = events.recv_timeout(Duration::from_secs(5)) {
            let finished = matches!(event, MediaEvent::Finished { .. });
            out.push(event);
            if finished {
                break;
            }
        }
        out
    }

    #[test]
    fn open_reports_validation_then_result() {
        let (_rt, background, events) = background();
        let mut service = MediaService::new(
            Arc::new(FakeProbe(Ok(bare_media("ignored", 1_000)))),
            background,
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("clip.mp4");
        std::fs::write(&file, b"data").unwrap();

        let request = service.open(file.clone(), PathBuf::from("ffprobe"));
        let received = next_events(&events);
        assert_eq!(received.len(), 2);
        assert_eq!(received[0], MediaEvent::Validated { request });
        match &received[1] {
            MediaEvent::Finished {
                request: r,
                result: Ok(media),
            } => {
                assert_eq!(*r, request);
                assert_eq!(media.path, file);
            }
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn open_of_invalid_path_skips_probe() {
        let (_rt, background, events) = background();
        let mut service = MediaService::new(
            Arc::new(FakeProbe(Err(ProbeError::NoMediaStreams))),
            background,
        );
        let missing = PathBuf::from("/definitely/not/here.mp4");
        let request = service.open(missing.clone(), PathBuf::from("ffprobe"));
        assert_eq!(
            next_events(&events),
            vec![MediaEvent::Finished {
                request,
                result: Err(MediaLoadError::NotFound(missing)),
            }]
        );
    }

    #[test]
    fn probe_failures_are_forwarded() {
        let (_rt, background, events) = background();
        let mut service = MediaService::new(
            Arc::new(FakeProbe(Err(ProbeError::NoMediaStreams))),
            background,
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("empty.mkv");
        std::fs::write(&file, b"data").unwrap();
        let first = service.open(file.clone(), PathBuf::from("ffprobe"));
        let received = next_events(&events);
        assert_eq!(
            received.last(),
            Some(&MediaEvent::Finished {
                request: first,
                result: Err(MediaLoadError::Probe(ProbeError::NoMediaStreams)),
            })
        );
        let second = service.open(file, PathBuf::from("ffprobe"));
        assert_ne!(first, second, "request ids are unique");
    }

    #[test]
    fn errors_have_technical_and_user_text() {
        let err = MediaLoadError::Probe(ProbeError::Failed {
            exit_code: Some(1),
            message: "Invalid data found when processing input".into(),
            stderr: "moov atom not found".into(),
        });
        assert_eq!(
            err.to_string(),
            "ffprobe failed (exit code 1): Invalid data found when processing input \
             [stderr: moov atom not found]"
        );
        assert!(err.user_message().contains("isn't a video"));
        assert!(!MediaLoadError::ToolUnavailable("x".into())
            .user_message()
            .is_empty());
    }
}
