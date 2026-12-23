//! The project Edit's work is saved in: what is known of its file, what can
//! be done with it, and what is asked before unsaved work is given up.

use std::path::{Path, PathBuf};

use super::editor::EditorState;
use crate::domain::editor::{Id, Timeline};
use crate::domain::fonts::Fonts;
use crate::domain::project::{project_name, Project};
use crate::services::project::Recovery;

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectAction {
    /// An empty project in place of this one, after asking about unsaved work.
    New,
    /// Another project in place of this one, after asking the same.
    Open(PathBuf),
    /// Into its own file; one never saved needs [`Self::SaveAs`].
    Save,
    SaveAs(PathBuf),
    /// Cliptera is to close: asks about unsaved work, or closes.
    Leave,
    /// The answers to what is asked: give up the unsaved work, or stay.
    /// Saving it is one of the actions above.
    Discard,
    Stay,
    /// About the unsaved work found: open it, delete it, or keep it for the
    /// next start.
    Restore,
    ForgetFound,
    NotNow,
    /// Empties the list of recent projects.
    ForgetRecent,
    /// Uses this file where the media's own is missing.
    Relink(Id, PathBuf),
}

/// What waits for an answer about unsaved work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asking {
    New,
    Open(PathBuf),
    Leave,
}

/// What of Edit is saved, as it was at one moment. The playhead isn't part of
/// it: looking around changes nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Saved {
    files: Vec<(Id, PathBuf)>,
    timeline: Timeline,
    output_name: String,
    /// Only where there are texts to set in them.
    fonts: Option<Fonts>,
}

fn fonts_of(edit: &EditorState, fonts: Fonts) -> Option<Fonts> {
    (!edit.project.timeline.texts.is_empty()).then_some(fonts)
}

impl Saved {
    pub fn of(edit: &EditorState, fonts: Fonts) -> Self {
        let files = edit.project.assets.iter();
        Self {
            files: files.map(|a| (a.id, a.path.clone())).collect(),
            timeline: edit.project.timeline.clone(),
            output_name: edit.output_name.clone(),
            fonts: fonts_of(edit, fonts),
        }
    }

    /// Whether `edit` is still as it was, without copying it.
    pub fn is(&self, edit: &EditorState, fonts: Fonts) -> bool {
        let files = &edit.project.assets;
        self.files.len() == files.len()
            && self
                .files
                .iter()
                .zip(files)
                .all(|((id, path), asset)| *id == asset.id && *path == asset.path)
            && self.output_name == edit.output_name
            && self.fonts == fonts_of(edit, fonts)
            && self.timeline == edit.project.timeline
    }
}

/// Edit's work as it is saved.
pub fn contents(edit: &EditorState, fonts: Fonts) -> Project {
    Project {
        edit: edit.project.clone(),
        output_name: edit.output_name.clone(),
        fonts,
        position: edit.position,
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProjectState {
    /// Its file; none before it is first saved.
    pub path: Option<PathBuf>,
    /// There are changes that aren't in its file.
    pub unsaved: bool,
    pub saving: bool,
    pub opening: bool,
    pub asking: Option<Asking>,
    /// Opened and saved last, the newest first.
    pub recent: Vec<PathBuf>,
    /// Unsaved work of a Cliptera that ended without closing.
    pub found: Vec<Recovery>,
    /// Unsaved work was asked about: the window closes now.
    pub leave: bool,
}

impl ProjectState {
    /// Its name; `None` before it is first saved.
    pub fn name(&self) -> Option<String> {
        self.path.as_deref().map(project_name)
    }

    /// The folder of its file.
    pub fn folder(&self) -> Option<&Path> {
        self.path.as_deref()?.parent()
    }
}
