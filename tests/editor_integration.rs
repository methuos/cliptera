//! Edit on real FFmpeg: reads files, takes thumbnails and renders timelines
//! whose pictures, sound and length are checked.

use std::path::{Path, PathBuf};
use std::process::Command;

use cliptera::domain::editor::{
    Aspect, Asset, AssetKind, EditClip, EditProject, Filter, Fit, Music, Quality, TextStyle,
    Timeline,
};
use cliptera::domain::timing::{Grip, Pull, Timed};
use cliptera::domain::{ClipLayout, StudioCrop};
use cliptera::infrastructure::editor::{export, import, pictures, thumb};
use cliptera::infrastructure::output;
use cliptera::services::background::{Background, ServiceEvent};
use cliptera::services::editor::{
    EditorEvent, ExportReporter, ExportRequest, ImportRequest, PicturesRequest, ThumbsRequest,
};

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

fn run(args: &[&str], out: &Path) {
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(out)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn block<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// Red for 3 s, green for 3 s, blue for 4 s, with a 440 Hz tone.
fn colours(dir: &Path) -> PathBuf {
    // Awkward on purpose: paths must never be parsed as filter syntax.
    let path = dir.join("it's [live], 100%; #1.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:s=640x360:r=30:d=3",
            "-f",
            "lavfi",
            "-i",
            "color=lime:s=640x360:r=30:d=3",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=640x360:r=30:d=4",
            "-f",
            "lavfi",
            "-i",
            "sine=440:sample_rate=48000:duration=10",
            "-filter_complex",
            "[0][1][2]concat=n=3,format=yuv420p[v]",
            "-map",
            "[v]",
            "-map",
            "3:a",
            "-c:v",
            "libx264",
            "-g",
            "300",
            "-c:a",
            "aac",
        ],
        &path,
    );
    path
}

/// White, upright, 25 fps, without sound.
fn silent(dir: &Path) -> PathBuf {
    let path = dir.join("silent.mkv");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=white:s=180x320:r=25:d=4",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &path,
    );
    path
}

fn read(id: u32, path: &Path) -> Result<Asset, String> {
    block(import(&ImportRequest {
        id,
        path: path.to_owned(),
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
    }))
}

fn render(project: &EditProject, output: &Path) -> Result<PathBuf, String> {
    render_part(project, None, output)
}

