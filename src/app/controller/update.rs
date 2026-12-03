//! Updates of Cliptera itself: look for a newer release, fetch the file that
//! installs it, and install it. The Windows installer runs once Cliptera
//! closes; a Linux package is installed before Cliptera restarts into it.

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::domain::update::{self, Package, UpdateStatus};
use crate::services::update::{Pending, UpdateEvent, UpdateService};

/// The Cliptera that is running.
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

impl AppController {
    /// Lets Cliptera look for and install newer versions of itself.
    pub fn set_updates(&mut self, updates: UpdateService) {
        self.updates = Some(updates);
    }

    /// Which file of a release installs an update from inside the app, or
    /// `None` where an update is fetched from its release page.
    pub fn update_package(&self) -> Option<Package> {
        self.updates.as_ref().and_then(UpdateService::package)
    }

    /// Whether an update is installed from inside the app, rather than
    /// fetched from its release page.
    pub fn updates_install_themselves(&self) -> bool {
        self.update_package().is_some()
    }

    pub(super) fn check_for_updates(&mut self, automatic: bool) -> Update {
        let busy = matches!(
            self.state.app_update,
            UpdateStatus::Checking
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Ready { .. }
                | UpdateStatus::Installing { .. }
                | UpdateStatus::Installed { .. }
        );
        if self.updates.is_none() || busy {
            return Update::Nothing;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let kept = &self.state.settings.updates;
        if automatic && !update::check_due(kept.automatic, kept.last_check, now) {
            return Update::Nothing;
        }
        if let Some(updates) = &mut self.updates {
            updates.check();
        }
        self.update_quietly = automatic;
        self.state.app_update = UpdateStatus::Checking;
        self.update_settings(|s| s.updates.last_check = Some(now));
        Update::AppUpdate
    }

    pub(super) fn on_update_event(&mut self, event: UpdateEvent) -> Update {
        match event {
            UpdateEvent::Listed(listed) => {
                if self.state.app_update != UpdateStatus::Checking {
                    return Update::Nothing;
                }
                self.state.app_update = match listed {
                    Ok(published) => {
                        match update::newest(VERSION, &published, self.update_package()) {
                            Some(release) => {
                                tracing::info!("Cliptera {} is available", release.version);
                                self.state.update_dismissed = false;
                                UpdateStatus::Available(release)
                            }
                            None => UpdateStatus::UpToDate,
                        }
                    }
                    // Offline at start is no news; asked for, it is.
                    Err(error) if self.update_quietly => {
                        tracing::info!("Couldn't look for updates: {error}");
                        UpdateStatus::Idle
                    }
                    Err(error) => {
                        tracing::warn!("Couldn't look for updates: {error}");
                        UpdateStatus::Failed(error)
                    }
                };
            }
            UpdateEvent::Progress(progress) => match &mut self.state.app_update {
                UpdateStatus::Downloading { fraction, .. } => *fraction = progress,
                _ => return Update::Nothing,
            },
            UpdateEvent::Downloaded(downloaded) => {
                let UpdateStatus::Downloading { release, .. } = &self.state.app_update else {
                    return Update::Nothing;
                };
                let release = release.clone();
                let windows = self.update_package() == Some(Package::WindowsSetup);
                self.state.app_update = match downloaded {
                    Ok(installer) => {
                        if windows {
                            tracing::info!(
                                "Cliptera {} installs when Cliptera closes",
                                release.version
                            );
                            // However Cliptera closes from now on.
                            if let Some(updates) = &self.updates {
                                updates.pending().set(Some(Pending::Installer {
                                    installer: installer.clone(),
                                    restart: false,
                                }));
                            }
                        } else {
                            // Installed by Restart to update, which may ask
                            // for the password: never as a surprise.
                            tracing::info!("Cliptera {} is ready to install", release.version);
                        }
                        UpdateStatus::Ready { release, installer }
                    }
                    Err(error) => {
                        tracing::warn!("The update couldn't be downloaded: {error}");
                        self.state.update_dismissed = false;
                        UpdateStatus::Failed(error)
                    }
                };
            }
            UpdateEvent::Installed(installed) => {
                let UpdateStatus::Installing { release, installer } = &self.state.app_update else {
                    return Update::Nothing;
                };
                let (release, installer) = (release.clone(), installer.clone());
                match installed {
                    Ok(program) => {
                        tracing::info!(
                            "Cliptera {} is installed; restarting into it",
                            release.version
                        );
                        if let Some(updates) = &self.updates {
                            updates.pending().set(Some(Pending::Restart {
                                program: program.clone(),
                            }));
                        }
                        self.state.app_update = UpdateStatus::Installed { release, program };
                        return Update::RestartForUpdate;
                    }
                    Err(error) => {
                        // Still downloaded: Restart to update tries again.
                        self.state.app_update = UpdateStatus::Ready {
                            release: release.clone(),
                            installer,
                        };
                        self.state.update_dismissed = false;
                        self.problem(
                            &format!(
                                "Cliptera {} wasn't installed",
                                crate::domain::feedback::version_label(&release.version)
                            ),
                            &error,
                        );
                    }
                }
            }
        }
        Update::AppUpdate
    }

    pub(super) fn install_update(&mut self) -> Update {
        let UpdateStatus::Available(release) = &self.state.app_update else {
            return Update::Nothing;
        };
        let release = release.clone();
        match (&mut self.updates, release.installer.clone()) {
            (Some(updates), Some(installer)) if updates.installs_itself() => {
                tracing::info!("Downloading Cliptera {}", release.version);
                updates.download(installer);
                self.state.app_update = UpdateStatus::Downloading {
                    release,
                    fraction: None,
                };
                Update::AppUpdate
            }
            _ => {
                self.desktop.open_link(&release.page);
                Update::Nothing
            }
        }
    }

    /// Restarts into the downloaded update. The Windows installer runs
    /// once the window has closed; a Linux package is installed first, and
    /// once it is, [`Update::RestartForUpdate`] has the window closed.
    /// Either way `main` starts what [`Pending`] says after the window is
    /// gone.
    pub(super) fn restart_to_update(&mut self) -> Update {
        let before_restart = self
            .update_package()
            .is_some_and(Package::installs_before_restart);
        let Some(updates) = &mut self.updates else {
            return Update::Nothing;
        };
        match &self.state.app_update {
            UpdateStatus::Ready { release, installer } if before_restart => {
                tracing::info!("Installing Cliptera {}", release.version);
                updates.install(installer.clone());
                self.state.app_update = UpdateStatus::Installing {
                    release: release.clone(),
                    installer: installer.clone(),
                };
            }
            UpdateStatus::Ready { installer, .. } => {
                updates.pending().set(Some(Pending::Installer {
                    installer: installer.clone(),
                    restart: true,
                }));
            }
            UpdateStatus::Installed { program, .. } => {
                updates.pending().set(Some(Pending::Restart {
                    program: program.clone(),
                }));
            }
            _ => return Update::Nothing,
        }
        Update::AppUpdate
    }

    /// The window stays open after all, so Cliptera doesn't restart. The
    /// Windows installer still runs when it closes; a new Cliptera installed
    /// already starts the next time.
    pub(super) fn stay_without_restarting(&mut self) {
        let Some(updates) = &self.updates else {
            return;
        };
        match updates.pending().get() {
            Some(Pending::Installer {
                installer,
                restart: true,
            }) => updates.pending().set(Some(Pending::Installer {
                installer,
                restart: false,
            })),
            Some(Pending::Restart { .. }) => updates.pending().set(None),
            _ => {}
        }
    }

    pub(super) fn show_release_notes(&mut self) -> Update {
        if let Some(release) = self.state.app_update.release() {
            self.desktop.open_link(&release.page);
        }
        Update::Nothing
    }

    pub(super) fn set_automatic_updates(&mut self, on: bool) -> Update {
        match self.update_settings(|s| s.updates.automatic = on) {
            Update::Nothing => Update::Nothing,
            _ => Update::AppUpdate,
        }
    }

    /// Whether something is to happen once the window has closed: an
    /// installer to run, or a new Cliptera to start.
    pub fn update_pending(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(|updates| updates.pending().get().is_some())
    }
}
