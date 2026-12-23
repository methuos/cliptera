//! Looking along the Clip Range: pictures for a video on this computer, the
//! preview following what is dragged, and one seek where it is let go.

use super::*;
use crate::domain::media::tests::with_picture;
use crate::services::playback::{CopySource, SmallVideo, Version, VideoFrame};
use crate::services::source::SourceRequestId;
use crate::services::thumbnails::tests::{factory, frame, net, Told};
use crate::services::thumbnails::{Footage, SmallCopy, Thumbnail};

struct Bench {
    h: Harness,
    player: FakePlayer,
    told: Told,
    dir: tempfile::TempDir,
}

/// Clip with a.mkv open: 20 s, so a place every 40 ms and near is 0.5 s.
fn bench() -> Bench {
    let player = FakePlayer::default();
    let media = with_picture(bare_media("ignored", 20_000), 25);
    let mut h = Harness::with_player(Ok(media), player.clone());
    let told = Told::default();
    h.controller.set_thumbnails(factory(&told));
    h.settle_tools(1);
    let dir = tempfile::tempdir().unwrap();
    open_with_player(&mut h, &dir, "a.mkv");
    player.0.borrow_mut().clear();
    Bench {
        h,
        player,
        told,
        dir,
    }
}

fn shade(picture: &Option<std::sync::Arc<VideoFrame>>) -> Option<u8> {
    picture.as_ref().map(|picture| picture.rgba[0])
}

impl Bench {
    fn look(&mut self, fraction: f32, dragging: bool) {
        let update = self
            .h
            .controller
            .dispatch(Action::LookAt { fraction, dragging });
        assert_eq!(update, Update::Look, "nothing else is drawn again");
    }
    fn came(&mut self, ticket: u64, millis: u64, shade: u8) {
        let answer = Thumbnail {
            ticket,
            at: Timecode::from_millis(millis),
            frame: Some(frame(shade)),
        };
        let event = Action::Service(ServiceEvent::Thumbnail(answer));
        assert_eq!(self.h.controller.dispatch(event), Update::Look);
    }
    fn state(&self) -> &AppState {
        self.h.controller.state()
    }
    fn player_was_told(&self) -> Vec<String> {
        std::mem::take(&mut *self.player.0.borrow_mut())
    }
}

#[test]
fn the_pointer_shows_the_picture_there_and_the_player_stays() {
    let mut b = bench();
    let selection = b.state().selection;
    b.look(0.5, false);
    assert!(b.state().look.active);
    assert_eq!(shade(&b.state().look.picture), None);
    assert_eq!(b.told.take(), ["card true", "open a.mkv", "key 10000 #1"]);
    b.came(1, 9_800, 1);
    assert_eq!(shade(&b.state().look.picture), Some(1));
    b.came(2, 10_000, 2);
    assert_eq!(shade(&b.state().look.picture), Some(2));

    // Only looked at: no seek, no other clip, the preview as it is.
    assert!(b.player_was_told().is_empty());
    assert_eq!(b.state().selection, selection);
    assert_eq!(b.state().playback.position, Timecode::ZERO);
    assert_eq!(shade(&b.state().look.preview), None);
    assert!(b.h.controller.player_picture_came());

    b.h.controller.dispatch(Action::LookAway);
    assert!(!b.state().look.active);
    assert_eq!(shade(&b.state().look.picture), None);
    // One that comes when nobody looks shows nothing.
    b.look(0.9, false);
    b.h.controller.dispatch(Action::LookAway);
    b.came(3, 18_000, 3);
    assert!(!b.state().look.active);
    assert_eq!(shade(&b.state().look.picture), None);
}