/// Renders the timeline, or only `part` of the video.
fn render_part(project: &EditProject, part: Option<u32>, output: &Path) -> Result<PathBuf, String> {
    let request = ExportRequest {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        project: project.clone(),
        fonts: Default::default(),
        part,
        output: output.to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (background, events) = Background::new(runtime.handle().clone());
    let report = ExportReporter::new(1, background.sink());
    let made = runtime.block_on(export(&request, &report));
    for event in events.drain() {
        if let ServiceEvent::Editor(EditorEvent::Progress { fraction, .. }) = event {
            assert!((0.0..=1.0).contains(&fraction));
        }
    }
    made
}

/// Colour at a point of the frame shown at `t`.
fn pixel(video: &Path, t: f64, (x, y): (u32, u32)) -> [u8; 3] {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &t.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("format=rgb24,crop=1:1:{x}:{y}"))
        .args(["-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    out.stdout[..3].try_into().unwrap()
}

/// Loudness (dB) between two times.
fn loudness(video: &Path, from: f64, to: f64) -> f64 {
    let out = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-ss",
            &from.to_string(),
            "-t",
            &(to - from).to_string(),
            "-i",
        ])
        .arg(video)
        .args(["-af", "volumedetect", "-vn", "-f", "null", "-"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let (_, rest) = text.split_once("mean_volume: ").expect("no sound");
    rest.split_whitespace().next().unwrap().parse().unwrap()
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 40)
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];
const BLACK: [u8; 3] = [0, 0, 0];

fn length(path: &Path) -> f64 {
    block(output::probe(Path::new("ffprobe"), path))
        .unwrap()
        .duration
        .unwrap()
        .as_secs_f64()
}

#[test]
fn files_are_read_as_they_are_shown() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wide = colours(dir.path());
    let asset = read(1, &wide).unwrap();
    assert_eq!(asset.size, Some((640, 360)));
    assert!(asset.has_audio && (asset.duration - 10.0).abs() < 0.2);

    // Turned by its metadata, as phones do.
    let turned = dir.path().join("turned.mp4");
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-display_rotation:v:0", "90", "-i"])
        .arg(&wide)
        .args(["-c", "copy"])
        .arg(&turned)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(read(2, &turned).unwrap().size, Some((360, 640)));

    let silent = read(3, &silent(dir.path())).unwrap();
    assert!(!silent.has_audio);
    let song = dir.path().join("song.mp3");
    run(&["-f", "lavfi", "-i", "sine=880:duration=2"], &song);
    let song = read(4, &song).unwrap();
    assert!(song.has_audio && !song.has_video());

    std::fs::write(dir.path().join("notes.mp4"), b"not a video").unwrap();
    assert!(read(5, &dir.path().join("notes.mp4")).is_err());
    assert!(read(6, &dir.path().join("missing.mp4")).is_err());

    let request = ThumbsRequest {
        id: 1,
        path: wide,
        ffmpeg: "ffmpeg".into(),
        duration: 10.0,
        count: 5,
    };
    let frame = block(thumb(&request, 0)).unwrap();
    assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
    assert!(near(frame.rgba[..3].try_into().unwrap(), RED));
}

#[test]
fn cuts_speed_order_and_missing_sound_are_exact() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut project = EditProject {
        assets: vec![
            read(1, &colours(dir.path())).unwrap(),
            read(2, &silent(dir.path())).unwrap(),
        ],
        next_id: 2,
        ..Default::default()
    };
    // Blue (6–8 s, twice as fast), white without sound, then green.
    let a = project.append(1).unwrap();
    project.trim(a, 6.0, -2.0);
    project.timeline.clips[0].speed = 2.0;
    let b = project.append(2).unwrap();
    project.trim(b, 1.0, -1.0);
    let c = project.append(1).unwrap();
    project.trim(c, 3.0, -4.0);
    project.timeline.clips[2].volume = 0.0;
    assert_eq!(project.timeline.length(), 1.0 + 2.0 + 3.0);

    let out = render(&project, &dir.path().join("out [1], it's.mp4")).unwrap();
    assert!((length(&out) - 6.0).abs() < 0.1, "{}", length(&out));
    let middle = (320, 180);
    for (t, colour) in [
        (0.1, BLUE),
        (0.9, BLUE),
        (1.1, WHITE),
        (2.9, WHITE),
        (3.1, GREEN),
        (5.9, GREEN),
    ] {
        let seen = pixel(&out, t, middle);
        assert!(near(seen, colour), "{t}: {seen:?}");
    }
    // An upright clip gets black bars on a wide canvas.
    assert!(near(pixel(&out, 2.0, (20, 180)), BLACK));
    assert!(loudness(&out, 0.1, 0.9) > -30.0);
    assert!(loudness(&out, 1.3, 2.7) < -60.0, "a clip without sound");
    assert!(loudness(&out, 3.3, 5.7) < -60.0, "a muted clip");

    // Never replaces an earlier export.
    let again = render(&project, &dir.path().join("out [1], it's.mp4")).unwrap();
    assert_eq!(again.file_name().unwrap(), "out [1], it's (1).mp4");
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(".cliptera"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn looks_texts_fades_shape_and_music_are_rendered() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("song.wav");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=880:duration=1.5",
            "-af",
            "volume=4",
        ],
        &song,
    );
    let mut project = EditProject {
        assets: vec![
            read(1, &colours(dir.path())).unwrap(),
            read(2, &silent(dir.path())).unwrap(),
            read(3, &song).unwrap(),
        ],
        next_id: 3,
        ..Default::default()
    };
    project.append(2);
    project.append(1);
    project.timeline.aspect = Aspect::Tall;
    project.timeline.fit = Fit::Fill;
    project.timeline.quality = Quality::P720;
    project.timeline.clips[0].fade_in = 1.0;
    project.timeline.clips[1].filter = Filter::BlackWhite;
    project.timeline.music = Some(Music {
        asset: 3,
        volume: 1.0,
        fade_out: true,
    });
    // Over both clips, as a box so that its colour can be measured.
    project.add_text(2.0, 0xFFFFFF);
    let text = &mut project.timeline.texts[0];
    text.end = 6.0;
    text.text = "مرحبا Hello".into();
    text.style = TextStyle::Box;
    text.y = 0.5;
    text.size = 0.12;

    let out = render(&project, &dir.path().join("out.mp4")).unwrap();
    let media = block(output::probe(Path::new("ffprobe"), &out)).unwrap();
    assert_eq!(media.resolution(), Some((720, 1280)));
    assert!((length(&out) - 14.0).abs() < 0.1);
    let corner = (20, 20);
    assert!(near(pixel(&out, 0.0, corner), BLACK), "fades in");
    assert!(near(pixel(&out, 1.5, corner), WHITE));
    // Red without its colour is grey.
    let [r, g, b] = pixel(&out, 5.0, corner);
    assert!(r.abs_diff(g) < 12 && g.abs_diff(b) < 12, "{r} {g} {b}");
    // The box is black on white, only while the text lasts.
    let has_box = |t: f64| {
        (200..520)
            .step_by(8)
            .any(|x| near(pixel(&out, t, (x, 600)), BLACK) || near(pixel(&out, t, (x, 640)), BLACK))
    };
    assert!(!has_box(1.8) && has_box(2.3) && has_box(3.8));
    // The music repeats under a clip without sound and fades at the end.
    assert!(loudness(&out, 2.0, 3.8) > -25.0);
    assert!(loudness(&out, 13.8, 14.0) < loudness(&out, 9.0, 11.0) - 1.0);
}

