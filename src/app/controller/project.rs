//! Projects: Edit's work saved in a file and opened again, asking about what
//! isn't saved, and keeping that for the next start should Cliptera end
//! without closing.

use std::collections::BTreeSet;

use super::*;
use crate::app::editor::{EditorState, Place};
use crate::app::project::{contents, Asking, ProjectAction, Saved};
use crate::domain::editor::{Asset, Id, Timeline};
use crate::domain::project::{
    is_project, renumbered, unfit, with_extension, Project, ProjectError,
};
use crate::services::editor::ImportRequest;
use crate::services::project::{Opened, ProjectEvent, ProjectService};

/// What the controller keeps for projects.
pub(super) struct Projects {
    service: ProjectService,
    /// What is in the project's file, or was never worth saving.
    saved: Saved,
    /// What was last kept in case Cliptera ends.
    kept: Option<Saved>,
    saving: Option<(u64, Saved)>,
    /// The project being opened, and whether unsaved work was given up for
    /// it.
    opening: Option<(u64, bool)>,
    /// Closing, the unsaved work was given up.
    given_up: bool,
    /// Videos saved elsewhere in Cliptera being read for Edit: they come by
    /// themselves, which is nothing to ask about.
    arriving: BTreeSet<Id>,
}

impl AppController {
    /// Projects can be saved and opened with `service`.
    pub fn set_projects(&mut self, service: ProjectService) {
        service.look();
        self.projects = Some(Projects {
            service,
            saved: Saved::of(&self.state.edit, self.state.settings.edit.fonts),
            kept: None,
            saving: None,
            opening: None,
            given_up: false,
            arriving: BTreeSet::new(),
        });
    }

    pub(super) fn on_project_action(&mut self, action: ProjectAction) -> Update {
        use ProjectAction as A;
        self.let_go();
        if self.projects.is_none() {
            return match action {
                // Nothing can be saved, so nothing is asked.
                A::Leave => {
                    self.state.project.leave = true;
                    Update::Edit
                }
                _ => self.problem("Not now", "Projects can't be saved here"),
            };
        }
        match action {
            A::New => self.replace_with(Asking::New),
            A::Open(path) => self.replace_with(Asking::Open(path)),
            A::Leave => {
                self.stop_typing_for_project();
                self.settle_project();
                self.replace_with(Asking::Leave)
            }
            A::Save => match self.state.project.path.clone() {
                Some(path) => self.save_project(path),
                None => Update::Nothing,
            },
            A::SaveAs(path) => self.save_project_as(path),
            A::Discard => match self.state.project.asking.take() {
                Some(asking) => self.replace(asking, true),
                None => Update::Nothing,
            },
            A::Stay => {
                self.stay();
                Update::Edit
            }
            A::Restore => self.restore(),
            A::ForgetFound => {
                if self.state.project.found.is_empty() {
                    return Update::Nothing;
                }
                let found = self.state.project.found.remove(0);
                self.with_projects(|p| p.service.settle(found.id));
                Update::Edit
            }
            A::NotNow => {
                self.state.project.found.clear();
                Update::Edit
            }
            A::ForgetRecent => {
                self.with_projects(|p| p.service.forget(None));
                Update::Nothing
            }
            A::Relink(id, path) => self.relink(id, path),
        }
    }

    fn with_projects<T>(&mut self, work: impl FnOnce(&mut Projects) -> T) -> Option<T> {
        self.projects.as_mut().map(work)
    }

    /// What waited for the unsaved work doesn't happen.
    fn stay(&mut self) {
        if self.state.project.asking.take() == Some(Asking::Leave) {
            self.state.quit_when_saved = false;
            self.stay_without_restarting();
        }
    }

    /// A box left empty goes before what there is to save is looked at.
    fn stop_typing_for_project(&mut self) {
        if self.state.edit.typing.is_some() {
            self.on_edit_action(crate::app::editor::EditAction::StopTyping);
        }
    }

    /// Asks about unsaved work first, if there is any.
    fn replace_with(&mut self, asking: Asking) -> Update {
        self.stop_typing_for_project();
        self.settle_project();
        if asking != Asking::Leave && self.state.edit.export.is_some() {
            return self.problem("Not now", "Finish or cancel the export first");
        }
        if self.state.project.unsaved {
            self.state.project.asking = Some(asking);
            return Update::Edit;
        }
        self.replace(asking, false)
    }

    fn replace(&mut self, asking: Asking, given_up: bool) -> Update {
        match asking {
            Asking::New => {
                self.show_project(Project::default(), None);
                self.set_mode(AppMode::Edit);
                Update::Mode
            }
            Asking::Open(path) => {
                let opening = path.clone();
                self.with_projects(|p| p.opening = Some((p.service.open(opening), given_up)));
                self.state.project.opening = true;
                Update::Edit
            }
            Asking::Leave => {
                self.with_projects(|p| p.given_up = given_up);
                self.state.project.leave = true;
                Update::Edit
            }
        }
    }

