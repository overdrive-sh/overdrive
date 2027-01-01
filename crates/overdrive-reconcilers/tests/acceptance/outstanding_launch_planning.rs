//! An outstanding launch is ended in every branch and no successor is minted over it
//! (restart-history-across-replacement D8, ADR-0433; feature-delta section 3.4a "Planner rule";
//! Gate G-2).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)`, the pure surface. Oracle: the `Action`s returned, over generated rows. An
//! outstanding launch is an in-scope row in state `Pending` whose dispatch has returned; the planner
//! decides it from the observed rows alone. Tier 1, default lane, layer 1: proptest.
//!
//! The oracle of the "owed an end" case names the allocation an action addresses by the allocation id
//! it carries, without naming the action variant, so the test compiles at HEAD and stays valid after
//! `Action::EndLaunch` lands. The cases that name the variant (`EndLaunch` in allocation-id order,
//! the pacing entry of a held-back `EndLaunch`) are in `pending_owner_api/outstanding_launch_planner.rs`.
//!
//! STATUS at HEAD. "A `Pending` launch whose dispatch has returned is owed an end in every branch" is
//! RED: the stop and withdrawn branches stop only `Running` rows, and the run branch reads a `Pending`
//! current as a fresh placement (`Launch::Fresh`), which mints the next ordinal over it. "No successor
//! is minted over a `Pending` row" is therefore RED in the run branch and a GUARD in the stopped and
//! withdrawn branches (they mint nothing). The `Deleting` branch is not buildable outside the
//! crate (`Deletion` has private fields); the composed deletion case of `overdrive-control-plane`
//! covers it.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::time::{Duration, Instant};

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state};

const NOT_ENDED: &str = "a stuck Pending launch is owed no end action";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Run,
    Stopped,
    Withdrawn,
}

fn tick() -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(20)),
        tick: 20,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

/// The world in `phase`: the terminal history below a `Pending` current (the highest ordinal), plus
/// generated `Running` rows for the stopped and withdrawn branches where a `Running` sibling may
/// coexist with the outstanding launch.
fn world(
    history: &[Class],
    running_sibling: bool,
    phase: Phase,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let mut rows: Vec<Generated> = history
        .iter()
        .enumerate()
        .map(|(index, class)| Generated {
            ordinal: u32::try_from(index + 1).expect("small"),
            class: *class,
            leased: false,
            kind_job: false,
        })
        .collect();
    let mut next = u32::try_from(rows.len() + 1).expect("small");
    if running_sibling {
        rows.push(Generated {
            ordinal: next,
            class: Class::Running,
            leased: false,
            kind_job: false,
        });
        next += 1;
    }
    rows.push(Generated { ordinal: next, class: Class::Pending, leased: false, kind_job: false });
    let mut desired = state(&[], false, 0);
    let actual = state(&rows, false, 0);
    match phase {
        Phase::Run => {}
        Phase::Stopped => desired.desired_to_stop = true,
        Phase::Withdrawn => desired.job = None,
    }
    (desired, actual)
}

/// The ordinal of the outstanding launch `world` builds.
fn pending_alloc(history: &[Class], running_sibling: bool) -> AllocationId {
    let below = history.len() + usize::from(running_sibling);
    opaque(u32::try_from(below + 1).expect("small"))
}

/// Does `action` address `alloc`, by the id it carries?
fn names(action: &Action, alloc: &AllocationId) -> bool {
    !matches!(action, Action::EnqueueEvaluation { .. })
        && format!("{action:?}").contains(alloc.as_str())
}

fn mints(actions: &[Action]) -> bool {
    actions
        .iter()
        .any(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. }))
}

fn terminal_class() -> impl Strategy<Value = Class> {
    prop_oneof![Just(Class::Exited), Just(Class::Failed), Just(Class::Abandoned)]
}

