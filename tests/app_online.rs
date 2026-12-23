//! The whole application with an online video: its preview, clips of it, Vertical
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
use cliptera::ui::UiState;
use i_slint_backend_testing::{AccessibleRole, ElementQuery};
use rig::{facts, video, Rig};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::ComponentHandle;

/// A video's only track, in the shape of an Instagram post's manifest when
/// Instagram sends the post without its sound: picture, and no sound track.
const SILENT_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static"
     profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"
     mediaPresentationDuration="PT6S" minBufferTime="PT2S">
 <Period id="0" duration="PT6S">
  <AdaptationSet id="0" contentType="video">
   <Representation id="720v" bandwidth="800000" codecs="avc1.64001f"
                   mimeType="video/mp4" width="1280" height="720">
    <BaseURL>picture.mp4</BaseURL>
   </Representation>
  </AdaptationSet>
 </Period>
</MPD>"#;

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

/// Whether a file has a sound track.
fn has_sound(path: &Path) -> bool {
    let output = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a", "-of", "csv=p=0"])
        .args(["-show_entries", "stream=index"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{path:?}");
    !String::from_utf8_lossy(&output.stdout).trim().is_empty()
}

/// The Clip Range of an online video that plays: the picture under the
/// pointer, the preview following a drag, and no old picture after it.
fn look_along(rig: &Rig) {
    let end = rig.middle(&rig.find("Clip end", AccessibleRole::Slider));
    let start = rig.middle(&rig.find("Clip start", AccessibleRole::Slider));
    let between = |t: f32| slint::LogicalPosition::new(start.x + (end.x - start.x) * t, start.y);
    let ui = rig.app.window().global::<UiState>();
    let chosen = rig.app.with_state(|s| s.selection);

    rig.event(WindowEvent::PointerMoved {
        position: between(0.5),
    });
    rig.wait("the picture under the pointer", |s| {
        s.look.active && s.look.picture.is_some()
    });
    assert!(ui.get_look_known());
    assert_eq!(rig.app.with_state(|s| s.selection), chosen);
    rig.wait("it to play on", |s| {
        s.playback.status == PlaybackStatus::Playing
    });

    // The mark is dragged: the preview goes along, though the video plays.
    let button = PointerEventButton::Left;
    rig.event(WindowEvent::PointerPressed {
        position: between(0.5),
        button,
    });
    for t in [0.55, 0.6, 0.65, 0.7] {
        rig.event(WindowEvent::PointerMoved {
            position: between(t),
        });
        rig.pump(Duration::from_millis(60));
    }
    rig.wait("the preview to follow", |s| s.look.preview.is_some());
    assert_eq!(ui.get_video_frame().size().width, 320);
    rig.event(WindowEvent::PointerReleased {
        position: between(0.7),
        button,
    });
    // At once, before the player is there.
    let there = rig.app.with_state(|s| s.playback.position).as_secs_f64();
    assert!((there - 28.0).abs() < 0.2, "{there}");
    rig.wait("the player's picture", |s| {
        s.look.going_to.is_none() && s.look.preview.is_none()
    });
    assert!(ui.get_video_frame().size().width > 320);
    rig.wait("it to play on from there", |s| {
        let now = s.playback.position.as_secs_f64();
        assert!(now > 27.8, "the mark went back to {now}");
        s.playback.status == PlaybackStatus::Playing && now > there + 0.3
    });
    assert_eq!(rig.app.with_state(|s| s.selection), chosen);
    rig.event(WindowEvent::PointerExited);
    assert!(rig.app.with_state(|s| !s.look.active));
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
    rig.fill("Video link", "not a link");
    assert!(!rig.enabled("Open link"));
    let missing = format!("{}/watch/nothing.mp4\n", server.address);
    rig.fill("Video link", &missing);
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
        "Video link",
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
    look_along(&rig);

    rig.choose(13.5, 17.0);
    rig.click("Save clip");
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

    // The same part on Vertical, opened there: each page has its own.
    rig.tab("Vertical");
    assert!(rig.app.with_state(|s| s.active_source().is_none()));
    rig.fill(
        "Video link",
        &format!("{}/watch/ranked_night.mp4\n", server.address),
    );
    rig.wait("its length", |s| {
        s.active_source()
            .is_some_and(|source| source.duration().is_some())
    });
    rig.choose(13.5, 17.0);
    rig.pump(Duration::from_millis(400));
    rig.shot("vod-vertical");
    rig.click("Save vertical clip");
    rig.pump(Duration::from_millis(400));
    rig.shot("vod-vertical-saving");
    rig.click("Cancel export");
    assert_eq!(
        rig.app.with_state(|s| s.render_state.clone()),
        RenderState::Cancelled
    );
    rig.click("Save vertical clip");
    rig.wait("the vertical clip", rendered);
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
    assert!(has_sound(&whole));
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

    // A site may send a video without its sound, as Instagram does some
    // posts. Its sound alone is refused at once; the video is saved, and why
    // it is silent is said, there and on Clip.
    let picture = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&raw)
        .args(["-an", "-t", "6", "-c", "copy", "-movflags", "+faststart"])
        .arg(dir.path().join("picture.mp4"))
        .status()
        .unwrap();
    assert!(picture.success());
    std::fs::write(dir.path().join("reel.mpd"), SILENT_MANIFEST).unwrap();
    let reel = format!("{}/watch/reel.mpd", server.address);
    let shown = |part: &str| {
        ElementQuery::from_root(rig.app.window())
            .match_accessible_role(AccessibleRole::Text)
            .find_all()
            .iter()
            .any(|e| e.accessible_label().is_some_and(|l| l.contains(part)))
    };
    rig.app.dispatch(Action::SetAudioOnly(true));
    rig.pump(Duration::from_millis(80));
    rig.fill("Link 1", &reel);
    rig.click("Download link 1");
    rig.wait("the check", |s| s.download_boxes[0].problem.is_some());
    let refused = "The site sends this video without sound, so there is none to save";
    assert_eq!(
        rig.app
            .with_state(|s| s.download_boxes[0].problem.clone())
            .as_deref(),
        Some(refused)
    );
    assert!(shown(refused));
    assert_eq!(
        rig.value("Link 1"),
        reel,
        "the link stays, to save the video"
    );
    rig.shot("vod-silent-sound-only");
    rig.app.dispatch(Action::SetAudioOnly(false));
    rig.pump(Duration::from_millis(80));
    let before = rig.saved().len();
    rig.click("Download link 1");
    rig.wait("the check", AppState::downloading);
    rig.wait("the download", |s| !s.downloading());
    let last = rig.app.with_state(|s| s.downloads.last().cloned().unwrap());
    let DownloadState::Finished { output } = &last.state else {
        panic!("{last:?}")
    };
    assert!(last.silent);
    assert_eq!(facts(output).0, (1280, 720));
    assert!(!has_sound(output));
    assert_eq!(rig.saved().len(), before + 1);
    rig.pump(Duration::from_millis(200));
    assert!(shown("Saved, but the site sends this video without sound"));
    rig.shot("vod-silent-saved");
    rig.tab("Clip");
    rig.fill("Video link", &format!("{reel}\n"));
    rig.wait("the video", |s| {
        matches!(&s.remote, RemoteStatus::Ready(source) if source.metadata.sound == Some(false))
    });
    rig.pump(Duration::from_millis(200));
    // On one line.
    assert!(shown("No\u{a0}sound"));
    rig.shot("vod-silent-clip");
    assert_eq!(rig.errors(), [] as [String; 0]);

    // A preview that can't play says so, and offers to try again.
    rig.app.dispatch(Action::SetVertical(false));
    rig.tab("Clip");
    rig.fill(
        "Video link",
        &format!("{}/watch/broken.mp4\n", server.address),
    );
    rig.wait("the answer", |s| {
        s.preview_error.is_some() || matches!(s.remote, RemoteStatus::Failed { .. })
    });
    rig.shot("vod-broken");
}
