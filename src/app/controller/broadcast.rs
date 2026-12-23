//! Clip on a live stream: any part of the broadcast, from its start on, to
//! the split second. Where the site keeps the broadcast, an earlier part is
//! played and saved from there; elsewhere there is what the player has kept
//! since the stream was opened.

use std::time::{Duration, Instant};

use super::*;
use crate::domain::broadcast::SHORTEST;
use crate::domain::{Broadcast, BroadcastInfo, Past};
use crate::services::source::{BroadcastClipRequest, SourceRequestId};

/// How far behind the newest picture the player goes: it needs some ahead.
const AHEAD: f64 = 3.0;
/// What the player keeps ends at most this long before what the site keeps,
/// which itself is behind what is live. Otherwise it has stopped loading.
const STALE: f64 = 45.0;

/// A seek the player never reported back on is forgotten after this long.
const LOST_SEEK: Duration = Duration::from_secs(8);
/// For this long after another part was loaded, what the player tells may
/// still be about the one before, on another clock.
const SETTLING: Duration = Duration::from_millis(150);

/// Which broadcast is followed, and what its preview is being taken to.
#[derive(Default)]
pub(super) struct Followed {
    /// Of this link, at this quality.
    of: Option<(SourceUrl, VideoQuality)>,
    going: Option<Going>,
}

/// A moment the preview shows as soon as it can.
#[derive(Clone, Copy)]
struct Going {
    at: Timecode,
    play: bool,
    until: Option<Timecode>,
    since: Instant,
    /// Another part was loaded for it.
    loaded: bool,
}

impl Going {
    fn settling(&self) -> bool {
        self.loaded && self.since.elapsed() < SETTLING
    }
}

/// `time` moved by as much as `to` is from `from`.
fn moved(time: Timecode, from: Timecode, to: Timecode) -> Timecode {
    let micros =
        i128::from(time.as_micros()) + i128::from(to.as_micros()) - i128::from(from.as_micros());
    Timecode::from_micros(u64::try_from(micros).unwrap_or(0))
}

fn stepped(time: Timecode, seconds: f64) -> Timecode {
    Timecode::from_secs_f64((time.as_secs_f64() + seconds).max(0.0)).unwrap_or(time)
}

impl AppController {
    /// Clip's live preview is being loaded: its broadcast is followed, unless
    /// it is already.
    pub(super) fn follow_broadcast(&mut self, source: &RemoteMediaSource) {
        if self.state.source_page != AppMode::Clip || !source.metadata.is_live() {
            return;
        }
        self.followed.going = None;
        let of = (source.url.clone(), self.state.settings.download.quality);
        let known = matches!(self.state.broadcast.past, Past::Looking | Past::Whole(_));
        if known && self.followed.of.as_ref() == Some(&of) {
            self.state.broadcast.back_to_live();
            return;
        }
        // Another quality of the same broadcast has the same times.
        let same = known
            && self
                .followed
                .of
                .as_ref()
                .is_some_and(|(url, _)| *url == of.0);
        let mut broadcast = Broadcast::looking();
        if same {
            broadcast.start = self.state.broadcast.start;
            broadcast.end = self.state.broadcast.end;
        }
        self.state.broadcast = broadcast;
        match self.tool_path(ToolKind::YtDlp) {
            Ok(tool) => self.sources.follow_broadcast(of.0.clone(), tool, of.1),
            Err(_) => self.state.broadcast.past = Past::SinceOpened,
        }
        self.followed.of = Some(of);
    }

    /// Forgets the broadcast once its link is closed or replaced.
    pub(super) fn settle_broadcast(&mut self) {
        let Some((url, _)) = &self.followed.of else {
            return;
        };
        let remote = if self.state.source_page == AppMode::Clip {
            Some(&self.state.remote)
        } else {
            self.state
                .parked
                .iter()
                .find(|(page, _)| *page == AppMode::Clip)
                .map(|(_, source)| &source.remote)
        };
        let open = matches!(remote,
            Some(RemoteStatus::Ready(source)) if source.url == *url && source.metadata.is_live());
        if !open {
            self.sources.leave_broadcast();
            self.followed = Followed::default();
            self.state.broadcast = Broadcast::default();
        }
    }

