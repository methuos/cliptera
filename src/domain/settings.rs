//! Settings: user preferences persisted between sessions.
//!
//! Every struct uses `#[serde(default)]` so that settings files written by an
//! older version (missing fields) still load, and unknown fields written by a
//! newer version are ignored.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::captions::{CaptionStyle, ClipLayout};
use super::clip::RenderMode;
use super::studio::StudioCrop;

/// How the window looks. Light and Dark are solid; the other four paint the
/// window with a gradient and are dark underneath.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Light,
    /// Settings saved while "System" (follow the desktop) was a choice open
    /// in Dark, so that the rest of the file is still read.
    #[default]
    #[serde(alias = "system")]
    Dark,
    Crimson,
    Neon,
    Obsidian,
    Emerald,
}

impl ThemeMode {
    /// In the order of the Settings gallery.
    pub const ALL: [Self; 6] = [
        Self::Light,
        Self::Dark,
        Self::Crimson,
        Self::Neon,
        Self::Obsidian,
        Self::Emerald,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    #[default]
    Best,
    P2160p,
    P1080p60,
    P1080p,
    P720p,
    P480p,
}

impl VideoQuality {
    pub const ALL: [Self; 6] = [
        Self::Best,
        Self::P2160p,
        Self::P1080p60,
        Self::P1080p,
        Self::P720p,
        Self::P480p,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Best => "Best available",
            Self::P2160p => "4K",
            Self::P1080p60 => "1080p60",
            Self::P1080p => "1080p",
            Self::P720p => "720p",
            Self::P480p => "480p",
        }
    }

    pub const fn yt_dlp_format(self) -> Option<&'static str> {
        match self {
            Self::Best => None,
            Self::P2160p => Some("bv*[height<=2160]+ba/b[height<=2160]"),
            Self::P1080p60 => Some("bv*[height<=1080][fps<=60]+ba/b[height<=1080][fps<=60]"),
            Self::P1080p => Some("bv*[height<=1080]+ba/b[height<=1080]"),
            Self::P720p => Some("bv*[height<=720]+ba/b[height<=720]"),
            Self::P480p => Some("bv*[height<=480]+ba/b[height<=480]"),
        }
    }

    /// Format used for live playback and recording. A single muxed stream is
    /// preferred; YouTube's live streams only come as separate video and
    /// audio, which are then taken together.
    pub const fn mpv_live_format(self) -> &'static str {
        match self {
            Self::Best => "best/bv*+ba",
            // 4K is transfer-only. Embedded playback stays capped at 1080p.
            Self::P2160p | Self::P1080p => {
                "best[height<=1080]/bv*[height<=1080]+ba/best/bv*+ba"
            }
            Self::P1080p60 => {
                "best[height<=1080][fps<=60]/bv*[height<=1080][fps<=60]+ba/best[height<=1080]/bv*[height<=1080]+ba/best/bv*+ba"
            }
            Self::P720p => "best[height<=720]/bv*[height<=720]+ba/best/bv*+ba",
            Self::P480p => "best[height<=480]/bv*[height<=480]+ba/best/bv*+ba",
        }
    }

    /// Format used for non-live online playback. YouTube commonly exposes
    /// high-quality video and audio as separate adaptive streams, so unlike
    /// live capture this deliberately allows video+audio pairs. Each choice
    /// ends with an unrestricted fallback so playback does not fail merely
    /// because a particular resolution/fps combination is absent.
    pub const fn mpv_vod_format(self) -> &'static str {
        match self {
            Self::Best | Self::P2160p => {
                "bestvideo[height<=1080]+bestaudio/best[height<=1080]/bestvideo+bestaudio/best"
            }
            Self::P1080p60 => {
                "bestvideo[height<=1080][fps<=60]+bestaudio/best[height<=1080][fps<=60]/bestvideo[height<=1080]+bestaudio/best[height<=1080]/bestvideo+bestaudio/best"
            }
            Self::P1080p => {
                "bestvideo[height<=1080]+bestaudio/best[height<=1080]/bestvideo+bestaudio/best"
            }
            Self::P720p => {
                "bestvideo[height<=720]+bestaudio/best[height<=720]/bestvideo+bestaudio/best"
            }
            Self::P480p => {
                "bestvideo[height<=480]+bestaudio/best[height<=480]/bestvideo+bestaudio/best"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub quality: VideoQuality,
    pub audio_only: bool,
    pub vertical: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSettings {
    /// Where rendered clips and online downloads go. `None` means use the
    /// source folder for local clips and the user's Downloads folder online.
    pub directory: Option<PathBuf>,
    pub default_mode: RenderMode,
}

/// What is spoken, and so what the subtitles say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleLanguage {
    /// Arabic or English, decided from the speech.
    #[default]
    Auto,
    // The alias is a removed choice that saved settings may still name.
    #[serde(alias = "arabic_to_english")]
    Arabic,
    English,
}

impl SubtitleLanguage {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Arabic, Self::English];

    /// The code whisper.cpp takes.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Arabic => "ar",
            Self::English => "en",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Arabic => "Arabic",
            Self::English => "English",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutMode {
    /// One video without its quiet pauses.
    #[default]
    Pauses,
    /// Several videos of a chosen length, with nothing removed.
    ByTime,
    /// The whole video with its subtitles, nothing removed.
    Whole,
}

impl CutMode {
    pub const ALL: [Self; 3] = [Self::Pauses, Self::ByTime, Self::Whole];

    /// What its button says.
    pub fn action(self) -> &'static str {
        match self {
            Self::Pauses => "Auto cut",
            Self::ByTime => "Cut video",
            Self::Whole => "Save with subtitles",
        }
    }
}

