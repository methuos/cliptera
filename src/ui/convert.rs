//! Conversions between application/domain types and generated Slint types.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use slint::SharedString;

use super::generated as ui;
use super::i18n;
use crate::app::state::{
    AppMode, AppState, Download, DownloadState, LiveClipState, LiveClipTransform, NoticeKind,
    RecordingState, RemoteStatus, RenderState, SystemStatus, SystemStatusKind, Unfinished,
    MAX_DOWNLOADS,
};
use crate::app::MediaStatus;
use crate::domain::auto_edit::split;
use crate::domain::clip::{suggest_output_name, validate_output_name};
use crate::domain::media::file_name_lossy;
use crate::domain::source::{RemoteMediaSource, SourcePlatform, SourceUrl, UrlError};
use crate::domain::update::MediaTools;
use crate::domain::{
    AutoEditSettings, CaptionStyle, ClipLayout, CutMode, Media, MediaSource, Past, Playback,
    PlaybackStatus, Recent, RenderMode, SubtitleLanguage, ThemeMode, TimeRange, Timecode,
    VideoQuality,
};
use crate::services::media::MediaLoadError;
use crate::services::source::SourceError;
use crate::services::tools::{ToolAvailability, ToolKind, ToolStatus};
use crate::utils::format;

pub fn theme_to_ui(mode: ThemeMode) -> ui::ThemeMode {
    match mode {
        ThemeMode::Light => ui::ThemeMode::Light,
        ThemeMode::Dark => ui::ThemeMode::Dark,
        ThemeMode::Crimson => ui::ThemeMode::Crimson,
        ThemeMode::Neon => ui::ThemeMode::Neon,
        ThemeMode::Obsidian => ui::ThemeMode::Obsidian,
        ThemeMode::Emerald => ui::ThemeMode::Emerald,
    }
}

pub fn theme_from_ui(mode: ui::ThemeMode) -> ThemeMode {
    match mode {
        ui::ThemeMode::Light => ThemeMode::Light,
        ui::ThemeMode::Dark => ThemeMode::Dark,
        ui::ThemeMode::Crimson => ThemeMode::Crimson,
        ui::ThemeMode::Neon => ThemeMode::Neon,
        ui::ThemeMode::Obsidian => ThemeMode::Obsidian,
        ui::ThemeMode::Emerald => ThemeMode::Emerald,
    }
}

/// `~/Videos` instead of the whole path.
pub fn short_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(inside) if inside.as_os_str().is_empty() => "~".to_owned(),
        Some(inside) => format!("~{}{}", std::path::MAIN_SEPARATOR, inside.display()),
        None => path.display().to_string(),
    }
}

/// What saving now would take. Whole seconds, so it doesn't flicker.
pub fn studio_range_note(seconds: u32, live: bool, bounds: Option<(Timecode, Timecode)>) -> String {
    let label = crate::app::controller::recent_label(seconds);
    if !live {
        return format!("Saves the last {label} of a live stream");
    }
    let cached = bounds
        .and_then(|(start, end)| end.checked_sub(start))
        .map_or(0, |d| d.as_micros() / 1_000_000);
    if cached < u64::from(seconds) {
        format!("Only {cached}s buffered so far; saving now takes that")
    } else {
        format!("Saves the last {label} when you press Save")
    }
}

#[cfg(test)]
#[test]
fn studio_range_note_tells_what_saving_takes() {
    let bounds = |end| Some((Timecode::ZERO, Timecode::from_millis(end)));
    assert!(studio_range_note(15, true, bounds(9_900)).starts_with("Only 9s"));
    assert!(studio_range_note(60, true, bounds(60_000)).contains("last 1m"));
    assert!(studio_range_note(15, true, None).starts_with("Only 0s"));
    assert!(studio_range_note(15, false, None).contains("live stream"));
}

/// Snaps a webcam box, given and returned in pixels of `still`.
pub fn snap_crop(
    still: Option<&slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    (x, y, width, height): (f32, f32, f32, f32),
) -> ui::CropSnapView {
    let mut view = ui::CropSnapView {
        x,
        y,
        width,
        height,
        note: Default::default(),
    };
    let Some(still) = still.filter(|s| s.width() > 0 && s.height() > 0) else {
        return view;
    };
    let (w, h) = (still.width() as f32, still.height() as f32);
    let (crop, found) = crate::domain::StudioCrop::new(x / w, y / h, width / w, height / h).snap(
        still.as_bytes(),
        still.width() as usize,
        still.height() as usize,
    );
    view.x = (crop.x * w).round();
    view.y = (crop.y * h).round();
    view.width = ((crop.x + crop.width) * w).round() - view.x;
    view.height = ((crop.y + crop.height) * h).round() - view.y;
    view.note = i18n::tr(found.describe());
    view
}

pub fn render_mode_to_ui(mode: RenderMode) -> ui::RenderModeChoice {
    match mode {
        RenderMode::StreamCopy => ui::RenderModeChoice::StreamCopy,
        RenderMode::Accurate => ui::RenderModeChoice::Accurate,
        RenderMode::Auto => ui::RenderModeChoice::Auto,
    }
}

pub fn render_mode_from_ui(mode: ui::RenderModeChoice) -> RenderMode {
    match mode {
        ui::RenderModeChoice::StreamCopy => RenderMode::StreamCopy,
        ui::RenderModeChoice::Accurate => RenderMode::Accurate,
        ui::RenderModeChoice::Auto => RenderMode::Auto,
    }
}

pub fn video_quality_to_ui(quality: VideoQuality) -> ui::VideoQualityChoice {
    match quality {
        VideoQuality::Best => ui::VideoQualityChoice::Best,
        VideoQuality::P2160p => ui::VideoQualityChoice::P2160p,
        VideoQuality::P1080p60 => ui::VideoQualityChoice::P1080p60,
        VideoQuality::P1080p => ui::VideoQualityChoice::P1080p,
        VideoQuality::P720p => ui::VideoQualityChoice::P720p,
        VideoQuality::P480p => ui::VideoQualityChoice::P480p,
    }
}

pub fn video_quality_from_ui(quality: ui::VideoQualityChoice) -> VideoQuality {
    match quality {
        ui::VideoQualityChoice::Best => VideoQuality::Best,
        ui::VideoQualityChoice::P2160p => VideoQuality::P2160p,
        ui::VideoQualityChoice::P1080p60 => VideoQuality::P1080p60,
        ui::VideoQualityChoice::P1080p => VideoQuality::P1080p,
        ui::VideoQualityChoice::P720p => VideoQuality::P720p,
        ui::VideoQualityChoice::P480p => VideoQuality::P480p,
    }
}

pub fn video_quality_index(quality: VideoQuality) -> i32 {
    match quality {
        VideoQuality::Best => 0,
        VideoQuality::P2160p => 1,
        VideoQuality::P1080p60 => 2,
        VideoQuality::P1080p => 3,
        VideoQuality::P720p => 4,
        VideoQuality::P480p => 5,
    }
}

pub fn media_status_kind(status: &MediaStatus) -> ui::MediaStatusKind {
    match status {
        MediaStatus::Empty => ui::MediaStatusKind::Empty,
        MediaStatus::Opening { .. } => ui::MediaStatusKind::Opening,
        MediaStatus::Inspecting { .. } => ui::MediaStatusKind::Inspecting,
        MediaStatus::Ready(_) => ui::MediaStatusKind::Ready,
        MediaStatus::Failed { .. } => ui::MediaStatusKind::Failed,
    }
}

/// Everything the UI needs to render a media status.
pub struct MediaPresentation {
    pub kind: ui::MediaStatusKind,
    pub file_name: SharedString,
    pub error_title: SharedString,
    pub error_message: SharedString,
    pub error_detail: SharedString,
}

pub fn media_presentation(status: &MediaStatus) -> MediaPresentation {
    let (error_title, error_message, error_detail) = match status {
        MediaStatus::Failed { error, .. } => error_text(error),
        _ => Default::default(),
    };
    MediaPresentation {
        kind: media_status_kind(status),
        file_name: status
            .path()
            .map(file_name_lossy)
            .unwrap_or_default()
            .into(),
        error_title,
        error_message,
        error_detail,
    }
}

fn error_text(error: &MediaLoadError) -> (SharedString, SharedString, SharedString) {
    (
        i18n::tr(MediaLoadError::TITLE),
        i18n::tr(error.user_message()),
        error.to_string().into(),
    )
}

