//! The window shown while something long has to finish before the app opens.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Timer, TimerMode};

use super::generated::SetupWindow;
use crate::domain::Language;
use crate::error::{AppError, AppResult};

/// How it ended.
#[derive(Debug, PartialEq)]
pub enum Setup<T> {
    Done(T),
    /// The user goes on without it; why it failed.
    Without(String),
    Cancelled,
}

/// Does `work` on a thread of its own behind a small window, in the
/// `language` chosen in Settings, and again if it fails and the user wants to.
pub fn run<T: Send + 'static>(
    language: Language,
    work: impl Fn() -> Result<T, String> + Send + Sync + 'static,
) -> AppResult<Setup<T>> {
    let dialog = Dialog::new(work)?;
    super::i18n::choose(language);
    dialog.run()
}

pub struct Dialog<T> {
    pub window: SetupWindow,
    outcome: Rc<RefCell<Setup<T>>>,
    _watch: Timer,
}

impl<T: Send + 'static> Dialog<T> {
    /// Starts the work; the window isn't shown yet.
    pub fn new(work: impl Fn() -> Result<T, String> + Send + Sync + 'static) -> AppResult<Self> {
        let window = SetupWindow::new().map_err(|err| AppError::Ui(err.to_string()))?;
        super::name_windows();
        let outcome = Rc::new(RefCell::new(Setup::Cancelled));
        let work = Arc::new(work);
        let (sender, results) = mpsc::channel();
        let started = Rc::new(Cell::new(Instant::now()));

        let start = {
            let (weak, started) = (window.as_weak(), started.clone());
            move || {
                started.set(Instant::now());
                if let Some(window) = weak.upgrade() {
                    window.set_error("".into());
                    window.set_elapsed("0:00".into());
                }
                let (work, sender) = (work.clone(), sender.clone());
                std::thread::spawn(move || {
                    // The window may be closed by then.
                    let _ = sender.send(work());
                });
            }
        };
        start();
        window.on_again(start);

        let close = {
            let weak = window.as_weak();
            move || {
                if let Some(window) = weak.upgrade() {
                    let _ = window.hide();
                }
            }
        };
        window.on_cancelled(close.clone());
        window.on_without({
            let (weak, outcome, close) = (window.as_weak(), outcome.clone(), close.clone());
            move || {
                let error = weak.upgrade().map(|w| w.get_error().to_string());
                *outcome.borrow_mut() = Setup::Without(error.unwrap_or_default());
                close();
            }
        });

        let watch = Timer::default();
        watch.start(TimerMode::Repeated, Duration::from_millis(200), {
            let (weak, outcome) = (window.as_weak(), outcome.clone());
            move || {
                let Some(window) = weak.upgrade() else {
                    return;
                };
                let seconds = started.get().elapsed().as_secs();
                window.set_elapsed(format!("{}:{:02}", seconds / 60, seconds % 60).into());
                match results.try_recv() {
                    Ok(Ok(value)) => {
                        *outcome.borrow_mut() = Setup::Done(value);
                        close();
                    }
                    Ok(Err(error)) => window.set_error(crate::ui::i18n::tr(error)),
                    Err(_) => {}
                }
            }
        });
        Ok(Self {
            window,
            outcome,
            _watch: watch,
        })
    }

    /// Shows the window until the work is done or the user has had enough.
    pub fn run(self) -> AppResult<Setup<T>> {
        self.window
            .run()
            .map_err(|err| AppError::Ui(err.to_string()))?;
        Ok(self.outcome.replace(Setup::Cancelled))
    }
}
