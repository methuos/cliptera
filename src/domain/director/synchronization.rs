//! Lines up recordings of the same conversation by their sound, and says how
//! sure that is. First roughly, by how loudness changes, then exactly, by the
//! sound itself at several places, which also shows whether one clock runs
//! faster.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use super::cast::Clock;

/// How a camera was lined up with the one whose sound is used.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Synced {
    /// Not yet.
    #[default]
    Waiting,
    /// Its time is the project's.
    Master,
    /// By the time both cameras wrote into their files.
    Timecode,
    Sound,
    ByHand,
    /// The sound doesn't tell: the user is asked.
    Unsure,
    /// It has no sound and no time to go by.
    NoSound,
}

impl Synced {
    /// Whether the camera may be shown.
    pub fn usable(self) -> bool {
        matches!(
            self,
            Self::Master | Self::Timecode | Self::Sound | Self::ByHand
        )
    }
}

/// Where a recording lies in another, and how sure that is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    pub clock: Clock,
    pub sure: f32,
}

/// Below this the user is asked.
pub const SURE_ENOUGH: f32 = 0.45;
/// Loudness values a second.
const LOUDNESS: usize = 100;
/// Places the sound itself is compared at, and the seconds of each.
const PLACES: usize = 9;
const PLACE: f64 = 12.0;
/// How far the rough answer may be off, in seconds.
const ROUGH: f64 = 0.25;
/// Clocks further apart than this are no drift but another recording.
const MOST_DRIFT: f64 = 0.002;

/// A number with two parts, for the transform below.
type Pair = (f64, f64);

/// The fast Fourier transform, in place. The length is a power of two.
fn transform(values: &mut [Pair], back: bool) {
    let count = values.len();
    let mut other = 0;
    for at in 1..count {
        let mut bit = count >> 1;
        while other & bit != 0 {
            other ^= bit;
            bit >>= 1;
        }
        other |= bit;
        if at < other {
            values.swap(at, other);
        }
    }
    let mut length = 2;
    while length <= count {
        let angle = if back { 2.0 } else { -2.0 } * PI / length as f64;
        let turns: Vec<Pair> = (0..length / 2)
            .map(|k| ((angle * k as f64).cos(), (angle * k as f64).sin()))
            .collect();
        for part in values.chunks_exact_mut(length) {
            let (low, high) = part.split_at_mut(length / 2);
            for ((a, b), turn) in low.iter_mut().zip(high).zip(&turns) {
                let moved = (b.0 * turn.0 - b.1 * turn.1, b.0 * turn.1 + b.1 * turn.0);
                (*a, *b) = (
                    (a.0 + moved.0, a.1 + moved.1),
                    (a.0 - moved.0, a.1 - moved.1),
                );
            }
        }
        length *= 2;
    }
}

/// How alike two sounds are for every shift of the second: index `n` is for
/// `n`, and those from the end for shifts to the left. `flat` gives every
/// pitch the same weight, which makes the right place a sharp peak also in a
/// room with echoes.
fn alike(one: &[f64], other: &[f64], flat: bool) -> Vec<f64> {
    let size = (one.len() + other.len()).next_power_of_two();
    let spectrum = |values: &[f64]| {
        let mut all: Vec<Pair> = values.iter().map(|v| (*v, 0.0)).collect();
        all.resize(size, (0.0, 0.0));
        transform(&mut all, false);
        all
    };
    let (a, b) = (spectrum(one), spectrum(other));
    let mut both: Vec<Pair> = a
        .iter()
        .zip(&b)
        .map(|(a, b)| {
            let both = (a.0 * b.0 + a.1 * b.1, a.1 * b.0 - a.0 * b.1);
            let length = if flat {
                both.0.hypot(both.1).max(1e-9)
            } else {
                1.0
            };
            (both.0 / length, both.1 / length)
        })
        .collect();
    transform(&mut both, true);
    both.into_iter().map(|v| v.0 / size as f64).collect()
}

