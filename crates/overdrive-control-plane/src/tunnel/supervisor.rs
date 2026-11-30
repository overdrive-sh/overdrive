//! Session admission and teardown (C5).
// SCAFFOLD: true
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::unused_async,
    clippy::unused_self,
    clippy::doc_markdown
)]

use std::sync::Arc;

use overdrive_core::traits::clock::Clock;

use super::TunnelRefusal;

/// Tracks live tunnel sessions and cancels them at shutdown.
#[derive(Debug)]
pub struct TunnelSupervisor {
    _private: (),
}

/// A live session's permit: the session is live from `admit` until this drops.
#[must_use]
#[derive(Debug)]
pub struct SessionPermit {
    _private: (),
}

impl TunnelSupervisor {
    /// A supervisor over the injected clock.
    pub fn new(_clock: Arc<dyn Clock>) -> Self {
        // Construction is real so `AppState::new` fixtures keep building;
        // every behaviour below is RED.
        Self { _private: () }
    }

    /// Admits a session, or answers `Unavailable` once `shutdown` has begun.
    pub fn admit(&self) -> Result<SessionPermit, TunnelRefusal> {
        panic!("RED scaffold: tunnel session admission is not implemented")
    }

    /// Number of live sessions.
    pub fn live_count(&self) -> usize {
        panic!("RED scaffold: tunnel live_count is not implemented")
    }

    /// Stops admitting, cancels every session, and returns when none is live.
    pub async fn shutdown(&self) {
        panic!("RED scaffold: tunnel supervisor shutdown is not implemented")
    }
}
