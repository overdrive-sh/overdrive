//! Serve lifetime owner — the process-lifetime boundary of `overdrive serve`.
//!
//! [`crate::commands::serve::run`] starts the control plane and returns a
//! [`ServeHandle`]. This module owns what happens next: it waits for either
//! the control plane's typed internal shutdown request
//! ([`ServeHandle::shutdown_requested`]) or an operator stop signal, drives the
//! matching shutdown, and returns a typed [`ServeExit`] whose
//! [`ServeExit::exit_code`] the binary maps to the process exit status.
//!
//! Both nondeterministic inputs are injected at construction:
//!
//! - the operator stop-signal source ([`ServeSignals`]) — production binds
//!   real `SIGINT` / `SIGTERM` through [`OsServeSignals`]; tests drive their
//!   own source;
//! - the [`Clock`] that measures the fail-stop outer bound — production binds
//!   `SystemClock`; tests bind a simulated clock.
//!
//! `main.rs` constructs [`ServeLifetime`] and calls [`ServeLifetime::run`]; it
//! carries no selection, bound, or exit-status logic of its own, so the
//! library path the tests drive is the production path.
//!
//! Contract (`docs/feature/netns-density-295/feature-delta.md`, internal
//! fail-stop request to the CLI; ADR-0124): the internal request is selected
//! before the operator signal when both are ready; an operator stop keeps the
//! normal graceful shutdown and exit status `0`; a shared guest-network
//! fail-stop runs graceful shutdown under a hard [`FAIL_STOP_OUTER_BOUND`] and
//! exits status `1` whether shutdown drains, returns a typed error, or is
//! abandoned at the bound.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::guest_network::ServeShutdownRequest;
use overdrive_core::traits::clock::Clock;

use crate::commands::serve::ServeHandle;
use crate::http_client::CliError;

/// Hard outer bound on shutdown after a shared guest-network fail-stop
/// request. Measured on the injected [`Clock`].
pub const FAIL_STOP_OUTER_BOUND: Duration = Duration::from_secs(10);

/// An operator stop signal observed by the serve lifetime owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServeSignal {
    /// `SIGINT`.
    Interrupt,
    /// `SIGTERM`.
    Terminate,
}

impl ServeSignal {
    /// Canonical signal name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interrupt => "SIGINT",
            Self::Terminate => "SIGTERM",
        }
    }
}

/// Source of operator stop signals for [`ServeLifetime`].
///
/// # Contract
///
/// - `recv` resolves with the next stop signal delivered to the process and
///   stays pending while none has been delivered. It never resolves spuriously
///   and never busy-loops once the underlying source is exhausted — an
///   exhausted source stays pending forever.
/// - `recv` is cancellation safe: dropping the future before it resolves loses
///   no signal; a signal is consumed only by the poll that returns it.
pub trait ServeSignals: Send {
    /// Wait for the next operator stop signal.
    fn recv(&mut self) -> impl Future<Output = ServeSignal> + Send;
}

/// Production [`ServeSignals`] binding over the process's real `SIGINT` and
/// `SIGTERM` dispositions.
#[derive(Debug)]
pub struct OsServeSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

impl OsServeSignals {
    /// Install `SIGINT` and `SIGTERM` handlers on the current Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns the OS error when a handler cannot be registered.
    pub fn install() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }
}

impl ServeSignals for OsServeSignals {
    async fn recv(&mut self) -> ServeSignal {
        tokio::select! {
            biased;
            Some(()) = self.interrupt.recv() => ServeSignal::Interrupt,
            Some(()) = self.terminate.recv() => ServeSignal::Terminate,
            else => std::future::pending().await,
        }
    }
}

/// How shutdown ended after a shared guest-network fail-stop request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailStopCleanup {
    /// Graceful shutdown completed (successfully or with a typed, logged
    /// error) before [`FAIL_STOP_OUTER_BOUND`] elapsed.
    DrainedBeforeExit,
    /// [`FAIL_STOP_OUTER_BOUND`] elapsed first; shutdown was abandoned and the
    /// binary exits without awaiting runtime/task teardown.
    AbandonedAtExit,
}

