//! A workload whose allocation ordinals are used up has only its start withheld (reconcile
//! level, the one public start predicate, and the issue rule over every input).
//!
//! A workload is ordinal-exhausted when a start would issue an allocation and neither the
//! incarnation floor nor the greatest in-scope ordinal leaves a successor: either is `u32::MAX`.
//! Both causes run beside a control at `u32::MAX - 1` (one ordinal remains):
//!
//! * `reconcile` over a workload that would start (fresh, and restart after a failure) returns no
//!   `StartAllocation` / `RestartAllocation`, does not panic, and returns a View equal to its input;
//! * stop, replacement stop and finalisation (spent budget, a Job's natural exit) still emit;
//! * `start_withheld_by_exhausted_ordinals` is true and `start_blocked_only_by_capacity` is false,
//!   at the cap and below it, and both agree with whether `reconcile` starts;
//! * a redeclared id whose floor is `u32::MAX` issues nothing;
//! * over every `(floor, rows)` no input panics or wraps, and an issued ordinal exceeds every
//!   held ordinal and is at least the floor.
//!
//! The wire field and the hydration half are in `overdrive-control-plane`; the describe line is in
//! `overdrive-cli`.
//!
//! Pending tests carry `#[should_panic(expected = ..)]` with the failure the body produces today.
//!
//! CONTRACT_SHAPE: pure-function (rows, View and floor in; actions and View out).

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use overdrive_core::aggregate::lineage::AllocFloor;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::{GuestAttachmentOccupancy, MAX_GUEST_NETWORK_ATTACHMENTS};
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, Region, WorkloadId};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{
    RESTART_BACKOFF_CEILING, WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView,
    start_blocked_only_by_capacity, start_withheld_by_exhausted_ordinals,
};
use proptest::prelude::*;

const WORKLOAD: &str = "payments";
const CAP: u32 = MAX_GUEST_NETWORK_ATTACHMENTS;
const LAST: u32 = u32::MAX;

fn wid() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("valid workload id")
}

fn nid() -> NodeId {
    NodeId::new("local").expect("valid node id")
}

fn ordinal(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("an ordinal")
}

fn floor_of(n: u32) -> AllocFloor {
    n.to_string().parse().expect("a floor")
}

/// An opaque id whose text carries the ordinal; nothing parses it.
fn aid(n: u32) -> AllocationId {
    AllocationId::new(&format!("alloc-{n:032x}")).expect("opaque id")
}

/// What the workload holds and where its floor stands.
#[derive(Clone, Copy, Debug)]
enum Cause {
    /// A stored row numbered `u32::MAX`; floor zero.
    StoredRow,
    /// A head floor of `u32::MAX`; the rows (if any) are numbered `u32::MAX`.
    HeadFloor,
    /// A stored row and a floor at `u32::MAX - 1`: one ordinal remains.
    Control,
}

impl Cause {
    const fn held(self) -> u32 {
        match self {
            Self::StoredRow | Self::HeadFloor => LAST,
            Self::Control => LAST - 1,
        }
    }

    fn floor(self) -> AllocFloor {
        match self {
            Self::StoredRow => AllocFloor::ZERO,
            Self::HeadFloor => floor_of(LAST),
            Self::Control => floor_of(LAST - 1),
        }
    }
}

/// How the workload stands: no row at all, or one row of a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    None,
    /// Failed, crash reason, no terminal: a restart candidate under budget.
    Crashed,
    /// Failed with its restart count at the ceiling: the budget is spent.
    Spent,
    /// Terminated by the system: a fresh placement, not a restart.
    SystemGc,
    Running,
    /// Terminated on its own, no claim (a Job's natural exit).
    Exited,
}

