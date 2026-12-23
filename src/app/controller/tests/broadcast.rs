//! Clip on a live stream, through the controller.

use super::*;
use crate::domain::{Anchor, BroadcastInfo, Past};
use crate::services::source::BroadcastClipRequest;

const LINK: &str = "https://www.twitch.tv/a";

fn s(seconds: f64) -> Timecode {
    Timecode::from_secs_f64(seconds).unwrap()
}

struct Live {
    h: Harness,
    player: FakePlayer,
    clips: Arc<std::sync::Mutex<Vec<BroadcastClipRequest>>>,
    _dir: tempfile::TempDir,
}

impl Live {
    /// Clip with a live stream that plays. `kept`: its site keeps it from
    /// there to 3600 s; the player's clock is 5000 s ahead.
    fn new(kept: Option<f64>) -> Self {
        let mut backend = FakeBackend::returning(Ok(sample_info()));
        backend.broadcast = kept.map(|first| BroadcastInfo {
            id: 7,
            first: s(first),
            end: s(3600.0),
            live: Anchor {
                player: s(8590.0),
                broadcast: s(3590.0),
            },
        });
        let clips = backend.broadcast_clips.clone();
        let player = FakePlayer::default();
        let mut h = Harness::build(
            vec!["ffprobe"],
            Ok(bare_media("ignored", 20_000)),
            Box::new(MemorySettingsStore::new()),
            Arc::new(backend),
            Ok(Box::new(player.clone())),
            Arc::new(FakeRenderBackend::finishing(PathBuf::from("out.mp4"))),
        );
        let dir = tempfile::tempdir().unwrap();
        h.controller.state.settings.output.directory = Some(dir.path().to_path_buf());
        for tool in &mut h.controller.state.tools {
            tool.availability = crate::services::tools::ToolAvailability::Available {
                path: "/bin/true".into(),
                source: crate::services::tools::ToolSource::SystemPath,
                version: "1".into(),
            };
        }
        let source = live_source(LINK);
        h.controller.state.remote = RemoteStatus::Ready(Box::new(source.clone()));
        h.controller.follow_broadcast(&source);
        assert_eq!(h.controller.state.broadcast.past, Past::Looking);
        h.pump_until(|state| state.broadcast.past != Past::Looking);
        let mut live = Self {
            h,
            player,
            clips,
            _dir: dir,
        };
        live.h.controller.state.playback.status = PlaybackStatus::Playing;
        live.plays(8605.0, 8500.0, 8610.0);
        live.said();
        live
    }

    /// The player is at `position` and keeps `from..to`.
    fn plays(&mut self, position: f64, from: f64, to: f64) {
        let kept = vec![TimeRange::new(s(from), s(to)).unwrap()];
        for event in [
            PlaybackEvent::CacheRanges(kept),
            PlaybackEvent::Position(s(position)),
        ] {
            self.h
                .controller
                .dispatch(Action::Service(ServiceEvent::Playback(event)));
        }
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.player.0.borrow_mut())
    }

    fn act(&mut self, action: Action) {
        self.h.controller.dispatch(action);
    }

    fn part(&self) -> (Option<Timecode>, Option<Timecode>) {
        let broadcast = &self.state().broadcast;
        (broadcast.start, broadcast.end)
    }

    fn state(&self) -> &AppState {
        &self.h.controller.state
    }

    fn shown(&self) -> Option<Timecode> {
        self.state().broadcast.shown(&self.state().playback)
    }

    fn notice(&self) -> Option<&str> {
        self.state().selection_notice.as_deref()
    }

    /// Waits for an earlier part to be loaded.
    fn earlier(&mut self) {
        self.h.pump_until(|state| state.broadcast.earlier.is_some());
        // What the live one still told comes first, and means nothing.
        let wanted = self.shown();
        self.plays(8611.0, 8500.0, 8615.0);
        assert_eq!(self.shown(), wanted);
        std::thread::sleep(Duration::from_millis(160));
    }
}

