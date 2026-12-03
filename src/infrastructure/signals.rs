//! Requests to end the process: Ctrl+C, `kill`, logging out.

use std::sync::atomic::{AtomicBool, Ordering};

static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the process was asked to end since [`listen`].
pub fn quit_asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

/// From now on being asked to end only sets [`quit_asked`]. Being asked again
/// ends the process at once.
#[cfg(unix)]
pub fn listen() {
    extern "C" fn asked(signal: libc::c_int) {
        ASKED.store(true, Ordering::Relaxed);
        // SAFETY: allowed in a signal handler.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    handle(&[libc::SIGINT, libc::SIGTERM, libc::SIGHUP], asked);
}

/// Hands requests to end on to a child process that is being waited for.
#[cfg(unix)]
pub fn forward_to(child: u32) {
    use std::sync::atomic::AtomicI32;
    static CHILD: AtomicI32 = AtomicI32::new(0);
    extern "C" fn forward(signal: libc::c_int) {
        // SAFETY: allowed in a signal handler.
        unsafe { libc::kill(CHILD.load(Ordering::Relaxed), signal) };
    }
    // A terminal sends Ctrl+C to the child itself.
    extern "C" fn ignore(_: libc::c_int) {}
    let Ok(child) = i32::try_from(child) else {
        return;
    };
    CHILD.store(child, Ordering::Relaxed);
    handle(&[libc::SIGTERM, libc::SIGHUP], forward);
    handle(&[libc::SIGINT], ignore);
}

#[cfg(unix)]
fn handle(signals: &[libc::c_int], handler: extern "C" fn(libc::c_int)) {
    for signal in signals {
        // SAFETY: the handlers above only do what is allowed in one.
        unsafe { libc::signal(*signal, handler as *const () as libc::sighandler_t) };
    }
}

#[cfg(not(unix))]
pub fn listen() {}

#[cfg(not(unix))]
pub fn forward_to(_child: u32) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn being_asked_to_end_is_noticed_instead() {
        listen();
        assert!(!quit_asked());
        // SAFETY: handled above.
        unsafe { libc::raise(libc::SIGHUP) };
        assert!(quit_asked());
    }
}