/// How loudness changes from moment to moment, evened out so that a quiet
/// microphone is like a loud one.
fn changes(samples: &[i16], rate: usize) -> Vec<f64> {
    let loud: Vec<f64> = samples
        .chunks(rate / LOUDNESS)
        .map(|part| {
            let power: f64 = part.iter().map(|s| f64::from(*s).powi(2)).sum();
            (power / part.len() as f64 + 100.0).ln()
        })
        .collect();
    let mut changes: Vec<f64> = (0..loud.len())
        .map(|at| {
            // Against the loudness of the second around it.
            let around =
                &loud[at.saturating_sub(LOUDNESS / 2)..(at + LOUDNESS / 2).min(loud.len())];
            loud[at] - around.iter().sum::<f64>() / around.len() as f64
        })
        .collect();
    let power = changes.iter().map(|c| c * c).sum::<f64>() / changes.len().max(1) as f64;
    let scale = 1.0 / power.sqrt().max(1e-6);
    changes.iter_mut().for_each(|c| *c *= scale);
    changes
}

fn signed(at: usize, size: usize) -> i64 {
    if at > size / 2 {
        at as i64 - size as i64
    } else {
        at as i64
    }
}

/// Where in `master` the recording `other` starts, both with so many samples
/// a second; `expected`: about where, if that is known.
pub fn line_up(master: &[i16], other: &[i16], rate: usize, expected: Option<f64>) -> Option<Found> {
    let seconds = |samples: &[i16]| samples.len() as f64 / rate as f64;
    if seconds(master) < 2.0 || seconds(other) < 2.0 {
        return None;
    }
    let (one, two) = (changes(master, rate), changes(other, rate));
    let alike_at = alike(&one, &two, false);
    let size = alike_at.len();
    // At least this much must be in both.
    let least = (one.len().min(two.len()) / 4).min(30 * LOUDNESS) as i64;
    let score = |at: usize| {
        let shift = signed(at, size);
        let both = (shift + two.len() as i64).min(one.len() as i64) - shift.max(0);
        let near = expected.is_none_or(|e| (shift as f64 / LOUDNESS as f64 - e).abs() < 3.0);
        // As a correlation, less sure the less there is of it.
        let much = (both as f64 / (both as f64 + 5.0 * LOUDNESS as f64)).sqrt();
        (both >= least && near).then(|| alike_at[at] / both as f64 * much)
    };
    let scores: Vec<Option<f64>> = (0..size).map(score).collect();
    let better = |at: &usize, apart: Option<usize>| {
        let far = apart.is_none_or(|best| {
            (signed(*at, size) - signed(best, size)).unsigned_abs() as usize > LOUDNESS / 2
        });
        scores[*at].filter(|_| far)
    };
    let top = |apart: Option<usize>| {
        (0..size)
            .filter_map(|at| better(&at, apart).map(|score| (score, at)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let (best, at) = top(None)?;
    let second = top(Some(at)).map_or(0.0, |(score, _)| score.max(0.0));
    let rough = signed(at, size) as f64 / LOUDNESS as f64;
    let (clock, agree) = exactly(master, other, rate, rough);
    // Sure when nothing else fits nearly as well, and when the sound itself
    // says the same at many places.
    let alone = ((best - second) / best.max(1e-6)).clamp(0.0, 1.0);
    let fits = (best / 0.35).clamp(0.0, 1.0);
    let by_loudness = (fits * (alone * 2.0).min(1.0)) as f32;
    Some(Found {
        clock: clock.unwrap_or(Clock {
            start: rough,
            pace: 1.0,
        }),
        sure: (0.5 * by_loudness + 0.5 * agree).max(agree * 0.95),
    })
}

/// Compares the sound itself at several places. How one clock goes with the
/// other, and the share of places that agree on it.
fn exactly(master: &[i16], other: &[i16], rate: usize, rough: f64) -> (Option<Clock>, f32) {
    let length = other.len() as f64 / rate as f64;
    let place = PLACE.min(length);
    let mut found: Vec<(f64, f64)> = Vec::new();
    let mut tried = 0;
    for number in 0..PLACES {
        let from = (length - place) * number as f64 / (PLACES - 1) as f64;
        let cut = |samples: &[i16], from: f64, length: f64| -> Vec<f64> {
            let first = (from * rate as f64).round() as i64;
            let count = (length * rate as f64) as i64;
            (first..first + count)
                .map(|at| {
                    let at = usize::try_from(at).ok();
                    f64::from(at.and_then(|at| samples.get(at)).copied().unwrap_or(0))
                })
                .collect()
        };
        let there = rough + from;
        if there < -place / 2.0 || there > master.len() as f64 / rate as f64 - place / 2.0 {
            continue;
        }
        let one = cut(master, there - ROUGH, place + 2.0 * ROUGH);
        let two = cut(other, from, place);
        let power = |v: &[f64]| v.iter().map(|s| s * s).sum::<f64>() / v.len() as f64;
        // Silence says nothing.
        if power(&one) < 400.0 || power(&two) < 400.0 {
            continue;
        }
        tried += 1;
        let alike = alike(&one, &two, true);
        let reach = (2.0 * ROUGH * rate as f64) as usize;
        let near = &alike[..=reach.min(alike.len() - 1)];
        let Some((at, peak)) = near.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else {
            continue;
        };
        let noise = (near.iter().map(|v| v * v).sum::<f64>() / near.len() as f64).sqrt();
        if *peak > noise * 8.0 {
            found.push((from + place / 2.0, rough - ROUGH + at as f64 / rate as f64));
        }
    }
    if found.is_empty() {
        return (None, 0.0);
    }
    // The line through most of the places; one of them may be a false match.
    let agree = |start: f64, drift: f64| {
        let near = |(at, shift): &&(f64, f64)| (start + drift * at - shift).abs() < 0.012;
        found.iter().filter(near).copied().collect::<Vec<_>>()
    };
    let mut best: Vec<(f64, f64)> = Vec::new();
    for (n, a) in found.iter().enumerate() {
        let level = agree(a.1, 0.0);
        if level.len() > best.len() {
            best = level;
        }
        for b in &found[n + 1..] {
            let drift = (b.1 - a.1) / (b.0 - a.0);
            if drift.abs() <= MOST_DRIFT {
                let line = agree(a.1 - drift * a.0, drift);
                if line.len() > best.len() {
                    best = line;
                }
            }
        }
    }
    let count = best.len() as f64;
    let (at, shift) = best.iter().fold((0.0, 0.0), |s, f| (s.0 + f.0, s.1 + f.1));
    let (at, shift) = (at / count, shift / count);
    let spread: f64 = best.iter().map(|f| (f.0 - at).powi(2)).sum();
    let drift = match best.len() {
        // Too little to tell a drift from chance.
        0..=2 => 0.0,
        _ => best.iter().map(|f| (f.0 - at) * (f.1 - shift)).sum::<f64>() / spread,
    };
    // Less than a hundredth of a second over the whole is none.
    let drift = if (drift * length).abs() < 0.01 {
        0.0
    } else {
        drift
    };
    let clock = Clock {
        start: shift - drift * at,
        pace: 1.0 + drift,
    };
    let agreed = match best.len() {
        1 if tried > 1 => 0.0,
        n => n as f32 / tried as f32,
    };
    (Some(clock), agreed)
}

/// Seconds since midnight in a time such as `10:21:07:12`, in which the last
/// part counts pictures. A `;` before it says that some numbers are left out
/// (29.97 pictures a second).
pub fn timecode(text: &str, rate: f64) -> Option<f64> {
    let dropped = text.contains(';');
    let parts: Vec<u32> = text
        .split([':', ';', '.'])
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [hours, minutes, seconds, pictures] = parts[..] else {
        return None;
    };
    let whole = rate.round();
    if rate < 1.0 || minutes > 59 || seconds > 59 || f64::from(pictures) >= whole {
        return None;
    }
    let minute = f64::from(hours * 60 + minutes);
    let mut count = (minute * 60.0 + f64::from(seconds)) * whole + f64::from(pictures);
    if dropped {
        count -= (whole / 15.0).round() * (minute - (minute / 10.0).floor());
    }
    Some(count / rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 8_000;

    /// Something like speech: bursts of noise of changing loudness, the same
    /// for the same seed.
    fn talk(seconds: f64, seed: u64) -> Vec<i16> {
        let mut state = seed;
        let mut random = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let (mut loud, mut left) = (0.0, 0usize);
        (0..(seconds * RATE as f64) as usize)
            .map(|_| {
                if left == 0 {
                    loud = if random() < 0.3 {
                        20.0
                    } else {
                        800.0 + 7_000.0 * random()
                    };
                    left = (RATE as f64 * (0.05 + 0.3 * random())) as usize;
                }
                left -= 1;
                ((random() - 0.5) * 2.0 * loud) as i16
            })
            .collect()
    }

    /// Another microphone: quieter, with noise of its own.
    fn heard_elsewhere(samples: &[i16], seed: u64) -> Vec<i16> {
        let noise = talk(samples.len() as f64 / RATE as f64 + 1.0, seed);
        samples
            .iter()
            .zip(&noise)
            .map(|(s, n)| s / 3 + n / 30)
            .collect()
    }

    #[test]
    fn a_camera_started_later_is_found_to_the_millisecond() {
        let master = talk(90.0, 1);
        let other = heard_elsewhere(&master[(17.35 * RATE as f64) as usize..], 2);
        let found = line_up(&master, &other, RATE, None).unwrap();
        assert!((found.clock.start - 17.35).abs() < 0.002, "{found:?}");
        assert_eq!(found.clock.pace, 1.0);
        assert!(found.sure > 0.8, "{found:?}");
    }

    #[test]
    fn a_camera_started_earlier_starts_before_the_project() {
        let whole = talk(80.0, 3);
        let master = &whole[12 * RATE..];
        let found = line_up(master, &heard_elsewhere(&whole, 4), RATE, None).unwrap();
        assert!((found.clock.start + 12.0).abs() < 0.002, "{found:?}");
        assert!(found.sure > 0.8);
    }

    #[test]
    fn a_clock_that_runs_faster_is_noticed() {
        let master = talk(240.0, 5);
        // Half a second lost in an hour of seconds: 139 parts in a million,
        // made four times as much to hear it in a short test.
        let pace = 1.000_556;
        let count = (master.len() as f64 / pace) as usize;
        let other: Vec<i16> = (0..count)
            .map(|at| {
                let at = at as f64 * pace;
                let (low, share) = (at as usize, at.fract());
                let next = master.get(low + 1).copied().unwrap_or(0);
                (f64::from(master[low]) * (1.0 - share) + f64::from(next) * share) as i16
            })
            .collect();
        let found = line_up(&master, &other, RATE, None).unwrap();
        assert!((found.clock.pace - pace).abs() < 3e-5, "{found:?}");
        let end = found.clock.project(other.len() as f64 / RATE as f64);
        assert!((end - 240.0).abs() < 0.01, "{end}");
    }

    #[test]
    fn another_conversation_is_not_believed() {
        let found = line_up(&talk(60.0, 6), &talk(60.0, 7), RATE, None);
        assert!(found.is_none_or(|f| f.sure < SURE_ENOUGH), "{found:?}");
    }

    #[test]
    fn silence_lines_up_with_nothing() {
        let found = line_up(&talk(30.0, 8), &vec![0; 30 * RATE], RATE, None);
        assert!(found.is_none_or(|f| f.sure < SURE_ENOUGH), "{found:?}");
    }

    #[test]
    fn times_written_by_cameras_are_read() {
        assert_eq!(timecode("01:00:10:12", 25.0), Some(3610.48));
        let hour = timecode("01:00:00;00", 30_000.0 / 1001.0).unwrap();
        assert!((hour - 3600.0).abs() < 0.01, "{hour}");
        assert_eq!(timecode("01:00:10:25", 25.0), None);
        assert_eq!(timecode("garbage", 25.0), None);
    }
}
