//! The whole application with files: opening, clipping, 9:16 and Auto Cut, with
//! several things going on at once.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::state::{AppMode, LiveClipState, NoticeKind, RenderState, Typed};
use cliptera::app::{Action, AppState};
use cliptera::domain::{AutoEditSettings, PlaybackStatus, RenderMode, TimeRange, Timecode};
use cliptera::ui::Metrics;
use i_slint_backend_testing::AccessibleRole;
use rig::{facts, video, Rig};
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

fn range(from: u64, to: u64) -> Option<TimeRange> {
    Some(TimeRange::new(at(from), at(to)).unwrap())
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
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    let source = rig.path("My stream, part 1.mp4");
    video(&source, "testsrc2=s=1280x720:r=60", 12);

    assert!(!rig.enabled("Start Clip"));
    rig.shot("clip-empty");
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the file to open", |s| s.loaded_media().is_some());
    rig.pump(Duration::from_millis(500));
    rig.shot("clip-open");
    assert!(!rig.enabled("Start Clip"), "nothing is selected");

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

    // Typed times count without pressing Enter.
    rig.fill("Clip start", "00:00:02.000");
    rig.fill("Clip end", "5");
    assert_ne!(
        rig.app.with_state(|s| s.typed_end),
        Typed::Selected,
        "5 s is fine only once it is a time after the start"
    );
    rig.fill("Clip end", "00:00:05.000");
    assert_eq!(rig.app.with_state(|s| s.selection), range(2_000, 5_000));
    rig.shot("clip-range");
    rig.click("Start Clip");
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

    // Dragging a handle moves what the fields show.
    let handle = rig.find("Clip end", AccessibleRole::Slider);
    let from = rig.middle(&handle);
    rig.drag(from, slint::LogicalPosition::new(from.x + 160.0, from.y));
    let dragged = rig.app.with_state(|s| s.selection).unwrap();
    assert!(dragged.end() > at(6_000), "{dragged:?}");
    assert_eq!(rig.value("Clip end"), dragged.end().to_hms_millis());

    // A wrong time is never clipped, and says so.
    rig.fill("Clip end", "00:00:40.000");
    rig.click("Start Clip");
    let notice = rig.app.with_state(|s| s.notice.clone()).unwrap();
    assert_eq!(notice.kind, NoticeKind::Problem);
    assert_eq!(rig.saved().len(), 1);
    rig.shot("clip-refused");
    rig.fill("Clip end", "00:00:06.000");

    // A name that can't be used is refused, too.
    rig.fill("Output filename", "a/b");
    rig.click("Start Clip");
    assert_eq!(rig.saved().len(), 1);
    rig.fill("Output filename", "v1.2 final");
    rig.app
        .dispatch(Action::SetDefaultRenderMode(RenderMode::Accurate));
    rig.click("Start Clip");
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
    assert_eq!(rig.value("Output filename"), "");

    // 9:16 of a part of a file, opened there: each page has its own.
    rig.tab("9:16");
    assert_eq!(rig.app.with_state(|s| s.loaded_media().cloned()), None);
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the first file", |s| {
        s.loaded_media().is_some_and(|m| m.path == source)
    });
    rig.pump(Duration::from_millis(400));
    rig.shot("vertical-open");
    assert!(!rig.enabled("Save 9:16 Clip"), "no part is chosen");
    let handle = rig.find("Clip end", AccessibleRole::Slider);
    let from = rig.middle(&handle);
    rig.drag(from, slint::LogicalPosition::new(from.x - 400.0, from.y));
    let part = rig.app.with_state(|s| s.selection).unwrap();
    rig.click("Save 9:16 Clip");
    rig.pump(Duration::from_millis(300));
    rig.shot("vertical-saving");
    rig.wait("the 9:16 clip", |s| !s.saving_live());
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

    // Auto Cut by time, while a clip renders.
    rig.tab("Auto Cut");
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the file on Auto Cut", |s| {
        s.loaded_media().is_some_and(|m| m.path == source)
    });
    rig.pump(Duration::from_millis(300));
    rig.shot("auto-open");
    rig.app
        .dispatch(Action::SetAutoEditSettings(AutoEditSettings {
            cut: cliptera::domain::CutMode::ByTime,
            subtitles: false,
            part_seconds: 5,
            ..Default::default()
        }));
    rig.app
        .dispatch(Action::SelectionStartEdited("00:01".into()));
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
    rig.tab("Auto Cut");
    rig.shot("auto-done");
    let shown = rig.app.with_state(|s| s.mode);
    assert_eq!(shown, AppMode::Auto);

    // What was opened before is one click away.
    rig.tab("Clip");
    rig.click("Close source");
    rig.pump(Duration::from_millis(200));
    let paste = rig.find("Paste link and validate", AccessibleRole::Button);
    rig.event(slint::platform::WindowEvent::PointerMoved {
        position: rig.middle(&paste),
    });
    rig.pump(Duration::from_millis(1200));
    rig.shot("clip-again");
    // Only links are listed: a file is opened from its folder.
    assert!(rig
        .find_all("Open My stream, part 1.mp4", AccessibleRole::Button)
        .is_empty());

    // Clip has no Live Terminal, so Ctrl+J does nothing there; on Download
    // it hides it.
    assert_eq!(rig.errors(), [] as [String; 0]);
    let terminal = || rig.app.window().global::<Metrics>().get_terminal_open();
    rig.ctrl("j");
    assert!(terminal(), "Clip ignores Ctrl+J");
    rig.tab("Download");
    rig.ctrl("j");
    assert!(!terminal(), "Download hides it");

    // Nothing left to lose: it closes, and keeps nothing of this session,
    // neither how the window was left nor what was opened.
    rig.resize(1111.0, 777.0);
    assert!(rig.close());
    let saved = std::fs::read_to_string(rig.path("settings.json")).unwrap_or_default();
    for gone in ["window", "recent", "terminal", "My stream", "1111"] {
        assert!(!saved.contains(gone), "{gone} was kept: {saved}");
    }
}
