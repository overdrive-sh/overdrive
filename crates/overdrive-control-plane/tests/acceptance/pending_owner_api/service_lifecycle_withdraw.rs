//! What `ServiceLifecycle` plans over a standing stop intent (restart-history-across-replacement
//! D20, ADR-0446; feature-delta section 3.4g, the planning table; Gate G-8): a probe kill whose
//! intent is `Recorded` is re-emitted while its verdict holds and withdrawn once it has lapsed, a
//! `Committed` intent or another cause's intent plans nothing, and a workload that does not run
//! plans neither a kill nor a withdrawal.
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `ServiceLifecycleReconciler::reconcile(desired,
//! actual, view, tick)`. Oracle: the `Action`s it returns, against the delta's table restated as a
//! closed form over `(intent, verdict, workload_runs)`. Tier 1, default lane, layer 1.
//!
//! PENDING OWNER API. This file is NOT declared in `tests/acceptance.rs`. It names, and nothing else
//! that does not exist at HEAD: `Action::WithdrawStopIntent { alloc_id, by: ProbeKill }` (feature-
//! delta section 3.4g; adding an `Action` variant forces an edit of every exhaustive match, 17 files
//! at HEAD, so it is the activating step's in-place change), `ServiceAllocFact::stop_intent:
//! Option<StopIntentFact>` and `ServiceLifecycleState::workload_runs: bool` (section 3.4d,
//! "Holders"). The delta does not say which side of the `(desired, actual)` pair hydrates
//! `workload_runs`, so the states below set it on both. The step moves this file up one directory,
//! declares it beside `service_lifecycle_liveness` and runs it RED before the planner change.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::id::AllocationId;
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::traits::stop_intent::{
    IntendedEnd, IntentState, ProbeKill, StopDecider, StopIntentFact,
};
use overdrive_core::transition_reason::{StopReason, StoppedBy, TerminalCondition};
use overdrive_reconcilers::service_lifecycle::{
    ServiceAllocFact, ServiceAllocPhase, ServiceBackendIdentity, ServiceLifecycleReconciler,
    ServiceLifecycleState, ServiceLifecycleView,
};
use overdrive_testing::placement;
use proptest::prelude::*;

placement!(host_pure);

const THRESHOLD: u32 = 3;

fn alloc() -> AllocationId {
    AllocationId::new("svc-live-0").expect("valid AllocationId")
}

fn tick() -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(10)),
        tick: 0,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([0; 16]),
    }
}

fn intent(by: StoppedBy, state: IntentState) -> StopIntentFact {
    StopIntentFact {
        allocation: alloc(),
        recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(5)),
        end: IntendedEnd::Stopped {
            reason: StopReason::Stopped { by },
            terminal: Some(TerminalCondition::Stopped { by }),
            decider: match by {
                StoppedBy::LivenessProbe => StopDecider::LivenessProbe,
                StoppedBy::StartupProbe => StopDecider::StartupProbe,
                _ => StopDecider::Operator,
            },
        },
        state,
    }
}

/// A `Running` Service allocation with a liveness probe whose verdict holds (a failure streak at
/// the threshold) or has lapsed (a pass), carrying `stop_intent`.
fn state(
    holds: bool,
    stop_intent: Option<StopIntentFact>,
    workload_runs: bool,
) -> ServiceLifecycleState {
    let status = if holds {
        ProbeStatus::Fail { last_fail_reason: "liveness refused".to_string() }
    } else {
        ProbeStatus::Pass
    };
    let runs = if holds { THRESHOLD } else { 1 };
    let idx = ProbeIdx::new(0);
    let fact = ServiceAllocFact {
        stable_committed: false,
        alloc_id: alloc(),
        phase: ServiceAllocPhase::Running(ServiceBackendIdentity {
            spiffe: overdrive_core::SpiffeId::new("spiffe://overdrive.local/workload/svc")
                .expect("valid spiffe"),
            ip: std::net::Ipv4Addr::LOCALHOST,
        }),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1))),
        latest_startup_probe: None,
        latest_startup_probe_observed_at: None,
        startup_attempts_required: u32::MAX,
        startup_deadline: Duration::from_secs(60),
        mechanic_summary: "tcp 0.0.0.0:8080".to_string(),
        startup_probes_empty: false,
        latest_readiness_probe: None,
        has_readiness_probe: false,
        readiness_success_threshold: 1,
        latest_liveness_probe: Some(status.clone()),
        has_liveness_probe: true,
        liveness_failure_threshold: THRESHOLD,
        probe_rows: BTreeMap::from([(
            (ProbeRole::Liveness, idx),
            ProbeResultRow {
                alloc_id: alloc(),
                probe_idx: idx,
                role: ProbeRole::Liveness,
                status,
                last_observed_at_unix_ms: 1,
                run_seq: ProbeRunSeq::new(1).expect("non-zero"),
                same_status_runs: SameStatusRuns::new(runs).expect("non-zero"),
            },
        )]),
        stop_intent,
    };
    ServiceLifecycleState {
        allocs: BTreeMap::from([(alloc(), fact)]),
        workload_runs,
        ..ServiceLifecycleState::default()
    }
}

