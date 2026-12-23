//! Projects as files, the list of recent ones, and the unsaved work of each
//! running Cliptera, in its data folder.
//!
//! Every file is written beside its place and then moved there, so that one
//! that was there before is replaced whole or not at all. Unsaved work never
//! touches the project's own file: it is kept in `recovery`, under a name of
//! the session's own, with a lock held for as long as the session runs. What
//! has no session holding its lock was left by one that ended early.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::domain::project::{self, Project, ProjectError, MAX_BYTES};
use crate::services::project::{Opened, ProjectStore, Recovery};
use crate::utils::fs::{atomic_write, atomic_write_document};

const RECOVERY: &str = "recovery";
const RECOVERY_EXTENSION: &str = "unsaved";
const RECOVERY_FORMAT: &str = "cliptera-unsaved";
const LOCK_EXTENSION: &str = "lock";
const RECENT_FILE: &str = "recent_projects.json";
const MAX_RECENT: usize = 10;
/// A lock without unsaved work, this old, is from a session long gone.
const OLD_LOCK: Duration = Duration::from_secs(24 * 60 * 60);

pub struct FileProjectStore {
    /// Holds the list and the unsaved work.
    folder: PathBuf,
    own: Mutex<Option<Own>>,
    /// The locks of what was found.
    found: Mutex<BTreeMap<String, File>>,
    /// The list is read, changed and written by one at a time.
    list: Mutex<()>,
}

/// What this session keeps its unsaved work under.
struct Own {
    id: String,
    _lock: File,
}

#[derive(Serialize, Deserialize, Default)]
struct RecentFile {
    projects: Vec<PathBuf>,
}

/// Unsaved work: the project's file as it would be saved, and where to.
#[derive(Serialize, Deserialize)]
struct RecoveryFile {
    format: String,
    /// Seconds since 1970.
    saved_at: u64,
    #[serde(default)]
    project_file: Option<PathBuf>,
    project: Box<RawValue>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn file_size(path: &Path) -> Option<u64> {
    let facts = fs::metadata(path).ok()?;
    facts.is_file().then_some(facts.len())
}

/// The file `path`, unless it is too large to be a project.
fn read(path: &Path) -> Result<Vec<u8>, ProjectError> {
    use std::io::Read;
    let unreadable = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ProjectError::Gone,
        _ => ProjectError::Unreadable(error.to_string()),
    };
    let facts = fs::metadata(path).map_err(unreadable)?;
    if !facts.is_file() || facts.len() > MAX_BYTES {
        return Err(ProjectError::NotAProject);
    }
    let mut bytes = Vec::new();
    // It may still grow.
    let file = File::open(path).map_err(unreadable)?;
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    Ok(bytes)
}

/// The project in `bytes`, with its media where it is found from `folder`.
fn opened(bytes: &[u8], folder: Option<&Path>) -> Result<Opened, ProjectError> {
    let (mut project, places) = project::decode(bytes)?;
    let mut changed = Vec::new();
    for (asset, place) in project.edit.assets.iter_mut().zip(places) {
        let all = place.candidates(folder.unwrap_or(Path::new("")), &asset.path);
        let there: Vec<(PathBuf, u64)> = all
            .into_iter()
            .filter_map(|path| file_size(&path).map(|size| (path, size)))
            .collect();
        // The one that is as large as it was, or else the first.
        let same = |(_, size): &&(PathBuf, u64)| place.file_size.is_none_or(|was| was == *size);
        match there.iter().find(same).or(there.first()) {
            Some((path, size)) => {
                if place.file_size.is_some_and(|was| was != *size) {
                    changed.push(asset.id);
                }
                asset.path.clone_from(path);
            }
            // Never something else than a file's full path, wherever it is
            // read from later.
            None if !asset.path.is_absolute() => {
                let name = asset.path.file_name().unwrap_or_default().to_owned();
                asset.path = folder.unwrap_or(Path::new("/")).join(name);
            }
            None => {}
        }
        if let Some(name) = asset.path.file_name() {
            if file_size(&asset.path).is_some() {
                asset.name = name.to_string_lossy().into_owned();
            }
        }
    }
    Ok(Opened { project, changed })
}

