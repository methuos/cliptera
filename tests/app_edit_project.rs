//! Projects in the whole application: a real one is made, saved and exported;
//! Cliptera is closed, and another one, a process of its own, opens it and
//! exports the same video. One ends without closing, and the next one brings
//! back what wasn't saved. And media that was moved is found again.
#![cfg(target_os = "linux")]

#[path = "support/rig.rs"]
mod rig;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cliptera::app::editor::{EditAction as E, EditParam as P, Selected};
use cliptera::app::project::ProjectAction;
use cliptera::app::{Action, AppState};
use cliptera::domain::editor::{Aspect, Filter, Fit, TextStyle};
use cliptera::domain::fonts::LatinFont;
use cliptera::domain::project::renumbered;
use cliptera::domain::ThemeMode;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rig::Rig;

const STAGE: &str = "CLIPTERA_TEST_STAGE";
const FOLDER: &str = "CLIPTERA_TEST_FOLDER";
/// How a Cliptera that is ended without closing says it got that far.
const ENDED: &str = "ended";

fn ffmpeg(args: &[&str], to: &Path) {
    let done = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(to)
        .status()
        .unwrap();
    assert!(done.success());
}

/// What a video shows and plays, decoded: the same for the same video.
fn heard_and_seen(video: &Path) -> String {
    let told = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args(["-map", "0", "-f", "streamhash", "-hash", "md5", "pipe:1"])
        .args(["-c", "copy"])
        .output()
        .unwrap();
    assert!(told.status.success());
    String::from_utf8(told.stdout).unwrap()
}

/// Everything of the project, without the numbers of its parts.
fn told(state: &AppState) -> String {
    let (project, _) = renumbered(state.edit.project.clone(), 0);
    let files: Vec<_> = project
        .assets
        .iter()
        .map(|a| (a.id, &a.name, a.duration, a.size))
        .collect();
    format!(
        "{files:#?}\n{:#?}\n{}\n{:?}",
        project.timeline, state.edit.output_name, state.settings.edit.fonts
    )
}

struct Stage {
    rig: Rig,
    folder: PathBuf,
}

impl Stage {
    fn edit(&self, action: E) {
        self.rig.app.dispatch(Action::Edit(action));
    }

    fn see<R>(&self, look: impl FnOnce(&AppState) -> R) -> R {
        self.rig.app.with_state(look)
    }

    fn project(&self) -> PathBuf {
        self.folder.join("projects/Holiday film.cliptera")
    }

    /// The button with the project's name and whether it is saved.
    fn button(&self) -> ElementHandle {
        let window = self.rig.app.window();
        ElementHandle::find_by_element_type_name(window, "ProjectButton")
            .next()
            .expect("the project's button")
    }

    fn says(&self) -> String {
        self.button().accessible_label().unwrap().to_string()
    }

    /// The text is shown somewhere in the window.
    fn shows(&self, text: &str) -> bool {
        !self.rig.find_all(text, AccessibleRole::Text).is_empty()
    }

    fn look(&self, name: &str) {
        self.rig.pump(Duration::from_millis(700));
        self.rig.shot(name);
    }

    fn export(&self, to: &str) {
        self.edit(E::Export);
        let done = |s: &AppState| s.edit.export.is_none();
        self.rig
            .wait_for(Duration::from_secs(180), "the export", done);
        let (failed, status, output) =
            self.see(|s| (s.edit.failed, s.edit.status.clone(), s.edit.output.clone()));
        assert!(!failed, "{status}");
        std::fs::copy(output.unwrap(), self.folder.join(to)).unwrap();
        self.rig.app.dispatch(Action::DismissNotice);
    }

    /// Opens the project from the menu's list of recent ones, as people do.
    fn open_recent(&self) {
        self.rig
            .wait("the recent projects", |s| !s.project.recent.is_empty());
        self.rig.click_element(&self.button());
        self.look("project-menu");
        self.rig.menu("Recent projects");
        self.rig.menu(&format!(
            "Holiday film  —  {}",
            self.folder.join("projects").display()
        ));
        self.rig.wait("the project", |s| s.project.path.is_some());
    }

