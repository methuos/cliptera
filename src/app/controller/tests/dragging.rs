//! Text, blurs, what is on top and the hook's moments dragged along Edit's
//! timeline, through the controller.

use super::editing::editing;
use super::projects::cliptera;
use super::*;
use crate::app::editor::{EditAction as E, Selected};
use crate::app::project::ProjectAction as P;
use crate::domain::editor::{Id, Timeline};
use crate::domain::timing::{Grip, Timed};

const FRAME: f64 = 1.0 / 30.0;

impl Harness {
    fn timeline_now(&self) -> Timeline {
        self.controller.state.edit.project.timeline.clone()
    }

    fn span(&self, item: Timed) -> (f64, f64) {
        self.controller.state.edit.project.span(item).unwrap()
    }

    /// Drags as the mouse does, a pixel being a hundredth of a second,
    /// without letting go.
    fn hold(&mut self, item: Timed, grip: Grip, by: f64, snap: bool) {
        self.edit(E::Grab(item, grip, 5.0));
        for part in [0.3, 0.8, 1.0] {
            let (at, pixel) = (5.0 + by * part, 0.01);
            self.edit(E::DragTo { at, pixel, snap });
        }
    }

    #[track_caller]
    fn shows(&self, item: Timed, (start, end): (f64, f64)) {
        let span = self.span(item);
        assert!(
            (span.0 - start).abs() < 1e-6 && (span.1 - end).abs() < 1e-6,
            "{span:?}, not {start} to {end}"
        );
    }

    fn undos(&self) -> usize {
        self.controller.state.edit.undo.len()
    }
}

/// A 10 s video with a text from 2 s to 5 s, a blur from 3 s to 8 s, a video
/// on top from 1 s to 4 s, and moments picked from 6 s to 7 s and 8 s to
/// 9.5 s. The playhead is at 0.5 s.
fn laid_out(dir: &tempfile::TempDir) -> (Harness, [Timed; 5]) {
    let mut h = editing(dir);
    h.edit(E::Seek(2.0));
    h.edit(E::AddText);
    let text = h.timeline_now().texts[0].id;
    h.edit(E::TypeText(text, "Hi".into()));
    h.edit(E::StopTyping);
    h.edit(E::Seek(3.0));
    h.edit(E::AddBlur);
    let blur = h.timeline_now().blurs[0].id;
    h.edit(E::Seek(1.0));
    h.edit(E::AddLayers(vec![video_file(dir, "pip.mp4")]));
    h.imported();
    let layer = h.timeline_now().layers[0].id;
    h.edit(E::TimeLayer(layer, 1.0, 4.0));
    h.edit(E::AddToHook(6.0, 7.0));
    h.edit(E::AddToHook(8.0, 9.5));
    let hook = h.timeline_now().hook;
    h.edit(E::Seek(0.5));
    h.edit(E::Select(Selected::Nothing));
    h.player();
    let items = [
        Timed::Text(text),
        Timed::Blur(blur),
        Timed::Layer(layer),
        Timed::Moment(hook[0].id),
        Timed::Moment(hook[1].id),
    ];
    h.shows(items[0], (2.0, 5.0));
    h.shows(items[1], (3.0, 8.0));
    (h, items)
}

#[test]
fn each_drag_is_one_step_of_undo() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [text, blur, layer, moment, _]) = laid_out(&dir);
    for (item, grip, by, wanted) in [
        (text, Grip::Body, 2.0, (4.0, 7.0)),
        (text, Grip::Start, 1.0, (3.0, 5.0)),
        (text, Grip::End, 1.5, (2.0, 6.5)),
        (blur, Grip::Body, -1.0, (2.0, 7.0)),
        (blur, Grip::Start, -1.0, (2.0, 8.0)),
        (blur, Grip::End, -2.0, (3.0, 6.0)),
        (layer, Grip::Body, 3.0, (4.0, 7.0)),
        (layer, Grip::Start, 1.0, (2.0, 4.0)),
        (layer, Grip::End, 2.0, (1.0, 6.0)),
        (moment, Grip::Body, -1.0, (5.0, 6.0)),
        (moment, Grip::Start, -0.5, (5.5, 7.0)),
        (moment, Grip::End, 0.5, (6.0, 7.5)),
    ] {
        let before = h.timeline_now();
        let (undos, was) = (h.undos(), h.span(item));
        h.hold(item, grip, by, false);
        // It is there, and selected, before it is let go; nothing to undo
        // yet.
        h.shows(item, wanted);
        assert_eq!(h.controller.state.edit.selected, Selected::from(item));
        assert_eq!(h.undos(), undos);
        h.edit(E::Drop);
        h.shows(item, wanted);
        assert_eq!(h.undos(), undos + 1, "{item:?} {grip:?}");
        let after = h.timeline_now();
        h.edit(E::Undo);
        assert_eq!(h.timeline_now(), before);
        h.edit(E::Redo);
        assert_eq!(h.timeline_now(), after);
        h.edit(E::Undo);
        h.shows(item, was);
    }
}

