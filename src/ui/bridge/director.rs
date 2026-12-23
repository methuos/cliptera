//! Speaker View: its callbacks, and what of its state the window shows.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use slint::{Color, SharedString};

use super::director_results as results;
use super::edit::{clock, update};
use super::*;
use crate::app::controller::thumb_key;
use crate::app::director::{DirectorAction, DirectorState};
use crate::app::state::{AppMode, AppState};
use crate::domain::director::{
    area_at, Area, Cast, Change, Composed, DirectorSettings, Framing, Key, Project, Quality,
    Rhythm, Shape, Shot, Synced, View, Why,
};
use crate::domain::media::file_name_lossy;
use crate::services::director::Stage;
use crate::ui::generated as ui;
use crate::ui::i18n::{self, Translate};
use ui::{DirectorChoice, DirectorCommand, DirectorUi};

/// Everyone's own; white text can be read on all of them.
const TONES: [u32; 8] = [
    0x7c3aed, 0x0e7490, 0xb45309, 0xbe185d, 0x047857, 0x1d4ed8, 0xa21caf, 0x4d7c0f,
];
const TOGETHER: u32 = 0x475569;
const WHOLE: u32 = 0x334155;
/// Rows of speakers on the timeline; more share them.
const MOST_ROWS: usize = 4;

pub(super) struct DirectorModels {
    cameras: Rc<VecModel<ui::DirectorCameraView>>,
    counts: Rc<VecModel<ui::DirectorFactView>>,
    speakers: Rc<VecModel<ui::DirectorSpeakerView>>,
    onlookers: Rc<VecModel<ui::DirectorOnlookerView>>,
    measures: Rc<VecModel<ui::DirectorMeasureView>>,
    shot_facts: Rc<VecModel<ui::DirectorFactView>>,
    about_shot: Rc<VecModel<ui::DirectorFactView>>,
    output: Rc<VecModel<ui::DirectorFactView>>,
    doubts: Rc<VecModel<ui::DirectorDoubtView>>,
    stages: Rc<VecModel<ui::DirectorStageView>>,
    faces: Rc<VecModel<ui::DirectorFaceView>>,
    panes: Rc<VecModel<ui::DirectorPaneView>>,
    turns: Rc<VecModel<ui::DirectorTurnView>>,
    shots: Rc<VecModel<ui::DirectorShotView>>,
    keys: Rc<VecModel<ui::DirectorKeyView>>,
    images: RefCell<HashMap<usize, (Arc<VideoFrame>, Image)>>,
    /// Revision last shown.
    shown: Cell<Option<u64>>,
    /// How the shot at the playhead looks, until something changes.
    composed: RefCell<Option<(u64, u32, Composed)>>,
    /// The part of the timeline that is seen.
    seen: Cell<(f64, f64)>,
    /// The shot that `about_shot` is about, and the revision then.
    described: Cell<Option<(u64, u32)>>,
    same_next: Cell<bool>,
}

impl DirectorModels {
    /// Shows the whole project again next time, as in another language.
    pub(super) fn forget_shown(&self) {
        self.shown.set(None);
        self.described.set(None);
    }
}

impl Default for DirectorModels {
    fn default() -> Self {
        Self {
            cameras: Rc::default(),
            counts: Rc::default(),
            speakers: Rc::default(),
            onlookers: Rc::default(),
            measures: Rc::default(),
            shot_facts: Rc::default(),
            about_shot: Rc::default(),
            output: Rc::default(),
            doubts: Rc::default(),
            stages: Rc::default(),
            faces: Rc::default(),
            panes: Rc::default(),
            turns: Rc::default(),
            shots: Rc::default(),
            keys: Rc::default(),
            images: RefCell::default(),
            shown: Cell::new(None),
            composed: RefCell::default(),
            seen: Cell::new((0.0, f64::MAX)),
            described: Cell::new(None),
            same_next: Cell::new(false),
        }
    }
}

thread_local! {
    /// The last frame, so small that it looks blurred when it is enlarged.
    static BLURRED: RefCell<Option<VideoFrame>> = RefCell::default();
}

/// Shows the preview's next frame, on both sides.
pub(super) fn show_frame(window: &AppWindow, frame: VideoFrame) {
    let ui = window.global::<DirectorUi>();
    let small = tiny(&frame);
    if ui.get_blurred() {
        ui.set_backdrop(frame_textures::plain(&small));
    }
    BLURRED.with(|last| *last.borrow_mut() = Some(small));
    ui.set_frame_aspect(frame.width as f32 / frame.height.max(1) as f32);
    ui.set_frame(frame_textures::picture(Video::Director, frame));
    // A late frame of a recording just closed stays hidden.
    ui.set_has_frame(ui.get_total() > 0.0 && ui.get_preview_text().is_empty());
}

fn tiny(frame: &VideoFrame) -> VideoFrame {
    const SIZE: (u32, u32) = (20, 12);
    const LOOKS: u32 = 4;
    let mut rgba = Vec::with_capacity((SIZE.0 * SIZE.1 * 4) as usize);
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let mut sum = [0u32; 3];
            for n in 0..LOOKS * LOOKS {
                let across = (x * LOOKS + n % LOOKS) * frame.width / (SIZE.0 * LOOKS);
                let down = (y * LOOKS + n / LOOKS) * frame.height / (SIZE.1 * LOOKS);
                let at = ((down * frame.width + across) * 4) as usize;
                let pixel = frame.rgba.get(at..at + 3).unwrap_or(&[0; 3]);
                sum.iter_mut()
                    .zip(pixel)
                    .for_each(|(s, p)| *s += u32::from(*p));
            }
            // A little darker, as in the video.
            rgba.extend(sum.map(|s| (s * 17 / 20 / (LOOKS * LOOKS)) as u8));
            rgba.push(255);
        }
    }
    VideoFrame {
        width: SIZE.0,
        height: SIZE.1,
        rgba,
    }
}

