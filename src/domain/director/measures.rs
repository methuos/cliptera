//! What is known about an analysis, in numbers. None of them is an accuracy:
//! that takes someone who knows the right answers. They say how clear the
//! evidence was, or how much of the recording it covers.

use super::cast::{Cast, FaceTrack, LOOK};
use super::crop::View;
use super::shots::{Facts, Shot, Why};

/// What a number means for whoever reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Too weak to be acted on, or nothing to go by.
    Unresolved,
    Low,
    Moderate,
    High,
}

impl Level {
    pub fn of(value: Option<f32>) -> Self {
        match value {
            Some(value) if value >= 0.75 => Self::High,
            Some(value) if value >= 0.5 => Self::Moderate,
            // From here on the director acts on it.
            Some(value) if value >= super::cast::UNSURE => Self::Low,
            _ => Self::Unresolved,
        }
    }
}

/// For how much of what is said the speaker's face is known, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Coverage {
    pub speech: f64,
    /// Their face is surely known and can be shown.
    pub sure: f64,
    /// A face is seen that is only possibly theirs.
    pub possible: f64,
}

impl Coverage {
    pub fn share(&self) -> Option<f32> {
        (self.speech > 0.0).then(|| (self.sure / self.speech) as f32)
    }
}

/// How well somebody was seen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sighting {
    /// Seconds.
    pub seen: f64,
    /// How often they come into the picture, by cuts or by themselves.
    pub tracks: usize,
    /// How sure the detector was that it is a face.
    pub detection: Option<f32>,
    /// How much of the time between the first and the last sight of each
    /// track the face was really found.
    pub tracking: Option<f32>,
}

impl Sighting {
    fn of<'a>(tracks: impl Iterator<Item = &'a FaceTrack>) -> Self {
        let (mut count, mut looks, mut span, mut sure) = (0, 0usize, 0.0, 0.0f64);
        for track in tracks {
            count += 1;
            looks += track.looks.len();
            span += track.end() - track.start() + LOOK;
            sure += track.looks.iter().map(|l| f64::from(l.sure)).sum::<f64>();
        }
        let some = looks > 0;
        Self {
            seen: looks as f64 * LOOK,
            tracks: count,
            detection: some.then(|| (sure / looks as f64) as f32),
            tracking: some.then(|| (looks as f64 * LOOK / span).min(1.0) as f32),
        }
    }
}

/// About one speaker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    pub id: u32,
    /// Seconds of speech, and in how many turns.
    pub spoken: f64,
    pub turns: usize,
    /// As [`Measures::separation`], for this voice.
    pub separation: Option<f32>,
    /// As [`Measures::association`]. None without a face.
    pub association: Option<f32>,
    pub coverage: Coverage,
    pub sighting: Sighting,
}

/// About somebody who is only seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watched {
    pub id: u32,
    pub sighting: Sighting,
}

/// A stretch in which who speaks can't be framed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Doubt {
    pub start: f64,
    pub end: f64,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measures {
    /// Voice separation: how much of the overlapping windows of sound agree
    /// on who speaks, over all speech.
    pub separation: Option<f32>,
    /// Speaking-face detection: how clearly the mouths that were seen while
    /// someone was heard could be told to speak or not. 0 is a coin toss.
    pub speaking: Option<f32>,
    /// Voice-to-face association: how strong the evidence is for the faces
    /// the speakers were given, over the time these are seen.
    pub association: Option<f32>,
    /// Association coverage.
    pub coverage: Coverage,
    pub speakers: Vec<Heard>,
    pub onlookers: Vec<Watched>,
    pub doubts: Vec<Doubt>,
}

/// A mean of values that count for different amounts.
#[derive(Default)]
struct Mean {
    sum: f64,
    all: f64,
}

impl Mean {
    fn add(&mut self, value: f32, counts: f64) {
        self.sum += f64::from(value) * counts;
        self.all += counts;
    }

    fn get(&self) -> Option<f32> {
        (self.all > 0.0).then(|| (self.sum / self.all) as f32)
    }
}

