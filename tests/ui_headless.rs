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
    AppModeKind, AppWindow, EditAssetView, EditClipView, EditCommand, EditKind, EditMusicView,
    EditOverlayView, EditTextView, EditUi, LoadingView, NoticeView, SettingsSection, StudioCamView,
    StudioHitView, StudioRectView, SubtitleCheck, SubtitleLineView, ThemeMode, UiState,
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::Model;
use slint::{ComponentHandle, ModelRc, VecModel};

/// A webcam's handles as the 9:16 page numbers them.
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

    // Typing into the Source URL field reports every edit.
    find(&window, "Source URL", AccessibleRole::TextInput)
        .mock_single_click(PointerEventButton::Left);
    type_text(&window, "youtu.be/abc");
    assert_eq!(*edited.borrow(), "youtu.be/abc");

    // Shortcuts work while typing in a field and type nothing into it.
    let shown = |label: &str| !find_all(&window, label, AccessibleRole::Button).is_empty();
    assert!(shown("Hide sidebar (Ctrl+B)"));
    press_ctrl(&window, "b");
    assert!(shown("Show sidebar (Ctrl+B)"));
    press_ctrl(&window, "b");
    assert!(shown("Hide sidebar (Ctrl+B)"));
    // Ctrl+J showed the Live Terminal, which is gone: it types nothing.
    press_ctrl(&window, "j");
    for key in ["1", "2", "3", "4", "5", "6"] {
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
    find(&window, "Paste link and validate", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*edited.borrow(), "youtu.be/abc");
    assert_eq!(*validations.borrow(), 0, "not a link that can be validated");

    // Enter validates only when Rust says the URL can be validated.
    type_text(&window, "\n");
    assert_eq!(*validations.borrow(), 0);
    ui.set_can_validate(true);
    type_text(&window, "\n");
    assert_eq!(*validations.borrow(), 1);

    // The Validate button is a real button; disabled until allowed.
    ui.set_can_validate(false);
    find(&window, "Validate", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(*validations.borrow(), 1);
    ui.set_can_validate(true);
    find(&window, "Validate", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(*validations.borrow(), 2);

    // Clip rendering actions without a backend stay disabled. Playback
    // controls live inside the preview and are only present when media is
    // actually loaded, so there is no standalone Pause button here.
    for label in ["Start Clip", "Stop / Cancel"] {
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

    // Sidebar and top tabs both switch mode through the same callback.
    let tabs = find_all(&window, "9:16", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 2, "sidebar item and top tab");
    for tab in &tabs {
        tab.mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(
        *modes.borrow(),
        vec![AppModeKind::Studio, AppModeKind::Studio]
    );
    let mut timeline = ui.get_timeline();
    timeline.active = true;
    timeline.has_duration = true;
    timeline.selectable = true;
    timeline.has_selection = true;
    timeline.start_fraction = 0.2;
    timeline.end_fraction = 0.8;
    ui.set_timeline(timeline);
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
    find(&window, "Stop & Save", AccessibleRole::Button)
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
        },
        StudioCamView {
            crop: rect(0.7, 0.1, 0.2, 0.2),
            place: rect(0.5, 0.0, 0.5, 0.25),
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

    // Convey: local videos only, one button.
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
        ElementHandle::find_by_accessible_label(&window, "Source URL").count(),
        0
    );

    subtitle_check_interactions(&window);
    settings_interactions(&window, &modes);
    edit_interactions(&window);
    shortcut_interactions(&window);
}

/// Convey's subtitles: Song or Podcast, and the check, written on request,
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
}

/// Every key in the shortcuts list does what the list says, on the pages it
/// names: the player's wherever a video plays but Edit, the Clip Range's on
/// Clip, and on 9:16 unless the stream is live, Edit's own on Edit, and none in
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
    // 9:16.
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

    // Only in the sidebar, not among the tabs at the top; Ctrl+, opens it
    // from anywhere.
    let tabs = find_all(window, "Settings", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 1, "only the sidebar item");
    assert!(tabs[0].absolute_position().x < 236.0, "in the sidebar");
    tabs[0].mock_single_click(PointerEventButton::Left);
    press_ctrl(window, ",");
    assert_eq!(
        modes.borrow_mut().split_off(0),
        vec![AppModeKind::Settings; 2]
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

    // Each page's own: 9:16's webcam corners, and its page a click away. The
    // window is tall enough to show a whole section: what is scrolled out of
    // view can't be found.
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1600.0));
    section("9:16");
    let corners = Rc::new(RefCell::new(Vec::new()));
    let set = corners.clone();
    ui.on_set_studio_rounded(move |rounded| set.borrow_mut().push(rounded));
    for name in ["Rounded", "Sharp"] {
        find(window, name, AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(*corners.borrow(), [true, false]);
    find(window, "Open 9:16", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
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

    // Convey's subtitles: the background behind them, and their own fonts.
    section("Convey");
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
    find(window, "Open Convey", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(modes.borrow_mut().split_off(0), [AppModeKind::Auto]);
    section("About");
    find(
        window,
        "Check for updates automatically",
        AccessibleRole::Checkbox,
    );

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
    edit.on_time_text_item(move |id, a, b| n(format!("time {id} {a:.1} {b:.1}")));
    let n = note();
    edit.on_move_text(move |id, x, y| n(format!("place {id} {x:.2} {y:.2}")));
    let n = note();
    edit.on_set_number(move |number, v| n(format!("{number:?} {v:.2}")));
    let n = note();
    edit.on_set_choice(move |choice, i| n(format!("{choice:?} {i}")));
    let n = note();
    edit.on_place(move |id| n(format!("add {id}")));
    let n = note();
    edit.on_text_edited(move |text| n(format!("text {text}")));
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
    edit.set_overlays(ModelRc::new(VecModel::from(vec![EditOverlayView {
        id: 7,
        text: "hello".into(),
        x: 0.5,
        y: 0.5,
        letters: 0.1 * 0.62,
        family: "Montserrat ExtraBold".into(),
        em: 1.0 / 0.7,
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
    edit.set_total(20.0);
    show(&ui, AppModeKind::Edit);
    // Lays the page out.
    let button = |label: &str| find(window, label, AccessibleRole::Button);
    button("Split (S)");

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
    let seen = take();
    assert_eq!(seen[0], "select Text 7");
    assert!(
        seen[1].starts_with("time 7 6.") || seen[1].starts_with("time 7 5.9"),
        "{seen:?}"
    );
    let overlay = button("Text: hello");
    let canvas = ElementHandle::find_by_element_id(window, "EditPreview::canvas")
        .next()
        .unwrap();
    let from = middle(&overlay);
    drag(from, at(from.x, from.y - canvas.size().height * 0.25));
    let seen = take();
    assert_eq!(seen, ["select Text 7", "place 7 0.50 0.25"]);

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

    // The ruler moves the playhead.
    let ruler = at(start.x + 5.0 * pps, start.y - 9.0);
    drag(ruler, at(ruler.x + pps, ruler.y));
    let seen = take();
    assert!(seen.iter().all(|s| s.starts_with("seek ")), "{seen:?}");
    assert!(seen.last().unwrap().starts_with("seek 6.") || seen.last().unwrap() == "seek 5.9");

    // Sliders report once; a double click resets.
    let speed = find(window, "Speed", AccessibleRole::Slider);
    let (p, s) = (speed.absolute_position(), speed.size());
    drag(at(p.x + 4.0, p.y + 8.0), at(p.x + s.width - 1.0, p.y + 8.0));
    let seen = take();
    assert!(
        seen.len() == 1 && seen[0].starts_with("Speed 3.9") || seen[0] == "Speed 4.00",
        "{seen:?}"
    );
    find(window, "Warm", AccessibleRole::RadioButton).mock_single_click(PointerEventButton::Left);
    button("Add a.mp4 to the timeline").mock_single_click(PointerEventButton::Left);
    button("Delete (Del)").mock_single_click(PointerEventButton::Left);
    assert_eq!(take(), ["Filter 2", "add 3", "Delete"]);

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
    edit.set_kind(EditKind::Text);
    find(window, "Text", AccessibleRole::TextInput).mock_single_click(PointerEventButton::Left);
    type_text(window, "is");
    assert_eq!(take(), ["text i", "text is"]);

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
