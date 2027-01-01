//! The two probe-kill `StopAllocation` emissions of `ServiceLifecycle` are paced by retry memory in
//! its own View, on the teardown backoff schedule (restart-history-across-replacement D12, ADR-0438;
//! feature-delta section 3.4b; Gate G-4).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `ServiceLifecycleReconciler::new().reconcile(desired,
//! actual, view, tick)` and `next_evaluation_at`, the pure surface; the View is threaded from one
//! evaluation to the next and reloaded through CBOR where a case names a control-plane restart; the
//! two-reconciler case drives `WorkloadLifecycle` over the same allocation. Oracle: the `Action`s
//! emitted at each instant, against an independent restatement of the emission rule over the teardown
//! schedule 1, 2, 5, 10, 30, 60 s with the last held. Tier 1, default lane, layer 1.
//!
//! The View field (`probe_kill_emissions`) and the removed markers are observed only through what
//! they decide: the emission of the kill. A newer probe row does not reopen the decision and does not
//! reset the backoff; a persistently owed kill is re-emitted on the schedule although no newer row
//! arrived.
//!
//! STATUS at HEAD. The pacing cases are RED: the run-sequence markers gate the emission, so a kill is
//! emitted once per newer probe row (inside its window) and never for a stale last row (past its
//! deadline). The cases that hold at HEAD and must keep holding are GUARDs.
//!
//! Not covered here, with the reason: the withdrawal entry (`Withdraw(ProbeKill)`), which needs
//! `Action::WithdrawStopIntent` (`pending_owner_api/service_lifecycle_withdraw.rs`); the seeded
//! persistent stop failure through the runtime (a registered `overdrive-sim` invariant is a registry
//! change, see the scenario catalogue).

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::too_many_lines
)]

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::id::AllocationId;
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_reconcilers::service_lifecycle::{
    ServiceAllocFact, ServiceAllocPhase, ServiceBackendIdentity, ServiceLifecycleReconciler,
    ServiceLifecycleState, ServiceLifecycleView,
};
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleView};
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state};

const RE_EMITTED_INSIDE_WINDOW: &str = "a probe kill was re-emitted inside its backoff window";
const HELD_PAST_DEADLINE: &str = "a probe kill was held back past its retry deadline";
const NEVER_RE_EMITTED: &str = "a persistently owed probe kill was not re-emitted on the schedule";

const FAILURE_THRESHOLD: u32 = 3;
const STARTED_AT_MS: u64 = 1_000;
const STARTUP_DEADLINE: Duration = Duration::from_secs(60);
const STARTUP_ATTEMPTS: u32 = 3;

fn aid(s: &str) -> AllocationId {
    AllocationId::new(s).expect("valid AllocationId")
}

pub(super) const fn millis(ms: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_millis(ms))
}

fn tick_at_ms(ms: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: millis(ms),
        tick: ms,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([0; 16]),
    }
}

fn fail() -> ProbeStatus {
    ProbeStatus::Fail { last_fail_reason: "refused".to_owned() }
}

fn running_phase() -> ServiceAllocPhase {
    ServiceAllocPhase::Running(ServiceBackendIdentity {
        spiffe: overdrive_core::SpiffeId::new("spiffe://overdrive.local/workload/svc")
            .expect("valid spiffe"),
        ip: Ipv4Addr::LOCALHOST,
    })
}

fn put_row(
    fact: &mut ServiceAllocFact,
    role: ProbeRole,
    status: ProbeStatus,
    run_seq: u64,
    streak: u32,
) {
    match role {
        ProbeRole::Startup => {
            fact.latest_startup_probe = Some(status.clone());
            fact.latest_startup_probe_observed_at = Some(millis(run_seq));
        }
        ProbeRole::Readiness => fact.latest_readiness_probe = Some(status.clone()),
        ProbeRole::Liveness => fact.latest_liveness_probe = Some(status.clone()),
    }
    let probe_idx = ProbeIdx::new(0);
    fact.probe_rows.insert(
        (role, probe_idx),
        ProbeResultRow {
            alloc_id: fact.alloc_id.clone(),
            probe_idx,
            role,
            status,
            last_observed_at_unix_ms: run_seq,
            run_seq: ProbeRunSeq::new(run_seq).expect("non-zero run sequence"),
            same_status_runs: SameStatusRuns::new(streak).expect("non-zero streak"),
        },
    );
}