#[test]
fn a_press_moves_the_mark_at_once_and_a_known_picture_stands_in() {
    let mut b = bench();
    b.look(0.5, false);
    b.came(1, 10_000, 1);
    // Pressed before the very frame is there: nothing wrong is shown for it.
    let c = &mut b.h.controller;
    assert_eq!(c.dispatch(Action::SeekFraction(0.5)), Update::Playback);
    assert_eq!(c.state().playback.position, Timecode::from_millis(10_000));
    assert_eq!(b.player_was_told(), ["seek 10000"]);
    b.came(3, 9_800, 3);
    assert_eq!(shade(&b.state().look.preview), None);
    assert!(b.h.controller.player_picture_came());
    assert_eq!(b.state().look.going_to, None);

    // Pressed where the pointer has rested: there at once, until the player's
    // larger one of the same frame comes.
    b.look(0.6, false);
    b.came(4, 11_800, 4);
    b.came(5, 12_000, 5);
    assert_eq!(shade(&b.state().look.preview), None, "only over the track");
    b.h.controller.dispatch(Action::SeekFraction(0.6));
    assert_eq!(shade(&b.state().look.preview), Some(5));
    assert!(b.h.controller.player_picture_came());
    assert_eq!(shade(&b.state().look.preview), None);
    // One that comes after it never covers it.
    b.look(0.9, false);
    b.came(6, 18_000, 6);
    assert_eq!(shade(&b.state().look.preview), None);

    b.h.controller.dispatch(Action::SeekFraction(0.5));
    // I takes where the mark is, though the player hasn't told yet.
    b.h.controller.dispatch(Action::MarkSelectionStart);
    let range = b.state().selection.unwrap();
    assert_eq!(range.start(), Timecode::from_millis(10_000));
}

#[test]
fn dragging_a_handle_shows_where_it_is_and_seeks_once() {
    let mut b = bench();
    b.look(0.25, false);
    b.came(1, 5_000, 1);
    b.came(2, 5_000, 2);
    for step in 0..=50 {
        let fraction = 0.25 + 0.005 * step as f32;
        let c = &mut b.h.controller;
        c.dispatch(Action::SetSelectionStartFraction(fraction));
        b.look(fraction, true);
        // The player is still elsewhere: its pictures aren't shown.
        assert!(!b.h.controller.player_picture_came());
    }
    assert!(b.player_was_told().is_empty(), "nothing queues up");
    // Of the fifty places two were asked for: the next one, and the first too
    // far from it, which ended it.
    let asked = b.told.take();
    assert_eq!(asked[4..], ["frame 5120 #3", "key 5720 #4"], "{asked:?}");
    // Until there is one of here the last one stays.
    assert_eq!(shade(&b.state().look.picture), None);
    assert_eq!(shade(&b.state().look.preview), Some(2));
    // The one that was ended comes after all, and then the other, of a place
    // passed long ago: neither is shown, and where it is now is asked for.
    b.came(3, 5_120, 3);
    b.came(4, 5_000, 4);
    assert_eq!(shade(&b.state().look.preview), Some(2));
    assert_eq!(b.told.take(), ["key 10000 #5"]);
    b.came(5, 9_900, 5);
    assert_eq!(shade(&b.state().look.preview), Some(5));
    b.came(6, 10_000, 6);
    assert_eq!(shade(&b.state().look.preview), Some(6));

    let c = &mut b.h.controller;
    assert_eq!(c.dispatch(Action::ShowSelectionStart), Update::Playback);
    assert_eq!(b.player_was_told(), ["seek 10000"]);
    let state = b.state();
    assert_eq!(
        state.selection.unwrap().start(),
        Timecode::from_millis(10_000)
    );
    assert_eq!(state.playback.position, Timecode::from_millis(10_000));
    assert!(!state.look.dragging);
    assert_eq!(shade(&state.look.preview), Some(6), "until the player's");
    assert!(b.h.controller.player_picture_came());
}

#[test]
fn a_drag_given_up_gives_the_preview_back() {
    let mut b = bench();
    b.look(0.5, true);
    b.came(1, 10_000, 1);
    assert_eq!(shade(&b.state().look.preview), Some(1));
    b.h.controller.dispatch(Action::LookAway);
    assert_eq!(b.player_was_told(), ["picture"]);
    assert_eq!(shade(&b.state().look.preview), None);
    assert!(b.h.controller.player_picture_came());
}

