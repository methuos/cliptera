//! Edit, through the controller.

use super::*;
use crate::app::editor::{EditAction as E, EditParam, Picking, Selected};
use crate::domain::editor::{Aspect, Copied, Filter, Id, TextStyle, TEXT_SIZE};
use crate::domain::StudioCrop;
use crate::services::operation::Operation;

impl Harness {
    pub(super) fn edit(&mut self, action: E) -> Update {
        self.controller.dispatch(Action::Edit(action))
    }

    /// Feeds background events until `done`.
    pub(super) fn pump_until(&mut self, done: impl Fn(&AppState) -> bool) {
        while !done(&self.controller.state) {
            let event = self
                .events
                .recv_timeout(Duration::from_secs(5))
                .expect("background event");
            self.controller.dispatch(Action::Service(event));
        }
    }

    pub(super) fn imported(&mut self) {
        self.pump_until(|s| s.edit.importing.is_empty());
    }

    pub(super) fn player(&self) -> Vec<String> {
        std::mem::take(&mut *self.edit_player.0.borrow_mut())
    }

    pub(super) fn layer_player(&self) -> Vec<String> {
        std::mem::take(&mut *self.layer_player.0.borrow_mut())
    }

    fn at(&mut self, event: PlaybackEvent) -> Update {
        self.controller
            .dispatch(Action::Service(ServiceEvent::EditPlayback(event)))
    }

    pub(super) fn position(&mut self, millis: u64) -> Update {
        self.at(PlaybackEvent::Position(Timecode::from_millis(millis)))
    }
}

/// In Edit with one 10 s video on the timeline.
pub(super) fn editing(dir: &tempfile::TempDir) -> Harness {
    let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
    h.settle_tools(2);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    let file = video_file(dir, "a.mp4");
    h.edit(E::AddFiles(vec![file]));
    h.imported();
    assert_eq!(h.controller.state.edit.project.timeline.clips.len(), 1);
    h.player();
    h
}

#[test]
fn every_saved_video_moves_to_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
    let names = |h: &Harness| -> Vec<String> {
        let assets = &h.controller.state.edit.project.assets;
        assets.iter().map(|a| a.name.clone()).collect()
    };

    // A local clip.
    h.controller.state.render_state = RenderState::Running {
        job: JobId::new(1),
        output: PathBuf::from("clip.mp4"),
        progress: crate::domain::Progress::new(0.0),
    };
    h.controller.dispatch(Action::Service(ServiceEvent::Render(
        RenderEvent::Finished {
            job: JobId::new(1),
            output: dir.path().join("clip.mp4"),
        },
    )));
    h.imported();
    let notice = h.controller.state.notice.clone().unwrap();
    assert_eq!(
        (notice.title.as_str(), notice.detail.as_str()),
        ("Saved", "clip.mp4")
    );
    assert_eq!(notice.path, Some(dir.path().join("clip.mp4")));
    assert!(notice.in_edit);
    let edit = &h.controller.state.edit;
    assert_eq!(edit.unseen, 1);
    // The timeline was empty, so editing can start at once.
    assert_eq!(edit.project.timeline.clips.len(), 1);

    // An online clip.
    h.controller.remote_clip_job = Some(JobId::new(2));
    h.controller.dispatch(Action::Service(ServiceEvent::Source(
        SourceEvent::ClipFinished {
            job: JobId::new(2),
            result: Ok(dir.path().join("vod.mp4")),
        },
    )));
    // A recording and a download.
    h.controller.state.remote =
        RemoteStatus::Ready(Box::new(live_source("https://www.twitch.tv/a")));
    h.controller.dispatch(Action::StartRecording);
    h.controller.dispatch(Action::StopRecording);
    h.pump_until(|s| matches!(s.recording, RecordingState::Finished { .. }));
    type_into_box(&mut h, 0, "https://youtu.be/abc");
    h.pump_until(|s| {
        matches!(
            s.downloads.last().map(|d| &d.state),
            Some(DownloadState::Finished { .. })
        )
    });
    h.imported();
    assert_eq!(h.controller.state.edit.unseen, 4);
    let have = names(&h);
    assert_eq!(have.len(), 4, "{have:?}");
    assert!(have.contains(&"vod.mp4".into()) && have.contains(&"recording.mp4".into()));
    // Only the first was put on the timeline; nothing disturbs an edit.
    assert_eq!(h.controller.state.edit.project.timeline.clips.len(), 1);

    // A failed save adds nothing.
    h.controller.remote_clip_job = Some(JobId::new(3));
    h.controller.dispatch(Action::Service(ServiceEvent::Source(
        SourceEvent::ClipFinished {
            job: JobId::new(3),
            result: Err(SourceError::ToolUnavailable("no".into())),
        },
    )));
    assert_eq!(names(&h).len(), 4);

    // Opening Edit settles the count.
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert_eq!(h.controller.state.edit.unseen, 0);
}

#[test]
fn live_clips_and_auto_cuts_move_to_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = online_harness(FakeBackend::returning(Ok(sample_info())));
    let request = LiveClipRequest {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        input: dir.path().join("cache.mkv"),
        output: dir.path().join("live.mp4"),
        studio: None,
        vertical: true,
        expected: Timecode::from_millis(1_000),
        exact: false,
        cut: None,
    };
    h.controller.sources.process_live_clip(request);
    let mut operation = None;
    while operation.is_none() {
        match next_source_event(&mut h) {
            SourceEvent::LiveClipProcessed { operation: op, .. } => operation = Some(op),
            _ => continue,
        }
    }
    let operation = operation.unwrap();
    assert!(matches!(operation, Operation::Live(_)));
    h.controller.dispatch(Action::Service(ServiceEvent::Source(
        SourceEvent::LiveClipProcessed {
            operation,
            result: Ok(dir.path().join("live.mp4")),
        },
    )));
    h.imported();
    assert_eq!(h.controller.state.edit.project.assets[0].name, "live.mp4");

    let mut h = auto_harness(&dir);
    h.controller.dispatch(Action::StartAutoEdit);
    h.pump_until(|s| s.auto.task.is_none());
    h.imported();
    assert_eq!(
        h.controller.state.edit.project.assets[0].name,
        "stream_edited.mp4"
    );
}

