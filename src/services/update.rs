//! Updates of Cliptera itself: looking for a newer release, fetching the
//! file that installs it and, on Linux, installing it, in the background.
//! Which release is newer is decided by [`crate::domain::update`]. The
//! Windows installer runs after the window closes, and Cliptera restarts
//! after it (see [`PendingInstall`]).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use crate::domain::update::{Installer, Package, Published};

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateEvent {
    /// The releases published, or why they couldn't be read.
    Listed(Result<Vec<Published>, String>),
    /// How much of the installer has arrived, when the size is known.
    Progress(Option<f32>),
    /// Where the downloaded and checked installer is.
    Downloaded(Result<PathBuf, String>),
    /// The update is installed, with the program that starts it; or why it
    /// isn't.
    Installed(Result<PathBuf, String>),
}

/// Reports a download's progress.
#[derive(Clone)]
pub struct UpdateReporter(EventSink);

impl UpdateReporter {
    pub fn progress(&self, fraction: Option<f32>) {
        self.0
            .send(ServiceEvent::Update(UpdateEvent::Progress(fraction)));
    }
}

pub trait Updater: Send + Sync {
    /// Which file of a release updates this Cliptera from inside the app;
    /// `None` where an update is fetched from its release page instead.
    fn package(&self) -> Option<Package>;
    /// The releases published, as the project's release page lists them.
    fn releases(&self) -> BoxFuture<Result<Vec<Published>, String>>;
    /// Downloads `installer` and checks it against its checksum.
    fn download(
        &self,
        installer: Installer,
        report: UpdateReporter,
    ) -> BoxFuture<Result<PathBuf, String>>;
    /// Installs a downloaded Linux package while Cliptera is open, and
    /// answers with the program to start afterwards. (The Windows installer
    /// runs once Cliptera has closed: see [`Pending::Installer`].)
    fn install(&self, file: PathBuf) -> BoxFuture<Result<PathBuf, String>>;
}

/// What `main` does once the window has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// Runs the downloaded Windows installer. With `restart` (Restart to
    /// update, not a plain close) it starts the new Cliptera afterwards.
    Installer { installer: PathBuf, restart: bool },
    /// Starts `program`: the new Cliptera, installed already.
    Restart { program: PathBuf },
}

/// What to do once Cliptera has closed. The controller sets it; `main`
/// takes it after the window is gone.
#[derive(Debug, Clone, Default)]
pub struct PendingInstall(Arc<Mutex<Option<Pending>>>);

impl PendingInstall {
    pub fn set(&self, pending: Option<Pending>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = pending;
    }

    pub fn get(&self) -> Option<Pending> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn take(&self) -> Option<Pending> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

pub struct UpdateService {
    updater: Arc<dyn Updater>,
    background: Background,
    pending: PendingInstall,
    running: Option<AbortHandle>,
    package: Option<Package>,
}

impl UpdateService {
    pub fn new(updater: Arc<dyn Updater>, background: Background, pending: PendingInstall) -> Self {
        let package = updater.package();
        Self {
            updater,
            background,
            pending,
            running: None,
            package,
        }
    }

    /// Which file of a release installs an update here, if Cliptera
    /// installs updates itself.
    pub fn package(&self) -> Option<Package> {
        self.package
    }

    /// Whether updates are downloaded and installed from inside the app.
    pub fn installs_itself(&self) -> bool {
        self.package.is_some()
    }

    /// Asks for the published releases: answers with [`UpdateEvent::Listed`].
    pub fn check(&mut self) {
        let sink = self.background.sink();
        let task = self.updater.releases();
        self.start(async move {
            sink.send(ServiceEvent::Update(UpdateEvent::Listed(task.await)));
        });
    }

    /// Fetches `installer`: progress, then [`UpdateEvent::Downloaded`].
    pub fn download(&mut self, installer: Installer) {
        let sink = self.background.sink();
        let task = self
            .updater
            .download(installer, UpdateReporter(sink.clone()));
        self.start(async move {
            sink.send(ServiceEvent::Update(UpdateEvent::Downloaded(task.await)));
        });
    }

    /// Installs the downloaded Linux package `file`: answers with
    /// [`UpdateEvent::Installed`].
    pub fn install(&mut self, file: PathBuf) {
        let sink = self.background.sink();
        let task = self.updater.install(file);
        self.start(async move {
            sink.send(ServiceEvent::Update(UpdateEvent::Installed(task.await)));
        });
    }

    pub fn pending(&self) -> &PendingInstall {
        &self.pending
    }

    fn start(&mut self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
        self.running = Some(self.background.spawn(task));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::services::background::tests::background;

    struct Fixed;

    impl Updater for Fixed {
        fn package(&self) -> Option<Package> {
            Some(Package::Archive)
        }
        fn releases(&self) -> BoxFuture<Result<Vec<Published>, String>> {
            Box::pin(async { Err("offline".to_owned()) })
        }
        fn download(
            &self,
            _installer: Installer,
            report: UpdateReporter,
        ) -> BoxFuture<Result<PathBuf, String>> {
            Box::pin(async move {
                report.progress(Some(0.5));
                Ok(PathBuf::from("setup.exe"))
            })
        }
        fn install(&self, file: PathBuf) -> BoxFuture<Result<PathBuf, String>> {
            Box::pin(async move { Ok(file.with_file_name("cliptera")) })
        }
    }

    #[test]
    fn checks_and_downloads_report_back() {
        let (_runtime, background, events) = background();
        let mut service =
            UpdateService::new(Arc::new(Fixed), background, PendingInstall::default());
        assert_eq!(service.package(), Some(Package::Archive));
        assert!(service.installs_itself());
        let next = || events.recv_timeout(Duration::from_secs(5));
        service.check();
        assert_eq!(
            next(),
            Some(ServiceEvent::Update(UpdateEvent::Listed(Err(
                "offline".into()
            ))))
        );
        service.download(Installer {
            name: "setup.exe".into(),
            url: String::new(),
            sha256: String::new(),
        });
        assert_eq!(
            next(),
            Some(ServiceEvent::Update(UpdateEvent::Progress(Some(0.5))))
        );
        assert_eq!(
            next(),
            Some(ServiceEvent::Update(UpdateEvent::Downloaded(Ok(
                "setup.exe".into()
            ))))
        );
        service.install("updates/cliptera.tar.gz".into());
        assert_eq!(
            next(),
            Some(ServiceEvent::Update(UpdateEvent::Installed(Ok(
                "updates/cliptera".into()
            ))))
        );
    }

    #[test]
    fn the_pending_installer_is_taken_once() {
        let pending = PendingInstall::default();
        let update = Pending::Installer {
            installer: "setup.exe".into(),
            restart: false,
        };
        pending.clone().set(Some(update.clone()));
        assert_eq!(pending.take(), Some(update));
        assert_eq!(pending.take(), None);
    }
}
