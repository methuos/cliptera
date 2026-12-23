//! An online video whose site stops giving it while it is open: links run out,
//! and YouTube sometimes refuses those it gave a moment ago.
#![cfg(target_os = "linux")]

#[path = "support/files.rs"]
mod files;
#[path = "support/rig.rs"]
mod rig;

use cliptera::app::state::RemoteStatus;
use cliptera::app::Action;
use cliptera::domain::{PlaybackStatus, Timecode};
use rig::{video, Rig};

#[test]
fn a_video_its_site_refuses_halfway_goes_on_or_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("raw.mp4");
    video(&raw, "testsrc2=s=1280x720:r=30", 120);
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&raw)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(dir.path().join("night.mp4"))
        .status();
    assert!(made.unwrap().success());
    let server = files::FileServer::new(dir.path(), None);
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    let link = format!("{}/watch/night.mp4\n", server.address);
    rig.fill("Video link", &link);
    rig.wait("the video", |s| matches!(s.remote, RemoteStatus::Ready(_)));
    let plays = |s: &cliptera::app::AppState, from: f64| {
        let at = s.playback.position.as_secs_f64();
        s.playback.status == PlaybackStatus::Playing && at > from + 0.4 && at < from + 10.0
    };
    rig.wait("it to play", |s| plays(s, 0.0));
    // The links stop working, and a drag goes where nothing has come from yet.
    // Fresh links are looked up, and they work.
    rig.choose(70.0, 90.0);
    let chosen = rig.app.with_state(|s| s.selection);
    server.refuse.until_looked_up_again();
    let to = |seconds: u64| Action::SeekTo(Timecode::from_millis(seconds * 1000));
    rig.app.dispatch(to(80));
    rig.wait("it to go on there", |s| plays(s, 80.0));
    rig.app.with_state(|s| {
        assert_eq!(s.selection, chosen);
        assert_eq!(s.preview_error, None);
    });

    // Refused for good, it is said instead of a picture that stands still.
    server.refuse.set(true);
    rig.app.dispatch(to(20));
    rig.wait("it to be said", |s| s.preview_error.is_some());
    server.refuse.set(false);
    rig.app.dispatch(Action::RetryPreview);
    rig.wait("it to play again", |s| plays(s, 0.0));
    rig.errors();
}