/// A `Running` Service allocation declaring a liveness probe and a startup probe.
fn fact(alloc: &str) -> ServiceAllocFact {
    ServiceAllocFact {
        stable_committed: false,
        alloc_id: aid(alloc),
        phase: running_phase(),
        started_at: Some(millis(STARTED_AT_MS)),
        latest_startup_probe: None,
        latest_startup_probe_observed_at: None,
        startup_attempts_required: STARTUP_ATTEMPTS,
        startup_deadline: STARTUP_DEADLINE,
        mechanic_summary: "tcp 0.0.0.0:8080".to_owned(),
        startup_probes_empty: false,
        latest_readiness_probe: None,
        has_readiness_probe: false,
        readiness_success_threshold: 1,
        latest_liveness_probe: None,
        has_liveness_probe: true,
        liveness_failure_threshold: FAILURE_THRESHOLD,
        probe_rows: BTreeMap::new(),
    }
}

fn state_of(facts: Vec<ServiceAllocFact>) -> ServiceLifecycleState {
    let mut state = ServiceLifecycleState::default();
    for fact in facts {
        state.allocs.insert(fact.alloc_id.clone(), fact);
    }
    state
}

/// The allocation whose liveness verdict is crossed: the latest liveness row `Fail` at the threshold,
/// run `run_seq`.
pub(super) fn liveness_crossed(alloc: &str, run_seq: u64) -> ServiceLifecycleState {
    let mut f = fact(alloc);
    put_row(&mut f, ProbeRole::Liveness, fail(), run_seq, FAILURE_THRESHOLD);
    state_of(vec![f])
}

/// The allocation whose startup verdict is crossed at `now_ms >= STARTED_AT_MS + 60 s`.
pub(super) fn startup_crossed(alloc: &str, run_seq: u64) -> ServiceLifecycleState {
    let mut f = fact(alloc);
    f.has_liveness_probe = false;
    put_row(&mut f, ProbeRole::Startup, fail(), run_seq, STARTUP_ATTEMPTS);
    state_of(vec![f])
}

pub(super) fn evaluate(
    actual: &ServiceLifecycleState,
    view: &ServiceLifecycleView,
    ms: u64,
) -> (Vec<Action>, ServiceLifecycleView) {
    ServiceLifecycleReconciler::new().reconcile(
        &ServiceLifecycleState::default(),
        actual,
        view,
        &tick_at_ms(ms),
    )
}

fn through_restart(view: &ServiceLifecycleView) -> ServiceLifecycleView {
    let mut bytes = Vec::new();
    ciborium::into_writer(view, &mut bytes).expect("the View encodes");
    ciborium::from_reader(bytes.as_slice()).expect("the persisted View decodes")
}

fn kill_of(actions: &[Action], alloc: &str, by: StoppedBy) -> bool {
    actions.iter().any(|a| {
        matches!(
            a,
            Action::StopAllocation { alloc_id, terminal: Some(TerminalCondition::Stopped { by: b }), .. }
                if alloc_id.as_str() == alloc && *b == by
        )
    })
}

fn any_kill(actions: &[Action], alloc: &str) -> bool {
    kill_of(actions, alloc, StoppedBy::LivenessProbe)
        || kill_of(actions, alloc, StoppedBy::StartupProbe)
}

fn backoff_ms(attempts: u32) -> u64 {
    const SCHEDULE_S: [u64; 6] = [1, 2, 5, 10, 30, 60];
    let index = usize::try_from(attempts.saturating_sub(1)).expect("small");
    SCHEDULE_S[index.min(SCHEDULE_S.len() - 1)] * 1_000
}

/// The emission rule, restated from the delta (section 3.4b).
#[derive(Debug, Clone, Copy, Default)]
struct Model {
    entry: Option<(u32, u64)>,
}

impl Model {
    fn due(self, now_ms: u64) -> bool {
        match self.entry {
            None => true,
            Some((_, last)) if last > now_ms => true,
            Some((attempts, last)) => now_ms >= last + backoff_ms(attempts),
        }
    }

