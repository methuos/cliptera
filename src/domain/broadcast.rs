//! A live stream's whole broadcast: its clock, how far back it reaches, and
//! the part of it chosen on Clip.
//!
//! Times are counted from the start of the broadcast, whenever the link was
//! opened. A player counts on a clock of its own; an [`Anchor`] is a moment
//! known on both.

use super::playback::Playback;
use super::time::{TimeRange, Timecode};

/// MPEG timestamps have 33 bits of 90 kHz: after 26.5 hours they begin anew.
const WRAP_MICROS: i128 = (1_i128 << 33) * 100 / 9;
/// How late the player may tell what it keeps.
const LATE_MICROS: u64 = 1_000_000;
/// Shortest part that can be chosen.
pub const SHORTEST: Timecode = Timecode::from_millis(10);

/// The same moment on the player's clock and on the broadcast's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Anchor {
    pub player: Timecode,
    pub broadcast: Timecode,
}

impl Anchor {
    /// When in the broadcast the player is at `position`.
    pub fn broadcast_at(&self, position: Timecode) -> Timecode {
        let mut since = i128::from(position.as_micros()) - i128::from(self.player.as_micros());
        // The nearest of the moments with this timestamp.
        since -= (since + WRAP_MICROS / 2).div_euclid(WRAP_MICROS) * WRAP_MICROS;
        let at = i128::from(self.broadcast.as_micros()) + since;
        Timecode::from_micros(u64::try_from(at).unwrap_or(0))
    }
}

/// What a site keeps of a stream that is still live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BroadcastInfo {
    /// Names it to the backend that found it.
    pub id: u64,
    /// The earliest moment kept: 0 unless the site drops the oldest part.
    pub first: Timecode,
    /// Kept up to here; it trails the stream by some seconds.
    pub end: Timecode,
    /// Places the live preview's clock on the broadcast's.
    pub live: Anchor,
}

/// Where the open stream's past comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Past {
    /// No live stream is open on Clip.
    #[default]
    None,
    /// Its start is being looked for.
    Looking,
    /// The site keeps the broadcast.
    Whole(BroadcastInfo),
    /// The site keeps nothing: there is what has played since it was opened.
    SinceOpened,
}

/// The live stream open on Clip, and the part of it chosen there.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Broadcast {
    pub past: Past,
    /// An earlier part is shown instead of the live one, on this clock.
    pub earlier: Option<Anchor>,
    /// Where the player is being taken.
    pub going_to: Option<Timecode>,
    /// That has to be fetched from the site first.
    pub fetching: bool,
    pub start: Option<Timecode>,
    /// `None`: up to now, whenever it is saved.
    pub end: Option<Timecode>,
    /// The first moment played, when the site keeps nothing.
    opened: Option<Timecode>,
}

impl Broadcast {
    pub fn looking() -> Self {
        Self {
            past: Past::Looking,
            ..Self::default()
        }
    }

    /// The player's clock now, if it can be placed on the broadcast's.
    pub fn anchor(&self) -> Option<Anchor> {
        match (self.earlier, self.past) {
            (Some(earlier), _) => Some(earlier),
            (None, Past::Whole(info)) => Some(info.live),
            (None, Past::SinceOpened) => self.opened.map(|player| Anchor {
                player,
                broadcast: Timecode::ZERO,
            }),
            (None, Past::None | Past::Looking) => None,
        }
    }

    /// The moment of the broadcast that is shown.
    pub fn shown(&self, playback: &Playback) -> Option<Timecode> {
        if self.going_to.is_some() {
            return self.going_to;
        }
        // Without footage there is no position yet.
        if playback.cache_ranges.is_empty() {
            return None;
        }
        Some(self.anchor()?.broadcast_at(playback.position))
    }

    /// What the player keeps around its playhead, on the broadcast's clock.
    pub fn kept(&self, playback: &Playback) -> Option<TimeRange> {
        let anchor = self.anchor()?;
        let position = playback.position;
        // What is kept is told a little after the position that is in it.
        let late = Timecode::from_micros(position.as_micros().saturating_sub(LATE_MICROS));
        let range = playback
            .cache_ranges
            .iter()
            .find(|r| r.start() <= position && r.end() >= late)?;
        TimeRange::new(
            anchor.broadcast_at(range.start()),
            anchor.broadcast_at(range.end().max(position)),
        )
        .ok()
    }

    /// From the earliest moment that can be chosen to now.
    pub fn reach(&self, playback: &Playback) -> Option<(Timecode, Timecode)> {
        let (first, end) = match self.past {
            Past::None | Past::Looking => return None,
            // The live preview is ahead of what the site keeps, and so is an
            // end marked there.
            Past::Whole(info) => {
                let shown = self.shown(playback).unwrap_or_default();
                let chosen = self.end.max(self.start).unwrap_or_default();
                (info.first, info.end.max(shown).max(chosen))
            }
            // Wherever in it the playhead is.
            Past::SinceOpened => {
                let kept = self.kept(playback)?;
                (kept.start(), kept.end())
            }
        };
        (end.as_micros() > first.as_micros() + SHORTEST.as_micros()).then_some((first, end))
    }

