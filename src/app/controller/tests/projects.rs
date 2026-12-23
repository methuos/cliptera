//! Edit's projects, through the controller, with files on the disk.

use super::*;
use crate::app::editor::{EditAction as E, EditParam, Selected};
use crate::app::project::{Asking, ProjectAction as P};
use crate::domain::editor::{Aspect, Asset, EditClip, Filter, Fit, Id, TextStyle, Timeline};
use crate::domain::fonts::LatinFont;
use crate::infrastructure::projects::FileProjectStore;
use crate::services::project::ProjectService;

/// Kept this soon in tests.
const SOON: Duration = Duration::from_millis(20);

struct Desk {
    dir: tempfile::TempDir,
    h: Harness,
}

/// A Cliptera in Edit whose projects are kept in `data`.
pub(super) fn cliptera(data: &Path) -> Harness {
    let mut h = Harness::new(vec!["ffprobe", "ffmpeg"], Ok(bare_media("x.mp4", 1_000)));
    h.settle_tools(2);
    let store = Arc::new(FileProjectStore::new(data.to_path_buf()));
    let service = ProjectService::new(store, h.background.clone()).keeping_after(SOON);
    h.controller.set_projects(service);
    h.controller.dispatch(Action::SetMode(AppMode::Edit));
    h
}

impl Harness {
    fn project(&mut self, action: P) -> Update {
        self.controller.dispatch(Action::Project(action))
    }

    fn do_edit(&mut self, action: E) -> Update {
        self.controller.dispatch(Action::Edit(action))
    }

    fn timeline(&self) -> &Timeline {
        &self.controller.state.edit.project.timeline
    }

    fn unsaved(&self) -> bool {
        self.controller.state.project.unsaved
    }

    fn add(&mut self, path: PathBuf) -> Id {
        self.do_edit(E::AddFiles(vec![path.clone()]));
        self.pump_until(|s| s.edit.importing.is_empty());
        let mut assets = self.controller.state.edit.project.assets.iter();
        assets.find(|a| a.path == path).unwrap().id
    }

    fn save_as(&mut self, path: &Path) {
        self.project(P::SaveAs(path.to_path_buf()));
        assert!(self.controller.state.project.saving);
        self.pump_until(|s| !s.project.saving);
    }

    fn open(&mut self, path: &Path) {
        self.project(P::Open(path.to_path_buf()));
        self.pump_until(|s| !s.project.opening);
    }

    /// Lets everything asked for in the background come back.
    fn rest(&mut self) {
        while let Some(event) = self.events.recv_timeout(Duration::from_millis(120)) {
            self.controller.dispatch(Action::Service(event));
        }
    }
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let h = cliptera(&dir.path().join("data"));
        Self { dir, h }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn file(&self, name: &str) -> PathBuf {
        video_file(&self.dir, name)
    }

    /// Another Cliptera, opened after this one closed or ended.
    fn again(&mut self, closed: bool) {
        if closed {
            self.h.controller.shutdown();
        }
        let next = cliptera(&self.path("data"));
        // The first is still there until now: as two windows would be.
        self.h = next;
    }

    /// Waits for background work to bring about what is expected.
    fn until(&mut self, what: &str, done: impl Fn(&Desk) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(std::time::Instant::now() < deadline, "{what}");
            self.h.rest();
        }
    }

    fn until_kept(&mut self, count: usize) {
        self.until("what is kept", |desk| desk.kept() == count);
    }

    fn until_recent(&mut self, paths: &[PathBuf]) {
        let recent = |desk: &Desk| desk.h.controller.state.project.recent.clone();
        self.until("the recent projects", |desk| recent(desk) == paths);
    }

    /// What is kept in case Cliptera ends.
    fn kept(&self) -> usize {
        std::fs::read_dir(self.path("data/recovery")).map_or(0, |all| {
            let names = all.flatten().map(|e| e.file_name());
            names
                .filter(|n| n.to_string_lossy().ends_with(".unsaved"))
                .count()
        })
    }
}

