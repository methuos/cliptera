//! An online video whose site stops giving it while it is open: its links run
//! out after some hours, and YouTube at times refuses links it has just given.
//! mpv takes this for the end of the video, and it would stand still there
//! without a word. Its links are looked up again instead, once, and it goes on
//! where it was.

use super::*;

/// A video that ends this long before its end hasn't ended.
const SHORT: Timecode = Timecode::from_millis(3_000);
/// What mpv tells of the end comes within this long of it.
const TOGETHER: Duration = Duration::from_secs(2);

/// Where the open online video was last known to be.
#[derive(Debug, Default)]
pub(super) struct Trail {
    at: Timecode,
    playing: bool,
    /// It was suddenly somewhere else, where nobody sent it: from where, and
    /// when.
    jumped: Option<(Timecode, Instant)>,
    /// Where it was lost before.
    lost: Option<Timecode>,
    /// Where it goes on, and whether it plays, once its links are there.
    back: Option<(Timecode, bool)>,
}

fn apart(a: Timecode, b: Timecode) -> bool {
    a.as_micros().abs_diff(b.as_micros()) > SHORT.as_micros()
}

impl AppController {
    /// Another player is shown, whose video may be anywhere.
    pub(super) fn trail_starts_here(&mut self) {
        self.trail = Trail::default();
        self.sent_online(self.state.playback.position);
    }

    /// The user sent the video to `to`.
    pub(super) fn sent_online(&mut self, to: Timecode) {
        self.trail.at = to;
        self.trail.playing = self.state.playback.status == PlaybackStatus::Playing;
        self.trail.jumped = None;
    }

    /// The player told where it is, or that this is the end. Returns what
    /// changed if the video was lost.
    pub(super) fn follow_online(&mut self, now: Instant) -> Option<Update> {
        self.online_video()?;
        let playback = &self.state.playback;
        let trail = &mut self.trail;
        if playback.status != PlaybackStatus::Ended {
            if apart(playback.position, trail.at) {
                trail.jumped = Some((trail.at, now));
            }
            trail.at = playback.position;
            trail.playing = playback.status == PlaybackStatus::Playing;
            return None;
        }
        let jumped = trail.jumped.take();
        let jumped = jumped.filter(|(_, when)| now.duration_since(*when) < TOGETHER);
        let at = jumped.map_or(trail.at, |(from, _)| from);
        let length = playback.duration.filter(|length| *length > at)?;
        if !apart(length, at) {
            return None;
        }
        let again = trail.lost.is_some_and(|lost| !apart(lost, at));
        if again && jumped.is_none() && !apart(playback.position, at) {
            // Its site says it is longer than it is: this is the end.
            return None;
        }
        if again {
            tracing::error!("The site stopped giving the video again at {at}");
            self.preview_failed("the video couldn't be loaded".into());
            return Some(Update::Source);
        }
        tracing::warn!("The site stopped giving the video at {at}: it is looked up again");
        Some(self.find_again(at))
    }

    /// The player couldn't open the links that were just looked up. The next
    /// ones may be given: they are looked up once more before it is said.
    pub(super) fn refused_online(&mut self, reason: &str) -> Option<Update> {
        let first = self.trail.lost.is_none() && self.online_video().is_some();
        if !first || reason != "loading failed" {
            return None;
        }
        tracing::warn!("The site refused the video: it is looked up again");
        self.trail.playing = self.state.playback.status == PlaybackStatus::Playing;
        Some(self.find_again(self.trail.at))
    }

    fn find_again(&mut self, at: Timecode) -> Update {
        let Some(source) = self.online_video().cloned() else {
            return Update::Nothing;
        };
        let (selection, playing) = (self.state.selection, self.trail.playing);
        self.load_remote_into_player(&source);
        self.state.selection = selection;
        self.trail.lost = Some(at);
        self.trail.back = Some((at, playing));
        self.state.playback.position = at;
        if !self.sources.previewing() {
            self.go_on_online();
        } else if self.state.preview_error.is_none() {
            self.stand_in(at);
        }
        Update::Source
    }

    /// Its links are there and it is being opened: it goes where it was.
    /// Whether it is to play.
    pub(super) fn go_on_online(&mut self) -> bool {
        let Some((at, playing)) = self.trail.back.take() else {
            return true;
        };
        self.go_to("go on where it was", at);
        self.trail.playing = playing;
        playing
    }
}
