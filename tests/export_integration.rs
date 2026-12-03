//! Real media tools on deterministic local sources; no external account/network required.
#[path = "support/http.rs"]
mod http_fixture;
use http_fixture::FixtureServer;

use cliptera::{
    domain::{StudioComposition, StudioCrop, Timecode},
    infrastructure::{
        job_process, output,
        process::ProcessSpec,
        ytdlp::{export_cached, record},
    },
    services::{
        background::{Background, ServiceEvent},
        operation::{CachedCut, Operation, OperationControl},
        source::SourceEvent,
    },
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
fn plan(name: &str) -> record::Plan {
    record::Plan {
        name: name.into(),
        audio_only: false,
        vertical: false,
    }
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}
fn tools_available() -> bool {
    let available = ["ffmpeg", "ffprobe"].iter().all(|p| {
        Command::new(p)
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg and ffprobe required"
    );
    available
}
/// The generated H.264 sources need libx264, which some FFmpeg builds (such as
/// Fedora's `ffmpeg-free`) leave out.
fn h264_tools_available() -> bool {
    if !tools_available() {
        return false;
    }
    let available = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .any(|word| word == "libx264")
        });
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "the FFmpeg on PATH has no libx264 encoder"
    );
    if !available {
        eprintln!("skipped: the FFmpeg on PATH has no libx264 encoder");
    }
    available
}
fn fixture(dir: &Path) -> PathBuf {
    let path = dir.join("source.mp4");
    let result = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    path
}
#[test]
fn studio_draws_both_names_beside_a_full_size_webcam() {
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Live(1), bg.sink());
    // A folder name FFmpeg's filter syntax must not trip over.
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("it's, [a] clip");
    std::fs::create_dir(&dir).unwrap();
    let input = fixture(&dir);
    let export = |username: &str| {
        let saved = rt
            .block_on(export_cached(
                Path::new("ffmpeg"),
                Path::new("ffprobe"),
                input.clone(),
                dir.join("studio.mp4"),
                Some(StudioComposition {
                    crop: StudioCrop::default(),
                    username: username.into(),
                }),
                true,
                &control,
            ))
            .unwrap();
        let frame = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&saved)
            .args(["-frames:v", "1", "-vf", "crop=1080:480:0:0,format=gray"])
            .args(["-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert_eq!(frame.stdout.len(), 1080 * 480);
        frame.stdout
    };
    // Bright pixels in the columns `from..to`, per row.
    let bright = |pixels: &[u8], from: usize, to: usize| -> Vec<usize> {
        pixels
            .chunks(1080)
            .map(|row| row[from..to].iter().filter(|p| **p > 200).count())
            .collect()
    };
    let plain = export("");
    let total = |rows: &[usize]| rows.iter().sum::<usize>();
    assert_eq!(
        total(&bright(&plain, 0, 112)),
        0,
        "the sides start out empty"
    );
    for name in ["@streamer", "سترمر", &"W".repeat(30)] {
        let pixels = export(name);
        let left = bright(&pixels, 0, 112);
        let right = bright(&pixels, 968, 1080);
        assert!(total(&left) > 500 && total(&right) > 500, "{name}");
        // Written vertically on one line that fits the webcam's height.
        let used = left.iter().filter(|n| **n > 0).count();
        assert!(used > 80, "{name}: {used} rows");
        assert_eq!(total(&left[..5]) + total(&left[475..]), 0, "{name}");
        // The webcam still reaches the top and bottom, as without names.
        let changed = (300..780)
            .flat_map(|x| [2, 240, 477].map(|y| y * 1080 + x))
            .filter(|i| pixels[*i].abs_diff(plain[*i]) > 40)
            .count();
        assert!(changed < 30, "{name}: {changed}");
    }
}
#[test]
fn a_snapped_webcam_exports_without_gameplay_at_its_edges() {
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Live(1), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("source.mp4");
    // A grey webcam at odd pixels over bright red gameplay.
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=1280x720:r=30",
        ])
        .args(["-vf", "format=yuv444p,drawbox=101:61:333:221:gray:fill"])
        .args(["-t", "1", "-c:v", "libx264", "-crf", "8"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let raw = |path: &Path, filter: &str| {
        Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-vf", filter, "-f", "rawvideo", "-"])
            .output()
            .unwrap()
            .stdout
    };
    let still = raw(&input, "format=rgba");
    let rough = StudioCrop::new(0.07, 0.1, 0.28, 0.31);
    let (crop, found) = rough.snap(&still, 1280, 720);
    assert!(
        found.left && found.top && found.right && found.bottom,
        "{found:?}"
    );
    let saved = rt
        .block_on(export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input.clone(),
            dir.path().join("studio.mp4"),
            Some(crop.into()),
            true,
            &control,
        ))
        .unwrap();
    let cam = raw(&saved, "crop=1080:480:0:0,format=rgb24");
    assert_eq!(cam.len(), 1080 * 480 * 3);
    // Encoding spreads the red gameplay below into the last rows.
    let red = cam[..1080 * 470 * 3]
        .chunks(3)
        .filter(|p| p[0] > 150 && p[1] < 90)
        .count();
    assert_eq!(red, 0);
    // Exactly one even-edged webcam: 102..434 by 62..282 fills the height.
    let grey = |x: usize| cam[(240 * 1080 + x) * 3] > 90;
    let width = (0..1080).filter(|x| grey(*x)).count();
    let expected = 480.0 * 332.0 / 220.0;
    assert!((width as f32 - expected).abs() < 6.0, "{width} {expected}");
}
/// A live copy reaches from keyframe to keyframe: 18 s for a selected 15 s.
/// That used to fail with "Output duration is 18, expected 15".
#[test]
fn a_longer_cached_copy_is_cut_to_the_exact_selection() {
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, mut control) = OperationControl::new(Operation::Live(1), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("cache.mkv");
    // Every frame is one shade lighter than 90 ms before.
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("color=black:s=320x180:r=30,geq=lum='20+N/2.7':cb=128:cr=128")
        .args(["-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "18"])
        .args(["-c:v", "libx264", "-g", "60", "-crf", "8", "-c:a", "aac"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    // Average shade of the middle of one frame.
    let shade = |path: &Path, at: &str| -> f64 {
        let frame = Command::new("ffmpeg")
            .args(["-v", "error", "-ss", at, "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-vf", "crop=40:40,format=gray"])
            .args(["-f", "rawvideo", "-"])
            .output()
            .unwrap()
            .stdout;
        assert_eq!(frame.len(), 1600, "{at}");
        frame.iter().map(|p| f64::from(*p)).sum::<f64>() / 1600.0
    };
    control.expected_duration = Some(Timecode::from_millis(15_000));
    let export = |control: &OperationControl, studio: bool| {
        rt.block_on(export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input.clone(),
            dir.path().join("clip.mp4"),
            studio.then(|| StudioCrop::default().into()),
            true,
            control,
        ))
    };
    let length = |path: &Path| {
        rt.block_on(output::verify(Path::new("ffprobe"), path, None, true))
            .unwrap()
            .duration
            .unwrap()
            .as_secs_f64()
    };
    control.cut = Some(CachedCut {
        of_file: false,
        lead: Timecode::from_millis(1_900),
        copied: Timecode::from_millis(17_900),
    });
    for studio in [false, true] {
        let saved = export(&control, studio).unwrap();
        assert!((length(&saved) - 15.0).abs() < 0.1, "{}", length(&saved));
        for (out, source) in [("0", "1.9"), ("7", "8.9"), ("14.8", "16.7")] {
            let (got, want) = (shade(&saved, out), shade(&input, source));
            assert!((got - want).abs() < 2.5, "{out}: {got} {want}");
        }
    }
    // Unknown or contradictory positions keep everything instead of failing.
    for cut in [
        None,
        Some(CachedCut {
            of_file: false,
            lead: Timecode::from_millis(1_900),
            copied: Timecode::from_millis(15_000),
        }),
    ] {
        control.cut = cut;
        let saved = export(&control, true).unwrap();
        assert!((length(&saved) - 18.0).abs() < 0.1, "{}", length(&saved));
    }
    // A copy that misses part of the selection is still an error.
    control.expected_duration = Some(Timecode::from_millis(25_000));
    assert!(export(&control, true).unwrap_err().contains("held only"));
}
#[test]
fn studio_exports_verified_audio_video_without_replacing_existing_output() {
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, mut control) = OperationControl::new(Operation::Live(1), bg.sink());
    control.expected_duration = Some(Timecode::from_millis(1000));
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let target = dir.path().join("studio.mp4");
    std::fs::write(&target, b"existing file").unwrap();
    let saved = rt
        .block_on(export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input.clone(),
            target.clone(),
            Some(StudioCrop::default().into()),
            true,
            &control,
        ))
        .unwrap();
    assert_ne!(saved, target);
    assert_eq!(std::fs::read(&target).unwrap(), b"existing file");
    let media = rt
        .block_on(output::verify(
            Path::new("ffprobe"),
            &saved,
            control.expected_duration,
            true,
        ))
        .unwrap();
    assert!(media.has_audio());
    assert_eq!(media.resolution(), Some((1080, 1920)));
    assert!(input.exists());
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".cliptera-job-")));
}
#[test]
fn stop_recording_finalizes_a_readable_file() {
    if !tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, events) = Background::new(rt.handle().clone());
    let (stop, control) = OperationControl::new(Operation::Transfer(1), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recording.mkv");
    let spec = ProcessSpec::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=64x48:rate=10",
            "-c:v",
            "mpeg4",
            "-progress",
            "pipe:1",
        ])
        .arg(&path);
    let task = rt.spawn(async move {
        job_process::run(&spec, &control, None, true, Duration::from_secs(20)).await
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        assert!(
            Instant::now() < deadline,
            "recording progress never arrived"
        );
        if let Some(ServiceEvent::Source(SourceEvent::Progress { phase, .. })) =
            events.recv_timeout(Duration::from_secs(1))
        {
            if phase.starts_with("Recording") && !phase.contains("0s captured") {
                break;
            }
        }
    }
    stop.send(true).unwrap();
    rt.block_on(task).unwrap().unwrap();
    let media = rt
        .block_on(output::verify(Path::new("ffprobe"), &path, None, false))
        .unwrap();
    assert!(media.has_video());
    assert!(media.duration.unwrap().as_secs_f64() < 15.0);
}
#[test]
fn broken_cache_never_publishes_and_cleans_job_directory() {
    if !tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _) = Background::new(rt.handle().clone());
    let (_, control) = OperationControl::new(Operation::Live(2), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("broken.mkv");
    std::fs::write(&input, b"not media").unwrap();
    let target = dir.path().join("final.mp4");
    assert!(rt
        .block_on(export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            input.clone(),
            target.clone(),
            None,
            false,
            &control
        ))
        .is_err());
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn downloader_reports_progress_and_extracts_a_vod_range() {
    use cliptera::{
        domain::{TimeRange, VideoQuality},
        infrastructure::ytdlp::YtDlp,
        services::source::{OnlineClipRequest, OnlineOperationKind, OnlineTransferRequest},
    };
    if !h264_tools_available() {
        return;
    }
    if !Command::new("yt-dlp")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        assert!(
            std::env::var_os("CLIPTERA_REQUIRE_YT_DLP").is_none(),
            "yt-dlp required"
        );
        return;
    }
    use cliptera::services::tools::ExecutableLocator;
    let ffmpeg = cliptera::infrastructure::tool_locator::PathLocator::from_env()
        .locate("ffmpeg", None)
        .unwrap();
    let rt = runtime();
    let (bg, events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Transfer(3), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let server = FixtureServer::new(&input);
    let url = server.url.clone();
    let request = OnlineTransferRequest {
        kind: OnlineOperationKind::Download,
        output_dir: dir.path().join("download"),
        name: String::new(),
        quality: VideoQuality::Best,
        audio_only: false,
        vertical: false,
        ffmpeg: Some(ffmpeg.clone()),
        ffprobe: "ffprobe".into(),
    };
    let downloader = YtDlp::new("yt-dlp".into());
    let lines = rt
        .block_on(job_process::run(
            &downloader.transfer_command(&url, &request),
            &control,
            None,
            false,
            Duration::from_secs(60),
        ))
        .unwrap();
    let saved = lines
        .iter()
        .rev()
        .find(|p| Path::new(p).is_file())
        .expect("final downloader path");
    rt.block_on(output::verify(
        Path::new("ffprobe"),
        Path::new(saved),
        Some(Timecode::from_millis(1000)),
        false,
    ))
    .unwrap();
    assert!(
        events.drain().iter().any(|e| matches!(
            e,
            ServiceEvent::Source(SourceEvent::Progress {
                fraction: Some(_),
                ..
            })
        )),
        "actual download percentage is forwarded"
    );
    let clip = OnlineClipRequest {
        studio: None,
        output: dir.path().join("vod.mp4"),
        range: TimeRange::new(Timecode::from_millis(200), Timecode::from_millis(700)).unwrap(),
        quality: VideoQuality::Best,
        ffmpeg: Some(ffmpeg.clone()),
        ffprobe: "ffprobe".into(),
    };
    rt.block_on(job_process::run(
        &downloader.clip_command(&url, &clip),
        &control,
        None,
        false,
        Duration::from_secs(60),
    ))
    .unwrap();
    let media = rt
        .block_on(output::verify(
            Path::new("ffprobe"),
            &clip.output,
            Some(clip.range.duration()),
            false,
        ))
        .unwrap();
    assert!(media.has_audio());
    assert!(media.duration.unwrap().as_secs_f64() < 0.8);
}

