//! Drives the real Slint UI headlessly with Slint's testing backend: clicks
//! and key presses go through the same element tree and focus handling as on
//! a desktop, without needing a display.
//!
//! One test function only: the testing platform is process-global.

use std::cell::RefCell;
use std::rc::Rc;

use cliptera::domain::studio::Cam;
use cliptera::domain::{Handle, Place, StudioCrop, StudioLayout};
use cliptera::ui::{
    AppModeKind, AppWindow, DirectorCameraView, DirectorDoubtView, DirectorFaceView,
    DirectorFactView, DirectorLevel, DirectorMeasureView, DirectorOnlookerView, DirectorOptions,
    DirectorPaneView, DirectorShotProps, DirectorShotView, DirectorSpeakerView, DirectorTurnView,
    DirectorUi, EditAssetView, EditBlurView, EditClipProps, EditClipView, EditCommand, EditKind,
    EditMusicView, EditOverlayView, EditTextView, EditUi, LoadingView, NoticeView, PlayedView,
    SettingsSection, StudioCamView, StudioHitView, StudioRectView, SubtitleCheck, SubtitleLineView,
    ThemeMode, UiState, UpdateView,
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::Model;
use slint::{ComponentHandle, ModelRc, VecModel};

/// A webcam's handles as the Vertical page numbers them.
const HANDLES: [Handle; 5] = [
    Handle::Move,
    Handle::TopLeft,
    Handle::TopRight,
    Handle::BottomLeft,
    Handle::BottomRight,
];

fn studio_crop(view: &StudioRectView) -> StudioCrop {
    StudioCrop::new(view.x, view.y, view.width, view.height)
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> StudioRectView {
    StudioRectView {
        x,
        y,
        width,
        height,
    }
}

fn type_text(window: &AppWindow, text: &str) {
    for ch in text.chars() {
        let text: slint::SharedString = ch.to_string().into();
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }
}

/// Opens a page and lets its layout settle.
fn show(ui: &UiState, mode: AppModeKind) {
    ui.set_mode(mode);
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
}

fn press_ctrl(window: &AppWindow, key: &str) {
    press_with(window, &[slint::platform::Key::Control], key);
}

/// `key` while `held` are held down.
fn press_with(window: &AppWindow, held: &[slint::platform::Key], key: &str) {
    for &modifier in held {
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: modifier.into(),
        });
    }
    type_text(window, key);
    for &modifier in held.iter().rev() {
        window.window().dispatch_event(WindowEvent::KeyReleased {
            text: modifier.into(),
        });
    }
}

/// Controls matching `label` and `role` (a label alone also matches the
/// visible text inside the control).
fn find_all(window: &AppWindow, label: &str, role: AccessibleRole) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|element| element.accessible_role() == Some(role))
        .collect()
}

