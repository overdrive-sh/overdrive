//! `start_blocked_only_by_capacity` — the one predicate the reconciler's rules
//! and `overdrive workload describe` share for "this workload waits for
//! guest-network capacity" (ADR-0336, node-local persistent volume, GH #348;
//! scenario family S-WAIT-PRED).
//!
//! CONTRACT_SHAPE: pure-function (the table), plus three unbounded-preservation
//! agreement properties against `WorkloadLifecycle::reconcile` ((a) blocked means
//! no start, (b) a freed slot starts a blocked workload, (c) a start a freed slot
//! releases is a blocked workload) and a non-vacuity guard over a fixed ensemble.
//!
//! Owner path: `overdrive_reconcilers::start_blocked_only_by_capacity(kind,
//! run_desired, rows, view, desired_generation, observation)` for the table;
//! `WorkloadLifecycle::reconcile` (through `Reconciler::reconcile`) for the three
//! agreement properties. Oracle: the predicate's boolean per class of the
//! current row; for the properties, the presence or absence of exactly one
//! `StartAllocation` / `RestartAllocation` in the reconciler's returned
//! actions. Tier: Tier 1, default lane (pure, no I/O).
//!
//! Status: every test passes. The predicate and `WorkloadLifecycle::reconcile`
//! derive from one private start decision (ADR-0336, H4), so the table and the
//! agreement properties hold together; the two non-vacuity guards judge the
//! agreement generator's reach.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use overdrive_core::aggregate::lineage::AllocFloor;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
use overdrive_core::guest_network::{GuestAttachmentOccupancy, MAX_GUEST_NETWORK_ATTACHMENTS};
use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::guest_attachment_view::GuestAttachmentLease;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{
    ServiceFailureReason, StoppedBy, TerminalCondition, TransitionReason, is_launch_abandoned,
};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{
    RESTART_BACKOFF_CEILING, WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView,
    start_blocked_only_by_capacity,
};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

const WORKLOAD: &str = "payments";

const CAP: u32 = MAX_GUEST_NETWORK_ATTACHMENTS;

fn aid(suffix: u32) -> AllocationId {
    AllocationId::new(&format!("alloc-{WORKLOAD}-{suffix}")).expect("valid allocation id")
}

fn wid() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("valid workload id")
}

fn nid() -> NodeId {
    NodeId::new("local").expect("valid node id")
}

const fn instant(seconds: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(seconds))
}

// ---------------------------------------------------------------------------
// Rows by class
// ---------------------------------------------------------------------------

/// The classes of an allocation row the predicate distinguishes. Each is a
/// state production authors (a driver exit, the action shim's stop terminal,
/// the finalise path, platform reclamation); none is seeded to manufacture a
/// result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// `Failed`, crash reason, no terminal.
    Crashed,
    /// `Terminated`, `Stopped { PlatformReclaimed }`, no terminal.
    Reclaimed,
    /// The action shim's operator stop (ADR-0037 section 4): `Terminated`, reason
    /// `Stopped { Reconciler }`, terminal `Stopped { Operator }`.
    OperatorStoppedByShim,
    /// The exit observer's operator stop: `Terminated`, reason
    /// `Stopped { Operator }`, no terminal (H3: finished whichever writer recorded it).
    OperatorStoppedByObserver,
    /// A launch that ended before it ran (ADR-0355): `Terminated`, reason
    /// `LaunchSuperseded`, no terminal. Never the count basis.
    AbandonedSuperseded,
    /// A launch a lost control plane left `Pending` (ADR-0355): `Terminated`, reason
    /// `LaunchLostWithControlPlane`, no terminal.
    AbandonedLost,
    /// `Terminated`, `Stopped { SystemGc }` reason and terminal.
    SystemGc,
    /// `Terminated`, `Stopped { LivenessProbe }` reason and terminal.
    LivenessKilled,
    /// `Terminated`, `Stopped { StartupProbe }` reason and terminal.
    StartupKilled,
    /// `Failed`, terminal `BackoffExhausted`.
    BackoffExhausted,
    /// `Failed`, terminal `ServiceFailed { EarlyExit }`.
    ServiceFailed,
    /// `Terminated`, terminal `Completed` (Job).
    Completed,
    /// `Failed`, terminal `Failed` (Job).
    JobFailed,
    Running,
    Pending,
    Draining,
}

impl Class {
    const fn is_abandoned(self) -> bool {
        matches!(self, Self::AbandonedSuperseded | Self::AbandonedLost)
    }

    const fn is_operator_stopped(self) -> bool {
        matches!(self, Self::OperatorStoppedByShim | Self::OperatorStoppedByObserver)
    }
}

