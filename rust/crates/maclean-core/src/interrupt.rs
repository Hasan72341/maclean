//! Stopping a removal cleanly. While a removal runs, Ctrl+C or a termination
//! signal asks it to stop after the item in hand rather than at once, so
//! every removal made is still logged and summarised.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static STOP: AtomicBool = AtomicBool::new(false);
static REMOVING: AtomicUsize = AtomicUsize::new(0);

/// Held while removing; a signal then asks for a stop instead of exiting.
pub struct Removing(());

impl Removing {
    pub fn start() -> Removing {
        REMOVING.fetch_add(1, Ordering::SeqCst);
        Removing(())
    }
}

impl Drop for Removing {
    fn drop(&mut self) {
        REMOVING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether a removal is under way. Safe to call from a signal handler.
pub fn removing() -> bool {
    REMOVING.load(Ordering::SeqCst) > 0
}

/// Asks the removal under way to stop. Safe to call from a signal handler;
/// returns whether a stop had already been asked for.
pub fn request_stop() -> bool {
    STOP.swap(true, Ordering::SeqCst)
}

/// Whether a stop was asked for.
pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// What a removal records for an item it did not reach.
pub const NOT_REACHED: &str = "stopped before it was reached";
