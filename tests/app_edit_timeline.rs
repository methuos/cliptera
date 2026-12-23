//! Edit's timeline by the mouse: texts, blurs, what is on top and the hook's
//! moments moved by their bodies and trimmed by their ends, with snapping,
//! Esc, undo and the preview following, closely looked at and in a narrow
//! window.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::time::{Duration, Instant};

use cliptera::app::editor::{EditAction as E, Selected};
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::Timeline;
use cliptera::domain::timing::Timed;
use cliptera::domain::ThemeMode;
use cliptera::ui::EditUi;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rig::{video, Rig};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, SharedString};

const FRAME: f64 = 1.0 / 30.0;

fn timeline(state: &AppState) -> Timeline {
    state.edit.project.timeline.clone()
}

/// The same picture, but for what compressing it does: a frame counter that
/// is one further is another.
fn alike(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 40)
}

struct Bench {
    rig: Rig,
}

impl Bench {
    fn edit(&self, action: E) {
        self.rig.app.dispatch(Action::Edit(action));
        self.rig.pump(Duration::from_millis(40));
    }

    fn now(&self) -> Timeline {
        self.rig.app.with_state(timeline)
    }

    fn span(&self, item: Timed) -> (f64, f64) {
        self.rig
            .app
            .with_state(|s| s.edit.project.span(item).unwrap())
    }

    fn ui(&self) -> EditUi<'_> {
        self.rig.app.window().global::<EditUi>()
    }

    /// Its block on the timeline: the lowest with its name.
    fn block(&self, name: &str) -> ElementHandle {
        let mut all = self.rig.find_all(name, AccessibleRole::Button);
        all.sort_by(|a, b| {
            let y = |e: &ElementHandle| e.absolute_position().y;
            y(a).total_cmp(&y(b))
        });
        all.pop().unwrap_or_else(|| panic!("no {name}"))
    }

    /// Pixels a second.
    fn scale(&self) -> f32 {
        let clip = self.block("first.mp4");
        (clip.size().width + 2.0) / 8.0
    }

    /// A place on its block, `share` along it and `beside` pixels further.
    fn on(&self, name: &str, share: f32, beside: f32) -> LogicalPosition {
        let block = self.block(name);
        let (p, s) = (block.absolute_position(), block.size());
        LogicalPosition::new(p.x + s.width * share + beside, p.y + s.height / 2.0)
    }

    fn press(&self, position: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.rig.event(WindowEvent::PointerMoved { position });
        self.rig
            .event(WindowEvent::PointerPressed { position, button });
    }

    fn go(&self, from: LogicalPosition, dx: f32) -> LogicalPosition {
        let to = LogicalPosition::new(from.x + dx, from.y);
        for n in 1..=5 {
            let position = LogicalPosition::new(from.x + dx * n as f32 / 5.0, from.y);
            self.rig.event(WindowEvent::PointerMoved { position });
            self.rig.pump(Duration::from_millis(8));
        }
        to
    }

    fn release(&self, position: LogicalPosition) {
        let button = PointerEventButton::Left;
        self.rig
            .event(WindowEvent::PointerReleased { position, button });
        self.rig.pump(Duration::from_millis(40));
    }

    fn drag(&self, from: LogicalPosition, dx: f32) {
        self.press(from);
        let to = self.go(from, dx);
        self.release(to);
    }

    /// The preview's upper left corner, where the first video counts its
    /// frames.
    fn corner(&self) -> Vec<u8> {
        let canvas = self.rig.id("EditPreview::canvas").unwrap();
        let p = canvas.absolute_position();
        let picture = self.rig.app.window().window().take_snapshot().unwrap();
        let row = |y: usize| y * picture.width() as usize + p.x as usize;
        (p.y as usize..p.y as usize + 28)
            .flat_map(|y| &picture.as_slice()[row(y)..row(y) + 78])
            .flat_map(|c| [c.r, c.g, c.b])
            .collect()
    }

    /// Waits for the preview to show this picture there, however long a busy
    /// computer takes, and to stay on it.
    #[track_caller]
    fn shows(&self, wanted: &[u8], what: &str) {
        let started = Instant::now();
        while !alike(&self.corner(), wanted) {
            assert!(started.elapsed() < Duration::from_secs(20), "{what}");
            self.rig.pump(Duration::from_millis(50));
        }
        self.rig.pump(Duration::from_millis(400));
        assert!(alike(&self.corner(), wanted), "{what}, but went on");
    }

    /// A capture, once the preview is drawn.
    fn look(&self, name: &str) {
        if std::env::var_os("CLIPTERA_UI_CAPTURE_DIR").is_some() {
            self.rig.pump(Duration::from_millis(800));
        }
        self.rig.shot(name);
    }

    /// Waits for the second video's grey bar.
    fn wait_for_grey(&self) {
        let started = Instant::now();
        // Well inside the picture, off its edge.
        while !matches!(self.corner()[3000..3003], [r, g, b] if r == g && g == b && r > 100) {
            assert!(started.elapsed() < Duration::from_secs(20), "no grey");
            self.rig.pump(Duration::from_millis(50));
        }
    }

    /// The picture at a moment, gone to from one that looks different.
    fn picture(&self, t: f64, before: &[u8]) -> Vec<u8> {
        self.shows(before, "the picture before");
        self.edit(E::Seek(t));
        let started = Instant::now();
        while alike(&self.corner(), before) {
            assert!(started.elapsed() < Duration::from_secs(20), "no picture");
            self.rig.pump(Duration::from_millis(50));
        }
        self.corner()
    }

    #[track_caller]
    fn near(&self, item: Timed, (start, end): (f64, f64)) {
        let span = self.span(item);
        let good = (span.0 - start).abs() < 0.06 && (span.1 - end).abs() < 0.06;
        assert!(good, "{item:?} is {span:?}, not {start} to {end}");
        for t in [span.0, span.1] {
            let frames = t / FRAME;
            assert!((frames - frames.round()).abs() < 1e-4, "{t} is off a frame");
        }
    }

    fn undo(&self, to: &Timeline) {
        self.rig.ctrl("z");
        self.rig.pump(Duration::from_millis(40));
        assert_eq!(self.now(), *to, "one step takes it back");
    }
}