    pub(super) fn broadcast_found(
        &mut self,
        request: SourceRequestId,
        result: Result<BroadcastInfo, SourceError>,
    ) -> Update {
        if !self.sources.follows(request) {
            return Update::Nothing;
        }
        match result {
            Ok(info) => self.state.broadcast.past = Past::Whole(info),
            Err(error) => {
                tracing::info!("Only what is played of this stream can be clipped: {error}");
                self.state.broadcast.past = Past::SinceOpened;
                if self.state.source_page == AppMode::Clip {
                    self.state.broadcast.played(&self.state.playback);
                }
            }
        }
        Update::Playback
    }

    /// Shows the moment `at`, from what the player keeps or else from the
    /// broadcast. `play`: whether it plays on from there; `None`, as now.
    fn show_moment(&mut self, at: Timecode, play: Option<bool>, until: Option<Timecode>) {
        let playing = match self.followed.going {
            Some(going) => going.play,
            None => self.state.playback.status == PlaybackStatus::Playing,
        };
        let going = Going {
            at,
            play: play.unwrap_or(playing),
            until,
            since: Instant::now(),
            loaded: false,
        };
        let settling = self.followed.going.is_some_and(|going| going.settling());
        self.state.play_until = None;
        self.sources.cancel_preview();
        self.followed.going = None;
        self.state.broadcast.going_to = None;
        self.state.broadcast.fetching = false;
        let broadcast = &self.state.broadcast;
        let kept = broadcast
            .kept(&self.state.playback)
            .filter(|kept| !settling && at >= kept.start() && at < kept.end());
        if let (Some(_), Some(anchor)) = (kept, broadcast.anchor()) {
            // From where the player is, not from where it was last sent.
            let position = self.state.playback.position;
            let target = moved(position, anchor.broadcast_at(position), at);
            self.arrive(target, going);
            return;
        }
        if let Past::Whole(info) = self.state.broadcast.past {
            // The newest second may not be given yet.
            let at = at.min(stepped(info.end, -1.0)).max(info.first);
            self.followed.going = Some(Going { at, ..going });
            self.state.broadcast.going_to = Some(at);
            self.state.broadcast.fetching = true;
            self.sources.watch_broadcast(info.id, at);
        }
    }

    /// Goes to the newest of what the player keeps of the live stream, and
    /// plays. `false` if that isn't what is live now.
    pub(super) fn show_newest(&mut self) -> bool {
        let playback = &self.state.playback;
        let playing = matches!(
            playback.status,
            PlaybackStatus::Playing | PlaybackStatus::Paused
        );
        let newest = playback
            .cache_ranges
            .iter()
            .copied()
            .max_by_key(|r| r.end());
        let Some(newest) = newest.filter(|_| playing && self.state.preview_error.is_none()) else {
            return false;
        };
        let on_clip = self.state.source_page == AppMode::Clip;
        let broadcast = &self.state.broadcast;
        let anchor = broadcast.anchor().filter(|_| on_clip);
        if on_clip {
            let settling = self.followed.going.is_some_and(|going| going.settling());
            if broadcast.earlier.is_some() || settling {
                return false;
            }
            if let (Past::Whole(info), Some(anchor)) = (broadcast.past, anchor) {
                let kept = anchor.broadcast_at(newest.end());
                if stepped(kept, STALE) < info.end {
                    return false;
                }
            }
        }
        let sent = on_clip && self.followed.going.take().is_some();
        if sent {
            // An earlier part may be on its way.
            self.sources.cancel_preview();
            self.state.broadcast.going_to = None;
            self.state.broadcast.fetching = false;
        }
        self.state.play_until = None;
        let target = stepped(newest.end(), -AHEAD).max(newest.start());
        // As good as there already, the picture doesn't jump.
        let behind = sent || stepped(self.state.playback.position, 2.0) < target;
        if let (true, Some(anchor)) = (behind, anchor) {
            let going = Going {
                at: anchor.broadcast_at(target),
                play: true,
                until: None,
                since: Instant::now(),
                loaded: false,
            };
            self.arrive(target, going);
            return true;
        }
        self.pause_the_others();
        self.with_player("go to live", |p| {
            if behind {
                p.seek(target)?;
            }
            p.play()
        });
        true
    }

    /// Takes the player to `position`, where the moment wanted is.
    fn arrive(&mut self, position: Timecode, going: Going) {
        if going.play {
            self.pause_the_others();
        }
        self.with_player("show that moment", |p| {
            p.seek(position)?;
            if going.play {
                p.play()
            } else {
                p.pause()
            }
        });
        self.state.play_until = going.until.map(|until| moved(position, going.at, until));
        self.state.broadcast.going_to = Some(going.at);
        self.followed.going = Some(going);
    }

