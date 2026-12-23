//! Decides what is shown when. Every moment each camera and each way to frame
//! it is worth something, and a change costs something; the shots are the
//! sequence worth most in all. So nobody is cut to for a short "yes", and a
//! change comes when someone really takes over. The same analysis and choices
//! always give the same shots.

use serde::{Deserialize, Serialize};

use super::cast::{Cast, Seen, UNSURE};
use super::crop::{alike, compose, Key, Scene, View};
use super::project::Camera;
use super::settings::DirectorSettings;
use super::voices::Turn;

/// Seconds of one step.
const STEP: f64 = 0.1;
/// What a change costs where the recording itself cuts, as a share of what it
/// costs elsewhere: the viewer sees another picture there anyway.
const AT_CUT: f64 = 0.35;

/// Why a shot shows what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Speaks,
    /// Somebody else spoke before.
    TakesOver,
    /// Several speak at once or answer each other quickly.
    Together,
    /// Nobody speaks: the last picture stays.
    Quiet,
    /// Somebody else speaks, but too briefly to change the picture for it.
    Kept,
    /// The recording itself cuts to another picture of the same people.
    OwnCut,
    /// The face of who speaks was never seen.
    Unseen,
    /// It is known, but isn't in the picture now.
    Lost,
    /// A face is seen, but it isn't sure enough that it is the speaker's.
    Unsure,
    /// Only a camera shows it that can't be used now.
    NoCamera,
    /// Who speaks isn't followed, as the user wants.
    NotFollowed,
    ByHand,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub id: u32,
    /// Seconds of the project.
    pub start: f64,
    pub end: f64,
    /// Which of the cameras.
    pub camera: usize,
    pub view: View,
    /// How sure it is who speaks and which face is theirs, 0 to 1.
    pub sure: f32,
    pub why: Why,
    /// What is shown of the picture when the user chose it.
    pub keys: Option<Vec<Key>>,
    /// The picture glides here from the shot before instead of cutting.
    pub glide: bool,
}

impl Shot {
    pub fn length(&self) -> f64 {
        self.end - self.start
    }
}

/// What the shots are decided from.
pub struct Facts<'a> {
    pub cameras: &'a [Camera],
    pub seen: &'a [Seen],
    pub turns: &'a [Turn],
    pub cast: &'a Cast,
    pub length: f64,
}

impl<'a> Facts<'a> {
    pub fn scene(&self, camera: usize) -> Option<Scene<'a>> {
        let shown = self.cameras.get(camera)?;
        Some(Scene {
            seen: self.seen.get(camera)?,
            clock: shown.clock,
            camera,
            size: shown.size,
            cast: self.cast,
        })
    }

    /// Who speaks at a moment.
    pub fn speaking(&self, at: f64) -> Vec<u32> {
        let turns = self.turns.iter().take_while(|t| t.start <= at);
        let voices = turns.filter(|t| at < t.end).map(|t| t.voice);
        let mut people: Vec<u32> = voices
            .filter_map(|voice| self.cast.with_voice(voice))
            .map(|speaker| speaker.id)
            .collect();
        people.sort_unstable();
        people.dedup();
        people
    }

    /// Why a speaker can't be framed at a moment. None if their face is
    /// surely known and on a camera that can be shown.
    pub fn doubt(&self, speaker: u32, at: f64) -> Option<Why> {
        let (mut unsure, mut elsewhere) = (false, false);
        for (index, camera) in self.cameras.iter().enumerate() {
            let look = self.scene(index).and_then(|scene| scene.known(speaker, at));
            match look {
                Some((_, sure)) if sure < UNSURE => unsure = true,
                Some(_) if camera.enabled && camera.synced.usable() => return None,
                Some(_) => elsewhere = true,
                None => {}
            }
        }
        let known = self.cast.speaker(speaker)?;
        Some(match () {
            () if elsewhere => Why::NoCamera,
            () if unsure => Why::Unsure,
            () if known.faces.iter().any(|link| link.holds()) => Why::Lost,
            () => Why::Unseen,
        })
    }

    /// Where a camera's own picture changes, in the project's time.
    fn own_cuts(&self, camera: usize) -> impl Iterator<Item = f64> + '_ {
        let shown = self.cameras.get(camera).zip(self.seen.get(camera));
        shown.into_iter().flat_map(|(camera, seen)| {
            let cuts = seen.cuts.iter();
            cuts.map(|cut| camera.clock.project(*cut))
        })
    }

    /// Whether the recording itself cuts there.
    pub fn cuts_at(&self, camera: usize, at: f64) -> bool {
        self.own_cuts(camera).any(|cut| (cut - at).abs() < 0.06)
    }
}

/// A way to show a moment.
struct Choice {
    camera: usize,
    view: View,
}

fn choices(facts: &Facts, settings: &DirectorSettings) -> Vec<Choice> {
    let mut choices = Vec::new();
    for (camera, shown) in facts.cameras.iter().enumerate() {
        if !shown.synced.usable() || !shown.enabled {
            continue;
        }
        choices.push(Choice {
            camera,
            view: View::Whole,
        });
        if !settings.speakers {
            continue;
        }
        // Only faces that surely go with a voice.
        let here: Vec<u32> = facts
            .cast
            .speakers
            .iter()
            .filter(|s| s.faces.iter().any(|f| f.camera == camera && f.holds()))
            .map(|s| s.id)
            .collect();
        let mut add = |view| choices.push(Choice { camera, view });
        here.iter().for_each(|person| add(View::One(*person)));
        // Of many people only some pairs matter: of those who speak most.
        let mut few = here.clone();
        let spoken = |id: &u32| {
            let voice = facts.cast.speaker(*id).map(|s| s.voice);
            let turns = facts.turns.iter().filter(|t| Some(t.voice) == voice);
            turns.map(|t| t.end - t.start).sum::<f64>()
        };
        few.sort_by(|a, b| spoken(b).total_cmp(&spoken(a)));
        few.truncate(5);
        few.sort_unstable();
        for (n, one) in few.iter().enumerate() {
            for other in &few[n + 1..] {
                add(View::Group(vec![*one, *other]));
            }
        }
        if (3..=5).contains(&here.len()) {
            add(View::Group(here.clone()));
        }
    }
    choices
}