impl FileProjectStore {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            own: Mutex::default(),
            found: Mutex::default(),
            list: Mutex::default(),
        }
    }

    /// In the user's data folder. `None` without a home folder.
    pub fn for_user() -> Option<Self> {
        directories::ProjectDirs::from("app", "Cliptera", "Cliptera")
            .map(|dirs| Self::new(dirs.data_local_dir().to_path_buf()))
    }

    fn recovery(&self, id: &str, extension: &str) -> PathBuf {
        self.folder.join(RECOVERY).join(format!("{id}.{extension}"))
    }

    fn change_list(&self, change: impl FnOnce(&mut Vec<PathBuf>)) -> Vec<PathBuf> {
        let _turn = lock(&self.list);
        let mut projects = self.recent();
        change(&mut projects);
        projects.truncate(MAX_RECENT);
        let file = RecentFile { projects };
        let written = serde_json::to_vec_pretty(&file)
            .map_err(io::Error::from)
            .and_then(|json| atomic_write(&self.folder.join(RECENT_FILE), &json));
        if let Err(error) = written {
            tracing::warn!("The recent projects could not be written: {error}");
        }
        file.projects
    }

    /// The name this session keeps its work under, with its lock.
    fn own(&self) -> io::Result<String> {
        let mut own = lock(&self.own);
        if let Some(own) = &*own {
            return Ok(own.id.clone());
        }
        fs::create_dir_all(self.folder.join(RECOVERY))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_nanos());
        let id = format!("{}-{stamp}", std::process::id());
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(self.recovery(&id, LOCK_EXTENSION))?;
        file.try_lock_exclusive()?;
        *own = Some(Own {
            id: id.clone(),
            _lock: file,
        });
        Ok(id)
    }

    fn remove(&self, id: &str, held: Option<File>) {
        let gone = |path: PathBuf| match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!("{} was not removed: {error}", path.display());
            }
            _ => {}
        };
        // The work before its lock: a lock alone is nothing to anyone.
        gone(self.recovery(id, RECOVERY_EXTENSION));
        drop(held);
        gone(self.recovery(id, LOCK_EXTENSION));
    }

    fn read_recovery(&self, id: &str) -> Result<Recovery, ProjectError> {
        let bytes = read(&self.recovery(id, RECOVERY_EXTENSION))?;
        let file: RecoveryFile =
            serde_json::from_slice(&bytes).map_err(|e| ProjectError::Damaged(e.to_string()))?;
        if file.format != RECOVERY_FORMAT {
            return Err(ProjectError::NotAProject);
        }
        let folder = file.project_file.as_deref().and_then(Path::parent);
        Ok(Recovery {
            id: id.to_owned(),
            opened: opened(file.project.get().as_bytes(), folder)?,
            saved_at: UNIX_EPOCH + Duration::from_secs(file.saved_at.min(1 << 40)),
            path: file.project_file,
        })
    }
}

impl ProjectStore for FileProjectStore {
    fn open(&self, path: &Path) -> Result<Opened, ProjectError> {
        let result = opened(&read(path)?, path.parent());
        if let Err(ProjectError::Damaged(why)) = &result {
            tracing::warn!("{} is damaged: {why}", path.display());
        }
        result
    }