    /// The part chosen, up to now if it has no end yet. `None` without a
    /// start, so that a whole day isn't saved by mistake.
    pub fn range(&self, playback: &Playback) -> Option<TimeRange> {
        let (first, now) = self.reach(playback)?;
        let start = self.start?.max(first);
        TimeRange::new(start, self.end.map_or(now, |end| end.min(now))).ok()
    }

    /// The I key: a start after the end begins another part.
    pub fn mark_start(&mut self, at: Timecode) {
        self.start = Some(at);
        if self.end.is_some_and(|end| too_close(at, end)) {
            self.end = None;
        }
    }

    /// The O key. `false` if that isn't after the start.
    pub fn mark_end(&mut self, at: Timecode) -> bool {
        if self.start.is_some_and(|start| too_close(start, at)) {
            return false;
        }
        self.end = Some(at);
        true
    }

    /// Where a start dragged or stepped to `at` can be: before the end.
    pub fn start_within(&self, at: Timecode, reach: (Timecode, Timecode)) -> Timecode {
        let end = self.end.unwrap_or(reach.1).min(reach.1);
        at.min(before(end)).max(reach.0)
    }

    /// Where an end dragged or stepped to `at` can be: after the start.
    pub fn end_within(&self, at: Timecode, reach: (Timecode, Timecode)) -> Timecode {
        let start = self.start.unwrap_or(reach.0).max(reach.0);
        at.max(after(start)).min(reach.1)
    }

    /// The live preview is loaded anew: an earlier part is no longer shown,
    /// and what only the player kept is gone.
    pub fn back_to_live(&mut self) {
        self.earlier = None;
        self.going_to = None;
        self.fetching = false;
        if self.past == Past::SinceOpened {
            self.opened = None;
            self.start = None;
            self.end = None;
        }
    }

    /// The first footage played, if the broadcast's times count from it.
    pub fn played(&mut self, playback: &Playback) {
        if self.opened.is_none() {
            self.opened = playback.live_bounds().map(|(start, _)| start);
        }
    }
}

fn after(time: Timecode) -> Timecode {
    Timecode::from_micros(time.as_micros() + SHORTEST.as_micros())
}

fn before(time: Timecode) -> Timecode {
    Timecode::from_micros(time.as_micros().saturating_sub(SHORTEST.as_micros()))
}