/// Choices on the Auto Cut page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoEditSettings {
    pub cut: CutMode,
    /// Length of each part when cutting by time.
    pub part_seconds: u32,
    pub layout: ClipLayout,
    pub subtitles: bool,
    pub captions: CaptionStyle,
    pub language: SubtitleLanguage,
    pub normalize_audio: bool,
}

impl AutoEditSettings {
    /// Subtitles only always has them.
    pub fn wants_subtitles(&self) -> bool {
        self.subtitles || self.cut == CutMode::Whole
    }
}

impl Default for AutoEditSettings {
    fn default() -> Self {
        Self {
            cut: CutMode::default(),
            part_seconds: 60,
            layout: ClipLayout::default(),
            subtitles: true,
            captions: CaptionStyle::default(),
            language: SubtitleLanguage::default(),
            normalize_audio: true,
        }
    }
}

/// Optional explicit paths to external tools. `None` means "look on PATH".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolPaths {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub yt_dlp: Option<PathBuf>,
}

/// A video or link opened before.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Recent {
    /// A path, or a link.
    pub target: String,
    pub title: String,
}

impl Recent {
    /// How many are remembered.
    pub const MOST: usize = 12;

    pub fn is_link(&self) -> bool {
        self.target.starts_with("https://") || self.target.starts_with("http://")
    }
}

/// How the window was left. Sizes are in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// `None` until it has been closed once.
    pub size: Option<(f32, f32)>,
    pub maximized: bool,
    pub terminal: bool,
    /// Dragged to this; 0 lets it fit by itself.
    pub terminal_height: f32,
    pub volume: f32,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            size: None,
            maximized: false,
            terminal: true,
            terminal_height: 0.0,
            volume: 1.0,
        }
    }
}

impl WindowSettings {
    /// Within reason, however the file was edited.
    pub fn checked(self) -> Self {
        let sane =
            |(w, h): &(f32, f32)| (480.0..=16_384.0).contains(w) && (360.0..=16_384.0).contains(h);
        Self {
            size: self.size.filter(sane),
            terminal_height: match self.terminal_height {
                h if (0.0..=8_192.0).contains(&h) => h,
                _ => 0.0,
            },
            volume: match self.volume {
                v if (0.0..=1.0).contains(&v) => v,
                _ => 1.0,
            },
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub theme: ThemeMode,
    /// Drawn on Studio exports; empty draws nothing.
    pub username: String,
    /// The welcome screen has been answered or skipped.
    pub username_asked: bool,
    /// The last webcam box used in Studio.
    pub studio_crop: StudioCrop,
    pub output: OutputSettings,
    pub download: DownloadSettings,
    pub auto_edit: AutoEditSettings,
    pub tools: ToolPaths,
    pub window: WindowSettings,
    /// Newest first.
    pub recent: Vec<Recent>,
    pub updates: UpdateSettings,
}

/// Updates of Cliptera itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look for a newer Cliptera when it starts, at most once a day.
    pub automatic: bool,
    /// When it last looked, in seconds since 1970.
    pub last_check: Option<u64>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            automatic: true,
            last_check: None,
        }
    }
}

impl Settings {
    pub const SCHEMA_VERSION: u32 = 3;

    /// Puts what was just opened first.
    pub fn remember(&mut self, opened: Recent) {
        self.recent.retain(|known| known.target != opened.target);
        self.recent.insert(0, opened);
        self.recent.truncate(Recent::MOST);
    }