/// Seconds of one step.
const STEP: f64 = 0.1;

impl Measures {
    pub fn of(facts: &Facts) -> Self {
        let track = |camera: usize, track: usize| facts.seen.get(camera)?.faces.get(track);
        let (mut separation, mut association) = (Mean::default(), Mean::default());
        let mut coverage = Coverage::default();
        let mut speakers = Vec::new();
        for speaker in &facts.cast.speakers {
            let turns = facts.turns.iter().filter(|t| t.voice == speaker.voice);
            let (mut own, mut linked) = (Mean::default(), Mean::default());
            let mut covered = Coverage::default();
            let mut count = 0;
            for turn in turns {
                count += 1;
                own.add(turn.sure, turn.end - turn.start);
                let mut at = turn.start + STEP / 2.0;
                while at < turn.end {
                    covered.speech += STEP;
                    match facts.doubt(speaker.id, at) {
                        None => covered.sure += STEP,
                        Some(Why::Unsure) => covered.possible += STEP,
                        Some(_) => {}
                    }
                    at += STEP;
                }
            }
            for link in &speaker.faces {
                let looks = track(link.camera, link.track).map_or(0, |t| t.looks.len());
                linked.add(link.sure, looks as f64);
            }
            separation.sum += own.sum;
            separation.all += own.all;
            association.sum += linked.sum;
            association.all += linked.all;
            coverage.speech += covered.speech;
            coverage.sure += covered.sure;
            coverage.possible += covered.possible;
            let faces = speaker.faces.iter();
            speakers.push(Heard {
                id: speaker.id,
                spoken: own.all,
                turns: count,
                separation: own.get(),
                association: linked.get(),
                coverage: covered,
                sighting: Sighting::of(faces.filter_map(|l| track(l.camera, l.track))),
            });
        }
        let onlookers = facts.cast.onlookers.iter().map(|onlooker| Watched {
            id: onlooker.id,
            sighting: Sighting::of(onlooker.faces.iter().filter_map(|(c, t)| track(*c, *t))),
        });
        Self {
            separation: separation.get(),
            speaking: speaking(facts),
            association: association.get(),
            coverage,
            speakers,
            onlookers: onlookers.collect(),
            doubts: doubts(facts),
        }
    }

    pub fn heard(&self, id: u32) -> Option<&Heard> {
        self.speakers.iter().find(|s| s.id == id)
    }

    pub fn watched(&self, id: u32) -> Option<&Watched> {
        self.onlookers.iter().find(|o| o.id == id)
    }
}

fn speaking(facts: &Facts) -> Option<f32> {
    let mut clear = Mean::default();
    for (camera, seen) in facts.cameras.iter().zip(facts.seen) {
        for look in seen.faces.iter().flat_map(|face| &face.looks) {
            let at = camera.clock.project(look.at);
            let next = facts.turns.partition_point(|t| t.start <= at);
            // Turns may overlap, but not many do.
            let near = facts.turns[..next].iter().rev().take(8);
            if near.into_iter().any(|turn| at < turn.end) {
                clear.add((look.speaks * 2.0 - 1.0).abs(), 1.0);
            }
        }
    }
    clear.get()
}

/// Shorter stretches aren't worth a mark, and shorter gaps between two don't
/// divide them.
const WORTH_A_MARK: f64 = 0.5;

fn doubts(facts: &Facts) -> Vec<Doubt> {
    let mut doubts: Vec<Doubt> = Vec::new();
    let steps = (facts.length / STEP).ceil() as usize;
    for step in 0..steps {
        let at = (step as f64 + 0.5) * STEP;
        let speaking = facts.speaking(at);
        let Some(why) = speaking.iter().find_map(|person| facts.doubt(*person, at)) else {
            continue;
        };
        let (start, end) = (at - STEP / 2.0, (at + STEP / 2.0).min(facts.length));
        match doubts.last_mut() {
            Some(last) if last.why == why && start - last.end < WORTH_A_MARK => last.end = end,
            _ => doubts.push(Doubt { start, end, why }),
        }
    }
    doubts.retain(|doubt| doubt.end - doubt.start >= WORTH_A_MARK);
    doubts
}

