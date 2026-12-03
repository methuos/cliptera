//! Time primitives: [`Timecode`] (a point in a media timeline) and
//! [`TimeRange`] (a validated `[start, end)` span).
//!
//! Timecodes are stored as whole microseconds, which matches the precision
//! ffprobe reports and is fine-grained enough for frame-accurate cutting at
//! any realistic frame rate.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MICROS_PER_MILLI: u64 = 1_000;
const MICROS_PER_SECOND: u64 = 1_000_000;
const MICROS_PER_MINUTE: u64 = 60 * MICROS_PER_SECOND;
const MICROS_PER_HOUR: u64 = 60 * MICROS_PER_MINUTE;

/// A non-negative position in a media timeline, with microsecond precision.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Timecode {
    micros: u64,
}

impl Timecode {
    pub const ZERO: Timecode = Timecode { micros: 0 };

    pub const fn from_micros(micros: u64) -> Self {
        Self { micros }
    }

    pub const fn from_millis(millis: u64) -> Self {
        Self {
            micros: millis * MICROS_PER_MILLI,
        }
    }

    /// Builds a timecode from fractional seconds, as reported by ffprobe.
    /// Rejects negative, NaN, and infinite values.
    pub fn from_secs_f64(seconds: f64) -> Result<Self, TimecodeError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(TimecodeError::OutOfRange);
        }
        let micros = (seconds * MICROS_PER_SECOND as f64).round();
        if micros > u64::MAX as f64 {
            return Err(TimecodeError::OutOfRange);
        }
        Ok(Self {
            micros: micros as u64,
        })
    }

    pub const fn as_micros(self) -> u64 {
        self.micros
    }

    pub fn as_secs_f64(self) -> f64 {
        self.micros as f64 / MICROS_PER_SECOND as f64
    }

    /// Returns `self - earlier`, or `None` if `earlier` is later than `self`.
    pub fn checked_sub(self, earlier: Timecode) -> Option<Timecode> {
        self.micros
            .checked_sub(earlier.micros)
            .map(Self::from_micros)
    }

    /// Formats as `HH:MM:SS.mmm`, the canonical display and input format.
    pub fn to_hms_millis(self) -> String {
        let hours = self.micros / MICROS_PER_HOUR;
        let minutes = (self.micros % MICROS_PER_HOUR) / MICROS_PER_MINUTE;
        let seconds = (self.micros % MICROS_PER_MINUTE) / MICROS_PER_SECOND;
        let millis = (self.micros % MICROS_PER_SECOND) / MICROS_PER_MILLI;
        format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
    }
}

impl fmt::Display for Timecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hms_millis())
    }
}

/// Errors produced when parsing or constructing a [`Timecode`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimecodeError {
    #[error("timecode is empty")]
    Empty,
    #[error("timecode `{0}` is not in HH:MM:SS.fff, MM:SS.fff or SS.fff form")]
    Malformed(String),
    #[error("{field} value {value} must be below 60")]
    FieldOverflow { field: &'static str, value: u64 },
    #[error("timecode is out of range")]
    OutOfRange,
}

impl Timecode {
    /// Strict parser for the Clip Start / Clip End fields. Accepts
    /// `HH:MM:SS[.mmm]` and `MM:SS[.mmm]`: digits only, fixed `:` and `.`
    /// separators, minutes and seconds below 60 and one to three millisecond
    /// digits. Signs, letters, spaces inside the value, bare numbers and
    /// sub-millisecond digits are rejected.
    pub fn parse_clip_field(input: &str) -> Result<Timecode, TimecodeError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(TimecodeError::Empty);
        }
        let malformed = || TimecodeError::Malformed(input.to_owned());
        if !input
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b':' || b == b'.')
        {
            return Err(malformed());
        }
        let (whole, _millis) = match input.split_once('.') {
            Some((whole, millis)) => {
                if millis.is_empty() || millis.len() > 3 || millis.contains(['.', ':']) {
                    return Err(malformed());
                }
                (whole, Some(millis))
            }
            None => (input, None),
        };
        let parts: Vec<&str> = whole.split(':').collect();
        if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) {
            return Err(malformed());
        }
        // Minutes and seconds are two-digit fields; hours may be longer.
        if parts[1..].iter().any(|p| p.len() != 2) || parts[0].len() > 3 {
            return Err(malformed());
        }
        if parts.len() == 2 {
            let minutes: u64 = parts[0].parse().map_err(|_| malformed())?;
            if minutes >= 60 {
                return Err(TimecodeError::FieldOverflow {
                    field: "minutes",
                    value: minutes,
                });
            }
        }
        input.parse()
    }
}

impl FromStr for Timecode {
    type Err = TimecodeError;

