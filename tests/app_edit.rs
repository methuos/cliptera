//! The whole application's editor: adding, playing, splitting, shaping, text,
//! music and export, with the mouse and the keyboard.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::state::AppMode;
use cliptera::app::{Action, AppState};
use cliptera::domain::ThemeMode;
use cliptera::ui::EditUi;
use i_slint_backend_testing::AccessibleRole;
use rig::{facts, video, Rig};
use slint::{ComponentHandle, LogicalPosition};

fn clips(state: &AppState) -> usize {
    state.edit.project.timeline.clips.len()
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn videos_are_edited_and_exported() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    let (a, b) = (rig.path("ranked clutch.mp4"), rig.path("phone.mp4"));
    let song = rig.path("song.mp3");
    video(&a, "testsrc2=s=1280x720:r=60", 12);
    video(&b, "smptebars=s=720x1280:r=30", 8);
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "sine=220:d=5"])
        .arg(&song)
        .status()
        .unwrap();
    assert!(made.success());

    rig.tab("Edit");
    rig.shot("edit-empty");
    rig.app
        .dispatch(Action::Edit(E::AddFiles(vec![a.clone(), b.clone()])));
    rig.wait("the videos", |s| {
        s.edit.importing.is_empty() && clips(s) == 2
    });
    rig.pump(Duration::from_millis(1500));
    rig.shot("edit-added");
    rig.app.dispatch(Action::Edit(E::AddMusic(song)));
    rig.wait("the music", |s| s.edit.project.timeline.music.is_some());

    // A text box on the picture, typed in at once: the keys don't reach the
    // timeline.
    rig.app.dispatch(Action::Edit(E::Seek(3.0)));
    let canvas = rig.id("EditPreview::canvas").unwrap();
    rig.right_click_at(rig.middle(&canvas));
    rig.menu("Add text");
    rig.pump(Duration::from_millis(100));
    assert!(rig.app.with_state(|s| s.edit.typing.is_some()));
    rig.type_text("is this it");
    assert_eq!(rig.app.with_state(clips), 2);
    let text = |s: &AppState| s.edit.project.timeline.texts[0].text.clone();
    assert_eq!(rig.app.with_state(text), "is this it");
    rig.fill("Text", "مرحبا بكم");
    assert_eq!(rig.app.with_state(text), "مرحبا بكم");
    rig.shot("edit-text");
    // Esc ends the typing; the box is copied and pasted as large.
    rig.key(slint::platform::Key::Escape);
    rig.pump(Duration::from_millis(100));
    assert_eq!(rig.app.with_state(|s| s.edit.typing), None);
    assert!(rig.find_all("Text", AccessibleRole::TextInput).is_empty());
    rig.ctrl("c");
    rig.ctrl("v");
    let texts = rig
        .app
        .with_state(|s| s.edit.project.timeline.texts.clone());
    assert_eq!(texts.len(), 2);
    assert_eq!(
        (texts[1].text.as_str(), texts[1].size),
        ("مرحبا بكم", texts[0].size)
    );
    rig.ctrl("z");
    assert_eq!(
        rig.app.with_state(|s| s.edit.project.timeline.texts.len()),
        1
    );

    // A click on the timeline gives the keyboard back.
    let clip = rig.find("ranked clutch.mp4", AccessibleRole::Button);
    let corner = clip.absolute_position();
    rig.click_at(LogicalPosition::new(corner.x + 30.0, corner.y - 8.0));
    rig.type_text(" ");
    let start = rig.app.with_state(|s| s.edit.position);
    rig.wait("it to play", |s| {
        s.edit.playing && s.edit.position > start + 0.8
    });
    rig.type_text(" ");
    rig.wait("it to pause", |s| !s.edit.playing);
    rig.pump(Duration::from_millis(250));
    let paused = rig.app.with_state(|s| s.edit.position);
    rig.pump(Duration::from_millis(400));
    assert_eq!(rig.app.with_state(|s| s.edit.position), paused);

    rig.app.dispatch(Action::Edit(E::Seek(6.0)));
    rig.type_text("s");
    assert_eq!(rig.app.with_state(clips), 3);
    rig.ctrl("z");
    assert_eq!(rig.app.with_state(clips), 2);
    rig.type_text("s");

    // Every shape, shown as it will be.
    rig.app.dispatch(Action::Edit(E::Select(Selected::Nothing)));
    rig.pump(Duration::from_millis(150));
    for (shape, fit) in [("9:16", "Blur"), ("1:1", "Fill"), ("16:9", "Bars")] {
        rig.click_element(&rig.find(shape, AccessibleRole::RadioButton));
        rig.click_element(&rig.find(fit, AccessibleRole::RadioButton));
        rig.pump(Duration::from_millis(500));
        rig.shot(&format!("edit-{}", shape.replace(':', "x")));
    }
    rig.app.dispatch(Action::Edit(E::Seek(14.0)));
    rig.pump(Duration::from_millis(700));
    let ui = rig.app.window().global::<EditUi>();
    assert!(ui.get_has_frame(), "{}", ui.get_preview_text());
    rig.shot("edit-second");

    // Plays through the cut between two files, and stops at the end.
    rig.app.dispatch(Action::Edit(E::Seek(11.0)));
    rig.pump(Duration::from_millis(300));
    rig.app.dispatch(Action::Edit(E::TogglePlay));
    rig.wait("the next clip", |s| s.edit.position > 12.8);
    rig.app.dispatch(Action::Edit(E::Seek(19.2)));
    rig.wait("the end", |s| !s.edit.playing);
    let end = rig.app.with_state(|s| s.edit.position);
    assert!((end - 20.0).abs() < 0.1, "{end}");

    // Export, by key, while other pages are used; it keeps the frame rate.
    rig.ctrl("e");
    assert!(rig.app.with_state(|s| s.edit.export.is_some()));
    rig.shot("edit-exporting");
    rig.tab("Clip");
    assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Clip);
    rig.wait_for(Duration::from_secs(180), "the export", |s| {
        s.edit.export.is_none()
    });
    rig.shot("edit-exported-elsewhere");
    assert_eq!(rig.saved(), ["ranked clutch_edit.mp4"]);
    let (size, rate, length) = facts(&rig.path("out/ranked clutch_edit.mp4"));
    assert_eq!((size, rate.as_str()), ((1920, 1080), "60/1"));
    assert!((length - 20.0).abs() < 0.15, "{length}");
    rig.tab("Edit");
    rig.shot("edit-exported");

    // Everything in the list can go, the original files stay.
    for name in ["ranked clutch.mp4", "phone.mp4", "song.mp3"] {
        rig.click(&format!("Remove {name}"));
    }
    assert!(rig.app.with_state(|s| s.edit.project.assets.is_empty()));
    assert!(a.is_file() && b.is_file());
    assert_eq!(rig.errors(), [] as [String; 0]);
}
