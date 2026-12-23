//! Every way Cliptera encodes a video keeps the source's frame rate: no tab,
//! option or edit changes it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cliptera::domain::editor::{Aspect, EditProject, Filter, Fit, Quality};
use cliptera::domain::media::Rational;
use cliptera::domain::{
    AutoEditSettings, CamCorners, Clip, ClipLayout, CutMode, JobId, Media, RenderMode,
    StudioComposition, StudioLayout, TimeRange, Timecode,
};
use cliptera::infrastructure::ffmpeg::FfmpegRenderer;
use cliptera::infrastructure::output::{self, OutputWorkspace};
use cliptera::infrastructure::ytdlp::{export_cached, record, Shape};
use cliptera::infrastructure::{auto_edit, editor};
use cliptera::services::auto_edit::{AutoEditReporter, EditRequest, Subtitles};
use cliptera::services::background::{Background, ServiceEvent};
use cliptera::services::editor::{ExportReporter, ExportRequest, ImportRequest};
use cliptera::services::operation::{CachedCut, Operation, OperationControl};
use cliptera::services::render::{RenderEvent, RenderService};

fn available() -> bool {
    let encoder = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
    let available = encoder && Command::new("ffprobe").arg("-version").output().is_ok();
    assert!(
        available || std::env::var_os("CLIPTERA_REQUIRE_FFMPEG").is_none(),
        "FFmpeg with libx264 and ffprobe required"
    );
    available
}