/// Two clips, two layers with sound, music, texts, a blur and a hook, each
/// with settings of its own.
fn fill(desk: &mut Desk) {
    let (a, b) = (desk.file("a.mp4"), desk.file("b.mp4"));
    let (song, logo) = (desk.file("song.mp3"), desk.file("logo.png"));
    let h = &mut desk.h;
    let first = h.add(a);
    let second = h.add(b);
    h.do_edit(E::Place(second));
    let clip = h.timeline().clips[0].id;
    h.do_edit(E::Select(Selected::Clip(clip)));
    for (param, value) in [
        (EditParam::Speed, 2.0),
        (EditParam::Volume, 0.4),
        (EditParam::Brightness, 0.2),
        (EditParam::Contrast, -0.3),
        (EditParam::Saturation, 0.5),
        (EditParam::FadeIn, 0.7),
        (EditParam::FadeOut, 1.2),
    ] {
        h.do_edit(E::Set(param, value));
    }
    h.do_edit(E::SetFilter(Filter::Vintage));
    h.do_edit(E::Rotate);
    h.do_edit(E::Flip);
    h.do_edit(E::Trim(clip, 0.5, -0.25));
    h.do_edit(E::SetAspect(Aspect::Tall));
    h.do_edit(E::SetFit(Fit::Fill));
    // On top: two videos with sound at once, and a picture.
    h.do_edit(E::Seek(1.0));
    for (asset, volume) in [(first, 0.3), (second, 1.5)] {
        h.do_edit(E::PlaceLayer(asset));
        h.do_edit(E::Set(EditParam::LayerVolume, volume));
        h.do_edit(E::Set(EditParam::LayerOpacity, 0.5));
    }
    h.do_edit(E::AddLayers(vec![logo]));
    h.pump_until(|s| s.edit.importing.is_empty());
    h.do_edit(E::AddMusic(song));
    h.pump_until(|s| s.edit.project.timeline.music.is_some());
    h.do_edit(E::Set(EditParam::MusicVolume, 0.25));
    h.do_edit(E::SetMusicFade(false));
    for (words, style) in [("One\ntwo", TextStyle::Box), ("مرحبا", TextStyle::Plain)] {
        h.do_edit(E::AddText);
        let id = h.timeline().texts.last().unwrap().id;
        h.do_edit(E::TypeText(id, words.into()));
        h.do_edit(E::StopTyping);
        h.do_edit(E::Select(Selected::Text(id)));
        h.do_edit(E::SetTextStyle(style));
        h.do_edit(E::SetTextColor(3));
        h.do_edit(E::SizeText(id, 0.3, 0.6, 0.15));
        h.do_edit(E::TimeText(id, 2.0, 4.5));
    }
    h.do_edit(E::AddBlur);
    let blur = h.timeline().blurs[0].id;
    h.do_edit(E::PlaceBlur(blur, 0.4, 0.4, 0.3, 0.2));
    h.do_edit(E::Set(EditParam::BlurStrength, 0.8));
    h.do_edit(E::AddToHook(0.5, 2.0));
    let moment = h.timeline().hook[0].id;
    h.do_edit(E::PlaceMoment(moment, 0.0, 0.5));
    h.do_edit(E::OutputNameEdited("My film".into()));
    h.do_edit(E::Seek(3.0));
}

/// The timeline without its numbers, which are new each time it is opened.
fn told(h: &Harness) -> String {
    let edit = &h.controller.state.edit;
    let (project, _) = crate::domain::project::renumbered(edit.project.clone(), 0);
    let files: Vec<_> = project.assets.iter().map(|a| (a.id, &a.path)).collect();
    format!("{files:#?} {:#?} {}", project.timeline, edit.output_name)
}

