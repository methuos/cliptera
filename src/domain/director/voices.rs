//! Who speaks when, from the sound alone: what was heard in many short
//! windows is put together into the voices of the whole recording.
//!
//! The steps and their numbers are those of pyannote's "community-1": windows
//! are first grouped by how alike their voices are, then the groups are
//! refined with a model of how voices differ (VBx, Landini et al., 2022).

/// How long a window is, in seconds, and into how many frames it is split.
pub const WINDOW: f64 = 10.0;
pub const FRAMES: usize = 589;
/// Seconds from one frame to the next, and to the middle of the first.
pub const FRAME: f64 = 270.0 / 16_000.0;
const FIRST: f64 = 991.0 / 16_000.0 / 2.0;
/// How many people at most are told apart inside one window.
pub const AT_ONCE: usize = 3;
/// How many numbers describe a voice, and after what is the same for
/// everyone was taken out.
pub const VOICE: usize = 256;
pub const VOICE_SPACE: usize = 128;

/// Voices nearer than this start out as one.
const ALIKE: f32 = 0.6;
/// A voice heard alone for less than this isn't used to tell voices apart.
const CLEAR: f64 = 2.0;
/// Only so many of them are, spread over the recording: time and memory grow
/// with their square.
const COMPARED: usize = 4_000;
/// A voice that explains less of the recording than this is none.
const LEAST_SHARE: f64 = 1e-7;
/// Whoever speaks goes on unless another is heard more clearly by this.
const STEADY: f32 = 0.1;

/// What was heard in one window.
#[derive(Debug, Clone)]
pub struct Heard {
    /// The window's first frame, counted from the start of the recording.
    pub from: usize,
    /// Who of the window's people speaks in each frame.
    pub speaking: Vec<[bool; AT_ONCE]>,
    /// Their voices; none where one can't be told.
    pub voices: [Option<Vec<f32>>; AT_ONCE],
}

/// The frame a window starts with that starts at so many seconds.
pub fn first_frame(start: f64) -> usize {
    (start / FRAME).round().max(0.0) as usize
}

/// How voices differ from each other, and how one differs from itself.
pub struct VoiceSpace {
    pub mean: Vec<f64>,
    /// [`VOICE`] rows of [`VOICE_SPACE`] numbers.
    pub across: Vec<f64>,
    pub mean_across: Vec<f64>,
    pub middle: Vec<f64>,
    /// [`VOICE_SPACE`] rows and columns.
    pub turned: Vec<f64>,
    /// How much voices differ in each direction, as a multiple of how much
    /// one differs from itself.
    pub differ: Vec<f64>,
}

impl VoiceSpace {
    pub fn fits(&self) -> bool {
        self.mean.len() == VOICE
            && self.across.len() == VOICE * VOICE_SPACE
            && self.mean_across.len() == VOICE_SPACE
            && self.middle.len() == VOICE_SPACE
            && self.turned.len() == VOICE_SPACE * VOICE_SPACE
            && self.differ.len() == VOICE_SPACE
            && self.differ.iter().all(|d| d.is_finite() && *d > 0.0)
    }

    fn place(&self, voice: &[f32]) -> Vec<f64> {
        let scaled = |mut values: Vec<f64>| {
            let length = values.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
            let scale = (values.len() as f64).sqrt() / length;
            values.iter_mut().for_each(|v| *v *= scale);
            values
        };
        let centered = voice.iter().zip(&self.mean);
        let centered = scaled(centered.map(|(v, mean)| f64::from(*v) - mean).collect());
        let mut across = vec![0.0; VOICE_SPACE];
        for (value, row) in centered
            .iter()
            .zip(self.across.as_chunks::<VOICE_SPACE>().0)
        {
            across
                .iter_mut()
                .zip(row)
                .for_each(|(a, r)| *a += value * r);
        }
        let across = across.iter().zip(&self.mean_across);
        let across = scaled(across.map(|(a, mean)| a - mean).collect());
        let off = across.iter().zip(&self.middle).map(|(a, m)| a - m);
        let off: Vec<f64> = off.collect();
        let rows = self.turned.as_chunks::<VOICE_SPACE>().0.iter();
        rows.map(|row| row.iter().zip(&off).map(|(r, o)| r * o).sum())
            .collect()
    }
}