impl FailStopCleanup {
    /// Canonical `cleanup=` evidence value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DrainedBeforeExit => "drained_before_exit",
            Self::AbandonedAtExit => "abandoned_at_exit",
        }
    }
}

/// Typed outcome of one serve lifetime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeExit {
    /// An operator stop signal was received and graceful shutdown completed.
    Stopped {
        /// The signal that ended the lifetime.
        signal: ServeSignal,
    },
    /// The control plane requested shutdown because shared guest-network
    /// ownership could not be recovered.
    SharedGuestNetworkFailStop {
        /// The exact typed request the control plane produced.
        request: ServeShutdownRequest,
        /// Whether shutdown drained or was abandoned at the outer bound.
        cleanup: FailStopCleanup,
    },
}

impl ServeExit {
    /// The process exit status this outcome maps to.
    #[must_use]
    pub const fn exit_code(&self) -> i32 {
        match self {
            Self::Stopped { .. } => 0,
            Self::SharedGuestNetworkFailStop { .. } => 1,
        }
    }
}

enum LifetimeEvent {
    Internal(ServeShutdownRequest),
    Signal(ServeSignal),
}

/// The `overdrive serve` process-lifetime owner.
pub struct ServeLifetime<S> {
    signals: S,
    clock: Arc<dyn Clock>,
}

impl<S: ServeSignals> ServeLifetime<S> {
    /// Construct the lifetime owner over its injected signal source and clock.
    #[must_use]
    pub fn new(signals: S, clock: Arc<dyn Clock>) -> Self {
        Self { signals, clock }
    }

    /// Own `handle` until the control plane requests shutdown or an operator
    /// stop signal arrives, drive the matching shutdown, and return the typed
    /// outcome.
    ///
    /// When the internal request and an operator signal are both ready, the
    /// internal request wins.
    ///
    /// # Errors
    ///
    /// Returns the typed [`CliError::ServerShutdown`] when graceful shutdown
    /// after an operator stop signal fails. A shared guest-network fail-stop
    /// never returns `Err`: its shutdown result is logged and the outcome is
    /// always [`ServeExit::SharedGuestNetworkFailStop`].
    pub async fn run(self, handle: ServeHandle) -> Result<ServeExit, CliError> {
        self.run_with(handle, ServeHandle::shutdown_requested, ServeHandle::shutdown).await
    }

    /// [`Self::run`] over the handle's two operations: `requested` waits for
    /// the control plane's internal shutdown request while borrowing the
    /// handle, and `shutdown` consumes the handle on whichever path ends the
    /// lifetime.
    async fn run_with<H, R, D>(
        mut self,
        mut handle: H,
        mut requested: R,
        shutdown: D,
    ) -> Result<ServeExit, CliError>
    where
        R: AsyncFnMut(&mut H) -> ServeShutdownRequest,
        D: AsyncFnOnce(H) -> Result<(), CliError>,
    {
        let event = tokio::select! {
            biased;
            request = requested(&mut handle) => LifetimeEvent::Internal(request),
            signal = self.signals.recv() => LifetimeEvent::Signal(signal),
        };
        match event {
            LifetimeEvent::Internal(request) => {
                Ok(fail_stop(self.clock.as_ref(), handle, shutdown, request).await)
            }
            LifetimeEvent::Signal(signal) => stop(handle, shutdown, signal).await,
        }
    }
}

async fn fail_stop<H>(
    clock: &dyn Clock,
    handle: H,
    shutdown: impl AsyncFnOnce(H) -> Result<(), CliError>,
    request: ServeShutdownRequest,
) -> ServeExit {
    tracing::error!(
        name: "serve.shared_guest_network_fail_stop",
        request = ?request,
        outer_bound = ?FAIL_STOP_OUTER_BOUND,
        "shared guest-network fail-stop requested; shutting down within the outer bound"
    );
    let cleanup = tokio::select! {
        biased;
        result = shutdown(handle) => {
            if let Err(error) = result {
                tracing::error!(
                    name: "serve.fail_stop_shutdown_failed",
                    error = %error,
                    "graceful shutdown after shared guest-network fail-stop returned a typed error"
                );
            }
            FailStopCleanup::DrainedBeforeExit
        }
        () = clock.sleep(FAIL_STOP_OUTER_BOUND) => FailStopCleanup::AbandonedAtExit,
    };
    tracing::error!(
        name: "guest_network.shared_owner_fail_stop",
        cleanup = cleanup.as_str(),
        request = ?request,
        "shared guest-network fail-stop shutdown ended"
    );
    ServeExit::SharedGuestNetworkFailStop { request, cleanup }
}