#[test]
fn splitting_trimming_and_reordering_reload_the_preview_with_undo() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let cuts = |h: &Harness| -> Vec<(f64, f64)> {
        let clips = &h.controller.state.edit.project.timeline.clips;
        clips.iter().map(|c| (c.start, c.end)).collect()
    };
    h.edit(E::Seek(4.0));
    assert_eq!(h.player(), ["seek 4000"]);
    h.edit(E::Split);
    assert_eq!(cuts(&h), [(0.0, 4.0), (4.0, 10.0)]);
    let sent = h.player();
    let file = dir.path().join("a.mp4").display().to_string();
    assert_eq!(
        sent[0],
        format!("sequence {file}@0.00+4.00 {file}@4.00+6.00 from 4.00")
    );
    // The second half is selected: drop it, then bring it back.
    h.edit(E::Delete);
    assert_eq!(cuts(&h), [(0.0, 4.0)]);
    assert_eq!(h.controller.state.edit.selected, Selected::Nothing);
    h.edit(E::Undo);
    h.edit(E::Undo);
    assert_eq!(cuts(&h), [(0.0, 10.0)]);
    h.edit(E::Redo);
    assert_eq!(cuts(&h), [(0.0, 4.0), (4.0, 10.0)]);

    // Cut away what is before and after the playhead.
    h.edit(E::Seek(1.0));
    h.edit(E::TrimToPlayhead(true));
    assert_eq!(cuts(&h)[0], (1.0, 4.0));
    assert_eq!(h.controller.state.edit.position, 0.0);
    h.edit(E::Seek(5.0));
    h.edit(E::TrimToPlayhead(false));
    assert_eq!(cuts(&h), [(1.0, 4.0), (4.0, 6.0)]);
    let last = h.controller.state.edit.project.timeline.clips[1].id;
    h.edit(E::MoveClip(last, 0.0));
    assert_eq!(cuts(&h), [(4.0, 6.0), (1.0, 4.0)]);
    h.edit(E::Select(Selected::Clip(last)));
    h.edit(E::Nudge(true));
    h.edit(E::Duplicate);
    assert_eq!(cuts(&h), [(1.0, 4.0), (4.0, 6.0), (4.0, 6.0)]);

    // Nothing at the playhead to split: says so, changes nothing.
    h.edit(E::Seek(0.0));
    h.edit(E::Split);
    assert!(h.controller.state.edit.failed);
    assert_eq!(cuts(&h).len(), 3);
    // A change clears the message.
    h.edit(E::Delete);
    assert!(!h.controller.state.edit.failed);
    h.edit(E::ClearTimeline);
    assert!(cuts(&h).is_empty());
    h.edit(E::Undo);
    assert_eq!(cuts(&h).len(), 2);
}

#[test]
fn playing_follows_the_cuts_and_their_looks() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::Seek(4.0));
    h.edit(E::Split);
    h.edit(E::Set(EditParam::Speed, 2.0));
    h.edit(E::SetFilter(Filter::BlackWhite));
    h.edit(E::Set(EditParam::Volume, 0.5));
    assert_eq!(h.controller.state.edit.project.timeline.length(), 7.0);
    h.edit(E::Seek(0.0));
    h.position(0);
    h.player();
    h.edit(E::TogglePlay);
    assert_eq!(h.player(), ["play"]);
    assert!(h.controller.state.edit.playing);
    h.position(2_000);
    assert_eq!(h.controller.state.edit.position, 2.0);
    assert!(h.player().is_empty(), "nothing to change inside a clip");
    // Second 5 of the sequence is half a second into the faster clip.
    h.position(5_000);
    assert_eq!(h.controller.state.edit.position, 4.5);
    let sent = h.player();
    assert!(sent.iter().any(|c| c.contains("hue=s=0")), "{sent:?}");
    assert!(sent.contains(&"speed 2".to_owned()) && sent.contains(&"gain 0.50".to_owned()));
    // The end stops it; playing again starts over.
    h.at(PlaybackEvent::EndReached(true));
    assert!(!h.controller.state.edit.playing);
    assert_eq!(h.controller.state.edit.position, 7.0);
    h.player();
    h.edit(E::TogglePlay);
    let sent = h.player();
    assert!(
        sent.contains(&"seek 0".to_owned()) && sent.last().unwrap() == "play",
        "{sent:?}"
    );
    // Reports from before the jump don't move the playhead back.
    h.position(9_900);
    assert_eq!(h.controller.state.edit.position, 0.0);
    h.position(100);
    assert_eq!(h.controller.state.edit.position, 0.1);
    // Left, it plays on, sound only; back, its picture is too.
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert!(h.controller.state.edit.playing);
    assert_eq!(h.player(), ["hide picture"]);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert!(h.controller.state.edit.playing);
    assert_eq!(h.player().last().unwrap(), "picture");
    // Another page's video playing pauses it; it plays again when Edit is
    // back.
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    h.controller.pause_the_others();
    assert!(!h.controller.state.edit.playing);
    assert!(h.player().contains(&"pause".to_owned()));
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert!(h.controller.state.edit.playing);
    assert_eq!(h.player().last().unwrap(), "play");
}

#[test]
fn editing_leaves_the_open_source_and_a_live_stream_alone() {
    use crate::domain::source::{LiveStatus, SourceUrl};
    let dir = tempfile::tempdir().unwrap();
    let player = FakePlayer::default();
    let commands = player.0.clone();
    let mut h = Harness::with_player(Ok(bare_media("x.mp4", 20_000)), player);
    let mut info = sample_info();
    info.live_status = LiveStatus::IsLive;
    let source = RemoteMediaSource::new(
        SourceUrl::parse("https://www.twitch.tv/danucd").unwrap(),
        info,
    );
    h.controller.state.remote = RemoteStatus::Ready(Box::new(source));
    h.controller.state.playback.status = PlaybackStatus::Playing;
    // Its recent footage keeps coming in, its sound with it.
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert_eq!(
        commands.borrow_mut().split_off(0),
        ["hide picture, decoding"]
    );
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    assert_eq!(commands.borrow_mut().split_off(0), ["picture"]);
    assert!(matches!(h.controller.state.remote, RemoteStatus::Ready(_)));

    // A dropped file goes into the edit and doesn't replace the source, even
    // while something else is busy.
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    h.controller
        .state
        .downloads
        .push(running_download(9, "https://youtu.be/abc"));
    let file = video_file(&dir, "dropped.mp4");
    h.controller.dispatch(Action::OpenDroppedFiles(vec![
        file,
        dir.path().join("notes.txt"),
    ]));
    assert!(matches!(h.controller.state.remote, RemoteStatus::Ready(_)));
}