fn colour(value: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | value)
}

/// The colour of the person with this number.
pub(super) fn tone(project: &Project, person: u32) -> Color {
    let at = project.cast().and_then(|cast| cast.place(person));
    colour(at.map_or(WHOLE, |at| TONES[at % TONES.len()]))
}

fn shot_tone(project: &Project, view: &View) -> Color {
    match view {
        View::One(person) => tone(project, *person),
        View::Group(_) => colour(TOGETHER),
        View::Whole => colour(WHOLE),
    }
}

/// What a person is called: the name typed, or "Speaker A" in the window's
/// language.
pub(super) fn called(project: &Project, person: u32) -> String {
    let Some(cast) = project.cast() else {
        return String::new();
    };
    let name = cast.name(person).map(str::to_owned);
    name.unwrap_or_else(|| unnamed(cast, person).into())
}

/// "Speaker A" for who is heard, "Face C" for who is only seen.
pub(super) fn unnamed(cast: &Cast, person: u32) -> SharedString {
    let letter = cast.place(person).map(Cast::letter).unwrap_or_default();
    i18n::tr(match cast.speaker(person).is_some() {
        true => format!("Speaker {letter}"),
        false => format!("Face {letter}"),
    })
}

pub(super) fn who(project: &Project, view: &View) -> String {
    let names = |people: &[u32]| -> Vec<String> {
        people
            .iter()
            .map(|person| called(project, *person))
            .collect()
    };
    match view {
        View::Whole => "Whole scene".tr().into(),
        view => i18n::list(&names(view.people())),
    }
}

fn rect(area: Area) -> ui::StudioRectView {
    ui::StudioRectView {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    }
}

fn index_of<T: PartialEq>(all: &[T], value: T) -> i32 {
    all.iter().position(|v| *v == value).unwrap_or(0) as i32
}

fn options(settings: &DirectorSettings) -> ui::DirectorOptions {
    ui::DirectorOptions {
        shape: index_of(&Shape::ALL, settings.shape),
        short: index_of(&DirectorSettings::SHORT, settings.short),
        rate: index_of(&DirectorSettings::RATES, settings.rate),
        quality: index_of(&Quality::ALL, settings.quality),
        rhythm: index_of(&Rhythm::ALL, settings.rhythm),
        framing: index_of(&Framing::ALL, settings.framing),
        delay: i32::from(settings.delay),
        people: i32::from(settings.people),
        speakers: settings.speakers,
        reframe: settings.reframe,
        smooth: settings.smooth,
        even_sound: settings.even_sound,
    }
}

/// The settings with one of them changed. Out-of-range indices change
/// nothing.
fn chosen(mut settings: DirectorSettings, choice: DirectorChoice, index: i32) -> DirectorSettings {
    fn pick<T: Copy>(value: &mut T, all: &[T], index: i32) {
        if let Some(new) = usize::try_from(index).ok().and_then(|i| all.get(i)) {
            *value = *new;
        }
    }
    let small = u8::try_from(index).unwrap_or(0);
    match choice {
        DirectorChoice::Shape => pick(&mut settings.shape, &Shape::ALL, index),
        DirectorChoice::Short => pick(&mut settings.short, &DirectorSettings::SHORT, index),
        DirectorChoice::Rate => pick(&mut settings.rate, &DirectorSettings::RATES, index),
        DirectorChoice::Quality => pick(&mut settings.quality, &Quality::ALL, index),
        DirectorChoice::Rhythm => pick(&mut settings.rhythm, &Rhythm::ALL, index),
        DirectorChoice::Framing => pick(&mut settings.framing, &Framing::ALL, index),
        DirectorChoice::Delay => settings.delay = small,
        DirectorChoice::People => settings.people = small,
        DirectorChoice::Speakers => settings.speakers = index != 0,
        DirectorChoice::Reframe => settings.reframe = index != 0,
        DirectorChoice::Smooth => settings.smooth = index != 0,
        DirectorChoice::EvenSound => settings.even_sound = index != 0,
    }
    settings
}

/// `12.5`, `-3`, `1:02.5` or `1:00:02` as seconds.
fn seconds(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let (sign, text) = match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest.to_owned()),
        None => (1.0, text),
    };
    let mut sum = 0.0;
    for part in text.split(':') {
        let value: f64 = part.trim().parse().ok().filter(|v: &f64| *v >= 0.0)?;
        sum = sum * 60.0 + value;
    }
    Some(sign * sum).filter(|s: &f64| s.is_finite())
}

/// The key in force at a moment, if the frame moves there because of it.
fn move_at(keys: &[Key], at: f64) -> Option<usize> {
    let number = keys.iter().rposition(|key| key.at <= at + 1e-6)?;
    let since = at - keys[number].at;
    (number > 0 && since < keys[number].glide.max(0.5)).then_some(number)
}