    /// As the application ends after its window is closed.
    fn end(self) {
        assert!(self.rig.close(), "nothing is asked");
        assert_eq!(self.rig.errors(), Vec::<String>::new());
        drop(self.rig);
    }
}

fn make(stage: Stage) {
    let media = |name: &str| stage.folder.join("media").join(name);
    assert_eq!(stage.says(), "Project: Untitled project");
    let all = ["beach.mp4", "hills.mp4"].map(media);
    stage.edit(E::AddFiles(all.to_vec()));
    let rig = &stage.rig;
    rig.wait("the videos", |s| {
        s.edit.project.assets.len() == 2 && s.edit.importing.is_empty()
    });
    let hills = stage.see(|s| s.edit.project.assets[1].id);
    let beach = stage.see(|s| s.edit.project.assets[0].id);
    if stage.see(|s| s.edit.project.timeline.clips.len()) < 2 {
        stage.edit(E::Place(hills));
    }
    let clips: Vec<_> = stage.see(|s| {
        let clips = &s.edit.project.timeline.clips;
        clips.iter().map(|c| c.id).collect()
    });
    assert_eq!(clips.len(), 2);
    stage.edit(E::Select(Selected::Clip(clips[1])));
    stage.edit(E::Set(P::Speed, 1.5));
    stage.edit(E::Set(P::Volume, 0.6));
    stage.edit(E::Set(P::Saturation, 0.3));
    stage.edit(E::Set(P::FadeOut, 0.5));
    stage.edit(E::SetFilter(Filter::Warm));
    stage.edit(E::Flip);
    stage.edit(E::SetAspect(Aspect::Wide));
    stage.edit(E::SetFit(Fit::Fill));
    // Two videos with sound on top of the video at once, and music.
    for (asset, x) in [(hills, 0.8), (beach, 0.2)] {
        stage.edit(E::Seek(1.0));
        stage.edit(E::PlaceLayer(asset));
        let id = stage.see(|s| s.edit.project.timeline.layers.last().unwrap().id);
        stage.edit(E::MoveLayer(id, x, 0.25, 0.3));
        stage.edit(E::Set(P::LayerVolume, 0.4));
    }
    stage.edit(E::AddMusic(media("song.wav")));
    rig.wait("the music", |s| s.edit.project.timeline.music.is_some());
    stage.edit(E::Set(P::MusicVolume, 0.3));
    stage.edit(E::Seek(0.5));
    stage.edit(E::AddText);
    let text = stage.see(|s| s.edit.project.timeline.texts[0].id);
    stage.edit(E::TypeText(text, "Our summer\nby the sea".into()));
    stage.edit(E::StopTyping);
    stage.edit(E::Select(Selected::Text(text)));
    stage.edit(E::SetTextStyle(TextStyle::Box));
    stage.edit(E::SizeText(text, 0.5, 0.75, 0.12));
    stage.edit(E::TimeText(text, 0.5, 3.5));
    stage.edit(E::AddBlur);
    let blur = stage.see(|s| s.edit.project.timeline.blurs[0].id);
    stage.edit(E::PlaceBlur(blur, 0.4, 0.3, 0.2, 0.3));
    stage.edit(E::AddToHook(1.0, 2.0));
    stage.edit(E::OutputNameEdited("summer".into()));
    let mut fonts = stage.see(|s| s.settings.edit);
    fonts.fonts.latin = LatinFont::Anton;
    rig.app.dispatch(Action::SetEditSettings(fonts));
    stage.edit(E::Seek(2.0));
    assert_eq!(stage.says(), "Project: Untitled project, Unsaved");
    stage.look("project-unsaved");

    // Closing now would lose it: Cliptera asks, and stays.
    assert!(!rig.close());
    rig.pump(Duration::from_millis(200));
    assert!(stage.shows("Save this project?"));
    stage.look("project-ask");
    rig.click("Keep working");
    assert!(rig.visible() && !stage.shows("Save this project?"));

    // The system's dialog answers with a file.
    let save = ProjectAction::SaveAs(stage.project());
    rig.app.dispatch(Action::Project(save));
    rig.wait("the project to be saved", |s| !s.project.saving);
    assert_eq!(stage.says(), "Project: Holiday film, Saved");
    stage.look("project-saved");
    // From then on Ctrl+S is enough.
    let size = || std::fs::metadata(stage.project()).unwrap().len();
    let before = size();
    stage.edit(E::Select(Selected::Nothing));
    stage.edit(E::Seek(3.0));
    stage.edit(E::Split);
    assert_eq!(stage.says(), "Project: Holiday film, Unsaved");
    rig.ctrl("s");
    rig.wait("the project to be saved again", |s| {
        !s.project.saving && !s.project.unsaved
    });
    assert!(size() > before, "one clip more");
    std::fs::write(stage.folder.join("made.txt"), stage.see(told)).unwrap();
    stage.export("made.mp4");
    stage.end();
}

