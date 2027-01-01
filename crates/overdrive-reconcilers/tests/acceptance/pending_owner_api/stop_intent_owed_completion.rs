//! The owed completion of a stop (restart-history-across-replacement D17, ADR-0443; feature-delta
//! section 3.4e; Gate G-6 and Gate G-8): `WorkloadLifecycle` owes the destruction of every `Running`
//! allocation that has a `Committed` standing stop intent, in every intent and in the phases a
//! production path reaches (run and stopped; the withdrawn branch is not produced in production, R39,
//! and the `Deleting` phase is below), with no give-up, and owes nothing for a `Recorded` probe
//! intent, a `Pending` row or a terminal row.
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)`, the pure surface (no hydration, no store). Oracle: the `Action`s it returns,
//! restated independently as a closed-form "owed set". Tier 1, default lane, layer 1: proptest.
//!
//! PENDING OWNER API. This file is NOT declared in `tests/acceptance.rs`: it names
//! `WorkloadLifecycleState::stop_intents: BTreeMap<AllocationId, StopIntentFact>` (feature-delta
//! section 3.4d, "Holders"), a new field of an existing struct that the in-place layout change of
//! the activating DELIVER step adds. `StopIntentFact` and its types exist (the scaffold of the
//! stop-intent slice); the field does not, and adding it forces an edit of every literal
//! construction of the state. The step moves this file up one directory, adds
//! `mod stop_intent_owed_completion;` beside the decisions module in `tests/acceptance.rs`, and runs
//! it RED before the planner change. The states are built with the decisions module's `state` and the
//! one field assigned, so the only drift is the field's own name and type.
//!
//! Not covered here, with the reason: the `Deleting` phase (`Deletion` has private fields, so no test
//! outside the crate can build a deleting state: the unit test of the DELIVER step beside
//! `plan_teardown`, and the composed deletion case of `overdrive-control-plane`'s `stop_intent`
//! module); the pacing of the re-emission (G-3 cases, another job).

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider, StopIntentFact};
use overdrive_core::transition_reason::{StopReason, StoppedBy, TerminalCondition};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state, wid};

/// The phases of the workload the owed set must hold in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Run,
    Stopped,
}

/// The world of one phase: the planner reads the operator's stop from `desired`, and the rows and
/// standing intents from `actual`.
fn phased(
    rows: &[Generated],
    phase: Phase,
    intents: BTreeMap<AllocationId, StopIntentFact>,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let mut desired = state(&[], true, 0);
    match phase {
        Phase::Run => {}
        Phase::Stopped => desired.desired_to_stop = true,
    }
    let mut actual = state(rows, true, 0);
    actual.stop_intents = intents;
    (desired, actual)
}

fn tick_at(secs: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(secs)),
        tick: secs,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

fn intent(alloc: &AllocationId, by: StoppedBy, state: IntentState) -> StopIntentFact {
    StopIntentFact {
        allocation: alloc.clone(),
        recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(5)),
        end: IntendedEnd::Stopped {
            reason: StopReason::Stopped { by },
            terminal: Some(TerminalCondition::Stopped { by }),
            decider: match by {
                StoppedBy::Operator => StopDecider::Operator,
                StoppedBy::PlatformReclaimed => StopDecider::PlatformReclaimed,
                _ => StopDecider::System,
            },
        },
        state,
    }
}

fn plan(
    world: &(WorkloadLifecycleState, WorkloadLifecycleState),
    view: &WorkloadLifecycleView,
    now: u64,
) -> (Vec<Action>, WorkloadLifecycleView) {
    WorkloadLifecycle::canonical().reconcile(&world.0, &world.1, view, &tick_at(now))
}

fn stops(actions: &[Action]) -> BTreeMap<AllocationId, Option<TerminalCondition>> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::StopAllocation { alloc_id, terminal, .. } => {
                Some((alloc_id.clone(), terminal.clone()))
            }
            _ => None,
        })
        .collect()
}

fn phase() -> impl Strategy<Value = Phase> {
    prop_oneof![Just(Phase::Run), Just(Phase::Stopped)]
}

fn by() -> impl Strategy<Value = StoppedBy> {
    prop_oneof![
        Just(StoppedBy::Operator),
        Just(StoppedBy::Reconciler),
        Just(StoppedBy::SystemGc),
        Just(StoppedBy::PlatformReclaimed),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Given a `Running` allocation with a `Committed` standing intent of any cause, in any phase
    /// When the planner runs
    /// Then it emits a `StopAllocation` for it carrying the intent's claim, and mints no successor.
    #[test]
    fn a_committed_intent_over_a_running_row_owes_its_destruction_in_every_phase(
        phase in phase(), cause in by()
    ) {
        let rows = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: true }];
        let alloc = opaque(1);
        let world = phased(&rows, phase, BTreeMap::from([(alloc.clone(), intent(&alloc, cause, IntentState::Committed))]));
        let (actions, _) = plan(&world, &WorkloadLifecycleView::default(), 20);
        let emitted = stops(&actions);
        prop_assert_eq!(
            emitted.get(&alloc),
            Some(&Some(TerminalCondition::Stopped { by: cause })),
            "a Committed intent over a Running row owes no StopAllocation in {:?}", phase
        );
        prop_assert!(
            !actions.iter().any(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. })),
            "a row Running with a standing intent mints no successor"
        );
    }

    /// Given a `Recorded` probe intent over a `Running` row in the run phase
    /// When the planner runs
    /// Then `WorkloadLifecycle` owes nothing: a `Recorded` intent is a probe kill's, and
    /// `ServiceLifecycle` owns it until it is committed or withdrawn.
    #[test]
    fn a_recorded_probe_intent_is_not_owed_by_workload_lifecycle(liveness in any::<bool>()) {
        let rows = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: true }];
        let alloc = opaque(1);
        let by = if liveness { StoppedBy::LivenessProbe } else { StoppedBy::StartupProbe };
        let world = phased(&rows, Phase::Run, BTreeMap::from([(alloc.clone(), intent(&alloc, by, IntentState::Recorded))]));
        let (actions, _) = plan(&world, &WorkloadLifecycleView::default(), 20);
        prop_assert!(
            stops(&actions).is_empty(),
            "a Recorded probe intent was completed by WorkloadLifecycle: {:?}", actions
        );
    }

    /// Given a standing intent over a row that is not `Running`
    /// When the planner runs in the run phase
    /// Then it emits no `StopAllocation` for that allocation: `Pending` rows are ended by
    /// `EndLaunch`, and a terminal row is not destroyed again.
    #[test]
    fn an_intent_over_a_pending_or_terminal_row_owes_no_stop(
        class in prop_oneof![Just(Class::Pending), Just(Class::Exited), Just(Class::Failed)],
        cause in by()
    ) {
        let rows = [Generated { ordinal: 1, class, leased: false, kind_job: true }];
        let alloc = opaque(1);
        let world = phased(&rows, Phase::Run, BTreeMap::from([(alloc.clone(), intent(&alloc, cause, IntentState::Committed))]));
        let (actions, _) = plan(&world, &WorkloadLifecycleView::default(), 20);
        prop_assert!(
            !stops(&actions).contains_key(&alloc),
            "a standing intent over a {:?} row owed a StopAllocation", class
        );
    }

    /// Given a stop owed and never completed
    /// When the planner runs for many passes, each far later than the last, threading the View
    /// Then every pass emits the stop: there is no give-up.
    #[test]
    fn an_owed_stop_is_never_given_up(phase in phase(), passes in 20usize..60) {
        let rows = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: true }];
        let alloc = opaque(1);
        let world = phased(&rows, phase, BTreeMap::from([(alloc.clone(), intent(&alloc, StoppedBy::Operator, IntentState::Committed))]));
        let mut view = WorkloadLifecycleView::default();
        let mut now = 20;
        for pass in 0..passes {
            let (actions, next) = plan(&world, &view, now);
            prop_assert!(
                stops(&actions).contains_key(&alloc),
                "pass {} of an owed stop emitted nothing in {:?}", pass, phase
            );
            view = next;
            now += 3_600;
        }
    }
}

/// Given the workload's id, the planner's owed set names only allocations of that workload.
#[test]
fn the_owed_set_names_only_the_workloads_own_allocations() {
    let rows = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: true }];
    let alloc = opaque(1);
    let other = opaque(99);
    let world = phased(
        &rows,
        Phase::Run,
        BTreeMap::from([
            (alloc.clone(), intent(&alloc, StoppedBy::Operator, IntentState::Committed)),
            (other.clone(), intent(&other, StoppedBy::Operator, IntentState::Committed)),
        ]),
    );
    let (actions, _) = plan(&world, &WorkloadLifecycleView::default(), 20);
    let emitted = stops(&actions);
    assert_eq!(emitted.keys().collect::<Vec<_>>(), vec![&alloc], "workload {}", wid());
}
