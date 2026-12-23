//! Real media tools on deterministic local sources; no external account/network required.
#[path = "support/http.rs"]
mod http_fixture;
use http_fixture::FixtureServer;

use cliptera::{
    domain::studio::Cam,
    domain::{CamCorners, Place, StudioComposition, StudioCrop, StudioLayout, Timecode},
    infrastructure::{
        job_process, output,
        process::ProcessSpec,
        tool_locator::PathLocator,
        ytdlp::{export_cached, record, Shape, YtDlp},
    },
    services::{
        background::{Background, ServiceEvent},
        operation::{CachedCut, Operation, OperationControl},
        source::SourceEvent,
        tools::ExecutableLocator,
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
/// A 9:16 composition of one webcam cut from `crop`, laid out as the page
/// first lays it out: across the top, the gameplay under it.
fn one_cam(crop: StudioCrop) -> StudioComposition {
    let mut layout = StudioLayout::default();
    layout.set_crop(0, crop);
    StudioComposition {
        layout,
        corners: CamCorners::Sharp,
    }
}
#[test]
fn studio_draws_every_webcam_where_it_is_placed_with_its_corners() {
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
    // Green gameplay with a red webcam at its top left and a blue one at
    // its top right.
    let input = dir.join("source.mp4");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=0x00c000:s=1280x720:r=30",
        ])
        .args([
            "-vf",
            "format=yuv444p,drawbox=0:0:320:180:red:fill,drawbox=960:0:320:180:blue:fill",
        ])
        .args(["-t", "1", "-c:v", "libx264", "-crf", "8"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    // The red webcam high on the left, the blue one low on the right over
    // the gameplay, which fills the middle half of the frame.
    let layout = StudioLayout {
        cams: vec![
            Cam {
                crop: StudioCrop::new(0.0, 0.0, 0.25, 0.25),
                place: Place::new(0.1, 0.05, 0.4, 0.125),
                cut_out: false,
            },
            Cam {
                crop: StudioCrop::new(0.75, 0.0, 0.25, 0.25),
                place: Place::new(0.5, 0.6, 0.4, 0.125),
                cut_out: false,
            },
        ],
        gameplay: Place::new(0.0, 0.25, 1.0, 0.5),
        source_aspect: 16.0 / 9.0,
        arrangement: None,
    };
    let export = |corners: CamCorners| {
        let saved = rt
            .block_on(export_cached(
                Path::new("ffmpeg"),
                Path::new("ffprobe"),
                input.clone(),
                dir.join("studio.mp4"),
                Shape::Studio(StudioComposition {
                    layout: layout.clone(),
                    corners,
                }),
                &control,
            ))
            .unwrap();
        let frame = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&saved)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "format=rgb24",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        assert_eq!(frame.stdout.len(), 1080 * 1920 * 3);
        frame.stdout
    };
    // What is at a pixel: red, blue, green, black, or anything else.
    let at = |pixels: &[u8], x: usize, y: usize| -> char {
        let i = (y * 1080 + x) * 3;
        match (pixels[i], pixels[i + 1], pixels[i + 2]) {
            (r, g, b) if r > 150 && g < 90 && b < 90 => 'r',
            (r, g, b) if b > 150 && r < 90 && g < 90 => 'b',
            (r, g, b) if g > 120 && r < 90 && b < 90 => 'g',
            (r, g, b) if r < 40 && g < 40 && b < 40 => 'k',
            _ => '?',
        }
    };
    for corners in CamCorners::ALL {
        let pixels = export(corners);
        let rounded = corners == CamCorners::Rounded;
        // The red webcam: 108..540 by 96..336.
        assert_eq!(at(&pixels, 324, 216), 'r', "{corners:?}");
        assert_eq!(at(&pixels, 110, 216), 'r', "{corners:?}");
        // The blue one, 540..972 by 1152..1392, is drawn over the gameplay.
        assert_eq!(at(&pixels, 756, 1272), 'b', "{corners:?}");
        assert_eq!(at(&pixels, 970, 1272), 'b', "{corners:?}");
        // The gameplay, 480..1440 down, and black above and below it.
        assert_eq!(at(&pixels, 540, 960), 'g', "{corners:?}");
        assert_eq!(at(&pixels, 300, 1300), 'g', "{corners:?}");
        assert_eq!(at(&pixels, 900, 200), 'k', "{corners:?}");
        assert_eq!(at(&pixels, 540, 1700), 'k', "{corners:?}");
        // Just inside each webcam's corners: the webcam, or what is under
        // a rounded corner.
        for (x, y) in [(111, 99), (537, 99), (111, 333), (537, 333)] {
            let expected = if rounded { 'k' } else { 'r' };
            assert_eq!(at(&pixels, x, y), expected, "{corners:?} {x},{y}");
        }
        for (x, y) in [(543, 1155), (969, 1155), (543, 1389), (969, 1389)] {
            let expected = if rounded { 'g' } else { 'b' };
            assert_eq!(at(&pixels, x, y), expected, "{corners:?} {x},{y}");
        }
        // Rounded, the edges stay straight between the corners.
        assert_eq!(at(&pixels, 111, 216), 'r', "{corners:?}");
        assert_eq!(at(&pixels, 324, 99), 'r', "{corners:?}");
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
            Shape::Studio(one_cam(crop)),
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
            if studio {
                Shape::Studio(StudioComposition::default())
            } else {
                Shape::Vertical
            },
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
            Shape::Studio(StudioComposition::default()),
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
            Shape::Copied,
            &control
        ))
        .is_err());
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// yt-dlp as Cliptera finds it.
fn yt_dlp() -> Option<PathBuf> {
    PathLocator::from_env().locate("yt-dlp", None)
}
fn yt_dlp_available() -> bool {
    let found = yt_dlp().is_some_and(|tool| {
        let mut command = YtDlp::new(tool).version_command().to_command();
        command.output().is_ok_and(|o| o.status.success())
    });
    assert!(
        found || std::env::var_os("CLIPTERA_REQUIRE_YT_DLP").is_none(),
        "yt-dlp required"
    );
    found
}

