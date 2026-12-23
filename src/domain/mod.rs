//! Domain layer: pure data types and rules. No I/O, no UI, no processes.
//!
//! Each concept lives in its own module and is independently testable:
//! [`media`], [`source`] (MediaSource, SourcePlatform), [`clip`], [`job`]
//! (render ids/progress), [`playback`], [`settings`], plus the shared
//! [`time`] primitives.

pub mod auto_edit;
pub mod broadcast;
pub mod captions;
pub mod clip;
pub mod correction;
pub mod cutout;
pub mod director;
pub mod editor;
pub mod feedback;
pub mod fonts;
pub mod job;
pub mod lyrics;
pub mod media;
pub mod playback;
pub mod project;
pub mod settings;
pub mod source;
pub mod studio;
pub mod time;
pub mod timing;
pub mod transcript;
pub mod update;

pub use auto_edit::{Loudness, Word};
pub use broadcast::{Anchor, Broadcast, BroadcastInfo, Past};
pub use captions::{CaptionBackground, CaptionLook, CaptionStyle, ClipLayout};
pub use clip::{Clip, RenderMode};
pub use job::{JobId, Progress};
pub use media::Media;
pub use playback::{Playback, PlaybackStatus};
pub use settings::{
    AutoEditSettings, CutMode, DownloadSettings, EditSettings, Language, Recent, Settings,
    StudioSettings, SubtitleKind, SubtitleLanguage, SubtitleSettings, ThemeMode, VideoQuality,
};
pub use source::{MediaSource, RemoteMediaInfo, RemoteMediaSource, SourcePlatform, SourceUrl};
pub use studio::{
    Arrangement, CamCorners, Dragged, Handle, Place, SnappedEdges, StudioBox, StudioComposition,
    StudioCrop, StudioLayout,
};
pub use time::{TimeRange, Timecode};
pub use transcript::Heard;