    pub(super) fn broadcast_ready(
        &mut self,
        request: SourceRequestId,
        result: Result<(PreviewMedia, Anchor), SourceError>,
    ) -> Update {
        // Another page's player isn't Clip's.
        if !self.sources.accept_preview(request) || self.state.source_page != AppMode::Clip {
            return Update::Nothing;
        }
        let Some(going) = self.followed.going.take() else {
            return Update::Nothing;
        };
        self.state.broadcast.going_to = None;
        self.state.broadcast.fetching = false;
        let (media, anchor) = match result {
            Ok(ready) => ready,
            Err(error) => return self.problem("That moment can't be shown", &error.reason()),
        };
        let Some(player) = &mut self.player else {
            return Update::Nothing;
        };
        if let Err(error) = player.load_resolved(&media) {
            return self.problem("That moment can't be shown", &error.to_string());
        }
        self.live_recovery = LiveRecovery::default();
        let position = moved(anchor.player, anchor.broadcast, going.at);
        self.state.playback.status = if going.play {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.state.playback.cache_ranges.clear();
        self.state.broadcast.earlier = Some(anchor);
        self.arrive(
            position,
            Going {
                since: Instant::now(),
                loaded: true,
                ..going
            },
        );
        // Until its picture is there.
        self.state.broadcast.fetching = true;
        if matches!(
            self.state.mode,
            AppMode::Edit | AppMode::Auto | AppMode::Director
        ) {
            self.set_source_aside();
        }
        Update::Source
    }

    /// The player moved: whether it is where it was sent.
    pub(super) fn broadcast_played(&mut self) {
        let broadcast = &mut self.state.broadcast;
        if broadcast.past == Past::SinceOpened {
            broadcast.played(&self.state.playback);
        }
        let (Some(at), Some(anchor)) = (broadcast.going_to, broadcast.anchor()) else {
            return;
        };
        let going = self.followed.going;
        if self.sources.previewing() || going.is_some_and(|going| going.settling()) {
            return;
        }
        let playback = &self.state.playback;
        let shown = anchor.broadcast_at(playback.position);
        let there = !playback.cache_ranges.is_empty()
            && shown.as_micros().abs_diff(at.as_micros()) < 500_000;
        let lost = going.is_none_or(|going| going.since.elapsed() >= LOST_SEEK);
        if there || lost {
            broadcast.going_to = None;
            broadcast.fetching = false;
            self.followed.going = None;
        }
    }

    /// An earlier part stopped playing: back to the live one.
    pub(super) fn earlier_failed(&mut self, reason: &str) -> Option<Update> {
        if !self.state.live_range() || self.state.broadcast.earlier.is_none() {
            return None;
        }
        self.problem("That part of the broadcast can't be played", reason);
        Some(self.go_to_live())
    }

    /// Whether an earlier part is shown, which is never ahead of the stream.
    pub(super) fn earlier_shown(&self) -> bool {
        self.state.source_page == AppMode::Clip && self.state.broadcast.earlier.is_some()
    }

    /// The I and O keys.
    pub(super) fn mark_live(&mut self, start: bool) -> Update {
        let Some(shown) = self.state.broadcast.shown(&self.state.playback) else {
            return Update::Nothing;
        };
        self.state.selection_notice = None;
        if start {
            self.state.broadcast.mark_start(shown);
        } else if !self.state.broadcast.mark_end(shown) {
            self.state.selection_notice = Some("The end has to come after the start".into());
        }
        Update::Selection
    }

    /// A handle was dragged to `fraction` of the broadcast.
    pub(super) fn drag_live(&mut self, start: bool, fraction: f32) -> Update {
        match self.live_moment(fraction) {
            Some(at) => self.put_live(start, at),
            None => Update::Nothing,
        }
    }

    fn live_moment(&self, fraction: f32) -> Option<Timecode> {
        let (first, now) = self.state.broadcast.reach(&self.state.playback)?;
        let span = now.as_secs_f64() - first.as_secs_f64();
        Some(stepped(first, span * f64::from(fraction.clamp(0.0, 1.0))))
    }

    /// Puts the start or the end as near to `at` as it can be.
    fn put_live(&mut self, start: bool, at: Timecode) -> Update {
        let broadcast = &mut self.state.broadcast;
        let Some(reach) = broadcast.reach(&self.state.playback) else {
            return Update::Nothing;
        };
        if start {
            broadcast.start = Some(broadcast.start_within(at, reach));
        } else {
            broadcast.end = Some(broadcast.end_within(at, reach));
        }
        self.state.selection_notice = None;
        Update::Selection
    }

    /// A step earlier or later, with the frame there shown.
    pub(super) fn nudge_live(&mut self, start: bool, seconds: f64) -> Update {
        if !self.state.live_range() {
            return Update::Nothing;
        }
        let broadcast = &self.state.broadcast;
        let Some((first, now)) = broadcast.reach(&self.state.playback) else {
            return Update::Nothing;
        };
        let from = match start {
            true => broadcast.start.unwrap_or(first),
            false => broadcast.end.unwrap_or(now),
        };
        let update = self.put_live(start, stepped(from, seconds));
        self.show_edge(start);
        update
    }

    /// The frame at the start or the end, still.
    pub(super) fn show_edge(&mut self, start: bool) {
        let edge = match start {
            true => self.state.broadcast.start,
            false => self.state.broadcast.end,
        };
        if let Some(at) = edge {
            self.show_moment(at, Some(false), None);
        }
    }

    /// A time typed as the start or the end; the frame there is shown. With
    /// nothing typed there is no start, or the end is now.
    pub(super) fn type_live(&mut self, start: bool, text: &str) -> Update {
        if !self.state.live_range() {
            return Update::Nothing;
        }
        let Some((first, now)) = self.state.broadcast.reach(&self.state.playback) else {
            return Update::Nothing;
        };
        self.state.selection_notice = None;
        let broadcast = &mut self.state.broadcast;
        if text.trim().is_empty() {
            match start {
                true => broadcast.start = None,
                false => broadcast.end = None,
            }
            return Update::Selection;
        }
        let Some(at) = crate::domain::time::typed(text) else {
            self.state.selection_notice =
                Some("Type a time of the broadcast, for example 1:02:03.250".into());
            return Update::Selection;
        };
        // What is shown of it ends at the millisecond.
        let edge = if start {
            broadcast.start
        } else {
            broadcast.end
        };
        if edge.is_some_and(|edge| edge.to_hms_millis() == at.to_hms_millis()) {
            self.show_edge(start);
            return Update::Selection;
        }
        if at < first || at > now {
            self.state.selection_notice = Some(format!(
                "Only {} to {} of the broadcast can be clipped",
                first.to_hms_millis(),
                now.to_hms_millis()
            ));
            return Update::Selection;
        }
        if start {
            broadcast.mark_start(at);
        } else if !broadcast.mark_end(at) {
            self.state.selection_notice = Some("The end has to come after the start".into());
            return Update::Selection;
        }
        self.show_edge(start);
        Update::Selection
    }

    pub(super) fn seek_live(&mut self, fraction: f32) -> Update {
        match self.live_moment(fraction) {
            Some(at) => {
                self.show_moment(at, None, None);
                Update::Playback
            }
            None => Update::Nothing,
        }
    }

    /// Back or forward, anywhere in the broadcast. `None` if there is only
    /// what the player keeps.
    pub(super) fn seek_live_by(&mut self, seconds: f64) -> Option<Update> {
        let Past::Whole(_) = self.state.broadcast.past else {
            return None;
        };
        if !self.state.live_range() {
            return None;
        }
        let playback = &self.state.playback;
        let shown = self.state.broadcast.shown(playback)?;
        let (first, now) = self.state.broadcast.reach(playback)?;
        let ahead = self.state.broadcast.kept(playback).map(|kept| kept.end());
        // Not past what there is, which may be some seconds ahead.
        let last = ahead.map_or(now, |ahead| stepped(ahead, -0.5)).max(now);
        let to = stepped(shown, seconds).clamp(first, last.max(first));
        if seconds > 0.0 && to <= shown {
            return Some(Update::Nothing);
        }
        self.show_moment(to, None, None);
        Some(Update::Playback)
    }

    pub(super) fn play_live_part(&mut self) -> Update {
        let Some(range) = self.state.broadcast.range(&self.state.playback) else {
            return Update::Nothing;
        };
        // Without an end it plays on.
        let until = self.state.broadcast.end.map(|_| range.end());
        self.show_moment(range.start(), Some(true), until);
        Update::Playback
    }

    pub(super) fn forget_live_part(&mut self) -> Update {
        let broadcast = &mut self.state.broadcast;
        if broadcast.start.take().is_none() & broadcast.end.take().is_none() {
            return Update::Nothing;
        }
        self.state.selection_notice = None;
        Update::Selection
    }

    /// Saves the part chosen, from its first frame to its last.
    pub(super) fn clip_live_part(&mut self) -> Update {
        if let Some(reason) = self.live_clip_blocked() {
            self.state.selection_notice = Some(reason.into());
            return Update::Selection;
        }
        let Some(range) = self.state.broadcast.range(&self.state.playback) else {
            self.state.selection_notice = Some("Choose where the clip starts first".into());
            return Update::Selection;
        };
        self.state.selection_notice = None;
        if let Past::Whole(info) = self.state.broadcast.past {
            return self.save_of_broadcast(info, range);
        }
        // From what the player keeps, on its own clock.
        let Some(anchor) = self.state.broadcast.anchor() else {
            return Update::Nothing;
        };
        let position = self.state.playback.position;
        let shown = anchor.broadcast_at(position);
        let part = TimeRange::new(
            moved(position, shown, range.start()),
            moved(position, shown, range.end()),
        );
        match part {
            Ok(part) => {
                let transform = match self.state.settings.download.vertical {
                    true => LiveClipTransform::Vertical,
                    false => LiveClipTransform::Exact,
                };
                self.copy_live(part, transform);
                Update::Selection
            }
            Err(error) => self.problem("Nothing was clipped", &error.to_string()),
        }
    }

    fn live_clip_blocked(&self) -> Option<&'static str> {
        if self.state.saving_live() {
            Some("A clip is being saved; wait until it's done")
        } else if !self.state.export_tools_ready() {
            Some("Saving a clip needs FFmpeg and ffprobe")
        } else {
            None
        }
    }