#[test]
fn a_text_box_is_typed_in_sized_and_styled_with_single_undo_steps() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let steps = h.controller.state.edit.undo.len();
    h.edit(E::AddText);
    let Selected::Text(id) = h.controller.state.edit.selected else {
        panic!("the new text is selected");
    };
    // Typed in at once, in its box on the picture, in a few lines.
    assert_eq!(h.controller.state.edit.typing, Some(id));
    for text in ["H", "Hi", "Hi\n there\u{7}"] {
        h.edit(E::TypeText(id, text.into()));
    }
    let text = |h: &Harness| h.controller.state.edit.project.text(id).cloned();
    assert_eq!(text(&h).unwrap().text, "Hi\n there");
    // Adding it and typing in it are one step.
    assert_eq!(h.controller.state.edit.undo.len(), steps + 1);
    // Its look, place and size change while it is typed in.
    h.edit(E::SetTextStyle(TextStyle::Box));
    h.edit(E::MoveText(id, 2.0, f64::NAN));
    h.edit(E::MoveText(id, 2.0, 0.25));
    h.edit(E::SizeText(id, 0.5, 0.5, f64::INFINITY));
    h.edit(E::SizeText(id, 0.4, 0.25, 9.0));
    h.edit(E::TimeText(id, 2.0, 1.0));
    h.edit(E::SetTextColor(99));
    assert_eq!(h.controller.state.edit.typing, Some(id));
    let shown = text(&h).unwrap();
    assert_eq!((shown.x, shown.y, shown.size), (0.4, 0.25, TEXT_SIZE.1));
    assert!(shown.end > shown.start && shown.start == 2.0);
    // Past the last colour: the last.
    assert_eq!(
        shown.color,
        *crate::domain::editor::TEXT_COLORS.last().unwrap()
    );
    // Anything else ends the typing; the text keys trim the selected text
    // to the playhead.
    h.edit(E::TimeText(id, 2.0, 8.0));
    h.edit(E::Seek(3.0));
    assert_eq!(h.controller.state.edit.typing, None);
    h.edit(E::TrimToPlayhead(true));
    h.edit(E::Seek(6.0));
    h.edit(E::TrimToPlayhead(false));
    let shown = text(&h).unwrap();
    assert_eq!((shown.start, shown.end), (3.0, 6.0));
    // Undone step by step, the typing with the adding.
    while h.controller.state.edit.undo.len() > steps + 1 {
        h.edit(E::Undo);
    }
    assert_eq!(text(&h).unwrap().text, "Hi\n there");
    h.edit(E::Undo);
    assert_eq!(text(&h), None);
    assert_eq!(h.controller.state.edit.selected, Selected::Nothing);
    assert_eq!(h.controller.state.edit.undo.len(), steps);
}

#[test]
fn a_text_box_left_empty_goes() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let steps = h.controller.state.edit.undo.len();
    let texts = |h: &Harness| h.controller.state.edit.project.timeline.texts.clone();
    // Added and left at once, or typed in and emptied: as if never added.
    h.edit(E::AddText);
    h.edit(E::StopTyping);
    assert!(texts(&h).is_empty());
    h.edit(E::AddText);
    let Selected::Text(id) = h.controller.state.edit.selected else {
        panic!("the new text is selected");
    };
    h.edit(E::TypeText(id, "a".into()));
    h.edit(E::TypeText(id, " ".into()));
    h.edit(E::Seek(1.0));
    assert!(texts(&h).is_empty());
    assert_eq!(h.controller.state.edit.undo.len(), steps);
    assert_eq!(h.controller.state.edit.selected, Selected::Nothing);

    // Typed in again later and emptied: undo brings its words back.
    h.edit(E::AddText);
    let Selected::Text(id) = h.controller.state.edit.selected else {
        panic!("the new text is selected");
    };
    h.edit(E::TypeText(id, "Sale".into()));
    h.edit(E::Select(Selected::Nothing));
    h.edit(E::StartTyping(id));
    assert_eq!(h.controller.state.edit.typing, Some(id));
    h.edit(E::TypeText(id, String::new()));
    h.edit(E::StopTyping);
    assert!(texts(&h).is_empty());
    h.edit(E::Undo);
    assert_eq!(texts(&h)[0].text, "Sale");
    assert_eq!(h.controller.state.edit.typing, None);
}

#[test]
fn a_blur_is_placed_sized_timed_copied_and_pasted() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::Seek(2.0));
    h.edit(E::AddBlur);
    let Selected::Blur(id) = h.controller.state.edit.selected else {
        panic!("the new blur is selected");
    };
    let blur = |h: &Harness, id| h.controller.state.edit.project.blur(id).cloned();
    let first = blur(&h, id).unwrap();
    assert_eq!(
        (first.start, first.end, first.x, first.y),
        (2.0, 7.0, 0.5, 0.5)
    );
    // Kept on the picture as it is moved and resized by its corners.
    h.edit(E::PlaceBlur(id, 0.1, 0.9, 0.5, f64::NAN));
    h.edit(E::PlaceBlur(id, 0.1, 0.9, 0.5, 2.0));
    let placed = blur(&h, id).unwrap();
    assert_eq!(
        (placed.x, placed.y, placed.width, placed.height),
        (0.25, 0.5, 0.5, 1.0)
    );
    h.edit(E::Set(EditParam::BlurStrength, 3.0));
    h.edit(E::TimeBlur(id, 1.0, 4.0));
    let timed = blur(&h, id).unwrap();
    assert_eq!((timed.strength, timed.start, timed.end), (1.0, 1.0, 4.0));

    // Pasted where it is wanted at the playhead, as large and as long.
    h.edit(E::Copy);
    h.edit(E::Seek(5.0));
    h.edit(E::Paste(Some((0.7, 0.3))));
    let Selected::Blur(copy) = h.controller.state.edit.selected else {
        panic!("the copy is selected");
    };
    assert_ne!(copy, id);
    let pasted = blur(&h, copy).unwrap();
    assert_eq!(
        (pasted.start, pasted.end, pasted.x, pasted.y),
        (5.0, 8.0, 0.7, 0.5)
    );
    assert_eq!(
        (pasted.width, pasted.height, pasted.strength),
        (0.5, 1.0, 1.0)
    );
    // Gone and back; exported after the hook like the texts.
    h.edit(E::Delete);
    assert!(blur(&h, copy).is_none());
    h.edit(E::Undo);
    assert!(blur(&h, copy).is_some());
    h.edit(E::TrimToPlayhead(true));
    assert_eq!(h.controller.state.edit.project.exported().blurs.len(), 2);
}

