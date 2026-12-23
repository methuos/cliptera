//! Who is who: joins the voices heard with the faces seen. People are told
//! apart by their voice, so that each is the same one before and after a cut
//! and on every camera. Nobody is recognized: the names are "Speaker A" and
//! so on until the user types others.

use serde::{Deserialize, Serialize};

use super::face::Area;
use super::tracking::Track;
use super::voices::Turn;

/// Seconds between two looks at a face.
pub const LOOK: f64 = 0.2;

/// A face at a moment, and how likely it is that it speaks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// Seconds of the camera's own time.
    pub at: f64,
    pub area: Area,
    /// How sure it is that this is a face.
    pub sure: f32,
    /// How far it looks at the camera.
    pub frontal: f32,
    /// From the mouth and the sound together, 0 to 1.
    pub speaks: f32,
}

/// One face for as long as it is seen without a cut.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FaceTrack {
    pub looks: Vec<Look>,
}

impl FaceTrack {
    /// A track with how likely it is at a moment that the face speaks.
    pub fn new(track: &Track, speaks: impl Fn(f64) -> f32) -> Self {
        let looks = track.glimpses.iter().map(|g| Look {
            at: g.at,
            area: g.area,
            sure: g.sure,
            frontal: g.frontal,
            speaks: speaks(g.at),
        });
        Self {
            looks: looks.collect(),
        }
    }

    pub fn start(&self) -> f64 {
        self.looks.first().map_or(0.0, |l| l.at)
    }

    pub fn end(&self) -> f64 {
        self.looks.last().map_or(0.0, |l| l.at)
    }

    /// The face at a moment of the camera's time, if it is seen then.
    pub fn at(&self, at: f64) -> Option<Look> {
        // A look counts for the time around it.
        const AROUND: f64 = LOOK * 1.1;
        let next = self.looks.partition_point(|l| l.at < at);
        let (before, after) = (
            next.checked_sub(1).map(|i| self.looks[i]),
            self.looks.get(next).copied(),
        );
        match (before, after) {
            (Some(a), Some(b)) => {
                let share = ((at - a.at) / (b.at - a.at)) as f32;
                let near = if share < 0.5 { a } else { b };
                Some(Look {
                    at,
                    area: a.area.towards(&b.area, share),
                    ..near
                })
            }
            (Some(only), None) | (None, Some(only)) => {
                ((only.at - at).abs() <= AROUND).then_some(only)
            }
            (None, None) => None,
        }
    }

    /// Its usual place.
    pub fn usual(&self) -> Area {
        let middle = |value: fn(&Area) -> f32| {
            let mut all: Vec<f32> = self.looks.iter().map(|l| value(&l.area)).collect();
            all.sort_by(f32::total_cmp);
            all.get(all.len() / 2).copied().unwrap_or(0.0)
        };
        let (width, height) = (middle(|a| a.width), middle(|a| a.height));
        Area {
            x: middle(|a| a.center().0) - width / 2.0,
            y: middle(|a| a.center().1) - height / 2.0,
            width,
            height,
        }
    }
}

/// What one camera saw, in its own time.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Seen {
    pub faces: Vec<FaceTrack>,
    /// When its picture changed to another one.
    pub cuts: Vec<f64>,
}

/// How a camera's time goes with the project's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Clock {
    /// The project's time when the camera's file starts.
    pub start: f64,
    /// Seconds of the project in one of the camera's: nearly 1.
    pub pace: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            start: 0.0,
            pace: 1.0,
        }
    }
}

impl Clock {
    pub fn camera(&self, project: f64) -> f64 {
        (project - self.start) / self.pace
    }

    pub fn project(&self, camera: f64) -> f64 {
        self.start + camera * self.pace
    }
}

/// Below this a face and a voice go together too weakly to be acted on: the
/// director frames nobody because of it.
pub const UNSURE: f32 = 0.35;

/// How a face came to be a speaker's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Its mouth moved while the voice was heard alone.
    Voice,
    /// It kept silent, where a face of the speaker is seen at other times.
    Place,
    /// The user said so.
    ByHand,
}

/// A face given to a speaker for as long as it is seen without a cut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub camera: usize,
    /// Which of the camera's tracks.
    pub track: usize,
    pub basis: Basis,
    /// How strong the evidence for it is, 0 to 1. Not how often such links
    /// are right.
    pub sure: f32,
}

impl Link {
    /// Whether it is strong enough to frame this face when the voice speaks.
    /// If not, it only says whose face it might be.
    pub fn holds(&self) -> bool {
        self.sure >= UNSURE
    }
}

/// Somebody heard: one of the voices of the recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    pub id: u32,
    /// Which of the voices.
    pub voice: usize,
    /// What the user calls them.
    pub name: Option<String>,
    /// Their faces, also those that are only possibly theirs.
    pub faces: Vec<Link>,
}

/// A face at a moment: a camera, its own time, and the middle of the face. It
/// is found again by it when the faces were looked for anew.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Spot {
    pub camera: usize,
    pub at: f64,
    pub place: (f32, f32),
}

impl Spot {
    /// The track of a camera that is there.
    fn track(&self, seen: &[Seen]) -> Option<usize> {
        let tracks = &seen.get(self.camera)?.faces;
        tracks.iter().position(|track| {
            track.at(self.at).is_some_and(|look| {
                let (x, y) = look.area.center();
                (x - self.place.0).abs() < look.area.width / 2.0
                    && (y - self.place.1).abs() < look.area.height / 2.0
            })
        })
    }
}