#[test]
fn another_video_or_page_starts_without_the_pictures_of_the_one_before() {
    let mut b = bench();
    b.look(0.5, false);
    b.told.take();
    let dir = tempfile::tempdir().unwrap();
    open_with_player(&mut b.h, &dir, "b.mkv");
    assert!(!b.state().look.active);
    // Of the first video, too late.
    b.came(1, 10_000, 1);
    assert_eq!(shade(&b.state().look.picture), None);
    b.look(0.5, false);
    assert_eq!(shade(&b.state().look.picture), None);
    let told = b.told.take();
    assert!(told.contains(&"open b.mkv".to_owned()), "{told:?}");
    b.came(2, 10_000, 2);
    assert_eq!(shade(&b.state().look.picture), Some(2));

    // Vertical has nothing open.
    b.h.controller.dispatch(Action::SetMode(AppMode::Studio));
    assert!(!b.state().look.active);
    b.look(0.5, false);
    assert!(!b.state().look.active);
    // Closed: nothing to look at either.
    b.h.controller.dispatch(Action::SetMode(AppMode::Clip));
    b.h.controller.dispatch(Action::ClearSource);
    b.look(0.5, false);
    assert!(!b.state().look.active);
    drop(b.dir);
}

#[test]
fn sound_alone_and_places_outside_have_no_picture() {
    let mut b = bench();
    for fraction in [-3.0, 1.0, 7.0] {
        b.look(fraction, false);
        assert!(b.state().look.active);
    }
    for fraction in [f32::NAN, f32::INFINITY] {
        b.look(fraction, false);
    }
    // Before the start is the start, where the preview stands; past the end
    // is the end.
    assert_eq!(b.told.take(), ["card true", "open a.mkv", "key 20000 #1"]);

    let player = FakePlayer::default();
    let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
    let told = Told::default();
    h.controller.set_thumbnails(factory(&told));
    h.settle_tools(1);
    open_with_player(&mut h, &b.dir, "sound.mkv");
    h.controller.dispatch(Action::LookAt {
        fraction: 0.5,
        dragging: false,
    });
    assert!(!h.controller.state().look.active);
    assert!(told.take().is_empty());
}

#[test]
fn where_the_preview_stands_its_own_picture_is_shown() {
    let mut b = bench();
    b.look(0.5, false);
    b.came(1, 9_800, 1);
    // Pressed there while the exact one is on its way: the player goes first.
    b.told.take();
    b.h.controller.dispatch(Action::SeekFraction(0.5));
    assert_eq!(b.told.take(), ["key 10000 #3"]);
    assert!(!b.state().look.here, "not until its picture is there");
    b.came(3, 9_800, 1);
    assert_eq!(shade(&b.state().look.picture), Some(1));
    assert!(b.h.controller.player_picture_came());
    // It is: nothing more is decoded for the small one.
    assert!(b.state().look.here && b.state().look.active);
    assert_eq!(b.told.take(), [] as [String; 0]);
    b.look(0.5, false);
    // The player tells its frame's own time, a little later.
    let told = |millis| {
        Action::Service(ServiceEvent::Playback(PlaybackEvent::Position(
            Timecode::from_millis(millis),
        )))
    };
    b.h.controller.dispatch(told(10_013));
    assert!(b.state().look.here);
    assert_eq!(b.told.take(), [] as [String; 0]);

    // Elsewhere there is one to take, and back there is none.
    b.look(0.52, false);
    assert!(!b.state().look.here);
    assert_eq!(b.told.take(), ["frame 10400 #4"]);
    b.look(0.5, false);
    assert!(b.state().look.here);
    assert_eq!(shade(&b.state().look.picture), None);

    // It plays: the preview leaves the place the pointer rests on.
    let playing = PlaybackEvent::Paused(false);
    b.h.controller
        .dispatch(Action::Service(ServiceEvent::Playback(playing)));
    assert!(b.state().look.active && !b.state().look.here);
    assert_eq!(shade(&b.state().look.picture), Some(1));
}

const PAGE: &str = "https://www.youtube.com/watch?v=abc";

fn page() -> SourceUrl {
    SourceUrl::parse(PAGE).unwrap()
}

/// Clip with an online video of 100 s that plays: a place every 0.1 s, near is
/// 2.5 s. Its small version is read from "net" until there is a copy.
fn online(live: bool) -> Bench {
    let mut b = bench();
    b.h.controller.dispatch(Action::ClearSource);
    let mut info = sample_info();
    info.duration = Some(Timecode::from_millis(100_000));
    info.frame_rate = Some(25.0);
    if live {
        info.live_status = crate::domain::source::LiveStatus::IsLive;
    }
    let c = &mut b.h.controller;
    c.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(page(), info)));
    c.state.playback.duration = Some(Timecode::from_millis(100_000));
    c.state.playback.status = PlaybackStatus::Playing;
    c.keep_small(&page(), (!live).then(|| small(None)));
    b.told.take();
    b.player_was_told();
    b
}