    const fn emitted(&mut self, now_ms: u64) {
        let attempts = match self.entry {
            Some((attempts, last)) if last <= now_ms => attempts.saturating_add(1),
            _ => 1,
        };
        self.entry = Some((attempts, now_ms));
    }
}

/// The exact emission instants of a persistently owed liveness kill, with no newer probe row and with
/// a newer row every second.
/// Given a `Running` allocation whose liveness verdict is crossed and whose kill never lands
/// When the reconciler is evaluated once a second for 240 s, the View threaded (and reloaded as after
/// a control-plane restart), the probe row either stale or a newer one each second
/// Then the kill goes out at t, t+1, t+3, t+8, t+18, t+48, t+108, t+168, t+228 and at no other second.
#[test]
#[should_panic(expected = "a persistently owed probe kill was not re-emitted on the schedule")]
fn a_persistently_owed_probe_kill_is_emitted_on_the_teardown_schedule() {
    for newer_row_each_second in [false, true] {
        for restart_every_evaluation in [false, true] {
            let mut view = ServiceLifecycleView::default();
            let mut emitted_at = Vec::new();
            for second in 0..=240_u64 {
                let run_seq = if newer_row_each_second { second + 1 } else { 1 };
                let actual = liveness_crossed("svc-0", run_seq);
                let (actions, next) = evaluate(&actual, &view, 10_000 + second * 1_000);
                if kill_of(&actions, "svc-0", StoppedBy::LivenessProbe) {
                    emitted_at.push(second);
                }
                view = if restart_every_evaluation { through_restart(&next) } else { next };
            }
            assert_eq!(
                emitted_at,
                [0, 1, 3, 8, 18, 48, 108, 168, 228],
                "{NEVER_RE_EMITTED} or {RE_EMITTED_INSIDE_WINDOW} (newer row each second: \
                 {newer_row_each_second}, restart between evaluations: {restart_every_evaluation})"
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Over any sequence of evaluation instants (including a wall clock that steps backwards) and any
    /// arrival of newer probe rows, with the View reloaded through CBOR at a generated subset of the
    /// steps, the liveness kill is emitted exactly when the emission rule says it is due.
    #[test]
    #[should_panic(expected = "a probe kill was not emitted exactly when the pacing rule says it is due")]
    fn a_probe_kill_is_emitted_exactly_when_the_pacing_rule_says_it_is_due(
        steps in proptest::collection::vec((0_u64..400_000, any::<bool>()), 2..40),
        restarts in proptest::collection::vec(any::<bool>(), 40),
    ) {
        let mut view = ServiceLifecycleView::default();
        let mut model = Model::default();
        let mut run_seq = 1_u64;
        for (step, (offset_ms, newer)) in steps.iter().copied().enumerate() {
            if newer {
                run_seq += 1;
            }
            let now_ms = 10_000 + offset_ms;
            let actual = liveness_crossed("svc-0", run_seq);
            let (actions, next) = evaluate(&actual, &view, now_ms);
            let emitted = kill_of(&actions, "svc-0", StoppedBy::LivenessProbe);
            let due = model.due(now_ms);
            prop_assert!(
                emitted == due,
                "a probe kill was not emitted exactly when the pacing rule says it is due ({}): at step {step}, t={now_ms} ms, run {run_seq} (entry {:?}): emitted {emitted}, due {due}",
                if emitted { RE_EMITTED_INSIDE_WINDOW } else { HELD_PAST_DEADLINE },
                model.entry
            );
            if due {
                model.emitted(now_ms);
            }
            view = if restarts[step] { through_restart(&next) } else { next };
        }
    }
}

/// The first emission is immediate for each cause. GUARD: holds at HEAD.
/// Given an allocation whose liveness verdict is crossed, and another whose startup verdict is crossed
/// When each is evaluated with no entry
/// Then each emits its own kill at once, carrying its own probe claim.
#[test]
fn the_first_emission_of_each_cause_is_immediate() {
    let (live, _) =
        evaluate(&liveness_crossed("svc-0", 1), &ServiceLifecycleView::default(), 10_000);
    assert!(
        kill_of(&live, "svc-0", StoppedBy::LivenessProbe),
        "the liveness kill is immediate: {live:?}"
    );

    let (startup, _) =
        evaluate(&startup_crossed("svc-0", 1), &ServiceLifecycleView::default(), 61_000);
    assert!(
        kill_of(&startup, "svc-0", StoppedBy::StartupProbe),
        "the startup kill is immediate: {startup:?}"
    );
}

/// A held-back tick is re-evaluated when the deadline falls due.
/// Given a liveness kill emitted at t=10 s whose kill is held back at t=10.5 s
/// Then `next_evaluation_at` names t=11 s, the deadline, so the tick is neither stranded nor spun.
#[test]
#[should_panic(expected = "a held-back kill is not re-evaluated at its deadline")]
fn a_held_back_kill_is_re_evaluated_at_the_deadline() {
    let actual = liveness_crossed("svc-0", 1);
    let (first, view) = evaluate(&actual, &ServiceLifecycleView::default(), 10_000);
    assert!(kill_of(&first, "svc-0", StoppedBy::LivenessProbe), "the first emission is immediate");

    let (held, next) = evaluate(&actual, &view, 10_500);

    assert!(
        !kill_of(&held, "svc-0", StoppedBy::LivenessProbe),
        "{RE_EMITTED_INSIDE_WINDOW}: at 0.5 s of a 1 s window, got {held:?}"
    );
    let deadline = ServiceLifecycleReconciler::new().next_evaluation_at(
        &ServiceLifecycleState::default(),
        &actual,
        &next,
        &tick_at_ms(10_500),
    );
    assert_eq!(
        deadline,
        Some(millis(11_000)),
        "a held-back kill is not re-evaluated at its deadline"
    );
}

/// A recovery, a committed `Stable` or a terminal row ends the need, and the entry with it.
/// Given a liveness kill emitted at t=10 s and held inside its window at t=10.1 s
/// When the probe recovers (a `Pass` row) at t=10.2 s, and the verdict is crossed again by a newer
/// row at t=10.3 s
/// Then the recovery plans nothing, and the renewed verdict is a first emission, immediate.
#[test]
#[should_panic(
    expected = "a probe kill was re-emitted inside its backoff window: a newer row at 0.1 s"
)]
fn an_entry_is_dropped_when_the_verdict_recovers() {
    let crossed = liveness_crossed("svc-0", 1);
    let (first, view) = evaluate(&crossed, &ServiceLifecycleView::default(), 10_000);
    assert!(kill_of(&first, "svc-0", StoppedBy::LivenessProbe), "the first emission is immediate");

    // A newer probe row still failing arrives inside the window: it does not reopen the decision.
    let (held, view) = evaluate(&liveness_crossed("svc-0", 2), &view, 10_100);
    assert!(
        !kill_of(&held, "svc-0", StoppedBy::LivenessProbe),
        "{RE_EMITTED_INSIDE_WINDOW}: a newer row at 0.1 s of a 1 s window, got {held:?}"
    );

    let mut recovered_fact = fact("svc-0");
    put_row(&mut recovered_fact, ProbeRole::Liveness, ProbeStatus::Pass, 3, 1);
    let (recovered, view) = evaluate(&state_of(vec![recovered_fact]), &view, 10_200);
    assert!(!any_kill(&recovered, "svc-0"), "a recovered verdict owes no kill: {recovered:?}");

    let (renewed, _) = evaluate(&liveness_crossed("svc-0", 4), &view, 10_300);
    assert!(
        kill_of(&renewed, "svc-0", StoppedBy::LivenessProbe),
        "{HELD_PAST_DEADLINE}: a renewed verdict is a first emission, immediate after the entry was dropped"
    );
}

/// A terminal row owes no kill and holds no entry. GUARD: holds at HEAD.
#[test]
fn a_terminal_allocation_is_owed_no_probe_kill() {
    let mut terminal = fact("svc-0");
    put_row(&mut terminal, ProbeRole::Liveness, fail(), 1, FAILURE_THRESHOLD);
    terminal.phase = ServiceAllocPhase::NotRunning(
        overdrive_reconcilers::service_lifecycle::NotRunningState::new(
            overdrive_core::traits::observation_store::AllocState::Terminated,
        )
        .expect("a terminal state is a not-running state"),
    );
    let (actions, _) =
        evaluate(&state_of(vec![terminal]), &ServiceLifecycleView::default(), 10_000);
    assert!(!any_kill(&actions, "svc-0"), "a terminal row is owed no kill: {actions:?}");
}

/// Another allocation's kill is not delayed by this allocation's backoff.
/// Given allocation 0 whose liveness kill was emitted at t=10 s, and allocation 1 whose verdict is
/// crossed at t=10.5 s
/// Then allocation 1's first emission is immediate and allocation 0's, inside its window, is held.
#[test]
#[should_panic(
    expected = "a probe kill was re-emitted inside its backoff window: allocation 0 is inside its window"
)]
fn an_unrelated_allocations_kill_is_not_delayed() {
    let (first, view) =
        evaluate(&liveness_crossed("svc-0", 1), &ServiceLifecycleView::default(), 10_000);
    assert!(kill_of(&first, "svc-0", StoppedBy::LivenessProbe), "the first emission is immediate");
    // A newer probe row of allocation 0 arrives too: it does not reopen allocation 0's decision.
    let mut zero = fact("svc-0");
    put_row(&mut zero, ProbeRole::Liveness, fail(), 2, FAILURE_THRESHOLD);
    let mut one = fact("svc-1");
    put_row(&mut one, ProbeRole::Liveness, fail(), 1, FAILURE_THRESHOLD);

    let (actions, _) = evaluate(&state_of(vec![zero, one]), &view, 10_500);

    assert!(
        kill_of(&actions, "svc-1", StoppedBy::LivenessProbe),
        "{HELD_PAST_DEADLINE}: allocation 1's first emission is immediate whatever allocation 0's backoff"
    );
    assert!(
        !kill_of(&actions, "svc-0", StoppedBy::LivenessProbe),
        "{RE_EMITTED_INSIDE_WINDOW}: allocation 0 is inside its window at 0.5 s, got {actions:?}"
    );
}