#[test]
fn a_click_or_a_drag_back_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, items) = laid_out(&dir);
    let (before, undos) = (h.timeline_now(), h.undos());
    for item in items {
        for grip in [Grip::Body, Grip::Start, Grip::End] {
            h.edit(E::Grab(item, grip, 5.0));
            h.edit(E::Drop);
            h.edit(E::Grab(item, grip, 5.0));
            for at in [5.4, 5.0] {
                let (pixel, snap) = (0.01, true);
                h.edit(E::DragTo { at, pixel, snap });
            }
            h.edit(E::Drop);
            assert_eq!(h.timeline_now(), before, "{item:?} {grip:?}");
        }
    }
    assert_eq!(h.undos(), undos);
    // Without anything held these do nothing.
    assert_eq!(h.edit(E::Drop), Update::Nothing);
    assert_eq!(h.edit(E::CancelDrag), Update::Nothing);
    let (at, pixel, snap) = (9.0, 0.01, true);
    assert_eq!(h.edit(E::DragTo { at, pixel, snap }), Update::Nothing);
    let gone = Timed::Text(999);
    assert_eq!(h.edit(E::Grab(gone, Grip::Body, 1.0)), Update::Nothing);
    assert_eq!(h.timeline_now(), before);
}

#[test]
fn every_time_dragged_to_is_on_a_frame() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [text, blur, layer, moment, _]) = laid_out(&dir);
    let on_frame = |t: f64| ((t / FRAME) - (t / FRAME).round()).abs() < 1e-6;
    for (n, item) in [text, blur, layer, moment].into_iter().enumerate() {
        for grip in [Grip::Body, Grip::Start, Grip::End] {
            for by in [0.017, 0.0511, 0.3333, -0.4179, 0.777] {
                let (start, end) = h.span(item);
                h.hold(item, grip, by, n % 2 == 0);
                h.edit(E::Drop);
                let (a, b) = h.span(item);
                assert!(on_frame(a) && on_frame(b), "{a} {b}");
                if grip == Grip::Body {
                    assert!((b - a - (end - start)).abs() < 1e-6, "as long");
                }
            }
        }
    }
}

#[test]
fn escape_puts_back_what_is_dragged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, items) = laid_out(&dir);
    let (before, undos) = (h.timeline_now(), h.undos());
    for item in items {
        for grip in [Grip::Body, Grip::Start, Grip::End] {
            h.hold(item, grip, 0.5, true);
            assert_ne!(h.timeline_now(), before);
            h.edit(E::CancelDrag);
            assert_eq!(h.timeline_now(), before);
            // The mouse still moves, and lets go.
            let (at, pixel, snap) = (9.0, 0.01, true);
            h.edit(E::DragTo { at, pixel, snap });
            h.edit(E::Drop);
            assert_eq!(h.timeline_now(), before);
        }
    }
    assert_eq!(h.undos(), undos);
    assert_eq!(h.controller.state.edit.position, 0.5);
    // Ctrl+Z while dragging takes back the drag, not what came before it.
    h.hold(items[0], Grip::Body, 1.0, false);
    h.edit(E::Undo);
    assert_eq!((h.timeline_now(), h.undos()), (before, undos));
}

