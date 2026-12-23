//! Each page that opens videos keeps its own player. A page left while its
//! video plays goes on playing it, sound only: the picture is neither drawn
//! nor, unless it is live, decoded. Back on the page, the picture returns
//! where the sound is, without loading the video again.

use std::sync::Arc;

use super::*;
use crate::services::playback::VideoFrame;

/// Makes another player like the first, for a page that needs its own.
pub type PlayerFactory = Box<dyn FnMut() -> Result<Box<dyn PlaybackBackend>, PlaybackError>>;

/// A page's player, kept with its video while another page is shown.
pub(super) struct ParkedPlayer {
    page: AppMode,
    player: Box<dyn PlaybackBackend>,
    /// As it stood when its page was left.
    playback: Playback,
    /// Paused because something else began to play: it plays again when
    /// its page is back.
    resume: bool,
}

/// Hands frames of any player to the one place they are shown.
fn shared(sink: &Arc<FrameSink>) -> FrameSink {
    let sink = sink.clone();
    Box::new(move |frame| sink(frame))
}

impl AppController {
    /// Lets each page have a player of its own. Without it the pages share
    /// one, and a page's video is unloaded when another page needs it.
    pub fn set_player_factory(&mut self, factory: PlayerFactory) {
        self.new_player = Some(factory);
    }

    /// Where the players send decoded video frames.
    pub fn set_frame_sink(&mut self, sink: FrameSink) {
        let sink = Arc::new(sink);
        if let Some(player) = &mut self.player {
            player.set_frame_sink(shared(&sink));
        }
        for parked in &mut self.parked_players {
            parked.player.set_frame_sink(shared(&sink));
        }
        for spare in &mut self.spare_players {
            spare.set_frame_sink(shared(&sink));
        }
        self.frame_sink = Some(sink);
    }

    /// Settings' choice of decoder, for every player that shows video.
    pub(super) fn apply_hardware_decoding(&mut self) {
        let on = self.state.settings.hardware_decoding;
        if let Some(player) = &mut self.player {
            player.set_hardware_decoding(on);
        }
        for parked in &mut self.parked_players {
            parked.player.set_hardware_decoding(on);
        }
        for spare in &mut self.spare_players {
            spare.set_hardware_decoding(on);
        }
        self.editor.set_hardware_decoding(on);
        if let Some(thumbnails) = &mut self.thumbnails {
            thumbnails.set_hardware_decoding(on);
        }
        if let Some(director) = &mut self.director {
            director.set_hardware_decoding(on);
        }
    }

    /// An idle player for the page shown next.
    fn fresh_player(&mut self) -> Option<Box<dyn PlaybackBackend>> {
        if let Some(player) = self.spare_players.pop() {
            return Some(player);
        }
        let factory = self.new_player.as_mut()?;
        match factory() {
            Ok(mut player) => {
                if let Some(sink) = &self.frame_sink {
                    player.set_frame_sink(shared(sink));
                }
                player.set_hardware_decoding(self.state.settings.hardware_decoding);
                Some(player)
            }
            Err(error) => {
                tracing::warn!("No second player, so the video is unloaded: {error}");
                None
            }
        }
    }

    /// `owner` is left for a page with a source of its own: its video stays
    /// in its player, playing on with the sound only if it was playing.
    /// Without a player to spare it is unloaded, as before.
    /// `resume`: it was paused only for something else, and plays again
    /// when its page is back.
    pub(super) fn park_player(&mut self, owner: AppMode, live: bool, resume: bool) {
        // A preview still being looked up would come for the wrong page.
        let loaded = self.state.playback.has_media() && !self.sources.previewing();
        if !loaded {
            self.stop_player();
            return;
        }
        let Some(fresh) = self.fresh_player() else {
            self.stop_player();
            return;
        };
        let Some(mut player) = self.player.replace(fresh) else {
            return;
        };
        player.set_quiet(true);
        player.hide_picture(true, live);
        if let Some(sink) = &self.frame_sink {
            sink(VideoFrame::NOTHING);
        }
        self.picture_hidden = false;
        let empty = Playback {
            status: PlaybackStatus::Empty,
            position: Timecode::ZERO,
            duration: None,
            cache_ranges: Vec::new(),
            ..self.state.playback
        };
        let playback = std::mem::replace(&mut self.state.playback, empty);
        if playback.status == PlaybackStatus::Playing {
            tracing::info!("{owner:?} plays on with its sound only");
        }
        self.parked_players.retain(|parked| parked.page != owner);
        self.parked_players.push(ParkedPlayer {
            page: owner,
            player,
            playback,
            resume,
        });
        self.forget_live_result();
        self.state.play_until = None;
    }