    /// The last `length` of the stream up to what is shown, when that is more
    /// than the player keeps but the site has it.
    pub(super) fn clip_last_of_broadcast(&mut self, length: Timecode) -> Option<Update> {
        let Past::Whole(info) = self.state.broadcast.past else {
            return None;
        };
        if !self.state.live_range() {
            return None;
        }
        let playback = &self.state.playback;
        let kept = playback
            .live_bounds()
            .map_or(Timecode::ZERO, |(start, end)| {
                end.checked_sub(start).unwrap_or_default()
            });
        if kept >= length {
            return None;
        }
        if let Some(reason) = self.live_clip_blocked() {
            self.state.selection_notice = Some(reason.into());
            return Some(Update::Selection);
        }
        let end = self.state.broadcast.shown(playback).unwrap_or(info.end);
        let start = end.checked_sub(length).unwrap_or_default().max(info.first);
        let range = TimeRange::new(start, end)
            .ok()
            .filter(|range| range.duration() >= SHORTEST)?;
        let update = self.save_of_broadcast(info, range);
        self.state.selection_notice = (range.duration() < length).then(|| {
            format!(
                "Only {} of the stream was kept, so that was saved instead of {}",
                clock(range.duration()),
                clock(length)
            )
        });
        Some(update)
    }

