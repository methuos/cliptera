//! Playback port. Implemented by `infrastructure::mpv` (libmpv).
//!
//! Commands go to the backend through [`PlaybackBackend`]; the backend
//! reports what the player actually did as [`PlaybackEvent`]s on the service
//! event channel, and hands decoded video frames to a [`FrameSink`].

use std::path::{Path, PathBuf};

use thiserror::Error;

use super::thumbnails::Online;
use crate::domain::{TimeRange, Timecode, VideoQuality};

#[derive(Debug, Error)]
pub enum PlaybackError {
    #[error("playback backend is not available: {0}")]
    Unavailable(String),
    #[error("playback backend error: {0}")]
    Backend(String),
}

/// State changes reported by the player. Positions come from the player
/// itself, never from a timer.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackEvent {
    /// Periodic liveness check, including while the media clock is stalled.
    Poll,
    Position(Timecode),
    CacheRanges(Vec<TimeRange>),
    Duration(Timecode),
    Paused(bool),
    /// The end of the file was reached (`true`) or left again by seeking.
    EndReached(bool),
    /// Volume in `0.0..=1.0`.
    Volume(f32),
    Muted(bool),
    /// The audio output driver in use, or `None` when there is none.
    AudioOutput(Option<String>),
    /// A requested excerpt of mpv's demuxer cache was written to disk.
    CacheDumpFinished {
        output: PathBuf,
        /// What was really copied: from a keyframe at or before the requested
        /// start to one after its end. `None` if the player can't tell.
        copied: Option<TimeRange>,
    },
    /// Saving a cached network excerpt failed.
    CacheDumpFailed(String),
    /// The file or stream could not be played, or not any further.
    Failed(String),
    Error(String),
}

/// One decoded video frame, tightly packed RGBA8.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl VideoFrame {
    /// Takes the place of a frame that wasn't shown yet and isn't to be any
    /// more, as the page of its video was left.
    pub const NOTHING: Self = Self {
        width: 0,
        height: 0,
        rgba: Vec::new(),
    };

    pub fn is_nothing(&self) -> bool {
        self.rgba.is_empty()
    }
}

/// Receives frames on the backend's render thread. Must return quickly.
pub type FrameSink = Box<dyn Fn(VideoFrame) + Send + Sync>;

/// Receives one full-resolution frame, or `None` if it could not be rendered.
/// Called on the backend's render thread.
pub type CaptureSink = Box<dyn FnOnce(Option<VideoFrame>) + Send>;

/// What the backend is built on, for the tool status list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendInfo {
    pub library: PathBuf,
    pub version: String,
}

/// Resolved HTTP media and request headers, never a webpage URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewMedia {
    pub video_url: String,
    pub audio_url: Option<String>,
    pub headers: Vec<String>,
    pub live: bool,
    /// A live playlist that lists the whole stream so far in short pieces
    /// (YouTube's): each refresh of it takes seconds.
    pub whole_playlist: bool,
    /// Played from its first piece, not from the newest: an earlier part of
    /// a broadcast.
    pub from_start: bool,
    /// Positions are the stream's own timestamps, not counted from where it
    /// was joined, so that they can be found again in its broadcast.
    pub own_clock: bool,
    /// The site slows down whoever asks for all that follows at once: the
    /// video is asked for a little at a time.
    pub by_piece: bool,
    /// For the pictures along the Clip Range. A live stream has none.
    pub small: Option<SmallVideo>,
}

/// The smallest version of an online video that is good enough to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmallVideo {
    /// Read over the network, if it can be.
    pub online: Option<Online>,
    /// What a copy of it is made from.
    pub copied_from: Option<CopySource>,
}

/// What a small copy of a video can be made from: either or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopySource {
    /// Copied whole, unless that would be too large.
    pub whole: Option<Version>,
    /// Too long to be copied whole at once, it comes in pieces, and their
    /// beginnings are copied: each has a keyframe.
    pub pieces: Option<Pieces>,
}

/// One of the versions of a video a site told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// All the site told, as yt-dlp wrote it down.
    pub info: std::sync::Arc<Vec<u8>>,
    /// yt-dlp's name of the version.
    pub format: String,
}

/// A video in pieces of some seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pieces {
    /// Their playlist.
    pub list: Online,
    pub bytes_a_second: u64,
}

/// A stretch of a file, played as part of a sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceCut {
    pub path: PathBuf,
    /// Seconds.
    pub start: f64,
    pub length: f64,
}