/// What is known about each step.
struct Moments {
    /// Who speaks, as bits by the order of the people.
    speaking: Vec<u32>,
    /// Who speaks within a few seconds around.
    around: Vec<u32>,
}

impl Moments {
    fn new(facts: &Facts, count: usize, delay: f64) -> Self {
        let mut speaking = vec![0u32; count];
        for turn in facts.turns {
            let mut speakers = facts.cast.speakers.iter();
            let Some(person) = speakers.position(|s| s.voice == turn.voice) else {
                continue;
            };
            if person >= 32 {
                continue;
            }
            let step = |at: f64| (((at + delay) / STEP).round().max(0.0) as usize).min(count);
            for moment in &mut speaking[step(turn.start)..step(turn.end)] {
                *moment |= 1 << person;
            }
        }
        // Who speaks for a good part of the seconds around: an exchange.
        let reach = (3.0 / STEP) as usize;
        let mut around = vec![0u32; count];
        for person in 0..facts.cast.speakers.len().min(32) {
            let mut sums = vec![0usize; count + 1];
            for (at, moment) in speaking.iter().enumerate() {
                sums[at + 1] = sums[at] + (moment >> person & 1) as usize;
            }
            for (at, around) in around.iter_mut().enumerate() {
                let (from, to) = (at.saturating_sub(reach), (at + reach).min(count));
                // On both sides, so that a plain change of speaker is none.
                let before = sums[at] - sums[from];
                let after = sums[to] - sums[at];
                if before.min(after) as f64 * STEP > 0.5 {
                    *around |= 1 << person;
                }
            }
        }
        Self { speaking, around }
    }
}

/// Someone's face on one camera at every step.
struct Sight {
    camera: usize,
    person: u32,
    /// How good a picture of them it is, and how sure it is that it is them.
    /// None where they aren't seen, or not surely known.
    steps: Vec<Option<(f32, f32)>>,
    /// They are in this part of the recording at all, between two of its own
    /// cuts.
    about: Vec<bool>,
}

fn sights(facts: &Facts, choices: &[Choice], cuts: &[Vec<usize>], count: usize) -> Vec<Sight> {
    let mut sights: Vec<Sight> = Vec::new();
    for choice in choices {
        for person in choice.view.people() {
            let (camera, person) = (choice.camera, *person);
            if sights
                .iter()
                .any(|s| (s.camera, s.person) == (camera, person))
            {
                continue;
            }
            let Some(scene) = facts.scene(camera) else {
                continue;
            };
            let steps = (0..count).map(|step| {
                let (look, sure) = scene.known(person, (step as f64 + 0.5) * STEP)?;
                let size = (look.area.height / 0.35).min(1.0);
                let good =
                    0.45 * size + 0.3 * look.frontal + 0.15 * look.sure + 0.1 * look.area.inside();
                (sure >= UNSURE).then_some((good, sure))
            });
            let steps: Vec<Option<(f32, f32)>> = steps.collect();
            let mut about = vec![false; count];
            let ends = cuts[camera].iter().copied().chain([count]);
            let mut from = 0;
            for to in ends {
                let there = steps[from..to].iter().any(Option::is_some);
                about[from..to].fill(there);
                from = to;
            }
            sights.push(Sight {
                camera,
                person,
                steps,
                about,
            });
        }
    }
    sights
}

/// What every choice is worth at every step, in row after row of steps.
fn worth(
    facts: &Facts,
    choices: &[Choice],
    moments: &Moments,
    cuts: &[Vec<usize>],
) -> Vec<Vec<f32>> {
    let bit = |person: u32| {
        let at = facts.cast.speakers.iter().position(|s| s.id == person);
        at.filter(|at| *at < 32).map_or(0, |at| 1u32 << at)
    };
    let count = moments.speaking.len();
    let sights = sights(facts, choices, cuts, count);
    // Who is surely seen somewhere.
    let mut shown = vec![0u32; count];
    for sight in &sights {
        for (shown, look) in shown.iter_mut().zip(&sight.steps) {
            *shown |= if look.is_some() { bit(sight.person) } else { 0 };
        }
    }
    choices
        .iter()
        .map(|choice| {
            let camera = &facts.cameras[choice.camera];
            let people = choice.view.people();
            let bits = people.iter().fold(0, |all, p| all | bit(*p));
            let own: Vec<&Sight> = sights
                .iter()
                .filter(|s| s.camera == choice.camera && people.contains(&s.person))
                .collect();
            (0..count)
                .map(|step| {
                    let at = camera.clock.camera((step as f64 + 0.5) * STEP);
                    if at < 0.0 || at > camera.duration {
                        return -40.0;
                    }
                    let speaking = moments.speaking[step];
                    let several = speaking.count_ones() > 1;
                    if people.is_empty() {
                        return match speaking {
                            0 => 0.02,
                            _ if speaking & shown[step] == 0 => 0.5,
                            _ if several => 0.45,
                            _ => 0.1,
                        };
                    }
                    // Nobody is framed in a part of the recording they
                    // aren't in, however short it is.
                    if own.iter().any(|sight| !sight.about[step]) {
                        return -10.0;
                    }
                    let looks = own.iter().map(|sight| sight.steps[step]);
                    let least = looks.reduce(|a, b| {
                        let ((good, sure), (other, too)) = a.zip(b)?;
                        Some((good.min(other), sure.min(too)))
                    });
                    let Some((quality, sure)) = least.flatten() else {
                        return -0.8;
                    };
                    // The surer it is that it is them, the more it is worth.
                    let trust = 0.45 + 0.55 * sure;
                    let own = speaking & bits;
                    let value = match (people.len(), speaking) {
                        // Pauses leave the picture as it is.
                        (_, 0) => 0.05 * quality,
                        (1, _) if own == 0 => -0.6,
                        (1, _) if several => 0.4,
                        (1, _) => 1.0,
                        (_, _) if own == 0 => -0.5,
                        // Everyone who speaks, and nobody else.
                        (_, _) if own == speaking && own == bits => 1.15,
                        (_, _) if own == speaking && moments.around[step] & bits == bits => 0.8,
                        (_, _) if several => 0.5,
                        (_, _) => 0.2,
                    };
                    match value > 0.06 {
                        true => value * trust + 0.8 * quality,
                        false => value,
                    }
                })
                .collect()
        })
        .collect()
}

