//! Speaker View: its cameras, the analysis, the shots and their preview. It
//! has its own player and its own files; what is open on other pages stays.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::*;
use crate::app::director::{DirectorAction, DirectorState, ThumbKey};
use crate::domain::director::{Analysis, Camera, Change, DirectorSettings, Project, Synced};
use crate::domain::media::has_video_extension;
use crate::services::director::{
    output_name, AnalyzeRequest, DirectorEvent, DirectorService, DirectorUpdate, LookRequest,
    RenderRequest, ThumbsRequest, Tools, Work,
};
use crate::services::playback::SequenceCut;

/// Positions reported shortly after a seek may still be the old ones.
const SEEK_TOLERANCE: f64 = 0.4;
const SEEK_TIMEOUT: Duration = Duration::from_millis(1500);
const MOST_THUMBS: usize = 240;
/// Pictures of shots that are gone stay, for Undo, up to this many in all:
/// each takes 36 KB, and every new decision has others.
const MOST_KEPT_THUMBS: usize = 3 * MOST_THUMBS;
const MOST_CAMERAS: usize = 16;
/// What the user changed is written down at least this often.
const KEEP_EVERY: Duration = Duration::from_secs(15);

pub type DirectorPlayerFactory =
    Box<dyn FnMut() -> Result<Box<dyn PlaybackBackend>, PlaybackError>>;

pub struct DirectorParts {
    service: DirectorService,
    factory: DirectorPlayerFactory,
    /// Created when the page is first opened.
    player: Option<Box<dyn PlaybackBackend>>,
    sink: Option<FrameSink>,
    /// What the player was given last.
    loaded: (Vec<SequenceCut>, Option<PathBuf>),
    /// Where the preview was last sent, until it gets there.
    expected: Option<(f64, Instant)>,
    last_error: Option<String>,
    /// The page was left while it played: it plays on, sound only.
    hidden: bool,
    /// Paused because another page's video began to play.
    resume: bool,
    /// The master's sound alone, if it isn't its file's first track.
    track: Option<(PathBuf, usize, Option<PathBuf>)>,
    thumbs_asked: Vec<ThumbKey>,
    analyze_when_ready: bool,
    /// The user changed something since it was last written down.
    unkept: bool,
    kept_at: Option<Instant>,
}

impl DirectorParts {
    pub fn new(service: DirectorService, factory: DirectorPlayerFactory) -> Self {
        Self {
            service,
            factory,
            player: None,
            sink: None,
            loaded: (Vec::new(), None),
            expected: None,
            last_error: None,
            hidden: false,
            resume: false,
            track: None,
            thumbs_asked: Vec::new(),
            analyze_when_ready: false,
            unkept: false,
            kept_at: None,
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.service.shutdown();
        self.player = None;
    }

    pub(super) fn set_hardware_decoding(&mut self, on: bool) {
        if let Some(player) = &mut self.player {
            player.set_hardware_decoding(on);
        }
    }
}

/// The preview's video: the cameras, cut from one to the next. Until shots
/// are decided, the one with the sound.
fn cuts(project: &Project) -> Vec<SequenceCut> {
    let cut = |camera: &Camera, start: f64, end: f64| SequenceCut {
        path: camera.path.clone(),
        start: camera.clock.camera(start).max(0.0),
        length: end - start,
    };
    let Some(master) = project.cameras.get(project.master) else {
        return Vec::new();
    };
    let mut runs: Vec<(usize, f64, f64)> = Vec::new();
    for shot in &project.shots {
        match runs.last_mut() {
            Some(run) if run.0 == shot.camera => run.2 = shot.end,
            _ => runs.push((shot.camera, shot.start, shot.end)),
        }
    }
    if runs.is_empty() {
        return vec![cut(master, 0.0, master.duration)];
    }
    let shown = runs.iter().filter_map(|(camera, start, end)| {
        let camera = project.cameras.get(*camera)?;
        Some(cut(camera, *start, *end))
    });
    shown.collect()
}

impl AppController {
    pub fn set_director(&mut self, parts: DirectorParts) {
        self.state.director.ready = parts.service.ready();
        self.state.director.download = parts.service.download_size();
        self.director = Some(parts);
    }

    /// Where the preview's frames go.
    pub fn set_director_frame_sink(&mut self, sink: FrameSink) {
        if let Some(parts) = &mut self.director {
            match &mut parts.player {
                Some(player) => player.set_frame_sink(sink),
                None => parts.sink = Some(sink),
            }
        }
    }

    pub(super) fn on_director_action(&mut self, action: DirectorAction) -> Update {
        if self.director.is_none() {
            return Update::Nothing;
        }
        // What is being looked through or made isn't changed under way.
        let changes_files = matches!(
            action,
            DirectorAction::AddCameras(_)
                | DirectorAction::RemoveCamera(_)
                | DirectorAction::SetMaster(_)
                | DirectorAction::SetTrack(..)
                | DirectorAction::SetStart(..)
                | DirectorAction::EnableCamera(..)
                | DirectorAction::Analyze
                | DirectorAction::LookAgain
                | DirectorAction::Reset
                | DirectorAction::Clear
        );
        if changes_files && self.state.director.busy() {
            return self.director_error("Finish or cancel what is running first");
        }
        let update = self.direct(action);
        if update == Update::Director {
            self.keep_director(false);
        }
        update
    }

