//! Vertical's webcams without their background, through the controller.

use std::sync::atomic::Ordering;

use super::*;
use crate::services::cutout::tests::FakeCutout;
use crate::services::cutout::{CutoutEvent, CutoutService, Picture};

fn harness(cutout: FakeCutout) -> (Harness, Arc<FakeCutout>) {
    let mut h = Harness::new(vec![], Err(ProbeError::NoMediaStreams));
    let cutout = Arc::new(cutout);
    let (runtime, background, events) = background();
    h.controller
        .set_cutout(CutoutService::new(cutout.clone(), background));
    h.events = events;
    h._runtime = runtime;
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    (h, cutout)
}

fn switch(h: &mut Harness, on: bool) -> Update {
    h.controller
        .dispatch(Action::SetStudioCutOut { cam: 0, on })
}

fn picture() -> Picture {
    Picture {
        width: 2,
        height: 2,
        rgba: Arc::new(vec![255; 16]),
    }
}

#[test]
fn the_first_webcam_without_background_sets_it_up() {
    let (mut h, _) = harness(FakeCutout::default());
    assert!(!h.controller.can_look_at_people());
    assert_eq!(switch(&mut h, true), Update::Settings);
    let state = h.controller.state();
    assert!(state.settings.studio_layout.cuts_out());
    assert!(state.cutout.setup.is_some());
    assert!(state.unfinished().is_some(), "closing would stop it");

    assert_eq!(h.pump_one(), Update::Playback);
    let setup = h.controller.state().cutout.setup.clone().unwrap();
    assert!(setup.ends_with("— 50%"), "{setup}");
    assert_eq!(h.pump_one(), Update::Playback);
    let state = h.controller.state();
    assert!(state.cutout.ready && state.cutout.setup.is_none());
    assert!(h.controller.can_look_at_people());

    // Then the preview shows the person, until the background is back.
    h.controller.dispatch(Action::LookAtPeople(picture()));
    assert!(!h.controller.can_look_at_people(), "one at a time");
    assert_eq!(h.pump_one(), Update::Playback);
    let stills = &h.controller.state().cutout.stills;
    assert_eq!(stills.len(), 1);
    assert_eq!(stills[0].person, Some(picture()));
    switch(&mut h, false);
    assert!(h.controller.state().cutout.stills.is_empty());
    assert!(!h.controller.can_look_at_people());
}

#[test]
fn a_setup_that_fails_brings_the_backgrounds_back_and_says_why() {
    let (mut h, _) = harness(FakeCutout {
        offline: true,
        ..FakeCutout::default()
    });
    switch(&mut h, true);
    h.pump_one();
    h.pump_one();
    let state = h.controller.state();
    assert!(!state.settings.studio_layout.cuts_out());
    assert!(state.cutout.setup.is_none() && !state.cutout.ready);
    assert_eq!(state.notice.as_ref().unwrap().detail, "offline");
}

#[test]
fn switching_it_off_stops_the_setup() {
    let (mut h, _) = harness(FakeCutout::default());
    switch(&mut h, true);
    switch(&mut h, false);
    assert!(h.controller.state().cutout.setup.is_none());
    // What the stopped one still says means nothing.
    for late in [
        CutoutEvent::Progress {
            text: "Downloading".into(),
            fraction: None,
        },
        CutoutEvent::SetUp(Err("late".into())),
    ] {
        let late = Action::Service(ServiceEvent::Cutout(late));
        assert_eq!(h.controller.dispatch(late), Update::Nothing);
    }
    assert!(h.controller.state().notice.is_none());
}

#[test]
fn once_set_up_it_is_ready_at_once() {
    let cutout = FakeCutout::default();
    cutout.ready.store(true, Ordering::SeqCst);
    let (mut h, _) = harness(cutout);
    switch(&mut h, true);
    assert!(h.controller.state().cutout.setup.is_none());
    assert!(h.controller.can_look_at_people());
}

#[test]
fn a_part_in_edit_loses_its_background_too() {
    use crate::app::editor::EditAction as E;
    use crate::domain::StudioCrop;
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
    h.settle_tools(2);
    let edit = |h: &mut Harness, action| h.controller.dispatch(Action::Edit(action));
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    edit(&mut h, E::AddFiles(vec![video_file(&dir, "a.mp4")]));
    h.pump_until(|s| s.edit.importing.is_empty());
    // Its own events from here on.
    let (runtime, background, events) = background();
    let cutout = Arc::new(FakeCutout::default());
    h.controller
        .set_cutout(CutoutService::new(cutout, background));
    h.events = events;
    let _kept = std::mem::replace(&mut h._runtime, runtime);
    let crop = StudioCrop::new(0.1, 0.1, 0.3, 0.3);
    edit(&mut h, E::PickPart(false));
    edit(&mut h, E::CutPart(crop));
    edit(&mut h, E::SetCutOut(true));
    assert!(h.controller.state().cutout.setup.is_some());
    // Nothing is saved before it can be.
    edit(&mut h, E::SavePart);
    let state = h.controller.state();
    assert!(state.edit.failed && state.edit.export.is_none());
    edit(&mut h, E::Export);
    assert!(h.controller.state().edit.export.is_none());

    h.pump_until(|s| s.cutout.ready);
    assert_eq!(h.controller.people_in(), [crop]);
    assert!(h.controller.can_look_at_people());
    h.controller.dispatch(Action::LookAtPeople(picture()));
    h.pump_until(|s| !s.cutout.stills.is_empty());
    assert_eq!(h.controller.state().cutout.stills[0].crop, crop);

    // With its background again nothing is looked for; undo brings it back.
    edit(&mut h, E::SetCutOut(false));
    assert!(h.controller.people_in().is_empty());
    assert!(h.controller.state().cutout.stills.is_empty());
    edit(&mut h, E::Undo);
    assert_eq!(h.controller.people_in(), [crop]);
}
