//! What goes on top of the video in Edit, as a person puts it there: a
//! picture and a GIF added beside the video, another video from the media,
//! each moved, resized and timed with the mouse, seen on the preview and in
//! the export; the video's shape and quality beside the clip being edited.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::{AssetKind, Layer};
use cliptera::domain::ThemeMode;
use cliptera::ui::{EditUi, UiState};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rig::{facts, video, Rig};
use slint::{ComponentHandle, LogicalPosition, Model};

fn layers(state: &AppState) -> Vec<Layer> {
    state.edit.project.timeline.layers.clone()
}

fn ffmpeg(args: &[&str], out: &Path) {
    let result = std::process::Command::new("ffmpeg")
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

/// Colour at a point of the frame shown at `t`.
fn pixel(video: &Path, t: f64, (x, y): (u32, u32)) -> [u8; 3] {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &t.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("format=rgb24,crop=1:1:{x}:{y}"))
        .args(["-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    out.stdout[..3].try_into().unwrap()
}

fn centre(element: &ElementHandle) -> LogicalPosition {
    let (p, s) = (element.absolute_position(), element.size());
    LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
}

/// The one on the preview, not its block on the timeline below it.
fn on_preview(rig: &Rig, name: &str) -> ElementHandle {
    let mut all = rig.find_all(&format!("On top: {name}"), AccessibleRole::Button);
    all.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    all.into_iter().next().expect("on the preview")
}

fn on_timeline(rig: &Rig, name: &str) -> ElementHandle {
    let mut all = rig.find_all(&format!("On top: {name}"), AccessibleRole::Button);
    all.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    all.pop().expect("on the timeline")
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn videos_pictures_and_gifs_go_on_top_and_are_placed_with_the_mouse() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    rig.resize(1280.0, 900.0);
    let main = rig.path("match.mp4");
    video(&main, "testsrc2=s=1280x720:r=30", 10);
    let pip = rig.path("face cam.mp4");
    video(&pip, "color=red:s=640x360:r=30", 6);
    let sticker = rig.path("logo [1].png");
    // Yellow on the left, see-through on the right.
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=yellow:s=100x100",
            "-vf",
            "format=rgba,pad=200:100:0:0:color=black@0",
            "-frames:v",
            "1",
        ],
        &sticker,
    );
    let gif = rig.path("party.gif");
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=s=160x120:r=10:d=1"], &gif);
    rig.tab("Edit");
    rig.app
        .dispatch(Action::Edit(E::AddFiles(vec![main.clone()])));
    rig.wait("the video", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.clips.len() == 1
    });
    rig.pump(Duration::from_millis(800));

    // The clip is selected, and the video's shape and quality show above it.
    assert!(matches!(
        rig.app.with_state(|s| s.edit.selected),
        Selected::Clip(_)
    ));
    // Its settings show at once; its menu opens the panel if it was closed.
    rig.find("Speed", AccessibleRole::Slider);
    let name = rig
        .app
        .with_state(|s| s.edit.project.assets[0].name.clone());
    rig.click("Hide the settings panel");
    assert!(rig.find_all("Speed", AccessibleRole::Slider).is_empty());
    let clip = rig.find(&name, AccessibleRole::Button);
    rig.right_click_at(rig.middle(&clip));
    rig.menu("Colour, sound and more…");
    rig.find("Speed", AccessibleRole::Slider);
    rig.click_element(&rig.find("9:16", AccessibleRole::RadioButton));
    assert_eq!(
        rig.app.with_state(|s| s.edit.project.canvas()),
        (1080, 1920)
    );
    rig.click_element(&rig.find("16:9", AccessibleRole::RadioButton));
    rig.find("720p", AccessibleRole::RadioButton);
    rig.click("Hide the video's settings");
    assert!(rig.find_all("720p", AccessibleRole::RadioButton).is_empty());
    rig.click("Show the video's settings");
    rig.find("720p", AccessibleRole::RadioButton);

    // A picture and a GIF added with the video go on top of it, from the
    // playhead.
    rig.app.dispatch(Action::Edit(E::Seek(1.0)));
    rig.app.dispatch(Action::Edit(E::AddFiles(vec![
        sticker.clone(),
        gif.clone(),
    ])));
    rig.wait("the pictures", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.layers.len() == 2
    });
    let kinds: Vec<AssetKind> = rig.app.with_state(|s| {
        let p = &s.edit.project;
        layers(s)
            .iter()
            .map(|l| p.asset(l.asset).unwrap().kind)
            .collect()
    });
    assert_eq!(kinds, [AssetKind::Image, AssetKind::Gif]);
    rig.wait("their frames", |s| s.edit.pictures.len() == 2);
    rig.pump(Duration::from_millis(300));
    let ui = rig.app.window().global::<EditUi>();
    let shown = ui.get_on_top();
    assert_eq!(shown.row_count(), 2);
    assert!(shown.iter().all(|item| item.has_picture));
    rig.shot("edit-layers-pictures");

    // The GIF, on top of the picture, dragged off it to the right.
    let party = rig.app.with_state(|s| layers(s)[1].clone());
    let element = on_preview(&rig, "party.gif");
    let from = centre(&element);
    let canvas = element.size().width / party.size as f32;
    rig.drag(from, LogicalPosition::new(from.x + canvas * 0.3, from.y));
    let moved = rig.app.with_state(|s| layers(s)[1].clone());
    assert!((moved.x - 0.8).abs() < 0.03, "{}", moved.x);
    assert_eq!(
        rig.app.with_state(|s| s.edit.selected),
        Selected::Layer(party.id),
        "what is moved is selected"
    );

    // The picture dragged to the top left, then made larger by its corner.
    let logo = rig.app.with_state(|s| layers(s)[0].clone());
    rig.app
        .dispatch(Action::Edit(E::Select(Selected::Layer(logo.id))));
    rig.pump(Duration::from_millis(100));
    let element = on_preview(&rig, "logo [1].png");
    let from = centre(&element);
    let canvas = element.size().width / logo.size as f32;
    rig.drag(
        from,
        LogicalPosition::new(from.x - canvas * 0.3, from.y - canvas * 0.1),
    );
    let moved = rig.app.with_state(|s| layers(s)[0].clone());
    assert!((moved.x - 0.2).abs() < 0.03, "{}", moved.x);
    assert!(moved.y < 0.4, "{}", moved.y);
    // Selected, it has a corner at each corner; the lower right one.
    let corners = rig.find_all("Resize logo [1].png", AccessibleRole::Slider);
    assert_eq!(corners.len(), 4);
    let corner = corners
        .iter()
        .max_by(|a, b| {
            let (a, b) = (centre(a), centre(b));
            (a.x + a.y).total_cmp(&(b.x + b.y))
        })
        .unwrap();
    let grip = centre(corner);
    rig.drag(grip, LogicalPosition::new(grip.x + 30.0, grip.y + 15.0));
    let grown = rig.app.with_state(|s| layers(s)[0].clone());
    assert!(
        grown.size > moved.size + 0.02,
        "{} → {}",
        moved.size,
        grown.size
    );
    // Its upper left corner stays where it was.
    let left = |l: &cliptera::domain::editor::Layer| l.x - l.size / 2.0;
    assert!(
        (left(&grown) - left(&moved)).abs() < 0.01,
        "{} → {}",
        left(&moved),
        left(&grown)
    );
    assert!(grown.x > moved.x);
    // Its panel: half see-through.
    rig.find("Opacity", AccessibleRole::Slider);
    rig.app.dispatch(Action::Edit(E::Set(
        cliptera::app::editor::EditParam::LayerOpacity,
        0.5,
    )));

    // Slid along its row on the timeline, from 1 s to about 3 s.
    let block = on_timeline(&rig, "logo [1].png");
    let start = centre(&block);
    let per_second = block.size().width / 5.0;
    rig.drag(
        start,
        LogicalPosition::new(start.x + 2.0 * per_second, start.y),
    );
    let timed = rig.app.with_state(|s| layers(s)[0].clone());
    assert!((timed.start - 3.0).abs() < 0.3, "{}", timed.start);
    assert!((timed.length() - 5.0).abs() < 1e-6);
    rig.shot("edit-layers-placed");

    // A video from the media on top: its own picture, playing with the
    // video.
    rig.app.dispatch(Action::Edit(E::Select(Selected::Nothing)));
    rig.app.dispatch(Action::Edit(E::Seek(0.0)));
    rig.app
        .dispatch(Action::Edit(E::AddFiles(vec![pip.clone()])));
    rig.wait("the face cam in the media", |s| {
        s.edit.importing.is_empty() && s.edit.project.assets.len() == 4
    });
    assert_eq!(rig.app.with_state(|s| layers(s).len()), 2, "a video waits");
    rig.click("Put face cam.mp4 on top of the video");
    let cam = rig.app.with_state(|s| layers(s)[2].clone());
    assert_eq!((cam.start, cam.end, cam.from), (0.0, 6.0, 0.0));
    rig.wait_for(Duration::from_secs(10), "its first picture", |_| {
        ui.get_on_top()
            .iter()
            .any(|item| item.id == cam.id as i32 && item.has_picture)
    });
    rig.find("Volume", AccessibleRole::Slider);
    rig.type_text(" ");
    rig.wait_for(Duration::from_secs(10), "the video to play on", |s| {
        s.edit.position > 1.5
    });
    rig.type_text(" ");
    rig.shot("edit-layers-video");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // Exported: the face cam in the middle at the start, the picture later.
    rig.ctrl("e");
    rig.wait_for(Duration::from_secs(120), "the export", |s| {
        s.edit.export.is_none()
    });
    assert_eq!(rig.saved(), ["match_edit.mp4"]);
    let out = rig.path("out/match_edit.mp4");
    let ((w, h), rate, length) = facts(&out);
    // 16:9 at 1080p, chosen above.
    assert_eq!(((w, h), rate.as_str()), ((1920, 1080), "30/1"));
    assert!((length - 10.0).abs() < 0.15, "{length}");
    let red = pixel(&out, 0.5, (960, 540));
    assert!(red[0] > 200 && red[1] < 60 && red[2] < 60, "{red:?}");
    let (x, y) = (
        (timed.x * 1920.0) as u32 - (timed.size * 1920.0 / 4.0) as u32,
        (timed.y * 1080.0) as u32,
    );
    let half = pixel(&out, timed.start + 1.0, (x, y));
    let later = pixel(&out, timed.end + 1.0, (x, y));
    assert_ne!(half, later, "the picture shows only for its time");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // In Arabic.
    let state = rig.app.window().global::<UiState>();
    state.invoke_set_language(1);
    rig.app
        .dispatch(Action::Edit(E::Select(Selected::Layer(logo.id))));
    rig.pump(Duration::from_millis(200));
    rig.find("العتامة", AccessibleRole::Slider);
    rig.shot("edit-layers-arabic");
    state.invoke_set_language(0);
}
