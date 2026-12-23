//! Speaker View, through the controller, with two people found in every
//! video who speak for ten seconds each.

use super::*;
use crate::app::controller::director::DirectorParts;
use crate::app::director::{DirectorAction as D, DirectorState};
use crate::domain::director::{Change, Shape, Synced, View, Why};
use crate::services::director::tests::FakeDirector;
use crate::services::director::{DirectorService, DirectorUpdate, Stage};

struct Page {
    h: Harness,
    player: FakePlayer,
}

impl Page {
    fn new(fake: FakeDirector) -> Self {
        let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
        h.settle_tools(2);
        // Its own events from here on.
        let (runtime, background, events) = background();
        let player = FakePlayer::default();
        let preview = player.clone();
        h.controller.set_director(DirectorParts::new(
            DirectorService::new(Arc::new(fake), background),
            Box::new(move || Ok(Box::new(preview.clone()))),
        ));
        h.events = events;
        h._runtime = runtime;
        h.controller.dispatch(Action::SetMode(AppMode::Director));
        Self { h, player }
    }

    /// With its models installed.
    fn ready() -> Self {
        let fake = FakeDirector::default();
        fake.ready.store(true, std::sync::atomic::Ordering::SeqCst);
        Self::new(fake)
    }

    /// With these videos, analyzed.
    fn analyzed(videos: &[&str]) -> Self {
        let mut page = Self::ready();
        page.add(videos);
        page.act(D::Analyze);
        page.until(|d| !d.analyzing());
        assert!(!page.state().project.shots.is_empty());
        page
    }

    fn act(&mut self, action: D) -> Update {
        self.h.controller.dispatch(Action::Director(action))
    }

    fn change(&mut self, change: Change) -> Update {
        let going_on = false;
        self.act(D::Change { change, going_on })
    }

    fn state(&self) -> &DirectorState {
        &self.h.controller.state().director
    }

    fn until(&mut self, done: impl Fn(&DirectorState) -> bool) {
        while !done(self.state()) {
            self.h.pump_one();
        }
    }

    fn add(&mut self, videos: &[&str]) {
        let paths = videos
            .iter()
            .map(|name| PathBuf::from("/podcast").join(name));
        self.act(D::AddCameras(paths.collect()));
        self.until(|d| d.reading == 0);
    }

    fn played(&self) -> Vec<String> {
        self.player.0.borrow_mut().split_off(0)
    }

    fn shown(&self) -> Vec<(f64, View)> {
        let shots = self.state().project.shots.iter();
        shots.map(|s| (s.start, s.view.clone())).collect()
    }
}

#[test]
fn a_podcast_is_analyzed_directed_and_made_into_a_video() {
    let mut page = Page::ready();
    assert_eq!(page.act(D::Analyze), Update::Director);
    assert!(page.state().failed, "nothing to analyze yet");
    page.add(&["talk.mp4"]);
    assert_eq!(
        page.played(),
        [
            "mute false",
            "direct talk.mp4@0.00+20.00 | its own sound at 0.00"
        ]
    );
    assert!(!page.state().failed);

    page.act(D::Analyze);
    assert!(page.state().analyzing());
    assert!(
        page.h.controller.state().unfinished().is_some(),
        "closing would stop it"
    );
    page.until(|d| {
        d.stages
            .as_ref()
            .is_some_and(|s| s.contains_key(&Stage::Voices))
    });
    page.until(|d| !d.analyzing());
    let shown = page.shown();
    let who = |n: usize| shown[n].1.people().to_vec();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_ne!(who(0), who(1));
    assert!((shown[1].0 - 10.0).abs() < 0.6, "{shown:?}");

    page.act(D::Render);
    assert!(page.state().rendering.is_some());
    page.until(|d| d.rendering.is_none());
    let saved = page.state().saved.clone().expect("a video");
    assert_eq!(saved.parent().unwrap(), Path::new("/podcast"));
    assert!(page.h.controller.state().unfinished().is_none());
    page.act(D::Another);
    assert!(page.state().saved.is_none());
}

