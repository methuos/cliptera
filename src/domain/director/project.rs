//! A recording, its cameras, what was found in them, and the shots as the
//! user left them. What was found never changes by editing; the shots can be
//! decided again from it at any time.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::cast::{cast, Cast, Clock, Given, Look, Seen, Spot};
use super::crop::{area_at, compose, fitted, Composed, Key, View};
use super::face::Area;
use super::measures::{Doubt, Measures, Summary};
use super::settings::DirectorSettings;
use super::shots::{decide, explain, may_glide, same_picture, Facts, Shot, Why};
use super::synchronization::Synced;
use super::voices::Turn;
use crate::domain::media::Rational;

/// The shortest shot that can be made by hand, in seconds.
pub const SHORTEST: f64 = 0.2;
const MOST_UNDO: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub id: u32,
    pub path: PathBuf,
    /// Seconds.
    pub duration: f64,
    /// The picture as it is shown, in pixels.
    pub size: (u32, u32),
    pub rate: Rational,
    /// What its sound tracks are called.
    pub sounds: Vec<String>,
    /// Which of them is used.
    pub track: usize,
    /// When it started by its own clock, in seconds since midnight.
    pub timecode: Option<f64>,
    pub clock: Clock,
    pub synced: Synced,
    /// How sure the sound is of it, 0 to 1.
    pub sync_sure: f32,
    /// May be shown.
    pub enabled: bool,
}

/// What was found in the recordings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Analysis {
    pub turns: Vec<Turn>,
    /// One for each camera.
    pub seen: Vec<Seen>,
    pub cast: Cast,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Project {
    pub cameras: Vec<Camera>,
    /// The camera whose sound is used, and whose time is the project's.
    pub master: usize,
    pub analysis: Option<Analysis>,
    pub shots: Vec<Shot>,
    /// What is exported; everything if none.
    pub range: Option<(f64, f64)>,
    /// The shots are only changed by the user.
    pub by_hand: bool,
    /// What is known about the analysis; see [`Self::measure`].
    #[serde(skip)]
    pub measures: Measures,
    /// Counts how often the faces were looked for anew.
    #[serde(skip)]
    looked: u32,
    #[serde(skip)]
    past: Vec<Step>,
    #[serde(skip)]
    future: Vec<Step>,
    /// The last step may go on, as while something is dragged.
    #[serde(skip)]
    goes_on: bool,
}

/// What one change by the user can change.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    shots: Vec<Shot>,
    /// Who is who, with their names, and which faces it is about.
    cast: Cast,
    looked: u32,
    range: Option<(f64, f64)>,
}

/// A change of the shots.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// In two, at this time.
    Split(f64),
    /// With the shot after it.
    Join(u32),
    View(u32, View),
    Camera(u32, usize),
    /// Where a shot starts, and the one before it ends.
    Start(u32, f64),
    /// What is shown from the last change of the picture before `at` on.
    Crop {
        shot: u32,
        at: f64,
        area: Area,
    },
    /// The picture may be moved again from here on.
    AddKey {
        shot: u32,
        at: f64,
    },
    RemoveKey {
        shot: u32,
        key: usize,
    },
    /// Back to the picture that was decided.
    Automatic(u32),
    Glide(u32, bool),
    Name(u32, String),
    /// The face of a camera's track at a time of the project is this
    /// speaker's, or nobody's who speaks.
    Face {
        camera: usize,
        track: usize,
        at: f64,
        speaker: Option<u32>,
    },
    Range(Option<(f64, f64)>),
}

impl Project {
    pub fn length(&self) -> f64 {
        self.cameras.get(self.master).map_or(0.0, |c| c.duration)
    }

    /// Pictures a second of the video that is made.
    pub fn rate(&self, settings: &DirectorSettings) -> Rational {
        let own = || {
            let first = self.cameras.get(self.master).map(|c| c.rate);
            // Very uneven and very high rates become usual ones.
            first.filter(|r| (10.0..=60.5).contains(&r.as_f64()))
        };
        Rational::new(settings.rate, 1)
            .or_else(own)
            .unwrap_or(Rational {
                numerator: 30,
                denominator: 1,
            })
    }

    /// What is exported.
    pub fn span(&self) -> (f64, f64) {
        self.range.unwrap_or((0.0, self.length()))
    }

