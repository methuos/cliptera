//! Edit's projects in the window: the file dialogs, the menu, and the
//! questions about unsaved work.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Bridge;
use crate::app::project::{Asking, ProjectAction, ProjectState};
use crate::app::{Action, AppController, AppState};
use crate::domain::editor::Id;
use crate::domain::project::project_name;
use crate::services::project::Recovery;
use crate::ui::dialogs;
use crate::ui::generated::{AppWindow, EditFoundView, EditProjectView, EditUi, ProjectAsk};
use crate::ui::i18n::{self, Translate};

/// What a file is chosen for.
#[derive(Clone, Copy)]
enum Choosing {
    Open,
    Save,
    /// The file of this media, which is missing.
    Media(Id),
}

impl Bridge {
    pub(super) fn connect_project(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<EditUi>();
        let act = |action: ProjectAction| {
            let bridge = self.clone();
            move || bridge.project_action(action.clone())
        };
        ui.on_new_project(act(ProjectAction::New));
        ui.on_forget_recent(act(ProjectAction::ForgetRecent));
        ui.on_ask_discard(act(ProjectAction::Discard));
        ui.on_ask_stay(act(ProjectAction::Stay));
        ui.on_found_open(act(ProjectAction::Restore));
        ui.on_found_delete(act(ProjectAction::ForgetFound));
        ui.on_found_later(act(ProjectAction::NotNow));

        let bridge = self.clone();
        ui.on_open_project(move || bridge.choose_project_file(Choosing::Open));
        let bridge = self.clone();
        ui.on_save_project(move || bridge.save_project());
        let bridge = self.clone();
        ui.on_ask_save(move || bridge.save_project());
        let bridge = self.clone();
        ui.on_save_project_as(move || bridge.choose_project_file(Choosing::Save));
        let bridge = self.clone();
        ui.on_relink(move |id| bridge.choose_project_file(Choosing::Media(id as Id)));
        let bridge = self.clone();
        ui.on_open_recent(move |index| {
            let recent = |state: &AppState| state.project.recent.get(index as usize).cloned();
            let path = recent(bridge.controller.borrow().state());
            if let Some(path) = path {
                bridge.project_action(ProjectAction::Open(path));
            }
        });
    }

    fn project_action(&self, action: ProjectAction) {
        self.dispatch(Action::Project(action));
    }

    /// Into its own file, or one asked for.
    fn save_project(self: &Rc<Self>) {
        let named = self.controller.borrow().state().project.path.is_some();
        match named {
            true => self.project_action(ProjectAction::Save),
            false => self.choose_project_file(Choosing::Save),
        }
    }

    fn choose_project_file(self: &Rc<Self>, choosing: Choosing) {
        if self.dialog_open.replace(true) {
            return;
        }
        let (folder, name) = {
            let controller = self.controller.borrow();
            let state = controller.state();
            match choosing {
                Choosing::Open => (project_folder(state), String::new()),
                Choosing::Save => (project_folder(state), suggested_name(state)),
                Choosing::Media(id) => {
                    let asset = state.edit.project.asset(id);
                    let folder = asset.and_then(|a| a.path.parent());
                    (
                        folder.filter(|f| f.is_dir()).map(Path::to_path_buf),
                        asset.map(|a| a.name.clone()).unwrap_or_default(),
                    )
                }
            }
        };
        let bridge = self.clone();
        let spawned = slint::spawn_local(async move {
            let picked = match bridge.window.upgrade() {
                Some(window) => {
                    let (window, folder) = (window.window(), folder.as_deref());
                    match choosing {
                        Choosing::Open => dialogs::open_project(window, folder).await,
                        Choosing::Save => dialogs::save_project(window, folder, &name).await,
                        Choosing::Media(_) => dialogs::find_media(window, folder, &name).await,
                    }
                }
                None => None,
            };
            bridge.dialog_open.set(false);
            match (choosing, picked) {
                (Choosing::Open, Some(path)) => bridge.project_action(ProjectAction::Open(path)),
                (Choosing::Save, Some(path)) => bridge.project_action(ProjectAction::SaveAs(path)),
                (Choosing::Media(id), Some(path)) => {
                    bridge.project_action(ProjectAction::Relink(id, path));
                }
                // Saving was to come first: without it, nothing happens.
                (Choosing::Save, None) => {
                    let asking = |state: &AppState| state.project.asking.is_some();
                    if asking(bridge.controller.borrow().state()) {
                        bridge.project_action(ProjectAction::Stay);
                    }
                }
                _ => {}
            }
        });
        if let Err(err) = spawned {
            self.dialog_open.set(false);
            tracing::error!("Could not show the project dialog: {err}");
        }
    }