/// 8 s and 6 s of video, with a text from 1 s to 4 s, a blur from 5 s to
/// 9 s, a picture on top from 2 s to 6 s and a moment picked from 9 s to
/// 11 s; the playhead at 12.5 s.
fn bench() -> Option<(Bench, [(Timed, &'static str); 4])> {
    let rig = Rig::new(None, |_, s| s.theme = ThemeMode::Dark)?;
    rig.resize(1280.0, 800.0);
    let (first, second) = (rig.path("first.mp4"), rig.path("second.mp4"));
    video(&first, "testsrc2=s=640x360:r=30", 8);
    video(&second, "smptebars=s=640x360:r=30", 6);
    let logo = rig.path("logo.png");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=64x64",
        ])
        .args(["-frames:v", "1"])
        .arg(&logo)
        .output()
        .unwrap();
    assert!(made.status.success());
    rig.tab("Edit");
    let b = Bench { rig };
    b.edit(E::AddFiles(vec![first, second]));
    b.rig.wait("the videos", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.clips.len() == 2
    });
    b.edit(E::Seek(1.0));
    b.edit(E::AddText);
    let text = b.now().texts[0].id;
    b.edit(E::TypeText(text, "Watch this".into()));
    b.edit(E::StopTyping);
    b.edit(E::TimeText(text, 1.0, 4.0));
    b.edit(E::AddBlur);
    let blur = b.now().blurs[0].id;
    b.edit(E::TimeBlur(blur, 5.0, 9.0));
    b.edit(E::AddLayers(vec![logo]));
    b.rig.wait("the picture", |s| {
        s.edit.importing.is_empty() && s.edit.project.timeline.layers.len() == 1
    });
    let layer = b.now().layers[0].id;
    b.edit(E::TimeLayer(layer, 2.0, 6.0));
    b.edit(E::MoveLayer(layer, 0.8, 0.3, 0.2));
    b.edit(E::AddToHook(9.0, 11.0));
    let moment = b.now().hook[0].id;
    b.edit(E::Seek(12.5));
    b.edit(E::Select(Selected::Nothing));
    b.rig.pump(Duration::from_millis(600));
    let items = [
        (Timed::Text(text), "Watch this"),
        (Timed::Blur(blur), "Blur"),
        (Timed::Layer(layer), "On top: logo.png"),
        (Timed::Moment(moment), "Picked moment: drag it to the start"),
    ];
    Some((b, items))
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn what_is_on_the_tracks_is_moved_and_trimmed_by_the_mouse() {
    // One window a process: every part starts from the same timeline.
    let Some((b, items)) = bench() else { return };
    let laid_out = b.now();
    for part in [
        moves_and_trims,
        snapping_scrolling_and_the_shortest,
        the_hooks_moments,
    ] {
        while b.now() != laid_out {
            b.edit(E::Undo);
        }
        b.ui().set_magnet(true);
        b.edit(E::Zoom(1.0));
        b.edit(E::Seek(12.5));
        b.edit(E::Select(Selected::Nothing));
        b.rig.resize(1280.0, 800.0);
        b.rig.pump(Duration::from_millis(300));
        part(&b, items);
        assert_eq!(b.rig.errors(), [] as [String; 0]);
    }
}