#[test]
fn pictures_of_shots_that_are_gone_are_not_kept_for_ever() {
    use crate::app::controller::director::thumb_key;
    use crate::services::playback::VideoFrame;
    let mut page = Page::analyzed(&["talk.mp4"]);
    let picture = Arc::new(VideoFrame {
        width: 1,
        height: 1,
        rgba: vec![0; 4],
    });
    let project = &page.state().project;
    let here = project.shots.iter();
    let here: Vec<_> = here
        .map(|shot| thumb_key(&project.cameras[shot.camera], shot.start, shot.end))
        .collect();
    let mut with = |others: i64| {
        let thumbs = &mut page.h.controller.state.director.thumbs;
        thumbs.clear();
        thumbs.extend((0..others).map(|n| ((99, n), picture.clone())));
        thumbs.extend(here.iter().map(|key| (*key, picture.clone())));
        page.act(D::Reset);
        page.state().thumbs.len()
    };
    assert_eq!(with(500), 500 + here.len(), "Undo brings them back");
    assert_eq!(with(5_000), here.len(), "only what the timeline shows");
}

#[test]
fn the_models_are_only_downloaded_when_they_are_needed() {
    let mut page = Page::new(FakeDirector::default());
    page.add(&["talk.mp4"]);
    assert!(!page.state().ready && page.state().setup.is_none());
    page.act(D::Analyze);
    assert!(page.state().setup.is_some() && !page.state().analyzing());
    // It goes on by itself.
    page.until(|d| !d.project.shots.is_empty());
    assert!(page.state().ready && page.state().setup.is_none());
}

#[test]
fn without_the_internet_nothing_is_installed_and_it_says_so() {
    let mut page = Page::new(FakeDirector {
        fails: true,
        ..Default::default()
    });
    page.add(&["talk.mp4"]);
    page.act(D::Analyze);
    page.until(|d| d.setup.is_none());
    let state = page.state();
    assert!(state.failed && !state.ready && !state.analyzing());
    assert_eq!(state.status, "offline");
}

#[test]
fn a_cancelled_analysis_says_nothing_more() {
    let fake = FakeDirector {
        slow: true,
        ..Default::default()
    };
    fake.ready.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut page = Page::new(fake);
    page.add(&["talk.mp4"]);
    page.act(D::Analyze);
    // Its cameras stay as they are meanwhile.
    let id = page.state().project.cameras[0].id;
    page.act(D::RemoveCamera(id));
    assert!(page.state().failed);
    assert_eq!(page.state().project.cameras.len(), 1);
    page.act(D::CancelAnalysis);
    assert!(!page.state().analyzing());
    assert_eq!(page.state().status, "Analysis cancelled");
    while let Some(event) = page.h.events.recv_timeout(Duration::from_millis(100)) {
        let update = page.h.controller.dispatch(Action::Service(event));
        assert_eq!(update, Update::Nothing);
    }
    assert!(page.state().stages.is_none());
    page.act(D::RemoveCamera(id));
    assert!(page.state().project.cameras.is_empty());
}

#[test]
fn cameras_share_one_sound_and_lost_ones_wait_for_the_user() {
    let fake = FakeDirector {
        unsure: true,
        ..Default::default()
    };
    fake.ready.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut page = Page::new(fake);
    page.add(&["left.mp4", "right.mp4"]);
    assert!(page.state().several);
    page.act(D::Analyze);
    page.until(|d| !d.analyzing());
    assert!(page.state().failed, "it asks for help");
    assert_eq!(page.state().out_of_time(), 1);
    // A camera out of time isn't shown.
    assert!(page.state().project.shots.iter().all(|s| s.camera == 0));
    let second = page.state().project.cameras[1].id;
    page.act(D::SetStart(second, 100.0));
    assert!(page.state().failed, "it would never be seen");
    page.act(D::SetStart(second, 1.5));
    let camera = &page.state().project.cameras[1];
    assert_eq!((camera.synced, camera.clock.start), (Synced::ByHand, 1.5));
    assert_eq!(page.act(D::SetStart(second, 1.5)), Update::Nothing);
    assert_eq!(page.state().out_of_time(), 0);

    // The other one's picture, with the same sound.
    page.act(D::AllowEdits(true));
    let shot = page.state().project.shots[1].id;
    page.played();
    page.change(Change::Camera(shot, 1));
    let played = page.played();
    let start = page.state().project.shots[1].start;
    let cut = format!("right.mp4@{:.2}", start - 1.5);
    assert!(
        played[0].contains(&cut) && played[0].contains("| left.mp4"),
        "{played:?}"
    );

    // Someone has to be seen.
    let first = page.state().project.cameras[0].id;
    page.act(D::EnableCamera(second, false));
    page.act(D::EnableCamera(first, false));
    assert!(page.state().failed && page.state().project.cameras[0].enabled);
}

