//! State and actions of Edit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::domain::editor::{
    Aspect, Copied, EditProject, Filter, Fit, Id, Quality, Sheet, TextStyle, Timeline,
};
use crate::domain::media::file_name_lossy;
use crate::domain::timing::{Grip, Pulled, Timed};
use crate::domain::StudioCrop;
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
    /// A part of the picture blurred.
    Blur(Id),
    /// The effects of a clip, on their own row.
    Effects(Id),
}

impl From<Timed> for Selected {
    fn from(item: Timed) -> Self {
        match item {
            Timed::Text(id) => Self::Text(id),
            Timed::Blur(id) => Self::Blur(id),
            Timed::Layer(id) => Self::Layer(id),
            Timed::Moment(id) => Self::Moment(id),
        }
    }
}

/// Something held on the timeline by the mouse. It is dragged from how it
/// was, every time anew, and becomes one undo step when it is let go.
#[derive(Debug, Clone, PartialEq)]
pub struct Drag {
    pub item: Timed,
    pub grip: Grip,
    /// Where it was taken hold of, timeline seconds.
    pub from: f64,
    /// The timeline as it was.
    pub before: Timeline,
    /// Where the playhead stays while the preview shows what is dragged;
    /// `None` until it does.
    pub playhead: Option<f64>,
    /// Where it is now.
    pub pulled: Option<Pulled>,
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
    MusicVolume,
    LayerVolume,
    LayerOpacity,
    BlurStrength,
}

/// What the box drawn on the clip's whole picture is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picking {
    /// A new part of the video to put on top of it.
    New,
    /// Another box for this one.
    Change(Id),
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
    /// In place of this media's file, which is gone or has changed.
    Instead(Id),
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditAction {
    /// Files the user chose or dropped.
    AddFiles(Vec<PathBuf>),
    /// Files opened to be edited: after what is on the timeline, and shown.
    OpenFiles(Vec<PathBuf>),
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
    /// Quarter turns clockwise, 0 to 3.
    SetRotation(u8),
    Flip,
    ResetClip,
    /// A new text box on the picture, typed in at once.
    AddText,
    /// Typing in a text's box on the picture, or no longer.
    StartTyping(Id),
    StopTyping,
    /// What its box holds as it is typed.
    TypeText(Id, String),
    SetTextColor(usize),
    SetTextStyle(TextStyle),
    MoveText(Id, f64, f64),
    /// A text's box resized by a corner: its centre and size.
    SizeText(Id, f64, f64, f64),
    TimeText(Id, f64, f64),
    SetMusicFade(bool),
    /// A layer moved or resized on the picture: its centre and width.
    MoveLayer(Id, f64, f64, f64),
    /// A layer moved or trimmed on the timeline.
    TimeLayer(Id, f64, f64),
    /// A new blur in the middle of the picture, at the playhead.
    AddBlur,
    /// A blur moved or resized on the picture: centre, width and height.
    PlaceBlur(Id, f64, f64, f64, f64),
    /// A blur moved or trimmed on the timeline.
    TimeBlur(Id, f64, f64),
    /// Copies the selected clip, text, blur or what is on top of the video.
    Copy,
    /// Copies it, then deletes it.
    Cut,
    /// Pastes what was copied at the playhead: centred on a place on the
    /// picture, or beside where it was.
    Paste(Option<(f64, f64)>),
    /// Puts the selected layer in the middle (`false`) or over the whole
    /// picture.
    ArrangeLayer(bool),
    /// Shows the clip's whole picture, to draw a box round a part of it: a
    /// new one, or (`true`) the selected one's again.
    PickPart(bool),
    StopPicking,
    /// The box drawn.
    CutPart(StudioCrop),
    /// Shows only the person or character in the selected part.
    SetCutOut(bool),
    /// What is behind them when it is saved by itself: nothing, or green.
    SetSeeThrough(bool),
    /// Saves the selected part by itself.
    SavePart,
    /// Puts the part of the video between two timeline times in the hook.
    AddToHook(f64, f64),
    /// Takes hold of something on the timeline, by its body or an end, at a
    /// time.
    Grab(Timed, Grip, f64),
    /// Drags it to `at`. `pixel` is how much time a pixel of the timeline
    /// is; it snaps to what is near on the screen, or not.
    DragTo {
        at: f64,
        pixel: f64,
        snap: bool,
    },
    /// Lets go of it: one undo step.
    Drop,
    /// Puts it back where it was.
    CancelDrag,
    /// One of the hook's moments dropped along its row: its left edge's
    /// time, and how far past the intro still counts as at the start.
    PlaceMoment(Id, f64, f64),
    /// Plays the hook, then the video, as the export will.
    PlayHook,
    /// The Hook button: opens the Hook row to pick, or closes it again while
    /// it is empty; with something in it, plays the hook.
    Hook,
    /// Takes everything out of the hook, and closes its row.
    DeleteHook,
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
    /// What the mouse holds on the timeline.
    pub drag: Option<Drag>,
    pub volume: f32,
    pub muted: bool,
    /// 1 shows the whole timeline.
    pub zoom: f32,
    /// The preview fills the screen, and is drawn larger.
    pub full_screen: bool,
    /// A box is being drawn on the clip's whole picture.
    pub picking: Option<Picking>,
    /// What the preview was last told to draw, when it shows the clip's whole
    /// picture beside the canvas.
    pub sheet: Option<Sheet>,
    /// The next video put on the timeline is shown: it was opened.
    pub show_new: bool,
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
    /// The text whose box on the picture is being typed in.
    pub typing: Option<Id>,
    /// What Copy took, for Paste.
    pub copied: Option<Copied>,
    /// The Hook row is open though nothing is in it yet.
    pub hook_open: bool,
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

    /// Where the playhead stands: while something is dragged the preview may
    /// show another moment.
    pub fn playhead(&self) -> f64 {
        let held = self.drag.as_ref().and_then(|drag| drag.playhead);
        held.unwrap_or(self.position)
    }

    /// The moment whose picture the preview is to show: standing still, the
    /// one the export has there.
    pub fn picture(&self) -> f64 {
        match self.playing {
            true => self.position,
            false => self.project.still(self.position),
        }
    }

    /// The timeline whose rows are shown: they keep their places while
    /// something is dragged.
    pub fn laid_out(&self) -> &Timeline {
        let held = self.drag.as_ref().map(|drag| &drag.before);
        held.unwrap_or(&self.project.timeline)
    }

    /// The Hook row shows only while it is used: once something is picked,
    /// or the Hook button opened it to pick.
    pub fn hook_shown(&self) -> bool {
        let timeline = &self.project.timeline;
        !timeline.clips.is_empty() && (self.hook_open || !timeline.hook.is_empty())
    }

    pub fn is_used(&self, asset: Id) -> bool {
        let timeline = &self.project.timeline;
        timeline.clips.iter().any(|c| c.asset == asset)
            || timeline.layers.iter().any(|l| l.asset == asset)
            || timeline.music.as_ref().is_some_and(|m| m.asset == asset)
    }

    /// `note`: what to know about it.
    pub(super) fn saved(&mut self, output: &Path, note: Option<&str>) {
        self.status = saved_status(output);
        if let Some(note) = note {
            self.status.push_str(&format!(" · {note}"));
        }
        self.failed = false;
        self.output = Some(output.to_path_buf());
    }

    /// The last export, while the status is about it.
    pub fn saved_output(&self) -> Option<&Path> {
        self.output
            .as_deref()
            .filter(|path| !self.failed && self.status.starts_with(&saved_status(path)))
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
