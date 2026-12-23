//! Edit's hook, as a person makes one: parts of the video picked with the
//! mouse in the hook's row under it, dragged to its start in the order they
//! play, played, and exported; the preview full screen and the panels
//! beside it closed.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::ThemeMode;
use cliptera::ui::{EditUi, UiState};
use i_slint_backend_testing::AccessibleRole;
use rig::{facts, video, Rig};
use slint::{ComponentHandle, LogicalPosition};

const ROW: &str = "Hook: drag under the best moments of the video to pick them";
const OPEN: &str = "Hook: pick the best moments, to play them first";
const PICKED: &str = "Picked moment: drag it to the start";

fn clips(state: &AppState) -> usize {
    state.edit.project.timeline.clips.len()
}

/// The hook's moments: where each is on the timeline, all of them or those
/// in the intro, in the order they play.
fn spans(state: &AppState) -> Vec<(f64, f64)> {
    let timeline = &state.edit.project.timeline;
    timeline
        .hook
        .iter()
        .filter_map(|m| timeline.moment_span(m))
        .collect()
}

fn intro(state: &AppState) -> Vec<(f64, f64)> {
    let timeline = &state.edit.project.timeline;
    timeline
        .intro()
        .filter_map(|m| timeline.moment_span(m))
        .collect()
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn a_hook_is_picked_under_the_video_and_plays_before_it() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    let a = rig.path("match.mp4");
    video(&a, "testsrc2=s=1280x720:r=30", 12);
    rig.tab("Edit");
    rig.app.dispatch(Action::Edit(E::AddFiles(vec![a.clone()])));
    rig.wait("the video", |s| {
        s.edit.importing.is_empty() && clips(s) == 1
    });
    rig.pump(Duration::from_millis(1200));
    // Its row shows once the Hook button is pressed; right-clicked, it goes.
    let rows = || rig.find_all(ROW, AccessibleRole::Slider).len();
    assert_eq!(rows(), 0);
    rig.click(OPEN);
    assert_eq!(rows(), 1);
    rig.right_click_at(rig.middle(&rig.find(ROW, AccessibleRole::Slider)));
    rig.menu("Delete the hook");
    assert_eq!(rows(), 0);
    rig.click(OPEN);
    rig.click("Close the Hook row");
    assert_eq!(rows(), 0);
    rig.click(OPEN);
    rig.shot("edit-hook-empty");

    // Dragged in the hook's row under the video, from about 6 s to 9 s,
    // then from 1 s to 2.5 s.
    let row = rig.find(ROW, AccessibleRole::Slider);
    let (p, size) = (row.absolute_position(), row.size());
    let y = p.y + size.height / 2.0;
    let at = |seconds: f32| LogicalPosition::new(p.x + size.width * seconds / 12.0, y);
    let video = rig
        .app
        .with_state(|s| s.edit.project.timeline.clips.clone());
    rig.drag(at(6.0), at(9.0));
    rig.drag(at(2.5), at(1.0));
    let picked = rig.app.with_state(spans);
    assert_eq!(picked.len(), 2, "{picked:?}");
    let near = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 0.3 && (b - d).abs() < 0.3;
    assert!(near(picked[0], (6.0, 9.0)), "{picked:?}");
    assert!(near(picked[1], (1.0, 2.5)), "{picked:?}");
    let (still, selected, second) = rig.app.with_state(|s| {
        let timeline = &s.edit.project.timeline;
        (timeline.clips.clone(), s.edit.selected, timeline.hook[1].id)
    });
    assert_eq!(still, video, "the video stays as it was");
    assert_eq!(
        selected,
        Selected::Moment(second),
        "the new one is selected"
    );
    assert!(rig.app.with_state(intro).is_empty(), "only picked");
    rig.shot("edit-hook-picked");

    // The second one dragged to the start plays first; the first dropped
    // just after it plays next.
    let blocks = rig.find_all(PICKED, AccessibleRole::Button);
    assert_eq!(blocks.len(), 2);
    let centre = |e: &i_slint_backend_testing::ElementHandle| {
        let (p, s) = (e.absolute_position(), e.size());
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    };
    let (first, early) = (centre(&blocks[0]), centre(&blocks[1]));
    rig.drag(early, LogicalPosition::new(early.x - (at(1.0).x - p.x), y));
    assert_eq!(rig.app.with_state(intro).len(), 1);
    rig.find("Hook moment 1", AccessibleRole::Button);
    rig.drag(
        first,
        LogicalPosition::new(first.x - (at(6.0).x - at(1.6).x), y),
    );
    let order = rig.app.with_state(intro);
    assert_eq!(order.len(), 2, "{order:?}");
    assert!(near(order[0], (1.0, 2.5)), "{order:?}");
    assert!(near(order[1], (6.0, 9.0)), "{order:?}");
    assert!(rig.find_all(PICKED, AccessibleRole::Button).is_empty());
    let length = rig
        .app
        .with_state(|s| s.edit.project.timeline.hook_length());
    assert!((length - 4.5).abs() < 0.5, "{length}");
    rig.shot("edit-hook");

    // Played: its moments one after another, then the video from its start.
    let ui = rig.app.window().global::<EditUi>();
    let canvas = rig.id("EditPreview::canvas").unwrap();
    rig.right_click_at(rig.middle(&canvas));
    rig.menu(&format!(
        "Play the hook ({} s)",
        (ui.get_hook().length * 10.0).round() / 10.0
    ));
    rig.wait("the hook to play", |s| s.edit.hook_playing == Some(0));
    rig.pump(Duration::from_millis(300));
    assert_eq!(ui.get_hook_badge(), "HOOK  1 / 2");
    rig.wait_for(Duration::from_secs(20), "the second moment", |s| {
        s.edit.hook_playing == Some(1)
    });
    rig.wait_for(Duration::from_secs(20), "the video after the hook", |s| {
        s.edit.hook_playing.is_none()
    });
    let (playing, position) = rig.app.with_state(|s| (s.edit.playing, s.edit.position));
    assert!(playing && position < 2.0, "{playing} at {position}");
    rig.type_text(" ");
    assert_eq!(ui.get_hook_badge(), "");
    assert_eq!(ui.get_flash(), 0.0, "no flash left over a paused picture");

    // Full screen, and out with Escape.
    rig.type_text("f");
    assert!(rig.app.with_state(|s| s.edit.full_screen));
    rig.pump(Duration::from_millis(400));
    rig.shot("edit-full-screen");
    rig.find("Exit full screen (F or Esc)", AccessibleRole::Button);
    rig.key(slint::platform::Key::Escape);
    assert!(!rig.app.with_state(|s| s.edit.full_screen));

    // The panels beside the preview close and open again.
    rig.click("Hide media");
    rig.click("Hide the settings panel");
    // Media is added there only.
    assert!(rig
        .find_all("Add videos, pictures or GIFs", AccessibleRole::Button)
        .is_empty());
    rig.shot("edit-panels-hidden");
    rig.click("Show media");
    rig.click("Show the settings panel");
    assert_eq!(
        rig.find_all("Add videos, pictures or GIFs", AccessibleRole::Button)
            .len(),
        1
    );

    rig.ctrl("e");
    rig.wait_for(Duration::from_secs(120), "the export", |s| {
        s.edit.export.is_none()
    });
    assert_eq!(rig.saved(), ["match_edit.mp4"]);
    let (_, rate, made) = facts(&rig.path("out/match_edit.mp4"));
    assert_eq!(rate, "30/1");
    assert!((made - (12.0 + length)).abs() < 0.15, "{made}");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // In Arabic, chosen in Settings, what Cliptera writes is Arabic too,
    // and English again when chosen back.
    let state = rig.app.window().global::<UiState>();
    state.invoke_set_language(1);
    rig.pump(Duration::from_millis(100));
    assert_eq!(
        rig.app.with_state(|s| s.settings.language),
        cliptera::domain::Language::Arabic
    );
    assert_eq!(state.get_status().headline, "جاهز");
    assert_eq!(state.get_status().detail, "كل شيء جاهز");
    rig.shot("edit-arabic");
    state.invoke_set_language(0);
    rig.pump(Duration::from_millis(100));
    assert_eq!(state.get_status().detail, "Everything is ready");
}