#[test]
fn local_clip_preserves_existing_output() {
    use cliptera::{
        domain::{Clip, JobId, RenderMode, TimeRange},
        infrastructure::ffmpeg::FfmpegRenderer,
        services::render::{RenderBackend, RenderEvent},
    };
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, events) = Background::new(rt.handle().clone());
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let target = dir.path().join("clip.mp4");
    std::fs::write(&target, b"keep").unwrap();
    let job: JobId = serde_json::from_str("1").unwrap();
    let clip = Clip {
        source: input,
        output: target.clone(),
        range: TimeRange::new(Timecode::from_millis(200), Timecode::from_millis(700)).unwrap(),
    };
    rt.block_on(FfmpegRenderer.render(
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
        job,
        clip,
        RenderMode::Accurate,
        bg.sink(),
    ));
    let events = events.drain();
    let saved = events
        .iter()
        .find_map(|e| match e {
            ServiceEvent::Render(RenderEvent::Finished { output, .. }) => Some(output),
            _ => None,
        })
        .unwrap_or_else(|| panic!("No successful render: {events:?}"));
    assert_ne!(saved, &target);
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    assert!(rt
        .block_on(output::verify(
            Path::new("ffprobe"),
            saved,
            Some(Timecode::from_millis(500)),
            false
        ))
        .unwrap()
        .has_audio());
}