fn find(window: &AppWindow, label: &str, role: AccessibleRole) -> ElementHandle {
    find_all(window, label, role)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no {role:?} labelled {label:?}"))
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn clip_workspace_interactions() {
    i_slint_backend_testing::init_no_event_loop();
    let window = AppWindow::new().unwrap();
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    window.show().unwrap();

    let ui = window.global::<UiState>();
    let edited = Rc::new(RefCell::new(String::new()));
    let validations = Rc::new(RefCell::new(0));
    let modes = Rc::new(RefCell::new(Vec::new()));
    {
        let edited = edited.clone();
        ui.on_url_edited(move |text| *edited.borrow_mut() = text.to_string());
        let validations = validations.clone();
        ui.on_validate_url(move || *validations.borrow_mut() += 1);
        let modes = modes.clone();
        ui.on_set_mode(move |mode| modes.borrow_mut().push(mode));
    }

    loading_interactions(&window, &modes);

    // Nothing asks for a name first: the shortcuts work at once.
    assert!(modes.borrow().is_empty());
    press_ctrl(&window, "1");
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Clip]);
    show(&ui, AppModeKind::Clip);

    // Typing into the link field reports every edit.
    find(&window, "Video link", AccessibleRole::TextInput)
        .mock_single_click(PointerEventButton::Left);
    type_text(&window, "youtu.be/abc");
    assert_eq!(*edited.borrow(), "youtu.be/abc");

    // Shortcuts work while typing in a field and type nothing into it.
    let shown = |label: &str| !find_all(&window, label, AccessibleRole::Button).is_empty();
    assert!(shown("Narrow the sidebar (Ctrl+B)"));
    press_ctrl(&window, "b");
    assert!(shown("Widen the sidebar (Ctrl+B)"));
    // Narrowed, its pages are still there to go to.
    assert_eq!(find_all(&window, "Edit", AccessibleRole::Tab).len(), 1);
    press_ctrl(&window, "b");
    assert!(shown("Narrow the sidebar (Ctrl+B)"));
    // Ctrl+J showed the Live Terminal, which is gone: it types nothing.
    press_ctrl(&window, "j");
    for key in ["1", "2", "3", "4", "5", "6", "7"] {
        press_ctrl(&window, key);
    }
    assert_eq!(
        modes.borrow_mut().split_off(0),
        vec![
            AppModeKind::Clip,
            AppModeKind::Download,
            AppModeKind::Record,
            AppModeKind::Studio,
            AppModeKind::Auto,
            AppModeKind::Director,
            AppModeKind::Edit
        ]
    );
    for expected in [true, false] {
        let f11: slint::SharedString = slint::platform::Key::F11.into();
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: f11.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: f11 });
        assert_eq!(window.window().is_fullscreen(), expected);
    }
    assert_eq!(*edited.borrow(), "youtu.be/abc");

    // Paste takes the whole clipboard, whatever was there before.
    press_ctrl(&window, "a");
    press_ctrl(&window, "c");
    type_text(&window, "x");
    assert_eq!(*edited.borrow(), "x");
    find(&window, "Paste a link and open it", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*edited.borrow(), "youtu.be/abc");
    assert_eq!(*validations.borrow(), 0, "not a link that can be validated");

    // Enter validates only when Rust says the URL can be validated.
    type_text(&window, "\n");
    assert_eq!(*validations.borrow(), 0);
    ui.set_can_validate(true);
    type_text(&window, "\n");
    assert_eq!(*validations.borrow(), 1);

    // Open link is a real button; disabled until allowed.
    ui.set_can_validate(false);
    find(&window, "Open link", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(*validations.borrow(), 1);
    ui.set_can_validate(true);
    find(&window, "Open link", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(*validations.borrow(), 2);

    // Clip rendering actions without a backend stay disabled. Playback
    // controls live inside the preview and are only present when media is
    // actually loaded, so there is no standalone Pause button here.
    for label in ["Save clip", "Cancel"] {
        let button = find(&window, label, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(false), "{label}");
    }
    assert!(
        find_all(&window, "Pause", AccessibleRole::Button).is_empty(),
        "Pause belongs to the loaded preview, not the clip action bar"
    );

    // No page has a Live Terminal, nor its Copy button.
    for mode in [
        AppModeKind::Clip,
        AppModeKind::Download,
        AppModeKind::Record,
        AppModeKind::Studio,
        AppModeKind::Auto,
        AppModeKind::Director,
        AppModeKind::Edit,
        AppModeKind::Settings,
    ] {
        show(&ui, mode);
        for label in ["Live Terminal", "Copy the terminal", "No events yet."] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&window, label).count(),
                0,
                "{label} on {mode:?}"
            );
        }
    }
    show(&ui, AppModeKind::Clip);

    // Only the sidebar goes between pages: there is no row of tabs.
    let tabs = find_all(&window, "Vertical", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 1, "only the sidebar's");
    tabs[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(*modes.borrow(), vec![AppModeKind::Studio]);
    let mut timeline = ui.get_timeline();
    timeline.active = true;
    timeline.has_duration = true;
    timeline.selectable = true;
    timeline.has_selection = true;
    ui.set_timeline(timeline);
    let mut range = ui.get_range();
    range.start_fraction = 0.2;
    range.end_fraction = 0.8;
    ui.set_range(range);
    let dragged = Rc::new(RefCell::new(None));
    let value = dragged.clone();
    ui.on_set_selection_start(move |fraction| *value.borrow_mut() = Some(fraction));
    let handle = find(&window, "Clip start", AccessibleRole::Slider);
    let p = handle.absolute_position();
    let z = handle.size();
    let start = slint::LogicalPosition::new(p.x + z.width / 2.0, p.y + z.height / 2.0);
    let end = slint::LogicalPosition::new(start.x + 60.0, start.y);
    window.window().dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: PointerEventButton::Left,
    });
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: end });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: end,
            button: PointerEventButton::Left,
        });
    assert!(dragged.borrow().is_some_and(|n| n > 0.2 && n < 0.8));
    track_interactions(&window);

    // Record stop/save and cancellation are distinct user intents.
    show(&ui, AppModeKind::Record);
    ui.set_recording_busy(true);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let events = actions.clone();
    ui.on_stop_recording(move || events.borrow_mut().push("save"));
    let events = actions.clone();
    ui.on_cancel_recording(move || events.borrow_mut().push("cancel"));
    let events = actions.clone();
    // Download's Cancel is a different operation and must not be wired here.
    ui.on_cancel_online_operation(move || events.borrow_mut().push("download-cancel"));
    find(&window, "Stop and save", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    ui.set_recording_stopping(true);
    assert_eq!(
        find(&window, "Finishing…", AccessibleRole::Button).accessible_enabled(),
        Some(false)
    );
    // Throwing the footage away takes a second thought.
    let press = |label: &str| {
        find(&window, label, AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    };
    press("Cancel recording");
    press("Keep recording");
    press("Cancel recording");
    assert_eq!(*actions.borrow(), vec!["save"]);
    press("Delete the footage");
    assert_eq!(*actions.borrow(), vec!["save", "cancel"]);
    ui.set_recording_busy(false);

    show(&ui, AppModeKind::Studio);
    ui.set_has_frame(true);
    // Two webcams. The page asks what is under the pointer and where a
    // dragged box goes; answered here as the app answers.
    let cams = Rc::new(VecModel::from(vec![
        StudioCamView {
            crop: rect(0.25, 0.25, 0.25, 0.25),
            place: rect(0.0, 0.0, 0.5, 0.25),
            ..Default::default()
        },
        StudioCamView {
            crop: rect(0.7, 0.1, 0.2, 0.2),
            place: rect(0.5, 0.0, 0.5, 0.25),
            ..Default::default()
        },
    ]));
    ui.set_studio_cams(ModelRc::from(cams.clone()));
    ui.set_studio_cam(0);
    {
        let cams = cams.clone();
        ui.on_studio_crop_hit(move |x, y, selected, reach_x, reach_y| {
            let layout = StudioLayout {
                cams: cams
                    .iter()
                    .map(|cam| Cam {
                        crop: studio_crop(&cam.crop),
                        place: Place::FULL,
                        cut_out: false,
                    })
                    .collect(),
                ..Default::default()
            };
            let selected = usize::try_from(selected).unwrap_or(usize::MAX);
            match layout.crop_hit((x, y), selected, (reach_x, reach_y)) {
                Some((cam, handle)) => StudioHitView {
                    which: cam as i32,
                    handle: HANDLES.iter().position(|h| *h == handle).unwrap() as i32,
                },
                None => StudioHitView {
                    which: -2,
                    handle: 0,
                },
            }
        });
    }
    ui.on_studio_crop_drag(|_, handle, from, dx, dy| {
        let moved = studio_crop(&from).dragged(HANDLES[handle as usize], (dx, dy));
        rect(moved.x, moved.y, moved.width, moved.height)
    });
    let crop = Rc::new(RefCell::new(None));
    let crop_cams = Rc::new(RefCell::new(Vec::new()));
    {
        let (crop, crop_cams) = (crop.clone(), crop_cams.clone());
        ui.on_set_studio_crop(move |cam, view| {
            crop_cams.borrow_mut().push(cam);
            *crop.borrow_mut() = Some((view.x, view.y, view.width, view.height));
        });
    }
    let preview = ElementHandle::find_by_element_id(&window, "StudioPage::preview")
        .next()
        .unwrap();
    let (pos, size) = (preview.absolute_position(), preview.size());
    // Presses at a point of the video and lets go at another.
    let pull = |(x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        let at = |x: f32, y: f32| {
            slint::LogicalPosition::new(pos.x + size.width * x, pos.y + size.height * y)
        };
        for event in [
            WindowEvent::PointerMoved {
                position: at(x0, y0),
            },
            WindowEvent::PointerPressed {
                position: at(x0, y0),
                button: PointerEventButton::Left,
            },
            WindowEvent::PointerMoved {
                position: at(x1, y1),
            },
            WindowEvent::PointerReleased {
                position: at(x1, y1),
                button: PointerEventButton::Left,
            },
        ] {
            window.window().dispatch_event(event);
        }
    };
    let near = |(x, y, w, h): (f32, f32, f32, f32), expected: [f32; 4]| {
        let close = [x, y, w, h]
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.02);
        assert!(close, "{:?} is not {expected:?}", (x, y, w, h));
    };
    // Dragging where there is no webcam draws the selected one's box.
    pull((0.6, 0.6), (0.8, 0.8));
    near(crop.borrow_mut().take().unwrap(), [0.6, 0.6, 0.2, 0.2]);
    // Dragging inside a box moves it, the same size.
    pull((0.375, 0.375), (0.475, 0.425));
    near(crop.borrow_mut().take().unwrap(), [0.35, 0.3, 0.25, 0.25]);
    // Its corner resizes it.
    pull((0.5, 0.5), (0.55, 0.6));
    near(crop.borrow_mut().take().unwrap(), [0.25, 0.25, 0.3, 0.35]);
    assert_eq!(*crop_cams.borrow(), [0, 0, 0]);
    // A click on another webcam only selects it.
    pull((0.8, 0.2), (0.8, 0.2));
    assert_eq!(ui.get_studio_cam(), 1);
    assert!(crop.borrow().is_none());
    // Moved, it is the one changed.
    pull((0.8, 0.2), (0.75, 0.2));
    near(crop.borrow_mut().take().unwrap(), [0.65, 0.1, 0.2, 0.2]);
    assert_eq!(crop_cams.borrow().last(), Some(&1));
    // Webcams are added and taken away by their chips.
    let changes = Rc::new(RefCell::new(Vec::new()));
    {
        let added = changes.clone();
        ui.on_add_studio_cam(move || added.borrow_mut().push(-1));
        let removed = changes.clone();
        ui.on_remove_studio_cam(move |cam| removed.borrow_mut().push(cam));
    }
    find(&window, "Add webcam", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    find(&window, "Remove webcam 2", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*changes.borrow(), [-1, 1]);
    // The chips select too.
    find(&window, "Webcam 1", AccessibleRole::Tab).mock_single_click(PointerEventButton::Left);
    assert_eq!(ui.get_studio_cam(), 0);
    // One range box: arrows report a step and stop at the ends.
    let steps = Rc::new(RefCell::new(Vec::new()));
    let stepped = steps.clone();
    ui.on_step_studio_range(move |longer| stepped.borrow_mut().push(longer));
    for label in ["Longer range", "Shorter range"] {
        find(&window, label, AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*steps.borrow(), vec![true], "15s has nothing shorter");
    ui.set_studio_range_first(false);
    ui.set_studio_range_last(true);
    for label in ["Longer range", "Shorter range"] {
        find(&window, label, AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*steps.borrow(), vec![true, false], "nothing longer than 3m");
    assert!(find_all(&window, "4m", AccessibleRole::Button).is_empty());

    // The full-size editor works in whole picture pixels.
    let captures = Rc::new(RefCell::new(0));
    let taken = captures.clone();
    ui.on_capture_crop_still(move || *taken.borrow_mut() += 1);
    // Webcam 1 is 0.25 of the picture from its top left, and as large.
    find(&window, "Adjust webcam 1", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*captures.borrow(), 1);
    *crop.borrow_mut() = None;
    crop_cams.borrow_mut().clear();
    modes.borrow_mut().clear();
    let open = || {
        ui.set_crop_editor_open(true);
        // Lays the editor out.
        ElementHandle::find_by_element_id(&window, "CropEditor::box")
            .next()
            .unwrap()
    };
    let drag = |from: (f32, f32), to: (f32, f32)| {
        let at = |(x, y)| slint::LogicalPosition::new(x, y);
        for event in [
            WindowEvent::PointerMoved { position: at(from) },
            WindowEvent::PointerPressed {
                position: at(from),
                button: PointerEventButton::Left,
            },
            WindowEvent::PointerMoved { position: at(to) },
            WindowEvent::PointerReleased {
                position: at(to),
                button: PointerEventButton::Left,
            },
        ] {
            window.window().dispatch_event(event);
        }
    };
    let key = |key: slint::platform::Key| type_text(&window, &slint::SharedString::from(key));
    let pixels = || {
        let (x, y, w, h): (f32, f32, f32, f32) = crop.borrow_mut().take().expect("applied");
        let px = |v: f32, n: f32| (v * n).round() as i32;
        (px(x, 1920.0), px(y, 1080.0), px(w, 1920.0), px(h, 1080.0))
    };
    let apply = || {
        find(&window, "Apply", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
        assert!(!ui.get_crop_editor_open());
    };
    // Drag the right side 48 picture pixels, then 1 + 10 back by keyboard.
    let element = open();
    let (at, size) = (element.absolute_position(), element.size());
    let scale = size.width / 480.0;
    let edge = (at.x + size.width, at.y + size.height / 2.0);
    drag(edge, (edge.0 + 48.0 * scale, edge.1 + 30.0));
    key(slint::platform::Key::LeftArrow);
    let shift: slint::SharedString = slint::platform::Key::Shift.into();
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    key(slint::platform::Key::LeftArrow);
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: shift });
    // Up and down mean nothing to a left or right side.
    key(slint::platform::Key::UpArrow);
    press_ctrl(&window, "1");
    assert!(modes.borrow().is_empty(), "shortcuts wait for the editor");
    apply();
    assert_eq!(pixels(), (480, 270, 480 + 48 - 11, 270));
    // Zooming keeps the box; the top-left corner cannot leave the picture.
    let element = open();
    let before = element.size().width;
    let at = element.absolute_position();
    let pointer = slint::LogicalPosition::new(at.x + 40.0, at.y + 40.0);
    let scroll = |delta_y: f32| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: pointer,
                delta_x: 0.0,
                delta_y,
            });
        open()
    };
    for _ in 0..4 {
        scroll(60.0);
    }
    // Zoomed in past the window's size, the point under the pointer stays.
    let inside = |element: &ElementHandle| {
        let (at, size) = (element.absolute_position(), element.size());
        (
            (pointer.x - at.x) / size.width,
            (pointer.y - at.y) / size.height,
        )
    };
    let element = open();
    assert!((element.size().width / before - 1.25f32.powi(4)).abs() < 0.02);
    let held = inside(&element);
    let element = scroll(60.0);
    let still = inside(&element);
    assert!(
        (held.0 - still.0).abs() < 0.01 && (held.1 - still.1).abs() < 0.01,
        "{held:?} {still:?}"
    );
    let moved = element.absolute_position();
    drag((moved.x, moved.y), (0.0, 0.0));
    key(slint::platform::Key::LeftArrow);
    apply();
    let (x, y, w, h) = pixels();
    assert!(x >= 0 && y >= 0 && x < 480 && y < 270, "{x} {y}");
    assert_eq!((x + w, y + h), (960, 540));
    // Snap uses what Rust found; Escape discards everything.
    ui.on_snap_crop(|x, y, w, h| cliptera::ui::CropSnapView {
        x: x + 3.0,
        y: y - 2.0,
        width: w,
        height: h,
        note: "Snapped".into(),
    });
    open();
    find(&window, "Snap to edges", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    apply();
    assert_eq!(pixels(), (483, 268, 480, 270));
    open();
    key(slint::platform::Key::RightArrow);
    key(slint::platform::Key::Escape);
    assert!(!ui.get_crop_editor_open() && crop.borrow().is_none());
    press_ctrl(&window, "1");
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Clip]);

    ui.set_live_clip_saving(true);
    let events = actions.clone();
    ui.on_cancel_live_clip(move || events.borrow_mut().push("studio cancel"));
    find(&window, "Cancel export", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(actions.borrow().last(), Some(&"studio cancel"));

    // Cuts & Subtitles: local videos only, one button.
    show(&ui, AppModeKind::Auto);
    ui.set_auto_can_start(true);
    let events = actions.clone();
    ui.on_auto_start(move || events.borrow_mut().push("cut pauses"));
    let events = actions.clone();
    ui.on_open_media(move || events.borrow_mut().push("open local"));
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1400.0));
    // The page under the pointer was swapped; a real mouse moves before it
    // clicks.
    window.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(700.0, 60.0),
    });
    find(&window, "Cut pauses", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(actions.borrow().last(), Some(&"cut pauses"));
    find(&window, "Open video", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(actions.borrow().last(), Some(&"open local"));
    assert_eq!(
        ElementHandle::find_by_accessible_label(&window, "Video link").count(),
        0
    );

    subtitle_check_interactions(&window);
    settings_interactions(&window, &modes);
    director_interactions(&window);
    edit_interactions(&window);
    shortcut_interactions(&window);
}

/// The subtitles of Cuts & Subtitles: Song or Podcast, and the check, written on request,
/// then corrected line by line.
fn subtitle_check_interactions(window: &AppWindow) {
    let ui = window.global::<UiState>();
    show(&ui, AppModeKind::Auto);
    assert!(
        find_all(window, "Write subtitles", AccessibleRole::Button).is_empty(),
        "nothing to check without subtitles"
    );

    let written = Rc::new(RefCell::new(0));
    let writes = written.clone();
    ui.on_auto_write(move || *writes.borrow_mut() += 1);
    ui.set_auto_check(SubtitleCheck::Unwritten);
    show(&ui, AppModeKind::Auto);
    let write = find(window, "Write subtitles", AccessibleRole::Button);
    write.mock_single_click(PointerEventButton::Left);
    assert_eq!(*written.borrow(), 0, "not while they can't be written");
    ui.set_auto_can_write(true);
    write.mock_single_click(PointerEventButton::Left);
    assert_eq!(*written.borrow(), 1);

    let line = |time: &str, text: &str| SubtitleLineView {
        time: time.into(),
        text: text.into(),
        edited: false,
    };
    let lines = Rc::new(slint::VecModel::from(vec![
        line("0:00", "Put your loving hands out"),
        line("0:11", "Come back in"),
    ]));
    ui.set_auto_lines(lines.clone().into());
    ui.set_auto_check(SubtitleCheck::Written);
    show(&ui, AppModeKind::Auto);
    assert!(find_all(window, "Write subtitles", AccessibleRole::Button).is_empty());

    // Each edit goes to its own line, and the app's answer to it doesn't
    // disturb the typing.
    let corrections = Rc::new(RefCell::new(Vec::new()));
    let seen = corrections.clone();
    let model = lines.clone();
    ui.on_auto_correct(move |index, text| {
        seen.borrow_mut().push((index, text.to_string()));
        let index = usize::try_from(index).unwrap();
        let mut row = model.row_data(index).unwrap();
        row.text = text;
        row.edited = true;
        model.set_row_data(index, row);
    });
    let field = find(window, "Subtitle at 0:11", AccessibleRole::TextInput);
    field.mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "a");
    type_text(window, "Cause I'm begging");
    let last = corrections.borrow().last().cloned();
    assert_eq!(last, Some((1, "Cause I'm begging".to_owned())));
    assert!(corrections.borrow().iter().all(|(index, _)| *index == 1));
    assert_eq!(
        field.accessible_value().as_deref(),
        Some("Cause I'm begging")
    );
    assert_eq!(lines.row_data(0).unwrap().text, "Put your loving hands out");

    // Nothing changes while a cut runs.
    ui.set_auto_busy(true);
    let before = corrections.borrow().len();
    type_text(window, "!");
    assert_eq!(corrections.borrow().len(), before);
    ui.set_auto_busy(false);

    // Without, Song or Podcast; cutting for subtitles only, one of the two.
    let kinds = Rc::new(RefCell::new(Vec::new()));
    let picked = kinds.clone();
    ui.on_auto_set_subtitles(move |kind| picked.borrow_mut().push(kind));
    let options = ui.get_auto_options();
    let segment = |label: &str| find(window, label, AccessibleRole::Tab);
    for label in ["Song", "Podcast", "Without"] {
        segment(label).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*kinds.borrow(), [1, 2, 0]);
    ui.set_auto_options(cliptera::ui::AutoOptionsView {
        cut: 2,
        subtitles: true,
        ..options.clone()
    });
    assert!(find_all(window, "Without", AccessibleRole::Tab).is_empty());
    segment("Podcast").mock_single_click(PointerEventButton::Left);
    assert_eq!(kinds.borrow().last(), Some(&2));
    // A podcast's subtitles are what is said: no lyrics.
    assert!(find_all(window, "Lyrics", AccessibleRole::TextInput).is_empty());

    // A song's lyrics, typed or pasted, go to the app as they change, and
    // what it did is shown under them. Not while a cut runs.
    let mut wanted = options.clone();
    wanted.subtitles = true;
    wanted.song = true;
    ui.set_auto_options(wanted);
    let typed = Rc::new(RefCell::new(Vec::new()));
    let seen = typed.clone();
    ui.on_auto_real_text_edited(move |text| seen.borrow_mut().push(text.to_string()));
    let real = || find(window, "Lyrics", AccessibleRole::TextInput);
    real().mock_single_click(PointerEventButton::Left);
    type_text(window, "Hi");
    assert_eq!(*typed.borrow(), ["H", "Hi"]);
    assert_eq!(ui.get_auto_real_text(), "Hi");
    ui.set_auto_paste_note("The subtitles show your 1 word, timed by the voice.".into());
    assert!(!find_all(
        window,
        "The subtitles show your 1 word, timed by the voice.",
        AccessibleRole::Text
    )
    .is_empty());
    ui.set_auto_busy(true);
    assert_eq!(real().accessible_enabled(), Some(false));
    ui.set_auto_busy(false);
    ui.set_auto_options(options);
    assert!(find_all(window, "Lyrics", AccessibleRole::TextInput).is_empty());
    ui.set_auto_paste_note("".into());
    ui.set_auto_real_text("".into());
    ui.set_auto_check(SubtitleCheck::Hidden);
}

