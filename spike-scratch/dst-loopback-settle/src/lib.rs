//! Spike lib: a verbatim copy of the current gateway scenario evaluators (`gwrig_current`), plus the settle switch.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub mod gwrig_current;

/// When true, the copied rig awaits `tokio::time::sleep(1ns)` after every SimClock tick (the harness `settle()`).
pub static SETTLE: AtomicBool = AtomicBool::new(false);

pub async fn settle_if() {
    if SETTLE.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_nanos(1)).await;
    }
}
