//! Sources: where the media being clipped comes from.
//!
//! A source is either a local file (inspected with ffprobe, see
//! [`super::media::Media`]) or an online video (inspected with yt-dlp, see
//! [`RemoteMediaInfo`]). [`MediaSource`] unifies them so the rest of Cliptera
//! (timeline, clip range, later playback) doesn't care where the media came
//! from.
//!
//! Platform detection ([`SourceUrl::parse`]) is purely offline string work.
//! It says which service a URL points to, never that the video exists; only
//! inspection (yt-dlp) can confirm that.

use std::fmt;

use thiserror::Error;
use url::{Host, Url};

use super::media::Media;
use super::time::Timecode;

/// The online platforms Cliptera advertises and recognises by URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourcePlatform {
    YouTube,
    Twitch,
    Kick,
    TikTok,
    Instagram,
    Facebook,
    /// A well-formed URL on a site Cliptera doesn't specifically recognise.
    /// yt-dlp may still support it; validation decides.
    Unknown,
}

impl SourcePlatform {
    /// Every recognised platform, in display order.
    pub const KNOWN: [SourcePlatform; 6] = [
        SourcePlatform::YouTube,
        SourcePlatform::Twitch,
        SourcePlatform::Kick,
        SourcePlatform::TikTok,
        SourcePlatform::Instagram,
        SourcePlatform::Facebook,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SourcePlatform::YouTube => "YouTube",
            SourcePlatform::Twitch => "Twitch",
            SourcePlatform::Kick => "Kick",
            SourcePlatform::TikTok => "TikTok",
            SourcePlatform::Instagram => "Instagram",
            SourcePlatform::Facebook => "Facebook",
            SourcePlatform::Unknown => "Unknown platform",
        }
    }

    /// Registrable domains owned by the platform. A host matches if it is
    /// one of these or a subdomain of one (`m.youtube.com`, `clips.twitch.tv`).
    fn domains(self) -> &'static [&'static str] {
        match self {
            SourcePlatform::YouTube => &["youtube.com", "youtu.be", "youtube-nocookie.com"],
            SourcePlatform::Twitch => &["twitch.tv"],
            SourcePlatform::Kick => &["kick.com"],
            SourcePlatform::TikTok => &["tiktok.com"],
            SourcePlatform::Instagram => &["instagram.com", "instagr.am"],
            SourcePlatform::Facebook => &["facebook.com", "fb.watch", "fb.com"],
            SourcePlatform::Unknown => &[],
        }
    }

    /// Detects the platform from a host name (case-insensitive).
    pub fn from_host(host: &str) -> SourcePlatform {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        Self::KNOWN
            .into_iter()
            .find(|platform| {
                platform.domains().iter().any(|domain| {
                    host == *domain
                        || host
                            .strip_suffix(domain)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                })
            })
            .unwrap_or(SourcePlatform::Unknown)
    }

    /// Maps a yt-dlp extractor key (`Youtube`, `TwitchVod`, `Kick`, …) to a
    /// platform.
    pub fn from_extractor(extractor: &str) -> SourcePlatform {
        let key = extractor.to_ascii_lowercase();
        if key.starts_with("youtube") {
            SourcePlatform::YouTube
        } else if key.starts_with("twitch") {
            SourcePlatform::Twitch
        } else if key.starts_with("kick") {
            SourcePlatform::Kick
        } else if key.starts_with("tiktok") {
            SourcePlatform::TikTok
        } else if key.starts_with("instagram") {
            SourcePlatform::Instagram
        } else if key.starts_with("facebook") {
            SourcePlatform::Facebook
        } else {
            SourcePlatform::Unknown
        }
    }
}

impl fmt::Display for SourcePlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Why text typed into the Source URL field isn't a usable URL.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UrlError {
    #[error("no URL entered")]
    Empty,
    #[error("not a valid URL: {0}")]
    Malformed(String),
    #[error("only http and https links are supported (got {0}:)")]
    UnsupportedScheme(String),
}

impl UrlError {
    /// As the window says it, wherever a link is typed.
    pub fn user_message(&self) -> String {
        match self {
            UrlError::Empty => "No URL entered".into(),
            UrlError::Malformed(reason) => format!("Not a valid URL: {reason}"),
            UrlError::UnsupportedScheme(scheme) => {
                format!("Only http and https links are supported (got {scheme}:)")
            }
        }
    }
}

/// A syntactically valid web URL and the platform it points to.
///
/// Construction only checks syntax and recognises the host. It never touches
/// the network and makes no claim that the video exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceUrl {
    url: Url,
    platform: SourcePlatform,
}