#[test]
fn a_blur_hides_its_part_only_while_it_shows() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // Black on the left, white on the right.
    let path = dir.path().join("edge.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:s=640x360:r=30:d=3",
            "-vf",
            "drawbox=x=320:y=0:w=320:h=360:color=white:t=fill,format=yuv420p",
            "-c:v",
            "libx264",
        ],
        &path,
    );
    let mut project = EditProject {
        assets: vec![read(1, &path).unwrap()],
        next_id: 1,
        ..Default::default()
    };
    project.append(1);
    // Over the middle of the edge, from 1 s to 2 s, as strong as it goes.
    let id = project.add_blur(1.0);
    let blur = project
        .timeline
        .blurs
        .iter_mut()
        .find(|b| b.id == id)
        .unwrap();
    (blur.end, blur.width, blur.height, blur.strength) = (2.0, 0.4, 0.5, 1.0);
    // And a text in two lines, drawn over it.
    project.add_text(0.0, 0xFFFFFF);
    let text = &mut project.timeline.texts[0];
    (text.text, text.y, text.style) = ("One\nTwo".into(), 0.12, TextStyle::Box);

    let out = render(&project, &dir.path().join("out.mp4")).unwrap();
    let (left, right) = ((310, 180), (330, 180));
    let grey = |c: [u8; 3]| c.iter().all(|v| (40..=215).contains(v));
    assert!(near(pixel(&out, 0.5, left), BLACK) && near(pixel(&out, 0.5, right), WHITE));
    let (l, r) = (pixel(&out, 1.5, left), pixel(&out, 1.5, right));
    assert!(grey(l) && grey(r) && l[0] < r[0], "{l:?} {r:?}");
    // Only its part of the picture.
    assert!(near(pixel(&out, 1.5, (310, 330)), BLACK));
    assert!(near(pixel(&out, 1.5, (330, 330)), WHITE));
    assert!(near(pixel(&out, 2.5, left), BLACK) && near(pixel(&out, 2.5, right), WHITE));
    // The text's box holds both lines.
    let boxed = |y| {
        (240..400)
            .step_by(8)
            .any(|x| near(pixel(&out, 0.5, (x, y)), BLACK))
    };
    assert!(boxed(20) && boxed(70), "two lines");
}