#[test]
fn a_project_is_saved_and_opened_by_another_cliptera() {
    let mut desk = Desk::new();
    assert!(!desk.h.unsaved(), "an empty project needs no saving");
    fill(&mut desk);
    assert!(desk.h.unsaved());
    desk.h
        .controller
        .update_settings(|s| s.edit.fonts.latin = LatinFont::Anton);
    let path = desk.path("film.cliptera");
    desk.h.save_as(&desk.path("film"));
    let state = &desk.h.controller.state;
    assert_eq!(state.project.path.as_deref(), Some(path.as_path()));
    assert_eq!(state.project.name().as_deref(), Some("film"));
    assert_eq!(
        (state.edit.status.as_str(), state.edit.failed),
        ("Project saved", false)
    );
    assert!(!desk.h.unsaved());
    let before = told(&desk.h);
    let a = std::fs::read(desk.path("a.mp4")).unwrap();

    desk.again(true);
    desk.h.rest();
    assert!(desk.h.timeline().clips.is_empty(), "every start is empty");
    desk.until_recent(std::slice::from_ref(&path));
    desk.h.controller.dispatch(Action::SetMode(AppMode::Clip));
    desk.h.open(&path);
    let state = &desk.h.controller.state;
    assert_eq!(state.mode, AppMode::Edit, "it is shown");
    assert!(!state.edit.failed, "{}", state.edit.status);
    assert_eq!(told(&desk.h), before);
    assert_eq!(state.edit.position, 3.0);
    assert_eq!(state.settings.edit.fonts.latin, LatinFont::Anton);
    assert!(!desk.h.unsaved());
    assert!(state.edit.undo.is_empty());
    // Its preview is loaded and its pictures asked for.
    desk.h.rest();
    let edit = &desk.h.controller.state.edit;
    assert!(edit.project.assets[0].id > 0 && !edit.thumbs.is_empty());
    assert_eq!(edit.pictures.len(), 1);
    // The media was only ever read.
    assert_eq!(std::fs::read(desk.path("a.mp4")).unwrap(), a);
}

#[test]
fn undo_and_redo_go_on_in_a_project_that_was_opened() {
    let mut desk = Desk::new();
    fill(&mut desk);
    let path = desk.path("film.cliptera");
    desk.h.save_as(&path);
    desk.again(true);
    desk.h.open(&path);
    let opened = desk.h.timeline().clone();
    // Undo never reaches into the time before it was opened.
    assert_eq!(desk.h.do_edit(E::Undo), Update::Nothing);
    desk.h.do_edit(E::Seek(1.0));
    desk.h.do_edit(E::Split);
    desk.h.do_edit(E::SetAspect(Aspect::Square));
    let edited = desk.h.timeline().clone();
    assert!(desk.h.unsaved());
    desk.h.do_edit(E::Undo);
    desk.h.do_edit(E::Undo);
    assert_eq!(desk.h.timeline(), &opened);
    // Back at what is saved, there is nothing to save.
    assert!(!desk.h.unsaved());
    desk.h.do_edit(E::Redo);
    desk.h.do_edit(E::Redo);
    assert_eq!(desk.h.timeline(), &edited);
    assert!(desk.h.unsaved());
    // Saved over itself, then opened: the edited one.
    desk.h.project(P::Save);
    desk.h.pump_until(|s| !s.project.saving);
    let saved = told(&desk.h);
    desk.again(true);
    desk.h.open(&path);
    assert_eq!(told(&desk.h), saved);
}

#[test]
fn looking_around_is_nothing_to_save_and_each_change_is() {
    let mut desk = Desk::new();
    fill(&mut desk);
    desk.h.save_as(&desk.path("film"));
    let h = &mut desk.h;
    h.do_edit(E::Seek(0.5));
    h.do_edit(E::Zoom(3.0));
    h.do_edit(E::SetVolume(0.2));
    let text = h.timeline().texts[0].id;
    h.do_edit(E::Select(Selected::Text(text)));
    h.do_edit(E::Copy);
    assert!(!h.unsaved());
    let changes: Vec<(E, E)> = vec![
        (
            E::OutputNameEdited("Other".into()),
            E::OutputNameEdited("My film".into()),
        ),
        (E::TypeText(text, "New".into()), E::Undo),
        (E::MoveText(text, 0.9, 0.9), E::Undo),
        (E::SetFit(Fit::Bars), E::Undo),
        (E::AddBlur, E::Undo),
    ];
    for (change, back) in changes {
        h.do_edit(change.clone());
        assert!(h.unsaved(), "{change:?}");
        h.do_edit(back);
        assert!(!h.unsaved(), "back from {change:?}");
    }
    // Its texts look otherwise in another font.
    let mut look = h.controller.state.settings.edit;
    look.fonts.latin = LatinFont::BebasNeue;
    h.controller.dispatch(Action::SetEditSettings(look));
    assert!(h.unsaved());
}