    // ---- saving ----

    fn save_project_as(&mut self, path: PathBuf) -> Update {
        let named = with_extension(&path);
        // The dialog asked only about the name as it was typed.
        if named != path && named.exists() {
            self.stay();
            let name = file_name_lossy(&named);
            return self.problem(
                "The project was not saved",
                &format!("{name} is there already. Choose it in the list to replace it."),
            );
        }
        self.save_project(named)
    }

    fn save_project(&mut self, path: PathBuf) -> Update {
        self.stop_typing_for_project();
        let edit = &self.state.edit;
        let fonts = self.state.settings.edit.fonts;
        let (project, saved) = (contents(edit, fonts), Saved::of(edit, fonts));
        let Some(projects) = &mut self.projects else {
            return Update::Nothing;
        };
        // Saved a moment ago: one after the other, never both at once.
        if projects.saving.is_some() {
            return Update::Nothing;
        }
        tracing::info!("Saving the project {}", path.display());
        projects.saving = Some((projects.service.save(path, project), saved));
        self.state.project.saving = true;
        Update::Edit
    }

    fn project_saved(&mut self, path: PathBuf, saved: Saved) -> Update {
        self.with_projects(|p| {
            p.saved = saved;
            p.service.remember(path.clone());
        });
        self.state.project.path = Some(path);
        if self.state.edit.export.is_none() {
            // Kept alive only by Edit's own links, which go when it closes.
            let gone = self.state.edit.project.assets.iter();
            let gone = gone.filter(|a| a.kept.is_some() && !a.path.is_file());
            let gone: Vec<String> = gone.map(|a| a.name.clone()).collect();
            let edit = &mut self.state.edit;
            (edit.status, edit.failed) = match gone.as_slice() {
                [] => ("Project saved".to_owned(), false),
                [first, ..] => (
                    format!("Project saved, but {first} was deleted: it will be missing when the project is opened again"),
                    true,
                ),
            };
            edit.revision += 1;
        }
        self.settle_project();
        match self.state.project.asking.take() {
            Some(asking) => self.replace(asking, false),
            None => Update::Edit,
        }
    }

    // ---- opening ----

    pub(super) fn on_project_event(&mut self, event: ProjectEvent) -> Update {
        match event {
            ProjectEvent::Opened { task, path, result } => {
                let Some(projects) = &mut self.projects else {
                    return Update::Nothing;
                };
                let Some((_, given_up)) = projects.opening.take_if(|(now, _)| *now == task) else {
                    return Update::Nothing;
                };
                self.state.project.opening = false;
                match result {
                    Ok(opened) => {
                        self.settle_project();
                        // Something was changed while it was read.
                        if self.state.project.unsaved && !given_up {
                            self.state.project.asking = Some(Asking::Open(path));
                            return Update::Edit;
                        }
                        self.open_project(*opened, path)
                    }
                    Err(error) => {
                        if error == ProjectError::Gone {
                            let gone = path.clone();
                            self.with_projects(|p| p.service.forget(Some(gone)));
                        }
                        let name = file_name_lossy(&path);
                        self.problem("The project can't be opened", &format!("{name}: {error}"))
                    }
                }
            }
            ProjectEvent::Saved { task, path, result } => {
                let Some(projects) = &mut self.projects else {
                    return Update::Nothing;
                };
                let Some((_, saved)) = projects.saving.take_if(|(now, _)| *now == task) else {
                    return Update::Nothing;
                };
                self.state.project.saving = false;
                match result {
                    Ok(()) => self.project_saved(path, saved),
                    Err(error) => {
                        self.stay();
                        let name = file_name_lossy(&path);
                        self.problem("The project was not saved", &format!("{name}: {error}"))
                    }
                }
            }
            ProjectEvent::Recent(recent) => {
                self.state.project.recent = recent;
                Update::Edit
            }
            ProjectEvent::Found(found) => {
                self.state.project.found = found;
                Update::Edit
            }
            ProjectEvent::NotKept(error) => self.problem(
                "Unsaved work can't be kept",
                &format!("Save the project yourself from time to time: {error}"),
            ),
        }
    }

    fn open_project(&mut self, opened: Opened, path: PathBuf) -> Update {
        tracing::info!("Opened the project {}", path.display());
        self.with_projects(|p| p.service.remember(path.clone()));
        self.show_opened(opened, Some(path));
        self.set_mode(AppMode::Edit);
        Update::Mode
    }