fn row(n: u32, kind: WorkloadKind, class: Class) -> AllocStatusRow {
    let (state, reason, terminal) = match class {
        Class::None => unreachable!("no row for the empty class"),
        Class::Crashed | Class::Spent => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(23),
                signal: None,
                stderr_tail: None,
            }),
            None,
        ),
        Class::SystemGc => (
            AllocState::Terminated,
            Some(TransitionReason::Stopped { by: StoppedBy::SystemGc }),
            Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
        ),
        Class::Running => (AllocState::Running, None, None),
        Class::Exited => (AllocState::Terminated, None, None),
    };
    AllocStatusRow {
        alloc_id: aid(n),
        workload_id: wid(),
        node_id: nid(),
        state,
        updated_at: LogicalTimestamp { counter: 1, writer: nid() },
        reason,
        detail: None,
        terminal,
        stderr_tail: None,
        kind,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(10))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ordinal(n),
    }
}

fn node() -> Node {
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

/// One workload's inputs to the reconciler and the predicates.
struct Fixture {
    kind: WorkloadKind,
    rows: Vec<AllocStatusRow>,
    floor: AllocFloor,
    stop: bool,
    /// The committed generation; a replacement is pending when it is above the rows' issued one.
    generation: u64,
    view: WorkloadLifecycleView,
}

impl Fixture {
    fn new(kind: WorkloadKind, cause: Cause, class: Class) -> Self {
        let rows: Vec<AllocStatusRow> =
            if class == Class::None { Vec::new() } else { vec![row(cause.held(), kind, class)] };
        let mut view = WorkloadLifecycleView::default();
        for row in &rows {
            view.issued_generation.insert(row.alloc_id.clone(), 1);
            let attempts = if class == Class::Spent { RESTART_BACKOFF_CEILING } else { 1 };
            view.restart_counts.insert(row.alloc_id.clone(), attempts);
        }
        Self { kind, rows, floor: cause.floor(), stop: false, generation: 1, view }
    }

    const fn stopped(mut self) -> Self {
        self.stop = true;
        self
    }

    const fn replacing(mut self) -> Self {
        self.generation = 2;
        self
    }

    fn states(
        &self,
        observation: &GuestAttachmentObservation,
    ) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
        let nodes = BTreeMap::from([(nid(), node())]);
        let state = |desired: bool| WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: wid(),
            job: desired.then(workload_job),
            desired_to_stop: desired && self.stop,
            generation: if desired { self.generation } else { 0 },
            nodes: nodes.clone(),
            allocations: if desired {
                BTreeMap::new()
            } else {
                self.rows.iter().map(|row| (row.alloc_id.clone(), row.clone())).collect()
            },
            workload_kind: self.kind,
            service_spec_digest: None,
            probe_descriptors: Vec::new(),
            declared_listeners: Vec::new(),
            guest_attachments: observation.clone(),
            deletion: None,
            ordinal_floor: self.floor,
        };
        (state(true), state(false))
    }

    /// `reconcile`'s actions and next View, or the panic it raised as text.
    fn reconcile(&self, held: u32) -> Result<(Vec<Action>, WorkloadLifecycleView), String> {
        let observation = observation(held);
        let (desired, actual) = self.states(&observation);
        let now = Instant::now();
        let tick = TickContext {
            now,
            // Far past every backoff window.
            now_unix: UnixInstant::from_unix_duration(Duration::from_secs(100_000)),
            tick: 1,
            deadline: now + Duration::from_secs(1),
            nonce: TickNonce::from_bytes([7; 16]),
        };
        catch_unwind(AssertUnwindSafe(|| {
            WorkloadLifecycle::canonical().reconcile(&desired, &actual, &self.view, &tick)
        }))
        .map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| (*text).to_owned()))
                .unwrap_or_else(|| "a panic with no text".to_owned())
        })
    }

    fn refs(&self) -> Vec<&AllocStatusRow> {
        self.rows.iter().collect()
    }

    const fn run_desired(&self) -> bool {
        !self.stop
    }

    fn withheld(&self) -> bool {
        start_withheld_by_exhausted_ordinals(
            self.kind,
            self.run_desired(),
            &self.refs(),
            &self.view,
            self.generation,
            self.floor,
        )
    }

    fn blocked(&self, held: u32) -> bool {
        start_blocked_only_by_capacity(
            self.kind,
            self.run_desired(),
            &self.refs(),
            &self.view,
            self.generation,
            self.floor,
            &observation(held),
        )
    }
}

