//! The convergence scheduler — the broker-driven admission loop and its
//! boot-anchored resync pass, as one owner.
//!
//! Each iteration admits eligible evaluations from the `EvaluationBroker` up
//! to the fixed owner capacity and drives them as concurrently-owned
//! `run_convergence_tick` futures. Cancellation closes admission and the
//! owner drains every admitted evaluation before the loop ends.
//!
//! The loop also runs the resync pass: one pass at boot, then one every
//! [`RESYNC_PASS_PERIOD`] anchored at `previous + period` on the injected
//! clock (re-armed at most once per period, no drift). A pass submits every
//! registered reconciler's managed targets through the broker; it is the
//! level-triggered backstop for every reconciler.
//!
//! Without this loop, `submit_workload` and `stop_workload` would only write
//! to the `IntentStore` — the broker would never be drained, no allocations
//! would ever be scheduled, and `cluster_status.broker.dispatched` would
//! permanently read 0. See
//! `docs/feature/fix-convergence-loop-not-spawned/bugfix-rca.md`.
//!
//! The cadence sleep goes through the injected `Clock`: production
//! (`SystemClock`) parks on a real timer; DST (`SimClock`) parks until the
//! harness advances logical time past the deadline. Either way the loop
//! suspends between ticks rather than busy-polling.
//!
//! The owner is separate from the task that runs it: [`ConvergenceScheduler::run`]
//! is the production task, a `select!` over the owner's own decisions
//! (shutdown, completion, pass, clock sleep). Whoever holds the scheduler
//! decides when those decisions are taken.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::eval_broker::Evaluation;
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::traits::clock::Clock;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::reconciler_runtime::{self, ConvergenceError, run_convergence_tick};

/// Period of the resync pass (D-2): every registered reconciler re-evaluates
/// all of its managed targets once per period, whatever woke them before.
const RESYNC_PASS_PERIOD: Duration = Duration::from_secs(30);

/// The fixed owner capacity: at most this many evaluations are in flight.
const CONVERGENCE_MAX_IN_FLIGHT: usize = 8;

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// One admitted evaluation, driven to its end.
type EvaluationFuture = Pin<Box<dyn Future<Output = Completion> + Send>>;

/// The resync pass in flight. Polled beside the admitted evaluations: it takes
/// the same read locks a tick holds across its hydration, so awaiting it inline
/// would stop the loop polling the tick that holds them.
type ResyncPassFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One reading of the clock, taken once per scheduling decision so admission,
/// the pass schedule and the next wake all see the same instant.
#[derive(Clone, Copy)]
pub struct Moment {
    now: Instant,
    now_unix: UnixInstant,
}

/// An admitted evaluation's end, handed back to
/// [`ConvergenceScheduler::record_completion`].
pub struct Completion {
    eval: Evaluation,
    tick: u64,
    started: Instant,
    result: Result<(), ConvergenceError>,
}

/// Admission state. `Draining` is entered once, on shutdown.
enum Admission {
    Open,
    Draining(Drain),
}

struct Drain {
    admitted_at_close: usize,
    completed: usize,
    started: Instant,
}

pub struct ConvergenceScheduler {
    state: AppState,
    clock: Arc<dyn Clock>,
    cadence: Duration,
    shutdown: CancellationToken,
    /// The boot pass runs on the first iteration; the next is anchored at
    /// `previous + period` on the boot grid.
    next_pass_at: UnixInstant,
    pub(crate) pass: Option<ResyncPassFuture>,
    tick_n: u64,
    admission: Admission,
    active_targets: BTreeSet<TargetResource>,
    /// The admitted evaluations, keyed by their target (the broker admits at
    /// most one evaluation per target, per `active_targets`).
    pub(crate) in_flight: BTreeMap<TargetResource, EvaluationFuture>,
}