fn row(suffix: u32, kind: WorkloadKind, class: Class) -> AllocStatusRow {
    let (state, reason, terminal) = match class {
        Class::Crashed => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(23),
                signal: None,
                stderr_tail: None,
            }),
            None,
        ),
        Class::Reclaimed => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }),
            None,
        ),
        Class::OperatorStoppedByShim => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
            Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        ),
        Class::OperatorStoppedByObserver => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator }),
            None,
        ),
        Class::AbandonedSuperseded => {
            (AllocState::Terminated, Some(TransitionReason::LaunchSuperseded), None)
        }
        Class::AbandonedLost => {
            (AllocState::Terminated, Some(TransitionReason::LaunchLostWithControlPlane), None)
        }
        Class::SystemGc => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::SystemGc }),
            Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
        ),
        Class::LivenessKilled => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::LivenessProbe }),
            Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        ),
        Class::StartupKilled => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::StartupProbe }),
            Some(TerminalCondition::Stopped { by: StoppedBy::StartupProbe }),
        ),
        Class::BackoffExhausted => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(23),
                signal: None,
                stderr_tail: None,
            }),
            Some(TerminalCondition::BackoffExhausted { attempts: RESTART_BACKOFF_CEILING }),
        ),
        Class::ServiceFailed => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(1),
                signal: None,
                stderr_tail: None,
            }),
            Some(TerminalCondition::ServiceFailed {
                reason: ServiceFailureReason::EarlyExit { exit_code: Some(1) },
            }),
        ),
        Class::Completed => {
            (AllocState::Terminated, None, Some(TerminalCondition::Completed { exit_code: 0 }))
        }
        Class::JobFailed => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(1),
                signal: None,
                stderr_tail: None,
            }),
            Some(TerminalCondition::Failed { exit_code: Some(1) }),
        ),
        Class::Running => (AllocState::Running, None, None),
        Class::Pending => (AllocState::Pending, None, None),
        Class::Draining => (AllocState::Draining, None, None),
    };
    AllocStatusRow {
        alloc_id: aid(suffix),
        workload_id: wid(),
        node_id: nid(),
        state,
        updated_at: LogicalTimestamp { counter: u64::from(suffix) + 1, writer: nid() },
        reason,
        detail: None,
        terminal,
        stderr_tail: None,
        kind,
        listeners: Vec::new(),
        started_at: Some(instant(10)),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

// ---------------------------------------------------------------------------
// The predicate, called the way `describe` does
// ---------------------------------------------------------------------------

/// One workload's inputs to the predicate, with the generation either handled
/// (`issued == generation`) or pending (`generation` one above `issued`).
struct Scenario {
    class: &'static str,
    kind: WorkloadKind,
    run_desired: bool,
    rows: Vec<AllocStatusRow>,
    /// `view.restart_counts` per allocation slot.
    attempts: Vec<(u32, u32)>,
    /// Allocation slots holding a guest-network lease.
    leases: Vec<(u32, GuestAttachmentLease)>,
}

/// The generation an issued id serves; a pending generation is one above it.
/// Production authors an abandoned successor at the then-current desired
/// generation and never above it: one above the row that ran when a generation
/// is pending, `ISSUED` when none is.
const ISSUED: u64 = 1;

impl Scenario {
    fn view(&self, generation_pending: bool) -> WorkloadLifecycleView {
        let desired = if generation_pending { ISSUED + 1 } else { ISSUED };
        let mut view = WorkloadLifecycleView::default();
        for row in &self.rows {
            let issued = if is_launch_abandoned(row) { desired } else { ISSUED };
            view.issued_generation.insert(row.alloc_id.clone(), issued);
        }
        for (suffix, attempts) in &self.attempts {
            view.restart_counts.insert(aid(*suffix), *attempts);
        }
        view
    }

    fn observation(&self, held: u32, retiring: u32) -> GuestAttachmentObservation {
        GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held, retiring },
            leases: self.leases.iter().map(|(suffix, lease)| (aid(*suffix), *lease)).collect(),
        }
    }

    /// The predicate's answer at the given pool occupancy.
    fn verdict(&self, generation_pending: bool, held: u32, retiring: u32) -> bool {
        let view = self.view(generation_pending);
        let refs: Vec<&AllocStatusRow> = self.rows.iter().collect();
        let generation = if generation_pending { ISSUED + 1 } else { ISSUED };
        let observation = self.observation(held, retiring);
        start_blocked_only_by_capacity(
            self.kind,
            self.run_desired,
            &refs,
            &view,
            generation,
            AllocFloor::ZERO,
            &observation,
        )
    }

    /// Assert the predicate at the pool levels `cap`, `cap - 1`, `cap + 1`, with
    /// and without a pending generation (the at-cap, no-generation-pending case
    /// first, so a failure names the headline verdict). `blocked` gives the verdict AT the cap
    /// for (`generation_pending`); below the cap the verdict is always false.
    fn expect(&self, blocked: impl Fn(bool) -> bool) {
        for generation_pending in [false, true] {
            for held in [CAP, CAP - 1, CAP + 1] {
                let want = held >= CAP && blocked(generation_pending);
                assert_eq!(
                    self.verdict(generation_pending, held, 0),
                    want,
                    "start_blocked_only_by_capacity must classify {} (held {held} of {CAP}, \
                     generation pending: {generation_pending}) as {want}",
                    self.class,
                );
            }
        }
    }
}

fn service(class: &'static str, current: Class) -> Scenario {
    Scenario {
        class,
        kind: WorkloadKind::Service,
        run_desired: true,
        rows: vec![row(0, WorkloadKind::Service, current)],
        attempts: vec![(0, 1)],
        leases: Vec::new(),
    }
}