fn small(format: Option<&str>) -> SmallVideo {
    SmallVideo {
        online: Some(net()),
        copied_from: format.map(|format| CopySource {
            whole: Some(Version {
                info: Default::default(),
                format: format.into(),
            }),
            pieces: None,
        }),
    }
}

/// The small copy of the video at `url` is there; returns its file.
fn copy_came(b: &mut Bench, url: SourceUrl) -> PathBuf {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("small.mp4");
    std::fs::write(&path, "small").unwrap();
    let result = Ok(std::sync::Arc::new(SmallCopy::new(
        Footage::File(path.clone()),
        folder.into(),
    )));
    b.h.controller
        .dispatch(Action::Service(ServiceEvent::Source(
            SourceEvent::SmallCopied { url, result },
        )));
    path
}

#[test]
fn an_online_video_has_its_pictures_too_and_sooner_from_its_copy() {
    let mut b = online(false);
    b.look(0.5, false);
    assert!(b.state().look.active);
    let told = b.told.take();
    assert_eq!(told[1..], ["open net", "key 50000 #1"], "{told:?}");
    // The copy is there first: where the pointer rests is taken from it.
    copy_came(&mut b, page());
    assert_eq!(b.told.take(), ["open small.mp4", "key 50000 #2"]);
    b.came(1, 48_000, 9);
    assert_eq!(shade(&b.state().look.picture), None);
    b.came(2, 48_000, 2);
    b.came(3, 50_000, 3);
    assert_eq!(shade(&b.state().look.picture), Some(3));
    assert!(b.player_was_told().is_empty(), "only looked at");
    assert_eq!(b.state().playback.status, PlaybackStatus::Playing);
}

#[test]
fn dragged_along_an_online_video_the_preview_follows_and_never_freezes() {
    let mut b = online(false);
    copy_came(&mut b, page());
    b.look(0.2, true);
    b.told.take();
    b.came(1, 20_000, 1);
    assert_eq!(shade(&b.state().look.preview), Some(1));
    for step in 0..=30 {
        b.look(0.2 + 0.01 * step as f32, true);
        assert!(!b.h.controller.player_picture_came(), "it is elsewhere");
    }
    assert!(b.player_was_told().is_empty(), "nothing queues up");
    b.told.take();

    // Let go at half of it: the mark is there at once, the player is sent
    // once, and the small picture of there is taken before any other.
    let c = &mut b.h.controller;
    assert_eq!(c.dispatch(Action::SeekFraction(0.5)), Update::Playback);
    assert_eq!(b.state().playback.position, Timecode::from_millis(50_000));
    assert_eq!(b.player_was_told(), ["seek 50000"]);
    let told = b.told.take();
    let [asked] = told.as_slice() else {
        panic!("{told:?}")
    };
    let ticket = asked.strip_prefix("frame 50000 #").unwrap();
    // Until it comes, the last one of the drag stays: never an empty preview.
    assert_eq!(shade(&b.state().look.preview), Some(1));
    b.came(ticket.parse().unwrap(), 50_000, 7);
    assert_eq!(shade(&b.state().look.preview), Some(7));
    // Seconds later the player is there.
    assert!(b.h.controller.player_picture_came());
    assert_eq!(b.state().look.going_to, None);
    assert_eq!(shade(&b.state().look.preview), None);

    // Pressed where it was before: known, so there at once.
    b.h.controller.dispatch(Action::SeekFraction(0.5));
    assert_eq!(shade(&b.state().look.preview), Some(7));
}

#[test]
fn a_copy_that_comes_while_the_player_is_on_its_way_stands_in() {
    let mut b = online(false);
    b.h.controller.dispatch(Action::SeekFraction(0.3));
    let told = b.told.take();
    assert_eq!(told[1..], ["open net", "key 30000 #1"], "{told:?}");
    assert_eq!(shade(&b.state().look.preview), None);
    copy_came(&mut b, page());
    assert_eq!(b.told.take(), ["open small.mp4", "frame 30000 #2"]);
    b.came(2, 30_000, 2);
    assert_eq!(shade(&b.state().look.preview), Some(2));
}