#[test]
fn unsaved_work_is_asked_about_before_it_goes() {
    let mut desk = Desk::new();
    let a = desk.file("a.mp4");
    let other = desk.path("other.cliptera");
    desk.h.save_as(&other);
    // Nothing to lose: nothing is asked.
    desk.h.project(P::New);
    assert_eq!(desk.h.controller.state.project.path, None);
    desk.h.add(a.clone());
    assert!(desk.h.unsaved());

    // Staying changes nothing.
    desk.h.project(P::New);
    let asking = |h: &Harness| h.controller.state.project.asking.clone();
    assert_eq!(asking(&desk.h), Some(Asking::New));
    desk.h.project(P::Stay);
    assert_eq!(asking(&desk.h), None);
    assert_eq!(desk.h.timeline().clips.len(), 1);

    // Another project is opened only once this one is saved.
    desk.h.project(P::Open(other.clone()));
    assert_eq!(asking(&desk.h), Some(Asking::Open(other.clone())));
    assert_eq!(desk.h.timeline().clips.len(), 1);
    let film = desk.path("film.cliptera");
    desk.h.project(P::SaveAs(film.clone()));
    desk.h
        .pump_until(|s| s.project.path.as_ref() == Some(&other));
    assert!(desk.h.timeline().clips.is_empty());
    desk.h.open(&film);
    assert_eq!(desk.h.timeline().clips.len(), 1);

    // Saving that fails keeps the work, and what waited doesn't happen.
    desk.h.do_edit(E::Split);
    desk.h.do_edit(E::SetFit(Fit::Fill));
    desk.h.project(P::New);
    desk.h.project(P::SaveAs(desk.path("gone/film.cliptera")));
    desk.h.pump_until(|s| !s.project.saving);
    assert_eq!(asking(&desk.h), None);
    assert!(desk.h.unsaved());
    assert_eq!(desk.h.timeline().fit, Fit::Fill);
    let notice = desk.h.controller.state.notice.clone().unwrap();
    assert_eq!(notice.title, "The project was not saved");

    // Given up, it goes, and its file stays as it was saved.
    desk.h.project(P::New);
    desk.h.project(P::Discard);
    assert!(desk.h.timeline().clips.is_empty() && !desk.h.unsaved());
    desk.h.open(&film);
    assert_eq!(desk.h.timeline().fit, Fit::Bars);

    // Closing asks too.
    desk.h.project(P::Leave);
    assert!(desk.h.controller.state.project.leave, "nothing to ask");
    desk.h.controller.state.project.leave = false;
    desk.h.do_edit(E::SetFit(Fit::Fill));
    desk.h.project(P::Leave);
    assert!(!desk.h.controller.state.project.leave);
    desk.h.project(P::Save);
    desk.h.pump_until(|s| s.project.leave);
}

#[test]
fn a_name_without_its_extension_never_replaces_a_project_unasked() {
    let mut desk = Desk::new();
    desk.h.save_as(&desk.path("film.cliptera"));
    let a = desk.file("a.mp4");
    desk.h.add(a);
    let before = std::fs::read(desk.path("film.cliptera")).unwrap();
    desk.h.project(P::SaveAs(desk.path("film")));
    assert!(!desk.h.controller.state.project.saving);
    assert!(desk.h.unsaved());
    let notice = desk.h.controller.state.notice.clone().unwrap();
    assert!(notice.detail.contains("film.cliptera"), "{}", notice.detail);
    assert_eq!(std::fs::read(desk.path("film.cliptera")).unwrap(), before);
    // Chosen as it is, its dialog asked.
    desk.h.save_as(&desk.path("film.cliptera"));
    assert!(!desk.h.unsaved());
}

