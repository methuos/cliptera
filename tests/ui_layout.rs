use cliptera::domain::fonts::{ArabicFont, LatinFont};
use cliptera::ui::{
    AppModeKind, AppWindow, AutoOptionsView, DockView, DownloadBoxView, DownloadView,
    EditAssetView, EditClipProps, EditClipView, EditHookView, EditKind, EditLayerView,
    EditMomentView, EditMusicView, EditOnTopView, EditOverlayView, EditTextProps, EditTextView,
    EditUi, FontView, NoticeView, QuitView, SettingsSection, SourceStateKind, SourceView,
    StudioCamView, StudioRectView, SubtitleCheck, SubtitleLineView, Theme, ThemeMode, UiState,
    UpdateStage, UpdateView,
};
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, ElementQuery, TestingBackend, TestingBackendOptions,
};
use slint::{Brush, Color, ComponentHandle, Image, ModelRc, SharedPixelBuffer, VecModel};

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

/// WCAG's relative luminance of a colour, from 0 (black) to 1 (white).
fn luminance(color: Color) -> f64 {
    let channel = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.red()) + 0.7152 * channel(color.green()) + 0.0722 * channel(color.blue())
}

/// How much two colours differ in lightness, from 1:1 to 21:1.
fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A colour drawn over another, as the window blends it.
fn over(top: Color, bottom: Color) -> Color {
    let alpha = f64::from(top.alpha()) / 255.0;
    let mix = |top: u8, bottom: u8| {
        (f64::from(top) * alpha + f64::from(bottom) * (1.0 - alpha)).round() as u8
    };
    Color::from_rgb_u8(
        mix(top.red(), bottom.red()),
        mix(top.green(), bottom.green()),
        mix(top.blue(), bottom.blue()),
    )
}

/// Every text colour of the theme on every surface it is put on, and the
/// text on every filled button and badge, read at a glance: at least the
/// 4.5:1 contrast WCAG asks of small text.
fn readable(theme: &Theme, name: &str) {
    let backdrops: Vec<Color> = match theme.get_backdrop() {
        Brush::LinearGradient(gradient) => gradient.stops().map(|stop| stop.color).collect(),
        brush => vec![brush.color()],
    };
    let surfaces = [
        ("card", theme.get_card()),
        ("surface", theme.get_surface()),
        ("raised", theme.get_surface_raised()),
        ("sunken", theme.get_surface_sunken()),
        ("input", theme.get_input_bg()),
        ("sidebar", theme.get_sidebar_bg()),
        ("bar", theme.get_bar_bg()),
    ];
    let texts = [
        ("text", theme.get_text()),
        ("muted", theme.get_text_muted()),
        ("faint", theme.get_text_faint()),
    ];
    for backdrop in &backdrops {
        for (surface_name, surface) in surfaces {
            let surface = over(surface, *backdrop);
            for (text_name, text) in texts {
                let ratio = contrast(text, surface);
                assert!(
                    ratio >= 4.5,
                    "{name}: {text_name} on {surface_name} is {ratio:.2}:1"
                );
            }
        }
    }
    for (tone_name, tone) in [
        ("accent", theme.get_accent()),
        ("start", theme.get_start()),
        ("danger-strong", theme.get_danger_strong()),
        ("mode-auto", theme.get_mode_auto()),
        ("mode-download", theme.get_mode_download()),
        ("mode-edit", theme.get_mode_edit()),
        ("mode-record", theme.get_mode_record()),
        ("hook", theme.get_hook()),
    ] {
        let ratio = contrast(theme.invoke_on_fill(tone), theme.invoke_fill(tone));
        assert!(ratio >= 4.5, "{name}: text on {tone_name} is {ratio:.2}:1");
    }
}