fn reopen(stage: Stage) {
    assert!(stage.see(|s| s.edit.project.timeline.clips.is_empty()));
    assert!(stage.see(|s| s.project.found.is_empty()));
    let latin = stage.see(|s| s.settings.edit.fonts.latin);
    assert_ne!(latin, LatinFont::Anton, "a Cliptera that knows nothing");
    stage.open_recent();
    let made = std::fs::read_to_string(stage.folder.join("made.txt")).unwrap();
    let now = stage.see(told);
    assert!(now == made, "made:\n{made}\nopened:\n{now}");
    assert_eq!(stage.says(), "Project: Holiday film, Saved");
    let rig = &stage.rig;
    rig.wait("the preview", |s| {
        s.edit.preview_error.is_none() && !s.edit.thumbs.is_empty()
    });
    stage.look("project-reopened");
    stage.export("reopened.mp4");

    // It is edited on, with undo and redo.
    let clips = |s: &AppState| s.edit.project.timeline.clips.len();
    let before = stage.see(clips);
    stage.edit(E::Select(Selected::Nothing));
    stage.edit(E::Seek(0.7));
    stage.edit(E::Split);
    assert_eq!(stage.see(clips), before + 1);
    assert!(stage.see(|s| s.project.unsaved));
    rig.ctrl("z");
    assert_eq!(stage.see(clips), before);
    assert!(!stage.see(|s| s.project.unsaved), "as it is saved");
    rig.ctrl("y");
    assert_eq!(stage.see(clips), before + 1);
    rig.ctrl("z");
    stage.end();
}

fn crash(stage: Stage) {
    stage.open_recent();
    stage.edit(E::SetAspect(Aspect::Square));
    stage.edit(E::SetFit(Fit::Blur));
    let kept = stage.folder.join("data/recovery");
    let is_kept = || {
        let mut all = std::fs::read_dir(&kept).into_iter().flatten().flatten();
        all.any(|e| e.path().extension().is_some_and(|x| x == "unsaved"))
    };
    for _ in 0..100 {
        if is_kept() {
            break;
        }
        stage.rig.pump(Duration::from_millis(100));
    }
    assert!(is_kept());
    std::fs::write(stage.folder.join("edited.txt"), stage.see(told)).unwrap();
    std::fs::write(stage.folder.join(ENDED), "").unwrap();
    // Nothing is closed, saved or cleaned up.
    std::process::abort();
}

fn recover(stage: Stage) {
    let rig = &stage.rig;
    rig.wait("the unsaved work", |s| !s.project.found.is_empty());
    assert!(stage.shows("Restore your unsaved project?"));
    stage.look("project-recovery");
    let on_disk = std::fs::read(stage.project()).unwrap();
    rig.click("Restore");
    let edited = std::fs::read_to_string(stage.folder.join("edited.txt")).unwrap();
    let now = stage.see(told);
    assert!(now == edited, "edited:\n{edited}\nrestored:\n{now}");
    assert_eq!(stage.says(), "Project: Holiday film, Unsaved");
    assert!(!stage.shows("Restore your unsaved project?"));
    let now = std::fs::read(stage.project()).unwrap();
    assert!(now == on_disk, "only saving changes the project's file");
    stage.look("project-restored");
    rig.ctrl("s");
    rig.wait("the project to be saved", |s| {
        !s.project.saving && !s.project.unsaved
    });
    stage.end();
}