impl Bridge {
    pub(super) fn connect_director(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<DirectorUi>();
        let models = &self.director;
        ui.set_cameras(ModelRc::from(models.cameras.clone()));
        ui.set_counts(ModelRc::from(models.counts.clone()));
        ui.set_speakers(ModelRc::from(models.speakers.clone()));
        ui.set_onlookers(ModelRc::from(models.onlookers.clone()));
        ui.set_measures(ModelRc::from(models.measures.clone()));
        ui.set_shot_facts(ModelRc::from(models.shot_facts.clone()));
        ui.set_output(ModelRc::from(models.output.clone()));
        ui.set_doubts(ModelRc::from(models.doubts.clone()));
        ui.set_stages(ModelRc::from(models.stages.clone()));
        ui.set_faces(ModelRc::from(models.faces.clone()));
        ui.set_panes(ModelRc::from(models.panes.clone()));
        ui.set_turns(ModelRc::from(models.turns.clone()));
        ui.set_shots(ModelRc::from(models.shots.clone()));
        ui.set_keys(ModelRc::from(models.keys.clone()));
        ui.on_clock(|seconds| {
            let text = clock(f64::from(seconds));
            SharedString::from(text.strip_suffix(".0").unwrap_or(&text))
        });
        let bridge = self.clone();
        ui.on_about_shot(move |id| {
            let Ok(controller) = bridge.controller.try_borrow() else {
                return SharedString::new();
            };
            let project = &controller.state().director.project;
            let shot = u32::try_from(id).ok().and_then(|id| project.shot(id));
            shot.map(|shot| results::about(project, shot))
                .unwrap_or_default()
        });
        let bridge = self.clone();
        ui.on_do(move |command| bridge.director_command(command));
        let bridge = self.clone();
        ui.on_choose(move |choice, index| {
            let settings = bridge.controller.borrow().state().settings.director;
            bridge.direct(DirectorAction::Configure(chosen(settings, choice, index)));
        });
        let bridge = self.clone();
        ui.on_set_several(move |on| bridge.direct(DirectorAction::SetSeveral(on)));
        let bridge = self.clone();
        ui.on_remove_camera(move |id| bridge.direct(DirectorAction::RemoveCamera(id as u32)));
        let bridge = self.clone();
        ui.on_enable_camera(move |id, on| {
            bridge.direct(DirectorAction::EnableCamera(id as u32, on));
        });
        let bridge = self.clone();
        ui.on_set_master(move |id| bridge.direct(DirectorAction::SetMaster(id as u32)));
        let bridge = self.clone();
        ui.on_set_track(move |id, track| {
            bridge.direct(DirectorAction::SetTrack(id as u32, track.max(0) as usize));
        });
        let bridge = self.clone();
        ui.on_set_start(move |id, text| {
            // The field puts back what isn't a time.
            if let Some(start) = seconds(&text) {
                bridge.direct(DirectorAction::SetStart(id as u32, start));
            }
        });
        let bridge = self.clone();
        ui.on_name_person(move |id, name| {
            bridge.change(Change::Name(id as u32, name.to_string()), false);
        });
        let bridge = self.clone();
        ui.on_allow_edits(move |on| bridge.direct(DirectorAction::AllowEdits(on)));
        let bridge = self.clone();
        ui.on_set_by_hand(move |on| bridge.direct(DirectorAction::ByHand(on)));
        let bridge = self.clone();
        ui.on_seek(move |at| bridge.direct(DirectorAction::Seek(f64::from(at))));
        let bridge = self.clone();
        ui.on_select(move |id| {
            bridge.direct(DirectorAction::Select(Some(id as u32)));
            if let Some(window) = bridge.window.upgrade() {
                window.global::<DirectorUi>().set_tab(1);
            }
        });
        let bridge = self.clone();
        ui.on_show_person(move |id| bridge.show_person(id as u32));
        let bridge = self.clone();
        ui.on_show_whole(move || {
            if let Some(shot) = bridge.selected_shot() {
                bridge.change(Change::View(shot.id, View::Whole), false);
            }
        });
        let bridge = self.clone();
        ui.on_show_camera(move |camera| {
            if let Some(shot) = bridge.selected_shot() {
                bridge.change(Change::Camera(shot.id, camera.max(0) as usize), false);
            }
        });
        let bridge = self.clone();
        ui.on_set_glide(move |id, on| bridge.change(Change::Glide(id as u32, on), false));
        let bridge = self.clone();
        ui.on_move_start(move |id, at, going_on| {
            bridge.change(Change::Start(id as u32, f64::from(at)), going_on);
        });
        let bridge = self.clone();
        ui.on_set_time(move |id, end, text| {
            // The field puts back what isn't a time.
            let Some(at) = seconds(&text) else {
                return;
            };
            let id = id as u32;
            // A shot ends where the next one starts.
            let shot = match end {
                true => {
                    let controller = bridge.controller.borrow();
                    let shots = &controller.state().director.project.shots;
                    let own = shots.iter().position(|s| s.id == id);
                    own.and_then(|own| shots.get(own + 1)).map(|s| s.id)
                }
                false => Some(id),
            };
            if let Some(shot) = shot {
                bridge.change(Change::Start(shot, at), false);
            }
        });
        let bridge = self.clone();
        ui.on_give_face(move |track, owner| {
            let change = {
                let controller = bridge.controller.borrow();
                let director = &controller.state().director;
                let (project, at) = (&director.project, director.position);
                let speakers = project.cast().map(|cast| &cast.speakers[..]);
                let speaker = usize::try_from(owner - 1)
                    .ok()
                    .and_then(|at| speakers?.get(at))
                    .map(|speaker| speaker.id);
                Change::Face {
                    camera: project.shot_at(at).map_or(project.master, |s| s.camera),
                    track: track.max(0) as usize,
                    at,
                    speaker,
                }
            };
            bridge.change(change, false);
        });
        let bridge = self.clone();
        ui.on_move_frame(move |view, going_on| {
            let at = bridge.controller.borrow().state().director.position;
            let Some(shot) = bridge.selected_shot() else {
                return;
            };
            let area = Area {
                x: view.x,
                y: view.y,
                width: view.width,
                height: view.height,
            };
            let shot = shot.id;
            bridge.change(Change::Crop { shot, at, area }, going_on);
        });
        let bridge = self.clone();
        ui.on_name_edited(move |name| {
            bridge.direct(DirectorAction::SetOutputName(name.to_string()));
        });
        let bridge = self.clone();
        ui.on_open_in_edit(move || bridge.dispatch(Action::SetMode(AppMode::Edit)));
        let bridge = self.clone();
        ui.on_view(move |from, to| {
            let seen = (f64::from(from), f64::from(to));
            if bridge.director.seen.replace(seen) != seen {
                bridge.sync_director_lanes();
            }
        });
    }