fn job(class: &'static str, current: Class) -> Scenario {
    Scenario {
        class,
        kind: WorkloadKind::Job,
        run_desired: true,
        rows: vec![row(0, WorkloadKind::Job, current)],
        attempts: vec![(0, 1)],
        leases: Vec::new(),
    }
}

/// A workload of `kind` with the given rows (suffix = position) and per-suffix
/// restart counts, no leases.
fn with_rows(
    class: &'static str,
    kind: WorkloadKind,
    classes: &[Class],
    attempts: Vec<(u32, u32)>,
) -> Scenario {
    let rows = classes
        .iter()
        .enumerate()
        .map(|(n, class)| row(u32::try_from(n).expect("small index"), kind, *class))
        .collect();
    Scenario { class, kind, run_desired: true, rows, attempts, leases: Vec::new() }
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// No row yet (a first placement, or a first restart's fresh start): a Service or
/// a Job waits whenever the pool is at the cap, pending or not.
#[test]
fn a_workload_with_no_row_waits_at_the_cap() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        with_rows("a workload with no row", kind, &[], Vec::new()).expect(|_| true);
    }
}

/// A row restartable under budget: the restart is delayed only by capacity.
#[test]
fn a_restartable_row_under_budget_waits_at_the_cap() {
    for (label, class) in [
        ("a crashed row under the restart budget", Class::Crashed),
        ("a system-GC row (neither vetoed nor restartable: a fresh placement)", Class::SystemGc),
        ("a liveness-killed row under budget", Class::LivenessKilled),
        ("a startup-probe-killed row under budget", Class::StartupKilled),
    ] {
        service(label, class).expect(|_| true);
    }
}

/// A row at the restart ceiling is blocked for good; a pending generation
/// reopens it (a generation replacement is uncharged). Both terminals the
/// ceiling produces, `BackoffExhausted` and `ServiceFailed`, behave as the
/// crash and the startup-probe kill do.
#[test]
fn a_row_at_the_ceiling_waits_only_once_a_generation_is_pending() {
    for (label, class) in [
        ("a crashed row at the restart ceiling", Class::Crashed),
        ("a BackoffExhausted row", Class::BackoffExhausted),
        ("a ServiceFailed row at the ceiling", Class::ServiceFailed),
        ("a startup-probe-killed row at the ceiling", Class::StartupKilled),
    ] {
        let mut scenario = service(label, class);
        scenario.attempts = vec![(0, RESTART_BACKOFF_CEILING)];
        scenario.expect(|generation_pending| generation_pending);
    }
}

/// An operator-stopped row (the veto): blocked for good unless a generation is
/// pending (a `workload restart` after the stop).
#[test]
fn an_operator_stopped_current_row_waits_only_once_a_generation_is_pending() {
    for class in [Class::OperatorStoppedByShim, Class::OperatorStoppedByObserver] {
        service("an operator-stopped row", class).expect(|generation_pending| generation_pending);
    }
}

/// A platform-reclaimed row is exempt from the ceiling: it waits even at it.
#[test]
fn a_platform_reclaimed_row_waits_even_at_the_ceiling() {
    let mut scenario = service("a platform-reclaimed row at the ceiling", Class::Reclaimed);
    scenario.attempts = vec![(0, RESTART_BACKOFF_CEILING)];
    scenario.expect(|_| true);
}

/// Count basis (feature-delta "Operator surface" item 5, ADR-0355, RB-13): the
/// restart count is read on the newest row that RAN, not the newest row. An
/// abandoned current row beside a crashed row that ran, under budget, waits at the
/// cap.
#[test]
fn an_abandoned_current_row_beside_a_crashed_row_under_budget_waits() {
    for abandoned in [Class::AbandonedSuperseded, Class::AbandonedLost] {
        with_rows(
            "an abandoned current row beside a crashed row under budget",
            WorkloadKind::Service,
            &[Class::Crashed, abandoned],
            vec![(0, 1)],
        )
        .expect(|_| true);
    }
}

/// The restart count is read from the row that ran: a crashed row at the ceiling
/// beside an abandoned current row (count 0) is blocked for good. The pending read
/// is on that row too: the abandoned row serves the bumped generation (its issue
/// was abandoned) while the crashed row that ran still serves the old one, so the
/// generation is pending and reopens the ceiling. Reading the abandoned row would
/// call the generation handled and stay blocked.
#[test]
fn an_abandoned_current_row_beside_a_row_at_the_ceiling_waits_only_once_a_generation_is_pending() {
    with_rows(
        "an abandoned current row beside a crashed row at the ceiling",
        WorkloadKind::Service,
        &[Class::Crashed, Class::AbandonedSuperseded],
        vec![(0, RESTART_BACKOFF_CEILING), (1, 0)],
    )
    .expect(|generation_pending| generation_pending);
}