/// Windows has yt-dlp write in an encoding of its own, which lacks most of the
/// world's letters; elsewhere it is given that one here.
#[test]
fn a_download_is_found_whatever_letters_its_name_has() {
    use cliptera::{
        domain::{TimeRange, VideoQuality},
        infrastructure::ytdlp::section::Way,
        services::source::{OnlineClipRequest, OnlineOperationKind, OnlineTransferRequest},
    };
    if !h264_tools_available() || !yt_dlp_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = FixtureServer::new(&fixture(dir.path()));
    let tool = if cfg!(unix) {
        let tool = dir.path().join("yt-dlp");
        let script = "#!/bin/sh\nPYTHONIOENCODING=cp1252 exec yt-dlp \"$@\"\n";
        std::fs::write(&tool, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        tool
    } else {
        yt_dlp().unwrap()
    };
    let folder = dir.path().join("Jos\u{e9} \u{635}\u{648}\u{631}");
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Transfer(4), bg.sink());
    let run = |spec| {
        let job = job_process::run(&spec, &control, None, false, Duration::from_secs(60));
        let lines = rt.block_on(job).unwrap();
        lines.iter().any(|line| {
            let path = Path::new(line);
            path.starts_with(&folder) && path.is_file()
        })
    };
    let download = OnlineTransferRequest {
        kind: OnlineOperationKind::Download,
        output_dir: folder.clone(),
        name: String::new(),
        quality: VideoQuality::Best,
        audio_only: false,
        vertical: false,
        ffmpeg: None,
        ffprobe: "ffprobe".into(),
    };
    let tool = YtDlp::new(tool);
    assert!(run(tool.transfer_command(&server.url, &download)));
    let clip = OnlineClipRequest {
        studio: None,
        output: folder.join("\u{645}\u{642}\u{637}\u{639}.mp4"),
        range: TimeRange::new(Timecode::from_millis(200), Timecode::from_millis(700)).unwrap(),
        quality: VideoQuality::Best,
        ffmpeg: None,
        ffprobe: "ffprobe".into(),
    };
    assert!(run(tool.clip_command(
        &server.url,
        &clip,
        &Way::processor()
    )));
}