/// A shot that isn't over yet.
#[derive(Clone, Copy)]
struct Running {
    /// What everything up to now is worth.
    value: f64,
    /// Its first step.
    from: usize,
    /// It started where the recording itself cuts.
    cut: bool,
}

impl Running {
    const NONE: Self = Self {
        value: f64::NEG_INFINITY,
        from: 0,
        cut: false,
    };

    fn or(self, other: Self) -> Self {
        if other.value > self.value {
            other
        } else {
            self
        }
    }
}

/// What a shot that starts at a step follows.
#[derive(Clone, Copy)]
struct Start {
    value: f64,
    /// The choice of the shot before it, and that shot.
    choice: usize,
    before: Running,
}

/// How the shots may follow each other.
struct Pace {
    /// In steps.
    shortest: usize,
    /// What a change costs.
    price: f64,
    /// And where the recording itself cuts, so that the picture changes
    /// anyway. Going on with the same choice there costs nothing.
    at_cut: f64,
}

/// The best way through all steps: which choice from which step on.
///
/// The picture lasts [`Pace::shortest`] or longer after every change, also
/// after a cut of the recording and up to its next one. Only from one of its
/// cuts to another it may be shorter, as it is there anyway.
fn best_way(
    worth: &[Vec<f32>],
    cameras: &[usize],
    cuts: &[Vec<usize>],
    pace: &Pace,
) -> Vec<(usize, usize)> {
    let (count, steps) = (worth.len(), worth.first().map_or(0, Vec::len));
    if steps == 0 {
        return Vec::new();
    }
    // What a choice is worth up to a step.
    let sums: Vec<Vec<f64>> = worth
        .iter()
        .map(|values| {
            let mut sum = 0.0;
            let ends = values.iter().map(|v| {
                sum += f64::from(*v) * STEP;
                sum
            });
            std::iter::once(0.0).chain(ends).collect()
        })
        .collect();
    let sum = |s: usize, from: usize, to: usize| sums[s][to] - sums[s][from];
    let nothing = Start {
        value: f64::NEG_INFINITY,
        choice: usize::MAX,
        before: Running::NONE,
    };
    // For a shot of each choice that starts at a step: what is before it.
    // One for those the director starts, one for those at the camera's cuts.
    let mut starts = vec![nothing; count * steps];
    let mut at_cuts: std::collections::HashMap<(usize, usize), Start> = Default::default();
    // The best running shot of each choice that may be left at any time, and
    // the best that may be left where its camera cuts.
    let mut ready = vec![Running::NONE; count];
    let first = Running {
        value: 0.0,
        from: 0,
        cut: true,
    };
    let mut loose = vec![first; count];
    let mut last_cut = vec![0usize; count];
    for s in 0..count {
        at_cuts.insert(
            (0, s),
            Start {
                value: 0.0,
                ..nothing
            },
        );
    }
    // The two best of some running shots: a shot follows another choice.
    let two_best = |all: &mut dyn Iterator<Item = (usize, Running)>| {
        let mut two = [(usize::MAX, Running::NONE); 2];
        for (s, run) in all {
            if run.value > two[0].1.value {
                two = [(s, run), two[0]];
            } else if run.value > two[1].1.value {
                two[1] = (s, run);
            }
        }
        two
    };
    for at in 1..=steps {
        for s in 0..count {
            let now = f64::from(worth[s][at - 1]) * STEP;
            ready[s].value += now;
            loose[s].value += now;
            let from = at.checked_sub(pace.shortest);
            if let Some(from) = from.filter(|from| *from >= last_cut[s]) {
                let lasted = |start: &Start, cut| Running {
                    value: start.value + sum(s, from, at),
                    from,
                    cut,
                };
                ready[s] = ready[s].or(lasted(&starts[from * count + s], false));
                if let Some(start) = at_cuts.get(&(from, s)) {
                    ready[s] = ready[s].or(lasted(start, true));
                }
            }
        }
        if at == steps {
            break;
        }
        let two = two_best(&mut ready.iter().copied().enumerate());
        for s in 0..count {
            let (choice, before) = if two[0].0 == s { two[1] } else { two[0] };
            starts[at * count + s] = Start {
                value: before.value - pace.price,
                choice,
                before,
            };
        }
        for (camera, cuts) in cuts.iter().enumerate() {
            if cuts.binary_search(&at).is_err() {
                continue;
            }
            let own = |s: &usize| cameras[*s] == camera;
            let mut all = (0..count).filter(own).map(|s| (s, ready[s].or(loose[s])));
            let two = two_best(&mut all);
            for s in 0..count {
                let (choice, before) = if two[0].0 == s { two[1] } else { two[0] };
                if own(&s) {
                    let mut start = Start {
                        value: before.value - pace.at_cut,
                        choice,
                        before,
                    };
                    let same = ready[s].or(loose[s]);
                    if same.value >= start.value {
                        start = Start {
                            value: same.value,
                            choice: s,
                            before: same,
                        };
                    }
                    at_cuts.insert((at, s), start);
                    loose[s] = Running {
                        value: start.value,
                        from: at,
                        cut: true,
                    };
                    (ready[s], last_cut[s]) = (Running::NONE, at);
                } else if before.value - pace.price > starts[at * count + s].value {
                    starts[at * count + s] = Start {
                        value: before.value - pace.price,
                        choice,
                        before,
                    };
                }
            }
        }
    }
    let ends = (0..count).map(|s| (s, ready[s].or(loose[s])));
    let [(mut choice, mut run), _] = two_best(&mut ends.into_iter());
    let mut way = vec![(choice, run.from)];
    while run.from > 0 {
        let start = match run.cut {
            true => at_cuts[&(run.from, choice)],
            false => starts[run.from * count + choice],
        };
        (choice, run) = (start.choice, start.before);
        way.push((choice, run.from));
    }
    way.reverse();
    way
}