/// Shorter shots are hard to take in, in seconds.
pub const SHORT: f64 = 2.0;

/// Why the picture changes too often.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restless {
    /// The recording is itself cut so often.
    Recording,
    /// A calmer rhythm would help.
    Director,
}

/// All shots, in numbers.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Summary {
    pub shots: usize,
    /// Of their lengths, in seconds.
    pub average: f64,
    pub median: f64,
    pub shortest: f64,
    /// Changes of the picture in a minute.
    pub per_minute: f64,
    /// Shots of the whole scene, and of several people.
    pub whole: usize,
    pub groups: usize,
    /// Shorter than [`SHORT`].
    pub short: usize,
    /// Changes where the recording itself cuts, which are there with or
    /// without the director.
    pub own_cuts: usize,
    /// From one camera to another.
    pub cameras: usize,
    pub restless: Option<Restless>,
}

impl Summary {
    pub fn of(shots: &[Shot], facts: &Facts) -> Self {
        let mut lengths: Vec<f64> = shots.iter().map(Shot::length).collect();
        lengths.sort_by(f64::total_cmp);
        let Some(shortest) = lengths.first().copied() else {
            return Self::default();
        };
        let all: f64 = lengths.iter().sum();
        let middle = lengths.len() / 2;
        let median = match lengths.len() % 2 {
            0 => (lengths[middle - 1] + lengths[middle]) / 2.0,
            _ => lengths[middle],
        };
        let changes = shots.len() - 1;
        let pairs = || shots.windows(2).map(|pair| (&pair[0], &pair[1]));
        let own_cuts = pairs()
            .filter(|(a, b)| a.camera == b.camera && facts.cuts_at(b.camera, b.start))
            .count();
        let short = lengths.partition_point(|length| *length < SHORT);
        let per_minute = changes as f64 * 60.0 / all.max(1e-6);
        let many = short * 5 >= shots.len() || per_minute > 20.0;
        let restless = (shots.len() >= 5 && many).then_some(match own_cuts * 2 >= changes {
            true => Restless::Recording,
            false => Restless::Director,
        });
        let of = |wanted: fn(&View) -> bool| shots.iter().filter(|s| wanted(&s.view)).count();
        Self {
            shots: shots.len(),
            average: all / shots.len() as f64,
            median,
            shortest,
            per_minute,
            whole: of(|view| matches!(view, View::Whole)),
            groups: of(|view| matches!(view, View::Group(_))),
            short,
            own_cuts,
            cameras: pairs().filter(|(a, b)| a.camera != b.camera).count(),
            restless,
        }
    }
}

/// How the voices' faces are, for all of them together.
pub fn linked(cast: &Cast) -> usize {
    let speakers = cast.speakers.iter();
    speakers
        .filter(|s| s.faces.iter().any(|link| link.holds()))
        .count()
}

#[cfg(test)]
mod tests {
    use super::super::cast::cast;
    use super::super::cast::tests::{face, turn};
    use super::super::cast::{Clock, Seen};
    use super::super::project::tests::camera;
    use super::super::voices::Turn;
    use super::*;

    /// One camera's picture with these faces, measured.
    fn with<T>(
        turns: &[Turn],
        faces: Vec<FaceTrack>,
        length: f64,
        see: impl FnOnce(&Facts) -> T,
    ) -> T {
        let seen = [Seen {
            faces,
            cuts: Vec::new(),
        }];
        let cast = cast(turns, &seen, &[Clock::default()], &[]);
        see(&Facts {
            cameras: &[camera(length)],
            seen: &seen,
            turns,
            cast: &cast,
            length,
        })
    }

    fn near(value: Option<f32>, wanted: f32) {
        let value = value.expect("a value");
        assert!((value - wanted).abs() < 0.02, "{value}, not {wanted}");
    }