/// Commands the application sends to the player. None of them block on
/// playback; results arrive as [`PlaybackEvent`]s.
pub trait PlaybackBackend {
    fn info(&self) -> BackendInfo;
    /// Native players can request external extraction instead of optional scripts.
    fn needs_resolved_preview(&self) -> bool {
        false
    }
    fn load_resolved(&mut self, media: &PreviewMedia) -> Result<(), PlaybackError> {
        self.load_url(&media.video_url)
    }
    /// Where decoded frames go. Replaces any previous sink.
    fn set_frame_sink(&mut self, sink: FrameSink);
    /// Hands the frame being shown to `sink` at the video's own resolution.
    /// Loading or stopping drops a capture that hasn't been delivered.
    fn capture_frame(&mut self, _sink: CaptureSink) -> Result<(), PlaybackError> {
        Err(PlaybackError::Backend(
            "this player cannot capture frames".into(),
        ))
    }
    /// Loads `path`, paused at the start.
    fn load(&mut self, path: &Path) -> Result<(), PlaybackError>;
    /// Selects the quality used for online playback. Live playback prefers a
    /// single muxed stream for cache dumping; VOD playback may use separate
    /// adaptive video/audio streams (required by many YouTube videos).
    fn set_online_quality(
        &mut self,
        quality: VideoQuality,
        live: bool,
    ) -> Result<(), PlaybackError>;
    fn set_ytdlp_path(&mut self, path: Option<&Path>) -> Result<(), PlaybackError>;
    /// Loads an online URL through mpv/yt-dlp, paused at the start.
    fn load_url(&mut self, url: &str) -> Result<(), PlaybackError>;
    /// Saves an already-buffered time range from a network stream. The
    /// command is asynchronous; completion arrives as a PlaybackEvent.
    fn save_cached_range(
        &mut self,
        start: Timecode,
        end: Timecode,
        output: &Path,
    ) -> Result<(), PlaybackError>;
    fn cancel_cached_range(&mut self) -> Result<(), PlaybackError>;
    /// Decodes video on the graphics card where it can (`true`), which
    /// leaves the processor mostly free, or always on the processor.
    fn set_hardware_decoding(&mut self, _on: bool) {}
    /// Unloads the current file.
    fn stop(&mut self) -> Result<(), PlaybackError>;
    fn play(&mut self) -> Result<(), PlaybackError>;
    fn pause(&mut self) -> Result<(), PlaybackError>;
    /// Seeks precisely (not to the nearest keyframe).
    fn seek(&mut self, position: Timecode) -> Result<(), PlaybackError>;
    /// Seeks as [`Self::seek`] does, one step of maybe many (a key held down):
    /// the picture of the step before is shown first if it is on its way.
    fn step(&mut self, position: Timecode) -> Result<(), PlaybackError> {
        self.seek(position)
    }
    /// Volume in `0.0..=1.0`.
    fn set_volume(&mut self, volume: f32) -> Result<(), PlaybackError>;
    fn set_muted(&mut self, muted: bool) -> Result<(), PlaybackError>;
    /// Loads `cuts` as one continuous video, paused at `start` seconds.
    fn load_sequence(&mut self, _cuts: &[SequenceCut], _start: f64) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    /// Loads `cuts` as one continuous video whose sound is `sound`'s, all
    /// along, instead of their own; paused at `start` seconds.
    fn load_directed(
        &mut self,
        _cuts: &[SequenceCut],
        _sound: Option<&Path>,
        _start: f64,
    ) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    /// Loads `path` to repeat without end, paused at `start` seconds.
    fn load_loop(&mut self, _path: &Path, _start: f64) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    fn set_speed(&mut self, _speed: f64) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    /// How much louder or quieter than the file, as a factor.
    fn set_gain(&mut self, _gain: f64) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    /// An FFmpeg filter graph with one input and one output; empty for none.
    fn set_video_filter(&mut self, _graph: &str) -> Result<(), PlaybackError> {
        Err(unsupported())
    }
    /// For a page that isn't shown: it plays on, sound only. Nothing is
    /// drawn, and unless `keep_decoding` (a live stream's footage stays
    /// whole for clipping) the picture isn't decoded either. Back on its
    /// page, the picture returns where the sound is.
    fn hide_picture(&mut self, _hidden: bool, _keep_decoding: bool) {}
    /// Parked behind another page's player: reports nothing until it is
    /// that page's player again.
    fn set_quiet(&mut self, _quiet: bool) {}
    /// Where it stands now, read from the player itself.
    fn standing(&self) -> Option<Standing> {
        None
    }
}

/// Where a player stands: what [`PlaybackEvent`]s would have said.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Standing {
    pub paused: bool,
    pub ended: bool,
    pub position: Timecode,
}

