//! The loading screen shown when Cliptera is opened while its media tools are
//! being updated, most often by the Cliptera closed a moment ago: it can't
//! start with them before the update is done. The screen comes at once, in a
//! window of its own, says so, and stays until Cliptera's window is shown, so
//! that window opens in front rather than behind whatever had the focus.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Timer, TimerMode};

use super::generated::{LoadingView, Theme, WaitWindow};
use crate::domain::{Language, ThemeMode};
use crate::error::{AppError, AppResult};

/// What the screen says while the tools are updated.
pub const UPDATING: &str = "Updating the media tools…";
/// What it says once they are ready and Cliptera is starting.
pub const STARTING: &str = "Starting Cliptera…";

/// How often it looks whether the update is done, then whether Cliptera's
/// window is shown.
const LOOK: Duration = Duration::from_millis(100);
/// It goes after this, even if Cliptera's window hasn't said it is shown.
const HANDOVER: Duration = Duration::from_secs(20);
/// How often [`idle_until`] looks whether what it waits for has ended.
const IDLE_LOOK: Duration = Duration::from_millis(500);

/// How it ended.
#[derive(Debug, PartialEq)]
pub enum Waited<T, O> {
    /// What the wait gave, and what was opened with it.
    Opened(T, O),
    /// Why the wait, or opening, failed.
    Failed(String),
    /// Closed before anything was opened.
    Closed,
}

enum Stage<T, O> {
    Waiting,
    Opening { value: T, opened: O, since: Instant },
    Ended(Waited<T, O>),
}

/// Shows the screen in `language` and `theme` while `wait` runs on a thread of
/// its own. With what that gives, `open` opens Cliptera, and the screen stays
/// until `shown` says its window is shown.
pub fn run<T: Send + 'static, O: 'static>(
    language: Language,
    theme: ThemeMode,
    wait: impl FnOnce() -> Result<T, String> + Send + 'static,
    open: impl FnOnce(&T) -> Result<O, String> + 'static,
    shown: impl FnMut(&mut O) -> bool + 'static,
) -> AppResult<Waited<T, O>> {
    let waiting = Waiting::new(wait, open, shown)?;
    super::i18n::choose(language);
    waiting
        .window
        .global::<Theme>()
        .invoke_apply(super::convert::theme_to_ui(theme));
    waiting.run()
}

pub struct Waiting<T, O> {
    pub window: WaitWindow,
    stage: Rc<RefCell<Stage<T, O>>>,
    _look: Timer,
}

impl<T: Send + 'static, O: 'static> Waiting<T, O> {
    /// Starts the wait; the window isn't shown yet.
    pub fn new(
        wait: impl FnOnce() -> Result<T, String> + Send + 'static,
        open: impl FnOnce(&T) -> Result<O, String> + 'static,
        mut shown: impl FnMut(&mut O) -> bool + 'static,
    ) -> AppResult<Self> {
        let window = WaitWindow::new().map_err(|err| AppError::Ui(err.to_string()))?;
        super::name_windows();
        window.set_version(env!("CARGO_PKG_VERSION").into());
        window.set_loading(view(UPDATING));

        let (sender, results) = mpsc::channel();
        std::thread::spawn(move || {
            // The window may be closed by then.
            let _ = sender.send(wait());
        });

        let stage = Rc::new(RefCell::new(Stage::Waiting));
        let mut open = Some(open);
        let look = Timer::default();
        look.start(TimerMode::Repeated, LOOK, {
            let (weak, stage) = (window.as_weak(), stage.clone());
            move || {
                let Some(window) = weak.upgrade() else {
                    return;
                };
                let mut stage = stage.borrow_mut();
                *stage = match std::mem::replace(&mut *stage, Stage::Waiting) {
                    Stage::Waiting => match results.try_recv() {
                        Err(mpsc::TryRecvError::Empty) => Stage::Waiting,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            Stage::Ended(Waited::Failed("The wait ended without an answer".into()))
                        }
                        Ok(Err(error)) => Stage::Ended(Waited::Failed(error)),
                        Ok(Ok(value)) => match open.take().map(|open| open(&value)) {
                            Some(Ok(opened)) => {
                                window.set_loading(view(STARTING));
                                Stage::Opening {
                                    value,
                                    opened,
                                    since: Instant::now(),
                                }
                            }
                            Some(Err(error)) => Stage::Ended(Waited::Failed(error)),
                            None => Stage::Ended(Waited::Failed("Opened already".into())),
                        },
                    },
                    Stage::Opening {
                        value,
                        mut opened,
                        since,
                    } => {
                        if shown(&mut opened) || since.elapsed() >= HANDOVER {
                            Stage::Ended(Waited::Opened(value, opened))
                        } else {
                            Stage::Opening {
                                value,
                                opened,
                                since,
                            }
                        }
                    }
                    ended => ended,
                };
                if matches!(*stage, Stage::Ended(_)) {
                    drop(stage);
                    let _ = window.hide();
                }
            }
        });
        Ok(Self {
            window,
            stage,
            _look: look,
        })
    }

    /// Shows the window until Cliptera's is shown, or until it is closed.
    pub fn run(self) -> AppResult<Waited<T, O>> {
        // In the language chosen since it was made.
        let step = match &*self.stage.borrow() {
            Stage::Waiting => UPDATING,
            _ => STARTING,
        };
        self.window.set_loading(view(step));
        let ran = self.window.run();
        let waited = match self.stage.replace(Stage::Waiting) {
            Stage::Waiting => Waited::Closed,
            // Closed while Cliptera opens: it opens all the same.
            Stage::Opening { value, opened, .. } => Waited::Opened(value, opened),
            Stage::Ended(waited) => waited,
        };
        match (ran, waited) {
            // Nothing was opened: the window couldn't be shown.
            (Err(err), Waited::Closed) => Err(AppError::Ui(err.to_string())),
            (_, waited) => Ok(waited),
        }
    }
}

/// Waits until `ended` says `waited` has, while the windows this process has
/// made keep answering the system, as Windows expects of them even hidden:
/// for one, Windows asks each before it signs out.
pub fn idle_until<O: 'static>(waited: O, mut ended: impl FnMut(&mut O) -> bool + 'static) -> O {
    let waited = Rc::new(RefCell::new(Some(waited)));
    let look = Timer::default();
    look.start(TimerMode::Repeated, IDLE_LOOK, {
        let waited = waited.clone();
        move || {
            if waited.borrow_mut().as_mut().is_none_or(&mut ended) {
                let _ = slint::quit_event_loop();
            }
        }
    });
    if let Err(error) = slint::run_event_loop_until_quit() {
        tracing::warn!("{error}");
    }
    drop(look);
    let waited = waited.borrow_mut().take();
    waited.expect("taken only here")
}

fn view(step: &str) -> LoadingView {
    LoadingView {
        shown: true,
        leaving: false,
        // How long it takes isn't known.
        progress: -1.0,
        step: super::i18n::tr(step),
    }
}