    fn direct(&mut self, action: DirectorAction) -> Update {
        match action {
            DirectorAction::AddCameras(paths) => self.add_cameras(paths),
            DirectorAction::RemoveCamera(id) => {
                let Some(at) = self.camera_at(id) else {
                    return Update::Nothing;
                };
                let settings = self.state.settings.director;
                self.state.director.project.remove(at, &settings);
                self.cameras_changed()
            }
            DirectorAction::SetSeveral(several) => {
                if !several && self.state.director.project.cameras.len() > 1 {
                    return self.director_error("Remove the other cameras first");
                }
                self.state.director.several = several;
                self.director_changed()
            }
            DirectorAction::EnableCamera(id, on) => {
                let Some(at) = self.camera_at(id) else {
                    return Update::Nothing;
                };
                let project = &mut self.state.director.project;
                let others = project.cameras.iter().filter(|c| c.enabled && c.id != id);
                if !on && others.count() == 0 {
                    return self.director_error("At least one camera has to be shown");
                }
                project.cameras[at].enabled = on;
                project.measure();
                self.decide();
                self.director_changed()
            }
            DirectorAction::SetMaster(id) => {
                let Some(at) = self.camera_at(id) else {
                    return Update::Nothing;
                };
                if !self.state.director.project.set_master(at) {
                    return Update::Nothing;
                }
                self.cameras_changed()
            }
            DirectorAction::SetTrack(id, track) => {
                let Some(at) = self.camera_at(id) else {
                    return Update::Nothing;
                };
                let state = &mut self.state.director;
                let camera = &mut state.project.cameras[at];
                if track >= camera.sounds.len() || track == camera.track {
                    return Update::Nothing;
                }
                camera.track = track;
                state.stale = state.project.analysis.is_some();
                self.director_changed()
            }
            DirectorAction::SetStart(id, start) => self.set_camera_start(id, start),
            DirectorAction::Configure(settings) => self.configure_director(settings),
            DirectorAction::SetUp => {
                self.set_up_director();
                self.director_changed()
            }
            DirectorAction::CancelSetUp => {
                if let Some(parts) = &mut self.director {
                    parts.service.cancel(Work::Setup);
                    parts.analyze_when_ready = false;
                }
                self.state.director.setup = None;
                self.director_note("Setup cancelled")
            }
            DirectorAction::Analyze => self.analyze(),
            DirectorAction::CancelAnalysis => {
                if self.state.director.stages.take().is_none() {
                    return Update::Nothing;
                }
                self.state.director.part = None;
                if let Some(parts) = &mut self.director {
                    parts.service.cancel(Work::Analysis);
                }
                self.director_note("Analysis cancelled")
            }
            DirectorAction::LookAgain => self.look_again(),
            DirectorAction::AllowEdits(on) => {
                self.state.director.edits = on;
                if on && self.state.director.selected.is_none() {
                    let state = &self.state.director;
                    let here = state.project.shot_at(state.position).map(|s| s.id);
                    self.state.director.selected = here;
                }
                self.director_changed()
            }
            DirectorAction::ByHand(on) => {
                let project = &mut self.state.director.project;
                let was = std::mem::replace(&mut project.by_hand, on);
                if was && !on {
                    // Deciding them again can be undone.
                    self.decide();
                }
                self.director_changed()
            }
            DirectorAction::Reset => {
                let settings = self.state.settings.director;
                let state = &mut self.state.director;
                if state.project.analysis.is_none() {
                    return Update::Nothing;
                }
                state.project.by_hand = false;
                state.project.undoable(false, |project| {
                    project.direct(&settings);
                    true
                });
                self.shots_changed();
                self.director_note("All shots were decided again")
            }
            DirectorAction::Select(shot) => {
                let state = &mut self.state.director;
                state.selected = shot.filter(|id| state.project.shot(*id).is_some());
                state.status.clear();
                state.failed = false;
                self.director_changed()
            }
            DirectorAction::Change { change, going_on } => self.change_shots(change, going_on),
            DirectorAction::Split => {
                let at = self.state.director.position;
                let shots = self.state.director.project.shots.len();
                let update = self.change_shots(Change::Split(at), false);
                let project = &self.state.director.project;
                if project.shots.len() > shots {
                    let here = project.shot_at(at + 1e-6).map(|s| s.id);
                    self.state.director.selected = here;
                }
                update
            }
            DirectorAction::Mark(start) => {
                let state = &self.state.director;
                let (from, to) = state.project.span();
                let range = match start {
                    true => (state.position, to.max(state.position)),
                    false => (from.min(state.position), state.position),
                };
                if range.1 - range.0 < 0.5 {
                    return self.director_error("That would leave nothing to export");
                }
                self.change_shots(Change::Range(Some(range)), false)
            }
            DirectorAction::Undo | DirectorAction::Redo => {
                let state = &mut self.state.director;
                if state.busy() {
                    return Update::Nothing;
                }
                let done = match action {
                    DirectorAction::Undo => state.project.undo(),
                    _ => state.project.redo(),
                };
                if !done {
                    return Update::Nothing;
                }
                state.status.clear();
                self.shots_changed()
            }
            DirectorAction::TogglePlay => self.director_toggle_play(),
            DirectorAction::ToggleMute => {
                let muted = !self.state.director.muted;
                self.state.director.muted = muted;
                self.directed("mute", |p| p.set_muted(muted));
                self.director_changed()
            }
            DirectorAction::Seek(at) => self.director_seek(at),
            DirectorAction::Step(by) => {
                self.director_pause();
                let state = &self.state.director;
                let master = state.project.cameras.get(state.project.master);
                let rate = master.map_or(25.0, |c| c.rate.as_f64());
                self.director_seek(state.position + f64::from(by) / rate)
            }
            DirectorAction::Jump(next) => {
                let state = &self.state.director;
                let shots = &state.project.shots;
                let at = match next {
                    true => shots.iter().find(|s| s.start > state.position + 0.05),
                    false => shots.iter().rfind(|s| s.start < state.position - 0.3),
                };
                let length = state.project.length();
                let at = at.map_or(if next { length } else { 0.0 }, |s| s.start);
                self.director_seek(at)
            }
            DirectorAction::NextDoubt => {
                let state = &self.state.director;
                let Some(doubt) = state.project.next_doubt(state.position) else {
                    return self.director_note("Nothing is left to check");
                };
                self.director_pause();
                // A little into it: the shot shown there is the one it is
                // about.
                let at = doubt.start + 0.05;
                let project = &self.state.director.project;
                self.state.director.selected = project.shot_at(at).map(|s| s.id);
                self.director_seek(at);
                self.director_changed()
            }
            DirectorAction::SetOutputName(name) => {
                self.state.director.output_name = name;
                Update::Director
            }
            DirectorAction::Render => self.render_directed(),
            DirectorAction::CancelRender => {
                if self.state.director.rendering.take().is_none() {
                    return Update::Nothing;
                }
                if let Some(parts) = &mut self.director {
                    parts.service.cancel(Work::Render);
                }
                self.director_note("Cancelled. Nothing was saved")
            }
            DirectorAction::Another => {
                self.state.director.saved = None;
                self.director_note("")
            }
            DirectorAction::Clear => {
                self.keep_director(true);
                self.forget_director_project();
                self.load_directed();
                self.director_changed()
            }
        }
    }

