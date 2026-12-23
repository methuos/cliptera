use serde_json::Value;
use std::collections::BTreeMap;

use crate::services::{
    playback::{self, CopySource, Pieces, PreviewMedia, SmallVideo},
    source::SourceError,
    thumbnails::Online,
};

/// A copy for the Clip Range's pictures is no larger: about five hours of a
/// YouTube video at 240p.
pub(super) const LARGEST_COPY: u64 = 128 << 20;
/// One that comes in pieces, as Twitch's and Kick's do, is copied whole up to
/// this, about a quarter of an hour of it; of a longer one an outline is made.
const LARGEST_IN_PIECES: u64 = 32 << 20;
/// The shorter side of a version that looks good at twice the size it is
/// shown, and of one that will do.
const GOOD_SIDE: u64 = 200;
const LEAST_SIDE: u64 = 100;

fn invalid(message: &str) -> SourceError {
    SourceError::InvalidOutput(message.into())
}

fn media_url(value: &Value) -> Result<String, SourceError> {
    let text = value["url"]
        .as_str()
        .ok_or_else(|| invalid("No playable media URL"))?;
    let url = url::Url::parse(text).map_err(|_| invalid("Invalid media URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(invalid("Preview requires an HTTP(S) media URL"));
    }
    Ok(text.to_owned())
}

fn header_is_sound(name: &str, value: &str) -> bool {
    let known = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    !name.is_empty() && name.bytes().all(known) && !value.contains(['\r', '\n', '\0'])
}

pub(super) fn parse(bytes: &[u8]) -> Result<PreviewMedia, SourceError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| invalid("Invalid preview JSON"))?;
    let formats = root["requested_formats"].as_array();
    let video = formats
        .and_then(|items| {
            items
                .iter()
                .find(|f| f["vcodec"].as_str().is_some_and(|c| c != "none"))
        })
        .unwrap_or(&root);
    // YouTube's live audio doesn't name its codec.
    let audio = formats.and_then(|items| {
        items
            .iter()
            .find(|f| f["vcodec"] == "none" && f["acodec"] != "none")
    });
    let mut headers = BTreeMap::new();
    for source in std::iter::once(&root)
        .chain(std::iter::once(video))
        .chain(audio)
    {
        add_headers(&mut headers, source)?;
    }
    let live = root["is_live"].as_bool() == Some(true);
    let video_url = media_url(video)?;
    let youtube_live = live && super::refuses_headers(&video_url);
    if youtube_live {
        headers.clear();
    }
    Ok(PreviewMedia {
        live,
        whole_playlist: youtube_live,
        from_start: false,
        own_clock: false,
        video_url,
        audio_url: audio.map(media_url).transpose()?,
        small: if live { None } else { small(&root, bytes) },
        by_piece: !live && slows_down(video),
        headers: lines(headers),
    })
}

/// A version of the video, as far as the choice of a small one goes.
struct Version<'a> {
    format: &'a Value,
    side: u64,
    bytes: u64,
    /// By this the smallest is told: H.264 is decoded with the least work.
    cost: u64,
    online: bool,
    /// It comes in pieces, which a playlist names.
    listed: bool,
}

impl Version<'_> {
    fn fits(&self) -> bool {
        self.bytes
            <= if self.listed {
                LARGEST_IN_PIECES
            } else {
                LARGEST_COPY
            }
    }
}

