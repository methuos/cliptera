//! The whole application with files: opening, clipping, Vertical and Cuts & Subtitles, with
//! several things going on at once.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cliptera::app::state::{AppMode, LiveClipState, NoticeKind, RenderState};
use cliptera::app::{Action, AppState};
use cliptera::domain::{AutoEditSettings, PlaybackStatus, RenderMode, Timecode};
use cliptera::ui::UiState;
use i_slint_backend_testing::AccessibleRole;
use rig::{facts, video, Rig};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::ComponentHandle;

fn rendered(state: &AppState) -> bool {
    !matches!(
        state.render_state,
        RenderState::Running { .. } | RenderState::Idle
    )
}

fn at(milliseconds: u64) -> Timecode {
    Timecode::from_millis(milliseconds)
}

fn assert_length(path: &Path, seconds: f64) {
    let (_, _, length) = facts(path);
    assert!((length - seconds).abs() < 0.12, "{length}, not {seconds}");
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn local_files_are_clipped_made_vertical_and_cut() {
    let Some(rig) = Rig::open(None, |_, _| {}) else {
        return;
    };
    // Started once its tools were updated, it tells the loading screen shown
    // meanwhile when its window is shown, for that one to go.
    let shown = Rc::new(Cell::new(false));
    rig.app.when_shown({
        let shown = shown.clone();
        move || shown.set(true)
    });
    // It opens behind its loading screen: neither a click nor a shortcut
    // reaches the window until the tools have been checked.
    rig.shot("loading");
    rig.tab("Download");
    rig.ctrl("3");
    assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Clip);
    assert!(rig.loading(), "still loading");
    rig.ready();
    rig.shot("loaded");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !shown.get() {
        assert!(
            Instant::now() < deadline,
            "the window never said it is shown"
        );
        rig.pump(Duration::from_millis(50));
    }

    let source = rig.path("My stream, part 1.mp4");
    video(&source, "testsrc2=s=1280x720:r=60", 12);

    assert!(!rig.enabled("Save clip"));
    rig.shot("clip-empty");
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the file to open", |s| s.loaded_media().is_some());
    rig.pump(Duration::from_millis(500));
    rig.shot("clip-open");
    assert!(!rig.enabled("Save clip"), "nothing is selected");

    // Keys: the window has the keyboard right away.
    rig.type_text(" ");
    rig.wait("it to play", |s| {
        s.playback.status == PlaybackStatus::Playing && s.playback.position > at(500)
    });
    rig.type_text(" ");
    rig.wait("it to pause", |s| {
        s.playback.status == PlaybackStatus::Paused
    });
    rig.type_text("i");
    let marked = rig.app.with_state(|s| s.selection).unwrap();
    assert!(marked.start() >= at(500));
    rig.key(slint::platform::Key::RightArrow);
    rig.wait("the seek", |s| s.playback.position > at(5_000));
    rig.type_text("o");
    let marked = rig.app.with_state(|s| s.selection).unwrap();
    assert!(marked.end() < at(8_000), "{marked:?}");

    // The Clip Range shows the start and the end: there are no boxes to type
    // them into. From 2 s to 5 s, as the handles choose it.
    for gone in ["Clip start", "Clip end"] {
        assert!(rig.find_all(gone, AccessibleRole::TextInput).is_empty());
    }
    rig.choose(2.0, 5.0);
    let chosen = rig.app.with_state(|s| s.selection).unwrap();
    assert!(
        (chosen.start().as_secs_f64() - 2.0).abs() < 0.001
            && (chosen.end().as_secs_f64() - 5.0).abs() < 0.001,
        "{chosen:?}"
    );
    rig.shot("clip-range");
    rig.click("Save clip");
    rig.wait("the clip", rendered);
    let state = rig.app.with_state(|s| s.render_state.clone());
    let RenderState::Finished { output } = state else {
        panic!("{state:?}")
    };
    assert_length(&output, 3.0);
    assert_eq!(rig.saved(), ["My_stream_part_1_clip.mp4"]);
    let notice = rig.app.with_state(|s| s.notice.clone()).unwrap();
    assert_eq!(notice.kind, NoticeKind::Saved);
    rig.shot("clip-done");

    // A press on the track shows that moment; the clip stays as it was.
    let chosen = rig.app.with_state(|s| s.selection);
    let (start, end) = (
        rig.middle(&rig.find("Clip start", AccessibleRole::Slider)),
        rig.middle(&rig.find("Clip end", AccessibleRole::Slider)),
    );
    let picked = chosen.unwrap();
    let want = (picked.start().as_secs_f64() + picked.end().as_secs_f64()) / 2.0;
    rig.click_at(slint::LogicalPosition::new(
        (start.x + end.x) / 2.0,
        start.y,
    ));
    rig.wait("the moment pressed", |s| {
        (s.playback.position.as_secs_f64() - want).abs() < 0.1
    });
    assert_eq!(rig.app.with_state(|s| s.selection), chosen);

    // Dragging a handle moves the end the Clip Range shows.
    let handle = rig.find("Clip end", AccessibleRole::Slider);
    let from = rig.middle(&handle);
    rig.drag(from, slint::LogicalPosition::new(from.x + 160.0, from.y));
    let dragged = rig.app.with_state(|s| s.selection).unwrap();
    assert!(dragged.end() > at(6_000), "{dragged:?}");
    let shown = rig
        .find("Clip end", AccessibleRole::Slider)
        .accessible_value();
    assert_eq!(shown.unwrap_or_default(), dragged.end().to_hms_millis());
    rig.choose(2.0, 6.0);

    look_along(&rig);

    // A name that can't be used is refused.
    rig.fill("File name", "a/b");
    rig.click("Save clip");
    assert_eq!(rig.saved().len(), 1);
    rig.shot("clip-refused");
    rig.fill("File name", "v1.2 final");
    rig.app
        .dispatch(Action::SetDefaultRenderMode(RenderMode::Accurate));
    rig.click("Save clip");
    // The app stays free while it renders: another file is opened already.
    let other = rig.path("second.mp4");
    video(&other, "smptebars=s=640x360:r=30", 4);
    rig.app.dispatch(Action::OpenMedia(other));
    rig.wait("the other file", |s| {
        s.loaded_media()
            .is_some_and(|m| m.file_name() == "second.mp4")
    });
    rig.wait("the first clip", rendered);
    assert_length(&rig.path("out/v1.2 final.mp4"), 4.0);
    assert_eq!(rig.value("File name"), "");

    // Left playing, a page's video plays on unseen, sound only, and is back
    // where its sound is, still playing: not loaded again.
    rig.app.dispatch(Action::TogglePlay);
    rig.wait("the other file to play", |s| {
        s.playback.status == PlaybackStatus::Playing && s.playback.position > at(300)
    });
    rig.tab("Download");
    assert!(rig.app.with_state(|s| !s.playback.has_media()));
    let left = rig.app.with_state(|s| s.playback.position);
    rig.pump(Duration::from_millis(1200));
    rig.tab("Clip");
    rig.app.with_state(|s| {
        assert_eq!(s.playback.status, PlaybackStatus::Playing);
        let gone = s.playback.position.as_secs_f64() - left.as_secs_f64();
        assert!(gone > 0.8, "{left:?} → {:?}", s.playback.position);
        assert!(s
            .loaded_media()
            .is_some_and(|m| m.file_name() == "second.mp4"));
    });
    rig.pump(Duration::from_millis(300));
    assert!(
        rig.app.window().global::<UiState>().get_has_frame(),
        "the picture is back"
    );
    rig.app.dispatch(Action::TogglePlay);

    // Vertical, of a part of a file opened there: each page has its own.
    rig.tab("Vertical");
    assert_eq!(rig.app.with_state(|s| s.loaded_media().cloned()), None);
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the first file", |s| {
        s.loaded_media().is_some_and(|m| m.path == source)
    });
    rig.pump(Duration::from_millis(400));
    // A second webcam, laid out beside the first across the top; the clip
    // has both.
    rig.click("Add webcam");
    rig.pump(Duration::from_millis(200));
    let layout = rig.app.with_state(|s| s.settings.studio_layout.clone());
    assert_eq!(layout.cams.len(), 2);
    assert!(
        layout.cams[1].place.x > layout.cams[0].place.x,
        "{layout:?}"
    );
    assert_eq!(layout.cams[0].place.y, 0.0);
    // A taller window shows the video and the clip bigger.
    rig.resize(1280.0, 1040.0);
    rig.pump(Duration::from_millis(200));
    rig.shot("vertical-open");
    rig.resize(1280.0, 800.0);
    rig.pump(Duration::from_millis(200));
    assert!(!rig.enabled("Save vertical clip"), "no part is chosen");
    let handle = rig.find("Clip end", AccessibleRole::Slider);
    let from = rig.middle(&handle);
    rig.drag(from, slint::LogicalPosition::new(from.x - 400.0, from.y));
    let part = rig.app.with_state(|s| s.selection).unwrap();
    rig.click("Save vertical clip");
    rig.pump(Duration::from_millis(300));
    rig.shot("vertical-saving");
    rig.wait("the vertical clip", |s| !s.saving_live());
    let state = rig.app.with_state(|s| s.live_clip.clone());
    let LiveClipState::Saved { output } = state else {
        panic!("{state:?}")
    };
    assert_eq!(facts(&output).0, (1080, 1920));
    assert_length(&output, part.duration().as_secs_f64());
    assert_eq!(facts(&output).1, "60/1", "the frame rate is kept");
    assert!(output.ends_with("My_stream_part_1_clip_9x16.mp4"));
    rig.shot("vertical-saved");
    assert!(source.is_file(), "the original is only read");

    // Cuts & Subtitles by time, while a clip renders.
    rig.tab("Cuts & Subtitles");
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the file on Cuts & Subtitles", |s| {
        s.loaded_media().is_some_and(|m| m.path == source)
    });
    rig.pump(Duration::from_millis(300));
    rig.shot("auto-open");
    // A song's subtitles: its lyrics, typed into the box that Song shows
    // (tall enough to show it: what is scrolled away can't be clicked).
    rig.resize(1280.0, 1300.0);
    rig.tab("Song");
    rig.pump(Duration::from_millis(200));
    let settings = rig.app.with_state(|s| s.settings.auto_edit);
    assert!(settings.subtitles && settings.kind == cliptera::domain::SubtitleKind::Song);
    rig.fill("Lyrics", "Put your loving hands out, baby");
    rig.pump(Duration::from_millis(200));
    assert_eq!(
        rig.app.with_state(|s| s.auto.real_text.clone()),
        "Put your loving hands out, baby"
    );
    rig.shot("convey-song");
    rig.resize(1280.0, 800.0);
    rig.app
        .dispatch(Action::SetAutoEditSettings(AutoEditSettings {
            cut: cliptera::domain::CutMode::ByTime,
            subtitles: false,
            part_seconds: 5,
            ..Default::default()
        }));
    rig.choose(1.0, 12.0);
    rig.app.dispatch(Action::StartClip);
    rig.click("Cut video");
    assert!(rig.app.with_state(|s| s.auto.task.is_some()));
    // Closing asks, and names what would be lost.
    assert!(!rig.close());
    rig.pump(Duration::from_millis(60));
    rig.shot("quit-working");
    rig.click("Keep working");
    rig.tab("Download");
    rig.wait("both", |s| s.auto.task.is_none() && rendered(s));
    let status = rig.app.with_state(|s| s.auto.status.clone());
    assert!(status.contains("3 parts"), "{status}");
    rig.tab("Cuts & Subtitles");
    rig.shot("auto-done");
    let shown = rig.app.with_state(|s| s.mode);
    assert_eq!(shown, AppMode::Auto);

    // What was opened before is one click away.
    rig.tab("Clip");
    rig.click("Close video");
    rig.pump(Duration::from_millis(200));
    let paste = rig.find("Paste a link and open it", AccessibleRole::Button);
    rig.event(slint::platform::WindowEvent::PointerMoved {
        position: rig.middle(&paste),
    });
    rig.pump(Duration::from_millis(1200));
    rig.shot("clip-again");
    // Only links are listed: a file is opened from its folder.
    assert!(rig
        .find_all("Open My stream, part 1.mp4", AccessibleRole::Button)
        .is_empty());

    assert_eq!(rig.errors(), [] as [String; 0]);

    // Nothing left to lose: it closes, and keeps nothing of this session,
    // neither how the window was left nor what was opened.
    rig.resize(1111.0, 777.0);
    assert!(rig.close());
    let saved = std::fs::read_to_string(rig.path("settings.json")).unwrap_or_default();
    for gone in ["window", "recent", "terminal", "My stream", "1111"] {
        assert!(!saved.contains(gone), "{gone} was kept: {saved}");
    }
}