#[test]
fn a_live_streams_times_count_from_its_start() {
    let mut live = Live::new(Some(0.0));
    assert_eq!(live.shown(), Some(s(3605.0)));
    live.act(Action::MarkSelectionStart);
    live.plays(8609.25, 8500.0, 8612.0);
    live.act(Action::MarkSelectionEnd);
    assert_eq!(live.part(), (Some(s(3605.0)), Some(s(3609.25))));

    // A start after the end begins another part, which goes on with the stream.
    live.plays(8620.0, 8500.0, 8622.0);
    live.act(Action::MarkSelectionStart);
    assert_eq!(live.part(), (Some(s(3620.0)), None));
    live.plays(8630.5, 8500.0, 8632.0);
    let range = live.state().broadcast.range(&live.state().playback);
    assert_eq!(range.unwrap().end(), s(3630.5));

    // An end before the start is refused.
    live.plays(8601.0, 8500.0, 8632.0);
    live.act(Action::MarkSelectionEnd);
    assert_eq!(live.part(), (Some(s(3620.0)), None));
    assert_eq!(live.notice(), Some("The end has to come after the start"));
}

#[test]
fn a_moment_before_the_link_was_opened_is_shown_and_saved() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::TypeSelectionStart("2:03.250".into()));
    assert_eq!(live.part().0, Some(s(123.25)));
    // The frame there, not what is live.
    assert_eq!(live.shown(), Some(s(123.25)));
    live.earlier();
    assert!(live.said().contains(&"seek 13250".to_owned()));
    assert_eq!(live.state().playback.status, PlaybackStatus::Paused);
    live.plays(13.25, 10.0, 40.0);
    assert_eq!(live.shown(), Some(s(123.25)));
    assert_eq!(live.state().broadcast.going_to, None);

    // What is kept around it is not loaded again.
    live.act(Action::TypeSelectionEnd("2:20.5".into()));
    assert_eq!(live.part().1, Some(s(140.5)));
    assert_eq!(live.said(), ["seek 30500", "pause"]);
    live.plays(30.5, 10.0, 40.0);
    live.act(Action::NudgeSelectionEnd(-0.1));
    assert_eq!(live.part().1, Some(s(140.4)));
    live.act(Action::NudgeSelectionStart(0.1));
    assert_eq!(live.part().0, Some(s(123.35)));
    live.plays(13.35, 10.0, 40.0);
    live.said();

    // Played to its end and no further.
    live.act(Action::PlaySelection);
    assert_eq!(live.said(), ["seek 13350", "play"]);
    assert_eq!(live.state().play_until, Some(s(30.4)));

    live.act(Action::StartClip);
    assert!(live.state().saving_live());
    live.h
        .pump_until(|state| matches!(state.live_clip, LiveClipState::Saved { .. }));
    let clips = live.clips.lock().unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].range, TimeRange::new(s(123.35), s(140.4)).unwrap());
    assert!(!clips[0].vertical);
}

#[test]
fn a_part_played_from_afar_is_not_stopped_by_the_live_position() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::TypeSelectionStart("2:03".into()));
    live.act(Action::TypeSelectionEnd("2:06".into()));
    live.act(Action::PlaySelection);
    live.earlier();
    assert_eq!(live.state().play_until, Some(s(16.0)));
    live.plays(13.1, 10.0, 40.0);
    live.said();
    live.plays(16.05, 10.0, 40.0);
    assert_eq!(live.said(), ["pause"]);
}

