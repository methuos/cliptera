//! The whole application with an online video: its preview, clips of it, 9:16
//! and downloads. The site is a folder on this computer.
#![cfg(target_os = "linux")]

#[path = "support/files.rs"]
mod files;
#[path = "support/rig.rs"]
mod rig;

use std::path::Path;
use std::time::Duration;

use cliptera::app::state::{AppMode, DownloadState, RemoteStatus, RenderState};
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

    rig.choose(13.5, 17.0);
    rig.click("Start Clip");
    // On a page that shows something else it plays on, heard but not seen,
    // and is still playing, further on, when its page is back.
    rig.tab("Edit");
    let left = rig.app.with_state(|s| s.playback.position);
    rig.wait("it to play on", |s| {
        s.playback.status == PlaybackStatus::Playing
            && s.playback.position.as_secs_f64() > left.as_secs_f64() + 0.5
    });
    rig.tab("Clip");
    assert!(rig.app.with_state(|s| {
        s.playback.has_media() && s.playback.status == PlaybackStatus::Playing
    }));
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
    rig.choose(13.5, 17.0);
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

    // Downloads, from Download's link boxes: whole, its sound, cancelled.
    rig.tab("Download");
    let link = format!("{}/watch/ranked_night.mp4", server.address);
    let download = |audio: bool| {
        rig.app.dispatch(Action::SetAudioOnly(audio));
        rig.pump(Duration::from_millis(80));
        rig.fill("Link 1", &link);
        rig.click("Download link 1");
        rig.wait("the check", AppState::downloading);
        // Other pages stay usable.
        rig.tab("Record");
        assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Record);
        rig.tab("Download");
        rig.wait("the download", |s| !s.downloading());
        // Saved, the box is free for the next link.
        assert_eq!(rig.value("Link 1"), "");
        let state = rig
            .app
            .with_state(|s| s.downloads.last().unwrap().state.clone());
        match state {
            DownloadState::Finished { output } => output,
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
    rig.fill("Link 2", &link);
    rig.click("Download link 2");
    rig.wait("the check", AppState::downloading);
    rig.pump(Duration::from_millis(1500));
    rig.shot("vod-downloading");
    rig.click("Cancel link 2");
    assert!(!rig.app.with_state(AppState::downloading));
    assert_eq!(rig.value("Link 2"), link, "a cancelled box keeps its link");
    rig.pump(Duration::from_millis(700));
    assert_eq!(rig.saved(), before, "a cancelled download leaves nothing");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // Three videos, one per box, download at once from a slow site.
    rig.app.dispatch(Action::SetVertical(false));
    rig.pump(Duration::from_millis(80));
    for name in ["first_round", "second_round", "third_round"] {
        std::fs::copy(
            dir.path().join("ranked_night.mp4"),
            dir.path().join(format!("{name}.mp4")),
        )
        .unwrap();
    }
    let slow = files::FileServer::new(dir.path(), Some(1_500_000));
    for (n, name) in ["first_round", "second_round", "third_round"]
        .into_iter()
        .enumerate()
    {
        rig.fill(
            &format!("Link {}", n + 1),
            &format!("{}/watch/{name}.mp4", slow.address),
        );
    }
    rig.pump(Duration::from_millis(80));
    rig.click("Download all");
    rig.wait("the three downloads to start", |s| {
        s.running_downloads() == 3
    });
    rig.pump(Duration::from_millis(300));
    rig.shot("vod-three-downloads");
    rig.wait("the three downloads", |s| !s.downloading());
    let saved: Vec<_> = rig.app.with_state(|s| {
        s.downloads
            .iter()
            .rev()
            .take(3)
            .map(|d| d.state.clone())
            .collect()
    });
    for state in saved {
        let DownloadState::Finished { output } = state else {
            panic!("{state:?}")
        };
        assert_length(&output, 40.0);
    }
    for n in 1..=3 {
        assert_eq!(rig.value(&format!("Link {n}")), "");
    }
    rig.shot("vod-three-downloaded");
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