async fn stop<H>(
    handle: H,
    shutdown: impl AsyncFnOnce(H) -> Result<(), CliError>,
    signal: ServeSignal,
) -> Result<ServeExit, CliError> {
    tracing::info!(signal = signal.as_str(), "{} received; shutting down", signal.as_str());
    shutdown(handle).await?;
    Ok(ServeExit::Stopped { signal })
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::doc_markdown,
    reason = "test code: `expect` names the broken precondition; CONTRACT_SHAPE is the contract-shape tag"
)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use async_trait::async_trait;
    use overdrive_core::guest_network::{
        ServeShutdownRequest, SharedGuestNetworkComponent, SharedGuestNetworkFailStop,
        SharedGuestNetworkFailStopCause,
    };
    use overdrive_core::traits::clock::Clock;
    use overdrive_sim::adapters::clock::SimClock;
    use tokio::sync::{Notify, mpsc, oneshot};

    use super::*;
    /// A [`ServeSignals`] source whose signals are delivered by the test through a
    /// [`SignalDriver`]. A signal sent before the lifetime starts is ready on the
    /// lifetime's first poll.
    struct DrivenSignals {
        rx: mpsc::UnboundedReceiver<ServeSignal>,
        consumed: Arc<AtomicUsize>,
    }

    /// The test's handle for delivering operator signals and observing whether
    /// the lifetime consumed any.
    #[derive(Clone)]
    struct SignalDriver {
        tx: mpsc::UnboundedSender<ServeSignal>,
        consumed: Arc<AtomicUsize>,
    }

    fn driven_signals() -> (DrivenSignals, SignalDriver) {
        let (tx, rx) = mpsc::unbounded_channel();
        let consumed = Arc::new(AtomicUsize::new(0));
        (DrivenSignals { rx, consumed: Arc::clone(&consumed) }, SignalDriver { tx, consumed })
    }

    impl SignalDriver {
        /// Deliver one operator signal.
        fn deliver(&self, signal: ServeSignal) {
            self.tx.send(signal).expect("the lifetime's signal source is alive");
        }

        /// How many delivered signals the lifetime has consumed.
        fn consumed(&self) -> usize {
            self.consumed.load(Ordering::SeqCst)
        }
    }

    impl ServeSignals for DrivenSignals {
        async fn recv(&mut self) -> ServeSignal {
            match self.rx.recv().await {
                Some(signal) => {
                    self.consumed.fetch_add(1, Ordering::SeqCst);
                    signal
                }
                None => std::future::pending().await,
            }
        }
    }

    /// A [`Clock`] over [`SimClock`] that records every requested sleep and
    /// notifies the test each time one is armed. Logical time passes only when
    /// the test calls [`RecordingClock::advance`].
    #[derive(Clone)]
    struct RecordingClock {
        sim: SimClock,
        armed: Arc<std::sync::Mutex<Vec<Duration>>>,
        notify: Arc<Notify>,
    }

    impl RecordingClock {
        fn new() -> Self {
            Self {
                sim: SimClock::new(),
                armed: Arc::new(std::sync::Mutex::new(Vec::new())),
                notify: Arc::new(Notify::new()),
            }
        }

        /// Every sleep duration requested so far, in request order.
        fn armed(&self) -> Vec<Duration> {
            self.armed.lock().expect("armed-sleep log").clone()
        }

        /// Resolve once at least one sleep has been armed.
        async fn wait_armed(&self) {
            loop {
                let notified = self.notify.notified();
                if !self.armed.lock().expect("armed-sleep log").is_empty() {
                    return;
                }
                notified.await;
            }
        }

        /// Advance logical time, waking every sleep whose deadline has passed.
        fn advance(&self, by: Duration) {
            self.sim.tick(by);
        }
    }

    #[async_trait]
    impl Clock for RecordingClock {
        fn now(&self) -> Instant {
            self.sim.now()
        }

        fn unix_now(&self) -> Duration {
            self.sim.unix_now()
        }

        async fn sleep(&self, duration: Duration) {
            self.armed.lock().expect("armed-sleep log").push(duration);
            self.notify.notify_waiters();
            self.sim.sleep(duration).await;
        }
    }

    const OBSERVATION_BOUND: Duration = Duration::from_secs(30);

    fn ip_rules_request() -> ServeShutdownRequest {
        ServeShutdownRequest::SharedGuestNetwork(SharedGuestNetworkFailStop {
            component: SharedGuestNetworkComponent::IpRules,
            cause: SharedGuestNetworkFailStopCause::RecoveryDeadlineExceeded,
            attempts: 3,
            elapsed: Duration::from_secs(8),
        })
    }

    /// How the scripted handle's graceful shutdown ends.
    enum Ending {
        Immediately,
        AfterBoundArmed,
        Never,
    }

    /// The test's side of a scripted handle: it sends the internal request when the test says so,
    /// and is told when the lifetime owner is parked waiting for one.
    struct Control {
        request: oneshot::Sender<ServeShutdownRequest>,
        parked: Arc<Notify>,
    }

    /// The handle's two operations, scripted: the internal request arrives only when the test sends
    /// it; shutdown ends as `ending` says.
    struct ScriptedHandle {
        request: Option<oneshot::Receiver<ServeShutdownRequest>>,
        parked: Arc<Notify>,
        ending: Ending,
        clock: RecordingClock,
    }

    impl ScriptedHandle {
        fn new(clock: &RecordingClock, ending: Ending) -> (Control, Self) {
            let (tx, rx) = oneshot::channel();
            let parked = Arc::new(Notify::new());
            let control = Control { request: tx, parked: Arc::clone(&parked) };
            (control, Self { request: Some(rx), parked, ending, clock: clock.clone() })
        }

        async fn requested(&mut self) -> ServeShutdownRequest {
            // Polled by the lifetime owner's select: from here it is waiting on this operation.
            self.parked.notify_one();
            match self.request.take() {
                Some(rx) => match rx.await {
                    Ok(request) => request,
                    Err(_) => std::future::pending().await,
                },
                None => std::future::pending().await,
            }
        }

        async fn shutdown(self) -> Result<(), CliError> {
            match self.ending {
                Ending::Immediately => Ok(()),
                Ending::AfterBoundArmed => {
                    self.clock.wait_armed().await;
                    Ok(())
                }
                Ending::Never => std::future::pending().await,
            }
        }
    }

    /// An operator SIGINT on a healthy serve is the normal graceful shutdown: exit status 0 and no
    /// fail-stop outer bound armed. The lifetime is held pending through an interval first, so the
    /// test also covers the wait: no fail-stop request arrives, logical time passes well beyond the
    /// outer bound, and during the wait nothing arms a timer and the owner does not end.
    /// After a repaired shared-network loss the lifetime owner keeps serving and ends only on the
    /// operator interrupt.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn an_operator_interrupt_stops_a_healthy_serve_with_status_zero() {
        let clock = RecordingClock::new();
        let (signals, driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::Immediately);
        let lifetime = tokio::spawn(ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
            handle,
            ScriptedHandle::requested,
            ScriptedHandle::shutdown,
        ));

        // The owner is parked on its select (it has polled the handle's request operation).
        tokio::time::timeout(OBSERVATION_BOUND, control.parked.notified())
            .await
            .expect("the lifetime owner parks waiting for a request or a signal");

        // The wait: logical time passes well past the fail-stop outer bound and the owner is
        // scheduled repeatedly; with no request and no signal it keeps serving and arms nothing.
        clock.advance(FAIL_STOP_OUTER_BOUND * 3);
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert!(
            clock.armed().is_empty(),
            "a lifetime that is waiting arms no fail-stop outer bound"
        );
        assert!(
            !lifetime.is_finished(),
            "with no request and no signal the lifetime keeps serving"
        );
        assert_eq!(driver.consumed(), 0, "no signal was delivered, so none was consumed");

        // Only now the operator interrupts.
        driver.deliver(ServeSignal::Interrupt);
        let exit = tokio::time::timeout(OBSERVATION_BOUND, lifetime)
            .await
            .expect("the lifetime ends once the operator interrupts")
            .expect("the lifetime task joins")
            .expect("a graceful stop is Ok");

        assert!(
            matches!(exit, ServeExit::Stopped { signal: ServeSignal::Interrupt }),
            "an operator SIGINT ends a healthy serve lifetime as Stopped(Interrupt): {exit:?}"
        );
        assert_eq!(exit.exit_code(), 0, "a healthy SIGINT shutdown exits with status 0");
        assert!(
            clock.armed().is_empty(),
            "a healthy SIGINT shutdown arms no fail-stop outer bound"
        );
        assert_eq!(driver.consumed(), 1, "the one SIGINT delivered after the wait was consumed");
        drop(control);
    }

    /// The internal fail-stop request wins over an operator signal that is ready at the same poll,
    /// arms the ten-second outer bound once, drains, and maps to exit status 1.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one() {
        let clock = RecordingClock::new();
        let (signals, driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::AfterBoundArmed);
        control.request.send(ip_rules_request()).expect("the handle is alive");
        driver.deliver(ServeSignal::Interrupt);

        let exit = tokio::time::timeout(
            OBSERVATION_BOUND,
            ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
                handle,
                ScriptedHandle::requested,
                ScriptedHandle::shutdown,
            ),
        )
        .await
        .expect("the lifetime ends")
        .expect("a fail-stop is never Err");

        match &exit {
            ServeExit::SharedGuestNetworkFailStop { request, cleanup } => {
                assert_eq!(request, &ip_rules_request(), "the delivered request is the outcome's");
                assert_eq!(
                    *cleanup,
                    FailStopCleanup::DrainedBeforeExit,
                    "an unobstructed shutdown drains"
                );
            }
            other @ ServeExit::Stopped { .. } => {
                panic!("the internal request must win over the ready SIGINT: {other:?}")
            }
        }
        assert_eq!(driver.consumed(), 0, "the SIGINT ready at the same poll was never consumed");
        assert_eq!(
            clock.armed(),
            vec![FAIL_STOP_OUTER_BOUND],
            "exactly the ten-second bound is armed"
        );
        assert_eq!(exit.exit_code(), 1, "a shared-network fail-stop maps to exit status 1");
    }

    /// When the ten-second outer bound elapses on the injected clock before shutdown completes,
    /// the lifetime stops waiting, reports the abandonment, and still maps to exit status 1.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses() {
        let clock = RecordingClock::new();
        let (signals, _driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::Never);
        let lifetime = tokio::spawn(ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
            handle,
            ScriptedHandle::requested,
            ScriptedHandle::shutdown,
        ));
        control.request.send(ip_rules_request()).expect("the handle is alive");

        tokio::time::timeout(OBSERVATION_BOUND, clock.wait_armed())
            .await
            .expect("the lifetime arms the outer bound when shutdown starts");
        assert_eq!(clock.armed(), vec![FAIL_STOP_OUTER_BOUND]);
        clock.advance(FAIL_STOP_OUTER_BOUND);

        let exit = tokio::time::timeout(OBSERVATION_BOUND, lifetime)
            .await
            .expect("the lifetime ends once the bound elapses")
            .expect("the lifetime task joins")
            .expect("a fail-stop is never Err");
        assert!(
            matches!(
                exit,
                ServeExit::SharedGuestNetworkFailStop {
                    cleanup: FailStopCleanup::AbandonedAtExit,
                    ..
                }
            ),
            "shutdown is abandoned when ten seconds elapse on the injected clock: {exit:?}"
        );
        assert_eq!(
            exit.exit_code(),
            1,
            "an abandoned fail-stop shutdown still maps to exit status 1"
        );
    }
}
