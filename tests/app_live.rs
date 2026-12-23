//! The whole application with a live stream: watching, clipping, Vertical and
//! recording at once, on every page, and closing while it records.
#![cfg(target_os = "linux")]

#[path = "support/live.rs"]
mod live;
#[path = "support/rig.rs"]
mod rig;

use std::time::Duration;

use cliptera::app::state::{AppMode, LiveClipState, RecordingState, RemoteStatus};
use cliptera::app::AppState;
use cliptera::domain::{PlaybackStatus, ThemeMode};
use i_slint_backend_testing::AccessibleRole;
use live::LiveServer;
use rig::Rig;

fn clip_settled(state: &AppState) -> bool {
    matches!(
        state.live_clip,
        LiveClipState::Saved { .. } | LiveClipState::Failed { .. }
    )
}

fn buffered(state: &AppState) -> f64 {
    let bounds = state.playback.live_bounds();
    bounds.map_or(0.0, |(from, to)| to.as_secs_f64() - from.as_secs_f64())
}

/// Opens the stream on the page shown: each page has its own.
fn open_stream(rig: &Rig) {
    rig.click_element(&rig.find("Video link", AccessibleRole::TextInput));
    rig.ctrl("a");
    rig.type_text("https://www.twitch.tv/teststreamer\n");
    rig.wait("the stream", |s| matches!(s.remote, RemoteStatus::Ready(_)));
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn a_live_stream_is_clipped_recorded_and_made_vertical() {
    let dir = tempfile::tempdir().unwrap();
    let server = LiveServer::new(dir.path(), 60, 150);
    let tools = server.yt_dlp(dir.path());
    let Some(rig) = Rig::new(Some(&tools), |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    // About half of a desktop.
    rig.resize(968.0, 1050.0);

    // A channel that is offline says so, plainly.
    rig.click_element(&rig.find("Video link", AccessibleRole::TextInput));
    rig.type_text("https://www.twitch.tv/offline\n");
    rig.wait("the channel to be checked", |s| {
        matches!(s.remote, RemoteStatus::Failed { .. })
    });
    rig.shot("live-offline");
    let RemoteStatus::Failed { error, .. } = rig.app.with_state(|s| s.remote.clone()) else {
        unreachable!()
    };
    assert!(
        error.user_message().contains("isn't live"),
        "{}",
        error.user_message()
    );
    rig.errors();

    rig.ctrl("a");
    rig.type_text("https://www.twitch.tv/teststreamer");
    rig.shot("live-detected");
    rig.type_text("\n");
    rig.wait("the stream", |s| matches!(s.remote, RemoteStatus::Ready(_)));
    rig.pump(Duration::from_millis(200));
    rig.shot("live-connecting");
    rig.wait("the cache", |s| buffered(s) > 8.0);
    rig.shot("live-clip");

    // This site keeps nothing of the past, so the range is what has played.
    rig.wait("the past to be looked for", |s| {
        s.broadcast.past == cliptera::domain::Past::SinceOpened
    });
    for there in ["Start time", "End time"] {
        rig.find(there, AccessibleRole::TextInput);
    }

    // How many minutes, typed, and Enter.
    // The stream has played for less than the minute asked, so what was
    // kept is saved, and the box says so.
    assert!(rig
        .find_all("Save Live Clip", AccessibleRole::Button)
        .is_empty());
    rig.fill("Minutes to clip", "1");
    rig.key(slint::platform::Key::Return);
    let range = rig.app.with_state(|s| s.selection).unwrap();
    assert!(range.duration().as_secs_f64() > 7.0);
    assert!(rig.app.with_state(|s| s.saving_live()));
    let notice = rig.app.with_state(|s| s.selection_notice.clone());
    assert!(
        notice.as_deref().is_some_and(|n| n.starts_with("Only 0:")),
        "{:.1}s kept: {notice:?}",
        range.duration().as_secs_f64()
    );
    rig.shot("live-typed");
    // Nothing is locked meanwhile: Vertical is shown as soon as the footage is
    // copied, with nothing open, as each page has its own.
    rig.tab("Vertical");
    rig.wait("Vertical", |s| s.mode == AppMode::Studio);
    assert!(rig.app.with_state(|s| s.active_source().is_none()));
    rig.wait("the clip", clip_settled);
    let state = rig.app.with_state(|s| s.live_clip.clone());
    assert!(matches!(state, LiveClipState::Saved { .. }), "{state:?}");
    assert!(
        !rig.find_all("Show in folder", AccessibleRole::Button)
            .is_empty(),
        "the saved file can be found"
    );

    // The stream opened here as well, made vertical.
    open_stream(&rig);
    rig.wait("the cache", |s| buffered(s) > 8.0);
    rig.pump(Duration::from_millis(300));
    rig.shot("live-916");
    rig.click("Save vertical clip");
    rig.shot("live-916-saving");
    rig.wait("the vertical clip", clip_settled);
    let state = rig.app.with_state(|s| s.live_clip.clone());
    assert!(matches!(state, LiveClipState::Saved { .. }), "{state:?}");
    rig.shot("live-916-saved");

    // Recording goes on whatever page is open.
    rig.tab("Record");
    open_stream(&rig);
    // Watching it here is a choice; off, nothing of it is played.
    rig.pump(Duration::from_millis(300));
    assert!(rig.app.with_state(|s| !s.playback.has_media()));
    rig.click_element(&rig.find("Watch the stream", AccessibleRole::Checkbox));
    rig.wait("the stream on Record", |s| {
        s.playback.status == PlaybackStatus::Playing && buffered(s) > 2.0
    });
    rig.shot("live-record");
    rig.click("Start recording");
    rig.pump(Duration::from_millis(5000));
    rig.shot("live-recording");
    assert!(rig.app.with_state(|s| s.recording.is_running()));
    // A live stream in one of Download's boxes is refused: it says to
    // record it, and nothing of it downloads or plays.
    rig.tab("Download");
    rig.fill("Link 1", "https://www.twitch.tv/teststreamer");
    rig.click("Download link 1");
    rig.wait("the link to be checked", |s| {
        s.download_boxes[0]
            .problem
            .as_deref()
            .is_some_and(|p| p.contains("Record"))
    });
    rig.pump(Duration::from_millis(300));
    rig.shot("live-download");
    assert!(
        rig.app.with_state(|s| s.downloads.is_empty()),
        "a live stream can't be downloaded"
    );
    assert!(
        rig.app.with_state(|s| !s.playback.has_media()),
        "Download never decodes a live stream"
    );
    assert!(rig.app.with_state(|s| s.recording.is_running()));
    // Cuts & Subtitles is only for videos on this computer: none is open there.
    rig.tab("Cuts & Subtitles");
    rig.pump(Duration::from_millis(300));
    rig.shot("live-auto");
    assert!(!rig.enabled("Close video"));
    let picture = || rig.id("PreviewTile::picture").is_some();
    assert!(!picture(), "Cuts & Subtitles shows Clip's stream");
    assert!(rig.app.with_state(|s| !s.playback.has_media()));
    rig.tab("Clip");
    rig.wait("the preview to come back", |s| {
        s.playback.status == PlaybackStatus::Playing && buffered(s) > 2.0
    });
    assert!(picture(), "Clip shows the stream");
    assert!(rig.app.with_state(|s| !s.playback.muted));

    // Edit shows something else: the stream goes on, heard but not seen.
    rig.tab("Edit");
    let before = rig.app.with_state(buffered);
    rig.wait("more of the stream", |s| buffered(s) > before + 2.0);
    assert!(rig
        .app
        .with_state(|s| { !s.playback.muted && s.playback.status == PlaybackStatus::Playing }));
    rig.shot("live-edit");
    rig.tab("Clip");
    rig.pump(Duration::from_millis(300));
    assert!(picture(), "Clip shows the stream again");

    // Closing asks first; changing one's mind keeps everything as it was.
    assert!(!rig.close(), "a recording is running");
    rig.pump(Duration::from_millis(100));
    rig.shot("live-quit");
    rig.click("Keep working");
    assert!(rig
        .find_all("Keep working", AccessibleRole::Button)
        .is_empty());
    assert!(rig.app.with_state(|s| s.recording.is_running()));
    // Saving first closes by itself.
    rig.close();
    rig.pump(Duration::from_millis(100));
    rig.click("Save and close");
    assert!(rig.app.with_state(|s| s.quit_when_saved));
    rig.wait("the recording", |s| {
        matches!(
            s.recording,
            RecordingState::Finished { .. } | RecordingState::Failed { .. }
        )
    });
    let state = rig.app.with_state(|s| s.recording.clone());
    assert!(
        matches!(state, RecordingState::Finished { .. }),
        "{state:?}"
    );
    assert!(!rig.visible(), "closed after saving");

    let saved = rig.saved();
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert!(saved.iter().any(|n| n.ends_with("_9x16.mp4")), "{saved:?}");
    assert_eq!(rig.errors(), [] as [String; 0]);
}
