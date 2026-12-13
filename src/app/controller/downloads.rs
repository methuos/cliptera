//! Download's three link boxes. Each checks its link and downloads it on its
//! own, beside the others, whatever else Cliptera does meanwhile.

use super::*;
use crate::domain::source::{RemoteMediaInfo, SourcePlatform, SourceUrl};
use crate::services::source::SourceRequestId;

/// Why a box's link isn't downloaded, for a live stream.
const LIVE_IN_BOX: &str = "This is a live stream: record it on the Record page";

/// Why a box's link isn't downloaded as sound only: its site sends none.
fn no_sound_to_save(site: SourcePlatform) -> String {
    match site {
        SourcePlatform::Unknown => {
            "The site sends this video without sound, so there is none to save".into()
        }
        site => format!(
            "{} sends this video without sound, so there is none to save",
            site.label()
        ),
    }
}

impl AppController {
    pub(super) fn edit_box(&mut self, slot: usize, text: String) -> Update {
        let Some(entry) = self.state.download_boxes.get_mut(slot) else {
            return Update::Nothing;
        };
        if entry.busy() || entry.text == text {
            return Update::Nothing;
        }
        entry.text = text;
        entry.problem = None;
        Update::Source
    }

    /// Checks the link in box `slot`; once checked, it downloads.
    pub(super) fn start_box(&mut self, slot: usize) -> Update {
        let Some(entry) = self.state.download_boxes.get(slot) else {
            return Update::Nothing;
        };
        if !entry.can_start() {
            return Update::Nothing;
        }
        let problem = match SourceUrl::parse(entry.text.trim()) {
            Err(error) => Err(error.user_message()),
            Ok(url) => {
                let elsewhere = self
                    .state
                    .download_boxes
                    .iter()
                    .enumerate()
                    .find(|(other, b)| {
                        *other != slot && self.box_url(b).is_some_and(|other| other == url)
                    });
                match elsewhere {
                    Some((other, _)) => Err(format!(
                        "This video is already downloading in box {}",
                        other + 1
                    )),
                    None => Ok(url),
                }
            }
        };
        let url = match problem {
            Ok(url) => url,
            Err(problem) => {
                tracing::warn!("Box {}: {problem}", slot + 1);
                self.state.download_boxes[slot].problem = Some(problem);
                return Update::Source;
            }
        };
        let tool = self
            .state
            .tool(ToolKind::YtDlp)
            .and_then(|status| status.usable_path().map(Path::to_path_buf));
        let Some(tool) = tool else {
            self.state.download_boxes[slot].problem = Some(SourceError::YT_DLP_REQUIRED.into());
            return Update::Source;
        };
        tracing::info!("Box {}: checking {url}", slot + 1);
        let request = self.sources.inspect_for_box(slot, url.clone(), tool);
        let entry = &mut self.state.download_boxes[slot];
        entry.checking = Some((request, url));
        entry.problem = None;
        Update::Source
    }

    /// The link box `entry` is checking or downloading.
    fn box_url(&self, entry: &DownloadBox) -> Option<SourceUrl> {
        if let Some((_, url)) = &entry.checking {
            return Some(url.clone());
        }
        let id = entry.download?;
        self.state
            .downloads
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.url.clone())
    }

    /// Every free box with a link starts.
    pub(super) fn start_all_boxes(&mut self) -> Update {
        let mut update = Update::Nothing;
        for slot in 0..MAX_DOWNLOADS {
            if self.state.download_boxes[slot].can_start() && self.start_box(slot) == Update::Source
            {
                update = Update::Source;
            }
        }
        update
    }

    pub(super) fn cancel_box(&mut self, slot: usize) -> Update {
        let Some(entry) = self.state.download_boxes.get_mut(slot) else {
            return Update::Nothing;
        };
        if let Some((request, _)) = entry.checking.take() {
            self.sources.cancel_check(request);
            return Update::Source;
        }
        let download = entry.download;
        match download {
            Some(id) if self.cancel_download(id) => Update::Source,
            _ => Update::Nothing,
        }
    }

    /// Stops every box's check.
    pub(super) fn cancel_box_checks(&mut self) -> bool {
        let mut any = false;
        for entry in &mut self.state.download_boxes {
            if let Some((request, _)) = entry.checking.take() {
                self.sources.cancel_check(request);
                any = true;
            }
        }
        any
    }

    pub(super) fn box_inspected(
        &mut self,
        slot: usize,
        request: SourceRequestId,
        url: SourceUrl,
        result: Result<RemoteMediaInfo, SourceError>,
    ) -> Update {
        let current = self
            .state
            .download_boxes
            .get(slot)
            .and_then(|entry| entry.checking.as_ref())
            .is_some_and(|(pending, _)| *pending == request);
        if !current {
            return Update::Nothing;
        }
        self.sources.finish_check(request);
        self.state.download_boxes[slot].checking = None;
        let started = match result {
            Err(error) => {
                tracing::error!("Box {}: unable to inspect {url}: {error}", slot + 1);
                Err(error.user_message())
            }
            Ok(info) => {
                let source = RemoteMediaSource::new(url, info);
                if source.metadata.is_live() {
                    Err(LIVE_IN_BOX.to_owned())
                } else if self.state.settings.download.audio_only
                    && source.metadata.sound == Some(false)
                {
                    // yt-dlp would fetch the video only to find no sound in it.
                    // The site named as its saved line would name it.
                    Err(no_sound_to_save(source.url.platform()))
                } else {
                    self.remember(source.url.to_string(), lasting_name(&source));
                    self.start_download(&source).map_err(str::to_owned)
                }
            }
        };
        let entry = &mut self.state.download_boxes[slot];
        match started {
            Ok(id) => entry.download = Some(id),
            Err(problem) => {
                tracing::warn!("Box {}: {problem}", slot + 1);
                entry.problem = Some(problem);
            }
        }
        Update::Source
    }

    /// Download `id` ended: its box is free again. A saved one empties it; a
    /// failed one keeps its link, to try again, and says why.
    pub(super) fn free_box(&mut self, id: u64, failed: Option<String>) {
        let Some(entry) = self
            .state
            .download_boxes
            .iter_mut()
            .find(|entry| entry.download == Some(id))
        else {
            return;
        };
        entry.download = None;
        match failed {
            Some(problem) => entry.problem = Some(problem),
            None => entry.text.clear(),
        }
    }
}