impl SourceUrl {
    /// Parses user input. A missing scheme is treated as `https://`, so
    /// `youtu.be/abc` is accepted.
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(UrlError::Empty);
        }
        if input.chars().any(char::is_whitespace) {
            return Err(UrlError::Malformed("it contains spaces".into()));
        }
        let with_scheme;
        let candidate = if input.contains("://") {
            input
        } else {
            with_scheme = format!("https://{input}");
            &with_scheme
        };
        let url = Url::parse(candidate).map_err(|err| UrlError::Malformed(err.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(UrlError::UnsupportedScheme(url.scheme().to_owned()));
        }
        let platform = match url.host() {
            Some(Host::Domain(domain)) => {
                if !domain.contains('.') {
                    return Err(UrlError::Malformed(format!(
                        "\"{domain}\" is not a complete web address"
                    )));
                }
                SourcePlatform::from_host(domain)
            }
            Some(Host::Ipv4(_) | Host::Ipv6(_)) => SourcePlatform::Unknown,
            None => return Err(UrlError::Malformed("it has no host name".into())),
        };
        Ok(Self { url, platform })
    }

    pub fn platform(&self) -> SourcePlatform {
        self.platform
    }

    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }

    pub fn host(&self) -> &str {
        self.url.host_str().unwrap_or_default()
    }
}

impl fmt::Display for SourceUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Live state as reported by yt-dlp's `live_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveStatus {
    NotLive,
    /// Currently streaming; the duration keeps growing.
    IsLive,
    /// Scheduled but not started.
    IsUpcoming,
    /// A finished stream that is now a VOD.
    WasLive,
    /// Stream ended, VOD still processing.
    PostLive,
    #[default]
    Unknown,
}

impl LiveStatus {
    pub fn from_yt_dlp(value: &str) -> LiveStatus {
        match value {
            "not_live" => LiveStatus::NotLive,
            "is_live" => LiveStatus::IsLive,
            "is_upcoming" => LiveStatus::IsUpcoming,
            "was_live" => LiveStatus::WasLive,
            "post_live" => LiveStatus::PostLive,
            _ => LiveStatus::Unknown,
        }
    }
}

/// What yt-dlp reported about an online video. `None` means the extractor
/// didn't provide the value; nothing is guessed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteMediaInfo {
    pub id: Option<String>,
    pub title: Option<String>,
    /// yt-dlp extractor key, e.g. `Youtube`, `TwitchVod`, `Generic`.
    pub extractor: Option<String>,
    pub webpage_url: Option<String>,
    pub duration: Option<Timecode>,
    pub live_status: LiveStatus,
    pub uploader: Option<String>,
    pub channel: Option<String>,
    /// Thumbnail URL. Not downloaded by Cliptera yet.
    pub thumbnail: Option<String>,
    /// Resolution of the best format yt-dlp selected.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub format_count: usize,
    /// Whether the site sends the video's sound. `Some(false)` when every
    /// format it offers is marked as having none, as Instagram does with some
    /// posts: no download can then have sound.
    pub sound: Option<bool>,
}

impl RemoteMediaInfo {
    pub fn is_live(&self) -> bool {
        self.live_status == LiveStatus::IsLive
    }

    pub fn resolution(&self) -> Option<(u32, u32)> {
        Some((self.width?, self.height?))
    }
}

/// A validated online source.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteMediaSource {
    pub url: SourceUrl,
    /// Platform from yt-dlp's extractor, or from the URL if the extractor is
    /// generic.
    pub platform: SourcePlatform,
    pub metadata: RemoteMediaInfo,
}

impl RemoteMediaSource {
    pub fn new(url: SourceUrl, metadata: RemoteMediaInfo) -> Self {
        let from_extractor = metadata
            .extractor
            .as_deref()
            .map_or(SourcePlatform::Unknown, SourcePlatform::from_extractor);
        let platform = match from_extractor {
            SourcePlatform::Unknown => url.platform(),
            known => known,
        };
        Self {
            url,
            platform,
            metadata,
        }
    }
}

/// The media Cliptera is working on, from disk or online.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaSource {
    Local(Media),
    Remote(RemoteMediaSource),
}

impl MediaSource {
    /// Human-readable name: the file name or the video title.
    pub fn title(&self) -> String {
        match self {
            MediaSource::Local(media) => media.file_name(),
            MediaSource::Remote(remote) => remote
                .metadata
                .title
                .clone()
                .unwrap_or_else(|| remote.url.to_string()),
        }
    }