#[test]
fn many_clips_join_without_drift() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut project = EditProject {
        assets: vec![read(1, &colours(dir.path())).unwrap()],
        next_id: 1,
        timeline: Timeline::default(),
    };
    // 20 clips of 0.31 s: more than one part, none a whole number of frames.
    for n in 0..20 {
        let id = project.append(1).unwrap();
        let start = if n % 2 == 0 { 0.5 } else { 6.5 };
        project.trim(id, start, start + 0.31 - 10.0);
    }
    let total = project.timeline.length();
    assert!((total - 6.2).abs() < 1e-6);
    let out = render(&project, &dir.path().join("out.mp4")).unwrap();
    assert!((length(&out) - total).abs() < 0.1, "{}", length(&out));
    for n in [0, 7, 8, 9, 15, 16, 19] {
        let seen = pixel(&out, (f64::from(n) + 0.5) * 0.31, (320, 180));
        let colour = if n % 2 == 0 { RED } else { BLUE };
        assert!(near(seen, colour), "{n}: {seen:?}");
    }
    // Without its file the reason is given and nothing is written.
    std::fs::remove_file(&project.assets[0].path).unwrap();
    let error = render(&project, &dir.path().join("gone.mp4")).unwrap_err();
    assert!(error.contains("was deleted"), "{error}");
    assert!(!dir.path().join("gone.mp4").exists());
}