    fn direct(&self, action: DirectorAction) {
        self.dispatch(Action::Director(action));
    }

    fn change(&self, change: Change, going_on: bool) {
        self.direct(DirectorAction::Change { change, going_on });
    }

    fn selected_shot(&self) -> Option<Shot> {
        let controller = self.controller.borrow();
        let state = &controller.state().director;
        state.project.shot(state.selected?).cloned()
    }

    /// Adds someone to the shot, or takes them out.
    fn show_person(&self, person: u32) {
        let Some(shot) = self.selected_shot() else {
            return;
        };
        let mut people = shot.view.people().to_vec();
        match people.iter().position(|p| *p == person) {
            Some(at) => {
                people.remove(at);
            }
            None => people.push(person),
        }
        people.sort_unstable();
        let view = match people[..] {
            [] => View::Whole,
            [one] => View::One(one),
            _ => View::Group(people),
        };
        self.change(Change::View(shot.id, view), false);
    }

    fn director_command(self: &Rc<Self>, command: DirectorCommand) {
        let (at, range) = {
            let controller = self.controller.borrow();
            let state = &controller.state().director;
            (state.position, state.project.range)
        };
        self.direct(match command {
            DirectorCommand::AddVideo => return self.pick_cameras(),
            DirectorCommand::SetUp => DirectorAction::SetUp,
            DirectorCommand::CancelSetUp => DirectorAction::CancelSetUp,
            DirectorCommand::Analyze => DirectorAction::Analyze,
            DirectorCommand::CancelAnalysis => DirectorAction::CancelAnalysis,
            DirectorCommand::LookAgain => DirectorAction::LookAgain,
            DirectorCommand::Reset => DirectorAction::Reset,
            DirectorCommand::Undo => DirectorAction::Undo,
            DirectorCommand::Redo => DirectorAction::Redo,
            DirectorCommand::Play => DirectorAction::TogglePlay,
            DirectorCommand::Mute => DirectorAction::ToggleMute,
            DirectorCommand::StepBack => DirectorAction::Step(-1),
            DirectorCommand::StepForward => DirectorAction::Step(1),
            DirectorCommand::ShotBack => DirectorAction::Jump(false),
            DirectorCommand::ShotForward => DirectorAction::Jump(true),
            DirectorCommand::Split => DirectorAction::Split,
            DirectorCommand::NextDoubt => {
                if let Some(window) = self.window.upgrade() {
                    window.global::<DirectorUi>().set_tab(1);
                }
                DirectorAction::NextDoubt
            }
            DirectorCommand::MarkStart => DirectorAction::Mark(true),
            DirectorCommand::MarkEnd => DirectorAction::Mark(false),
            DirectorCommand::Render => DirectorAction::Render,
            DirectorCommand::CancelRender => DirectorAction::CancelRender,
            DirectorCommand::Another => DirectorAction::Another,
            DirectorCommand::Clear => {
                if let Some(window) = self.window.upgrade() {
                    window.global::<DirectorUi>().set_zoom(1.0);
                }
                DirectorAction::Clear
            }
            DirectorCommand::WholeRange if range.is_none() => return,
            DirectorCommand::WholeRange => return self.change(Change::Range(None), false),
            about_a_shot => {
                let Some(shot) = self.selected_shot() else {
                    return;
                };
                let Some(change) = self.shot_change(about_a_shot, &shot, at) else {
                    return;
                };
                return self.change(change, false);
            }
        });
    }

    fn shot_change(&self, command: DirectorCommand, shot: &Shot, at: f64) -> Option<Change> {
        Some(match command {
            DirectorCommand::Join => Change::Join(shot.id),
            DirectorCommand::AutomaticFrame => Change::Automatic(shot.id),
            DirectorCommand::AddKey => Change::AddKey { shot: shot.id, at },
            DirectorCommand::RemoveKey => Change::RemoveKey {
                shot: shot.id,
                key: move_at(shot.keys.as_deref()?, at)?,
            },
            DirectorCommand::OneFrame => {
                let controller = self.controller.borrow();
                let state = controller.state();
                let composed = state
                    .director
                    .project
                    .composed(shot, &state.settings.director)?;
                let area = area_at(&composed.panes.first()?.keys, at);
                Change::Crop {
                    shot: shot.id,
                    at,
                    area,
                }
            }
            _ => return None,
        })
    }

    fn pick_cameras(self: &Rc<Self>) {
        if self.dialog_open.replace(true) {
            return;
        }
        let several = self.controller.borrow().state().director.several;
        let bridge = self.clone();
        let spawned = slint::spawn_local(async move {
            let picked = match bridge.window.upgrade() {
                Some(window) => dialogs::pick_cameras(window.window(), several).await,
                None => Vec::new(),
            };
            bridge.dialog_open.set(false);
            if !picked.is_empty() {
                bridge.direct(DirectorAction::AddCameras(picked));
            }
        });
        if let Err(err) = spawned {
            self.dialog_open.set(false);
            tracing::error!("Could not show the open dialog: {err}");
        }
    }