const fn observation(held: u32) -> GuestAttachmentObservation {
    GuestAttachmentObservation {
        occupancy: GuestAttachmentOccupancy { held, retiring: 0 },
        leases: BTreeMap::new(),
    }
}

fn starts(actions: &[Action]) -> usize {
    actions
        .iter()
        .filter(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. }))
        .count()
}

fn issued(actions: &[Action]) -> Vec<AllocationOrdinal> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::StartAllocation { ordinal, .. } | Action::RestartAllocation { ordinal, .. } => {
                Some(*ordinal)
            }
            _ => None,
        })
        .collect()
}

const WITHHOLD: &str = "reconcile must withhold the start of an ordinal-exhausted workload";

/// Assert `reconcile` over `fixture` starts nothing, panics nowhere and leaves the View as given.
fn assert_start_withheld(fixture: &Fixture, held: u32, what: &str) {
    match fixture.reconcile(held) {
        Err(panic) => panic!("{WITHHOLD} ({what}): reconcile panicked: {panic}"),
        Ok((actions, next_view)) => {
            assert_eq!(starts(&actions), 0, "{WITHHOLD} ({what}): got {actions:?}");
            assert_eq!(next_view, fixture.view, "{WITHHOLD} ({what}): the View must be unchanged");
        }
    }
}

// ---------------------------------------------------------------------------
// (2) a start that would issue is withheld; the control starts normally
// ---------------------------------------------------------------------------

/// Control: one ordinal remains, so a fresh placement and a restart each start exactly once,
/// numbered above the floor.
#[test]
fn the_control_one_ordinal_below_the_last_starts_fresh_and_restarts() {
    for class in [Class::None, Class::Crashed] {
        let fixture = Fixture::new(WorkloadKind::Service, Cause::Control, class);
        let (actions, _) = fixture.reconcile(0).expect("the control reconciles");
        assert_eq!(starts(&actions), 1, "the control ({class:?}) starts once: {actions:?}");
        for issued in issued(&actions) {
            assert!(
                issued >= ordinal(LAST - 1),
                "the control's issued ordinal is at least its floor"
            );
        }
    }
}

#[test]
#[should_panic(expected = "reconcile must withhold the start of an ordinal-exhausted workload")]
fn a_fresh_start_over_a_stored_row_at_the_last_ordinal_is_withheld() {
    assert_start_withheld(
        &Fixture::new(WorkloadKind::Service, Cause::StoredRow, Class::SystemGc),
        0,
        "fresh over a stored row",
    );
}

#[test]
#[should_panic(expected = "reconcile must withhold the start of an ordinal-exhausted workload")]
fn a_restart_over_a_stored_row_at_the_last_ordinal_is_withheld() {
    assert_start_withheld(
        &Fixture::new(WorkloadKind::Service, Cause::StoredRow, Class::Crashed),
        0,
        "restart over a stored row",
    );
}

#[test]
#[should_panic(expected = "reconcile must withhold the start of an ordinal-exhausted workload")]
fn a_fresh_start_over_a_head_floor_at_the_last_ordinal_is_withheld() {
    assert_start_withheld(
        &Fixture::new(WorkloadKind::Service, Cause::HeadFloor, Class::None),
        0,
        "fresh over a head floor",
    );
}

#[test]
#[should_panic(expected = "reconcile must withhold the start of an ordinal-exhausted workload")]
fn a_restart_over_a_head_floor_at_the_last_ordinal_is_withheld() {
    assert_start_withheld(
        &Fixture::new(WorkloadKind::Service, Cause::HeadFloor, Class::Crashed),
        0,
        "restart over a head floor",
    );
}

/// A redeclared id whose floor is `u32::MAX` has no in-scope row and issues nothing.
#[test]
#[should_panic(expected = "reconcile must withhold the start of an ordinal-exhausted workload")]
fn a_redeclared_id_whose_floor_is_the_last_ordinal_issues_nothing() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        assert_start_withheld(
            &Fixture::new(kind, Cause::HeadFloor, Class::None).replacing(),
            0,
            "redeclared id",
        );
    }
}

