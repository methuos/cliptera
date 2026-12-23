//! Each page's own player: left playing, a page's video goes on with its
//! sound only, and is back where it is without being loaded again.

use super::*;

type Commands = Rc<RefCell<Vec<String>>>;

/// The commands of each player made for a page, in the order they were made.
fn more_players(h: &mut Harness) -> Rc<RefCell<Vec<Commands>>> {
    let made = Rc::new(RefCell::new(Vec::new()));
    let list = made.clone();
    h.controller.set_player_factory(Box::new(move || {
        let player = FakePlayer::default();
        list.borrow_mut().push(player.0.clone());
        Ok(Box::new(player) as Box<dyn PlaybackBackend>)
    }));
    made
}

/// Clip with a.mkv open and playing, in a player that can be watched.
fn playing_on_clip(dir: &tempfile::TempDir) -> (Harness, Commands) {
    let player = FakePlayer::default();
    let commands = player.0.clone();
    let mut h = Harness::with_player(Ok(bare_media("a.mkv", 20_000)), player);
    h.settle_tools(1);
    open_with_player(&mut h, dir, "a.mkv");
    h.controller.dispatch(Action::TogglePlay);
    h.controller.state.playback.status = PlaybackStatus::Playing;
    h.controller.state.playback.position = Timecode::from_millis(7_000);
    commands.borrow_mut().clear();
    (h, commands)
}

#[test]
fn a_page_left_playing_plays_on_unseen_and_is_back_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, clip) = playing_on_clip(&dir);
    let made = more_players(&mut h);

    // Vertical has nothing open: it gets a player of its own, and Clip's video
    // goes on, sound only, without its picture being decoded.
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    assert_eq!(*clip.borrow(), ["quiet true", "hide picture"]);
    assert_eq!(made.borrow().len(), 1);
    assert!(!h.controller.state.playback.has_media());

    // Back on Clip: the same video, not loaded again, still playing where
    // it was, at the volume of now.
    h.controller.state.playback.volume = 0.5;
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(
        *clip.borrow(),
        [
            "quiet true",
            "hide picture",
            "quiet false",
            "picture",
            "volume 0.5",
            "mute false"
        ]
    );
    let playback = &h.controller.state.playback;
    assert_eq!(playback.status, PlaybackStatus::Playing);
    assert_eq!(playback.position, Timecode::from_millis(7_000));
    assert_eq!(playback.volume, 0.5);
    assert!(h.controller.state.loaded_media().is_some());

    // The player Vertical had is used again, not another one made.
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(made.borrow().len(), 1);
}

#[test]
fn a_picture_that_came_as_its_page_was_left_is_not_shown_on_another() {
    use crate::services::playback::VideoFrame;
    let dir = tempfile::tempdir().unwrap();
    let (mut h, _) = playing_on_clip(&dir);
    more_players(&mut h);
    let latest = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = latest.clone();
    h.controller
        .set_frame_sink(Box::new(move |frame| *sink.lock().unwrap() = Some(frame)));
    let picture = VideoFrame {
        width: 1,
        height: 1,
        rgba: vec![9; 4],
    };

    // It was handed over, but the window had no time to show it yet.
    *latest.lock().unwrap() = Some(picture.clone());
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    assert!(latest.lock().unwrap().take().unwrap().is_nothing());
    // Nothing is open on Vertical, whatever comes.
    assert!(!h.controller.player_picture_came());

    // Settings shows no video, and Clip's is back with its picture.
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    latest.lock().unwrap().take();
    assert!(h.controller.player_picture_came());
    *latest.lock().unwrap() = Some(picture.clone());
    h.controller.dispatch(Action::SetMode(AppMode::Settings));
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(latest.lock().unwrap().take(), Some(picture));

    // Closed, a late one stays hidden too.
    h.controller.dispatch(Action::ClearSource);
    assert!(!h.controller.player_picture_came());
}

#[test]
fn what_plays_on_another_page_stops_when_something_else_plays() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, clip) = playing_on_clip(&dir);
    let made = more_players(&mut h);
    h.controller.dispatch(Action::SetMode(AppMode::Auto));
    let file = video_file(&dir, "b.mkv");
    h.controller.dispatch(Action::OpenMedia(file));
    h.pump_one();
    h.pump_one();
    let auto = made.borrow()[0].clone();
    assert_eq!(*auto.borrow(), ["load b.mkv"]);
    clip.borrow_mut().clear();

    // Never two sounds at once.
    h.controller.dispatch(Action::TogglePlay);
    assert_eq!(*clip.borrow(), ["pause"]);
    assert_eq!(*auto.borrow(), ["load b.mkv", "play"]);

    // Paused only for that, Clip's video plays on where it was when Clip
    // is back, and that of Cuts & Subtitles is paused.
    h.controller.state.playback.status = PlaybackStatus::Playing;
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(h.controller.state.playback.status, PlaybackStatus::Playing);
    assert_eq!(
        h.controller.state.playback.position,
        Timecode::from_millis(7_000)
    );
    assert_eq!(clip.borrow().last().map(String::as_str), Some("play"));
    assert_eq!(auto.borrow().last().map(String::as_str), Some("pause"));
    h.controller.dispatch(Action::SetMode(AppMode::Auto));
    assert_eq!(h.controller.state.playback.status, PlaybackStatus::Playing);
    assert_eq!(auto.borrow().last().map(String::as_str), Some("play"));
}