    /// Shows what changed in Speaker View. Cheap when nothing did.
    pub(super) fn sync_director(&self, window: &AppWindow, position: bool) {
        let controller = self.controller.borrow();
        let state = controller.state();
        if state.mode != AppMode::Director {
            return;
        }
        let ui = window.global::<DirectorUi>();
        let revision = Some(state.director.revision);
        let changed = self.director.shown.replace(revision) != revision;
        if changed {
            *self.director.composed.borrow_mut() = None;
            self.sync_director_project(&ui, state);
            self.sync_lanes(&state.director);
        }
        if changed || position {
            self.sync_director_position(&ui, state);
        }
    }

    fn sync_director_project(&self, ui: &DirectorUi, state: &AppState) {
        let director = &state.director;
        let project = &director.project;
        let settings = &state.settings.director;
        ui.set_ready(director.ready);
        ui.set_download(director.download as i32);
        ui.set_setting_up(director.setup.is_some());
        if let Some((text, fraction)) = &director.setup {
            ui.set_setup(i18n::tr(text));
            ui.set_setup_progress(fraction.unwrap_or(-1.0));
        }
        ui.set_several(director.several || project.cameras.len() > 1);
        ui.set_reading(director.reading > 0);
        ui.set_options(options(settings));
        ui.set_analyzing(director.analyzing());
        ui.set_analyzed(!project.shots.is_empty());
        ui.set_stale(director.stale);
        ui.set_edits(director.edits);
        ui.set_by_hand(project.by_hand);
        ui.set_can_edit(director.can_edit());
        ui.set_can_undo(project.can_undo() && !director.busy());
        ui.set_can_redo(project.can_redo() && !director.busy());
        ui.set_status(i18n::tr(director.status.as_str()));
        ui.set_failed(director.failed);
        ui.set_total(project.length() as f32);
        ui.set_length_text(clock(project.length()).into());
        ui.set_muted(director.muted);
        ui.set_aspect(settings.shape.ratio());
        let (from, to) = project.span();
        ui.set_range_start(from as f32);
        ui.set_range_end(to as f32);
        ui.set_ranged(project.range.is_some());
        let name = |path: &std::path::PathBuf| file_name_lossy(path);
        ui.set_saved_name(director.saved.as_ref().map(name).unwrap_or_default().into());
        let saved = director.saved.as_ref().map(|p| p.display().to_string());
        ui.set_saved_path(saved.unwrap_or_default().into());
        ui.set_output_name(director.output_name.as_str().into());
        let output = AppController::directed_output(state);
        ui.set_output_placeholder(output.as_ref().map(name).unwrap_or_default().into());
        let folder = output.as_ref().and_then(|path| path.parent());
        let folder = folder.map(|f| f.display().to_string()).unwrap_or_default();
        ui.set_output_note(match folder.is_empty() {
            true => SharedString::new(),
            false => i18n::tr(format!("Goes to {folder}")),
        });
        let text = match (&director.preview_error, project.cameras.is_empty()) {
            (Some(error), _) => format!("No preview: {error}"),
            (None, true) if director.reading > 0 => "Reading video…".into(),
            (None, true) => "Open a podcast to start".into(),
            _ => String::new(),
        };
        ui.set_has_frame(ui.get_has_frame() && text.is_empty());
        ui.set_preview_text(i18n::tr(text));
        self.sync_cameras(ui, director);
        self.sync_results(ui, director);
        update(&self.director.output, results::output(project, settings));
        let part = director.part.is_some();
        let stages = Stage::ALL
            .iter()
            .filter(|stage| match stage {
                Stage::Syncing => project.cameras.len() > 1 && !part,
                Stage::Voices | Stage::Deciding => !part,
                _ => true,
            })
            .map(|stage| {
                let done = director
                    .stages
                    .as_ref()
                    .and_then(|stages| stages.get(stage));
                ui::DirectorStageView {
                    label: i18n::tr(match stage {
                        Stage::Sound => "Taking the sound out",
                        Stage::Syncing => "Lining up the cameras",
                        Stage::Voices => "Telling voices apart",
                        Stage::Faces => "Finding faces, and who of them speaks",
                        Stage::Deciding => "Deciding the shots",
                    }),
                    progress: done.copied().flatten().unwrap_or(-1.0),
                    begun: done.is_some(),
                }
            })
            .collect();
        update(&self.director.stages, stages);
    }