/// Somebody speaking without a pause.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    /// Which voice, counted by when it is first heard.
    pub voice: usize,
    /// Seconds.
    pub start: f64,
    pub end: f64,
    /// How far the windows agree that this voice speaks, 0 to 1.
    pub sure: f32,
}

fn unit(voice: &[f32]) -> Vec<f32> {
    let length = voice.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
    voice.iter().map(|v| v / length).collect()
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Groups voices, nearest first, by the distance of the groups' middles.
/// Returns each one's group, and how many there are.
fn grouped(voices: &[Vec<f32>]) -> (Vec<usize>, usize) {
    let count = voices.len();
    // Squares of the distances.
    let mut apart = vec![f32::INFINITY; count * count];
    for a in 0..count {
        for b in a + 1..count {
            let far = (2.0 - 2.0 * dot(&voices[a], &voices[b])).max(0.0);
            (apart[a * count + b], apart[b * count + a]) = (far, far);
        }
    }
    let nearest = |apart: &[f32], a: usize| {
        let row = apart[a * count..(a + 1) * count].iter().enumerate();
        row.fold((f32::INFINITY, a), |best, (b, far)| {
            if *far < best.0 {
                (*far, b)
            } else {
                best
            }
        })
    };
    let mut near: Vec<_> = (0..count).map(|a| nearest(&apart, a)).collect();
    let mut sizes = vec![1.0f32; count];
    let mut groups: Vec<usize> = (0..count).collect();
    while let Some(a) = (0..count)
        .filter(|a| sizes[*a] > 0.0)
        .min_by(|a, b| near[*a].0.total_cmp(&near[*b].0))
    {
        let (between, b) = near[a];
        if between > ALIKE * ALIKE {
            break;
        }
        // `b` joins `a`; the others' distances to the new middle follow from
        // those to the two.
        let (of_a, of_b) = (sizes[a], sizes[b]);
        let whole = of_a + of_b;
        for c in (0..count).filter(|c| *c != a && *c != b && sizes[*c] > 0.0) {
            let far = (of_a * apart[a * count + c] + of_b * apart[b * count + c]) / whole
                - of_a * of_b * between / (whole * whole);
            (apart[a * count + c], apart[c * count + a]) = (far, far);
            apart[c * count + b] = f32::INFINITY;
        }
        apart[b * count..(b + 1) * count].fill(f32::INFINITY);
        apart[a * count + b] = f32::INFINITY;
        (sizes[a], sizes[b]) = (whole, 0.0);
        near[b].0 = f32::INFINITY;
        groups.iter_mut().filter(|g| **g == b).for_each(|g| *g = a);
        near[a] = nearest(&apart, a);
        for c in (0..count).filter(|c| *c != a && sizes[*c] > 0.0) {
            let far = apart[c * count + a];
            if near[c].1 == a || near[c].1 == b {
                near[c] = nearest(&apart, c);
            } else if far < near[c].0 {
                near[c] = (far, a);
            }
        }
    }
    let mut named = Vec::new();
    for group in &mut groups {
        let number = named.iter().position(|n| n == group).unwrap_or_else(|| {
            named.push(*group);
            named.len() - 1
        });
        *group = number;
    }
    (groups, named.len())
}

/// How far each voice belongs to each group, refined, and each group's share.
fn refined(
    places: &[Vec<f64>],
    differ: &[f64],
    groups: &[usize],
    count: usize,
) -> (Vec<Vec<f64>>, Vec<f64>) {
    // How much a window counts, and how strongly there are few groups.
    const COUNTS: f64 = 0.07;
    const FEW: f64 = 0.8;
    const FIRMLY: f64 = 7.0;
    let ratio = COUNTS / FEW;
    let mut belongs: Vec<Vec<f64>> = groups
        .iter()
        .map(|group| {
            let others = (-FIRMLY).exp();
            let whole = 1.0 + others * (count - 1) as f64;
            (0..count)
                .map(|g| if g == *group { 1.0 } else { others } / whole)
                .collect()
        })
        .collect();
    let mut shares = vec![1.0 / count as f64; count];
    let constant: Vec<f64> = places
        .iter()
        .map(|place| {
            let length: f64 = place.iter().map(|p| p * p).sum();
            -0.5 * (length + place.len() as f64 * (2.0 * std::f64::consts::PI).ln())
        })
        .collect();
    let weighed: Vec<Vec<f64>> = places
        .iter()
        .map(|place| {
            place
                .iter()
                .zip(differ)
                .map(|(p, d)| p * d.sqrt())
                .collect()
        })
        .collect();
    let mut before = f64::NEG_INFINITY;
    for _ in 0..20 {
        let mut models = Vec::with_capacity(count);
        let mut cost = 0.0;
        for group in 0..count {
            let size: f64 = belongs.iter().map(|b| b[group]).sum();
            let mut middle = vec![0.0; differ.len()];
            for (belongs, place) in belongs.iter().zip(&weighed) {
                let share = belongs[group];
                middle
                    .iter_mut()
                    .zip(place)
                    .for_each(|(m, p)| *m += share * p);
            }
            let mut penalty = 0.0;
            for (middle, differ) in middle.iter_mut().zip(differ) {
                let unsure = 1.0 / (1.0 + ratio * size * differ);
                *middle *= ratio * unsure;
                penalty += (unsure + *middle * *middle) * differ;
                cost += unsure.ln() - unsure - *middle * *middle + 1.0;
            }
            models.push((middle, penalty));
        }
        let mut whole = 0.0;
        for ((belongs, place), constant) in belongs.iter_mut().zip(&weighed).zip(&constant) {
            for ((likely, (middle, penalty)), share) in belongs.iter_mut().zip(&models).zip(&shares)
            {
                let fits: f64 = place.iter().zip(middle).map(|(p, m)| p * m).sum();
                *likely = COUNTS * (fits - 0.5 * penalty + constant) + (share + 1e-8).ln();
            }
            let most = belongs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let sum = most + belongs.iter().map(|b| (b - most).exp()).sum::<f64>().ln();
            belongs.iter_mut().for_each(|b| *b = (*b - sum).exp());
            whole += sum;
        }
        for (group, share) in shares.iter_mut().enumerate() {
            *share = belongs.iter().map(|b| b[group]).sum::<f64>() / belongs.len() as f64;
        }
        let now = whole + FEW * 0.5 * cost;
        if now - before < 1e-4 {
            break;
        }
        before = now;
    }
    (belongs, shares)
}

/// The middles of the recording's voices, each of length 1; at most `most`.
fn voices(heard: &[Heard], space: &VoiceSpace, most: Option<usize>) -> Vec<Vec<f32>> {
    let mut clear: Vec<&Vec<f32>> = Vec::new();
    for window in heard {
        for (who, voice) in window.voices.iter().enumerate() {
            let alone = |frame: &&[bool; AT_ONCE]| {
                frame[who] && frame.iter().filter(|speaks| **speaks).count() == 1
            };
            let alone = window.speaking.iter().filter(alone).count();
            if let Some(voice) = voice {
                if alone as f64 >= (CLEAR / FRAME).floor() {
                    clear.push(voice);
                }
            }
        }
    }
    if clear.len() > COMPARED {
        let step = clear.len() as f64 / COMPARED as f64;
        clear = (0..COMPARED)
            .map(|at| clear[(at as f64 * step) as usize])
            .collect();
    }
    let middle = |share: &dyn Fn(usize) -> f64| {
        let mut middle = vec![0.0f32; VOICE];
        for (at, voice) in clear.iter().enumerate() {
            let share = share(at) as f32;
            middle
                .iter_mut()
                .zip(*voice)
                .for_each(|(m, v)| *m += share * v);
        }
        unit(&middle)
    };
    match clear.len() {
        // Nobody spoke for long enough to tell voices apart: all is one's.
        0 | 1 => {
            let any = heard.iter().flat_map(|w| w.voices.iter().flatten()).next();
            return any.map(|voice| unit(voice)).into_iter().collect();
        }
        _ => {}
    }
    let units: Vec<Vec<f32>> = clear.iter().map(|voice| unit(voice)).collect();
    let (groups, count) = grouped(&units);
    let places: Vec<Vec<f64>> = clear.iter().map(|voice| space.place(voice)).collect();
    let (belongs, shares) = refined(&places, &space.differ, &groups, count);
    let mut kept: Vec<Vec<usize>> = (0..count)
        .filter(|g| shares[*g] > LEAST_SHARE)
        .map(|g| vec![g])
        .collect();
    let middle_of =
        |groups: &[usize]| middle(&|at| groups.iter().map(|group| belongs[at][*group]).sum());
    // Told that there are fewer people, the voices most alike are one's.
    while kept.len() > most.unwrap_or(usize::MAX).max(1) {
        let middles: Vec<_> = kept.iter().map(|groups| middle_of(groups)).collect();
        let mut best = (f32::NEG_INFINITY, 0, 1);
        for a in 0..middles.len() {
            for b in a + 1..middles.len() {
                let alike = dot(&middles[a], &middles[b]);
                if alike > best.0 {
                    best = (alike, a, b);
                }
            }
        }
        let joined = kept.remove(best.2);
        kept[best.1].extend(joined);
    }
    kept.iter().map(|groups| middle_of(groups)).collect()
}

type Matched = [Option<usize>; AT_ONCE];

/// Which voice each of a window's people has, so that together they fit best
/// and no two have the same.
fn matched(window: &Heard, voices: &[Vec<f32>]) -> Matched {
    let mut best: Vec<(Matched, f32)> = vec![([None; AT_ONCE], 0.0)];
    for (who, voice) in window.voices.iter().enumerate() {
        let speaks = window.speaking.iter().any(|frame| frame[who]);
        let Some(voice) = voice.as_ref().filter(|_| speaks) else {
            continue;
        };
        let voice = unit(voice);
        let mut more = Vec::new();
        for (number, other) in voices.iter().enumerate() {
            // Everyone who can have a voice gets one.
            let fits = 2.0 + dot(&voice, other);
            for (found, sum) in &best {
                if !found.contains(&Some(number)) {
                    let mut found = *found;
                    found[who] = Some(number);
                    more.push((found, sum + fits));
                }
            }
        }
        best.append(&mut more);
    }
    let best = best.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
    best.map_or([None; AT_ONCE], |(found, _)| found)
}

/// The turns of everyone heard in a recording, in the order they start.
/// `people`: how many there are, if that is known. More than are heard can't
/// be told apart by saying so.
pub fn turns(heard: &[Heard], space: &VoiceSpace, people: Option<usize>) -> Vec<Turn> {
    let voices = voices(heard, space, people);
    let count = voices.len();
    let frames = heard.iter().map(|w| w.from + w.speaking.len()).max();
    let frames = frames.unwrap_or(0);
    if count == 0 {
        return Vec::new();
    }
    // For each frame how many windows hear each voice, how many people they
    // hear, and how many windows there are.
    let mut hear = vec![0f32; frames * count];
    let (mut people, mut windows) = (vec![0f32; frames], vec![0f32; frames]);
    for window in heard {
        let matched = matched(window, &voices);
        for (at, speaking) in window.speaking.iter().enumerate() {
            let at = window.from + at;
            windows[at] += 1.0;
            for (speaks, voice) in speaking.iter().zip(matched) {
                if *speaks {
                    people[at] += 1.0;
                    if let Some(voice) = voice {
                        hear[at * count + voice] += 1.0;
                    }
                }
            }
        }
    }
    let mut open: Vec<Option<(usize, f32)>> = vec![None; count];
    let mut turns = Vec::new();
    let time = |frame: usize| frame as f64 * FRAME + FIRST;
    for at in 0..=frames {
        let mut speaking = vec![false; count];
        if at < frames && windows[at] > 0.0 {
            let hear = &hear[at * count..(at + 1) * count];
            let mut ranked: Vec<usize> = (0..count).collect();
            let heard = |v: &usize| hear[*v] + if open[*v].is_some() { STEADY } else { 0.0 };
            ranked.sort_by(|a, b| heard(b).total_cmp(&heard(a)));
            let people = (people[at] / windows[at]).round_ties_even() as usize;
            for voice in ranked.into_iter().take(people) {
                speaking[voice] = hear[voice] > 0.0;
            }
        }
        for (voice, speaks) in speaking.into_iter().enumerate() {
            match (&mut open[voice], speaks) {
                (Some((_, sure)), true) => *sure += hear[at * count + voice] / windows[at],
                (None, true) => open[voice] = Some((at, hear[at * count + voice] / windows[at])),
                (Some((from, sure)), false) => {
                    turns.push(Turn {
                        voice,
                        start: time(*from),
                        end: time(at),
                        sure: (*sure / (at - *from) as f32).min(1.0),
                    });
                    open[voice] = None;
                }
                (None, false) => {}
            }
        }
    }
    turns.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut order = Vec::new();
    for turn in &mut turns {
        turn.voice = order
            .iter()
            .position(|v| *v == turn.voice)
            .unwrap_or_else(|| {
                order.push(turn.voice);
                order.len() - 1
            });
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A space in which every direction counts the same.
    fn space() -> VoiceSpace {
        let square = |rows: usize| {
            let mut values = vec![0.0; rows * VOICE_SPACE];
            (0..VOICE_SPACE).for_each(|at| values[at * VOICE_SPACE + at] = 1.0);
            values
        };
        VoiceSpace {
            mean: vec![0.0; VOICE],
            across: square(VOICE),
            mean_across: vec![0.0; VOICE_SPACE],
            middle: vec![0.0; VOICE_SPACE],
            turned: square(VOICE_SPACE),
            differ: vec![20.0; VOICE_SPACE],
        }
    }

    /// The voice of one of several people, a little different every time.
    fn voice(who: usize, time: usize) -> Vec<f32> {
        let mut voice = vec![0.0; VOICE];
        voice[who] = 1.0;
        voice[40 + time % 60] = 0.2;
        voice
    }

    /// Windows every two seconds of people who take turns. The window's own
    /// numbers for them mean nothing: they are swapped in every other one.
    fn windows(turns: &[(usize, f64, f64)], length: f64) -> Vec<Heard> {
        let count = ((length - WINDOW) / 2.0) as usize + 1;
        (0..count)
            .map(|number| {
                let start = number as f64 * 2.0;
                let mut speaking = vec![[false; AT_ONCE]; FRAMES];
                let mut voices = [None, None, None];
                for (at, frame) in speaking.iter_mut().enumerate() {
                    let time = start + at as f64 * FRAME + FIRST;
                    for (who, from, to) in turns {
                        if time >= *from && time < *to {
                            let local = (who + number) % 2;
                            frame[local] = true;
                            voices[local] = Some(voice(*who, number));
                        }
                    }
                }
                Heard {
                    from: first_frame(start),
                    speaking,
                    voices,
                }
            })
            .collect()
    }

    #[test]
    fn two_people_are_told_apart_through_the_whole_recording() {
        let said = [
            (1, 1.0, 9.0),
            (0, 10.0, 18.0),
            (1, 19.0, 30.0),
            (0, 31.0, 39.0),
        ];
        let turns = turns(&windows(&said, 40.0), &space(), None);
        let found: Vec<_> = turns.iter().map(|t| t.voice).collect();
        assert_eq!(found, [0, 1, 0, 1], "{turns:?}");
        for (turn, (_, start, end)) in turns.iter().zip(said) {
            assert!((turn.start - start).abs() < 0.05 && (turn.end - end).abs() < 0.05);
            assert!(turn.sure > 0.9, "{turn:?}");
        }
    }

    #[test]
    fn two_at_once_are_both_heard() {
        let said = [(0, 1.0, 12.0), (1, 10.0, 22.0)];
        let turns = turns(&windows(&said, 24.0), &space(), None);
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert!(turns[1].start < turns[0].end - 1.5);
    }

    #[test]
    fn the_user_can_say_how_many_people_there_are() {
        let said = [
            (0, 1.0, 29.0),
            (1, 30.0, 58.0),
            (2, 59.0, 87.0),
            (0, 88.0, 110.0),
        ];
        let heard = windows(&said, 112.0);
        let count = |people| {
            let turns = turns(&heard, &space(), people);
            turns.iter().map(|t| t.voice + 1).max().unwrap()
        };
        assert_eq!(
            [count(None), count(Some(2)), count(Some(1)), count(Some(6))],
            [3, 2, 1, 3]
        );
    }

    #[test]
    fn silence_has_no_voices() {
        assert!(turns(&windows(&[], 30.0), &space(), None).is_empty());
        assert!(turns(&[], &space(), None).is_empty());
    }

    #[test]
    fn groups_join_by_their_middles() {
        let voices: Vec<_> = (0..12).map(|n| unit(&voice(n % 3, n))).collect();
        let (groups, count) = grouped(&voices);
        assert_eq!(count, 3);
        assert!(groups.iter().enumerate().all(|(n, g)| *g == n % 3));
    }
}
