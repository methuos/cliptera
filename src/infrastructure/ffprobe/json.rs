//! Parsing of `ffprobe -print_format json -show_format -show_streams
//! -show_error` output into [`Media`].
//!
//! ffprobe prints most numbers as strings (`"duration": "12.345000"`) and
//! uses `"N/A"` or `"0/0"` for unknown values. Numeric fields are therefore
//! read leniently: a missing, `N/A`, or malformed value becomes `None`
//! ("unavailable") rather than failing the whole parse or being guessed.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::domain::media::{AudioStream, Media, Rational, VideoStream};
use crate::domain::Timecode;
use crate::services::media::ProbeError;

/// Container formats that hold a single still image, which can't be clipped.
const STILL_IMAGE_FORMATS: &[&str] = &["image2", "png_pipe", "jpeg_pipe", "webp_pipe", "gif"];

#[derive(Debug, Deserialize)]
struct RawOutput {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
    error: Option<RawError>,
}

#[derive(Debug, Deserialize)]
struct RawStream {
    index: Option<Value>,
    codec_type: Option<String>,
    codec_name: Option<String>,
    codec_long_name: Option<String>,
    profile: Option<Value>,
    width: Option<Value>,
    height: Option<Value>,
    pix_fmt: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    sample_rate: Option<Value>,
    channels: Option<Value>,
    channel_layout: Option<String>,
    bit_rate: Option<Value>,
    duration: Option<Value>,
    disposition: Option<RawDisposition>,
}

