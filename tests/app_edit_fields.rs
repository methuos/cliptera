//! Edit's workspace used hard: every field given what it shouldn't be, what
//! was typed kept on the item it was typed for, undo and redo of it all from
//! the keys, menus left without a choice, the zoom and Fit, and the project
//! kept while another page is open.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::{BlurBox, EditClip, Filter, TextItem, Timeline};
use cliptera::domain::ThemeMode;
use cliptera::ui::{EditTool, EditUi};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rig::{video, Rig};
use slint::platform::Key;
use slint::{ComponentHandle, LogicalPosition};

fn timeline(state: &AppState) -> Timeline {
    state.edit.project.timeline.clone()
}

struct Bench {
    rig: Rig,
    /// What did not go as it should.
    wrong: RefCell<Vec<String>>,
}

impl Bench {
    fn check(&self, what: &str, good: bool, found: impl std::fmt::Debug) {
        println!("{}  {what}  {found:?}", if good { "ok  " } else { "FAIL" });
        if !good {
            self.wrong.borrow_mut().push(format!("{what}: {found:?}"));
        }
    }

    fn near(&self, what: &str, found: f64, wanted: f64) {
        self.check(what, (found - wanted).abs() < 0.051, (found, wanted));
    }

    fn timeline(&self) -> Timeline {
        self.rig.app.with_state(timeline)
    }

    fn clip(&self, at: usize) -> EditClip {
        self.timeline().clips[at].clone()
    }

    fn text(&self) -> TextItem {
        self.timeline().texts[0].clone()
    }

    fn blur(&self) -> BlurBox {
        self.timeline().blurs[0].clone()
    }

    fn selected(&self) -> Selected {
        self.rig.app.with_state(|s| s.edit.selected)
    }

    fn edit(&self, action: E) {
        self.rig.app.dispatch(Action::Edit(action));
        self.rig.pump(Duration::from_millis(120));
    }

    /// The clips' blocks on the timeline, first to last.
    fn blocks(&self) -> Vec<ElementHandle> {
        let mut blocks: Vec<ElementHandle> = ["first.mp4", "second.mp4"]
            .iter()
            .flat_map(|name| self.rig.find_all(name, AccessibleRole::Button))
            .collect();
        blocks.sort_by(|a, b| {
            let x = |e: &ElementHandle| e.absolute_position().x;
            x(a).total_cmp(&x(b))
        });
        blocks
    }

    /// Clicks a clip a little after its start.
    fn click_clip(&self, at: usize) {
        self.rig.click_at(self.on_clip(at));
    }

    fn on_clip(&self, at: usize) -> LogicalPosition {
        let block = &self.blocks()[at];
        let (p, s) = (block.absolute_position(), block.size());
        LogicalPosition::new(p.x + s.width * 0.4, p.y + s.height / 2.0)
    }

    /// Something's block on the timeline: the lowest with its name.
    fn block(&self, name: &str) -> ElementHandle {
        let mut all = self.rig.find_all(name, AccessibleRole::Button);
        all.sort_by(|a, b| {
            let y = |e: &ElementHandle| e.absolute_position().y;
            y(a).total_cmp(&y(b))
        });
        all.pop().unwrap()
    }

    /// Types into a field and presses Enter.
    fn enter(&self, label: &str, text: &str) {
        self.rig.fill(label, text);
        self.rig.key(Key::Return);
        self.rig.pump(Duration::from_millis(60));
    }

    fn undone(&self, what: &str, before: &Timeline) {
        // Let the player open what was changed before it changes again.
        self.rig.pump(Duration::from_millis(120));
        self.rig.ctrl("z");
        self.rig.pump(Duration::from_millis(120));
        self.check(
            &format!("{what}: Ctrl+Z at once undoes it"),
            self.timeline() == *before,
            (),
        );
    }

    fn redo(&self) {
        let control: slint::SharedString = Key::Control.into();
        let shift: slint::SharedString = Key::Shift.into();
        let press = |text| slint::platform::WindowEvent::KeyPressed { text };
        let release = |text| slint::platform::WindowEvent::KeyReleased { text };
        self.rig.event(press(control.clone()));
        self.rig.event(press(shift.clone()));
        self.rig.type_text("Z");
        self.rig.event(release(shift));
        self.rig.event(release(control));
    }
}

