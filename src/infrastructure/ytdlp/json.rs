//! Parsing of `yt-dlp --dump-single-json` output and of its error messages.
//!
//! yt-dlp's info dict is large and varies by extractor, so only the fields
//! Cliptera uses are read. Every field is optional and read leniently: a
//! missing or oddly typed value becomes `None`, never a guess.

use serde::Deserialize;
use serde_json::Value;

use crate::domain::source::{LiveStatus, RemoteMediaInfo};
use crate::domain::Timecode;
use crate::services::source::SourceError;

#[derive(Debug, Deserialize)]
struct RawInfo {
    #[serde(rename = "_type")]
    kind: Option<String>,
    id: Option<Value>,
    title: Option<String>,
    extractor_key: Option<String>,
    extractor: Option<String>,
    webpage_url: Option<String>,
    duration: Option<Value>,
    is_live: Option<bool>,
    live_status: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    thumbnail: Option<String>,
    width: Option<Value>,
    height: Option<Value>,
    fps: Option<Value>,
    /// The chosen format's sound, for a site that lists no formats.
    acodec: Option<String>,
    formats: Option<Vec<Value>>,
}

/// Parses the JSON printed by a successful inspection.
pub fn parse_info(stdout: &[u8]) -> Result<RemoteMediaInfo, SourceError> {
    let raw: Option<RawInfo> = serde_json::from_slice(stdout)
        .map_err(|err| SourceError::InvalidOutput(format!("invalid JSON: {err}")))?;
    let raw =
        raw.ok_or_else(|| SourceError::InvalidOutput("yt-dlp returned no information".into()))?;

    match raw.kind.as_deref() {
        Some("playlist") => return Err(SourceError::NotAVideo("playlist or channel".into())),
        Some("multi_video") => return Err(SourceError::NotAVideo("multi-part video".into())),
        _ => {}
    }

    let live_status = match (raw.live_status.as_deref(), raw.is_live) {
        (Some(status), _) => LiveStatus::from_yt_dlp(status),
        (None, Some(true)) => LiveStatus::IsLive,
        (None, Some(false)) => LiveStatus::NotLive,
        (None, None) => LiveStatus::Unknown,
    };
    let sound = sound(raw.formats.as_deref(), raw.acodec.as_deref());

    Ok(RemoteMediaInfo {
        id: raw.id.as_ref().and_then(value_text),
        title: text(raw.title),
        extractor: text(raw.extractor_key).or_else(|| text(raw.extractor)),
        webpage_url: text(raw.webpage_url),
        duration: raw.duration.as_ref().and_then(seconds),
        live_status,
        uploader: text(raw.uploader),
        channel: text(raw.channel),
        thumbnail: text(raw.thumbnail),
        width: raw.width.as_ref().and_then(number_u32).filter(|w| *w > 0),
        height: raw.height.as_ref().and_then(number_u32).filter(|h| *h > 0),
        frame_rate: raw
            .fps
            .as_ref()
            .and_then(Value::as_f64)
            .filter(|fps| fps.is_finite() && *fps > 0.0),
        format_count: raw.formats.map_or(0, |formats| formats.len()),
        sound,
    })
}

/// Whether the site sends sound with the video. yt-dlp marks a format it
/// knows to be silent `"none"` and leaves out a codec it doesn't know, so
/// only when every format is marked is there surely none: yt-dlp then saves
/// the video alone.
fn sound(formats: Option<&[Value]>, chosen: Option<&str>) -> Option<bool> {
    let codecs: Vec<Option<&str>> = match formats {
        Some(formats) if !formats.is_empty() => formats
            .iter()
            .map(|format| format["acodec"].as_str())
            .collect(),
        _ => vec![chosen],
    };
    if codecs.iter().flatten().any(|codec| *codec != "none") {
        Some(true)
    } else if codecs.iter().all(|codec| *codec == Some("none")) {
        Some(false)
    } else {
        None
    }
}

