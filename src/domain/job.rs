//! Render identifiers and progress.
//!
//! Cliptera renders one clip at a time. The id only correlates asynchronous
//! FFmpeg events with the active render.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(u64);

impl JobId {
    pub(crate) const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Real FFmpeg render progress as a fraction in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Progress(f32);

impl Progress {
    /// Clamps into range; NaN becomes zero.
    pub fn new(fraction: f32) -> Self {
        if fraction.is_nan() {
            Self(0.0)
        } else {
            Self(fraction.clamp(0.0, 1.0))
        }
    }

    pub fn fraction(self) -> f32 {
        self.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::domain::clip::Clip;
    use crate::domain::time::{TimeRange, Timecode};

    pub(crate) fn sample_clip() -> Clip {
        Clip {
            source: PathBuf::from("in.mp4"),
            range: TimeRange::new(Timecode::ZERO, Timecode::from_millis(1_000)).unwrap(),
            output: PathBuf::from("out.mp4"),
        }
    }

    #[test]
    fn progress_is_clamped() {
        assert_eq!(Progress::new(1.5).fraction(), 1.0);
        assert_eq!(Progress::new(-1.0).fraction(), 0.0);
        assert_eq!(Progress::new(f32::NAN).fraction(), 0.0);
    }

    #[test]
    fn render_ids_are_stable() {
        let id = JobId::new(7);
        assert_eq!(id.get(), 7);
        assert_eq!(id.to_string(), "#7");
    }
}
