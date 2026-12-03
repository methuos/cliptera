//! Bounded diagnostics, real progress and graceful FFmpeg stop.
use super::process::{ProcessGroup, ProcessSpec};
use crate::services::operation::OperationControl;
use std::{collections::VecDeque, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub async fn run(
    spec: &ProcessSpec,
    control: &OperationControl,
    duration: Option<f64>,
    recording: bool,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let mut command = tokio::process::Command::from(spec.to_command());
    command
        .stdin(if recording {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start media tool: {e}"))?;
    let _group = ProcessGroup::new(child.id());
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut input = child.stdin.take();
    let mut stop = control.stop.clone();
    let collect = async {
        let stdout_task = async {
            let mut lines = BufReader::new(stdout).lines();
            let mut output = VecDeque::new();
            while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
                if let Some((text, percent)) = download_progress(&line) {
                    control.report(text, percent);
                } else if let Some(micros) = line
                    .strip_prefix("out_time_us=")
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    let seconds = micros as f64 / 1_000_000.0;
                    if recording {
                        control.report(format!("Recording · {:.0}s captured", seconds), None);
                    } else {
                        control.report(
                            "Processing video",
                            duration.filter(|d| *d > 0.0).map(|d| (seconds / d) as f32),
                        );
                    }
                } else {
                    if output.len() == 64 {
                        output.pop_front();
                    }
                    output.push_back(line);
                }
            }
            Ok::<_, String>(output.into_iter().collect::<Vec<_>>())
        };
        let stderr_task = async {
            let mut lines = BufReader::new(stderr).lines();
            let mut errors = VecDeque::new();
            while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
                // With --print, yt-dlp reports progress on stderr.
                if let Some((text, percent)) = download_progress(&line) {
                    control.report(text, percent);
                    continue;
                }
                if line.contains("CLIPTERA_PHASE:") {
                    control.report("Processing download…", None);
                    continue;
                }
                if errors.len() == 30 {
                    errors.pop_front();
                }
                errors.push_back(line);
            }
            Ok::<_, String>(errors.into_iter().collect::<Vec<_>>().join(" | "))
        };
        let wait = async {
            if !recording {
                return child.wait().await.map_err(|e| e.to_string());
            }
            let requested = async {
                loop {
                    if *stop.borrow() {
                        return;
                    }
                    if stop.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            };
            tokio::select! {
                result = child.wait() => result.map_err(|e| e.to_string()),
                _ = requested => {
                    control.report("Finishing recording…", None);
                    if let Some(stdin) = &mut input { stdin.write_all(b"q\n").await.map_err(|e| format!("Could not stop recording cleanly: {e}"))?; }
                    tokio::time::timeout(Duration::from_secs(30), child.wait()).await.map_err(|_| "Recording did not finish within 30 seconds".to_owned())?.map_err(|e| e.to_string())
                }
            }
        };
        let (output, errors, status) = tokio::try_join!(stdout_task, stderr_task, wait)?;
        if !status.success() {
            return Err(format!("Media tool failed ({status}): {errors}"));
        }
        Ok(output)
    };
    tokio::time::timeout(timeout, collect)
        .await
        .map_err(|_| "Media operation timed out".to_owned())?
}
/// What a line of yt-dlp's says about a download: how fast it is and how long
/// it still takes, where that is known, and how much is done.
fn download_progress(line: &str) -> Option<(String, Option<f32>)> {
    let mut parts = line.split_once("CLIPTERA_PROGRESS:")?.1.split('|');
    let mut next = || {
        let part = parts.next().unwrap_or_default().trim();
        (!part.is_empty() && !part.starts_with("N") && !part.contains("nknown")).then_some(part)
    };
    let fraction = next()
        .and_then(|text| text.trim_end_matches('%').trim().parse::<f32>().ok())
        .filter(|p| p.is_finite())
        .map(|p| (p / 100.0).clamp(0.0, 1.0));
    let mut text = "Downloading".to_owned();
    if let Some(speed) = next() {
        text.push_str(" · ");
        text.push_str(speed.strip_prefix('~').unwrap_or(speed).trim());
    }
    if let Some(left) = next() {
        text.push_str(&format!(" · {left} left"));
    }
    if fraction.is_none() {
        text.push_str(" · total size unavailable");
    }
    Some((text, fraction))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_uses_reported_numbers_only() {
        let read = download_progress;
        let text = |s: &str| s.to_owned();
        assert_eq!(
            read("CLIPTERA_PROGRESS: 42.5%|   3.21MiB/s|00:12"),
            Some((text("Downloading · 3.21MiB/s · 00:12 left"), Some(0.425)))
        );
        assert_eq!(
            read("CLIPTERA_PROGRESS:100.0%|Unknown B/s|Unknown"),
            Some((text("Downloading"), Some(1.0)))
        );
        assert_eq!(
            read("CLIPTERA_PROGRESS: NA|1.00MiB/s|NA"),
            Some((
                text("Downloading · 1.00MiB/s · total size unavailable"),
                None
            ))
        );
        assert_eq!(
            read("CLIPTERA_PROGRESS: NaN%"),
            Some((text("Downloading · total size unavailable"), None))
        );
        assert_eq!(read("[download] Destination: x"), None);
    }
}
