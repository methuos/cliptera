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

/// A time as people type it: [`Timecode`]'s forms, with an Arabic keyboard's
/// digits too, and 75 minutes for an hour and a quarter.
pub fn typed(text: &str) -> Option<Timecode> {
    let plain: String = text.chars().map(|c| time_char(c).unwrap_or(c)).collect();
    match plain.parse() {
        Ok(time) => Some(time),
        Err(TimecodeError::FieldOverflow { .. }) => {
            let (before, seconds) = plain.rsplit_once(':')?;
            let minutes = before.split(':').try_fold(0u64, |sum, part| {
                sum.checked_mul(60)?.checked_add(part.trim().parse().ok()?)
            })?;
            let seconds: Timecode = seconds.parse().ok()?;
            let micros = minutes.checked_mul(MICROS_PER_MINUTE)?;
            Some(Timecode::from_micros(
                micros.checked_add(seconds.as_micros())?,
            ))
        }
        Err(_) => None,
    }
}

/// What `c` is in a time: a digit, the colon or the point.
fn time_char(c: char) -> Option<char> {
    match c {
        '0'..='9' | ':' | '.' => Some(c),
        '\u{660}'..='\u{669}' => Some(char::from(b'0' + (c as u32 - 0x660) as u8)),
        ',' | '\u{66B}' => Some('.'),
        _ => None,
    }
}

fn digit(c: char) -> Option<char> {
    time_char(c).filter(char::is_ascii_digit)
}

/// What a key does in a field for a time, where only digits can be typed: the
/// colons and the point are always there, and digits go between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeKey {
    Digit(char),
    Back,
    Forward,
}

impl TimeKey {
    fn of(key: &str) -> Option<Self> {
        let mut chars = key.chars();
        match (chars.next()?, chars.next()) {
            ('\u{8}', None) => Some(Self::Back),
            ('\u{7f}', None) => Some(Self::Forward),
            (c, None) => digit(c).map(Self::Digit),
            _ => None,
        }
    }
}

/// Whether `key` changes a field for a time.
pub fn writes(key: &str) -> bool {
    TimeKey::of(key).is_some()
}

/// Whether `key` writes something that isn't a digit. Keys that write nothing
/// (Enter, the arrows) are not refused.
pub fn refused(key: &str) -> bool {
    key.chars().any(|c| {
        let writes = !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c);
        writes && digit(c).is_none()
    })
}

/// `00:00:00.000`, with as many digits for the hours as `like` has.
fn blank(like: &str) -> String {
    let hours = like.find(':').unwrap_or(2).max(2);
    format!("{}:00:00.000", "0".repeat(hours))
}

/// `key` pressed in a field for a time with `text`, of which `selected` is
/// selected or where the cursor is: what the field has then, and where the
/// cursor is. `like` is the longest time there is.
pub fn pressed(
    text: &str,
    like: &str,
    selected: std::ops::Range<usize>,
    key: &str,
) -> (String, usize) {
    let Some(key) = TimeKey::of(key) else {
        return (text.to_owned(), selected.end);
    };
    let blank = blank(like);
    let all = selected.start == 0 && selected.end >= text.len();
    if all && !matches!(key, TimeKey::Digit(_)) {
        return (String::new(), 0);
    }
    // A shorter time has fewer digits for its hours.
    let before = blank.len().saturating_sub(text.len());
    let known = !text.is_empty() && blank[before.min(blank.len())..].len() == text.len();
    let (mut now, from, to) = match known && !all {
        true => (
            format!("{}{text}", &blank[..before]).into_bytes(),
            before + selected.start,
            before + selected.end,
        ),
        false => (blank.clone().into_bytes(), 0, 0),
    };
    let last = now.len();
    let (from, to) = (from.min(last), to.min(last));
    let zero = |now: &mut Vec<u8>, at: usize| {
        if now[at].is_ascii_digit() {
            now[at] = b'0';
        }
    };
    (from..to).for_each(|at| zero(&mut now, at));
    let next = |now: &[u8], at: usize| (at..last).find(|at| now[*at].is_ascii_digit());
    // Past the colon or the point that comes after it.
    let after = |now: &[u8], at: usize| next(now, at + 1).unwrap_or(last);
    let cursor = match key {
        TimeKey::Digit(digit) => match next(&now, from) {
            Some(at) => {
                now[at] = digit as u8;
                after(&now, at)
            }
            None => last,
        },
        _ if to > from => from,
        TimeKey::Back => match (0..from).rev().find(|at| now[*at].is_ascii_digit()) {
            Some(at) => {
                now[at] = b'0';
                at
            }
            None => 0,
        },
        TimeKey::Forward => match next(&now, from) {
            Some(at) => {
                now[at] = b'0';
                after(&now, at)
            }
            None => last,
        },
    };
    (String::from_utf8(now).unwrap_or(blank), cursor)
}