#[test]
fn typed_times_that_cannot_be_are_refused_with_the_reason() {
    let mut live = Live::new(Some(600.0));
    live.act(Action::StartClip);
    assert_eq!(live.notice(), Some("Choose where the clip starts first"));
    live.act(Action::TypeSelectionStart("soon".into()));
    assert_eq!(
        live.notice(),
        Some("Type a time of the broadcast, for example 1:02:03.250")
    );
    live.act(Action::TypeSelectionStart("9:59".into()));
    assert!(live.notice().unwrap().starts_with("Only 00:10:00.000 to "));
    live.act(Action::TypeSelectionStart("11:00".into()));
    assert_eq!((live.notice(), live.part().0), (None, Some(s(660.0))));
    live.act(Action::TypeSelectionEnd("10:30".into()));
    assert_eq!(live.notice(), Some("The end has to come after the start"));
    assert_eq!(live.part().1, None);
    // Emptied, there is none.
    live.act(Action::TypeSelectionStart("".into()));
    assert_eq!(live.part(), (None, None));
    assert!(live.clips.lock().unwrap().is_empty());
}

#[test]
fn the_track_and_the_keys_reach_the_whole_broadcast_and_back_to_live() {
    let mut live = Live::new(Some(0.0));
    // 3605 s are there by now.
    live.act(Action::SeekFraction(0.5));
    assert_eq!(live.shown(), Some(s(1802.5)));
    live.earlier();
    // It plays on from there, as it did.
    assert!(live.said().ends_with(&["seek 12500".into(), "play".into()]));
    live.plays(12.5, 10.0, 60.0);
    live.act(Action::SeekBy(5.0));
    assert_eq!(live.said(), ["seek 17500", "play"]);
    assert_eq!(live.shown(), Some(s(1807.5)));
    // Pressed again before the player is there.
    live.act(Action::SeekBy(5.0));
    assert_eq!(live.said(), ["seek 22500", "play"]);
    assert_eq!(live.shown(), Some(s(1812.5)));
    live.plays(22.5, 10.0, 60.0);
    live.act(Action::SeekBy(-5.0));
    live.plays(17.5, 10.0, 60.0);
    live.act(Action::MarkSelectionStart);
    assert_eq!(live.part().0, Some(s(1807.5)));

    live.act(Action::GoToLive);
    assert_eq!(live.state().broadcast.earlier, None);
    // The part chosen stays, and nothing is looked up again.
    assert_eq!(live.part().0, Some(s(1807.5)));
    assert!(matches!(live.state().broadcast.past, Past::Whole(_)));
}

#[test]
fn more_minutes_than_the_player_kept_come_from_the_broadcast() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::ClipLast("10".into()));
    assert_eq!(live.notice(), None);
    live.h
        .pump_until(|state| matches!(state.live_clip, LiveClipState::Saved { .. }));
    let want = TimeRange::new(s(3005.0), s(3605.0)).unwrap();
    assert_eq!(live.clips.lock().unwrap()[0].range, want);
    // As much as the player has is copied from it, as before.
    live.said();
    live.act(Action::ClipLast("1".into()));
    let said = live.said();
    assert!(
        said.iter()
            .any(|c| c.starts_with("dump-cache 8545000 8605000 ")),
        "{said:?}"
    );
}

#[test]
fn where_a_site_keeps_nothing_the_stream_since_it_was_opened_is_cut() {
    let mut live = Live::new(None);
    assert_eq!(live.state().broadcast.past, Past::SinceOpened);
    let opened = live.shown().unwrap();
    live.act(Action::MarkSelectionStart);
    live.plays(8608.5, 8500.0, 8611.0);
    live.act(Action::MarkSelectionEnd);
    let (start, end) = live.part();
    assert_eq!(start, Some(opened));
    assert_eq!(end.unwrap().checked_sub(opened), Some(s(3.5)));
    live.said();
    live.act(Action::StartClip);
    assert!(live.state().saving_live());
    let said = live.said();
    assert!(
        said.iter()
            .any(|c| c.starts_with("dump-cache 8605000 8608500 ")),
        "{said:?}"
    );
    let saving = &live.state().live_clip;
    assert!(
        matches!(saving, LiveClipState::Saving { transform, .. }
            if *transform == LiveClipTransform::Exact),
        "{saving:?}"
    );
}