/// The shots of the whole project.
pub fn decide(facts: &Facts, settings: &DirectorSettings) -> Vec<Shot> {
    let steps = (facts.length / STEP).ceil() as usize;
    let choices = choices(facts, settings);
    if steps == 0 || choices.is_empty() {
        return Vec::new();
    }
    let delay = f64::from(settings.delay) / 10.0;
    let step = |at: f64| (at / STEP).round().max(0.0) as usize;
    // Where a camera's picture changes, and where it starts and ends.
    let exact: Vec<Vec<f64>> = facts
        .cameras
        .iter()
        .enumerate()
        .map(|(index, camera)| {
            let ends = [0.0, camera.duration].map(|at| camera.clock.project(at));
            let mut cuts: Vec<f64> = facts
                .own_cuts(index)
                .chain(ends)
                .filter(|cut| *cut > STEP && *cut < facts.length - STEP)
                .collect();
            cuts.sort_by(f64::total_cmp);
            cuts
        })
        .collect();
    let cuts: Vec<Vec<usize>> = exact
        .iter()
        .map(|cuts| {
            let mut steps: Vec<usize> = cuts.iter().map(|cut| step(*cut).min(steps)).collect();
            steps.dedup();
            steps
        })
        .collect();
    let moments = Moments::new(facts, steps, delay);
    let worth = worth(facts, &choices, &moments, &cuts);
    let cameras: Vec<usize> = choices.iter().map(|c| c.camera).collect();
    let price = f64::from(settings.rhythm.price());
    let pace = Pace {
        shortest: step(settings.rhythm.shortest()).max(1),
        price,
        at_cut: price * AT_CUT,
    };
    let way = best_way(&worth, &cameras, &cuts, &pace);
    // The exact moments: the cut itself, or when the voice starts.
    let moment = |from: usize, camera: usize, before: Option<usize>| {
        let at = from as f64 * STEP;
        let near = |times: &mut dyn Iterator<Item = f64>| {
            times
                .filter(|t| (t - at).abs() <= STEP * 1.01)
                .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
        };
        let of = |camera: usize| near(&mut exact[camera].iter().copied());
        of(camera)
            .or_else(|| before.and_then(of))
            .or_else(|| near(&mut facts.turns.iter().map(|t| t.start + delay)))
            .unwrap_or(at)
    };
    let mut shots: Vec<Shot> = Vec::new();
    for (choice, from) in way {
        let Choice { camera, view } = &choices[choice];
        let before = shots.last().map(|s| s.camera);
        let start = match from {
            0 => 0.0,
            _ => moment(from, *camera, before),
        };
        if let Some(last) = shots.last_mut() {
            last.end = start;
        }
        shots.push(Shot {
            id: 0,
            start,
            end: facts.length,
            camera: *camera,
            view: view.clone(),
            sure: 0.0,
            why: Why::Quiet,
            keys: None,
            glide: false,
        });
    }
    shots.retain(|s| s.length() > 1e-6);
    let mut shots = joined(shots, facts, settings);
    for at in 0..shots.len() {
        let (before, rest) = shots.split_at_mut(at);
        explain(&mut rest[0], before.last(), facts, settings);
        rest[0].id = at as u32 + 1;
    }
    if settings.smooth {
        for n in 1..shots.len() {
            let (before, after) = (&shots[n - 1], &shots[n]);
            shots[n].glide = may_glide(before, after, facts) && glides(&before.view, &after.view);
        }
    }
    shots
}

/// The same people may be elsewhere in the picture after a cut of the
/// recording: then it is another shot. Where the picture that is made stays
/// as it is, it is one shot over the cut.
fn joined(shots: Vec<Shot>, facts: &Facts, settings: &DirectorSettings) -> Vec<Shot> {
    let mut out: Vec<Shot> = Vec::new();
    for shot in shots {
        match out.last_mut() {
            Some(last) if same_picture(last, &shot, facts, settings) => last.end = shot.end,
            _ => out.push(shot),
        }
    }
    out
}

/// Whether two shots after each other show the same people of the same camera
/// in the same way, so that nobody could tell where one ends.
pub fn same_picture(
    before: &Shot,
    after: &Shot,
    facts: &Facts,
    settings: &DirectorSettings,
) -> bool {
    if before.camera != after.camera || before.view != after.view {
        return false;
    }
    let Some(scene) = facts.scene(before.camera) else {
        return false;
    };
    let looks = |shot: &Shot| {
        let span = (shot.start, shot.end);
        compose(&scene, &shot.view, span, shot.keys.as_deref(), settings)
    };
    alike(&looks(before), &looks(after))
}

/// Whether the picture can glide from one shot to the next: nothing else
/// changes between them.
pub fn may_glide(before: &Shot, after: &Shot, facts: &Facts) -> bool {
    before.camera == after.camera && !facts.cuts_at(after.camera, after.start)
}