/// What was pasted or cut, as a field for a time shows it.
pub fn pasted(text: &str, like: &str) -> String {
    let plain: String = text.chars().filter_map(time_char).collect();
    if !plain.contains(|c: char| c.is_ascii_digit()) {
        return String::new();
    }
    let mut blank = blank(like);
    if let Some(time) = typed(&plain) {
        let time = time.to_hms_millis();
        let before = blank.len().saturating_sub(time.len());
        return format!("{}{time}", &blank[..before]);
    }
    let mut cursor = 0;
    for digit in plain.chars().filter(char::is_ascii_digit) {
        let mut key = [0; 4];
        let selected = cursor..cursor;
        (blank, cursor) = pressed(&blank, like, selected, digit.encode_utf8(&mut key));
    }
    blank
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
    fn times_are_read_as_they_are_typed() {
        let ms = |text: &str| typed(text).map(|t| t.as_micros() / 1000);
        assert_eq!(ms(" 1:02:03.250 "), Some(3_723_250));
        assert_eq!(ms("2:03,5"), Some(123_500));
        assert_eq!(ms("١:٠٢٫٥"), Some(62_500));
        assert_eq!(ms("75"), Some(75_000));
        assert_eq!(ms("1:75"), Some(135_000));
        for wrong in ["", "soon", "1:", "-3", "1:2:3:4"] {
            assert_eq!(typed(wrong), None, "{wrong}");
        }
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

    #[test]
    fn a_time_field_takes_only_digits() {
        for key in ["a", " ", "-", ":", ".", ",", "\u{647}", "é"] {
            assert!(refused(key) && !writes(key), "{key:?}");
        }
        for key in ["7", "\u{665}", "\u{8}", "\u{7f}"] {
            assert!(writes(key) && !refused(key), "{key:?}");
        }
        // Enter and an arrow key.
        for key in ["\n", "\u{F702}", ""] {
            assert!(!writes(key) && !refused(key), "{key:?}");
        }
    }

    #[test]
    fn digits_go_between_the_colons_and_the_point() {
        let typing = |text: &str, like: &str, cursor: usize, keys: &str| {
            keys.chars()
                .fold((text.to_owned(), cursor), |(text, cursor), key| {
                    pressed(&text, like, cursor..cursor, &key.to_string())
                })
        };
        let short = "02:10:00.000";
        let is = |got: (String, usize), text: &str, cursor: usize| {
            assert_eq!((got.0.as_str(), got.1), (text, cursor));
        };
        is(typing("", short, 0, "0"), "00:00:00.000", 1);
        is(typing("", short, 0, "010203250"), "01:02:03.250", 12);
        is(typing("", short, 0, "\u{661}\u{662}3"), "12:30:00.000", 4);
        // There is no more room.
        is(typing("01:02:03.250", short, 12, "9"), "01:02:03.250", 12);
        // In the middle, over what is there, past a colon.
        is(typing("01:02:03.250", short, 2, "45"), "01:45:03.250", 6);
        is(typing("01:02:03.250", short, 6, "\u{8}"), "01:00:03.250", 4);
        is(
            typing("01:02:03.250", short, 4, "\u{7f}"),
            "01:00:03.250",
            6,
        );
        is(typing("01:02:03.250", short, 0, "\u{8}"), "01:02:03.250", 0);
        // A stream that has gone on for days.
        let long = "168:12:04.000";
        is(typing("", long, 0, "1671"), "167:10:00.000", 5);
        is(typing("01:02:03.250", long, 0, "5"), "051:02:03.250", 2);

        // Selected, it goes first.
        let select = |range, key| pressed("01:02:03.250", short, range, key);
        is(select(0..12, "5"), "50:00:00.000", 1);
        is(select(0..12, "\u{8}"), "", 0);
        is(select(3..8, "4"), "01:40:00.250", 4);
        is(select(3..8, "\u{7f}"), "01:00:00.250", 3);
        is(select(0..0, "\n"), "01:02:03.250", 0);
    }

    #[test]
    fn what_is_pasted_becomes_a_time() {
        let like = "02:10:00.000";
        for (text, want) in [
            ("1:02:03.25", "01:02:03.250"),
            ("at 1:30!", "00:01:30.000"),
            ("\u{661}:\u{660}\u{662},5", "00:01:02.500"),
            ("01:02:03.250", "01:02:03.250"),
            ("01::03.250", "01:03:25.000"),
            ("now", ""),
            (":.", ""),
        ] {
            assert_eq!(pasted(text, like), want, "{text}");
        }
        let carried = |text: &str| typed(text).unwrap().to_hms_millis();
        assert_eq!(carried("00:75:80.500"), "01:16:20.500");
    }
}