#[test]
fn a_text_is_copied_and_pasted_as_large_beside_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::AddText);
    let Selected::Text(id) = h.controller.state.edit.selected else {
        panic!("the new text is selected");
    };
    h.edit(E::TypeText(id, "Hello".into()));
    h.edit(E::SizeText(id, 0.3, 0.3, 0.2));
    // Typing ends first.
    h.edit(E::Copy);
    assert_eq!(h.controller.state.edit.typing, None);
    h.edit(E::Paste(None));
    let texts = &h.controller.state.edit.project.timeline.texts;
    assert_eq!(texts.len(), 2);
    let (a, b) = (&texts[0], &texts[1]);
    assert_eq!((b.text.as_str(), b.size, b.style), ("Hello", 0.2, a.style));
    assert!((b.x - 0.34).abs() < 1e-9 && (b.y - 0.34).abs() < 1e-9);
    assert_eq!(h.controller.state.edit.selected, Selected::Text(b.id));
}

#[test]
fn a_clip_is_cut_copied_and_pasted_after_the_selected_one_with_its_look() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let cuts = |h: &Harness| -> Vec<(f64, f64, f64)> {
        let clips = &h.controller.state.edit.project.timeline.clips;
        clips.iter().map(|c| (c.start, c.end, c.speed)).collect()
    };
    h.edit(E::Seek(4.0));
    h.edit(E::Split);
    let ids: Vec<_> = h
        .controller
        .state
        .edit
        .project
        .timeline
        .clips
        .iter()
        .map(|c| c.id)
        .collect();
    // The first, made twice as fast, copied and pasted after itself.
    h.edit(E::Select(Selected::Clip(ids[0])));
    h.edit(E::Set(EditParam::Speed, 2.0));
    h.edit(E::Copy);
    assert!(matches!(
        h.controller.state.edit.copied,
        Some(Copied::Clip(_))
    ));
    h.edit(E::Paste(None));
    assert_eq!(
        cuts(&h),
        [(0.0, 4.0, 2.0), (0.0, 4.0, 2.0), (4.0, 10.0, 1.0)]
    );
    let pasted = h.controller.state.edit.project.timeline.clips[1].id;
    assert!(!ids.contains(&pasted));
    assert_eq!(h.controller.state.edit.selected, Selected::Clip(pasted));
    // Cut: copied, then gone; pasted after the last, it is at the end.
    h.edit(E::Cut);
    assert_eq!(cuts(&h), [(0.0, 4.0, 2.0), (4.0, 10.0, 1.0)]);
    h.edit(E::Select(Selected::Clip(ids[1])));
    h.edit(E::Paste(None));
    assert_eq!(
        cuts(&h),
        [(0.0, 4.0, 2.0), (4.0, 10.0, 1.0), (0.0, 4.0, 2.0)]
    );
    // One step each for undo.
    h.edit(E::Undo);
    h.edit(E::Undo);
    assert_eq!(
        cuts(&h),
        [(0.0, 4.0, 2.0), (0.0, 4.0, 2.0), (4.0, 10.0, 1.0)]
    );
}

#[test]
fn media_is_listed_once_and_any_of_it_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let a = h.controller.state.edit.project.assets[0].id;
    // With something on the timeline, new files only join the list.
    h.edit(E::AddFiles(vec![
        video_file(&dir, "b.mp4"),
        video_file(&dir, "a.mp4"),
        video_file(&dir, "song.mp3"),
        video_file(&dir, "bad.mp4"),
    ]));
    h.imported();
    let edit = &h.controller.state.edit;
    assert_eq!(edit.project.assets.len(), 3);
    assert_eq!(edit.project.timeline.clips.len(), 1);
    assert!(
        edit.failed && edit.status.contains("bad.mp4"),
        "{}",
        edit.status
    );

    let song = edit
        .project
        .assets
        .iter()
        .find(|a| !a.has_video())
        .unwrap()
        .id;
    h.edit(E::Place(song));
    let edit = &h.controller.state.edit;
    assert_eq!(edit.selected, Selected::Music);
    assert_eq!(edit.project.timeline.music.as_ref().unwrap().asset, song);
    h.edit(E::Set(EditParam::MusicVolume, 5.0));
    let music = h.controller.state.edit.project.timeline.music.clone();
    assert_eq!(music.unwrap().volume, 2.0);

    h.edit(E::ClearUnused);
    assert_eq!(h.controller.state.edit.project.assets.len(), 2);
    // Removed media can't come back through undo.
    h.edit(E::AddText);
    let clip = h.controller.state.edit.project.timeline.clips[0].id;
    h.edit(E::Select(Selected::Clip(clip)));
    h.edit(E::TogglePlay);
    // On the timeline, playing, and the only video: its clips go with it.
    h.edit(E::RemoveAsset(a));
    let edit = &h.controller.state.edit;
    assert!(!edit.failed && !edit.playing, "{}", edit.status);
    assert!(edit.project.timeline.clips.is_empty());
    assert_eq!(edit.selected, Selected::Nothing);
    assert_eq!(edit.position, 0.0);
    assert!(edit.project.timeline.music.is_some());
    assert_eq!(h.player().last().unwrap(), "stop");
    h.edit(E::Undo);
    assert!(h.controller.state.edit.project.timeline.clips.is_empty());
    h.edit(E::RemoveAsset(song));
    let edit = &h.controller.state.edit;
    assert!(edit.project.assets.is_empty() && edit.project.timeline.music.is_none());
}

#[test]
fn exports_are_named_reported_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::SetAspect(Aspect::Tall));
    h.edit(E::OutputNameEdited("a/b".into()));
    h.edit(E::Export);
    assert!(h.controller.state.edit.failed, "not a file name");
    h.edit(E::OutputNameEdited("v1.2 final".into()));
    h.edit(E::Export);
    assert!(h.controller.state.edit.export.is_some());
    assert_eq!(h.edit(E::Export), Update::Nothing);
    // Its tools can't be swapped meanwhile.
    assert_eq!(h.controller.dispatch(Action::RefreshTools), Update::Notice);
    h.pump_until(|s| s.edit.export.is_none());
    let edit = &h.controller.state.edit;
    assert!(
        edit.status.ends_with("v1.2 final.mp4") && edit.status.starts_with("Saved "),
        "{}",
        edit.status
    );
    // The result is a file, not another video to edit.
    assert!(h.controller.state.edit.importing.is_empty());
    assert_eq!(h.controller.state.edit.project.assets.len(), 1);

    h.edit(E::OutputNameEdited(String::new()));
    h.edit(E::Export);
    h.edit(E::CancelExport);
    assert_eq!(h.controller.state.edit.status, "Export cancelled");
    // What it still reports is ignored.
    while let Some(event) = h.events.recv_timeout(Duration::from_millis(200)) {
        h.controller.dispatch(Action::Service(event));
    }
    assert_eq!(h.controller.state.edit.status, "Export cancelled");
    h.edit(E::ClearTimeline);
    h.edit(E::Export);
    assert!(h.controller.state.edit.failed);
}

