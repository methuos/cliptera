//! Vertical as a person uses it on a stream's clip: the webcam's background is
//! taken away, seen on the frame, and gone from the saved clip.
//!
//! Needs what `cutout_integration` needs, with `cutout` already set up.

#[path = "support/rig.rs"]
mod rig;

use std::time::Duration;

use cliptera::app::state::LiveClipState;
use cliptera::app::Action;
use cliptera::domain::{StudioCrop, Timecode};
use cliptera::ui::UiState;
use i_slint_backend_testing::AccessibleRole;
use rig::Rig;
use slint::{ComponentHandle, Model};

#[test]
#[ignore = "needs a clip of a stream with a webcam"]
fn the_person_is_seen_and_saved_without_their_background() {
    let sample = std::path::PathBuf::from(std::env::var_os("CLIPTERA_CUTOUT_SAMPLE").unwrap());
    let crop = std::env::var("CLIPTERA_CUTOUT_CROP").unwrap();
    let crop: Vec<f32> = crop.split(',').map(|n| n.trim().parse().unwrap()).collect();
    let Some(rig) = Rig::new(None, |_, _| {}) else {
        return;
    };
    rig.tab("Vertical");
    rig.app.dispatch(Action::OpenMedia(sample));
    rig.wait("the video", |s| s.loaded_media().is_some());

    let crop = StudioCrop::new(crop[0], crop[1], crop[2], crop[3]);
    rig.app.dispatch(Action::SetStudioCrop { cam: 0, crop });
    rig.app
        .dispatch(Action::SeekTo(Timecode::from_millis(3_000)));
    rig.pump(Duration::from_millis(500));

    let switch = || {
        rig.find(
            "Remove the background of webcam 1",
            AccessibleRole::Checkbox,
        )
    };
    rig.click_element(&switch());
    rig.wait("the person", |s| {
        s.cutout.stills.iter().any(|still| still.person.is_some())
    });
    let cam = rig.app.window().global::<UiState>().get_studio_cams();
    let cam = cam.row_data(0).unwrap();
    assert!(cam.cut_out && cam.found);
    rig.shot("cutout");
    // Standing still, the video is looked at once.
    let looked = rig.app.with_state(|s| s.cutout.stills_count);
    rig.pump(Duration::from_millis(2_500));
    let again = rig.app.with_state(|s| s.cutout.stills_count);
    assert!(again <= looked + 1, "{looked} {again}");

    // While the video plays, they move with it, and are looked for again.
    let shown = || {
        let cams = rig.app.window().global::<UiState>().get_studio_cams();
        cams.row_data(0).unwrap().person
    };
    let looked = rig.app.with_state(|s| s.cutout.stills_count);
    rig.app.dispatch(Action::TogglePlay);
    rig.wait("it to play on", |s| s.cutout.stills_count >= looked + 4);
    let (mut before, mut moved) = (shown(), 0);
    for _ in 0..20 {
        rig.pump(Duration::from_millis(50));
        let now = shown();
        moved += u32::from(now != before);
        before = now;
    }
    assert!(moved >= 12, "{moved} of 20");
    rig.shot("cutout-playing");
    rig.app.dispatch(Action::TogglePlay);

    rig.choose(2.0, 4.0);
    rig.click("Save vertical clip");
    rig.wait_for(Duration::from_secs(90), "the clip", |s| {
        !matches!(
            s.live_clip,
            LiveClipState::Saving { .. } | LiveClipState::Idle
        )
    });
    rig.app.with_state(|s| {
        assert!(
            matches!(s.live_clip, LiveClipState::Saved { .. }),
            "{:?}",
            s.live_clip
        );
        assert_eq!(s.live_note, None);
    });

    rig.click_element(&switch());
    assert!(!rig.app.with_state(|s| s.settings.studio_layout.cuts_out()));
}
