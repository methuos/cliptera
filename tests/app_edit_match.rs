//! What Edit's preview shows is what it exports: one timeline with a clip
//! for each thing that can be done to a clip, with texts, blurs, a picture on
//! top and music, looked at in the preview and in the exported file.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cliptera::app::editor::{EditAction as E, EditParam as P, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::{Aspect, Filter, Fit, Id, TextStyle};
use cliptera::domain::ThemeMode;
use cliptera::ui::EditUi;
use rig::Rig;
use slint::{ComponentHandle, Model};

/// A picture as a grid of average colours: its size, then red, green and
/// blue of each cell in rows.
struct Grid(Vec<[f64; 3]>);

const COLUMNS: usize = 48;
const ROWS: usize = 48;

fn grid(rgb: &[u8], width: usize, height: usize) -> Grid {
    let mut cells = vec![[0.0; 3]; COLUMNS * ROWS];
    let mut counts = vec![0.0; COLUMNS * ROWS];
    for y in 0..height {
        for x in 0..width {
            let cell = y * ROWS / height * COLUMNS + x * COLUMNS / width;
            counts[cell] += 1.0;
            for c in 0..3 {
                cells[cell][c] += f64::from(rgb[(y * width + x) * 3 + c]);
            }
        }
    }
    for (cell, count) in cells.iter_mut().zip(counts) {
        cell.iter_mut().for_each(|v| *v /= f64::max(count, 1.0));
    }
    Grid(cells)
}

impl Grid {
    /// The average difference, and the share of cells that differ plainly.
    fn apart(&self, other: &Self) -> (f64, f64) {
        let mut sum = 0.0;
        let mut plainly = 0.0;
        for (a, b) in self.0.iter().zip(&other.0) {
            let most = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f64::max);
            sum += (0..3).map(|c| (a[c] - b[c]).abs()).sum::<f64>() / 3.0;
            plainly += f64::from(u8::from(most > 40.0));
        }
        let count = self.0.len() as f64;
        (sum / count, plainly / count)
    }
}

/// Whether two pictures so far [`Grid::apart`] look the same.
fn close(name: &str, (apart, plainly): (f64, f64)) -> bool {
    let (most, cells) = if name.starts_with("blur ") {
        // The tests' renderer enlarges a blurred part without smoothing it.
        (4.5, 0.06)
    } else if name == "plain, tall, blurred" {
        // The light scaler puts the preview's blurred background up to 1 %
        // to the left; an exact one costs two to six times as much.
        (4.5, 0.02)
    } else if name == "text 6" {
        // Where a line breaks by itself, the preview's box is as wide as a
        // line may be, the export's as wide as its longest line.
        (4.5, 0.02)
    } else if name == "hd, tagged, tall, warm" && forgets_colours() {
        // The export says again which colours it has (`EditClip::look`). The
        // preview doesn't, and its player takes so tall a picture for HD.
        (4.5, 0.02)
    } else {
        (3.0, 0.02)
    };
    apart < most && plainly < cells
}

/// Whether this is an FFmpeg before 7, as Ubuntu 24.04 has: a filter that
/// converts a video's colours forgets which they were. Cliptera's own is newer.
fn forgets_colours() -> bool {
    static FORGETS: LazyLock<bool> = LazyLock::new(|| {
        let said = Command::new("ffmpeg").arg("-version").output().unwrap();
        let said = String::from_utf8_lossy(&said.stdout);
        // `ffmpeg version 6.1.1-3ubuntu5 Copyright …`
        let version = said.split_whitespace().nth(2).unwrap_or_default();
        let major = version.split('.').next().unwrap_or_default();
        major.parse::<u32>().is_ok_and(|major| major < 7)
    });
    *FORGETS
}

/// The picture in the preview, without the window round it.
fn previewed(rig: &Rig, name: &str) -> Grid {
    let canvas = rig.id("EditPreview::canvas").unwrap();
    let (p, s) = (canvas.absolute_position(), canvas.size());
    let picture = rig.app.window().window().take_snapshot().unwrap();
    let scale = rig.app.window().window().scale_factor();
    let (x, y) = (
        (p.x * scale).round() as usize,
        (p.y * scale).round() as usize,
    );
    let (w, h) = (
        (s.width * scale).floor() as usize,
        (s.height * scale).floor() as usize,
    );
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in y..y + h {
        for pixel in &picture.as_slice()[row * picture.width() as usize + x..][..w] {
            rgb.extend([pixel.r, pixel.g, pixel.b]);
        }
    }
    keep(&format!("{name}-preview"), &rgb, w, h);
    grid(&rgb, w, h)
}