#[test]
fn a_missing_file_is_named_instead_of_played() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    std::fs::remove_file(dir.path().join("a.mp4")).unwrap();
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    let edit = &h.controller.state.edit;
    let error = edit.preview_error.clone().unwrap();
    assert!(error.contains("a.mp4"), "{error}");
    assert_eq!(h.edit(E::TogglePlay), Update::Nothing);
    // Back again: it plays.
    video_file(&dir, "a.mp4");
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert_eq!(h.controller.state.edit.preview_error, None);
    h.edit(E::TogglePlay);
    assert!(h.controller.state.edit.playing);
}

/// Keeps links in a folder, as the real keeper does.
struct LinkingStore(PathBuf);
impl crate::services::editor::MediaKeeper for LinkingStore {
    fn keep(&self, file: &Path) -> Option<PathBuf> {
        let n = std::fs::read_dir(&self.0).unwrap().count();
        let kept = self.0.join(format!("{n}.mp4"));
        std::fs::hard_link(file, &kept).ok().map(|()| kept)
    }
    fn release(&self, kept: &Path) {
        std::fs::remove_file(kept).unwrap();
    }
}

#[test]
fn deleting_the_original_neither_breaks_the_edit_nor_the_next_export() {
    let dir = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::ClearTimeline);
    h.edit(E::ClearUnused);
    h.controller.state.edit.undo.clear();
    h.controller.editor.keeper = Box::new(LinkingStore(links.path().to_owned()));
    h.edit(E::AddFiles(vec![video_file(&dir, "a.mp4")]));
    h.imported();
    let file = dir.path().join("a.mp4");
    let kept = |h: &Harness| h.controller.state.edit.project.assets[0].kept.clone();
    let link = kept(&h).expect("held while on the timeline");
    h.edit(E::Export);
    h.pump_until(|s| s.edit.export.is_none());

    std::fs::remove_file(&file).unwrap();
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert_eq!(h.controller.state.edit.preview_error, None);
    h.edit(E::Export);
    assert!(h.controller.state.edit.export.is_some());
    h.pump_until(|s| s.edit.export.is_none());
    assert!(h.controller.state.edit.status.starts_with("Saved "));

    // Another video saved under the freed name is a new one.
    std::fs::write(&file, b"something else, and longer than the fake video was").unwrap();
    h.controller.saved_to_edit(std::slice::from_ref(&file));
    h.imported();
    assert_eq!(h.controller.state.edit.project.assets.len(), 2);

    // Off the timeline the last copy stays until it is removed.
    std::fs::remove_file(&file).unwrap();
    h.edit(E::ClearTimeline);
    h.controller.state.edit.undo.clear();
    h.controller.dispatch(Action::SetMode(AppMode::Clip));
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    assert!(link.exists());
    h.edit(E::ClearUnused);
    assert!(!link.exists());
}

#[test]
fn a_file_deleted_while_editing_stops_the_preview_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::TogglePlay);
    std::fs::remove_file(dir.path().join("a.mp4")).unwrap();
    let error = || PlaybackEvent::Error("no audio or video data played".into());
    assert_eq!(h.at(error()), Update::Edit);
    let edit = &h.controller.state.edit;
    assert!(!edit.playing && edit.preview_error.is_some());
    assert_eq!(h.at(error()), Update::Nothing);
    h.player();
    h.edit(E::Seek(3.0));
    assert!(h.player().is_empty(), "nothing is loaded to seek in");
    h.edit(E::Export);
    let edit = &h.controller.state.edit;
    assert!(
        edit.export.is_none() && edit.status.contains("a.mp4 is missing"),
        "{}",
        edit.status
    );
}

#[test]
fn files_chosen_together_join_the_timeline_in_the_order_chosen() {
    use crate::services::editor::EditorEvent;
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
    h.settle_tools(2);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    let names = ["first.mp4", "bad.mp4", "third.mp4", "fourth.mp4"];
    h.edit(E::AddFiles(
        names.iter().map(|name| video_file(&dir, name)).collect(),
    ));
    // They are read side by side: a long file chosen first is read last.
    let mut read = Vec::new();
    while read.len() < names.len() {
        let event = h
            .events
            .recv_timeout(Duration::from_secs(5))
            .expect("background event");
        match event {
            ServiceEvent::Editor(EditorEvent::Imported { id, path, result }) => {
                read.push((id, path, result))
            }
            other => {
                h.controller.dispatch(Action::Service(other));
            }
        }
    }
    read.sort_by_key(|(id, ..)| std::cmp::Reverse(*id));
    let clips = |h: &Harness| -> Vec<String> {
        let project = &h.controller.state.edit.project;
        let name = |clip: &crate::domain::editor::EditClip| {
            project.asset(clip.asset).map(|a| a.name.clone())
        };
        project.timeline.clips.iter().filter_map(name).collect()
    };
    let last = read.len() - 1;
    for (n, (id, path, result)) in read.into_iter().enumerate() {
        h.controller.dispatch(Action::Service(ServiceEvent::Editor(
            EditorEvent::Imported { id, path, result },
        )));
        if n < last {
            assert!(clips(&h).is_empty(), "before the first: {:?}", clips(&h));
        }
    }
    let edit = &h.controller.state.edit;
    assert!(edit.importing.is_empty() && edit.held.is_empty());
    assert_eq!(clips(&h), ["first.mp4", "third.mp4", "fourth.mp4"]);
    let listed: Vec<&str> = edit
        .project
        .assets
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(listed, ["first.mp4", "third.mp4", "fourth.mp4"]);
    // Placing the others doesn't hide the file that could not be read.
    assert!(
        edit.failed && edit.status.contains("bad.mp4"),
        "{}",
        edit.status
    );

    // A file already listed waits its turn too.
    h.edit(E::ClearTimeline);
    h.edit(E::AddFiles(vec![
        video_file(&dir, "new.mp4"),
        dir.path().join("third.mp4"),
    ]));
    assert!(clips(&h).is_empty(), "{:?}", clips(&h));
    h.imported();
    assert_eq!(clips(&h), ["new.mp4", "third.mp4"]);
    assert!(h.controller.state.edit.held.is_empty());
}

