//! Bounded recovery for a live media clock that stops advancing.
use std::time::{Duration, Instant};

use crate::domain::Timecode;

const PATIENCE: Duration = Duration::from_secs(30);
const ATTEMPTS: u8 = 3;
/// Playing this long after a reconnect makes the next stall a new one.
const RECOVERED: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(super) struct LiveRecovery {
    observed: Option<(Timecode, Instant)>,
    playing_since: Option<Instant>,
    attempts: u8,
}

impl LiveRecovery {
    pub fn attempts(&self) -> u8 {
        self.attempts
    }

    /// Nothing more is tried.
    pub fn exhausted(&self) -> bool {
        self.attempts >= ATTEMPTS
    }

    pub fn poll(&mut self, now: Instant, position: Timecode, eligible: bool) -> bool {
        // User pauses, local/VOD playback and exports must never be interrupted.
        if !eligible {
            self.observed = None;
            self.playing_since = None;
            return false;
        }
        let Some((previous, since)) = self.observed else {
            self.observed = Some((position, now));
            return false;
        };
        if position != previous {
            self.observed = Some((position, now));
            let playing = *self.playing_since.get_or_insert(now);
            if now.duration_since(playing) >= RECOVERED {
                self.attempts = 0;
            }
            return false;
        }
        if now.duration_since(since) >= Duration::from_secs(5) {
            self.playing_since = None;
        }
        if now.duration_since(since) < PATIENCE || self.exhausted() {
            return false;
        }
        self.attempts += 1;
        self.observed = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_clock_reconnects_but_stops_after_three_attempts() {
        let mut recovery = LiveRecovery::default();
        let start = Instant::now();
        for attempt in 0..4 {
            let now = start + Duration::from_secs(attempt * 40);
            assert!(!recovery.poll(now, Timecode::ZERO, true));
            assert!(!recovery.poll(now + Duration::from_secs(29), Timecode::ZERO, true));
            assert_eq!(
                recovery.poll(now + Duration::from_secs(30), Timecode::ZERO, true),
                attempt < 3
            );
        }
        assert_eq!(recovery.attempts(), 3);
        assert!(recovery.exhausted());
    }

    #[test]
    fn a_stream_that_recovered_may_stall_again() {
        let mut recovery = LiveRecovery::default();
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut clock = 0;
        for round in 0..5 {
            let begin = clock;
            assert!(!recovery.poll(at(begin), Timecode::ZERO, true), "{round}");
            assert!(
                recovery.poll(at(begin + 30), Timecode::ZERO, true),
                "{round}"
            );
            // Plays for longer than a minute.
            for second in 31..=100 {
                let position = Timecode::from_millis(second * 1000);
                assert!(!recovery.poll(at(begin + second), position, true));
            }
            assert_eq!(recovery.attempts(), 0, "{round}");
            clock = begin + 200;
        }
    }

    #[test]
    fn progress_and_ineligible_playback_reset_stall_timer() {
        let mut recovery = LiveRecovery::default();
        let start = Instant::now();
        assert!(!recovery.poll(start, Timecode::ZERO, true));
        let next = Timecode::from_millis(1000);
        assert!(!recovery.poll(start + Duration::from_secs(29), next, true));
        assert!(!recovery.poll(start + Duration::from_secs(40), next, true));
        assert!(!recovery.poll(start + Duration::from_secs(80), next, false));
        assert!(!recovery.poll(start + Duration::from_secs(120), next, true));
        assert!(recovery.poll(start + Duration::from_secs(150), next, true));
    }
}