    /// Total length, if known. A live stream has no fixed duration.
    pub fn duration(&self) -> Option<Timecode> {
        match self {
            MediaSource::Local(media) => media.duration,
            MediaSource::Remote(remote) if remote.metadata.is_live() => None,
            MediaSource::Remote(remote) => remote.metadata.duration,
        }
    }

    pub fn resolution(&self) -> Option<(u32, u32)> {
        match self {
            MediaSource::Local(media) => media.resolution(),
            MediaSource::Remote(remote) => remote.metadata.resolution(),
        }
    }

    /// `None` for local files.
    pub fn platform(&self) -> Option<SourcePlatform> {
        match self {
            MediaSource::Local(_) => None,
            MediaSource::Remote(remote) => Some(remote.platform),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, MediaSource::Remote(remote) if remote.metadata.is_live())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::media::tests::bare_media;

    fn platform(input: &str) -> SourcePlatform {
        SourceUrl::parse(input)
            .unwrap_or_else(|err| panic!("{input}: {err}"))
            .platform()
    }

    #[test]
    fn detects_youtube() {
        assert_eq!(
            platform("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            platform("https://youtube.com/shorts/abc123"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            platform("https://m.youtube.com/watch?v=x"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            platform("https://music.youtube.com/watch?v=x"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            platform("https://youtu.be/dQw4w9WgXcQ?t=42"),
            SourcePlatform::YouTube
        );
        assert_eq!(platform("youtu.be/dQw4w9WgXcQ"), SourcePlatform::YouTube);
        assert_eq!(
            platform("HTTPS://WWW.YOUTUBE.COM/watch?v=x"),
            SourcePlatform::YouTube
        );
    }

    #[test]
    fn detects_twitch_and_kick() {
        assert_eq!(
            platform("https://www.twitch.tv/videos/123456789"),
            SourcePlatform::Twitch
        );
        assert_eq!(
            platform("https://clips.twitch.tv/SomeClipSlug"),
            SourcePlatform::Twitch
        );
        assert_eq!(platform("twitch.tv/somechannel"), SourcePlatform::Twitch);
        assert_eq!(
            platform("https://kick.com/somechannel/videos/abc"),
            SourcePlatform::Kick
        );
    }

    #[test]
    fn detects_tiktok_instagram_facebook() {
        assert_eq!(
            platform("https://www.tiktok.com/@user/video/123"),
            SourcePlatform::TikTok
        );
        assert_eq!(
            platform("https://vm.tiktok.com/ZMabc/"),
            SourcePlatform::TikTok
        );
        assert_eq!(
            platform("https://www.instagram.com/reel/Cabc/"),
            SourcePlatform::Instagram
        );
        assert_eq!(
            platform("https://www.facebook.com/watch/?v=123"),
            SourcePlatform::Facebook
        );
        assert_eq!(
            platform("https://fb.watch/abcDEF/"),
            SourcePlatform::Facebook
        );
    }

    #[test]
    fn unknown_domains_are_unknown_not_errors() {
        assert_eq!(platform("https://vimeo.com/123"), SourcePlatform::Unknown);
        assert_eq!(
            platform("https://example.org/video.mp4"),
            SourcePlatform::Unknown
        );
        assert_eq!(
            platform("http://192.168.1.10/stream"),
            SourcePlatform::Unknown
        );
    }

    #[test]
    fn lookalike_hosts_are_not_recognised() {
        assert_eq!(
            platform("https://notyoutube.com/watch"),
            SourcePlatform::Unknown
        );
        assert_eq!(
            platform("https://youtube.com.evil.example/watch"),
            SourcePlatform::Unknown
        );
        assert_eq!(platform("https://mykick.com/x"), SourcePlatform::Unknown);
        assert_eq!(
            platform("https://example.com/youtube.com"),
            SourcePlatform::Unknown
        );
    }

    #[test]
    fn malformed_input_is_rejected() {
        assert_eq!(SourceUrl::parse(""), Err(UrlError::Empty));
        assert_eq!(SourceUrl::parse("   "), Err(UrlError::Empty));
        assert!(matches!(
            SourceUrl::parse("not a url"),
            Err(UrlError::Malformed(_))
        ));
        assert!(matches!(
            SourceUrl::parse("https://"),
            Err(UrlError::Malformed(_))
        ));
        assert!(matches!(
            SourceUrl::parse("localhost"),
            Err(UrlError::Malformed(_))
        ));
        assert!(matches!(
            SourceUrl::parse("https://exa mple.com"),
            Err(UrlError::Malformed(_))
        ));
        assert!(matches!(
            SourceUrl::parse("http://[::1"),
            Err(UrlError::Malformed(_))
        ));
        assert_eq!(
            SourceUrl::parse("ftp://example.com/video.mp4"),
            Err(UrlError::UnsupportedScheme("ftp".into()))
        );
        assert_eq!(
            SourceUrl::parse("file:///home/me/video.mp4"),
            Err(UrlError::UnsupportedScheme("file".into()))
        );
    }

    #[test]
    fn parsed_url_is_normalised() {
        let url = SourceUrl::parse("  youtu.be/abc  ").unwrap();
        assert_eq!(url.as_str(), "https://youtu.be/abc");
        assert_eq!(url.host(), "youtu.be");
    }

    #[test]
    fn extractor_keys_map_to_platforms() {
        assert_eq!(
            SourcePlatform::from_extractor("Youtube"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            SourcePlatform::from_extractor("youtube:tab"),
            SourcePlatform::YouTube
        );
        assert_eq!(
            SourcePlatform::from_extractor("TwitchVod"),
            SourcePlatform::Twitch
        );
        assert_eq!(SourcePlatform::from_extractor("Kick"), SourcePlatform::Kick);
        assert_eq!(
            SourcePlatform::from_extractor("TikTok"),
            SourcePlatform::TikTok
        );
        assert_eq!(
            SourcePlatform::from_extractor("Instagram"),
            SourcePlatform::Instagram
        );
        assert_eq!(
            SourcePlatform::from_extractor("FacebookReel"),
            SourcePlatform::Facebook
        );
        assert_eq!(
            SourcePlatform::from_extractor("Generic"),
            SourcePlatform::Unknown
        );
    }

    #[test]
    fn remote_platform_prefers_extractor_then_url() {
        let url = SourceUrl::parse("https://youtu.be/abc").unwrap();
        let generic = RemoteMediaInfo {
            extractor: Some("Generic".into()),
            ..RemoteMediaInfo::default()
        };
        assert_eq!(
            RemoteMediaSource::new(url.clone(), generic).platform,
            SourcePlatform::YouTube
        );
        let twitch = RemoteMediaInfo {
            extractor: Some("TwitchVod".into()),
            ..RemoteMediaInfo::default()
        };
        assert_eq!(
            RemoteMediaSource::new(url, twitch).platform,
            SourcePlatform::Twitch
        );
    }

    #[test]
    fn media_source_unifies_local_and_remote() {
        let local = MediaSource::Local(bare_media("/v/recording.mkv", 2_538_240));
        assert_eq!(local.title(), "recording.mkv");
        assert_eq!(local.duration(), Some(Timecode::from_millis(2_538_240)));
        assert_eq!(local.platform(), None);
        assert!(!local.is_live());

        let url = SourceUrl::parse("https://www.twitch.tv/videos/1").unwrap();
        let vod = MediaSource::Remote(RemoteMediaSource::new(
            url.clone(),
            RemoteMediaInfo {
                title: Some("Stream VOD".into()),
                duration: Some(Timecode::from_millis(5_534_000)),
                live_status: LiveStatus::WasLive,
                width: Some(1920),
                height: Some(1080),
                ..RemoteMediaInfo::default()
            },
        ));
        assert_eq!(vod.title(), "Stream VOD");
        assert_eq!(vod.duration(), Some(Timecode::from_millis(5_534_000)));
        assert_eq!(vod.platform(), Some(SourcePlatform::Twitch));
        assert_eq!(vod.resolution(), Some((1920, 1080)));

        let live = MediaSource::Remote(RemoteMediaSource::new(
            url,
            RemoteMediaInfo {
                live_status: LiveStatus::IsLive,
                duration: Some(Timecode::from_millis(1_000)),
                ..RemoteMediaInfo::default()
            },
        ));
        assert!(live.is_live());
        assert_eq!(live.duration(), None, "a live stream has no fixed duration");
        assert_eq!(live.title(), "https://www.twitch.tv/videos/1");
    }

    #[test]
    fn live_status_parsing() {
        assert_eq!(LiveStatus::from_yt_dlp("is_live"), LiveStatus::IsLive);
        assert_eq!(LiveStatus::from_yt_dlp("was_live"), LiveStatus::WasLive);
        assert_eq!(LiveStatus::from_yt_dlp("not_live"), LiveStatus::NotLive);
        assert_eq!(LiveStatus::from_yt_dlp("something"), LiveStatus::Unknown);
    }
}
