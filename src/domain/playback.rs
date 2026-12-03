//! Playback: backend-agnostic description of the player's state.
//!
//! The playback backend (libmpv) reports state changes; the application
//! stores them here. Nothing in this module talks to a player.

use serde::{Deserialize, Serialize};

use super::time::{TimeRange, Timecode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStatus {
    /// No media loaded.
    #[default]
    Empty,
    Paused,
    Playing,
    /// Stopped at the end of the file.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Playback {
    pub status: PlaybackStatus,
    pub position: Timecode,
    pub duration: Option<Timecode>,
    /// Volume in `0.0..=1.0`.
    pub volume: f32,
    pub muted: bool,
    pub cache_ranges: Vec<TimeRange>,
}

impl Playback {
    pub fn new() -> Self {
        Self {
            volume: 1.0,
            ..Self::default()
        }
    }

    /// The continuous cached interval ending at the playhead: everything
    /// kept of a live stream since it began playing without a break.
    pub fn live_bounds(&self) -> Option<(Timecode, Timecode)> {
        let range = self
            .cache_ranges
            .iter()
            .find(|r| r.start() <= self.position && r.end() >= self.position)?;
        let (start, end) = (range.start(), self.position.min(range.end()));
        (end.as_micros().saturating_sub(start.as_micros()) > 10_000).then_some((start, end))
    }

    pub fn has_media(&self) -> bool {
        self.status != PlaybackStatus::Empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_bounds_never_invent_history_or_bridge_gaps() {
        let seconds = |n: u64| Timecode::from_millis(n * 1000);
        let mut playback = Playback::new();
        playback.position = seconds(90);
        assert_eq!(playback.live_bounds(), None);
        playback.cache_ranges = vec![
            TimeRange::new(seconds(0), seconds(60)).unwrap(),
            TimeRange::new(seconds(80), seconds(100)).unwrap(),
        ];
        assert_eq!(playback.live_bounds(), Some((seconds(80), seconds(90))));
        playback.position = seconds(70);
        assert_eq!(playback.live_bounds(), None);
        playback.cache_ranges.clear();
        assert_eq!(playback.live_bounds(), None);
        // However long it has played.
        playback.cache_ranges = vec![TimeRange::new(seconds(5), seconds(4000)).unwrap()];
        playback.position = seconds(3990);
        assert_eq!(playback.live_bounds(), Some((seconds(5), seconds(3990))));
    }
    #[test]
    fn new_playback_is_empty_at_full_volume() {
        let playback = Playback::new();
        assert!(!playback.has_media());
        assert_eq!(playback.position, Timecode::ZERO);
        assert_eq!(playback.volume, 1.0);
    }
}
