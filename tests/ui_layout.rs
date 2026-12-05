use cliptera::domain::fonts::{ArabicFont, LatinFont};
use cliptera::ui::{
    AppModeKind, AppWindow, AutoOptionsView, DockView, EditAssetView, EditClipProps, EditClipView,
    EditKind, EditMusicView, EditOverlayView, EditTextProps, EditTextView, EditUi, FontView,
    NoticeView, QuitView, SettingsSection, StudioCamView, StudioRectView, SubtitleCheck,
    SubtitleLineView, Theme, ThemeMode, UiState, UpdateStage, UpdateView,
};
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, ElementQuery, TestingBackend, TestingBackendOptions,
};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedPixelBuffer, VecModel};

/// Writes a PPM screenshot when `CLIPTERA_UI_CAPTURE_DIR` is set.
fn capture(snapshot: &slint::SharedPixelBuffer<slint::Rgba8Pixel>, name: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let path = std::path::Path::new(&dir).join(format!("{name}.ppm"));
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    write!(
        file,
        "P6\n{} {}\n255\n",
        snapshot.width(),
        snapshot.height()
    )
    .unwrap();
    for pixel in snapshot.as_slice() {
        file.write_all(&[pixel.r, pixel.g, pixel.b]).unwrap();
    }
}

/// A picture whose colour tells where it is from.
fn picture(hue: u8, w: u32, h: u32) -> Image {
    let mut buffer = SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        *pixel = slint::Rgba8Pixel::new(hue, (x * 200 / w) as u8, (y * 200 / h) as u8, 255);
    }
    Image::from_rgba8(buffer)
}

fn button(window: &AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("no {label}"))
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> StudioRectView {
    StudioRectView {
        x,
        y,
        width,
        height,
    }
}