fn press(window: &AppWindow, key: slint::platform::Key) {
    let text: slint::SharedString = key.into();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// A press on the Clip Range's track shows that moment and leaves the clip as
/// it is; only a handle that is dragged changes it.
fn track_interactions(window: &AppWindow) {
    let ui = window.global::<UiState>();
    let log: Rc<RefCell<Vec<(&str, f32)>>> = Rc::default();
    let seen = log.clone();
    ui.on_seek_timeline(move |at| seen.borrow_mut().push(("see", at)));
    let seen = log.clone();
    ui.on_set_selection_start(move |at| seen.borrow_mut().push(("start", at)));
    let seen = log.clone();
    ui.on_set_selection_end(move |at| seen.borrow_mut().push(("end", at)));
    let seen = log.clone();
    ui.on_show_selection_end(move || seen.borrow_mut().push(("see the end", 0.0)));
    ui.on_timeline_time(|at| format!("time {:.0}", at * 100.0).into());
    let middle = |label: &str| {
        let handle = find(window, label, AccessibleRole::Slider);
        let (at, size) = (handle.absolute_position(), handle.size());
        slint::LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0)
    };
    // At 0.2 and 0.8 of the track.
    let (start, end) = (middle("Clip start"), middle("Clip end"));
    let at = |fraction: f32| {
        let x = start.x + (end.x - start.x) * (fraction - 0.2) / 0.6;
        slint::LogicalPosition::new(x, start.y)
    };
    let button = PointerEventButton::Left;
    let send = |event| window.window().dispatch_event(event);
    let close = |got: f32, want: f32| assert!((got - want).abs() < 0.005, "{got}, not {want}");

    // The time under the pointer is shown before anything is pressed.
    send(WindowEvent::PointerMoved { position: at(0.4) });
    find(window, "time 40", AccessibleRole::Text);
    assert!(log.borrow().is_empty());

    // Pressed in the middle, it shows the middle, at once.
    send(WindowEvent::PointerMoved { position: at(0.5) });
    send(WindowEvent::PointerPressed {
        position: at(0.5),
        button,
    });
    let pressed = log.borrow_mut().split_off(0);
    assert_eq!(pressed.len(), 1, "{pressed:?}");
    assert_eq!(pressed[0].0, "see");
    close(pressed[0].1, 0.5);
    // Moved on before letting go, it shows where it was let go.
    send(WindowEvent::PointerMoved { position: at(0.7) });
    find(window, "time 70", AccessibleRole::Text);
    send(WindowEvent::PointerReleased {
        position: at(0.7),
        button,
    });
    let released = log.borrow_mut().split_off(0);
    assert_eq!(released.len(), 1, "{released:?}");
    assert_eq!(released[0].0, "see");
    close(released[0].1, 0.7);

    // A handle that is only pressed stays too.
    send(WindowEvent::PointerMoved { position: at(0.8) });
    send(WindowEvent::PointerPressed {
        position: at(0.8),
        button,
    });
    send(WindowEvent::PointerReleased {
        position: at(0.8),
        button,
    });
    let pressed = log.borrow_mut().split_off(0);
    assert_eq!(pressed.len(), 1, "{pressed:?}");
    assert_eq!(pressed[0].0, "see");

    // Taken beside its middle, a handle moves with the pointer, without a jump,
    // and then the picture there is shown.
    let grip = 5.0;
    let beside = |fraction: f32| {
        let place = at(fraction);
        slint::LogicalPosition::new(place.x + grip, place.y)
    };
    send(WindowEvent::PointerMoved {
        position: beside(0.8),
    });
    send(WindowEvent::PointerPressed {
        position: beside(0.8),
        button,
    });
    send(WindowEvent::PointerMoved {
        position: beside(0.6),
    });
    send(WindowEvent::PointerReleased {
        position: beside(0.6),
        button,
    });
    let moved = log.borrow_mut().split_off(0);
    assert!(moved.len() >= 2, "{moved:?}");
    assert_eq!(moved.last().unwrap().0, "see the end");
    for (what, fraction) in &moved[..moved.len() - 1] {
        assert_eq!(*what, "end");
        close(*fraction, 0.6);
    }
    send(WindowEvent::PointerExited);
    track_pictures(window, &at);
}

/// The picture over the Clip Range: told where the pointer is and whether it
/// drags, it follows it, stays in the window and never takes the pointer.
fn track_pictures(window: &AppWindow, at: &dyn Fn(f32) -> slint::LogicalPosition) {
    let ui = window.global::<UiState>();
    // Where it is and whether it drags; nothing once it has left.
    type Look = Option<(f32, bool)>;
    let looks: Rc<RefCell<Vec<Look>>> = Rc::default();
    let seen = looks.clone();
    ui.on_look_at(move |at, dragging| seen.borrow_mut().push(Some((at, dragging))));
    let seen = looks.clone();
    ui.on_look_away(move || seen.borrow_mut().push(None));
    let send = |event| window.window().dispatch_event(event);
    let last = || looks.borrow().last().copied().flatten();
    let button = PointerEventButton::Left;
    let picture = || {
        let mut found = ElementHandle::find_by_element_id(window, "ClipRange::picture");
        found.next().map(|e| (e.absolute_position(), e.size()))
    };

    send(WindowEvent::PointerMoved { position: at(0.4) });
    let (fraction, dragging) = last().expect("told where it is");
    assert!((fraction - 0.4).abs() < 0.005 && !dragging);
    // A stream has none: the time alone, where it always was.
    let time = find(window, "time 40", AccessibleRole::Text).absolute_position();
    ui.set_look_active(true);
    ui.set_look_known(true);
    let moved = find(window, "time 40", AccessibleRole::Text).absolute_position();
    assert!((moved.y - time.y).abs() < 0.6 && (moved.x - time.x).abs() < 0.6);

    let width = window.window().size().width as f32 / window.window().scale_factor();
    for (aspect, size) in [
        (16.0 / 9.0, (160.0, 90.0)),
        (9.0 / 16.0, (90.0, 160.0)),
        (1.0, (160.0, 160.0)),
        (4.0, (160.0, 40.0)),
    ] {
        ui.set_video_aspect(aspect);
        for fraction in [0.0, 0.02, 0.4, 0.6, 0.98, 1.0] {
            let pointer = at(fraction);
            send(WindowEvent::PointerMoved { position: pointer });
            let (place, shown) = picture().expect("a picture");
            assert!((shown.width - size.0).abs() < 0.6 && (shown.height - size.1).abs() < 0.6);
            assert!(place.x >= 0.0 && place.x + shown.width <= width + 0.1);
            assert!(place.y >= 0.0);
            // Above the pointer, so it hides neither the track nor a handle.
            assert!(place.y + shown.height < pointer.y - 15.0);
            if (0.3..0.7).contains(&fraction) {
                let middle = place.x + shown.width / 2.0;
                assert!((middle - pointer.x).abs() < 1.0, "{middle} {}", pointer.x);
            }
        }
    }
    ui.set_video_aspect(16.0 / 9.0);

    // Dragged, the handle is told as such; let go, only the pointer is.
    send(WindowEvent::PointerMoved { position: at(0.2) });
    send(WindowEvent::PointerPressed {
        position: at(0.2),
        button,
    });
    for fraction in [0.25, 0.3, 0.35] {
        send(WindowEvent::PointerMoved {
            position: at(fraction),
        });
        let (told, dragging) = last().unwrap();
        assert!((told - fraction).abs() < 0.005 && dragging);
        assert!(picture().is_some());
    }
    send(WindowEvent::PointerReleased {
        position: at(0.35),
        button,
    });
    send(WindowEvent::PointerMoved { position: at(0.36) });
    assert!(!last().unwrap().1);

    // Left, by the pointer or for the picture above, it is gone.
    let above = slint::LogicalPosition::new(at(0.36).x, at(0.36).y - 60.0);
    send(WindowEvent::PointerMoved { position: above });
    assert_eq!(looks.borrow().last(), Some(&None));
    assert!(picture().is_none());
    send(WindowEvent::PointerMoved { position: at(0.5) });
    assert!(picture().is_some());
    send(WindowEvent::PointerExited);
    assert_eq!(looks.borrow().last(), Some(&None));
    assert!(picture().is_none());
    ui.set_look_active(false);
    ui.set_look_known(false);
}

