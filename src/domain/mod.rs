//! Domain layer: pure data types and rules. No I/O, no UI, no processes.
//!
//! Each concept lives in its own module and is independently testable:
//! [`media`], [`source`] (MediaSource, SourcePlatform), [`clip`], [`job`]
//! (render ids/progress), [`playback`], [`log`] (LogEvent), [`settings`], plus
//! the shared [`time`] primitives.

pub mod auto_edit;
pub mod captions;
pub mod clip;
pub mod correction;
pub mod editor;
pub mod feedback;
pub mod job;
pub mod log;
pub mod lyrics;
pub mod media;
pub mod playback;
pub mod settings;
pub mod source;
pub mod studio;
pub mod time;
pub mod transcript;
pub mod update;

pub use auto_edit::{Loudness, Word};
pub use captions::{CaptionStyle, ClipLayout};
pub use clip::{Clip, RenderMode};
pub use job::{JobId, Progress};
pub use log::{LogBuffer, LogEvent, LogLevel, LogSource};
pub use media::Media;
pub use playback::{Playback, PlaybackStatus};
pub use settings::{
    AutoEditSettings, CutMode, DownloadSettings, Recent, Settings, SubtitleLanguage, ThemeMode,
    VideoQuality, WindowSettings,
};
pub use source::{MediaSource, RemoteMediaInfo, RemoteMediaSource, SourcePlatform, SourceUrl};
pub use studio::{SnappedEdges, StudioComposition, StudioCrop};
pub use time::{TimeRange, Timecode};
pub use transcript::Heard;