#[test]
fn a_project_that_cannot_be_opened_leaves_the_open_one_alone() {
    let mut desk = Desk::new();
    let a = desk.file("a.mp4");
    desk.h.add(a);
    let film = desk.path("film.cliptera");
    desk.h.save_as(&film);
    let bad = desk.path("bad.cliptera");
    let newer = r#"{"format":"cliptera-project","version":99}"#;
    for (bytes, says) in [
        (&b"\x00\x01\x02"[..], "damaged"),
        (&std::fs::read(&film).unwrap()[..200], "damaged"),
        (newer.as_bytes(), "newer Cliptera"),
    ] {
        std::fs::write(&bad, bytes).unwrap();
        desk.h.open(&bad);
        let state = &desk.h.controller.state;
        let notice = state.notice.clone().unwrap();
        assert_eq!(notice.title, "The project can't be opened");
        assert!(notice.detail.contains(says), "{}", notice.detail);
        assert_eq!(state.project.path.as_ref(), Some(&film));
        assert_eq!(state.edit.project.timeline.clips.len(), 1);
        assert_eq!(std::fs::read(&bad).unwrap(), bytes, "left as it is");
    }
    // One that is gone leaves the list of recent projects.
    let gone = desk.path("gone.cliptera");
    std::fs::copy(&film, &gone).unwrap();
    desk.h.open(&gone);
    desk.until_recent(&[gone.clone(), film.clone()]);
    std::fs::remove_file(&gone).unwrap();
    desk.h.open(&gone);
    desk.until_recent(&[film]);
    desk.h.project(P::ForgetRecent);
    desk.until_recent(&[]);
}

#[test]
fn missing_media_is_named_and_found_again() {
    let mut desk = Desk::new();
    fill(&mut desk);
    let film = desk.path("film.cliptera");
    desk.h.save_as(&film);
    let before = desk.h.timeline().length();
    desk.h.controller.shutdown();
    // The files are moved to another folder, all but one.
    std::fs::create_dir(desk.path("moved")).unwrap();
    for name in ["a.mp4", "b.mp4", "logo.png"] {
        std::fs::rename(desk.path(name), desk.path(&format!("moved/{name}"))).unwrap();
    }
    desk.again(false);
    desk.h.open(&film);
    let edit = &desk.h.controller.state.edit;
    assert_eq!(edit.missing.len(), 3);
    assert!(edit.failed);
    assert_eq!(
        edit.status,
        "3 files are missing: press Find beside them in the media"
    );
    let error = edit.preview_error.clone().unwrap();
    assert!(error.contains("a.mp4 is missing"), "{error}");
    // Everything is still in the project, to be saved again as it is.
    assert_eq!(edit.project.timeline.length(), before);
    assert!(!desk.h.unsaved());
    desk.h.do_edit(E::Export);
    assert!(desk.h.controller.state.edit.export.is_none());

    // Not just any file: one that can't be what the project used is refused.
    let id = |h: &Harness, name: &str| {
        let mut assets = h.controller.state.edit.project.assets.iter();
        assets.find(|a| a.name == name).unwrap().id
    };
    let a = id(&desk.h, "a.mp4");
    let song = desk.path("song.mp3");
    desk.h.project(P::Relink(a, song));
    desk.h.pump_until(|s| s.edit.importing.is_empty());
    let edit = &desk.h.controller.state.edit;
    assert_eq!(
        edit.status,
        "song.mp3 can't be used for a.mp4: it has no picture"
    );
    assert_eq!(edit.missing.len(), 3);

    // The others are in the folder where one is found.
    desk.h.project(P::Relink(a, desk.path("moved/a.mp4")));
    desk.h.pump_until(|s| s.edit.importing.is_empty());
    let edit = &desk.h.controller.state.edit;
    assert!(edit.missing.is_empty(), "{:?}", edit.missing);
    assert_eq!(edit.preview_error, None);
    assert_eq!(id(&desk.h, "a.mp4"), a, "its clips are still its own");
    assert_eq!(desk.h.timeline().length(), before);
    assert!(desk.h.unsaved(), "where they are now isn't saved yet");
    desk.h.project(P::Save);
    desk.h.pump_until(|s| !s.project.saving);
    desk.again(true);
    desk.h.open(&film);
    assert!(desk.h.controller.state.edit.missing.is_empty());
}