/// Every key in the shortcuts list does what the list says, on the pages it
/// names: the player's wherever a video plays but Edit, the Clip Range's on
/// Clip, and on Vertical unless the stream is live, Edit's own on Edit, and none in
/// Settings.
fn shortcut_interactions(window: &AppWindow) {
    use cliptera::ui::SourceStateKind;
    use slint::platform::Key;
    let ui = window.global::<UiState>();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let note = |entry: &'static str| {
        let log = log.clone();
        move || log.borrow_mut().push(entry.to_owned())
    };
    ui.on_mark_selection_start(note("start here"));
    ui.on_mark_selection_end(note("end here"));
    ui.on_play_selection(note("play clip"));
    ui.on_toggle_play(note("play"));
    ui.on_toggle_mute(note("mute"));
    let seek = log.clone();
    ui.on_seek_by(move |seconds| seek.borrow_mut().push(format!("seek {seconds}")));
    let edit = log.clone();
    window
        .global::<EditUi>()
        .on_do(move |command| edit.borrow_mut().push(format!("{command:?}")));

    // A video that plays.
    let mut source = ui.get_source();
    source.state = SourceStateKind::Ready;
    ui.set_source(source);
    let mut playback = ui.get_playback();
    playback.loaded = true;
    ui.set_playback(playback);
    let live = |on: bool| {
        let mut source = ui.get_source();
        source.live = on;
        ui.set_source(source);
        let mut timeline = ui.get_timeline();
        timeline.live = on;
        ui.set_timeline(timeline);
    };
    live(false);
    // The time that goes on beside the player's buttons keeps its room, and
    // gets more when it needs more.
    show(&ui, AppModeKind::Clip);
    let room = |time: &str| {
        ui.set_played(PlayedView {
            position: 0.5,
            text: time.into(),
        });
        slint::platform::update_timers_and_animations();
        let shown = find(window, time, AccessibleRole::Text).size().width;
        let seek = find(window, "Seek", AccessibleRole::Slider);
        (shown, seek.absolute_position().x)
    };
    let (short, beside) = room("00:00:01.500 / 00:00:20.000");
    assert!(short > 60.0, "{short}");
    let (long, after) = room("2010:00:01.500 / 2010:14:20.000");
    assert!(long > short + 8.0, "{long} after {short}");
    assert!((after - beside - (long - short)).abs() < 1.0);
    assert_eq!(room("00:00:01.500 / 00:00:20.000"), (short, beside));
    // Each page is opened from another one: a page switch gives the keyboard
    // back to the window, as it does in the app.
    let keys = |page: AppModeKind, keys: &str| {
        let away = match page {
            AppModeKind::Settings => AppModeKind::Clip,
            _ => AppModeKind::Settings,
        };
        show(&ui, away);
        show(&ui, page);
        type_text(window, keys);
        log.borrow_mut().split_off(0)
    };

    for page in [AppModeKind::Clip, AppModeKind::Studio] {
        assert_eq!(
            keys(page, "iop m"),
            ["start here", "end here", "play clip", "play", "mute"],
            "{page:?}"
        );
    }
    for page in [
        AppModeKind::Download,
        AppModeKind::Record,
        AppModeKind::Auto,
    ] {
        assert_eq!(keys(page, "iop m"), ["play", "mute"], "{page:?}");
    }
    let shifted = |key: Key| {
        let shift: slint::SharedString = Key::Shift.into();
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: shift.clone(),
        });
        press(window, key);
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: shift });
    };
    keys(AppModeKind::Clip, "");
    press(window, Key::LeftArrow);
    press(window, Key::RightArrow);
    shifted(Key::LeftArrow);
    shifted(Key::RightArrow);
    assert_eq!(
        log.borrow_mut().split_off(0),
        ["seek -5", "seek 5", "seek -1", "seek 1"]
    );

    // A live stream's Clip Range is only on Clip: I, O and P do nothing on
    // Vertical.
    live(true);
    assert_eq!(keys(AppModeKind::Studio, "iop "), ["play"]);
    assert_eq!(
        keys(AppModeKind::Clip, "iop "),
        ["start here", "end here", "play clip", "play"]
    );
    live(false);

    // Nothing plays: the player's keys wait for it.
    let mut playback = ui.get_playback();
    playback.loaded = false;
    ui.set_playback(playback);
    assert!(keys(AppModeKind::Download, " m").is_empty());

    assert!(keys(AppModeKind::Settings, "iop m").is_empty());
    assert_eq!(
        keys(AppModeKind::Edit, "iosmf "),
        ["TrimStart", "TrimEnd", "Split", "FullScreen", "Play"]
    );

    let direct = log.clone();
    window
        .global::<DirectorUi>()
        .on_do(move |command| direct.borrow_mut().push(format!("{command:?}")));
    let mine = ["MarkStart", "MarkEnd", "Split", "Mute", "Play"];
    assert_eq!(keys(AppModeKind::Director, "iosmp "), mine);
    press(window, Key::LeftArrow);
    press(window, Key::RightArrow);
    shifted(Key::LeftArrow);
    shifted(Key::RightArrow);
    for key in ["z", "y", "e", "o"] {
        press_ctrl(window, key);
    }
    assert_eq!(
        log.borrow_mut().split_off(0),
        [
            "StepBack",
            "StepForward",
            "ShotBack",
            "ShotForward",
            "Undo",
            "Redo",
            "Render",
            "AddVideo"
        ]
    );
    assert_eq!(keys(AppModeKind::Director, "هخسة "), mine);

    // An Arabic keyboard writes other letters on the same keys: ه on I,
    // خ on O, ح on P, ة on M, س on S, ب on F. The keys still do the same,
    // with a video that plays again.
    let mut playback = ui.get_playback();
    playback.loaded = true;
    ui.set_playback(playback);
    for page in [AppModeKind::Clip, AppModeKind::Studio] {
        assert_eq!(
            keys(page, "هخح ة"),
            ["start here", "end here", "play clip", "play", "mute"],
            "{page:?}"
        );
    }
    assert_eq!(
        keys(AppModeKind::Edit, "هخسب "),
        ["TrimStart", "TrimEnd", "Split", "FullScreen", "Play"]
    );

    // Saving and opening a project, where it writes a vowel sign and × with
    // Shift.
    let edit = window.global::<EditUi>();
    let told = |what: &'static str| {
        let log = log.clone();
        move || log.borrow_mut().push(what.into())
    };
    edit.on_save_project(told("save"));
    edit.on_save_project_as(told("save as"));
    edit.on_open_project(told("open"));
    for key in ["s", "س"] {
        press_ctrl(window, key);
    }
    for key in ["S", "\u{64d}", "O", "×"] {
        press_with(window, &[Key::Control, Key::Shift], key);
    }
    assert_eq!(
        log.borrow_mut().split_off(0),
        ["save", "save", "save as", "save as", "open", "open"]
    );
}

/// The loading screen covers the window until Rust takes it away: no click
/// or key reaches the page behind it, and then the keyboard is the page's.
fn loading_interactions(window: &AppWindow, modes: &RefCell<Vec<AppModeKind>>) {
    let ui = window.global::<UiState>();
    let screen = || ElementHandle::find_by_element_id(window, "AppWindow::loading").count();
    assert_eq!(screen(), 0, "only while Cliptera starts");
    ui.set_version("0.1.0".into());
    ui.set_loading(LoadingView {
        shown: true,
        leaving: false,
        progress: 0.4,
        step: "Starting Cliptera…".into(),
    });
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(screen(), 1);
    let bar = find(
        window,
        "Loading Cliptera",
        AccessibleRole::ProgressIndicator,
    );
    assert_eq!(bar.accessible_value().as_deref(), Some("40"));
    for text in ["Starting Cliptera…", "0.1.0"] {
        assert!(
            !find_all(window, text, AccessibleRole::Text).is_empty(),
            "{text}"
        );
    }
    find_all(window, "Download", AccessibleRole::Tab)[0]
        .mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "3");
    assert!(modes.borrow().is_empty(), "nothing reaches the page yet");

    // Ready: while it fades out, clicks and keys reach the page already.
    ui.set_loading(LoadingView {
        shown: true,
        leaving: true,
        progress: 1.0,
        step: "Ready".into(),
    });
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(screen(), 1, "still fading out");
    press_ctrl(window, "3");
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Record]);
    find_all(window, "Download", AccessibleRole::Tab)[0]
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Download]);
    ui.set_loading(LoadingView::default());
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(screen(), 0);
    press_ctrl(window, "3");
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Record]);
}