#[test]
fn cancelling_studio_cleans_unpublished_work() {
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, events) = Background::new(rt.handle().clone());
    let (_, control) = OperationControl::new(Operation::Live(9), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let target = dir.path().join("cancelled.mp4");
    let source = input.clone();
    let output = target.clone();
    let task = rt.spawn(async move {
        export_cached(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            source,
            output,
            Some(StudioCrop::default().into()),
            true,
            &control,
        )
        .await
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "export did not start");
        if let Some(ServiceEvent::Source(SourceEvent::Progress { phase, .. })) =
            events.recv_timeout(Duration::from_secs(1))
        {
            if phase == "Processing video…" {
                break;
            }
        }
    }
    task.abort();
    assert!(rt.block_on(task).unwrap_err().is_cancelled());
    assert!(!target.exists());
    assert!(input.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn codec_names(path: &Path) -> Vec<String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Captures a real HTTP stream to Matroska with the recorder's own command,
/// then runs Stop & Save's finalization: the result must be an MP4 with the
/// *original* H.264/AAC streams (remuxed, not re-encoded), close to the source
/// duration, and must not replace an existing file.
#[test]
fn recording_is_captured_by_copy_and_saved_by_remux_not_reencode() {
    use cliptera::infrastructure::output::OutputWorkspace;
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Record(1), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(dir.path());
    let server = FixtureServer::new(&source);
    let out_dir = dir.path().join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::write(out_dir.join("recording.mp4"), b"keep me").unwrap();

    let work = OutputWorkspace::new(&out_dir).unwrap();
    let staged = work.path("part0001.mkv");
    let spec = record::capture_command(Path::new("ffmpeg"), &server.url, None, "", &staged);
    let started = Instant::now();
    rt.block_on(job_process::run(
        &spec,
        &control,
        None,
        true,
        Duration::from_secs(30),
    ))
    .unwrap();
    let saved = rt
        .block_on(record::finish(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            &[staged],
            &plan("recording"),
            Some(&control),
            work.directory.path(),
            &out_dir,
        ))
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(saved.file_name().unwrap(), "recording (1).mp4");
    assert_eq!(
        std::fs::read(out_dir.join("recording.mp4")).unwrap(),
        b"keep me"
    );
    // Same codecs as the source: packets were copied.
    assert_eq!(codec_names(&saved), codec_names(&source));
    let media = rt
        .block_on(output::verify(Path::new("ffprobe"), &saved, None, false))
        .unwrap();
    assert!(media.has_video() && media.has_audio());
    assert!((media.duration.unwrap().as_secs_f64() - 1.0).abs() < 0.25);
    assert!(
        elapsed < Duration::from_secs(20),
        "finalization took {elapsed:?}"
    );
    drop(work);
    assert!(!std::fs::read_dir(&out_dir).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".cliptera-job-")));
}