#[test]
fn a_live_stream_is_left_as_it_is() {
    let mut b = online(true);
    b.look(0.5, false);
    b.look(0.4, true);
    let look = &b.state().look;
    assert!(!look.active && !look.dragging && look.preview.is_none());
    assert!(b.told.take().is_empty(), "nothing is read for it");
    let c = &mut b.h.controller;
    // On Clip it has a range of its own; on Vertical the player is sent there.
    c.dispatch(Action::SeekFraction(0.5));
    assert_eq!(c.state().look.going_to, None);
    c.state.mode = AppMode::Studio;
    c.state.source_page = AppMode::Studio;
    let seconds = |n: u64| Timecode::from_millis(n * 1000);
    c.state.playback.position = seconds(90);
    c.state.playback.cache_ranges = vec![TimeRange::new(seconds(0), seconds(90)).unwrap()];
    assert_eq!(c.dispatch(Action::SeekFraction(0.5)), Update::Nothing);
    assert_eq!(b.player_was_told(), ["seek 45000"]);
    // Its mark is where the player tells.
    assert_eq!(b.state().playback.position, Timecode::from_millis(90_000));
    assert_eq!(b.state().look.going_to, None);
    assert!(b.h.controller.player_picture_came());
}

#[test]
fn one_copy_is_made_of_a_video_and_goes_with_it() {
    let backend = FakeBackend::returning(Ok(sample_info()));
    let copies = backend.copies.clone();
    let mut h = Harness::with_backend(
        vec!["ffmpeg", "ffprobe", "yt-dlp"],
        Ok(bare_media("ignored", 1_000)),
        std::sync::Arc::new(backend),
    );
    h.settle_tools(3);
    let c = &mut h.controller;
    c.set_thumbnails(factory(&Told::default()));
    c.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(page(), sample_info())));
    c.keep_small(&page(), Some(small(Some("133"))));
    h.pump_one();
    assert_eq!(*copies.lock().unwrap(), ["133"]);
    let file = |c: &AppController| {
        let copy = c.small[0].copy.as_ref().expect("the copy").footage();
        let Footage::File(path) = copy else {
            panic!("{copy:?}")
        };
        path
    };
    let path = file(&h.controller);
    assert!(path.exists());

    // Opened again, as for another quality: the copy is as good as before.
    let c = &mut h.controller;
    c.keep_small(&page(), Some(small(Some("133"))));
    assert_eq!(copies.lock().unwrap().len(), 1);
    // Another page is shown: the video is still open on Clip.
    c.dispatch(Action::SetMode(AppMode::Studio));
    assert!(path.exists());
    c.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(file(c), path);
    c.dispatch(Action::ClearSource);
    assert!(c.small.is_empty());
    assert!(!path.exists(), "it goes with its video");

    // One that comes after its video was closed goes at once, too.
    let mut b = online(false);
    b.h.controller.dispatch(Action::ClearSource);
    let late = copy_came(&mut b, page());
    assert!(!late.exists());
}

#[test]
fn the_copy_of_a_video_goes_whatever_takes_its_place() {
    // The same link looked up again, as for newer details, keeps its copy.
    let mut b = online(false);
    let copy = copy_came(&mut b, page());
    let looked_up = |url| RemoteStatus::Validating {
        request: SourceRequestId::from_raw(1),
        url,
    };
    b.h.controller.state.remote = looked_up(page());
    b.h.controller.dispatch(Action::LookAway);
    assert!(copy.exists());
    // Another link doesn't, even if nothing is found there.
    let other = SourceUrl::parse("https://www.youtube.com/watch?v=other").unwrap();
    b.h.controller.state.remote = looked_up(other);
    b.h.controller.dispatch(Action::LookAway);
    assert!(!copy.exists());

    let mut b = online(false);
    let copy = copy_came(&mut b, page());
    let file = video_file(&b.dir, "b.mkv");
    b.h.controller.dispatch(Action::OpenMedia(file));
    assert!(b.h.controller.small.is_empty());
    assert!(!copy.exists(), "a file was opened instead");
}

fn told(event: PlaybackEvent) -> Action {
    Action::Service(ServiceEvent::Playback(event))
}