/// Settings holds every theme, picked with one click; System is gone. Its
/// General part has what the sidebar used to, and Escape goes back to the
/// page Settings was opened from.
fn settings_interactions(window: &AppWindow, modes: &RefCell<Vec<AppModeKind>>) {
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 760.0));
    let ui = window.global::<UiState>();
    show(&ui, AppModeKind::Auto);
    modes.borrow_mut().clear();

    // Once, in the sidebar; Ctrl+, opens it from anywhere.
    let tabs = find_all(window, "Settings", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 1, "only the sidebar item");
    assert!(tabs[0].absolute_position().x < 236.0, "in the sidebar");
    tabs[0].mock_single_click(PointerEventButton::Left);
    press_ctrl(window, ",");
    // The same key with an Arabic keyboard.
    press_ctrl(window, "و");
    assert_eq!(
        modes.borrow_mut().split_off(0),
        vec![AppModeKind::Settings; 3]
    );

    show(&ui, AppModeKind::Download);
    show(&ui, AppModeKind::Settings);
    assert!(find_all(window, "Download", AccessibleRole::Button).is_empty());

    // It opens on General; each section has a tab of its own, named apart
    // from the pages' tabs.
    assert_eq!(ui.get_settings_section(), SettingsSection::General);
    let section = |name: &str| {
        find(window, &format!("{name} settings"), AccessibleRole::Tab)
            .mock_single_click(PointerEventButton::Left);
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
        }
    };
    section("Appearance");
    assert_eq!(ui.get_settings_section(), SettingsSection::Appearance);
    assert!(find_all(window, "Choose output folder", AccessibleRole::Button).is_empty());

    let themes = Rc::new(RefCell::new(Vec::new()));
    let picked = themes.clone();
    ui.on_set_theme(move |theme| picked.borrow_mut().push(theme));
    let gallery = [
        ("Light", ThemeMode::Light),
        ("Dark", ThemeMode::Dark),
        ("Crimson", ThemeMode::Crimson),
        ("Neon", ThemeMode::Neon),
        ("Obsidian", ThemeMode::Obsidian),
        ("Emerald", ThemeMode::Emerald),
    ];
    let checked = |name: &str| find(window, name, AccessibleRole::RadioButton).accessible_checked();
    for (name, _) in gallery {
        assert_eq!(checked(name), Some(name == "Dark"), "{name}");
    }
    for role in [AccessibleRole::RadioButton, AccessibleRole::Tab] {
        assert!(
            find_all(window, "System", role).is_empty(),
            "System is gone"
        );
    }
    for (name, _) in gallery.iter().rev() {
        find(window, name, AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(
        *themes.borrow(),
        gallery
            .iter()
            .rev()
            .map(|(_, theme)| *theme)
            .collect::<Vec<_>>()
    );
    ui.set_theme_mode(ThemeMode::Neon);
    assert_eq!(checked("Neon"), Some(true));
    assert_eq!(checked("Dark"), Some(false));
    ui.set_theme_mode(ThemeMode::Dark);

    // Each page's own: Vertical's webcam corners, and its page a click away. The
    // window is tall enough to show a whole section: what is scrolled out of
    // view can't be found.
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1600.0));
    section("Vertical");
    let corners = Rc::new(RefCell::new(Vec::new()));
    let set = corners.clone();
    ui.on_set_studio_rounded(move |rounded| set.borrow_mut().push(rounded));
    for name in ["Rounded", "Sharp"] {
        find(window, name, AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*corners.borrow(), [true, false]);
    find(window, "Open Vertical", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(modes.borrow_mut().split_off(0), [AppModeKind::Studio]);

    // Edit's fonts, one per language, and the colour of new texts.
    let views = |faces: Vec<&cliptera::domain::fonts::Face>| {
        let views = faces.into_iter().map(|face| cliptera::ui::FontView {
            name: face.name.into(),
            family: face.family.into(),
            em: (1.0 / face.letter) as f32,
        });
        ModelRc::new(VecModel::from(views.collect::<Vec<_>>()))
    };
    {
        use cliptera::domain::fonts::{ArabicFont, LatinFont};
        ui.set_latin_fonts(views(LatinFont::ALL.iter().map(|f| f.face()).collect()));
        ui.set_arabic_fonts(views(ArabicFont::ALL.iter().map(|f| f.face()).collect()));
    }
    window
        .global::<EditUi>()
        .set_text_colors(ModelRc::new(VecModel::from(vec![
            slint::Color::from_rgb_u8(255, 255, 255),
            slint::Color::from_rgb_u8(17, 17, 17),
            slint::Color::from_rgb_u8(255, 229, 44),
        ])));
    section("Edit");
    let fonts = Rc::new(RefCell::new(Vec::new()));
    let set = fonts.clone();
    ui.on_set_edit_fonts(move |latin, arabic| set.borrow_mut().push((latin, arabic)));
    find(window, "Anton", AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    ui.set_edit_latin_font(4);
    find(window, "Cairo", AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    assert_eq!(*fonts.borrow(), [(4, 0), (4, 1)]);
    let colours = Rc::new(RefCell::new(Vec::new()));
    let set = colours.clone();
    ui.on_set_edit_text_color(move |colour| set.borrow_mut().push(colour));
    find(window, "Colour 3", AccessibleRole::RadioButton)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*colours.borrow(), [slint::Color::from_rgb_u8(255, 229, 44)]);
    // Any other colour is typed; it counts once it is one.
    let typed = Rc::new(RefCell::new(Vec::new()));
    let set = typed.clone();
    ui.on_set_edit_text_hex(move |text| {
        set.borrow_mut().push(text.to_string());
        text.len() == 7 && text.starts_with('#')
    });
    find(window, "Custom text colour", AccessibleRole::TextInput)
        .mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "a");
    type_text(window, "#ff9f1c\n");
    assert_eq!(typed.borrow().last().map(String::as_str), Some("#ff9f1c"));
    assert!(typed.borrow().iter().any(|text| text == "#ff9f"));
    // One picked takes the place of one half typed.
    type_text(window, "\u{8}\u{8}");
    let field = || find(window, "Custom text colour", AccessibleRole::TextInput).accessible_value();
    assert_eq!(field().as_deref(), Some("#ff9f"));
    ui.set_edit_text_hex("#FFE52C".into());
    find(window, "Colour 3", AccessibleRole::RadioButton)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(field().as_deref(), Some("#FFE52C"));

    // The subtitles of Cuts & Subtitles: the background behind them, and their own fonts.
    section("Cuts & Subtitles");
    let backgrounds = Rc::new(RefCell::new(Vec::new()));
    let set = backgrounds.clone();
    ui.on_set_subtitle_background(move |index| set.borrow_mut().push(index));
    for name in ["Dark", "Light", "None"] {
        find(window, name, AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*backgrounds.borrow(), [1, 2, 0]);
    let fonts = Rc::new(RefCell::new(Vec::new()));
    let set = fonts.clone();
    ui.on_set_subtitle_fonts(move |latin, arabic| set.borrow_mut().push((latin, arabic)));
    find(window, "Bebas Neue", AccessibleRole::RadioButton)
        .mock_single_click(PointerEventButton::Left);
    find(window, "El Messiri", AccessibleRole::RadioButton)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*fonts.borrow(), [(3, 0), (0, 5)]);
    find(window, "Open Cuts & Subtitles", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(modes.borrow_mut().split_off(0), [AppModeKind::Auto]);
    section("About");
    find(
        window,
        "Check for updates automatically",
        AccessibleRole::Checkbox,
    );
    // The system's media tools are not Cliptera's to tell about.
    let told = |label: &str| !find_all(window, label, AccessibleRole::Text).is_empty();
    assert!(told("Updates") && !told("Media tools"));
    let tools = "Up to date, checked today. They update by themselves after you close Cliptera.";
    let update = ui.get_app_update();
    ui.set_app_update(UpdateView {
        tools: tools.into(),
        ..update.clone()
    });
    assert!(told("Media tools") && told(tools));
    ui.set_app_update(update);

    // General
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 760.0));
    section("General");
    let chosen = Rc::new(RefCell::new(0));
    let choose = chosen.clone();
    ui.on_choose_output_directory(move || *choose.borrow_mut() += 1);
    find(window, "Choose output folder", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*chosen.borrow(), 1);
    assert!(find_all(window, "Reset output folder", AccessibleRole::Button).is_empty());
    ui.set_output_directory("~/Videos".into());
    find(window, "Reset output folder", AccessibleRole::Button);
    ui.set_output_directory("".into());
    // The rest is below the fold of a window of the first size: scroll to it.
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(700.0, 400.0),
            delta_x: 0.0,
            delta_y: -300.0,
        });
    let decoding = Rc::new(RefCell::new(Vec::new()));
    let decode = decoding.clone();
    ui.on_set_hardware_decoding(move |on| decode.borrow_mut().push(on));
    let card = find(
        window,
        "Decode video on the graphics card",
        AccessibleRole::Checkbox,
    );
    assert_eq!(card.accessible_checked(), Some(true), "on by default");
    card.mock_single_click(PointerEventButton::Left);
    assert_eq!(*decoding.borrow(), [false]);
    ui.set_hardware_decoding(true);
    let encoding = Rc::new(RefCell::new(Vec::new()));
    let encode = encoding.clone();
    ui.on_set_hardware_encoding(move |on| encode.borrow_mut().push(on));
    let card = find(
        window,
        "Encode video on the graphics card",
        AccessibleRole::Checkbox,
    );
    assert_eq!(card.accessible_checked(), Some(true), "on by default");
    card.mock_single_click(PointerEventButton::Left);
    assert_eq!(*encoding.borrow(), [false]);
    ui.set_hardware_encoding(true);
    find(window, "Keyboard shortcuts", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert!(ui.get_shortcuts_open());
    // The first Escape closes the list, the second leaves Settings.
    press(window, slint::platform::Key::Escape);
    assert!(!ui.get_shortcuts_open());
    assert!(modes.borrow().is_empty());
    press(window, slint::platform::Key::Escape);
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Download]);
    show(&ui, AppModeKind::Clip);
}