/// The colours of a frame of `colour` (640×360) after `filter`, which reads
/// `[in]` and writes `[out]`, at `points`.
fn filtered(colour: &str, filter: &str, points: &[(u32, u32)]) -> Vec<[u8; 3]> {
    points
        .iter()
        .map(|(x, y)| {
            let out = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("color=c={colour}:s=640x360:d=0.1"))
                .arg("-filter_complex")
                .arg(format!(
                    "[0:v]null[in];{filter};[out]format=rgb24,crop=1:1:{x}:{y}[px]"
                ))
                .args(["-map", "[px]", "-frames:v", "1", "-f", "rawvideo", "pipe:1"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout[..3].try_into().unwrap()
        })
        .collect()
}

#[test]
fn blurred_backgrounds_keep_the_colours_of_frames_the_card_decoded() {
    if !available() {
        return;
    }
    // Frames decoded on the graphics card come as NV12. Both blurred
    // backgrounds, Edit's and the subtitles', are the picture's colour at their
    // left and right, whatever form the frames come in.
    let orange = [200, 100, 50];
    let edit = EditClip::default().picture((360, 640), Fit::Blur, "", false);
    let convey = ClipLayout::Blur.filter("in", "out");
    for form in ["yuv420p", "nv12"] {
        let edit = format!("[in]format={form},{edit}[out]");
        for seen in filtered("0xC86432", &edit, &[(8, 8), (351, 8), (351, 631)]) {
            assert!(near(seen, orange), "Edit, {form}: {seen:?}");
        }
        let convey = format!(
            "[in]format={form}[src];{}",
            convey.replacen("[in]", "[src]", 1)
        );
        for seen in filtered("0xC86432", &convey, &[(8, 8), (1071, 8), (1071, 1911)]) {
            assert!(near(seen, orange), "Cuts & Subtitles, {form}: {seen:?}");
        }
    }
}

#[test]
fn the_hook_plays_its_moments_first_then_the_video_with_its_text_and_music() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("song.wav");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=880:duration=1.5",
            "-af",
            "volume=4",
        ],
        &song,
    );
    let mut project = EditProject {
        assets: vec![
            read(1, &colours(dir.path())).unwrap(),
            read(2, &silent(dir.path())).unwrap(),
            read(3, &song).unwrap(),
        ],
        next_id: 3,
        ..Default::default()
    };
    project.timeline.fit = Fit::Fill;
    project.append(1).unwrap();
    project.append(2).unwrap();
    project.timeline.music = Some(Music {
        asset: 3,
        volume: 1.0,
        fade_out: false,
    });
    // On the video's first second, where a title goes.
    project.add_text(0.0, 0xFFFFFF);
    let text = &mut project.timeline.texts[0];
    text.end = 1.0;
    text.text = "WAIT".into();
    text.style = TextStyle::Box;
    text.y = 0.16;
    text.size = 0.075;
    // A second of the white clip without sound, then a second of blue.
    for (from, to) in [(11.0, 12.0), (7.0, 8.0)] {
        let picked = project.add_to_hook(from, to);
        assert_eq!(picked.len(), 1);
        let end = project.timeline.hook_length();
        assert!(project.timeline.place_moment(picked[0], end, 0.5));
    }
    assert_eq!(project.timeline.length(), 14.0, "the video is as it was");

    let out = render(&project, &dir.path().join("hooked.mp4")).unwrap();
    assert!((length(&out) - 16.0).abs() < 0.1, "{}", length(&out));
    let middle = (320, 180);
    for (t, colour) in [
        // The first moment catches the eye at once: no flash.
        (0.02, WHITE),
        (0.9, WHITE),
        // The next moment, and the video, flash in from white.
        (1.01, WHITE),
        (1.5, BLUE),
        (2.01, WHITE),
        (2.6, RED),
        (6.5, GREEN),
        (11.5, BLUE),
        (13.0, WHITE),
    ] {
        let seen = pixel(&out, t, middle);
        assert!(near(seen, colour), "{t}: {seen:?}");
    }
    // The video's text stays on its pictures, after the hook.
    let title = (320, 58);
    assert!(near(pixel(&out, 0.5, title), WHITE));
    assert!(near(pixel(&out, 1.5, title), BLUE));
    assert!(!near(pixel(&out, 2.6, title), RED));
    assert!(near(pixel(&out, 3.5, title), RED));
    // The moments keep their own sound; the music comes in with the video.
    assert!(loudness(&out, 0.1, 0.9) < -45.0);
    assert!(loudness(&out, 1.1, 1.9) > -30.0);
    assert!(loudness(&out, 12.5, 15.5) > -25.0);
}