    fn sync_cameras(&self, ui: &DirectorUi, director: &DirectorState) {
        let project = &director.project;
        let cameras = project.cameras.iter().enumerate().map(|(at, camera)| {
            let (w, h) = camera.size;
            let rate = (camera.rate.as_f64() * 100.0).round() / 100.0;
            let start = camera.clock.start;
            let sure = (camera.sync_sure * 100.0).round();
            let note = match camera.synced {
                Synced::Waiting => "Lined up when it is analysed".into(),
                Synced::Master => "Its sound and its time are used".into(),
                Synced::Timecode => "In time, by its timecode".into(),
                Synced::Sound => format!("In time, by its sound ({sure}% sure)"),
                Synced::ByHand => "In time, as you set it".into(),
                Synced::Unsure => {
                    format!("Not sure when it starts ({sure}%): set it yourself")
                }
                Synced::NoSound => "It has no sound to go by: set when it starts".into(),
            };
            // Equal models keep the open list open.
            let known = self.director.cameras.row_data(at).map(|c| c.sounds);
            let sounds = known
                .filter(|known| known.iter().eq(camera.sounds.iter().map(String::as_str)))
                .unwrap_or_else(|| {
                    let names = camera.sounds.iter().map(|s| SharedString::from(s.as_str()));
                    ModelRc::new(VecModel::from(names.collect::<Vec<_>>()))
                });
            ui::DirectorCameraView {
                id: camera.id as i32,
                number: at as i32 + 1,
                name: file_name_lossy(&camera.path).into(),
                detail: format!("{w}×{h} · {rate} fps · {}", clock(camera.duration)).into(),
                note: i18n::tr(note),
                asks: matches!(camera.synced, Synced::Unsure | Synced::NoSound),
                good: camera.synced.usable(),
                master: at == project.master,
                enabled: camera.enabled,
                silent: camera.sounds.is_empty(),
                sounds,
                track: camera.track as i32,
                start: match camera.synced {
                    Synced::Waiting => SharedString::new(),
                    _ => format!("{start:.2}").into(),
                },
                missing: !camera.path.exists(),
            }
        });
        update(&self.director.cameras, cameras.collect());
        let names = project.cameras.iter().enumerate().map(|(at, camera)| {
            let name = file_name_lossy(&camera.path);
            SharedString::from(format!("{} · {name}", at + 1))
        });
        let names: Vec<_> = names.collect();
        if !ui.get_camera_names().iter().eq(names.iter().cloned()) {
            ui.set_camera_names(ModelRc::new(VecModel::from(names)));
        }
    }

    /// Who and what was found, and how sure that is.
    fn sync_results(&self, ui: &DirectorUi, director: &DirectorState) {
        let project = &director.project;
        let models = &self.director;
        let shot = director.selected.and_then(|id| project.shot(id));
        let shown = shot.map(|s| s.view.people()).unwrap_or_default();
        update(&models.counts, results::counts(project));
        update(&models.speakers, results::speakers(project, shown));
        update(&models.onlookers, results::onlookers(project, shown));
        update(&models.measures, results::measures(project));
        ui.set_brief(results::brief(project));
        let (matched, level) = results::matched(project);
        ui.set_matched(matched);
        ui.set_matched_level(level);
        ui.set_uncertain(results::uncertain(project));
        let (facts, restless) = results::shots(project);
        update(&models.shot_facts, facts);
        ui.set_restless(restless);
        // Equal models keep an open list open.
        let owners = results::owners(project);
        if !ui.get_owners().iter().eq(owners.iter().cloned()) {
            ui.set_owners(ModelRc::new(VecModel::from(owners)));
        }
    }

    /// Another part of the timeline is seen.
    fn sync_director_lanes(&self) {
        // Told while something is being shown: it is shown with it.
        if let Ok(controller) = self.controller.try_borrow() {
            self.sync_lanes(&controller.state().director);
        }
    }

    /// What is on the timeline where it is seen, and a little beside.
    fn sync_lanes(&self, director: &DirectorState) {
        let project = &director.project;
        let (from, to) = self.director.seen.get();
        let margin = ((to - from) * 0.2).max(1.0);
        let (from, to) = (from - margin, to + margin);
        let seen = |start: f64, end: f64| end >= from && start <= to;
        let analysis = project.analysis.as_ref();
        let speakers = analysis.map(|a| &a.cast.speakers[..]).unwrap_or_default();
        let turns = analysis.iter().flat_map(|a| &a.turns);
        let turns = turns
            .filter(|turn| seen(turn.start, turn.end))
            .filter_map(|turn| {
                let at = speakers.iter().position(|s| s.voice == turn.voice)?;
                Some(ui::DirectorTurnView {
                    name: called(project, speakers[at].id).into(),
                    start: turn.start as f32,
                    length: (turn.end - turn.start) as f32,
                    row: (at % MOST_ROWS) as i32,
                    tone: tone(project, speakers[at].id),
                })
            });
        update(&self.director.turns, turns.collect());

        let mut images = HashMap::new();
        let several = project.cameras.len() > 1;
        // Where each camera's recording cuts by itself.
        let looks = analysis.iter().flat_map(|a| &a.seen);
        let cuts: Vec<Vec<f64>> = project
            .cameras
            .iter()
            .zip(looks)
            .map(|(camera, seen)| {
                let cuts = seen.cuts.iter();
                cuts.map(|cut| camera.clock.project(*cut)).collect()
            })
            .collect();
        let own_cut = |shot: &Shot| {
            let cuts = cuts.get(shot.camera).map(Vec::as_slice).unwrap_or_default();
            let next = cuts.partition_point(|cut| *cut < shot.start - 0.06);
            cuts.get(next).is_some_and(|cut| *cut < shot.start + 0.06)
        };
        let shots = project
            .shots
            .iter()
            .filter(|shot| seen(shot.start, shot.end));
        let shots = shots.map(|shot| {
            let camera = project.cameras.get(shot.camera);
            let key = camera.map(|camera| thumb_key(camera, shot.start, shot.end));
            let frame = key.and_then(|key| director.thumbs.get(&key));
            let picture = frame.map(|frame| {
                let key = Arc::as_ptr(frame) as usize;
                let old = self
                    .director
                    .images
                    .borrow()
                    .get(&key)
                    .map(|(_, i)| i.clone());
                let image = old.unwrap_or_else(|| frame_textures::plain(frame));
                images.insert(key, (frame.clone(), image.clone()));
                image
            });
            ui::DirectorShotView {
                id: shot.id as i32,
                start: shot.start as f32,
                length: shot.length() as f32,
                camera: match several {
                    true => i18n::tr(format!("Camera {}", shot.camera + 1)),
                    false => "Camera".tr(),
                },
                who: who(project, &shot.view).into(),
                kind: match shot.view {
                    View::One(_) => 0,
                    View::Group(_) => 1,
                    View::Whole => 2,
                },
                tone: shot_tone(project, &shot.view),
                has_picture: picture.is_some(),
                picture: picture.unwrap_or_default(),
                selected: director.selected == Some(shot.id),
                glide: shot.glide,
                first: project
                    .shots
                    .first()
                    .is_some_and(|first| first.id == shot.id),
                by_hand: shot.why == Why::ByHand || shot.keys.is_some(),
                own_cut: own_cut(shot),
            }
        });
        update(&self.director.shots, shots.collect());
        let doubts = project.doubts().filter(|d| seen(d.start, d.end));
        let doubts = doubts.map(|doubt| ui::DirectorDoubtView {
            start: doubt.start as f32,
            length: (doubt.end - doubt.start) as f32,
        });
        update(&self.director.doubts, doubts.collect());
        *self.director.images.borrow_mut() = images;
        if let Some(window) = self.window.upgrade() {
            let rows = speakers.len();
            let ui = window.global::<DirectorUi>();
            ui.set_rows(rows.clamp(1, MOST_ROWS) as i32);
        }
    }