#[test]
fn a_video_paused_by_hand_stays_paused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, clip) = playing_on_clip(&dir);
    more_players(&mut h);
    h.controller.dispatch(Action::TogglePlay);
    h.controller.state.playback.status = PlaybackStatus::Paused;
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(h.controller.state.playback.status, PlaybackStatus::Paused);
    assert!(!clip.borrow().iter().any(|c| c == "play"));
}

#[test]
fn edit_playing_stops_the_video_playing_behind_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, clip) = playing_on_clip(&dir);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert_eq!(*clip.borrow(), ["hide picture"]);
    h.controller.pause_for_edit();
    assert_eq!(*clip.borrow(), ["hide picture", "pause"]);
    // It plays on when Clip is back.
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(*clip.borrow(), ["hide picture", "pause", "picture", "play"]);
    assert_eq!(h.controller.state.playback.status, PlaybackStatus::Playing);
}

#[test]
fn closing_cliptera_lets_go_of_every_player() {
    // Clip's video playing on behind Vertical; then Vertical's player kept spare
    // while Clip's plays behind Settings.
    for pages in [
        &[AppMode::Studio][..],
        &[AppMode::Studio, AppMode::Clip, AppMode::Settings],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut h, clip) = playing_on_clip(&dir);
        let made = more_players(&mut h);
        for page in pages {
            h.controller.dispatch(Action::SetMode(*page));
        }
        let held = |commands: &Commands| Rc::strong_count(commands) > 1;
        assert!(held(&clip) && held(&made.borrow()[0]), "{pages:?}");
        h.controller.shutdown();
        // None goes on: not Clip's, still playing unseen, nor Vertical's.
        assert!(!held(&clip), "{pages:?}: Clip's player is kept");
        assert!(!held(&made.borrow()[0]), "{pages:?}: Vertical's is kept");
    }
}

#[test]
fn without_a_second_player_the_video_is_unloaded_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, clip) = playing_on_clip(&dir);
    h.controller.dispatch(Action::SetMode(AppMode::Studio));
    assert_eq!(*clip.borrow(), ["stop"]);
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(*clip.borrow(), ["stop", "load a.mkv", "seek 7000"]);
}

#[test]
fn record_plays_the_stream_only_when_asked_to() {
    let player = FakePlayer::default();
    let commands = player.0.clone();
    let mut h = Harness::with_player(Ok(bare_media("ignored", 20_000)), player);
    h.settle_tools(1);
    h.controller.dispatch(Action::SetMode(AppMode::Record));
    h.controller.state.remote = RemoteStatus::Ready(Box::new(live_source("https://kick.com/a")));
    h.controller.dispatch(Action::SetMode(AppMode::Download));
    h.controller.dispatch(Action::SetMode(AppMode::Record));
    assert!(!commands.borrow().iter().any(|c| c.starts_with("load-url")));

    assert_eq!(
        h.controller.dispatch(Action::SetWatch(true)),
        Update::Settings
    );
    assert!(h.controller.state.settings.download.watch);
    assert!(commands
        .borrow()
        .iter()
        .any(|c| c == "load-url https://kick.com/a"));
    assert!(h.controller.state.playback.has_media());

    commands.borrow_mut().clear();
    h.controller.dispatch(Action::SetWatch(false));
    assert_eq!(*commands.borrow(), ["stop"]);
    assert!(!h.controller.state.playback.has_media());

    // A finished video isn't played on Record.
    h.controller.dispatch(Action::SetWatch(true));
    h.controller.dispatch(Action::SetWatch(false));
    commands.borrow_mut().clear();
    h.controller.state.remote = RemoteStatus::Ready(Box::new(RemoteMediaSource::new(
        crate::domain::source::SourceUrl::parse("https://youtu.be/abc").unwrap(),
        sample_info(),
    )));
    h.controller.dispatch(Action::SetWatch(true));
    assert!(commands.borrow().is_empty());
}