/// Turns a failed run's stderr into a typed error. yt-dlp reports failures
/// as `ERROR: …` lines; the last one is the most specific.
pub fn classify_error(stderr: &str, exit_code: Option<i32>) -> SourceError {
    let message = error_message(stderr);
    let lower = message.to_ascii_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));

    if any(&[
        "not currently live",
        "is offline",
        "is not live",
        "no longer live",
        "live event will begin",
        "live event has ended",
        "premieres in",
        "will begin in",
        "stream has ended",
    ]) {
        SourceError::NotLive(message)
    } else if any(&["not a bot"]) {
        SourceError::Refused(message)
    } else if any(&[
        "login required",
        "log in",
        "sign in",
        "registered users",
        "members-only",
        "members only",
        "join this channel",
        "subscriber",
        "requires authentication",
        "--cookies",
        "rate-limit reached or login",
    ]) {
        SourceError::NeedsLogin(message)
    } else if any(&["http error 404", "http error 410"]) {
        SourceError::Unavailable(message)
    } else if any(&[
        "http error 403",
        "http error 429",
        "too many requests",
        "http error 5",
        "captcha",
    ]) {
        SourceError::Refused(message)
    } else if any(&[
        "unsupported url",
        "is not a valid url",
        "file:// urls are disabled",
    ]) {
        SourceError::Unsupported(message)
    } else if any(&[
        "video unavailable",
        "private video",
        "this video is not available",
        "has been removed",
        "not available in your country",
        "not available in your location",
        "geo restriction",
        "geo-restricted",
        "requested content is not available",
        "does not exist",
        "drm protected",
    ]) {
        SourceError::Unavailable(message)
    } else if any(&[
        "unable to download",
        "unable to connect",
        "failed to resolve",
        "name or service not known",
        "temporary failure in name resolution",
        "timed out",
        "connection refused",
        "connection reset",
        "network is unreachable",
        "proxyerror",
        "ssl",
    ]) {
        SourceError::Network(message)
    } else {
        SourceError::Failed { exit_code, message }
    }
}

/// The last `ERROR:` line without yt-dlp's bug-report boilerplate, or the
/// last non-empty line if there is none.
fn error_message(stderr: &str) -> String {
    let lines = stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines
        .clone()
        .rfind(|l| l.starts_with("ERROR:"))
        .or_else(|| lines.clone().next_back())
        .unwrap_or("no error message");
    let line = line.strip_prefix("ERROR:").unwrap_or(line).trim();
    let line = line
        .split("; please report this issue")
        .next()
        .unwrap_or(line)
        .trim();
    line.to_owned()
}

