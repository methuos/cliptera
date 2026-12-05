//! 9:16: its callbacks, and the boxes the window shows.
//!
//! The page asks what is under the pointer and where a dragged box goes;
//! the layout answers, so webcams keep their shape and edges snap the same
//! way the controller places them.

use super::*;
use crate::domain::studio::MAX_CAMS;
use crate::domain::{Arrangement, Handle, Place, StudioBox, StudioCrop, StudioLayout};
use crate::ui::generated::{StudioCamView, StudioDragView, StudioHitView, StudioRectView};

/// A box of the frame as the window numbers it: -1 the gameplay, else a
/// webcam.
fn studio_box(which: i32) -> Option<StudioBox> {
    match which {
        -1 => Some(StudioBox::Gameplay),
        cam if cam >= 0 => Some(StudioBox::Cam(cam as usize)),
        _ => None,
    }
}

fn box_number(which: StudioBox) -> i32 {
    match which {
        StudioBox::Gameplay => -1,
        StudioBox::Cam(cam) => cam as i32,
    }
}

/// 0 the whole box, 1 to 4 its top left, top right, bottom left and bottom
/// right corner.
fn handle(number: i32) -> Handle {
    match number {
        1 => Handle::TopLeft,
        2 => Handle::TopRight,
        3 => Handle::BottomLeft,
        4 => Handle::BottomRight,
        _ => Handle::Move,
    }
}