/// A held-back startup stop still excludes the allocation from the liveness walk, because the
/// decision is made on the planned set, never on the emitted set. GUARD: holds at HEAD.
/// Given an allocation whose startup and liveness verdicts are both crossed
/// When the startup stop is emitted at t=61 s and held back at t=61.5 s
/// Then no liveness kill goes out at either instant.
#[test]
fn a_held_back_startup_stop_still_excludes_the_allocation_from_liveness() {
    let mut f = fact("svc-0");
    put_row(&mut f, ProbeRole::Startup, fail(), 1, STARTUP_ATTEMPTS);
    put_row(&mut f, ProbeRole::Liveness, fail(), 1, FAILURE_THRESHOLD);
    let actual = state_of(vec![f]);

    let (first, view) = evaluate(&actual, &ServiceLifecycleView::default(), 61_000);
    assert!(
        kill_of(&first, "svc-0", StoppedBy::StartupProbe),
        "the startup stop is emitted: {first:?}"
    );
    assert!(
        !kill_of(&first, "svc-0", StoppedBy::LivenessProbe),
        "and excludes liveness: {first:?}"
    );

    let (held, _) = evaluate(&actual, &view, 61_500);
    assert!(
        !kill_of(&held, "svc-0", StoppedBy::LivenessProbe),
        "a held-back startup stop does not let the liveness kill through: {held:?}"
    );
}

