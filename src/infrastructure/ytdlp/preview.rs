use serde_json::Value;
use std::collections::BTreeMap;

use crate::services::{playback::PreviewMedia, source::SourceError};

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
        if let Some(values) = source["http_headers"].as_object() {
            for (name, value) in values {
                let value = value
                    .as_str()
                    .ok_or_else(|| invalid("Invalid media header"))?;
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
                    || value.contains(['\r', '\n', '\0'])
                {
                    return Err(invalid("Invalid media header"));
                }
                headers.insert(name.to_owned(), value.to_owned());
            }
        }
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
        headers: headers
            .into_iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect(),
    })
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
}