    /// Accepts `SS[.f]`, `MM:SS[.f]` and `HH:MM:SS[.f]` with up to six
    /// fractional digits. Surrounding whitespace is ignored. The leading
    /// field may exceed 59 (e.g. `90` or `90:00` are valid).
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.trim();
        if input.is_empty() {
            return Err(TimecodeError::Empty);
        }
        let malformed = || TimecodeError::Malformed(input.to_owned());

        let (whole, fraction) = match input.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (input, None),
        };

        let parts: Vec<&str> = whole.split(':').collect();
        if parts.len() > 3 {
            return Err(malformed());
        }
        let mut numbers = Vec::with_capacity(parts.len());
        for part in &parts {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(malformed());
            }
            numbers.push(part.parse::<u64>().map_err(|_| TimecodeError::OutOfRange)?);
        }

        let (hours, minutes, seconds) = match numbers.as_slice() {
            [s] => (0, 0, *s),
            [m, s] => (0, *m, *s),
            [h, m, s] => (*h, *m, *s),
            _ => return Err(malformed()),
        };
        if numbers.len() >= 2 && seconds >= 60 {
            return Err(TimecodeError::FieldOverflow {
                field: "seconds",
                value: seconds,
            });
        }
        if numbers.len() == 3 && minutes >= 60 {
            return Err(TimecodeError::FieldOverflow {
                field: "minutes",
                value: minutes,
            });
        }

        let fraction_micros = match fraction {
            None => 0,
            Some(f) if f.is_empty() || f.len() > 6 || !f.bytes().all(|b| b.is_ascii_digit()) => {
                return Err(malformed())
            }
            Some(f) => {
                let digits: u64 = f.parse().map_err(|_| malformed())?;
                digits * 10u64.pow(6 - f.len() as u32)
            }
        };

        hours
            .checked_mul(MICROS_PER_HOUR)
            .and_then(|h| {
                minutes
                    .checked_mul(MICROS_PER_MINUTE)
                    .and_then(|m| h.checked_add(m))
            })
            .and_then(|hm| {
                seconds
                    .checked_mul(MICROS_PER_SECOND)
                    .and_then(|s| hm.checked_add(s))
            })
            .and_then(|total| total.checked_add(fraction_micros))
            .map(Timecode::from_micros)
            .ok_or(TimecodeError::OutOfRange)
    }
}

/// A validated, non-empty `[start, end)` span of a media timeline.
///
/// The invariant `start < end` is enforced at construction, so any
/// `TimeRange` value is always usable as a clip range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawTimeRange", into = "RawTimeRange")]
pub struct TimeRange {
    start: Timecode,
    end: Timecode,
}

/// Errors produced when a [`TimeRange`] would be invalid.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RangeError {
    #[error("end ({end}) must be after start ({start})")]
    EndNotAfterStart { start: Timecode, end: Timecode },
    #[error("the media duration is unknown")]
    UnknownDuration,
    #[error("end ({end}) exceeds the media duration ({duration})")]
    ExceedsDuration { end: Timecode, duration: Timecode },
}

impl TimeRange {
    pub fn new(start: Timecode, end: Timecode) -> Result<Self, RangeError> {
        if end <= start {
            return Err(RangeError::EndNotAfterStart { start, end });
        }
        Ok(Self { start, end })
    }

    /// Builds a range and additionally checks it fits inside a media file of
    /// the given duration.
    pub fn within(start: Timecode, end: Timecode, duration: Timecode) -> Result<Self, RangeError> {
        let range = Self::new(start, end)?;
        range.ensure_within(duration)?;
        Ok(range)
    }

    pub fn ensure_within(&self, duration: Timecode) -> Result<(), RangeError> {
        if self.end > duration {
            return Err(RangeError::ExceedsDuration {
                end: self.end,
                duration,
            });
        }
        Ok(())
    }

    pub fn start(&self) -> Timecode {
        self.start
    }

    pub fn end(&self) -> Timecode {
        self.end
    }

    pub fn duration(&self) -> Timecode {
        Timecode::from_micros(self.end.as_micros() - self.start.as_micros())
    }

    pub fn contains(&self, t: Timecode) -> bool {
        self.start <= t && t < self.end
    }
}

#[derive(Serialize, Deserialize)]
struct RawTimeRange {
    start: Timecode,
    end: Timecode,
}

impl TryFrom<RawTimeRange> for TimeRange {
    type Error = RangeError;

    fn try_from(raw: RawTimeRange) -> Result<Self, Self::Error> {
        TimeRange::new(raw.start, raw.end)
    }
}