#[test]
fn the_preview_shows_what_is_dragged_and_the_playhead_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [text, ..]) = laid_out(&dir);
    let seeks = |h: &Harness| -> Vec<u64> {
        let sent = h.player();
        let seeks = sent.iter().filter_map(|c| c.strip_prefix("seek "));
        seeks.map(|at| at.parse().unwrap()).collect()
    };
    // Moved, its first frame is shown.
    h.hold(text, Grip::Body, 2.0, false);
    assert_eq!(seeks(&h).last(), Some(&4_000));
    let edit = &h.controller.state.edit;
    assert_eq!(edit.playhead(), 0.5);
    assert!((edit.position - 4.0).abs() < 1e-6);
    h.edit(E::Drop);
    assert_eq!(seeks(&h), [500], "back where the playhead is");
    assert_eq!(h.controller.state.edit.position, 0.5);
    // Its end trimmed, its last one.
    h.hold(text, Grip::End, -1.0, false);
    assert_eq!(seeks(&h).last(), Some(&5_966));
    let edit = &h.controller.state.edit;
    let shown = edit.project.text(1).is_none() && edit.position < 6.0;
    assert!(shown, "{}", edit.position);
    h.edit(E::CancelDrag);
    assert_eq!(seeks(&h), [500]);

    // While it plays it plays on.
    h.edit(E::TogglePlay);
    h.position(500);
    h.position(1_000);
    h.player();
    h.hold(text, Grip::Body, 1.0, false);
    assert!(seeks(&h).is_empty());
    h.position(1_200);
    assert_eq!(h.controller.state.edit.playhead(), 1.2);
    h.edit(E::Drop);
    assert!(h.controller.state.edit.playing && seeks(&h).is_empty());
    h.shows(text, (5.0, 8.0));
}

#[test]
fn a_drag_snaps_unless_it_is_asked_not_to() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [text, blur, _, moment, _]) = laid_out(&dir);
    let guide = |h: &Harness| {
        let drag = h.controller.state.edit.drag.as_ref();
        drag.and_then(|d| d.pulled).and_then(|p| p.guide)
    };
    // 8 pixels are 0.08 s here. To the blur's start,
    h.hold(text, Grip::Body, 1.05, true);
    assert_eq!(guide(&h), Some(3.0));
    h.edit(E::Drop);
    h.shows(text, (3.0, 6.0));
    // a hook moment's end,
    h.hold(text, Grip::End, 1.05, true);
    assert_eq!(guide(&h), Some(7.0));
    h.edit(E::Drop);
    h.shows(text, (3.0, 7.0));
    // the playhead,
    h.hold(blur, Grip::Start, -2.45, true);
    assert_eq!(guide(&h), Some(0.5));
    h.edit(E::Drop);
    h.shows(blur, (0.5, 8.0));
    // and the end of the video.
    h.hold(blur, Grip::End, 1.95, true);
    assert_eq!(guide(&h), Some(10.0));
    h.edit(E::Drop);
    // Further away, or with snapping off, it goes to the nearest frame.
    h.hold(text, Grip::Start, 0.9, true);
    assert_eq!(guide(&h), None);
    h.edit(E::Drop);
    h.shows(text, (3.9, 7.0));
    h.hold(moment, Grip::End, 0.95, false);
    assert_eq!(guide(&h), None);
    h.edit(E::Drop);
    let (from, to) = h.span(moment);
    assert!(from == 6.0 && (to - 7.95).abs() < FRAME);
}

#[test]
fn a_clips_edge_snaps_too() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _) = laid_out(&dir);
    let at = |t: f64, snap| h.controller.snapped(t, 10.0, 0.01, snap);
    assert_eq!(at(9.45, true), 9.5);
    assert!((at(9.45, false) - 9.4333333).abs() < 0.04);
    // It isn't held where it was.
    assert!(at(9.95, true) < 10.0);
}

#[test]
fn moments_dragged_to_the_start_are_played_first() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [.., a, b]) = laid_out(&dir);
    let intro = |h: &Harness| -> Vec<Id> { h.timeline_now().intro().map(|m| m.id).collect() };
    let (Timed::Moment(first), Timed::Moment(second)) = (a, b) else {
        unreachable!()
    };
    h.hold(b, Grip::Body, -8.0, true);
    h.edit(E::Drop);
    assert_eq!(intro(&h), [second]);
    let status = |h: &Harness| h.controller.state.edit.status.clone();
    assert_eq!(status(&h), "Hook: 1 moment, 1.5 s, played before the video");
    // Before the other, though it is shorter.
    h.hold(a, Grip::Body, -6.0, true);
    h.edit(E::Drop);
    assert_eq!(intro(&h), [first, second]);
    // Longer in the hook: what plays is longer.
    h.hold(a, Grip::End, 0.5, false);
    h.edit(E::Drop);
    h.shows(a, (6.0, 7.5));
    assert_eq!(
        status(&h),
        "Hook: 2 moments, 3.0 s, played before the video"
    );
    h.player();
    h.edit(E::PlayHook);
    assert!(h.player().contains(&"seek 6000".to_owned()));
    h.position(6_000);
    h.position(7_400);
    assert_eq!(h.controller.state.edit.hook_playing, Some(0));
    h.position(7_500);
    assert_eq!(h.controller.state.edit.hook_playing, Some(1));
    assert!(h.player().contains(&"seek 8000".to_owned()));
    h.edit(E::TogglePlay);
    // Dragged away it waits under its part, and further on takes another.
    h.hold(a, Grip::Body, 5.0, false);
    h.edit(E::Drop);
    assert_eq!(intro(&h), [second]);
    h.shows(a, (6.0, 7.5));
    assert!(status(&h).starts_with("Back under its part"));
    h.hold(a, Grip::Body, -1.0, false);
    h.edit(E::Drop);
    h.shows(a, (5.0, 6.5));
    assert!(status(&h).starts_with("Picked for the hook"));
}