#[test]
fn a_file_found_that_is_a_little_shorter_leaves_a_project_that_opens() {
    let mut desk = Desk::new();
    let file = desk.file("a.mp4");
    let file = desk.h.add(file);
    desk.h.edit(E::Place(file));
    let clip = desk.h.timeline().clips[0].id;
    // The last tenth of a second, and before that more of it.
    desk.h.edit(E::Trim(clip, 9.9, 0.0));
    desk.h.edit(E::Trim(clip, -4.0, 0.0));
    desk.h.edit(E::Undo);
    let asset = desk.h.controller.state.edit.project.assets[0].clone();
    assert_eq!(desk.h.timeline().clips[0].end, asset.duration);
    let shorter = Asset {
        path: desk.file("b.mp4"),
        duration: asset.duration - 0.1,
        ..asset.clone()
    };
    desk.h.controller.put_instead(asset.id, shorter);
    let edit = &desk.h.controller.state.edit;
    assert!(!edit.failed, "{}", edit.status);
    let within = |clip: &EditClip| 0.0 <= clip.start && clip.end <= asset.duration - 0.1;
    let mut all = std::iter::once(&edit.project.timeline)
        .chain(&edit.undo)
        .chain(&edit.redo);
    assert!(all.all(|t| t.clips.iter().all(|c| within(c) && c.length() > 0.09)));
    let film = desk.path("film.cliptera");
    desk.h.save_as(&film);
    let saved = desk.h.timeline().clone();
    desk.again(true);
    desk.h.open(&film);
    assert_eq!(*desk.h.timeline(), saved);
}

#[test]
fn a_project_and_its_media_can_be_moved_together() {
    let mut desk = Desk::new();
    std::fs::create_dir_all(desk.path("one/videos")).unwrap();
    let a = desk.file("one/videos/a.mp4");
    desk.h.add(a);
    desk.h.save_as(&desk.path("one/film.cliptera"));
    desk.h.controller.shutdown();
    std::fs::rename(desk.path("one"), desk.path("two")).unwrap();
    desk.again(false);
    desk.h.open(&desk.path("two/film.cliptera"));
    let edit = &desk.h.controller.state.edit;
    assert!(edit.missing.is_empty());
    assert_eq!(edit.project.assets[0].path, desk.path("two/videos/a.mp4"));
}

#[test]
fn unsaved_work_is_restored_after_cliptera_ended_early() {
    let mut desk = Desk::new();
    fill(&mut desk);
    let film = desk.path("film.cliptera");
    desk.h.save_as(&film);
    desk.until_kept(0);
    let on_disk = std::fs::read(&film).unwrap();
    desk.h.do_edit(E::SetAspect(Aspect::Square));
    desk.h.do_edit(E::SetFit(Fit::Blur));
    desk.until_kept(1);
    assert_eq!(
        std::fs::read(&film).unwrap(),
        on_disk,
        "never the project's file"
    );
    let edited = told(&desk.h);

    // Another window opened meanwhile isn't told about work going on.
    let mut other = cliptera(&desk.path("data"));
    other.rest();
    assert!(other.controller.state.project.found.is_empty());
    drop(other);

    // It ends without a word: nothing is shut down.
    desk.h.controller.projects = None;
    desk.again(false);
    desk.h.pump_until(|s| !s.project.found.is_empty());
    let found = &desk.h.controller.state.project.found[0];
    assert_eq!(found.path.as_ref(), Some(&film));
    // Not now: asked again at the next start.
    desk.h.project(P::NotNow);
    assert!(desk.h.controller.state.project.found.is_empty());
    desk.again(true);
    desk.h.pump_until(|s| !s.project.found.is_empty());

    desk.h.project(P::Restore);
    assert_eq!(told(&desk.h), edited);
    let state = &desk.h.controller.state;
    assert_eq!(state.project.path.as_ref(), Some(&film));
    assert!(desk.h.unsaved(), "it isn't in its file");
    assert_eq!(std::fs::read(&film).unwrap(), on_disk);
    desk.until_kept(1);
    // Undo doesn't make it look saved, and saving ends it.
    desk.h.project(P::Save);
    desk.h.pump_until(|s| !s.project.saving);
    desk.until_kept(0);
    assert_ne!(std::fs::read(&film).unwrap(), on_disk);
    desk.again(true);
    desk.h.rest();
    assert!(desk.h.controller.state.project.found.is_empty());
}