impl From<TimeRange> for RawTimeRange {
    fn from(range: TimeRange) -> Self {
        Self {
            start: range.start,
            end: range.end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tc(s: &str) -> Timecode {
        s.parse().unwrap()
    }

    #[test]
    fn parses_supported_forms() {
        assert_eq!(tc("5"), Timecode::from_millis(5_000));
        assert_eq!(tc("5.25"), Timecode::from_millis(5_250));
        assert_eq!(tc("01:05"), Timecode::from_millis(65_000));
        assert_eq!(tc("1:02:03.004"), Timecode::from_millis(3_723_004));
        assert_eq!(tc("  00:00:00.000001 "), Timecode::from_micros(1));
        assert_eq!(tc("90"), Timecode::from_millis(90_000));
        assert_eq!(tc("90:00"), Timecode::from_millis(5_400_000));
    }

    #[test]
    fn clip_fields_accept_only_fixed_time_formats() {
        let ok = |s: &str| Timecode::parse_clip_field(s).unwrap();
        assert_eq!(ok("00:01:02.345"), Timecode::from_millis(62_345));
        assert_eq!(ok("01:02.3"), Timecode::from_millis(62_300));
        assert_eq!(ok("1:00:00"), Timecode::from_millis(3_600_000));
        assert_eq!(ok(" 00:00:05.000 "), Timecode::from_millis(5_000));
        for bad in [
            "",
            "abc",
            "5",
            "5.25",
            "-00:00:01.000",
            "+00:01.000",
            "00:00:01.0000",
            "00:1:02",
            "00:61:00",
            "60:00",
            "00:00:60.000",
            "00::01",
            "00:00:01.",
            "1e3",
            "00:00:01,5",
            "00:00:01.5.2",
            "0x10:00",
            "00 :01:02",
            "000:0000:01",
        ] {
            assert!(
                Timecode::parse_clip_field(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!("".parse::<Timecode>(), Err(TimecodeError::Empty));
        for bad in [
            "abc",
            "1:2:3:4",
            "1::2",
            "-1",
            "1.",
            ".5",
            "1.1234567",
            "1:2.3.4",
            "+5",
        ] {
            assert!(
                matches!(bad.parse::<Timecode>(), Err(TimecodeError::Malformed(_))),
                "{bad} should be malformed"
            );
        }
        assert!(matches!(
            "00:60".parse::<Timecode>(),
            Err(TimecodeError::FieldOverflow {
                field: "seconds",
                ..
            })
        ));
        assert!(matches!(
            "00:60:00".parse::<Timecode>(),
            Err(TimecodeError::FieldOverflow {
                field: "minutes",
                ..
            })
        ));
        assert_eq!(
            "99999999999999999999".parse::<Timecode>(),
            Err(TimecodeError::OutOfRange)
        );
    }

    #[test]
    fn display_round_trips() {
        let t = Timecode::from_millis(3_723_004);
        assert_eq!(t.to_string(), "01:02:03.004");
        assert_eq!(t.to_string().parse::<Timecode>().unwrap(), t);
    }

    #[test]
    fn from_secs_f64_validates() {
        assert_eq!(
            Timecode::from_secs_f64(1.5).unwrap(),
            Timecode::from_millis(1_500)
        );
        assert!(Timecode::from_secs_f64(-0.1).is_err());
        assert!(Timecode::from_secs_f64(f64::NAN).is_err());
        assert!(Timecode::from_secs_f64(f64::INFINITY).is_err());
    }

    #[test]
    fn range_requires_start_before_end() {
        let a = Timecode::from_millis(1_000);
        let b = Timecode::from_millis(2_000);
        let range = TimeRange::new(a, b).unwrap();
        assert_eq!(range.duration(), Timecode::from_millis(1_000));
        assert!(range.contains(a));
        assert!(!range.contains(b));
        assert!(matches!(
            TimeRange::new(b, a),
            Err(RangeError::EndNotAfterStart { .. })
        ));
        assert!(TimeRange::new(a, a).is_err());
    }

    #[test]
    fn range_must_fit_media_duration() {
        let duration = Timecode::from_millis(10_000);
        assert!(TimeRange::within(Timecode::ZERO, duration, duration).is_ok());
        assert!(matches!(
            TimeRange::within(Timecode::ZERO, Timecode::from_millis(10_001), duration),
            Err(RangeError::ExceedsDuration { .. })
        ));
    }

    #[test]
    fn range_deserialization_enforces_invariant() {
        let ok: TimeRange = serde_json::from_str(r#"{"start":0,"end":5}"#).unwrap();
        assert_eq!(ok.end(), Timecode::from_micros(5));
        assert!(serde_json::from_str::<TimeRange>(r#"{"start":5,"end":5}"#).is_err());
    }
}