/// Display strings for loaded media. Values ffprobe did not report become
/// empty strings, which the UI renders as "Unavailable".
pub fn media_view(media: &Media) -> ui::MediaView {
    let video = media.primary_video();
    let audio = media.primary_audio();
    let audio_detail = audio
        .map(|a| {
            [
                a.sample_rate.map(format::sample_rate),
                format::channels(a.channels, a.channel_layout.as_deref()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        })
        .unwrap_or_default();

    ui::MediaView {
        file_name: media.file_name().into(),
        path: media.path.display().to_string().into(),
        format: media
            .format_long_name
            .clone()
            .or_else(|| media.format_name.clone())
            .unwrap_or_default()
            .into(),
        duration: media
            .duration
            .map(|d| d.to_hms_millis())
            .unwrap_or_default()
            .into(),
        resolution: media
            .resolution()
            .map(|(w, h)| format!("{w} × {h}"))
            .unwrap_or_default()
            .into(),
        video_codec: media
            .video_codec()
            .map(format::codec)
            .unwrap_or_default()
            .into(),
        pixel_format: video
            .and_then(|v| v.pixel_format.clone())
            .unwrap_or_default()
            .into(),
        frame_rate: media
            .frame_rate()
            .map(format::frame_rate)
            .unwrap_or_default()
            .into(),
        audio_codec: media
            .audio_codec()
            .map(format::codec)
            .unwrap_or_default()
            .into(),
        audio_detail: audio_detail.into(),
        bit_rate: media
            .bit_rate
            .map(format::bit_rate)
            .unwrap_or_default()
            .into(),
        file_size: media
            .size_bytes
            .map(format::bytes)
            .unwrap_or_default()
            .into(),
        has_video: media.has_video(),
        has_audio: media.has_audio(),
        has_duration: media.duration.is_some(),
    }
}

pub fn platform_kind(platform: SourcePlatform) -> ui::PlatformKind {
    match platform {
        SourcePlatform::YouTube => ui::PlatformKind::Youtube,
        SourcePlatform::Twitch => ui::PlatformKind::Twitch,
        SourcePlatform::Kick => ui::PlatformKind::Kick,
        SourcePlatform::TikTok => ui::PlatformKind::Tiktok,
        SourcePlatform::Instagram => ui::PlatformKind::Instagram,
        SourcePlatform::Facebook => ui::PlatformKind::Facebook,
        SourcePlatform::Unknown => ui::PlatformKind::Unknown,
    }
}

pub fn mode_to_ui(mode: AppMode) -> ui::AppModeKind {
    match mode {
        AppMode::Clip => ui::AppModeKind::Clip,
        AppMode::Download => ui::AppModeKind::Download,
        AppMode::Record => ui::AppModeKind::Record,
        AppMode::Studio => ui::AppModeKind::Studio,
        AppMode::Auto => ui::AppModeKind::Auto,
        AppMode::Director => ui::AppModeKind::Director,
        AppMode::Edit => ui::AppModeKind::Edit,
        AppMode::Settings => ui::AppModeKind::Settings,
    }
}

pub fn mode_from_ui(mode: ui::AppModeKind) -> AppMode {
    match mode {
        ui::AppModeKind::Clip => AppMode::Clip,
        ui::AppModeKind::Download => AppMode::Download,
        ui::AppModeKind::Record => AppMode::Record,
        ui::AppModeKind::Studio => AppMode::Studio,
        ui::AppModeKind::Auto => AppMode::Auto,
        ui::AppModeKind::Director => AppMode::Director,
        ui::AppModeKind::Edit => AppMode::Edit,
        ui::AppModeKind::Settings => AppMode::Settings,
    }
}

pub fn status_view(status: &SystemStatus) -> ui::StatusView {
    ui::StatusView {
        kind: match status.kind {
            SystemStatusKind::Ready => ui::StatusKind::Ready,
            SystemStatusKind::Loading => ui::StatusKind::Loading,
            SystemStatusKind::Inspecting => ui::StatusKind::Inspecting,
            SystemStatusKind::MissingDependency => ui::StatusKind::MissingDependency,
            SystemStatusKind::Error => ui::StatusKind::Error,
        },
        headline: i18n::tr(status.headline.as_str()),
        detail: i18n::tr(status.detail.as_str()),
    }
}

/// Everything the link field's status line needs.
#[derive(Debug, Clone, PartialEq)]
pub struct UrlPresentation {
    pub kind: ui::UrlStatusKind,
    pub platform: ui::PlatformKind,
    pub text: String,
    pub can_validate: bool,
    pub validating: bool,
}

/// Describes the URL field: offline detection first, then the result of
/// validating exactly this URL, if there is one. Detection never claims the
/// video exists.
pub fn url_presentation(state: &AppState) -> UrlPresentation {
    let url = match &state.url.parsed {
        Err(UrlError::Empty) => {
            return UrlPresentation {
                kind: ui::UrlStatusKind::Empty,
                platform: ui::PlatformKind::Unknown,
                text: "Waiting for a link".into(),
                can_validate: false,
                validating: false,
            }
        }
        Err(err) => {
            let text = err.user_message();
            return UrlPresentation {
                kind: ui::UrlStatusKind::Invalid,
                platform: ui::PlatformKind::Unknown,
                text,
                can_validate: false,
                validating: false,
            };
        }
        Ok(url) => url,
    };

    let platform = url.platform();
    let label = platform.label();
    match &state.remote {
        RemoteStatus::Validating { url: pending, .. } if pending == url => UrlPresentation {
            kind: ui::UrlStatusKind::Validating,
            platform: platform_kind(platform),
            text: "Checking the link…".into(),
            can_validate: false,
            validating: true,
        },
        RemoteStatus::Ready(source) if source.url == *url => UrlPresentation {
            kind: ui::UrlStatusKind::Validated,
            platform: platform_kind(source.platform),
            text: match source.platform {
                SourcePlatform::Unknown => "Ready".into(),
                known => format!("{known} · Ready"),
            },
            can_validate: true,
            validating: false,
        },
        RemoteStatus::Failed { input, error } if input == url.as_str() => UrlPresentation {
            kind: ui::UrlStatusKind::Failed,
            platform: platform_kind(platform),
            text: format!("Couldn't open it: {}", error.user_message()),
            can_validate: true,
            validating: false,
        },
        _ => {
            let yt_dlp_missing = matches!(
                state.tool(ToolKind::YtDlp).map(|t| &t.availability),
                Some(ToolAvailability::Unavailable { .. })
            );
            let text = match (platform, yt_dlp_missing) {
                (SourcePlatform::Unknown, _) => {
                    format!("Unknown site ({}) · press Open link to try it", url.host())
                }
                (_, true) => format!("{label} · yt-dlp is needed to open it"),
                (_, false) => format!("{label} · press Open link"),
            };
            UrlPresentation {
                kind: ui::UrlStatusKind::Detected,
                platform: platform_kind(platform),
                text,
                can_validate: true,
                validating: false,
            }
        }
    }
}

/// One line describing the recording, independent of the source on screen, in
/// the window's language.
pub fn recording_status(state: &AppState) -> String {
    use crate::app::state::RecordingState;
    match &state.recording {
        RecordingState::Running { title, .. } if state.recording_progress.is_empty() => {
            i18n::translate(&format!("Recording {title}"))
        }
        RecordingState::Running { title, .. } => {
            format!("{} · {title}", i18n::translate(&state.recording_progress))
        }
        RecordingState::Finished { output } => {
            i18n::translate(&format!("Recording saved: {}", output.display()))
        }
        RecordingState::Failed { error } => {
            i18n::translate(&format!("Recording failed: {}", error.reason()))
        }
        RecordingState::Idle => i18n::translate(&state.recording_progress),
    }
}

pub fn auto_options(settings: &AutoEditSettings) -> ui::AutoOptionsView {
    fn index<T: PartialEq>(all: &[T], value: T) -> i32 {
        all.iter().position(|v| *v == value).unwrap_or(0) as i32
    }
    ui::AutoOptionsView {
        cut: index(&CutMode::ALL, settings.cut),
        layout: index(&ClipLayout::ALL, settings.layout),
        subtitles: settings.wants_subtitles(),
        song: settings.kind == crate::domain::SubtitleKind::Song,
        captions: index(&CaptionStyle::ALL, settings.captions),
        language: index(&SubtitleLanguage::ALL, settings.language),
        normalize_audio: settings.normalize_audio,
    }
}

/// What the subtitle check on the Cuts & Subtitles page shows, and its lines.
pub fn subtitle_check(state: &AppState) -> (ui::SubtitleCheck, Vec<ui::SubtitleLineView>) {
    use ui::SubtitleCheck as Check;
    let settings = &state.settings.auto_edit;
    let Some(media) = state.loaded_media().filter(|_| settings.wants_subtitles()) else {
        return (Check::Hidden, Vec::new());
    };
    // Changing the language means writing them anew.
    let kept = state
        .auto
        .transcript
        .as_ref()
        .filter(|kept| kept.source == media.path && kept.transcript.serves(settings.language));
    match kept {
        Some(kept) if kept.lines.is_empty() => (Check::Silent, Vec::new()),
        Some(kept) => {
            let lines = kept.lines.iter().map(|line| ui::SubtitleLineView {
                time: part_length(line.span.0.max(0.0) as u32).into(),
                text: line.text().into(),
                edited: line.typed.is_some(),
            });
            (Check::Written, lines.collect())
        }
        None if state.auto.speech_ready && media.has_audio() => (Check::Unwritten, Vec::new()),
        None => (Check::Hidden, Vec::new()),
    }
}

/// `90` → `1:30`.
pub fn part_length(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `sentences`, each in the window's language: the catalogue has them one by
/// one.
pub fn said(sentences: &[impl AsRef<str>]) -> String {
    let said = sentences.iter().map(|text| i18n::translate(text.as_ref()));
    said.collect::<Vec<_>>().join(" ")
}

fn describe_parts(duration: f64, every: u32, frame_rate: Option<f64>) -> String {
    let parts = split(duration, f64::from(every), frame_rate);
    let last = parts.last().map_or(0.0, |(from, to)| to - from);
    if parts.len() == 1 {
        "Makes 1 part: the whole video.".into()
    } else if last > f64::from(every) - 0.5 {
        format!("Makes {} parts of {}.", parts.len(), part_length(every))
    } else {
        format!(
            "Makes {} parts of {} and a last one of {}.",
            parts.len() - 1,
            part_length(every),
            part_length((last.round() as u32).max(1))
        )
    }
}

/// What the current choices can't do, so nothing is silently skipped, in the
/// window's language.
pub fn auto_hint(state: &AppState) -> String {
    let settings = &state.settings.auto_edit;
    let mut hints = Vec::new();
    let parts;
    if settings.cut == CutMode::ByTime {
        if state.auto.part_text.is_some() {
            hints.push("Type a length in seconds or minutes:seconds, such as 90 or 1:30.");
        } else if let Some(media) = state.loaded_media() {
            if let Some(duration) = media.duration {
                parts = describe_parts(
                    duration.as_secs_f64(),
                    settings.part_seconds,
                    media.frame_rate().map(|r| r.as_f64()),
                );
                hints.push(&parts);
            }
        }
    }
    if settings.wants_subtitles() {
        if !state.auto.speech_ready {
            hints.push(match state.auto.speech_setup.better {
                true => {
                    "Subtitles are now written by a far more accurate model that runs on \
                     your graphics card. It needs a one-time setup."
                }
                false => "Subtitles need a one-time setup.",
            });
        }
        hints.push("Check automatic subtitles before posting.");
    }
    said(&hints)
}

pub fn render_view(state: &AppState) -> ui::RenderView {
    let running = state.running_render_id().is_some();
    let ready = |kind| state.tool(kind).is_some_and(ToolStatus::is_available);
    let tools = ready(ToolKind::Ffmpeg) && ready(ToolKind::Ffprobe);
    let local = state.loaded_media().is_some();
    let vod = ready(ToolKind::YtDlp)
        && matches!(
            &state.remote,
            RemoteStatus::Ready(source) if !source.metadata.is_live()
        );
    ui::RenderView {
        running,
        can_start: tools && (local || vod) && state.selection.is_some() && !running,
        can_cancel: running,
    }
}

/// What a page's work is doing, or did.
#[derive(Debug, Default, PartialEq)]
struct Dock {
    /// In the window's language. Its parts are translated one by one: a file's
    /// name between them would hide them from the catalogue.
    status: String,
    error: bool,
    /// Progress while it runs; `Some(None)` while its end isn't known.
    running: Option<Option<f32>>,
    output: Option<PathBuf>,
}

impl Dock {
    fn idle(status: &str) -> Self {
        Self {
            status: i18n::translate(status),
            ..Self::default()
        }
    }

    fn failed(what: &str, reason: &str) -> Self {
        Self {
            status: format!("{}: {}", i18n::translate(what), i18n::translate(reason)),
            error: true,
            ..Self::default()
        }
    }

    fn running(status: &str, progress: Option<f32>) -> Self {
        Self {
            status: i18n::translate(status),
            running: Some(progress),
            ..Self::default()
        }
    }

    /// Work on the file `of`.
    fn running_for(status: &str, of: &Path, progress: Option<f32>) -> Self {
        let mut dock = Self::running(status, progress);
        dock.status = format!("{} · {}", dock.status, file_name_lossy(of));
        dock
    }

    fn saved(output: &Path, note: Option<&str>) -> Self {
        let mut dock = Self::idle(&format!("Saved {}", file_name_lossy(output)));
        if let Some(note) = note {
            dock.status = format!("{} · {}", dock.status, i18n::translate(note));
        }
        dock.output = Some(output.to_path_buf());
        dock
    }
}

pub fn dock_view(state: &AppState) -> ui::DockView {
    let dock = match state.mode {
        AppMode::Clip => clip_dock(state),
        AppMode::Download => download_dock(state),
        AppMode::Record => record_dock(state),
        AppMode::Studio => vertical_dock(state),
        AppMode::Auto => auto_dock(state),
        AppMode::Director | AppMode::Edit | AppMode::Settings => Dock::default(),
    };
    ui::DockView {
        status: dock.status.into(),
        error: dock.error,
        busy: dock.running.is_some(),
        progress: dock.running.flatten().unwrap_or(-1.0),
        output: dock
            .output
            .map(|path| path.display().to_string())
            .unwrap_or_default()
            .into(),
    }
}

/// The part after the last dash of progress texts such as `Encoding — 40%`
/// also drives the bar.
fn percent(text: &str) -> Option<f32> {
    let number = text.rsplit(['—', ' ']).next()?.strip_suffix('%')?;
    number.parse::<f32>().ok().map(|n| n / 100.0)
}

/// The live clip being saved, or the last one.
fn live_dock(state: &AppState) -> Option<Dock> {
    match &state.live_clip {
        LiveClipState::Idle if state.live_progress.is_empty() => None,
        LiveClipState::Idle => Some(Dock::idle(&state.live_progress)),
        LiveClipState::Saving { output, .. } => Some(Dock::running_for(
            &state.live_progress,
            output,
            percent(&state.live_progress),
        )),
        LiveClipState::Saved { output } => Some(Dock::saved(output, state.live_note.as_deref())),
        LiveClipState::Failed { message } => Some(Dock::failed("Not saved", message)),
    }
}

fn render_dock(state: &AppState) -> Option<Dock> {
    match &state.render_state {
        RenderState::Idle => None,
        RenderState::Running {
            progress, output, ..
        } => {
            let step = match state.remote_progress.as_str() {
                "" => format!("Clipping — {:.0}%", progress.fraction() * 100.0),
                step => step.to_owned(),
            };
            Some(Dock::running_for(
                &step,
                output,
                Some(progress.fraction()).filter(|f| *f > 0.0),
            ))
        }
        RenderState::Finished { output } => Some(Dock::saved(output, state.render_note.as_deref())),
        RenderState::Failed { reason } => Some(Dock::failed("Not saved", reason)),
        RenderState::Cancelled => Some(Dock::idle("Clip cancelled")),
    }
}

fn clip_dock(state: &AppState) -> Dock {
    let live = state.active_source().is_some_and(|s| s.is_live());
    let (shown, other) = match live {
        true => (live_dock(state), render_dock(state)),
        false => (render_dock(state), live_dock(state)),
    };
    // Work goes on when another source is opened.
    let working = |dock: &Option<Dock>| dock.as_ref().is_some_and(|d| d.running.is_some());
    if working(&other) && !working(&shown) {
        return other.unwrap_or_default();
    }
    if let Some(dock) = shown {
        return dock;
    }
    let Some(source) = state.active_source() else {
        return Dock::default();
    };
    let chosen = match live {
        true => state.broadcast.start.is_some(),
        false => state.selection.is_some() || source.duration().is_none(),
    };
    if chosen {
        return Dock::default();
    }
    Dock::idle(match live {
        true => "Choose a part of the stream, or type how many minutes to clip and press Enter",
        false => "Drag the range to choose what to clip, or press I and O while it plays",
    })
}

fn vertical_dock(state: &AppState) -> Dock {
    let render = || render_dock(state).filter(|_| state.render_vertical);
    let source = state.active_source();
    let vod = matches!(&source, Some(MediaSource::Remote(s)) if !s.metadata.is_live());
    let (shown, other) = match vod {
        true => (render(), live_dock(state)),
        false => (live_dock(state), render()),
    };
    let working = |dock: &Option<Dock>| dock.as_ref().is_some_and(|d| d.running.is_some());
    if working(&other) && !working(&shown) {
        return other.unwrap_or_default();
    }
    if let Some(dock) = shown {
        return dock;
    }
    if let Some(setup) = &state.cutout.setup {
        return Dock::running(setup, percent(setup));
    }
    let nobody = state.settings.studio_layout.cams.iter().position(|cam| {
        let mut stills = state.cutout.stills.iter();
        cam.cut_out && stills.any(|still| still.crop == cam.crop && still.person.is_none())
    });
    if let Some(cam) = nobody {
        return Dock::idle(&format!(
            "Nobody is seen in webcam {} now. Draw its box round the streamer",
            cam + 1
        ));
    }
    let fixed = source.as_ref().is_some_and(|s| !s.is_live());
    Dock::idle(if fixed && state.selection.is_none() {
        "Choose the part to save, then press Save vertical clip"
    } else {
        "Webcams keep their shape; the gameplay fills its box"
    })
}

fn download_dock(state: &AppState) -> Dock {
    let running: Vec<&str> = state
        .downloads
        .iter()
        .filter_map(|d| match &d.state {
            DownloadState::Running { progress } => Some(progress.as_str()),
            _ => None,
        })
        .collect();
    match running.as_slice() {
        [] => {}
        [one] => return Dock::running(one, percent(one)),
        many => {
            // How far they are together, once each knows.
            let known: Option<Vec<f32>> = many.iter().map(|p| percent(p)).collect();
            let together = known.map(|all| all.iter().sum::<f32>() / all.len() as f32);
            let status = if many.len() >= MAX_DOWNLOADS {
                format!("{} downloads at once, as many as can run", many.len())
            } else {
                format!("{} downloads at once", many.len())
            };
            return Dock::running(&status, together);
        }
    }
    match state.downloads.last().map(|last| (last, &last.state)) {
        Some((last, DownloadState::Finished { output })) => Dock {
            output: Some(output.clone()),
            ..Dock::idle(&saved_status(last, output))
        },
        Some((_, DownloadState::Failed { error })) => {
            Dock::failed("Download failed", &error.user_message())
        }
        Some((_, DownloadState::Running { .. })) | None => Dock::default(),
    }
}

/// What a saved download says: its file, or, when its site sent no sound,
/// that, which a long file name would push out of sight.
fn saved_status(download: &Download, output: &Path) -> String {
    if !download.silent {
        return format!("Saved {}", file_name_lossy(output));
    }
    match download.url.platform() {
        SourcePlatform::Unknown => "Saved, but the site sends this video without sound".into(),
        site => format!("Saved, but {} sends this video without sound", site.label()),
    }
}

fn download_view(download: &Download) -> ui::DownloadView {
    let (status, progress, output) = match &download.state {
        DownloadState::Running { progress } => (
            i18n::tr(progress),
            percent(progress).unwrap_or(-1.0),
            String::new(),
        ),
        DownloadState::Finished { output } => (
            i18n::tr(saved_status(download, output)),
            1.0,
            output.to_string_lossy().into_owned(),
        ),
        DownloadState::Failed { error } => (i18n::tr(error.user_message()), 0.0, String::new()),
    };
    ui::DownloadView {
        id: download.id as i32,
        title: download.title.as_str().into(),
        status,
        progress,
        running: download.is_running(),
        failed: matches!(download.state, DownloadState::Failed { .. }),
        output: output.into(),
    }
}

/// The downloads that ended, newest first.
pub fn finished_download_views(state: &AppState) -> Vec<ui::DownloadView> {
    state
        .downloads
        .iter()
        .rev()
        .filter(|download| !download.is_running())
        .map(download_view)
        .collect()
}

/// Download's link boxes, each with its download while it runs.
pub fn download_box_views(state: &AppState) -> Vec<ui::DownloadBoxView> {
    state
        .download_boxes
        .iter()
        .map(|entry| {
            let download = entry
                .download
                .and_then(|id| state.downloads.iter().find(|d| d.id == id));
            ui::DownloadBoxView {
                text: entry.text.as_str().into(),
                checking: entry.checking.is_some(),
                problem: entry.problem.as_deref().map(i18n::tr).unwrap_or_default(),
                has_download: download.is_some(),
                download: download.map(download_view).unwrap_or_default(),
                can_start: entry.can_start(),
            }
        })
        .collect()
}

fn record_dock(state: &AppState) -> Dock {
    match &state.recording {
        RecordingState::Idle => Dock::idle(&state.recording_progress),
        RecordingState::Running { .. } if state.recording_stopping => {
            Dock::running("Saving the recording", None)
        }
        RecordingState::Running { .. } => Dock::default(),
        RecordingState::Finished { output } => Dock::saved(output, None),
        RecordingState::Failed { error } => Dock::failed("Recording failed", &error.reason()),
    }
}

fn auto_dock(state: &AppState) -> Dock {
    let auto = &state.auto;
    if auto.task.is_some() {
        let other = auto
            .source
            .as_deref()
            .filter(|path| state.loaded_media().map(|media| media.path.as_path()) != Some(*path));
        return match other {
            // Another video is open meanwhile.
            Some(path) => Dock::running_for(&auto.status, path, auto.progress),
            None => Dock::running(&auto.status, auto.progress),
        };
    }
    Dock {
        error: auto.failed,
        output: auto.output.clone().filter(|_| !auto.failed),
        ..Dock::idle(&auto.status)
    }
}

/// Links opened before, on the pages that open links. Files from this computer
/// are not listed.
pub fn recent_views(state: &AppState, home: Option<&Path>) -> Vec<ui::RecentView> {
    let wanted = |recent: &&Recent| {
        recent.is_link()
            && matches!(
                state.mode,
                AppMode::Clip | AppMode::Studio | AppMode::Download | AppMode::Record
            )
    };
    let view = |recent: &Recent| {
        let url = SourceUrl::parse(&recent.target)
            .ok()
            .filter(|_| recent.is_link());
        ui::RecentView {
            platform: url.as_ref().map_or(ui::PlatformKind::Unknown, |url| {
                platform_kind(url.platform())
            }),
            is_local: url.is_none(),
            title: match recent.title.is_empty() {
                true => recent.target.as_str().into(),
                false => recent.title.as_str().into(),
            },
            detail: match &url {
                Some(url) => url.host().trim_start_matches("www.").into(),
                None => Path::new(&recent.target)
                    .parent()
                    .map(|folder| short_path(folder, home))
                    .unwrap_or_default()
                    .into(),
            },
            target: recent.target.as_str().into(),
        }
    };
    state
        .settings
        .recent
        .iter()
        .filter(wanted)
        .map(view)
        .take(8)
        .collect()
}

/// Work going on in each page.
pub fn work_view(state: &AppState) -> ui::WorkView {
    let vertical = matches!(
        &state.live_clip,
        LiveClipState::Saving {
            transform: LiveClipTransform::Studio(_),
            ..
        }
    );
    let rendering = state.running_render_id().is_some();
    ui::WorkView {
        clip: (rendering && !state.render_vertical) || (state.saving_live() && !vertical),
        download: state.downloading(),
        record: state.recording.is_running(),
        vertical: vertical || (rendering && state.render_vertical),
        auto: state.auto.task.is_some(),
        director: state.director.busy() || state.director.setup.is_some(),
        edit: state.edit.export.is_some(),
    }
}

pub fn notice_view(state: &AppState) -> ui::NoticeView {
    let Some(notice) = &state.notice else {
        return ui::NoticeView::default();
    };
    ui::NoticeView {
        shown: true,
        problem: notice.kind == NoticeKind::Problem,
        title: i18n::tr(notice.title.as_str()),
        detail: i18n::tr(notice.detail.as_str()),
        has_path: notice.path.is_some(),
        in_edit: notice.in_edit,
    }
}

/// An update of Cliptera, for its card and the About section.
/// What Settings says of the media tools at `now`: when they were last the
/// newest there are.
fn media_tools_line(tools: Option<MediaTools>, now: DateTime<Local>) -> String {
    let Some(tools) = tools else {
        return String::new();
    };
    let days = tools.newest_at.map(|then| {
        let then = DateTime::<Local>::from(then);
        (now.date_naive() - then.date_naive()).num_days()
    });
    let checked = match days {
        None => String::new(),
        // A clock put back is no reason to say otherwise.
        Some(..=0) => "Up to date, checked today. ".into(),
        Some(1) => "Up to date, checked yesterday. ".into(),
        Some(days) => format!("Last checked {days} days ago. "),
    };
    format!("{checked}They update by themselves after you close Cliptera.")
}

pub fn update_view(
    state: &AppState,
    package: Option<crate::domain::update::Package>,
) -> ui::UpdateView {
    use crate::domain::update::{Package, UpdateStatus};

    let named = |version: &str| format!("Cliptera {version}");
    let (stage, title, detail, progress, status) = match &state.app_update {
        UpdateStatus::Idle => (
            ui::UpdateStage::None,
            String::new(),
            String::new(),
            -1.0,
            String::new(),
        ),
        UpdateStatus::Checking => (
            ui::UpdateStage::None,
            String::new(),
            String::new(),
            -1.0,
            "Checking for updates…".to_owned(),
        ),
        UpdateStatus::UpToDate => (
            ui::UpdateStage::None,
            String::new(),
            String::new(),
            -1.0,
            "You have the newest version.".to_owned(),
        ),
        UpdateStatus::Available(release) => (
            ui::UpdateStage::Available,
            format!("{} is available", named(&release.version)),
            if package.is_some() {
                "Update downloads it in the background; you keep working.".to_owned()
            } else {
                "Get it from its release page.".to_owned()
            },
            -1.0,
            format!("{} is available.", named(&release.version)),
        ),
        UpdateStatus::Downloading { release, fraction } => {
            let percent = fraction.map(|f| format!(" {:.0}%", (f * 100.0).clamp(0.0, 100.0)));
            (
                ui::UpdateStage::Downloading,
                format!("Downloading {}", named(&release.version)),
                format!("Downloading…{}", percent.clone().unwrap_or_default()),
                fraction.map_or(-1.0, |f| f.clamp(0.0, 1.0)),
                format!(
                    "Downloading {}…{}",
                    named(&release.version),
                    percent.unwrap_or_default()
                ),
            )
        }
        UpdateStatus::Ready { release, .. } => (
            ui::UpdateStage::Ready,
            format!("{} is ready", named(&release.version)),
            match package {
                Some(Package::Deb) => {
                    "Restart Cliptera to install it. It asks for your password.".to_owned()
                }
                _ => "Restart Cliptera to finish updating. Your settings are kept.".to_owned(),
            },
            1.0,
            match package {
                Some(Package::Deb | Package::Archive) => format!(
                    "{} is downloaded. Restart Cliptera to install it.",
                    named(&release.version)
                ),
                _ => format!(
                    "{} installs when Cliptera restarts.",
                    named(&release.version)
                ),
            },
        ),
        UpdateStatus::Installing { release, .. } => (
            ui::UpdateStage::Installing,
            format!("Installing {}", named(&release.version)),
            match package {
                Some(Package::Deb) => "Enter your password in the window that opens.".to_owned(),
                _ => "Cliptera restarts in a moment.".to_owned(),
            },
            -1.0,
            format!("Installing {}…", named(&release.version)),
        ),
        UpdateStatus::Installed { release, .. } => (
            ui::UpdateStage::Installed,
            format!("{} is installed", named(&release.version)),
            "Restart Cliptera to use it. Your settings are kept.".to_owned(),
            1.0,
            format!(
                "{} is installed. Restart Cliptera to use it.",
                named(&release.version)
            ),
        ),
        UpdateStatus::Failed(error) => (
            ui::UpdateStage::Failed,
            "The update didn't work".to_owned(),
            error.clone(),
            -1.0,
            format!("Couldn't update: {error}"),
        ),
    };
    let later = match (&stage, package) {
        (ui::UpdateStage::Ready, Some(Package::WindowsSetup)) => {
            "Later: it installs when Cliptera closes"
        }
        (ui::UpdateStage::Installed, _) => "Later: the new version starts next time",
        _ => "Later",
    };
    ui::UpdateView {
        card: stage != ui::UpdateStage::None && !state.update_dismissed,
        stage,
        title: i18n::tr(title),
        detail: i18n::tr(detail),
        progress,
        installs: package.is_some(),
        later: i18n::tr(later),
        status: i18n::tr(status),
        checking: state.app_update == UpdateStatus::Checking,
        automatic: state.settings.updates.automatic,
        tools: i18n::tr(media_tools_line(state.media_tools, Local::now())),
    }
}

/// The question before closing, while there is one to ask.
pub fn quit_view(unfinished: Option<&Unfinished>, saving: bool) -> ui::QuitView {
    let Some(unfinished) = unfinished else {
        return ui::QuitView::default();
    };
    // Each in the window's language, then said as one list.
    let others: Vec<String> = unfinished
        .others
        .iter()
        .map(|name| i18n::translate(name))
        .collect();
    ui::QuitView {
        open: true,
        recording: unfinished.recording,
        saving,
        others: i18n::list(&others).into(),
    }
}

pub fn playback_view(playback: &Playback) -> ui::PlaybackView {
    ui::PlaybackView {
        loaded: playback.has_media(),
        playing: playback.status == PlaybackStatus::Playing,
        volume: playback.volume,
        muted: playback.muted,
    }
}

/// How far it has played.
pub fn played_view(playback: &Playback) -> ui::PlayedView {
    let position = match playback.duration {
        Some(duration) if duration.as_micros() > 0 => {
            (playback.position.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32
        }
        _ => 0.0,
    };
    let duration = playback
        .duration
        .map_or_else(|| "--:--:--.---".to_owned(), |d| d.to_string());
    ui::PlayedView {
        position,
        text: format!("{} / {duration}", playback.position).into(),
    }
}

/// What the preview tile says while it has no video frame to show.
pub fn preview_text(state: &AppState) -> SharedString {
    if state.player_unavailable.is_some() {
        return i18n::tr("Playback unavailable");
    }
    // Cuts & Subtitles doesn't show an online source.
    if state.mode == AppMode::Auto && state.media == MediaStatus::Empty {
        return "".into();
    }
    let loading = state.playback.has_media();
    match (&state.media, &state.remote) {
        (MediaStatus::Ready(media), _) if !media.has_video() => i18n::tr("Audio only"),
        (MediaStatus::Ready(_) | MediaStatus::Empty, _) if state.preview_error.is_some() => {
            i18n::tr("No preview")
        }
        (MediaStatus::Ready(_), _) => "".into(),
        (_, RemoteStatus::Ready(source)) if loading && source.metadata.is_live() => {
            i18n::tr("Connecting to live stream…")
        }
        (_, RemoteStatus::Ready(_)) if loading => i18n::tr("Loading online video…"),
        (_, RemoteStatus::Ready(_)) => i18n::tr("Plays on the Clip page"),
        _ => "".into(),
    }
}

pub fn source_view(state: &AppState) -> ui::SourceView {
    let base = ui::SourceView::default();
    match (&state.media, &state.remote) {
        (MediaStatus::Opening { .. } | MediaStatus::Inspecting { .. }, _) => {
            let presentation = media_presentation(&state.media);
            ui::SourceView {
                state: ui::SourceStateKind::Loading,
                is_local: true,
                loading_text: if presentation.kind == ui::MediaStatusKind::Opening {
                    i18n::tr("Loading video…")
                } else {
                    i18n::tr("Reading media information…")
                },
                detail: presentation.file_name,
                ..base
            }
        }
        (MediaStatus::Ready(media), _) => local_source_view(media),
        (MediaStatus::Failed { .. }, _) => {
            let presentation = media_presentation(&state.media);
            ui::SourceView {
                state: ui::SourceStateKind::Failed,
                is_local: true,
                title: presentation.file_name,
                error_title: presentation.error_title,
                error_message: presentation.error_message,
                error_detail: presentation.error_detail,
                ..base
            }
        }
        // Auto Edit only knows local videos.
        (MediaStatus::Empty, _) if state.mode == AppMode::Auto => base,
        (_, RemoteStatus::Validating { url, .. }) => ui::SourceView {
            state: ui::SourceStateKind::Loading,
            platform: platform_kind(url.platform()),
            loading_text: i18n::tr("Checking the link…"),
            detail: url.as_str().into(),
            ..base
        },
        (_, RemoteStatus::Ready(source)) => remote_source_view(source),
        (_, RemoteStatus::Failed { input, error }) => ui::SourceView {
            state: ui::SourceStateKind::Failed,
            title: input.as_str().into(),
            error_title: i18n::tr(SourceError::TITLE),
            error_message: i18n::tr(error.user_message()),
            error_detail: error.to_string().into(),
            ..base
        },
        _ => base,
    }
}

fn local_source_view(media: &Media) -> ui::SourceView {
    let view = media_view(media);
    let meta = if media.has_video() {
        facts(&[
            &view.resolution,
            &view.video_codec,
            &view.frame_rate,
            &view.duration,
        ])
    } else {
        let audio_only = i18n::translate("Audio only");
        facts(&[&audio_only, &view.audio_codec, &view.duration])
    };
    let audio = match (view.audio_codec.as_str(), view.audio_detail.as_str()) {
        ("", _) => String::new(),
        (codec, "") => codec.to_owned(),
        (codec, detail) => format!("{codec} · {detail}"),
    };
    ui::SourceView {
        state: ui::SourceStateKind::Ready,
        is_local: true,
        title: view.file_name.clone(),
        meta: meta.into(),
        extra: facts(&[&audio, &view.bit_rate, &view.file_size, &view.format]).into(),
        detail: view.path.clone(),
        ..ui::SourceView::default()
    }
}

fn remote_source_view(source: &RemoteMediaSource) -> ui::SourceView {
    let info = &source.metadata;
    let site = match source.platform {
        SourcePlatform::Unknown => info.extractor.clone().unwrap_or_default(),
        known => known.label().to_owned(),
    };
    let resolution = info
        .resolution()
        .map(|(w, h)| format!("{w}×{h}"))
        .unwrap_or_default();
    let fps = info
        .frame_rate
        .map(|fps| format!("{} fps", trim_float(fps)))
        .unwrap_or_default();
    let length = if info.is_live() {
        i18n::translate("LIVE")
    } else {
        info.duration.map(|d| d.to_hms_millis()).unwrap_or_default()
    };
    let who = info
        .channel
        .as_deref()
        .or(info.uploader.as_deref())
        .map(|name| i18n::translate(&format!("Channel: {name}")))
        .unwrap_or_default();
    // Its clips and downloads will be silent too. Kept on one line: "No"
    // alone at a line's end would say something else.
    let sound = match info.sound {
        Some(false) => i18n::translate("No sound").replace(' ', "\u{a0}"),
        _ => String::new(),
    };
    ui::SourceView {
        state: ui::SourceStateKind::Ready,
        is_local: false,
        platform: platform_kind(source.platform),
        title: MediaSource::Remote(source.clone()).title().into(),
        meta: facts(&[&site, &resolution, &fps, &length, &sound]).into(),
        extra: who.into(),
        detail: info
            .webpage_url
            .clone()
            .unwrap_or_else(|| source.url.to_string())
            .into(),
        live: info.is_live(),
        ..ui::SourceView::default()
    }
}

/// The Clip Range: what of it stays as it is while a video plays, what goes
/// on, and how much of a live stream is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipRangeView {
    pub timeline: ui::TimelineView,
    pub range: ui::RangeView,
    pub kept: SharedString,
}

/// The Clip Range of the live stream open on Clip: all of its broadcast.
pub fn broadcast_view(state: &AppState) -> ClipRangeView {
    let broadcast = &state.broadcast;
    let playback = &state.playback;
    let reach = broadcast.reach(playback);
    let within = reach.unwrap_or_default();
    let fraction = |time: Timecode| by_the_pixel(fraction_within(within, time));
    let chosen = |time: Option<Timecode>| -> SharedString {
        time.map(Timecode::to_hms_millis).unwrap_or_default().into()
    };
    let range = broadcast.range(playback);
    let kept = match broadcast.past {
        Past::Whole(_) => reach,
        _ => playback.live_bounds(),
    }
    .and_then(|(start, end)| end.checked_sub(start))
    .filter(|kept| *kept > Timecode::ZERO);
    let timeline = ui::TimelineView {
        active: true,
        has_duration: reach.is_some(),
        selectable: reach.is_some(),
        has_selection: range.is_some(),
        live: true,
        note: match broadcast.past {
            _ if broadcast.fetching => {
                let wanted = broadcast.going_to.unwrap_or_default();
                i18n::tr(format!("Loading {}…", hms(wanted)))
            }
            Past::Looking => i18n::tr("Finding the start of the stream…"),
            _ if reach.is_none() => i18n::tr("Waiting for the live playback clock…"),
            Past::Whole(info) if info.first > Timecode::ZERO => i18n::tr(format!(
                "The site keeps it from {} on — click to see any moment. Drag the handles, or press I and O, to choose the clip",
                hms(info.first)
            )),
            Past::Whole(_) => i18n::tr(
                "The whole stream — click to see any moment. Drag the handles, or press I and O, to choose the clip",
            ),
            _ => i18n::tr("This site keeps no past — the stream since you opened it"),
        },
    };
    let range = ui::RangeView {
        duration: range
            .map_or_else(
                || "LIVE".to_owned(),
                |range| range.duration().to_hms_millis(),
            )
            .into(),
        start: chosen(broadcast.start),
        end: chosen(broadcast.end),
        start_fraction: broadcast.start.map_or(0.0, fraction),
        end_fraction: broadcast.end.map_or(1.0, fraction),
        playhead: match (reach, broadcast.shown(playback)) {
            (Some(_), Some(shown)) => fraction(shown),
            _ => -1.0,
        },
        now: Timecode::from_micros(within.1.as_micros() / 1_000_000 * 1_000_000)
            .to_hms_millis()
            .into(),
    };
    ClipRangeView {
        timeline,
        range,
        kept: kept
            .map(crate::app::controller::clock)
            .unwrap_or_default()
            .into(),
    }
}

/// Where a time is between two, from 0 to 1.
fn fraction_within((first, last): (Timecode, Timecode), time: Timecode) -> f32 {
    let span = last.as_secs_f64() - first.as_secs_f64();
    match span > 0.0 {
        true => ((time.as_secs_f64() - first.as_secs_f64()) / span).clamp(0.0, 1.0) as f32,
        false => 0.0,
    }
}

/// A place on the Clip Range's track that goes on while a video plays, to
/// about a pixel of the widest window. The range is drawn again when it
/// changes, and finer steps can't be seen.
fn by_the_pixel(fraction: f32) -> f32 {
    (fraction * 4096.0).round() / 4096.0
}

/// On a live stream's broadcast the player's controls show its time.
pub fn show_broadcast_time(view: &mut ui::PlayedView, state: &AppState) {
    if let (Some(reach), Some(shown)) = (
        state.broadcast.reach(&state.playback),
        state.broadcast.shown(&state.playback),
    ) {
        view.position = fraction_within(reach, shown);
        view.text = format!("{shown} / {}", reach.1).into();
    }
}

/// The time at `fraction` of the Clip Range's track, as finely as a pixel of
/// it can tell.
pub fn timeline_time(state: &AppState, fraction: f32) -> String {
    let reach = match state.active_source() {
        _ if state.live_range() => state.broadcast.reach(&state.playback),
        Some(source) if source.is_live() => state.playback.live_bounds(),
        Some(source) => source.duration().map(|end| (Timecode::ZERO, end)),
        None => None,
    };
    let Some((first, end)) = reach else {
        return String::new();
    };
    let span = end.as_secs_f64() - first.as_secs_f64();
    let at = first.as_secs_f64() + span * f64::from(fraction.clamp(0.0, 1.0));
    let Ok(at) = Timecode::from_secs_f64(at) else {
        return String::new();
    };
    match span < 600.0 {
        true => at.to_hms_millis(),
        false => hms(at),
    }
}

/// The clip range for the active source. Fixed media maps the track to the
/// full duration. Live media maps it to a rolling five-minute window ending
/// at the current playhead so creators can grab a recent event quickly.
pub fn timeline_view(
    source: Option<&MediaSource>,
    selection: Option<TimeRange>,
    position: Timecode,
    live_bounds: Option<(Timecode, Timecode)>,
) -> ClipRangeView {
    const EMPTY_TIME: &str = "00:00:00.000";

    let Some(source) = source else {
        return ClipRangeView {
            timeline: ui::TimelineView {
                active: false,
                has_duration: false,
                selectable: false,
                has_selection: false,
                live: false,
                note: i18n::tr("Open a video to choose a clip"),
            },
            range: ui::RangeView {
                duration: EMPTY_TIME.into(),
                start: EMPTY_TIME.into(),
                end: EMPTY_TIME.into(),
                start_fraction: 0.0,
                end_fraction: 1.0,
                playhead: -1.0,
                now: Default::default(),
            },
            kept: Default::default(),
        };
    };

    if source.is_live() {
        let (base, end) = live_bounds.unwrap_or((Timecode::ZERO, Timecode::ZERO));
        let span = end.as_micros().saturating_sub(base.as_micros());
        let selectable = span > 10_000;

        let range = selection.filter(|range| {
            range.start() >= base && range.end() <= end && range.end() > range.start()
        });

        let shown_start = range.map_or(base, |range| range.start());
        let shown_end = range.map_or(end, |range| range.end());
        let fraction = |time: Timecode| by_the_pixel(fraction_within((base, end), time));

        return ClipRangeView {
            timeline: ui::TimelineView {
                active: true,
                has_duration: false,
                selectable,
                has_selection: range.is_some(),
                live: true,
                note: match range {
                    Some(_) => format!(
                        "Selected {} → {}",
                        shown_start.to_hms_millis(),
                        shown_end.to_hms_millis()
                    )
                    .into(),
                    None if selectable => {
                        i18n::tr("Drag the handles, or press I and O, to choose the clip")
                    }
                    None => i18n::tr("Waiting for the live playback clock…"),
                },
            },
            range: ui::RangeView {
                duration: match range {
                    Some(range) => range.duration().to_hms_millis(),
                    None if selectable => Timecode::from_micros(span).to_hms_millis(),
                    None => "LIVE".to_owned(),
                }
                .into(),
                start: shown_start.to_hms_millis().into(),
                end: if selectable {
                    shown_end.to_hms_millis().into()
                } else {
                    i18n::tr("LIVE")
                },
                start_fraction: fraction(shown_start),
                end_fraction: if selectable { fraction(shown_end) } else { 1.0 },
                playhead: -1.0,
                now: Default::default(),
            },
            kept: if selectable {
                crate::app::controller::clock(Timecode::from_micros(span)).into()
            } else {
                SharedString::new()
            },
        };
    }

    let Some(duration) = source.duration().filter(|d| d.as_micros() > 0) else {
        return ClipRangeView {
            timeline: ui::TimelineView {
                active: true,
                has_duration: false,
                selectable: false,
                has_selection: false,
                live: false,
                note: i18n::tr("The length of this video is unknown."),
            },
            range: ui::RangeView {
                duration: i18n::tr("Unknown"),
                start: EMPTY_TIME.into(),
                end: "--:--:--.---".into(),
                start_fraction: 0.0,
                end_fraction: 1.0,
                playhead: -1.0,
                now: Default::default(),
            },
            kept: Default::default(),
        };
    };

    let range = selection
        .filter(|r| r.ensure_within(duration).is_ok())
        .unwrap_or_else(|| TimeRange::new(Timecode::ZERO, duration).expect("duration > 0"));
    let fraction = |t: Timecode| (t.as_micros() as f64 / duration.as_micros() as f64) as f32;

    ClipRangeView {
        timeline: ui::TimelineView {
            active: true,
            has_duration: true,
            selectable: true,
            has_selection: selection.is_some(),
            live: false,
            note: i18n::tr(
                "Click to see any moment. Drag the handles, or press I and O, to choose the clip",
            ),
        },
        range: ui::RangeView {
            duration: range.duration().to_hms_millis().into(),
            start: range.start().to_hms_millis().into(),
            end: range.end().to_hms_millis().into(),
            start_fraction: fraction(range.start()),
            end_fraction: fraction(range.end()),
            playhead: by_the_pixel(fraction(position).clamp(0.0, 1.0)),
            now: Default::default(),
        },
        kept: Default::default(),
    }
}

/// Placeholder (suggested name) and validation message for the optional
/// output file name.
pub fn output_name_presentation(state: &AppState) -> (SharedString, SharedString) {
    let placeholder = state
        .active_source()
        .map(|source| suggest_output_name(&source.title()))
        .unwrap_or_else(|| "my_clip.mp4".to_owned());
    let error = validate_output_name(&state.output_name)
        .err()
        .map(|err| i18n::tr(err.to_string()))
        .unwrap_or_default();
    (placeholder.into(), error)
}

/// `HH:MM:SS`, whole seconds.
fn hms(t: Timecode) -> String {
    let secs = t.as_micros() / 1_000_000;
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Facts about a video in a row, each kept whole: a line too narrow for
/// them all breaks between two, never inside "39.7 MB" or "1920 × 1080".
fn facts(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .map(whole)
        .collect::<Vec<_>>()
        .join(" • ")
}

/// `text` with the spaces beside its numbers made unbreakable.
fn whole(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let number = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_digit() || *c == '×');
    chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let before = i.checked_sub(1).and_then(|i| chars.get(i));
            match c == ' ' && (number(before) || chars.get(i + 1) == Some(&'×')) {
                true => '\u{a0}',
                false => c,
            }
        })
        .collect()
}

fn trim_float(value: f64) -> String {
    let text = format!("{value:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use chrono::TimeZone;

    use super::*;

    use crate::domain::media::tests::bare_media;
    use crate::domain::media::{AudioStream, Rational, VideoStream};

    #[test]
    fn enums_round_trip() {
        for mode in ThemeMode::ALL {
            assert_eq!(theme_from_ui(theme_to_ui(mode)), mode);
        }
        for mode in [
            RenderMode::StreamCopy,
            RenderMode::Accurate,
            RenderMode::Auto,
        ] {
            assert_eq!(render_mode_from_ui(render_mode_to_ui(mode)), mode);
        }
    }

    #[test]
    fn settings_tells_when_the_media_tools_were_the_newest() {
        let now = Local.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap();
        let said = |then: Option<(u32, u32)>| {
            let newest_at = then.map(|(day, hour)| {
                Local
                    .with_ymd_and_hms(2026, 12, day, hour, 0, 0)
                    .unwrap()
                    .into()
            });
            media_tools_line(Some(MediaTools { newest_at }), now)
        };
        let rest = "They update by themselves after you close Cliptera.";
        assert_eq!(
            said(Some((23, 1))),
            format!("Up to date, checked today. {rest}")
        );
        // By the calendar, not 24 hours.
        assert_eq!(
            said(Some((22, 23))),
            format!("Up to date, checked yesterday. {rest}")
        );
        assert_eq!(
            said(Some((11, 9))),
            format!("Last checked 12 days ago. {rest}")
        );
        // The clock was put back since.
        assert_eq!(
            said(Some((25, 9))),
            format!("Up to date, checked today. {rest}")
        );
        assert_eq!(said(None), rest);
        // The system's tools are not Cliptera's to update.
        assert_eq!(media_tools_line(None, now), "");

        for (text, arabic) in [
            (said(Some((23, 1))), "اليوم"),
            (said(Some((22, 23))), "أمس"),
            (said(Some((21, 9))), "قبل يومين"),
            (said(Some((18, 9))), "قبل 5 أيام"),
            (said(Some((11, 9))), "قبل 12 يومًا"),
            (said(None), "وحدها"),
        ] {
            i18n::set(crate::domain::Language::Arabic);
            let translated = i18n::translate(&text);
            i18n::set(crate::domain::Language::English);
            assert!(translated.contains(arabic), "{text}: {translated}");
            assert!(!translated.contains("update"), "{translated}");
        }
    }

    #[test]
    fn media_view_formats_real_values() {
        let mut media = bare_media("/videos/recording.mkv", 2_538_240);
        media.format_long_name = Some("Matroska / WebM".into());
        media.size_bytes = Some(1_540_000_000);
        media.bit_rate = Some(4_853_000);
        media.video.push(VideoStream {
            index: 0,
            codec: Some("h264".into()),
            codec_long_name: None,
            profile: None,
            width: Some(1920),
            height: Some(1080),
            pixel_format: Some("yuv420p".into()),
            frame_rate: Rational::new(30_000, 1_001),
            bit_rate: None,
        });
        media.audio.push(AudioStream {
            index: 1,
            codec: Some("aac".into()),
            codec_long_name: None,
            sample_rate: Some(48_000),
            channels: Some(2),
            channel_layout: Some("stereo".into()),
            bit_rate: None,
        });
        let view = media_view(&media);
        assert_eq!(view.file_name, "recording.mkv");
        assert_eq!(view.duration, "00:42:18.240");
        assert_eq!(view.resolution, "1920 × 1080");
        assert_eq!(view.video_codec, "H.264");
        assert_eq!(view.frame_rate, "29.97 fps");
        assert_eq!(view.audio_codec, "AAC");
        assert_eq!(view.audio_detail, "48 kHz · stereo");
        assert_eq!(view.bit_rate, "4.85 Mb/s");
        assert_eq!(view.file_size, "1.54 GB");
        assert_eq!(view.format, "Matroska / WebM");
        assert!(view.has_video && view.has_audio && view.has_duration);
    }

    #[test]
    fn missing_values_stay_empty() {
        let mut media = bare_media("/a/b.mp4", 0);
        media.duration = None;
        let view = media_view(&media);
        assert_eq!(view.duration, "");
        assert_eq!(view.resolution, "");
        assert_eq!(view.bit_rate, "");
        assert_eq!(view.file_size, "");
        assert!(!view.has_duration && !view.has_video && !view.has_audio);
    }

    #[test]
    fn failed_status_has_user_and_technical_text() {
        let status = MediaStatus::Failed {
            path: PathBuf::from("/a/missing.mp4"),
            error: MediaLoadError::NotFound(PathBuf::from("/a/missing.mp4")),
        };
        let p = media_presentation(&status);
        assert_eq!(p.kind, ui::MediaStatusKind::Failed);
        assert_eq!(p.file_name, "missing.mp4");
        assert_eq!(p.error_title, "Unable to read this video");
        assert!(p.error_message.contains("doesn't exist"));
        assert_eq!(p.error_detail, "/a/missing.mp4 does not exist");
    }

    mod source_presentation {
        use std::path::PathBuf;

        use super::super::*;
        use crate::app::state::UrlField;
        use crate::domain::media::tests::bare_media;
        use crate::domain::source::{LiveStatus, RemoteMediaInfo, SourceUrl};
        use crate::domain::Settings;
        use crate::services::source::{SourceError, SourceRequestId};
        use crate::services::tools::{ToolAvailability, ToolKind, ToolSource, ToolStatus};

        fn state_with_url(text: &str) -> AppState {
            let mut state = AppState::new(Settings::default());
            state.url = UrlField::new(text.to_owned());
            state
        }

        fn remote(url: &str, info: RemoteMediaInfo) -> RemoteMediaSource {
            RemoteMediaSource::new(SourceUrl::parse(url).unwrap(), info)
        }

        #[test]
        fn platforms_map_to_icons() {
            assert_eq!(
                platform_kind(SourcePlatform::YouTube),
                ui::PlatformKind::Youtube
            );
            assert_eq!(platform_kind(SourcePlatform::Kick), ui::PlatformKind::Kick);
            assert_eq!(
                platform_kind(SourcePlatform::Unknown),
                ui::PlatformKind::Unknown
            );
            for mode in AppMode::ALL {
                assert_eq!(mode_from_ui(mode_to_ui(mode)), mode);
            }
        }

        #[test]
        fn url_status_empty_invalid_and_detected() {
            let p = url_presentation(&state_with_url(""));
            assert_eq!(p.kind, ui::UrlStatusKind::Empty);
            assert_eq!(p.text, "Waiting for a link");
            assert!(!p.can_validate);

            let p = url_presentation(&state_with_url("not a url"));
            assert_eq!(p.kind, ui::UrlStatusKind::Invalid);
            assert!(p.text.starts_with("Not a valid link"));
            assert!(!p.can_validate);

            let p = url_presentation(&state_with_url("https://youtu.be/abc"));
            assert_eq!(p.kind, ui::UrlStatusKind::Detected);
            assert_eq!(p.platform, ui::PlatformKind::Youtube);
            assert_eq!(p.text, "YouTube · press Open link");
            assert!(p.can_validate);

            let p = url_presentation(&state_with_url("https://vimeo.com/1"));
            assert_eq!(p.platform, ui::PlatformKind::Unknown);
            assert!(p.text.contains("vimeo.com"));
        }

        #[test]
        fn url_status_mentions_missing_yt_dlp() {
            let mut state = state_with_url("https://kick.com/x/videos/1");
            state.tools.push(ToolStatus {
                kind: ToolKind::YtDlp,
                availability: ToolAvailability::Unavailable {
                    source: ToolSource::SystemPath,
                    reason: "not found on PATH".into(),
                },
            });
            let p = url_presentation(&state);
            assert_eq!(p.text, "Kick · yt-dlp is needed to open it");
            assert!(p.can_validate, "Open link still explains what is missing");
        }

        #[test]
        fn url_status_follows_validation_of_the_same_url() {
            let mut state = state_with_url("https://youtu.be/abc");
            let url = SourceUrl::parse("https://youtu.be/abc").unwrap();
            state.remote = RemoteStatus::Validating {
                request: SourceRequestId::from_raw(1),
                url: url.clone(),
            };
            let p = url_presentation(&state);
            assert_eq!(p.kind, ui::UrlStatusKind::Validating);
            assert!(p.validating && !p.can_validate);

            state.remote = RemoteStatus::Ready(Box::new(remote(
                "https://youtu.be/abc",
                RemoteMediaInfo::default(),
            )));
            let p = url_presentation(&state);
            assert_eq!(p.kind, ui::UrlStatusKind::Validated);
            assert_eq!(p.text, "YouTube · Ready");

            state.remote = RemoteStatus::Failed {
                input: url.to_string(),
                error: SourceError::ToolUnavailable("x".into()),
            };
            let p = url_presentation(&state);
            assert_eq!(p.kind, ui::UrlStatusKind::Failed);
            assert_eq!(p.text, "Couldn't open it: yt-dlp is needed to open links.");

            // Editing the URL returns to detection for the new text.
            state.url = UrlField::new("https://twitch.tv/videos/9".into());
            let p = url_presentation(&state);
            assert_eq!(p.kind, ui::UrlStatusKind::Detected);
            assert_eq!(p.platform, ui::PlatformKind::Twitch);
        }

        #[test]
        fn source_card_for_local_and_remote() {
            let mut state = AppState::new(Settings::default());
            assert_eq!(source_view(&state).state, ui::SourceStateKind::None);

            state.media = MediaStatus::Ready(bare_media("/v/recording.mkv", 2_538_240));
            let view = source_view(&state);
            assert_eq!(view.state, ui::SourceStateKind::Ready);
            assert!(view.is_local);
            assert_eq!(view.title, "recording.mkv");
            assert_eq!(view.meta, "Audio only • 00:42:18.240");
            assert_eq!(view.detail, "/v/recording.mkv");

            state.media = MediaStatus::Empty;
            state.remote = RemoteStatus::Ready(Box::new(remote(
                "https://www.youtube.com/watch?v=x",
                RemoteMediaInfo {
                    title: Some("Some Video Title".into()),
                    extractor: Some("Youtube".into()),
                    duration: Some(Timecode::from_millis(5_534_000)),
                    width: Some(1920),
                    height: Some(1080),
                    channel: Some("Creator".into()),
                    ..RemoteMediaInfo::default()
                },
            )));
            let view = source_view(&state);
            assert!(!view.is_local);
            assert_eq!(view.platform, ui::PlatformKind::Youtube);
            assert_eq!(view.title, "Some Video Title");
            assert_eq!(view.meta, "YouTube • 1920×1080 • 01:32:14.000");
            assert_eq!(view.extra, "Channel: Creator");
            assert!(!view.live);
        }

        #[test]
        fn a_video_sent_without_sound_says_so() {
            let reel = "https://www.instagram.com/reel/Cx0Ab1Cd2Ef/";
            let mut state = AppState::new(Settings::default());
            state.remote = RemoteStatus::Ready(Box::new(remote(
                reel,
                RemoteMediaInfo {
                    extractor: Some("Instagram".into()),
                    duration: Some(Timecode::from_millis(125_700)),
                    width: Some(1080),
                    height: Some(1920),
                    sound: Some(false),
                    ..RemoteMediaInfo::default()
                },
            )));
            assert_eq!(
                source_view(&state).meta,
                "Instagram • 1080×1920 • 00:02:05.700 • No\u{a0}sound"
            );

            // Saved: its line in Done and the bar below say why it is silent,
            // before a long file name can hide it.
            let saved = |url: &str, silent: bool| Download {
                id: 1,
                url: SourceUrl::parse(url).unwrap(),
                title: "Video by someone".into(),
                state: DownloadState::Finished {
                    output: PathBuf::from("/v/Video by someone [Cx0Ab1Cd2Ef].mp4"),
                },
                silent,
            };
            state.mode = AppMode::Download;
            state.downloads = vec![saved(reel, true)];
            let said = "Saved, but Instagram sends this video without sound";
            assert_eq!(finished_download_views(&state)[0].status, said);
            let dock = dock_view(&state);
            assert_eq!(dock.status, said);
            assert_eq!(dock.output, "/v/Video by someone [Cx0Ab1Cd2Ef].mp4");
            // A site Cliptera doesn't know by name.
            state.downloads = vec![saved("https://example.com/v/1", true)];
            assert_eq!(
                dock_view(&state).status,
                "Saved, but the site sends this video without sound"
            );
            // With sound, as ever.
            state.downloads = vec![saved(reel, false)];
            let said = "Saved Video by someone [Cx0Ab1Cd2Ef].mp4";
            assert_eq!(finished_download_views(&state)[0].status, said);
            assert_eq!(dock_view(&state).status, said);
        }

        #[test]
        fn facts_break_between_them_only() {
            assert_eq!(
                facts(&[
                    "1920 × 1080",
                    "",
                    "AAC · 48 kHz · mono",
                    "39.7 MB",
                    "QuickTime / MOV"
                ]),
                "1920\u{a0}×\u{a0}1080 • AAC · 48\u{a0}kHz · mono • 39.7\u{a0}MB • QuickTime / MOV"
            );
            assert_eq!(
                facts(&["Audio only", "00:42:18.240"]),
                "Audio only • 00:42:18.240"
            );
        }

        #[test]
        fn source_card_loading_and_failed() {
            let mut state = AppState::new(Settings::default());
            state.remote = RemoteStatus::Validating {
                request: SourceRequestId::from_raw(3),
                url: SourceUrl::parse("https://kick.com/a").unwrap(),
            };
            let view = source_view(&state);
            assert_eq!(view.state, ui::SourceStateKind::Loading);
            assert_eq!(view.platform, ui::PlatformKind::Kick);

            state.remote = RemoteStatus::Failed {
                input: "https://kick.com/a".into(),
                error: SourceError::Network("Unable to download webpage".into()),
            };
            let view = source_view(&state);
            assert_eq!(view.state, ui::SourceStateKind::Failed);
            assert_eq!(view.error_title, "This link couldn't be opened");
            assert!(view.error_message.contains("internet connection"));
            assert_eq!(
                view.error_detail,
                "network error: Unable to download webpage"
            );

            state.remote = RemoteStatus::Idle;
            state.media = MediaStatus::Failed {
                path: PathBuf::from("/x/broken.mp4"),
                error: MediaLoadError::NotFound(PathBuf::from("/x/broken.mp4")),
            };
            let view = source_view(&state);
            assert_eq!(view.state, ui::SourceStateKind::Failed);
            assert!(view.is_local);
            assert_eq!(view.error_title, "Unable to read this video");
        }

        #[test]
        fn timeline_uses_the_real_duration() {
            let none = timeline_view(None, None, Timecode::ZERO, None);
            assert!(!none.timeline.active);
            assert_eq!(none.range.duration, "00:00:00.000");

            let local = MediaSource::Local(bare_media("/v/a.mkv", 2_538_240));
            let view = timeline_view(Some(&local), None, Timecode::ZERO, None);
            let ClipRangeView {
                timeline, range, ..
            } = &view;
            assert!(timeline.active && timeline.has_duration && timeline.selectable);
            assert_eq!(range.duration, "00:42:18.240");
            assert_eq!(range.start, "00:00:00.000");
            assert_eq!(range.end, "00:42:18.240");
            assert_eq!((range.start_fraction, range.end_fraction), (0.0, 1.0));
            // Nothing changed: the window isn't drawn again for it.
            let again = timeline_view(Some(&local), None, Timecode::ZERO, None);
            assert!(view == again);

            let selection = TimeRange::new(
                Timecode::from_millis(634_560),
                Timecode::from_millis(1_269_120),
            )
            .unwrap();
            let range = timeline_view(Some(&local), Some(selection), Timecode::ZERO, None).range;
            assert_eq!(range.duration, "00:10:34.560");
            assert_eq!((range.start_fraction, range.end_fraction), (0.25, 0.5));
        }

        #[test]
        fn while_a_video_plays_only_what_moves_is_told_anew() {
            let local = MediaSource::Local(bare_media("/v/a.mkv", 3_600_000));
            let at = |ms| {
                let position = Timecode::from_millis(ms);
                timeline_view(Some(&local), None, position, None)
            };
            let first = at(1_800_000);
            assert_eq!(first.range.playhead, 0.5);
            // A tenth of a second is less than a pixel of an hour's track.
            assert!(at(1_800_100) == first);
            let later = at(1_803_000);
            assert!(later.range != first.range);
            assert!(later.timeline == first.timeline && later.kept == first.kept);

            let mut playback = Playback {
                position: Timecode::from_millis(1_500),
                duration: Some(Timecode::from_millis(3_000)),
                ..Playback::default()
            };
            let (steady, played) = (playback_view(&playback), played_view(&playback));
            assert_eq!(played.position, 0.5);
            assert_eq!(played.text, "00:00:01.500 / 00:00:03.000");
            playback.position = Timecode::from_millis(1_600);
            assert!(playback_view(&playback) == steady);
            assert!(played_view(&playback) != played);
        }

        #[test]
        fn the_track_tells_the_time_under_the_pointer() {
            let mut state = AppState::new(Settings::default());
            assert_eq!(timeline_time(&state, 0.5), "");
            state.media = MediaStatus::Ready(bare_media("/v/a.mkv", 20_000));
            assert_eq!(timeline_time(&state, 0.5), "00:00:10.000");
            state.media = MediaStatus::Ready(bare_media("/v/a.mkv", 7_200_000));
            assert_eq!(timeline_time(&state, 0.75), "01:30:00");
            let local = MediaSource::Local(bare_media("/v/a.mkv", 20_000));
            let view = timeline_view(Some(&local), None, Timecode::from_millis(5_000), None);
            assert_eq!(view.range.playhead, 0.25);
        }

        #[test]
        fn timeline_for_live_and_unknown_duration() {
            let live = MediaSource::Remote(remote(
                "https://twitch.tv/someone",
                RemoteMediaInfo {
                    live_status: LiveStatus::IsLive,
                    ..RemoteMediaInfo::default()
                },
            ));
            let view = timeline_view(
                Some(&live),
                None,
                Timecode::from_millis(90_000),
                Some((Timecode::from_millis(60_000), Timecode::from_millis(90_000))),
            );
            let ClipRangeView {
                timeline,
                range,
                kept,
            } = view;
            assert!(timeline.live && timeline.active);
            assert!(!timeline.has_duration && timeline.selectable);
            assert!(!timeline.has_selection);
            assert_eq!(range.duration, "00:00:30.000");
            assert_eq!(range.end, "00:01:30.000");
            assert_eq!(
                timeline.note,
                "Drag the handles, or press I and O, to choose the clip"
            );
            assert_eq!(kept, "0:30");
            let waiting = timeline_view(Some(&live), None, Timecode::ZERO, None);
            assert!(!waiting.timeline.selectable);
            let waiting = waiting.range;
            assert_eq!(
                (waiting.duration.as_str(), waiting.end.as_str()),
                ("LIVE", "LIVE")
            );

            let mut media = bare_media("/v/a.mkv", 0);
            media.duration = None;
            let view = timeline_view(Some(&MediaSource::Local(media)), None, Timecode::ZERO, None);
            assert!(!view.timeline.has_duration);
            assert_eq!(view.range.duration, "Unknown");
        }

        #[test]
        fn output_name_is_suggested_and_validated() {
            let mut state = AppState::new(Settings::default());
            assert_eq!(output_name_presentation(&state).0, "my_clip.mp4");
            state.media = MediaStatus::Ready(bare_media("/v/recording.mkv", 1_000));
            assert_eq!(output_name_presentation(&state).0, "recording_clip.mp4");
            state.output_name = "bad/name.mp4".into();
            assert_eq!(
                output_name_presentation(&state).1,
                "The name can't contain \"/\""
            );
            i18n::set(crate::domain::Language::Arabic);
            assert_eq!(
                output_name_presentation(&state).1,
                "لا يمكن أن يحتوي الاسم على \"/\""
            );
            // Two sentences, each found in the catalogue.
            state.settings.auto_edit.subtitles = true;
            assert_eq!(
                auto_hint(&state),
                "الترجمة تحتاج إعدادًا لمرة واحدة. راجع الترجمة التلقائية قبل النشر."
            );
            i18n::set(crate::domain::Language::English);
        }

        #[test]
        fn status_maps_every_kind() {
            let status = SystemStatus {
                kind: SystemStatusKind::MissingDependency,
                headline: "Missing dependency".into(),
                detail: "Not found: FFmpeg".into(),
            };
            let view = status_view(&status);
            assert_eq!(view.kind, ui::StatusKind::MissingDependency);
            assert_eq!(view.headline, "Missing dependency");
        }
    }
}