#[derive(Debug, Deserialize)]
struct RawDisposition {
    attached_pic: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    format_long_name: Option<String>,
    duration: Option<Value>,
    size: Option<Value>,
    bit_rate: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RawError {
    code: Option<i64>,
    string: Option<String>,
}

/// Extracts the message from ffprobe's `-show_error` JSON, if present.
pub fn parse_error(stdout: &[u8]) -> Option<String> {
    let raw: RawOutput = serde_json::from_slice(stdout).ok()?;
    let error = raw.error?;
    match (error.string, error.code) {
        (Some(message), _) if !message.trim().is_empty() => Some(message.trim().to_owned()),
        (_, Some(code)) => Some(format!("error code {code}")),
        _ => None,
    }
}

/// Parses successful ffprobe output for the file at `path`.
pub fn parse_output(stdout: &[u8], path: &Path) -> Result<Media, ProbeError> {
    let raw: RawOutput = serde_json::from_slice(stdout)
        .map_err(|err| ProbeError::InvalidOutput(format!("invalid JSON: {err}")))?;

    if let Some(error) = raw.error {
        return Err(ProbeError::Failed {
            exit_code: None,
            message: error.string.unwrap_or_else(|| "unknown error".into()),
            stderr: String::new(),
        });
    }
    let format = raw
        .format
        .ok_or_else(|| ProbeError::InvalidOutput("no format section in ffprobe output".into()))?;

    let mut video = Vec::new();
    let mut audio = Vec::new();
    let mut longest_stream: Option<Timecode> = None;
    for (position, stream) in raw.streams.into_iter().enumerate() {
        let index = stream
            .index
            .as_ref()
            .and_then(number_u32)
            .unwrap_or(position as u32);
        if let Some(duration) = stream.duration.as_ref().and_then(seconds) {
            longest_stream = longest_stream.max(Some(duration));
        }
        match stream.codec_type.as_deref() {
            // Cover art in audio files is reported as a video stream.
            Some("video") if !stream.is_attached_picture() => video.push(VideoStream {
                index,
                codec: text(stream.codec_name),
                codec_long_name: text(stream.codec_long_name),
                profile: stream.profile.as_ref().and_then(value_text),
                width: stream
                    .width
                    .as_ref()
                    .and_then(number_u32)
                    .filter(|w| *w > 0),
                height: stream
                    .height
                    .as_ref()
                    .and_then(number_u32)
                    .filter(|h| *h > 0),
                pixel_format: text(stream.pix_fmt),
                frame_rate: frame_rate(
                    stream.avg_frame_rate.as_deref(),
                    stream.r_frame_rate.as_deref(),
                ),
                bit_rate: stream.bit_rate.as_ref().and_then(number_u64),
            }),
            Some("audio") => audio.push(AudioStream {
                index,
                codec: text(stream.codec_name),
                codec_long_name: text(stream.codec_long_name),
                sample_rate: stream
                    .sample_rate
                    .as_ref()
                    .and_then(number_u32)
                    .filter(|r| *r > 0),
                channels: stream
                    .channels
                    .as_ref()
                    .and_then(number_u32)
                    .filter(|c| *c > 0),
                channel_layout: text(stream.channel_layout),
                bit_rate: stream.bit_rate.as_ref().and_then(number_u64),
            }),
            _ => {}
        }
    }

    if video.is_empty() && audio.is_empty() {
        return Err(ProbeError::NoMediaStreams);
    }
    let format_name = text(format.format_name);
    if let Some(name) = format_name.as_deref() {
        if STILL_IMAGE_FORMATS.contains(&name) {
            return Err(ProbeError::Unsupported(
                "it is a still image, not a video".into(),
            ));
        }
    }

    Ok(Media {
        path: path.to_path_buf(),
        duration: format
            .duration
            .as_ref()
            .and_then(seconds)
            .or(longest_stream),
        format_name,
        format_long_name: text(format.format_long_name),
        size_bytes: format.size.as_ref().and_then(number_u64),
        bit_rate: format.bit_rate.as_ref().and_then(number_u64),
        video,
        audio,
    })
}

impl RawStream {
    fn is_attached_picture(&self) -> bool {
        self.disposition
            .as_ref()
            .and_then(|d| d.attached_pic.as_ref())
            .and_then(number_u64)
            == Some(1)
    }
}

/// A non-empty string that isn't ffprobe's "not available" marker.
fn text(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "N/A" && s != "unknown")
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => text(Some(s.clone())),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn number_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn number_u32(value: &Value) -> Option<u32> {
    number_u64(value).and_then(|n| u32::try_from(n).ok())
}

/// Fractional seconds (`"12.345000"`) as a timecode.
fn seconds(value: &Value) -> Option<Timecode> {
    let secs = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    Timecode::from_secs_f64(secs).ok()
}

/// The average of a recording is often a hair off (59.97 for 60) because its
/// first or last frame is cut short; the stream's own rate is then the real
/// one. Where they clearly differ the rate varies, and the average holds.
fn frame_rate(average: Option<&str>, own: Option<&str>) -> Option<Rational> {
    let average = average.and_then(Rational::parse);
    let own = own.and_then(Rational::parse);
    match (average, own) {
        (Some(average), Some(own)) => {
            let near = (average.as_f64() / own.as_f64() - 1.0).abs() < 0.01;
            Some(if near { own } else { average })
        }
        (average, own) => average.or(own),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_stream_rate_wins_over_a_slightly_off_average() {
        let rate = |a, b| super::frame_rate(Some(a), Some(b)).map(|r| (r.numerator, r.denominator));
        assert_eq!(rate("17990/300", "60/1"), Some((60, 1)));
        assert_eq!(rate("60000/1001", "60000/1001"), Some((60_000, 1_001)));
        // A phone's varying rate, and a stream timed in fields.
        assert_eq!(rate("24/1", "30/1"), Some((24, 1)));
        assert_eq!(rate("25/1", "50/1"), Some((25, 1)));
        assert_eq!(rate("0/0", "30/1"), Some((30, 1)));
    }

    use std::path::PathBuf;

    use super::*;

    fn parse(json: &str) -> Result<Media, ProbeError> {
        parse_output(json.as_bytes(), Path::new("/videos/in.mp4"))
    }

    /// Trimmed real output of ffprobe 6.1 for an H.264 + AAC MP4.
    const VIDEO_AUDIO: &str = r#"{
        "streams": [
            { "index": 0, "codec_name": "h264", "codec_long_name": "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10",
              "profile": "High", "codec_type": "video", "width": 1920, "height": 1080, "pix_fmt": "yuv420p",
              "r_frame_rate": "30000/1001", "avg_frame_rate": "30000/1001", "duration": "2538.238000",
              "bit_rate": "4800000", "disposition": { "default": 1, "attached_pic": 0 } },
            { "index": 1, "codec_name": "aac", "codec_long_name": "AAC (Advanced Audio Coding)", "profile": "LC",
              "codec_type": "audio", "sample_fmt": "fltp", "sample_rate": "48000", "channels": 2,
              "channel_layout": "stereo", "r_frame_rate": "0/0", "avg_frame_rate": "0/0",
              "duration": "2538.240000", "bit_rate": "128000", "disposition": { "default": 1, "attached_pic": 0 } }
        ],
        "format": { "filename": "in.mp4", "nb_streams": 2, "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
                    "format_long_name": "QuickTime / MOV", "duration": "2538.240000", "size": "1540000000",
                    "bit_rate": "4853000", "probe_score": 100 }
    }"#;

    #[test]
    fn parses_video_and_audio() {
        let media = parse(VIDEO_AUDIO).unwrap();
        assert_eq!(media.path, PathBuf::from("/videos/in.mp4"));
        assert_eq!(media.file_name(), "in.mp4");
        assert_eq!(media.duration, Some(Timecode::from_millis(2_538_240)));
        assert_eq!(media.duration.unwrap().to_hms_millis(), "00:42:18.240");
        assert_eq!(
            media.format_name.as_deref(),
            Some("mov,mp4,m4a,3gp,3g2,mj2")
        );
        assert_eq!(media.format_long_name.as_deref(), Some("QuickTime / MOV"));
        assert_eq!(media.size_bytes, Some(1_540_000_000));
        assert_eq!(media.bit_rate, Some(4_853_000));
        assert!(media.has_video() && media.has_audio());
        assert_eq!(media.resolution(), Some((1920, 1080)));
        assert_eq!(media.video_codec(), Some("h264"));
        assert_eq!(media.audio_codec(), Some("aac"));
        assert_eq!(media.frame_rate(), Rational::new(30_000, 1_001));

        let video = media.primary_video().unwrap();
        assert_eq!(video.pixel_format.as_deref(), Some("yuv420p"));
        assert_eq!(video.profile.as_deref(), Some("High"));
        let audio = media.primary_audio().unwrap();
        assert_eq!(audio.sample_rate, Some(48_000));
        assert_eq!(audio.channels, Some(2));
        assert_eq!(audio.channel_layout.as_deref(), Some("stereo"));
    }

    #[test]
    fn parses_video_only() {
        let media = parse(
            r#"{ "streams": [ { "index": 0, "codec_type": "video", "codec_name": "vp9", "width": 64,
                 "height": 36, "avg_frame_rate": "25/1" } ],
                 "format": { "format_name": "matroska,webm", "duration": "1.001000" } }"#,
        )
        .unwrap();
        assert!(media.has_video());
        assert!(!media.has_audio());
        assert_eq!(media.audio_codec(), None);
        assert_eq!(media.duration, Some(Timecode::from_millis(1_001)));
    }

    #[test]
    fn parses_audio_only_and_ignores_cover_art() {
        let media = parse(
            r#"{ "streams": [
                   { "index": 0, "codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100",
                     "channels": 1, "channel_layout": "mono" },
                   { "index": 1, "codec_type": "video", "codec_name": "mjpeg", "width": 500, "height": 500,
                     "disposition": { "attached_pic": 1 } } ],
                 "format": { "format_name": "mp3", "duration": "1.044898", "size": "4407", "bit_rate": "33741" } }"#,
        )
        .unwrap();
        assert!(!media.has_video(), "cover art is not a video stream");
        assert!(media.has_audio());
        assert_eq!(media.resolution(), None);
        assert_eq!(media.audio_codec(), Some("mp3"));
        assert_eq!(media.primary_audio().unwrap().channels, Some(1));
    }

    #[test]
    fn missing_optional_fields_are_unavailable_not_invented() {
        let media = parse(
            r#"{ "streams": [
                   { "codec_type": "video", "avg_frame_rate": "0/0", "r_frame_rate": "0/0",
                     "width": 0, "bit_rate": "N/A" },
                   { "codec_type": "audio", "sample_rate": "N/A", "channels": 0 } ],
                 "format": { "duration": "N/A", "size": "N/A" } }"#,
        )
        .unwrap();
        let video = media.primary_video().unwrap();
        assert_eq!(video.index, 0, "index falls back to position");
        assert_eq!(video.codec, None);
        assert_eq!(video.width, None);
        assert_eq!(video.height, None);
        assert_eq!(video.frame_rate, None);
        assert_eq!(video.bit_rate, None);
        let audio = media.primary_audio().unwrap();
        assert_eq!(audio.index, 1);
        assert_eq!(audio.sample_rate, None);
        assert_eq!(audio.channels, None);
        assert_eq!(media.duration, None);
        assert_eq!(media.size_bytes, None);
        assert_eq!(media.bit_rate, None);
        assert_eq!(media.format_name, None);
    }

    #[test]
    fn duration_falls_back_to_longest_stream() {
        let media = parse(
            r#"{ "streams": [
                   { "codec_type": "video", "duration": "9.5" },
                   { "codec_type": "audio", "duration": "10.25" } ],
                 "format": { "format_name": "mpegts" } }"#,
        )
        .unwrap();
        assert_eq!(media.duration, Some(Timecode::from_millis(10_250)));
    }

    #[test]
    fn accepts_numbers_encoded_as_numbers() {
        let media = parse(
            r#"{ "streams": [ { "index": "3", "codec_type": "audio", "sample_rate": 44100, "channels": "2" } ],
                 "format": { "duration": 12.5, "size": 100, "bit_rate": 64 } }"#,
        )
        .unwrap();
        assert_eq!(media.primary_audio().unwrap().index, 3);
        assert_eq!(media.primary_audio().unwrap().sample_rate, Some(44_100));
        assert_eq!(media.primary_audio().unwrap().channels, Some(2));
        assert_eq!(media.duration, Some(Timecode::from_millis(12_500)));
    }

    #[test]
    fn malformed_json_is_invalid_output() {
        assert!(matches!(
            parse("{ \"streams\": [ "),
            Err(ProbeError::InvalidOutput(_))
        ));
        assert!(matches!(parse(""), Err(ProbeError::InvalidOutput(_))));
        assert!(matches!(
            parse(r#"{ "streams": "nope", "format": {} }"#),
            Err(ProbeError::InvalidOutput(_))
        ));
        assert!(matches!(
            parse(r#"{ "streams": [] }"#),
            Err(ProbeError::InvalidOutput(_))
        ));
    }

    #[test]
    fn files_without_streams_are_rejected() {
        assert_eq!(
            parse(r#"{ "streams": [], "format": { "format_name": "mp4" } }"#),
            Err(ProbeError::NoMediaStreams)
        );
        assert_eq!(
            parse(
                r#"{ "streams": [ { "codec_type": "subtitle", "codec_name": "subrip" } ],
                     "format": { "format_name": "srt" } }"#
            ),
            Err(ProbeError::NoMediaStreams)
        );
    }

    #[test]
    fn still_images_are_unsupported() {
        assert!(matches!(
            parse(
                r#"{ "streams": [ { "codec_type": "video", "codec_name": "png", "width": 16, "height": 16 } ],
                     "format": { "format_name": "png_pipe" } }"#
            ),
            Err(ProbeError::Unsupported(_))
        ));
    }

    #[test]
    fn error_objects_are_reported() {
        let output = br#"{ "error": { "code": -1094995529, "string": "Invalid data found when processing input" } }"#;
        assert_eq!(
            parse_error(output).as_deref(),
            Some("Invalid data found when processing input")
        );
        assert!(matches!(
            parse_output(output, Path::new("x")),
            Err(ProbeError::Failed { message, .. }) if message.starts_with("Invalid data")
        ));
        assert_eq!(
            parse_error(br#"{ "error": { "code": -2 } }"#).as_deref(),
            Some("error code -2")
        );
        assert_eq!(parse_error(b"not json"), None);
        assert_eq!(parse_error(VIDEO_AUDIO.as_bytes()), None);
    }
}