/// 5 s whose every frame differs. Matroska times are whole milliseconds, as in
/// live caches and recordings.
fn source(dir: &Path, rate: &str, extension: &str) -> PathBuf {
    let path = dir.join(format!("source.{extension}"));
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=s=160x90:r={rate}:d=5"))
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc='sin(2*PI*440*t)*if(lt(mod(t,2),1),0.5,0.0005)':s=48000:d=5")
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "30"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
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

fn rational(text: &str) -> Rational {
    Rational::parse(text)
        .or_else(|| Rational::new(text.parse().ok()?, 1))
        .unwrap()
}

/// The rate written in the file, and the frames that are really there.
fn check(rt: &tokio::runtime::Runtime, what: &str, path: &Path, rate: &str) {
    let media: Media = rt
        .block_on(output::probe(Path::new("ffprobe"), path))
        .unwrap();
    let wanted = rational(rate).as_f64();
    let written = media.frame_rate().unwrap().as_f64();
    assert!(
        (written / wanted - 1.0).abs() < 0.0005,
        "{what} from {rate}: the file says {written}"
    );
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"])
        .args(["-show_entries", "packet=pts_time"])
        .arg(path)
        .output()
        .unwrap();
    let mut times: Vec<f64> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim_end_matches(',').parse().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    let count = times.len() as f64;
    let length = times[times.len() - 1] - times[0] + 1.0 / wanted;
    assert!(
        (count - length * wanted).abs() < 1.6,
        "{what} from {rate}: {count} frames in {length:.3} s"
    );
    // Evenly spaced: none missing and none squeezed in.
    for pair in times.windows(2) {
        let step = (pair[1] - pair[0]) * wanted;
        assert!(
            (0.8..1.2).contains(&step),
            "{what} from {rate}: step {step}"
        );
    }
    // Encoders that double or lose frames repeat pictures.
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-vf", "scale=160:160,mpdecimate=hi=768:lo=320:frac=0.33"])
        .args(["-fps_mode", "passthrough", "-an", "-f", "null", "-"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let kept: f64 = text
        .rsplit("frame=")
        .next()
        .and_then(|t| t.split_whitespace().next()?.parse().ok())
        .unwrap();
    assert!(
        count - kept <= 0.02 * count + 3.0,
        "{what} from {rate}: {} of {count} pictures are repeats",
        count - kept
    );
}

fn exports(rate: &str) {
    if !available() {
        return;
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mkv = source(dir.path(), rate, "mkv");
    let mp4 = source(dir.path(), rate, "mp4");
    check(&rt, "the source", &mp4, rate);
    let (bg, events) = Background::new(rt.handle().clone());
    let seconds = |s: f64| Timecode::from_secs_f64(s).unwrap();
    let (ffmpeg, ffprobe) = (Path::new("ffmpeg"), Path::new("ffprobe"));

    // 9:16 and vertical live clips, cut to an exact selection.
    for studio in [true, false] {
        let (_stop, mut control) = OperationControl::new(Operation::Live(1), bg.sink());
        let copied = TimeRange::new(seconds(0.0), seconds(5.0)).unwrap();
        // Nowhere near a frame.
        let wanted = TimeRange::new(seconds(1.2345), seconds(3.2345)).unwrap();
        control.expected_duration = Some(wanted.duration());
        control.cut = CachedCut::new(copied, wanted);
        let what = if studio {
            "9:16"
        } else {
            "a vertical live clip"
        };
        let saved = rt
            .block_on(export_cached(
                ffmpeg,
                ffprobe,
                mkv.clone(),
                dir.path().join("live.mp4"),
                if studio {
                    // Two webcams with rounded corners: the corners' mask is
                    // one picture, which must not change the frame rate.
                    let mut layout = StudioLayout::default();
                    layout.add_cam();
                    Shape::Studio(StudioComposition {
                        layout,
                        corners: CamCorners::Rounded,
                    })
                } else {
                    Shape::Vertical
                },
                &control,
            ))
            .unwrap();
        check(&rt, what, &saved, rate);
    }

    // 9:16 of a part of a file.
    for input in [&mkv, &mp4] {
        let (_stop, mut control) = OperationControl::new(Operation::Live(2), bg.sink());
        let wanted = TimeRange::new(seconds(1.2345), seconds(3.2345)).unwrap();
        control.expected_duration = Some(wanted.duration());
        control.cut = Some(CachedCut::of_file(seconds(5.0), wanted));
        let saved = rt
            .block_on(export_cached(
                ffmpeg,
                ffprobe,
                input.clone(),
                dir.path().join("part_9x16.mp4"),
                Shape::Studio(StudioComposition::default()),
                &control,
            ))
            .unwrap();
        check(&rt, "9:16 of a file", &saved, rate);
    }

    // A recording, as it is and made vertical.
    for vertical in [false, true] {
        let (_stop, control) = OperationControl::new(Operation::Record(1), bg.sink());
        let work = OutputWorkspace::new(dir.path()).unwrap();
        let saved = rt
            .block_on(record::finish(
                ffmpeg,
                ffprobe,
                std::slice::from_ref(&mkv),
                &record::Plan {
                    name: "recording".into(),
                    audio_only: false,
                    vertical,
                },
                Some(&control),
                work.directory.path(),
                dir.path(),
            ))
            .unwrap();
        check(&rt, "a recording", &saved, rate);
    }

    // A local clip, encoded.
    for input in [&mkv, &mp4] {
        let clip = Clip {
            source: input.clone(),
            range: TimeRange::new(seconds(1.2345), seconds(3.2345)).unwrap(),
            output: dir.path().join("clip.mp4"),
        };
        let mut service = RenderService::new(std::sync::Arc::new(FfmpegRenderer), bg.clone());
        service
            .start(
                serde_json::from_str::<JobId>("1").unwrap(),
                clip,
                RenderMode::Accurate,
                ffmpeg.into(),
                ffprobe.into(),
            )
            .unwrap();
        loop {
            match events.recv_timeout(Duration::from_secs(60)).unwrap() {
                ServiceEvent::Render(RenderEvent::Finished { output, .. }) => {
                    check(&rt, "a local clip", &output, rate);
                    break;
                }
                ServiceEvent::Render(RenderEvent::Failed { reason, .. }) => panic!("{reason}"),
                _ => {}
            }
        }
    }

    // Cuts & Subtitles: pauses and by time, in each layout.
    for (cut, layout) in [
        (CutMode::Pauses, ClipLayout::Original),
        (CutMode::Pauses, ClipLayout::Blur),
        (CutMode::ByTime, ClipLayout::Fill),
        (CutMode::Whole, ClipLayout::Original),
    ] {
        let media = rt.block_on(output::probe(ffprobe, &mp4)).unwrap();
        let request = EditRequest {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
            source: mp4.clone(),
            duration: 5.0,
            resolution: media.resolution(),
            frame_rate: media.frame_rate(),
            has_audio: true,
            settings: AutoEditSettings {
                cut,
                layout,
                part_seconds: 2,
                subtitles: false,
                ..Default::default()
            },
            subtitles: match cut {
                // The whole video, with what is said in it.
                CutMode::Whole => Subtitles::Ready(vec![
                    cliptera::domain::auto_edit::Word {
                        text: "Hello".into(),
                        start: 0.5,
                        end: 1.5,
                    },
                    cliptera::domain::auto_edit::Word {
                        text: "there".into(),
                        start: 1.6,
                        end: 2.4,
                    },
                ]),
                _ => Subtitles::Off,
            },
            look: Default::default(),
            output: dir.path().join(format!("auto {cut:?}")),
        };
        let request = EditRequest {
            output: match cut {
                CutMode::Pauses | CutMode::Whole => request.output.with_extension("mp4"),
                CutMode::ByTime => request.output,
            },
            ..request
        };
        let report = AutoEditReporter::new(1, bg.sink());
        let summary = rt.block_on(auto_edit::edit(request, &report)).unwrap();
        if cut == CutMode::Whole {
            // Nothing is taken out.
            assert_eq!(summary.files.len(), 1);
            assert_eq!(summary.cuts, 0);
            let length = rt
                .block_on(output::probe(ffprobe, &summary.files[0]))
                .unwrap()
                .duration
                .unwrap()
                .as_secs_f64();
            assert!((length - 5.0).abs() < 0.1, "{length}");
        }
        for file in summary.files {
            check(
                &rt,
                &format!("Cuts & Subtitles {cut:?} {layout:?}"),
                &file,
                rate,
            );
        }
    }

    // Edit, with everything that could get in the way.
    for input in [&mkv, &mp4] {
        let asset = rt
            .block_on(editor::import(&ImportRequest {
                id: 1,
                path: input.clone(),
                ffmpeg: ffmpeg.into(),
                ffprobe: ffprobe.into(),
            }))
            .unwrap();
        let mut project = EditProject {
            assets: vec![asset],
            next_id: 1,
            ..Default::default()
        };
        let a = project.append(1).unwrap();
        project.trim(a, 1.2345, -2.0);
        let b = project.append(1).unwrap();
        project.trim(b, 3.5678, 0.0);
        let save = |project: &EditProject| {
            let (background, _events) = Background::new(rt.handle().clone());
            rt.block_on(editor::export(
                &ExportRequest {
                    ffmpeg: ffmpeg.into(),
                    ffprobe: ffprobe.into(),
                    project: project.clone(),
                    fonts: Default::default(),
                    part: None,
                    output: dir.path().join("edit.mp4"),
                },
                &ExportReporter::new(1, background.sink()),
            ))
            .unwrap()
        };
        check(&rt, "Edit", &save(&project), rate);
        project.timeline.aspect = Aspect::Tall;
        project.timeline.fit = Fit::Blur;
        project.timeline.quality = Quality::P720;
        project.timeline.clips[0].filter = Filter::Warm;
        project.timeline.clips[0].rotation = 1;
        project.timeline.clips[1].speed = 1.5;
        project.add_text(0.5, 0xFFFFFF);
        check(&rt, "Edit with effects", &save(&project), rate);
    }
}

#[test]
fn the_check_itself_notices_lost_and_wrong_rates() {
    if !available() {
        return;
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let good = source(dir.path(), "60", "mp4");
    for filter in ["fps=30,fps=60", "fps=30"] {
        let bad = dir.path().join("bad.mp4");
        let result = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&good)
            .args(["-vf", filter, "-c:v", "libx264"])
            .arg(&bad)
            .output()
            .unwrap();
        assert!(result.status.success());
        let checked = std::panic::catch_unwind(|| check(&rt, "bad", &bad, "60"));
        assert!(checked.is_err(), "{filter}");
    }
}

#[test]
fn film_24() {
    exports("24000/1001");
}
#[test]
fn thirty() {
    exports("30");
}
#[test]
fn ntsc_60() {
    exports("60000/1001");
}
#[test]
fn sixty() {
    exports("60");
}
#[test]
fn one_hundred_twenty() {
    exports("120");
}