#[test]
fn moments_picked_under_the_video_become_its_hook() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let spans = |h: &Harness| -> Vec<(f64, f64)> {
        let timeline = &h.controller.state.edit.project.timeline;
        timeline
            .hook
            .iter()
            .filter_map(|m| timeline.moment_span(m))
            .collect()
    };
    let ids = |h: &Harness| -> Vec<Id> {
        let hook = &h.controller.state.edit.project.timeline.hook;
        hook.iter().map(|m| m.id).collect()
    };
    h.edit(E::AddText);
    let text = h.controller.state.edit.project.timeline.texts[0].id;
    h.edit(E::TypeText(text, "Watch".into()));
    h.edit(E::TimeText(text, 7.0, 9.0));
    let video = h.controller.state.edit.project.timeline.clips.clone();

    // Dragged right to left under the video.
    h.edit(E::AddToHook(8.5, 6.0));
    assert_eq!(spans(&h), [(6.0, 8.5)]);
    let edit = &h.controller.state.edit;
    assert_eq!(edit.selected, Selected::Moment(ids(&h)[0]));
    assert!(
        edit.status.starts_with("Picked for the hook"),
        "{}",
        edit.status
    );
    // The video and its text are as they were.
    assert_eq!(edit.project.timeline.clips, video);
    let shown = edit.project.text(text).unwrap();
    assert_eq!((shown.start, shown.end), (7.0, 9.0));
    // Picked, it plays only once it is dragged to the start.
    h.edit(E::PlayHook);
    assert_eq!(
        h.controller.state.edit.status,
        "Drag a moment to the start of the Hook row to play it first"
    );
    h.edit(E::PlaceMoment(ids(&h)[0], 0.4, 1.0));
    assert_eq!(
        h.controller.state.edit.status,
        "Hook: 1 moment, 2.5 s, played before the video"
    );

    h.edit(E::AddToHook(1.0, 2.0));
    h.edit(E::AddToHook(3.0, 4.0));
    // Nothing twice, and nothing too short.
    h.edit(E::AddToHook(6.5, 7.5));
    assert_eq!(
        h.controller.state.edit.status,
        "That part is already in the hook"
    );
    h.edit(E::AddToHook(5.0, 5.05));
    assert!(h.controller.state.edit.failed);
    assert_eq!(spans(&h).len(), 3);
    let all = ids(&h);
    // Dropped after the first; one dragged away goes back under its part.
    h.edit(E::PlaceMoment(all[1], 2.6, 1.0));
    h.edit(E::PlaceMoment(all[2], 3.0, 1.0));
    h.edit(E::PlaceMoment(all[1], 12.0, 1.0));
    assert_eq!(
        h.controller.state.edit.status,
        "Back under its part: drag it to the start of the Hook row to play it first"
    );
    h.edit(E::Undo);
    let intro: Vec<Id> = h
        .controller
        .state
        .edit
        .project
        .timeline
        .intro()
        .map(|m| m.id)
        .collect();
    assert_eq!(intro, all);

    // Reordered with the clip's own buttons, then one removed with Delete.
    h.edit(E::Select(Selected::Moment(all[2])));
    h.edit(E::Nudge(false));
    assert_eq!(ids(&h), [all[0], all[2], all[1]]);
    h.edit(E::Delete);
    assert_eq!(spans(&h), [(6.0, 8.5), (1.0, 2.0)]);
    assert_eq!(h.controller.state.edit.selected, Selected::Nothing);
    h.edit(E::Undo);
    assert_eq!(spans(&h).len(), 3);
    h.edit(E::Redo);
    assert_eq!(spans(&h).len(), 2);

    // Played: each moment, then the video from its start, as exported.
    h.player();
    h.edit(E::PlayHook);
    let sent = h.player();
    assert!(
        sent.contains(&"seek 6000".to_owned()) && sent.contains(&"play".to_owned()),
        "{sent:?}"
    );
    assert_eq!(h.controller.state.edit.hook_playing, Some(0));
    // The first report after the jump, then on to the end of the moment.
    h.position(6_000);
    h.position(7_000);
    assert_eq!(h.controller.state.edit.hook_playing, Some(0));
    h.position(8_500);
    let edit = &h.controller.state.edit;
    assert_eq!(
        (edit.hook_playing, edit.flash_at, edit.position),
        (Some(1), Some(1.0), 1.0)
    );
    assert!(h.player().contains(&"seek 1000".to_owned()));
    h.position(1_000);
    h.position(2_000);
    let edit = &h.controller.state.edit;
    assert_eq!(
        (
            edit.hook_playing,
            edit.flash_at,
            edit.position,
            edit.playing
        ),
        (None, Some(0.0), 0.0, true)
    );
    assert!(h.player().contains(&"seek 0".to_owned()));
    h.position(0);
    h.position(4_000);
    assert!(h.controller.state.edit.playing);
    h.edit(E::TogglePlay);

    // Full screen draws the preview larger.
    h.edit(E::ToggleFullScreen);
    assert!(h.controller.state.edit.full_screen);
    let sent = h.player();
    assert!(
        sent.iter()
            .any(|c| c.starts_with("filter") && c.contains("scale=960:540")),
        "{sent:?}"
    );
    h.edit(E::ToggleFullScreen);
    assert!(!h.controller.state.edit.full_screen);
}

