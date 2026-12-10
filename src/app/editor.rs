//! State and actions of Edit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::domain::editor::{Aspect, EditProject, Filter, Fit, Id, Quality, TextStyle, Timeline};
use crate::domain::media::file_name_lossy;
use crate::services::editor::Pictures;
use crate::services::playback::VideoFrame;

pub const MAX_UNDO: usize = 100;
pub const ZOOM: (f32, f32) = (1.0, 24.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selected {
    #[default]
    Nothing,
    Clip(Id),
    Text(Id),
    Music,
    /// One of the hook's moments.
    Moment(Id),
    /// A video or picture on top of the video.
    Layer(Id),
}

/// A value changed with a slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditParam {
    Speed,
    Volume,
    Brightness,
    Contrast,
    Saturation,
    FadeIn,
    FadeOut,
    TextSize,
    MusicVolume,
    LayerSize,
    LayerVolume,
    LayerOpacity,
}

/// Where a file goes once it has been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Only into the list of media.
    Media,
    /// Onto the timeline, if nothing is there yet.
    IfEmpty,
    Append,
    Music,
    /// On top of the video, at the playhead.
    Layer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditAction {
    /// Files the user chose or dropped.
    AddFiles(Vec<PathBuf>),
    AddMusic(PathBuf),
    /// Files chosen to go on top of the video, at the playhead.
    AddLayers(Vec<PathBuf>),
    /// Puts media on the timeline; sound becomes the music, a picture goes
    /// on top of the video.
    Place(Id),
    /// Puts media on top of the video, at the playhead.
    PlaceLayer(Id),
    RemoveAsset(Id),
    ClearUnused,
    Select(Selected),
    TogglePlay,
    /// Timeline seconds.
    Seek(f64),
    /// Frames forward or back.
    Step(i32),
    Split,
    Delete,
    Duplicate,
    Nudge(bool),
    MoveClip(Id, f64),
    /// Moves the edges by timeline seconds.
    Trim(Id, f64, f64),
    /// Cuts off what is before (`true`) or after the playhead.
    TrimToPlayhead(bool),
    Set(EditParam, f64),
    SetFilter(Filter),
    Rotate,
    Flip,
    ResetClip,
    AddText,
    SetText(String),
    SetTextColor(usize),
    SetTextStyle(TextStyle),
    MoveText(Id, f64, f64),
    TimeText(Id, f64, f64),
    SetMusicFade(bool),
    /// A layer moved or resized on the picture: its centre and width.
    MoveLayer(Id, f64, f64, f64),
    /// A layer moved or trimmed on the timeline.
    TimeLayer(Id, f64, f64),
    /// Puts the selected layer in the middle (`false`) or over the whole
    /// picture.
    ArrangeLayer(bool),
    /// Puts the part of the video between two timeline times in the hook.
    AddToHook(f64, f64),
    /// One of the hook's moments dropped along its row: its left edge's
    /// time, and how far past the intro still counts as at the start.
    PlaceMoment(Id, f64, f64),
    /// Plays the hook, then the video, as the export will.
    PlayHook,
    /// The preview fills the screen, or no longer does.
    ToggleFullScreen,
    SetAspect(Aspect),
    SetFit(Fit),
    SetQuality(Quality),
    OutputNameEdited(String),
    SetVolume(f32),
    ToggleMute,
    Zoom(f32),
    Undo,
    Redo,
    /// Takes everything off the timeline; undo brings it back.
    ClearTimeline,
    Export,
    CancelExport,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct EditorState {
    pub project: EditProject,
    pub undo: Vec<Timeline>,
    pub redo: Vec<Timeline>,
    pub selected: Selected,
    /// Playhead, timeline seconds.
    pub position: f64,
    pub playing: bool,
    pub volume: f32,
    pub muted: bool,
    /// 1 shows the whole timeline.
    pub zoom: f32,
    /// The preview fills the screen, and is drawn larger.
    pub full_screen: bool,
    pub thumbs: BTreeMap<Id, Vec<Option<Arc<VideoFrame>>>>,
    /// The frames of pictures on top of the video, for the preview.
    pub pictures: BTreeMap<Id, Arc<Pictures>>,
    pub importing: Vec<(Id, Place)>,
    /// Read for the timeline, waiting for files chosen before it that are
    /// still being read: its import and the media.
    pub held: Vec<(Id, Id)>,
    /// Media whose file is gone.
    pub missing: BTreeSet<Id>,
    /// Progress of the running export.
    pub export: Option<f32>,
    pub status: String,
    pub failed: bool,
    /// The last export.
    pub output: Option<PathBuf>,
    pub output_name: String,
    /// Saved videos that arrived since Edit was last open.
    pub unseen: usize,
    /// Why there is no preview.
    pub preview_error: Option<String>,
    /// Bumped whenever anything but the playhead changes.
    pub revision: u64,
    /// Bumped when the text field must show the project's text again.
    pub text_revision: u64,
    /// The hook's moment playing, while the hook plays.
    pub hook_playing: Option<usize>,
    /// Where the preview's flash begins, timeline seconds: at a jump from
    /// one of the hook's moments to the next, or to the video.
    pub flash_at: Option<f64>,
}

fn saved_status(output: &Path) -> String {
    format!("Saved {}", file_name_lossy(output))
}

impl EditorState {
    pub fn new(project: EditProject) -> Self {
        Self {
            project,
            volume: 1.0,
            zoom: ZOOM.0,
            ..Self::default()
        }
    }

    pub fn is_used(&self, asset: Id) -> bool {
        let timeline = &self.project.timeline;
        timeline.clips.iter().any(|c| c.asset == asset)
            || timeline.layers.iter().any(|l| l.asset == asset)
            || timeline.music.as_ref().is_some_and(|m| m.asset == asset)
    }

    pub(super) fn saved(&mut self, output: &Path) {
        self.status = saved_status(output);
        self.failed = false;
        self.output = Some(output.to_path_buf());
    }

    /// The last export, while the status is about it.
    pub fn saved_output(&self) -> Option<&Path> {
        self.output
            .as_deref()
            .filter(|path| !self.failed && self.status == saved_status(path))
    }

    pub fn can_export(&self) -> bool {
        !self.project.timeline.clips.is_empty() && self.export.is_none()
    }

    /// The master volume as a factor; hearing isn't linear.
    pub fn gain(&self) -> f64 {
        if self.muted {
            0.0
        } else {
            f64::from(self.volume).powi(3)
        }
    }
}