#[test]
fn closing_leaves_unsaved_work_only_if_nobody_gave_it_up() {
    let mut desk = Desk::new();
    let a = desk.file("a.mp4");
    desk.h.add(a.clone());
    desk.until_kept(1);
    // The system ends Cliptera: nobody was asked.
    desk.again(true);
    desk.h.pump_until(|s| !s.project.found.is_empty());
    assert_eq!(desk.h.controller.state.project.found[0].path, None);
    desk.h.project(P::ForgetFound);
    desk.until_kept(0);

    // Asked, and given up.
    desk.h.add(a);
    desk.h.rest();
    desk.h.project(P::Leave);
    desk.h.project(P::Discard);
    assert!(desk.h.controller.state.project.leave);
    desk.again(true);
    desk.h.rest();
    assert!(desk.h.controller.state.project.found.is_empty());
    assert_eq!(desk.kept(), 0);
}

#[test]
fn videos_that_come_by_themselves_are_nothing_to_ask_about() {
    let mut desk = Desk::new();
    let (clip, other) = (desk.file("clip.mp4"), desk.file("other.mp4"));
    desk.h.controller.dispatch(Action::SetMode(AppMode::Clip));
    desk.h.controller.saved_to_edit(&[clip]);
    desk.h.pump_until(|s| s.edit.importing.is_empty());
    // On the empty timeline by itself, as ever.
    assert_eq!(desk.h.timeline().clips.len(), 1);
    assert!(!desk.h.unsaved());
    desk.h.project(P::Leave);
    assert!(desk.h.controller.state.project.leave, "closes at once");
    // Edited, it is; and stays so when another comes.
    desk.h.do_edit(E::SetAspect(Aspect::Tall));
    assert!(desk.h.unsaved());
    desk.h.controller.saved_to_edit(&[other]);
    desk.h.pump_until(|s| s.edit.importing.is_empty());
    assert!(desk.h.unsaved());
    desk.h.do_edit(E::Undo);
}

#[test]
fn a_project_dropped_or_chosen_among_videos_is_opened() {
    let mut desk = Desk::new();
    let a = desk.file("a.mp4");
    desk.h.add(a);
    let film = desk.path("film.cliptera");
    desk.h.save_as(&film);
    desk.h.project(P::New);
    for action in [
        Action::OpenDroppedFiles(vec![film.clone()]),
        Action::Edit(E::OpenFiles(vec![film.clone()])),
        Action::Edit(E::AddFiles(vec![film.clone()])),
    ] {
        desk.h.controller.dispatch(action);
        desk.h
            .pump_until(|s| s.project.path.as_ref() == Some(&film));
        assert_eq!(desk.h.timeline().clips.len(), 1);
        desk.h.project(P::New);
    }
    // Not while an export runs from what is open.
    desk.h.controller.state.edit.export = Some(0.5);
    desk.h.project(P::Open(film));
    assert!(!desk.h.controller.state.project.opening);
}

#[test]
fn what_was_read_for_the_last_project_never_reaches_the_next() {
    let mut desk = Desk::new();
    let (a, b) = (desk.file("a.mp4"), desk.file("b.mp4"));
    desk.h.add(a);
    let last = desk.h.controller.state.edit.project.next_id;
    // Still being read when the project is given up.
    desk.h.do_edit(E::AddFiles(vec![b]));
    desk.h.project(P::New);
    desk.h.project(P::Discard);
    desk.h.rest();
    let edit = &desk.h.controller.state.edit;
    assert!(edit.project.assets.is_empty() && edit.importing.is_empty());
    assert!(edit.thumbs.is_empty());
    assert!(edit.project.next_id >= last);
    assert!(!desk.h.unsaved());
}