fn relink(stage: Stage) {
    let moved = |name: &str| stage.folder.join("elsewhere").join(name);
    stage.open_recent();
    assert_eq!(stage.see(|s| s.edit.missing.len()), 2);
    let find = |name: &str| stage.rig.find_all(name, AccessibleRole::Button).len();
    assert_eq!((find("Find beach.mp4"), find("Find hills.mp4")), (1, 1));
    stage.look("project-missing");
    // The system's dialog answers with one; the other is beside it.
    let id = stage.see(|s| {
        let mut assets = s.edit.project.assets.iter();
        assets.find(|a| a.name == "beach.mp4").unwrap().id
    });
    let find = ProjectAction::Relink(id, moved("beach.mp4"));
    stage.rig.app.dispatch(Action::Project(find));
    stage
        .rig
        .wait("the files to be found", |s| s.edit.missing.is_empty());
    assert!(stage.see(|s| s.project.unsaved && s.edit.preview_error.is_none()));
    stage.look("project-found");
    stage.rig.ctrl("s");
    stage
        .rig
        .wait("the project to be saved", |s| !s.project.unsaved);
    stage.export("found.mp4");
    stage.end();
}

/// One Cliptera of the test below, in a process of its own.
#[test]
#[ignore = "started by the test below"]
fn stage() {
    let Some(name) = std::env::var_os(STAGE) else {
        return;
    };
    let folder = PathBuf::from(std::env::var_os(FOLDER).unwrap());
    let rig = Rig::new(None, |_, s| s.theme = ThemeMode::Dark).expect("the tools are here");
    rig.resize(1280.0, 800.0);
    rig.tab("Edit");
    let stage = Stage { rig, folder };
    match name.to_str().unwrap() {
        "make" => make(stage),
        "reopen" => reopen(stage),
        "crash" => crash(stage),
        "recover" => recover(stage),
        "relink" => relink(stage),
        other => panic!("{other}"),
    }
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn a_real_project_comes_back_after_closing_and_after_a_crash() {
    if !Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("Skipping: media tools are missing");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    for name in ["media", "projects"] {
        std::fs::create_dir(folder.join(name)).unwrap();
    }
    let media = |name: &str| folder.join("media").join(name);
    for (name, picture, tone) in [
        ("beach.mp4", "testsrc2=s=640x360:r=30:d=4", "sine=440:d=4"),
        ("hills.mp4", "smptebars=s=640x360:r=30:d=4", "sine=880:d=4"),
    ] {
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                picture,
                "-f",
                "lavfi",
                "-i",
                tone,
                "-pix_fmt",
                "yuv420p",
                "-g",
                "30",
                "-shortest",
            ],
            &media(name),
        );
    }
    ffmpeg(&["-f", "lavfi", "-i", "sine=220:d=6"], &media("song.wav"));
    let original = std::fs::read(media("beach.mp4")).unwrap();

    let run = |stage: &str| {
        println!("== {stage}");
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "stage", "--ignored", "--nocapture"])
            .env(STAGE, stage)
            .env(FOLDER, folder)
            .env("CLIPTERA_TEST_DATA", folder.join("data"))
            .status()
            .unwrap()
    };
    assert!(run("make").success());
    if !folder.join("made.mp4").exists() {
        eprintln!("Skipping: libmpv is missing");
        return;
    }
    assert!(run("reopen").success());
    assert_eq!(
        heard_and_seen(&folder.join("reopened.mp4")),
        heard_and_seen(&folder.join("made.mp4")),
        "the project opened makes the same video"
    );
    assert!(!run("crash").success());
    assert!(folder.join(ENDED).exists(), "it ended where it should");
    assert!(run("recover").success());

    std::fs::create_dir(folder.join("elsewhere")).unwrap();
    for name in ["beach.mp4", "hills.mp4"] {
        std::fs::rename(media(name), folder.join("elsewhere").join(name)).unwrap();
    }
    assert!(run("relink").success());
    let now = std::fs::read(folder.join("elsewhere/beach.mp4")).unwrap();
    assert!(now == original, "media is only ever read");
}