/// Everything in Edit is done with the mouse or the keyboard and reported
/// once.
fn edit_interactions(window: &AppWindow) {
    use slint::{LogicalPosition, ModelRc, VecModel};
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 800.0));
    let ui = window.global::<UiState>();
    let edit = window.global::<EditUi>();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let take = || log.borrow_mut().split_off(0);
    let note = || {
        let log = log.clone();
        move |entry: String| log.borrow_mut().push(entry)
    };
    let n = note();
    edit.on_do(move |c| n(format!("{c:?}")));
    let n = note();
    edit.on_select(move |kind, id| n(format!("select {kind:?} {id}")));
    let n = note();
    edit.on_seek(move |t| n(format!("seek {t:.1}")));
    let n = note();
    edit.on_trim_clip(move |id, a, b| n(format!("trim {id} {a:.1} {b:.1}")));
    let n = note();
    edit.on_move_clip(move |id, t| n(format!("move {id} {t:.1}")));
    let n = note();
    edit.on_grab(move |kind, id, grip, t| n(format!("grab {kind:?} {id} {grip:?} {t:.0}")));
    let n = note();
    edit.on_drag_to(move |t, _, snap| n(format!("to {t:.0} {snap}")));
    let n = note();
    edit.on_drop(move || n("drop".into()));
    let n = note();
    edit.on_move_text(move |id, x, y| n(format!("place {id} {x:.2} {y:.2}")));
    let n = note();
    edit.on_set_number(move |number, v| n(format!("{number:?} {v:.2}")));
    let n = note();
    edit.on_set_choice(move |choice, i| n(format!("{choice:?} {i}")));
    let n = note();
    edit.on_place(move |id| n(format!("add {id}")));
    let n = note();
    edit.on_type_text(move |id, text| n(format!("type {id} {text}")));
    let n = note();
    edit.on_start_typing(move |id| n(format!("start typing {id}")));
    let n = note();
    edit.on_stop_typing(move || n("stop typing".into()));
    let n = note();
    edit.on_size_text(move |id, x, y, size| n(format!("size {id} {x:.2} {y:.2} {size:.2}")));
    let n = note();
    edit.on_place_blur(move |id, x, y, w, h| n(format!("blur {id} {x:.2} {y:.2} {w:.2} {h:.2}")));
    let n = note();
    edit.on_add_to_hook(move |a, b| n(format!("hook {a:.1} {b:.1}")));

    let clip = |id: i32, start: f32| EditClipView {
        id,
        name: format!("clip{id}").into(),
        start,
        length: 10.0,
        room_before: 2.0,
        room_after: 3.0,
        selected: id == 1,
        ..Default::default()
    };
    let clips = Rc::new(VecModel::from(vec![clip(1, 0.0), clip(2, 10.0)]));
    edit.set_clips(ModelRc::from(clips.clone()));
    edit.set_texts(ModelRc::new(VecModel::from(vec![EditTextView {
        id: 7,
        text: "hello".into(),
        start: 4.0,
        end: 10.0,
        row: 0,
        selected: true,
    }])));
    edit.set_text_rows(1);
    edit.set_hook_shown(true);
    edit.set_overlays(ModelRc::new(VecModel::from(vec![EditOverlayView {
        id: 7,
        text: "hello".into(),
        x: 0.5,
        y: 0.5,
        letters: 0.1 * 0.62,
        size: 0.1,
        smallest: 0.02,
        largest: 0.4,
        family: "Montserrat ExtraBold".into(),
        em: 1.0 / 0.7,
        selected: true,
        ..Default::default()
    }])));
    edit.set_blurred(ModelRc::new(VecModel::from(vec![EditBlurView {
        id: 9,
        x: 0.2,
        y: 0.2,
        width: 0.2,
        height: 0.2,
        strength: 0.5,
        selected: true,
        ..Default::default()
    }])));
    edit.set_assets(ModelRc::new(VecModel::from(vec![EditAssetView {
        id: 3,
        name: "a.mp4".into(),
        ..Default::default()
    }])));
    edit.set_music(EditMusicView {
        active: true,
        name: "song".into(),
        ..Default::default()
    });
    edit.set_kind(EditKind::Clip);
    edit.set_clip(EditClipProps {
        id: 1,
        ..Default::default()
    });
    edit.set_total(20.0);
    show(&ui, AppModeKind::Edit);
    // Lays the page out.
    let button = |label: &str| find(window, label, AccessibleRole::Button);
    button("Zoom in (+)");
    // The toolbar over the timeline: what is done most, one click away.
    for label in [
        "Select (V): a click on a clip selects it",
        "Trim the start to the playhead (I)",
        "Add text at the playhead",
        "Add a blur at the playhead",
        "Effects of the selected clip",
        "More",
    ] {
        button(label);
    }

    let at = |x: f32, y: f32| LogicalPosition::new(x, y);
    let drag = |from: LogicalPosition, to: LogicalPosition| {
        for event in [
            WindowEvent::PointerMoved { position: from },
            WindowEvent::PointerPressed {
                position: from,
                button: PointerEventButton::Left,
            },
            WindowEvent::PointerMoved {
                position: at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0),
            },
            WindowEvent::PointerMoved { position: to },
            WindowEvent::PointerReleased {
                position: to,
                button: PointerEventButton::Left,
            },
        ] {
            window.window().dispatch_event(event);
        }
    };
    let middle = |e: &ElementHandle| {
        let (p, s) = (e.absolute_position(), e.size());
        at(p.x + s.width / 2.0, p.y + s.height / 2.0)
    };

    // Clicking a clip selects it and goes there.
    let second = button("clip2");
    let pps = second.size().width / 10.0;
    let from = middle(&second);
    drag(from, from);
    let seen = take();
    assert_eq!(seen[0], "select Clip 2");
    assert!(
        seen[1].starts_with("seek 15") || seen[1].starts_with("seek 14.9"),
        "{seen:?}"
    );
    // Dragging it moves it.
    drag(from, at(from.x - 12.0 * pps, from.y));
    let seen = take();
    assert!(
        seen.len() == 1 && (seen[0] == "move 2 3.0" || seen[0] == "move 2 2.9"),
        "{seen:?}"
    );
    // Dragging an edge trims, no further than the file goes.
    let left = find_all(window, "Trim start", AccessibleRole::Slider).remove(0);
    let grip = middle(&left);
    drag(grip, at(grip.x + 2.0 * pps, grip.y));
    let seen = take();
    assert!(
        seen.len() == 1 && seen[0].starts_with("trim 1 2."),
        "{seen:?}"
    );
    // A change that arrives during a drag doesn't end it.
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: grip });
    window.window().dispatch_event(WindowEvent::PointerPressed {
        position: grip,
        button: PointerEventButton::Left,
    });
    window.window().dispatch_event(WindowEvent::PointerMoved {
        position: at(grip.x + pps, grip.y),
    });
    slint::Model::set_row_data(
        &*clips,
        0,
        EditClipView {
            note: "new".into(),
            ..clip(1, 0.0)
        },
    );
    window.window().dispatch_event(WindowEvent::PointerMoved {
        position: at(grip.x + 3.0 * pps, grip.y),
    });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: at(grip.x + 3.0 * pps, grip.y),
            button: PointerEventButton::Left,
        });
    let seen = take();
    assert!(
        seen.len() == 1 && seen[0].starts_with("trim 1 3."),
        "{seen:?}"
    );

    // Texts are timed on the timeline and placed on the video.
    let text = button("hello");
    let from = middle(&text);
    drag(from, at(from.x + 2.0 * pps, from.y));
    assert_eq!(
        take(),
        ["grab Text 7 Body 7", "to 8 true", "to 9 true", "drop"]
    );
    // Its end; and a press that hardly moves only selects it.
    let edge = at(text.absolute_position().x + text.size().width - 3.0, from.y);
    drag(edge, at(edge.x + 2.0 * pps, edge.y));
    assert_eq!(
        take(),
        ["grab Text 7 End 10", "to 11 true", "to 12 true", "drop"]
    );
    drag(edge, at(edge.x + 2.0, edge.y));
    assert_eq!(take(), ["select Text 7"]);
    let overlay = button("Text: hello");
    let canvas = ElementHandle::find_by_element_id(window, "EditPreview::canvas")
        .next()
        .unwrap();
    let from = middle(&overlay);
    drag(from, at(from.x, from.y - canvas.size().height * 0.25));
    let seen = take();
    assert_eq!(seen, ["select Text 7", "place 7 0.50 0.25"]);
    // Clicked again, selected, it is typed in.
    drag(from, from);
    assert_eq!(take(), ["start typing 7"]);
    // Its lower right corner makes it larger, the upper left staying.
    let corners = find_all(window, "Resize text", AccessibleRole::Slider);
    assert_eq!(corners.len(), 4);
    let corner = corners
        .iter()
        .map(middle)
        .max_by(|a, b| (a.x + a.y).total_cmp(&(b.x + b.y)))
        .unwrap();
    drag(corner, at(corner.x + 30.0, corner.y + 10.0));
    let seen = take();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let size: Vec<f32> = seen[0]
        .split(' ')
        .skip(2)
        .map(|v| v.parse().unwrap())
        .collect();
    assert!(size[0] > 0.5 && size[1] > 0.5 && size[2] > 0.11, "{seen:?}");

    // A blur is moved and resized on the video.
    let blur = find(window, "Blur", AccessibleRole::Button);
    let from = middle(&blur);
    let (cw, ch) = (canvas.size().width, canvas.size().height);
    drag(from, at(from.x + cw * 0.1, from.y + ch * 0.1));
    assert_eq!(take(), ["blur 9 0.30 0.30 0.20 0.20"]);
    let corners = find_all(window, "Resize Blur", AccessibleRole::Slider);
    let corner = corners
        .iter()
        .map(middle)
        .min_by(|a, b| (a.x + a.y).total_cmp(&(b.x + b.y)))
        .unwrap();
    drag(corner, at(corner.x - cw * 0.06, corner.y - ch * 0.06));
    assert_eq!(take(), ["blur 9 0.17 0.17 0.26 0.26"]);

    // The hook's row, under the clips, takes what is dragged across.
    let start = button("clip1").absolute_position();
    let lane = at(start.x + 5.0 * pps, start.y + 56.0 + 14.0);
    drag(lane, at(lane.x + 3.0 * pps, lane.y));
    let seen = take();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        seen[0].starts_with("hook 5.") || seen[0].starts_with("hook 4.9"),
        "{seen:?}"
    );
    assert!(
        seen[0].ends_with(" 8.0") || seen[0].ends_with(" 7.9"),
        "{seen:?}"
    );

    // Unused, it is gone; so are the effects, until a clip has some.
    let rows = |role, label| find_all(window, label, role).len();
    let hook = "Hook: drag under the best moments of the video to pick them";
    assert_eq!(rows(AccessibleRole::Slider, hook), 1);
    edit.set_hook_shown(false);
    assert_eq!(rows(AccessibleRole::Slider, hook), 0);
    // The word is on the toolbar, too.
    let effects = || rows(AccessibleRole::Text, "Effects");
    let elsewhere = effects();
    let mut warm = clip(2, 10.0);
    warm.effects = "Warm".into();
    slint::Model::set_row_data(&*clips, 1, warm);
    edit.set_has_effects(true);
    assert!(effects() > elsewhere);
    // They are under their clip, as long, and selected by themselves.
    let (block, under) = (button("Effects: Warm"), button("clip2"));
    assert_eq!(block.absolute_position().x, under.absolute_position().x);
    assert_eq!(block.size().width, under.size().width);
    assert!(block.absolute_position().y >= under.absolute_position().y + under.size().height);
    drag(middle(&block), middle(&block));
    assert_eq!(take(), ["select Effects 2"]);

    // The ruler moves the playhead.
    let ruler = at(start.x + 5.0 * pps, start.y - 9.0);
    drag(ruler, at(ruler.x + pps, ruler.y));
    let seen = take();
    assert!(seen.iter().all(|s| s.starts_with("seek ")), "{seen:?}");
    assert!(seen.last().unwrap().starts_with("seek 6.") || seen.last().unwrap() == "seek 5.9");

    // A selected clip's settings are in the inspector; right-clicked, a clip
    // is selected first, and what is chosen in its menu is done to it.
    find(window, "Speed", AccessibleRole::Slider);
    let right_click = |at: LogicalPosition| {
        for event in [
            WindowEvent::PointerMoved { position: at },
            WindowEvent::PointerPressed {
                position: at,
                button: PointerEventButton::Right,
            },
            WindowEvent::PointerReleased {
                position: at,
                button: PointerEventButton::Right,
            },
        ] {
            window.window().dispatch_event(event);
        }
    };
    let entry = |title: &str| {
        // The open menu is the last thing drawn: the inspector may show the
        // same words.
        let entry = ElementHandle::find_by_accessible_label(window, title)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Text))
            .last()
            .unwrap_or_else(|| panic!("no menu entry {title}"));
        // Where it is in its menu, not in the window.
        entry.mock_single_click(PointerEventButton::Left);
    };
    let clip2 = middle(&button("clip2"));
    right_click(clip2);
    assert_eq!(take(), ["select Clip 2"]);
    entry("Speed");
    entry("2×");
    assert_eq!(take(), ["select Clip 2", "Speed 2.00"]);
    right_click(clip2);
    entry("Mirror");
    assert_eq!(take(), ["select Clip 2", "select Clip 2", "Flip"]);
    let clip1 = middle(&button("clip1"));
    edit.set_inspector_open(false);
    right_click(clip1);
    entry("Colour, sound and more…");
    assert_eq!(take(), ["select Clip 1", "select Clip 1"]);
    assert!(edit.get_inspector_open());
    // The empty timeline, beside the text, offers what can be added.
    right_click(at(start.x + pps, start.y + 54.0 + 29.0 + 10.0));
    entry("Add blur");
    assert_eq!(take(), ["AddBlur"]);

    // Sliders report once; a double click resets.
    let speed = find(window, "Speed", AccessibleRole::Slider);
    let (p, s) = (speed.absolute_position(), speed.size());
    drag(at(p.x + 4.0, p.y + 8.0), at(p.x + s.width - 1.0, p.y + 8.0));
    let seen = take();
    assert!(
        seen.len() == 1 && seen[0].starts_with("Speed 3.9") || seen[0] == "Speed 4.00",
        "{seen:?}"
    );
    // Below the video's shape and quality: folded away, the filters show.
    edit.set_video_open(false);
    find(window, "Warm", AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    // A box shows what the clip is, also after a click: here nothing took it
    // over, then the clip was muted elsewhere, and then another was selected.
    let sound = |id: i32, volume: f32| {
        edit.set_clip(EditClipProps {
            id,
            volume,
            ..Default::default()
        });
        find(window, "Mute", AccessibleRole::Checkbox).accessible_checked()
    };
    assert_eq!(sound(1, 1.0), Some(false));
    find(window, "Mute", AccessibleRole::Checkbox).mock_single_click(PointerEventButton::Left);
    assert_eq!(sound(1, 1.0), Some(false));
    assert_eq!(sound(1, 0.0), Some(true));
    assert_eq!(sound(2, 0.5), Some(false));
    edit.set_video_open(true);
    button("Add a.mp4 to the timeline").mock_single_click(PointerEventButton::Left);
    right_click(clip1);
    entry("Delete");
    assert_eq!(
        take(),
        [
            "Filter 2",
            "Volume 0.00",
            "add 3",
            "select Clip 1",
            "select Clip 1",
            "Delete"
        ]
    );

    // A screen reader presses them, too.
    edit.set_video_open(false);
    for (label, role) in [
        ("Cool", AccessibleRole::RadioButton),
        ("Mute", AccessibleRole::Checkbox),
        ("Add a.mp4 to the timeline", AccessibleRole::Button),
        ("clip2", AccessibleRole::Button),
    ] {
        find(window, label, role).invoke_accessible_default_action();
    }
    find(window, "Speed", AccessibleRole::Slider).invoke_accessible_increment_action();
    assert_eq!(
        take(),
        [
            "Filter 3",
            "Volume 0.00",
            "add 3",
            "select Clip 2",
            "Speed 0.25"
        ]
    );
    edit.set_video_open(true);

    // Keys work wherever the mouse was last; typing a text takes them.
    let empty = at(start.x + 5.0 * pps, start.y - 9.0);
    drag(empty, empty);
    take();
    type_text(window, " sio");
    press_ctrl(window, "z");
    press_ctrl(window, "y");
    // The same keys with an Arabic keyboard.
    press_ctrl(window, "ئ");
    press_ctrl(window, "غ");
    // Ctrl+Shift+Z, where an Arabic keyboard writes ~ with Shift.
    use slint::platform::Key::{Control, Shift};
    press_with(window, &[Control, Shift], "Z");
    press_with(window, &[Control, Shift], "~");
    for key in [
        slint::platform::Key::Delete,
        slint::platform::Key::LeftArrow,
        slint::platform::Key::RightArrow,
    ] {
        type_text(window, &slint::SharedString::from(key));
    }
    let expected = [
        EditCommand::Play,
        EditCommand::Split,
        EditCommand::TrimStart,
        EditCommand::TrimEnd,
        EditCommand::Undo,
        EditCommand::Redo,
        EditCommand::Undo,
        EditCommand::Redo,
        EditCommand::Redo,
        EditCommand::Redo,
        EditCommand::Delete,
        EditCommand::StepBack,
        EditCommand::StepForward,
    ];
    assert_eq!(take(), expected.map(|c| format!("{c:?}")));
    // Seen closely, the end of a long clip has its pictures and its times
    // too, and only what is in view is made.
    clips.set_vec(vec![EditClipView {
        length: 20.0,
        ..clip(1, 0.0)
    }]);
    edit.set_zoom(24.0);
    edit.set_position(19.9);
    drag(empty, empty);
    take();
    let long = button("clip1");
    let end = long.absolute_position().x + long.size().width;
    assert!(long.size().width > 200.0 * 88.0, "{}", long.size().width);
    let timeline = ElementHandle::find_by_element_type_name(window, "EditTimeline")
        .next()
        .unwrap();
    let right = timeline.absolute_position().x + timeline.size().width;
    assert!(end <= right, "scrolled to its end: {end} of {right}");
    let across = |id: &str| -> Vec<(f32, f32)> {
        ElementHandle::find_by_element_id(window, id)
            .map(|e| {
                let from = e.absolute_position().x;
                (from, from + e.size().width)
            })
            .collect()
    };
    let pictures = across("ClipBlock::picture");
    let last = pictures.iter().map(|p| p.1).fold(f32::MIN, f32::max);
    assert!((last - end).abs() < 2.0, "{last} of {end}");
    assert!(pictures.len() < 24, "{}", pictures.len());
    let marks = across("EditTimeline::tick");
    let last = marks.iter().map(|m| m.0).fold(f32::MIN, f32::max);
    assert!((last - end).abs() < 4.0, "{last} of {end}");
    assert!(marks.len() < 60, "{}", marks.len());
    edit.set_position(0.0);
    edit.set_zoom(1.0);
    clips.set_vec(vec![clip(1, 0.0), clip(2, 10.0)]);

    // A text is typed in its box on the video, its words chosen at first;
    // Esc ends that.
    edit.set_typing(7);
    find(window, "Text", AccessibleRole::TextInput);
    type_text(window, "is");
    assert_eq!(take(), ["type 7 i", "type 7 is"]);
    type_text(
        window,
        &slint::SharedString::from(slint::platform::Key::Escape),
    );
    assert_eq!(take(), ["stop typing"]);
    edit.set_typing(0);

    // A saved video is announced elsewhere, with a way to it.
    ui.set_notice(NoticeView {
        shown: true,
        title: "Saved".into(),
        detail: "clip.mp4".into(),
        has_path: true,
        in_edit: true,
        ..Default::default()
    });
    assert!(find_all(window, "Open Edit", AccessibleRole::Button).is_empty());
    show(&ui, AppModeKind::Download);
    let modes: Rc<RefCell<Vec<AppModeKind>>> = Rc::default();
    let seen = modes.clone();
    ui.on_set_mode(move |mode| seen.borrow_mut().push(mode));
    button("Open Edit").mock_single_click(PointerEventButton::Left);
    assert_eq!(*modes.borrow(), [AppModeKind::Edit]);
    let told: Rc<RefCell<Vec<&str>>> = Rc::default();
    let seen = told.clone();
    ui.on_show_notice_in_folder(move || seen.borrow_mut().push("folder"));
    let seen = told.clone();
    ui.on_dismiss_notice(move || seen.borrow_mut().push("dismiss"));
    button("Show in folder").mock_single_click(PointerEventButton::Left);
    button("Dismiss").mock_single_click(PointerEventButton::Left);
    assert_eq!(*told.borrow(), ["folder", "dismiss"]);
}

