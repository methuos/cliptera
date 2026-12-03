//! TikTok answers yt-dlp's visit to a channel with a challenge page, so
//! yt-dlp can't find the room behind `tiktok.com/@name/live` and calls a
//! channel that is live "not currently live". TikTok's own room lookup still
//! answers; yt-dlp is then given the room itself.

use std::time::Duration;

use serde_json::Value;

use crate::domain::source::SourceUrl;
use crate::services::source::SourceError;

/// Any common browser: the lookup answers browsers.
const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                       (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, PartialEq, Eq)]
struct Room {
    id: String,
    live: bool,
}

/// `name` in `https://www.tiktok.com/@name/live`.
fn live_channel(url: &SourceUrl) -> Option<String> {
    let parsed = url::Url::parse(url.as_str()).ok()?;
    let host = parsed.host_str()?.trim_start_matches("www.");
    if !matches!(host, "tiktok.com" | "m.tiktok.com") {
        return None;
    }
    let mut parts = parsed.path_segments()?.filter(|part| !part.is_empty());
    let name = parts.next()?.strip_prefix('@')?;
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    (valid && parts.next() == Some("live") && parts.next().is_none()).then(|| name.to_owned())
}

/// What yt-dlp is given for `url`: for a TikTok channel's live page, its room.
pub async fn target(url: &SourceUrl) -> Result<String, SourceError> {
    let Some(name) = live_channel(url) else {
        return Ok(url.as_str().to_owned());
    };
    match room(&name).await {
        Ok(Room { id, live: true }) => {
            tracing::info!("TikTok live room of @{name}: {id}");
            Ok(format!("https://m.tiktok.com/share/live/{id}"))
        }
        Ok(Room { live: false, .. }) => Err(SourceError::NotLive(format!(
            "@{name} is not live on TikTok right now"
        ))),
        // yt-dlp may still find it.
        Err(reason) => {
            tracing::warn!("Could not look up the TikTok live room of @{name}: {reason}");
            Ok(url.as_str().to_owned())
        }
    }
}

async fn room(name: &str) -> Result<Room, String> {
    let client = reqwest::Client::builder()
        .user_agent(BROWSER)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let body: Value = client
        .get("https://www.tiktok.com/api-live/user/room/")
        .query(&[("aid", "1988"), ("uniqueId", name), ("sourceType", "54")])
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    parse_room(&body).ok_or_else(|| "no room in TikTok's answer".to_owned())
}

/// Status 2 is live; 4 is not.
fn parse_room(body: &Value) -> Option<Room> {
    let data = &body["data"];
    let id = data["user"]["roomId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
    let status = data["liveRoom"]["status"]
        .as_i64()
        .or_else(|| data["user"]["status"].as_i64())?;
    Some(Room {
        id: id.to_owned(),
        live: status == 2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(url: &str) -> Option<String> {
        live_channel(&SourceUrl::parse(url).unwrap())
    }

    #[test]
    fn only_a_channels_live_page_is_looked_up() {
        assert_eq!(
            channel("https://www.tiktok.com/@sb.podcast_live/live"),
            Some("sb.podcast_live".into())
        );
        assert_eq!(channel("https://tiktok.com/@a/live/"), Some("a".into()));
        assert_eq!(channel("https://www.tiktok.com/@a/video/123"), None);
        assert_eq!(channel("https://www.tiktok.com/@a"), None);
        assert_eq!(channel("https://m.tiktok.com/share/live/123"), None);
        assert_eq!(channel("https://www.youtube.com/@a/live"), None);
    }

    #[test]
    fn the_room_and_whether_it_is_live_are_read() {
        let room = |json: &str| parse_room(&serde_json::from_str(json).unwrap());
        assert_eq!(
            room(r#"{"data":{"user":{"roomId":"771","status":2},"liveRoom":{"status":2}}}"#),
            Some(Room {
                id: "771".into(),
                live: true
            })
        );
        assert_eq!(
            room(r#"{"data":{"user":{"roomId":"771","status":4}}}"#),
            Some(Room {
                id: "771".into(),
                live: false
            })
        );
        assert_eq!(room(r#"{"data":{"user":{"roomId":""}}}"#), None);
        assert_eq!(
            room(r#"{"data":{"user":{"roomId":"1/2"},"liveRoom":{"status":2}}}"#),
            None
        );
        assert_eq!(room(r#"{"statusCode":10202}"#), None);
    }
}