/// The exported frame on the screen at `t`, its colours read as players read them.
fn exported(video: &Path, t: f64, name: &str) -> Grid {
    let ((w, h), rate, _) = rig::facts(video);
    assert_eq!(rate, "30/1");
    // The last frame before `t`, not the next one.
    let t = ((t * 30.0 + 1e-6).floor() - 0.5).max(0.0) / 30.0;
    let tagged = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=color_space", "-of", "csv=p=0"])
        .arg(video)
        .output()
        .unwrap();
    let matrix = match String::from_utf8_lossy(&tagged.stdout).trim() {
        "bt709" => "bt709",
        "smpte170m" | "bt470bg" => "bt601",
        // Players guess by the size.
        _ if w >= 1280 || h > 576 => "bt709",
        _ => "bt601",
    };
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{t:.4}"), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("scale=in_color_matrix={matrix},format=rgb24"))
        .args(["-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    let (w, h) = (w as usize, h as usize);
    assert_eq!(out.stdout.len(), w * h * 3, "no frame at {t}");
    keep(&format!("{name}-export"), &out.stdout, w, h);
    grid(&out.stdout, w, h)
}

/// Kept to be looked at, when `CLIPTERA_UI_CAPTURE_DIR` is set.
fn keep(name: &str, rgb: &[u8], w: usize, h: usize) {
    if let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") {
        let mut file = format!("P6\n{w} {h}\n255\n").into_bytes();
        file.extend(rgb);
        std::fs::write(PathBuf::from(dir).join(format!("{name}.ppm")), file).unwrap();
    }
}

fn ffmpeg(args: &[&str], out: &Path) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(out)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
}

/// Colour bars with a white block moving to the right, and a tone.
fn source(path: &Path, size: &str, seconds: &str, tags: &[&str]) {
    let moving = format!(
        "pal75bars=s={size}:r=30[b];color=white:s=60x60:r=30[w];\
         [b][w]overlay=x='40+W/8*t':y=H/4,format=yuv420p"
    );
    let mut args = vec!["-filter_complex", &moving];
    args.extend(["-f", "lavfi", "-i", "sine=440:sample_rate=48000"]);
    args.extend(["-t", seconds, "-c:v", "libx264", "-preset", "ultrafast"]);
    args.extend(["-crf", "10", "-g", "30", "-c:a", "aac"]);
    args.extend(tags);
    ffmpeg(&args, path);
}

/// How loud the export is from `t` on, for a tenth of a second.
fn loudness(video: &Path, t: f64) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{t:.4}"), "-i"])
        .arg(video)
        .args(["-t", "0.1", "-map", "0:a:0", "-ac", "1", "-f", "f32le", "-"])
        .output()
        .unwrap();
    let samples: Vec<f64> = out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f64::from(f32::from_le_bytes(*b)))
        .collect();
    (samples.iter().map(|s| s * s).sum::<f64>() / samples.len().max(1) as f64).sqrt()
}

struct Bench {
    rig: Rig,
    /// What differed too much.
    wrong: Vec<String>,
}

impl Bench {
    fn edit(&self, action: E) {
        self.rig.app.dispatch(Action::Edit(action));
    }

    fn last_clip(&self) -> Id {
        self.rig
            .app
            .with_state(|s| s.edit.project.timeline.clips.last().unwrap().id)
    }

    /// Adds a file to the media and waits for it.
    fn media(&self, path: &Path) -> Id {
        self.edit(E::AddFiles(vec![path.to_owned()]));
        self.rig.wait("the file", |s| s.edit.importing.is_empty());
        self.rig.app.with_state(|s| {
            let mut assets = s.edit.project.assets.iter();
            assets.find(|a| a.path == path).unwrap().id
        })
    }

    /// A clip at the end with `changes` made to it. When it plays.
    fn clip(&self, asset: Id, changes: Vec<E>) -> (f64, f64) {
        self.edit(E::Place(asset));
        self.edit(E::Select(Selected::Clip(self.last_clip())));
        for change in changes {
            self.edit(change);
        }
        self.rig.app.with_state(|s| {
            let timeline = &s.edit.project.timeline;
            let end = timeline.length();
            (end - timeline.clips.last().unwrap().length(), end)
        })
    }

