//! The whole application with a live stream whose site keeps it from its
//! start on: any part of it is chosen and clipped.
#![cfg(target_os = "linux")]

#[path = "support/live.rs"]
mod live;
#[path = "support/rig.rs"]
mod rig;

use cliptera::app::state::LiveClipState;
use cliptera::app::AppState;
use cliptera::domain::{Past, PlaybackStatus, ThemeMode};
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

/// Twitch, Kick and YouTube keep a stream that is live from its start on.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn a_part_from_before_the_link_was_opened_is_chosen_and_clipped_to_the_frame() {
    let dir = tempfile::tempdir().unwrap();
    let server = LiveServer::new(dir.path(), 30, 120);
    let tools = server.yt_dlp(dir.path());
    let Some(rig) = Rig::new(Some(&tools), |_, s| s.theme = ThemeMode::Dark) else {
        return;
    };
    rig.resize(1280.0, 900.0);
    rig.click_element(&rig.find("Video link", AccessibleRole::TextInput));
    rig.type_text("https://www.twitch.tv/wholestreamer\n");
    rig.wait("the broadcast", |s| {
        matches!(s.broadcast.past, Past::Whole(_))
    });
    rig.wait("the live picture", |s| buffered(s) > 3.0);
    let shown = |s: &AppState| {
        s.broadcast
            .shown(&s.playback)
            .map_or(-1.0, |t| t.as_secs_f64())
    };
    // Joined some seconds before the newest piece, and placed there.
    let live = rig.app.with_state(shown);
    assert!((8.0..40.0).contains(&live), "{live}");

    // Seconds the player never had, typed to the millisecond.
    rig.click_element(&rig.find("Start time", AccessibleRole::TextInput));
    // Only digits are taken, whatever is typed.
    rig.type_text("no00:0 0x01.5-00\n");
    rig.wait("the start to be shown", |s| {
        s.broadcast.earlier.is_some() && s.broadcast.going_to.is_none()
    });
    let at = rig.app.with_state(shown);
    assert!((at - 1.5).abs() < 0.05, "{at}");
    let status = rig.app.with_state(|s| s.playback.status);
    assert_eq!(status, PlaybackStatus::Paused);
    assert_eq!(rig.value("Start time"), "00:00:01.500");

    // The field gave the keys back: the video plays on, and O ends it.
    rig.type_text(" ");
    rig.wait("more of it", |s| shown(s) > 3.0);
    rig.type_text("o");
    let end = rig.app.with_state(|s| s.broadcast.end).unwrap();
    assert!(end.as_secs_f64() > 3.0);
    rig.click_element(&rig.find("End time", AccessibleRole::TextInput));
    rig.ctrl("a");
    rig.type_text("000005150\n");
    rig.click("End a tenth of a second later");
    assert_eq!(rig.value("End time"), "00:00:05.250");
    rig.wait("the end to be shown", |s| {
        s.broadcast.going_to.is_none() && (shown(s) - 5.25).abs() < 0.05
    });

    rig.click("Save clip");
    rig.wait("the clip", clip_settled);
    let state = rig.app.with_state(|s| s.live_clip.clone());
    let LiveClipState::Saved { output } = state else {
        panic!("{state:?}");
    };
    let (size, _, seconds) = rig::facts(&output);
    assert_eq!(size, (1280, 720));
    assert!((seconds - 3.75).abs() < 0.04, "{seconds}");

    // A press on the track shows that moment of the broadcast, while the
    // part chosen stays.
    let part = |s: &AppState| (s.broadcast.start, s.broadcast.end);
    let chosen = rig.app.with_state(part);
    let edges = || {
        let middle = |name| rig.middle(&rig.find(name, AccessibleRole::Slider));
        (middle("Clip start"), middle("Clip end"))
    };
    let (first, last) = (1.5, 5.25);
    let want = 9.0;
    // The broadcast grows all the time, and with it what the track spans: on
    // a busy computer by many seconds just before the press.
    loop {
        let (start, end) = edges();
        let x = start.x + (end.x - start.x) * ((want - first) / (last - first)) as f32;
        rig.click_at(slint::LogicalPosition::new(x, start.y));
        if edges() == (start, end) {
            break;
        }
    }
    rig.wait("the moment pressed", |s| {
        s.broadcast.going_to.is_none() && (shown(s) - want).abs() < 0.5
    });
    assert_eq!(rig.app.with_state(part), chosen);

    rig.click("Go to live");
    rig.wait("the live stream", |s| {
        s.broadcast.earlier.is_none() && buffered(s) > 1.0 && shown(s) > 10.0
    });
    assert_eq!(rig.value("Start time"), "00:00:01.500");

    // From a few seconds back, the newest comes at once: nothing is loaded.
    rig.wait("more of it", |s| buffered(s) > 8.0);
    let back = rig.app.with_state(shown) - 5.0;
    rig.key(slint::platform::Key::LeftArrow);
    rig.wait("five seconds back", |s| {
        s.broadcast.going_to.is_none() && shown(s) < back + 2.0
    });
    let opened = rig.app.with_state(|s| s.playback.live_bounds().unwrap().0);
    rig.click("Go to live");
    rig.wait("the newest", |s| {
        let (_, newest) = s.playback.live_bounds().unwrap_or_default();
        s.broadcast.going_to.is_none()
            && newest.as_secs_f64() - s.playback.position.as_secs_f64() < 4.0
    });
    let (kept, status) = rig
        .app
        .with_state(|s| (s.playback.live_bounds().unwrap().0, s.playback.status));
    assert_eq!((kept, status), (opened, PlaybackStatus::Playing));
    assert!(rig.errors().is_empty(), "{:?}", rig.errors());
}