/// Somebody seen whose face goes with no voice. Told apart by their place,
/// so each camera has its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Onlooker {
    pub id: u32,
    pub name: Option<String>,
    /// The camera and which of its tracks.
    pub faces: Vec<(usize, usize)>,
    /// Where they are to be found.
    pub spot: Spot,
}

/// Whose a face is, as the user said.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Given {
    pub spot: Spot,
    /// None: it is no speaker's.
    pub voice: Option<usize>,
}

/// Who is heard and who is seen. Kept apart: a face is no voice, and somebody
/// who listens is no speaker.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Cast {
    pub speakers: Vec<Speaker>,
    pub onlookers: Vec<Onlooker>,
    /// Faces of nobody known, seen too briefly to list each.
    pub brief: Vec<(usize, usize)>,
    /// What the user said about faces.
    pub given: Vec<Given>,
    /// The highest number anyone was given so far: none is given twice.
    pub highest: u32,
}

impl Cast {
    pub fn speaker(&self, id: u32) -> Option<&Speaker> {
        self.speakers.iter().find(|s| s.id == id)
    }

    /// The speaker with this voice.
    pub fn with_voice(&self, voice: usize) -> Option<&Speaker> {
        self.speakers.iter().find(|s| s.voice == voice)
    }

    /// Everyone who can be shown: speakers first, then who is only seen.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        let speakers = self.speakers.iter().map(|s| s.id);
        speakers.chain(self.onlookers.iter().map(|o| o.id))
    }

    /// The place among [`Self::ids`], which gives each a letter and a colour.
    pub fn place(&self, id: u32) -> Option<usize> {
        self.ids().position(|known| known == id)
    }

    pub fn name(&self, id: u32) -> Option<&str> {
        let speaker = self.speaker(id).map(|s| &s.name);
        let onlooker = || self.onlookers.iter().find(|o| o.id == id).map(|o| &o.name);
        speaker.or_else(onlooker)?.as_deref()
    }

    pub(super) fn name_mut(&mut self, id: u32) -> Option<&mut Option<String>> {
        let speaker = self.speakers.iter_mut().find(|s| s.id == id);
        let onlookers = &mut self.onlookers;
        speaker.map(|s| &mut s.name).or_else(|| {
            let onlooker = onlookers.iter_mut().find(|o| o.id == id);
            onlooker.map(|o| &mut o.name)
        })
    }

    /// Someone's tracks on one camera, and how sure each is theirs. A face
    /// that goes with no voice is surely its own.
    pub fn tracks(&self, id: u32, camera: usize) -> impl Iterator<Item = (usize, f32)> + '_ {
        let links = self.speaker(id).into_iter().flat_map(|s| &s.faces);
        let links = links.filter(move |link| link.camera == camera);
        let onlooker = self.onlookers.iter().filter(move |o| o.id == id);
        let own = onlooker.flat_map(|o| &o.faces);
        let own = own.filter(move |(on, _)| *on == camera);
        let own = own.map(|(_, track)| (*track, 1.0));
        links.map(|link| (link.track, link.sure)).chain(own)
    }

    /// Whose a track is, and the link if it is a speaker's.
    pub fn owner(&self, camera: usize, track: usize) -> Option<(u32, Option<&Link>)> {
        let of_speaker = self.speakers.iter().find_map(|speaker| {
            let mut links = speaker.faces.iter();
            let link = links.find(|l| (l.camera, l.track) == (camera, track))?;
            Some((speaker.id, Some(link)))
        });
        of_speaker.or_else(|| {
            let mut onlookers = self.onlookers.iter();
            let own = onlookers.find(|o| o.faces.contains(&(camera, track)))?;
            Some((own.id, None))
        })
    }

    /// With the numbers and names of whoever is in `known` too, a cast from
    /// before. The voices must be the same; see [`Self::heard_again`].
    pub(super) fn known_from(mut self, known: &Cast, seen: &[Seen]) -> Self {
        self.highest = known.highest;
        for speaker in &mut self.speakers {
            match known.with_voice(speaker.voice) {
                Some(same) => (speaker.id, speaker.name) = (same.id, same.name.clone()),
                None => {
                    self.highest += 1;
                    speaker.id = self.highest;
                }
            }
        }
        // Who is only seen is known by where they were.
        let mut found: Vec<u32> = Vec::new();
        for onlooker in &mut self.onlookers {
            let same = known.onlookers.iter().find(|other| {
                let track = other.spot.track(seen).map(|t| (other.spot.camera, t));
                track.is_some_and(|track| onlooker.faces.contains(&track))
                    && !found.contains(&other.id)
            });
            match same {
                Some(same) => (onlooker.id, onlooker.name) = (same.id, same.name.clone()),
                None => {
                    self.highest += 1;
                    onlooker.id = self.highest;
                }
            }
            found.push(onlooker.id);
        }
        self
    }

    /// The speakers of an earlier analysis as the voices of a new one, by when
    /// they spoke. Only who they are: their faces are looked for anew.
    pub(super) fn heard_again(self, before: &[Turn], now: &[Turn]) -> Cast {
        let voices = now.iter().map(|t| t.voice + 1).max().unwrap_or(0);
        let mut shared: Vec<(f64, usize, usize)> = Vec::new();
        for (at, speaker) in self.speakers.iter().enumerate() {
            for voice in 0..voices {
                let own = before.iter().filter(|t| t.voice == speaker.voice);
                let both = own.flat_map(|a| {
                    let others = now.iter().filter(move |t| t.voice == voice);
                    others.map(|b| (a.end.min(b.end) - a.start.max(b.start)).max(0.0))
                });
                let both = both.sum::<f64>();
                if both > 0.5 {
                    shared.push((both, at, voice));
                }
            }
        }
        shared.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut speakers: Vec<Speaker> = Vec::new();
        let mut given: Vec<Given> = Vec::new();
        for (_, at, voice) in shared {
            let speaker = &self.speakers[at];
            if speakers
                .iter()
                .any(|s| s.id == speaker.id || s.voice == voice)
            {
                continue;
            }
            let own = self.given.iter().filter(|g| g.voice == Some(speaker.voice));
            given.extend(own.map(|g| Given {
                voice: Some(voice),
                ..*g
            }));
            speakers.push(Speaker {
                voice,
                faces: Vec::new(),
                ..speaker.clone()
            });
        }
        given.extend(self.given.iter().filter(|g| g.voice.is_none()));
        Cast {
            speakers,
            given,
            ..self
        }
    }

    /// After a camera was taken out.
    pub(super) fn without_camera(&mut self, camera: usize) {
        self.given.retain(|given| given.spot.camera != camera);
        self.onlookers.retain(|known| known.spot.camera != camera);
        let given = self.given.iter_mut().map(|given| &mut given.spot);
        let known = self.onlookers.iter_mut().map(|known| &mut known.spot);
        for spot in given.chain(known) {
            spot.camera -= usize::from(spot.camera > camera);
        }
    }

    /// How many people were seen, as far as they can be told apart.
    pub fn detected(&self) -> usize {
        let speakers = self.speakers.iter();
        speakers.filter(|s| !s.faces.is_empty()).count() + self.onlookers.len()
    }

    /// "A", "B" and so on, by [`Self::place`].
    pub fn letter(index: usize) -> String {
        let letter = |n: usize| char::from(b'A' + (n % 26) as u8);
        match index / 26 {
            0 => letter(index).to_string(),
            more => format!("{}{}", letter(more - 1), letter(index)),
        }
    }
}