/// A capture that ended abnormally (network loss, crash) is still saved
/// when its packets are readable; an unreadable one fails without
/// publishing anything.
#[test]
fn interrupted_recording_keeps_the_captured_part() {
    use cliptera::infrastructure::output::OutputWorkspace;
    if !h264_tools_available() {
        return;
    }
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Record(2), bg.sink());
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(dir.path());
    let out_dir = dir.path().join("out");
    let work = OutputWorkspace::new(&out_dir).unwrap();
    let staged = work.path("part0001.mkv");
    // A Matroska capture cut off mid-write, like a killed recorder.
    let full = dir.path().join("full.mkv");
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&source)
        .args(["-c", "copy", "-f", "matroska"])
        .arg(&full)
        .status()
        .unwrap()
        .success());
    // Only a capture that ends properly knows its length; nothing is written
    // at the start of a pipe afterwards.
    let piped = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&source)
        .args(["-c", "copy", "-f", "matroska", "pipe:1"])
        .output()
        .unwrap();
    assert!(piped.status.success());
    let bytes = piped.stdout;
    std::fs::write(&staged, &bytes[..bytes.len() * 3 / 4]).unwrap();
    let finish = |parts: &[PathBuf]| {
        rt.block_on(record::finish(
            Path::new("ffmpeg"),
            Path::new("ffprobe"),
            parts,
            &plan("Streamer 1"),
            Some(&control),
            work.directory.path(),
            &out_dir,
        ))
    };
    let saved = finish(std::slice::from_ref(&staged)).unwrap();
    assert_eq!(saved.file_name().unwrap(), "Streamer 1.mp4");
    let cut_off = rt
        .block_on(output::probe(Path::new("ffprobe"), &saved))
        .unwrap();

    let garbage = work.path("garbage.mkv");
    std::fs::write(&garbage, b"not media at all").unwrap();
    let before = std::fs::read_dir(&out_dir).unwrap().count();
    assert!(finish(std::slice::from_ref(&garbage)).is_err());
    assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), before);

    // Parts recorded around a drop are joined, whatever else is there.
    let whole = work.path("part0002.mkv");
    std::fs::copy(&full, &whole).unwrap();
    let joined = finish(&[staged, garbage, whole]).unwrap();
    assert_eq!(joined.file_name().unwrap(), "Streamer 1 (1).mp4");
    let joined = rt
        .block_on(output::probe(Path::new("ffprobe"), &joined))
        .unwrap();
    let seconds = |media: &cliptera::domain::Media| media.duration.unwrap().as_secs_f64();
    assert!(
        (seconds(&joined) - seconds(&cut_off) - 1.0).abs() < 0.25,
        "{} {}",
        seconds(&joined),
        seconds(&cut_off)
    );
    // What MP4 can't hold is saved as it was captured instead of being lost.
    let odd = work.path("part0003.mkv");
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x64:r=10:d=2"
        ])
        .args(["-c:v", "ffvhuff"])
        .arg(&odd)
        .status()
        .unwrap()
        .success());
    let kept = finish(&[odd]).unwrap();
    assert_eq!(kept.file_name().unwrap(), "Streamer 1.mkv");
}