#[test]
fn videos_pictures_and_gifs_go_on_top_with_their_sound() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = colours(dir.path());
    // Yellow on the left, see-through on the right.
    let png = dir.path().join("sticker [1].png");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=yellow:s=64x64",
            "-vf",
            "format=rgba,pad=128:64:0:0:color=black@0",
            "-frames:v",
            "1",
        ],
        &png,
    );
    let gif = dir.path().join("moving.gif");
    run(
        &["-f", "lavfi", "-i", "color=magenta:s=80x80:r=10:d=1"],
        &gif,
    );
    let mut project = EditProject {
        assets: vec![
            read(1, &video).unwrap(),
            read(2, &png).unwrap(),
            read(3, &gif).unwrap(),
        ],
        next_id: 3,
        ..Default::default()
    };
    assert_eq!(project.assets[1].kind, AssetKind::Image);
    assert_eq!(project.assets[1].size, Some((128, 64)));
    assert_eq!(project.assets[2].kind, AssetKind::Gif);
    assert!((project.assets[2].duration - 1.0).abs() < 0.15);
    // The preview's frames: the picture see-through where it is, the GIF's
    // at a steady rate.
    let read_pictures = |asset: &Asset| {
        block(pictures(&PicturesRequest {
            id: asset.id,
            path: asset.path.clone(),
            ffmpeg: "ffmpeg".into(),
            kind: asset.kind,
            duration: asset.duration,
            size: asset.size.unwrap(),
        }))
        .unwrap()
    };
    let still = read_pictures(&project.assets[1]);
    assert_eq!(still.frames.len(), 1);
    let frame = &still.frames[0];
    assert_eq!((frame.width, frame.height), (128, 64));
    let alpha = |x: u32| frame.rgba[(x * 4 + 3) as usize];
    assert_eq!((alpha(10), alpha(100)), (255, 0));
    let moving = read_pictures(&project.assets[2]);
    assert!(
        (14..=16).contains(&moving.frames.len()),
        "{}",
        moving.frames.len()
    );
    assert_eq!(moving.rate, 15.0);

    project.append(1).unwrap();
    // Only the video on top is heard.
    project.timeline.clips[0].volume = 0.0;

    // The video in a corner, 2–5 s, from its own start: red over green.
    let pip = project.add_layer(1, 2.0).unwrap();
    assert!(project.time_layer(pip, 2.0, 5.0));
    assert!(project.place_layer(pip, 0.25, 0.25, 0.25));
    // The picture, 6–8 s.
    let sticker = project.add_layer(2, 6.0).unwrap();
    assert!(project.time_layer(sticker, 6.0, 8.0));
    assert!(project.place_layer(sticker, 0.75, 0.75, 0.2));
    // The GIF, half see-through, repeated from 0.5 to 3 s.
    let moving = project.add_layer(3, 0.5).unwrap();
    assert!(project.time_layer(moving, 0.5, 3.0));
    assert!(project.place_layer(moving, 0.75, 0.25, 0.15));
    project.timeline.layers[2].opacity = 0.5;

    let out = render(&project, &dir.path().join("on top.mp4")).unwrap();
    assert!((length(&out) - 10.0).abs() < 0.1, "{}", length(&out));
    let corner = (160, 90);
    for (t, colour) in [(1.0, RED), (2.5, RED), (4.0, RED), (4.9, RED), (5.5, GREEN)] {
        let seen = pixel(&out, t, corner);
        assert!(near(seen, colour), "picture in picture at {t}: {seen:?}");
    }
    assert!(
        near(pixel(&out, 4.0, (320, 300)), GREEN),
        "the video around it"
    );
    for (t, point, colour) in [
        (5.5, (440, 270), GREEN),
        (7.0, (440, 270), [255, 255, 0]),
        (7.0, (520, 270), BLUE),
        (8.5, (440, 270), BLUE),
    ] {
        let seen = pixel(&out, t, point);
        assert!(near(seen, colour), "picture at {t} {point:?}: {seen:?}");
    }
    let half = [255, 0, 128];
    for t in [0.7, 2.6] {
        let seen = pixel(&out, t, (480, 90));
        assert!(near(seen, half), "GIF at {t}: {seen:?}");
    }
    assert!(near(pixel(&out, 3.5, (480, 90)), GREEN));
    assert!(
        loudness(&out, 2.3, 4.7) > -30.0,
        "the video on top is heard"
    );
    assert!(loudness(&out, 0.2, 1.7) < -60.0);
    assert!(loudness(&out, 5.5, 9.5) < -60.0);
}

/// Grey that changes with every frame, the same all over the picture, with a
/// red box where the webcam is.
fn flicker(dir: &Path) -> PathBuf {
    let path = dir.join("flicker.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=gray:s=320x180:r=30:d=4,format=yuv420p,\
             geq=lum='40+mod(N*37,160)':cb=128:cr='if(gte(X,120)*lt(Y,22),220,128)'",
            "-f",
            "lavfi",
            "-i",
            "sine=440:sample_rate=48000:duration=4",
            "-c:v",
            "libx264",
            "-qp",
            "4",
            "-c:a",
            "aac",
            "-shortest",
        ],
        &path,
    );
    path
}