/// When only one voice speaks, or none, looked up quickly.
struct Alone<'a>(&'a [Turn]);

impl Alone<'_> {
    /// The only voice at a moment; `Err` when there are several.
    fn at(&self, at: f64) -> Result<Option<usize>, ()> {
        let mut only = None;
        for turn in self.0.iter().take_while(|t| t.start <= at) {
            if at < turn.end {
                if only.is_some_and(|v| v != turn.voice) {
                    return Err(());
                }
                only = Some(turn.voice);
            }
        }
        Ok(only)
    }
}

/// How much longer than this a face must speak with a voice to be its own,
/// in seconds that are surer than not.
const LEAST: f32 = 0.35;
/// A face at a place so like that of a known one is the same person's.
const SAME_PLACE: f32 = 0.45;
/// It has to be so much more like it than like any other speaker's. Two
/// people filmed alike, each alone, sit at the same place.
const CLEARLY: f32 = 0.25;
/// Someone not heard is only listed when seen for so long.
const LEAST_SEEN: f64 = 3.0;

/// Nor is someone glimpsed for less of a recording than this.
const LEAST_SHARE: f64 = 0.02;

/// How far a face that seems to speak while a voice is heard says that the
/// voice is its own, from 1 to about -0.4. A mouth is seen to speak in some
/// 60 of 100 looks while it does, and in 5 of 100 while it doesn't: seen
/// speaking half the time, it is most likely that voice's.
fn says(speaks: f32) -> f32 {
    speaks * 1.44 - 0.44
}

/// Whether a face may be the one lost at `from`, found again at `to`.
pub(super) fn goes_on(from: &Area, to: &Area) -> Option<f32> {
    let (a, b) = (from.center(), to.center());
    let (width, height) = (
        (from.width + to.width).max(1e-6) / 2.0,
        (from.height + to.height).max(1e-6) / 2.0,
    );
    let far = f32::hypot((a.0 - b.0) / width, (a.1 - b.1) / height);
    let grown = to.height / from.height.max(1e-6);
    (far < 1.0 && (0.6..1.7).contains(&grown)).then_some(far)
}

/// The tracks of one camera that are one face, lost and found again at the
/// same place, as when someone looks down. Never across a cut.
fn chains(seen: &Seen) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..seen.faces.len()).collect();
    order.retain(|track| !seen.faces[*track].looks.is_empty());
    order.sort_by(|a, b| {
        let start = |track: &usize| seen.faces[*track].start();
        start(a).total_cmp(&start(b)).then(a.cmp(b))
    });
    let mut chains: Vec<Vec<usize>> = Vec::new();
    for track in order {
        let face = &seen.faces[track];
        let (start, first) = (face.start(), face.looks[0].area);
        let near = chains.iter().enumerate().filter_map(|(number, chain)| {
            let last = seen.faces[*chain.last()?].looks.last()?;
            let cut = seen.cuts.iter().any(|cut| *cut > last.at && *cut <= start);
            let far = goes_on(&last.area, &first)?;
            (last.at < start && !cut).then_some((far, number))
        });
        match near.min_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((_, number)) => chains[number].push(track),
            None => chains.push(vec![track]),
        }
    }
    chains
}