fn version<'a>(root: &Value, format: &'a Value) -> Option<Version<'a>> {
    let number = |value: &Value, name: &str| value[name].as_f64().filter(|n| *n > 0.0);
    let codec = format["vcodec"].as_str().unwrap_or_default();
    if codec == "none" || format["has_drm"].as_bool() == Some(true) {
        return None;
    }
    let (online, listed) = match format["protocol"].as_str().unwrap_or("https") {
        "http" | "https" => (true, false),
        "m3u8" | "m3u8_native" => (true, true),
        "http_dash_segments" | "http_dash_segments_generator" => (false, false),
        // Pictures on a sheet, and what only a live stream has.
        _ => return None,
    };
    // Sound alone doesn't always say so.
    if format["video_ext"].as_str() == Some("none") && codec.is_empty() {
        return None;
    }
    let size = number(format, "width").zip(number(format, "height"));
    // What a site doesn't say is taken for large.
    let (width, height) = size.unwrap_or((1920.0, 1080.0));
    let seconds = number(root, "duration");
    let bytes = number(format, "filesize")
        .or_else(|| number(format, "filesize_approx"))
        .or_else(|| {
            let bits = number(format, "tbr").map_or(width * height * 3.0, |k| k * 1000.0);
            Some(bits / 8.0 * seconds?)
        })
        .map_or(u64::MAX / 4, |bytes| bytes as u64);
    let light = codec.starts_with("avc") || codec.starts_with("h264");
    Some(Version {
        format,
        side: width.min(height) as u64,
        bytes,
        cost: bytes / 2 * if light { 2 } else { 3 },
        online,
        listed,
    })
}

/// The version of the video its small pictures are taken from.
fn small(root: &Value, info: &[u8]) -> Option<SmallVideo> {
    let formats = root["formats"].as_array().map(Vec::as_slice);
    let versions: Vec<Version> = formats
        .unwrap_or(std::slice::from_ref(root))
        .iter()
        .filter_map(|format| version(root, format))
        .collect();
    let smallest = |side: u64, fits: bool| {
        versions
            .iter()
            .filter(|v| v.side >= side && (!fits || v.fits()))
            .filter(|v| fits || v.online)
            .min_by_key(|v| v.cost)
    };
    let chosen = smallest(GOOD_SIDE, true)
        .or_else(|| smallest(LEAST_SIDE, true))
        .or_else(|| smallest(LEAST_SIDE, false))
        .or_else(|| smallest(0, false))?;
    let format = chosen.format;
    let mut headers = BTreeMap::new();
    add_headers(&mut headers, format).ok()?;
    let online = Online {
        url: media_url(format)
            .ok()
            .filter(|_| chosen.online)
            .unwrap_or_default(),
        headers: lines(headers),
        by_piece: slows_down(format),
    };
    let online = (!online.url.is_empty()).then_some(online);
    let id = format["format_id"].as_str().filter(|id| !id.is_empty());
    let whole = id.filter(|_| chosen.bytes <= LARGEST_COPY);
    let whole = whole.map(|id| playback::Version {
        info: std::sync::Arc::new(info.to_vec()),
        format: id.to_owned(),
    });
    let pieces = online
        .clone()
        .filter(|_| chosen.listed && !chosen.fits())
        .map(|list| Pieces {
            list,
            bytes_a_second: (format["tbr"].as_f64().unwrap_or(256.0) * 125.0) as u64,
        });
    let copied_from = (whole.is_some() || pieces.is_some()).then_some(CopySource { whole, pieces });
    (online.is_some() || copied_from.is_some()).then_some(SmallVideo {
        online,
        copied_from,
    })
}

/// Whether the site slows down whoever asks for all that follows: yt-dlp asks
/// for so much at a time then.
fn slows_down(format: &Value) -> bool {
    format["downloader_options"]["http_chunk_size"]
        .as_u64()
        .is_some_and(|bytes| bytes > 0)
}

/// Adds what `source` is to be asked for with: its headers, and the cookies its
/// page gave, without which TikTok refuses its videos.
fn add_headers(headers: &mut BTreeMap<String, String>, source: &Value) -> Result<(), SourceError> {
    for (name, value) in source["http_headers"].as_object().into_iter().flatten() {
        let value = value
            .as_str()
            .filter(|value| header_is_sound(name, value))
            .ok_or_else(|| invalid("Invalid media header"))?;
        headers.insert(name.to_owned(), value.to_owned());
    }
    let host = source["url"].as_str().and_then(|url| {
        let url = url::Url::parse(url).ok()?;
        url.host_str().map(str::to_owned)
    });
    if let (Some(all), Some(host)) = (source["cookies"].as_str(), host) {
        let cookies = cookies(all, &host);
        if !cookies.is_empty() && header_is_sound("Cookie", &cookies) {
            headers.insert("Cookie".into(), cookies);
        }
    }
    Ok(())
}

