//! Updates of Cliptera itself: looking for a newer release and fetching
//! its installer, in the background. Which release is newer is decided by
//! [`crate::domain::update`]; installing happens after the window closes
//! (see [`PendingInstall`]).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::task::AbortHandle;

use super::background::{Background, BoxFuture, EventSink, ServiceEvent};
use crate::domain::update::{Installer, Published};

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateEvent {
    /// The releases published, or why they couldn't be read.
    Listed(Result<Vec<Published>, String>),
    /// How much of the installer has arrived, when the size is known.
    Progress(Option<f32>),
    /// Where the downloaded and checked installer is.
    Downloaded(Result<PathBuf, String>),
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
    /// The releases published, as the project's release page lists them.
    fn releases(&self) -> BoxFuture<Result<Vec<Published>, String>>;
    /// Downloads `installer` and checks it against its checksum.
    fn download(
        &self,
        installer: Installer,
        report: UpdateReporter,
    ) -> BoxFuture<Result<PathBuf, String>>;
}

/// An update to install once Cliptera has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub installer: PathBuf,
    /// Start the new Cliptera afterwards: asked for with Restart to update,
    /// not when Cliptera was simply closed.
    pub restart: bool,
}

/// The installer to run once Cliptera has closed. The controller sets it;
/// `main` takes it after the window is gone.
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
    installs_itself: bool,
}

impl UpdateService {
    pub fn new(updater: Arc<dyn Updater>, background: Background, pending: PendingInstall) -> Self {
        Self {
            updater,
            background,
            pending,
            running: None,
            // Only the Windows installer replaces Cliptera from inside the
            // app; elsewhere an update opens its release page.
            installs_itself: cfg!(windows),
        }
    }

    /// Whether updates are downloaded and installed from inside the app.
    pub fn installs_itself(&self) -> bool {
        self.installs_itself
    }

    /// Lets a test install updates on any system.
    pub fn installing_itself(mut self, on: bool) -> Self {
        self.installs_itself = on;
        self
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
    }

    #[test]
    fn checks_and_downloads_report_back() {
        let (_runtime, background, events) = background();
        let mut service =
            UpdateService::new(Arc::new(Fixed), background, PendingInstall::default());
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
    }

    #[test]
    fn the_pending_installer_is_taken_once() {
        let pending = PendingInstall::default();
        let update = Pending {
            installer: "setup.exe".into(),
            restart: false,
        };
        pending.clone().set(Some(update.clone()));
        assert_eq!(pending.take(), Some(update));
        assert_eq!(pending.take(), None);
    }
}