    fn director_changed(&mut self) -> Update {
        self.state.director.revision += 1;
        Update::Director
    }

    fn director_note(&mut self, text: &str) -> Update {
        self.state.director.status = text.into();
        self.state.director.failed = false;
        self.director_changed()
    }

    fn director_error(&mut self, message: impl Into<String>) -> Update {
        let message = message.into();
        tracing::warn!("Speaker View: {message}");
        self.state.director.status = message;
        self.state.director.failed = true;
        self.director_changed()
    }

    fn camera_at(&self, id: u32) -> Option<usize> {
        let cameras = &self.state.director.project.cameras;
        cameras.iter().position(|c| c.id == id)
    }

    fn director_tools(&self) -> Result<Tools, String> {
        Ok(Tools {
            ffmpeg: self.tool_path(ToolKind::Ffmpeg)?,
            ffprobe: self.tool_path(ToolKind::Ffprobe)?,
        })
    }

    // ---- files ----

    /// Files dropped on the window while the page is open.
    pub(super) fn drop_into_director(&mut self, paths: Vec<PathBuf>) -> Update {
        let videos: Vec<_> = paths
            .into_iter()
            .filter(|p| has_video_extension(p))
            .collect();
        match videos.is_empty() {
            true => self.director_error("Only videos can be added here"),
            false => self.on_director_action(DirectorAction::AddCameras(videos)),
        }
    }

    fn add_cameras(&mut self, mut paths: Vec<PathBuf>) -> Update {
        if paths.is_empty() {
            return Update::Nothing;
        }
        let tools = match self.director_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.director_error(reason),
        };
        if paths.len() > 1 {
            self.state.director.several = true;
        }
        // With one camera, another video is another recording.
        if !self.state.director.several && !self.state.director.project.cameras.is_empty() {
            self.keep_director(true);
            self.forget_director_project();
        }
        let known = &self.state.director.project.cameras;
        paths.retain(|path| !known.iter().any(|c| c.path == *path));
        if paths.is_empty() {
            return self.director_error("This video is already there");
        }
        let room = MOST_CAMERAS.saturating_sub(known.len() + self.state.director.reading);
        let too_many = paths.len() > room;
        paths.truncate(room);
        self.state.director.reading += paths.len();
        if let Some(parts) = &mut self.director {
            for path in paths {
                parts.service.inspect(tools.clone(), path);
            }
        }
        match too_many {
            true => self.director_error("No more than 16 cameras can be added"),
            false => self.director_note(""),
        }
    }

