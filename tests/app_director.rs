//! Speaker View as a person uses it: a conversation is opened, analyzed,
//! changed on the timeline, seen in the preview and made into a video.
//!
//! The analysis needs the installed models (`CLIPTERA_DIRECTOR_MODELS`) and
//! a conversation of two people (`CLIPTERA_DIRECTOR_FOOTAGE`); without them
//! the test stops before it.

#[path = "support/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cliptera::app::director::DirectorAction;
use cliptera::app::state::AppMode;
use cliptera::app::Action;
use cliptera::domain::director::{View, Why};
use cliptera::ui::DirectorUi;
use i_slint_backend_testing::AccessibleRole;
use rig::Rig;
use slint::{ComponentHandle, Model};

fn make(args: &[&str], output: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(output)
        .status();
    assert!(status.unwrap().success(), "{args:?}");
}

/// Width, height and length of a video.
fn probe(path: &Path) -> (u32, u32, f64) {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=width,height:format=duration"])
        .args(["-of", "default=nw=1:nk=1"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let values: Vec<&str> = text.lines().collect();
    (
        values[0].parse().unwrap(),
        values[1].parse().unwrap(),
        values[2].parse().unwrap(),
    )
}

#[test]
fn a_conversation_becomes_a_directed_video() {
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    let window = rig.app.window();
    let ui = || window.global::<DirectorUi>();
    rig.resize(1400.0, 1000.0);
    rig.tab("Speaker View");
    assert!(!rig.enabled("Analyse video") && !rig.enabled("Export"));

    // Any video can be opened and is seen before anything is analyzed.
    let test = rig.path("test.mp4");
    let encode = [
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac",
    ];
    let bars = ["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=6"];
    let tone = ["-f", "lavfi", "-i", "sine=300:d=6"];
    make(&[&bars[..], &tone, &encode].concat(), &test);
    let add = |path: &Path| {
        let action = DirectorAction::AddCameras(vec![path.to_owned()]);
        rig.app.dispatch(Action::Director(action));
        rig.wait("the video", |s| s.director.reading == 0);
    };
    add(&test);
    rig.wait("its picture", |_| ui().get_has_frame());
    rig.type_text(" ");
    rig.wait("it to play", |s| s.director.position > 0.5);
    rig.type_text(" ");
    assert!(!rig.app.with_state(|s| s.director.playing));
    // No other page has it.
    rig.tab("Clip");
    assert!(rig.app.with_state(|s| s.loaded_media().is_none()));
    rig.tab("Speaker View");
    assert_eq!(rig.app.with_state(|s| s.director.project.cameras.len()), 1);

    let set = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let footage = set("CLIPTERA_DIRECTOR_FOOTAGE");
    let (Some(footage), Some(_)) = (footage, set("CLIPTERA_DIRECTOR_MODELS")) else {
        eprintln!("Skipping the analysis: no models or footage");
        return;
    };
    let talk = rig.path("talk.mp4");
    let from = std::env::var("CLIPTERA_DIRECTOR_FROM").unwrap_or("20".into());
    let cut = ["-ss", &from, "-t", "30", "-i", footage.to_str().unwrap()];
    make(
        &[&cut[..], &["-vf", "scale=1280:-2"], &encode].concat(),
        &talk,
    );
    add(&talk);
    rig.click("Analyse video");
    rig.wait_for(Duration::from_secs(240), "the shots", |s| {
        assert!(!s.director.failed, "{}", s.director.status);
        !s.director.analyzing() && !s.director.project.shots.is_empty()
    });
    // Who is heard and who is seen are counted apart, and the same everywhere.
    let (heard, seen, shots) = rig.app.with_state(|s| {
        let project = &s.director.project;
        let cast = project.cast().unwrap();
        (cast.speakers.len(), cast.detected(), project.shots.len())
    });
    assert!(heard >= 2, "{heard}");
    assert_eq!(ui().get_speakers().row_count(), heard);
    assert!(ui().get_turns().row_count() >= 2);
    let counts: Vec<String> = ui().get_counts().iter().map(|c| c.value.into()).collect();
    let wanted = [heard, seen, 1, shots].map(|count| count.to_string());
    assert_eq!(counts, wanted);
    assert_eq!(ui().get_measures().row_count(), 4);
    rig.shot("director");

    // Along the video, what is seen on both sides is this shot's.
    let shots = rig.app.with_state(|s| s.director.project.shots.clone());
    eprintln!(
        "{:?}",
        shots
            .iter()
            .map(|s| (s.start, &s.view, s.why))
            .collect::<Vec<_>>()
    );
    for shot in &shots {
        let at = (shot.start + shot.end) / 2.0;
        rig.app.dispatch(Action::Director(DirectorAction::Seek(at)));
        rig.pump(Duration::from_millis(60));
        let panes = ui().get_panes();
        assert!((1..=2).contains(&panes.row_count()), "{shot:?}");
        for pane in panes.iter() {
            let crop = pane.crop;
            assert!(crop.x >= -0.001 && crop.x + crop.width <= 1.001, "{crop:?}");
            assert!(
                crop.y >= -0.001 && crop.y + crop.height <= 1.001,
                "{crop:?}"
            );
            let shape = |w: f32, h: f32| w / h;
            let ratio = shape(crop.width * 16.0, crop.height * 9.0);
            let place = shape(pane.place.width * 9.0, pane.place.height * 16.0);
            assert!((ratio / place - 1.0).abs() < 0.02, "{ratio} {place}");
        }
    }

    // A shot shows everyone, by hand, and back again. Cut where the recording
    // was cut, the first can be shorter.
    let chosen = shots.iter().position(|s| s.end > 0.5).unwrap();
    rig.app
        .dispatch(Action::Director(DirectorAction::Seek(0.5)));
    rig.click("Allow manual edits");
    rig.tab("Shot");
    let whole = rig.find("Whole scene", AccessibleRole::Checkbox);
    rig.click_element(&whole);
    let now = || {
        rig.app
            .with_state(|s| s.director.project.shots[chosen].clone())
    };
    assert_eq!((now().view, now().why), (View::Whole, Why::ByHand));
    assert!(ui().get_by_hand() && ui().get_blurred());
    rig.ctrl("z");
    assert_eq!(now().view, shots[chosen].view);

    // Part of it, as a video.
    rig.app
        .dispatch(Action::Director(DirectorAction::Seek(4.0)));
    rig.type_text("i");
    rig.app
        .dispatch(Action::Director(DirectorAction::Seek(16.0)));
    rig.type_text("o");
    rig.click("Export");
    rig.wait_for(Duration::from_secs(200), "the video", |s| {
        assert!(!s.director.failed, "{}", s.director.status);
        s.director.saved.is_some()
    });
    let saved = rig.app.with_state(|s| s.director.saved.clone().unwrap());
    let (width, height, length) = probe(&saved);
    assert_eq!((width, height), (1080, 1920));
    assert!((length - 12.0).abs() < 0.1, "{length}");
    rig.shot("director-saved");
    rig.click("Open in Edit");
    assert_eq!(rig.app.with_state(|s| s.mode), AppMode::Edit);
    rig.wait("the video in Edit", |s| !s.edit.project.assets.is_empty());
    rig.tab("Speaker View");

    // Closed and opened again, nothing has to be analyzed again.
    rig.click("Close this recording");
    assert_eq!(rig.app.with_state(|s| s.director.project.cameras.len()), 0);
    add(&talk);
    rig.wait("what was found before", |s| {
        !s.director.project.shots.is_empty()
    });
    assert_eq!(
        rig.app.with_state(|s| s.director.project.range),
        Some((4.0, 16.0))
    );
    let errors = rig.errors();
    assert!(errors.is_empty(), "{errors:?}");
}