/// Who is heard, who is only seen, and what is sure about them are apart.
fn director_results(window: &AppWindow, director: &DirectorUi) {
    let click = |label: &str| {
        find(window, label, AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    };
    let there = |label: &str, role| !find_all(window, label, role).is_empty();
    let counts = [("2", "speakers"), ("3", "detected people")];
    let counts = counts.map(|(value, label)| DirectorFactView {
        label: label.into(),
        value: value.into(),
    });
    director.set_counts(ModelRc::new(VecModel::from(counts.to_vec())));
    assert!(there("2 speakers", AccessibleRole::Text));
    assert!(there("3 detected people", AccessibleRole::Text));
    // Who isn't heard waits in a part of their own, which is closed.
    assert!(there("Name of Speaker A", AccessibleRole::TextInput));
    assert!(!there("Name of Face C", AccessibleRole::TextInput));
    click("Other detected faces (1)");
    assert!(there("Name of Face C", AccessibleRole::TextInput));
    click("Other detected faces (1)");
    assert!(!there("Name of Face C", AccessibleRole::TextInput));
    // Each measure says a word, and what it means when it is asked.
    let measure = |label: &str, level, word: &str| DirectorMeasureView {
        label: label.into(),
        level,
        word: word.into(),
        number: "0.57".into(),
        value: 0.57,
        about: format!("What {label} means").into(),
    };
    director.set_measures(ModelRc::new(VecModel::from(vec![
        measure("Voice separation", DirectorLevel::High, "High"),
        measure(
            "Voice-to-face association",
            DirectorLevel::Moderate,
            "Moderate",
        ),
    ])));
    assert!(there("Voice separation: High", AccessibleRole::Button));
    let asked = "Voice-to-face association: Moderate";
    let row = find(window, asked, AccessibleRole::Button);
    assert_eq!(
        row.accessible_description().as_deref(),
        Some("What Voice-to-face association means")
    );
    let number = || there("Measured: 0.57", AccessibleRole::Text);
    assert!(!number());
    click(asked);
    assert!(number());
    click(asked);
    click("How sure it is");
    assert!(!there(asked, AccessibleRole::Button));
    click("How sure it is");
}

/// The timeline is enlarged, moved along and read with the mouse.
fn director_timeline(window: &AppWindow, director: &DirectorUi, take: &dyn Fn() -> Vec<String>) {
    let click = |label: &str| {
        find(window, label, AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    };
    let shot = |id: i32| {
        let label = format!("Camera {id}, Who {id}");
        let found = find(window, &label, AccessibleRole::Button);
        (found.absolute_position(), found.size())
    };
    let wheel = |at: slint::LogicalPosition, x: f32, y: f32| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerMoved { position: at });
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: at,
                delta_x: x,
                delta_y: y,
            });
    };
    let fitted = shot(2);
    // Ctrl and the wheel enlarge what is under the pointer, where it is.
    let at = slint::LogicalPosition::new(
        fitted.0.x + fitted.1.width / 2.0,
        fitted.0.y + fitted.1.height / 2.0,
    );
    let control: slint::SharedString = slint::platform::Key::Control.into();
    let text = control.clone();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text });
    for _ in 0..4 {
        wheel(at, 0.0, 60.0);
    }
    let text = control;
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    let zoom = director.get_zoom();
    assert!((zoom - 1.25f32.powi(4)).abs() < 0.01, "{zoom}");
    let near = shot(2);
    assert!((near.1.width / fitted.1.width - zoom).abs() < 0.1);
    let middle = near.0.x + near.1.width / 2.0;
    assert!((middle - at.x).abs() < 6.0, "{middle}, not {}", at.x);
    // The wheel alone moves along.
    wheel(at, 0.0, -80.0);
    assert!((shot(2).0.x - (near.0.x - 80.0)).abs() < 1.0);
    click("Show the whole recording");
    assert_eq!(director.get_zoom(), 1.0);
    assert!((shot(2).0.x - fitted.0.x).abs() < 1.0);
    // The selected one is brought near, in the middle.
    director.set_shot(DirectorShotProps {
        there: true,
        id: 3,
        from: 20.0,
        length: 10.0,
        ..Default::default()
    });
    click("Zoom to the selected shot");
    assert!((director.get_zoom() - 1.5).abs() < 0.01);
    assert!(shot(3).1.width > fitted.1.width * 1.4);
    click("Show the whole recording");
    director.set_shot(DirectorShotProps::default());
    assert!(take().is_empty(), "nothing of it changes a shot");

    // Uncertain parts are marked, and gone through.
    let next = "Go to the next uncertain part";
    assert!(find_all(window, next, AccessibleRole::Button).is_empty());
    let doubt = DirectorDoubtView {
        start: 12.0,
        length: 4.0,
    };
    director.set_doubts(ModelRc::new(VecModel::from(vec![doubt])));
    click(next);
    assert_eq!(take(), ["NextDoubt"]);

    // What a shot is, once the pointer rests on it.
    let at = slint::LogicalPosition::new(
        fitted.0.x + fitted.1.width / 2.0,
        fitted.0.y + fitted.1.height / 2.0,
    );
    let told = || {
        let found = ElementHandle::find_by_element_type_name(window, "WideTip");
        found.count()
    };
    let before = told();
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
    slint::platform::update_timers_and_animations();
    assert_eq!(told(), before + 1);
    let away = slint::LogicalPosition::new(at.x, 5.0);
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: away });
    slint::platform::update_timers_and_animations();
    assert_eq!(told(), before);
}