fn text(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "NA")
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => text(Some(s.clone())),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn number_u32(value: &Value) -> Option<u32> {
    match value {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
            .and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn seconds(value: &Value) -> Option<Timecode> {
    let secs = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    Timecode::from_secs_f64(secs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-written in the shape of yt-dlp's info dict for a YouTube video
    /// (field names as documented by yt-dlp). YouTube can't be reached from
    /// the test environment, so this is not captured output.
    const YOUTUBE_VOD: &str = r#"{
        "id": "aqz-KE-bpKQ", "title": "Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film",
        "formats": [{"format_id": "sb0"}, {"format_id": "18"}, {"format_id": "137"}],
        "thumbnail": "https://i.ytimg.com/vi/aqz-KE-bpKQ/maxresdefault.jpg",
        "channel": "Blender", "uploader": "Blender", "duration": 635, "is_live": false,
        "live_status": "not_live", "webpage_url": "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
        "extractor": "youtube", "extractor_key": "Youtube", "_type": "video",
        "width": 3840, "height": 2160, "fps": 60
    }"#;

    #[test]
    fn parses_a_vod() {
        let info = parse_info(YOUTUBE_VOD.as_bytes()).unwrap();
        assert_eq!(info.id.as_deref(), Some("aqz-KE-bpKQ"));
        assert!(info.title.as_deref().unwrap().starts_with("Big Buck Bunny"));
        assert_eq!(info.extractor.as_deref(), Some("Youtube"));
        assert_eq!(info.duration, Some(Timecode::from_millis(635_000)));
        assert_eq!(info.duration.unwrap().to_string(), "00:10:35.000");
        assert_eq!(info.live_status, LiveStatus::NotLive);
        assert_eq!(info.channel.as_deref(), Some("Blender"));
        assert_eq!(info.resolution(), Some((3840, 2160)));
        assert_eq!(info.frame_rate, Some(60.0));
        assert_eq!(info.format_count, 3);
        assert!(info.thumbnail.unwrap().starts_with("https://i.ytimg.com/"));
    }

    /// In the shape of what yt-dlp 2026.12.06 listed for an Instagram reel
    /// that Instagram sends without its sound (December 2026); names, numbers
    /// and links made up. Its three plain files and its DASH videos are all
    /// marked silent, and there is no sound track to join them with.
    const INSTAGRAM_WITHOUT_SOUND: &str = r#"{
        "id": "Cx0Ab1Cd2Ef", "title": "Video by someone", "extractor_key": "Instagram",
        "formats": [
            {"format_id": "0", "acodec": "none"},
            {"format_id": "1", "acodec": "none"},
            {"format_id": "2", "acodec": "none"},
            {"format_id": "dash-1000000000000001v", "vcodec": "vp09.00.31.08.00.01.01.01.00", "acodec": "none"},
            {"format_id": "dash-1000000000000002v", "vcodec": "vp09.00.40.08.00.01.01.01.00", "acodec": "none"}
        ],
        "format_id": "dash-1000000000000002v", "vcodec": "vp09.00.40.08.00.01.01.01.00", "acodec": "none"
    }"#;

    #[test]
    fn a_site_that_sends_no_sound_is_noticed() {
        let info = parse_info(INSTAGRAM_WITHOUT_SOUND.as_bytes()).unwrap();
        assert_eq!(info.sound, Some(false));
        // Another reel of the same account: its sound comes as its own track.
        let reel = br#"{ "id": "Cx9Zy8Xw7Vu", "formats": [
            {"format_id": "dash-2000000000000001a", "vcodec": "none", "acodec": "mp4a.40.5"},
            {"format_id": "1"},
            {"format_id": "dash-2000000000000002v", "vcodec": "vp09.00.40.08", "acodec": "none"}
        ] }"#;
        assert_eq!(parse_info(reel).unwrap().sound, Some(true));
        // Codecs yt-dlp doesn't know say nothing either way.
        assert_eq!(parse_info(YOUTUBE_VOD.as_bytes()).unwrap().sound, None);
        let partly = br#"{ "id": "x", "formats": [{"acodec": "none"}, {"format_id": "1"}] }"#;
        assert_eq!(parse_info(partly).unwrap().sound, None);
        // A site that lists no formats: the one yt-dlp chose.
        assert_eq!(
            parse_info(br#"{ "id": "x", "acodec": "none" }"#)
                .unwrap()
                .sound,
            Some(false)
        );
        assert_eq!(
            parse_info(br#"{ "id": "x", "acodec": "aac" }"#)
                .unwrap()
                .sound,
            Some(true)
        );
        assert_eq!(parse_info(br#"{ "id": "x" }"#).unwrap().sound, None);
    }

    #[test]
    fn parses_a_live_stream_without_duration() {
        let info = parse_info(
            br#"{ "_type": "video", "id": 42, "title": "Live now", "extractor_key": "TwitchStream",
                  "is_live": true, "duration": null }"#,
        )
        .unwrap();
        assert_eq!(info.live_status, LiveStatus::IsLive);
        assert!(info.is_live());
        assert_eq!(info.duration, None);
        assert_eq!(info.id.as_deref(), Some("42"));
    }

    #[test]
    fn missing_fields_are_unavailable() {
        let info = parse_info(br#"{ "id": "x" }"#).unwrap();
        assert_eq!(info.title, None);
        assert_eq!(info.duration, None);
        assert_eq!(info.resolution(), None);
        assert_eq!(info.frame_rate, None);
        assert_eq!(info.live_status, LiveStatus::Unknown);
        assert_eq!(info.format_count, 0);
    }

    #[test]
    fn playlists_are_not_single_videos() {
        assert!(matches!(
            parse_info(br#"{ "_type": "playlist", "id": "PL1", "entries": [] }"#),
            Err(SourceError::NotAVideo(_))
        ));
    }

    #[test]
    fn malformed_or_empty_output_is_invalid() {
        assert!(matches!(
            parse_info(b"null"),
            Err(SourceError::InvalidOutput(_))
        ));
        assert!(matches!(
            parse_info(b""),
            Err(SourceError::InvalidOutput(_))
        ));
        assert!(matches!(
            parse_info(b"{ \"id\": "),
            Err(SourceError::InvalidOutput(_))
        ));
        assert!(matches!(
            parse_info(b"[1, 2]"),
            Err(SourceError::InvalidOutput(_))
        ));
    }

    #[test]
    fn classifies_real_error_messages() {
        // Captured from yt-dlp 2026.08.19.
        let network = "ERROR: [youtube] aqz-KE-bpKQ: Unable to download API page: ('Unable to connect to proxy', OSError('Tunnel connection failed: 403 Forbidden')) (caused by ProxyError(\"...\")); please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template.";
        match classify_error(network, Some(1)) {
            SourceError::Network(message) => {
                assert!(message.starts_with("[youtube] aqz-KE-bpKQ: Unable to download API page"));
                assert!(!message.contains("please report"));
            }
            other => panic!("unexpected {other:?}"),
        }

        assert!(matches!(
            classify_error("ERROR: [generic] 'notaurl' is not a valid URL", Some(1)),
            SourceError::Unsupported(_)
        ));
        assert!(matches!(
            classify_error("ERROR: Unsupported URL: https://example.com/", Some(1)),
            SourceError::Unsupported(_)
        ));
        assert!(matches!(
            classify_error("WARNING: something\nERROR: [youtube] abc: Video unavailable. This video is private", Some(1)),
            SourceError::Unavailable(_)
        ));
        let kind = |line: &str| match classify_error(line, Some(1)) {
            SourceError::NotLive(_) => "not live",
            SourceError::NeedsLogin(_) => "login",
            SourceError::Refused(_) => "refused",
            SourceError::Unavailable(_) => "unavailable",
            SourceError::Network(_) => "network",
            _ => "other",
        };
        for (line, expected) in [
            ("ERROR: [twitch:stream] x: The channel is not currently live", "not live"),
            ("ERROR: [youtube] x: This live event will begin in 3 hours.", "not live"),
            ("ERROR: [youtube] x: Sign in to confirm you\u{2019}re not a bot. Use --cookies-from-browser", "refused"),
            ("ERROR: [youtube] x: Sign in to confirm your age", "login"),
            ("ERROR: [youtube] x: Join this channel to get access to members-only content", "login"),
            ("ERROR: [generic] Unable to download webpage: HTTP Error 404: Not Found", "unavailable"),
            ("ERROR: [generic] Unable to download webpage: HTTP Error 403: Forbidden", "refused"),
            ("ERROR: [x] Unable to download JSON: HTTP Error 429: Too Many Requests", "refused"),
            ("ERROR: [x] Unable to download webpage: HTTP Error 503: Service Unavailable", "refused"),
            ("ERROR: [x] Unable to download webpage: timed out", "network"),
            ("ERROR: [x] This video is not available in your country", "unavailable"),
        ] {
            assert_eq!(kind(line), expected, "{line}");
        }
        assert_eq!(
            classify_error("ERROR: [kick] x: something unexpected", Some(1)),
            SourceError::Failed {
                exit_code: Some(1),
                message: "[kick] x: something unexpected".into()
            }
        );
        assert_eq!(
            classify_error("", Some(2)),
            SourceError::Failed {
                exit_code: Some(2),
                message: "no error message".into()
            }
        );
    }
}