#[test]
fn the_hooks_row_shows_only_while_it_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let shown = |h: &Harness| h.controller.state.edit.hook_shown();
    let hook = |h: &Harness| h.controller.state.edit.project.timeline.hook.len();
    assert!(!shown(&h));
    // The Hook button opens the empty row, and closes it. Neither is a
    // change to undo.
    let undo = h.controller.state.edit.undo.len();
    h.edit(E::Hook);
    assert!(shown(&h));
    h.edit(E::Hook);
    assert!(!shown(&h));
    assert_eq!(h.controller.state.edit.undo.len(), undo);
    // Undone, a pick can be made again.
    h.edit(E::Hook);
    h.edit(E::AddToHook(1.0, 2.0));
    h.edit(E::Undo);
    assert!(shown(&h) && hook(&h) == 0);
    // With something picked the row stays: the button plays the hook, or
    // says what is missing.
    h.edit(E::AddToHook(1.0, 2.0));
    h.edit(E::Hook);
    assert!(shown(&h));
    assert_eq!(
        h.controller.state.edit.status,
        "Drag a moment to the start of the Hook row to play it first"
    );
    let first = h.controller.state.edit.project.timeline.hook[0].id;
    h.edit(E::PlaceMoment(first, 0.0, 1.0));
    h.edit(E::Hook);
    assert_eq!(h.controller.state.edit.hook_playing, Some(0));
    // Its last moment deleted, the row goes; undone, both are back.
    h.edit(E::Select(Selected::Moment(first)));
    h.edit(E::Delete);
    assert!(!shown(&h));
    h.edit(E::Undo);
    assert!(shown(&h) && hook(&h) == 1);
    // All of it deleted at once, in one step.
    h.edit(E::AddToHook(3.0, 4.0));
    h.edit(E::DeleteHook);
    assert!(!shown(&h) && hook(&h) == 0);
    assert_eq!(h.controller.state.edit.selected, Selected::Nothing);
    h.edit(E::Undo);
    assert!(shown(&h) && hook(&h) == 2);
    h.edit(E::ClearTimeline);
    assert!(!shown(&h));
}

#[test]
fn a_clips_effects_are_selected_changed_and_deleted_without_the_clip() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let clip = |h: &Harness| h.controller.state.edit.project.timeline.clips[0].clone();
    let selected = |h: &Harness| h.controller.state.edit.selected;
    let plain = clip(&h);
    let id = plain.id;
    assert!(!plain.has_effects());
    h.edit(E::Select(Selected::Clip(id)));
    h.edit(E::SetFilter(Filter::Warm));
    h.edit(E::Set(EditParam::Speed, 2.0));
    assert!(clip(&h).has_effects());
    assert_eq!(selected(&h), Selected::Clip(id));

    // Selected by themselves, they can be changed like with the clip, and
    // the playhead shows them.
    let end = h.controller.state.edit.project.timeline.length();
    h.edit(E::Seek(end));
    h.edit(E::Select(Selected::Effects(id)));
    assert_eq!(h.controller.state.edit.position, 0.0);
    h.edit(E::Flip);
    assert!(clip(&h).flip);
    assert_eq!(selected(&h), Selected::Effects(id));
    // The clip is neither copied, cut nor moved by them.
    let clips = h.controller.state.edit.project.timeline.clips.len();
    for action in [E::Copy, E::Cut, E::Duplicate, E::Nudge(true)] {
        h.edit(action);
    }
    assert_eq!(h.controller.state.edit.project.timeline.clips.len(), clips);
    assert_eq!(clip(&h).id, id);

    // Deleted, the clip stays as it was cut, on the same picture; one step.
    h.edit(E::Seek(1.0));
    let before = clip(&h);
    h.edit(E::Delete);
    assert_eq!(clip(&h), plain);
    assert_eq!(selected(&h), Selected::Nothing);
    assert!((h.controller.state.edit.position - 2.0).abs() < 1e-6);
    h.edit(E::Undo);
    assert_eq!(clip(&h), before);

    // The last one switched off by hand leaves its clip selected; undone
    // while selected, nothing is.
    h.edit(E::Select(Selected::Effects(id)));
    h.edit(E::SetFilter(Filter::None));
    h.edit(E::Flip);
    assert_eq!(selected(&h), Selected::Effects(id));
    h.edit(E::Set(EditParam::Speed, 1.0));
    assert_eq!(selected(&h), Selected::Clip(id));
    h.edit(E::Set(EditParam::Volume, 0.0));
    h.edit(E::Select(Selected::Effects(id)));
    h.edit(E::Undo);
    assert_eq!(selected(&h), Selected::Nothing);
}

#[test]
fn pictures_and_videos_go_on_top_and_a_video_on_top_follows_the_playhead() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
    h.settle_tools(2);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    // Nothing to put it on yet: a picture waits in the media.
    h.edit(E::AddFiles(vec![video_file(&dir, "early.png")]));
    h.imported();
    assert!(h.controller.state.edit.project.timeline.layers.is_empty());
    h.edit(E::AddLayers(vec![video_file(&dir, "logo.png")]));
    assert!(h.controller.state.edit.failed);
    h.edit(E::AddFiles(vec![video_file(&dir, "a.mp4")]));
    h.imported();

    // With a video there, a picture goes on top at the playhead, for 5 s.
    h.edit(E::Seek(2.0));
    h.edit(E::AddFiles(vec![video_file(&dir, "logo.png")]));
    h.imported();
    let edit = &h.controller.state.edit;
    let logo = edit.project.timeline.layers[0].clone();
    assert_eq!((logo.start, logo.end), (2.0, 7.0));
    assert_eq!(edit.selected, Selected::Layer(logo.id));
    // Its frames are read for the preview.
    h.pump_until(|s| s.edit.pictures.len() == 2);

    // Placed and sized on the picture; over the whole of it, then in the
    // middle again.
    h.edit(E::MoveLayer(logo.id, 0.8, 0.2, 0.25));
    let moved = |h: &Harness| {
        let l = h.controller.state.edit.project.timeline.layers[0].clone();
        (l.x, l.y, l.size)
    };
    assert_eq!(moved(&h), (0.8, 0.2, 0.25));
    h.edit(E::ArrangeLayer(true));
    assert_eq!(moved(&h), (0.5, 0.5, 1.0));
    h.edit(E::MoveLayer(logo.id, 0.5, 0.5, 0.3));
    h.edit(E::Set(EditParam::LayerOpacity, 0.5));
    assert_eq!(moved(&h).2, 0.3);
    assert_eq!(
        h.controller.state.edit.project.timeline.layers[0].opacity,
        0.5
    );
    h.edit(E::TimeLayer(logo.id, 3.0, 8.0));
    assert_eq!(
        h.controller
            .state
            .edit
            .project
            .layer(logo.id)
            .map(|l| (l.start, l.end)),
        Some((3.0, 8.0))
    );

    // A video from the media on top, from the playhead: it has a player of
    // its own, still at its start.
    h.edit(E::AddFiles(vec![video_file(&dir, "pip.mp4")]));
    h.imported();
    let pip_asset = {
        let assets = &h.controller.state.edit.project.assets;
        assets.iter().find(|a| a.name == "pip.mp4").unwrap().id
    };
    h.edit(E::Seek(1.0));
    h.layer_player();
    h.edit(E::PlaceLayer(pip_asset));
    let pip = h.controller.state.edit.project.timeline.layers[1].clone();
    assert_eq!((pip.start, pip.end, pip.from), (1.0, 10.0, 0.0));
    assert_eq!(h.layer_player(), ["load pip.mp4", "gain 1.00", "seek 0"]);

    // It plays with the video, and stops with it, where the playhead is.
    h.edit(E::TogglePlay);
    assert_eq!(h.layer_player(), ["seek 0", "play"]);
    // The preview gets where it was sent, then plays on.
    h.position(1_000);
    h.position(4_000);
    assert!(h.layer_player().is_empty(), "in step: left alone");
    h.edit(E::TogglePlay);
    assert_eq!(h.layer_player(), ["pause", "seek 3000"]);
    // Before its time it is silent and waits at its start.
    h.edit(E::Seek(0.5));
    assert_eq!(h.layer_player(), ["gain 0.00", "seek 0"]);
    h.edit(E::Set(EditParam::LayerVolume, 0.0));
    // Copied, deleted, brought back.
    h.edit(E::Duplicate);
    let layers = &h.controller.state.edit.project.timeline.layers;
    assert_eq!(layers.len(), 3);
    assert_eq!(
        h.controller.state.edit.selected,
        Selected::Layer(layers[2].id)
    );
    h.edit(E::Delete);
    h.edit(E::Select(Selected::Layer(logo.id)));
    h.edit(E::Delete);
    assert_eq!(h.controller.state.edit.project.timeline.layers.len(), 1);
    h.edit(E::Undo);
    assert_eq!(h.controller.state.edit.project.timeline.layers.len(), 2);
    assert!(h.controller.state.edit.is_used(pip_asset));
    h.edit(E::ClearTimeline);
    assert!(h.controller.state.edit.project.timeline.layers.is_empty());
}