fn phase() -> impl Strategy<Value = Phase> {
    prop_oneof![Just(Phase::Run), Just(Phase::Stopped), Just(Phase::Withdrawn)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Given a workload whose current allocation is a `Pending` row whose dispatch returned, over any
    /// terminal history and any `Running` sibling, in the run, stopped and withdrawn branches
    /// When the planner is evaluated
    /// Then an action addresses the outstanding launch (it is ended), and nothing is minted over it.
    #[test]
    #[should_panic(expected = "a stuck Pending launch is owed no end action")]
    fn an_outstanding_launch_is_owed_an_end_in_every_branch(
        history in proptest::collection::vec(terminal_class(), 0..4),
        running_sibling in any::<bool>(),
        phase in phase(),
    ) {
        // A `Running` sibling below a `Pending` current is the restart path's shape only when the
        // workload runs; in the stopped and withdrawn branches it is any leftover live row.
        let (desired, actual) = world(&history, running_sibling, phase);
        let launch = pending_alloc(&history, running_sibling);

        let (actions, _) = WorkloadLifecycle::canonical()
            .reconcile(&desired, &actual, &WorkloadLifecycleView::default(), &tick());

        prop_assert!(
            actions.iter().any(|a| names(a, &launch)),
            "{NOT_ENDED}: the Pending row {launch} in phase {phase:?} is named by no action: {actions:?}"
        );
    }

    /// A workload that is stopped or withdrawn mints nothing over an outstanding launch, whatever the
    /// restart budget holds. GUARD: holds at HEAD.
    #[test]
    fn a_stopped_or_withdrawn_workload_mints_nothing_over_an_outstanding_launch(
        history in proptest::collection::vec(terminal_class(), 0..4),
        running_sibling in any::<bool>(),
        withdrawn in any::<bool>(),
        attempts in 0_u32..12,
    ) {
        let phase = if withdrawn { Phase::Withdrawn } else { Phase::Stopped };
        let (desired, actual) = world(&history, running_sibling, phase);
        let launch = pending_alloc(&history, running_sibling);
        let mut view = WorkloadLifecycleView::default();
        view.restart_counts.insert(launch, attempts);

        let (actions, _) = WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick());

        prop_assert!(!mints(&actions), "a Pending launch is never succeeded: {actions:?}");
    }

    /// A workload that runs mints no successor ordinal while an allocation has not ended: the
    /// outstanding launch is ended first, whatever the restart budget holds and whether or not the
    /// ledger carries the launch's id (the issuing site records it).
    #[test]
    #[should_panic(expected = "a successor was minted over an outstanding launch")]
    fn a_running_workload_mints_no_successor_over_an_outstanding_launch(
        history in proptest::collection::vec(terminal_class(), 0..4),
        attempts in proptest::option::of(0_u32..12),
    ) {
        let (desired, actual) = world(&history, false, Phase::Run);
        let launch = pending_alloc(&history, false);
        let mut view = WorkloadLifecycleView::default();
        if let Some(attempts) = attempts {
            view.restart_counts.insert(launch, attempts);
        }

        let (actions, _) = WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick());

        prop_assert!(
            !mints(&actions),
            "a successor was minted over an outstanding launch: {actions:?}"
        );
    }
}

/// A `Running` current is owed no end: the planner addresses it with nothing in the run branch.
/// GUARD: holds at HEAD (a running allocation converged emits nothing).
#[test]
fn a_running_current_allocation_is_owed_no_end() {
    let rows = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: false }];
    let desired = state(&[], false, 0);
    let actual = state(&rows, false, 0);

    let (actions, _) = WorkloadLifecycle::canonical().reconcile(
        &desired,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick(),
    );

    assert!(
        !actions.iter().any(|a| names(a, &opaque(1))),
        "a Running current that converged is addressed by no action: {actions:?}"
    );
}

/// A terminal current with a terminal history below it has no outstanding launch: the planner does
/// not address the older rows. GUARD: holds at HEAD.
#[test]
fn a_terminal_row_is_not_an_outstanding_launch() {
    let rows: Vec<Generated> = [Class::Exited, Class::Abandoned, Class::Failed]
        .into_iter()
        .enumerate()
        .map(|(index, class)| Generated {
            ordinal: u32::try_from(index + 1).expect("small"),
            class,
            leased: false,
            kind_job: false,
        })
        .collect();
    for phase in [Phase::Stopped, Phase::Withdrawn] {
        let mut desired = state(&[], false, 0);
        let actual = state(&rows, false, 0);
        match phase {
            Phase::Stopped => desired.desired_to_stop = true,
            Phase::Withdrawn => desired.job = None,
            Phase::Run => {}
        }

        let (actions, _) = WorkloadLifecycle::canonical().reconcile(
            &desired,
            &actual,
            &WorkloadLifecycleView::default(),
            &tick(),
        );

        for ordinal in 1..=3 {
            assert!(
                !actions.iter().any(|a| names(a, &opaque(ordinal))),
                "a terminal row is never owed an end ({phase:?}, ordinal {ordinal}): {actions:?}"
            );
        }
    }
}
