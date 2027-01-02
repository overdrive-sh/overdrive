//! The decider of every `StopAllocation` the planners emit (feature `restart-history-across-replacement`,
//! R37, R42; feature-delta sections 3.4c and 3.7.3): `WorkloadLifecycle` names `Operator` for the
//! stop sentinel's stop and `Replacement` for the replacement stop of a newer generation;
//! `ServiceLifecycle` names `LivenessProbe` or `StartupProbe` for its probe kills. The decider is the
//! action's only cause: the row's reason and claim are functions of it.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it names `Action::StopAllocation { alloc_id, decider:
//! PlannedStopDecider }`, the in-place replacement of the `terminal` field of an existing
//! exhaustive-match variant. The activating step moves this file up one directory and adds its `mod`
//! line. It borrows the fixtures of `probe_kill_pacing` and `terminal_alloc_retirement_decisions`.
//!
//! CONTRACT_SHAPE: pure-function. Owner path: each reconciler's pure `reconcile`. Tier 1, layer 1,
//! default lane.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::time::{Duration, Instant};

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::traits::stop_intent::PlannedStopDecider;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleView};

use super::probe_kill_pacing::{evaluate, liveness_crossed, startup_crossed};
use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state};

fn deciders_of(actions: &[Action]) -> Vec<(AllocationId, PlannedStopDecider)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::StopAllocation { alloc_id, decider } => Some((alloc_id.clone(), *decider)),
            _ => None,
        })
        .collect()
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

const fn running(ordinal: u32) -> Generated {
    Generated { ordinal, class: Class::Running, leased: false, kind_job: true }
}

/// Given a running allocation and the operator's stop
/// When `WorkloadLifecycle` plans
/// Then the one stop names the `Operator` decider.
#[test]
fn the_operators_stop_is_planned_with_the_operator_decider() {
    let mut desired = state(&[], true, 0);
    desired.desired_to_stop = true;
    let actual = state(&[running(1)], true, 0);
    let (actions, _) = WorkloadLifecycle::canonical().reconcile(
        &desired,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick(),
    );
    assert_eq!(deciders_of(&actions), vec![(opaque(1), PlannedStopDecider::Operator)]);
}

/// Given a running allocation of an older generation than the desired one
/// When `WorkloadLifecycle` plans
/// Then the one stop names the `Replacement` decider, not the operator's.
#[test]
fn the_replacement_stop_is_planned_with_the_replacement_decider() {
    let mut desired = state(&[], true, 1);
    desired.desired_to_stop = false;
    let actual = state(&[running(1)], true, 0);
    let (actions, _) = WorkloadLifecycle::canonical().reconcile(
        &desired,
        &actual,
        &WorkloadLifecycleView::default(),
        &tick(),
    );
    assert_eq!(deciders_of(&actions), vec![(opaque(1), PlannedStopDecider::Replacement)]);
}

/// Given an allocation whose liveness verdict is crossed, and one whose startup verdict is crossed
/// When `ServiceLifecycle` plans each
/// Then each kill names its own probe's decider.
#[test]
fn a_probe_kill_is_planned_with_its_probe_decider() {
    let (live, _) = evaluate(&liveness_crossed("svc-0", 1), &Default::default(), 10_000);
    assert_eq!(
        deciders_of(&live),
        vec![(AllocationId::new("svc-0").expect("alloc"), PlannedStopDecider::LivenessProbe)]
    );
    let (startup, _) = evaluate(&startup_crossed("svc-0", 1), &Default::default(), 61_000);
    assert_eq!(
        deciders_of(&startup),
        vec![(AllocationId::new("svc-0").expect("alloc"), PlannedStopDecider::StartupProbe)]
    );
}
