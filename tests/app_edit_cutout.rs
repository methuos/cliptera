//! Edit with the real model: a webcam cut out of a stream's clip loses its
//! background, is seen so while the video plays, and is saved so.
//!
//! Needs what `cutout_integration` needs, with `cutout` already set up.

#[path = "support/rig.rs"]
mod rig;

use std::time::Duration;

use cliptera::app::editor::EditAction as E;
use cliptera::app::Action;
use cliptera::domain::StudioCrop;
use cliptera::ui::EditUi;
use i_slint_backend_testing::AccessibleRole;
use rig::Rig;
use slint::{ComponentHandle, Model};

#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn a_part_in_edit_is_seen_and_saved_without_its_background() {
    let sample = std::path::PathBuf::from(std::env::var_os("CLIPTERA_CUTOUT_SAMPLE").unwrap());
    let crop = std::env::var("CLIPTERA_CUTOUT_CROP").unwrap();
    let crop: Vec<f32> = crop.split(',').map(|n| n.trim().parse().unwrap()).collect();
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    rig.resize(1280.0, 900.0);
    rig.tab("Edit");
    rig.app.dispatch(Action::Edit(E::OpenFiles(vec![sample])));
    rig.wait("the video", |s| !s.edit.project.timeline.clips.is_empty());
    rig.pump(Duration::from_millis(800));
    rig.app.dispatch(Action::Edit(E::Seek(3.0)));
    rig.pump(Duration::from_millis(500));
    rig.app.dispatch(Action::Edit(E::PickPart(false)));
    let crop = StudioCrop::new(crop[0], crop[1], crop[2], crop[3]);
    rig.app.dispatch(Action::Edit(E::CutPart(crop)));
    rig.pump(Duration::from_millis(500));

    let ui = rig.app.window().global::<EditUi>();
    let on_top = || ui.get_on_top().row_data(0).unwrap();
    assert!(on_top().part && !on_top().has_picture);
    rig.click_element(&rig.find("Remove background", AccessibleRole::Checkbox));
    rig.wait_for(Duration::from_secs(20), "the person", |_| {
        on_top().has_picture
    });
    rig.shot("cutout-edit");
    // Standing still, the video is looked at once.
    let looked = rig.app.with_state(|s| s.cutout.stills_count);
    rig.pump(Duration::from_millis(2_500));
    let again = rig.app.with_state(|s| s.cutout.stills_count);
    assert!(again <= looked + 1, "{looked} {again}");

    // While the video plays they move with it.
    rig.app.dispatch(Action::Edit(E::TogglePlay));
    rig.wait("it to play on", |s| s.cutout.stills_count >= again + 4);
    let (mut before, mut moved) = (on_top().picture, 0);
    for _ in 0..20 {
        rig.pump(Duration::from_millis(50));
        let now = on_top().picture;
        moved += u32::from(now != before);
        before = now;
    }
    assert!(moved >= 12, "{moved} of 20");
    rig.app.dispatch(Action::Edit(E::TogglePlay));

    // A short piece of it; finding them takes a test build long.
    let id = rig.app.with_state(|s| s.edit.project.timeline.layers[0].id);
    rig.app.dispatch(Action::Edit(E::TimeLayer(id, 2.5, 4.0)));
    rig.app.dispatch(Action::Edit(E::Seek(3.0)));
    rig.click("Save only this part");
    rig.wait_for(Duration::from_secs(100), "the part", |s| {
        s.edit.export.is_none()
    });
    let saved = rig.saved();
    assert!(
        saved.len() == 1 && saved[0].ends_with("_part.mov"),
        "{saved:?}"
    );
    assert_eq!(rig.errors(), [] as [String; 0]);

    rig.click_element(&rig.find("Remove background", AccessibleRole::Checkbox));
    rig.pump(Duration::from_millis(500));
    assert!(!on_top().has_picture && ui.get_has_whole());
}