    #[test]
    fn a_word_says_what_a_number_means() {
        let words = [0.9, 0.75, 0.6, 0.5, 0.4, 0.35, 0.34, 0.0].map(|v| Level::of(Some(v)));
        use Level::*;
        let wanted = [
            High, High, Moderate, Moderate, Low, Low, Unresolved, Unresolved,
        ];
        assert_eq!(words, wanted);
        assert_eq!(Level::of(None), Unresolved);
        assert_eq!(Level::of(Some(f32::NAN)), Unresolved);
    }

    #[test]
    fn each_measure_is_what_it_says() {
        // The second voice is heard half as clearly, and as long as the first.
        let mut turns = vec![turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        (turns[0].sure, turns[1].sure) = (0.9, 0.5);
        let faces = vec![
            face(0.1, 0.0, 20.0, &[(0.0, 10.0)]),
            face(0.7, 0.0, 20.0, &[(10.0, 20.0)]),
        ];
        let clear = faces[0].looks[0].speaks;
        let found = with(&turns, faces, 20.0, Measures::of);
        near(found.separation, 0.7);
        near(found.speakers[0].separation, 0.9);
        near(found.speakers[1].separation, 0.5);
        // As far from a coin toss as the mouths of the test are.
        near(found.speaking, (clear * 2.0 - 1.0).abs());
        assert!(found.association.unwrap() >= super::super::cast::UNSURE);
        assert!((found.coverage.speech - 20.0).abs() < 0.2);
        near(found.coverage.share(), 1.0);
        assert!(found.doubts.is_empty(), "{:?}", found.doubts);
        let heard = &found.speakers[0];
        assert_eq!((heard.turns, heard.spoken), (1, 10.0));
        assert!((heard.sighting.seen - 20.0).abs() < 0.5);
        near(heard.sighting.tracking, 1.0);
    }

    #[test]
    fn a_face_seen_for_half_of_the_speech_covers_half_of_it() {
        let turns = [turn(0, 0.0, 20.0)];
        let faces = vec![face(0.2, 0.0, 10.0, &[(0.0, 10.0)])];
        let found = with(&turns, faces, 20.0, Measures::of);
        near(found.coverage.share(), 0.5);
        // The rest is marked for the user, with its reason.
        let [doubt] = found.doubts[..] else {
            panic!("{:?}", found.doubts);
        };
        assert_eq!(doubt.why, Why::Lost);
        assert!((doubt.start - 10.0).abs() < 0.6 && (doubt.end - 20.0).abs() < 0.2);
    }

    #[test]
    fn what_is_not_known_is_missing_and_not_zero() {
        // Nobody speaks.
        let quiet = with(&[], vec![face(0.2, 0.0, 9.0, &[])], 9.0, Measures::of);
        assert_eq!((quiet.separation, quiet.speaking), (None, None));
        assert_eq!((quiet.association, quiet.coverage.share()), (None, None));
        assert!(quiet.speakers.is_empty() && quiet.doubts.is_empty());
        assert_eq!(quiet.onlookers.len(), 1);
        // Somebody speaks and nobody is seen.
        let unseen = with(&[turn(0, 0.0, 9.0)], Vec::new(), 9.0, Measures::of);
        let heard = &unseen.speakers[0];
        assert_eq!((heard.association, unseen.speaking), (None, None));
        assert_eq!(heard.sighting, Sighting::default());
        assert_eq!(heard.coverage.share(), Some(0.0));
        assert_eq!(unseen.doubts[0].why, Why::Unseen);
    }

    #[test]
    fn who_is_not_heard_has_no_speech_and_no_match() {
        let turns = [turn(0, 0.0, 20.0)];
        let faces = vec![
            face(0.1, 0.0, 20.0, &[(0.0, 20.0)]),
            face(0.7, 0.0, 20.0, &[]),
        ];
        let found = with(&turns, faces, 20.0, Measures::of);
        assert_eq!((found.speakers.len(), found.onlookers.len()), (1, 1));
        let silent = found.onlookers[0];
        assert!(found.heard(silent.id).is_none());
        assert!((found.watched(silent.id).unwrap().sighting.seen - 20.0).abs() < 0.5);
    }

    #[test]
    fn weak_evidence_counts_as_possible_and_never_as_known() {
        // The mouth says next to nothing about whose voice it is.
        let turns = [turn(0, 0.0, 10.0), turn(1, 10.0, 20.0)];
        let mut faces = vec![face(0.1, 0.0, 20.0, &[]), face(0.7, 0.0, 20.0, &[])];
        for look in faces.iter_mut().flat_map(|f| &mut f.looks) {
            look.speaks = 0.5;
        }
        let found = with(&turns, faces, 20.0, Measures::of);
        near(found.speaking, 0.0);
        assert_eq!(Level::of(found.speaking), Level::Unresolved);
        assert_eq!(found.coverage.sure, 0.0);
        assert!(!found.doubts.is_empty());
    }

    #[test]
    fn shots_in_numbers() {
        let shot = |start: f64, end: f64, view| Shot {
            id: 1,
            start,
            end,
            camera: 0,
            view,
            sure: 1.0,
            why: Why::Speaks,
            keys: None,
            glide: false,
        };
        let shots = [
            shot(0.0, 1.0, View::One(1)),
            shot(1.0, 5.0, View::Whole),
            shot(5.0, 11.0, View::Group(vec![1, 2])),
            shot(11.0, 30.0, View::One(2)),
        ];
        with(&[turn(0, 0.0, 30.0)], Vec::new(), 30.0, |facts| {
            let all = Summary::of(&shots, facts);
            assert_eq!((all.shots, all.whole, all.groups), (4, 1, 1));
            assert_eq!((all.average, all.median, all.shortest), (7.5, 5.0, 1.0));
            assert_eq!((all.per_minute, all.short, all.own_cuts), (6.0, 1, 0));
            assert_eq!((all.cameras, all.restless), (0, None));
            assert_eq!(Summary::of(&[], facts), Summary::default());
        });
    }

    /// It is measured while the window waits.
    #[test]
    fn an_hour_is_measured_quickly() {
        let turns: Vec<Turn> = (0..600)
            .map(|n| turn(n % 4, n as f64 * 6.0, n as f64 * 6.0 + 5.5))
            .collect();
        let faces = (0..4).map(|n| {
            let own = turns.iter().filter(|t| t.voice == n);
            let talks: Vec<_> = own.map(|t| (t.start, t.end)).collect();
            face(0.05 + 0.25 * n as f32, 0.0, 3600.0, &talks)
        });
        with(&turns, faces.collect(), 3600.0, |facts| {
            let begun = std::time::Instant::now();
            let found = Measures::of(facts);
            let took = begun.elapsed().as_secs_f64();
            println!("an hour measured in {:.0} ms", took * 1e3);
            assert!(found.coverage.share().unwrap() > 0.9);
            assert!(took < 5.0, "{took}");
        });
    }

    #[test]
    fn too_many_short_shots_are_told_with_where_they_come_from() {
        let shots: Vec<Shot> = (0..20)
            .map(|n| Shot {
                id: n + 1,
                start: f64::from(n) * 1.5,
                end: f64::from(n + 1) * 1.5,
                camera: 0,
                view: View::One(n % 2),
                sure: 1.0,
                why: Why::Speaks,
                keys: None,
                glide: false,
            })
            .collect();
        let told = |cuts: Vec<f64>| {
            let seen = [Seen {
                faces: Vec::new(),
                cuts,
            }];
            let facts = Facts {
                cameras: &[camera(30.0)],
                seen: &seen,
                turns: &[],
                cast: &Cast::default(),
                length: 30.0,
            };
            Summary::of(&shots, &facts).restless
        };
        assert_eq!(told(Vec::new()), Some(Restless::Director));
        let own = (1..20).map(|n| f64::from(n) * 1.5).collect();
        assert_eq!(told(own), Some(Restless::Recording));
    }
}