#[test]
fn only_allowed_edits_change_shots_and_none_is_lost() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    let decided = page.shown();
    let shot = page.state().project.shots[0].id;
    let whole = Change::View(shot, View::Whole);
    assert_eq!(page.change(whole.clone()), Update::Nothing);
    page.act(D::Split);
    assert_eq!(page.shown(), decided);
    page.act(D::AllowEdits(true));
    assert_eq!(page.change(whole), Update::Director);
    assert!(page.state().project.by_hand);
    assert_eq!(page.state().project.shots[0].why, Why::ByHand);
    page.act(D::Seek(4.0));
    page.act(D::Split);
    assert_eq!(page.shown().len(), 3);
    assert_eq!(
        page.state().selected,
        Some(page.state().project.shots[1].id)
    );

    // A setting no longer touches them.
    let edited = page.shown();
    let mut settings = page.h.controller.state().settings.director;
    settings.shape = Shape::Square;
    page.act(D::Configure(settings));
    assert_eq!(page.shown(), edited);

    page.act(D::Undo);
    page.act(D::Undo);
    assert_eq!(page.shown(), decided);
    page.act(D::Redo);
    page.act(D::Redo);
    assert_eq!(page.shown(), edited);
    page.act(D::Reset);
    assert_eq!(page.shown(), decided);
    assert!(!page.state().project.by_hand);
    page.act(D::Undo);
    assert_eq!(page.shown(), edited);

    // Nor does another analysis lose them.
    page.act(D::ByHand(true));
    page.act(D::Analyze);
    page.until(|d| !d.analyzing());
    assert_eq!(page.shown(), edited);
    assert!(
        !page.state().project.can_undo(),
        "what came before no longer fits"
    );
}

#[test]
fn a_name_and_the_exported_part_leave_the_shots_to_the_director() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    let person = page.state().project.cast().unwrap().speakers[0].id;
    page.change(Change::Name(person, "Sara".into()));
    assert_eq!(page.state().project.called(person).unwrap(), "Sara");
    page.act(D::Seek(5.0));
    page.act(D::Mark(true));
    page.act(D::Seek(5.2));
    page.act(D::Mark(false));
    assert!(page.state().failed, "nothing would be left");
    page.act(D::Seek(15.0));
    page.act(D::Mark(false));
    assert_eq!(page.state().project.range, Some((5.0, 15.0)));
    assert!(!page.state().project.by_hand);
}

#[test]
fn one_part_is_looked_at_again_and_the_rest_stays() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    page.act(D::LookAgain);
    assert!(page.state().failed, "which part?");
    let shots = page.state().project.shots.clone();
    page.act(D::Select(Some(shots[1].id)));
    page.act(D::LookAgain);
    assert!(page.state().analyzing());
    page.until(|d| !d.analyzing());
    // Nobody is found there this time.
    let after = &page.state().project.shots;
    assert_eq!(after[0], shots[0]);
    assert!(
        after.iter().skip(1).any(|s| s.view == View::Whole),
        "{after:?}"
    );
}

