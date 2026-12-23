//! Settings: what the Settings page sets, kept between sessions, and the
//! other pages' last choices, kept only while Cliptera runs.
//!
//! Every start is clean: the file holds the theme, the output folder, the
//! graphics card and update choices and each section's settings (Vertical, Edit
//! and Cuts & Subtitles), never what was opened, a page's last choices or how the
//! window was left. Those fields are
//! `#[serde(skip)]`: never written, and ignored in a file an older version
//! wrote. [`Settings::kept`] is what the file holds.
//!
//! Every struct uses `#[serde(default)]` so that settings files written by an
//! older version (missing fields) still load, and unknown fields written by a
//! newer version are ignored.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::captions::{CaptionBackground, CaptionLook, CaptionStyle, ClipLayout};
use super::clip::RenderMode;
use super::director::DirectorSettings;
use super::fonts::Fonts;
use super::studio::{CamCorners, StudioLayout};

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
    ///
    /// H.264 comes first: at the same size, YouTube would otherwise pick
    /// AV1, which only recent graphics cards decode and which costs the
    /// processor several times more. Only the preview is affected: clips of
    /// these videos are downloaded in their own quality.
    pub const fn mpv_vod_format(self) -> &'static str {
        match self {
            Self::Best | Self::P2160p | Self::P1080p => {
                "bestvideo[height<=1080][vcodec^=avc1]+bestaudio/bestvideo[height<=1080]+bestaudio/best[height<=1080]/bestvideo+bestaudio/best"
            }
            Self::P1080p60 => {
                "bestvideo[height<=1080][fps<=60][vcodec^=avc1]+bestaudio/bestvideo[height<=1080][fps<=60]+bestaudio/best[height<=1080][fps<=60]/bestvideo[height<=1080]+bestaudio/best[height<=1080]/bestvideo+bestaudio/best"
            }
            Self::P720p => {
                "bestvideo[height<=720][vcodec^=avc1]+bestaudio/bestvideo[height<=720]+bestaudio/best[height<=720]/bestvideo+bestaudio/best"
            }
            Self::P480p => {
                "bestvideo[height<=480][vcodec^=avc1]+bestaudio/bestvideo[height<=480]+bestaudio/best[height<=480]/bestvideo+bestaudio/best"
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
    /// Record plays the live stream it records.
    pub watch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSettings {
    /// Where rendered clips and online downloads go. `None` means use the
    /// source folder for local clips and the user's Downloads folder online.
    pub directory: Option<PathBuf>,
    /// The Clip page's last choice. Not saved.
    #[serde(skip)]
    pub default_mode: RenderMode,
}

/// What is spoken, and so what the subtitles say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleLanguage {
    /// Arabic or English, decided from the speech.
    #[default]
    Auto,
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
            Self::Pauses => "Cut pauses",
            Self::ByTime => "Cut video",
            Self::Whole => "Save with subtitles",
        }
    }
}

/// What a video's subtitles are made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleKind {
    /// What is sung: the lyrics pasted for it, each word timed by the voice.
    /// Without lyrics, what is heard.
    Song,
    /// What is said, heard in Arabic or English.
    #[default]
    Podcast,
}

/// Choices on the Cuts & Subtitles page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoEditSettings {
    pub cut: CutMode,
    /// Length of each part when cutting by time.
    pub part_seconds: u32,
    pub layout: ClipLayout,
    pub subtitles: bool,
    /// Song or podcast, when there are subtitles.
    pub kind: SubtitleKind,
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
            kind: SubtitleKind::default(),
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

/// A link opened before.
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

/// Settings → Vertical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioSettings {
    pub corners: CamCorners,
}

/// Settings → Edit: how the texts added in Edit look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditSettings {
    pub fonts: Fonts,
    /// What colour a new text is, `0xRRGGBB`.
    pub text_color: u32,
}

impl Default for EditSettings {
    fn default() -> Self {
        Self {
            fonts: Fonts::default(),
            text_color: 0xFFFFFF,
        }
    }
}

/// Settings → Cuts & Subtitles: how subtitles look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleSettings {
    pub background: CaptionBackground,
    pub fonts: Fonts,
    /// The letters' colour, `0xRRGGBB`; the background's own if `None`:
    /// white, or dark on a light box.
    pub text_color: Option<u32>,
}

impl SubtitleSettings {
    pub fn look(&self) -> CaptionLook {
        CaptionLook {
            background: self.background,
            fonts: self.fonts,
            color: self.text_color,
        }
    }
}