    fn export(&self) -> PathBuf {
        self.edit(E::Export);
        // FFmpeg 6 on a slow computer takes its time for the blurred background.
        let patience = Duration::from_secs(300);
        let done = |s: &AppState| s.edit.export.is_none();
        self.rig.wait_for(patience, "the export", done);
        self.rig.pump(Duration::from_millis(100));
        let (failed, status, output) = self
            .rig
            .app
            .with_state(|s| (s.edit.failed, s.edit.status.clone(), s.edit.output.clone()));
        assert!(!failed, "{status}");
        // It would lie over the preview's corner.
        self.rig.app.dispatch(Action::DismissNotice);
        self.rig.pump(Duration::from_millis(300));
        output.unwrap()
    }

    /// Looks at the preview and the export at `t`.
    fn compare(&mut self, name: &str, video: &Path, t: f64) {
        self.edit(E::Select(Selected::Nothing));
        self.edit(E::Seek(t));
        let wanted = exported(video, t, name);
        // The preview draws its frame when it can: how long it takes shows.
        let since = Instant::now();
        let (apart, plainly) = loop {
            self.rig.pump(Duration::from_millis(100));
            let found = previewed(&self.rig, name).apart(&wanted);
            if close(name, found) || since.elapsed() > Duration::from_secs(4) {
                break found;
            }
        };
        println!(
            "{name:<28} {t:>6.2} s   apart {apart:>6.2}   cells {:>5.1} %   after {:.1} s",
            plainly * 100.0,
            since.elapsed().as_secs_f64()
        );
        if !close(name, (apart, plainly)) {
            self.wrong
                .push(format!("{name}: {apart:.1}, {:.1} %", plainly * 100.0));
        }
    }
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn the_export_shows_what_the_preview_showed() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    rig.resize(1500.0, 1000.0);
    rig.tab("Edit");
    let mut bench = Bench {
        rig,
        wrong: Vec::new(),
    };
    let path = bench.rig.path("bars.mp4");
    source(&path, "640x360", "2", &[]);
    let bars = bench.media(&path);
    bench.edit(E::ClearTimeline);

    // A clip for each property, each looked at in its middle.
    let set = |param, value| vec![E::Set(param, value)];
    let looks: Vec<(&str, Vec<E>)> = vec![
        ("plain", vec![]),
        ("vivid", vec![E::SetFilter(Filter::Vivid)]),
        ("warm", vec![E::SetFilter(Filter::Warm)]),
        ("cool", vec![E::SetFilter(Filter::Cool)]),
        ("black and white", vec![E::SetFilter(Filter::BlackWhite)]),
        ("vintage", vec![E::SetFilter(Filter::Vintage)]),
        ("brighter", set(P::Brightness, 0.6)),
        ("darker", set(P::Brightness, -0.6)),
        ("more contrast", set(P::Contrast, 0.7)),
        ("less contrast", set(P::Contrast, -0.7)),
        ("more saturation", set(P::Saturation, 0.7)),
        ("less saturation", set(P::Saturation, -0.7)),
        ("rotated 90", vec![E::SetRotation(1)]),
        ("rotated 180", vec![E::SetRotation(2)]),
        ("rotated 270", vec![E::SetRotation(3)]),
        ("mirrored", vec![E::Flip]),
        ("rotated 90 and mirrored", vec![E::SetRotation(1), E::Flip]),
        ("fast 2x", set(P::Speed, 2.0)),
        ("fast 4x", set(P::Speed, 4.0)),
        ("slow 0.5x", set(P::Speed, 0.5)),
        (
            "everything",
            vec![
                E::SetFilter(Filter::Warm),
                E::Set(P::Brightness, 0.2),
                E::Set(P::Contrast, 0.3),
                E::Set(P::Saturation, -0.4),
                E::SetRotation(2),
                E::Flip,
                E::Set(P::Speed, 1.5),
            ],
        ),
    ];
    let mut moments = Vec::new();
    for (name, changes) in looks {
        let (from, to) = bench.clip(bars, changes);
        moments.push((name.to_owned(), (from + to) / 2.0 + 0.01));
    }
    // Fades, looked at along them.
    let (from, to) = bench.clip(bars, vec![E::Set(P::FadeIn, 0.8), E::Set(P::FadeOut, 0.8)]);
    for (name, t) in [
        ("fade in, a quarter", from + 0.21),
        ("fade in, three quarters", from + 0.61),
        ("fade out, a quarter", to - 0.59),
        ("fade out, three quarters", to - 0.19),
    ] {
        moments.push((name.to_owned(), t));
    }
    let video = bench.export();
    for (name, t) in &moments {
        bench.compare(name, &video, *t);
    }
    // The other ways clips of another shape are shown.
    for (fit, name) in [(Fit::Fill, "filled"), (Fit::Blur, "blurred")] {
        bench.edit(E::SetFit(fit));
        bench.edit(E::SetAspect(Aspect::Tall));
        let video = bench.export();
        for (look, t) in moments
            .iter()
            .filter(|m| m.0 == "plain" || m.0 == "rotated 90")
        {
            bench.compare(&format!("{look}, tall, {name}"), &video, *t);
        }
    }