    fn sync_director_position(&self, ui: &DirectorUi, state: &AppState) {
        let director = &state.director;
        let (project, settings) = (&director.project, &state.settings.director);
        let at = director.position;
        ui.set_position(at as f32);
        ui.set_clock_text(clock(at).into());
        ui.set_playing(director.playing);
        ui.set_rendering(director.rendering.is_some());
        if let Some((text, fraction)) = &director.rendering {
            ui.set_progress(*fraction);
            ui.set_progress_text(i18n::tr(text));
        }
        let here = project.shot_at(at);
        let camera = here.map_or(project.master, |shot| shot.camera);
        self.sync_faces(project, here, camera, at);
        self.sync_words(ui, project, here, camera, at);

        // How the shot at the playhead looks.
        let mut cache = self.director.composed.borrow_mut();
        let revision = director.revision;
        let fresh = here.filter(|shot| {
            let known = cache
                .as_ref()
                .is_some_and(|(r, id, _)| (*r, *id) == (revision, shot.id));
            !known
        });
        if let Some(shot) = fresh {
            let composed = project.composed(shot, settings);
            *cache = composed.map(|composed| (revision, shot.id, composed));
        }
        let composed = cache.as_ref().filter(|_| here.is_some()).map(|(_, _, c)| c);
        let panes = composed.iter().flat_map(|c| &c.panes);
        let panes = panes.map(|pane| ui::DirectorPaneView {
            place: rect(pane.place),
            crop: rect(area_at(&pane.keys, at)),
        });
        update(&self.director.panes, panes.collect());
        let size = project.cameras.get(camera).map(|c| c.size);
        let crop = composed
            .zip(size)
            .map(|(c, size)| results::crop(c, size, at));
        ui.set_now_crop(crop.unwrap_or_default());
        let blurred = composed.is_some_and(|c| c.blurred);
        if blurred && !ui.get_blurred() {
            BLURRED.with_borrow(|last| {
                if let Some(last) = last {
                    ui.set_backdrop(frame_textures::plain(last));
                }
            });
        }
        ui.set_blurred(blurred);

        let shot = director.selected.and_then(|id| project.shot(id));
        let props = shot.map(|shot| {
            let here = here.is_some_and(|h| h.id == shot.id);
            let place = project
                .shots
                .iter()
                .position(|s| s.id == shot.id)
                .unwrap_or(0);
            let (from, to) = (clock(shot.start), clock(shot.end));
            let (level, word) = results::level(Some(shot.sure));
            // Every time the playhead moves would be too often.
            let known = self.director.described.get();
            if known != Some((revision, shot.id)) {
                self.director.described.set(Some((revision, shot.id)));
                let own = project.composed(shot, settings);
                let facts = results::shot_facts(project, shot, own.as_ref());
                update(&self.director.about_shot, facts);
                self.director
                    .same_next
                    .set(project.same_as_next(shot.id, settings));
            }
            ui::DirectorShotProps {
                there: true,
                id: shot.id as i32,
                title: i18n::tr(format!("Shot {}, {from} – {to}", place + 1)),
                reason: i18n::tr(results::reason(project, shot)),
                level,
                word,
                number: format!("{:.2}", shot.sure).into(),
                from: shot.start as f32,
                length: shot.length() as f32,
                start: from.as_str().into(),
                end: to.as_str().into(),
                facts: ModelRc::from(self.director.about_shot.clone()),
                warning: results::warning(shot),
                camera: shot.camera as i32,
                whole: shot.view == View::Whole,
                glide: shot.glide,
                can_glide: project.can_glide(shot.id),
                can_join: place + 1 < project.shots.len(),
                same_next: self.director.same_next.get(),
                first: place == 0,
                framed: shot.keys.is_some(),
                one_frame: here && composed.is_some_and(|c| !c.blurred && c.panes.len() == 1)
                    || !here && shot.keys.is_some(),
                here,
                on_key: here
                    && shot
                        .keys
                        .as_deref()
                        .is_some_and(|k| move_at(k, at).is_some()),
            }
        });
        ui.set_shot(props.unwrap_or_default());
        let keys = shot
            .and_then(|shot| shot.keys.as_deref())
            .unwrap_or_default();
        let keys = keys.iter().skip(1).map(|key| ui::DirectorKeyView {
            at: key.at as f32,
            glide: key.glide as f32,
        });
        update(&self.director.keys, keys.collect());
    }