fn moves_and_trims(b: &Bench, items: [(Timed, &str); 4]) {
    b.look("tl-desktop");
    // Snapping is on from the start; off, so that the pointer alone counts.
    assert!(b.ui().get_magnet());
    b.rig.type_text("n");
    assert!(!b.ui().get_magnet());
    let pps = b.scale();
    // The second video, a grey bar in the corner, and in the first one the
    // frame each will be dragged to begin on. Its neighbour looks different.
    b.wait_for_grey();
    let bars = b.corner();
    let begins = |item| b.span(item).0 - 0.8;
    let wanted = items.map(|(item, _)| match begins(item) {
        t if t < 8.0 => {
            b.edit(E::Seek(12.5));
            b.picture(t, &bars)
        }
        _ => bars.clone(),
    });
    b.edit(E::Seek(12.5));
    let next = b.picture(begins(items[0].0) + FRAME, &bars);
    assert!(!alike(&next, &wanted[0]));
    for ((item, name), wanted) in items.into_iter().zip(wanted) {
        let before = b.now();
        let (start, end) = b.span(item);
        // Its body: moved, as long as it was. It needn't be selected first.
        b.edit(E::Select(Selected::Nothing));
        b.drag(b.on(name, 0.5, 0.0), pps);
        b.near(item, (start + 1.0, end + 1.0));
        assert!((b.span(item).1 - b.span(item).0 - (end - start)).abs() < 1e-6);
        let selected = b.rig.app.with_state(|s| s.edit.selected);
        assert_eq!(selected, Selected::from(item));
        b.undo(&before);
        // Its ends, selected or not.
        b.edit(E::Select(Selected::Nothing));
        b.drag(b.on(name, 0.0, 4.0), 0.5 * pps);
        b.near(item, (start + 0.5, end));
        assert_eq!(b.span(item).1, end, "its end stays");
        b.undo(&before);
        b.drag(b.on(name, 1.0, -4.0), -0.5 * pps);
        b.near(item, (start, end - 0.5));
        assert_eq!(b.span(item).0, start, "its start stays");
        b.undo(&before);
        // Clicked, and clicked again on an end, nothing moves.
        for (share, beside) in [(0.5, 0.0), (0.5, 0.0), (0.0, 3.0), (1.0, -3.0)] {
            b.rig.click_at(b.on(name, share, beside));
            assert_eq!(b.now(), before);
        }
        // A hand that shakes a little moves nothing either.
        b.drag(b.on(name, 0.5, 0.0), 2.0);
        assert_eq!(b.now(), before);
        let undos = b.rig.app.with_state(|s| s.edit.undo.len());

        // While it is dragged: when it shows beside it, its first frame on
        // the preview, and the playhead where it was. Esc puts it back.
        b.edit(E::Seek(12.5));
        b.shows(&bars, "the playhead's picture");
        let from = b.on(name, 0.5, 0.0);
        b.press(from);
        let to = b.go(from, -0.8 * pps);
        let drag = b.ui().get_drag();
        assert!(drag.active && drag.guide < 0.0);
        let (now, _) = b.span(item);
        let times = format!("0:{now:05.2}");
        assert!(drag.times.starts_with(&times), "{} {times}", drag.times);
        assert_eq!(drag.length, format!("{:.2} s", end - start));
        assert_eq!(b.ui().get_position(), 12.5);
        let shown = b.rig.app.with_state(|s| s.edit.position);
        assert!((shown - now).abs() < FRAME, "{shown} {now}");
        assert!((now - (start - 0.8)).abs() < 1e-6, "{now}");
        b.shows(&wanted, "the frame it begins on");
        let shows = match item {
            Timed::Text(_) => b.ui().get_overlays().row_count(),
            Timed::Blur(_) => b.ui().get_blurred().row_count(),
            Timed::Layer(_) => b.ui().get_on_top().row_count(),
            Timed::Moment(_) => 1,
        };
        assert!(shows > 0, "{name} isn't on the preview");
        b.rig
            .shot(&format!("tl-dragging-{}", name.replace(' ', "-")));
        b.rig.key(Key::Escape);
        assert!(!b.ui().get_drag().active);
        assert_eq!(b.now(), before, "Esc puts it back");
        let to = b.go(to, 30.0);
        b.release(to);
        assert_eq!(b.now(), before, "until the button is let go");
        let (undone, at) = b
            .rig
            .app
            .with_state(|s| (s.edit.undo.len(), s.edit.position));
        assert_eq!((undone, at), (undos, 12.5));
        b.rig
            .shot(&format!("tl-selected-{}", name.replace(' ', "-")));
        b.shows(&bars, "the playhead's picture again");
        // Anywhere within a frame it is that frame, as in the export.
        b.edit(E::Seek(now + 0.7 * FRAME));
        b.shows(&wanted, "the same frame");
        b.edit(E::Seek(12.5));
    }
}