/// The language of the whole window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    English,
    Arabic,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::Arabic];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub theme: ThemeMode,
    pub language: Language,
    /// The webcams and gameplay last laid out on Vertical. Not saved.
    #[serde(skip)]
    pub studio_layout: StudioLayout,
    pub studio: StudioSettings,
    pub edit: EditSettings,
    pub subtitles: SubtitleSettings,
    pub output: OutputSettings,
    /// Video is decoded on the graphics card where it can be, which leaves
    /// the processor mostly free. Off, or where it can't, the processor
    /// decodes it.
    pub hardware_decoding: bool,
    /// Exports encode video on the graphics card where it can, several times
    /// faster. Off, or where it can't, the processor encodes it.
    pub hardware_encoding: bool,
    /// The Download and Record pages' last choices. Not saved.
    #[serde(skip)]
    pub download: DownloadSettings,
    /// The last choices on Cuts & Subtitles. Not saved.
    #[serde(skip)]
    pub auto_edit: AutoEditSettings,
    /// Speaker View's last choices. Kept with each project, not here.
    #[serde(skip)]
    pub director: DirectorSettings,
    pub tools: ToolPaths,
    /// Links opened since Cliptera started, newest first. Not saved.
    #[serde(skip)]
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
    /// 4: the other pages' choices, the window and what was opened are no
    /// longer saved.
    pub const SCHEMA_VERSION: u32 = 4;

    /// What the settings file holds of these settings: everything but the
    /// other pages' choices.
    pub fn kept(&self) -> Settings {
        Settings {
            studio_layout: StudioLayout::default(),
            output: OutputSettings {
                default_mode: RenderMode::default(),
                ..self.output.clone()
            },
            download: DownloadSettings::default(),
            auto_edit: AutoEditSettings::default(),
            director: DirectorSettings::default(),
            recent: Vec::new(),
            ..self.clone()
        }
    }

    /// Puts what was just opened first.
    pub fn remember(&mut self, opened: Recent) {
        self.recent.retain(|known| known.target != opened.target);
        self.recent.insert(0, opened);
        self.recent.truncate(Recent::MOST);
    }

    /// Brings settings saved by an earlier version up to date. Whatever such
    /// a file holds that is no longer saved was ignored when it was read.
    pub fn migrate(&mut self) {
        self.schema_version = Self::SCHEMA_VERSION;
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            theme: ThemeMode::default(),
            language: Language::default(),
            studio_layout: StudioLayout::default(),
            studio: StudioSettings::default(),
            edit: EditSettings::default(),
            subtitles: SubtitleSettings::default(),
            output: OutputSettings::default(),
            hardware_decoding: true,
            hardware_encoding: true,
            download: DownloadSettings::default(),
            auto_edit: AutoEditSettings::default(),
            director: DirectorSettings::default(),
            tools: ToolPaths::default(),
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
            language: Language::Arabic,
            edit: EditSettings {
                fonts: Fonts {
                    latin: crate::domain::fonts::LatinFont::Anton,
                    arabic: crate::domain::fonts::ArabicFont::Cairo,
                },
                text_color: 0xFFE52C,
            },
            output: OutputSettings {
                directory: Some(PathBuf::from("/tmp/clips")),
                ..OutputSettings::default()
            },
            hardware_decoding: false,
            hardware_encoding: false,
            tools: ToolPaths {
                ffmpeg: Some(PathBuf::from("/opt/ffmpeg/bin/ffmpeg")),
                ffprobe: None,
                yt_dlp: Some(PathBuf::from("/opt/bin/yt-dlp")),
            },
            ..Settings::default()
        };
        let json = serde_json::to_string_pretty(&settings).unwrap();
        assert!(json.contains("\"theme\": \"dark\""));
        assert!(json.contains("\"language\": \"arabic\""));
        assert!(json.contains("\"hardware_decoding\": false"));
        assert!(json.contains("\"hardware_encoding\": false"));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn only_what_the_settings_page_sets_is_written() {
        let mut layout = StudioLayout::default();
        layout.add_cam();
        let mut settings = Settings {
            studio: StudioSettings {
                corners: CamCorners::Rounded,
            },
            subtitles: SubtitleSettings {
                background: CaptionBackground::Light,
                ..SubtitleSettings::default()
            },
            hardware_decoding: false,
            studio_layout: layout,
            output: OutputSettings {
                directory: Some(PathBuf::from("/v")),
                default_mode: RenderMode::Accurate,
            },
            download: DownloadSettings {
                quality: VideoQuality::P720p,
                audio_only: true,
                vertical: true,
                watch: true,
            },
            auto_edit: AutoEditSettings {
                part_seconds: 90,
                ..AutoEditSettings::default()
            },
            ..Settings::default()
        };
        settings.remember(Recent {
            target: "https://kick.com/a".into(),
            title: "A".into(),
        });
        let json = serde_json::to_string(&settings).unwrap();
        for gone in [
            "studio_layout",
            "cams",
            "default_mode",
            "download",
            "auto_edit",
            "recent",
            "window",
            "kick.com",
        ] {
            assert!(!json.contains(gone), "{gone} in {json}");
        }
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings.kept());
        assert_ne!(back, settings);
        assert_eq!(back.studio.corners, CamCorners::Rounded);
        assert_eq!(back.subtitles.background, CaptionBackground::Light);
        assert_eq!(back.output.directory, Some(PathBuf::from("/v")));
        assert!(!back.hardware_decoding, "Settings' own choice is kept");
    }

    #[test]
    fn a_file_from_before_clean_starts_opens_clean() {
        let mut old: Settings = serde_json::from_str(
            r#"{
                "schema_version": 3, "theme": "emerald", "username": "@me",
                "username_asked": true,
                "studio_crop": {"x": 0.8, "y": 0.0, "width": 0.17, "height": 0.21},
                "output": {"directory": "/home/me/Videos", "default_mode": "accurate"},
                "download": {"quality": "p720p", "audio_only": true},
                "auto_edit": {"layout": "face_cam", "captions": "off", "part_seconds": 30},
                "window": {"size": [960.0, 700.0], "maximized": true, "volume": 0.3},
                "recent": [{"target": "https://kick.com/a", "title": "A"}],
                "updates": {"automatic": false, "last_check": 1796339755}
            }"#,
        )
        .unwrap();
        assert_eq!(old.schema_version, 3);
        // The username drawn on 9:16 clips is gone; saved again, it goes.
        assert!(!serde_json::to_string(&old).unwrap().contains("username"));
        old.migrate();
        assert_eq!(
            old,
            Settings {
                theme: ThemeMode::Emerald,
                output: OutputSettings {
                    directory: Some(PathBuf::from("/home/me/Videos")),
                    ..OutputSettings::default()
                },
                updates: UpdateSettings {
                    automatic: false,
                    last_check: Some(1_796_339_755),
                },
                ..Settings::default()
            }
        );
        assert!(old.hardware_decoding, "on unless turned off");
    }

    #[test]
    fn settings_from_before_updates_look_for_them() {
        let old: Settings = serde_json::from_str(r#"{"schema_version":3}"#).unwrap();
        assert!(old.updates.automatic);
        assert_eq!(old.updates.last_check, None);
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
    fn missing_fields_fall_back_to_defaults() {
        let settings: Settings = serde_json::from_str(r#"{ "theme": "light" }"#).unwrap();
        assert_eq!(settings.theme, ThemeMode::Light);
        assert_eq!(settings.output, OutputSettings::default());
        assert_eq!(settings.download, DownloadSettings::default());
        assert_eq!(settings.schema_version, Settings::SCHEMA_VERSION);
        assert_eq!(settings.studio_layout, StudioLayout::default());
        assert_eq!(settings.edit.text_color, 0xFFFFFF);
        assert_eq!(settings.subtitles.background, CaptionBackground::None);
        assert_eq!(settings.studio.corners, CamCorners::Sharp);
        assert!(settings.hardware_decoding);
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
    fn download_qualities_name_their_formats() {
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
    fn previews_of_videos_prefer_h264_and_still_play_without_it() {
        for quality in VideoQuality::ALL {
            let format = quality.mpv_vod_format();
            let (first, rest) = format.split_once('/').unwrap();
            assert!(first.contains("[vcodec^=avc1]"), "{format}");
            assert!(!rest.contains("vcodec"), "{format}");
            assert!(format.ends_with("/bestvideo+bestaudio/best"), "{format}");
        }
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
            serde_json::from_str(r#"{ "theme": "system", "output": { "directory": "/v" } }"#)
                .unwrap();
        assert_eq!(settings.theme, ThemeMode::Dark);
        assert_eq!(settings.output.directory, Some(PathBuf::from("/v")));
        // Saved again under the theme it is now.
        assert!(serde_json::to_string(&settings)
            .unwrap()
            .contains(r#""theme":"dark""#));
        assert_eq!(Settings::default().theme, ThemeMode::Dark);
    }
}