    /// Brings settings saved by an earlier version up to date.
    pub fn migrate(&mut self) {
        // Fast Copy was the default, and refused clips whose start wasn't next
        // to a keyframe. Auto copies just the same where that is exact.
        if self.schema_version < 3 && self.output.default_mode == RenderMode::StreamCopy {
            self.output.default_mode = RenderMode::Auto;
        }
        self.schema_version = Self::SCHEMA_VERSION;
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            theme: ThemeMode::default(),
            username: String::new(),
            username_asked: false,
            studio_crop: StudioCrop::default(),
            output: OutputSettings::default(),
            download: DownloadSettings::default(),
            auto_edit: AutoEditSettings::default(),
            tools: ToolPaths::default(),
            window: WindowSettings::default(),
            recent: Vec::new(),
            updates: UpdateSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_json() {
        let settings = Settings {
            theme: ThemeMode::Dark,
            output: OutputSettings {
                directory: Some(PathBuf::from("/tmp/clips")),
                default_mode: RenderMode::Accurate,
            },
            tools: ToolPaths {
                ffmpeg: Some(PathBuf::from("/opt/ffmpeg/bin/ffmpeg")),
                ffprobe: None,
                yt_dlp: Some(PathBuf::from("/opt/bin/yt-dlp")),
            },
            studio_crop: StudioCrop::new(0.1, 0.2, 0.3, 0.4),
            ..Settings::default()
        };
        let json = serde_json::to_string_pretty(&settings).unwrap();
        assert!(json.contains("\"theme\": \"dark\""));
        assert!(json.contains("\"default_mode\": \"accurate\""));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn settings_from_before_updates_look_for_them() {
        let old: Settings = serde_json::from_str(r#"{"schema_version":3}"#).unwrap();
        assert!(old.updates.automatic);
        assert_eq!(old.updates.last_check, None);
    }

    #[test]
    fn the_old_default_render_mode_is_replaced_once() {
        let load = |json: &str| {
            let mut settings: Settings = serde_json::from_str(json).unwrap();
            settings.migrate();
            settings
        };
        let old = load(r#"{"schema_version":2,"output":{"default_mode":"stream_copy"}}"#);
        assert_eq!(old.output.default_mode, RenderMode::Auto);
        assert_eq!(old.schema_version, Settings::SCHEMA_VERSION);
        let chosen = load(r#"{"schema_version":2,"output":{"default_mode":"accurate"}}"#);
        assert_eq!(chosen.output.default_mode, RenderMode::Accurate);
        // Chosen since: kept.
        let new = load(r#"{"schema_version":3,"output":{"default_mode":"stream_copy"}}"#);
        assert_eq!(new.output.default_mode, RenderMode::StreamCopy);
    }

    #[test]
    fn what_was_opened_last_comes_first_and_only_once() {
        let mut settings = Settings::default();
        let open = |settings: &mut Settings, target: &str| {
            settings.remember(Recent {
                target: target.to_owned(),
                title: format!("title of {target}"),
            })
        };
        for n in 0..20 {
            open(&mut settings, &format!("/v/{n}.mp4"));
        }
        open(&mut settings, "/v/15.mp4");
        open(&mut settings, "https://kick.com/a");
        assert_eq!(settings.recent.len(), Recent::MOST);
        let first: Vec<_> = settings.recent.iter().take(4).collect();
        assert!(first[0].is_link() && !first[1].is_link());
        assert_eq!(
            first.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(),
            ["https://kick.com/a", "/v/15.mp4", "/v/19.mp4", "/v/18.mp4"]
        );
    }

    #[test]
    fn a_window_is_never_lost_to_a_strange_size() {
        let odd = WindowSettings {
            size: Some((3.0, f32::NAN)),
            terminal_height: -5.0,
            volume: 7.0,
            terminal: false,
            maximized: true,
        }
        .checked();
        assert_eq!(
            odd,
            WindowSettings {
                terminal: false,
                maximized: true,
                ..Default::default()
            }
        );
        let fine = WindowSettings {
            size: Some((968.0, 1050.0)),
            volume: 0.4,
            ..Default::default()
        };
        assert_eq!(fine.checked(), fine);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let settings: Settings = serde_json::from_str(r#"{ "theme": "light" }"#).unwrap();
        assert_eq!(settings.theme, ThemeMode::Light);
        assert_eq!(settings.output, OutputSettings::default());
        assert_eq!(settings.download, DownloadSettings::default());
        assert_eq!(settings.schema_version, Settings::SCHEMA_VERSION);
        assert!(settings.username.is_empty() && !settings.username_asked);
        assert_eq!(settings.studio_crop, StudioCrop::default());
    }

    #[test]
    fn removed_auto_edit_choices_still_load() {
        let settings: Settings = serde_json::from_str(
            r#"{ "auto_edit": { "pauses": "tight", "layout": "face_cam",
                 "captions": "off", "language": "arabic_to_english" } }"#,
        )
        .unwrap();
        assert_eq!(settings.auto_edit.layout, ClipLayout::Blur);
        assert_eq!(settings.auto_edit.captions, CaptionStyle::Clean);
        assert_eq!(settings.auto_edit.language, SubtitleLanguage::Arabic);
    }

    #[test]
    fn phase_2_settings_files_still_load() {
        // Written before yt-dlp existed: the new field defaults to PATH lookup.
        let settings: Settings =
            serde_json::from_str(r#"{ "tools": { "ffmpeg": null, "ffprobe": "/x/ffprobe" } }"#)
                .unwrap();
        assert_eq!(settings.tools.ffprobe, Some(PathBuf::from("/x/ffprobe")));
        assert_eq!(settings.tools.yt_dlp, None);
    }

    #[test]
    fn download_settings_round_trip() {
        let settings = Settings {
            download: DownloadSettings {
                quality: VideoQuality::P720p,
                audio_only: true,
                vertical: false,
            },
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.download, settings.download);
        assert!(VideoQuality::P720p
            .yt_dlp_format()
            .unwrap()
            .contains("height<=720"));
        assert_eq!(VideoQuality::Best.yt_dlp_format(), None);
    }

    #[test]
    fn live_quality_formats_follow_the_selector() {
        assert_eq!(VideoQuality::Best.mpv_live_format(), "best/bv*+ba");
        for quality in VideoQuality::ALL {
            // Muxed first, separate video and audio otherwise.
            let format = quality.mpv_live_format();
            assert!(format.starts_with("best"), "{format}");
            assert!(format.ends_with("/bv*+ba"), "{format}");
        }
        assert!(VideoQuality::P2160p
            .yt_dlp_format()
            .is_some_and(|format| format.contains("height<=2160")));
        assert!(VideoQuality::P2160p
            .mpv_live_format()
            .contains("height<=1080"));
        assert!(VideoQuality::P1080p60
            .mpv_live_format()
            .contains("height<=1080"));
        assert!(VideoQuality::P1080p60.mpv_live_format().contains("fps<=60"));
        assert!(VideoQuality::P720p
            .mpv_live_format()
            .contains("height<=720"));
        assert!(VideoQuality::P480p
            .mpv_live_format()
            .contains("height<=480"));
        assert!(VideoQuality::Best.mpv_vod_format().contains("bestvideo"));
        assert!(VideoQuality::Best.mpv_vod_format().contains("bestaudio"));
        assert!(VideoQuality::P720p.mpv_vod_format().contains("height<=720"));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let settings: Settings =
            serde_json::from_str(r#"{ "theme": "dark", "from_the_future": 1 }"#).unwrap();
        assert_eq!(settings.theme, ThemeMode::Dark);
    }

    #[test]
    fn invalid_values_are_rejected() {
        assert!(serde_json::from_str::<Settings>(r#"{ "theme": "sepia" }"#).is_err());
    }

    #[test]
    fn every_theme_round_trips_under_its_own_name() {
        for theme in ThemeMode::ALL {
            let settings = Settings {
                theme,
                ..Settings::default()
            };
            let json = serde_json::to_string(&settings).unwrap();
            let back: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(back.theme, theme);
        }
        let json = serde_json::to_string(&Settings {
            theme: ThemeMode::Emerald,
            ..Settings::default()
        })
        .unwrap();
        assert!(json.contains(r#""theme":"emerald""#), "{json}");
    }

    #[test]
    fn the_removed_system_theme_opens_dark_and_keeps_the_rest() {
        let settings: Settings =
            serde_json::from_str(r#"{ "theme": "system", "username": "@me" }"#).unwrap();
        assert_eq!(settings.theme, ThemeMode::Dark);
        assert_eq!(settings.username, "@me");
        // Saved again under the theme it is now.
        assert!(serde_json::to_string(&settings)
            .unwrap()
            .contains(r#""theme":"dark""#));
        assert_eq!(Settings::default().theme, ThemeMode::Dark);
    }
}
