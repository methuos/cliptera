//! Follows the seeks sent to mpv, so that it is known when the picture of the
//! last one is there.
//!
//! mpv answers a seek with a reply (it took it), `SEEK` (it began) and
//! `PLAYBACK_RESTART` (its picture is there), in this order, and drops a seek
//! it hadn't begun when another comes. Between them it may draw the picture of
//! before once more, about 0.1 s in, which is not to be shown.
//!
//! An exact seek that comes while another one is being carried out would wait
//! up to 0.3 s for that one's picture, which nobody wants any more. A seek to a
//! keyframe ends it at once, so one goes first and the exact one follows.
//!
//! Steps, as an arrow key held down makes them, would so end each other before
//! any picture came. Of these the one under way is let finish and be seen, and
//! only the last asked for meanwhile follows.

use std::time::{Duration, Instant};

/// A seek whose picture never came is given up after this long: pictures are
/// never held back for good.
pub(super) const PATIENCE: Duration = Duration::from_secs(5);
/// The same for a video that comes over the network, where a slow connection
/// may take this long.
pub(super) const ONLINE_PATIENCE: Duration = Duration::from_secs(30);

/// Where to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    /// As mpv reads it.
    pub seconds: String,
    /// To the very frame; otherwise to the keyframe before it, which takes a
    /// fraction of the time.
    pub exact: bool,
    /// Waits for the picture of the one under way instead of ending it.
    pub patient: bool,
    /// Whoever asked knows it by this.
    pub ticket: u64,
}

/// A target with its number, to be sent to mpv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seek {
    pub number: u64,
    pub to: Target,
}

#[derive(Debug)]
pub(super) struct Seeks {
    patience: Duration,
    count: u64,
    /// The last one asked for, until its picture is there.
    asked: Option<(Seek, Instant)>,
    /// `asked` is sent once mpv has begun this one, which ends an outdated
    /// seek.
    held: Option<u64>,
    /// Goes to mpv after the picture of `asked`.
    later: Option<Target>,
    /// The last one mpv took, and the one it carries out.
    taken: u64,
    begun: u64,
}

impl Default for Seeks {
    fn default() -> Self {
        Self {
            patience: PATIENCE,
            count: 0,
            asked: None,
            held: None,
            later: None,
            taken: 0,
            begun: 0,
        }
    }
}

impl Seeks {
    /// How long the picture of a seek is waited for in what is opened next.
    pub fn wait_for(&mut self, patience: Duration) {
        self.patience = patience;
    }

    /// Asks for another place. Returns what to send to mpv now, if anything.
    pub fn ask(&mut self, to: Target, now: Instant) -> Option<Seek> {
        let outdated = self.waiting(now)
            && self
                .asked
                .as_ref()
                .is_some_and(|(seek, _)| seek.to.exact && seek.number == self.begun);
        if outdated && to.patient && self.held.is_none() {
            self.later = Some(to);
            return None;
        }
        self.later = None;
        if self.held.is_some() {
            // The one that ends the outdated seek is on its way already.
            self.asked = Some((self.number(to), now));
            return None;
        }
        let ends_it = (outdated && to.exact).then(|| {
            let seek = self.number(Target {
                exact: false,
                ..to.clone()
            });
            self.held = Some(seek.number);
            seek
        });
        let seek = self.number(to);
        self.asked = Some((seek.clone(), now));
        Some(ends_it.unwrap_or(seek))
    }

    fn number(&mut self, to: Target) -> Seek {
        self.count += 1;
        Seek {
            number: self.count,
            to,
        }
    }

    /// mpv took a seek.
    pub fn taken(&mut self, number: u64) {
        self.taken = number;
    }

    /// mpv began the last seek it took. Returns what to send to it now.
    pub fn began(&mut self) -> Option<Seek> {
        self.begun = self.taken;
        self.held.take_if(|ends_it| *ends_it == self.begun)?;
        self.asked.as_ref().map(|(seek, _)| seek.clone())
    }

