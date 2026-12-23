//! Media: what Cliptera knows about an opened source file.
//!
//! These types are populated by a [`crate::services::media::MediaProbe`]
//! implementation (ffprobe in production). They carry no knowledge of how
//! the information was obtained.
//!
//! Every value the inspector might not report is an `Option`; `None` means
//! "unavailable" and is never replaced by a guessed default.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::time::Timecode;

/// File extensions Cliptera offers in the open dialog and accepts on drop.
/// ffprobe decides what is actually readable; this list only filters out
/// obviously unrelated files (documents, images, archives).
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "ts", "mts", "m2ts", "mpg", "mpeg",
    "3gp", "ogv", "mxf", "vob", "f4v", "asf", "divx",
];

/// Sound files Edit accepts as music.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "wma", "aiff",
];

/// Pictures Edit puts on top of the video. GIFs move and repeat.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

pub fn has_image_extension(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

/// A GIF, which moves and repeats.
pub fn is_gif(path: &Path) -> bool {
    has_extension(path, &["gif"])
}

/// Whether `path` has one of the [`VIDEO_EXTENSIONS`] (case-insensitive).
pub fn has_video_extension(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub fn has_audio_extension(path: &Path) -> bool {
    has_extension(path, AUDIO_EXTENSIONS)
}

fn has_extension(path: &Path, known: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| known.iter().any(|known| known.eq_ignore_ascii_case(ext)))
}

/// An exact rational number, used for frame rates such as `30000/1001`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rational {
    pub numerator: u32,
    pub denominator: u32,
}

impl Rational {
    /// Returns `None` for a zero numerator or denominator (ffprobe reports
    /// `0/0` for unknown rates).
    pub fn new(numerator: u32, denominator: u32) -> Option<Self> {
        (numerator != 0 && denominator != 0).then_some(Self {
            numerator,
            denominator,
        })
    }

    /// Parses `"num/den"` as printed by ffprobe.
    pub fn parse(text: &str) -> Option<Self> {
        let (num, den) = text.trim().split_once('/')?;
        Self::new(num.parse().ok()?, den.parse().ok()?)
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// As FFmpeg reads it.
    pub fn ratio(self) -> String {
        format!("{}/{}", self.numerator, self.denominator)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoStream {
    pub index: u32,
    pub codec: Option<String>,
    pub codec_long_name: Option<String>,
    pub profile: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub pixel_format: Option<String>,
    pub frame_rate: Option<Rational>,
    pub bit_rate: Option<u64>,
}

impl VideoStream {
    pub fn resolution(&self) -> Option<(u32, u32)> {
        Some((self.width?, self.height?))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioStream {
    pub index: u32,
    pub codec: Option<String>,
    pub codec_long_name: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub channel_layout: Option<String>,
    pub bit_rate: Option<u64>,
}

/// Inspection result for a single media file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub path: PathBuf,
    pub duration: Option<Timecode>,
    /// Short container name(s), e.g. `mov,mp4,m4a,3gp,3g2,mj2`.
    pub format_name: Option<String>,
    /// Human-readable container name, e.g. `QuickTime / MOV`.
    pub format_long_name: Option<String>,
    pub size_bytes: Option<u64>,
    /// Overall bit rate in bits per second.
    pub bit_rate: Option<u64>,
    pub video: Vec<VideoStream>,
    pub audio: Vec<AudioStream>,
}

impl Media {
    pub fn file_name(&self) -> String {
        file_name_lossy(&self.path)
    }

    /// The stream Cliptera plays and clips by default.
    pub fn primary_video(&self) -> Option<&VideoStream> {
        self.video.first()
    }

    pub fn primary_audio(&self) -> Option<&AudioStream> {
        self.audio.first()
    }

    pub fn has_video(&self) -> bool {
        !self.video.is_empty()
    }

    pub fn has_audio(&self) -> bool {
        !self.audio.is_empty()
    }

    pub fn resolution(&self) -> Option<(u32, u32)> {
        self.primary_video()?.resolution()
    }

    pub fn video_codec(&self) -> Option<&str> {
        self.primary_video()?.codec.as_deref()
    }

    pub fn audio_codec(&self) -> Option<&str> {
        self.primary_audio()?.codec.as_deref()
    }

    pub fn frame_rate(&self) -> Option<Rational> {
        self.primary_video()?.frame_rate
    }
}

pub fn file_name_lossy(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A media value with only a path and duration; streams are empty.
    pub(crate) fn bare_media(path: &str, duration_ms: u64) -> Media {
        Media {
            path: PathBuf::from(path),
            duration: Some(Timecode::from_millis(duration_ms)),
            format_name: None,
            format_long_name: None,
            size_bytes: None,
            bit_rate: None,
            video: vec![],
            audio: vec![],
        }
    }

    /// `media` with a 16:9 picture, so many frames a second.
    pub(crate) fn with_picture(mut media: Media, rate: u32) -> Media {
        media.video.push(VideoStream {
            index: 0,
            codec: Some("h264".into()),
            codec_long_name: None,
            profile: None,
            width: Some(1920),
            height: Some(1080),
            pixel_format: Some("yuv420p".into()),
            frame_rate: Rational::new(rate, 1),
            bit_rate: None,
        });
        media
    }

    #[test]
    fn rational_rejects_zero_parts() {
        assert!(Rational::new(0, 0).is_none());
        assert!(Rational::new(25, 0).is_none());
        assert!(Rational::new(0, 1).is_none());
        let ntsc = Rational::new(30_000, 1_001).unwrap();
        assert!((ntsc.as_f64() - 29.97).abs() < 0.01);
    }

    #[test]
    fn rational_parses_ffprobe_notation() {
        assert_eq!(Rational::parse("25/1"), Rational::new(25, 1));
        assert_eq!(Rational::parse("30000/1001"), Rational::new(30_000, 1_001));
        assert_eq!(Rational::parse("0/0"), None);
        assert_eq!(Rational::parse("N/A"), None);
        assert_eq!(Rational::parse("25"), None);
    }

    #[test]
    fn media_accessors() {
        let mut media = bare_media("/videos/holiday.mp4", 60_000);
        assert_eq!(media.file_name(), "holiday.mp4");
        assert!(!media.has_video());
        assert!(!media.has_audio());
        assert_eq!(media.resolution(), None);

        media.video.push(VideoStream {
            index: 0,
            codec: Some("h264".into()),
            codec_long_name: None,
            profile: None,
            width: Some(1920),
            height: Some(1080),
            pixel_format: Some("yuv420p".into()),
            frame_rate: Rational::new(25, 1),
            bit_rate: None,
        });
        assert!(media.has_video());
        assert_eq!(media.resolution(), Some((1920, 1080)));
        assert_eq!(media.video_codec(), Some("h264"));
        assert_eq!(media.audio_codec(), None);
    }

    #[test]
    fn resolution_requires_both_dimensions() {
        let stream = VideoStream {
            index: 0,
            codec: None,
            codec_long_name: None,
            profile: None,
            width: Some(640),
            height: None,
            pixel_format: None,
            frame_rate: None,
            bit_rate: None,
        };
        assert_eq!(stream.resolution(), None);
    }

    #[test]
    fn video_extensions_are_case_insensitive() {
        assert!(has_video_extension(Path::new("/a/b.MKV")));
        assert!(has_video_extension(Path::new("clip.mp4")));
        assert!(!has_video_extension(Path::new("notes.txt")));
        assert!(!has_video_extension(Path::new("no_extension")));
    }
}
