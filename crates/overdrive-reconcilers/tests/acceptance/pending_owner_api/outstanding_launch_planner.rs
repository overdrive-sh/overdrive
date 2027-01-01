//! The planner of an outstanding launch and the pacing entry of a cleanup action
//! (restart-history-across-replacement D8, ADR-0433; feature-delta section 3.4a "Planner rule" and
//! "Cleanup re-emission pacing"; Gates G-2 and G-3).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)`, the pure surface. Oracle: the `Action`s and the next View it returns.
//! Tier 1, default lane, layer 1: proptest.
//!
//! PENDING OWNER API. This file is NOT declared in `tests/acceptance.rs`: it names
//! `Action::EndLaunch { alloc_id }` (feature-delta section 3.4a: a new variant of an existing enum,
//! whose `dispatch_single` arm, `ReclaimConflictAction::EndLaunch`, `reclaim_owner`,
//! `reclaim_action_owners` and `is_alloc_mutating_action` arms and the test-side exhaustive
//! `action_terminal` are in-place edits across the control-plane shim and the core acceptance
//! binary), and `WorkloadLifecycleView::cleanup_emissions: BTreeMap<AllocationId, CleanupEmission>`
//! with `CleanupEmission { cause: CleanupCause, paced: PacedEmission }` and
//! `CleanupCause::{EndLaunch, ReplacementStop, Stop(StoppedBy)}` (a new field of an existing View
//! whose every literal construction across six test files then needs the field). The homes are pinned
//! by feature-delta section 3.7.6: `CleanupCause` and `CleanupEmission` are `pub` in
//! `overdrive_reconcilers::workload_lifecycle`, at the path `PacedEmission` has. The activating step
//! moves this file up one directory, adds `mod
//! outstanding_launch_planner;` beside the decisions module in `tests/acceptance.rs`, and runs it RED
//! first. The worlds are built with the decisions module's `state` and the phase fields assigned, as
//! `outstanding_launch_planning.rs` builds them.
//!
//! Not covered here, with the reason: the `Deleting` branch (`Deletion` has private fields, so no
//! test outside this crate can build a deleting state: its case is the in-module unit case beside
//! `plan_teardown`, and the composed deletion case of `overdrive-control-plane` covers it through the
//! node). The planner's pre-existing withdrawn branch is not produced in production (R39) and owes no
//! case.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::transition_reason::StoppedBy;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::workload_lifecycle::{CleanupCause, CleanupEmission, PacedEmission};
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Run,
    Stopped,
}

fn tick_at_ms(ms: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_millis(ms)),
        tick: ms,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

fn row(ordinal: u32, class: Class) -> Generated {
    Generated { ordinal, class, leased: false, kind_job: false }
}

/// A workload in `phase` over `rows`.
fn world(rows: &[Generated], phase: Phase) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let mut desired = state(&[], false, 0);
    let actual = state(rows, false, 0);
    match phase {
        Phase::Run => {}
        Phase::Stopped => desired.desired_to_stop = true,
    }
    (desired, actual)
}

fn end_launches(actions: &[Action]) -> Vec<AllocationId> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::EndLaunch { alloc_id } => Some(alloc_id.clone()),
            _ => None,
        })
        .collect()
}

fn mints(actions: &[Action]) -> bool {
    actions
        .iter()
        .any(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. }))
}