/// Those of `all` that are for `host`, as they are sent to it. yt-dlp writes
/// each with what it is for: `a=1; Domain=.tiktok.com; Path=/; Secure; b=2; …`.
fn cookies(all: &str, host: &str) -> String {
    let mut kept: Vec<(String, bool)> = Vec::new();
    for part in all
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        match name.to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = value.trim_start_matches('.').to_ascii_lowercase();
                let within = host.strip_suffix(domain.as_str());
                if let Some((_, ours)) = kept.last_mut() {
                    *ours = !domain.is_empty()
                        && within.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
                }
            }
            "path" | "secure" | "expires" | "httponly" | "max-age" | "samesite" | "version" => {}
            _ if part.contains('=') => kept.push((format!("{name}={}", unquoted(value)), false)),
            _ => {}
        }
    }
    let ours = kept.into_iter().filter(|(_, ours)| *ours);
    ours.map(|(cookie, _)| cookie)
        .collect::<Vec<_>>()
        .join("; ")
}

/// A cookie's value as the site gave it: yt-dlp puts one with unusual signs in
/// quotation marks, and writes some of them as `\073`.
fn unquoted(value: &str) -> String {
    let inner = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
    let Some(mut rest) = inner else {
        return value.to_owned();
    };
    let mut text = String::new();
    while let Some((before, after)) = rest.split_once('\\') {
        text.push_str(before);
        let number = after.get(..3).and_then(|n| u8::from_str_radix(n, 8).ok());
        rest = match (number, after.chars().next()) {
            (Some(number), _) => {
                text.push(char::from(number));
                &after[3..]
            }
            (None, Some(sign)) => {
                text.push(sign);
                &after[sign.len_utf8()..]
            }
            (None, None) => after,
        };
    }
    text + rest
}