// ---------------------------------------------------------------------------
// (3) everything but the start still runs at the last ordinal
// ---------------------------------------------------------------------------

fn emits<F: Fn(&Action) -> bool>(fixture: &Fixture, what: &str, matcher: F) {
    let (actions, _) =
        fixture.reconcile(0).unwrap_or_else(|panic| panic!("{what}: reconcile panicked: {panic}"));
    assert!(actions.iter().any(matcher), "{what}: expected the action in {actions:?}");
    assert_eq!(starts(&actions), 0, "{what}: nothing starts alongside it: {actions:?}");
}

#[test]
fn a_stop_still_stops_a_running_allocation_at_the_last_ordinal_and_below() {
    for cause in [Cause::StoredRow, Cause::HeadFloor, Cause::Control] {
        let fixture = Fixture::new(WorkloadKind::Service, cause, Class::Running).stopped();
        emits(&fixture, &format!("operator stop ({cause:?})"), |a| {
            matches!(a, Action::StopAllocation { .. })
        });
    }
}

#[test]
fn a_pending_replacement_still_stops_the_running_instance_at_the_last_ordinal_and_below() {
    for cause in [Cause::StoredRow, Cause::HeadFloor, Cause::Control] {
        let fixture = Fixture::new(WorkloadKind::Service, cause, Class::Running).replacing();
        emits(&fixture, &format!("replacement stop ({cause:?})"), |a| {
            matches!(a, Action::StopAllocation { .. })
        });
    }
}

#[test]
fn a_spent_budget_still_finalises_at_the_last_ordinal_and_below() {
    for cause in [Cause::StoredRow, Cause::HeadFloor, Cause::Control] {
        let fixture = Fixture::new(WorkloadKind::Service, cause, Class::Spent);
        emits(&fixture, &format!("spent budget ({cause:?})"), |a| {
            matches!(a, Action::FinalizeFailed { .. })
        });
    }
}

#[test]
fn a_jobs_natural_exit_still_finalises_at_the_last_ordinal_and_below() {
    for cause in [Cause::StoredRow, Cause::HeadFloor, Cause::Control] {
        let fixture = Fixture::new(WorkloadKind::Job, cause, Class::Exited);
        emits(&fixture, &format!("natural exit ({cause:?})"), |a| {
            matches!(a, Action::FinalizeFailed { .. })
        });
    }
}

// ---------------------------------------------------------------------------
// (5) the public predicates, at and below capacity, agree with reconcile
// ---------------------------------------------------------------------------

const AGREE: &str =
    "start_withheld_by_exhausted_ordinals must be true for an ordinal-exhausted workload";

fn assert_exhausted_predicates(fixture: &Fixture, what: &str) {
    for held in [0, CAP - 1, CAP] {
        assert!(fixture.withheld(), "{AGREE} ({what}, held {held})");
        assert!(
            !fixture.blocked(held),
            "start_blocked_only_by_capacity must be false for an ordinal-exhausted workload ({what}, held {held})"
        );
        assert_start_withheld(fixture, held, what);
    }
}

/// Control: a workload with a successor ordinal is not withheld, and at the cap it is the
/// capacity predicate that answers.
#[test]
fn the_control_is_not_withheld_and_waits_only_at_the_cap() {
    for class in [Class::None, Class::Crashed] {
        let fixture = Fixture::new(WorkloadKind::Service, Cause::Control, class);
        for held in [0, CAP - 1, CAP] {
            assert!(!fixture.withheld(), "the control ({class:?}) is not ordinal-exhausted");
            assert_eq!(
                fixture.blocked(held),
                held >= CAP,
                "the control ({class:?}) waits only at the cap"
            );
            let (actions, _) = fixture.reconcile(held).expect("the control reconciles");
            assert_eq!(
                starts(&actions),
                usize::from(held < CAP),
                "reconcile agrees with the predicates"
            );
        }
    }
}