/// The converse: the abandoned current row's own count is not the basis. A crashed
/// row under budget beside an abandoned row whose reserved count is at the ceiling
/// still waits.
#[test]
fn an_abandoned_rows_reserved_count_is_not_the_restart_count() {
    with_rows(
        "a crashed row under budget beside an abandoned row reserved at the ceiling",
        WorkloadKind::Service,
        &[Class::Crashed, Class::AbandonedSuperseded],
        vec![(0, 1), (1, RESTART_BACKOFF_CEILING)],
    )
    .expect(|_| true);
}

/// Only abandoned rows (no row ran): nothing exited, so a Job and a Service both
/// are relaunched, and the cap delays it. An abandoned row is not a natural exit.
#[test]
fn a_workload_whose_only_row_is_an_abandoned_launch_waits() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        with_rows(
            "a workload whose only row is an abandoned launch",
            kind,
            &[Class::AbandonedLost],
            Vec::new(),
        )
        .expect(|_| true);
    }
}

/// The veto reads the row that ran, not the newest row: an abandoned current row
/// beside an operator-stopped row that ran, with no generation pending, is vetoed
/// at every pool level; a pending generation lifts the veto, and the restart then
/// waits at the cap. The reconciler starts nothing while the veto stands and
/// starts exactly when the pool has a free slot once it is lifted. Both abandoned
/// reasons, both writers of the operator stop.
#[test]
fn an_abandoned_current_row_beside_an_operator_stopped_row_is_vetoed_until_a_generation_is_pending()
{
    for stopped in [Class::OperatorStoppedByShim, Class::OperatorStoppedByObserver] {
        for abandoned in [Class::AbandonedSuperseded, Class::AbandonedLost] {
            let scenario = abandoned_beside_operator_stop(stopped, abandoned);
            for held in [CAP - 1, CAP, CAP + 1] {
                let vetoed = vetoed_generated(stopped, abandoned, false);
                assert!(
                    !scenario.verdict(false, held, 0),
                    "start_blocked_only_by_capacity must classify an abandoned current row beside \
                     an operator-stopped row ({stopped:?}, {abandoned:?}; held {held} of {CAP}, \
                     generation pending: false) as false"
                );
                assert_eq!(
                    reconcile_start_actions(&vetoed, &vetoed.observation(held)),
                    0,
                    "the reconciler must start nothing while the operator stop stands \
                     ({stopped:?}, {abandoned:?}; held {held} of {CAP})"
                );
                let lifted = vetoed_generated(stopped, abandoned, true);
                assert_eq!(
                    scenario.verdict(true, held, 0),
                    held >= CAP,
                    "start_blocked_only_by_capacity must classify an abandoned current row beside \
                     an operator-stopped row ({stopped:?}, {abandoned:?}; held {held} of {CAP}, \
                     generation pending: true) as waiting exactly at the cap"
                );
                assert_eq!(
                    reconcile_start_actions(&lifted, &lifted.observation(held)),
                    usize::from(held < CAP),
                    "the reconciler must start once the generation lifts the stop and a slot is free \
                     ({stopped:?}, {abandoned:?}; held {held} of {CAP})"
                );
            }
        }
    }
}

/// A Job whose launch that ran completed, with a later abandoned relaunch row as
/// the current row: the natural-exit arm scans every active row, so it finished
/// and never waits.
#[test]
fn a_completed_job_row_beside_an_abandoned_current_row_never_waits() {
    with_rows(
        "a Completed Job row beside an abandoned current row",
        WorkloadKind::Job,
        &[Class::Completed, Class::AbandonedSuperseded],
        vec![(0, 0)],
    )
    .expect(|_| false);
}

/// H1, H3: a Job that completed or failed, or was operator-stopped, never waits,
/// and the generation bumped changes nothing: a `restart` of a finished Job is a
/// no-op. The operator stop is finished whichever writer recorded it: the action
/// shim (reason `Stopped { Reconciler }`, terminal `Stopped { Operator }`) or the
/// exit observer (reason `Stopped { Operator }`, no terminal). Feature-delta
/// "Operator surface" item 5 (`generation_replacement_pending`'s finished-Job exception).
#[test]
fn a_finished_job_never_waits_even_with_the_generation_bumped() {
    for class in [
        Class::Completed,
        Class::JobFailed,
        Class::OperatorStoppedByShim,
        Class::OperatorStoppedByObserver,
    ] {
        job("a finished Job", class).expect(|_| false);
    }
}

/// The Job natural-exit arm scans every active row: a Job whose crashed row has
/// no terminal yet (the reconciler finalises it, it never restarts) does not wait.
#[test]
fn a_job_with_a_natural_exit_row_never_waits() {
    job("a Job with a natural-exit row", Class::Crashed).expect(|_| false);
}

/// A Job whose current row was platform-reclaimed (no terminal, the intent still
/// stands) is not a natural exit: it waits at the cap.
#[test]
fn a_job_whose_current_row_was_platform_reclaimed_waits() {
    job("a Job whose current row was platform-reclaimed", Class::Reclaimed).expect(|_| true);
}

/// A Job whose current row is `Stopped { SystemGc }` is neither vetoed nor
/// restartable: it falls through to a fresh placement, which the cap delays.
#[test]
fn a_job_whose_current_row_is_system_gc_waits() {
    job("a Job whose current row is system-GC", Class::SystemGc).expect(|_| true);
}