/// Whether two faces on two cameras may be one person's: the second seems to
/// speak about half the time or more when the first does, and much less when
/// it doesn't. Somebody else laughs along, or answers at once, less often.
/// Too little seen of both at once speaks for nothing, so they may.
fn agree((known, its): (&[&FaceTrack], Clock), (other, own): (&[&FaceTrack], Clock)) -> bool {
    let (mut with, mut without) = ((0.0, 0), (0.0, 0));
    for look in known.iter().flat_map(|track| &track.looks) {
        let at = own.camera(its.project(look.at));
        let Some(same) = other.iter().find_map(|track| track.at(at)) else {
            continue;
        };
        let sum = match look.speaks > 0.5 {
            true => &mut with,
            false => &mut without,
        };
        *sum = (sum.0 + same.speaks, sum.1 + 1);
    }
    let mean = |(sum, count): (f32, usize)| sum / count.max(1) as f32;
    with.1 as f64 * LOOK < 2.0 || mean(with) > (mean(without) + 0.2).max(0.45)
}

/// A face as long as it is one, and what speaks for each voice being its.
struct Evidence {
    camera: usize,
    tracks: Vec<usize>,
    /// How much it speaks with each voice, less how much it doesn't.
    with: Vec<f32>,
    /// For how long each voice is heard alone meanwhile.
    heard: Vec<f32>,
    usual: Area,
    voice: Option<usize>,
    basis: Basis,
    sure: f32,
    /// The user said that it is no speaker's.
    nobody: bool,
}

impl Evidence {
    fn give(&mut self, voice: usize, basis: Basis, sure: f32) {
        (self.voice, self.basis, self.sure) = (Some(voice), basis, sure);
    }

    /// How much more it speaks with this voice than with any other, in
    /// seconds. What it does with the others counts as if they were heard
    /// for as long: a mouth that moves the same whoever speaks is no more
    /// that of the voice that is heard most.
    fn claim(&self, voice: usize) -> f32 {
        let others = (0..self.with.len()).filter(|v| *v != voice);
        let other = others.map(|other| {
            let (with, heard) = (self.with[other].max(0.0), self.heard[other]);
            // A moment of another voice says little about how it moves then.
            let usual = with / (heard + 0.3);
            with.max(usual * self.heard[voice])
        });
        self.with[voice] - other.fold(0.0, f32::max)
    }

    /// The voice was heard for a while and the mouth stayed still.
    fn still(&self, voice: usize) -> bool {
        self.heard[voice] > 1.0 && self.with[voice] < -0.25 * self.heard[voice]
    }
}

fn evidence(turns: &[Turn], voices: usize, seen: &[Seen], clocks: &[Clock]) -> Vec<Evidence> {
    let alone = Alone(turns);
    let mut faces: Vec<Evidence> = Vec::new();
    for (camera, (seen, clock)) in seen.iter().zip(clocks).enumerate() {
        for tracks in chains(seen) {
            let (mut with, mut heard) = (vec![0f32; voices], vec![0f32; voices]);
            for look in tracks.iter().flat_map(|track| &seen.faces[*track].looks) {
                if let Ok(Some(voice)) = alone.at(clock.project(look.at)) {
                    with[voice] += says(look.speaks) * LOOK as f32;
                    heard[voice] += LOOK as f32;
                }
            }
            // Where it is seen for longest.
            let longest = tracks
                .iter()
                .max_by_key(|track| seen.faces[**track].looks.len());
            let usual = longest.map(|track| seen.faces[*track].usual());
            faces.push(Evidence {
                camera,
                tracks,
                with,
                heard,
                usual: usual.unwrap_or_default(),
                voice: None,
                basis: Basis::Voice,
                sure: 0.0,
                nobody: false,
            });
        }
    }
    faces
}

