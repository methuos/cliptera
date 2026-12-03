//! Recording a live stream that drops, comes back, ends, or is interrupted,
//! with real FFmpeg and a stream served from this machine.
#![cfg(unix)]

#[path = "support/live.rs"]
mod live;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cliptera::domain::source::SourceUrl;
use cliptera::domain::VideoQuality;
use cliptera::infrastructure::ytdlp::record::{record, recover, Patience};
use cliptera::services::background::{Background, ServiceEvent, ServiceEvents};
use cliptera::services::operation::{Operation, OperationControl};
use cliptera::services::source::{OnlineOperationKind, OnlineTransferRequest, SourceEvent};
use live::LiveServer;

fn available() -> bool {
    let encoder = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
    let available = encoder
        && Command::new("ffprobe").arg("-version").output().is_ok()
        && Command::new("yt-dlp").arg("--version").output().is_ok();
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg with libx264, ffprobe and yt-dlp required"
    );
    available
}

struct Recorder {
    dir: tempfile::TempDir,
    server: LiveServer,
    tool: PathBuf,
    runtime: tokio::runtime::Runtime,
    background: Background,
    events: ServiceEvents,
}

impl Recorder {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server = LiveServer::new(dir.path(), 30, 120);
        let tool = server.yt_dlp(dir.path()).join("yt-dlp");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (background, events) = Background::new(runtime.handle().clone());
        Self {
            dir,
            server,
            tool,
            runtime,
            background,
            events,
        }
    }

    fn out(&self) -> PathBuf {
        // A folder name that must never be read as a URL or filter.
        self.dir.path().join("out #1 ?a=b")
    }

    fn request(&self) -> OnlineTransferRequest {
        OnlineTransferRequest {
            kind: OnlineOperationKind::Record,
            output_dir: self.out(),
            name: "Streamer 2026-12-01".into(),
            quality: VideoQuality::Best,
            audio_only: false,
            vertical: false,
            ffmpeg: Some("ffmpeg".into()),
            ffprobe: "ffprobe".into(),
        }
    }

    /// Records while `script` does things to the stream; it returns whether
    /// the recording is to be stopped then.
    fn record(&self, script: impl FnOnce(&LiveServer) -> bool) -> Result<PathBuf, String> {
        let (stop, control) = OperationControl::new(Operation::Record(1), self.background.sink());
        let (tool, request) = (self.tool.clone(), self.request());
        let task = self.runtime.spawn(async move {
            let url = SourceUrl::parse("https://www.twitch.tv/teststreamer").unwrap();
            let patience = Patience {
                pause: Duration::from_millis(500),
                give_up: Duration::from_secs(4),
            };
            record(
                &tool,
                &url,
                &request,
                Path::new("ffmpeg"),
                &control,
                patience,
            )
            .await
        });
        if script(&self.server) {
            stop.send(true).unwrap();
        }
        self.runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(60), task).await })
            .expect("recording must finish")
            .unwrap()
    }

    fn seconds(&self, path: &Path) -> f64 {
        let out = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.out())
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn phases(&self) -> Vec<String> {
        self.events
            .drain()
            .into_iter()
            .filter_map(|event| match event {
                ServiceEvent::Source(SourceEvent::Progress { phase, .. }) => Some(phase),
                _ => None,
            })
            .collect()
    }
}

fn wait(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds));
}

#[test]
fn stopping_saves_exactly_what_was_recorded() {
    if !available() {
        return;
    }
    let r = Recorder::new();
    let saved = r
        .record(|_| {
            wait(6.0);
            true
        })
        .unwrap();
    assert_eq!(saved, r.out().join("Streamer 2026-12-01.mp4"));
    let seconds = r.seconds(&saved);
    assert!((5.0..11.0).contains(&seconds), "{seconds}");
    let phases = r.phases();
    assert!(
        phases.iter().any(|p| p.starts_with("Recording · 0:00:0")),
        "{phases:?}"
    );
    assert_eq!(
        r.files(),
        ["Streamer 2026-12-01.mp4"],
        "nothing left behind"
    );
}

#[test]
fn a_dropped_stream_is_recorded_on_when_it_is_back() {
    if !available() {
        return;
    }
    let r = Recorder::new();
    let saved = r
        .record(|server| {
            wait(5.0);
            server.down.store(true, Ordering::Relaxed);
            wait(2.5);
            server.down.store(false, Ordering::Relaxed);
            wait(7.0);
            true
        })
        .unwrap();
    // Both sides of the gap, in one file.
    let seconds = r.seconds(&saved);
    assert!(seconds > 12.0, "{seconds}");
    assert!(r.phases().iter().any(|p| p.contains("reconnecting")));
    assert_eq!(r.files(), ["Streamer 2026-12-01.mp4"]);
    // Every frame of it can be decoded.
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(&saved)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_stream_that_never_comes_back_is_saved_by_itself() {
    if !available() {
        return;
    }
    let r = Recorder::new();
    let saved = r
        .record(|server| {
            wait(5.0);
            server.down.store(true, Ordering::Relaxed);
            false
        })
        .unwrap();
    assert!(r.seconds(&saved) > 3.0);
}

#[test]
fn the_end_of_a_stream_is_saved_once() {
    if !available() {
        return;
    }
    let r = Recorder::new();
    let saved = r
        .record(|server| {
            wait(5.0);
            // Its site still says it is live, as they do for a while.
            server.ended.store(true, Ordering::Relaxed);
            false
        })
        .unwrap();
    let seconds = r.seconds(&saved);
    assert!((4.0..10.5).contains(&seconds), "{seconds}");
    assert_eq!(r.files().len(), 1);
}

#[test]
fn cancelling_discards_and_a_crash_does_not() {
    if !available() {
        return;
    }
    let r = Recorder::new();
    let start = || {
        let (stop, control) = OperationControl::new(Operation::Record(1), r.background.sink());
        let discard = control.discard.clone();
        let (tool, request) = (r.tool.clone(), r.request());
        let task = r.runtime.spawn(async move {
            let url = SourceUrl::parse("https://www.twitch.tv/teststreamer").unwrap();
            let patience = Patience::default();
            record(
                &tool,
                &url,
                &request,
                Path::new("ffmpeg"),
                &control,
                patience,
            )
            .await
        });
        wait(5.0);
        (stop, discard, task)
    };
    let ended = |task: tokio::task::JoinHandle<_>| {
        task.abort();
        let _ = r.runtime.block_on(task);
        wait(0.3);
    };
    // Cancelled.
    let (_stop, discard, task) = start();
    discard.store(true, Ordering::SeqCst);
    ended(task);
    assert!(r.files().is_empty(), "{:?}", r.files());

    // Interrupted: the task and its FFmpeg are simply gone.
    let (_stop, _discard, task) = start();
    let recovering = || {
        r.runtime
            .block_on(recover(Path::new("ffmpeg"), Path::new("ffprobe"), &r.out()))
    };
    assert!(recovering().is_empty(), "still being recorded");
    ended(task);
    assert_eq!(r.files().len(), 1);
    assert!(r.files()[0].starts_with(".cliptera-job-"));
    let saved = recovering();
    assert_eq!(saved, [r.out().join("Streamer 2026-12-01.mp4")]);
    assert!(r.seconds(&saved[0]) > 2.0);
    assert_eq!(r.files(), ["Streamer 2026-12-01.mp4"]);
    assert!(recovering().is_empty(), "only once");
}