/// The Job natural-exit arm scans every active row, not only the current one: a
/// historical `Completed` row beside a reclaimed current row means the Job
/// finished, so it never waits.
#[test]
fn a_historical_completed_job_row_beside_a_reclaimed_current_row_never_waits() {
    with_rows(
        "a historical Completed Job row beside a reclaimed current row",
        WorkloadKind::Job,
        &[Class::Completed, Class::Reclaimed],
        vec![(0, 0), (1, 1)],
    )
    .expect(|_| false);
}

/// A leased current row at the cap is the reconciler's row-neutral reclaim
/// pass (shown as `network_cleanup_pending`): progress, not a wait.
#[test]
fn a_leased_current_row_is_reclaim_progress_not_a_wait() {
    for lease in [GuestAttachmentLease::Admitted, GuestAttachmentLease::Retiring] {
        let mut scenario = service("a leased current row", Class::Crashed);
        scenario.leases = vec![(0, lease)];
        scenario.expect(|_| false);
    }
}

/// A lease on a historical row does not make the current row leased: the
/// current row's own lease is the test.
#[test]
fn a_lease_on_a_historical_row_does_not_make_the_current_row_leased() {
    let mut scenario = with_rows(
        "a crashed current row beside a leased historical row",
        WorkloadKind::Service,
        &[Class::Crashed, Class::Crashed],
        vec![(0, 1), (1, 2)],
    );
    scenario.leases = vec![(0, GuestAttachmentLease::Admitted)];
    scenario.expect(|_| true);
}

/// A stopped workload (the stop sentinel is present) never waits.
#[test]
fn a_stopped_workload_never_waits() {
    let mut scenario = service("a stopped workload", Class::Crashed);
    scenario.run_desired = false;
    scenario.expect(|_| false);
}

/// A `Running` current row is not waiting for anything.
#[test]
fn a_running_workload_never_waits() {
    service("a running workload", Class::Running).expect(|_| false);
}

/// Any active `Running` row, historical or not, means the workload is running.
#[test]
fn a_running_historical_row_beside_a_newer_crashed_row_never_waits() {
    with_rows(
        "a running row beside a newer crashed row",
        WorkloadKind::Service,
        &[Class::Running, Class::Crashed],
        vec![(0, 0), (1, 1)],
    )
    .expect(|_| false);
}

/// A `Draining` current row is being torn down; the reconciler leaves it alone.
#[test]
fn a_draining_current_row_never_waits() {
    service("a draining current row", Class::Draining).expect(|_| false);
}

/// The Draining test reads the current row only: a `Draining` historical row
/// beside a newer crashed current row does NOT block the wait.
#[test]
fn a_draining_historical_row_beside_a_newer_crashed_row_waits() {
    with_rows(
        "a draining historical row beside a newer crashed row",
        WorkloadKind::Service,
        &[Class::Draining, Class::Crashed],
        vec![(0, 0), (1, 1)],
    )
    .expect(|_| true);
}

/// The "anything else" arm: a `Pending` current row (a launch the reconciler
/// does not restart) is not a wait.
#[test]
fn a_pending_state_current_row_never_waits() {
    service("a pending-state current row", Class::Pending).expect(|_| false);
}

/// A Schedule never waits: `describe` rejects it and it has no start rule here.
#[test]
fn a_schedule_never_waits() {
    with_rows("a Schedule", WorkloadKind::Schedule, &[], Vec::new()).expect(|_| false);
}

/// Retiring leases still occupy the cap (ADR-0133): `held` is compared whole,
/// `retiring` is not subtracted from it.
#[test]
fn retiring_leases_count_toward_held() {
    let scenario = with_rows("a workload with no row", WorkloadKind::Service, &[], Vec::new());
    for retiring in [0, 1, CAP] {
        assert!(
            scenario.verdict(false, CAP, retiring),
            "start_blocked_only_by_capacity must count retiring leases toward held \
             (held {CAP}, retiring {retiring})"
        );
    }
}

/// An abandoned current row (rows 0 = operator-stopped, 1 = abandoned) beside the
/// operator-stopped row that ran, as the predicate sees it. The operator stop has
/// no restart count to spend; the abandoned row carries a reserved one.
fn abandoned_beside_operator_stop(stopped: Class, abandoned: Class) -> Scenario {
    with_rows(
        "an abandoned current row beside an operator-stopped row",
        WorkloadKind::Service,
        &[stopped, abandoned],
        vec![(0, 0), (1, 1)],
    )
}

/// The same workload as the reconciler sees it, with the generation pending or
/// handled (the abandoned row serves the desired generation, never above it).
fn vetoed_generated(stopped: Class, abandoned: Class, generation_pending: bool) -> Generated {
    let spec = |class, issued, attempts| RowSpec {
        class,
        lease: None,
        issued: Some(issued),
        attempts: Some(attempts),
    };
    let generation = if generation_pending { ISSUED + 1 } else { ISSUED };
    Generated {
        kind: WorkloadKind::Service,
        stop: false,
        rows: BTreeMap::from([(0, spec(stopped, ISSUED, 0)), (1, spec(abandoned, generation, 1))]),
        generation,
    }
}

