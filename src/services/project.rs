//! Projects on disk: opening and saving them, the recent ones, and what is
//! kept of unsaved work in case Cliptera ends without closing. All of it is
//! read and written in the background.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use super::background::{Background, ServiceEvent};
use crate::domain::editor::Id;
use crate::domain::project::{Project, ProjectError};

/// Unsaved work is written this long after it changed, and as often while
/// it goes on changing.
const KEEP_AFTER: Duration = Duration::from_millis(1500);

/// A project as it was read, its media where it was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub project: Project,
    /// Files that aren't as large as when it was saved: they are read again.
    pub changed: Vec<Id>,
}

/// Unsaved work of a Cliptera that ended without closing.
#[derive(Debug, Clone, PartialEq)]
pub struct Recovery {
    /// What it is kept under.
    pub id: String,
    /// The project's file, if it ever had one.
    pub path: Option<PathBuf>,
    pub saved_at: SystemTime,
    pub opened: Opened,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectEvent {
    Opened {
        task: u64,
        path: PathBuf,
        result: Result<Box<Opened>, ProjectError>,
    },
    Saved {
        task: u64,
        path: PathBuf,
        result: Result<(), String>,
    },
    /// The projects opened and saved last, the newest first.
    Recent(Vec<PathBuf>),
    /// Unsaved work found, the newest first.
    Found(Vec<Recovery>),
    /// Unsaved work can't be kept: why.
    NotKept(String),
}

/// Where projects are. Every call may block.
pub trait ProjectStore: Send + Sync {
    fn open(&self, path: &Path) -> Result<Opened, ProjectError>;
    /// Replaces the file at once, or leaves it as it was.
    fn save(&self, path: &Path, project: &Project) -> io::Result<()>;

    fn recent(&self) -> Vec<PathBuf>;
    /// Puts `path` first; the list as it is then.
    fn remember(&self, path: &Path) -> Vec<PathBuf>;
    /// Takes `path`, or all of them, off the list.
    fn forget(&self, path: Option<&Path>) -> Vec<PathBuf>;

