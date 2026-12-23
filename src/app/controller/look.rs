//! Looking along the Clip Range of a video, from this computer or online: the
//! picture under the pointer, and the preview following what is dragged. The
//! player isn't asked for these: it goes once to where the user lets go.
//!
//! An online video has its pictures from a small version of it, and until its
//! player gets there, which may take seconds, the small picture stands in for
//! the preview. A live stream shows only times, and is left as it is.

use std::sync::Arc;

use super::*;
use crate::app::state::Look;
use crate::services::playback::SmallVideo;
use crate::services::thumbnails::{
    Footage, Online, SmallCopy, Thumbnail, ThumbnailFactory, Thumbnails, Video,
};

/// The small version of an open online video.
pub(super) struct Small {
    /// The link of the video.
    page: SourceUrl,
    /// Over the network: used until there is a copy.
    online: Option<Online>,
    pub(super) copy: Option<Arc<SmallCopy>>,
}

impl AppController {
    /// Gives the Clip Range its pictures; without it only times are shown.
    pub fn set_thumbnails(&mut self, factory: ThumbnailFactory) {
        let mut thumbnails = Thumbnails::new(factory);
        thumbnails.set_hardware_decoding(self.state.settings.hardware_decoding);
        self.thumbnails = Some(thumbnails);
    }

    /// The video the Clip Range is of, unless there are no pictures of it.
    fn looked_at(&self) -> Option<Video> {
        let shown = matches!(self.state.mode, AppMode::Clip | AppMode::Studio);
        if !shown || !self.state.playback.has_media() {
            return None;
        }
        if let Some(media) = self.state.loaded_media() {
            return Video::of(media);
        }
        let source = self.online_video()?;
        let small = self.small.iter().find(|small| small.page == source.url)?;
        let footage = match &small.copy {
            Some(copy) => copy.footage(),
            None => Footage::Online(small.online.clone()?),
        };
        let (info, playback) = (&source.metadata, &self.state.playback);
        let length = info.duration.or(playback.duration);
        Video::online(source.url.as_str(), length, info.frame_rate, footage)
    }

    /// The open source, if it is an online video and not a live stream.
    pub(super) fn online_video(&self) -> Option<&RemoteMediaSource> {
        match &self.state.remote {
            RemoteStatus::Ready(source) if !source.metadata.is_live() => Some(source),
            _ => None,
        }
    }

    /// The video at `page` plays, and this is its small version: a copy of it
    /// is made, unless there is one.
    pub(super) fn keep_small(&mut self, page: &SourceUrl, small: Option<SmallVideo>) {
        self.forget_small();
        let Some(SmallVideo {
            online,
            copied_from,
        }) = small.filter(|_| self.thumbnails.is_some())
        else {
            return;
        };
        if let Some(known) = self.small.iter_mut().find(|small| small.page == *page) {
            // Its links may have run out.
            known.online = online;
            if known.copy.is_some() {
                return;
            }
        } else {
            self.small.push(Small {
                page: page.clone(),
                online,
                copy: None,
            });
        }
        let tool = self.state.tool(ToolKind::YtDlp);
        let tool = tool.and_then(|status| status.usable_path().map(Path::to_path_buf));
        if let (Some(tool), Some(from)) = (tool, copied_from) {
            self.sources.copy_small(page.clone(), &tool, from);
        }
    }

    /// Lets go of the small versions of videos no page has open any more, and
    /// stops copying them: whatever took their place.
    pub(super) fn forget_small(&mut self) {
        if self.small.iter().all(|small| self.has_open(&small.page)) {
            return;
        }
        let mut small = std::mem::take(&mut self.small);
        small.retain(|small| self.has_open(&small.page));
        self.sources
            .forget_copies(|page| small.iter().any(|small| small.page == *page));
        self.small = small;
    }

    /// Whether the video at `page` is open on some page of Cliptera, or is
    /// being looked up there again.
    fn has_open(&self, page: &SourceUrl) -> bool {
        let parked = self.state.parked.iter().map(|(_, source)| &source.remote);
        std::iter::once(&self.state.remote)
            .chain(parked)
            .any(|remote| match remote {
                RemoteStatus::Ready(source) => source.url == *page,
                RemoteStatus::Validating { url, .. } => url == page,
                _ => false,
            })
    }

    pub(super) fn on_small_copy(
        &mut self,
        page: &SourceUrl,
        result: Result<Arc<SmallCopy>, SourceError>,
    ) -> Update {
        let Some(small) = self.small.iter_mut().find(|small| small.page == *page) else {
            return Update::Nothing;
        };
        match result {
            Ok(copy) => small.copy = Some(copy),
            Err(error) => {
                tracing::info!("The Clip Range's pictures come over the network: {error}");
                return Update::Nothing;
            }
        }
        tracing::info!("The Clip Range's pictures come from a small copy");
        // What the user waits for comes from it at once.
        let look = &self.state.look;
        let (at, dragging, going_to) = (look.at, look.dragging, look.going_to);
        if look.active {
            self.look_at_time(at, dragging);
        }
        if let Some(to) = going_to {
            self.stand_in(to);
        }
        Update::Look
    }

    /// The small picture of `to` takes the preview's place until the player
    /// is there; what is shown now stays until it comes.
    pub(super) fn stand_in(&mut self, to: Timecode) {
        if let (Some(video), Some(thumbnails)) = (self.looked_at(), &mut self.thumbnails) {
            let picture = thumbnails.go(&video, to, Instant::now());
            let look = &mut self.state.look;
            look.preview = picture.or(look.preview.take());
        }
    }

