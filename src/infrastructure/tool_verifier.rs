//! Verifies external tools by actually running them.

use std::path::Path;
use std::time::Duration;

use crate::infrastructure::ffmpeg::Ffmpeg;
use crate::infrastructure::ffprobe::Ffprobe;
use crate::infrastructure::process::{self, ProcessSpec};
use crate::infrastructure::ytdlp::YtDlp;
use crate::services::background::BoxFuture;
use crate::services::tools::{ToolKind, ToolVerifier};

/// As long as when they are installed: on a slow or busy computer yt-dlp
/// takes many seconds the first time.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs the tool's version command and checks the answer:
///
/// * FFmpeg / ffprobe: `-hide_banner -version` must start with
///   `ffmpeg version` / `ffprobe version`.
/// * yt-dlp: `--version` must print a release version such as `2026.08.19`.
#[derive(Debug, Default, Clone)]
pub struct ProcessToolVerifier;

impl ToolVerifier for ProcessToolVerifier {
    fn verify(&self, kind: ToolKind, path: &Path) -> BoxFuture<Result<String, String>> {
        let spec: Option<ProcessSpec> = match kind {
            ToolKind::Ffmpeg => Some(Ffmpeg::new(path.to_path_buf()).version_command()),
            ToolKind::Ffprobe => Some(Ffprobe::new(path.to_path_buf()).version_command()),
            ToolKind::YtDlp => Some(YtDlp::new(path.to_path_buf()).version_command()),
            ToolKind::Libmpv => None,
        };
        let expected = kind.executable().unwrap_or_default();
        Box::pin(async move {
            let spec = spec.ok_or_else(|| "cannot be verified by running it".to_owned())?;
            let output = process::run(&spec, VERSION_TIMEOUT)
                .await
                .map_err(|err| err.to_string())?;
            if !output.status.success() {
                return Err(format!(
                    "the version check exited with {}",
                    output
                        .status
                        .code()
                        .map_or_else(|| "a signal".to_owned(), |c| format!("code {c}"))
                ));
            }
            if kind == ToolKind::YtDlp {
                yt_dlp_version(&output.stdout)
            } else {
                version_line(&output.stdout, expected)
            }
        })
    }
}

/// Extracts e.g. `ffprobe version 6.1.1-3ubuntu5` from `-version` output.
fn version_line(stdout: &[u8], expected: &str) -> Result<String, String> {
    let text = String::from_utf8_lossy(stdout);
    let first = text.lines().next().unwrap_or_default().trim();
    let prefix = format!("{expected} version");
    if !first.starts_with(&prefix) {
        return Err(format!(
            "does not identify itself as {expected} (got {:?})",
            first.chars().take(80).collect::<String>()
        ));
    }
    let version = first.split(" Copyright").next().unwrap_or(first).trim();
    Ok(version.to_owned())
}

/// yt-dlp prints only its release version (`2026.08.19`, or with a
/// suffix for nightly builds, `2026.08.19.232255`).
fn yt_dlp_version(stdout: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(stdout);
    let first = text.lines().next().unwrap_or_default().trim();
    let mut parts = first.split('.');
    let looks_like_release = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(y), Some(m), Some(d))
            if y.len() == 4
                && [y, m, d].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    );
    if looks_like_release {
        Ok(format!("yt-dlp {first}"))
    } else {
        Err(format!(
            "does not identify itself as yt-dlp (got {:?})",
            first.chars().take(80).collect::<String>()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line_is_extracted_and_checked() {
        assert_eq!(
            version_line(
                b"ffprobe version 6.1.1-3ubuntu5 Copyright (c) 2007-2023 the FFmpeg developers\nbuilt with gcc",
                "ffprobe"
            ),
            Ok("ffprobe version 6.1.1-3ubuntu5".to_owned())
        );
        assert!(version_line(b"ffmpeg version 6.1", "ffprobe").is_err());
        assert!(version_line(b"", "ffmpeg").is_err());
    }

    #[test]
    fn yt_dlp_version_is_checked() {
        assert_eq!(
            yt_dlp_version(b"2026.08.19\n"),
            Ok("yt-dlp 2026.08.19".into())
        );
        assert_eq!(
            yt_dlp_version(b"2026.08.19.232255\n"),
            Ok("yt-dlp 2026.08.19.232255".into())
        );
        assert!(yt_dlp_version(b"--ignore-config --version\n").is_err());
        assert!(yt_dlp_version(b"").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_ffmpeg_programs_are_rejected() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // `/bin/echo -hide_banner -version` runs but isn't ffprobe.
        let result =
            runtime.block_on(ProcessToolVerifier.verify(ToolKind::Ffprobe, Path::new("/bin/echo")));
        assert!(result.unwrap_err().contains("does not identify itself"));
        let result = runtime.block_on(
            ProcessToolVerifier.verify(ToolKind::Ffprobe, Path::new("/nonexistent/ffprobe")),
        );
        assert!(result.is_err());
    }
}