    /// The picture of the seek mpv carried out is there. Returns that seek if
    /// it was the last one asked for.
    pub fn arrived(&mut self) -> Option<Target> {
        let (seek, _) = self.asked.as_ref()?;
        if self.held.is_some() || seek.number != self.begun {
            return None;
        }
        self.asked.take().map(|(seek, _)| seek.to)
    }

    /// What waited for the picture that has arrived: to be sent now.
    pub fn later(&mut self, now: Instant) -> Option<Seek> {
        // Until it has, or if it never does, it goes on waiting.
        let to = self.later.take_if(|_| self.asked.is_none())?;
        self.ask(to, now)
    }

    /// Whether what mpv draws is still of another place.
    pub fn waiting(&self, now: Instant) -> bool {
        let asked = self.asked.as_ref();
        asked.is_some_and(|(_, since)| now.duration_since(*since) < self.patience)
    }

    /// Whether mpv hasn't begun the last one yet: the time it tells is of
    /// where it was.
    pub fn ahead(&self, now: Instant) -> bool {
        let asked = self.asked.as_ref();
        self.waiting(now)
            && (self.later.is_some() || asked.is_some_and(|(seek, _)| seek.number != self.begun))
    }

    /// mpv refused a seek. Returns what won't come because of it.
    pub fn refused(&mut self, number: u64) -> Option<Target> {
        let last = self.asked.as_ref().map(|(seek, _)| seek.number);
        (self.held == Some(number) || last == Some(number))
            .then(|| self.forget())
            .flatten()
    }

    /// mpv has another file, or none: nothing is waited for. Returns what was.
    pub fn forget(&mut self) -> Option<Target> {
        self.held = None;
        self.later = None;
        self.asked.take().map(|(seek, _)| seek.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(seconds: &str) -> Target {
        Target {
            seconds: seconds.into(),
            exact: true,
            patient: false,
            ticket: 0,
        }
    }

    fn near(seconds: &str) -> Target {
        Target {
            exact: false,
            ..exact(seconds)
        }
    }

    /// mpv takes and begins `seek`.
    fn carry_out(seeks: &mut Seeks, seek: &Seek) -> Option<Seek> {
        seeks.taken(seek.number);
        seeks.began()
    }

    #[test]
    fn a_picture_is_waited_for_until_its_seek_is_done() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        assert!(!seeks.waiting(now));
        assert_eq!(seeks.arrived(), None, "a file that opened, not a seek");

        let seek = seeks.ask(exact("4"), now).unwrap();
        assert!(seek.to.exact);
        assert!(seeks.waiting(now) && seeks.ahead(now));
        // What was going on before mpv took it isn't it.
        assert_eq!(seeks.arrived(), None);
        assert_eq!(carry_out(&mut seeks, &seek), None);
        // From here on mpv tells the time gone to.
        assert!(seeks.waiting(now) && !seeks.ahead(now));
        assert_eq!(seeks.arrived(), Some(exact("4")));
        assert!(!seeks.waiting(now) && !seeks.ahead(now));
        assert_eq!(seeks.arrived(), None, "once");
    }

    #[test]
    fn an_outdated_exact_seek_is_ended_and_only_the_last_one_counts() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        let first = seeks.ask(exact("1"), now).unwrap();
        carry_out(&mut seeks, &first);

        // mpv is busy with it: a quick one goes first.
        let ends_it = seeks.ask(exact("2"), now).unwrap();
        assert_eq!(ends_it.to, near("2"));
        // More clicks meanwhile send nothing more.
        assert_eq!(seeks.ask(exact("3"), now), None);
        assert_eq!(seeks.ask(exact("4"), now), None);
        // The first one's picture came after all: too late.
        assert_eq!(seeks.arrived(), None);

        let last = carry_out(&mut seeks, &ends_it).expect("the exact one follows");
        assert_eq!(last.to, exact("4"));
        // The quick one's picture is of another place.
        assert_eq!(seeks.arrived(), None);
        assert!(seeks.waiting(now));
        assert_eq!(carry_out(&mut seeks, &last), None);
        assert_eq!(seeks.arrived(), Some(exact("4")));
    }