/// Joins the voices of `turns` (in the project's time) with the faces of the
/// cameras. `given`: what the user said about faces, which counts more than
/// anything found.
pub fn cast(turns: &[Turn], seen: &[Seen], clocks: &[Clock], given: &[Given]) -> Cast {
    let voices = turns.iter().map(|t| t.voice + 1).max().unwrap_or(0);
    let mut faces = evidence(turns, voices, seen, clocks);
    let tracks = |e: &Evidence| -> Vec<&FaceTrack> {
        let all = e.tracks.iter();
        all.map(|track| &seen[e.camera].faces[*track]).collect()
    };
    let together = |a: &Evidence, b: &Evidence| {
        let others = tracks(b);
        let meets = |one: &FaceTrack| {
            let mut others = others.iter();
            others.any(|other| one.start() <= other.end() && other.start() <= one.end())
        };
        a.camera == b.camera && tracks(a).into_iter().any(meets)
    };
    let given: Vec<Given> = given
        .iter()
        .filter(|g| g.voice.is_none_or(|voice| voice < voices))
        .copied()
        .collect();
    for given in &given {
        let track = given.spot.track(seen);
        let own = faces.iter_mut().find(|face| {
            face.camera == given.spot.camera && track.is_some_and(|t| face.tracks.contains(&t))
        });
        match (own, given.voice) {
            // The last word on a face counts.
            (Some(face), Some(voice)) => {
                face.give(voice, Basis::ByHand, 1.0);
                face.nobody = false;
            }
            (Some(face), None) => (face.voice, face.nobody) = (None, true),
            _ => {}
        }
    }
    // The surest first; two faces seen together are never one person's.
    let mut claims: Vec<(f32, usize, usize)> = Vec::new();
    for (at, face) in faces.iter().enumerate() {
        for voice in 0..voices {
            let claim = face.claim(voice);
            if claim >= LEAST && face.voice.is_none() && !face.nobody {
                claims.push((claim, at, voice));
            }
        }
    }
    claims.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (claim, at, voice) in claims {
        let taken = faces
            .iter()
            .any(|f| f.voice == Some(voice) && together(f, &faces[at]));
        // On another camera at the same time, the one mouth moves with the
        // other, or it is somebody else's.
        let differs = faces
            .iter()
            .filter(|f| f.voice == Some(voice))
            .any(|known| {
                known.camera != faces[at].camera
                    && !agree(
                        (&tracks(known), clocks[known.camera]),
                        (&tracks(&faces[at]), clocks[faces[at].camera]),
                    )
            });
        if faces[at].voice.is_none() && !taken && !differs {
            let spoke = 0.5 + 0.5 * faces[at].with[voice] / faces[at].heard[voice].max(0.1);
            // Little evidence is little even when it all agrees.
            let sure = spoke * (1.0 - (-claim / 1.5).exp());
            faces[at].give(voice, Basis::Voice, sure);
        }
    }
    // A silent face at the place of a known one is the same person, unless
    // the voice was heard while the mouth stayed still. The known ones are
    // those before any was placed: a guess is no ground for the next one.
    let known: Vec<(usize, usize, Area, f32)> = faces
        .iter()
        .filter(|f| f.basis != Basis::Place)
        .filter_map(|f| Some((f.camera, f.voice?, f.usual, f.sure)))
        .collect();
    for at in 0..faces.len() {
        if faces[at].voice.is_some() || faces[at].nobody {
            continue;
        }
        // How like each speaker's place it is, and how sure that place is.
        let like: Vec<(f32, f32)> = (0..voices)
            .map(|voice| {
                let own = known
                    .iter()
                    .filter(|(camera, v, ..)| (*camera, *v) == (faces[at].camera, voice));
                own.map(|(.., usual, sure)| (usual.shared(&faces[at].usual), *sure))
                    .fold(
                        (0.0, 0.0),
                        |best, now| if now.0 > best.0 { now } else { best },
                    )
            })
            .collect();
        let mut best: Option<(f32, usize, f32)> = None;
        for (voice, (alike, sure)) in like.iter().copied().enumerate() {
            let mut near = faces.iter().filter(|f| f.voice == Some(voice));
            if faces[at].still(voice) || near.any(|f| together(f, &faces[at])) {
                continue;
            }
            if alike > best.map_or(SAME_PLACE, |b| b.0) {
                best = Some((alike, voice, sure));
            }
        }
        if let Some((alike, voice, sure)) = best {
            let others = (0..voices).filter(|v| *v != voice);
            let rival = others.map(|v| like[v].0).fold(0.0, f32::max);
            let clear = ((alike - rival) / CLEARLY).clamp(0.0, 1.0);
            faces[at].give(voice, Basis::Place, alike * sure * 0.8 * clear);
        }
    }
    let speakers: Vec<Speaker> = (0..voices)
        .map(|voice| {
            let own = faces.iter().filter(|f| f.voice == Some(voice));
            let links = own.flat_map(|face| {
                face.tracks.iter().map(|track| Link {
                    camera: face.camera,
                    track: *track,
                    basis: face.basis,
                    sure: face.sure,
                })
            });
            let mut links: Vec<Link> = links.collect();
            links.sort_unstable_by_key(|link| (link.camera, link.track));
            Speaker {
                id: voice as u32 + 1,
                voice,
                name: None,
                faces: links,
            }
        })
        .collect();
    // The rest are people who are seen but not heard, told apart by place.
    let mut unheard: Vec<(&Evidence, Vec<(usize, usize)>)> = Vec::new();
    for face in faces.iter().filter(|f| f.voice.is_none()) {
        let own = face.tracks.iter().map(|track| (face.camera, *track));
        let same = unheard.iter_mut().find(|(known, _)| {
            known.camera == face.camera
                && known.usual.shared(&face.usual) > 0.3
                && !together(known, face)
        });
        match same {
            Some((_, faces)) => faces.extend(own),
            None => unheard.push((face, own.collect())),
        }
    }
    let mut cast = Cast {
        speakers,
        given,
        ..Cast::default()
    };
    for (known, faces) in unheard {
        let looks = faces.iter().map(|(c, t)| seen[*c].faces[*t].looks.len());
        let long = looks.sum::<usize>() as f64 * LOOK;
        let ends = seen[known.camera].faces.iter().map(FaceTrack::end);
        if long >= LEAST_SEEN.max(LEAST_SHARE * ends.fold(0.0, f64::max)) {
            // In the middle of when they are seen for longest.
            let longest = faces
                .iter()
                .max_by_key(|(c, t)| seen[*c].faces[*t].looks.len());
            let look = longest.and_then(|(c, t)| {
                let looks = &seen[*c].faces[*t].looks;
                looks.get(looks.len() / 2)
            });
            cast.onlookers.push(Onlooker {
                id: (cast.speakers.len() + cast.onlookers.len()) as u32 + 1,
                name: None,
                spot: look.map_or_else(Spot::default, |look| Spot {
                    camera: known.camera,
                    at: look.at,
                    place: look.area.center(),
                }),
                faces,
            });
        } else {
            cast.brief.extend(faces);
        }
    }
    cast.brief.sort_unstable();
    cast.highest = (cast.speakers.len() + cast.onlookers.len()) as u32;
    cast
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn turn(voice: usize, start: f64, end: f64) -> Turn {
        Turn {
            voice,
            start,
            end,
            sure: 1.0,
        }
    }

    /// A face at `x` from `start` to `end` that speaks during `talks`.
    pub(crate) fn face(x: f32, start: f64, end: f64, talks: &[(f64, f64)]) -> FaceTrack {
        let count = ((end - start) / LOOK).round() as usize;
        let looks = (0..=count).map(|n| {
            let at = start + n as f64 * LOOK;
            let speaks = talks.iter().any(|(a, b)| at >= *a && at < *b);
            Look {
                at,
                area: Area {
                    x,
                    y: 0.3,
                    width: 0.1,
                    height: 0.18,
                },
                sure: 0.9,
                frontal: 0.8,
                speaks: if speaks { 0.9 } else { 0.1 },
            }
        });
        FaceTrack {
            looks: looks.collect(),
        }
    }

    fn one(faces: Vec<FaceTrack>) -> (Vec<Seen>, Vec<Clock>) {
        let seen = Seen {
            faces,
            cuts: Vec::new(),
        };
        (vec![seen], vec![Clock::default()])
    }

    /// The tracks given to a speaker strongly enough to be acted on.
    fn held(cast: &Cast, speaker: usize) -> Vec<(usize, usize)> {
        let links = cast.speakers[speaker].faces.iter().filter(|l| l.holds());
        links.map(|l| (l.camera, l.track)).collect()
    }

    fn joined(turns: &[Turn], seen: &[Seen], clocks: &[Clock]) -> Cast {
        cast(turns, seen, clocks, &[])
    }

    #[test]
    fn each_voice_gets_the_face_that_speaks_with_it() {
        let turns = [turn(0, 0.0, 5.0), turn(1, 5.0, 10.0)];
        let (seen, clocks) = one(vec![
            face(0.2, 0.0, 10.0, &[(5.0, 10.0)]),
            face(0.7, 0.0, 10.0, &[(0.0, 5.0)]),
        ]);
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!((cast.speakers.len(), cast.onlookers.len()), (2, 0));
        assert_eq!(held(&cast, 0), [(0, 1)]);
        assert_eq!(held(&cast, 1), [(0, 0)]);
        let links = cast.speakers.iter().flat_map(|s| &s.faces);
        for link in links {
            assert!(link.sure > 0.7 && link.basis == Basis::Voice, "{link:?}");
        }
    }

    /// The conversation of the bug report: two voices, five faces.
    #[test]
    fn two_who_speak_and_three_who_listen_are_two_speakers_and_five_people() {
        let talks = [(0.0, 8.0), (16.0, 24.0)];
        let turns = [
            turn(0, 0.0, 8.0),
            turn(1, 8.0, 16.0),
            turn(0, 16.0, 24.0),
            turn(1, 24.0, 30.0),
        ];
        let (seen, clocks) = one(vec![
            face(0.05, 0.0, 30.0, &talks),
            face(0.25, 0.0, 30.0, &[]),
            face(0.45, 0.0, 30.0, &[(8.0, 16.0), (24.0, 30.0)]),
            face(0.65, 0.0, 30.0, &[]),
            face(0.85, 0.0, 30.0, &[]),
        ]);
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!(cast.speakers.len(), 2, "one for each voice");
        assert_eq!(cast.onlookers.len(), 3, "who listens is no speaker");
        assert_eq!(cast.detected(), 5);
        assert_eq!(
            (held(&cast, 0), held(&cast, 1)),
            (vec![(0, 0)], vec![(0, 2)])
        );
        let listeners: Vec<_> = cast.onlookers.iter().flat_map(|o| &o.faces).collect();
        assert_eq!(listeners, [&(0, 1), &(0, 3), &(0, 4)]);
        assert!(cast.brief.is_empty());
        // Everyone has a number of their own, the same every time.
        assert_eq!(cast.ids().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(joined(&turns, &seen, &clocks), cast);
        assert_eq!(cast.owner(0, 3), Some((4, None)));
        assert_eq!(cast.owner(0, 2).unwrap().0, 2);
        assert_eq!(cast.place(4), Some(3));
    }

    #[test]
    fn a_silent_recording_has_faces_and_no_speakers() {
        let (seen, clocks) = one(vec![face(0.2, 0.0, 10.0, &[]), face(0.7, 0.0, 10.0, &[])]);
        let cast = joined(&[], &seen, &clocks);
        assert!(cast.speakers.is_empty());
        assert_eq!((cast.onlookers.len(), cast.detected()), (2, 2));
    }

    #[test]
    fn a_face_seen_for_a_moment_is_kept_but_not_listed_as_a_person() {
        let turns = [turn(0, 0.0, 10.0)];
        let (seen, clocks) = one(vec![
            face(0.2, 0.0, 10.0, &[(0.0, 10.0)]),
            face(0.8, 4.0, 5.0, &[]),
        ]);
        let cast = joined(&turns, &seen, &clocks);
        assert!(cast.onlookers.is_empty());
        assert_eq!(cast.brief, [(0, 1)]);
        assert_eq!(cast.detected(), 1);
    }

    #[test]
    fn someone_is_the_same_person_after_a_cut_by_voice_and_by_place() {
        let turns = [turn(0, 0.0, 4.0), turn(0, 8.0, 12.0)];
        let (seen, clocks) = one(vec![
            face(0.2, 0.0, 4.0, &[(0.0, 4.0)]),
            // Another angle, recognized by the voice.
            face(0.6, 8.0, 12.0, &[(8.0, 12.0)]),
            // Silent, at the first place again.
            face(0.21, 14.0, 18.0, &[]),
        ]);
        let mut seen = seen;
        seen[0].cuts = vec![4.0, 13.0];
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!(cast.detected(), 1, "{cast:?}");
        assert_eq!(held(&cast, 0), [(0, 0), (0, 1), (0, 2)]);
        let links = &cast.speakers[0].faces;
        assert_eq!(links[2].basis, Basis::Place);
        // Its place says less than its mouth.
        assert!(links[2].sure < links[0].sure, "{links:?}");
    }

    /// Two people filmed alike, each alone: the place says nothing.
    #[test]
    fn a_silent_face_where_both_have_sat_is_nobody_s_for_sure() {
        let turns = [turn(0, 0.0, 6.0), turn(1, 8.0, 14.0)];
        let (seen, clocks) = one(vec![
            face(0.40, 0.0, 6.0, &[(0.0, 6.0)]),
            face(0.42, 8.0, 14.0, &[(8.0, 14.0)]),
            face(0.41, 16.0, 22.0, &[]),
        ]);
        let mut seen = seen;
        seen[0].cuts = vec![7.0, 15.0];
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!(
            (held(&cast, 0), held(&cast, 1)),
            (vec![(0, 0)], vec![(0, 1)])
        );
        let possible = cast.speakers.iter().flat_map(|s| &s.faces);
        let possible: Vec<_> = possible.filter(|l| !l.holds()).collect();
        assert!(possible.iter().all(|l| l.track == 2), "{possible:?}");
    }

    #[test]
    fn a_still_mouth_is_never_given_the_voice() {
        // Only a listener is seen while someone else talks off the picture.
        let turns = [turn(0, 0.0, 10.0)];
        let (seen, clocks) = one(vec![face(0.2, 0.0, 10.0, &[])]);
        let cast = joined(&turns, &seen, &clocks);
        assert!(cast.speakers[0].faces.is_empty());
        assert_eq!(cast.onlookers[0].faces, [(0, 0)]);
    }

    /// A mouth that seems to move now and then while a voice is heard may be
    /// the speaker's or not: that is said, and nothing is done with it.
    /// Someone who nods along, or chews, isn't whoever speaks most.
    #[test]
    fn a_mouth_that_moves_the_same_for_everyone_is_nobody_s() {
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0), turn(0, 20.0, 60.0)];
        let mut face = face(0.4, 0.0, 60.0, &[]);
        for speaks in [0.4, 0.5, 0.7] {
            for (n, look) in face.looks.iter_mut().enumerate() {
                look.speaks = speaks + if n % 2 == 0 { 0.1 } else { -0.1 };
            }
            let (seen, clocks) = one(vec![face.clone()]);
            let cast = joined(&turns, &seen, &clocks);
            let links = cast.speakers.iter().flat_map(|s| &s.faces);
            assert!(!links.into_iter().any(Link::holds), "{speaks}: {cast:?}");
        }
    }

    #[test]
    fn weak_evidence_is_kept_as_possible_and_not_acted_on() {
        let turns = [turn(0, 0.0, 3.0)];
        let mut unclear = face(0.4, 0.0, 3.0, &[]);
        for (n, look) in unclear.looks.iter_mut().enumerate() {
            look.speaks = if n % 2 == 0 { 0.9 } else { 0.05 };
        }
        let (seen, clocks) = one(vec![unclear]);
        let cast = joined(&turns, &seen, &clocks);
        let link = cast.speakers[0].faces[0];
        assert!(link.sure > 0.0 && !link.holds(), "{link:?}");
        assert!(held(&cast, 0).is_empty());
    }

    #[test]
    fn what_the_user_says_about_a_face_counts_most() {
        let turns = [turn(0, 0.0, 5.0), turn(1, 5.0, 10.0)];
        let (seen, clocks) = one(vec![
            face(0.2, 0.0, 10.0, &[(5.0, 10.0)]),
            face(0.7, 0.0, 10.0, &[(0.0, 5.0)]),
        ]);
        let say = |x: f32, voice| Given {
            spot: Spot {
                camera: 0,
                at: 3.0,
                place: (x + 0.05, 0.39),
            },
            voice,
        };
        let swapped = [say(0.2, Some(0)), say(0.7, Some(1))];
        let cast = super::cast(&turns, &seen, &clocks, &swapped);
        assert_eq!(
            (held(&cast, 0), held(&cast, 1)),
            (vec![(0, 0)], vec![(0, 1)])
        );
        let link = cast.speakers[0].faces[0];
        assert_eq!((link.basis, link.sure), (Basis::ByHand, 1.0));
        assert_eq!(cast.given, swapped);
        // Or that it is nobody's who speaks, and later that it is.
        let nobody = [say(0.2, None)];
        let cast = super::cast(&turns, &seen, &clocks, &nobody);
        assert_eq!(cast.onlookers[0].faces, [(0, 0)]);
        assert!(cast.speakers[1].faces.is_empty());
        let again = [say(0.2, None), say(0.2, Some(1))];
        let cast = super::cast(&turns, &seen, &clocks, &again);
        assert_eq!(held(&cast, 1), [(0, 0)]);
        // A voice that isn't there any more, or a place without a face.
        let gone = [say(0.2, Some(7)), say(0.45, Some(0))];
        let cast = super::cast(&turns, &seen, &clocks, &gone);
        assert_eq!(held(&cast, 1), [(0, 0)]);
    }

    #[test]
    fn two_faces_seen_together_are_two_people() {
        // Both mouths seem to move with the one voice; the surer gets it.
        let turns = [turn(0, 0.0, 6.0)];
        let mut weaker = face(0.7, 0.0, 6.0, &[(0.0, 6.0)]);
        weaker.looks.iter_mut().for_each(|l| l.speaks = 0.7);
        let (seen, clocks) = one(vec![weaker, face(0.2, 0.0, 6.0, &[(0.0, 6.0)])]);
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!(held(&cast, 0), [(0, 1)]);
        assert_eq!(cast.onlookers[0].faces, [(0, 0)]);
    }

    #[test]
    fn cameras_that_started_at_other_times_show_the_same_people() {
        let turns = [turn(0, 2.0, 6.0), turn(1, 6.0, 10.0)];
        let first = Seen {
            faces: vec![face(0.2, 0.0, 10.0, &[(2.0, 6.0)])],
            cuts: Vec::new(),
        };
        // Starts two seconds later and shows the other one first.
        let second = Seen {
            faces: vec![
                face(0.2, 0.0, 8.0, &[(4.0, 8.0)]),
                face(0.7, 0.0, 8.0, &[(0.0, 4.0)]),
            ],
            cuts: Vec::new(),
        };
        let later = Clock {
            start: 2.0,
            pace: 1.0,
        };
        let cast = joined(&turns, &[first, second], &[Clock::default(), later]);
        assert_eq!(held(&cast, 0), [(0, 0), (1, 1)]);
        assert_eq!(held(&cast, 1), [(1, 0)]);
    }

    #[test]
    fn a_mouth_seen_to_speak_half_the_time_has_the_voice() {
        // As on small or dim pictures: 0.5 while speaking, 0.05 else.
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let mut own = face(0.2, 0.0, 20.0, &[]);
        for (n, look) in own.looks.iter_mut().enumerate() {
            let speaks = look.at < 10.0 && n % 2 == 0;
            look.speaks = if speaks { 0.95 } else { 0.05 };
        }
        let (seen, clocks) = one(vec![own]);
        let cast = joined(&turns, &seen, &clocks);
        assert_eq!(held(&cast, 0), [(0, 0)]);
        assert!(cast.speakers[0].faces[0].sure > 0.5, "{cast:?}");
        assert!(cast.speakers[1].faces.is_empty());
    }

    #[test]
    fn another_camera_s_mouth_has_to_move_with_the_first() {
        // A listener on the second camera seems to speak now and then, but
        // not when the speaker does.
        let turns = [turn(0, 0.0, 20.0)];
        let speaker = face(0.4, 0.0, 20.0, &[(0.0, 8.0), (10.0, 20.0)]);
        let mut listener = face(0.4, 0.0, 20.0, &[]);
        for (n, look) in listener.looks.iter_mut().enumerate() {
            look.speaks = if n % 5 < 2 { 0.95 } else { 0.1 };
        }
        let mut same = speaker.clone();
        same.looks.iter_mut().for_each(|l| l.speaks *= 0.8);
        let seen = [vec![speaker], vec![listener], vec![same]].map(|faces| Seen {
            faces,
            cuts: Vec::new(),
        });
        let cast = joined(&turns, &seen, &[Clock::default(); 3]);
        assert_eq!(held(&cast, 0), [(0, 0), (2, 0)]);
    }

    #[test]
    fn a_face_lost_and_found_is_one_face_unless_the_picture_was_cut() {
        let pieces = || {
            vec![
                face(0.2, 0.0, 4.0, &[(0.0, 4.0)]),
                face(0.7, 0.0, 12.0, &[]),
                face(0.26, 5.0, 12.0, &[]),
            ]
        };
        let turns = [turn(0, 0.0, 4.0)];
        let (seen, clocks) = one(pieces());
        assert_eq!(chains(&seen[0]), [vec![0, 2], vec![1]]);
        let found = joined(&turns, &seen, &clocks);
        assert_eq!(held(&found, 0), [(0, 0), (0, 2)]);
        let cut = Seen {
            faces: pieces(),
            cuts: vec![4.5],
        };
        assert_eq!(chains(&cut).len(), 3);
    }

    #[test]
    fn letters_go_on_after_z() {
        assert_eq!(Cast::letter(0), "A");
        assert_eq!(Cast::letter(25), "Z");
        assert_eq!(Cast::letter(26), "AA");
    }
}
