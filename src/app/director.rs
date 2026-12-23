//! State and actions of Speaker View.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use crate::domain::director::{Change, DirectorSettings, Project, Synced};
use crate::services::director::Stage;
use crate::services::playback::VideoFrame;

/// A picture on the timeline: a camera, and the tenth of a second in it.
pub type ThumbKey = (u32, i64);

#[derive(Debug, Default)]
pub struct DirectorState {
    pub project: Project,
    /// The recording has several cameras.
    pub several: bool,
    /// The models are there.
    pub ready: bool,
    /// Megabytes to download before they are.
    pub download: u32,
    /// What the setup is doing, and how much of it is done.
    pub setup: Option<(String, Option<f32>)>,
    /// Files still being read.
    pub reading: usize,
    /// The running analysis: what was begun, and how much of each is done.
    pub stages: Option<BTreeMap<Stage, Option<f32>>>,
    /// Only a stretch is being looked at again.
    pub part: Option<(f64, f64)>,
    /// Something changed that only another analysis can take into account.
    pub stale: bool,
    /// The shots may be changed on the timeline.
    pub edits: bool,
    pub selected: Option<u32>,
    pub position: f64,
    pub playing: bool,
    pub muted: bool,
    pub preview_error: Option<String>,
    pub thumbs: HashMap<ThumbKey, Arc<VideoFrame>>,
    /// The video being made.
    pub rendering: Option<(String, f32)>,
    pub saved: Option<PathBuf>,
    pub output_name: String,
    pub status: String,
    pub failed: bool,
    /// Counts every change but the playhead's.
    pub revision: u64,
}

impl DirectorState {
    pub fn analyzing(&self) -> bool {
        self.stages.is_some()
    }

    /// Whether the cameras and what is found in them may be changed.
    pub fn busy(&self) -> bool {
        self.analyzing() || self.rendering.is_some()
    }

    /// Whether the shots may be changed.
    pub fn can_edit(&self) -> bool {
        self.edits && !self.busy() && !self.project.shots.is_empty()
    }

    /// Cameras that can't be lined up without the user.
    pub fn out_of_time(&self) -> usize {
        let cameras = self.project.cameras.iter();
        cameras
            .filter(|c| matches!(c.synced, Synced::Unsure | Synced::NoSound))
            .count()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DirectorAction {
    AddCameras(Vec<PathBuf>),
    RemoveCamera(u32),
    SetSeveral(bool),
    /// May be shown.
    EnableCamera(u32, bool),
    /// Gives the sound.
    SetMaster(u32),
    /// Which of a file's sound tracks is used.
    SetTrack(u32, usize),
    /// When a camera starts, in seconds of the recording.
    SetStart(u32, f64),
    Configure(DirectorSettings),
    SetUp,
    CancelSetUp,
    Analyze,
    CancelAnalysis,
    /// Looks at the chosen stretch again, or at the shot that is selected.
    LookAgain,
    AllowEdits(bool),
    /// The shots are only changed by the user.
    ByHand(bool),
    /// Decides all shots again.
    Reset,
    Select(Option<u32>),
    /// `going_on`: from the last change on, as while dragging.
    Change {
        change: Change,
        going_on: bool,
    },
    /// In two at the playhead.
    Split,
    /// Where what is exported starts (`true`) or ends: the playhead.
    Mark(bool),
    Undo,
    Redo,
    TogglePlay,
    ToggleMute,
    Seek(f64),
    /// By so many pictures.
    Step(i32),
    /// To the next shot (`true`) or the one before.
    Jump(bool),
    /// To the next stretch in which it isn't sure who should be framed.
    NextDoubt,
    SetOutputName(String),
    Render,
    CancelRender,
    /// Away with the saved one's card, for the next.
    Another,
    /// Closes everything.
    Clear,
}
