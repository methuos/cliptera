//! The loading screen shown when Cliptera is opened while its media tools are
//! being updated, without a display or an update.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use cliptera::ui::waiting::{Waited, Waiting, STARTING, UPDATING};
use cliptera::ui::{Theme, ThemeMode, WaitWindow};
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions,
};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Timer};

fn capture(window: &WaitWindow, name: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("CLIPTERA_UI_CAPTURE_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let picture = window.window().take_snapshot().unwrap();
    let path = std::path::Path::new(&dir).join(format!("wait-{name}.ppm"));
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    write!(file, "P6\n{} {}\n255\n", picture.width(), picture.height()).unwrap();
    for pixel in picture.as_slice() {
        file.write_all(&[pixel.r, pixel.g, pixel.b]).unwrap();
    }
}

fn says(window: &WaitWindow, text: &str) -> bool {
    ElementHandle::find_by_accessible_label(window, text)
        .any(|e| e.accessible_role() == Some(AccessibleRole::Text))
}

/// The share of the bar that is filled, as a screen reader hears it: none
/// while how long it takes isn't known.
fn bar(window: &WaitWindow) -> String {
    let bar = ElementHandle::find_by_accessible_label(window, "Loading Cliptera")
        .find(|e| e.accessible_role() == Some(AccessibleRole::ProgressIndicator))
        .expect("the bar");
    bar.accessible_value().unwrap_or_default().to_string()
}

/// Does `then` with the window, `ms` milliseconds from now.
fn soon(window: &WaitWindow, ms: u64, then: impl FnOnce(&WaitWindow) + 'static) {
    let weak = window.as_weak();
    Timer::single_shot(Duration::from_millis(ms), move || {
        then(&weak.upgrade().unwrap());
    });
}

fn close(window: &WaitWindow) {
    window.window().dispatch_event(WindowEvent::CloseRequested);
}

#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds have no Slint element debug info (see build.rs)"
)]
fn the_loading_screen_says_the_tools_are_updating_until_cliptera_opens() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();

    // Said at once, as large as the main window opens. Once the update is
    // done Cliptera opens, and the screen stays until its window is shown.
    let (done, update) = mpsc::channel::<()>();
    let opened = Rc::new(Cell::new(0));
    let shown = Rc::new(Cell::new(false));
    let waiting = Waiting::new(
        move || {
            update.recv().unwrap();
            Ok::<_, String>(7)
        },
        {
            let opened = opened.clone();
            move |tools: &i32| {
                opened.set(opened.get() + 1);
                Ok::<_, String>(tools * 2)
            }
        },
        {
            let shown = shown.clone();
            move |_: &mut i32| shown.get()
        },
    )
    .unwrap();
    soon(&waiting.window, 400, {
        let opened = opened.clone();
        move |window| {
            capture(window, "updating");
            assert!(says(window, UPDATING));
            assert!(says(window, env!("CARGO_PKG_VERSION")));
            assert_eq!(bar(window), "");
            let size = window
                .window()
                .size()
                .to_logical(window.window().scale_factor());
            assert_eq!((size.width, size.height), (1280.0, 760.0));
            assert_eq!(opened.get(), 0, "nothing opens while they are updated");
            done.send(()).unwrap();
        }
    });
    soon(&waiting.window, 1200, {
        let (opened, shown) = (opened.clone(), shown.clone());
        move |window| {
            capture(window, "starting");
            assert_eq!(opened.get(), 1);
            assert!(says(window, STARTING));
            assert!(!says(window, UPDATING));
            assert!(
                window.window().is_visible(),
                "gone before Cliptera is shown"
            );
            shown.set(true);
        }
    });
    assert_eq!(waiting.run().unwrap(), Waited::Opened(7, 14));
    assert_eq!(opened.get(), 1);

    // Closed while they are updated: nothing opens.
    let (_done, update) = mpsc::channel::<()>();
    let waiting = Waiting::new(
        move || {
            let _ = update.recv();
            Ok::<_, String>(1)
        },
        |_: &i32| -> Result<i32, String> { panic!("opened") },
        |_: &mut i32| true,
    )
    .unwrap();
    soon(&waiting.window, 400, close);
    assert_eq!(waiting.run().unwrap(), Waited::Closed);

    // Closed while Cliptera opens: it opens all the same.
    let waiting = Waiting::new(
        || Ok::<_, String>(3),
        |tools: &i32| Ok::<_, String>(*tools),
        |_: &mut i32| false,
    )
    .unwrap();
    soon(&waiting.window, 600, |window| {
        assert!(says(window, STARTING));
        close(window);
    });
    assert_eq!(waiting.run().unwrap(), Waited::Opened(3, 3));

    // The update failed, or Cliptera couldn't be started: it says why.
    let waiting = Waiting::new(
        || Err::<i32, _>("Managed ffmpeg is not installed".to_owned()),
        |_: &i32| -> Result<i32, String> { panic!("opened") },
        |_: &mut i32| true,
    )
    .unwrap();
    assert_eq!(
        waiting.run().unwrap(),
        Waited::Failed("Managed ffmpeg is not installed".into())
    );
    let waiting = Waiting::new(
        || Ok::<_, String>(1),
        |_: &i32| Err::<i32, _>("No such file or directory".to_owned()),
        |_: &mut i32| true,
    )
    .unwrap();
    assert_eq!(
        waiting.run().unwrap(),
        Waited::Failed("No such file or directory".into())
    );

    // In the theme and the language chosen, as `waiting::run` sets them.
    let (_done, update) = mpsc::channel::<()>();
    let waiting = Waiting::new(
        move || {
            let _ = update.recv();
            Ok::<_, String>(())
        },
        |_: &()| Ok::<_, String>(()),
        |_: &mut ()| true,
    )
    .unwrap();
    cliptera::ui::i18n::choose(cliptera::domain::Language::Arabic);
    waiting
        .window
        .global::<Theme>()
        .invoke_apply(ThemeMode::Light);
    soon(&waiting.window, 400, |window| {
        capture(window, "arabic-light");
        assert!(says(window, "جارٍ تحديث أدوات الوسائط…"));
        assert_eq!(window.global::<Theme>().get_mode(), ThemeMode::Light);
        close(window);
    });
    assert_eq!(waiting.run().unwrap(), Waited::Closed);
    cliptera::ui::i18n::choose(cliptera::domain::Language::English);

    // While Cliptera then runs, what is left of the screen keeps answering
    // the system, until Cliptera has ended.
    let since = std::time::Instant::now();
    let looked = cliptera::ui::waiting::idle_until(0, |looked: &mut u32| {
        *looked += 1;
        *looked == 3
    });
    assert_eq!(looked, 3);
    assert!(
        since.elapsed() >= Duration::from_secs(1),
        "{:?}",
        since.elapsed()
    );
}