#[test]
fn the_broadcast_goes_with_its_link_and_stays_off_other_pages() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::MarkSelectionStart);
    live.act(Action::SetMode(AppMode::Studio));
    // Vertical has nothing open, and Clip's is there when it is shown again.
    live.act(Action::MarkSelectionStart);
    live.act(Action::SetMode(AppMode::Clip));
    assert!(matches!(live.state().broadcast.past, Past::Whole(_)));
    assert_eq!(live.part().0, Some(s(3605.0)));

    live.h.controller.state.remote =
        RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/b")));
    live.act(Action::DismissNotice);
    assert_eq!(live.state().broadcast, Default::default());
}

#[test]
fn an_earlier_part_that_fails_gives_way_to_the_live_stream() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::TypeSelectionStart("1:00".into()));
    live.earlier();
    live.act(Action::Service(ServiceEvent::Playback(
        PlaybackEvent::Failed("loading failed".into()),
    )));
    assert_eq!(live.state().broadcast.earlier, None);
    assert_eq!(live.part().0, Some(s(60.0)));
    assert!(live.state().notice.is_some());
}

#[test]
fn an_earlier_part_ready_after_its_page_was_left_is_not_played_elsewhere() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::TypeSelectionStart("1:00".into()));
    live.act(Action::SetMode(AppMode::Studio));
    live.said();
    std::thread::sleep(Duration::from_millis(50));
    for event in live.h.events.drain() {
        live.h.controller.dispatch(Action::Service(event));
    }
    assert!(!live.said().iter().any(|c| c.starts_with("load")));
    assert_eq!(live.state().broadcast.earlier, None);
    // Back on Clip it is live again, with the start chosen.
    live.act(Action::SetMode(AppMode::Clip));
    assert_eq!(live.part().0, Some(s(60.0)));
    assert_eq!(live.state().broadcast.going_to, None);
}

#[test]
fn a_press_on_the_track_shows_a_moment_and_a_dragged_edge_shows_its_own() {
    let mut live = Live::new(Some(0.0));
    live.act(Action::MarkSelectionStart);
    let part = live.part();
    live.act(Action::SeekFraction(0.5));
    assert!(live.state().broadcast.fetching);
    assert_eq!(live.shown(), Some(s(1802.5)));
    assert_eq!(live.part(), part);
    live.earlier();
    live.plays(12.5, 10.0, 60.0);
    assert!(!live.state().broadcast.fetching);

    // The stream grew since the handle was let go: the picture is still the
    // start's own.
    live.act(Action::SetSelectionStartFraction(0.502));
    let start = live.part().0.unwrap();
    live.act(Action::ShowSelectionStart);
    assert_eq!(live.shown(), Some(start));
    assert_eq!(live.state().playback.status, PlaybackStatus::Playing);
}

#[test]
fn going_to_live_shows_the_newest_kept_without_loading_the_stream_again() {
    let mut live = Live::new(Some(0.0));
    live.plays(8400.0, 8000.0, 8605.0);
    live.said();
    live.act(Action::GoToLive);
    assert_eq!(live.said(), ["seek 8602000", "play"]);
    assert_eq!(live.shown(), Some(s(3602.0)));
    live.plays(8602.0, 8000.0, 8606.0);
    // Already there, it only plays on.
    live.said();
    live.act(Action::GoToLive);
    assert!(!live.said().iter().any(|said| said.starts_with("seek")));

    // On the way to an earlier part, the live picture is still the player's.
    live.act(Action::SeekFraction(0.1));
    assert!(live.state().broadcast.fetching);
    live.said();
    live.act(Action::GoToLive);
    assert_eq!(live.said(), ["seek 8603000", "play"]);
    assert!(!live.state().broadcast.fetching);
    assert_eq!(live.state().broadcast.earlier, None);

    // What is kept ended minutes ago: the stream is loaded again.
    live.plays(8300.0, 8000.0, 8400.0);
    live.said();
    live.act(Action::GoToLive);
    assert!(!live.said().iter().any(|said| said.starts_with("seek")));
}