    fn forget_director_project(&mut self) {
        self.director_pause();
        if let Some(parts) = &mut self.director {
            parts.service.forget_project();
            parts.track = None;
            parts.unkept = false;
            parts.analyze_when_ready = false;
        }
        let old = std::mem::take(&mut self.state.director);
        self.state.director = DirectorState {
            several: old.several,
            ready: old.ready,
            download: old.download,
            setup: old.setup,
            edits: old.edits,
            muted: old.muted,
            preview_error: old.preview_error,
            revision: old.revision + 1,
            ..DirectorState::default()
        };
    }

    /// A camera came or went, or another one gives the sound.
    fn cameras_changed(&mut self) -> Update {
        let state = &mut self.state.director;
        let waiting = |c: &Camera| c.synced == Synced::Waiting;
        state.stale = state.project.analysis.is_some() && state.project.cameras.iter().any(waiting);
        state.saved = None;
        state.status.clear();
        state.failed = false;
        if state.project.analysis.is_none() && state.reading == 0 {
            let cameras = state.project.cameras.clone();
            if let Some(parts) = self.director.as_mut().filter(|_| !cameras.is_empty()) {
                parts.service.recall(cameras);
            }
        }
        self.shots_changed()
    }

    fn set_camera_start(&mut self, id: u32, start: f64) -> Update {
        let Some(at) = self.camera_at(id) else {
            return Update::Nothing;
        };
        let state = &mut self.state.director;
        let longest = state.project.length();
        let camera = &mut state.project.cameras[at];
        let same = camera.synced == Synced::ByHand && (camera.clock.start - start).abs() < 0.005;
        if at == state.project.master || same || !start.is_finite() {
            return Update::Nothing;
        }
        if start >= longest || start + camera.duration <= 0.0 {
            return self
                .director_error("Then this camera would never record together with the sound");
        }
        camera.clock.start = start;
        camera.synced = Synced::ByHand;
        camera.sync_sure = 1.0;
        state.stale = state.project.analysis.is_some();
        state.project.recast();
        self.decide();
        self.director_note("")
    }

    // ---- analysis ----

    fn set_up_director(&mut self) {
        let Some(parts) = &mut self.director else {
            return;
        };
        self.state.director.ready = parts.service.ready();
        if !self.state.director.ready && !parts.service.runs(Work::Setup) {
            parts.service.set_up();
            self.state.director.setup = Some(("Starting the download".into(), None));
        }
    }

