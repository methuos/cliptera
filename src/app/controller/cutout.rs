//! Vertical's webcams, and Edit's parts of the video, without their background:
//! setting it up the first time it is asked for, and what they look like
//! meanwhile.

use super::*;
use crate::domain::StudioCrop;
use crate::services::cutout::{CutoutEvent, CutoutService, Picture};

const SETTING_UP: &str = "Downloading background removal (100 MB)";

impl AppController {
    pub fn set_cutout(&mut self, cutout: CutoutService) {
        self.state.cutout.ready = cutout.ready();
        self.cutout = Some(cutout);
    }

    pub(super) fn set_cut_out(&mut self, cam: usize, on: bool) -> Update {
        if self.cutout.is_none() || (on && !self.start_cutout()) {
            return Update::Nothing;
        }
        let update = self.update_settings(|s| {
            s.studio_layout.set_cut_out(cam, on);
        });
        self.settle_cutout();
        update
    }

    /// Sets it up, unless it is. Whether it can be.
    pub(super) fn start_cutout(&mut self) -> bool {
        let Some(cutout) = &mut self.cutout else {
            return false;
        };
        self.state.cutout.ready = cutout.ready();
        if !self.state.cutout.ready && !cutout.setting_up() {
            cutout.set_up();
            self.state.cutout.setup = Some(SETTING_UP.into());
        }
        true
    }

    /// Whether anything is shown without its background, on either page.
    fn cuts_out(&self) -> bool {
        self.state.settings.studio_layout.cuts_out() || self.state.edit.project.cuts_out()
    }

    /// Nothing is kept or downloaded while everything shows its background.
    pub(super) fn settle_cutout(&mut self) {
        if self.cuts_out() {
            return;
        }
        if let Some(cutout) = &mut self.cutout {
            cutout.cancel_setup();
            cutout.rest();
        }
        self.state.cutout.setup = None;
        if !self.state.cutout.stills.is_empty() {
            self.state.cutout.stills.clear();
            self.state.cutout.stills_count += 1;
        }
    }

    /// Whether the people in the webcams can be looked for now, to show them
    /// without their background.
    pub fn can_look_at_people(&self) -> bool {
        self.state.cutout.ready
            && !self.people_in().is_empty()
            && self.cutout.as_ref().is_some_and(|c| !c.looking())
    }

    /// The parts of the picture shown without their background on this page.
    pub fn people_in(&self) -> Vec<StudioCrop> {
        match self.state.mode {
            AppMode::Studio => {
                let cams = self.state.settings.studio_layout.cams.iter();
                cams.filter(|cam| cam.cut_out).map(|cam| cam.crop).collect()
            }
            // Nothing is on top of the hook.
            AppMode::Edit if self.state.edit.hook_playing.is_none() => {
                let project = &self.state.edit.project;
                let last = project.timeline.length() - 0.02;
                project.cut_out_at(self.state.edit.position.min(last))
            }
            _ => Vec::new(),
        }
    }

    /// Shown again on the page that is open.
    fn cutout_changed(&self) -> Update {
        match self.state.mode {
            AppMode::Edit => Update::EditPosition,
            _ => Update::Playback,
        }
    }

    pub(super) fn look_at_people(&mut self, picture: Picture) -> Update {
        if self.can_look_at_people() {
            let crops = self.people_in();
            if let Some(cutout) = &mut self.cutout {
                cutout.look(picture, crops);
            }
        }
        Update::Nothing
    }

    pub(super) fn on_cutout_event(&mut self, event: CutoutEvent) -> Update {
        let Some(cutout) = &mut self.cutout else {
            return Update::Nothing;
        };
        match event {
            CutoutEvent::Progress { text, fraction } => {
                if !cutout.setting_up() {
                    return Update::Nothing;
                }
                self.state.cutout.setup = Some(match fraction {
                    Some(share) => format!("{text} — {:.0}%", share * 100.0),
                    None => text,
                });
                self.cutout_changed()
            }
            CutoutEvent::SetUp(result) => {
                if !cutout.finish_setup() {
                    return Update::Nothing;
                }
                self.state.cutout.setup = None;
                match result {
                    Ok(()) => {
                        tracing::info!("Background removal is set up");
                        self.state.cutout.ready = true;
                        self.cutout_changed()
                    }
                    Err(reason) => {
                        self.problem("Background removal couldn't be set up", &reason);
                        self.update_settings(|s| {
                            for cam in 0..s.studio_layout.cams.len() {
                                s.studio_layout.set_cut_out(cam, false);
                            }
                        });
                        for layer in &mut self.state.edit.project.timeline.layers {
                            if let Some(part) = &mut layer.part {
                                part.cut_out = false;
                            }
                        }
                        self.state.edit.revision += 1;
                        self.settle_cutout();
                        Update::Settings
                    }
                }
            }
            CutoutEvent::Stills(result) => {
                cutout.finish_look();
                // Switched off meanwhile.
                if !self.cuts_out() {
                    if let Some(cutout) = &mut self.cutout {
                        cutout.rest();
                    }
                    return Update::Nothing;
                }
                match result {
                    Ok(stills) => {
                        self.state.cutout.stills = stills;
                        self.state.cutout.stills_count += 1;
                        self.cutout_changed()
                    }
                    Err(reason) => {
                        tracing::warn!("Could not look for people: {reason}");
                        Update::Nothing
                    }
                }
            }
        }
    }
}