fn phase() -> impl Strategy<Value = Phase> {
    prop_oneof![Just(Phase::Run), Just(Phase::Stopped)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Given any set of `Pending` rows, any terminal and `Running` rows, in the run and stopped
    /// branches
    /// When the planner is evaluated
    /// Then exactly the `Pending` rows are named by `EndLaunch`, each once, in allocation-id order,
    /// and no successor is minted.
    #[test]
    fn every_outstanding_launch_is_ended_once_in_allocation_id_order_and_nothing_is_minted(
        classes in proptest::collection::vec(
            prop_oneof![
                Just(Class::Pending), Just(Class::Running), Just(Class::Exited),
                Just(Class::Failed), Just(Class::Abandoned),
            ],
            1..6,
        ),
        phase in phase(),
        kind_job in any::<bool>(),
    ) {
        let rows: Vec<Generated> = classes
            .iter()
            .enumerate()
            .map(|(index, class)| Generated {
                ordinal: u32::try_from(index + 1).expect("small"),
                class: *class,
                leased: false,
                kind_job,
            })
            .collect();
        let (desired, actual) = world(&rows, phase);

        let (actions, _) = WorkloadLifecycle::canonical()
            .reconcile(&desired, &actual, &WorkloadLifecycleView::default(), &tick_at_ms(1_000));

        let mut expected: Vec<AllocationId> = rows
            .iter()
            .filter(|g| g.class == Class::Pending)
            .map(|g| opaque(g.ordinal))
            .collect();
        expected.sort();
        prop_assert_eq!(end_launches(&actions), expected, "every Pending row, in id order: {:?}", actions);
        prop_assert!(!mints(&actions), "an outstanding launch blocks every mint: {actions:?}");
    }
}

/// A `Pending` row reaches no `start_rules` gate: it is ended before the decision is taken, for a
/// Service and for a Job alike.
/// Given a workload of either kind whose history is terminal and whose current row is `Pending`
/// Then `EndLaunch` is emitted for the `Pending` row and nothing is minted.
#[test]
fn a_service_and_a_job_with_a_pending_current_end_it_before_every_gate() {
    for kind_job in [false, true] {
        let rows: Vec<Generated> = [(1, Class::Exited), (2, Class::Pending)]
            .into_iter()
            .map(|(ordinal, class)| Generated { ordinal, class, leased: false, kind_job })
            .collect();
        let mut desired = state(&[], kind_job, 0);
        let actual = state(&rows, kind_job, 0);
        desired.desired_to_stop = false;
        let (actions, _) = WorkloadLifecycle::canonical().reconcile(
            &desired,
            &actual,
            &WorkloadLifecycleView::default(),
            &tick_at_ms(1_000),
        );
        assert_eq!(end_launches(&actions), [opaque(2)], "the Pending row is ended: {actions:?}");
        assert!(!mints(&actions), "nothing is minted over it: {actions:?}");
    }
}

/// A held-back `EndLaunch` still blocks a mint and is recorded under the `EndLaunch` cause.
/// Given a `Pending` launch whose `EndLaunch` went out at t=1 s
/// When the planner is evaluated at t=1.5 s
/// Then no `EndLaunch` is emitted, nothing is minted, and the View holds the entry
/// `(EndLaunch, attempts 1, last_attempt_at 1 s)` unchanged.
#[test]
fn a_held_back_end_launch_is_recorded_under_its_cause_and_still_blocks_a_mint() {
    let (desired, actual) = world(&[row(1, Class::Pending)], Phase::Run);
    let (first, view) = WorkloadLifecycle::canonical().reconcile(
        &desired,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick_at_ms(1_000),
    );
    assert_eq!(end_launches(&first), [opaque(1)], "the first emission is immediate");
    let entry = CleanupEmission {
        cause: CleanupCause::EndLaunch,
        paced: PacedEmission {
            attempts: 1,
            last_attempt_at: UnixInstant::from_unix_duration(Duration::from_secs(1)),
        },
    };
    assert_eq!(view.cleanup_emissions.get(&opaque(1)), Some(&entry), "the emission is recorded");

    let (held, next) =
        WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick_at_ms(1_500));

    assert!(end_launches(&held).is_empty(), "held inside the window: {held:?}");
    assert!(!mints(&held), "a held-back end still blocks every mint: {held:?}");
    assert_eq!(next.cleanup_emissions.get(&opaque(1)), Some(&entry), "the entry is unchanged");
}

/// A changed cause emits immediately and replaces the entry: the operator's stop, then the
/// replacement stop of a newer generation (the R2 stop, a `Running` row whose issued generation is
/// older than the desired one).
/// Given a `Running` allocation owed the operator's stop at t=1 s (entry `Stop(Operator)`)
/// When the stop is reverted and a newer generation is desired at t=1.1 s
/// Then the replacement stop is emitted at once and the entry becomes `(ReplacementStop, 1, 1.1 s)`.
#[test]
fn a_changed_cause_replaces_the_entry_and_emits_immediately() {
    let (stopped, actual) = world(&[row(1, Class::Running)], Phase::Stopped);
    let mut replacing = state(&[], false, 1);
    replacing.desired_to_stop = false;
    let (_, view) = WorkloadLifecycle::canonical().reconcile(
        &stopped,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick_at_ms(1_000),
    );
    assert_eq!(
        view.cleanup_emissions.get(&opaque(1)).map(|e| &e.cause),
        Some(&CleanupCause::Stop(StoppedBy::Operator)),
        "the operator's stop is recorded under its claim"
    );

    let (actions, next) =
        WorkloadLifecycle::canonical().reconcile(&replacing, &actual, &view, &tick_at_ms(1_100));

    assert!(
        actions.iter().any(
            |a| matches!(a, Action::StopAllocation { alloc_id, .. } if *alloc_id == opaque(1))
        ),
        "the changed cause emits at once: {actions:?}"
    );
    assert_eq!(
        next.cleanup_emissions.get(&opaque(1)),
        Some(&CleanupEmission {
            cause: CleanupCause::ReplacementStop,
            paced: PacedEmission {
                attempts: 1,
                last_attempt_at: UnixInstant::from_unix_duration(Duration::from_millis(1_100)),
            },
        }),
        "the entry is replaced by the new cause"
    );
}