fn lines(headers: BTreeMap<String, String>) -> Vec<String> {
    let line = |(name, value)| format!("{name}: {value}");
    headers.into_iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_muxed_live_media_with_request_headers() {
        let media = parse(br#"{"url":"https://cdn.example/live.m3u8","http_headers":{"Referer":"https://example/","User-Agent":"Cliptera"}}"#).unwrap();
        assert_eq!(media.video_url, "https://cdn.example/live.m3u8");
        assert!(!media.whole_playlist);
        assert!(media.audio_url.is_none());
        assert!(media.headers.contains(&"Referer: https://example/".into()));
    }

    #[test]
    fn preserves_separate_audio_for_adaptive_video() {
        let media = parse(br#"{"requested_formats":[{"url":"https://cdn.example/v","vcodec":"h264","acodec":"none"},{"url":"https://cdn.example/a","vcodec":"none","acodec":"aac"}]}"#).unwrap();
        assert_eq!(media.video_url, "https://cdn.example/v");
        assert_eq!(media.audio_url.as_deref(), Some("https://cdn.example/a"));
    }

    #[test]
    fn youtube_live_audio_is_found_and_asked_for_plainly() {
        let media = parse(
            br#"{"is_live":true,"http_headers":{"User-Agent":"x"},"requested_formats":[
            {"url":"https://manifest.googlevideo.com/v.m3u8","vcodec":"avc1","acodec":"none"},
            {"url":"https://manifest.googlevideo.com/a.m3u8","vcodec":"none","acodec":null}]}"#,
        )
        .unwrap();
        assert!(media.live && media.whole_playlist);
        assert_eq!(
            media.audio_url.as_deref(),
            Some("https://manifest.googlevideo.com/a.m3u8")
        );
        assert!(media.headers.is_empty(), "{:?}", media.headers);
    }

    #[test]
    fn rejects_missing_media_local_files_and_header_injection() {
        for bytes in [
            br#"{}"#.as_slice(),
            br#"{"url":"file:///etc/passwd"}"#,
            br#"{"url":"https://cdn.example/v","http_headers":{"Referer":"a\r\nb"}}"#,
        ] {
            assert!(parse(bytes).is_err());
        }
    }
    /// The version chosen of `formats`: whether it is read online, which is
    /// copied whole, and whether an outline is made.
    fn chosen(seconds: Option<f64>, formats: Value) -> Option<(bool, Option<String>, bool)> {
        let root = serde_json::json!({
            "url": "https://cdn.example/v", "vcodec": "avc1", "duration": seconds,
            "formats": formats,
        });
        let media = parse(root.to_string().as_bytes()).unwrap();
        media.small.map(|small| {
            let (whole, pieces) = small
                .copied_from
                .map_or((None, None), |f| (f.whole, f.pieces));
            let whole = whole.map(|version| version.format);
            (small.online.is_some(), whole, pieces.is_some())
        })
    }

    fn format(id: &str, protocol: &str, codec: &str, side: u64, kbits: f64) -> Value {
        serde_json::json!({
            "format_id": id, "url": format!("https://cdn.example/{id}"),
            "protocol": protocol, "vcodec": codec, "tbr": kbits,
            "width": side * 16 / 9, "height": side,
        })
    }

    #[test]
    fn the_smallest_version_that_looks_good_is_chosen() {
        // As YouTube offers a video of 39 minutes.
        let youtube = serde_json::json!([
            {"format_id": "sb0", "url": "https://i.example/sb", "protocol": "mhtml",
             "vcodec": "none", "width": 320, "height": 180},
            {"format_id": "140", "url": "https://cdn.example/a", "protocol": "https",
             "vcodec": "none", "acodec": "mp4a"},
            format("160", "https", "avc1.4D400C", 144, 25.8),
            format("229", "m3u8_native", "avc1.4D4015", 240, 291.6),
            format("133", "https", "avc1.4D4015", 240, 48.7),
            format("395", "https", "av01.0.00M.08", 240, 40.0),
            format("134", "https", "avc1.4D401E", 360, 85.0),
            format("137", "https", "avc1.640028", 1080, 736.0),
        ]);
        let small = |id: &str| Some((true, Some(id.to_owned()), false));
        assert_eq!(chosen(Some(2356.0), youtube.clone()), small("133"));
        // Eight hours at 240p are too much for a copy, at 144p they aren't.
        assert_eq!(chosen(Some(8.0 * 3600.0), youtube), small("160"));

        // In pieces, as from Twitch: whole if it is short.
        let twitch = |minutes: f64| {
            let formats = serde_json::json!([
                format("Audio_Only", "m3u8_native", "none", 160, 200.0),
                format("160p", "m3u8_native", "avc1.4D400C", 160, 230.0),
                format("1080p60", "m3u8_native", "avc1.64002A", 1080, 6500.0),
            ]);
            chosen(Some(minutes * 60.0), formats)
        };
        assert_eq!(twitch(10.0), small("160p"));
        assert_eq!(twitch(60.0), Some((true, Some("160p".into()), true)));
        assert_eq!(twitch(700.0), Some((true, None, true)));
    }

    #[test]
    fn a_site_that_says_little_still_gets_its_pictures() {
        // One version, its size, length and codec not told.
        let bare = serde_json::json!([{"format_id": "0", "url": "https://cdn.example/v.mp4"}]);
        assert_eq!(chosen(None, bare), Some((true, None, false)));
        let short = serde_json::json!([{
            "format_id": "sd", "url": "https://cdn.example/v.mp4", "protocol": "https",
            "vcodec": null, "width": 576, "height": 1024}]);
        assert_eq!(
            chosen(Some(45.0), short),
            Some((true, Some("sd".into()), false))
        );
        // In pieces a player can't be sent to: only a copy.
        let dash = serde_json::json!([format("d", "http_dash_segments", "avc1", 360, 300.0)]);
        assert_eq!(
            chosen(Some(60.0), dash),
            Some((false, Some("d".into()), false))
        );
        // Nothing that can be read, or no picture.
        let mut locked = format("x", "https", "avc1", 360, 300.0);
        locked["has_drm"] = true.into();
        assert_eq!(chosen(Some(60.0), serde_json::json!([locked])), None);
        let sound = serde_json::json!([{
            "format_id": "a", "url": "https://cdn.example/a", "video_ext": "none"}]);
        assert_eq!(chosen(Some(60.0), sound), None);
        // No list at all: what is played.
        let media = parse(br#"{"url":"https://cdn.example/v"}"#).unwrap();
        assert!(media.small.is_some_and(|small| small.copied_from.is_none()));
    }

    #[test]
    fn a_live_stream_has_no_small_version_and_headers_are_checked() {
        let media = parse(
            br#"{"is_live":true,"url":"https://cdn.example/live.m3u8","formats":[
            {"format_id":"1","url":"https://cdn.example/l","protocol":"m3u8_native","vcodec":"avc1"}]}"#,
        )
        .unwrap();
        assert_eq!(media.small, None);
        assert!(!media.by_piece);
        let with = |headers: &str| {
            let text = format!(
                r#"{{"url":"https://cdn.example/v","formats":[{{"format_id":"1",
                "url":"https://cdn.example/s","http_headers":{headers}}}]}}"#
            );
            parse(text.as_bytes()).unwrap().small
        };
        let small = with(r#"{"Referer":"https://a/"}"#).unwrap();
        let online = small.online.unwrap();
        assert_eq!(online.url, "https://cdn.example/s");
        assert_eq!(online.headers, ["Referer: https://a/"]);
        assert_eq!(with(r#"{"Referer":"a\r\nHost: b"}"#), None);
    }

    #[test]
    fn a_site_that_slows_down_is_asked_for_a_little_at_a_time() {
        let media = parse(
            br#"{"formats":[{"format_id":"133","url":"https://cdn.example/s","vcodec":"avc1",
                "downloader_options":{"http_chunk_size":10485760}}],
            "requested_formats":[
            {"url":"https://cdn.example/v","vcodec":"avc1","acodec":"none",
             "downloader_options":{"http_chunk_size":10485760}},
            {"url":"https://cdn.example/a","vcodec":"none","acodec":"opus"}]}"#,
        )
        .unwrap();
        assert!(media.by_piece);
        assert!(media.small.unwrap().online.unwrap().by_piece);
        assert!(
            !parse(br#"{"url":"https://cdn.example/v"}"#)
                .unwrap()
                .by_piece
        );
    }

    #[test]
    fn a_site_gets_its_own_cookies_and_no_others() {
        // As yt-dlp writes TikTok's.
        let all = "ttwid=\"1|a=b\"; Domain=.tiktok.com; Path=/; Secure; Expires=1829517700; \
                   tt_chain_token=\"x==\"; Domain=.tiktok.com; Path=/; Secure; \
                   other=1; Domain=.example.com; Path=/; loose=2";
        assert_eq!(
            cookies(all, "v19-webapp-prime.tiktok.com"),
            "ttwid=1|a=b; tt_chain_token=x=="
        );
        assert_eq!(cookies(all, "example.com"), "other=1");
        assert_eq!(unquoted(r#""a\073b\"c\\""#), r#"a;b"c\"#);
        assert_eq!(unquoted("plain"), "plain");
        assert_eq!(cookies(all, "nottiktok.com"), "");
        assert_eq!(cookies("a=1; Domain=; Path=/", "tiktok.com"), "");
        let text = serde_json::json!({"url": "https://v19.tiktok.com/v",
            "cookies": all, "http_headers": {"Referer": "https://www.tiktok.com/"}});
        let media = parse(text.to_string().as_bytes()).unwrap();
        assert_eq!(media.headers.len(), 2, "{:?}", media.headers);
        assert!(media.headers[0].starts_with("Cookie: ttwid="));
        assert_eq!(media.small.unwrap().online.unwrap().headers, media.headers);
    }
}
