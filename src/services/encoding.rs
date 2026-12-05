//! Whether exports may encode video on the graphics card. The controller
//! follows the setting; the media backends read it when an export starts.

use std::sync::atomic::{AtomicBool, Ordering};

static ON_CARD: AtomicBool = AtomicBool::new(true);

/// Applies to exports that start afterwards.
pub fn allow_card(on: bool) {
    ON_CARD.store(on, Ordering::Relaxed);
}

pub fn card_allowed() -> bool {
    ON_CARD.load(Ordering::Relaxed)
}