    /// Unsaved work found is opened as it was, still unsaved.
    fn restore(&mut self) -> Update {
        if self.state.project.found.is_empty() {
            return Update::Nothing;
        }
        // Never over other unsaved work: that is asked about first.
        self.settle_project();
        if self.state.project.unsaved {
            return self.problem("Not now", "Save the open project first");
        }
        let found = self.state.project.found.remove(0);
        self.state.project.found.clear();
        self.show_opened(found.opened, found.path);
        // Whatever its file holds, this isn't in it. Kept again under this
        // session's name before the one found goes.
        self.with_projects(|p| p.saved = Saved::default());
        self.settle_project();
        let edit = &self.state.edit;
        let project = contents(edit, self.state.settings.edit.fonts);
        let path = self.state.project.path.clone();
        self.with_projects(|p| p.service.take_over(found.id, project, path));
        self.set_mode(AppMode::Edit);
        Update::Mode
    }

    fn show_opened(&mut self, opened: Opened, path: Option<PathBuf>) {
        let files = self.show_project(opened.project, path);
        // Another file is there under the same name: what it is, is read
        // again.
        for id in opened.changed {
            let Some(id) = files.get(&id).copied() else {
                continue;
            };
            let path = self.state.edit.project.asset(id).map(|a| a.path.clone());
            if let Some(path) = path {
                self.import_instead(id, path);
            }
        }
    }

    /// Puts `project` in place of what is in Edit, as saved in `path`. Its
    /// files' new numbers.
    fn show_project(
        &mut self,
        project: Project,
        path: Option<PathBuf>,
    ) -> std::collections::BTreeMap<Id, Id> {
        self.edit_pause();
        let (edit, files) = renumbered(project.edit, self.state.edit.project.next_id);
        let mut new = EditorState::new(edit);
        let old = &mut self.state.edit;
        new.volume = old.volume;
        new.muted = old.muted;
        new.full_screen = old.full_screen;
        new.output_name = project.output_name;
        new.position = project.position;
        new.revision = old.revision + 1;
        new.text_revision = old.text_revision + 1;
        // Why there is no preview at all stays.
        if !self.editor.has_players() {
            new.preview_error = old.preview_error.take();
        }
        let old = std::mem::replace(old, new);
        for kept in old.project.assets.iter().filter_map(|a| a.kept.as_ref()) {
            self.editor.keeper.release(kept);
        }
        self.editor.forget();
        if !self.state.edit.project.timeline.texts.is_empty() {
            let fonts = project.fonts;
            self.update_settings(|s| s.edit.fonts = fonts);
        }
        if let Some(cutout) = &self.cutout {
            self.state.cutout.ready = cutout.ready();
        }
        self.state.project.path = path;
        self.state.project.asking = None;
        self.timeline_changed();
        // The same cuts as before are not loaded again.
        if self.state.mode == AppMode::Edit {
            let position = self.state.edit.position;
            self.edit_seek(position);
        }
        let missing = self.state.edit.missing.len();
        if missing > 0 {
            let edit = &mut self.state.edit;
            edit.failed = true;
            edit.status = match missing {
                1 => "1 file is missing: press Find beside it in the media".to_owned(),
                n => format!("{n} files are missing: press Find beside them in the media"),
            };
        }
        self.mark_saved();
        files
    }

    // ---- what is saved, and what isn't ----

    /// What is in Edit now needs no saving.
    fn mark_saved(&mut self) {
        let saved = Saved::of(&self.state.edit, self.state.settings.edit.fonts);
        self.with_projects(|p| p.saved = saved);
        self.settle_project();
    }

    /// Looks whether there is unsaved work, and has it kept.
    pub(super) fn settle_project(&mut self) {
        // Nothing is kept of what is still being dragged.
        if self.state.edit.drag.is_some() {
            return;
        }
        let Some(projects) = &mut self.projects else {
            return;
        };
        let (edit, fonts) = (&mut self.state.edit, self.state.settings.edit.fonts);
        let unsaved = !projects.saved.is(edit, fonts);
        if unsaved != self.state.project.unsaved {
            self.state.project.unsaved = unsaved;
            edit.revision += 1;
        }
        if !unsaved {
            if projects.kept.take().is_some() {
                projects.service.unkeep();
            }
        } else if !projects.kept.as_ref().is_some_and(|k| k.is(edit, fonts)) {
            projects.kept = Some(Saved::of(edit, fonts));
            projects
                .service
                .keep(contents(edit, fonts), self.state.project.path.clone());
        }
    }

    /// Cliptera closes. Unsaved work the user didn't give up, as when the
    /// system ends Cliptera, is kept for the next start.
    pub(super) fn leave_project(&mut self) {
        self.let_go();
        self.settle_project();
        let Some(projects) = self.projects.take() else {
            return;
        };
        let unsaved = self.state.project.unsaved && !projects.given_up;
        let fonts = self.state.settings.edit.fonts;
        projects.service.finish(unsaved.then(|| {
            let project = contents(&self.state.edit, fonts);
            (project, self.state.project.path.clone())
        }));
    }