#[test]
fn the_preview_plays_on_without_its_picture_on_other_pages() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    page.played();
    page.act(D::TogglePlay);
    assert_eq!(page.played(), ["play"]);
    let at = |seconds: u64| {
        let at = Timecode::from_millis(seconds * 1000);
        Action::Service(ServiceEvent::DirectorPlayback(PlaybackEvent::Position(at)))
    };
    page.act(D::Seek(3.0));
    // Where it was before the jump is old news.
    assert_eq!(page.h.controller.dispatch(at(0)), Update::Nothing);
    assert_eq!(page.h.controller.dispatch(at(3)), Update::Nothing);
    assert_eq!(page.h.controller.dispatch(at(4)), Update::DirectorPosition);
    assert_eq!(page.state().position, 4.0);
    page.h
        .controller
        .dispatch(Action::SetMode(AppMode::Download));
    assert!(page.state().playing);
    let cameras = page.state().project.cameras.len();
    page.h
        .controller
        .dispatch(Action::SetMode(AppMode::Director));
    assert_eq!(page.state().project.cameras.len(), cameras);
    let ended = PlaybackEvent::EndReached(true);
    let ended = Action::Service(ServiceEvent::DirectorPlayback(ended));
    page.h.controller.dispatch(ended);
    assert!(!page.state().playing);
    assert_eq!(page.state().position, 20.0);
}

#[test]
fn files_that_cannot_be_used_are_named() {
    let mut page = Page::ready();
    page.add(&["broken.mp4"]);
    assert!(page.state().failed && page.state().project.cameras.is_empty());
    assert!(
        page.state().status.starts_with("broken.mp4"),
        "{}",
        page.state().status
    );
    page.add(&["talk.mp4"]);
    assert!(!page.state().failed);
    // With one camera another video takes its place; with several it's added.
    page.add(&["other.mp4"]);
    assert_eq!(page.state().project.cameras.len(), 1);
    page.act(D::SetSeveral(true));
    page.add(&["third.mp4", "third.mp4"]);
    assert_eq!(page.state().project.cameras.len(), 2);
    let drop = Action::OpenDroppedFiles(vec!["/podcast/notes.txt".into()]);
    page.h.controller.dispatch(drop);
    assert!(page.state().failed);
    let drop = Action::OpenDroppedFiles(vec!["/podcast/fourth.mp4".into()]);
    page.h.controller.dispatch(drop);
    page.until(|d| d.reading == 0);
    assert_eq!(page.state().project.cameras.len(), 3);
    page.act(D::Clear);
    assert!(page.state().project.cameras.is_empty() && page.state().several);
}

#[test]
fn what_another_page_works_on_is_not_the_directors() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    let edit = page.h.controller.state().edit.revision;
    assert!(matches!(
        page.h.controller.state().media,
        MediaStatus::Empty
    ));
    page.act(D::AllowEdits(true));
    page.act(D::Split);
    assert_eq!(page.h.controller.state().edit.revision, edit);
    page.h.controller.dispatch(Action::SetMode(AppMode::Auto));
    assert!(matches!(
        page.h.controller.state().media,
        MediaStatus::Empty
    ));
    assert!(!page.state().project.shots.is_empty());
}

#[test]
fn a_failed_video_says_why() {
    let fake = FakeDirector::default();
    fake.ready.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut page = Page::new(fake);
    page.add(&["talk.mp4"]);
    page.act(D::Analyze);
    page.until(|d| !d.analyzing());
    page.act(D::SetOutputName("a/b".into()));
    page.act(D::Render);
    assert!(page.state().failed && page.state().rendering.is_none());
    page.act(D::SetOutputName("my reel".into()));
    page.act(D::Render);
    page.act(D::CancelRender);
    assert_eq!(page.state().status, "Cancelled. Nothing was saved");
    // What the cancelled one still says means nothing.
    let saved = |u: &DirectorUpdate| matches!(u, DirectorUpdate::Rendered(_));
    while let Some(event) = page.h.events.recv_timeout(Duration::from_millis(100)) {
        let ServiceEvent::Director(director) = &event else {
            continue;
        };
        let late = saved(&director.update);
        let update = page.h.controller.dispatch(Action::Service(event));
        assert!(!late || update == Update::Nothing);
    }
    assert!(page.state().saved.is_none());
}