    /// The faces on the camera's picture at a moment.
    fn sync_faces(&self, project: &Project, here: Option<&Shot>, camera: usize, at: f64) {
        let shown = project.cameras.get(camera).zip(project.analysis.as_ref());
        let framed = here.map(|shot| shot.view.people()).unwrap_or_default();
        let faces = shown.and_then(|(shown, analysis)| {
            let own = shown.clock.camera(at);
            let speakers = &analysis.cast.speakers;
            let faces = analysis.seen.get(camera)?.faces.iter().enumerate();
            let faces = faces.filter_map(|(track, face)| {
                let look = face.at(own)?;
                let owner = analysis.cast.owner(camera, track);
                let person = owner.map(|(id, _)| id);
                // Only possibly a speaker's: said so, unless it is shown.
                let sure = owner.is_some_and(|(id, link)| {
                    link.is_none_or(|link| link.holds()) || framed.contains(&id)
                });
                let name = person.map(|id| called(project, id));
                let area = look.area;
                Some(ui::DirectorFaceView {
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: area.height,
                    label: match name {
                        Some(name) if sure => name.into(),
                        Some(name) => i18n::tr(format!("Maybe {name}")),
                        None => "Unknown face".tr(),
                    },
                    tone: person.map_or(colour(WHOLE), |p| tone(project, p)),
                    speaks: look.speaks > 0.5,
                    known: sure,
                    track: track as i32,
                    owner: person
                        .and_then(|id| speakers.iter().position(|s| s.id == id))
                        .map_or(0, |at| at as i32 + 1),
                })
            });
            // As they sit in the picture.
            let mut faces: Vec<_> = faces.collect();
            faces.sort_by(|a, b| a.x.total_cmp(&b.x));
            Some(faces)
        });
        update(&self.director.faces, faces.unwrap_or_default());
    }

    fn sync_words(
        &self,
        ui: &DirectorUi,
        project: &Project,
        here: Option<&Shot>,
        camera: usize,
        at: f64,
    ) {
        let shown = project.cameras.get(camera);
        let name = shown.map(|c| file_name_lossy(&c.path)).unwrap_or_default();
        ui.set_now_camera(match project.cameras.len() > 1 {
            true => i18n::tr(format!("Camera {} · {name}", camera + 1)),
            false => name.into(),
        });
        ui.set_now_shown(
            here.map(|shot| who(project, &shot.view))
                .unwrap_or_default()
                .into(),
        );
        let speaks = project.facts().map(|facts| facts.speaking(at));
        ui.set_now_speaks(match speaks.as_deref() {
            None => SharedString::new(),
            Some([]) => "Nobody speaks".tr(),
            Some([one]) => i18n::tr(format!("{} speaks", called(project, *one))),
            Some(several) => {
                let names: Vec<_> = several.iter().map(|p| called(project, *p)).collect();
                i18n::tr(format!("{} speak at once", i18n::list(&names)))
            }
        });
        let began = here.filter(|shot| shot.start > 0.0);
        ui.set_now_change(match began {
            Some(shot) => results::transition(project, shot),
            None => SharedString::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_is_typed_in_seconds_or_as_a_time() {
        assert_eq!(seconds("12.5"), Some(12.5));
        assert_eq!(seconds(" -3,25 "), Some(-3.25));
        assert_eq!(seconds("1:02.5"), Some(62.5));
        assert_eq!(seconds("-1:00:02"), Some(-3602.0));
        for wrong in ["", "soon", "1:x", "--3", "1:-2"] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn every_choice_changes_its_own_setting() {
        let usual = DirectorSettings::default();
        for (choice, index) in [
            (DirectorChoice::Shape, 3),
            (DirectorChoice::Short, 0),
            (DirectorChoice::Rate, 4),
            (DirectorChoice::Quality, 1),
            (DirectorChoice::Rhythm, 2),
            (DirectorChoice::Framing, 0),
            (DirectorChoice::Delay, 7),
            (DirectorChoice::People, 3),
            (DirectorChoice::Speakers, 0),
            (DirectorChoice::Reframe, 0),
            (DirectorChoice::Smooth, 0),
            (DirectorChoice::EvenSound, 1),
        ] {
            let new = chosen(usual, choice, index);
            assert_ne!(new, usual, "{choice:?}");
            assert_ne!(options(&new), options(&usual), "{choice:?}");
        }
        assert_eq!(chosen(usual, DirectorChoice::Shape, 9), usual);
    }

    #[test]
    fn a_move_is_found_while_it_goes_on() {
        let key = |at, glide| Key {
            at,
            area: Area::default(),
            glide,
        };
        let keys = [key(0.0, 0.0), key(2.0, 0.8)];
        assert_eq!(move_at(&keys, 0.1), None);
        assert_eq!(move_at(&keys, 2.0), Some(1));
        assert_eq!(move_at(&keys, 2.7), Some(1));
        assert_eq!(move_at(&keys, 4.0), None);
    }

    #[test]
    fn a_tiny_picture_keeps_the_colours_where_they_were() {
        let row = |_| (0..200u32).flat_map(|x| [if x < 100 { 200 } else { 0 }, 0, 0, 255]);
        let frame = VideoFrame {
            width: 200,
            height: 100,
            rgba: (0..100).flat_map(row).collect(),
        };
        let small = tiny(&frame);
        assert_eq!(small.rgba.len(), 20 * 12 * 4);
        assert_eq!((small.rgba[0], small.rgba[19 * 4]), (170, 0));
    }
}
