//! Clip: a validated selection of a source file plus its output target.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::media::Media;
use super::time::{RangeError, TimeRange, Timecode};

/// How a clip is produced by FFmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    /// Copies streams without re-encoding. Very fast and lossless, but cut
    /// points snap to keyframes.
    StreamCopy,
    /// Re-encodes the clip so cut points are frame-accurate. Slower.
    Accurate,
    /// Always exact: a copy if the cut points land on keyframes, otherwise
    /// encoded.
    #[default]
    Auto,
}

impl RenderMode {
    pub fn label(self) -> &'static str {
        match self {
            RenderMode::StreamCopy => "Fast copy",
            RenderMode::Accurate => "Accurate",
            RenderMode::Auto => "Auto",
        }
    }
}

/// A clip definition: which part of which file, written where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    pub source: PathBuf,
    pub range: TimeRange,
    pub output: PathBuf,
}

impl Clip {
    /// Creates a clip, checking that the range lies inside the media. Media
    /// whose duration is unknown cannot be clipped.
    pub fn new(
        media: &Media,
        start: Timecode,
        end: Timecode,
        output: PathBuf,
    ) -> Result<Self, RangeError> {
        Ok(Self {
            source: media.path.clone(),
            range: TimeRange::within(
                start,
                end,
                media.duration.ok_or(RangeError::UnknownDuration)?,
            )?,
            output,
        })
    }
}

/// Container extensions accepted for an output file name.
pub const OUTPUT_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "webm"];

/// Most drives allow 255 bytes, which is far fewer letters of some scripts.
/// The rest is for an extension and a number added to it.
const MAX_OUTPUT_NAME_BYTES: usize = 240;

/// Why a name can't be used, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OutputNameError {
    #[error("The name can't contain \"{0}\"")]
    InvalidCharacter(char),
    #[error("\"{0}\" isn't a usable file name")]
    Reserved(String),
    #[error("The name is too long")]
    TooLong,
    #[error("Unsupported extension \".{0}\" (use mp4, mkv, mov or webm)")]
    UnsupportedExtension(String),
}

/// Checks a user-typed output file name. The name is a plain file name (no
/// folders), since the folder comes from the Output Location setting. An
/// empty name is allowed and means "use the suggested name".
pub fn validate_output_name(name: &str) -> Result<(), OutputNameError> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(());
    }
    if name.len() > MAX_OUTPUT_NAME_BYTES {
        return Err(OutputNameError::TooLong);
    }
    if let Some(bad) = name.chars().find(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        return Err(OutputNameError::InvalidCharacter(bad));
    }
    if matches!(name, "." | "..") || name.ends_with('.') || is_device(name) {
        return Err(OutputNameError::Reserved(name.to_owned()));
    }
    if let Some((_, ext)) = name.rsplit_once('.') {
        let known = OUTPUT_EXTENSIONS
            .iter()
            .any(|e| e.eq_ignore_ascii_case(ext));
        // A dot inside a name ("episode.2") is fine; only reject things that
        // look like a media extension Cliptera can't write.
        if !known && is_media_extension(ext) {
            return Err(OutputNameError::UnsupportedExtension(ext.to_owned()));
        }
    }
    Ok(())
}

/// Whether Windows takes `name` for one of its devices, whatever extension it
/// has: `con.mp4` can be neither made nor copied there.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_lowercase();
    match stem.strip_prefix("com").or(stem.strip_prefix("lpt")) {
        Some(port) => matches!(port.as_bytes(), [b'1'..=b'9']),
        None => matches!(stem.as_str(), "con" | "prn" | "aux" | "nul"),
    }
}

/// `name` with an extension FFmpeg can write. A dot inside a name, as in
/// "episode.2", is not one.
pub fn with_output_extension(name: &str) -> String {
    let known = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && OUTPUT_EXTENSIONS
                .iter()
                .any(|e| e.eq_ignore_ascii_case(ext))
    });
    if known {
        name.to_owned()
    } else {
        format!("{name}.mp4")
    }
}

