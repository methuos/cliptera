//! The window of the first start, without a display or a download.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cliptera::ui::setup::{Dialog, Setup};
use cliptera::ui::SetupWindow;
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Timer};

fn click_soon(window: &SetupWindow, label: &'static str) {
    let weak = window.as_weak();
    Timer::single_shot(Duration::from_millis(600), move || {
        let window = weak.upgrade().unwrap();
        capture(&window, label);
        let button = ElementHandle::find_by_accessible_label(&window, label)
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("no {label}"));
        let (at, size) = (button.absolute_position(), button.size());
        assert!(at.x + size.width <= 480.0 && at.y + size.height <= 250.0);
        let position = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
        ] {
            window.window().dispatch_event(event);
        }
    });
}

fn capture(window: &SetupWindow, name: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let picture = window.window().take_snapshot().unwrap();
    let path = std::path::Path::new(&dir).join(format!("setup-{name}.ppm"));
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    write!(file, "P6\n{} {}\n255\n", picture.width(), picture.height()).unwrap();
    for pixel in picture.as_slice() {
        file.write_all(&[pixel.r, pixel.g, pixel.b]).unwrap();
    }
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn setup_finishes_can_be_tried_again_and_left() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();

    // Closes by itself when done.
    let done = Dialog::new(|| Ok::<_, String>(7)).unwrap();
    assert_eq!(done.run().unwrap(), Setup::Done(7));

    // Fails once, then works.
    let tries = Arc::new(AtomicU32::new(0));
    let count = tries.clone();
    let retried = Dialog::new(move || match count.fetch_add(1, Ordering::SeqCst) {
        0 => Err("Could not resolve host conda.anaconda.org".to_owned()),
        n => Ok(n),
    })
    .unwrap();
    click_soon(&retried.window, "Try again");
    assert_eq!(retried.run().unwrap(), Setup::Done(1));

    // Goes on without it.
    let without = Dialog::new(|| Err::<(), _>("offline".to_owned())).unwrap();
    click_soon(&without.window, "Continue without");
    assert_eq!(without.run().unwrap(), Setup::Without("offline".into()));

    // Left while it runs.
    let left = Dialog::new(|| {
        std::thread::sleep(Duration::from_secs(30));
        Ok::<(), String>(())
    })
    .unwrap();
    click_soon(&left.window, "Cancel");
    assert_eq!(left.run().unwrap(), Setup::Cancelled);

    // In Arabic when it is chosen, as `setup::run` does: the tools may have
    // to be set up again long after the first start.
    let arabic = Dialog::new(|| {
        std::thread::sleep(Duration::from_secs(30));
        Ok::<(), String>(())
    })
    .unwrap();
    cliptera::ui::i18n::choose(cliptera::domain::Language::Arabic);
    click_soon(&arabic.window, "إلغاء");
    assert_eq!(arabic.run().unwrap(), Setup::Cancelled);
    cliptera::ui::i18n::choose(cliptera::domain::Language::English);
}