/// The brightness of every frame at two places, 8 by 8 pixels each.
fn brightness(video: &Path, places: [(u32, u32); 2]) -> Vec<(u8, u8)> {
    let [a, b] = places.map(|(x, y)| format!("crop=8:8:{x}:{y},scale=1:1:flags=area"));
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .arg("-filter_complex")
        .arg(format!(
            "[0:v]format=gray,split[a][b];[a]{a}[x];[b]{b}[y];[x][y]hstack"
        ))
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    out.stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| (p[0], p[1]))
        .collect()
}

#[test]
fn a_part_of_the_video_moves_with_it_frame_by_frame() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut project = EditProject {
        assets: vec![read(1, &flicker(dir.path())).unwrap()],
        next_id: 1,
        ..Default::default()
    };
    // Cuts between frames, and a piece that plays faster.
    let a = project.append(1).unwrap();
    project.trim(a, 0.317, 0.0);
    project.split(1.21).unwrap();
    project.split(2.05).unwrap();
    project.timeline.clips[1].speed = 1.5;
    let webcam = StudioCrop::new(0.75, 0.0, 0.25, 0.25);
    let part = project.cut_part(webcam, 0.5).unwrap();
    let total = project.timeline.length();
    assert!((project.layer(part).unwrap().end - total).abs() < 1e-6);
    project.time_layer(part, 0.4, total - 0.5);

    let out = render(&project, &dir.path().join("out.mp4")).unwrap();
    // The part is in the middle, 128 px wide; the picture is beside it.
    let frames = brightness(&out, [(156, 86), (20, 90)]);
    assert!((frames.len() as f64 - total * 30.0).abs() < 2.0);
    for (n, (part, video)) in frames.iter().enumerate() {
        assert!(part.abs_diff(*video) < 10, "{n}: {part} {video}");
    }
    let red = |t: f64| pixel(&out, t, (160, 90));
    let reddish = |p: [u8; 3]| i32::from(p[0]) - i32::from(p[1]) > 80;
    assert!(!reddish(red(0.2)) && reddish(red(0.6)), "from 0.4 s");
    assert!(reddish(red(1.5)) && reddish(red(total - 0.7)));
    assert!(!reddish(red(total - 0.3)));

    // Upright, where the webcam itself is cut off at the side.
    project.timeline.aspect = Aspect::Tall;
    project.timeline.fit = Fit::Fill;
    project.timeline.quality = Quality::P720;
    let tall = render(&project, &dir.path().join("tall.mp4")).unwrap();
    let frames = brightness(&tall, [(356, 636), (40, 636)]);
    for (n, (part, video)) in frames.iter().enumerate() {
        assert!(part.abs_diff(*video) < 10, "{n}: {part} {video}");
    }
    assert!(reddish(pixel(&tall, 1.0, (360, 640))));

    // By itself: its own size and time, with the sound.
    let alone = render_part(&project, Some(part), &dir.path().join("part.mp4")).unwrap();
    let media = block(output::probe(Path::new("ffprobe"), &alone)).unwrap();
    assert_eq!(media.resolution(), Some((80, 44)));
    assert!((length(&alone) - (total - 0.9)).abs() < 0.1);
    assert!(reddish(pixel(&alone, 1.0, (4, 4))) && reddish(pixel(&alone, 1.0, (76, 40))));
    assert!(loudness(&alone, 0.2, 1.0) > -30.0);
}