/// Someone stays in the picture: it widens or narrows round them. From one
/// person to another it cuts, as a glide would only show what is between.
fn glides(before: &View, after: &View) -> bool {
    let shared = before.people().iter().any(|p| after.people().contains(p));
    shared && before != after
}

/// Why a shot is as it is, and how sure that is. `before`: the shot before it.
pub fn explain(shot: &mut Shot, before: Option<&Shot>, facts: &Facts, settings: &DirectorSettings) {
    let people = shot.view.people();
    // Steps with speech; with several who speak; with one of these people;
    // and with someone who can't be framed, by why.
    let (mut all, mut several, mut own) = (0.0f32, 0.0f32, 0.0f32);
    let mut doubts: Vec<(Why, f32)> = Vec::new();
    // How sure it is whose face it is, in all steps with speech.
    let mut sure = 0.0;
    let scene = facts.scene(shot.camera);
    let mut at = shot.start + STEP / 2.0;
    while at < shot.end {
        let speaking = facts.speaking(at);
        if !speaking.is_empty() {
            all += 1.0;
            several += if speaking.len() > 1 { 1.0 } else { 0.0 };
            let shown = speaking.iter().any(|p| people.contains(p));
            own += if shown { 1.0 } else { 0.0 };
            let known = |person: &u32| {
                let look = scene.as_ref().and_then(|scene| scene.known(*person, at));
                look.map_or(0.0, |(_, sure)| sure)
            };
            // Of people framed, how sure the faces here are; of the whole
            // scene, how sure it is who should be framed.
            sure += match people.is_empty() {
                false if shown => people.iter().map(known).fold(1.0, f32::min),
                false => 0.0,
                true => speaking.iter().map(known).fold(1.0, f32::min),
            };
            let doubt = speaking.iter().find_map(|person| facts.doubt(*person, at));
            if let Some(doubt) = doubt {
                match doubts.iter_mut().find(|(why, _)| *why == doubt) {
                    Some((_, steps)) => *steps += 1.0,
                    None => doubts.push((doubt, 1.0)),
                }
            }
        }
        at += STEP;
    }
    shot.sure = if all > 0.0 { sure / all } else { 1.0 };
    if shot.why == Why::ByHand {
        return;
    }
    let unknown: f32 = doubts.iter().map(|(_, steps)| steps).sum();
    let most = doubts.iter().max_by(|a, b| a.1.total_cmp(&b.1));
    // The recording cut, and nothing else changed.
    let recut = before.is_some_and(|before| {
        (before.camera, &before.view) == (shot.camera, &shot.view)
            && facts.cuts_at(shot.camera, shot.start)
    });
    shot.why = match (people.len(), most) {
        _ if !settings.speakers => Why::NotFollowed,
        _ if all < 2.0 => Why::Quiet,
        (_, Some((why, _))) if unknown >= all * 0.5 => *why,
        (0, _) if several > all * 0.3 => Why::Together,
        (0, _) => Why::Kept,
        _ if own < all * 0.5 => Why::Kept,
        _ if recut => Why::OwnCut,
        (1, _) if spoke_before(facts, shot.start).is_some_and(|p| !people.contains(&p)) => {
            Why::TakesOver
        }
        (1, _) => Why::Speaks,
        _ => Why::Together,
    };
}

/// Who spoke most in the few seconds before.
fn spoke_before(facts: &Facts, at: f64) -> Option<u32> {
    let within = |turn: &&Turn| turn.start < at && turn.end > at - 4.0;
    let mut spoken: Vec<(usize, f64)> = Vec::new();
    for turn in facts.turns.iter().filter(within) {
        let long = turn.end.min(at) - turn.start.max(at - 4.0);
        match spoken.iter_mut().find(|(voice, _)| *voice == turn.voice) {
            Some((_, all)) => *all += long,
            None => spoken.push((turn.voice, long)),
        }
    }
    // Not what overlaps a little with whoever takes over.
    spoken.retain(|(_, long)| *long > 0.5);
    let (voice, _) = spoken.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    facts.cast.with_voice(voice).map(|s| s.id)
}

#[cfg(test)]
mod tests {
    use super::super::cast::cast;
    use super::super::cast::tests::{face, turn};
    use super::super::cast::{Clock, FaceTrack};
    use super::super::project::tests::camera;
    use super::super::settings::Rhythm;
    use super::super::synchronization::Synced;
    use super::*;

    fn talks(turns: &[Turn], voice: usize) -> Vec<(f64, f64)> {
        let own = turns.iter().filter(|t| t.voice == voice);
        own.map(|t| (t.start, t.end)).collect()
    }

    /// Everyone sits in one camera's picture the whole time.
    fn one_camera(turns: &[Turn], count: usize, length: f64) -> (Vec<Camera>, Vec<Seen>) {
        let faces = (0..count)
            .map(|n| face(0.05 + 0.3 * n as f32, 0.0, length, &talks(turns, n)))
            .collect();
        let seen = Seen {
            faces,
            cuts: Vec::new(),
        };
        (vec![camera(length)], vec![seen])
    }

    fn directed(
        cameras: &[Camera],
        seen: &[Seen],
        turns: &[Turn],
        settings: &DirectorSettings,
    ) -> Vec<Shot> {
        let clocks: Vec<Clock> = cameras.iter().map(|c| c.clock).collect();
        let cast = cast(turns, seen, &clocks, &[]);
        let facts = Facts {
            cameras,
            seen,
            turns,
            cast: &cast,
            length: cameras[0].duration,
        };
        let shots = decide(&facts, settings);
        // Whatever is decided covers everything once.
        assert_eq!(shots[0].start, 0.0);
        assert_eq!(shots.last().unwrap().end, facts.length);
        assert!(shots.windows(2).all(|s| s[0].end == s[1].start));
        assert_eq!(decide(&facts, settings), shots);
        shots
    }