    fn save(&self, path: &Path, project: &Project) -> io::Result<()> {
        let folder = path.parent().filter(|folder| folder.is_dir());
        let Some(folder) = folder else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "its folder is no longer there",
            ));
        };
        let bytes = project::encode(project, Some(folder), file_size)?;
        // Nothing that couldn't be opened again replaces what is there.
        project::decode(&bytes).map_err(io::Error::other)?;
        // A project that is a link stays one.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        atomic_write_document(&target, &bytes)
    }

    fn recent(&self) -> Vec<PathBuf> {
        let bytes = fs::read(self.folder.join(RECENT_FILE)).unwrap_or_default();
        let file: RecentFile = serde_json::from_slice(&bytes).unwrap_or_default();
        file.projects
    }

    fn remember(&self, path: &Path) -> Vec<PathBuf> {
        self.change_list(|all| {
            all.retain(|p| p != path);
            all.insert(0, path.to_path_buf());
        })
    }

    fn forget(&self, path: Option<&Path>) -> Vec<PathBuf> {
        self.change_list(|all| match path {
            Some(path) => all.retain(|p| p != path),
            None => all.clear(),
        })
    }

    fn keep(&self, project: &Project, path: Option<&Path>) -> io::Result<()> {
        let id = self.own()?;
        let bytes = project::encode(project, path.and_then(Path::parent), file_size)?;
        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
        let file = RecoveryFile {
            format: RECOVERY_FORMAT.into(),
            saved_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |t| t.as_secs()),
            project_file: path.map(Path::to_path_buf),
            project: RawValue::from_string(text)?,
        };
        atomic_write(
            &self.recovery(&id, RECOVERY_EXTENSION),
            &serde_json::to_vec(&file)?,
        )
    }

    fn unkeep(&self) {
        if let Some(own) = lock(&self.own).take() {
            self.remove(&own.id, Some(own._lock));
        }
    }

    fn found(&self) -> Vec<Recovery> {
        let Ok(entries) = fs::read_dir(self.folder.join(RECOVERY)) else {
            return Vec::new();
        };
        let mut all = Vec::new();
        for path in entries.flatten().map(|entry| entry.path()) {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let extension = path.extension().and_then(|e| e.to_str());
            let work = extension == Some(RECOVERY_EXTENSION);
            if !work && extension != Some(LOCK_EXTENSION) {
                continue;
            }
            if !work {
                let old = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > OLD_LOCK));
                if !old || self.recovery(id, RECOVERY_EXTENSION).exists() {
                    continue;
                }
            }
            if lock(&self.own).as_ref().is_some_and(|own| own.id == id) {
                continue;
            }
            let held = File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.recovery(id, LOCK_EXTENSION));
            // Locked, its Cliptera is running.
            let Some(held) = held.ok().filter(|f| f.try_lock_exclusive().is_ok()) else {
                continue;
            };
            if !work {
                self.remove(id, Some(held));
                continue;
            }
            match self.read_recovery(id) {
                Ok(recovery) => {
                    lock(&self.found).insert(id.to_owned(), held);
                    all.push(recovery);
                }
                // Left where it is: a newer Cliptera may read it.
                Err(error) => tracing::warn!("{}: {error}", path.display()),
            }
        }
        all.sort_by_key(|recovery| std::cmp::Reverse(recovery.saved_at));
        all
    }

    fn settle(&self, id: &str) {
        let held = lock(&self.found).remove(id);
        if held.is_some() {
            self.remove(id, held);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::project::tests::everything;

    fn names(folder: &Path) -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(folder)
            .map(|entries| {
                let entries = entries.flatten();
                entries
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        all.sort();
        all
    }

    /// A folder with a project's media in it, each file of a size of its own.
    fn with_media(folder: &Path) -> Project {
        fs::create_dir_all(folder).unwrap();
        let project = everything(folder);
        for (n, asset) in project.edit.assets.iter().enumerate() {
            fs::write(&asset.path, vec![0; n + 1]).unwrap();
        }
        project
    }

    #[test]
    fn a_project_is_saved_and_opened_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileProjectStore::new(dir.path().join("data"));
        let project = with_media(&dir.path().join("videos"));
        let path = dir.path().join("film.cliptera");
        store.save(&path, &project).unwrap();
        let opened = store.open(&path).unwrap();
        assert_eq!(opened.project, project);
        assert!(opened.changed.is_empty());
        // Nothing half-written is left beside it, and the media is as it was.
        assert_eq!(names(dir.path()), ["film.cliptera", "videos"]);
        assert_eq!(fs::read(&project.edit.assets[1].path).unwrap(), [0, 0]);
    }

    #[test]
    fn media_is_found_beside_a_project_that_moved_or_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileProjectStore::new(dir.path().join("data"));
        let old = dir.path().join("old");
        let project = with_media(&old.join("videos"));
        let path = old.join("film.cliptera");
        store.save(&path, &project).unwrap();

        // The project alone moves: its media is still where it was.
        let alone = dir.path().join("alone.cliptera");
        fs::copy(&path, &alone).unwrap();
        assert_eq!(store.open(&alone).unwrap().project, project);

        // The folder with both moves: the media beside it is used.
        let new = dir.path().join("new");
        fs::rename(&old, &new).unwrap();
        let moved = store.open(&new.join("film.cliptera")).unwrap();
        for asset in &moved.project.edit.assets {
            assert!(asset.path.starts_with(&new), "{}", asset.path.display());
            assert!(asset.path.is_file());
        }

        // Another file under the same name beside the project isn't taken
        // for the one it used, which is still there.
        let elsewhere = with_media(&dir.path().join("elsewhere"));
        let near = dir.path().join("near");
        fs::create_dir(&near).unwrap();
        store.save(&near.join("b.cliptera"), &elsewhere).unwrap();
        let there = dir.path().join("third/elsewhere");
        fs::create_dir_all(&there).unwrap();
        fs::create_dir(dir.path().join("third/near")).unwrap();
        fs::write(there.join("a.mp4"), b"another video").unwrap();
        let copy = dir.path().join("third/near/b.cliptera");
        fs::copy(near.join("b.cliptera"), &copy).unwrap();
        let opened = store.open(&copy).unwrap();
        assert_eq!(opened.project, elsewhere);

        // Gone, it stays in the project as it was known.
        fs::remove_file(&elsewhere.edit.assets[1].path).unwrap();
        let opened = store.open(&near.join("b.cliptera")).unwrap();
        assert_eq!(opened.project, elsewhere);
        assert!(!opened.project.edit.assets[1].path.exists());
        // Replaced by another, it is read again.
        fs::write(&elsewhere.edit.assets[0].path, b"cut again").unwrap();
        assert_eq!(store.open(&near.join("b.cliptera")).unwrap().changed, [1]);
    }

    #[test]
    fn what_cannot_be_opened_says_why_and_a_failed_save_leaves_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileProjectStore::new(dir.path().join("data"));
        let path = dir.path().join("film.cliptera");
        assert_eq!(store.open(&path), Err(ProjectError::Gone));
        assert_eq!(store.open(dir.path()), Err(ProjectError::NotAProject));
        fs::write(&path, b"{\"format\": \"cliptera-pro").unwrap();
        assert_eq!(store.open(&path), Err(ProjectError::NotAProject));
        // Larger than any project; nothing of it is read.
        let huge = dir.path().join("huge.cliptera");
        File::create(&huge).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(store.open(&huge), Err(ProjectError::NotAProject));

        let project = with_media(&dir.path().join("videos"));
        store.save(&path, &project).unwrap();
        let before = fs::read(&path).unwrap();
        // Something that could not be opened again isn't saved.
        let mut broken = project.clone();
        broken.edit.timeline.clips[0].asset = 99;
        assert!(store.save(&path, &broken).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        // Nor is a folder made that is gone, such as a drive taken out.
        assert!(store
            .save(&dir.path().join("no/film.cliptera"), &project)
            .is_err());
        assert!(!dir.path().join("no").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_to_keeps_the_project_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = FileProjectStore::new(dir.path().join("data"));
        let project = with_media(&dir.path().join("videos"));
        let shut = dir.path().join("shut");
        fs::create_dir(&shut).unwrap();
        let path = shut.join("film.cliptera");
        store.save(&path, &project).unwrap();
        let mode = |mode| fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o500);
        let saved = store.save(&path, &Project::default());
        mode(0o700);
        // Root writes anywhere.
        if saved.is_err() {
            assert_eq!(store.open(&path).unwrap().project, project);
        }
        assert_eq!(names(&shut), ["film.cliptera"]);
    }

    #[test]
    fn recent_projects_are_listed_newest_first_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileProjectStore::new(dir.path().join("data"));
        assert!(store.recent().is_empty());
        for n in 0..12 {
            store.remember(Path::new(&format!("/films/{n}.cliptera")));
        }
        let list = store.remember(Path::new("/films/5.cliptera"));
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], Path::new("/films/5.cliptera"));
        assert_eq!(list[1], Path::new("/films/11.cliptera"));
        // Another Cliptera reads the same list.
        let other = FileProjectStore::new(dir.path().join("data"));
        assert_eq!(other.recent(), list);
        other.forget(Some(&list[0]));
        assert_eq!(store.recent(), list[1..]);
        assert!(store.forget(None).is_empty());
        fs::write(dir.path().join("data").join(RECENT_FILE), b"\x00nonsense").unwrap();
        assert!(store.recent().is_empty());
    }

    #[test]
    fn unsaved_work_is_found_only_once_its_session_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let project = with_media(&dir.path().join("videos"));
        let path = dir.path().join("film.cliptera");
        let first = FileProjectStore::new(data.clone());
        first.save(&path, &Project::default()).unwrap();
        let saved = fs::read(&path).unwrap();
        first.keep(&Project::default(), None).unwrap();
        first.keep(&project, Some(&path)).unwrap();
        // The project's own file is never touched by it.
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(names(&data.join(RECOVERY)).len(), 2);

        // Nobody takes it while its session runs: not another, not itself.
        let second = FileProjectStore::new(data.clone());
        assert!(second.found().is_empty());
        assert!(first.found().is_empty());

        // It ends without closing.
        drop(first);
        let found = second.found();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path.as_deref(), Some(path.as_path()));
        assert_eq!(found[0].opened.project, project);
        assert!(found[0].saved_at.elapsed().unwrap() < Duration::from_secs(60));
        // Asked about there, a third doesn't ask too.
        let third = FileProjectStore::new(data.clone());
        assert!(third.found().is_empty());
        // Not settled, it is still there for the next start.
        drop(second);
        let found = third.found();
        assert_eq!(found.len(), 1);
        third.settle(&found[0].id);
        assert!(names(&data.join(RECOVERY)).is_empty());

        // Closed properly, nothing is left.
        third.keep(&project, None).unwrap();
        third.unkeep();
        assert!(names(&data.join(RECOVERY)).is_empty());
        // And it can keep work again after that.
        third.keep(&project, None).unwrap();
        assert_eq!(names(&data.join(RECOVERY)).len(), 2);
    }

    #[test]
    fn damaged_unsaved_work_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = dir.path().join(RECOVERY);
        fs::create_dir(&recovery).unwrap();
        fs::write(recovery.join("1-1.unsaved"), b"{\"format\":\"clip").unwrap();
        fs::write(recovery.join("note.txt"), b"mine").unwrap();
        let store = FileProjectStore::new(dir.path().to_path_buf());
        assert!(store.found().is_empty());
        assert!(names(&recovery).contains(&"1-1.unsaved".to_owned()));
        assert!(names(&recovery).contains(&"note.txt".to_owned()));
    }
}