// ---------------------------------------------------------------------------
// Agreement with the reconciler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct RowSpec {
    class: Class,
    lease: Option<GuestAttachmentLease>,
    issued: Option<u64>,
    attempts: Option<u32>,
}

fn class_strategy(kind: WorkloadKind) -> BoxedStrategy<Class> {
    match kind {
        WorkloadKind::Job => prop_oneof![
            Just(Class::Crashed),
            Just(Class::Reclaimed),
            Just(Class::OperatorStoppedByShim),
            Just(Class::OperatorStoppedByObserver),
            Just(Class::AbandonedSuperseded),
            Just(Class::AbandonedLost),
            Just(Class::SystemGc),
            Just(Class::Completed),
            Just(Class::JobFailed),
            Just(Class::Running),
            Just(Class::Pending),
            Just(Class::Draining),
        ]
        .boxed(),
        _ => prop_oneof![
            Just(Class::Crashed),
            Just(Class::Reclaimed),
            Just(Class::OperatorStoppedByShim),
            Just(Class::OperatorStoppedByObserver),
            Just(Class::AbandonedSuperseded),
            Just(Class::AbandonedLost),
            Just(Class::SystemGc),
            Just(Class::LivenessKilled),
            Just(Class::StartupKilled),
            Just(Class::BackoffExhausted),
            Just(Class::ServiceFailed),
            Just(Class::Running),
            Just(Class::Pending),
            Just(Class::Draining),
        ]
        .boxed(),
    }
}

fn row_spec_strategy(kind: WorkloadKind) -> impl Strategy<Value = RowSpec> {
    (
        class_strategy(kind),
        prop::option::weighted(
            0.2,
            prop_oneof![Just(GuestAttachmentLease::Admitted), Just(GuestAttachmentLease::Retiring)],
        ),
        prop::option::of(0_u64..=3),
        prop::option::of(0_u32..=RESTART_BACKOFF_CEILING + 1),
    )
        .prop_map(|(class, lease, issued, attempts)| RowSpec {
            class,
            lease,
            issued,
            attempts,
        })
}

#[derive(Debug, Clone)]
struct Generated {
    kind: WorkloadKind,
    stop: bool,
    rows: BTreeMap<u32, RowSpec>,
    generation: u64,
}

fn general_strategy() -> impl Strategy<Value = Generated> {
    prop_oneof![
        Just(WorkloadKind::Service),
        Just(WorkloadKind::Service),
        Just(WorkloadKind::Job),
        Just(WorkloadKind::Schedule),
    ]
    .prop_flat_map(|kind| {
        (
            Just(kind),
            any::<bool>(),
            prop::collection::btree_map(0_u32..=6, row_spec_strategy(kind), 0..=4),
            0_u64..=4,
        )
    })
    .prop_map(|(kind, stop, rows, generation)| Generated { kind, stop, rows, generation })
}

/// An abandoned current row directly beside an operator-stopped row that ran, with
/// the generation pending or handled by the draw: the shape the veto reads on the
/// count basis. The general draw reaches it about once in a thousand cases, so it
/// is drawn deliberately, a fifth of the time.
fn abandoned_beside_operator_stop_strategy() -> impl Strategy<Value = Generated> {
    prop_oneof![Just(WorkloadKind::Service), Just(WorkloadKind::Job)]
        .prop_flat_map(|kind| {
            (
                Just(kind),
                prop_oneof![
                    Just(Class::OperatorStoppedByShim),
                    Just(Class::OperatorStoppedByObserver)
                ],
                prop_oneof![Just(Class::AbandonedSuperseded), Just(Class::AbandonedLost)],
                0_u32..=4,
                (row_spec_strategy(kind), row_spec_strategy(kind)),
                0_u64..=4,
            )
        })
        .prop_map(|(kind, stopped, abandoned, base, (ran, successor), generation)| Generated {
            kind,
            stop: false,
            rows: BTreeMap::from([
                (base, RowSpec { class: stopped, ..ran }),
                (base + 1, RowSpec { class: abandoned, ..successor }),
            ]),
            generation,
        })
}

fn generated_strategy() -> impl Strategy<Value = Generated> {
    prop_oneof![4 => general_strategy().boxed(), 1 => abandoned_beside_operator_stop_strategy().boxed()]
}

impl Generated {
    fn run_desired(&self) -> bool {
        // A Schedule has no `Job` shape (hydration projects `None`), so it never runs here.
        self.kind != WorkloadKind::Schedule && !self.stop
    }

    fn rows(&self) -> Vec<AllocStatusRow> {
        self.rows.iter().map(|(suffix, spec)| row(*suffix, self.kind, spec.class)).collect()
    }

    fn view(&self) -> WorkloadLifecycleView {
        let mut view = WorkloadLifecycleView::default();
        for (suffix, spec) in &self.rows {
            if let Some(issued) = spec.issued {
                view.issued_generation.insert(aid(*suffix), issued);
            }
            if let Some(attempts) = spec.attempts {
                view.restart_counts.insert(aid(*suffix), attempts);
            }
            // The failure was seen long before the tick: the backoff window has elapsed.
            view.last_failure_seen_at.insert(aid(*suffix), instant(1));
        }
        view
    }