fn plan(actual: &ServiceLifecycleState) -> Vec<Action> {
    let desired =
        ServiceLifecycleState { workload_runs: actual.workload_runs, ..Default::default() };
    let (actions, _) = ServiceLifecycleReconciler::new().reconcile(
        &desired,
        actual,
        &ServiceLifecycleView::default(),
        &tick(),
    );
    actions
}

fn is_kill(a: &Action) -> bool {
    matches!(
        a,
        Action::StopAllocation {
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
            ..
        }
    )
}

fn is_withdraw(a: &Action) -> bool {
    matches!(a, Action::WithdrawStopIntent { by: ProbeKill::Liveness, alloc_id } if alloc_id == &alloc())
}

/// One row of the delta's table: the standing intent and whether its verdict holds.
#[derive(Debug, Clone)]
enum Standing {
    None,
    RecordedLiveness,
    RecordedStartup,
    CommittedLiveness,
    RecordedOtherCause(StoppedBy),
}

fn standing() -> impl Strategy<Value = Standing> {
    prop_oneof![
        Just(Standing::None),
        Just(Standing::RecordedLiveness),
        Just(Standing::RecordedStartup),
        Just(Standing::CommittedLiveness),
        Just(Standing::RecordedOtherCause(StoppedBy::Operator)),
    ]
}

fn fact_of(standing: &Standing) -> Option<StopIntentFact> {
    match standing {
        Standing::None => None,
        Standing::RecordedLiveness => Some(intent(StoppedBy::LivenessProbe, IntentState::Recorded)),
        Standing::RecordedStartup => Some(intent(StoppedBy::StartupProbe, IntentState::Recorded)),
        Standing::CommittedLiveness => {
            Some(intent(StoppedBy::LivenessProbe, IntentState::Committed))
        }
        Standing::RecordedOtherCause(by) => Some(intent(*by, IntentState::Recorded)),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The table of feature-delta section 3.4g over every `(standing intent, verdict)`.
    #[test]
    fn service_lifecycle_plans_the_kill_or_the_withdrawal_the_table_names(
        standing in standing(), holds in any::<bool>()
    ) {
        let actions = plan(&state(holds, fact_of(&standing), true));
        let kills = actions.iter().filter(|a| is_kill(a)).count();
        let withdrawals = actions.iter().filter(|a| is_withdraw(a)).count();
        let (want_kill, want_withdraw) = match (&standing, holds) {
            (Standing::None | Standing::RecordedLiveness, true) => (true, false),
            (Standing::RecordedLiveness, false) => (false, true),
            _ => (false, false),
        };
        prop_assert_eq!(kills == 1, want_kill, "kill over {:?}, verdict holds: {}: {:?}", standing, holds, actions);
        prop_assert_eq!(withdrawals == 1, want_withdraw, "withdrawal over {:?}, verdict holds: {}: {:?}", standing, holds, actions);
        prop_assert!(kills + withdrawals <= 1, "at most one of the two actions per evaluation: {:?}", actions);
    }

    /// Given a workload that does not run (stop sentinel standing, withdrawn, head not `Declared`)
    /// Then `ServiceLifecycle` plans neither a kill nor a withdrawal, over any intent and verdict.
    #[test]
    fn a_workload_that_does_not_run_plans_neither_a_kill_nor_a_withdrawal(
        standing in standing(), holds in any::<bool>()
    ) {
        let actions = plan(&state(holds, fact_of(&standing), false));
        prop_assert!(
            !actions.iter().any(|a| is_kill(a) || is_withdraw(a)),
            "a workload that does not run planned {:?} over {:?}", actions, standing
        );
    }
}