fn seconds(n: u64) -> Timecode {
    Timecode::from_millis(n * 1000)
}

#[test]
fn a_video_its_site_stops_giving_is_looked_up_again_and_goes_on() {
    let mut b = online(false);
    let chosen = TimeRange::new(seconds(20), seconds(70)).unwrap();
    let c = &mut b.h.controller;
    c.state.selection = Some(chosen);
    c.dispatch(told(PlaybackEvent::Position(seconds(1))));
    // Sent to 60 s, which the site refuses: mpv says that it has ended.
    c.dispatch(Action::SeekTo(seconds(60)));
    b.player_was_told();
    let c = &mut b.h.controller;
    c.dispatch(told(PlaybackEvent::Position(seconds(100))));
    assert_eq!(
        c.dispatch(told(PlaybackEvent::EndReached(true))),
        Update::Source
    );
    let state = c.state();
    assert_eq!(state.playback.position, seconds(60));
    assert_eq!(state.selection, Some(chosen), "nothing chosen is lost");
    assert_eq!(state.preview_error, None);
    let did = b.player_was_told();
    assert!(did.iter().any(|line| line.contains(PAGE)), "{did:?}");
    assert_eq!(did.last().unwrap(), "seek 60000");

    // Refused there again: it is said, and trying again is up to the user.
    let c = &mut b.h.controller;
    c.dispatch(told(PlaybackEvent::Position(seconds(100))));
    c.dispatch(told(PlaybackEvent::EndReached(true)));
    assert_eq!(
        c.state().preview_error.as_deref(),
        Some("the video couldn't be loaded")
    );
}

#[test]
fn a_video_that_ends_has_ended() {
    // At its end, played there or sent there.
    let mut b = online(false);
    let c = &mut b.h.controller;
    c.dispatch(Action::SeekTo(seconds(97)));
    for at in [98, 99, 100] {
        c.dispatch(told(PlaybackEvent::Position(seconds(at))));
    }
    c.dispatch(told(PlaybackEvent::EndReached(true)));
    assert_eq!(c.state().playback.status, PlaybackStatus::Ended);
    c.dispatch(Action::SeekFraction(1.0));
    c.dispatch(told(PlaybackEvent::EndReached(true)));
    assert_eq!(c.state().playback.status, PlaybackStatus::Ended);

    // Shorter than its site says: looked up once, in case it isn't, and then
    // that is its end.
    let mut b = online(false);
    b.h.controller.dispatch(Action::SeekTo(seconds(47)));
    for again in [false, true] {
        let c = &mut b.h.controller;
        for at in 48..=50 {
            c.dispatch(told(PlaybackEvent::EndReached(false)));
            c.dispatch(told(PlaybackEvent::Position(seconds(at))));
        }
        c.dispatch(told(PlaybackEvent::EndReached(true)));
        let ended = c.state().playback.status == PlaybackStatus::Ended;
        assert_eq!(ended, again);
        assert_eq!(c.state().preview_error, None);
        b.player_was_told();
    }

    // A live stream is followed elsewhere.
    let mut b = online(true);
    let c = &mut b.h.controller;
    c.dispatch(told(PlaybackEvent::Position(seconds(50))));
    c.dispatch(told(PlaybackEvent::EndReached(true)));
    assert!(b.player_was_told().iter().all(|line| !line.contains(PAGE)));
}

#[test]
fn links_refused_at_once_are_looked_up_once_more() {
    let mut b = online(false);
    let failed = || told(PlaybackEvent::Failed("loading failed".into()));
    let c = &mut b.h.controller;
    assert_eq!(c.dispatch(failed()), Update::Source);
    assert_eq!(c.state().preview_error, None);
    assert_eq!(c.state().playback.status, PlaybackStatus::Playing);
    let did = b.player_was_told();
    assert!(did.iter().any(|line| line.contains(PAGE)), "{did:?}");
    let c = &mut b.h.controller;
    c.dispatch(failed());
    assert!(c.state().preview_error.is_some(), "now it is said");

    // What can't be played isn't looked up again.
    let mut b = online(false);
    let c = &mut b.h.controller;
    c.dispatch(told(PlaybackEvent::Failed(
        "unrecognized file format".into(),
    )));
    assert!(c.state().preview_error.is_some());
}