/// A View persisted with the run-sequence markers, or without the pacing field, decodes and behaves
/// as one with no entry: the first emission is immediate. GUARD: holds at HEAD (the marker is below
/// the row's run sequence).
#[test]
fn a_persisted_view_with_or_without_the_markers_decodes_and_the_first_kill_is_immediate() {
    #[derive(serde::Serialize)]
    struct PersistedWithMarkers {
        observed: std::collections::BTreeSet<AllocationId>,
        terminal_announced: std::collections::BTreeSet<AllocationId>,
        liveness_last_acted_run: BTreeMap<(AllocationId, ProbeIdx), ProbeRunSeq>,
        startup_last_acted_run: BTreeMap<(AllocationId, ProbeIdx), ProbeRunSeq>,
    }
    #[derive(serde::Serialize)]
    struct PersistedWithoutPacing {
        observed: std::collections::BTreeSet<AllocationId>,
        terminal_announced: std::collections::BTreeSet<AllocationId>,
    }
    let with_markers = PersistedWithMarkers {
        observed: std::collections::BTreeSet::new(),
        terminal_announced: std::collections::BTreeSet::new(),
        liveness_last_acted_run: BTreeMap::from([(
            (aid("svc-0"), ProbeIdx::new(0)),
            ProbeRunSeq::new(1).expect("non-zero"),
        )]),
        startup_last_acted_run: BTreeMap::from([(
            (aid("svc-0"), ProbeIdx::new(0)),
            ProbeRunSeq::new(1).expect("non-zero"),
        )]),
    };
    let without = PersistedWithoutPacing {
        observed: std::collections::BTreeSet::new(),
        terminal_announced: std::collections::BTreeSet::new(),
    };
    for bytes in [cbor(&with_markers), cbor(&without)] {
        let view: ServiceLifecycleView =
            ciborium::from_reader(bytes.as_slice()).expect("a persisted View decodes");
        let (actions, _) = evaluate(&liveness_crossed("svc-0", 5), &view, 10_000);
        assert!(
            kill_of(&actions, "svc-0", StoppedBy::LivenessProbe),
            "a decoded View holds no entry: the first kill is immediate: {actions:?}"
        );
    }
}