    fn analyze(&mut self) -> Update {
        if self.state.director.project.cameras.is_empty() {
            return self.director_error("Add a video first");
        }
        if self.state.director.reading > 0 {
            return self.director_error("One moment: the files are still being read");
        }
        let tools = match self.director_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.director_error(reason),
        };
        self.set_up_director();
        let ready = self.state.director.ready;
        let people = self.state.settings.director.people;
        let Some(parts) = &mut self.director else {
            return Update::Nothing;
        };
        // Begins by itself once everything it needs is there.
        parts.analyze_when_ready = !ready;
        if ready {
            let project = &self.state.director.project;
            parts.service.cancel(Work::Recall);
            parts.service.analyze(AnalyzeRequest {
                tools,
                cameras: project.cameras.clone(),
                master: project.master,
                people,
            });
            self.state.director.stages = Some(BTreeMap::new());
            self.state.director.part = None;
        }
        self.state.director.saved = None;
        self.director_note("")
    }

    /// The stretch to look at again: the one chosen for the export, or the
    /// selected shot's.
    fn look_again(&mut self) -> Update {
        let state = &self.state.director;
        let project = &state.project;
        if project.analysis.is_none() {
            return self.director_error("Analyse the video first");
        }
        let shot = state.selected.and_then(|id| project.shot(id));
        let Some((from, to)) = shot.map(|s| (s.start, s.end)).or(project.range) else {
            return self.director_error("Select a shot, or set where the video starts and ends");
        };
        let tools = match self.director_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.director_error(reason),
        };
        if !state.ready {
            return self.analyze();
        }
        let spans = project
            .cameras
            .iter()
            .enumerate()
            .filter_map(|(at, camera)| {
                let own = |t: f64| camera.clock.camera(t).clamp(0.0, camera.duration);
                let span = (own(from), own(to));
                (camera.synced.usable() && span.1 - span.0 > 0.2).then_some((at, span))
            });
        let request = LookRequest {
            tools,
            spans: spans.collect(),
            cameras: project.cameras.clone(),
            master: project.master,
        };
        if let Some(parts) = &mut self.director {
            parts.service.look_again(request);
        }
        self.state.director.stages = Some(BTreeMap::new());
        self.state.director.part = Some((from, to));
        self.director_note("")
    }

    fn configure_director(&mut self, settings: DirectorSettings) -> Update {
        let settings = settings.sound();
        let old = self.state.settings.director;
        if settings == old {
            return Update::Nothing;
        }
        self.update_settings(|s| s.director = settings);
        let state = &mut self.state.director;
        if settings.people != old.people {
            state.stale = state.project.analysis.is_some();
        }
        // These only change how the video is written.
        let same = DirectorSettings {
            short: old.short,
            rate: old.rate,
            quality: old.quality,
            people: old.people,
            even_sound: old.even_sound,
            ..settings
        };
        if same != old {
            if settings.shape != old.shape {
                state.project.refit(&settings);
            }
            self.decide();
        }
        self.mark_unkept();
        self.director_changed()
    }

    /// Decides the shots again, unless the user decides them.
    fn decide(&mut self) {
        let settings = self.state.settings.director;
        let project = &mut self.state.director.project;
        if !project.by_hand && project.analysis.is_some() {
            project.undoable(false, |project| {
                project.direct(&settings);
                true
            });
        }
        self.shots_changed();
    }

    fn change_shots(&mut self, change: Change, going_on: bool) -> Update {
        if self.state.director.busy() {
            return self.director_error("Finish or cancel what is running first");
        }
        // Names, whose a face is, and what is exported aren't shots.
        let shots = !matches!(
            change,
            Change::Name(..) | Change::Face { .. } | Change::Range(_)
        );
        if shots && !self.state.director.edits {
            return Update::Nothing;
        }
        let settings = self.state.settings.director;
        let project = &mut self.state.director.project;
        if !project.change(change, &settings, going_on) {
            return Update::Nothing;
        }
        // From here on nothing decides them anew but the user.
        project.by_hand |= shots;
        self.state.director.saved = None;
        self.state.director.status.clear();
        self.state.director.failed = false;
        if !going_on {
            return self.shots_changed();
        }
        // Each step of a drag would open the videos again.
        if let Some(parts) = &mut self.director {
            parts.service.dragged();
        }
        self.shots_are_others()
    }

    /// The shots are others: so are the preview and its pictures.
    fn shots_changed(&mut self) -> Update {
        let update = self.shots_are_others();
        self.follow_shots();
        update
    }

    /// Shows them in the preview and on the timeline.
    fn follow_shots(&mut self) {
        if let Some(parts) = &mut self.director {
            parts.service.cancel(Work::Drag);
        }
        self.load_directed();
        self.request_shot_thumbs();
    }

    fn shots_are_others(&mut self) -> Update {
        let state = &mut self.state.director;
        if let Some(id) = state
            .selected
            .filter(|id| state.project.shot(*id).is_none())
        {
            tracing::trace!("Shot {id} is gone");
            state.selected = None;
        }
        state.position = state.position.min(state.project.length());
        self.mark_unkept();
        self.director_changed()
    }

    fn mark_unkept(&mut self) {
        let found = self.state.director.project.analysis.is_some();
        if let Some(parts) = &mut self.director {
            parts.unkept |= found;
        }
    }

    /// Writes down what was found and changed, now and then or `now`.
    fn keep_director(&mut self, now: bool) {
        let settings = self.state.settings.director;
        let state = &self.state.director;
        let Some(parts) = &mut self.director else {
            return;
        };
        let due = parts.kept_at.is_none_or(|at| at.elapsed() >= KEEP_EVERY);
        if parts.unkept && (now || due) && !state.stale && state.project.analysis.is_some() {
            parts.service.keep(state.project.clone(), settings);
            parts.kept_at = Some(Instant::now());
            parts.unkept = false;
        }
    }

    pub(super) fn on_director_event(&mut self, event: DirectorEvent) -> Update {
        let Some(parts) = &mut self.director else {
            return Update::Nothing;
        };
        if !parts.service.admit(&event) {
            return Update::Nothing;
        }
        match event.update {
            DirectorUpdate::SettingUp { text, fraction } => {
                self.state.director.setup = Some((text, fraction));
                self.director_changed()
            }
            DirectorUpdate::SetUp(result) => {
                let analyze = std::mem::take(&mut parts.analyze_when_ready);
                self.state.director.ready = parts.service.ready();
                self.state.director.setup = None;
                match result {
                    Ok(()) if analyze => self.analyze(),
                    Ok(()) => self.director_note("Speaker View is ready"),
                    Err(error) => {
                        self.problem_elsewhere(
                            &[AppMode::Director],
                            "Speaker View could not be set up",
                            &error,
                        );
                        self.director_error(error)
                    }
                }
            }
            DirectorUpdate::Inspected { path, camera } => {
                let state = &mut self.state.director;
                state.reading = state.reading.saturating_sub(1);
                match camera {
                    Ok(camera) => {
                        if state.project.cameras.iter().any(|c| c.path == camera.path) {
                            return self.director_changed();
                        }
                        state.project.add(*camera);
                        self.cameras_changed()
                    }
                    Err(error) => {
                        let name = file_name_lossy(&path);
                        self.cameras_changed();
                        self.director_error(format!("{name}: {error}"))
                    }
                }
            }
            DirectorUpdate::Recalled(None) => Update::Nothing,
            DirectorUpdate::Recalled(Some(found)) => {
                let (mut project, settings) = *found;
                if self.state.director.project.analysis.is_some() {
                    return Update::Nothing;
                }
                project.forget_steps();
                self.state.director.project = project;
                self.update_settings(|s| s.director = settings);
                self.shots_changed();
                if let Some(parts) = &mut self.director {
                    parts.unkept = false;
                }
                self.director_note("This recording was analysed before: its shots are back")
            }
            DirectorUpdate::Progress { stage, fraction } => {
                if let Some(stages) = &mut self.state.director.stages {
                    stages.insert(stage, fraction);
                }
                self.director_changed()
            }
            DirectorUpdate::Analyzed(result) => {
                self.state.director.stages = None;
                match result {
                    Ok(found) => self.analyzed(*found),
                    Err(error) => self.analysis_failed(error),
                }
            }
            DirectorUpdate::LookedAgain(result) => {
                self.state.director.stages = None;
                let part = self.state.director.part.take();
                let (looked, part) = match (result, part) {
                    (Ok(looked), Some(part)) => (looked, part),
                    (Err(error), _) => return self.analysis_failed(error),
                    _ => return self.director_changed(),
                };
                let settings = self.state.settings.director;
                let project = &mut self.state.director.project;
                for look in looked {
                    project.look_again(look.camera, look.span, look.seen);
                }
                project.undoable(false, |project| {
                    project.direct_between(part, &settings);
                    true
                });
                self.shots_changed();
                self.director_note("This part was looked at again")
            }
            DirectorUpdate::Rendering { text, fraction } => {
                self.state.director.rendering = Some((text, fraction));
                Update::DirectorPosition
            }
            DirectorUpdate::Rendered(result) => {
                self.state.director.rendering = None;
                match result {
                    Ok(output) => {
                        tracing::info!("Speaker View: saved {}", output.display());
                        self.state.director.saved = Some(output.clone());
                        self.saved_to_edit(&[output]);
                        self.director_note("")
                    }
                    Err(error) => {
                        self.problem_elsewhere(
                            &[AppMode::Director],
                            "The Speaker View video wasn't saved",
                            &error,
                        );
                        self.director_error(error)
                    }
                }
            }
            DirectorUpdate::Thumb { shot, frame } => {
                if let Some(key) = parts.thumbs_asked.get(shot as usize) {
                    self.state.director.thumbs.insert(*key, Arc::new(frame));
                }
                self.director_changed()
            }
            DirectorUpdate::Sound(result) => {
                match (result, &mut parts.track) {
                    (Ok(file), Some((_, _, place))) => *place = Some(file),
                    (Err(error), _) => tracing::warn!("Speaker View: {error}"),
                    _ => {}
                }
                self.load_directed();
                Update::Nothing
            }
            DirectorUpdate::Rests => {
                self.follow_shots();
                Update::Nothing
            }
        }
    }

    fn analysis_failed(&mut self, error: String) -> Update {
        self.state.director.part = None;
        self.problem_elsewhere(&[AppMode::Director], "The analysis did not finish", &error);
        self.director_error(error)
    }

    fn analyzed(&mut self, found: crate::services::director::Found) -> Update {
        let settings = self.state.settings.director;
        let state = &mut self.state.director;
        let kept = state.project.by_hand && !state.project.shots.is_empty();
        let synced = found.synced.clone();
        let analysis: Analysis = found.into();
        let silent = analysis.turns.is_empty();
        state.project.analyzed(synced, analysis, &settings);
        state.stale = false;
        let lost = state.out_of_time();
        self.shots_changed();
        self.keep_director(true);
        if self.state.mode != AppMode::Director {
            let count = self.state.director.project.shots.len();
            self.notify(Notice {
                kind: NoticeKind::Saved,
                title: "The shots are decided".into(),
                detail: format!("{count} shots wait in Speaker View"),
                path: None,
                in_edit: false,
            });
        }
        if lost > 0 {
            return self.director_error(
                "A camera could not be lined up by its sound. Set when it starts, then analyse again",
            );
        }
        self.director_note(match (silent, kept) {
            (true, _) => "No speech was heard, so the whole scene is shown",
            (_, true) => "Your own shots were kept. Reset decides them again",
            _ => "",
        })
    }

    /// Pictures for the timeline that aren't there yet, one for each shot.
    fn request_shot_thumbs(&mut self) {
        let Ok(tools) = self.director_tools() else {
            return;
        };
        let state = &mut self.state.director;
        let mut shown = HashSet::new();
        let mut asked = Vec::new();
        let mut wanted = Vec::new();
        for shot in state.project.shots.iter().take(MOST_THUMBS) {
            let Some(camera) = state.project.cameras.get(shot.camera) else {
                continue;
            };
            let key = thumb_key(camera, shot.start, shot.end);
            if shown.insert(key) && !state.thumbs.contains_key(&key) {
                wanted.push((asked.len() as u32, camera.path.clone(), key.1 as f64 / 10.0));
                asked.push(key);
            }
        }
        if state.thumbs.len() > MOST_KEPT_THUMBS {
            state.thumbs.retain(|key, _| shown.contains(key));
        }
        if let Some(parts) = self.director.as_mut().filter(|_| !wanted.is_empty()) {
            parts.thumbs_asked = asked;
            parts.service.thumbs(ThumbsRequest {
                ffmpeg: tools.ffmpeg,
                wanted,
            });
        }
    }

    // ---- the video ----

    /// Where the video goes: the folder chosen, or beside the first file.
    pub fn directed_output(state: &AppState) -> Option<PathBuf> {
        let project = &state.director.project;
        let master = project.cameras.get(project.master)?;
        let name = output_name(&master.path);
        Some(editor::output_beside(state, &master.path).join(name))
    }

    fn render_directed(&mut self) -> Update {
        if self.state.director.busy() {
            return Update::Nothing;
        }
        if self.state.director.project.shots.is_empty() {
            return self.director_error("Analyse the video first");
        }
        let Some(mut output) = Self::directed_output(&self.state) else {
            return self.director_error("Add a video first");
        };
        let typed = self.state.director.output_name.trim().to_owned();
        if !typed.is_empty() {
            if let Err(error) = validate_output_name(&typed) {
                return self.director_error(error.to_string());
            }
            output.set_file_name(editor::with_mp4(&typed));
        }
        let tools = match self.director_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.director_error(reason),
        };
        self.director_pause();
        self.keep_director(true);
        tracing::info!("Speaker View: making {}", output.display());
        let request = RenderRequest {
            tools,
            project: self.state.director.project.clone(),
            settings: self.state.settings.director,
            output,
        };
        if let Some(parts) = &mut self.director {
            parts.service.render(request);
        }
        self.state.director.saved = None;
        self.state.director.rendering = Some(("Starting".into(), 0.0));
        self.director_note("")
    }

    // ---- preview ----

    pub(super) fn enter_director(&mut self) {
        let decoding = self.state.settings.hardware_decoding;
        let muted = self.state.director.muted;
        let Some(parts) = &mut self.director else {
            return;
        };
        self.state.director.ready = parts.service.ready();
        self.state.director.download = parts.service.download_size();
        self.state.director.revision += 1;
        if parts.player.is_none() {
            match (parts.factory)() {
                Ok(mut player) => {
                    if let Some(sink) = parts.sink.take() {
                        player.set_frame_sink(sink);
                    }
                    player.set_hardware_decoding(decoding);
                    let _ = player.set_muted(muted);
                    parts.player = Some(player);
                    self.state.director.preview_error = None;
                }
                Err(error) => {
                    tracing::warn!("Speaker View has no preview: {error}");
                    self.state.director.preview_error = Some(error.to_string());
                }
            }
        }
        let hidden = std::mem::take(&mut parts.hidden);
        let resume = std::mem::take(&mut parts.resume);
        self.load_directed();
        if hidden {
            self.directed("show the picture", |p| {
                p.hide_picture(false, false);
                Ok(())
            });
        }
        if resume && !self.state.director.playing {
            self.director_toggle_play();
        }
    }

    pub(super) fn leave_director(&mut self) {
        self.keep_director(true);
        if self.state.director.playing {
            self.directed("hide the picture", |p| {
                p.hide_picture(true, false);
                Ok(())
            });
            if let Some(parts) = &mut self.director {
                parts.hidden = true;
            }
        }
    }

    /// The master's sound for the preview, unless the one camera's own is it.
    fn directed_sound(&mut self) -> Option<PathBuf> {
        let project = &self.state.director.project;
        let master = project.cameras.get(project.master)?;
        if master.sounds.is_empty() {
            return None;
        }
        let (path, track) = (master.path.clone(), master.track);
        if track == 0 {
            return (project.cameras.len() > 1).then_some(path);
        }
        let known = self.director.as_ref().and_then(|p| p.track.clone());
        if let Some((of, number, file)) = known {
            if of == path && number == track {
                return file;
            }
        }
        let tools = self.director_tools().ok()?;
        if let Some(parts) = &mut self.director {
            parts.service.sound(tools, path.clone(), track);
            parts.track = Some((path, track, None));
        }
        None
    }

    /// Loads the cameras' cuts if they changed.
    fn load_directed(&mut self) {
        if self.state.mode != AppMode::Director {
            return;
        }
        let there = self.director.as_ref().is_some_and(|p| p.player.is_some());
        if !there {
            return;
        }
        let sound = self.directed_sound();
        let wanted = (cuts(&self.state.director.project), sound);
        let at = self.directed_position();
        let Some(parts) = self.director.as_mut().filter(|p| p.loaded != wanted) else {
            return;
        };
        parts.loaded = wanted.clone();
        parts.last_error = None;
        if wanted.0.is_empty() {
            self.state.director.playing = false;
            self.directed("stop", |p| p.stop());
            return;
        }
        parts.expected = Some((at, Instant::now()));
        self.directed("load", |p| {
            p.load_directed(&wanted.0, wanted.1.as_deref(), at)
        });
        if self.state.director.playing {
            self.directed("play", |p| p.play());
        }
    }

    /// Just before the end, where there still is a picture.
    fn directed_position(&self) -> f64 {
        let state = &self.state.director;
        state.position.min(state.project.length() - 0.05).max(0.0)
    }

    fn directed(
        &mut self,
        what: &str,
        command: impl FnOnce(&mut dyn PlaybackBackend) -> Result<(), PlaybackError>,
    ) {
        let player = self.director.as_mut().and_then(|p| p.player.as_mut());
        if let Some(Err(error)) = player.map(|p| command(p.as_mut())) {
            tracing::error!("Speaker View's preview could not {what}: {error}");
        }
    }

    fn director_toggle_play(&mut self) -> Update {
        if self.state.director.playing {
            self.director_pause();
            return self.director_changed();
        }
        let empty = self.director.as_ref().is_none_or(|p| p.loaded.0.is_empty());
        if empty {
            return Update::Nothing;
        }
        if self.state.director.position >= self.state.director.project.length() - 0.06 {
            self.director_seek(0.0);
        }
        self.state.director.playing = true;
        self.pause_for_edit();
        self.directed("play", |p| p.play());
        self.director_changed()
    }

    /// Another page's video starts playing.
    pub(super) fn director_pause_for_another(&mut self) {
        if let Some(parts) = &mut self.director {
            parts.resume |= self.state.director.playing;
        }
        self.director_pause();
    }

    fn director_pause(&mut self) {
        if std::mem::take(&mut self.state.director.playing) {
            self.directed("pause", |p| p.pause());
            self.state.director.revision += 1;
        }
    }

    fn director_seek(&mut self, at: f64) -> Update {
        if !at.is_finite() {
            return Update::Nothing;
        }
        let state = &mut self.state.director;
        state.position = at.clamp(0.0, state.project.length());
        let at = self.directed_position();
        let loaded = self
            .director
            .as_ref()
            .is_some_and(|p| !p.loaded.0.is_empty());
        if let Ok(time) = Timecode::from_secs_f64(at)
            .map_err(drop)
            .and_then(|t| loaded.then_some(t).ok_or(()))
        {
            self.directed("seek", |p| p.seek(time));
            if let Some(parts) = &mut self.director {
                parts.expected = Some((at, Instant::now()));
            }
        }
        Update::DirectorPosition
    }

    pub(super) fn on_director_playback(&mut self, event: PlaybackEvent) -> Update {
        let Some(parts) = &mut self.director else {
            return Update::Nothing;
        };
        match event {
            PlaybackEvent::Position(at) => {
                let at = at.as_secs_f64();
                if let Some((target, since)) = parts.expected {
                    if (at - target).abs() > SEEK_TOLERANCE && since.elapsed() < SEEK_TIMEOUT {
                        return Update::Nothing;
                    }
                    parts.expected = None;
                }
                let state = &mut self.state.director;
                // While paused the playhead is exactly where it was put.
                if !state.playing || at == state.position {
                    return Update::Nothing;
                }
                state.position = at.min(state.project.length());
                Update::DirectorPosition
            }
            PlaybackEvent::EndReached(true)
                if self.state.director.playing && parts.expected.is_none() =>
            {
                self.director_pause();
                self.state.director.position = self.state.director.project.length();
                self.director_changed()
            }
            PlaybackEvent::Error(message) | PlaybackEvent::Failed(message) => {
                // Once: every further seek would fail the same way.
                if parts.last_error.as_ref() == Some(&message) {
                    return Update::Nothing;
                }
                tracing::error!("Speaker View's preview: {message}");
                parts.last_error = Some(message);
                let cameras = self.state.director.project.cameras.iter();
                let gone = cameras.map(|c| &c.path).find(|path| !path.exists());
                match gone.map(|path| file_name_lossy(path)) {
                    Some(name) => self.director_error(format!("{name} was moved or deleted")),
                    None => Update::Nothing,
                }
            }
            _ => Update::Nothing,
        }
    }
}

/// The picture that stands for a shot: from a little after its start.
pub fn thumb_key(camera: &Camera, start: f64, end: f64) -> ThumbKey {
    let at = (start + 0.5).min((start + end) / 2.0);
    (camera.id, (camera.clock.camera(at).max(0.0) * 10.0) as i64)
}
