//! Drives the real Slint UI headlessly with Slint's testing backend: clicks
//! and key presses go through the same element tree and focus handling as on
//! a desktop, without needing a display.
//!
//! One test function only: the testing platform is process-global.

use std::cell::RefCell;
use std::rc::Rc;

use cliptera::ui::{
    AppModeKind, AppWindow, EditAssetView, EditClipView, EditCommand, EditKind, EditMusicView,
    EditOverlayView, EditTextView, EditUi, LoadingView, NoticeView, SubtitleCheck,
    SubtitleLineView, ThemeMode, UiState,
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::ComponentHandle;
use slint::Model;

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
    let control: slint::SharedString = slint::platform::Key::Control.into();
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: control.clone(),
    });
    type_text(window, key);
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: control });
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

    // The welcome screen takes typing, blocks the page and closes on save.
    ui.set_username_prompt(true);
    let names = Rc::new(RefCell::new(Vec::new()));
    let saved = names.clone();
    ui.on_set_username(move |name| saved.borrow_mut().push(name.to_string()));
    let skipped = Rc::new(RefCell::new(0));
    let skips = skipped.clone();
    ui.on_skip_username(move || *skips.borrow_mut() += 1);
    find(&window, "Your username", AccessibleRole::TextInput)
        .mock_single_click(PointerEventButton::Left);
    type_text(&window, "@me");
    find(&window, "Save username", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*names.borrow(), vec!["@me"]);
    assert!(!ui.get_username_prompt());
    // Reopened from Settings to change it: starts from the saved name;
    // Escape keeps it.
    ui.set_username("@me".into());
    show(&ui, AppModeKind::Settings);
    find(&window, "Username", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert!(ui.get_username_prompt());
    find(&window, "Your username", AccessibleRole::TextInput)
        .mock_single_click(PointerEventButton::Left);
    press_ctrl(&window, "1");
    assert!(modes.borrow().is_empty(), "shortcuts wait for the screen");
    let escape: slint::SharedString = slint::platform::Key::Escape.into();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: escape });
    assert_eq!(*skipped.borrow(), 1);
    assert!(!ui.get_username_prompt());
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
    let crop = Rc::new(RefCell::new(None));
    let captured = crop.clone();
    ui.on_set_studio_crop(move |x, y, w, h| *captured.borrow_mut() = Some((x, y, w, h)));
    let preview = ElementHandle::find_by_element_id(&window, "StudioPage::preview")
        .next()
        .unwrap();
    let pos = preview.absolute_position();
    let size = preview.size();
    let start = slint::LogicalPosition::new(pos.x + size.width * 0.5, pos.y + size.height * 0.5);
    let end = slint::LogicalPosition::new(pos.x + size.width * 0.7, pos.y + size.height * 0.7);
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
    let (x, y, w, h) = crop.borrow().unwrap();
    assert!(
        (x - 0.5).abs() < 0.02
            && (y - 0.5).abs() < 0.02
            && (w - 0.2).abs() < 0.02
            && (h - 0.2).abs() < 0.02
    );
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
    find(&window, "Adjust webcam", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(*captures.borrow(), 1);
    *crop.borrow_mut() = None;
    modes.borrow_mut().clear();
    ui.set_studio_crop_x(0.25);
    ui.set_studio_crop_y(0.25);
    ui.set_studio_crop_width(0.25);
    ui.set_studio_crop_height(0.25);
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

    // Auto Cut: local videos only, one button.
    show(&ui, AppModeKind::Auto);
    ui.set_auto_can_start(true);
    let events = actions.clone();
    ui.on_auto_start(move || events.borrow_mut().push("auto cut"));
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
    find(&window, "Auto cut", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(actions.borrow().last(), Some(&"auto cut"));
    find(&window, "Open video", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
    assert_eq!(actions.borrow().last(), Some(&"open local"));
    assert_eq!(
        ElementHandle::find_by_accessible_label(&window, "Source URL").count(),
        0
    );

    subtitle_check_interactions(&window);
    settings_interactions(&window, &modes);
    edit_interactions(&window);
}

/// Auto Cut's subtitle check: written on request, then corrected line by
/// line.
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

    // The real words, typed or pasted, go to the app as they change, and
    // what it did is shown under them. The box is there whenever subtitles
    // are wanted, and not while a cut runs.
    let options = ui.get_auto_options();
    let mut wanted = options.clone();
    wanted.subtitles = true;
    ui.set_auto_options(wanted);
    let typed = Rc::new(RefCell::new(Vec::new()));
    let seen = typed.clone();
    ui.on_auto_real_text_edited(move |text| seen.borrow_mut().push(text.to_string()));
    let real = || find(window, "Real words", AccessibleRole::TextInput);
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
    assert!(find_all(window, "Real words", AccessibleRole::TextInput).is_empty());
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

/// The loading screen covers the window until Rust takes it away: no click
/// or key reaches the page behind it, and then the keyboard is the page's.
fn loading_interactions(window: &AppWindow, modes: &RefCell<Vec<AppModeKind>>) {
    let ui = window.global::<UiState>();
    let screen = || ElementHandle::find_by_element_id(window, "AppWindow::loading").count();
    assert_eq!(screen(), 0, "only while Cliptera starts");
    ui.set_version("0.1.0 Beta 1.2".into());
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
    for text in ["Starting Cliptera…", "0.1.0 Beta 1.2"] {
        assert!(
            !find_all(window, text, AccessibleRole::Text).is_empty(),
            "{text}"
        );
    }
    find_all(window, "Download", AccessibleRole::Tab)[0]
        .mock_single_click(PointerEventButton::Left);
    press_ctrl(window, "3");
    assert!(modes.borrow().is_empty(), "nothing reaches the page yet");

    // Ready: it fades out, still in the way, until it is gone.
    ui.set_loading(LoadingView {
        shown: true,
        leaving: true,
        progress: 1.0,
        step: "Ready".into(),
    });
    press_ctrl(window, "3");
    assert!(modes.borrow().is_empty());
    ui.set_loading(LoadingView::default());
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(screen(), 0);
    press_ctrl(window, "3");
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Record]);
    find_all(window, "Download", AccessibleRole::Tab)[0]
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(modes.borrow_mut().split_off(0), vec![AppModeKind::Download]);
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

    // General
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
        size: 0.1,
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

    // The ruler moves the playhead.
    let start = button("clip1").absolute_position();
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