fn cbor<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::into_writer(value, &mut bytes).expect("CBOR encode");
    bytes
}

/// Two reconcilers plan a stop for one `Running` allocation: each is paced by its own View, neither
/// reads the other's, and the restart budget is not drawn on.
/// Given a `Running` allocation whose liveness verdict is crossed and whose workload is also stopped
/// by the operator, both stops failing
/// When both reconcilers are evaluated at t=10 s, 10.5 s and 11 s
/// Then each emits at t=10 s and t=11 s on its own schedule and neither at t=10.5 s, and
/// `WorkloadLifecycle`'s restart counts and failure instants stay as they were.
#[test]
#[should_panic(expected = "(instant, service emitted, workload emitted)")]
fn two_reconcilers_pace_their_own_stop_of_one_allocation_independently() {
    // One allocation: the id the workload's own row carries is the id the probe rows name.
    let shared = opaque(1);
    let service_actual = liveness_crossed(shared.as_str(), 1);
    let workload_desired = {
        let mut desired = state(&[], false, 0);
        desired.desired_to_stop = true;
        desired
    };
    let workload_actual = state(
        &[Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: false }],
        false,
        0,
    );
    let workload_id = shared.clone();
    let mut service_view = ServiceLifecycleView::default();
    let mut workload_view = WorkloadLifecycleView::default();
    let untouched = WorkloadLifecycleView::default();
    let mut emitted = Vec::new();

    for ms in [10_000_u64, 10_500, 11_000] {
        let (service_actions, next_service) = evaluate(&service_actual, &service_view, ms);
        let (workload_actions, next_workload) = WorkloadLifecycle::canonical().reconcile(
            &workload_desired,
            &workload_actual,
            &workload_view,
            &tick_at_ms(ms),
        );
        let service_emitted = kill_of(&service_actions, shared.as_str(), StoppedBy::LivenessProbe);
        let workload_emitted = workload_actions.iter().any(
            |a| matches!(a, Action::StopAllocation { alloc_id, .. } if *alloc_id == workload_id),
        );
        emitted.push((ms, service_emitted, workload_emitted));
        assert_eq!(next_workload.restart_counts, untouched.restart_counts, "no restart is charged");
        assert_eq!(
            next_workload.last_failure_seen_at, untouched.last_failure_seen_at,
            "no failure is stamped"
        );
        service_view = next_service;
        workload_view = next_workload;
    }

    assert_eq!(
        emitted,
        [(10_000, true, true), (10_500, false, false), (11_000, true, true)],
        "{RE_EMITTED_INSIDE_WINDOW} or {HELD_PAST_DEADLINE}: (instant, service emitted, workload emitted)"
    );
}