fn song(path: &Path) {
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=220"])
        .args(["-t", "4", "-c:a", "aac"])
        .arg(path)
        .output()
        .unwrap();
    assert!(made.status.success());
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn fields_menus_and_keys_do_what_they_say() {
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    // Tall: every field is on the screen.
    rig.resize(1280.0, 1500.0);
    let (first, second, music) = (
        rig.path("first.mp4"),
        rig.path("second.mp4"),
        rig.path("song.m4a"),
    );
    video(&first, "testsrc2=s=640x360:r=30", 8);
    video(&second, "smptebars=s=640x360:r=30", 6);
    song(&music);
    rig.tab("Edit");
    let b = Bench {
        rig,
        wrong: RefCell::default(),
    };
    b.edit(E::AddFiles(vec![first, second]));
    b.rig.wait("the videos", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.clips.len() == 2
    });
    b.rig.pump(Duration::from_millis(800));
    let ui = b.rig.app.window().global::<EditUi>();

    // ---- a clip's length ----
    b.click_clip(0);
    let before = b.timeline();
    b.enter("Length", "5");
    b.near("Length 5", b.clip(0).length(), 5.0);
    b.check(
        "Length shows what was kept",
        b.rig.value("Length") == "0:05",
        b.rig.value("Length"),
    );
    b.undone("Length", &before);
    b.redo();
    b.near("Length, done again", b.clip(0).length(), 5.0);
    b.check(
        "the field follows redo",
        b.rig.value("Length") == "0:05",
        b.rig.value("Length"),
    );
    b.rig.ctrl("z");
    b.check(
        "the field follows undo",
        b.rig.value("Length") == "0:08",
        b.rig.value("Length"),
    );
    for bad in ["abc", "", "-3", "nan", "inf", "1:2:3:4", "0:0x"] {
        b.enter("Length", bad);
        b.check(
            &format!("Length {bad:?} changes nothing"),
            b.timeline() == before,
            b.clip(0).length(),
        );
        b.check(
            &format!("Length {bad:?} shows the old one again"),
            b.rig.value("Length") == "0:08",
            b.rig.value("Length"),
        );
    }
    b.enter("Length", "99");
    b.near("Length 99 stays in its file", b.clip(0).length(), 8.0);
    b.enter("Length", "0");
    b.near("Length 0 leaves the shortest", b.clip(0).length(), 0.1);
    b.edit(E::Undo);
    b.enter("Length", "0:03.5");
    b.near("Length 0:03.5", b.clip(0).length(), 3.5);
    b.edit(E::Undo);

    // Esc leaves the field as it was, and the keys are the page's again.
    let kept = b.timeline();
    b.rig.fill("Length", "2");
    b.rig.key(Key::Escape);
    b.rig.type_text("b");
    b.check(
        "Esc keeps the old length, and B works at once",
        b.timeline() == kept && ui.get_tool() == EditTool::Split,
        (b.clip(0).length(), b.rig.value("Length")),
    );
    b.rig.type_text("v");
    // Typed without Enter, it is kept before a button does its work.
    b.edit(E::Seek(1.0));
    b.rig.fill("Length", "4");
    let button = b.rig.middle(
        &b.rig
            .find("Trim the start to the playhead (I)", AccessibleRole::Button),
    );
    let left = slint::platform::PointerEventButton::Left;
    b.rig.event(slint::platform::WindowEvent::PointerPressed {
        position: button,
        button: left,
    });
    b.rig.pump(Duration::from_millis(60));
    b.rig.event(slint::platform::WindowEvent::PointerReleased {
        position: button,
        button: left,
    });
    b.rig.pump(Duration::from_millis(60));
    b.near("typed, then a toolbar button", b.clip(0).length(), 3.0);
    while b.timeline() != before {
        b.edit(E::Undo);
    }

    // What is typed for one clip is never given to the next one clicked.
    b.click_clip(0);
    b.rig.fill("Length", "4");
    b.click_clip(1);
    b.near(
        "typed, then another clicked: the first",
        b.clip(0).length(),
        4.0,
    );
    b.near(
        "typed, then another clicked: the second",
        b.clip(1).length(),
        6.0,
    );
    b.edit(E::Undo);
    b.check("the project is as before", b.timeline() == before, ());
    b.click_clip(0);
    b.rig.fill("Length", "4");
    b.rig.right_click_at(b.on_clip(1));
    b.rig.key(Key::Escape);
    b.near(
        "typed, then another right-clicked: the first",
        b.clip(0).length(),
        4.0,
    );
    b.near(
        "typed, then another right-clicked: the second",
        b.clip(1).length(),
        6.0,
    );
    while b.timeline() != before {
        b.edit(E::Undo);
    }

    // A menu left without a choice gives the keys back.
    b.edit(E::Seek(3.0));
    b.rig.right_click_at(b.on_clip(0));
    b.rig.key(Key::Escape);
    b.edit(E::Seek(3.0));
    b.rig.type_text("s");
    b.check(
        "S splits after a menu closed with Esc",
        b.timeline().clips.len() == 3,
        b.timeline().clips.len(),
    );
    b.edit(E::Undo);
    b.rig.click("More");
    b.rig.key(Key::Escape);
    b.edit(E::Seek(3.0));
    b.rig.type_text("s");
    b.check(
        "S splits after ⋯ closed with Esc",
        b.timeline().clips.len() == 3,
        b.timeline().clips.len(),
    );
    while b.timeline() != before {
        b.edit(E::Undo);
    }

    // ---- the clip's menu, all of it ----
    let menu = |entry: &[&str]| {
        b.rig.right_click_at(b.on_clip(0));
        for title in entry {
            b.rig.menu(title);
        }
        b.rig.pump(Duration::from_millis(20));
    };
    for (entry, good) in [
        (
            &["Speed", "0.5×"][..],
            (|c| c.speed == 0.5) as fn(&EditClip) -> bool,
        ),
        (&["Speed", "4×"], |c| c.speed == 4.0),
        (&["Filter", "Vintage"], |c| c.filter == Filter::Vintage),
        (&["Mute"], |c| c.volume == 0.0),
        (&["Fade in"], |c| c.fade_in == 1.0),
        (&["Fade out"], |c| c.fade_out == 1.0),
        (&["Rotate 90°"], |c| c.rotation == 1),
        (&["Mirror"], |c| c.flip),
    ] {
        menu(entry);
        b.check(&format!("menu {entry:?}"), good(&b.clip(0)), ());
        b.undone(&format!("menu {entry:?}"), &before);
        b.redo();
        b.check(&format!("menu {entry:?}, done again"), good(&b.clip(0)), ());
        b.rig.ctrl("z");
    }
    menu(&["Duplicate"]);
    b.check("menu Duplicate", b.timeline().clips.len() == 3, ());
    b.undone("menu Duplicate", &before);
    menu(&["Move later"]);
    b.check(
        "menu Move later",
        b.clip(1).id == before.clips[0].id,
        b.timeline().clips.len(),
    );
    b.undone("menu Move later", &before);
    menu(&["Delete"]);
    b.check("menu Delete", b.timeline().clips.len() == 1, ());
    b.undone("menu Delete", &before);
    b.edit(E::Seek(3.0));
    menu(&["Trim start to the playhead"]);
    b.near("menu Trim start", b.clip(0).length(), 5.0);
    b.undone("menu Trim start", &before);
    b.edit(E::Seek(3.0));
    menu(&["Trim end to the playhead"]);
    b.near("menu Trim end", b.clip(0).length(), 3.0);
    b.undone("menu Trim end", &before);
    menu(&["Speed", "2×"]);
    menu(&["Reset clip"]);
    b.check("menu Reset clip", b.clip(0) == before.clips[0], ());
    while b.timeline() != before {
        b.edit(E::Undo);
    }

    // ---- the toolbar's menus ----
    b.click_clip(0);
    b.rig.click("Effects of the selected clip");
    b.rig.menu("Filter");
    b.rig.menu("Cool");
    b.check(
        "Effects, Filter, Cool",
        b.clip(0).filter == Filter::Cool,
        (),
    );
    b.rig.pump(Duration::from_millis(20));
    b.undone("Effects, Filter, Cool", &before);
    // They have a block under their clip, deleted like any other there: the
    // clip stays.
    b.click_clip(0);
    b.rig.click("Effects of the selected clip");
    b.rig.menu("Filter");
    b.rig.menu("Cool");
    b.rig.pump(Duration::from_millis(20));
    let effects = b.clip(0);
    b.rig.click("Effects: Cool");
    b.check(
        "a click on the effects selects them",
        b.selected() == Selected::Effects(effects.id),
        b.selected(),
    );
    b.rig.shot("fields-effects");
    b.rig
        .right_click_at(b.rig.middle(&b.block("Effects: Cool")));
    b.rig.menu("Delete");
    b.check("effects, Delete", b.timeline() == before, ());
    b.check(
        "without effects no row",
        b.rig
            .find_all("Effects: Cool", AccessibleRole::Button)
            .is_empty(),
        (),
    );
    b.rig.ctrl("z");
    b.check("effects, undone", b.clip(0) == effects, ());
    b.rig.click("Effects: Cool");
    b.rig.key(slint::platform::Key::Delete);
    b.check("effects, Del", b.timeline() == before, ());
    b.rig.ctrl("z");
    b.undone("Effects, Filter, Cool, again", &before);
    b.click_clip(0);
    b.rig.click("More");
    b.rig.menu("Move later");
    b.check("⋯ Move later", b.clip(1).id == before.clips[0].id, ());
    b.rig.pump(Duration::from_millis(20));
    b.undone("⋯ Move later", &before);

    // ---- copies, from the keys ----
    b.click_clip(0);
    b.rig.ctrl("c");
    b.rig.ctrl("v");
    let clips = b.timeline().clips;
    b.check(
        "Ctrl+C, Ctrl+V puts the copy after it",
        clips.len() == 3
            && clips[1].asset == clips[0].asset
            && b.selected() == Selected::Clip(clips[1].id),
        clips.len(),
    );
    b.undone("a pasted clip", &before);
    b.click_clip(1);
    b.rig.ctrl("d");
    b.check("Ctrl+D duplicates", b.timeline().clips.len() == 3, ());
    b.undone("a duplicate", &before);
    b.click_clip(0);
    b.rig.ctrl("x");
    b.check("Ctrl+X cuts", b.timeline().clips.len() == 1, ());
    b.rig.ctrl("v");
    b.check("what was cut is pasted", b.timeline().clips.len() == 2, ());
    while b.timeline() != before {
        b.edit(E::Undo);
    }

    // ---- a text's fields ----
    b.edit(E::Seek(1.0));
    b.rig.click("Add text at the playhead");
    b.rig.type_text("Hello");
    b.rig.key(Key::Escape);
    b.rig.click_element(&b.block("Hello"));
    let with_text = b.timeline();
    let (x, y) = ("Across, from the left", "Down, from the top");
    for (typed, wanted) in [
        ("25", 0.25),
        ("30%", 0.3),
        ("12,5", 0.125),
        ("500", 1.0),
        ("0", 0.0),
    ] {
        b.enter(x, typed);
        b.near(&format!("X {typed:?}"), b.text().x, wanted);
        b.undone(&format!("X {typed:?}"), &with_text);
    }
    for bad in ["abc", "nan", "inf", "-5", ""] {
        b.enter(y, bad);
        b.check(
            &format!("Y {bad:?} changes nothing"),
            b.timeline() == with_text && b.rig.value(y) == "50",
            (b.text().y, b.rig.value(y)),
        );
    }
    // When it shows is dragged on the timeline: there are no fields for it.
    for gone in ["Start", "End"] {
        let fields = b.rig.find_all(gone, AccessibleRole::TextInput).len();
        b.check(&format!("no {gone} field"), fields == 0, fields);
    }

    // ---- a blur's fields ----
    b.rig.click("Add a blur at the playhead");
    let with_blur = b.timeline();
    b.enter("Width", "200");
    b.near("Width 200", b.blur().width, 1.0);
    b.undone("Width", &with_blur);
    b.enter("Height", "0");
    b.check(
        "Height 0 stays visible",
        b.blur().height > 0.0,
        b.blur().height,
    );
    b.undone("Height", &with_blur);

    // A slider dragged is one step of undo.
    let slider = b.rig.find("Strength", AccessibleRole::Slider);
    let (p, s) = (slider.absolute_position(), slider.size());
    b.rig.drag(
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0),
        LogicalPosition::new(p.x + s.width * 0.9, p.y + s.height / 2.0),
    );
    b.check(
        "Strength dragged",
        b.blur().strength > 0.8,
        b.blur().strength,
    );
    b.undone("Strength dragged", &with_blur);

    // ---- the zoom ----
    b.edit(E::Seek(13.0));
    b.edit(E::Select(Selected::Nothing));
    for _ in 0..4 {
        b.rig.type_text("+");
    }
    let zoom = b.rig.app.with_state(|s| s.edit.zoom);
    b.check("+ zooms in", zoom > 4.0, zoom);
    b.rig.pump(Duration::from_millis(60));
    let ruler = b.rig.id("EditTimeline::ruler").unwrap();
    let (left, right) = (
        ruler.absolute_position().x,
        ruler.absolute_position().x + ruler.size().width,
    );
    b.rig.click("Fit the whole video (0)");
    b.rig.pump(Duration::from_millis(60));
    let blocks = b.blocks();
    let (from, to) = (
        blocks.first().map(|e| e.absolute_position().x),
        blocks
            .last()
            .map(|e| e.absolute_position().x + e.size().width),
    );
    b.check(
        "Fit shows it all from the start",
        blocks.len() == 2
            && from.is_some_and(|x| (x - left - 12.0).abs() < 2.0)
            && to.is_some_and(|x| (right - x - 14.0).abs() < 4.0),
        (from, to, left, right),
    );
    b.edit(E::Seek(8.0));
    for _ in 0..4 {
        b.rig.type_text("+");
    }
    b.rig.type_text("-");
    b.rig.type_text("-");
    b.rig.pump(Duration::from_millis(60));
    b.rig.type_text("0");
    b.rig.pump(Duration::from_millis(60));
    let from = b.blocks().first().map(|e| e.absolute_position().x);
    b.check(
        "0 shows it all from the start",
        from.is_some_and(|x| (x - left - 12.0).abs() < 2.0),
        (from, left),
    );

    // ---- the tools ----
    b.rig.type_text("b");
    b.check("B is the Split tool", ui.get_tool() == EditTool::Split, ());
    b.click_clip(0);
    b.check(
        "it splits where it is clicked",
        b.timeline().clips.len() == 3,
        (),
    );
    b.undone("a split", &with_blur);
    b.rig.type_text("v");
    b.check(
        "V is the Select tool",
        ui.get_tool() == EditTool::Select,
        (),
    );

    // ---- away and back ----
    b.edit(E::AddMusic(music));
    b.rig
        .wait("the music", |s| s.edit.project.timeline.music.is_some());
    b.edit(E::Zoom(3.0));
    let kept = b.timeline();
    let undo = b.rig.app.with_state(|s| s.edit.undo.len());
    b.rig.tab("Clip");
    b.rig.tab("Edit");
    b.rig.pump(Duration::from_millis(200));
    b.check(
        "the project is there on coming back",
        b.timeline() == kept,
        (),
    );
    b.check(
        "and so are undo and the zoom",
        b.rig
            .app
            .with_state(|s| s.edit.undo.len() == undo && s.edit.zoom == 3.0),
        undo,
    );
    b.rig.ctrl("z");
    b.check("undo works on coming back", b.timeline() != kept, ());

    let wrong = b.wrong.borrow();
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(b.rig.errors().is_empty(), "{:?}", b.rig.errors());
}