    /// Videos come to Edit by themselves with `work`: a project without
    /// unsaved work has none after it either.
    pub(super) fn arriving<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        self.let_go();
        self.settle_project();
        let before: BTreeSet<Id> = self.state.edit.importing.iter().map(|i| i.0).collect();
        let done = work(self);
        if self.projects.is_none() {
            return done;
        }
        if !self.state.project.unsaved {
            self.mark_saved();
        }
        let importing = self.state.edit.importing.iter().map(|i| i.0);
        let new: Vec<Id> = importing.filter(|id| !before.contains(id)).collect();
        self.with_projects(|p| p.arriving.extend(new));
        done
    }

    /// Whether the file read as `id` came by itself.
    pub(super) fn arrives(&mut self, id: Id) -> bool {
        self.with_projects(|p| p.arriving.remove(&id))
            .unwrap_or(false)
    }

    /// The project among files opened or dropped, if there is one.
    pub(super) fn project_among(&self, paths: &[PathBuf]) -> Option<PathBuf> {
        self.projects.as_ref()?;
        paths.iter().find(|path| is_project(path)).cloned()
    }

    // ---- missing media ----

    /// Reads `path`, to use it as the media `id`.
    fn relink(&mut self, id: Id, path: PathBuf) -> Update {
        if self.state.edit.project.asset(id).is_none() {
            return Update::Nothing;
        }
        self.state.edit.failed = false;
        self.state.edit.status.clear();
        if !self.import_instead(id, path) {
            return self.edit_error("FFmpeg and ffprobe are required to add media");
        }
        self.edit_changed()
    }

    fn import_instead(&mut self, id: Id, path: PathBuf) -> bool {
        let (Ok(ffmpeg), Ok(ffprobe)) = (
            self.tool_path(ToolKind::Ffmpeg),
            self.tool_path(ToolKind::Ffprobe),
        ) else {
            return false;
        };
        let read = self.state.edit.project.new_id();
        self.state.edit.importing.push((read, Place::Instead(id)));
        self.editor.import(ImportRequest {
            id: read,
            path,
            ffmpeg,
            ffprobe,
        });
        true
    }

    /// `file` was read to take the place of the media `id`.
    pub(super) fn put_instead(&mut self, id: Id, file: Asset) -> Update {
        let edit = &self.state.edit;
        let Some(asset) = edit.project.asset(id) else {
            return Update::Nothing;
        };
        let timelines: Vec<&Timeline> = std::iter::once(&edit.project.timeline)
            .chain(&edit.undo)
            .chain(&edit.redo)
            .collect();
        if let Some(why) = unfit(id, &file, &timelines) {
            let error = format!("{} can't be used for {}: {why}", file.name, asset.name);
            return self.edit_error(error);
        }
        let (same_place, folder) = (asset.path == file.path, file.path.clone());
        let duration = file.duration;
        let was = asset.name.clone();
        tracing::info!("Edit: {was} is now {}", file.path.display());
        let edit = &mut self.state.edit;
        edit.thumbs.remove(&id);
        edit.pictures.remove(&id);
        self.editor.ask_pictures_again(id);
        let kept = edit
            .project
            .assets
            .iter_mut()
            .find(|a| a.id == id)
            .and_then(|asset| {
                let kept = asset.kept.take();
                *asset = Asset {
                    id,
                    kept: None,
                    ..file
                };
                kept
            });
        if let Some(kept) = kept {
            self.editor.keeper.release(&kept);
        }
        let edit = &mut self.state.edit;
        for timeline in std::iter::once(&mut edit.project.timeline)
            .chain(&mut edit.undo)
            .chain(&mut edit.redo)
        {
            let clips = timeline.clips.iter_mut();
            clips
                .filter(|clip| clip.asset == id)
                .for_each(|clip| clip.keep_within(duration));
        }
        edit.project.settle_hook();
        // Another file under the same path is not another project.
        if same_place {
            self.timeline_changed();
            return self.edit_changed();
        }
        let missing: Vec<(Id, PathBuf)> = self
            .state
            .edit
            .project
            .assets
            .iter()
            .filter(|a| a.id != id && self.state.edit.missing.contains(&a.id))
            .map(|a| (a.id, a.path.clone()))
            .collect();
        self.timeline_changed();
        self.state.edit.status = format!("Found {was}");
        // The others are often in the same folder.
        for (other, path) in missing {
            let beside = path.file_name().map(|name| folder.with_file_name(name));
            let read = |place: &(Id, Place)| place.1 == Place::Instead(other);
            if let Some(beside) = beside.filter(|p| p.is_file()) {
                if !self.state.edit.importing.iter().any(read) {
                    self.import_instead(other, beside);
                }
            }
        }
        self.edit_changed()
    }
}