/// Everything in Speaker View is done with the mouse or the keyboard and
/// reported once, and a control shows what Rust says, not what was clicked.
fn director_interactions(window: &AppWindow) {
    window
        .window()
        .set_size(slint::LogicalSize::new(1400.0, 1300.0));
    let ui = window.global::<UiState>();
    let director = window.global::<DirectorUi>();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let take = || log.borrow_mut().split_off(0);
    let note = || {
        let log = log.clone();
        move |entry: String| log.borrow_mut().push(entry)
    };
    let n = note();
    director.on_do(move |c| n(format!("{c:?}")));
    let n = note();
    director.on_choose(move |c, i| n(format!("{c:?} {i}")));
    let n = note();
    director.on_enable_camera(move |id, on| n(format!("show {id} {on}")));
    let n = note();
    director.on_set_master(move |id| n(format!("master {id}")));
    let n = note();
    director.on_set_start(move |id, text| n(format!("start {id} {text}")));
    let n = note();
    director.on_name_person(move |id, name| n(format!("name {id} {name}")));
    let n = note();
    director.on_seek(move |t| n(format!("seek {t:.1}")));
    let n = note();
    director.on_select(move |id| n(format!("select {id}")));
    let n = note();
    director.on_show_person(move |id| n(format!("person {id}")));
    let n = note();
    director.on_set_glide(move |id, on| n(format!("glide {id} {on}")));
    let n = note();
    director.on_move_start(move |id, at, on| n(format!("edge {id} {at:.1} {on}")));
    let n = note();
    director.on_move_frame(move |r, on| {
        n(format!("frame {:.2} {:.2} {:.2} {on}", r.x, r.y, r.height));
    });
    let n = note();
    director.on_set_time(move |id, end, text| n(format!("time {id} {end} {text}")));
    let n = note();
    director.on_give_face(move |track, owner| n(format!("face {track} {owner}")));
    director.on_about_shot(|id| format!("About shot {id}").into());
    let n = note();
    director.on_set_by_hand(move |on| n(format!("by hand {on}")));

    show(&ui, AppModeKind::Director);
    director.set_preview_text("Open a podcast to start".into());
    let click = |label: &str, role: AccessibleRole| {
        find(window, label, role).mock_single_click(PointerEventButton::Left);
    };
    click("Open a podcast", AccessibleRole::Button);
    assert_eq!(take(), ["AddVideo"]);
    assert!(find_all(window, "Analyse video", AccessibleRole::Button)[0]
        .accessible_enabled()
        .is_some_and(|on| !on));

    let camera = |number: i32| DirectorCameraView {
        id: number,
        number,
        name: format!("camera{number}.mp4").into(),
        master: number == 1,
        enabled: true,
        start: "4.37".into(),
        ..Default::default()
    };
    director.set_several(true);
    director.set_cameras(ModelRc::new(VecModel::from(vec![camera(1), camera(2)])));
    director.set_options(DirectorOptions {
        speakers: true,
        ..Default::default()
    });
    click("Analyse video", AccessibleRole::Button);
    click("Speaker detection", AccessibleRole::Checkbox);
    click("4:5", AccessibleRole::Tab);
    assert_eq!(take(), ["Analyze", "Speakers 0", "Shape 1"]);
    // Nothing took the change over: it still shows what is.
    let checked = |label: &str| find(window, label, AccessibleRole::Checkbox).accessible_checked();
    assert_eq!(checked("Speaker detection"), Some(true));
    click("Show camera 2", AccessibleRole::Checkbox);
    click("Use the sound of camera 2", AccessibleRole::Checkbox);
    assert_eq!(take(), ["show 2 false", "master 2"]);
    assert_eq!(checked("Show camera 2"), Some(true));
    assert_eq!(checked("Use the sound of camera 2"), Some(false));
    let mut cameras = vec![camera(1), camera(2)];
    cameras[1].enabled = false;
    director.set_cameras(ModelRc::new(VecModel::from(cameras)));
    assert_eq!(checked("Show camera 2"), Some(false));

    // A time is told once it is typed, with Enter or by leaving the field.
    let field = find(
        window,
        "When camera 2 starts, in seconds",
        AccessibleRole::TextInput,
    );
    field.mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "a");
    type_text(window, "12.5");
    assert!(take().is_empty());
    type_text(window, "\n");
    assert_eq!(take(), ["start 2 12.5"]);

    director.set_preview_text("".into());

    // Analyzed: two people who speak, one who listens, and three shots.
    director.set_analyzed(true);
    let tone = slint::Color::from_rgb_u8(14, 116, 144);
    let person = |id: i32, name: &str| DirectorSpeakerView {
        id,
        placeholder: name.into(),
        tone,
        shown: id == 1,
        face: "No face was matched to this voice".into(),
        match_word: "No face".into(),
        ..Default::default()
    };
    let people = vec![person(1, "Speaker A"), person(2, "Speaker B")];
    director.set_speakers(ModelRc::new(VecModel::from(people)));
    director.set_onlookers(ModelRc::new(VecModel::from(vec![DirectorOnlookerView {
        id: 3,
        placeholder: "Face C".into(),
        detail: "Not heard speaking · seen for 0:12.0".into(),
        tone,
        ..Default::default()
    }])));
    director_results(window, &director);
    let name = find(window, "Name of Speaker B", AccessibleRole::TextInput);
    name.mock_single_click(PointerEventButton::Left);
    type_text(window, "سارة");
    assert!(take().is_empty());
    click("Name of Speaker A", AccessibleRole::TextInput);
    assert_eq!(take(), ["name 2 سارة"], "left without Enter");

    director.set_total(30.0);
    director.set_position(12.0);
    let shot = |id: i32| DirectorShotView {
        id,
        start: (id - 1) as f32 * 10.0,
        length: 10.0,
        camera: format!("Camera {id}").into(),
        who: format!("Who {id}").into(),
        tone,
        first: id == 1,
        ..Default::default()
    };
    director.set_shots(ModelRc::new(VecModel::from(vec![
        shot(1),
        shot(2),
        shot(3),
    ])));
    director.set_turns(ModelRc::new(VecModel::from(vec![DirectorTurnView {
        name: "Speaker A".into(),
        start: 0.0,
        length: 10.0,
        row: 0,
        tone,
    }])));
    director_timeline(window, &director, &take);
    let second = find(window, "Camera 2, Who 2", AccessibleRole::Button);
    second.mock_single_click(PointerEventButton::Left);
    assert_eq!(take(), ["select 2"]);
    let (at, size) = (second.absolute_position(), second.size());
    let middle = |x: f32, y: f32| slint::LogicalPosition::new(x, y);
    let drag = |from: slint::LogicalPosition, to: slint::LogicalPosition| {
        let button = PointerEventButton::Left;
        let events = [
            WindowEvent::PointerMoved { position: from },
            WindowEvent::PointerPressed {
                position: from,
                button,
            },
            WindowEvent::PointerMoved {
                position: middle((from.x + to.x) / 2.0, (from.y + to.y) / 2.0),
            },
            WindowEvent::PointerMoved { position: to },
            WindowEvent::PointerReleased {
                position: to,
                button,
            },
        ];
        for event in events {
            window.window().dispatch_event(event);
        }
    };
    // Without permission its edge is only part of it.
    let y = at.y + size.height / 2.0;
    drag(
        middle(at.x + 1.0, y),
        middle(at.x + 1.0 + size.width / 5.0, y),
    );
    assert!(take().iter().all(|entry| !entry.starts_with("edge")));
    director.set_edits(true);
    director.set_can_edit(true);
    drag(
        middle(at.x + 1.0, y),
        middle(at.x + 1.0 + size.width / 5.0, y),
    );
    assert_eq!(take(), ["edge 2 11.0 false", "edge 2 12.0 true"]);
    click("Glide to Who 3", AccessibleRole::Button);
    assert_eq!(take(), ["select 3", "glide 3 true"]);

    // The shot's panel, and its frame on the picture.
    director.set_tab(1);
    let props = || DirectorShotProps {
        there: true,
        id: 2,
        here: true,
        one_frame: true,
        can_glide: true,
        can_join: true,
        from: 10.0,
        length: 10.0,
        start: "0:10.0".into(),
        end: "0:20.0".into(),
        ..Default::default()
    };
    director.set_shot(props());
    // When it starts and ends is typed; the last one ends with the video.
    let started = find(window, "When this shot starts", AccessibleRole::TextInput);
    started.mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "a");
    type_text(window, "0:12.5\n");
    let ended = find(window, "When this shot ends", AccessibleRole::TextInput);
    ended.mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "a");
    type_text(window, "22\n");
    assert_eq!(take(), ["time 2 false 0:12.5", "time 2 true 22"]);
    director.set_shot(DirectorShotProps {
        can_join: false,
        ..props()
    });
    let ended = find(window, "When this shot ends", AccessibleRole::TextInput);
    assert_eq!(ended.accessible_enabled(), Some(false));
    director.set_shot(props());
    // Somebody who only listens can be shown too, but isn't offered first.
    assert!(find_all(window, "Face C", AccessibleRole::Checkbox)
        .iter()
        .all(|chip| chip.size().height < 1.0));
    click("Somebody who isn't heard", AccessibleRole::Button);
    click("Face C", AccessibleRole::Checkbox);
    assert_eq!(take(), ["person 3"]);
    director.set_others_open(false);
    click("Speaker B", AccessibleRole::Checkbox);
    click("Glide into this shot", AccessibleRole::Checkbox);
    click(
        "The frame moves from the playhead on",
        AccessibleRole::Button,
    );
    assert_eq!(take(), ["person 2", "glide 2 true", "AddKey"]);
    director.set_has_frame(true);
    let whole = StudioRectView {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    director.set_panes(ModelRc::new(VecModel::from(vec![DirectorPaneView {
        place: whole,
        crop: rect(0.1, 0.2, 0.25, 0.5),
    }])));
    director.set_faces(ModelRc::new(VecModel::from(vec![DirectorFaceView {
        label: "Speaker A".into(),
        speaks: true,
        known: true,
        x: 0.6,
        y: 0.3,
        width: 0.1,
        height: 0.2,
        tone,
        track: 7,
        owner: 1,
    }])));
    assert_eq!(
        find_all(window, "Speaker A speaks", AccessibleRole::Image).len(),
        1
    );
    // Whose face it is can be said.
    let owners = ["No speaker", "Speaker A", "Speaker B"].map(slint::SharedString::from);
    director.set_owners(ModelRc::new(VecModel::from(owners.to_vec())));
    let whose = "Whose face number 1 in the picture is";
    let whose = find(window, whose, AccessibleRole::Combobox);
    assert_eq!(whose.accessible_value().as_deref(), Some("Speaker A"));
    whose.mock_single_click(PointerEventButton::Left);
    for key in [
        slint::platform::Key::DownArrow,
        slint::platform::Key::Return,
    ] {
        type_text(window, slint::SharedString::from(key).as_str());
    }
    assert_eq!(take(), ["face 7 2"]);
    let frame = find(window, "The frame of the result", AccessibleRole::Button);
    let (at, size) = (frame.absolute_position(), frame.size());
    let from = middle(at.x + size.width / 2.0, at.y + size.height / 2.0);
    // Half its width to the right: an eighth of the picture.
    drag(from, middle(from.x + size.width / 2.0, from.y));
    let moved = take();
    assert_eq!(moved.len(), 2, "{moved:?}");
    assert!(
        moved[0].ends_with("false") && moved[1].starts_with("frame 0.2"),
        "{moved:?}"
    );
    assert!(moved[1].ends_with("0.20 0.50 true"), "{moved:?}");

    // Who decides, and the toolbar.
    click("Manual", AccessibleRole::Tab);
    click("Split (S)", AccessibleRole::Button);
    click("Bring back the automatic shots", AccessibleRole::Button);
    assert_eq!(take(), ["by hand true", "Split", "Reset"]);
    for button in find_all(window, "Export", AccessibleRole::Button) {
        button.mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(take(), ["Render"]);
    assert_eq!(director.get_tab(), 2, "its progress is shown");
    show(&ui, AppModeKind::Clip);
}