/// With several cameras the preview is told where to cut; after a reset these
/// are other places.
#[test]
fn a_reset_is_seen_in_the_preview_at_once() {
    let mut page = Page::analyzed(&["left.mp4", "right.mp4"]);
    page.act(D::AllowEdits(true));
    let decided = page.shown();
    let shot = page.state().project.shots[0].id;
    let other = 1 - page.state().project.shots[0].camera;
    page.change(Change::Camera(shot, other));
    page.played();
    page.act(D::Reset);
    assert_eq!(page.shown(), decided);
    let played = page.played();
    assert!(
        played.iter().any(|p| p.starts_with("direct ")),
        "{played:?}"
    );
}

/// Each step of it would open every camera's video again.
#[test]
fn the_preview_follows_a_drag_once_it_rests() {
    let mut page = Page::analyzed(&["left.mp4", "right.mp4"]);
    page.act(D::AllowEdits(true));
    let shot = page.state().project.shots[0].clone();
    page.change(Change::Camera(shot.id, 1 - shot.camera));
    let edge = page.state().project.shots[1].id;
    page.played();
    let mut drag = |to: f64, going_on: bool| {
        let change = Change::Start(edge, to);
        assert_eq!(
            page.act(D::Change { change, going_on }),
            Update::Director,
            "{to}"
        );
        assert_eq!(page.state().project.shots[1].start, to);
        page.played().len()
    };
    assert_eq!(drag(9.0, false), 1);
    for step in 1..20 {
        assert_eq!(drag(9.0 - f64::from(step) * 0.25, true), 0);
    }
    let mut played = Vec::new();
    while played.is_empty() {
        page.h.pump_one();
        played = page.played();
    }
    assert_eq!(played.len(), 1, "{played:?}");
    assert!(played[0].contains("4.25"), "{played:?}");
}

#[test]
fn back_to_automatic_decides_again() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    let decided = page.shown();
    page.act(D::AllowEdits(true));
    let shot = page.state().project.shots[0].id;
    page.change(Change::View(shot, View::Whole));
    assert!(page.state().project.by_hand);
    page.act(D::ByHand(false));
    assert_eq!(page.shown(), decided);
    assert!(!page.state().project.by_hand);
    page.act(D::Undo);
    assert_eq!(page.state().project.shots[0].view, View::Whole);
}

/// Whose face it is can be said without allowing edits of the shots, and the
/// director then decides again; shots made by hand stay.
#[test]
fn a_face_is_given_to_someone_else() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    let speakers = |page: &Page| {
        let cast = page.state().project.cast().unwrap();
        let of = |s: &crate::domain::director::Speaker| (s.id, s.faces[0].track);
        cast.speakers.iter().map(of).collect::<Vec<_>>()
    };
    let [(_, track), (second, _)] = speakers(&page)[..] else {
        panic!("{:?}", speakers(&page));
    };
    let give = Change::Face {
        camera: 0,
        track,
        at: 1.0,
        speaker: Some(second),
    };
    assert_eq!(page.change(give), Update::Director);
    let owner = |page: &Page| {
        let cast = page.state().project.cast().unwrap();
        cast.owner(0, track).map(|(id, _)| id)
    };
    assert_eq!(owner(&page), Some(second));
    assert!(!page.state().project.by_hand);
    page.act(D::Undo);
    assert_ne!(owner(&page), Some(second));
}

#[test]
fn the_uncertain_parts_are_gone_through_one_after_the_other() {
    let mut page = Page::analyzed(&["talk.mp4"]);
    page.act(D::NextDoubt);
    assert!(page.state().selected.is_none(), "everything is sure here");
    assert!(!page.state().failed && !page.state().status.is_empty());
    // Nobody is found in the second half when it is looked at again.
    let second = page.state().project.shots[1].id;
    page.act(D::Select(Some(second)));
    page.act(D::LookAgain);
    page.until(|d| !d.analyzing());
    let doubt = *page.state().project.doubts().next().expect("a doubt");
    page.act(D::Seek(0.0));
    page.act(D::NextDoubt);
    let at = page.state().position;
    assert!(doubt.start <= at && at < doubt.end, "{at} in {doubt:?}");
    let selected = page.state().selected.expect("its shot");
    let shot = page.state().project.shot(selected).unwrap();
    assert!(shot.start <= at && at < shot.end);
}
