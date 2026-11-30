//! Session admission and teardown (C5).
//!
//! The supervisor owns one fact: how many tunnel sessions are live, and
//! whether admission is still open. Admission and the close of admission
//! happen under the one lock `watch::Sender` takes for a state change, so a
//! permit can never be granted once `shutdown` has begun.

use std::sync::Arc;

use overdrive_core::traits::clock::Clock;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::TunnelRefusal;

/// What the supervisor knows: live sessions and whether admission is closed.
#[derive(Debug, Default)]
struct Admission {
    live: usize,
    closed: bool,
}

#[derive(Debug)]
struct Shared {
    admission: watch::Sender<Admission>,
    cancel: CancellationToken,
}

/// Tracks live tunnel sessions and cancels them at shutdown.
#[derive(Debug)]
pub struct TunnelSupervisor {
    shared: Arc<Shared>,
}

/// A live session's permit: the session is live from `admit` until this drops.
#[must_use]
#[derive(Debug)]
pub struct SessionPermit {
    shared: Arc<Shared>,
}

impl TunnelSupervisor {
    /// A supervisor over the injected clock. The supervisor itself reads no
    /// time; the caller measures its drain on the same port.
    pub fn new(_clock: Arc<dyn Clock>) -> Self {
        let (admission, _) = watch::channel(Admission::default());
        Self { shared: Arc::new(Shared { admission, cancel: CancellationToken::new() }) }
    }

    /// Admits a session, or answers `Unavailable` once `shutdown` has begun.
    ///
    /// # Errors
    ///
    /// [`TunnelRefusal::Unavailable`] when `shutdown` has begun.
    pub fn admit(&self) -> Result<SessionPermit, TunnelRefusal> {
        let mut admitted = false;
        self.shared.admission.send_if_modified(|admission| {
            admitted = !admission.closed;
            if admitted {
                admission.live += 1;
            }
            admitted
        });
        if admitted {
            Ok(SessionPermit { shared: Arc::clone(&self.shared) })
        } else {
            Err(TunnelRefusal::Unavailable)
        }
    }

    /// The cancel token `shutdown` trips: every session waits on it at each
    /// await (the dial, the upgrade wait, the pumps) and ends cooperatively.
    pub(crate) fn cancel_token(&self) -> CancellationToken {
        self.shared.cancel.clone()
    }

    /// Number of live sessions.
    pub fn live_count(&self) -> usize {
        self.shared.admission.borrow().live
    }

    /// Stops admitting, cancels every session, and returns when none is live.
    /// Repeat calls return once no session is live.
    pub async fn shutdown(&self) {
        let mut admission = self.shared.admission.subscribe();
        self.shared.admission.send_modify(|state| state.closed = true);
        self.shared.cancel.cancel();
        drop(
            admission
                .wait_for(|state| state.live == 0)
                .await
                .unwrap_or_else(|_| unreachable!("the supervisor owns the admission sender")),
        );
    }
}

impl Drop for SessionPermit {
    fn drop(&mut self) {
        self.shared.admission.send_modify(|admission| admission.live -= 1);
    }
}