    pub fn facts(&self) -> Option<Facts<'_>> {
        let analysis = self.analysis.as_ref()?;
        Some(Facts {
            cameras: &self.cameras,
            seen: &analysis.seen,
            turns: &analysis.turns,
            cast: &analysis.cast,
            length: self.length(),
        })
    }

    /// Joins voices and faces again, after one of them changed. Whoever was
    /// known keeps their number and name.
    pub fn recast(&mut self) {
        let clocks: Vec<Clock> = self.cameras.iter().map(|c| c.clock).collect();
        if let Some(analysis) = &mut self.analysis {
            let known = std::mem::take(&mut analysis.cast);
            let fresh = cast(&analysis.turns, &analysis.seen, &clocks, &known.given);
            analysis.cast = fresh.known_from(&known, &analysis.seen);
        }
        self.measure();
    }

    /// Finds out again how much is known about who speaks. After the cameras
    /// that may be shown changed, or the project was read from a file.
    pub fn measure(&mut self) {
        let measures = self.facts().map(|facts| Measures::of(&facts));
        self.measures = measures.unwrap_or_default();
    }

    /// The shots, in numbers.
    pub fn summary(&self) -> Summary {
        let summary = self.facts().map(|facts| Summary::of(&self.shots, &facts));
        summary.unwrap_or_default()
    }

    /// The stretches in which who speaks can't be framed, but for those the
    /// user has decided about.
    pub fn doubts(&self) -> impl Iterator<Item = &Doubt> {
        self.measures.doubts.iter().filter(|doubt| {
            let shot = self.shot_at((doubt.start + doubt.end) / 2.0);
            shot.is_some_and(|shot| shot.why != Why::ByHand)
        })
    }

    /// The first of them after a moment, or else the first of all.
    pub fn next_doubt(&self, at: f64) -> Option<Doubt> {
        let later = self.doubts().find(|doubt| doubt.start > at);
        later.or_else(|| self.doubts().next()).copied()
    }

    /// Whether a shot and the one after it look the same, so that they may as
    /// well be one.
    pub fn same_as_next(&self, id: u32, settings: &DirectorSettings) -> bool {
        let pair = self.shots.windows(2).find(|pair| pair[0].id == id);
        pair.zip(self.facts())
            .is_some_and(|(pair, facts)| same_picture(&pair[0], &pair[1], &facts, settings))
    }

    /// Decides all shots, and forgets what the user changed in them.
    pub fn direct(&mut self, settings: &DirectorSettings) {
        let shots = self.facts().map(|facts| decide(&facts, settings));
        self.shots = shots.unwrap_or_default();
    }

    /// Decides the shots between two times again; those outside stay.
    pub fn direct_between(&mut self, (from, to): (f64, f64), settings: &DirectorSettings) {
        let Some(fresh) = self.facts().map(|facts| decide(&facts, settings)) else {
            return;
        };
        let part = |shots: &[Shot], from: f64, to: f64| -> Vec<Shot> {
            let within = shots
                .iter()
                .filter(|s| s.end > from + 1e-6 && s.start < to - 1e-6);
            within
                .map(|shot| Shot {
                    start: shot.start.max(from),
                    end: shot.end.min(to),
                    glide: shot.glide && shot.start > from,
                    ..shot.clone()
                })
                .collect()
        };
        let mut shots = part(&self.shots, 0.0, from);
        shots.extend(part(&fresh, from, to));
        shots.extend(part(&self.shots, to, self.length()));
        self.shots = shots;
        self.number();
    }

    /// Another camera. It is shown once it has been looked through.
    pub fn add(&mut self, mut camera: Camera) -> u32 {
        let id = self.cameras.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        camera.id = id;
        // The first one that has any sound gives it.
        let silent = self
            .cameras
            .get(self.master)
            .is_none_or(|c| c.sounds.is_empty());
        if silent && !camera.sounds.is_empty() && self.analysis.is_none() {
            self.master = self.cameras.len();
        }
        self.cameras.push(camera);
        if let Some(analysis) = &mut self.analysis {
            analysis.seen.push(Seen::default());
        }
        self.settle_master();
        id
    }

    /// Takes a camera out. What it was shown for is decided again; without
    /// the one that gives the sound, nothing that was found is left.
    pub fn remove(&mut self, camera: usize, settings: &DirectorSettings) {
        if camera >= self.cameras.len() {
            return;
        }
        self.cameras.remove(camera);
        self.forget_steps();
        if camera == self.master {
            let with_sound = self.cameras.iter().position(|c| !c.sounds.is_empty());
            self.master = with_sound.unwrap_or(0);
            self.forget_analysis();
            return;
        }
        if camera < self.master {
            self.master -= 1;
        }
        let Some(analysis) = &mut self.analysis else {
            return;
        };
        if camera < analysis.seen.len() {
            analysis.seen.remove(camera);
        }
        analysis.cast.without_camera(camera);
        let mut gone = Vec::new();
        for shot in &mut self.shots {
            if shot.camera == camera {
                gone.push((shot.start, shot.end));
                shot.camera = self.master;
                shot.keys = None;
            } else if shot.camera > camera {
                shot.camera -= 1;
            }
        }
        self.recast();
        for span in gone {
            self.direct_between(span, settings);
        }
    }

    /// Uses another camera's sound, and time.
    pub fn set_master(&mut self, camera: usize) -> bool {
        let usable = self
            .cameras
            .get(camera)
            .is_some_and(|c| !c.sounds.is_empty());
        if !usable || camera == self.master {
            return false;
        }
        self.master = camera;
        self.forget_analysis();
        true
    }

    /// Forgets everything that was found and decided.
    pub fn forget_analysis(&mut self) {
        self.analysis = None;
        self.shots.clear();
        self.range = None;
        self.by_hand = false;
        self.forget_steps();
        // Lined up with another one's time.
        for camera in &mut self.cameras {
            camera.clock = Clock::default();
            camera.synced = Synced::Waiting;
            camera.sync_sure = 0.0;
        }
        self.settle_master();
    }

    fn settle_master(&mut self) {
        if let Some(camera) = self.cameras.get_mut(self.master) {
            (camera.clock, camera.synced, camera.sync_sure) =
                (Clock::default(), Synced::Master, 1.0);
        }
    }

    /// Takes over what an analysis found. Shots made by hand stay, without
    /// the people who weren't found any more.
    pub fn analyzed(
        &mut self,
        synced: Vec<(Clock, Synced, f32)>,
        mut found: Analysis,
        settings: &DirectorSettings,
    ) {
        for (camera, synced) in self.cameras.iter_mut().zip(synced) {
            (camera.clock, camera.synced, camera.sync_sure) = synced;
        }
        // For who is who, by when they spoke.
        if let Some(before) = self.analysis.take() {
            found.cast = before.cast.heard_again(&before.turns, &found.turns);
        }
        self.analysis = Some(found);
        self.recast();
        self.forget_steps();
        if !self.by_hand || self.shots.is_empty() {
            self.by_hand = false;
            self.direct(settings);
            return;
        }
        for at in 0..self.shots.len() {
            let shot = &self.shots[at];
            let people = shot.view.people();
            if people.iter().any(|p| !self.knows(*p)) {
                (self.shots[at].view, self.shots[at].keys) = (View::Whole, None);
            }
            self.explain(at, settings);
        }
    }

    /// After the shape of the video changed, pictures chosen by hand have it
    /// too.
    pub fn refit(&mut self, settings: &DirectorSettings) {
        for shot in &mut self.shots {
            let Some(size) = self.cameras.get(shot.camera).map(|c| c.size) else {
                continue;
            };
            for key in shot.keys.iter_mut().flatten() {
                key.area = fitted(key.area, size, settings.shape);
            }
        }
    }

    /// Every shot has a number of its own.
    fn number(&mut self) {
        let mut next = self.shots.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        for at in 0..self.shots.len() {
            let id = self.shots[at].id;
            if self.shots[..at].iter().any(|s| s.id == id) {
                self.shots[at].id = next;
                next += 1;
            }
        }
    }

    pub fn shot(&self, id: u32) -> Option<&Shot> {
        self.shots.iter().find(|s| s.id == id)
    }

    /// The shot shown at a moment.
    pub fn shot_at(&self, at: f64) -> Option<&Shot> {
        let next = self.shots.partition_point(|s| s.start <= at);
        self.shots.get(next.saturating_sub(1))
    }

    pub fn cast(&self) -> Option<&Cast> {
        self.analysis.as_ref().map(|analysis| &analysis.cast)
    }

    /// Whether it is somebody who was heard or seen.
    pub fn knows(&self, id: u32) -> bool {
        self.cast().is_some_and(|cast| cast.place(id).is_some())
    }

    /// What a person is called: their name, or a letter.
    pub fn called(&self, id: u32) -> Option<String> {
        let cast = self.cast()?;
        let place = cast.place(id)?;
        let name = cast.name(id).map(str::to_owned);
        Some(name.unwrap_or_else(|| Cast::letter(place)))
    }

    /// Someone's face on a camera at a moment.
    pub fn look(&self, camera: usize, person: u32, at: f64) -> Option<Look> {
        self.facts()?.scene(camera)?.look(person, at)
    }

    /// How a shot looks.
    pub fn composed(&self, shot: &Shot, settings: &DirectorSettings) -> Option<Composed> {
        let facts = self.facts()?;
        let scene = facts.scene(shot.camera)?;
        let span = (shot.start, shot.end);
        let mut composed = compose(&scene, &shot.view, span, shot.keys.as_deref(), settings);
        // It glides here from what the last shot showed at its end.
        let before = self.shots.iter().position(|s| s.id == shot.id);
        let before = before.and_then(|at| self.shots.get(at.checked_sub(1)?));
        if let Some(before) = before.filter(|b| shot.glide && may_glide(b, shot, &facts)) {
            let span = (before.start, before.end);
            let last = compose(&scene, &before.view, span, before.keys.as_deref(), settings);
            if let ([from], [to]) = (&last.panes[..], &mut composed.panes[..]) {
                if !last.blurred && !composed.blurred {
                    to.keys[0].at = shot.start;
                    to.keys[0].glide = 0.9f64.min(shot.length() * 0.5);
                    let area = area_at(&from.keys, before.end);
                    to.keys.insert(
                        0,
                        Key {
                            at: shot.start,
                            area,
                            glide: 0.0,
                        },
                    );
                }
            }
        }
        Some(composed)
    }

    /// Whether a shot can start by gliding.
    pub fn can_glide(&self, id: u32) -> bool {
        let at = self.shots.iter().position(|s| s.id == id);
        match (at, self.facts()) {
            (Some(at), Some(facts)) if at > 0 => {
                may_glide(&self.shots[at - 1], &self.shots[at], &facts)
            }
            _ => false,
        }
    }

    // ---- changes by the user ----

    fn step(&self) -> Step {
        Step {
            shots: self.shots.clone(),
            cast: self.cast().cloned().unwrap_or_default(),
            looked: self.looked,
            range: self.range,
        }
    }

    fn take(&mut self, step: Step) {
        self.shots = step.shots;
        self.range = step.range;
        let Some(analysis) = &mut self.analysis else {
            return;
        };
        let given = analysis.cast.given != step.cast.given;
        // The faces of an earlier look aren't there any more: whose these are
        // is found again.
        let others = self.looked != step.looked;
        analysis.cast = step.cast;
        match others {
            true => self.recast(),
            false if given => self.measure(),
            false => {}
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.past.pop() else {
            return false;
        };
        self.goes_on = false;
        self.future.push(self.step());
        self.take(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.future.pop() else {
            return false;
        };
        self.goes_on = false;
        self.past.push(self.step());
        self.take(step);
        true
    }

    /// Nothing before now can be undone.
    pub fn forget_steps(&mut self) {
        self.past.clear();
        self.future.clear();
        self.goes_on = false;
    }

    /// Does `change` so that it can be undone. `going_on`: it goes on from
    /// the last one, as while something is dragged.
    pub fn change(&mut self, change: Change, settings: &DirectorSettings, going_on: bool) -> bool {
        self.undoable(going_on, |project| project.apply(change, settings))
    }

    /// Any change to the shots that can be undone. One that goes on is made
    /// from where it began: what an edge is dragged over, such as a move of
    /// the picture, is there again once it is dragged back.
    pub fn undoable(&mut self, going_on: bool, change: impl FnOnce(&mut Self) -> bool) -> bool {
        let before = self.step();
        let began = self.past.last().filter(|_| going_on && self.goes_on);
        let goes_on = began.is_some();
        if let Some(began) = began {
            (self.shots, self.range) = (began.shots.clone(), began.range);
        }
        if !change(self) || self.step() == before {
            self.take(before);
            self.goes_on = goes_on;
            return false;
        }
        if !goes_on {
            self.past.push(before);
            if self.past.len() > MOST_UNDO {
                self.past.remove(0);
            }
        }
        self.goes_on = true;
        self.future.clear();
        true
    }

    /// The keys of a shot, made the user's own.
    fn own_keys(&mut self, at: usize, settings: &DirectorSettings) -> Option<&mut Vec<Key>> {
        if self.shots[at].keys.is_none() {
            let shot = self.shots[at].clone();
            let composed = self.composed(
                &Shot {
                    glide: false,
                    ..shot
                },
                settings,
            )?;
            // A picture of parts becomes one.
            let keys = match &composed.panes[..] {
                [only] if !composed.blurred => only.keys.clone(),
                panes => {
                    let area = panes.first()?.keys.first()?.area;
                    let size = self.cameras.get(self.shots[at].camera)?.size;
                    vec![Key {
                        at: self.shots[at].start,
                        area: fitted(area, size, settings.shape),
                        glide: 0.0,
                    }]
                }
            };
            self.shots[at].keys = Some(keys);
        }
        self.shots[at].keys.as_mut()
    }

    fn apply(&mut self, change: Change, settings: &DirectorSettings) -> bool {
        let find = |shots: &[Shot], id: u32| shots.iter().position(|s| s.id == id);
        match change {
            Change::Split(time) => {
                let here = |s: &Shot| time - s.start >= SHORTEST && s.end - time >= SHORTEST;
                let Some(at) = self.shots.iter().position(here) else {
                    return false;
                };
                let mut second = self.shots[at].clone();
                second.start = time;
                second.glide = false;
                if let Some(keys) = &mut second.keys {
                    *keys = after(keys, time);
                }
                self.shots[at].end = time;
                if let Some(keys) = &mut self.shots[at].keys {
                    keys.retain(|k| k.at < time);
                }
                self.shots.insert(at + 1, second);
                self.number();
            }
            Change::Join(id) => {
                let Some(at) = find(&self.shots, id).filter(|at| at + 1 < self.shots.len()) else {
                    return false;
                };
                let gone = self.shots.remove(at + 1);
                self.shots[at].end = gone.end;
                if at + 1 < self.shots.len() && self.shots[at + 1].camera != self.shots[at].camera {
                    self.shots[at + 1].glide = false;
                }
                self.explain(at, settings);
            }
            Change::View(id, view) => {
                let Some(at) = find(&self.shots, id) else {
                    return false;
                };
                if view.people().iter().any(|p| !self.knows(*p)) {
                    return false;
                }
                let shot = &mut self.shots[at];
                (shot.view, shot.keys, shot.why) = (view, None, Why::ByHand);
                self.explain(at, settings);
            }
            Change::Camera(id, camera) => {
                let there = self.cameras.get(camera).is_some_and(|c| c.synced.usable());
                let Some(at) = find(&self.shots, id).filter(|_| there) else {
                    return false;
                };
                let shot = &mut self.shots[at];
                if shot.camera == camera {
                    return false;
                }
                (shot.camera, shot.keys, shot.why, shot.glide) = (camera, None, Why::ByHand, false);
                if let Some(next) = self.shots.get_mut(at + 1) {
                    next.glide = false;
                }
                self.explain(at, settings);
            }
            Change::Start(id, time) => {
                let Some(at) = find(&self.shots, id).filter(|at| *at > 0) else {
                    return false;
                };
                let least = self.shots[at - 1].start + SHORTEST;
                let most = self.shots[at].end - SHORTEST;
                if !time.is_finite() || least > most {
                    return false;
                }
                let time = time.clamp(least, most);
                self.shots[at - 1].end = time;
                self.shots[at].start = time;
                if let Some(keys) = &mut self.shots[at].keys {
                    *keys = after(keys, time);
                }
                if let Some(keys) = &mut self.shots[at - 1].keys {
                    keys.retain(|k| k.at < time);
                }
                self.explain(at - 1, settings);
                self.explain(at, settings);
            }
            Change::Crop {
                shot,
                at: time,
                area,
            } => {
                let Some(at) = find(&self.shots, shot) else {
                    return false;
                };
                let Some(size) = self.cameras.get(self.shots[at].camera).map(|c| c.size) else {
                    return false;
                };
                let Some(keys) = self.own_keys(at, settings) else {
                    return false;
                };
                let in_force = keys.iter().rposition(|k| k.at <= time).unwrap_or(0);
                keys[in_force].area = fitted(area, size, settings.shape);
            }
            Change::AddKey { shot, at: time } => {
                let Some(at) = find(&self.shots, shot) else {
                    return false;
                };
                let inside = time > self.shots[at].start + 0.05 && time < self.shots[at].end;
                let Some(keys) = self.own_keys(at, settings).filter(|_| inside) else {
                    return false;
                };
                if keys.iter().any(|k| (k.at - time).abs() < 0.1) {
                    return false;
                }
                let area = area_at(keys, time);
                let place = keys.partition_point(|k| k.at < time);
                keys.insert(
                    place,
                    Key {
                        at: time,
                        area,
                        glide: 0.8,
                    },
                );
            }
            Change::RemoveKey { shot, key } => {
                let keys = find(&self.shots, shot).and_then(|at| self.shots[at].keys.as_mut());
                let Some(keys) = keys.filter(|keys| key > 0 && key < keys.len()) else {
                    return false;
                };
                keys.remove(key);
            }
            Change::Automatic(id) => {
                let Some(at) = find(&self.shots, id) else {
                    return false;
                };
                self.shots[at].keys = None;
            }
            Change::Glide(id, on) => {
                if on && !self.can_glide(id) {
                    return false;
                }
                let Some(at) = find(&self.shots, id) else {
                    return false;
                };
                self.shots[at].glide = on;
            }
            Change::Name(id, name) => {
                let cast = self.analysis.as_mut().map(|a| &mut a.cast);
                let Some(known) = cast.and_then(|cast| cast.name_mut(id)) else {
                    return false;
                };
                let name: String = name.trim().chars().take(40).collect();
                *known = (!name.is_empty()).then_some(name);
            }
            Change::Face {
                camera,
                track,
                at,
                speaker,
            } => return self.give_face((camera, track), at, speaker, settings),
            Change::Range(range) => {
                let length = self.length();
                self.range = match range {
                    Some((from, to)) => {
                        let (from, to) = (from.clamp(0.0, length), to.clamp(0.0, length));
                        if to - from < 0.5 {
                            return false;
                        }
                        Some((from, to)).filter(|r| *r != (0.0, length))
                    }
                    None => None,
                };
            }
        }
        true
    }

    /// Whose a face is, from the user. Shots that weren't changed by hand are
    /// decided again with it.
    fn give_face(
        &mut self,
        (camera, track): (usize, usize),
        at: f64,
        speaker: Option<u32>,
        settings: &DirectorSettings,
    ) -> bool {
        let Some(at) = self.cameras.get(camera).map(|c| c.clock.camera(at)) else {
            return false;
        };
        let Some(analysis) = &mut self.analysis else {
            return false;
        };
        let seen = analysis.seen.get(camera).and_then(|s| s.faces.get(track));
        let Some(look) = seen.and_then(|face| face.at(at)) else {
            return false;
        };
        let voice = match speaker {
            Some(id) => match analysis.cast.speaker(id) {
                Some(speaker) => Some(speaker.voice),
                None => return false,
            },
            None => None,
        };
        let place = look.area.center();
        analysis.cast.given.push(Given {
            spot: Spot { camera, at, place },
            voice,
        });
        self.recast();
        if self.by_hand {
            self.explain_all(settings);
        } else {
            self.direct(settings);
        }
        true
    }

    /// Says anew why each shot is as it is, after who is who changed.
    pub fn explain_all(&mut self, settings: &DirectorSettings) {
        for at in 0..self.shots.len() {
            self.explain(at, settings);
        }
    }

    fn explain(&mut self, at: usize, settings: &DirectorSettings) {
        let mut shot = self.shots[at].clone();
        let before = at.checked_sub(1).map(|at| &self.shots[at]);
        if let Some(facts) = self.facts() {
            explain(&mut shot, before, &facts, settings);
        }
        self.shots[at] = shot;
    }

    /// Replaces what one camera saw between two of its own times, and joins
    /// voices and faces again. The shots are left alone.
    pub fn look_again(&mut self, camera: usize, (from, to): (f64, f64), fresh: Seen) {
        let Some(seen) = self.analysis.as_mut().and_then(|a| a.seen.get_mut(camera)) else {
            return;
        };
        let mut faces = Vec::new();
        for face in std::mem::take(&mut seen.faces) {
            let part = |keep: &dyn Fn(f64) -> bool| super::cast::FaceTrack {
                looks: face.looks.iter().filter(|l| keep(l.at)).copied().collect(),
            };
            faces.push(part(&|at| at < from));
            faces.push(part(&|at| at >= to));
        }
        faces.extend(fresh.faces);
        faces.retain(|face| !face.looks.is_empty());
        faces.sort_by(|a, b| a.start().total_cmp(&b.start()));
        seen.faces = faces;
        seen.cuts.retain(|cut| *cut < from || *cut >= to);
        seen.cuts.extend(fresh.cuts);
        seen.cuts.sort_by(f64::total_cmp);
        self.looked += 1;
        self.recast();
    }
}

/// The keys of a shot that now starts at `time`.
fn after(keys: &[Key], time: f64) -> Vec<Key> {
    let first = Key {
        at: time,
        area: area_at(keys, time),
        glide: 0.0,
    };
    // The first one is only where it started until now.
    let rest = keys.iter().skip(1).filter(|k| k.at > time).copied();
    std::iter::once(first).chain(rest).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::cast::tests::{face, turn};
    use super::*;
    use crate::utils::dice::Dice;

    pub(crate) fn camera(duration: f64) -> Camera {
        Camera {
            id: 1,
            path: "/v/camera.mp4".into(),
            duration,
            size: (1920, 1080),
            rate: Rational::new(25, 1).unwrap(),
            sounds: vec!["1".into()],
            track: 0,
            timecode: None,
            clock: Clock::default(),
            synced: Synced::Master,
            sync_sure: 1.0,
            enabled: true,
        }
    }

    fn settings() -> DirectorSettings {
        DirectorSettings::default()
    }

    /// Two people on one camera who speak for ten seconds each.
    fn project() -> Project {
        let turns = vec![turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let seen = Seen {
            faces: vec![
                face(0.1, 0.0, 20.0, &[(0.0, 10.0)]),
                face(0.7, 0.0, 20.0, &[(10.0, 20.0)]),
            ],
            cuts: Vec::new(),
        };
        let mut project = Project {
            cameras: vec![camera(20.0)],
            analysis: Some(Analysis {
                turns,
                seen: vec![seen],
                cast: Cast::default(),
            }),
            ..Project::default()
        };
        project.recast();
        project.direct(&settings());
        assert_eq!(project.shots.len(), 2);
        project
    }

    fn whole(project: &Project) {
        assert_eq!(project.shots[0].start, 0.0);
        assert_eq!(project.shots.last().unwrap().end, project.length());
        assert!(project.shots.windows(2).all(|s| s[0].end == s[1].start));
        let mut ids: Vec<u32> = project.shots.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), project.shots.len());
    }

    #[test]
    fn cameras_come_and_go_without_losing_the_rest() {
        let mut project = project();
        let shots = project.shots.clone();
        assert_eq!(project.add(camera(30.0)), 2);
        assert_eq!((project.master, project.shots.len()), (0, 2));
        // Not looked through yet, it isn't shown.
        assert!(
            !project.change(Change::Camera(1, 1), &settings(), false) || {
                project.undo();
                project.cameras[1].synced.usable()
            }
        );
        project.cameras[1].synced = Synced::Sound;
        assert!(project.change(Change::Camera(1, 1), &settings(), false));
        project.remove(1, &settings());
        whole(&project);
        assert!(project.shots.iter().all(|s| s.camera == 0));
        assert_eq!(project.shots.len(), shots.len());
        // Without the one that gave the sound, all begins again.
        let other = Camera {
            sounds: Vec::new(),
            ..camera(30.0)
        };
        project.add(other);
        project.remove(0, &settings());
        assert!(project.analysis.is_none() && project.shots.is_empty());
        assert!(!project.set_master(0), "it has no sound");
        project.add(camera(40.0));
        assert_eq!(project.master, 1, "the first with sound gives it");
    }

    #[test]
    fn another_analysis_keeps_names_and_shots_made_by_hand() {
        let mut project = project();
        project.change(Change::Name(1, "Sara".into()), &settings(), false);
        project.change(Change::Split(5.0), &settings(), false);
        project.by_hand = true;
        let found = project.analysis.clone().unwrap();
        let synced = vec![(Clock::default(), Synced::Master, 1.0)];
        project.analyzed(synced.clone(), found.clone(), &settings());
        assert_eq!(project.shots.len(), 3);
        assert_eq!(project.called(1).unwrap(), "Sara");
        project.by_hand = false;
        project.analyzed(synced, found, &settings());
        assert_eq!(project.shots.len(), 2);
    }

    #[test]
    fn every_change_can_be_undone_and_done_again() {
        let mut project = project();
        let found = project.analysis.clone();
        let decided = project.shots.clone();
        let changes = [
            Change::Split(5.0),
            Change::View(1, View::Whole),
            Change::Start(2, 11.5),
            Change::Glide(2, true),
            Change::Crop {
                shot: 2,
                at: 12.0,
                area: Area {
                    x: 0.3,
                    y: 0.1,
                    width: 0.3,
                    height: 0.8,
                },
            },
            Change::AddKey { shot: 2, at: 15.0 },
            Change::Join(1),
            Change::Name(1, " Sara ".into()),
            Change::Range(Some((2.0, 9.0))),
        ];
        let count = changes.len();
        for change in changes {
            assert!(
                project.change(change.clone(), &settings(), false),
                "{change:?}"
            );
            whole(&project);
        }
        assert_eq!(project.called(1).unwrap(), "Sara");
        let last = project.shots.clone();
        for _ in 0..count {
            assert!(project.undo());
        }
        assert!(!project.undo());
        assert_eq!((project.shots.clone(), project.range), (decided, None));
        assert_eq!(project.called(1).unwrap(), "A");
        while project.redo() {}
        assert_eq!(project.shots, last);
        project.change(Change::Name(1, String::new()), &settings(), false);
        assert_eq!(project.analysis, found);
    }

    #[test]
    fn a_drag_is_undone_in_one_step() {
        let mut project = project();
        for n in 0..5 {
            project.change(
                Change::Start(2, 10.5 + f64::from(n) * 0.3),
                &settings(),
                n > 0,
            );
        }
        assert!((project.shots[1].start - 11.7).abs() < 1e-9);
        project.undo();
        assert!((project.shots[1].start - 10.1).abs() < 0.11);
        assert!(!project.can_undo());
    }

    #[test]
    fn an_edge_dragged_over_a_move_and_back_leaves_it_there() {
        let mut project = project();
        project.change(Change::AddKey { shot: 1, at: 5.0 }, &settings(), false);
        let keys = project.shots[0].keys.clone();
        assert_eq!(keys.as_ref().unwrap().len(), 2);
        let start = project.shots[1].start;
        for (n, to) in [8.0, 3.0, start - 0.5].into_iter().enumerate() {
            assert!(project.change(Change::Start(2, to), &settings(), n > 0));
            whole(&project);
        }
        assert_eq!(project.shots[0].keys, keys);
        assert_eq!(project.shots[1].start, start - 0.5);
    }

    #[test]
    fn a_shot_that_starts_earlier_has_no_move_where_it_started() {
        let mut project = project();
        let start = project.shots[1].start;
        project.change(Change::AddKey { shot: 2, at: 15.0 }, &settings(), false);
        let keys = project.shots[1].keys.clone().unwrap();
        for to in [start - 3.0, start - 5.0, start + 2.0] {
            assert!(project.change(Change::Start(2, to), &settings(), false));
            let moved = project.shots[1].keys.as_ref().unwrap();
            assert_eq!((moved.len(), moved[0].at), (2, to));
            assert_eq!((moved[0].area, moved[1]), (keys[0].area, keys[1]));
        }
    }

    #[test]
    fn a_drag_that_begins_without_a_change_is_a_step_of_its_own() {
        let mut project = project();
        project.change(Change::Split(5.0), &settings(), false);
        project.explain_all(&settings());
        let split = project.shots.clone();
        let edge = split[1].clone();
        assert!(!project.change(Change::Start(edge.id, edge.start), &settings(), false));
        assert!(project.change(Change::Start(edge.id, 6.0), &settings(), true));
        assert!(project.change(Change::Start(edge.id, 7.0), &settings(), true));
        assert!(project.undo());
        assert_eq!(project.shots, split, "only the drag is undone");
        // Nor does one go on from what was undone.
        assert!(project.change(Change::Start(edge.id, 6.0), &settings(), true));
        assert!(project.undo());
        assert_eq!(project.shots, split);
    }

    #[test]
    fn what_cannot_be_done_leaves_the_shot_as_it_was() {
        let mut project = project();
        let shots = project.shots.clone();
        // A shot already has its picture where it starts.
        assert!(!project.change(Change::AddKey { shot: 1, at: 0.0 }, &settings(), false));
        assert_eq!(project.shots, shots);
        assert!(!project.can_undo());
    }

    #[test]
    fn a_crop_by_hand_moves_where_the_user_says() {
        let mut project = project();
        let crop = |x: f32, at: f64| Change::Crop {
            shot: 1,
            at,
            area: Area {
                x,
                y: 0.0,
                width: 0.3,
                height: 0.9,
            },
        };
        project.change(crop(0.0, 1.0), &settings(), false);
        project.change(Change::AddKey { shot: 1, at: 5.0 }, &settings(), false);
        project.change(crop(0.5, 6.0), &settings(), false);
        let shot = project.shots[0].clone();
        let composed = project.composed(&shot, &settings()).unwrap();
        let x = |at| area_at(&composed.panes[0].keys, at).x;
        assert!(x(4.9) < 0.1 && x(6.0) > 0.4, "{composed:?}");
        assert!(x(5.4) > x(4.9) && x(5.4) < x(6.0));
        project.change(Change::RemoveKey { shot: 1, key: 1 }, &settings(), false);
        assert_eq!(project.shots[0].keys.as_ref().unwrap().len(), 1);
        project.change(Change::Automatic(1), &settings(), false);
        assert_eq!(project.shots[0].keys, None);
    }

    #[test]
    fn only_the_chosen_part_is_decided_again() {
        let mut project = project();
        project.change(Change::View(1, View::Whole), &settings(), false);
        project.change(Change::View(2, View::Whole), &settings(), false);
        project.direct_between((12.0, 20.0), &settings());
        whole(&project);
        assert_eq!(project.shot_at(5.0).unwrap().view, View::Whole);
        assert_eq!(project.shot_at(11.0).unwrap().view, View::Whole);
        assert_eq!(project.shot_at(15.0).unwrap().view, View::One(2));
    }

    #[test]
    fn looking_again_replaces_only_that_stretch_and_keeps_names() {
        let mut project = project();
        project.change(Change::Name(2, "Omar".into()), &settings(), false);
        // This time the second person is elsewhere between 12 and 15.
        let fresh = Seen {
            faces: vec![face(0.4, 12.0, 14.8, &[(12.0, 14.8)])],
            cuts: vec![13.0],
        };
        project.look_again(0, (12.0, 15.0), fresh);
        let x = |at| project.look(0, 2, at).unwrap().area.x;
        assert!((x(11.0) - 0.7).abs() < 0.01 && (x(13.0) - 0.4).abs() < 0.01);
        assert!((x(17.0) - 0.7).abs() < 0.01);
        assert_eq!(project.called(2).unwrap(), "Omar");
        assert_eq!(project.analysis.unwrap().seen[0].cuts, [13.0]);
    }

    #[test]
    fn undoing_past_another_look_keeps_faces_and_voices_together() {
        let mut project = project();
        project.change(Change::Name(2, "Omar".into()), &settings(), false);
        project.change(Change::Split(5.0), &settings(), false);
        let fresh = Seen {
            faces: vec![face(0.4, 0.0, 3.0, &[(0.0, 3.0)])],
            cuts: vec![3.0],
        };
        project.look_again(0, (0.0, 3.0), fresh);
        let links = |project: &Project| project.cast().unwrap().speakers[1].faces.clone();
        let now = links(&project);
        project.undo();
        assert_eq!(
            links(&project),
            now,
            "tracks of the last look, not of the first"
        );
        assert_eq!(project.called(2).unwrap(), "Omar");
        project.undo();
        assert_eq!(project.called(2).unwrap(), "B");
    }

    /// Someone who listens is seen beside the two who speak.
    #[test]
    fn a_face_can_be_given_to_a_speaker_by_hand_and_taken_back() {
        let mut project = project();
        let seen = &mut project.analysis.as_mut().unwrap().seen[0];
        seen.faces.push(face(0.4, 0.0, 20.0, &[]));
        project.recast();
        project.direct(&settings());
        let listener = project.cast().unwrap().onlookers[0].id;
        let decided = (project.shots.clone(), project.cast().cloned());
        assert_eq!(project.cast().unwrap().detected(), 3);
        // It was them who spoke first, and not the one at 0.1.
        let give = Change::Face {
            camera: 0,
            track: 2,
            at: 3.0,
            speaker: Some(1),
        };
        assert!(project.change(give, &settings(), false));
        let x = |project: &Project| project.look(0, 1, 5.0).unwrap().area.x;
        assert!((x(&project) - 0.4).abs() < 0.01);
        assert_eq!(project.shots[0].view, View::One(1));
        assert!(project.shots[0].sure > 0.97, "but for its last moment");
        let cast = project.cast().unwrap();
        assert_eq!(cast.onlookers.len(), 1, "the one before is none now");
        assert_ne!(cast.onlookers[0].id, listener, "somebody else");
        project.undo();
        assert_eq!((project.shots.clone(), project.cast().cloned()), decided);
        // Shots made by hand aren't decided again by it.
        project.change(Change::Split(5.0), &settings(), false);
        project.by_hand = true;
        let nobody = Change::Face {
            camera: 0,
            track: 0,
            at: 3.0,
            speaker: None,
        };
        assert!(project.change(nobody, &settings(), false));
        assert_eq!(project.shots.len(), 3);
        assert_eq!(project.shots[0].why, Why::Unseen);
    }

    #[test]
    fn a_new_analysis_that_counts_the_voices_the_other_way_round_is_seen_through() {
        let mut project = project();
        project.change(Change::Name(1, "Sara".into()), &settings(), false);
        project.change(Change::View(1, View::One(1)), &settings(), false);
        project.by_hand = true;
        let mut found = project.analysis.clone().unwrap();
        found.turns = vec![turn(1, 0.0, 10.0), turn(0, 10.0, 20.0)];
        found.cast = Cast::default();
        let synced = vec![(Clock::default(), Synced::Master, 1.0)];
        project.analyzed(synced, found, &settings());
        let cast = project.cast().unwrap();
        let first = cast.with_voice(1).unwrap();
        assert_eq!((first.id, first.name.as_deref()), (1, Some("Sara")));
        assert_eq!(project.shots[0].view, View::One(1));
        assert!((project.look(0, 1, 5.0).unwrap().area.x - 0.1).abs() < 0.01);
    }

    #[test]
    fn a_project_is_the_same_after_it_was_saved() {
        let mut project = project();
        project.change(Change::Split(4.0), &settings(), false);
        let text = serde_json::to_string(&project).unwrap();
        let mut read: Project = serde_json::from_str(&text).unwrap();
        assert!(!read.can_undo());
        project.forget_steps();
        read.forget_steps();
        assert_eq!(read.cameras, project.cameras);
        assert_eq!(read.shots.len(), project.shots.len());
        for (read, saved) in read.shots.iter().zip(&project.shots) {
            assert!((read.start - saved.start).abs() < 1e-9);
            assert_eq!((&read.view, read.why), (&saved.view, saved.why));
        }
        let (read, saved) = (read.analysis.unwrap(), project.analysis.unwrap());
        assert_eq!(read.turns.len(), saved.turns.len());
        assert_eq!(read.cast.ids().count(), 2);
        assert_eq!(read.cast.speakers[0].name, saved.cast.speakers[0].name);
    }

    /// `CLIPTERA_ANYTHING=5000 cargo test --lib whatever` tries many more.
    #[test]
    fn whatever_is_done_by_hand_leaves_shots_that_make_sense() {
        let tries = std::env::var("CLIPTERA_ANYTHING").ok();
        let tries: u64 = tries.map_or(60, |n| n.parse().unwrap());
        for number in 1..=tries {
            let mut dice = Dice::new(number);
            let mut project = project();
            let first = (
                project.shots.clone(),
                project.cast().cloned(),
                project.range,
            );
            let mut done = Vec::new();
            for _ in 0..MOST_UNDO - 1 {
                let shots: Vec<u32> = project.shots.iter().map(|s| s.id).collect();
                let (shot, at) = (dice.id(&shots), dice.time(20.0));
                let change = match dice.below(14) {
                    0..=2 => Change::Split(at),
                    3 => Change::Join(shot),
                    4 => {
                        let views = [
                            View::Whole,
                            View::One(1),
                            View::One(2),
                            View::One(9),
                            View::Group(vec![1, 2]),
                        ];
                        Change::View(shot, views[dice.below(views.len())].clone())
                    }
                    5 => Change::Camera(shot, dice.below(3)),
                    6 | 7 => Change::Start(shot, at),
                    8 => {
                        let mut side = || dice.between(-0.5, 1.5) as f32;
                        let area = Area {
                            x: side(),
                            y: side(),
                            width: side(),
                            height: side(),
                        };
                        Change::Crop { shot, at, area }
                    }
                    9 => Change::AddKey { shot, at },
                    10 => Change::RemoveKey {
                        shot,
                        key: dice.below(3),
                    },
                    11 => Change::Automatic(shot),
                    12 => Change::Glide(shot, dice.one_in(2)),
                    _ => Change::Range(match dice.one_in(3) {
                        true => None,
                        false => Some((at, dice.time(20.0))),
                    }),
                };
                done.push(format!("{change:?}"));
                project.change(change, &settings(), dice.one_in(4));
                sensible(&project, &done);
            }
            let last = project.shots.clone();
            while project.undo() {
                sensible(&project, &done);
            }
            let now = (
                project.shots.clone(),
                project.cast().cloned(),
                project.range,
            );
            assert_eq!(now, first, "try {number}: {done:#?}");
            while project.redo() {}
            assert_eq!(project.shots, last, "try {number}: {done:#?}");
        }
    }

    /// The shots follow each other through all of the video, and each has a
    /// picture within its camera's.
    fn sensible(project: &Project, done: &[String]) {
        let last = &done[done.len().saturating_sub(8)..];
        whole(project);
        for shot in &project.shots {
            assert!(shot.length() >= SHORTEST - 1e-9, "{shot:?}\n{last:#?}");
            if let Some(keys) = &shot.keys {
                assert_eq!(keys[0].at, shot.start, "{shot:?}\n{last:#?}");
                let follow = keys.windows(2).all(|pair| pair[0].at < pair[1].at);
                let within = keys.iter().all(|key| key.at < shot.end);
                assert!(follow && within, "{shot:?}\n{last:#?}");
            }
            let composed = project.composed(shot, &settings()).unwrap();
            assert!(!composed.panes.is_empty());
            for key in composed.panes.iter().flat_map(|pane| &pane.keys) {
                let area = key.area;
                let inside = area.x >= -1e-4
                    && area.y >= -1e-4
                    && area.right() <= 1.0 + 1e-4
                    && area.y + area.height <= 1.0 + 1e-4;
                assert!(
                    inside && area.width > 0.01 && area.height > 0.01,
                    "{area:?} of {shot:?}\n{last:#?}"
                );
            }
        }
        if let Some((from, to)) = project.range {
            assert!(0.0 <= from && from < to && to <= project.length());
        }
    }

    #[test]
    fn impossible_changes_change_nothing() {
        let mut project = project();
        for change in [
            Change::Split(0.05),
            Change::Join(2),
            Change::View(1, View::One(99)),
            Change::Camera(1, 7),
            Change::Start(1, 3.0),
            Change::Start(2, f64::NAN),
            Change::RemoveKey { shot: 1, key: 0 },
            Change::Range(Some((3.0, 3.1))),
        ] {
            assert!(
                !project.change(change.clone(), &settings(), false),
                "{change:?}"
            );
        }
        assert!(!project.can_undo());
    }
}
