//! The loading screen Cliptera opens with. It stays until the media tools
//! have been checked, and long enough to be seen, then fades out and the
//! window works as usual. It never waits longer than [`LONGEST`].

use std::time::{Duration, Instant};

use super::generated::LoadingView;
use crate::app::state::Startup;

/// Shown at least this long, so it doesn't just flash by.
pub const SHORTEST: Duration = Duration::from_millis(1200);
/// Tools that take longer than this are left to finish behind the open
/// window. Each check gives up after 10 seconds anyway.
pub const LONGEST: Duration = Duration::from_secs(15);
/// How long it takes to fade out; ui/components/loading-screen.slint
/// animates it.
pub const FADE: Duration = Duration::from_millis(300);

/// The loading screen while it is up.
#[derive(Debug)]
pub struct Loading {
    since: Instant,
    /// When it began to fade out.
    leaving: Option<Instant>,
}

impl Loading {
    pub fn new(now: Instant) -> Self {
        Self {
            since: now,
            leaving: None,
        }
    }

    /// What the screen shows at `now`; `None` once it is gone.
    pub fn view(&mut self, startup: Startup, now: Instant) -> Option<LoadingView> {
        let shown = now.saturating_duration_since(self.since);
        if self.leaving.is_none() && (startup.finished() && shown >= SHORTEST || shown >= LONGEST) {
            self.leaving = Some(now);
        }
        let leaving = match self.leaving {
            Some(since) if now.saturating_duration_since(since) >= FADE => return None,
            Some(_) => true,
            None => false,
        };
        // The bar fills over the shortest time, and never past what is done.
        let progress = startup
            .fraction()
            .min(shown.as_secs_f32() / SHORTEST.as_secs_f32());
        let step = if startup.finished() {
            if leaving {
                "Ready"
            } else {
                "Starting Cliptera…"
            }
        } else if shown >= SHORTEST {
            // Said only when it takes longer than it should, and still if it
            // stops waiting.
            "Checking the media tools…"
        } else {
            "Starting Cliptera…"
        };
        Some(LoadingView {
            shown: true,
            leaving,
            progress,
            step: super::i18n::tr(step),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECKING: Startup = Startup {
        checked: 1,
        tools: 4,
    };
    const DONE: Startup = Startup {
        checked: 4,
        tools: 4,
    };

    fn at(loading: &mut Loading, start: Instant, ms: u64, startup: Startup) -> Option<LoadingView> {
        loading.view(startup, start + Duration::from_millis(ms))
    }

    #[test]
    fn stays_long_enough_to_be_seen_then_fades_out() {
        let start = Instant::now();
        let mut loading = Loading::new(start);
        let view = at(&mut loading, start, 0, CHECKING).unwrap();
        assert!(view.shown && !view.leaving);
        assert_eq!(view.progress, 0.0);
        assert_eq!(view.step, "Starting Cliptera…");
        // The tools were quick: the bar fills with the time.
        let view = at(&mut loading, start, 600, DONE).unwrap();
        assert!(!view.leaving);
        assert!((view.progress - 0.5).abs() < 1e-6, "{}", view.progress);
        let view = at(&mut loading, start, 1200, DONE).unwrap();
        assert!(view.leaving);
        assert_eq!(view.progress, 1.0);
        assert_eq!(view.step, "Ready");
        assert!(at(&mut loading, start, 1450, DONE).unwrap().leaving);
        assert_eq!(at(&mut loading, start, 1500, DONE), None);
    }

    #[test]
    fn waits_for_slow_tools_and_says_so() {
        let start = Instant::now();
        let mut loading = Loading::new(start);
        // Never past what is done.
        let view = at(&mut loading, start, 1000, CHECKING).unwrap();
        assert_eq!(view.progress, 0.25);
        assert_eq!(view.step, "Starting Cliptera…");
        let view = at(&mut loading, start, 5000, CHECKING).unwrap();
        assert!(!view.leaving);
        assert_eq!(view.progress, 0.25);
        assert_eq!(view.step, "Checking the media tools…");
        assert!(at(&mut loading, start, 5050, DONE).unwrap().leaving);
        assert_eq!(at(&mut loading, start, 5350, DONE), None);
    }

    #[test]
    fn never_keeps_the_window_waiting_for_long() {
        let start = Instant::now();
        let mut loading = Loading::new(start);
        assert!(!at(&mut loading, start, 14_900, CHECKING).unwrap().leaving);
        // It goes, without claiming the tools are ready.
        let view = at(&mut loading, start, 15_000, CHECKING).unwrap();
        assert!(view.leaving);
        assert_eq!(view.progress, 0.25);
        assert_eq!(view.step, "Checking the media tools…");
        assert_eq!(at(&mut loading, start, 15_300, CHECKING), None);
    }
}