    /// The current row's spec: the highest slot, whose ordinal is the greatest (`current_alloc`).
    fn current_spec(&self) -> Option<&RowSpec> {
        self.rows.values().next_back()
    }

    /// Whether the current row holds a lease (the reconciler's row-neutral
    /// reclaim pass, not a wait) or is `Pending` (a launch it does not restart).
    fn current_is_leased_or_pending(&self) -> bool {
        self.current_spec().is_some_and(|spec| spec.lease.is_some() || spec.class == Class::Pending)
    }

    /// For a workload whose current row is abandoned beside an operator-stopped row
    /// that ran, whether the generation is pending on that row (the veto stands
    /// unless it is); `None` for any other shape, for a Job (a finished Job is never
    /// replaced) or when the workload does not run.
    fn abandoned_beside_operator_stop(&self) -> Option<bool> {
        let (_, current) = self.rows.iter().next_back()?;
        let (_, ran) = self.rows.iter().rev().find(|(_, spec)| !spec.class.is_abandoned())?;
        (self.run_desired()
            && self.kind == WorkloadKind::Service
            && current.class.is_abandoned()
            && ran.class.is_operator_stopped())
        .then(|| ran.issued.unwrap_or(0) < self.generation)
    }

    fn observation(&self, held: u32) -> GuestAttachmentObservation {
        GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held, retiring: 0 },
            leases: self
                .rows
                .iter()
                .filter_map(|(suffix, spec)| spec.lease.map(|lease| (aid(*suffix), lease)))
                .collect(),
        }
    }
}

fn node() -> Node {
    // Ample: the reconciler's own CPU and memory check never blocks.
    Node {
        id: nid(),
        region: Region::new("local").expect("valid region"),
        capacity: Resources {
            cpu: CpuQuantity::from_millis(64_000),
            memory: ByteSize::new(256 * 1024 * 1024 * 1024),
        },
    }
}

fn workload_job() -> Job {
    Job {
        id: wid(),
        replicas: NonZeroU32::new(1).expect("one replica"),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/sbin/workload".to_owned(),
            args: Vec::new(),
            kernel: "/srv/vm/kernel".to_owned(),
            rootfs: "/srv/vm/rootfs.ext4".to_owned(),
            nested_virtualization: false,
        }),
    }
}

/// `(desired, actual)` the way hydration builds them: `desired` carries the
/// intent and generation, `actual` the observed rows and the pool observation.
fn states(
    generated: &Generated,
    observation: &GuestAttachmentObservation,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let nodes = BTreeMap::from([(nid(), node())]);
    let job = (generated.kind != WorkloadKind::Schedule).then(workload_job);
    let allocations = generated
        .rows()
        .into_iter()
        .map(|row| (row.alloc_id.clone(), row))
        .collect::<BTreeMap<_, _>>();
    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: wid(),
        job: job.clone(),
        desired_to_stop: generated.stop,
        generation: generated.generation,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: generated.kind,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: observation.clone(),
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: wid(),
        job,
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: generated.kind,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: observation.clone(),
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    (desired, actual)
}

fn start_actions(actions: &[Action]) -> usize {
    actions
        .iter()
        .filter(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. }))
        .count()
}

fn reconcile_start_actions(
    generated: &Generated,
    observation: &GuestAttachmentObservation,
) -> usize {
    let (desired, actual) = states(generated, observation);
    let now = Instant::now();
    let tick = TickContext {
        now,
        // Far past `last_failure_seen_at + backoff`: no backoff window is open.
        now_unix: instant(100_000),
        tick: 1,
        deadline: now + Duration::from_secs(1),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    };
    let (actions, _) =
        WorkloadLifecycle::canonical().reconcile(&desired, &actual, &generated.view(), &tick);
    start_actions(&actions)
}

fn predicate(generated: &Generated, observation: &GuestAttachmentObservation) -> bool {
    let rows = generated.rows();
    let refs: Vec<&AllocStatusRow> = rows.iter().collect();
    let view = generated.view();
    start_blocked_only_by_capacity(
        generated.kind,
        generated.run_desired(),
        &refs,
        &view,
        generated.generation,
        AllocFloor::ZERO,
        observation,
    )
}

