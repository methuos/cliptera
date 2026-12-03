//! The whole application with an online video: its preview, clips of it, 9:16
//! and downloads. The site is a folder on this computer.
#![cfg(target_os = "linux")]

#[path = "support/files.rs"]
mod files;
#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::state::{AppMode, OnlineOperationState, RemoteStatus, RenderState};
use cliptera::app::{Action, AppState};
use cliptera::domain::{PlaybackStatus, ThemeMode};
use rig::{facts, video, Rig};

fn rendered(state: &AppState) -> bool {
    !matches!(
        state.render_state,
        RenderState::Running { .. } | RenderState::Idle
    )
}

fn assert_length(path: &Path, seconds: f64) {
    let (_, _, length) = facts(path);
    assert!((length - seconds).abs() < 0.15, "{length}, not {seconds}");
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn an_online_video_is_clipped_made_vertical_and_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("raw.mp4");
    video(&raw, "testsrc2=s=1280x720:r=60", 40);
    let copied = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&raw)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(dir.path().join("ranked_night.mp4"))
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::write(dir.path().join("broken.mp4"), vec![7; 200_000]).unwrap();
    let server = files::FileServer::new(dir.path(), None);
    let Some(rig) = Rig::new(None, |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    rig.resize(968.0, 1050.0);

    // Pasted without a site in front of it, and with one that isn't there.
    rig.fill("Source URL", "not a link");
    assert!(!rig.enabled("Validate"));
    let missing = format!("{}/watch/nothing.mp4\n", server.address);
    rig.fill("Source URL", &missing);
    rig.wait("the answer", |s| s.preview_error.is_some());
    rig.shot("vod-missing");
    // Once it is there, trying again is enough.
    std::fs::copy(&raw, dir.path().join("nothing.mp4")).unwrap();
    rig.click("Try again");
    rig.wait("it to play", |s| {
        s.playback.status == PlaybackStatus::Playing && s.playback.position.as_secs_f64() > 0.3
    });
    assert_eq!(rig.app.with_state(|s| s.preview_error.clone()), None);
    rig.errors();

    rig.fill(
        "Source URL",
        &format!("{}/watch/ranked_night.mp4\n", server.address),
    );
    rig.wait("the video", |s| matches!(s.remote, RemoteStatus::Ready(_)));
    // The site didn't say how long it is; the player does.
    rig.wait("its length", |s| {
        s.active_source().is_some_and(|source| {
            source
                .duration()
                .is_some_and(|d| (d.as_secs_f64() - 40.0).abs() < 0.2)
        })
    });
    rig.wait("it to play", |s| {
        s.playback.status == PlaybackStatus::Playing && s.playback.position.as_secs_f64() > 0.5
    });
    rig.shot("vod-clip");

    rig.fill("Clip start", "00:00:13.500");
    rig.fill("Clip end", "00:00:17.000");
    rig.click("Start Clip");
    // It waits on pages that show something else, and is still there after.
    rig.tab("Edit");
    rig.wait("it to pause", |s| {
        s.playback.status == PlaybackStatus::Paused
    });
    rig.tab("Clip");
    assert!(rig.app.with_state(|s| s.playback.has_media()));
    rig.shot("vod-clipping");
    rig.wait("the clip", rendered);
    let state = rig.app.with_state(|s| s.render_state.clone());
    let RenderState::Finished { output } = state else {
        panic!("{state:?}")
    };
    assert_length(&output, 3.5);
    assert_eq!(facts(&output).1, "60/1", "the frame rate is kept");
    rig.shot("vod-clipped");

    // The same part in 9:16, opened there: each page has its own.
    rig.tab("9:16");
    assert!(rig.app.with_state(|s| s.active_source().is_none()));
    rig.fill(
        "Source URL",
        &format!("{}/watch/ranked_night.mp4\n", server.address),
    );
    rig.wait("its length", |s| {
        s.active_source()
            .is_some_and(|source| source.duration().is_some())
    });
    rig.app
        .dispatch(Action::SelectionStartEdited("00:00:13.500".into()));
    rig.app
        .dispatch(Action::SelectionEndEdited("00:00:17.000".into()));
    rig.pump(Duration::from_millis(400));
    rig.shot("vod-vertical");
    rig.click("Save 9:16 Clip");
    rig.pump(Duration::from_millis(400));
    rig.shot("vod-vertical-saving");
    rig.click("Cancel export");
    assert_eq!(
        rig.app.with_state(|s| s.render_state.clone()),
        RenderState::Cancelled
    );
    rig.click("Save 9:16 Clip");
    rig.wait("the 9:16 clip", rendered);
    let state = rig.app.with_state(|s| s.render_state.clone());
    let RenderState::Finished { output } = state else {
        panic!("{state:?}")
    };
    assert_eq!(facts(&output).0, (1080, 1920));
    assert_eq!(facts(&output).1, "60/1", "the frame rate is kept");
    assert_length(&output, 3.5);
    rig.shot("vod-vertical-saved");

    // Downloads: whole, its sound, cancelled.
    rig.tab("Download");
    rig.fill(
        "Source URL",
        &format!("{}/watch/ranked_night.mp4\n", server.address),
    );
    rig.wait("the video", |s| matches!(s.remote, RemoteStatus::Ready(_)));
    rig.shot("vod-download");
    let download = |audio: bool| {
        rig.app.dispatch(Action::SetAudioOnly(audio));
        rig.pump(Duration::from_millis(80));
        rig.click("Download");
        assert!(rig.app.with_state(AppState::downloading));
        // Other pages stay usable.
        rig.tab("Record");
        assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Record);
        rig.tab("Download");
        rig.wait("the download", |s| !s.downloading());
        let state = rig.app.with_state(|s| s.online_operation.clone());
        match state {
            OnlineOperationState::Finished { output, .. } => output,
            other => panic!("{other:?}"),
        }
    };
    let whole = download(false);
    assert_eq!(facts(&whole).0, (1280, 720));
    assert_length(&whole, 40.0);
    let sound = download(true);
    assert!(sound.extension().is_some_and(|e| e == "m4a"), "{sound:?}");
    rig.shot("vod-downloaded");
    let before = rig.saved();
    rig.app.dispatch(Action::SetAudioOnly(false));
    rig.app.dispatch(Action::SetVertical(true));
    rig.pump(Duration::from_millis(80));
    rig.click("Download");
    rig.pump(Duration::from_millis(1500));
    rig.shot("vod-downloading");
    rig.click("Cancel");
    assert!(!rig.app.with_state(AppState::downloading));
    rig.pump(Duration::from_millis(700));
    assert_eq!(rig.saved(), before, "a cancelled download leaves nothing");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // A preview that can't play says so, and offers to try again.
    rig.app.dispatch(Action::SetVertical(false));
    rig.tab("Clip");
    rig.fill(
        "Source URL",
        &format!("{}/watch/broken.mp4\n", server.address),
    );
    rig.wait("the answer", |s| {
        s.preview_error.is_some() || matches!(s.remote, RemoteStatus::Failed { .. })
    });
    rig.shot("vod-broken");
}