    /// Keeps unsaved work, in place of what this session kept before.
    fn keep(&self, project: &Project, path: Option<&Path>) -> io::Result<()>;
    /// Removes what this session kept.
    fn unkeep(&self);
    /// What sessions that ended without closing kept. It is this session's
    /// from now on, until it ends.
    fn found(&self) -> Vec<Recovery>;
    /// Removes something found.
    fn settle(&self, id: &str);
}

/// What is to be kept of the unsaved work, newest only.
#[derive(Default)]
struct Keeping {
    waiting: Option<(u64, Project, Option<PathBuf>)>,
    /// Counts what is asked for: an older one never undoes a newer one.
    asked: u64,
    done: u64,
    /// A task is writing, or about to.
    running: bool,
    /// Said once that it can't be written.
    failed: bool,
}

pub struct ProjectService {
    store: Arc<dyn ProjectStore>,
    background: Background,
    next: u64,
    keeping: Arc<Mutex<Keeping>>,
    /// Held while unsaved work is written or removed.
    disk: Arc<Mutex<()>>,
    keep_after: Duration,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ProjectService {
    pub fn new(store: Arc<dyn ProjectStore>, background: Background) -> Self {
        Self {
            store,
            background,
            next: 0,
            keeping: Arc::default(),
            disk: Arc::default(),
            keep_after: KEEP_AFTER,
        }
    }

    /// For tests, which don't wait as long.
    pub fn keeping_after(mut self, wait: Duration) -> Self {
        self.keep_after = wait;
        self
    }

    /// Reports the recent projects, and unsaved work that was left behind.
    pub fn look(&self) {
        self.run(|store| Some(ProjectEvent::Recent(store.recent())));
        self.run(|store| {
            let found = store.found();
            (!found.is_empty()).then_some(ProjectEvent::Found(found))
        });
    }

    pub fn open(&mut self, path: PathBuf) -> u64 {
        self.next += 1;
        let task = self.next;
        self.run(move |store| {
            let result = store.open(&path).map(Box::new);
            Some(ProjectEvent::Opened { task, path, result })
        });
        task
    }

    pub fn save(&mut self, path: PathBuf, project: Project) -> u64 {
        self.next += 1;
        let task = self.next;
        self.run(move |store| {
            let result = store.save(&path, &project).map_err(|e| e.to_string());
            // Before it is said to be saved: Cliptera may close on that.
            if result.is_ok() {
                store.remember(&path);
            }
            Some(ProjectEvent::Saved { task, path, result })
        });
        task
    }

    pub fn remember(&self, path: PathBuf) {
        self.run(move |store| Some(ProjectEvent::Recent(store.remember(&path))));
    }

    pub fn forget(&self, path: Option<PathBuf>) {
        self.run(move |store| Some(ProjectEvent::Recent(store.forget(path.as_deref()))));
    }

    pub fn settle(&self, id: String) {
        self.run(move |store| {
            store.settle(&id);
            None
        });
    }

    fn run(&self, work: impl FnOnce(&dyn ProjectStore) -> Option<ProjectEvent> + Send + 'static) {
        let (store, sink) = (self.store.clone(), self.background.sink());
        self.background.spawn(async move {
            let done = tokio::task::spawn_blocking(move || work(&*store)).await;
            if let Ok(Some(event)) = done {
                sink.send(ServiceEvent::Project(Box::new(event)));
            }
        });
    }

    /// Keeps `project`, not saved to `path` yet, in a moment.
    pub fn keep(&self, project: Project, path: Option<PathBuf>) {
        {
            let mut keeping = lock(&self.keeping);
            // Closed: what is kept then stays as it is.
            if keeping.done == u64::MAX {
                return;
            }
            keeping.asked += 1;
            keeping.waiting = Some((keeping.asked, project, path));
            if std::mem::replace(&mut keeping.running, true) {
                return;
            }
        }
        let (store, sink) = (self.store.clone(), self.background.sink());
        let (keeping, disk, wait) = (self.keeping.clone(), self.disk.clone(), self.keep_after);
        let again = self.keeping.clone();
        self.background.spawn(async move {
            loop {
                tokio::time::sleep(wait).await;
                let (store, keeping, disk) = (store.clone(), keeping.clone(), disk.clone());
                let written = tokio::task::spawn_blocking(move || {
                    let _turn = lock(&disk);
                    let next = {
                        let mut keeping = lock(&keeping);
                        let next = keeping.waiting.take();
                        // Under the same lock: what comes next starts anew.
                        keeping.running = next.is_some();
                        next
                    };
                    let (number, project, path) = next?;
                    let result = store.keep(&project, path.as_deref());
                    let mut keeping = lock(&keeping);
                    keeping.done = keeping.done.max(number);
                    Some(match result {
                        Ok(()) => {
                            keeping.failed = false;
                            None
                        }
                        Err(error) => {
                            tracing::warn!("Unsaved work can't be kept: {error}");
                            (!std::mem::replace(&mut keeping.failed, true))
                                .then(|| error.to_string())
                        }
                    })
                });
                match written.await {
                    Ok(Some(None)) => {}
                    Ok(Some(Some(error))) => {
                        sink.send(ServiceEvent::Project(Box::new(ProjectEvent::NotKept(
                            error,
                        ))));
                    }
                    Ok(None) => return,
                    // It ended early. What changes next is kept again.
                    Err(_) => {
                        lock(&again).running = false;
                        return;
                    }
                }
            }
        });
    }

    /// Keeps `project`, which was found as `id`, as this session's own; only
    /// then what was found goes.
    pub fn take_over(&self, id: String, project: Project, path: Option<PathBuf>) {
        let number = {
            let mut keeping = lock(&self.keeping);
            keeping.asked += 1;
            keeping.asked
        };
        let (keeping, disk) = (self.keeping.clone(), self.disk.clone());
        self.run(move |store| {
            let _turn = lock(&disk);
            // Kept again or saved since: there is nothing left to keep.
            if lock(&keeping).done < number {
                if let Err(error) = store.keep(&project, path.as_deref()) {
                    tracing::warn!("Unsaved work can't be kept: {error}");
                    return None;
                }
                lock(&keeping).done = number;
            }
            store.settle(&id);
            None
        });
    }

    /// Nothing is unsaved any more: removes what was kept.
    pub fn unkeep(&self) {
        let number = {
            let mut keeping = lock(&self.keeping);
            keeping.asked += 1;
            keeping.waiting = None;
            keeping.asked
        };
        let (keeping, disk) = (self.keeping.clone(), self.disk.clone());
        self.run(move |store| {
            let _turn = lock(&disk);
            // Something newer may have been kept meanwhile.
            if lock(&keeping).done < number {
                store.unkeep();
            }
            None
        });
    }

    /// Cliptera closes: keeps `unsaved` work now, or removes what was kept.
    pub fn finish(&self, unsaved: Option<(Project, Option<PathBuf>)>) {
        let _turn = lock(&self.disk);
        {
            let mut keeping = lock(&self.keeping);
            keeping.waiting = None;
            keeping.done = u64::MAX;
        }
        match unsaved {
            Some((project, path)) => match self.store.keep(&project, path.as_deref()) {
                Ok(()) => tracing::info!("Unsaved work is kept for the next start"),
                Err(error) => tracing::error!("Unsaved work could not be kept: {error}"),
            },
            None => self.store.unkeep(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::editor::Aspect;
    use crate::infrastructure::projects::FileProjectStore;

    const SOON: Duration = Duration::from_millis(60);

    fn project(aspect: Aspect) -> Project {
        let mut project = Project::default();
        project.edit.timeline.aspect = aspect;
        project
    }

    struct Bench {
        dir: tempfile::TempDir,
        service: ProjectService,
        runtime: tokio::runtime::Runtime,
    }

    fn bench() -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (background, _events) = Background::new(runtime.handle().clone());
        let store = Arc::new(FileProjectStore::new(dir.path().to_path_buf()));
        let service = ProjectService::new(store, background).keeping_after(SOON);
        Bench {
            dir,
            service,
            runtime,
        }
    }

    impl Bench {
        /// What another Cliptera finds once this one is gone.
        fn left(self) -> Vec<Aspect> {
            let Self {
                dir,
                service,
                runtime,
            } = self;
            drop(service);
            drop(runtime);
            let next = FileProjectStore::new(dir.path().to_path_buf());
            let found = next.found();
            let edits = found.iter().map(|f| &f.opened.project.edit);
            edits.map(|edit| edit.timeline.aspect).collect()
        }

        fn rest(&self) {
            std::thread::sleep(SOON * 5);
        }
    }

    #[test]
    fn of_many_changes_the_last_one_is_kept() {
        let bench = bench();
        for aspect in Aspect::ALL {
            bench.service.keep(project(aspect), None);
        }
        bench.rest();
        assert_eq!(bench.left(), [*Aspect::ALL.last().unwrap()]);
    }

    #[test]
    fn what_was_saved_meanwhile_is_not_kept_again() {
        let bench = bench();
        bench.service.keep(project(Aspect::Square), None);
        // Saved before it was its turn.
        bench.service.unkeep();
        bench.rest();
        assert_eq!(bench.left(), []);
    }

    #[test]
    fn closing_keeps_the_newest_at_once_and_nothing_after_it() {
        let bench = bench();
        bench.service.keep(project(Aspect::Square), None);
        let last = Some((project(Aspect::Tall), None));
        bench.service.finish(last);
        // A task that comes late changes nothing.
        bench.service.keep(project(Aspect::Wide), None);
        bench.rest();
        assert_eq!(bench.left(), [Aspect::Tall]);
    }

    #[test]
    fn closing_with_everything_saved_leaves_nothing() {
        let bench = bench();
        bench.service.keep(project(Aspect::Square), None);
        bench.rest();
        bench.service.finish(None);
        assert_eq!(bench.left(), []);
    }
}