    fn views(shots: &[Shot]) -> Vec<View> {
        shots.iter().map(|s| s.view.clone()).collect()
    }

    fn settings() -> DirectorSettings {
        DirectorSettings {
            delay: 0,
            ..Default::default()
        }
    }

    #[test]
    fn the_picture_goes_to_whoever_takes_over() {
        let turns = [turn(0, 0.0, 8.0), turn(1, 8.0, 18.0), turn(0, 18.0, 30.0)];
        let (cameras, seen) = one_camera(&turns, 2, 30.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(views(&shots), [View::One(1), View::One(2), View::One(1)]);
        assert!((shots[1].start - 8.0).abs() < 0.11 && (shots[2].start - 18.0).abs() < 0.11);
        let whys: Vec<Why> = shots.iter().map(|s| s.why).collect();
        assert_eq!(whys, [Why::Speaks, Why::TakesOver, Why::TakesOver]);
        assert!(shots.iter().all(|s| s.sure > 0.6), "{shots:?}");
    }

    #[test]
    fn a_short_yes_does_not_cut_away() {
        let turns = [turn(0, 0.0, 20.0), turn(1, 9.0, 9.6)];
        let (cameras, seen) = one_camera(&turns, 2, 20.0);
        // Nor does it when the other one pauses meanwhile.
        let paused = [turn(0, 0.0, 9.0), turn(1, 9.1, 9.8), turn(0, 10.0, 20.0)];
        for turns in [&turns[..], &paused] {
            let shots = directed(&cameras, &seen, turns, &settings());
            assert_eq!(views(&shots), [View::One(1)], "{shots:?}");
        }
    }

    /// Laughter is sometimes heard as a voice: short bursts, also at once.
    #[test]
    fn a_listener_who_laughs_is_not_cut_to() {
        let mut turns = vec![turn(0, 0.0, 30.0)];
        let bursts = [8.0, 8.6, 9.1, 19.0, 19.5].map(|at| turn(1, at, at + 0.3));
        turns.extend(bursts);
        let (cameras, seen) = one_camera(&turns, 2, 30.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        let alone = |shot: &&Shot| shot.view == View::One(2);
        assert!(!shots.iter().any(|shot| alone(&shot)), "{shots:?}");
        assert!(shots.len() <= 3, "{shots:?}");
    }

    #[test]
    fn a_pause_holds_the_last_picture() {
        let turns = [turn(0, 0.0, 6.0), turn(0, 16.0, 24.0)];
        let (cameras, seen) = one_camera(&turns, 2, 30.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(shots[0].view, View::One(1));
        assert!(shots[0].end >= 24.0, "{shots:?}");
    }

    #[test]
    fn talking_at_once_shows_both() {
        let turns = [turn(0, 0.0, 14.0), turn(1, 8.0, 14.0), turn(1, 14.0, 24.0)];
        let (cameras, seen) = one_camera(&turns, 2, 24.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        let both = View::Group(vec![1, 2]);
        assert_eq!(views(&shots), [View::One(1), both, View::One(2)]);
        assert_eq!(shots[1].why, Why::Together);
        // The picture widens and narrows round who stays in it.
        assert!(shots[1].glide && shots[2].glide);
    }

    #[test]
    fn a_quick_exchange_is_one_shot_of_both_and_no_slideshow() {
        let turns: Vec<Turn> = (0..24)
            .map(|n| turn(n % 2, n as f64 * 1.1, n as f64 * 1.1 + 1.0))
            .collect();
        let (cameras, seen) = one_camera(&turns, 2, 27.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert!(shots.len() <= 3, "{shots:?}");
        let both = shots.iter().filter(|s| s.view == View::Group(vec![1, 2]));
        assert!(both.map(Shot::length).sum::<f64>() > 18.0);
    }

    #[test]
    fn no_shot_is_shorter_than_the_rhythm_allows() {
        let turns: Vec<Turn> = (0..20)
            .map(|n| turn(n % 3, n as f64 * 3.1, n as f64 * 3.1 + 2.9))
            .collect();
        let (cameras, seen) = one_camera(&turns, 3, 62.0);
        let count = |rhythm| {
            let settings = DirectorSettings {
                rhythm,
                ..settings()
            };
            let shots = directed(&cameras, &seen, &turns, &settings);
            let shortest = shots.iter().map(Shot::length).fold(f64::MAX, f64::min);
            assert!(
                shortest >= rhythm.shortest() - 0.21,
                "{rhythm:?}: {shortest}"
            );
            shots.len()
        };
        let counts = Rhythm::ALL.map(count);
        assert!(
            counts[0] <= counts[1] && counts[1] <= counts[2],
            "{counts:?}"
        );
        assert!(counts[2] > 8, "{counts:?}");
    }

    #[test]
    fn the_voice_of_someone_unseen_shows_the_whole_scene() {
        // The second voice never has a face.
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 22.0), turn(0, 22.0, 30.0)];
        let (cameras, seen) = one_camera(&turns, 1, 30.0);
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(views(&shots), [View::One(1), View::Whole, View::One(1)]);
        assert_eq!(shots[1].why, Why::Unseen);
    }

    #[test]
    fn who_leaves_the_picture_is_not_shown_any_more() {
        let turns = [turn(0, 0.0, 30.0)];
        let seen = [Seen {
            faces: vec![face(0.2, 0.0, 12.0, &[(0.0, 12.0)])],
            cuts: Vec::new(),
        }];
        let shots = directed(&[camera(30.0)], &seen, &turns, &settings());
        assert_eq!(views(&shots), [View::One(1), View::Whole]);
        assert!((shots[1].start - 12.0).abs() < 1.0, "{shots:?}");
    }

    #[test]
    fn without_knowing_who_speaks_nobody_is_chosen() {
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let (cameras, mut seen) = one_camera(&turns, 2, 20.0);
        // The mouths say nothing.
        for look in seen[0]
            .faces
            .iter_mut()
            .flat_map(|f: &mut FaceTrack| &mut f.looks)
        {
            look.speaks = 0.5;
        }
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(views(&shots), [View::Whole]);
    }

    #[test]
    fn the_video_s_own_cuts_start_new_shots_exactly() {
        let turns = [turn(0, 0.0, 20.0)];
        // One person, seen from two sides in turn.
        let seen = [Seen {
            faces: vec![
                face(0.2, 0.0, 6.9, &[(0.0, 20.0)]),
                face(0.6, 7.04, 8.0, &[(0.0, 20.0)]),
                face(0.2, 8.12, 20.0, &[(0.0, 20.0)]),
            ],
            cuts: vec![7.04, 8.12],
        }];
        let shots = directed(&[camera(20.0)], &seen, &turns, &settings());
        let starts: Vec<f64> = shots.iter().map(|s| s.start).collect();
        assert_eq!(starts, [0.0, 7.04, 8.12], "{shots:?}");
        // Nothing glides over a cut.
        assert!(shots.iter().all(|s| !s.glide));
    }

    #[test]
    fn the_camera_that_shows_the_speaker_best_is_chosen() {
        let turns = [turn(0, 0.0, 12.0), turn(1, 12.0, 24.0)];
        let near = |x, voice: usize| {
            let mut near = face(x, 0.0, 24.0, &talks(&turns, voice));
            near.looks.iter_mut().for_each(|l| l.area.height = 0.4);
            near
        };
        let alone = |track| Seen {
            faces: vec![track],
            cuts: Vec::new(),
        };
        let (_, wide) = one_camera(&turns, 2, 24.0);
        let seen = [wide[0].clone(), alone(near(0.4, 0)), alone(near(0.4, 1))];
        let mut cameras = vec![camera(24.0), camera(24.0), camera(24.0)];
        let shown = |cameras: &[Camera]| {
            let shots = directed(cameras, &seen, &turns, &settings());
            shots.iter().map(|s| s.camera).collect::<Vec<_>>()
        };
        assert_eq!(shown(&cameras), [1, 2]);
        // One that isn't in time with the others is never shown.
        cameras[2].synced = Synced::Unsure;
        assert_eq!(shown(&cameras), [1, 0]);
        cameras[2].synced = Synced::Sound;
        cameras[2].enabled = false;
        assert_eq!(shown(&cameras), [1, 0]);
    }

    #[test]
    fn a_camera_is_only_shown_while_it_records() {
        let turns = [turn(0, 0.0, 50.0)];
        let mut near = face(0.4, 0.0, 30.0, &[(0.0, 30.0)]);
        near.looks.iter_mut().for_each(|l| l.area.height = 0.4);
        let (_, wide) = one_camera(&turns, 1, 50.0);
        let late = Seen {
            faces: vec![near],
            cuts: Vec::new(),
        };
        let mut second = camera(30.0);
        second.clock.start = 10.0;
        let cameras = [camera(50.0), second];
        let shots = directed(&cameras, &[wide[0].clone(), late], &turns, &settings());
        for shot in shots.iter().filter(|s| s.camera == 1) {
            assert!(shot.start >= 9.99 && shot.end <= 40.01, "{shot:?}");
        }
        assert!(shots.iter().any(|s| s.camera == 1));
    }

    #[test]
    fn following_speakers_can_be_switched_off() {
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let (cameras, seen) = one_camera(&turns, 2, 20.0);
        let off = DirectorSettings {
            speakers: false,
            ..settings()
        };
        assert_eq!(
            views(&directed(&cameras, &seen, &turns, &off)),
            [View::Whole]
        );
    }

    /// The same person in the same place after a cut of the recording: nobody
    /// could tell where one shot ends.
    #[test]
    fn a_cut_that_changes_nothing_starts_no_shot() {
        let turns = [turn(0, 0.0, 20.0)];
        let shown = |second: f32| {
            let seen = [Seen {
                faces: vec![
                    face(0.4, 0.0, 9.8, &[(0.0, 20.0)]),
                    face(second, 10.0, 20.0, &[(0.0, 20.0)]),
                ],
                cuts: vec![10.0],
            }];
            directed(&[camera(20.0)], &seen, &turns, &settings())
        };
        assert_eq!(views(&shown(0.405)), [View::One(1)]);
        // Elsewhere in the picture it is another shot, and says why.
        let moved = shown(0.1);
        assert_eq!(views(&moved), [View::One(1), View::One(1)]);
        assert_eq!((moved[1].start, moved[1].why), (10.0, Why::OwnCut));
    }

    #[test]
    fn a_change_of_speaker_or_camera_is_never_merged_away() {
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let (cameras, seen) = one_camera(&turns, 2, 20.0);
        for rhythm in Rhythm::ALL {
            let settings = DirectorSettings {
                rhythm,
                ..settings()
            };
            let shots = directed(&cameras, &seen, &turns, &settings);
            assert_eq!(views(&shots), [View::One(1), View::One(2)], "{rhythm:?}");
        }
        // Two cameras with the same view of the same person.
        let shot = |camera, start: f64| Shot {
            id: 1,
            start,
            end: start + 10.0,
            camera,
            view: View::One(1),
            sure: 1.0,
            why: Why::Speaks,
            keys: None,
            glide: false,
        };
        let cameras = [camera(20.0), camera(20.0)];
        let seen = [seen[0].clone(), seen[0].clone()];
        let cast = cast(&turns, &seen, &[Clock::default(); 2], &[]);
        let facts = Facts {
            cameras: &cameras,
            seen: &seen,
            turns: &turns,
            cast: &cast,
            length: 20.0,
        };
        let same = |a: &Shot, b: &Shot| same_picture(a, b, &facts, &settings());
        assert!(same(&shot(0, 0.0), &shot(0, 10.0)));
        assert!(!same(&shot(0, 0.0), &shot(1, 10.0)));
    }

    /// Where the recording cuts often, only its own cuts make shorter shots:
    /// the director doesn't add one shortly before or after.
    #[test]
    fn the_director_s_own_changes_keep_away_from_the_recording_s_cuts() {
        let turns: Vec<Turn> = (0..14)
            .map(|n| turn(n % 2, n as f64 * 4.3, n as f64 * 4.3 + 4.1))
            .collect();
        let (_, whole) = one_camera(&turns, 2, 60.0);
        // Both stay in the picture, elsewhere after each cut.
        let cuts: Vec<f64> = (1..12).map(|n| f64::from(n) * 5.0).collect();
        let faces = (0..12).flat_map(|part| {
            let (from, to) = (f64::from(part) * 5.0, f64::from(part + 1) * 5.0 - 0.1);
            let aside = if part % 2 == 0 { 0.0 } else { 0.2 };
            let turns = &turns;
            (0..2).map(move |who| {
                face(
                    0.05 + 0.5 * who as f32 + aside,
                    from,
                    to,
                    &talks(turns, who),
                )
            })
        });
        assert_eq!(whole[0].faces.len(), 2);
        let seen = [Seen {
            faces: faces.collect(),
            cuts: cuts.clone(),
        }];
        for rhythm in Rhythm::ALL {
            let settings = DirectorSettings {
                rhythm,
                ..settings()
            };
            let shots = directed(&[camera(60.0)], &seen, &turns, &settings);
            let own = |at: f64| cuts.iter().any(|cut| (cut - at).abs() < 0.06);
            for pair in shots.windows(2) {
                let at = pair[1].start;
                if own(at) {
                    continue;
                }
                for near in [pair[0].length(), pair[1].length()] {
                    assert!(
                        near >= rhythm.shortest() - 0.21,
                        "{rhythm:?}: {near} at {at}"
                    );
                }
            }
        }
    }

    #[test]
    fn each_rhythm_directs_a_lively_talk_differently() {
        // Turns of one to nine seconds, always the same ones.
        let mut at = 0.0;
        let turns: Vec<Turn> = (0..60usize)
            .map(|n| {
                let long = 1.0 + ((n * 37) % 17) as f64 * 0.5;
                let turn = turn(n % 3, at, at + long);
                at += long + 0.2;
                turn
            })
            .collect();
        let (cameras, seen) = one_camera(&turns, 3, at);
        let counts = Rhythm::ALL.map(|rhythm| {
            let settings = DirectorSettings {
                rhythm,
                ..settings()
            };
            directed(&cameras, &seen, &turns, &settings).len()
        });
        println!("calm, natural, lively: {counts:?} shots of 60 turns");
        assert!(counts[0] * 5 <= counts[1] * 4, "{counts:?}");
        assert!(counts[1] * 11 <= counts[2] * 10, "{counts:?}");
    }

    /// However lively it may be, nobody is framed who may be the wrong one.
    #[test]
    fn no_rhythm_frames_someone_unsure() {
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0), turn(0, 20.0, 30.0)];
        let (cameras, mut seen) = one_camera(&turns, 2, 30.0);
        for look in seen[0].faces.iter_mut().flat_map(|f| &mut f.looks) {
            look.speaks = 0.5;
        }
        for rhythm in Rhythm::ALL {
            let settings = DirectorSettings {
                rhythm,
                ..settings()
            };
            let shots = directed(&cameras, &seen, &turns, &settings);
            assert_eq!(views(&shots), [View::Whole], "{rhythm:?}");
            assert!(
                matches!(shots[0].why, Why::Unsure | Why::Unseen),
                "{shots:?}"
            );
            assert!(shots[0].sure < UNSURE);
        }
    }

    #[test]
    fn a_shot_says_what_was_in_the_way() {
        let turns = [turn(0, 0.0, 20.0)];
        let mut cameras = vec![camera(20.0), camera(20.0)];
        let (_, wide) = one_camera(&turns, 1, 20.0);
        let seen = [Seen::default(), wide[0].clone()];
        cameras[1].enabled = false;
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(
            (&shots[0].view, shots[0].why),
            (&View::Whole, Why::NoCamera)
        );
        cameras[1].enabled = true;
        cameras[1].synced = Synced::Unsure;
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert_eq!(shots[0].why, Why::NoCamera);
        let off = DirectorSettings {
            speakers: false,
            ..settings()
        };
        let shots = directed(&cameras, &seen, &turns, &off);
        assert_eq!(shots[0].why, Why::NotFollowed);
        // Gone after a while: known, but not in the picture.
        let gone = [Seen {
            faces: vec![face(0.2, 0.0, 9.0, &[(0.0, 9.0)])],
            cuts: Vec::new(),
        }];
        let shots = directed(&[camera(20.0)], &gone, &turns, &settings());
        assert_eq!(shots.last().unwrap().why, Why::Lost);
    }

    #[test]
    fn an_hour_is_decided_quickly() {
        let turns: Vec<Turn> = (0..600)
            .map(|n| turn(n % 4, n as f64 * 6.0, n as f64 * 6.0 + 5.5))
            .collect();
        let (cameras, seen) = one_camera(&turns, 4, 3600.0);
        let started = std::time::Instant::now();
        let shots = directed(&cameras, &seen, &turns, &settings());
        assert!(shots.len() > 400);
        let took = started.elapsed().as_secs_f64();
        // About 8 s alone in a debug build; the rest is for a busy computer.
        assert!(took < 60.0, "{took}");
        println!("an hour decided twice in {took:.2} s");
    }
}
