//! Updates of Cliptera itself: look for a newer release, fetch its
//! installer, and have it installed once Cliptera closes.

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::domain::update::{self, UpdateStatus};
use crate::services::update::{Pending, UpdateEvent, UpdateService};

/// The Cliptera that is running.
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

impl AppController {
    /// Lets Cliptera look for and install newer versions of itself.
    pub fn set_updates(&mut self, updates: UpdateService) {
        self.updates = Some(updates);
    }

    /// Whether an update is installed from inside the app, rather than
    /// fetched from its release page.
    pub fn updates_install_themselves(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(UpdateService::installs_itself)
    }

    pub(super) fn check_for_updates(&mut self, automatic: bool) -> Update {
        let busy = matches!(
            self.state.app_update,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Ready { .. }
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
                        match update::newest(VERSION, &published, self.updates_install_themselves())
                        {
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
                self.state.app_update = match downloaded {
                    Ok(installer) => {
                        tracing::info!(
                            "Cliptera {} installs when Cliptera closes",
                            release.version
                        );
                        // However Cliptera closes from now on.
                        if let Some(updates) = &self.updates {
                            updates.pending().set(Some(Pending {
                                installer: installer.clone(),
                                restart: false,
                            }));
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

    /// Makes sure `main` starts the installer once the window has closed;
    /// the bridge then closes the window the usual way.
    pub(super) fn restart_to_update(&mut self) -> Update {
        let UpdateStatus::Ready { installer, .. } = &self.state.app_update else {
            return Update::Nothing;
        };
        if let Some(updates) = &self.updates {
            updates.pending().set(Some(Pending {
                installer: installer.clone(),
                restart: true,
            }));
        }
        Update::AppUpdate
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

    /// Whether Cliptera will be updated when it closes.
    pub fn update_pending(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(|updates| updates.pending().get().is_some())
    }
}