/// `text` as part of a file name every drive accepts.
pub fn safe_file_stem(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let bad = matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        if c.is_whitespace() || c.is_control() {
            out.push(' ');
        } else if !bad {
            out.push(c);
        } else if !out.ends_with(['_', ' ']) {
            out.push('_');
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = within_bytes(&out, MAX_STEM_BYTES);
    out.trim_matches(['.', ' ', '_']).to_owned()
}

/// Leaves room for suffixes within the 255 bytes most drives allow.
const MAX_STEM_BYTES: usize = 160;

fn within_bytes(text: &str, most: usize) -> &str {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn is_media_extension(ext: &str) -> bool {
    const OTHER_MEDIA: &[&str] = &[
        "avi", "wmv", "flv", "ts", "mts", "m2ts", "mpg", "mpeg", "3gp", "ogv", "mp3", "m4a", "aac",
        "wav", "flac", "ogg", "opus", "gif",
    ];
    OTHER_MEDIA.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

/// Suggests an output file name from a source title: unsafe characters
/// become `_`, runs are collapsed, and `_clip.mp4` is appended.
pub fn suggest_output_name(title: &str) -> String {
    let stem = title
        .rsplit_once('.')
        .filter(|(_, ext)| ext.len() <= 4 && !ext.contains(' '))
        .map_or(title, |(stem, _)| stem);
    let mut out = String::new();
    for c in stem.chars() {
        let safe = c.is_alphanumeric() || matches!(c, '-' | '_');
        if safe {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed: String = out.trim_matches('_').chars().take(80).collect();
    let trimmed = within_bytes(&trimmed, MAX_STEM_BYTES);
    let stem = if trimmed.is_empty() {
        "clip".to_owned()
    } else {
        format!("{trimmed}_clip")
    };
    format!("{stem}.mp4")
}

/// How much to clip, as typed: minutes (`1`, `2.5`), or with a unit (`90s`,
/// `2m`, `1h`), or as a clock (`1:30`, `1:02:30`). `None` for anything else.
pub fn clip_length(text: &str) -> Option<Timecode> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let number = |text: &str| {
        text.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
    };
    let seconds = if text.contains(':') {
        let parts = text.split(':').map(number).collect::<Option<Vec<_>>>()?;
        match parts[..] {
            [m, s] if s < 60.0 => m * 60.0 + s,
            [h, m, s] if m < 60.0 && s < 60.0 => h * 3600.0 + m * 60.0 + s,
            _ => return None,
        }
    } else {
        let units = [
            ("seconds", 1.0),
            ("second", 1.0),
            ("secs", 1.0),
            ("sec", 1.0),
            ("s", 1.0),
            ("minutes", 60.0),
            ("minute", 60.0),
            ("mins", 60.0),
            ("min", 60.0),
            ("m", 60.0),
            ("hours", 3600.0),
            ("hour", 3600.0),
            ("h", 3600.0),
        ];
        let (amount, unit) = units
            .iter()
            .find_map(|(name, unit)| text.strip_suffix(name).map(|amount| (amount, *unit)))
            .unwrap_or((text.as_str(), 60.0));
        number(amount)? * unit
    };
    (seconds > 0.0 && seconds <= 24.0 * 3600.0)
        .then(|| Timecode::from_micros((seconds * 1_000_000.0).round() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_length_is_typed_in_minutes_or_with_a_unit() {
        let seconds = |text: &str| clip_length(text).map(|t| t.as_micros() as f64 / 1e6);
        assert_eq!(seconds("1"), Some(60.0));
        assert_eq!(seconds(" 2.5 "), Some(150.0));
        assert_eq!(seconds("0,5"), Some(30.0));
        assert_eq!(seconds("90s"), Some(90.0));
        assert_eq!(seconds("90 sec"), Some(90.0));
        assert_eq!(seconds("3m"), Some(180.0));
        assert_eq!(seconds("10 min"), Some(600.0));
        assert_eq!(seconds("1h"), Some(3600.0));
        assert_eq!(seconds("1:30"), Some(90.0));
        assert_eq!(seconds("1:02:03"), Some(3723.0));
        for wrong in ["", "0", "-1", "abc", "1:75", "1:2:3:4", "nan", "25h", "1x"] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
    }
    use crate::domain::media::tests::bare_media;

    fn media(duration_ms: u64) -> Media {
        bare_media("in.mp4", duration_ms)
    }

    #[test]
    fn clip_validates_against_media() {
        let m = media(10_000);
        let clip = Clip::new(
            &m,
            Timecode::from_millis(1_000),
            Timecode::from_millis(4_000),
            PathBuf::from("out.mp4"),
        )
        .unwrap();
        assert_eq!(clip.range.duration(), Timecode::from_millis(3_000));
        assert!(Clip::new(
            &m,
            Timecode::from_millis(1_000),
            Timecode::from_millis(11_000),
            PathBuf::from("out.mp4")
        )
        .is_err());
    }

    #[test]
    fn clip_requires_known_duration() {
        let mut m = media(10_000);
        m.duration = None;
        assert_eq!(
            Clip::new(
                &m,
                Timecode::ZERO,
                Timecode::from_millis(1_000),
                PathBuf::from("out.mp4")
            ),
            Err(RangeError::UnknownDuration)
        );
    }

    #[test]
    fn names_with_dots_still_get_an_extension() {
        for (typed, saved) in [
            ("episode.2", "episode.2.mp4"),
            ("v1.2 final", "v1.2 final.mp4"),
            ("clip", "clip.mp4"),
            ("clip.MKV", "clip.MKV"),
            (".mp4", ".mp4.mp4"),
        ] {
            assert_eq!(with_output_extension(typed), saved);
        }
    }

    #[test]
    fn titles_become_names_every_drive_accepts() {
        assert_eq!(
            safe_file_stem("Ranked: day 3/7 | !discord?"),
            "Ranked_ day 3_7 !discord"
        );
        assert_eq!(safe_file_stem("  البث\n لن يغلق  "), "البث لن يغلق");
        assert_eq!(safe_file_stem("../..."), "");
        // Most drives allow 255 bytes, which is far fewer letters of some
        // scripts.
        for long in ["x", "ي", "漢", "🎮"] {
            assert!(safe_file_stem(&long.repeat(300)).len() <= MAX_STEM_BYTES);
            assert!(suggest_output_name(&long.repeat(300)).len() <= MAX_STEM_BYTES + 9);
        }
    }

    #[test]
    fn output_names_are_validated() {
        assert_eq!(validate_output_name(""), Ok(()));
        assert_eq!(validate_output_name("my_clip.mp4"), Ok(()));
        assert_eq!(validate_output_name("Episode 2.part 1"), Ok(()));
        assert_eq!(validate_output_name("clip.MKV"), Ok(()));
        assert_eq!(
            validate_output_name("../secret.mp4"),
            Err(OutputNameError::InvalidCharacter('/'))
        );
        assert_eq!(
            validate_output_name("a:b.mp4"),
            Err(OutputNameError::InvalidCharacter(':'))
        );
        assert_eq!(
            validate_output_name(".."),
            Err(OutputNameError::Reserved("..".into()))
        );
        assert_eq!(
            validate_output_name("clip.avi"),
            Err(OutputNameError::UnsupportedExtension("avi".into()))
        );
        for long in ["x".repeat(241), "ي".repeat(121)] {
            assert_eq!(validate_output_name(&long), Err(OutputNameError::TooLong));
        }
        assert_eq!(validate_output_name(&"ي".repeat(120)), Ok(()));
        // What Windows keeps for its devices.
        for device in ["con", "NUL.mp4", "Com1.mkv", "lpt9.a.mp4", "aux .mp4"] {
            assert_eq!(
                validate_output_name(device),
                Err(OutputNameError::Reserved(device.into()))
            );
        }
        for name in ["console.mp4", "com.mp4", "com10", "auxiliary", "my con.mp4"] {
            assert_eq!(validate_output_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn output_names_are_suggested_from_titles() {
        assert_eq!(suggest_output_name("recording.mkv"), "recording_clip.mp4");
        assert_eq!(
            suggest_output_name("Best Moments: Day 1 (Part 2)"),
            "Best_Moments_Day_1_Part_2_clip.mp4"
        );
        assert_eq!(suggest_output_name("???"), "clip.mp4");
        assert_eq!(validate_output_name(&suggest_output_name("a/b\\c")), Ok(()));
    }

    #[test]
    fn render_mode_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&RenderMode::StreamCopy).unwrap(),
            "\"stream_copy\""
        );
        assert_eq!(
            serde_json::from_str::<RenderMode>("\"accurate\"").unwrap(),
            RenderMode::Accurate
        );
        assert_eq!(
            serde_json::to_string(&RenderMode::Auto).unwrap(),
            "\"auto\""
        );
    }
}