impl ConvergenceScheduler {
    pub(crate) fn new(
        state: AppState,
        clock: Arc<dyn Clock>,
        cadence: Duration,
        shutdown: CancellationToken,
    ) -> Self {
        let next_pass_at = UnixInstant::from_clock(&*clock);
        Self {
            state,
            clock,
            cadence,
            shutdown,
            next_pass_at,
            pass: None,
            tick_n: 0,
            admission: Admission::Open,
            active_targets: BTreeSet::new(),
            in_flight: BTreeMap::new(),
        }
    }

    /// The production task: decide, then wait for the next thing to decide on.
    pub(crate) async fn run(mut self) {
        let shutdown = self.shutdown.clone();
        loop {
            let at = self.moment();
            self.start_pass_if_due(at);
            self.admit_ready(at);
            let sleep_for = self.next_wake(at);

            if self.drained() {
                self.log_drain_completed();
                break;
            }

            tokio::select! {
                biased;
                () = shutdown.cancelled(), if self.admission_open() => {
                    self.close_admission();
                }
                completion = next_completion(&mut self.in_flight), if !self.in_flight.is_empty() => {
                    self.record_completion(completion);
                }
                Some(()) = futures::future::OptionFuture::from(self.pass.as_mut()), if self.pass.is_some() => {
                    self.pass = None;
                }
                () = self.state.runtime.submitted(), if self.admission_open() => {}
                () = self.clock.sleep(sleep_for), if self.admission_open() => {}
            }
        }
    }

    pub(crate) fn moment(&self) -> Moment {
        Moment { now: self.clock.now(), now_unix: UnixInstant::from_clock(&*self.clock) }
    }

    fn admission_open(&self) -> bool {
        matches!(self.admission, Admission::Open)
    }

    /// Start the resync pass when one is due and none is running.
    pub(crate) fn start_pass_if_due(&mut self, at: Moment) {
        if !self.admission_open() || self.pass.is_some() || self.next_pass_at > at.now_unix {
            return;
        }
        let state_for_pass = self.state.clone();
        self.pass = Some(Box::pin(async move {
            reconciler_runtime::run_resync_pass(&state_for_pass).await;
        }));
        // Anchored to the prior pass (`+= period`), so the schedule never
        // drifts and starts at most one pass per decision.
        self.next_pass_at = self.next_pass_at + RESYNC_PASS_PERIOD;
    }

    /// Admit the broker's eligible evaluations, up to the owner capacity,
    /// excluding targets already in flight.
    pub(crate) fn admit_ready(&mut self, at: Moment) {
        if !self.admission_open() {
            return;
        }
        let capacity = CONVERGENCE_MAX_IN_FLIGHT.saturating_sub(self.in_flight.len());
        if capacity == 0 {
            return;
        }
        let pending = {
            let mut broker = self.state.runtime.broker();
            broker.drain_pending(capacity, &self.active_targets, at.now, at.now_unix)
        };
        for (eval, queued_for) in pending {
            self.admit(eval, queued_for, at);
        }
    }

    fn admit(&mut self, eval: Evaluation, queued_for: Duration, at: Moment) {
        let tick = self.tick_n;
        self.tick_n = self.tick_n.saturating_add(1);
        let deadline = at.now + self.cadence;
        let claimed = self.active_targets.insert(eval.target.clone());
        debug_assert!(
            claimed,
            "the broker admits at most one evaluation per target: drain_pending excludes active targets"
        );
        let active_count = self.in_flight.len().saturating_add(1);
        tracing::info!(
            name: "convergence.evaluation.admitted",
            reconciler = %eval.reconciler,
            target = %eval.target.as_str(),
            tick,
            queue_ms = duration_millis(queued_for),
            active = active_count,
            capacity = CONVERGENCE_MAX_IN_FLIGHT,
        );
        let state_for_eval = self.state.clone();
        let target = eval.target.clone();
        let now = at.now;
        let evaluation: EvaluationFuture = Box::pin(async move {
            let started = state_for_eval.clock.now();
            let result = run_convergence_tick(
                &state_for_eval,
                &eval.reconciler,
                &eval.target,
                now,
                tick,
                deadline,
            )
            .await;
            Completion { eval, tick, started, result }
        });
        let displaced = self.in_flight.insert(target, evaluation);
        debug_assert!(displaced.is_none(), "the broker admits at most one evaluation per target");
    }

