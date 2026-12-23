//! A part of the video cut out in Edit and put elsewhere, as a person does it:
//! a file is opened, a box is drawn round the webcam, the part is dragged and
//! given another box, and then saved by itself and with the video.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::Layer;
use cliptera::ui::EditUi;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rig::{facts, video, Rig};
use slint::{ComponentHandle, LogicalPosition, Model};

fn part(state: &AppState) -> Layer {
    state.edit.project.timeline.layers[0].clone()
}

fn centre(element: &ElementHandle) -> LogicalPosition {
    let (p, s) = (element.absolute_position(), element.size());
    LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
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

fn red([r, g, b]: [u8; 3]) -> bool {
    r > 180 && g < 80 && b < 80
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn a_webcam_is_cut_out_moved_and_saved_by_itself() {
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    rig.resize(1280.0, 900.0);
    let main = rig.path("stream.mp4");
    // Blue, with a red webcam in its top right quarter.
    video(
        &main,
        "color=blue:s=1280x720:r=30,drawbox=x=640:y=0:w=640:h=360:color=red:t=fill",
        6,
    );
    rig.tab("Edit");
    rig.find("Open a file to start editing", AccessibleRole::Button);
    rig.app.dispatch(Action::Edit(E::OpenFiles(vec![main])));
    rig.wait("the video", |s| s.edit.project.timeline.clips.len() == 1);
    rig.pump(Duration::from_millis(800));
    // Upright and filled: the webcam itself is cut off.
    rig.click_element(&rig.find("9:16", AccessibleRole::RadioButton));
    rig.click_element(&rig.find("Fill", AccessibleRole::RadioButton));

    let ui = rig.app.window().global::<EditUi>();
    let canvas = rig.id("EditPreview::canvas").unwrap();
    rig.right_click_at(rig.middle(&canvas));
    rig.menu("Cut out a part of the video…");
    rig.wait_for(Duration::from_secs(10), "its whole picture", |_| {
        ui.get_has_whole()
    });
    rig.pump(Duration::from_millis(400));
    assert!((ui.get_whole_aspect() - 16.0 / 9.0).abs() < 0.01);
    let whole = || rig.find("The video's whole picture", AccessibleRole::Image);
    let at = |x: f32, y: f32| {
        let (p, s) = (whole().absolute_position(), whole().size());
        LogicalPosition::new(p.x + s.width * x, p.y + s.height * y)
    };
    rig.drag(at(0.5, 0.005), at(0.995, 0.5));
    let cut = rig.app.with_state(part);
    let crop = cut.part.unwrap().crop;
    assert!(
        (crop.x - 0.5).abs() < 0.02 && (crop.width - 0.495).abs() < 0.02,
        "{crop:?}"
    );
    assert!((crop.y + crop.height - 0.5).abs() < 0.02, "{crop:?}");
    assert_eq!(
        rig.app.with_state(|s| s.edit.selected),
        Selected::Layer(cut.id)
    );
    assert!(!ui.get_picking());
    rig.pump(Duration::from_millis(400));
    let shown = ui.get_on_top().row_data(0).unwrap();
    assert!(shown.part && ui.get_has_whole());
    rig.shot("edit-part-cut");

    // Dragged to the top of the frame; nothing else of the video is on it.
    let on_top = || {
        let mut all = rig.find_all("On top: Part of stream.mp4", AccessibleRole::Button);
        all.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
        all.into_iter().next().expect("on the preview")
    };
    let from = centre(&on_top());
    let canvas = on_top().size().width / cut.size as f32 * 16.0 / 9.0;
    rig.drag(from, LogicalPosition::new(from.x, from.y - canvas * 0.3));
    let moved = rig.app.with_state(part);
    assert!((moved.y - 0.2).abs() < 0.03, "{}", moved.y);

    // Its box again: a corner, then Escape puts the picture away.
    rig.click("Change its box");
    rig.pump(Duration::from_millis(400));
    assert!(ui.get_picking() && ui.get_picking_again());
    rig.shot("edit-part-box");
    let corner = at(crop.x, crop.y + crop.height);
    rig.drag(corner, at(0.6, 0.4));
    let changed = rig.app.with_state(part).part.unwrap().crop;
    assert!((changed.x - 0.6).abs() < 0.02, "{changed:?}");
    assert!(
        (changed.y + changed.height - 0.4).abs() < 0.02,
        "{changed:?}"
    );
    assert!(ui.get_picking(), "until it is done");
    rig.type_text("\u{1b}");
    assert!(!ui.get_picking());

    // It plays with the video, in one player.
    rig.type_text(" ");
    rig.wait_for(Duration::from_secs(10), "the video to play on", |s| {
        s.edit.position > 1.0
    });
    rig.type_text(" ");
    assert_eq!(rig.errors(), [] as [String; 0]);

    let exported = |s: &AppState| s.edit.export.is_none();
    rig.click("Save only this part");
    rig.wait_for(Duration::from_secs(60), "the part", exported);
    rig.ctrl("e");
    rig.wait_for(Duration::from_secs(180), "the export", exported);
    let mut saved = rig.saved();
    saved.sort();
    assert_eq!(saved, ["stream_edit.mp4", "stream_part.mp4"]);
    let alone = rig.path("out/stream_part.mp4");
    let ((w, h), rate, length) = facts(&alone);
    assert!(w.abs_diff(512) < 24 && h.abs_diff(284) < 24, "{w}x{h}");
    assert_eq!(rate, "30/1");
    assert!((length - 6.0).abs() < 0.15, "{length}");
    for at in [(2, 2), (w - 3, h - 3)] {
        assert!(red(pixel(&alone, 3.0, at)), "{at:?}");
    }
    let whole = rig.path("out/stream_edit.mp4");
    let ((w, h), _, _) = facts(&whole);
    assert!(w < h, "{w}x{h}");
    let place = ((moved.x * w as f64) as u32, (moved.y * h as f64) as u32);
    assert!(red(pixel(&whole, 3.0, place)));
    assert!(!red(pixel(&whole, 3.0, (w / 2, h * 3 / 4))));
    assert_eq!(rig.errors(), [] as [String; 0]);
}