fn unsupported() -> PlaybackError {
    PlaybackError::Backend("this player cannot preview edits".into())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    /// Records every command it receives, and apart from them whether it
    /// was last told to decode on the graphics card.
    #[derive(Default, Clone)]
    pub(crate) struct FakePlayer(pub Rc<RefCell<Vec<String>>>, pub Rc<Cell<Option<bool>>>);

    impl FakePlayer {
        fn record(&self, command: String) -> Result<(), PlaybackError> {
            self.0.borrow_mut().push(command);
            Ok(())
        }
    }

    impl PlaybackBackend for FakePlayer {
        fn info(&self) -> BackendInfo {
            BackendInfo {
                library: "libfake.so".into(),
                version: "fake 1.0".into(),
            }
        }
        fn set_frame_sink(&mut self, _sink: FrameSink) {}
        fn set_hardware_decoding(&mut self, on: bool) {
            self.1.set(Some(on));
        }
        fn load(&mut self, path: &Path) -> Result<(), PlaybackError> {
            self.record(format!(
                "load {}",
                path.file_name().unwrap().to_string_lossy()
            ))
        }
        fn set_online_quality(
            &mut self,
            quality: VideoQuality,
            live: bool,
        ) -> Result<(), PlaybackError> {
            self.record(format!(
                "quality {} {}",
                quality.label(),
                if live { "live" } else { "vod" }
            ))
        }
        fn set_ytdlp_path(&mut self, _path: Option<&Path>) -> Result<(), PlaybackError> {
            Ok(())
        }
        fn load_url(&mut self, url: &str) -> Result<(), PlaybackError> {
            self.record(format!("load-url {url}"))
        }
        fn save_cached_range(
            &mut self,
            start: Timecode,
            end: Timecode,
            output: &Path,
        ) -> Result<(), PlaybackError> {
            self.record(format!(
                "dump-cache {} {} {}",
                start.as_micros() / 1000,
                end.as_micros() / 1000,
                output.display()
            ))
        }
        fn cancel_cached_range(&mut self) -> Result<(), PlaybackError> {
            self.record("cancel-cache".into())
        }
        fn stop(&mut self) -> Result<(), PlaybackError> {
            self.record("stop".into())
        }
        fn play(&mut self) -> Result<(), PlaybackError> {
            self.record("play".into())
        }
        fn pause(&mut self) -> Result<(), PlaybackError> {
            self.record("pause".into())
        }
        fn seek(&mut self, position: Timecode) -> Result<(), PlaybackError> {
            self.record(format!("seek {}", position.as_micros() / 1000))
        }
        fn set_volume(&mut self, volume: f32) -> Result<(), PlaybackError> {
            self.record(format!("volume {volume}"))
        }
        fn set_muted(&mut self, muted: bool) -> Result<(), PlaybackError> {
            self.record(format!("mute {muted}"))
        }
        fn load_directed(
            &mut self,
            cuts: &[SequenceCut],
            sound: Option<&Path>,
            start: f64,
        ) -> Result<(), PlaybackError> {
            let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
            let cuts = cuts
                .iter()
                .map(|cut| format!("{}@{:.2}+{:.2}", name(&cut.path), cut.start, cut.length));
            let cuts = cuts.collect::<Vec<_>>().join(", ");
            let sound = sound.map_or("its own sound".into(), name);
            self.record(format!("direct {cuts} | {sound} at {start:.2}"))
        }
        fn load_sequence(&mut self, cuts: &[SequenceCut], start: f64) -> Result<(), PlaybackError> {
            let cuts: Vec<String> = cuts
                .iter()
                .map(|c| format!("{}@{:.2}+{:.2}", c.path.display(), c.start, c.length))
                .collect();
            self.record(format!("sequence {} from {start:.2}", cuts.join(" ")))
        }
        fn load_loop(&mut self, path: &Path, start: f64) -> Result<(), PlaybackError> {
            self.record(format!("loop {} from {start:.2}", path.display()))
        }
        fn set_speed(&mut self, speed: f64) -> Result<(), PlaybackError> {
            self.record(format!("speed {speed}"))
        }
        fn set_gain(&mut self, gain: f64) -> Result<(), PlaybackError> {
            self.record(format!("gain {gain:.2}"))
        }
        fn set_video_filter(&mut self, graph: &str) -> Result<(), PlaybackError> {
            self.record(format!("filter {graph}"))
        }
        fn hide_picture(&mut self, hidden: bool, keep_decoding: bool) {
            let _ = self.record(match (hidden, keep_decoding) {
                (false, _) => "picture".into(),
                (true, true) => "hide picture, decoding".into(),
                (true, false) => "hide picture".into(),
            });
        }
        fn set_quiet(&mut self, quiet: bool) {
            let _ = self.record(format!("quiet {quiet}"));
        }
    }
}
