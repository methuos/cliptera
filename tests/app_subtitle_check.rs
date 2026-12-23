//! The subtitle check of Cuts & Subtitles with real speech recognition, through the whole
//! application: subtitles written without cutting, a line corrected where it
//! is shown, and the cut that follows using the correction.
//!
//! Needs speech recognition that is set up (it is never downloaded here) and a
//! video with speech. Run with `CLIPTERA_TOOLS_DIR` (its `speech` folder) and
//! `CLIPTERA_SPEECH_SAMPLE` set; with `CLIPTERA_UI_CAPTURE_DIR` the corrected
//! line is also saved as it is burned into the picture:
//! `cargo test --test app_subtitle_check -- --ignored --nocapture`
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use cliptera::domain::{AutoEditSettings, CaptionStyle, CutMode, SubtitleLanguage};
use i_slint_backend_testing::AccessibleRole;
use rig::Rig;

const CORRECTION: &str = "CORRECTED BY HAND";
const PART: u32 = 30;

#[test]
#[ignore = "needs speech recognition that is set up and a video with speech"]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn subtitles_are_checked_and_corrected_before_cutting() {
    let source = PathBuf::from(std::env::var_os("CLIPTERA_SPEECH_SAMPLE").expect("a sample"));
    assert!(std::env::var_os("CLIPTERA_TOOLS_DIR").is_some());
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    rig.tab("Cuts & Subtitles");
    rig.app
        .dispatch(cliptera::app::Action::OpenMedia(source.clone()));
    rig.wait("the video", |s| s.loaded_media().is_some());
    rig.app.dispatch(cliptera::app::Action::SetAutoEditSettings(
        AutoEditSettings {
            cut: CutMode::ByTime,
            part_seconds: PART,
            subtitles: true,
            captions: CaptionStyle::Bold,
            language: SubtitleLanguage::Auto,
            ..Default::default()
        },
    ));
    rig.pump(Duration::from_millis(300));
    assert!(
        rig.app.with_state(|s| s.auto.speech_ready),
        "set up speech recognition in CLIPTERA_TOOLS_DIR first"
    );

    // Written without cutting anything.
    let started = Instant::now();
    rig.click("Write subtitles");
    rig.wait_for(Duration::from_secs(30 * 60), "the subtitles", |s| {
        s.auto.task.is_none()
    });
    let auto = rig.app.with_state(|s| s.auto.clone());
    eprintln!("written in {:?}: {}", started.elapsed(), auto.status);
    assert!(!auto.failed, "{}", auto.status);
    assert!(auto.status.contains("written"), "{}", auto.status);
    assert!(auto.output.is_none(), "nothing is saved");
    let kept = auto.transcript.expect("a transcript");
    assert!(kept.lines.len() >= 2, "{:?}", kept.lines);
    rig.pump(Duration::from_millis(300));
    rig.shot("check-written");

    // The first line is corrected where it is shown.
    let line = kept.lines[0].clone();
    let label = format!("Subtitle at {}", clock(line.span.0));
    let mut fields = rig.find_all(&label, AccessibleRole::TextInput);
    fields.sort_by(|a, b| {
        let (a, b) = (a.absolute_position().y, b.absolute_position().y);
        a.total_cmp(&b)
    });
    let field = fields
        .first()
        .unwrap_or_else(|| panic!("no field for line 1, {label:?}"));
    rig.click_element(field);
    rig.ctrl("a");
    rig.type_text(CORRECTION);
    rig.pump(Duration::from_millis(200));
    let typed = rig.app.with_state(|s| {
        let kept = s.auto.transcript.clone().unwrap();
        (kept.lines[0].typed.clone(), kept.lines[1].typed.clone())
    });
    assert_eq!(typed, (Some(CORRECTION.to_owned()), None));
    rig.shot("check-corrected");

    // The cut uses the correction and listens to nothing again.
    let again = Instant::now();
    rig.click("Cut video");
    let mut seen: Vec<String> = Vec::new();
    while rig.app.with_state(|s| s.auto.task.is_some()) {
        assert!(again.elapsed() < Duration::from_secs(30 * 60), "{seen:?}");
        rig.pump(Duration::from_millis(250));
        let status = rig.app.with_state(|s| s.auto.status.clone());
        if seen.last() != Some(&status) {
            seen.push(status);
        }
    }
    let auto = rig.app.with_state(|s| s.auto.clone());
    eprintln!("cut in {:?}: {}", again.elapsed(), auto.status);
    assert!(!auto.failed, "{}", auto.status);
    assert!(auto.status.starts_with("Saved"), "{}", auto.status);
    for listening in ["Listening", "Detecting", "Writing subtitles"] {
        assert!(
            !seen.iter().any(|s| s.starts_with(listening)),
            "transcribed again: {seen:?}"
        );
    }
    assert_eq!(rig.errors(), [] as [String; 0]);

    // The corrected line in the picture, where it was said.
    let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") else {
        return;
    };
    let output = auto.output.expect("a part");
    let mut parts: Vec<PathBuf> = std::fs::read_dir(output.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    parts.sort();
    let middle = (line.span.0 + line.span.1) / 2.0;
    let index = (middle / f64::from(PART)).floor() as usize;
    let at = middle - index as f64 * f64::from(PART);
    let frame = PathBuf::from(dir).join("check-frame.png");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-ss", &format!("{at:.2}"), "-i"])
        .arg(&parts[index])
        .args(["-frames:v", "1", "-vf", "scale=540:-2"])
        .arg(&frame)
        .status()
        .unwrap();
    assert!(made.success());
    eprintln!(
        "line 1 at {middle:.2} s in part {}: {}",
        index + 1,
        frame.display()
    );
}

/// `65.4` → `1:05`, as the subtitle list labels its lines.
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