/// The replacement stop is paced like every cleanup: held inside its window, under its own cause.
/// Given a `Running` allocation of an older generation whose replacement stop went out at t=1 s
/// When the planner is evaluated at t=1.5 s
/// Then no stop is emitted and the entry `(ReplacementStop, 1, 1 s)` is unchanged.
#[test]
fn the_replacement_stop_is_paced_under_its_own_cause() {
    let mut replacing = state(&[], false, 1);
    replacing.desired_to_stop = false;
    let actual = state(&[row(1, Class::Running)], false, 0);
    let (first, view) = WorkloadLifecycle::canonical().reconcile(
        &replacing,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick_at_ms(1_000),
    );
    assert!(
        first.iter().any(
            |a| matches!(a, Action::StopAllocation { alloc_id, .. } if *alloc_id == opaque(1))
        ),
        "the first emission is immediate: {first:?}"
    );
    let entry = CleanupEmission {
        cause: CleanupCause::ReplacementStop,
        paced: PacedEmission {
            attempts: 1,
            last_attempt_at: UnixInstant::from_unix_duration(Duration::from_secs(1)),
        },
    };
    assert_eq!(view.cleanup_emissions.get(&opaque(1)), Some(&entry), "the emission is recorded");

    let (held, next) =
        WorkloadLifecycle::canonical().reconcile(&replacing, &actual, &view, &tick_at_ms(1_500));

    assert!(
        !held.iter().any(|a| matches!(a, Action::StopAllocation { .. })),
        "held inside the window: {held:?}"
    );
    assert_eq!(next.cleanup_emissions.get(&opaque(1)), Some(&entry), "the entry is unchanged");
}

/// `last_attempt_at` later than `now` is past its deadline: emit and rewrite the entry.
/// Given an entry `(EndLaunch, 3, 100 s)` and a clock that reads 50 s
/// Then the `EndLaunch` is emitted and the entry is rewritten `(EndLaunch, 4, 50 s)`.
#[test]
fn a_last_attempt_later_than_now_emits_and_rewrites_the_entry() {
    let (desired, actual) = world(&[row(1, Class::Pending)], Phase::Run);
    let mut view = WorkloadLifecycleView::default();
    view.cleanup_emissions.insert(
        opaque(1),
        CleanupEmission {
            cause: CleanupCause::EndLaunch,
            paced: PacedEmission {
                attempts: 3,
                last_attempt_at: UnixInstant::from_unix_duration(Duration::from_secs(100)),
            },
        },
    );

    let (actions, next) =
        WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick_at_ms(50_000));

    assert_eq!(end_launches(&actions), [opaque(1)], "a clock step back never strands a cleanup");
    let entry = next.cleanup_emissions.get(&opaque(1)).expect("the entry is rewritten");
    assert_eq!(entry.paced.attempts, 4);
    assert_eq!(
        entry.paced.last_attempt_at,
        UnixInstant::from_unix_duration(Duration::from_secs(50))
    );
}

/// The map holds exactly the allocations planned a cleanup action this evaluation, and a View blob
/// without the field decodes with an empty map.
#[test]
fn the_entries_are_exactly_the_allocations_planned_a_cleanup_and_an_old_blob_decodes_empty() {
    let (desired, actual) = world(
        &[row(1, Class::Exited), row(2, Class::Running), row(3, Class::Pending)],
        Phase::Stopped,
    );
    let (actions, next) = WorkloadLifecycle::canonical().reconcile(
        &desired,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick_at_ms(1_000),
    );
    assert_eq!(end_launches(&actions), [opaque(3)]);
    let keys: Vec<AllocationId> = next.cleanup_emissions.keys().cloned().collect();
    let mut expected = vec![opaque(2), opaque(3)];
    expected.sort();
    assert_eq!(keys, expected, "the running row's stop and the pending row's end, nothing else");

    #[derive(serde::Serialize)]
    struct Old {
        restart_counts: BTreeMap<AllocationId, u32>,
    }
    let mut bytes = Vec::new();
    ciborium::into_writer(&Old { restart_counts: BTreeMap::new() }, &mut bytes).expect("encodes");
    let decoded: WorkloadLifecycleView =
        ciborium::from_reader(bytes.as_slice()).expect("a blob without the field decodes");
    assert!(decoded.cleanup_emissions.is_empty(), "the pacing map defaults to empty");
}