#[test]
fn an_opened_file_is_put_on_the_timeline_and_shown() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::OpenFiles(vec![
        video_file(&dir, "b.mp4"),
        video_file(&dir, "c.mp4"),
    ]));
    h.imported();
    let edit = &h.controller.state.edit;
    let names: Vec<&str> = edit
        .project
        .timeline
        .clips
        .iter()
        .map(|c| edit.project.asset(c.asset).unwrap().name.as_str())
        .collect();
    assert_eq!(names, ["a.mp4", "b.mp4", "c.mp4"]);
    assert_eq!(edit.position, 10.0, "at the first one opened");
    assert!(!edit.show_new);
    // Only once: what is added later leaves the playhead alone.
    h.edit(E::Seek(1.0));
    h.edit(E::Place(1));
    assert_eq!(h.controller.state.edit.position, 1.0);
}

#[test]
fn a_part_is_cut_out_changed_and_saved_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    let webcam = StudioCrop::new(0.1, 0.1, 0.3, 0.3);
    assert_eq!(
        h.edit(E::CutPart(webcam)),
        Update::Nothing,
        "no box asked for"
    );
    h.edit(E::Seek(2.0));
    h.edit(E::PickPart(false));
    assert_eq!(h.controller.state.edit.picking, Some(Picking::New));
    assert!(h.controller.state.edit.sheet.is_some());
    assert_eq!(h.edit(E::TogglePlay), Update::Nothing);
    h.edit(E::CutPart(webcam));
    let edit = &h.controller.state.edit;
    assert_eq!(edit.picking, None);
    let Selected::Layer(id) = edit.selected else {
        panic!("{:?}", edit.selected);
    };
    assert_eq!(edit.project.layer(id).unwrap().part.unwrap().crop, webcam);
    assert!(edit.status.starts_with("Cut out"), "{}", edit.status);
    assert!(h.layer_player().is_empty(), "it needs no player of its own");

    // Another box for it, then done; undo brings the first one back.
    h.edit(E::PickPart(true));
    assert_eq!(h.controller.state.edit.picking, Some(Picking::Change(id)));
    let other = StudioCrop::new(0.5, 0.5, 0.2, 0.2);
    h.edit(E::CutPart(other));
    h.edit(E::StopPicking);
    let crop = |h: &Harness| {
        let layer = h.controller.state.edit.project.layer(id).unwrap();
        layer.part.unwrap().crop
    };
    assert_eq!(crop(&h), other);
    h.edit(E::Undo);
    assert_eq!(crop(&h), webcam);

    h.edit(E::SavePart);
    h.pump_until(|s| s.edit.export.is_none());
    let saved = h.controller.state.edit.saved_output().unwrap();
    assert_eq!(saved, dir.path().join("a_part.mp4"));

    // Deleted while its box is drawn: there is nothing to draw it for.
    h.edit(E::PickPart(true));
    h.edit(E::Delete);
    assert_eq!(h.controller.state.edit.picking, None);
    assert_eq!(h.controller.state.edit.sheet, None);
}

#[test]
fn a_selected_text_is_shown_where_it_plays() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = editing(&dir);
    h.edit(E::AddText);
    let id = h.controller.state().edit.project.timeline.texts[0].id;
    h.edit(E::TypeText(id, "Hi".into()));
    h.edit(E::StopTyping);
    h.edit(E::TimeText(id, 4.0, 6.0));
    h.edit(E::Select(Selected::Nothing));
    h.edit(E::Seek(1.0));
    let undo = h.controller.state().edit.undo.len();
    h.edit(E::Select(Selected::Text(id)));
    let edit = &h.controller.state().edit;
    assert!((edit.position - 4.01).abs() < 1e-9, "{}", edit.position);
    let text = edit.project.text(id).unwrap();
    assert_eq!((text.start, text.end), (4.0, 6.0), "its timing stays");
    assert_eq!(edit.undo.len(), undo, "nothing to undo");
    // Where it shows already the playhead stays.
    h.edit(E::Seek(5.5));
    h.edit(E::Select(Selected::Text(id)));
    assert_eq!(h.controller.state().edit.position, 5.5);
    // So do blurs; a clip, always on the timeline, never moves it.
    h.edit(E::AddBlur);
    let Selected::Blur(blur) = h.controller.state().edit.selected else {
        panic!("the blur is selected");
    };
    h.edit(E::TimeBlur(blur, 7.0, 8.0));
    h.edit(E::Seek(0.0));
    let clip = h.controller.state().edit.project.timeline.clips[0].id;
    h.edit(E::Select(Selected::Clip(clip)));
    assert_eq!(h.controller.state().edit.position, 0.0);
    h.edit(E::Select(Selected::Blur(blur)));
    assert!((h.controller.state().edit.position - 7.01).abs() < 1e-9);
}