proptest! {
    /// (a) Whenever the predicate says "blocked only by capacity", the
    /// reconciler emits no `StartAllocation` / `RestartAllocation` at that
    /// observation: the line `describe` shows is never contradicted by a start.
    #[test]
    fn a_blocked_workload_is_never_started(
        generated in generated_strategy(),
        held in prop_oneof![Just(CAP - 1), Just(CAP), Just(CAP + 1)],
    ) {
        let observation = generated.observation(held);
        if predicate(&generated, &observation) {
            prop_assert_eq!(
                reconcile_start_actions(&generated, &observation),
                0,
                "start_blocked_only_by_capacity must agree with the reconciler: blocked means no start"
            );
        }
    }

    /// (b) Whenever the predicate over the at-cap observation says "blocked",
    /// the same state with the pool lowered to `cap - 1` and the backoff window
    /// elapsed makes the reconciler emit exactly one start: capacity is the only
    /// thing in the way.
    #[test]
    fn freeing_one_slot_starts_a_blocked_workload(
        generated in generated_strategy(),
        held in prop_oneof![Just(CAP), Just(CAP + 1)],
    ) {
        let at_cap = generated.observation(held);
        if predicate(&generated, &at_cap) {
            let lowered = generated.observation(CAP - 1);
            prop_assert_eq!(
                reconcile_start_actions(&generated, &lowered),
                1,
                "start_blocked_only_by_capacity must agree with the reconciler: a freed slot starts \
                 the workload"
            );
        }
    }

    /// (c) The converse of (a) and (b): whenever the reconciler emits no start at
    /// the at-cap observation and exactly one at `cap - 1`, capacity is the only
    /// thing in the way, so the predicate over the at-cap observation is true.
    /// A leased current row (the row-neutral reclaim pass, shown as
    /// `network_cleanup_pending`) and a `Pending` current row (a launch the
    /// reconciler does not restart) are outside the claim.
    #[test]
    fn a_start_a_freed_slot_releases_is_a_blocked_workload(
        generated in generated_strategy(),
        held in prop_oneof![Just(CAP), Just(CAP + 1)],
    ) {
        let at_cap = generated.observation(held);
        let lowered = generated.observation(CAP - 1);
        let released = reconcile_start_actions(&generated, &at_cap) == 0
            && reconcile_start_actions(&generated, &lowered) == 1
            && !generated.current_is_leased_or_pending();
        if released {
            prop_assert!(
                predicate(&generated, &at_cap),
                "start_blocked_only_by_capacity must agree with the reconciler: a withheld start \
                 that a freed slot releases is blocked"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Non-vacuity: the generator reaches every branch the properties quantify over
// ---------------------------------------------------------------------------

/// Cases in the fixed ensemble.
const ENSEMBLE: usize = 512;

/// A fixed ensemble drawn from the properties' own generator with proptest's
/// deterministic runner: the same cases on every run.
fn ensemble() -> Vec<(Generated, u32)> {
    let mut runner = TestRunner::deterministic();
    let strategy = (generated_strategy(), prop_oneof![Just(CAP - 1), Just(CAP), Just(CAP + 1)]);
    (0..ENSEMBLE)
        .map(|_| {
            strategy
                .new_tree(&mut runner)
                .expect("the agreement generator yields a value")
                .current()
        })
        .collect()
}

/// GUARD: the generator emits starts, withholds them at the cap, and reaches the
/// population property (c) quantifies over, so (a), (b) and (c) are not vacuous.
/// It also reaches an abandoned current row beside an operator-stopped row that
/// ran, both with the generation handled (the veto stands) and pending (the veto
/// is lifted), so the agreement properties quantify over the veto's count basis.
#[test]
fn the_agreement_generator_reaches_starts_withheld_starts_and_released_starts() {
    let (mut started_below_cap, mut withheld_at_cap, mut eligible) = (0_u32, 0_u32, 0_u32);
    let (mut vetoed, mut lifted) = (0_u32, 0_u32);
    for (generated, held) in ensemble() {
        let starts = reconcile_start_actions(&generated, &generated.observation(held));
        if held < CAP && starts >= 1 {
            started_below_cap += 1;
        }
        match generated.abandoned_beside_operator_stop() {
            Some(false) => vetoed += 1,
            Some(true) => lifted += 1,
            None => {}
        }
        if held >= CAP {
            let lowered = reconcile_start_actions(&generated, &generated.observation(CAP - 1));
            if starts == 0 {
                withheld_at_cap += 1;
            }
            if starts == 0 && lowered == 1 && !generated.current_is_leased_or_pending() {
                eligible += 1;
            }
        }
    }
    assert!(started_below_cap >= 5, "the generator must emit starts below the cap");
    assert!(withheld_at_cap >= 5, "the generator must reach at-cap cases with no start");
    assert!(
        eligible >= 5,
        "the generator must reach cases where only a freed slot releases the start, outside the \
         leased and Pending exclusions"
    );
    assert!(
        vetoed >= 5,
        "the generator must reach an abandoned current row beside an operator-stopped row that ran \
         with the generation handled"
    );
    assert!(
        lifted >= 5,
        "the generator must reach an abandoned current row beside an operator-stopped row that ran \
         with the generation pending"
    );
}

/// GUARD: over the same ensemble the predicate answers both ways, so the
/// `blocked` branches of (a) and (b) are reached and the verdict is not constant.
#[test]
fn the_agreement_generator_reaches_both_predicate_verdicts() {
    let (mut blocked, mut free) = (0_u32, 0_u32);
    for (generated, held) in ensemble() {
        if predicate(&generated, &generated.observation(held)) {
            blocked += 1;
        } else {
            free += 1;
        }
    }
    assert!(blocked >= 5, "the generator must reach cases the predicate calls blocked");
    assert!(free >= 5, "the generator must reach cases the predicate calls not blocked");
}