fn handle_number(handle: Handle) -> i32 {
    match handle {
        Handle::Move => 0,
        Handle::TopLeft => 1,
        Handle::TopRight => 2,
        Handle::BottomLeft => 3,
        Handle::BottomRight => 4,
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> StudioRectView {
    StudioRectView {
        x,
        y,
        width,
        height,
    }
}

fn place_view(place: Place) -> StudioRectView {
    rect(place.x, place.y, place.width, place.height)
}

fn crop_view(crop: StudioCrop) -> StudioRectView {
    rect(crop.x, crop.y, crop.width, crop.height)
}

fn place(view: &StudioRectView) -> Place {
    Place::new(view.x, view.y, view.width, view.height)
}

fn crop(view: &StudioRectView) -> StudioCrop {
    StudioCrop::new(view.x, view.y, view.width, view.height)
}

pub(super) fn cams(layout: &StudioLayout) -> Vec<StudioCamView> {
    let cams = layout.cams.iter().map(|cam| StudioCamView {
        crop: crop_view(cam.crop),
        place: place_view(cam.place),
    });
    cams.collect()
}

const NO_HIT: StudioHitView = StudioHitView {
    which: -2,
    handle: 0,
};

impl Bridge {
    pub(super) fn connect_studio(self: &Rc<Self>, window: &AppWindow) {
        let state = window.global::<UiState>();
        state.set_studio_cams(ModelRc::from(self.studio_cams.clone()));

        let bridge = self.clone();
        state.on_set_studio_crop(move |cam, view| {
            if let Ok(cam) = usize::try_from(cam) {
                let crop = crop(&view);
                bridge.dispatch(Action::SetStudioCrop { cam, crop });
            }
        });

        let bridge = self.clone();
        state.on_place_studio_box(move |which, view| {
            if let Some(which) = studio_box(which) {
                let place = place(&view);
                bridge.dispatch(Action::PlaceStudioBox { which, place });
            }
        });

        let bridge = self.clone();
        state.on_add_studio_cam(move || {
            let before = bridge.cam_count();
            bridge.dispatch(Action::AddStudioCam);
            let after = bridge.cam_count();
            // The new one is the one worked on.
            if let (true, Some(window)) = (after > before, bridge.window.upgrade()) {
                window.global::<UiState>().set_studio_cam(after as i32 - 1);
            }
        });

        let bridge = self.clone();
        state.on_remove_studio_cam(move |cam| {
            let Ok(index) = usize::try_from(cam) else {
                return;
            };
            let before = bridge.cam_count();
            bridge.dispatch(Action::RemoveStudioCam(index));
            let after = bridge.cam_count();
            if let (true, Some(window)) = (after < before, bridge.window.upgrade()) {
                // The same one stays selected, or the one now in its place.
                let ui = window.global::<UiState>();
                let selected = ui.get_studio_cam();
                let next = if selected > cam {
                    selected - 1
                } else {
                    selected
                };
                ui.set_studio_cam(next.clamp(0, after as i32 - 1));
            }
        });

        let bridge = self.clone();
        state.on_arrange_studio(move |arrangement| {
            let arrangement = match arrangement {
                1 => Arrangement::Over,
                _ => Arrangement::Top,
            };
            bridge.dispatch(Action::ArrangeStudio(arrangement));
        });

        let bridge = self.clone();
        state.on_video_aspect_changed(move |aspect| {
            bridge.dispatch(Action::SetStudioSourceAspect(aspect));
        });

        let bridge = self.clone();
        state.on_studio_crop_hit(move |x, y, selected, reach_x, reach_y| {
            let selected = usize::try_from(selected).unwrap_or(usize::MAX);
            bridge
                .with_layout(|layout| layout.crop_hit((x, y), selected, (reach_x, reach_y)))
                .flatten()
                .map_or(NO_HIT, |(cam, handle)| StudioHitView {
                    which: cam as i32,
                    handle: handle_number(handle),
                })
        });

        state.on_studio_crop_drag(move |_cam, handle_number, from, dx, dy| {
            crop_view(crop(&from).dragged(handle(handle_number), (dx, dy)))
        });

        let bridge = self.clone();
        state.on_studio_frame_hit(move |x, y, selected, reach_x, reach_y| {
            bridge
                .with_layout(|layout| layout.hit((x, y), studio_box(selected), (reach_x, reach_y)))
                .flatten()
                .map_or(NO_HIT, |(which, handle)| StudioHitView {
                    which: box_number(which),
                    handle: handle_number(handle),
                })
        });

        let bridge = self.clone();
        state.on_studio_frame_drag(move |which, number, from, dx, dy, reach_x, reach_y| {
            let still = StudioDragView {
                place: from.clone(),
                guide_x: -1.0,
                guide_y: -1.0,
            };
            let Some(which) = studio_box(which) else {
                return still;
            };
            let dragged = bridge.with_layout(|layout| {
                layout.drag(
                    which,
                    handle(number),
                    place(&from),
                    (dx, dy),
                    (reach_x, reach_y),
                )
            });
            dragged.map_or(still, |dragged| StudioDragView {
                place: place_view(dragged.place),
                guide_x: dragged.guide_x.unwrap_or(-1.0),
                guide_y: dragged.guide_y.unwrap_or(-1.0),
            })
        });
    }

    /// Looks at the 9:16 layout, unless the controller is busy: the window
    /// may ask while a binding is evaluated.
    fn with_layout<R>(&self, look: impl FnOnce(&StudioLayout) -> R) -> Option<R> {
        let controller = self.controller.try_borrow().ok()?;
        Some(look(&controller.state().settings.studio_layout))
    }

    fn cam_count(&self) -> usize {
        self.with_layout(|layout| layout.cams.len()).unwrap_or(1)
    }

    pub(super) fn sync_studio_layout(&self, window: &AppWindow) {
        let controller = self.controller.borrow();
        let layout = &controller.state().settings.studio_layout;
        let ui = window.global::<UiState>();
        edit::update(&self.studio_cams, cams(layout));
        ui.set_studio_gameplay(place_view(layout.gameplay));
        ui.set_studio_arrangement(match layout.arrangement {
            Some(Arrangement::Top) => 0,
            Some(Arrangement::Over) => 1,
            None => -1,
        });
        ui.set_studio_can_add_cam(layout.cams.len() < MAX_CAMS);
        let last = layout.cams.len().saturating_sub(1) as i32;
        if ui.get_studio_cam() > last || ui.get_studio_cam() < 0 {
            ui.set_studio_cam(last.min(ui.get_studio_cam().max(0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_and_handles_are_numbered_both_ways() {
        for which in [StudioBox::Gameplay, StudioBox::Cam(0), StudioBox::Cam(3)] {
            assert_eq!(studio_box(box_number(which)), Some(which));
        }
        assert_eq!(studio_box(-2), None);
        for number in 0..=4 {
            assert_eq!(handle_number(handle(number)), number);
        }
        assert_eq!(handle(9), Handle::Move);
    }
}