    /// How long the loop may park before it must decide again: the cadence,
    /// shortened to the broker's next eligibility while capacity remains, and
    /// to the next resync pass while none is running.
    fn next_wake(&self, at: Moment) -> Duration {
        let mut sleep_for = self.cadence;
        if !self.admission_open() {
            return sleep_for;
        }
        if self.in_flight.len() < CONVERGENCE_MAX_IN_FLIGHT
            && let Some(next_eligible_at) =
                self.state.runtime.broker().next_eligible_at(&self.active_targets)
        {
            let until_eligible =
                next_eligible_at.as_unix_duration().saturating_sub(at.now_unix.as_unix_duration());
            sleep_for = self.cadence.min(until_eligible);
        }
        if self.pass.is_none() {
            let until_pass =
                self.next_pass_at.as_unix_duration().saturating_sub(at.now_unix.as_unix_duration());
            sleep_for = sleep_for.min(until_pass);
        }
        sleep_for
    }

    /// An admitted evaluation ended: release its target and report it.
    pub(crate) fn record_completion(&mut self, completion: Completion) {
        let Completion { eval, tick, started, result } = completion;
        self.active_targets.remove(&eval.target);
        self.in_flight.remove(&eval.target);
        let elapsed_ms = duration_millis(self.clock.now().saturating_duration_since(started));
        let outcome = if result.is_ok() { "ok" } else { "error" };
        if let Admission::Draining(drain) = &mut self.admission {
            drain.completed = drain.completed.saturating_add(1);
        }
        let error = result.as_ref().err();
        tracing::info!(
            name: "convergence.evaluation.completed",
            reconciler = %eval.reconciler,
            target = %eval.target.as_str(),
            tick,
            elapsed_ms,
            outcome,
            error = tracing::field::debug(&error),
        );
    }

    /// Shutdown: stop admitting, supersede every lane, and count what is still
    /// in flight so the drain can report it.
    fn close_admission(&mut self) {
        self.state.runtime.supersede_all_lanes();
        self.admission = Admission::Draining(Drain {
            admitted_at_close: self.in_flight.len(),
            completed: 0,
            started: self.clock.now(),
        });
    }

    /// Admission is closed and every admitted evaluation has completed.
    fn drained(&self) -> bool {
        matches!(self.admission, Admission::Draining(_)) && self.in_flight.is_empty()
    }

    fn log_drain_completed(&self) {
        let pending_at_exit = self.state.runtime.broker().counters().queued;
        let Admission::Draining(drain) = &self.admission else {
            return;
        };
        let elapsed_ms = duration_millis(self.clock.now().saturating_duration_since(drain.started));
        tracing::info!(
            name: "convergence.drain.completed",
            elapsed_ms,
            admitted_at_close = drain.admitted_at_close,
            completed_during_drain = drain.completed,
            pending_at_exit,
        );
    }
}

/// The next admitted evaluation to end, whichever it is. Cancel-safe: dropping
/// it leaves every evaluation in `in_flight`, unfinished ones unpolled until
/// the next call. Every in-flight future is re-polled on any wake; that is
/// bounded by `CONVERGENCE_MAX_IN_FLIGHT` (8). The map holds one evaluation per
/// target and iterates in `TargetResource` order, so poll and completion order
/// are deterministic and seed-stable.
async fn next_completion(in_flight: &mut BTreeMap<TargetResource, EvaluationFuture>) -> Completion {
    std::future::poll_fn(|cx| {
        for evaluation in in_flight.values_mut() {
            if let Poll::Ready(completion) = evaluation.as_mut().poll(cx) {
                return Poll::Ready(completion);
            }
        }
        Poll::Pending
    })
    .await
}
