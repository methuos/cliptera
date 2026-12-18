//! ffprobe integration: builds the inspection command, runs it through the
//! shared process runner, and parses the JSON result.

mod json;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use json::{parse_error, parse_output};

use crate::domain::Media;
use crate::infrastructure::process::{self, ProcessError, ProcessSpec};
use crate::services::background::BoxFuture;
use crate::services::media::{MediaProbe, ProbeError};

/// How long ffprobe may take before it is killed. Inspection only reads
/// container headers, so this is generous even for slow network drives.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct Ffprobe {
    binary: PathBuf,
}

impl Ffprobe {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// ```text
    /// ffprobe -hide_banner -v error -print_format json
    ///         -show_format -show_streams -show_error -i file:<path>
    /// ```
    ///
    /// * `-v error` keeps stderr to real problems only.
    /// * `-print_format json` gives machine-readable output on stdout.
    /// * `-show_error` reports failures as JSON too, so the reason can be
    ///   extracted without scraping human-readable text.
    /// * `-i file:<path>` forces the local-file protocol, so a file name
    ///   that starts with `-` or looks like a URL (`concat:`, `http:`) is
    ///   still treated as a plain file name.
    pub fn inspect_command(&self, media: &Path) -> ProcessSpec {
        let mut input = OsString::from("file:");
        input.push(media.as_os_str());
        self.inspect_input(input)
    }

    /// The same for what Cliptera itself serves at `link`.
    pub fn inspect_link(&self, link: &str) -> ProcessSpec {
        self.inspect_input(link.into())
    }

    fn inspect_input(&self, input: OsString) -> ProcessSpec {
        ProcessSpec::new(&self.binary)
            .args([
                "-hide_banner",
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "-show_error",
                "-i",
            ])
            .arg(input)
    }

    /// `ffprobe -hide_banner -version`, used to verify the binary runs.
    pub fn version_command(&self) -> ProcessSpec {
        ProcessSpec::new(&self.binary).args(["-hide_banner", "-version"])
    }
}

/// [`MediaProbe`] implementation that runs a real ffprobe executable.
#[derive(Debug, Clone)]
pub struct FfprobeProbe {
    timeout: Duration,
}

impl FfprobeProbe {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl Default for FfprobeProbe {
    fn default() -> Self {
        Self::new(DEFAULT_TIMEOUT)
    }
}

impl MediaProbe for FfprobeProbe {
    fn probe(&self, tool: &Path, media: &Path) -> BoxFuture<Result<Media, ProbeError>> {
        let spec = Ffprobe::new(tool.to_path_buf()).inspect_command(media);
        let media = media.to_path_buf();
        let timeout = self.timeout;
        Box::pin(async move {
            tracing::info!("Probing media with ffprobe");
            tracing::debug!(command = %spec.display(), "Running ffprobe");
            let result = run_probe(&spec, &media, timeout).await;
            match &result {
                Ok(_) => tracing::debug!("ffprobe finished"),
                Err(err @ ProbeError::InvalidOutput(_)) => tracing::error!("{err}"),
                Err(err) => tracing::error!("{err}"),
            }
            result
        })
    }
}

async fn run_probe(
    spec: &ProcessSpec,
    media: &Path,
    timeout: Duration,
) -> Result<Media, ProbeError> {
    let output = process::run(spec, timeout).await.map_err(|err| match err {
        ProcessError::TimedOut { timeout, .. } => ProbeError::TimedOut(timeout.as_secs()),
        other => ProbeError::Launch(other.to_string()),
    })?;

    if !output.status.success() {
        let stderr = output.stderr_text();
        let message = parse_error(&output.stdout)
            .or_else(|| stderr.lines().last().map(str::to_owned))
            .unwrap_or_else(|| "no error message".into());
        return Err(ProbeError::Failed {
            exit_code: output.status.code(),
            message,
            stderr,
        });
    }
    parse_output(&output.stdout, media)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_command_passes_path_as_single_argument() {
        let probe = Ffprobe::new(PathBuf::from("/usr/bin/ffprobe"));
        let spec = probe.inspect_command(Path::new("/videos/-my clip; (1).mp4"));
        assert_eq!(spec.program, PathBuf::from("/usr/bin/ffprobe"));
        assert_eq!(
            spec.args.last(),
            Some(&OsString::from("file:/videos/-my clip; (1).mp4"))
        );
        let args: Vec<_> = spec.args.iter().map(|a| a.to_string_lossy()).collect();
        for required in [
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_error",
        ] {
            assert!(args.iter().any(|a| a == required), "missing {required}");
        }
        assert_eq!(args[args.len() - 2], "-i");
    }

    #[cfg(unix)]
    #[test]
    fn failing_tool_is_reported_with_exit_code() {
        // `false` stands in for an ffprobe that exits non-zero without output.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = runtime
            .block_on(FfprobeProbe::default().probe(Path::new("false"), Path::new("x.mp4")))
            .unwrap_err();
        assert!(matches!(
            err,
            ProbeError::Failed {
                exit_code: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn missing_tool_is_a_launch_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = runtime
            .block_on(
                FfprobeProbe::default()
                    .probe(Path::new("/definitely/not/ffprobe"), Path::new("x.mp4")),
            )
            .unwrap_err();
        assert!(matches!(err, ProbeError::Launch(_)));
    }
}