fn too_close(start: Timecode, end: Timecode) -> bool {
    end < after(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(seconds: f64) -> Timecode {
        Timecode::from_secs_f64(seconds).unwrap()
    }

    /// Playing at `position`, with `from`..`to` kept.
    fn playing(position: f64, from: f64, to: f64) -> Playback {
        Playback {
            position: s(position),
            cache_ranges: vec![TimeRange::new(s(from), s(to)).unwrap()],
            ..Playback::new()
        }
    }

    /// Opened three hours in; the player counts from 60 s before the stream.
    fn whole() -> Broadcast {
        Broadcast {
            past: Past::Whole(BroadcastInfo {
                id: 1,
                first: Timecode::ZERO,
                end: s(10_790.0),
                live: Anchor {
                    player: s(10_850.0),
                    broadcast: s(10_790.0),
                },
            }),
            ..Broadcast::default()
        }
    }

    #[test]
    fn a_position_ahead_of_what_is_told_to_be_kept_is_still_a_moment() {
        let mut broadcast = Broadcast::looking();
        broadcast.past = Past::SinceOpened;
        broadcast.played(&playing(500.5, 500.0, 503.0));
        let ahead = playing(503.2, 500.0, 503.0);
        assert_eq!(broadcast.shown(&ahead), Some(s(3.2)));
        assert_eq!(broadcast.reach(&ahead), Some((s(0.0), s(3.2))));
        // Not across a gap, and not before anything has come.
        assert_eq!(broadcast.reach(&playing(510.0, 500.0, 503.0)), None);
        assert_eq!(broadcast.shown(&Playback::new()), None);
    }

    #[test]
    fn a_live_position_is_a_moment_of_the_broadcast() {
        let broadcast = whole();
        let playback = playing(10_860.25, 10_855.0, 10_870.0);
        assert_eq!(broadcast.shown(&playback), Some(s(10_800.25)));
        // All of it can be chosen, not only what was played.
        assert_eq!(
            broadcast.reach(&playback),
            Some((Timecode::ZERO, s(10_800.25)))
        );
        // Nothing played yet: up to what the site keeps.
        assert_eq!(
            broadcast.reach(&Playback::new()),
            Some((Timecode::ZERO, s(10_790.0)))
        );
        assert_eq!(broadcast.shown(&Playback::new()), None);
    }

    #[test]
    fn timestamps_that_begin_anew_stay_in_place() {
        let wrap = (1_u64 << 33) as f64 / 90_000.0;
        let anchor = Anchor {
            player: s(wrap - 5.0),
            broadcast: s(95_000.0),
        };
        assert!((anchor.broadcast_at(s(3.0)).as_secs_f64() - 95_008.0).abs() < 0.001);
        assert!((anchor.broadcast_at(s(wrap + 3.0)).as_secs_f64() - 95_008.0).abs() < 0.001);
        assert!((anchor.broadcast_at(s(wrap - 9.0)).as_secs_f64() - 94_996.0).abs() < 0.001);
        let young = Anchor {
            player: s(3.0),
            broadcast: s(95_008.0),
        };
        assert!((young.broadcast_at(s(wrap - 5.0)).as_secs_f64() - 95_000.0).abs() < 0.001);
        // Never before the start.
        let early = Anchor {
            player: s(62.0),
            broadcast: Timecode::ZERO,
        };
        assert_eq!(early.broadcast_at(s(61.9)), Timecode::ZERO);
    }

    #[test]
    fn a_part_without_an_end_goes_on_with_the_stream() {
        let mut broadcast = whole();
        let mut playback = playing(10_860.0, 10_855.0, 10_870.0);
        assert_eq!(broadcast.range(&playback), None, "no start yet");
        broadcast.mark_start(s(600.5));
        let range = broadcast.range(&playback).unwrap();
        assert_eq!((range.start(), range.end()), (s(600.5), s(10_800.0)));
        playback.position = s(10_869.0);
        assert_eq!(broadcast.range(&playback).unwrap().end(), s(10_809.0));
        assert!(broadcast.mark_end(s(660.75)));
        playback.position = s(10_870.0);
        let range = broadcast.range(&playback).unwrap();
        assert_eq!((range.start(), range.end()), (s(600.5), s(660.75)));
    }

    #[test]
    fn the_start_stays_before_the_end() {
        let mut broadcast = whole();
        broadcast.mark_start(s(100.0));
        assert!(!broadcast.mark_end(s(100.0)));
        assert!(!broadcast.mark_end(s(50.0)));
        assert_eq!(broadcast.end, None);
        assert!(broadcast.mark_end(s(200.0)));
        let reach = (Timecode::ZERO, s(10_800.0));
        assert_eq!(broadcast.start_within(s(500.0), reach), s(199.99));
        assert_eq!(broadcast.end_within(s(5.0), reach), s(100.01));
        assert_eq!(broadcast.end_within(s(99_999.0), reach), s(10_800.0));
        // A start later than the end: another part.
        broadcast.mark_start(s(300.0));
        assert_eq!((broadcast.start, broadcast.end), (Some(s(300.0)), None));
    }

    #[test]
    fn an_earlier_part_is_shown_on_a_clock_of_its_own() {
        let mut broadcast = whole();
        broadcast.earlier = Some(Anchor {
            player: s(10.0),
            broadcast: s(590.0),
        });
        let playback = playing(20.5, 10.0, 40.0);
        assert_eq!(broadcast.shown(&playback), Some(s(600.5)));
        assert_eq!(
            broadcast.kept(&playback),
            TimeRange::new(s(590.0), s(620.0)).ok()
        );
        assert_eq!(broadcast.reach(&playback).unwrap().1, s(10_790.0));
        // An end marked live, ahead of what is kept yet, stays.
        broadcast.end = Some(s(10_800.0));
        assert_eq!(broadcast.reach(&playback).unwrap().1, s(10_800.0));
        broadcast.end = None;
        broadcast.going_to = Some(s(30.0));
        assert_eq!(broadcast.shown(&playback), Some(s(30.0)));
        broadcast.mark_start(s(1.0));
        broadcast.back_to_live();
        assert_eq!((broadcast.earlier, broadcast.going_to), (None, None));
        assert_eq!(broadcast.start, Some(s(1.0)), "still in the broadcast");
    }

    #[test]
    fn without_a_broadcast_times_count_from_the_opening() {
        let mut broadcast = Broadcast::looking();
        let playback = playing(512.0, 500.0, 515.0);
        assert_eq!(broadcast.reach(&playback), None);
        broadcast.past = Past::SinceOpened;
        broadcast.played(&playback);
        assert_eq!(broadcast.reach(&playback), Some((Timecode::ZERO, s(15.0))));
        broadcast.mark_start(s(3.0));
        // The oldest footage was dropped: times don't shift.
        let later = playing(612.0, 505.0, 615.0);
        assert_eq!(broadcast.reach(&later), Some((s(5.0), s(115.0))));
        // Looking back at the start of the part doesn't end it there.
        let back = playing(506.0, 505.0, 615.0);
        assert_eq!(broadcast.range(&back).unwrap().end(), s(115.0));
        assert_eq!(broadcast.range(&later).unwrap().start(), s(5.0));
        broadcast.back_to_live();
        assert_eq!(broadcast.start, None, "gone with the footage");
    }
}
