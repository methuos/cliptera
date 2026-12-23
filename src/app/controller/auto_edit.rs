//! Cuts & Subtitles: cut the quiet parts of the open local video, or cut it by time,
//! and subtitle it: a song with its lyrics, or what is said.

use super::*;
use crate::app::state::{AutoTask, KeptTranscript};
use crate::domain::{correction, lyrics, AutoEditSettings, CutMode, SubtitleKind};
use crate::services::auto_edit::{
    output_name, parts_folder, subtitled_name, AutoEditEvent, AutoEditUpdate, EditRequest,
    EditSummary, Subtitles,
};

impl AppController {
    pub(super) fn refresh_speech(&mut self) {
        self.state.auto.speech_ready = self.auto_edit.speech().is_some();
        self.state.auto.speech_setup = self.auto_edit.speech_setup();
    }

    pub(super) fn set_auto_edit_settings(&mut self, settings: AutoEditSettings) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        let kind = self.state.settings.auto_edit.kind;
        self.update_settings(|s| s.auto_edit = settings);
        // The lines to check show the lyrics for a song, what was heard for
        // a podcast.
        if settings.kind != kind {
            self.show_lyrics();
        }
        Update::Auto
    }

    /// The lyrics pasted for the video: only Song subtitles show them.
    fn lyrics(&self) -> String {
        match self.state.settings.auto_edit.kind {
            SubtitleKind::Song => self.state.auto.real_text.clone(),
            SubtitleKind::Podcast => String::new(),
        }
    }

    pub(super) fn set_part_length(&mut self, text: String) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        match part_seconds(&text) {
            Some(seconds) => {
                self.state.auto.part_text = None;
                self.update_settings(|s| s.auto_edit.part_seconds = seconds);
            }
            None => self.state.auto.part_text = Some(text),
        }
        Update::Auto
    }

    /// Another video is being opened: what was said about the last one no
    /// longer applies. One that is still being cut goes on.
    pub(super) fn forget_auto_result(&mut self) {
        let auto = &mut self.state.auto;
        // Another page's video is not this page's.
        if auto.task.is_none() && self.state.source_page == AppMode::Auto {
            auto.status.clear();
            auto.failed = false;
            auto.output = None;
            // The lyrics were the last video's.
            if auto.real_for.take().is_some() {
                auto.real_text.clear();
            }
        }
    }

    fn auto_error(&mut self, message: impl Into<String>) -> Update {
        let message = message.into();
        tracing::warn!("Cuts & Subtitles: {message}");
        self.state.auto.status = message;
        self.state.auto.failed = true;
        Update::Auto
    }

    fn begin(&mut self, task: AutoTask, status: &str) -> Update {
        tracing::info!("Cuts & Subtitles: {status}");
        self.state.auto.task = Some(task);
        self.state.auto.source = match task {
            AutoTask::Editing | AutoTask::Writing => {
                self.state.loaded_media().map(|m| m.path.clone())
            }
            AutoTask::Installing => None,
        };
        self.state.auto.duration = self
            .state
            .loaded_media()
            .and_then(|m| m.duration)
            .map_or(0.0, |d| d.as_secs_f64());
        self.state.auto.status = status.to_owned();
        self.state.auto.progress = None;
        self.state.auto.failed = false;
        self.state.auto.output = None;
        Update::Auto
    }

    pub(super) fn start_auto_edit(&mut self) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        let Some(media) = self.state.loaded_media().cloned() else {
            return self.auto_error("Open a video from this computer first");
        };
        let settings = self.state.settings.auto_edit;
        let by_time = settings.cut == CutMode::ByTime;
        if !media.has_video() {
            return self.auto_error("This file has no picture to cut");
        }
        if !media.has_audio() && !(by_time && !settings.wants_subtitles()) {
            return self.auto_error("Pauses and subtitles need a video with sound");
        }
        if by_time && self.state.auto.part_text.is_some() {
            return self.auto_error("Type the length of each cut, such as 1:30");
        }
        let Some(duration) = media.duration else {
            return self.auto_error("The video's duration is unknown");
        };
        if by_time && duration.as_secs_f64() / f64::from(settings.part_seconds.max(1)) > 1000.0 {
            return self.auto_error("That makes over 1000 parts; choose a longer length");
        }
        let text = self.lyrics();
        let artist = artist_of(&media.path);
        let sung = lyrics::sung(&text, artist.as_deref());
        let real = !sung.text.is_empty();
        if real && settings.wants_subtitles() {
            let words = sung.text.split_whitespace().count();
            tracing::info!("Cuts & Subtitles: the subtitles show the {words} words of the lyrics");
        }
        let subtitles = if !settings.wants_subtitles() {
            Subtitles::Off
        } else {
            match self.state.auto.transcript.as_mut() {
                // With the words the user corrected or pasted.
                Some(kept)
                    if kept.source == media.path && kept.transcript.serves(settings.language) =>
                {
                    if kept.matched_text.as_deref().unwrap_or("") != text.as_str() {
                        show_text(kept, &text, artist.as_deref());
                    }
                    Subtitles::Ready(kept.words())
                }
                _ => match self.auto_edit.speech() {
                    Some(tools) if real => Subtitles::Fit {
                        tools,
                        text: sung.text,
                    },
                    Some(tools) => Subtitles::Transcribe(tools),
                    None if settings.cut == CutMode::Whole => {
                        return self.auto_error("Set up subtitles first")
                    }
                    None => {
                        return self
                            .auto_error("Set up subtitles first, or choose Without subtitles")
                    }
                },
            }
        };
        let (ffmpeg, ffprobe) = match self.media_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.auto_error(reason),
        };
        let directory = self
            .state
            .settings
            .output
            .directory
            .clone()
            .or_else(|| media.path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        self.auto_edit.edit(EditRequest {
            ffmpeg,
            ffprobe,
            duration: duration.as_secs_f64(),
            resolution: media.resolution(),
            frame_rate: media.frame_rate(),
            has_audio: media.has_audio(),
            settings,
            subtitles,
            look: self.state.settings.subtitles.look(),
            output: directory.join(match settings.cut {
                CutMode::Pauses => output_name(&media.path),
                CutMode::ByTime => parts_folder(&media.path),
                CutMode::Whole => subtitled_name(&media.path),
            }),
            source: media.path,
        });
        self.begin(AutoTask::Editing, "Starting")
    }

    fn media_tools(&self) -> Result<(PathBuf, PathBuf), String> {
        Ok((
            self.tool_path(ToolKind::Ffmpeg)?,
            self.tool_path(ToolKind::Ffprobe)?,
        ))
    }

    /// Transcribes the open video without cutting it, so its words can be
    /// checked and corrected first.
    pub(super) fn write_subtitles(&mut self) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        let Some(media) = self.state.loaded_media().cloned() else {
            return self.auto_error("Open a video from this computer first");
        };
        if !media.has_audio() {
            return self.auto_error("Subtitles need a video with sound");
        }
        let Some(duration) = media.duration else {
            return self.auto_error("The video's duration is unknown");
        };
        let Some(tools) = self.auto_edit.speech() else {
            return self.auto_error("Set up subtitles first");
        };
        let (ffmpeg, ffprobe) = match self.media_tools() {
            Ok(tools) => tools,
            Err(reason) => return self.auto_error(reason),
        };
        self.auto_edit.transcribe(EditRequest {
            ffmpeg,
            ffprobe,
            duration: duration.as_secs_f64(),
            resolution: media.resolution(),
            frame_rate: media.frame_rate(),
            has_audio: true,
            settings: self.state.settings.auto_edit,
            subtitles: Subtitles::Transcribe(tools),
            look: self.state.settings.subtitles.look(),
            // Nothing is saved.
            output: PathBuf::new(),
            source: media.path,
        });
        self.begin(AutoTask::Writing, "Starting")
    }

    /// Text typed into one line of the subtitle list. Used the next time the
    /// video is cut.
    pub(super) fn correct_subtitle(&mut self, line: usize, text: &str) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        let changed = self
            .state
            .auto
            .transcript
            .as_mut()
            .is_some_and(|kept| correction::correct(&mut kept.lines, line, text));
        if changed {
            Update::Auto
        } else {
            Update::Nothing
        }
    }

    /// What the Lyrics box holds. The subtitles of a video already heard
    /// show it at once, timed by the voice; otherwise the cut does.
    pub(super) fn set_real_text(&mut self, text: String) -> Update {
        if self.state.auto.task.is_some() || self.state.auto.real_text == text {
            return Update::Nothing;
        }
        self.state.auto.real_text = text;
        let media = self.state.loaded_media().map(|m| m.path.clone());
        self.state.auto.real_for.clone_from(&media);
        // A podcast's lines are what was heard: the lyrics wait for Song.
        if self.state.settings.auto_edit.kind != SubtitleKind::Song {
            return Update::Nothing;
        }
        self.show_lyrics()
    }

    /// Shows the lyrics (none for a podcast) in the lines of the open
    /// video's transcript, if it has one for the language chosen.
    fn show_lyrics(&mut self) -> Update {
        let Some(media) = self.state.loaded_media().map(|m| m.path.clone()) else {
            return Update::Nothing;
        };
        let language = self.state.settings.auto_edit.language;
        let text = self.lyrics();
        let artist = artist_of(&media);
        match self.state.auto.transcript.as_mut() {
            Some(kept) if kept.source == media && kept.transcript.serves(language) => {
                // Matching a long text on every key would be slow: it waits
                // for the cut.
                let pairs = kept.transcript.words.len() * text.split_whitespace().count();
                if pairs > LIVE_PAIRS {
                    kept.paste_note =
                        vec!["A long text: it is timed when the video is cut.".into()];
                } else {
                    show_text(kept, &text, artist.as_deref());
                }
                Update::Auto
            }
            _ => Update::Nothing,
        }
    }

    pub(super) fn install_speech(&mut self) -> Update {
        if self.state.auto.task.is_some() {
            return Update::Nothing;
        }
        self.auto_edit.install_speech();
        self.begin(AutoTask::Installing, "Setting up subtitles")
    }

    pub(super) fn cancel_auto(&mut self) -> Update {
        let Some(task) = self.state.auto.task.take() else {
            return Update::Nothing;
        };
        self.auto_edit.cancel();
        self.state.auto.progress = None;
        self.state.auto.status = match task {
            AutoTask::Editing | AutoTask::Writing => "Cancelled",
            AutoTask::Installing => "Cancelled. What was downloaded is kept for the next time.",
        }
        .into();
        tracing::warn!("Cuts & Subtitles cancelled");
        Update::Auto
    }

    pub(super) fn on_auto_edit_event(&mut self, event: AutoEditEvent) -> Update {
        if !self.auto_edit.is_current(event.task) {
            return Update::Nothing;
        }
        let auto = &mut self.state.auto;
        let mut files = Vec::new();
        match event.update {
            AutoEditUpdate::Progress { text, fraction } => {
                auto.status = text;
                auto.progress = fraction;
                return Update::Auto;
            }
            AutoEditUpdate::Transcribed(transcript) => {
                // A song's lyrics, if pasted, go in at once, timed the same
                // way as the cut that may be running.
                let text = match self.state.settings.auto_edit.kind {
                    SubtitleKind::Song => auto.real_text.clone(),
                    SubtitleKind::Podcast => String::new(),
                };
                let duration = auto.duration;
                auto.transcript = auto.source.clone().map(|path| {
                    let artist = artist_of(&path);
                    let mut kept = KeptTranscript::new(path, transcript, duration);
                    show_text(&mut kept, &text, artist.as_deref());
                    kept
                });
                return Update::Nothing;
            }
            AutoEditUpdate::Finished(Ok(summary)) => {
                // Settings can't change while a task runs.
                auto.status = describe(&summary, self.state.settings.auto_edit.cut);
                auto.output = summary.files.first().cloned();
                files = summary.files;
            }
            AutoEditUpdate::Finished(Err(error)) | AutoEditUpdate::Written(Err(error)) => {
                auto.status = error;
                auto.failed = true;
            }
            AutoEditUpdate::Written(Ok(0)) => {
                auto.status = "No words were heard".into();
            }
            AutoEditUpdate::Written(Ok(words)) => {
                // The name of the button that cuts.
                let cut = self.state.settings.auto_edit.cut.action();
                let words = match words {
                    1 => "1 word".to_owned(),
                    n => format!("{n} words"),
                };
                auto.status = format!("{words} written. Check them, then press {cut}.");
            }
            AutoEditUpdate::SpeechInstalled(Ok(())) => {
                auto.status = "Subtitles are ready".into();
            }
            AutoEditUpdate::SpeechInstalled(Err(error)) => {
                auto.status = format!("Subtitles could not be set up: {error}");
                auto.failed = true;
            }
        }
        auto.task = None;
        auto.progress = None;
        if auto.failed {
            tracing::error!("Cuts & Subtitles: {}", auto.status);
            let status = auto.status.clone();
            if self.state.mode != AppMode::Auto {
                self.problem("Cuts & Subtitles didn't finish", &status);
            }
        } else {
            tracing::info!("Cuts & Subtitles: {}", auto.status);
        }
        self.auto_edit.finish();
        self.refresh_speech();
        if !files.is_empty() {
            self.saved_to_edit(&files);
        }
        Update::Auto
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// Above this many pairs of a heard and a typed word, the real words are
/// timed when the video is cut rather than on every key.
const LIVE_PAIRS: usize = 20_000_000;

/// The singer, when the video's file name gives it ("Artist - Song").
fn artist_of(path: &std::path::Path) -> Option<String> {
    let title = path.file_stem()?.to_str()?;
    lyrics::artist(title).map(str::to_owned)
}

/// Shows `text`, the words really said, in place of the heard ones: every
/// word that is sung, timed by the voice. Without any, the heard lines come
/// back.
fn show_text(kept: &mut KeptTranscript, text: &str, artist: Option<&str>) {
    let heard = kept
        .before_paste
        .take()
        .unwrap_or_else(|| kept.lines.clone());
    let sung = lyrics::sung(text, artist);
    kept.matched_text = (!text.trim().is_empty()).then(|| text.to_owned());
    if sung.text.is_empty() {
        kept.lines = heard;
        let note = kept.matched_text.as_ref().map(|_| {
            "Nothing in it is sung: it only has what a lyrics page adds, so the subtitles show what was heard."
                .to_owned()
        });
        kept.paste_note = note.into_iter().collect();
        return;
    }
    let real = correction::timed(&correction::words(&heard), &sung.text, kept.span);
    kept.lines = correction::lines(&real.words);
    kept.before_paste = Some(heard);
    kept.paste_note = describe_timed(&real, &sung.left_out);
}

/// How the words were timed, a sentence each.
fn describe_timed(real: &correction::Timed, left_out: &[String]) -> Vec<String> {
    let all = real.words.len();
    let mut said = vec![format!(
        "The subtitles show your {}, timed by the voice.",
        count(all, "word", "words")
    )];
    if real.found * 2 < all {
        said.push(format!(
            "Only {} heard just as written, so check the times below.",
            count(real.found, "word was", "words were")
        ));
    }
    if real.outside * 5 > all.max(5) {
        said.push(
            "Much of it wasn't heard in this video and sits at its start or end: paste only what this video says."
                .into(),
        );
    }
    if !left_out.is_empty() {
        let shown: Vec<String> = left_out.iter().take(4).map(|l| format!("“{l}”")).collect();
        let more = match left_out.len().saturating_sub(4) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        said.push(format!(
            "Left out what the lyrics page added: {}{more}.",
            shown.join(", ")
        ));
    }
    said.push("Empty the box to show what was heard instead.".into());
    said
}

/// Whole seconds, at least one: `90`, `1:30`, `1:00:00`.
fn part_seconds(text: &str) -> Option<u32> {
    let seconds = text.trim().parse::<Timecode>().ok()?.as_secs_f64();
    (seconds >= 1.0 && seconds.fract() == 0.0 && seconds <= 86_400.0).then_some(seconds as u32)
}

fn describe(summary: &EditSummary, cut: CutMode) -> String {
    let clock = |seconds: f64| {
        let s = seconds.round() as u64;
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    };
    let count = |n: usize, what: &str| match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    };
    let cuts = match (cut, summary.cuts) {
        (CutMode::ByTime, n) => count(n, "part"),
        (CutMode::Whole, _) if summary.words == Some(0) => "no words were heard".to_owned(),
        (CutMode::Whole, _) => "subtitles added".to_owned(),
        (CutMode::Pauses, 0) => "nothing was quiet enough to cut".to_owned(),
        (CutMode::Pauses, n) => format!(
            "{} cut, {} → {}",
            count(n, "pause"),
            clock(summary.before),
            clock(summary.after)
        ),
    };
    let subtitles = match summary.words {
        Some(0) if cut != CutMode::Whole => ", no words were heard",
        _ => "",
    };
    let name = file_name_lossy(&summary.output);
    format!("Saved {name} · {cuts}{subtitles}")
}