/// The pictures of a card of Settings, components of type `picture`, are
/// drawn inside it.
fn pictured(window: &AppWindow, label: &str, picture: &str) {
    let card = ElementHandle::find_by_accessible_label(window, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
        .unwrap_or_else(|| panic!("no {label}"));
    let (at, size) = (card.absolute_position(), card.size());
    let drawn = card.query_descendants().match_type_name(picture).find_all();
    assert!(!drawn.is_empty(), "no {picture} in {label}");
    for element in drawn {
        let (from, extent) = (element.absolute_position(), element.size());
        assert!(
            from.x >= at.x - 0.5
                && from.y >= at.y - 0.5
                && from.x + extent.width <= at.x + size.width + 0.5
                && from.y + extent.height <= at.y + size.height + 0.5,
            "{picture} of {label} at {from:?} {extent:?}, the card at {at:?} {size:?}"
        );
    }
}

/// A control's whole box is inside a window `width` by `height`.
fn fits(window: &AppWindow, label: &str, role: AccessibleRole, (width, height): (u32, u32)) {
    let found = ElementHandle::find_by_accessible_label(window, label)
        .find(|e| e.accessible_role() == Some(role))
        .unwrap_or_else(|| panic!("no {label}"));
    let (at, size) = (found.absolute_position(), found.size());
    assert!(
        at.x >= -0.5
            && at.x + size.width <= width as f32 + 0.5
            && at.y + size.height <= height as f32 + 0.5,
        "{label} at {width}x{height}: {at:?} {size:?}"
    );
}

/// A project with every kind of item on the timeline.
fn fill_edit(window: &AppWindow) {
    let edit = window.global::<EditUi>();
    edit.set_assets(model(
        (0..9)
            .map(|i| EditAssetView {
                id: i,
                name: format!("my stream clip number {i}.mp4").into(),
                detail: "1:02.5  1920×1080".into(),
                picture: picture(i as u8 * 28, 128, 72),
                has_picture: i != 4,
                audio: i == 4,
                used: i < 2,
                missing: i == 6,
            })
            .collect(),
    ));
    let clip = |id: i32, start: f32, length: f32| EditClipView {
        id,
        name: format!("my stream clip number {id}.mp4").into(),
        start,
        length,
        room_before: 1.0,
        room_after: 2.0,
        thumbs: model(
            (0..6)
                .map(|i| picture((id * 90 + i * 12) as u8, 128, 72))
                .collect(),
        ),
        note: if id == 1 { "1.5×".into() } else { "".into() },
        fade_in: if id == 0 { 1.5 } else { 0.0 },
        fade_out: if id == 2 { 1.5 } else { 0.0 },
        selected: id == 1,
        missing: false,
    };
    edit.set_clips(model(vec![
        clip(0, 0.0, 8.0),
        clip(1, 8.0, 5.0),
        clip(2, 13.0, 12.0),
    ]));
    let text = |id: i32, start: f32, end: f32, row: i32| EditTextView {
        id,
        text: "Wait for it".into(),
        start,
        end,
        row,
        selected: id == 11,
    };
    edit.set_texts(model(vec![text(10, 1.0, 6.0, 0), text(11, 4.0, 12.0, 1)]));
    edit.set_text_rows(2);
    edit.set_overlays(model(vec![
        EditOverlayView {
            id: 11,
            text: "Wait for it!".into(),
            x: 0.5,
            y: 0.8,
            letters: 0.12 * 0.62,
            family: "Montserrat ExtraBold".into(),
            em: 1.0 / 0.7,
            color: Color::from_rgb_u8(255, 255, 255),
            back: Color::from_rgb_u8(0, 0, 0),
            style: 1,
            selected: true,
        },
        EditOverlayView {
            id: 10,
            text: "شاهد هذا".into(),
            x: 0.5,
            y: 0.2,
            letters: 0.12 * 0.62,
            family: "Almarai ExtraBold".into(),
            em: 1.0 / 0.716,
            color: Color::from_rgb_u8(255, 229, 44),
            back: Color::from_rgb_u8(0, 0, 0),
            style: 0,
            selected: false,
        },
    ]));
    edit.set_music(EditMusicView {
        active: true,
        name: "song.mp3".into(),
        volume: 0.5,
        fade_out: true,
        selected: false,
    });
    edit.set_kind(EditKind::Clip);
    edit.set_clip(EditClipProps {
        name: "my stream clip number 1.mp4".into(),
        speed: 1.5,
        volume: 1.0,
        filter: 2,
        brightness: 0.2,
        contrast: 0.0,
        saturation: -0.4,
        fade_in: 0.0,
        fade_out: 1.0,
    });
    edit.set_text(EditTextProps {
        text: "Wait for it!".into(),
        size: 0.12,
        color: Color::from_rgb_u8(255, 255, 255),
        custom: false,
        style: 1,
    });
    edit.set_text_colors(model(vec![
        Color::from_rgb_u8(255, 255, 255),
        Color::from_rgb_u8(255, 229, 44),
        Color::from_rgb_u8(255, 77, 77),
    ]));
    edit.on_clock(|s| format!("{}:{:02}", s as u32 / 60, s as u32 % 60).into());
    edit.set_total(25.0);
    edit.set_position(9.0);
    edit.set_time_text("0:09.0 / 0:25.0".into());
    edit.set_canvas_text("Exports 1920×1080 at 30 fps".into());
    edit.set_output_placeholder("my stream clip number 0_edit.mp4".into());
    edit.set_frame(picture(60, 640, 360));
    edit.set_has_frame(true);
    edit.set_can_undo(true);
    edit.set_can_export(true);
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn layout_fits_any_window_size() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let window = AppWindow::new().unwrap();
    window.show().unwrap();
    let ui = window.global::<UiState>();
    ui.set_mode(AppModeKind::Studio);
    for (width, height) in [(1100, 660), (1280, 760), (1920, 1080)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        let snapshot = window.window().take_snapshot().unwrap();
        let main = ElementHandle::find_by_element_id(&window, "StudioPage::preview")
            .next()
            .unwrap();
        let portrait = ElementHandle::find_by_element_id(&window, "StudioPage::format-preview")
            .next()
            .unwrap();
        assert!(
            portrait.absolute_position().x >= main.absolute_position().x + main.size().width + 15.0
        );
        assert!(portrait.absolute_position().x + portrait.size().width <= width as f32);
        assert!(portrait.absolute_position().y + portrait.size().height < height as f32);
        let save = ElementHandle::find_by_accessible_label(&window, "Save 9:16 Clip")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap();
        // Its buttons never scroll away, and neither does anything else.
        assert!(save.absolute_position().y + save.size().height <= height as f32);
        let height_of = |id: &str| {
            let element = ElementHandle::find_by_element_id(&window, id).next();
            element.unwrap().size().height
        };
        assert!(
            height_of("AppWindow::page") <= height_of("AppWindow::scroll") + 0.5,
            "{width}"
        );
        capture(&snapshot, &format!("studio-{width}"));
    }

    // Two rounded webcams over a picture, the second selected: their chips,
    // adding one and the link to the settings stay in the window.
    ui.set_video_frame(picture(200, 640, 360));
    ui.set_has_frame(true);
    ui.set_studio_cams(model(vec![
        StudioCamView {
            crop: rect(0.02, 0.02, 0.24, 0.3),
            place: rect(0.0, 0.0, 0.5, 0.16),
        },
        StudioCamView {
            crop: rect(0.74, 0.02, 0.24, 0.3),
            place: rect(0.5, 0.0, 0.5, 0.16),
        },
    ]));
    ui.set_studio_cam(1);
    ui.set_studio_rounded(true);
    ui.set_studio_gameplay(rect(0.0, 0.16, 1.0, 0.84));
    for (width, height) in [(1280, 760), (1920, 1080), (960, 520)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("studio-cams-{width}"),
        );
        let size = (width, height);
        if height >= 700 {
            fits(&window, "Webcam 2", AccessibleRole::Tab, size);
            fits(&window, "Remove webcam 2", AccessibleRole::Button, size);
            fits(&window, "Add webcam", AccessibleRole::Button, size);
            fits(&window, "9:16 settings", AccessibleRole::Button, size);
        }
    }
    ui.set_has_frame(false);
    ui.set_crop_editor_open(true);
    for (width, height) in [(1280, 760), (480, 360)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        let snapshot = window.window().take_snapshot().unwrap();
        capture(&snapshot, &format!("crop-editor-{width}"));
        for label in ["Zoom in", "Fit", "Snap to edges", "Reset box", "Apply"] {
            let button = ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .unwrap();
            let (at, size) = (button.absolute_position(), button.size());
            assert!(at.x >= 0.0 && at.x + size.width <= width as f32, "{label}");
            assert!(at.y + size.height <= height as f32, "{label}");
        }
        let view = ElementHandle::find_by_element_id(&window, "CropEditor::view")
            .next()
            .unwrap();
        assert!(view.size().height >= 150.0 && view.size().width >= 400.0);
    }
    ui.set_crop_editor_open(false);

    // Auto Edit with every choice visible.
    ui.set_auto_options(AutoOptionsView {
        cut: 1,
        subtitles: true,
        captions: 1,
        ..Default::default()
    });
    ui.set_auto_can_start(true);
    ui.set_auto_part_text("1:30".into());
    ui.set_auto_busy(true);
    ui.set_auto_can_cancel(true);
    ui.set_dock(DockView {
        status: "Writing subtitles 40%".into(),
        busy: true,
        progress: 0.4,
        ..Default::default()
    });
    ui.set_auto_hint("Check automatic subtitles before posting.".into());
    // Subtitles to check, some corrected; past ten lines the list scrolls.
    ui.set_auto_check(SubtitleCheck::Written);
    ui.set_auto_lines(model(
        (0..14)
            .map(|i| SubtitleLineView {
                time: format!("0:{:02}", i * 4).into(),
                text: match i % 4 {
                    1 => "أنا رايح عالبيت هلأ، استناني",
                    2 => "",
                    _ => "Put your loving hands out, baby",
                }
                .into(),
                edited: i % 3 == 0,
            })
            .collect(),
    ));
    ui.set_mode(AppModeKind::Auto);
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1080.0));
    capture(&window.window().take_snapshot().unwrap(), "auto-edit");
    // Tall enough to show the whole list without scrolling.
    ui.set_auto_busy(false);
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1800.0));
    capture(&window.window().take_snapshot().unwrap(), "auto-check");
    let lines = ElementHandle::find_by_accessible_label(&window, "Subtitle at 0:04")
        .find(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .expect("the second line");
    assert!(lines.size().width > 600.0, "{:?}", lines.size());
    // Writing them to check first is a button beside the one that cuts, even
    // in a small window.
    ui.set_auto_check(SubtitleCheck::Unwritten);
    ui.set_auto_speech_ready(true);
    ui.set_auto_can_cancel(false);
    window
        .window()
        .set_size(slint::LogicalSize::new(480.0, 360.0));
    capture(&window.window().take_snapshot().unwrap(), "auto-write-480");
    for label in ["Cut video", "Write subtitles"] {
        let found = button(&window, label);
        let (at, size) = (found.absolute_position(), found.size());
        assert!(
            at.x + size.width <= 480.0 && at.y + size.height <= 360.0,
            "{label}: {at:?} {size:?}"
        );
    }
    ui.set_auto_check(SubtitleCheck::Written);
    ui.set_auto_speech_ready(false);
    ui.set_auto_can_cancel(true);
    ui.set_auto_busy(true);
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1080.0));

    // A song's subtitles: its lyrics, and how they look; nothing is running
    // and subtitles are not set up yet.
    let options = ui.get_auto_options();
    ui.set_auto_busy(false);
    ui.set_auto_can_cancel(false);
    ui.set_auto_options(AutoOptionsView {
        cut: 2,
        subtitles: true,
        song: true,
        ..Default::default()
    });
    ui.set_subtitle_look("Dark box · Anton, Cairo".into());
    ui.set_auto_real_text("Put your loving hands out, baby\nI'm begging\nأنا رايح عالبيت".into());
    ui.set_auto_check(SubtitleCheck::Unwritten);
    // What is scrolled out of view can't be found: the narrow window is tall.
    for (width, height) in [(1280, 1080), (480, 1800)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("convey-song-{width}"),
        );
        let size = (width, height);
        fits(&window, "Lyrics", AccessibleRole::TextInput, size);
        fits(
            &window,
            "Change how subtitles look",
            AccessibleRole::Button,
            size,
        );
        for label in ["Save with subtitles", "Write subtitles", "Set up subtitles"] {
            fits(&window, label, AccessibleRole::Button, size);
        }
    }
    ui.set_auto_options(options);
    ui.set_auto_real_text("".into());
    ui.set_auto_check(SubtitleCheck::Written);
    ui.set_auto_can_cancel(true);
    ui.set_auto_busy(true);

    // Each section of Settings, with what is chosen in it, wide and narrow.
    let fonts = |faces: Vec<&cliptera::domain::fonts::Face>| {
        model(
            faces
                .into_iter()
                .map(|face| FontView {
                    name: face.name.into(),
                    family: face.family.into(),
                    em: (1.0 / face.letter) as f32,
                })
                .collect(),
        )
    };
    ui.set_latin_fonts(fonts(LatinFont::ALL.iter().map(|f| f.face()).collect()));
    ui.set_arabic_fonts(fonts(ArabicFont::ALL.iter().map(|f| f.face()).collect()));
    ui.set_edit_latin_font(4);
    ui.set_edit_arabic_font(1);
    ui.set_edit_text_color(Color::from_rgb_u8(255, 229, 44));
    ui.set_edit_text_hex("#FFE52C".into());
    ui.set_subtitle_background(1);
    ui.set_subtitle_latin_font(3);
    ui.set_subtitle_arabic_font(5);
    ui.set_mode(AppModeKind::Settings);
    // Each with controls that must fit, and cards with pictures of a type.
    for (section, name, controls, (cards, picture)) in [
        (
            SettingsSection::General,
            "general",
            &[("Choose output folder", AccessibleRole::Button)][..],
            (&[][..], ""),
        ),
        (
            SettingsSection::Studio,
            "studio",
            &[
                ("Sharp", AccessibleRole::RadioButton),
                ("Rounded", AccessibleRole::RadioButton),
                ("Open 9:16", AccessibleRole::Button),
            ][..],
            (&["Sharp", "Rounded"][..], "CornersPreview"),
        ),
        (
            SettingsSection::Edit,
            "edit",
            &[
                ("Luckiest Guy", AccessibleRole::RadioButton),
                ("El Messiri", AccessibleRole::RadioButton),
                ("Custom text colour", AccessibleRole::TextInput),
            ][..],
            (&[][..], ""),
        ),
        (
            SettingsSection::Convey,
            "convey",
            &[
                ("Light", AccessibleRole::RadioButton),
                ("El Messiri", AccessibleRole::RadioButton),
                ("Open Convey", AccessibleRole::Button),
            ][..],
            (&["None", "Dark", "Light"][..], "SubtitleSample"),
        ),
        (
            SettingsSection::About,
            "about",
            &[("Check for updates automatically", AccessibleRole::Checkbox)][..],
            (&[][..], ""),
        ),
    ] {
        ui.set_settings_section(section);
        for (width, height) in [(1280, 760), (1920, 1080), (480, 800)] {
            window
                .window()
                .set_size(slint::LogicalSize::new(width as f32, height as f32));
            capture(
                &window.window().take_snapshot().unwrap(),
                &format!("settings-{name}-{width}"),
            );
        }
        // Sideways, everything is in the window. Tall windows, as what is
        // scrolled out of view can't be found.
        for (width, height) in [(1280, 1800), (480, 2400)] {
            window
                .window()
                .set_size(slint::LogicalSize::new(width as f32, height as f32));
            window.window().take_snapshot().unwrap();
            for (label, role) in controls {
                let found = ElementHandle::find_by_accessible_label(&window, label)
                    .find(|e| e.accessible_role() == Some(*role))
                    .unwrap_or_else(|| panic!("no {label} in {name}"));
                let (at, size) = (found.absolute_position(), found.size());
                assert!(
                    at.x >= -0.5 && at.x + size.width <= width as f32 + 0.5,
                    "{label} in {name} at {width}: {at:?} {size:?}"
                );
            }
            for card in cards {
                pictured(&window, card, picture);
            }
        }
    }
    // The themes are under Appearance.
    ui.set_settings_section(SettingsSection::Appearance);

    // Edit: everything fits without scrolling on a normal window.
    fill_edit(&window);
    let edit = window.global::<EditUi>();
    ui.set_mode(AppModeKind::Edit);
    for (width, height) in [(1280, 760), (1920, 1080), (960, 1040)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("edit-{width}"),
        );
        let page = ElementHandle::find_by_element_id(&window, "AppWindow::page")
            .next()
            .unwrap();
        let scroll = ElementHandle::find_by_element_id(&window, "AppWindow::scroll")
            .next()
            .unwrap();
        assert!(page.size().height <= scroll.size().height + 0.5, "{width}");
        for label in ["Export", "Play (Space)", "Split (S)", "Zoom timeline in"] {
            let button = ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .unwrap_or_else(|| panic!("no {label}"));
            let (at, size) = (button.absolute_position(), button.size());
            assert!(at.x >= 0.0 && at.x + size.width <= width as f32, "{label}");
            assert!(at.y + size.height <= height as f32, "{label}");
        }
        let stage = ElementHandle::find_by_element_id(&window, "EditPreview::stage")
            .next()
            .unwrap();
        assert!(stage.size().width >= 200.0 && stage.size().height >= 130.0);
    }
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 760.0));
    for (kind, name) in [
        (EditKind::Text, "text"),
        (EditKind::Music, "music"),
        (EditKind::None, "video"),
    ] {
        edit.set_kind(kind);
        edit.set_canvas_aspect(if kind == EditKind::Text {
            9.0 / 16.0
        } else {
            16.0 / 9.0
        });
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("edit-{name}"),
        );
    }
    edit.set_exporting(true);
    edit.set_progress(0.4);
    edit.set_status("Rendering 40%".into());
    capture(&window.window().take_snapshot().unwrap(), "edit-exporting");
    edit.set_exporting(false);

    // A saved video is announced on the other pages.
    ui.set_notice(NoticeView {
        shown: true,
        title: "Saved".into(),
        detail: "my stream clip.mp4".into(),
        has_path: true,
        in_edit: true,
        ..Default::default()
    });
    edit.set_unseen(2);
    ui.set_mode(AppModeKind::Clip);
    for (width, height) in [(1280, 760), (480, 360)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("notice-{width}"),
        );
        let open = ElementHandle::find_by_accessible_label(&window, "Open Edit")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap();
        assert!(open.absolute_position().x + open.size().width <= width as f32);
        assert!(open.absolute_position().y + open.size().height <= height as f32);
    }
    ui.set_notice(NoticeView::default());

    // An update of Cliptera, at every step: its card's buttons stay in the
    // window, and while it installs (the password window may be up) it
    // can't be put away.
    for (stage, title, action) in [
        (
            UpdateStage::Available,
            "Cliptera 0.2.0 is available",
            Some("Update"),
        ),
        (UpdateStage::Downloading, "Downloading Cliptera 0.2.0", None),
        (
            UpdateStage::Ready,
            "Cliptera 0.2.0 is ready",
            Some("Restart to update"),
        ),
        (UpdateStage::Installing, "Installing Cliptera 0.2.0", None),
        (
            UpdateStage::Installed,
            "Cliptera 0.2.0 is installed",
            Some("Restart"),
        ),
        (
            UpdateStage::Failed,
            "The update didn't work",
            Some("Try again"),
        ),
    ] {
        ui.set_app_update(UpdateView {
            card: true,
            stage,
            title: title.into(),
            detail: "Enter your password in the window that opens.".into(),
            progress: -1.0,
            installs: true,
            later: "Later".into(),
            ..Default::default()
        });
        for (width, height) in [(1280, 760), (480, 360)] {
            window
                .window()
                .set_size(slint::LogicalSize::new(width as f32, height as f32));
            capture(
                &window.window().take_snapshot().unwrap(),
                &format!("update-{stage:?}-{width}"),
            );
            if let Some(action) = action {
                let action = button(&window, action);
                assert!(action.absolute_position().x + action.size().width <= width as f32);
                assert!(action.absolute_position().y + action.size().height <= height as f32);
            }
            let later = ElementHandle::find_by_accessible_label(&window, "Later")
                .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .count();
            assert_eq!(
                later,
                usize::from(stage != UpdateStage::Installing),
                "{stage:?}"
            );
        }
    }
    ui.set_app_update(UpdateView::default());

    // So are the dialogs.
    ui.set_shortcuts_open(true);
    for (width, height) in [(1280, 760), (480, 360)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("shortcuts-{width}"),
        );
        let close = button(&window, "Close");
        assert!(close.absolute_position().x + close.size().width <= width as f32);
        assert!(close.absolute_position().y >= 0.0);
    }
    // I, O and P are named as the Clip Range's buttons are; the list is tall
    // enough to search whole.
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 1000.0));
    window.window().take_snapshot().unwrap();
    // Its own words, not the page's behind it.
    let dialog = ElementQuery::from_root(&window)
        .match_type_name("ShortcutsDialog")
        .find_first()
        .expect("the list");
    let listed: Vec<String> = dialog
        .query_descendants()
        .match_accessible_role(AccessibleRole::Text)
        .find_all()
        .iter()
        .filter_map(|e| e.accessible_label().map(|l| l.to_string()))
        .collect();
    for name in ["Clip Range", "Start here", "End here", "Play clip"] {
        assert!(listed.iter().any(|l| l == name), "{name}: {listed:?}");
    }
    for old in [
        "Clip starts here",
        "Clip ends here",
        "Play the selected clip",
    ] {
        assert!(!listed.iter().any(|l| l == old), "{old}: {listed:?}");
    }
    ui.set_shortcuts_open(false);
    ui.set_quit(QuitView {
        open: true,
        recording: true,
        saving: false,
        others: "a download and an export".into(),
    });
    for (width, height) in [(1280, 760), (480, 360)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        capture(
            &window.window().take_snapshot().unwrap(),
            &format!("quit-{width}"),
        );
        for label in ["Close anyway", "Keep working", "Save and close"] {
            let button = button(&window, label);
            let (at, size) = (button.absolute_position(), button.size());
            assert!(at.x >= 0.0 && at.x + size.width <= width as f32, "{label}");
            assert!(at.y + size.height <= height as f32, "{label}");
        }
    }
    ui.set_quit(QuitView::default());

    // Any other size, such as a window tiled to half or a quarter of the
    // screen: nothing may force the content wider or taller than the window.
    for (width, height) in [
        (1920, 1080),
        (960, 1040),
        (960, 520),
        (683, 728),
        (640, 480),
        (480, 360),
    ] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        for (mode, name) in [
            (AppModeKind::Clip, "clip"),
            (AppModeKind::Download, "download"),
            (AppModeKind::Record, "record"),
            (AppModeKind::Studio, "studio"),
            (AppModeKind::Auto, "auto"),
            (AppModeKind::Edit, "edit"),
            (AppModeKind::Settings, "settings"),
        ] {
            ui.set_mode(mode);
            let snapshot = window.window().take_snapshot().unwrap();
            assert_eq!((snapshot.width(), snapshot.height()), (width, height));
            capture(&snapshot, &format!("{name}-{width}x{height}"));
            let inside = |id: &str| {
                let element = ElementHandle::find_by_element_id(&window, id)
                    .next()
                    .unwrap_or_else(|| panic!("no {id}"));
                let (at, size) = (element.absolute_position(), element.size());
                assert!(
                    at.x + size.width <= width as f32 + 0.5
                        && at.y + size.height <= height as f32 + 0.5
                        && size.width > 100.0
                        && size.height >= 60.0,
                    "{id} at {width}x{height} {name}: {at:?} {size:?}"
                );
                (at, size)
            };
            let (scroll_at, scroll_size) = inside("AppWindow::scroll");
            // The page's buttons are always in view, under it.
            let action = match mode {
                AppModeKind::Clip => Some("Start Clip"),
                AppModeKind::Download => Some("Download"),
                AppModeKind::Record => Some("Start Recording"),
                AppModeKind::Studio => Some("Save 9:16 Clip"),
                AppModeKind::Auto => Some("Cut video"),
                AppModeKind::Edit | AppModeKind::Settings => None,
            };
            if let Some(action) = action {
                let action = button(&window, action);
                let (at, size) = (action.absolute_position(), action.size());
                assert!(at.y >= scroll_at.y + scroll_size.height - 0.5, "{name}");
                assert!(at.x + size.width <= width as f32, "{name} {width}");
                assert!(at.y + size.height <= height as f32, "{name} {height}");
                assert_eq!(size.height, 34.0, "{name} {width}x{height}");
            }
            let page = ElementHandle::find_by_element_id(&window, "AppWindow::page")
                .next()
                .unwrap();
            if mode == AppModeKind::Clip && height >= 728 {
                assert!(
                    page.size().height <= scroll_size.height + 0.5,
                    "{height}: {} in {}",
                    page.size().height,
                    scroll_size.height
                );
            }
            // Half of a 1080p screen needs no sideways scrolling.
            if width >= 960 {
                assert!(
                    page.size().width <= scroll_size.width + 0.5,
                    "{name} {width}"
                );
            }
        }
    }

    // Every theme on Settings and on the pages: the whole gallery fits beside
    // the sidebar, alone, and two to a row in a narrow window.
    let themes = [
        (ThemeMode::Light, "light"),
        (ThemeMode::Dark, "dark"),
        (ThemeMode::Crimson, "crimson"),
        (ThemeMode::Neon, "neon"),
        (ThemeMode::Obsidian, "obsidian"),
        (ThemeMode::Emerald, "emerald"),
    ];
    for (theme, theme_name) in themes {
        window.global::<Theme>().invoke_apply(theme);
        ui.set_theme_mode(theme);
        for (width, height) in [(1280, 760), (960, 1040), (480, 800)] {
            window
                .window()
                .set_size(slint::LogicalSize::new(width as f32, height as f32));
            ui.set_mode(AppModeKind::Settings);
            capture(
                &window.window().take_snapshot().unwrap(),
                &format!("theme-{theme_name}-settings-{width}"),
            );
            let mut checked = Vec::new();
            for (card, _) in themes {
                let label = format!("{card:?}");
                let card = ElementHandle::find_by_accessible_label(&window, &label)
                    .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
                    .unwrap_or_else(|| panic!("no {label} card"));
                let (at, size) = (card.absolute_position(), card.size());
                assert!(
                    at.x >= 0.0 && at.x + size.width <= width as f32 + 0.5,
                    "{label} at {width}: {at:?} {size:?}"
                );
                assert!(size.width >= 100.0 && size.height >= 100.0, "{label}");
                if card.accessible_checked() == Some(true) {
                    checked.push(label);
                }
            }
            assert_eq!(checked, [format!("{theme:?}")]);
            if width == 480 {
                continue;
            }
            for (mode, name) in [
                (AppModeKind::Clip, "clip"),
                (AppModeKind::Download, "download"),
                (AppModeKind::Auto, "auto"),
                (AppModeKind::Edit, "edit"),
            ] {
                ui.set_mode(mode);
                capture(
                    &window.window().take_snapshot().unwrap(),
                    &format!("theme-{theme_name}-{name}-{width}"),
                );
            }
        }
    }
    window.global::<Theme>().invoke_apply(ThemeMode::Dark);
    ui.set_theme_mode(ThemeMode::Dark);
}