    // Texts, blurs and a picture on top, over plain clips.
    bench.edit(E::ClearTimeline);
    bench.edit(E::SetAspect(Aspect::Original));
    bench.edit(E::SetFit(Fit::Bars));
    for _ in 0..6 {
        bench.clip(bars, vec![]);
    }
    let texts = [
        ("Outline", TextStyle::Outline, 0.09, (0.5, 0.2), 0),
        ("Boxed words", TextStyle::Box, 0.12, (0.3, 0.5), 2),
        ("Plain\ntwo lines", TextStyle::Plain, 0.2, (0.6, 0.7), 1),
        ("مرحبا بالعالم", TextStyle::Outline, 0.16, (0.5, 0.35), 4),
        (
            "A long text that has to be broken into several lines to fit",
            TextStyle::Outline,
            0.1,
            (0.5, 0.5),
            7,
        ),
        // One box round lines of different lengths, typed and wrapped.
        (
            "One\nbox round\nevery line of it",
            TextStyle::Box,
            0.12,
            (0.4, 0.45),
            0,
        ),
        (
            "A long text in a box that has to be broken into several lines",
            TextStyle::Box,
            0.1,
            (0.5, 0.5),
            2,
        ),
        ("سطر\nوسطر أطول منه", TextStyle::Box, 0.13, (0.6, 0.6), 3),
    ];
    let mut moments = Vec::new();
    for (n, (words, style, size, (x, y), color)) in texts.into_iter().enumerate() {
        let from = n as f64;
        bench.edit(E::Seek(from));
        bench.edit(E::AddText);
        let id = bench
            .rig
            .app
            .with_state(|s| s.edit.project.timeline.texts.last().unwrap().id);
        bench.edit(E::TypeText(id, words.to_owned()));
        bench.edit(E::StopTyping);
        bench.edit(E::Select(Selected::Text(id)));
        bench.edit(E::SetTextStyle(style));
        bench.edit(E::SetTextColor(color));
        bench.edit(E::SizeText(id, x, y, size));
        bench.edit(E::TimeText(id, from, from + 1.0));
        moments.push((format!("text {n}"), from + 0.51));
    }
    for (n, strength) in [0.1, 0.5, 1.0].into_iter().enumerate() {
        let from = 8.0 + n as f64 * 0.8;
        bench.edit(E::Seek(from));
        bench.edit(E::AddBlur);
        let id = bench
            .rig
            .app
            .with_state(|s| s.edit.project.timeline.blurs.last().unwrap().id);
        bench.edit(E::PlaceBlur(id, 0.4, 0.4, 0.5, 0.5));
        bench.edit(E::Set(P::BlurStrength, strength));
        bench.edit(E::TimeBlur(id, from, from + 0.8));
        moments.push((format!("blur {strength}"), from + 0.41));
    }
    let picture = bench.rig.path("logo.png");
    ffmpeg(
        &["-f", "lavfi", "-i", "testsrc=s=200x100", "-frames:v", "1"],
        &picture,
    );
    let logo = bench.media(&picture);
    bench.edit(E::Seek(10.4));
    bench.edit(E::PlaceLayer(logo));
    let layer = bench
        .rig
        .app
        .with_state(|s| s.edit.project.timeline.layers.last().unwrap().id);
    bench.edit(E::MoveLayer(layer, 0.7, 0.3, 0.4));
    bench.edit(E::Set(P::LayerOpacity, 0.6));
    bench.edit(E::TimeLayer(layer, 10.4, 11.0));
    moments.push(("picture at 60 %".to_owned(), 10.71));
    let video = bench.export();
    for (name, t) in &moments {
        bench.compare(name, &video, *t);
    }