#[test]
#[should_panic(
    expected = "start_withheld_by_exhausted_ordinals must be true for an ordinal-exhausted workload"
)]
fn predicates_agree_for_a_stored_row_at_the_last_ordinal() {
    for class in [Class::SystemGc, Class::Crashed] {
        assert_exhausted_predicates(
            &Fixture::new(WorkloadKind::Service, Cause::StoredRow, class),
            "stored row",
        );
    }
}

#[test]
#[should_panic(
    expected = "start_withheld_by_exhausted_ordinals must be true for an ordinal-exhausted workload"
)]
fn predicates_agree_for_a_head_floor_at_the_last_ordinal() {
    for class in [Class::None, Class::Crashed] {
        assert_exhausted_predicates(
            &Fixture::new(WorkloadKind::Service, Cause::HeadFloor, class),
            "head floor",
        );
    }
}

// ---------------------------------------------------------------------------
// The issue rule over every (floor, rows)
// ---------------------------------------------------------------------------

fn ordinal_values() -> impl Strategy<Value = u32> {
    prop_oneof![1_u32..=6, (LAST - 6)..=LAST]
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 256,
        failure_persistence: Some(Box::new(proptest::test_runner::FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    }
}

fn fixture_from(floor: u32, held: &[u32], class: Class) -> Fixture {
    let rows: Vec<AllocStatusRow> = held
        .iter()
        .copied()
        .filter(|n| *n >= floor)
        .map(|n| row(n, WorkloadKind::Service, class))
        .collect();
    let mut view = WorkloadLifecycleView::default();
    for row in &rows {
        view.issued_generation.insert(row.alloc_id.clone(), 1);
        view.restart_counts.insert(row.alloc_id.clone(), 1);
    }
    Fixture {
        kind: WorkloadKind::Service,
        rows,
        floor: if floor == 0 { AllocFloor::ZERO } else { floor_of(floor) },
        stop: false,
        generation: 1,
        view,
    }
}

const NO_WRAP: &str = "no input may panic or wrap, and an issued ordinal must exceed every held ordinal and be at least the floor";

fn check_issue_rule(fixture: &Fixture) -> Result<(), String> {
    let (actions, _) =
        fixture.reconcile(0).map_err(|panic| format!("{NO_WRAP}: reconcile panicked: {panic}"))?;
    let greatest = fixture.rows.iter().map(|row| row.ordinal).max();
    for issued in issued(&actions) {
        if greatest.is_some_and(|held| issued <= held) {
            return Err(format!("{NO_WRAP}: issued {issued} against held {greatest:?}"));
        }
        if issued.to_string().parse::<u32>().expect("u32")
            < fixture.floor.to_string().parse::<u32>().expect("u32")
        {
            return Err(format!("{NO_WRAP}: issued {issued} below floor {}", fixture.floor));
        }
    }
    if fixture.withheld() && starts(&actions) != 0 {
        return Err(format!(
            "{NO_WRAP}: the predicate withholds the start but reconcile issued {actions:?}"
        ));
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    /// Below the ceiling every start issues above every held ordinal and at least the floor.
    #[test]
    fn a_start_below_the_ceiling_issues_above_every_held_ordinal_and_at_least_the_floor(
        floor in 0_u32..=(LAST - 1),
        held in proptest::collection::vec(1_u32..=(LAST - 1), 0..4),
        crashed in any::<bool>(),
    ) {
        let class = if crashed { Class::Crashed } else { Class::SystemGc };
        let fixture = fixture_from(floor, &held, class);
        prop_assert_eq!(check_issue_rule(&fixture), Ok(()));
    }

    /// Over the whole domain, ceiling included: no input panics or wraps, and the predicate and
    /// `reconcile` agree.
    #[test]
    #[should_panic(expected = "no input may panic or wrap, and an issued ordinal must exceed every held ordinal and be at least the floor")]
    fn no_floor_and_rows_input_panics_or_wraps(
        floor in ordinal_values(),
        held in proptest::collection::vec(ordinal_values(), 0..4),
        crashed in any::<bool>(),
    ) {
        let class = if crashed { Class::Crashed } else { Class::SystemGc };
        let fixture = fixture_from(floor, &held, class);
        prop_assert_eq!(check_issue_rule(&fixture), Ok(()));
    }
}