    fn save_of_broadcast(&mut self, info: BroadcastInfo, range: TimeRange) -> Update {
        let request = (|| -> Result<BroadcastClipRequest, String> {
            Ok(BroadcastClipRequest {
                range,
                output: self.encoded_live_output()?,
                vertical: self.state.settings.download.vertical,
                ffmpeg: self.tool_path(ToolKind::Ffmpeg)?,
                ffprobe: self.tool_path(ToolKind::Ffprobe)?,
            })
        })();
        match request {
            Ok(request) => {
                tracing::info!(
                    "Clipping the broadcast {} → {} into {}",
                    range.start(),
                    range.end(),
                    request.output.display()
                );
                self.state.live_progress = "Starting…".into();
                self.state.live_note = None;
                self.state.live_cancelling = false;
                self.state.live_clip = LiveClipState::Saving {
                    output: request.output.clone(),
                    temp: None,
                    transform: match request.vertical {
                        true => LiveClipTransform::Vertical,
                        false => LiveClipTransform::Exact,
                    },
                    range,
                };
                self.sources.clip_broadcast(info.id, request);
            }
            Err(message) => self.state.live_clip = LiveClipState::Failed { message },
        }
        Update::Selection
    }

    /// Where a live clip that is encoded goes: H.264 doesn't fit every kind
    /// of file a name may ask for.
    pub(super) fn encoded_live_output(&self) -> Result<PathBuf, String> {
        let mut output = self.live_output_path()?;
        let fits = output.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("mkv") || extension.eq_ignore_ascii_case("mov")
        });
        if !fits || self.state.settings.download.vertical {
            output.set_extension("mp4");
        }
        Ok(output)
    }
}
