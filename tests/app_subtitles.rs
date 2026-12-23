//! Cuts & Subtitles with real subtitles, through the whole application: the page,
//! its progress, cancelling, and the transcript that is kept for the next run.
//!
//! Needs speech recognition that is set up (it is never downloaded here) and a
//! video with speech. Run with `CLIPTERA_TOOLS_DIR` (its `speech` folder) and
//! `CLIPTERA_SPEECH_SAMPLE` set:
//! `cargo test --test app_subtitles -- --ignored --nocapture`
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cliptera::app::state::AppMode;
use cliptera::app::Action;
use cliptera::domain::{AutoEditSettings, CaptionStyle, CutMode, SubtitleLanguage};
use rig::{facts, Rig};

#[test]
#[ignore = "needs speech recognition that is set up and a video with speech"]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn subtitles_are_written_shown_and_kept_for_the_next_run() {
    let source = PathBuf::from(std::env::var_os("CLIPTERA_SPEECH_SAMPLE").expect("a sample"));
    assert!(std::env::var_os("CLIPTERA_TOOLS_DIR").is_some());
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    rig.tab("Cuts & Subtitles");
    rig.app.dispatch(Action::OpenMedia(source.clone()));
    rig.wait("the video", |s| s.loaded_media().is_some());
    rig.app
        .dispatch(Action::SetAutoEditSettings(AutoEditSettings {
            cut: CutMode::Pauses,
            subtitles: true,
            captions: CaptionStyle::Clean,
            language: SubtitleLanguage::Auto,
            ..Default::default()
        }));
    rig.pump(Duration::from_millis(300));
    assert!(
        rig.app.with_state(|s| s.auto.speech_ready),
        "set up speech recognition in CLIPTERA_TOOLS_DIR first"
    );
    rig.shot("subtitles-ready");

    // Cancelled halfway, nothing is left running and nothing is kept.
    rig.click("Cut pauses");
    rig.wait_for(Duration::from_secs(120), "the work on the speech", |s| {
        s.auto.status.starts_with("Writing")
    });
    rig.click("Cancel");
    rig.pump(Duration::from_millis(500));
    let auto = rig.app.with_state(|s| s.auto.clone());
    assert!(auto.task.is_none() && auto.transcript.is_none(), "{auto:?}");
    assert!(!running("whisper-cli"), "the recogniser was stopped");

    // Each step says what it does and how far it is.
    let started = Instant::now();
    rig.click("Cut pauses");
    let mut seen: Vec<String> = Vec::new();
    while rig.app.with_state(|s| s.auto.task.is_some()) {
        assert!(started.elapsed() < Duration::from_secs(30 * 60), "{seen:?}");
        rig.pump(Duration::from_millis(250));
        let status = rig.app.with_state(|s| s.auto.status.clone());
        let step: String = status.chars().take_while(|c| !c.is_ascii_digit()).collect();
        if !seen.iter().any(|seen| seen.starts_with(&step)) {
            eprintln!("{:>6.1} s  {status}", started.elapsed().as_secs_f64());
            rig.shot(&format!("subtitles-{}", seen.len()));
            seen.push(status);
        }
    }
    eprintln!("done in {:?}", started.elapsed());
    rig.shot("subtitles-done");
    let auto = rig.app.with_state(|s| s.auto.clone());
    assert!(!auto.failed, "{}", auto.status);
    assert!(auto.status.starts_with("Saved"), "{}", auto.status);
    let transcript = auto.transcript.clone().expect("a transcript").transcript;
    eprintln!(
        "{} words, {:?}, mixed: {}",
        transcript.words.len(),
        transcript.spoken,
        transcript.mixed
    );
    assert!(transcript.words.len() > 20);
    for step in ["Detecting the language", "Writing", "Rendering"] {
        assert!(
            seen.iter().any(|seen| seen.starts_with(step)),
            "{step}: {seen:?}"
        );
    }
    let output = auto.output.expect("a video");
    let (size, _, _) = facts(&output);
    assert_eq!(size, facts(&source).0);

    // Another look doesn't listen again.
    rig.app
        .dispatch(Action::SetAutoEditSettings(AutoEditSettings {
            captions: CaptionStyle::Karaoke,
            ..rig.app.with_state(|s| s.settings.auto_edit)
        }));
    let again = Instant::now();
    rig.click("Cut pauses");
    rig.wait_for(Duration::from_secs(600), "the second run", |s| {
        s.auto.task.is_none()
    });
    let auto = rig.app.with_state(|s| s.auto.clone());
    assert!(!auto.failed, "{}", auto.status);
    eprintln!("again in {:?}: {}", again.elapsed(), auto.status);
    assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Auto);
    assert_eq!(rig.errors(), [] as [String; 0]);
}

/// A program of that name runs, started by this test.
fn running(name: &str) -> bool {
    let me = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let dir = entry.path();
        let stat = std::fs::read_to_string(dir.join("stat")).unwrap_or_default();
        let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
        // Only descendants: parent ids lead back to this process.
        comm.trim() == name && !stat.contains(") Z ") && descends_from(&dir, &me)
    })
}

fn descends_from(dir: &std::path::Path, ancestor: &str) -> bool {
    let mut current = dir.to_path_buf();
    for _ in 0..16 {
        let stat = std::fs::read_to_string(current.join("stat")).unwrap_or_default();
        let Some(parent) = stat.rsplit(") ").next().and_then(|s| s.split(' ').nth(1)) else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        if parent == "0" || parent == "1" {
            return false;
        }
        current = PathBuf::from("/proc").join(parent);
    }
    false
}