    pub(super) fn look_at(&mut self, fraction: f32, dragging: bool) -> Update {
        match self.fraction_to_timecode(fraction) {
            Some(at) => self.look_at_time(at, dragging),
            None => self.look_away(),
        }
    }

    fn look_at_time(&mut self, at: Timecode, dragging: bool) -> Update {
        let here = !dragging && self.preview_is_at(at);
        let (Some(video), Some(thumbnails)) = (self.looked_at(), &mut self.thumbnails) else {
            return self.look_away();
        };
        let look = &mut self.state.look;
        look.at = at;
        look.here = here;
        if here {
            look.active = true;
            look.picture = None;
            thumbnails.look_away();
            return Update::Look;
        }
        let picture = thumbnails.look(&video, at, Instant::now());
        look.active = thumbnails.has_pictures();
        if dragging && look.active {
            look.dragging = true;
            look.going_to = None;
            // Until there is one of here, the last one stays.
            look.preview = picture.clone().or(look.preview.take());
        }
        look.picture = picture;
        Update::Look
    }

    /// Whether the preview stands still at `at`, with its picture there.
    fn preview_is_at(&self, at: Timecode) -> bool {
        let (playback, look) = (&self.state.playback, &self.state.look);
        playback.status == PlaybackStatus::Paused
            && look.going_to.is_none()
            && !look.dragging
            && self
                .looked_at()
                .is_some_and(|video| video.same_place(at, playback.position))
    }

    /// The preview has moved on, or stands now: where the user looks may need
    /// a picture of its own, or none any more.
    pub(super) fn settle_look(&mut self) {
        let look = &self.state.look;
        if look.active && !look.dragging && look.here != self.preview_is_at(look.at) {
            self.look_at_time(look.at, false);
        }
    }

    pub(super) fn look_away(&mut self) -> Update {
        if let Some(thumbnails) = &mut self.thumbnails {
            thumbnails.look_away();
        }
        let look = &mut self.state.look;
        look.active = false;
        look.here = false;
        look.picture = None;
        if std::mem::take(&mut look.dragging) {
            // Given up halfway: the preview is the player's again.
            look.preview = None;
            self.with_player("show the picture", |p| {
                p.hide_picture(false, false);
                Ok(())
            });
        }
        Update::Look
    }

    pub(super) fn on_thumbnail(&mut self, thumbnail: Thumbnail) -> Update {
        let Some(thumbnails) = &mut self.thumbnails else {
            return Update::Look;
        };
        let came = thumbnails.came(thumbnail, Instant::now());
        let look = &mut self.state.look;
        if came && look.going_to.is_some() {
            look.preview = thumbnails.stand_in().or(look.preview.take());
        }
        look.active &= look.here || thumbnails.has_pictures();
        if came && look.active && !look.here {
            look.picture = thumbnails.best();
            if look.dragging {
                look.preview = look.picture.clone().or(look.preview.take());
            }
        }
        Update::Look
    }

    /// Goes to `to` in a video with a length. Its mark is there at once; the
    /// picture comes when it is decoded, and until then a small one of the
    /// same frame stands in where there is one.
    pub(super) fn go_to(&mut self, what: &str, to: Timecode) {
        self.with_player(what, |p| p.seek(to));
        self.going_to(to);
    }

    /// As [`Self::go_to`], one step of maybe many.
    pub(super) fn step_to(&mut self, to: Timecode) {
        self.with_player("seek", |p| p.step(to));
        self.going_to(to);
    }

    fn going_to(&mut self, to: Timecode) {
        self.state.look.dragging = false;
        let online = self.online_video().is_some();
        if self.player.is_none() || !(online || self.state.loaded_media().is_some()) {
            return;
        }
        self.state.playback.position = to;
        self.state.look.going_to = Some(to);
        if online {
            self.sent_online(to);
            self.stand_in(to);
            self.settle_look();
            return;
        }
        self.state.look.preview = None;
        if let (Some(video), Some(thumbnails)) = (self.looked_at(), &mut self.thumbnails) {
            self.state.look.preview = thumbnails.exact(&video, to);
            thumbnails.make_way(Instant::now());
        }
        // The preview has left where it was.
        self.settle_look();
    }

    /// The player has a picture. Whether it is to be shown: while something
    /// is dragged, the preview is of there instead, and one of a video just
    /// closed came too late.
    pub fn player_picture_came(&mut self) -> bool {
        let loaded = self.state.playback.has_media();
        let look = &mut self.state.look;
        if look.dragging || !loaded {
            return false;
        }
        look.preview = None;
        if look.going_to.take().is_some() {
            // First, so that nothing is taken for where the preview is now.
            self.settle_look();
            if let Some(thumbnails) = &mut self.thumbnails {
                thumbnails.way_clear(Instant::now());
            }
        }
        true
    }

    /// `media` was opened, perhaps again after it changed.
    pub(super) fn renew_thumbnails(&mut self, media: &Media) {
        self.state.look = Look::default();
        if let (Some(thumbnails), Some(video)) = (&mut self.thumbnails, Video::of(media)) {
            thumbnails.renew(&video);
        }
    }

    /// The video is closed or its page left: its reader is let go.
    pub(super) fn rest_thumbnails(&mut self) {
        self.state.look = Look::default();
        if let Some(thumbnails) = &mut self.thumbnails {
            thumbnails.rest();
        }
    }
}