#[test]
fn anything_else_done_lets_go_of_what_is_dragged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, [text, ..]) = laid_out(&dir);
    let undos = h.undos();
    // Zooming and the volume leave it in the hand.
    h.hold(text, Grip::Body, 1.0, false);
    h.edit(E::Zoom(4.0));
    h.edit(E::SetVolume(0.5));
    assert!(h.controller.state.edit.drag.is_some());
    // Another item added is a step of its own, after the drag.
    h.edit(E::AddBlur);
    assert!(h.controller.state.edit.drag.is_none());
    h.shows(text, (3.0, 6.0));
    assert_eq!(h.undos(), undos + 2);
    h.edit(E::Undo);
    h.shows(text, (3.0, 6.0));
    // A file read meanwhile, too; nothing of either is lost.
    h.edit(E::AddLayers(vec![video_file(&dir, "logo.png")]));
    h.hold(text, Grip::Body, 1.0, false);
    h.imported();
    h.edit(E::Drop);
    h.shows(text, (4.0, 7.0));
    assert_eq!(h.timeline_now().layers.len(), 2);
    // So does leaving the page.
    h.hold(text, Grip::Body, -1.0, false);
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert!(h.controller.state.edit.drag.is_none());
    h.shows(text, (3.0, 6.0));
}

#[test]
fn a_box_being_typed_in_can_be_dragged() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::AddText);
    let id = h.timeline_now().texts[0].id;
    h.hold(Timed::Text(id), Grip::Body, 1.0, false);
    h.edit(E::Drop);
    assert_eq!(h.controller.state.edit.typing, Some(id));
    h.edit(E::TypeText(id, "Late".into()));
    h.edit(E::StopTyping);
    let text = h.timeline_now().texts[0].clone();
    assert_eq!((text.text.as_str(), text.start), ("Late", 1.0));
    // Dragging something else ends the typing, as a click does.
    h.edit(E::AddBlur);
    let blur = h.timeline_now().blurs[0].id;
    h.edit(E::StartTyping(id));
    h.edit(E::Grab(Timed::Blur(blur), Grip::Body, 0.0));
    assert_eq!(h.controller.state.edit.typing, None);
}

#[test]
fn a_dragged_time_is_saved_and_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = cliptera(&dir.path().join("data"));
    h.edit(E::AddFiles(vec![video_file(&dir, "a.mp4")]));
    h.imported();
    h.edit(E::Seek(1.0));
    h.edit(E::AddBlur);
    let blur = Timed::Blur(h.timeline_now().blurs[0].id);
    let file = dir.path().join("work.cliptera");
    h.controller
        .dispatch(Action::Project(P::SaveAs(file.clone())));
    h.pump_until(|s| !s.project.saving);
    assert!(!h.controller.state.project.unsaved);

    // Not while it is dragged, nor when it is put back.
    h.hold(blur, Grip::Start, 0.5, false);
    assert!(!h.controller.state.project.unsaved);
    h.edit(E::CancelDrag);
    assert!(!h.controller.state.project.unsaved);
    h.hold(blur, Grip::Start, 0.5, false);
    h.edit(E::Drop);
    assert!(h.controller.state.project.unsaved);
    // Saved with the mouse still down, as it is then.
    h.hold(blur, Grip::End, 1.0, false);
    h.controller.dispatch(Action::Project(P::Save));
    h.pump_until(|s| !s.project.saving);
    let saved = h.timeline_now();
    h.shows(blur, (1.5, 7.0));

    let mut again = cliptera(&dir.path().join("other"));
    again.controller.dispatch(Action::Project(P::Open(file)));
    again.pump_until(|s| !s.project.opening);
    assert_eq!(again.timeline_now().blurs[0].start, saved.blurs[0].start);
    assert_eq!(again.timeline_now().blurs[0].end, saved.blurs[0].end);
}