/// Of every frame, how far it is from black at three places: a text's, a
/// blur's edge and what is on top.
fn marks(video: &Path) -> Vec<[u8; 3]> {
    let places = ["crop=64:16:128:82", "crop=8:8:16:16", "crop=8:8:276:146"];
    let mut graph = String::from("[0:v]format=gray,split=3[a][b][c];");
    for (name, place) in ["a", "b", "c"].iter().zip(places) {
        graph += &format!("[{name}]{place},scale=1:1:flags=area[{name}{name}];");
    }
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .arg("-filter_complex")
        .arg(graph + "[aa][bb][cc]hstack=3")
        .args(["-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    out.stdout.as_chunks::<3>().0.to_vec()
}

#[test]
fn what_is_timed_starts_and_ends_on_its_exact_frame() {
    if !available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // Black, with a white corner that a blur over its edge greys.
    let base = dir.path().join("base.mp4");
    run(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:s=320x180:r=30:d=6,drawbox=0:0:16:16:white:fill",
            "-c:v",
            "libx264",
            "-qp",
            "4",
            "-pix_fmt",
            "yuv420p",
        ],
        &base,
    );
    let white = dir.path().join("white.png");
    run(
        &["-f", "lavfi", "-i", "color=white:s=64x64", "-frames:v", "1"],
        &white,
    );
    let mut project = EditProject {
        assets: vec![read(1, &base).unwrap(), read(2, &white).unwrap()],
        next_id: 2,
        ..Default::default()
    };
    project.append(1).unwrap();
    let frame = |n: f64| n / 30.0;
    let text = project.add_text(0.0, 0xffffff);
    let blur = project.add_blur(0.0);
    let layer = project.add_layer(2, 0.0).unwrap();
    // Dragged there on the timeline.
    let drags = [
        (Timed::Text(text), 31.0, 74.0),
        (Timed::Blur(blur), 47.0, 101.0),
        (Timed::Layer(layer), 13.0, 89.0),
    ];
    for (item, from, to) in drags {
        for (grip, wanted) in [(Grip::End, to), (Grip::Start, from)] {
            let span = project.span(item).unwrap();
            let now = if grip == Grip::End { span.1 } else { span.0 };
            let pull = Pull {
                grip,
                by: frame(wanted) - now + 0.004,
                reach: 0.0,
                room: 0.0,
                playhead: None,
            };
            project.pull(item, &pull).unwrap();
        }
    }
    project.timeline.texts[0].text = "MMMM".into();
    let b = project.timeline.blurs.iter_mut().find(|b| b.id == blur);
    let b = b.unwrap();
    (b.x, b.y, b.width, b.height, b.strength) = (0.0, 0.0, 0.25, 0.4, 1.0);
    let l = project.timeline.layers.iter_mut().find(|l| l.id == layer);
    let l = l.unwrap();
    (l.x, l.y, l.size) = (0.875, 0.83, 0.15);

    // After the hook's flash, which is white all over.
    let first_and_last = |video: &Path, at: usize, after: usize| -> (usize, usize) {
        let frames = marks(video);
        let seen = |n: &usize| frames[*n][at] > 8;
        let shown: Vec<usize> = (after..frames.len()).filter(seen).collect();
        assert!(!shown.is_empty(), "{at} never shows: {frames:?}");
        let (first, last) = (shown[0], *shown.last().unwrap());
        assert_eq!(shown.len(), last - first + 1, "without a gap");
        (first, last)
    };
    let out = render(&project, &dir.path().join("out.mp4")).unwrap();
    for (at, (_, from, to)) in drags.iter().enumerate() {
        let wanted = (*from as usize, *to as usize - 1);
        assert_eq!(first_and_last(&out, at, 0), wanted, "{at}");
    }

    // After a hook of 25 frames, all of them 25 frames later.
    let moment = project.add_to_hook(frame(120.0), frame(145.0))[0];
    assert!(project.timeline.place_moment(moment, 0.0, 0.0));
    let out = render(&project, &dir.path().join("hooked.mp4")).unwrap();
    for (at, (_, from, to)) in drags.iter().enumerate() {
        let wanted = (*from as usize + 25, *to as usize - 1 + 25);
        assert_eq!(first_and_last(&out, at, 34), wanted, "{at}, after the hook");
    }
}