#[test]
fn downloader_reports_progress_and_extracts_a_vod_range() {
    use cliptera::{
        domain::{TimeRange, VideoQuality},
        infrastructure::ytdlp::section::Way,
        services::source::{OnlineClipRequest, OnlineOperationKind, OnlineTransferRequest},
    };
    if !h264_tools_available() {
        return;
    }
    if !yt_dlp_available() {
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
    let downloader = YtDlp::new(yt_dlp().unwrap());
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
        &downloader.clip_command(&url, &clip, &Way::processor()),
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

/// How bright the frame `at` seconds into a video is, and its size.
fn frame_at(video: &Path, at: f64) -> (u8, (u32, u32)) {
    let gray = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &at.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=1:1:flags=area,format=gray"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap()
        .stdout;
    let size = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=width,height", "-of", "csv=p=0"])
        .arg(video)
        .output()
        .unwrap()
        .stdout;
    let size = String::from_utf8(size).unwrap();
    let mut size = size.trim().trim_end_matches(',').split(',');
    let mut next = || size.next().unwrap().parse().unwrap();
    (gray[0], (next(), next()))
}

/// Two seconds whose frames each differ plainly from the ones beside them, with
/// one keyframe.
fn stepping(dir: &Path, name: &str, codecs: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("color=black:s=640x360:r=30,format=yuv420p,geq=lum='20+20*mod(N,10)':cb=128:cr=128")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-t", "2", "-g", "60"])
        .args(codecs)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    path
}

/// The exact frames in every container, in each way this computer has: the
/// graphics card reading and encoding, only encoding, and the processor.
#[test]
fn an_online_clip_is_exact_in_every_way_and_container() {
    use cliptera::{
        domain::{TimeRange, VideoQuality},
        infrastructure::{encoder::Tries, ytdlp::section::Way},
        services::source::OnlineClipRequest,
    };
    if !h264_tools_available() || !yt_dlp_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mp4 = stepping(
        dir.path(),
        "source.mp4",
        &["-c:v", "libx264", "-c:a", "aac"],
    );
    let vp9 = [
        "-c:v",
        "libvpx-vp9",
        "-deadline",
        "realtime",
        "-c:a",
        "libopus",
    ];
    let webm = stepping(dir.path(), "source.webm", &vp9);
    let rt = runtime();
    let encoder = rt.block_on(Tries::start(Path::new("ffmpeg")));
    let make = |source: &Path, container: &str| {
        let (bg, _events) = Background::new(rt.handle().clone());
        let (_stop, control) = OperationControl::new(Operation::Transfer(7), bg.sink());
        let server = FixtureServer::new(source);
        // Its own folder, as every clip has in Cliptera.
        let work = tempfile::tempdir_in(dir.path()).unwrap();
        let output = work.path().join(format!("clip.{container}"));
        let request = OnlineClipRequest {
            studio: None,
            output: output.clone(),
            range: TimeRange::new(Timecode::from_millis(1000), Timecode::from_millis(1600))
                .unwrap(),
            quality: VideoQuality::Best,
            ffmpeg: None,
            ffprobe: "ffprobe".into(),
        };
        for way in Way::all(encoder.encoder(), true, true, &output) {
            let what = format!("{} as {container}, {way:?}", source.display());
            let spec = YtDlp::new(yt_dlp().unwrap()).clip_command(&server.url, &request, &way);
            rt.block_on(job_process::run(
                &spec,
                &control,
                None,
                false,
                Duration::from_secs(60),
            ))
            .unwrap_or_else(|error| panic!("{what}: {error}"));
            let media = rt
                .block_on(output::verify(
                    Path::new("ffprobe"),
                    &output,
                    Some(request.range.duration()),
                    false,
                ))
                .unwrap_or_else(|error| panic!("{what}: {error}"));
            assert!(media.has_audio(), "{what}");
            // Frame 30 comes first, and the clip goes on from there.
            let (first, last) = (frame_at(&output, 0.0).0, frame_at(&output, 0.5).0);
            // Just before the frame: FFmpeg goes to the next one.
            let source = |frame: f64| frame_at(source, (frame - 0.1) / 30.0).0;
            assert!(first.abs_diff(source(30.0)) < 8, "{what}: {first}");
            assert!(last.abs_diff(source(45.0)) < 8, "{what}: {last}");
            std::fs::remove_file(&output).unwrap();
        }
    };
    std::thread::scope(|scope| {
        for container in ["mp4", "mov"] {
            let make = &make;
            let mp4 = &mp4;
            scope.spawn(move || make(mp4, container));
        }
        let (make, mp4, webm) = (&make, &mp4, &webm);
        scope.spawn(move || {
            make(mp4, "webm");
            make(webm, "mkv");
        });
    });
    make(&webm, "mp4");
}

/// A phone's video lies on its side and says how to turn it.
#[test]
fn an_online_clip_of_a_phones_video_stands_upright() {
    use cliptera::{
        domain::{source::SourceUrl, TimeRange, VideoQuality},
        infrastructure::ytdlp::YtDlpBackend,
        services::source::{OnlineClipRequest, OnlineSourceBackend},
    };
    if !h264_tools_available() || !yt_dlp_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let lying = stepping(dir.path(), "lying.mp4", &["-c:v", "libx264", "-c:a", "aac"]);
    let phone = dir.path().join("phone.mp4");
    let turned = Command::new("ffmpeg")
        .args(["-v", "error", "-display_rotation", "90", "-i"])
        .arg(&lying)
        .args(["-c", "copy"])
        .arg(&phone)
        .output()
        .unwrap();
    assert!(turned.status.success());
    let server = FixtureServer::new(&phone);
    let rt = runtime();
    let (bg, _events) = Background::new(rt.handle().clone());
    let (_stop, control) = OperationControl::new(Operation::Transfer(8), bg.sink());
    let request = OnlineClipRequest {
        studio: None,
        output: dir.path().join("upright.mp4"),
        range: TimeRange::new(Timecode::from_millis(500), Timecode::from_millis(1000)).unwrap(),
        quality: VideoQuality::Best,
        ffmpeg: None,
        ffprobe: "ffprobe".into(),
    };
    let url = SourceUrl::parse(&server.url).unwrap();
    let saved = rt
        .block_on(YtDlpBackend::default().clip(&yt_dlp().unwrap(), &url, request, control))
        .unwrap();
    assert_eq!(frame_at(&saved, 0.0).1, (360, 640));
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
            Shape::Studio(StudioComposition::default()),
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
/// then runs Stop and save's finalization: the result must be an MP4 with the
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

/// One frame in two the webcam is white and masked white, in the others black
/// and masked black: a mask shown a frame early or late would show black.
#[test]
fn a_mask_belongs_to_its_own_frame() {
    if !tools_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str, rate: &str, size: &str, filter: &str, format: &str| {
        let path = dir.path().join(name);
        let made = Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=0x00c000:s={size}:r={rate}:d=3"))
            .args(["-vf", filter, "-pix_fmt", format, "-c:v", "ffv1"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        path
    };
    for (rate, number) in [("60", (60, 1)), ("30000/1001", (30000, 1001))] {
        let blink = |area: &str| {
            format!(
                "format=yuv444p,drawbox={area}:color=white:t=fill:enable='eq(mod(n,2),0)',\
                 drawbox={area}:color=black:t=fill:enable='eq(mod(n,2),1)'"
            )
        };
        let source = make(
            "source.mkv",
            rate,
            "640x360",
            &blink("0:0:160:90"),
            "yuv444p",
        );
        let mask = make("mask.mkv", rate, "160x90", &blink("0:0:160:90"), "gray");
        let mut studio = one_cam(StudioCrop::new(0.0, 0.0, 0.25, 0.25));
        studio.layout.set_cut_out(0, true);
        let masks = cliptera::domain::studio::Masks {
            rate: cliptera::domain::media::Rational::new(number.0, number.1).unwrap(),
            inputs: vec![Some(1)],
        };
        let graph = studio.filter_with("0:v", "v", Some(&masks));
        // The middle of the webcam, one pixel a frame.
        let (x, y, w, h) = studio.layout.cams[0].place.pixels();
        let seen = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&source)
            .arg("-i")
            .arg(&mask)
            .arg("-filter_complex")
            .arg(format!(
                "{graph};[v]crop=2:2:{}:{},scale=1:1,format=gray[p]",
                x + w / 2,
                y + h / 2
            ))
            .args(["-map", "[p]", "-f", "rawvideo", "-"])
            .output()
            .unwrap();
        let frames = seen.stdout;
        assert!(frames.len() >= 80, "{} frames", frames.len());
        for (n, light) in frames.iter().enumerate() {
            let expected = if n % 2 == 0 { 200..=255 } else { 60..=140 };
            assert!(expected.contains(light), "{rate}: frame {n} is {light}");
        }
    }
}