    /// Gives `page` back the player that kept its video, picture and all.
    /// Returns whether there was one.
    pub(super) fn unpark_player(&mut self, page: AppMode) -> bool {
        let Some(at) = self.parked_players.iter().position(|p| p.page == page) else {
            return false;
        };
        let ParkedPlayer {
            mut player,
            playback,
            resume,
            ..
        } = self.parked_players.swap_remove(at);
        let (volume, muted) = (self.state.playback.volume, self.state.playback.muted);
        let mut playback = Playback {
            volume,
            muted,
            ..playback
        };
        if let Some(standing) = player.standing() {
            playback.position = standing.position;
            playback.status = if standing.ended {
                PlaybackStatus::Ended
            } else if standing.paused {
                PlaybackStatus::Paused
            } else {
                PlaybackStatus::Playing
            };
        }
        player.set_quiet(false);
        player.hide_picture(false, false);
        // The volume may have been changed on another page meanwhile.
        if let Err(error) = player
            .set_volume(volume)
            .and_then(|()| player.set_muted(muted))
        {
            tracing::warn!("Could not set the volume: {error}");
        }
        if let Some(spare) = self.player.replace(player) {
            self.spare_players.push(spare);
        }
        self.state.playback = playback;
        // It may have played on meanwhile.
        self.trail_starts_here();
        if resume && self.state.playback.status == PlaybackStatus::Paused {
            self.resume_shown();
        }
        true
    }

    /// The page's video, paused only for another, plays on where it was.
    fn resume_shown(&mut self) {
        self.pause_the_others();
        self.with_player("play", |p| p.play());
        self.state.playback.status = PlaybackStatus::Playing;
    }

    /// Something starts playing: what plays elsewhere stops, so that two
    /// sounds are never heard at once.
    pub(super) fn pause_the_others(&mut self) {
        for parked in &mut self.parked_players {
            let playing = parked
                .player
                .standing()
                .map_or(parked.playback.status == PlaybackStatus::Playing, |s| {
                    !s.paused && !s.ended
                });
            if playing {
                if let Err(error) = parked.player.pause() {
                    tracing::warn!("Could not pause {:?}'s video: {error}", parked.page);
                }
                parked.playback.status = PlaybackStatus::Paused;
                parked.resume = true;
            }
        }
        if self.state.mode != AppMode::Edit {
            self.edit_pause_for_another();
        }
        if self.state.mode != AppMode::Director {
            self.director_pause_for_another();
        }
    }

    /// Edit's preview, or Speaker View's, starts playing: the video playing
    /// behind it stops.
    pub(super) fn pause_for_edit(&mut self) {
        self.pause_the_others();
        if self.picture_hidden && self.state.playback.status == PlaybackStatus::Playing {
            self.with_player("pause", |p| p.pause());
            self.state.playback.status = PlaybackStatus::Paused;
            self.resume_on_show = true;
        }
    }

    /// On a page that doesn't show the open source it plays on, sound only.
    /// A live stream's picture is still decoded, so that its recent footage
    /// can be clipped afterwards.
    pub(super) fn set_source_aside(&mut self) {
        let shown = self.state.mode == AppMode::Auto && self.state.loaded_media().is_some();
        if shown || self.picture_hidden || !self.state.playback.has_media() {
            return;
        }
        let live = self.state.active_source().is_some_and(|s| s.is_live());
        self.with_player("hide the picture", |p| {
            p.hide_picture(true, live);
            Ok(())
        });
        self.picture_hidden = true;
    }

    pub(super) fn bring_source_back(&mut self) {
        if std::mem::take(&mut self.picture_hidden) {
            self.with_player("show the picture", |p| {
                p.hide_picture(false, false);
                Ok(())
            });
        }
        if std::mem::take(&mut self.resume_on_show)
            && self.state.playback.status == PlaybackStatus::Paused
        {
            self.resume_shown();
        }
    }

    /// Whether `page` plays the online source it has open: Record only when
    /// asked to, and only a live stream.
    pub(super) fn previews_on(&self, page: AppMode, live: bool) -> bool {
        match page {
            AppMode::Clip | AppMode::Studio => true,
            AppMode::Record => live && self.state.settings.download.watch,
            _ => false,
        }
    }

    /// Record: watch the stream while it is recorded, or not.
    pub(super) fn set_watch(&mut self, watch: bool) -> Update {
        let update = self.update_settings(|s| s.download.watch = watch);
        if update == Update::Nothing || self.state.mode != AppMode::Record {
            return update;
        }
        if !watch {
            self.stop_player();
            return Update::Settings;
        }
        if let RemoteStatus::Ready(source) = &self.state.remote {
            if source.metadata.is_live() && !self.state.playback.has_media() {
                let source = (**source).clone();
                self.load_remote_into_player(&source);
            }
        }
        Update::Settings
    }
}
