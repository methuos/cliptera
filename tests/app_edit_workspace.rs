//! Edit's workspace as a person uses it: the toolbar over the timeline, a
//! click that shows what is selected in the inspector and its fields that
//! change it, a right-click that selects what it is on before its menu
//! opens, the timeline made taller from its top, and the keys.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::AppState;
use cliptera::domain::ThemeMode;
use cliptera::ui::{EditTool, EditUi, UiState};
use i_slint_backend_testing::AccessibleRole;
use rig::{video, Rig};
use slint::platform::Key;
use slint::{ComponentHandle, LogicalPosition};

fn selected(state: &AppState) -> Selected {
    state.edit.selected
}

fn song(path: &Path) {
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=220:sample_rate=48000",
        ])
        .args(["-t", "4", "-c:a", "aac"])
        .arg(path)
        .output()
        .unwrap();
    assert!(made.status.success());
}

/// Types into a field of the inspector and presses Enter.
fn enter(rig: &Rig, label: &str, text: &str) {
    rig.fill(label, text);
    rig.key(Key::Return);
    rig.pump(Duration::from_millis(60));
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn the_workspace_is_used_from_its_toolbar_inspector_and_menus() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    rig.resize(1280.0, 800.0);
    let (first, second, music) = (
        rig.path("first.mp4"),
        rig.path("second.mp4"),
        rig.path("song.m4a"),
    );
    video(&first, "testsrc2=s=640x360:r=30", 8);
    video(&second, "smptebars=s=640x360:r=30", 6);
    song(&music);
    rig.tab("Edit");
    rig.app
        .dispatch(cliptera::app::Action::Edit(E::AddFiles(vec![
            first.clone(),
            second.clone(),
        ])));
    rig.wait("the videos", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.clips.len() == 2
    });
    rig.pump(Duration::from_millis(1200));
    let ui = rig.app.window().global::<EditUi>();

    // The toolbar is there without a right-click.
    for label in [
        "Select (V): a click on a clip selects it",
        "Split (B): a click on a clip splits it there; S splits at the playhead",
        "Trim the start to the playhead (I)",
        "Trim the end to the playhead (O)",
        "Add text at the playhead",
        "Add a blur at the playhead",
        "Put a video, picture or GIF on top of the video",
        "Add music",
        "More",
        "Zoom in (+)",
    ] {
        rig.find(label, AccessibleRole::Button);
    }
    rig.shot("ux-desktop");

    // A click on a clip shows its settings; what is changed there is done.
    rig.resize(1280.0, 1300.0);
    let clips = rig.find_all("first.mp4", AccessibleRole::Button);
    let clip = clips.last().unwrap().clone();
    rig.click_element(&clip);
    let id = rig.app.with_state(|s| s.edit.project.timeline.clips[0].id);
    assert_eq!(rig.app.with_state(selected), Selected::Clip(id));
    rig.find("Speed", AccessibleRole::Slider);
    rig.click_element(&rig.find("90°", AccessibleRole::RadioButton));
    assert_eq!(
        rig.app
            .with_state(|s| s.edit.project.timeline.clips[0].rotation),
        1
    );
    rig.click_element(&rig.find("Mirror", AccessibleRole::Checkbox));
    assert!(rig
        .app
        .with_state(|s| s.edit.project.timeline.clips[0].flip));
    enter(&rig, "Length", "5");
    let length = rig
        .app
        .with_state(|s| s.edit.project.timeline.clips[0].length());
    assert!((length - 5.0).abs() < 0.05, "{length}");
    // Undone with the keys, as anything else.
    rig.click_element(&clip);
    rig.ctrl("z");
    let length = rig
        .app
        .with_state(|s| s.edit.project.timeline.clips[0].length());
    assert!((length - 8.0).abs() < 0.05, "{length}");
    rig.resize(1280.0, 800.0);
    rig.shot("ux-video-selected");

    // The toolbar's effects are the selected clip's.
    rig.click("Effects of the selected clip");
    rig.menu("Speed");
    rig.menu("2×");
    assert_eq!(
        rig.app
            .with_state(|s| s.edit.project.timeline.clips[0].speed),
        2.0
    );
    // The keys work again at once, after a submenu too.
    rig.pump(Duration::from_millis(20));
    rig.ctrl("z");
    assert_eq!(
        rig.app
            .with_state(|s| s.edit.project.timeline.clips[0].speed),
        1.0
    );

    // The Split tool splits a clip where it is clicked, then V goes back.
    rig.type_text("b");
    assert_eq!(ui.get_tool(), EditTool::Split);
    let clip = rig
        .find_all("first.mp4", AccessibleRole::Button)
        .pop()
        .unwrap();
    let (p, s) = (clip.absolute_position(), clip.size());
    rig.click_at(LogicalPosition::new(
        p.x + s.width * 0.25,
        p.y + s.height / 2.0,
    ));
    assert_eq!(
        rig.app.with_state(|s| s.edit.project.timeline.clips.len()),
        3
    );
    let cut = rig
        .app
        .with_state(|s| s.edit.project.timeline.clips[0].length());
    assert!((cut - 2.0).abs() < 0.2, "{cut}");
    rig.type_text("v");
    assert_eq!(ui.get_tool(), EditTool::Select);
    rig.click("Split (B): a click on a clip splits it there; S splits at the playhead");
    assert_eq!(ui.get_tool(), EditTool::Split);
    rig.key(Key::Escape);
    assert_eq!(ui.get_tool(), EditTool::Select);

    // Trimmed at the playhead from the toolbar.
    let id = rig.app.with_state(|s| s.edit.project.timeline.clips[1].id);
    rig.app
        .dispatch(cliptera::app::Action::Edit(E::Select(Selected::Clip(id))));
    rig.app.dispatch(cliptera::app::Action::Edit(E::Seek(4.0)));
    rig.click("Trim the end to the playhead (O)");
    let trimmed = rig
        .app
        .with_state(|s| s.edit.project.timeline.clips[1].length());
    assert!(trimmed < 2.5, "{trimmed}");

    // A text from the toolbar, typed in at once; selected, its place is
    // typed in the inspector, and its time dragged on the timeline.
    rig.app.dispatch(cliptera::app::Action::Edit(E::Seek(1.0)));
    rig.click("Add text at the playhead");
    rig.type_text("Hello");
    rig.key(Key::Escape);
    let text = |s: &AppState| s.edit.project.timeline.texts[0].clone();
    assert_eq!(rig.app.with_state(text).text, "Hello");
    rig.click_element(&rig.find_all("Hello", AccessibleRole::Button).pop().unwrap());
    let id = rig.app.with_state(text).id;
    assert_eq!(rig.app.with_state(selected), Selected::Text(id));
    rig.resize(1280.0, 1300.0);
    enter(&rig, "Across, from the left", "25");
    assert!((rig.app.with_state(text).x - 0.25).abs() < 1e-6);
    for gone in ["Start", "End"] {
        assert!(rig.find_all(gone, AccessibleRole::TextInput).is_empty());
    }
    // Its words, typed in the inspector.
    rig.fill("The text's words", "Hello there");
    assert_eq!(rig.app.with_state(text).text, "Hello there");
    rig.resize(1280.0, 800.0);
    // With the playhead on it: its box and corners are on the preview.
    rig.app.dispatch(cliptera::app::Action::Edit(E::Seek(2.5)));
    rig.pump(Duration::from_millis(500));
    rig.shot("ux-text-selected");

    // A blur from the toolbar, sized in the inspector.
    rig.click("Add a blur at the playhead");
    assert!(matches!(rig.app.with_state(selected), Selected::Blur(_)));
    rig.resize(1280.0, 1300.0);
    enter(&rig, "Width", "50");
    let width = rig
        .app
        .with_state(|s| s.edit.project.timeline.blurs[0].width);
    assert!((width - 0.5).abs() < 1e-6, "{width}");
    rig.resize(1280.0, 800.0);

    // The music, clicked on its row, shows its own settings.
    rig.app
        .dispatch(cliptera::app::Action::Edit(E::AddMusic(music)));
    rig.wait("the music", |s| s.edit.project.timeline.music.is_some());
    rig.pump(Duration::from_millis(200));
    rig.click("Music");
    assert_eq!(rig.app.with_state(selected), Selected::Music);
    rig.find("Fade out at the end", AccessibleRole::Checkbox);
    rig.shot("ux-audio-selected");

    // Right-clicked, a text is selected before its menu opens, and what is
    // chosen is done to it.
    let block = rig
        .find_all("Hello there", AccessibleRole::Button)
        .pop()
        .unwrap();
    rig.right_click_at(rig.middle(&block));
    assert_eq!(rig.app.with_state(selected), Selected::Text(id));
    rig.shot("ux-context-menu");
    rig.menu("Duplicate");
    assert_eq!(
        rig.app.with_state(|s| s.edit.project.timeline.texts.len()),
        2
    );

    // The timeline is made taller from its top, and fits its tracks again.
    let timeline = rig.id("EditPage::timeline").unwrap();
    let before = timeline.size().height;
    let divider = rig.find("Timeline height", AccessibleRole::Slider);
    let from = rig.middle(&divider);
    rig.drag(from, LogicalPosition::new(from.x, from.y - 120.0));
    rig.pump(Duration::from_millis(60));
    let after = rig.id("EditPage::timeline").unwrap().size().height;
    assert!((after - before - 120.0).abs() < 2.0, "{before} → {after}");
    assert!(ui.get_timeline_height() > 0.0);
    rig.shot("ux-timeline-resized");
    // Never so tall that the preview goes.
    let from = rig.middle(&rig.find("Timeline height", AccessibleRole::Slider));
    rig.drag(from, LogicalPosition::new(from.x, 0.0));
    let stage = rig.id("EditPreview::stage").unwrap();
    assert!(stage.size().height >= 130.0, "{}", stage.size().height);
    ui.set_timeline_height(0.0);

    // The timeline's zoom from the keys.
    rig.click_element(
        &rig.find_all("first.mp4", AccessibleRole::Button)
            .pop()
            .unwrap(),
    );
    rig.type_text("+");
    assert!(rig.app.with_state(|s| s.edit.zoom) > 1.4);
    rig.type_text("0");
    assert_eq!(rig.app.with_state(|s| s.edit.zoom), 1.0);
    // Zoomed in at the end of the video, Fit shows all of it again.
    let whole = |rig: &Rig| {
        let blocks: Vec<(f32, f32)> = ["first.mp4", "second.mp4"]
            .iter()
            .flat_map(|name| rig.find_all(name, AccessibleRole::Button))
            .map(|b| (b.absolute_position().x, b.size().width))
            .collect();
        let from = blocks.iter().map(|b| b.0).fold(f32::MAX, f32::min);
        let to = blocks.iter().map(|b| b.0 + b.1).fold(0.0, f32::max);
        (from, to)
    };
    let fitted = whole(&rig);
    let total = rig.app.with_state(|s| s.edit.project.timeline.length());
    rig.app
        .dispatch(cliptera::app::Action::Edit(E::Seek(total - 0.1)));
    for _ in 0..4 {
        rig.type_text("+");
        rig.pump(Duration::from_millis(80));
    }
    assert!(rig.app.with_state(|s| s.edit.zoom) > 3.0);
    let rows = rig.id("EditPage::timeline").unwrap();
    let (p, s) = (rows.absolute_position(), rows.size());
    rig.event(slint::platform::WindowEvent::PointerScrolled {
        position: LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
        delta_x: -3000.0,
        delta_y: 0.0,
    });
    rig.pump(Duration::from_millis(80));
    assert!(whole(&rig).0 < fitted.0 - 50.0, "not scrolled");
    rig.click("Fit the whole video (0)");
    rig.pump(Duration::from_millis(80));
    let again = whole(&rig);
    assert!(
        (again.0 - fitted.0).abs() < 1.0 && (again.1 - fitted.1).abs() < 1.0,
        "{fitted:?} → {again:?}"
    );

    // A narrow window: the toolbar keeps every button, as icons.
    rig.resize(960.0, 700.0);
    rig.pump(Duration::from_millis(100));
    for label in [
        "Add text at the playhead",
        "More",
        "Fit the whole video (0)",
        "Zoom in (+)",
    ] {
        let button = rig.find(label, AccessibleRole::Button);
        let (p, s) = (button.absolute_position(), button.size());
        assert!(p.x >= 0.0 && p.x + s.width <= 960.0, "{label}: {p:?} {s:?}");
    }
    rig.shot("ux-narrow");

    // The light theme, and the page in Arabic.
    rig.resize(1280.0, 800.0);
    rig.app
        .dispatch(cliptera::app::Action::Edit(E::Select(Selected::Text(id))));
    rig.app.dispatch(cliptera::app::Action::Edit(E::Seek(2.5)));
    rig.app
        .dispatch(cliptera::app::Action::SetTheme(ThemeMode::Light));
    rig.pump(Duration::from_millis(500));
    rig.shot("ux-light");
    rig.app
        .dispatch(cliptera::app::Action::SetTheme(ThemeMode::Dark));
    // As Settings does it.
    rig.app.window().global::<UiState>().invoke_set_language(1);
    rig.pump(Duration::from_millis(500));
    rig.shot("ux-arabic");
    assert!(rig.errors().is_empty(), "{:?}", rig.errors());
}