    #[test]
    fn a_seek_mpv_has_not_begun_is_simply_replaced() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        seeks.ask(exact("1"), now).unwrap();
        // mpv drops the one it hadn't begun by itself.
        let second = seeks.ask(exact("2"), now).unwrap();
        assert_eq!(second.to, exact("2"));
        carry_out(&mut seeks, &second);
        assert_eq!(seeks.arrived(), Some(exact("2")));

        // One to a keyframe ends an exact one by itself.
        let third = seeks.ask(exact("3"), now).unwrap();
        carry_out(&mut seeks, &third);
        let quick = seeks.ask(near("9"), now).unwrap();
        assert_eq!(quick.to, near("9"));
        assert_eq!(carry_out(&mut seeks, &quick), None);
        assert_eq!(seeks.arrived(), Some(near("9")));
    }

    #[test]
    fn steps_let_the_one_under_way_be_seen_and_only_the_last_follows() {
        let step = |seconds: &str| Target {
            patient: true,
            ..exact(seconds)
        };
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        let first = seeks.ask(step("1"), now).expect("nothing to wait for");
        carry_out(&mut seeks, &first);
        for seconds in ["2", "3", "4"] {
            assert_eq!(seeks.ask(step(seconds), now), None);
        }
        // The time mpv tells is of the first; the mark is ahead of it.
        assert!(seeks.ahead(now));
        assert_eq!(seeks.later(now), None, "not before its picture");
        assert_eq!(seeks.arrived(), Some(step("1")), "it is seen");
        let last = seeks.later(now).expect("the last one follows");
        assert_eq!(last.to, step("4"));
        assert_eq!(seeks.later(now), None);
        carry_out(&mut seeks, &last);

        // A click doesn't wait: it ends the step, and what waited is dropped.
        seeks.ask(step("5"), now);
        let ends_it = seeks.ask(exact("9"), now).unwrap();
        assert_eq!(ends_it.to, near("9"));
        let click = carry_out(&mut seeks, &ends_it).unwrap();
        carry_out(&mut seeks, &click);
        assert_eq!(seeks.arrived(), Some(exact("9")));
        assert_eq!(seeks.later(now), None);
    }

    #[test]
    fn only_a_refusal_of_what_is_waited_for_counts() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        let first = seeks.ask(exact("1"), now).unwrap();
        let second = seeks.ask(exact("2"), now).unwrap();
        assert_eq!(seeks.refused(first.number), None);
        assert!(seeks.waiting(now));
        assert_eq!(seeks.refused(second.number), Some(exact("2")));
        assert!(!seeks.waiting(now));
        // The quick one before an exact one takes it along.
        let third = seeks.ask(exact("3"), now).unwrap();
        carry_out(&mut seeks, &third);
        let ends_it = seeks.ask(exact("4"), now).unwrap();
        assert_eq!(seeks.refused(ends_it.number), Some(exact("4")));
        assert_eq!(seeks.refused(ends_it.number), None);
    }

    #[test]
    fn pictures_are_never_held_back_for_good() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        seeks.ask(exact("1"), now);
        assert!(seeks.waiting(now + PATIENCE / 2));
        assert!(!seeks.waiting(now + PATIENCE));

        seeks.ask(exact("2"), now);
        assert_eq!(seeks.forget(), Some(exact("2")));
        assert!(!seeks.waiting(now));
        assert_eq!(seeks.forget(), None);
        // Later ones work as before.
        let seek = seeks.ask(exact("3"), now).unwrap();
        carry_out(&mut seeks, &seek);
        assert_eq!(seeks.arrived(), Some(exact("3")));
    }
    #[test]
    fn over_the_network_a_picture_is_waited_for_longer() {
        let (mut seeks, now) = (Seeks::default(), Instant::now());
        seeks.wait_for(ONLINE_PATIENCE);
        let seek = seeks.ask(exact("4"), now).unwrap();
        carry_out(&mut seeks, &seek);
        assert!(seeks.waiting(now + PATIENCE * 2));
        assert!(!seeks.waiting(now + ONLINE_PATIENCE), "not for good");
        // It comes after all: it is still the one asked for.
        assert_eq!(seeks.arrived(), Some(exact("4")));
    }
}
