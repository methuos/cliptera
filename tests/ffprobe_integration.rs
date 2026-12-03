//! Runs the real ffprobe against small media fixtures in `tests/fixtures`.
//!
//! The fixtures were generated locally with FFmpeg's built-in test sources
//! (`testsrc2`, `sine`); see `tests/fixtures/README.md`. No network access
//! is needed.
//!
//! If ffprobe is not on `PATH` these tests are skipped with a message. Set
//! `CLIPTERA_REQUIRE_FFPROBE=1` to make a missing ffprobe a failure (CI).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cliptera::domain::media::Rational;
use cliptera::domain::Timecode;
use cliptera::infrastructure::ffprobe::FfprobeProbe;
use cliptera::infrastructure::tool_locator::PathLocator;
use cliptera::infrastructure::tool_verifier::ProcessToolVerifier;
use cliptera::services::background::{Background, ServiceEvent};
use cliptera::services::media::{MediaEvent, MediaLoadError, MediaProbe, MediaService, ProbeError};
use cliptera::services::tools::{ExecutableLocator, ToolKind, ToolVerifier};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn ffprobe() -> Option<PathBuf> {
    let found = PathLocator::from_env().locate("ffprobe", None);
    if found.is_none() {
        if std::env::var_os("CLIPTERA_REQUIRE_FFPROBE").is_some() {
            panic!("ffprobe is required but was not found on PATH");
        }
        eprintln!("skipping: ffprobe not found on PATH");
    }
    found
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

fn probe(tool: &Path, media: &Path) -> Result<cliptera::domain::Media, ProbeError> {
    runtime().block_on(FfprobeProbe::default().probe(tool, media))
}

#[test]
fn verifies_the_real_ffprobe_binary() {
    let Some(tool) = ffprobe() else { return };
    let version = runtime()
        .block_on(ProcessToolVerifier.verify(ToolKind::Ffprobe, &tool))
        .expect("ffprobe -version succeeds");
    assert!(version.starts_with("ffprobe version"), "{version}");
}

#[test]
fn inspects_video_with_audio() {
    let Some(tool) = ffprobe() else { return };
    let media = probe(&tool, &fixture("video_audio.mp4")).unwrap();
    assert_eq!(media.file_name(), "video_audio.mp4");
    assert!(media.has_video() && media.has_audio());
    assert_eq!(media.resolution(), Some((160, 90)));
    assert_eq!(media.video_codec(), Some("h264"));
    assert_eq!(media.audio_codec(), Some("aac"));
    assert_eq!(media.frame_rate(), Rational::new(25, 1));
    assert_eq!(media.duration, Some(Timecode::from_millis(1_000)));
    assert_eq!(
        media.primary_video().unwrap().pixel_format.as_deref(),
        Some("yuv420p")
    );
    let audio = media.primary_audio().unwrap();
    assert_eq!(audio.sample_rate, Some(48_000));
    assert_eq!(audio.channels, Some(2));
    assert_eq!(media.size_bytes, Some(fixture_size("video_audio.mp4")));
    assert!(media.bit_rate.is_some());
    assert!(media
        .format_name
        .as_deref()
        .is_some_and(|f| f.contains("mp4")));
}

#[test]
fn inspects_video_only() {
    let Some(tool) = ffprobe() else { return };
    let media = probe(&tool, &fixture("video_only.mkv")).unwrap();
    assert!(media.has_video());
    assert!(!media.has_audio());
    assert_eq!(media.resolution(), Some((64, 36)));
    assert_eq!(media.frame_rate(), Rational::new(30_000, 1_001));
    assert!(media.duration.is_some());
}

#[test]
fn inspects_audio_only() {
    let Some(tool) = ffprobe() else { return };
    let media = probe(&tool, &fixture("audio_only.mp3")).unwrap();
    assert!(!media.has_video());
    assert!(media.has_audio());
    assert_eq!(media.audio_codec(), Some("mp3"));
    assert_eq!(media.primary_audio().unwrap().channels, Some(1));
    assert_eq!(media.resolution(), None);
}

#[test]
fn non_media_file_fails_with_ffprobe_error() {
    let Some(tool) = ffprobe() else { return };
    let err = probe(&tool, &fixture("not_media.mp4")).unwrap_err();
    match err {
        ProbeError::Failed {
            exit_code, message, ..
        } => {
            assert_eq!(exit_code, Some(1));
            assert!(message.contains("Invalid data"), "{message}");
        }
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn file_names_are_passed_safely() {
    let Some(tool) = ffprobe() else { return };
    let dir = tempfile::tempdir().unwrap();
    // Leading dash, spaces, shell metacharacters and a protocol-like prefix.
    let tricky = dir.path().join("-concat: my clip; $(echo hi) 'x'.mp4");
    std::fs::copy(fixture("video_audio.mp4"), &tricky).unwrap();
    let media = probe(&tool, &tricky).unwrap();
    assert_eq!(media.path, tricky);
    assert_eq!(media.resolution(), Some((160, 90)));
}

#[test]
fn media_service_end_to_end() {
    let Some(tool) = ffprobe() else { return };
    let rt = runtime();
    let (background, events) = Background::new(rt.handle().clone());
    let mut service = MediaService::new(Arc::new(FfprobeProbe::default()), background);

    let request = service.open(fixture("video_audio.mp4"), tool.clone());
    let mut received = Vec::new();
    while let Some(ServiceEvent::Media(event)) = events.recv_timeout(Duration::from_secs(30)) {
        let done = matches!(event, MediaEvent::Finished { .. });
        received.push(event);
        if done {
            break;
        }
    }
    assert_eq!(received.first(), Some(&MediaEvent::Validated { request }));
    assert!(matches!(
        received.last(),
        Some(MediaEvent::Finished { result: Ok(media), .. }) if media.resolution() == Some((160, 90))
    ));

    let missing = fixture("does_not_exist.mp4");
    service.open(missing.clone(), tool);
    match events.recv_timeout(Duration::from_secs(30)) {
        Some(ServiceEvent::Media(MediaEvent::Finished { result, .. })) => {
            assert_eq!(result, Err(MediaLoadError::NotFound(missing)));
        }
        other => panic!("unexpected event {other:?}"),
    }
}

fn fixture_size(name: &str) -> u64 {
    std::fs::metadata(fixture(name)).unwrap().len()
}