    // The colours of larger videos, with and without their file saying which
    // they are, and of a small one made larger.
    let tags = [
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
    ];
    for (name, size, tags, aspect) in [
        ("hd, tagged", "1280x720", &tags[..], Aspect::Original),
        ("hd, untagged", "1280x720", &[][..], Aspect::Original),
        ("small made larger", "640x360", &[][..], Aspect::Wide),
        ("hd, tagged, tall", "1280x720", &tags[..], Aspect::Tall),
    ] {
        let path = bench.rig.path(&format!("{name}.mp4"));
        source(&path, size, "1", tags);
        let asset = bench.media(&path);
        bench.edit(E::ClearTimeline);
        bench.edit(E::SetAspect(aspect));
        bench.clip(asset, vec![]);
        bench.clip(asset, vec![E::SetFilter(Filter::Warm)]);
        let video = bench.export();
        bench.compare(name, &video, 0.51);
        bench.compare(&format!("{name}, warm"), &video, 1.51);
    }

    // How loud it is: the tone at each volume and along its fades, against
    // the gain the preview plays it with.
    bench.edit(E::ClearTimeline);
    bench.edit(E::SetAspect(Aspect::Original));
    bench.clip(bars, vec![]);
    for volume in [0.0, 0.3, 1.0, 2.0] {
        bench.clip(bars, vec![E::Set(P::Volume, volume)]);
    }
    bench.clip(
        bars,
        vec![
            E::Set(P::Volume, 1.5),
            E::Set(P::FadeIn, 1.0),
            E::Set(P::FadeOut, 1.0),
        ],
    );
    bench.clip(bars, vec![E::Set(P::Speed, 2.0)]);
    let video = bench.export();
    let full = loudness(&video, 1.0);
    for t in [
        3.0, 5.0, 7.0, 9.0, 10.2, 10.5, 10.75, 11.25, 11.5, 11.75, 12.5,
    ] {
        let wanted = bench.rig.app.with_state(|s| {
            let timeline = &s.edit.project.timeline;
            let (index, at) = timeline.locate(t + 0.05).unwrap();
            timeline.clips[index].volume * timeline.clips[index].fade_level(at)
        });
        let heard = loudness(&video, t) / full;
        println!("sound at {t:>5.2} s   preview {wanted:.2}   export {heard:.2}");
        if (wanted - heard).abs() > 0.06 {
            bench
                .wrong
                .push(format!("sound at {t}: {wanted:.2}, {heard:.2}"));
        }
    }

    // The hook plays without the texts and the fades of where it is from.
    bench.edit(E::ClearTimeline);
    bench.clip(bars, vec![E::Set(P::FadeIn, 2.0)]);
    bench.edit(E::Seek(0.0));
    bench.edit(E::AddText);
    let text = bench
        .rig
        .app
        .with_state(|s| s.edit.project.timeline.texts.last().unwrap().id);
    bench.edit(E::TypeText(text, "Not in the hook".to_owned()));
    bench.edit(E::StopTyping);
    bench.edit(E::TimeText(text, 0.0, 2.0));
    bench.edit(E::AddToHook(0.2, 1.4));
    let moment = bench
        .rig
        .app
        .with_state(|s| s.edit.project.timeline.hook[0].id);
    bench.edit(E::PlaceMoment(moment, 0.0, 0.0));
    bench.edit(E::Seek(0.5));
    bench.rig.pump(Duration::from_millis(200));
    let window = bench.rig.app.window();
    let ui = window.global::<EditUi>();
    let shown = || (ui.get_overlays().row_count(), ui.get_shade() > 0.1);
    assert_eq!(shown(), (1, true), "the video itself has both");
    bench.edit(E::PlayHook);
    bench.rig.pump(Duration::from_millis(400));
    let playing = bench.rig.app.with_state(|s| s.edit.hook_playing);
    assert_eq!(playing, Some(0));
    assert_eq!(shown(), (0, false), "the hook has neither");
    bench.edit(E::TogglePlay);
    bench.rig.pump(Duration::from_millis(200));
    assert_eq!(shown(), (1, true), "and both are back after it");

    assert!(bench.wrong.is_empty(), "{:#?}", bench.wrong);
    assert!(bench.rig.errors().is_empty(), "{:?}", bench.rig.errors());
}