    pub(super) fn sync_project(&self, ui: &EditUi, state: &AppState) {
        let ProjectState {
            path,
            unsaved,
            saving,
            opening,
            asking,
            recent,
            found,
            ..
        } = &state.project;
        ui.set_project(EditProjectView {
            named: path.is_some(),
            name: state.project.name().unwrap_or_default().into(),
            path: path
                .as_deref()
                .map(|p| self.short(p))
                .unwrap_or_default()
                .into(),
            unsaved: *unsaved,
            saving: *saving,
            opening: *opening,
            asking: match asking {
                None => ProjectAsk::None,
                Some(Asking::New) => ProjectAsk::New,
                Some(Asking::Open(_)) => ProjectAsk::Open,
                Some(Asking::Leave) => ProjectAsk::Leave,
            },
        });
        ui.set_found(found.first().map(found_view).unwrap_or_default());
        let names: Vec<SharedString> = recent.iter().map(|p| self.recent_name(p)).collect();
        // A menu that is open closes when its entries are replaced.
        if *self.recent_shown.borrow() != names {
            ui.set_recent_projects(ModelRc::new(VecModel::from(names.clone())));
            *self.recent_shown.borrow_mut() = names;
        }
    }

    /// A project's name with its folder, by which two of one name differ.
    fn recent_name(&self, path: &Path) -> SharedString {
        let folder = path.parent().map(|p| self.short(p)).unwrap_or_default();
        format!("{}  —  {folder}", project_name(path)).into()
    }

    /// `path` as it is shown, the home folder as `~`.
    fn short(&self, path: &Path) -> String {
        let home = self.home.as_deref();
        match home.and_then(|home| path.strip_prefix(home).ok()) {
            Some(rest) => Path::new("~").join(rest).display().to_string(),
            None => path.display().to_string(),
        }
    }
}

/// Where a project is opened from and saved to at first: where it is, where
/// the last one is, or with its first video.
fn project_folder(state: &AppState) -> Option<PathBuf> {
    let last = state.project.recent.first().and_then(|p| p.parent());
    let media = state.edit.project.assets.first();
    let folders = [
        state.project.folder(),
        last,
        media.and_then(|a| a.path.parent()),
        state.settings.output.directory.as_deref(),
    ];
    let mut there = folders.into_iter().flatten().filter(|f| f.is_dir());
    there.next().map(Path::to_path_buf)
}

/// A name for a project that has none: its first video's.
fn suggested_name(state: &AppState) -> String {
    state
        .project
        .name()
        .or_else(|| {
            let first = AppController::edit_output(state)?;
            let stem = first.file_stem()?.to_string_lossy().into_owned();
            Some(stem.strip_suffix("_edit").unwrap_or(&stem).to_owned())
        })
        .unwrap_or_else(|| i18n::translate("Untitled project"))
}

fn found_view(found: &Recovery) -> EditFoundView {
    let timeline = &found.opened.project.edit.timeline;
    let detail = match timeline.clips.len() {
        1 => format!("1 clip, {}", super::edit::clock(timeline.length())),
        n => format!("{n} clips, {}", super::edit::clock(timeline.length())),
    };
    EditFoundView {
        shown: true,
        name: found
            .path
            .as_deref()
            .map(project_name)
            .unwrap_or_default()
            .into(),
        when: ago(found.saved_at).tr(),
        detail: detail.tr(),
    }
}

/// How long ago `then` was, as it is said.
fn ago(then: SystemTime) -> String {
    let minutes = then.elapsed().map_or(0, |t| t.as_secs() / 60);
    match (minutes, minutes / 60, minutes / 60 / 24) {
        (0, ..) => "Less than a minute ago".into(),
        (1, ..) => "1 minute ago".into(),
        (n, 0, _) => format!("{n} minutes ago"),
        (_, 1, _) => "1 hour ago".into(),
        (_, n, 0) => format!("{n} hours ago"),
        (.., 1) => "1 day ago".into(),
        (.., n) => format!("{n} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn how_long_ago_is_said_in_round_numbers() {
        let said = |seconds: u64| ago(SystemTime::now() - Duration::from_secs(seconds));
        assert_eq!(said(20), "Less than a minute ago");
        assert_eq!(said(80), "1 minute ago");
        assert_eq!(said(59 * 60), "59 minutes ago");
        assert_eq!(said(119 * 60), "1 hour ago");
        assert_eq!(said(23 * 3600 + 60), "23 hours ago");
        assert_eq!(said(25 * 3600), "1 day ago");
        assert_eq!(said(9 * 86400), "9 days ago");
        // A clock put back is no reason to fail.
        assert_eq!(
            ago(SystemTime::now() + Duration::from_secs(500)),
            "Less than a minute ago"
        );
    }
}