/// The pictures along the Clip Range, taken by the real reader.
fn look_along(rig: &Rig) {
    let known = |s: &AppState| s.look.active && s.look.picture.is_some();
    let (start, end) = (
        rig.middle(&rig.find("Clip start", AccessibleRole::Slider)),
        rig.middle(&rig.find("Clip end", AccessibleRole::Slider)),
    );
    let between = |t: f32| slint::LogicalPosition::new(start.x + (end.x - start.x) * t, start.y);
    let chosen = rig.app.with_state(|s| s.selection);
    let position = rig.app.with_state(|s| s.playback.position);
    let ui = rig.app.window().global::<UiState>();

    rig.event(WindowEvent::PointerMoved {
        position: between(0.5),
    });
    rig.wait("the picture under the pointer", known);
    assert!(ui.get_look_known());
    let shown = ui.get_look_picture().size();
    assert_eq!((shown.width, shown.height), (320, 180));
    rig.shot("clip-look");
    // Only looked at.
    rig.app.with_state(|s| {
        assert_eq!(s.selection, chosen);
        // Within a frame: the player tells its frame's own time.
        let moved = s.playback.position.as_secs_f64() - position.as_secs_f64();
        assert!(moved.abs() < 0.02, "{moved}");
    });
    rig.event(WindowEvent::PointerExited);
    assert!(rig.app.with_state(|s| !s.look.active));

    // Dragged, the preview follows; let go, the player's picture is there.
    let button = PointerEventButton::Left;
    rig.event(WindowEvent::PointerMoved { position: end });
    rig.event(WindowEvent::PointerPressed {
        position: end,
        button,
    });
    let before = ui.get_video_frame();
    for t in [0.95, 0.9, 0.85, 0.8] {
        rig.event(WindowEvent::PointerMoved {
            position: between(t),
        });
        rig.pump(Duration::from_millis(60));
    }
    rig.wait("the preview to follow", |s| s.look.preview.is_some());
    assert!(ui.get_video_frame() != before);
    assert_eq!(ui.get_video_frame().size().width, 320);
    rig.event(WindowEvent::PointerReleased {
        position: between(0.8),
        button,
    });
    let range = rig.app.with_state(|s| s.selection).unwrap();
    rig.wait("the player's picture", |s| {
        s.look.going_to.is_none() && s.look.preview.is_none()
    });
    assert!(ui.get_video_frame().size().width > 320);
    let there = rig.app.with_state(|s| s.playback.position).as_secs_f64();
    assert!((there - range.end().as_secs_f64()).abs() < 0.02, "{there}");
    rig.event(WindowEvent::PointerExited);
    rig.choose(2.0, 6.0);
}