fn snapping_scrolling_and_the_shortest(b: &Bench, items: [(Timed, &str); 4]) {
    let [(text, words), (blur, _), ..] = items;
    let pps = b.scale();
    // The text's start to the blur's end, from a few pixels away.
    let from = b.on(words, 0.5, 0.0);
    b.press(from);
    let to = b.go(from, 8.0 * pps - 5.0);
    let guide = b.ui().get_drag().guide;
    assert!((guide - 9.0).abs() < 1e-4, "{guide}");
    b.look("tl-snapped");
    b.release(to);
    assert_eq!(b.span(text), (9.0, 12.0));
    // To the playhead with its end; Shift passes it.
    let from = b.on(words, 1.0, -4.0);
    b.press(from);
    let to = b.go(from, 0.5 * pps + 4.0);
    assert!((b.span(text).1 - 12.5).abs() < 1e-6, "{:?}", b.span(text));
    let shift: SharedString = Key::Shift.into();
    b.rig.event(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    let to = b.go(to, 1.0);
    let end = b.span(text).1;
    assert!(end > 12.51, "{end}");
    b.rig.event(WindowEvent::KeyReleased { text: shift });
    b.look("tl-trimming");
    b.release(to);
    // The button on the toolbar switches it off.
    b.rig
        .click("Snapping is on (N): what is dragged stops at what is near; hold Shift to pass it");
    assert!(!b.ui().get_magnet());
    b.rig.click("Snapping is off (N)");
    assert!(b.ui().get_magnet());

    // A text of 0.2 s, hard to see: a press on it moves it, and selected it
    // has handles beside it.
    let Timed::Text(id) = text else {
        unreachable!()
    };
    b.edit(E::TimeText(id, 2.0, 2.2));
    b.edit(E::Select(Selected::Nothing));
    b.rig.type_text("n");
    b.drag(b.on(words, 0.5, 0.0), pps);
    b.near(text, (3.0, 3.2));
    b.look("tl-short");
    let end = b.rig.find("Text end", AccessibleRole::Slider);
    let at = b.rig.middle(&end);
    let block = b.block(words);
    assert!(at.x > block.absolute_position().x + block.size().width);
    b.drag(at, 2.0 * pps);
    b.near(text, (3.0, 5.2));
    b.edit(E::TimeText(id, 3.0, 3.2));
    b.rig.pump(Duration::from_millis(40));
    let start = b
        .rig
        .middle(&b.rig.find("Text start", AccessibleRole::Slider));
    b.drag(start, -pps);
    b.near(text, (2.0, 3.2));

    // Looked at closely, a drag to the side takes the timeline along.
    b.edit(E::Seek(1.0));
    b.edit(E::Zoom(6.0));
    b.rig.pump(Duration::from_millis(100));
    b.look("tl-zoomed-in");
    let rows = b.rig.id("EditPage::timeline").unwrap();
    let right = rows.absolute_position().x + rows.size().width;
    let block = b.block(words);
    let x = |share: f32| block.absolute_position().x + block.size().width * share;
    let y = b.rig.middle(&block).y;
    let from = LogicalPosition::new(x(0.1).min(right - 120.0), y);
    b.press(from);
    let to = b.go(from, right - 6.0 - from.x);
    let first = b.span(text).0;
    b.rig.pump(Duration::from_millis(900));
    let later = b.span(text).0;
    assert!(later > first + 0.2, "{first} → {later}");
    b.rig.shot("tl-scrolled-along");
    b.release(to);
    assert_eq!(b.span(text).0, later);

    // Two at once, in a narrow window, all still in reach.
    b.edit(E::Zoom(1.0));
    b.edit(E::TimeText(id, 6.0, 10.0));
    let Timed::Blur(blurred) = blur else {
        unreachable!()
    };
    b.edit(E::Select(Selected::Blur(blurred)));
    b.edit(E::Duplicate);
    b.rig.resize(960.0, 700.0);
    b.rig.pump(Duration::from_millis(200));
    assert_eq!(b.ui().get_blur_rows(), 2);
    b.look("tl-narrow");
    let pps = b.scale();
    let before = b.span(text);
    b.drag(b.on(words, 0.5, 0.0), -pps);
    b.near(text, (before.0 - 1.0, before.1 - 1.0));
}

fn the_hooks_moments(b: &Bench, items: [(Timed, &str); 4]) {
    let (item, picked) = items[3];
    let Timed::Moment(id) = item else {
        unreachable!()
    };
    b.rig.type_text("n");
    let pps = b.scale();
    // Dragged to the start it plays before the video.
    b.drag(b.on(picked, 0.5, 0.0), -9.0 * pps);
    assert!(b.now().hook[0].placed);
    let placed = "Hook moment 1";
    let block = b.block(placed);
    let clip = b.block("first.mp4");
    assert!((block.absolute_position().x - clip.absolute_position().x).abs() < 1.5);
    // It is trimmed there: its part of the video gets shorter.
    b.drag(b.on(placed, 1.0, -4.0), -0.5 * pps);
    b.near(item, (9.0, 10.5));
    b.drag(b.on(placed, 0.0, 4.0), 0.5 * pps);
    b.near(item, (9.5, 10.5));
    assert!((b.block(placed).absolute_position().x - clip.absolute_position().x).abs() < 1.5);
    b.rig.shot("tl-hook-placed");

    // One picked further on; the hook made longer, over it: it has a row of
    // its own then, and can still be reached.
    let lane = LogicalPosition::new(clip.absolute_position().x + 1.5 * pps, block_y(b, placed));
    b.drag(lane, pps);
    assert_eq!(b.now().hook.len(), 2);
    assert_eq!(b.ui().get_hook_rows(), 1);
    b.drag(b.on(placed, 1.0, -4.0), pps);
    b.near(item, (9.5, 11.5));
    assert_eq!(b.ui().get_hook_rows(), 2);
    assert!(block_y(b, picked) > block_y(b, placed) + 20.0);
    b.rig.shot("tl-hook-under");
    b.drag(b.on(picked, 0.5, 0.0), 2.0 * pps);
    assert_eq!(b.ui().get_hook_rows(), 1);
    let other = b.now().hook.iter().find(|m| m.id != id).unwrap().id;
    b.near(Timed::Moment(other), (3.5, 4.5));
    // Its menu is its own.
    b.rig.right_click_at(b.on(placed, 0.5, 0.0));
    assert_eq!(
        b.rig.app.with_state(|s| s.edit.selected),
        Selected::Moment(id)
    );
    b.rig.menu("Delete");
    assert_eq!(b.now().hook.len(), 1);
    assert_eq!(b.ui().get_hook_rows(), 1);
}

fn block_y(b: &Bench, name: &str) -> f32 {
    b.rig.middle(&b.block(name)).y
}
