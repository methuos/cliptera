//! Runs the real yt-dlp without network access.
//!
//! Online platforms can't be reached from CI or test sandboxes, so these
//! tests use what yt-dlp can do offline:
//!
//! * inspect a local fixture through a `file://` URL (enabled here only,
//!   with `--enable-file-urls`; Cliptera itself never passes that flag),
//! * reject an invalid URL with its real error message.
//!
//! Skipped if yt-dlp isn't on `PATH`; set `CLIPTERA_REQUIRE_YT_DLP=1` to make
//! that a failure.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cliptera::infrastructure::tool_locator::PathLocator;
use cliptera::infrastructure::tool_verifier::ProcessToolVerifier;
use cliptera::infrastructure::ytdlp::{run_inspection, YtDlp};
use cliptera::services::source::SourceError;
use cliptera::services::tools::{ExecutableLocator, ToolKind, ToolVerifier};

const TIMEOUT: Duration = Duration::from_secs(60);

fn yt_dlp() -> Option<PathBuf> {
    let found = PathLocator::from_env().locate("yt-dlp", None);
    if found.is_none() {
        if std::env::var_os("CLIPTERA_REQUIRE_YT_DLP").is_some() {
            panic!("yt-dlp is required but was not found on PATH");
        }
        eprintln!("skipping: yt-dlp not found on PATH");
    }
    found
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn fixture_url(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    url::Url::from_file_path(path)
        .expect("absolute fixture path")
        .into()
}

#[test]
fn verifies_the_real_yt_dlp_binary() {
    let Some(tool) = yt_dlp() else { return };
    let version = runtime()
        .block_on(ProcessToolVerifier.verify(ToolKind::YtDlp, &tool))
        .expect("yt-dlp --version succeeds");
    assert!(version.starts_with("yt-dlp 20"), "{version}");
}

#[test]
fn inspects_a_local_file_url_without_downloading() {
    let Some(tool) = yt_dlp() else { return };
    let mut spec = YtDlp::new(tool).inspect_command(&fixture_url("video_audio.mp4"));
    let end_of_options = spec.args.iter().position(|a| a == "--").unwrap();
    spec.args
        .insert(end_of_options, OsString::from("--enable-file-urls"));

    let info = runtime().block_on(run_inspection(&spec, TIMEOUT)).unwrap();
    assert_eq!(info.title.as_deref(), Some("video_audio"));
    assert_eq!(info.extractor.as_deref(), Some("Generic"));
    assert!(info.format_count >= 1);
    assert!(info
        .webpage_url
        .as_deref()
        .is_some_and(|u| u.ends_with("video_audio.mp4")));
}

#[test]
fn cliptera_arguments_refuse_file_urls() {
    let Some(tool) = yt_dlp() else { return };
    let spec = YtDlp::new(tool).inspect_command(&fixture_url("video_audio.mp4"));
    let err = runtime()
        .block_on(run_inspection(&spec, TIMEOUT))
        .unwrap_err();
    assert!(
        matches!(&err, SourceError::Unsupported(message) if message.contains("file://")),
        "{err:?}"
    );
}

#[test]
fn invalid_urls_are_reported_as_unsupported() {
    let Some(tool) = yt_dlp() else { return };
    let spec = YtDlp::new(tool).inspect_command("notaurl");
    let err = runtime()
        .block_on(run_inspection(&spec, TIMEOUT))
        .unwrap_err();
    assert!(
        matches!(&err, SourceError::Unsupported(message) if message.contains("not a valid URL")),
        "{err:?}"
    );
}