/// No text in the window is smaller than the theme's smallest size, 12px:
/// each is one of the theme's sizes, or a larger one of its own, apart from
/// the pictures of fonts and texts drawn as large as they will be.
#[test]
fn every_text_reads_at_a_glance() {
    fn sources(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "slint") {
                found.push(path);
            }
        }
    }
    let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let theme = std::fs::read_to_string(ui.join("theme.slint")).unwrap();
    let smallest = theme
        .lines()
        .find_map(|line| line.trim().strip_prefix("out property <length> font-xs: "))
        .and_then(|size| size.strip_suffix("px;"))
        .and_then(|size| size.parse::<f32>().ok())
        .expect("the theme's font-xs");
    assert!(smallest >= 12.0, "font-xs is {smallest}px");

    let mut files = Vec::new();
    sources(&ui, &mut files);
    let mut checked = 0;
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (number, line) in text.lines().enumerate() {
            let Some(size) = line.trim().strip_prefix("font-size:") else {
                continue;
            };
            let size = size.trim().trim_end_matches([';', ',']).trim();
            let place = format!("{}:{}: {size}", file.display(), number + 1);
            checked += 1;
            if [
                "Theme.font-xs",
                "Theme.font-sm",
                "Theme.font",
                "Theme.font-lg",
                "Theme.font-xl",
            ]
            .contains(&size)
                || size.contains(".em")
            {
                continue;
            }
            let pixels = size
                .strip_suffix("px")
                .and_then(|n| n.parse::<f32>().ok())
                .unwrap_or_else(|| panic!("{place}: not one of the theme's sizes"));
            assert!(pixels >= smallest, "{place}: smaller than {smallest}px");
        }
    }
    assert!(checked > 100, "only {checked} font sizes found");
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
                still: i == 7,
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
    edit.set_hook(EditHookView {
        count: 2,
        length: 4.5,
        summary: "2 moments · 4.5 s".into(),
        long: false,
    });
    edit.set_moments(model(vec![
        // Two in the intro, one picked under its part.
        EditMomentView {
            id: 7,
            number: 1,
            start: 0.0,
            from: 15.0,
            length: 3.0,
            placed: true,
            selected: true,
        },
        EditMomentView {
            id: 8,
            number: 2,
            start: 3.0,
            from: 2.0,
            length: 1.5,
            placed: true,
            selected: false,
        },
        EditMomentView {
            id: 9,
            number: 0,
            start: 19.0,
            from: 19.0,
            length: 2.5,
            placed: false,
            selected: false,
        },
    ]));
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
    let layer = |id: i32, start: f32, end: f32, row: i32| EditLayerView {
        id,
        name: format!("face cam number {id}.mp4").into(),
        start,
        end,
        row,
        room_before: 1.0,
        room_after: 2.0,
        picture: picture((id * 9) as u8, 128, 72),
        has_picture: id != 21,
        selected: id == 20,
        missing: false,
    };
    edit.set_layers(model(vec![layer(20, 0.0, 9.0, 0), layer(21, 6.0, 14.0, 1)]));
    edit.set_layer_rows(2);
    edit.set_on_top(model(vec![EditOnTopView {
        id: 20,
        name: "face cam number 20.mp4".into(),
        x: 0.8,
        y: 0.25,
        size: 0.3,
        ratio: 0.5625,
        opacity: 1.0,
        picture: picture(90, 128, 72),
        has_picture: true,
        selected: true,
    }]));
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
        let (page, room) = (height_of("AppWindow::page"), height_of("AppWindow::scroll"));
        assert!(page <= room + 0.5, "{width}: {page} in {room}");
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
    ui.set_subtitle_look("Dark box · #FFE52C letters · Anton, Cairo".into());
    // The colours of reels, the yellow chosen.
    let colours: Vec<Color> = cliptera::domain::editor::TEXT_COLORS
        .iter()
        .map(|c| Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, *c as u8))
        .collect();
    window.global::<EditUi>().set_text_colors(model(colours));
    ui.set_subtitle_text_auto(false);
    ui.set_subtitle_text_color(Color::from_rgb_u8(255, 229, 44));
    ui.set_subtitle_text_hex("#FFE52C".into());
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
                ("Subtitle colour 10", AccessibleRole::RadioButton),
                ("Custom subtitle colour", AccessibleRole::TextInput),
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
        for label in [
            "Export",
            "Play (Space)",
            "Split (S)",
            "Play the hook, 2 moments · 4.5 s, then the video",
            "Zoom timeline in",
            "Hide media",
            "Full screen (F)",
            "Hide the settings panel",
        ] {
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
        (EditKind::Moment, "moment"),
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
    for name in [
        "Clip Range",
        "Start the clip here",
        "End the clip here",
        "Play clip",
    ] {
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

    // Three link boxes, downloading (a long right-to-left title), checking
    // and refused, and one download that ended: they must fit every size.
    let row = |id: i32, title: &str, status: &str, progress: f32, running: bool| DownloadView {
        id,
        title: title.into(),
        status: status.into(),
        progress,
        running,
        failed: false,
        output: if running { "" } else { "/home/me/Videos/a.mp4" }.into(),
    };
    let running = row(
        4,
        "البث لن يغلق الى اخر السنة 09-12-2026 16:10 البث لن يغلق الى اخر السنة",
        "Downloading… — 42%",
        0.42,
        true,
    );
    ui.set_download_boxes(model(vec![
        DownloadBoxView {
            text: "https://www.youtube.com/watch?v=a-very-long-video-link-id".into(),
            has_download: true,
            download: running,
            ..Default::default()
        },
        DownloadBoxView {
            text: "https://kick.com/video/abc".into(),
            checking: true,
            ..Default::default()
        },
        // The longest reason, on as many lines as it needs.
        DownloadBoxView {
            text: "https://example.com/watch?v=abc".into(),
            problem: "This link isn't supported. Paste a link to a single video from \
                      YouTube, Twitch, Kick, TikTok, Instagram or Facebook."
                .into(),
            can_start: true,
            ..Default::default()
        },
    ]));
    ui.set_downloads_done(model(vec![row(
        1,
        "Yesterday's video",
        "Saved Yesterday's video [x1].mp4",
        1.0,
        false,
    )]));
    ui.set_downloads_running(2);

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
                AppModeKind::Download => Some("Download all"),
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
            // Record's switch and its hint stay inside the card, the hint
            // on as many lines as it needs.
            if mode == AppModeKind::Record {
                let card_end = page.absolute_position().x + page.size().width - 20.0;
                for (label, role) in [
                    ("Watch the stream", AccessibleRole::Checkbox),
                    ("Off, it uses less data and power.", AccessibleRole::Text),
                ] {
                    let found = ElementHandle::find_by_accessible_label(&window, label)
                        .find(|e| e.accessible_role() == Some(role));
                    // In the smallest window it is scrolled to.
                    let Some(found) = found else {
                        assert!(height < 480, "no {label} at {width}x{height}");
                        continue;
                    };
                    let end = found.absolute_position().x + found.size().width;
                    assert!(
                        end <= card_end + 0.5,
                        "{label} at {width}x{height}: {end} > {card_end}"
                    );
                }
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
        readable(&window.global::<Theme>(), theme_name);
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

    // In Arabic, each page still fits the window, wide and small.
    slint::select_bundled_translation("ar").unwrap();
    ui.set_language(1);
    for (width, height) in [(1280, 760), (960, 600)] {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
        for (mode, name) in [
            (AppModeKind::Clip, "clip"),
            (AppModeKind::Record, "record"),
            (AppModeKind::Studio, "studio"),
            (AppModeKind::Auto, "auto"),
            (AppModeKind::Edit, "edit"),
            (AppModeKind::Settings, "settings"),
        ] {
            ui.set_mode(mode);
            if mode == AppModeKind::Settings {
                ui.set_settings_section(SettingsSection::General);
            }
            capture(
                &window.window().take_snapshot().unwrap(),
                &format!("arabic-{name}-{width}"),
            );
            let height_of = |id: &str| {
                let element = ElementHandle::find_by_element_id(&window, id).next();
                element.unwrap().size().height
            };
            let (page, room) = (height_of("AppWindow::page"), height_of("AppWindow::scroll"));
            if mode != AppModeKind::Settings && mode != AppModeKind::Auto {
                assert!(page <= room + 0.5, "{name} at {width}: {page} in {room}");
            }
        }
    }

    // A video opened on the Clip page: beside its picture, the choice of how
    // it is cut, or a live stream's quality and shape, stay inside the card
    // in any window and either language; what is known of the video takes
    // two lines rather than being cut short.
    ui.set_mode(AppModeKind::Clip);
    let meta = "1920 × 1080 • H.264 • 30 fps • 00:00:20.000";
    for (language, code, choices) in [
        (
            1,
            "ar",
            [
                ("طريقة الإخراج", AccessibleRole::TabList),
                ("جودة الفيديو", AccessibleRole::Combobox),
                ("عمودي (9:16)", AccessibleRole::Checkbox),
            ],
        ),
        (
            0,
            "",
            [
                ("Render mode", AccessibleRole::TabList),
                ("Video quality", AccessibleRole::Combobox),
                ("Vertical (9:16)", AccessibleRole::Checkbox),
            ],
        ),
    ] {
        slint::select_bundled_translation(code).unwrap();
        ui.set_language(language);
        for live in [false, true] {
            ui.set_source(SourceView {
                state: SourceStateKind::Ready,
                is_local: !live,
                title: "Match day قمة الموسم.mp4".into(),
                meta: meta.into(),
                extra: "AAC · 48 kHz · mono · 15.9 Mb/s · 39.7 MB · QuickTime / MOV".into(),
                detail: "/home/me/Videos/Match day قمة الموسم.mp4".into(),
                live,
                ..Default::default()
            });
            let shown = if live { &choices[1..] } else { &choices[..1] };
            for (width, height) in [
                (1100, 660),
                (1280, 760),
                (1366, 768),
                (1600, 900),
                (1920, 1080),
                (960, 520),
                (960, 1040),
            ] {
                window
                    .window()
                    .set_size(slint::LogicalSize::new(width as f32, height as f32));
                let kind = if live { "live" } else { "local" };
                capture(
                    &window.window().take_snapshot().unwrap(),
                    &format!("opened-{kind}{code}-{width}x{height}"),
                );
                let card = ElementHandle::find_by_element_id(&window, "ClipPage::card")
                    .next()
                    .expect("the card");
                let (from, extent) = (card.absolute_position(), card.size());
                for (label, role) in shown {
                    let found = ElementHandle::find_by_accessible_label(&window, label)
                        .find(|e| e.accessible_role() == Some(*role))
                        .unwrap_or_else(|| panic!("no {label} at {width}x{height}"));
                    let (at, size) = (found.absolute_position(), found.size());
                    assert!(
                        at.x >= from.x
                            && at.y >= from.y
                            && at.x + size.width <= from.x + extent.width - 1.0
                            && at.y + size.height <= from.y + extent.height - 1.0,
                        "{label} at {width}x{height}: {at:?} {size:?}, the card {from:?} {extent:?}"
                    );
                }
                if (width, height) == (1280, 760) {
                    let lines = ElementHandle::find_by_accessible_label(&window, meta)
                        .find(|e| e.accessible_role() == Some(AccessibleRole::Text))
                        .expect("what is known of it");
                    assert!(lines.size().height >= 30.0, "{:?}", lines.size());
                }
            }
        }
    }
    // A title written right to left that is too long for its column keeps
    // its beginning, on the right, and ends in "…" on the left, where it is
    // cut: nothing of it runs over the picture (a Kick title, 2026-12-09;
    // Slint 1.18 drew the rest of it to the left, over the player).
    for (language, code) in [(0, ""), (1, "ar")] {
        slint::select_bundled_translation(code).unwrap();
        ui.set_language(language);
        for long in [
            "البث لن يغلق الى اخر السنة 09-12-2026 16:10",
            "البث لن يغلق الى اخر السنة 🟩 البث لن يغلق الى اخر السنة",
        ] {
            for (width, height) in [(910, 1000), (1280, 760)] {
                window
                    .window()
                    .set_size(slint::LogicalSize::new(width as f32, height as f32));
                let shown = |title: &str| {
                    ui.set_source(SourceView {
                        state: SourceStateKind::Ready,
                        title: title.into(),
                        meta: meta.into(),
                        live: true,
                        ..Default::default()
                    });
                    window.window().take_snapshot().unwrap()
                };
                let cut = shown(long);
                capture(&cut, &format!("rtl-title{code}-{width}"));
                let title = ElementHandle::find_by_accessible_label(&window, long)
                    .find(|e| e.accessible_role() == Some(AccessibleRole::Text))
                    .expect("the title");
                let (at, size) = (title.absolute_position(), title.size());
                let empty = shown("");
                let pixels = cut.width() as usize;
                let (left, top) = (at.x.floor() as usize, at.y.floor() as usize);
                let height = size.height.ceil() as usize;
                // Of the title's first 12 pixels, which rows are drawn: "…"
                // is dots on the line, nothing above it; the rest of a cut
                // letter or digit reaches up.
                let drawn = |rows: std::ops::Range<usize>| {
                    rows.flat_map(|y| (left..left + 12).map(move |x| (y + top) * pixels + x))
                        .filter(|i| cut.as_slice()[*i] != empty.as_slice()[*i])
                        .count()
                };
                let (upper, lower) = (drawn(0..height * 9 / 20), drawn(height * 9 / 20..height));
                assert!(
                    upper == 0 && lower > 0,
                    "{code} {long} at {width}: the title does not end in \"…\" on the left \
                     ({upper} pixels above the line, {lower} on it)"
                );
            }
        }
    }
    // A live stream's Clip Range, days into its broadcast and with an earlier
    // part shown: its fields and buttons stay in the window beside each other,
    // and on a desktop's window the page needs no scrolling.
    ui.set_source(SourceView {
        state: SourceStateKind::Ready,
        title: "A stream".into(),
        meta: "Live".into(),
        live: true,
        ..Default::default()
    });
    let mut playback = ui.get_playback();
    playback.loaded = true;
    playback.time_text = "2010:00:47.566 / 2010:14:54.733".into();
    ui.set_playback(playback);
    let no_range = ui.get_timeline();
    let mut range = no_range.clone();
    range.active = true;
    range.has_duration = true;
    range.selectable = true;
    range.has_selection = true;
    range.live = true;
    range.duration = "00:13:20.316".into();
    range.start = "2009:58:09.566".into();
    range.end = "2010:11:29.882".into();
    range.start_fraction = 0.3;
    range.end_fraction = 0.7;
    range.available = "168:12:04".into();
    range.playhead = 0.5;
    range.now = "168:12:04.000".into();
    ui.set_timeline(range);
    for (language, code, controls) in [
        (
            1,
            "ar",
            [
                ("وقت البداية", AccessibleRole::TextInput),
                ("تأخير البداية عُشر ثانية", AccessibleRole::Button),
                ("إلى البث المباشر", AccessibleRole::Button),
                ("تقديم النهاية عُشر ثانية", AccessibleRole::Button),
                ("وقت النهاية", AccessibleRole::TextInput),
                ("تأخير النهاية عُشر ثانية", AccessibleRole::Button),
            ],
        ),
        (
            0,
            "",
            [
                ("Start time", AccessibleRole::TextInput),
                ("Start a tenth of a second later", AccessibleRole::Button),
                ("Go to live", AccessibleRole::Button),
                ("End a tenth of a second earlier", AccessibleRole::Button),
                ("End time", AccessibleRole::TextInput),
                ("End a tenth of a second later", AccessibleRole::Button),
            ],
        ),
    ] {
        slint::select_bundled_translation(code).unwrap();
        ui.set_language(language);
        for (width, height) in [
            (480, 1000),
            (700, 1000),
            (780, 1000),
            (968, 1050),
            (1020, 800),
            (1100, 660),
            (1280, 760),
            (1920, 1080),
        ] {
            window
                .window()
                .set_size(slint::LogicalSize::new(width as f32, height as f32));
            capture(
                &window.window().take_snapshot().unwrap(),
                &format!("live-range{code}-{width}"),
            );
            let mut boxes = Vec::new();
            for (label, role) in &controls {
                fits(&window, label, *role, (width, height));
                let found = ElementHandle::find_by_accessible_label(&window, label)
                    .find(|e| e.accessible_role() == Some(*role))
                    .unwrap();
                boxes.push((*label, found.absolute_position(), found.size()));
            }
            for (i, (a, at, size)) in boxes.iter().enumerate() {
                for (b, from, extent) in &boxes[i + 1..] {
                    assert!(
                        at.x + size.width <= from.x + 0.5
                            || from.x + extent.width <= at.x + 0.5
                            || at.y + size.height <= from.y + 0.5
                            || from.y + extent.height <= at.y + 0.5,
                        "{a} and {b} overlap at {width}x{height}"
                    );
                }
            }
            // START and END stay beside what they name, also in a wide window.
            if code.is_empty() {
                for (name, button) in [
                    ("START", "Start a tenth of a second earlier"),
                    ("END", "End a tenth of a second earlier"),
                ] {
                    let at = |label: &str, role| {
                        let found = ElementHandle::find_by_accessible_label(&window, label)
                            .find(|e| e.accessible_role() == Some(role))
                            .unwrap_or_else(|| panic!("no {label} at {width}"));
                        (found.absolute_position().x, found.size().width)
                    };
                    let (x, wide) = at(name, AccessibleRole::Text);
                    let gap = at(button, AccessibleRole::Button).0 - x;
                    assert!(gap < 60.0, "{name} ({wide}) is {gap} away at {width}");
                }
            }
            let height_of = |id: &str| {
                let element = ElementHandle::find_by_element_id(&window, id).next();
                element.unwrap().size().height
            };
            let (page, room) = (height_of("AppWindow::page"), height_of("AppWindow::scroll"));
            assert!(page <= room + 0.5, "{width}x{height}: {page} in {room}");
        }
    }
    ui.set_timeline(no_range);
    ui.set_source(SourceView::default());
}
