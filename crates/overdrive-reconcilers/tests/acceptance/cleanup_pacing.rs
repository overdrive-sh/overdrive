//! The re-emission of an owed stop of `WorkloadLifecycle` is paced by View retry memory
//! (restart-history-across-replacement D8, ADR-0433; feature-delta section 3.4a "Cleanup re-emission
//! pacing"; Gate G-3).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)` and `next_evaluation_at`, the pure surface (no hydration, no store); the View
//! is threaded from one evaluation to the next, and through the runtime's CBOR write-through where a
//! case names a control-plane restart. Oracle: the `Action`s emitted at each instant, against an
//! independent restatement of the emission rule (first emission immediate; same cause held back while
//! `last_attempt_at <= now < last_attempt_at + backoff(attempts)`; a deadline that has passed or a
//! `last_attempt_at` later than `now` emits; a different cause emits immediately; an entry is dropped
//! when the action is no longer planned) over the teardown schedule 1, 2, 5, 10, 30, 60 s with the
//! last held. Tier 1, default lane, layer 1: proptest where the input space is unbounded.
//!
//! Every test names no new API: the View field (`cleanup_emissions`) is observed only through what it
//! decides, the emission of the stop. The cases that name the field, the entry type or
//! `Action::EndLaunch` are in `pending_owner_api/outstanding_launch_planner.rs`.
//!
//! STATUS at HEAD. The pacing tests are RED: every evaluation re-emits an owed stop (the runtime
//! requeues `Immediate` after any evaluation that emitted a non-`Noop` action), so a stop is
//! re-emitted inside its backoff window. The cases that hold at HEAD and must keep holding are GUARDs.
//!
//! Not covered here, with the reason: the `Deleting` teardown stop (`Deletion` has private fields, so
//! no test outside this crate can build a deleting state: its pacing case is the in-module unit case
//! beside `plan_teardown` in `overdrive-reconcilers/src/workload_lifecycle.rs`, and the composed
//! deletion cases of `overdrive-control-plane` cover it through the node); the completion of a
//! committed standing intent (its planner input is `StopIntentFact` state,
//! `pending_owner_api/stop_intent_owed_completion.rs`). The planner's pre-existing withdrawn branch
//! (`desired.job` absent) is not produced in production (R39) and owes no case here.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::time::{Duration, Instant};

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{Class, Generated, opaque, state};

/// The wording a pacing failure names: a stop that went out inside its backoff window.
const RE_EMITTED_INSIDE_WINDOW: &str = "an owed stop was re-emitted inside its backoff window";
/// The converse: a stop held back past the deadline the schedule gives it.
const HELD_PAST_DEADLINE: &str = "an owed stop was held back past its retry deadline";

/// The phase of the workload the stop is owed in: the operator's stop (`desired_to_stop`, job
/// present), the one a production path reaches through `WorkloadLifecycle` alone (the `Deleting`
/// teardown is in-module; the replacement stop is a `Running` row of an older generation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Stop intent: the operator's stop.
    Stopped,
}

const fn millis(ms: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_millis(ms))
}

fn tick_at_ms(ms: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: millis(ms),
        tick: ms,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

const fn running(ordinal: u32) -> Generated {
    Generated { ordinal, class: Class::Running, leased: false, kind_job: true }
}

/// The world in `phase` over the `Running` rows of `ordinals`: the intent (`desired`) and the
/// observation (`actual`), the two halves the planner reads.
fn world(
    ordinals: &[u32],
    phase: Option<Phase>,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let rows: Vec<Generated> = ordinals.iter().copied().map(running).collect();
    let mut desired = state(&[], true, 0);
    let actual = state(&rows, true, 0);
    match phase {
        Some(Phase::Stopped) => desired.desired_to_stop = true,
        None => {}
    }
    (desired, actual)
}

/// One evaluation: the planner's output and the next View.
fn evaluate(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    ms: u64,
) -> (Vec<Action>, WorkloadLifecycleView) {
    WorkloadLifecycle::canonical().reconcile(desired, actual, view, &tick_at_ms(ms))
}

/// The runtime persists the View as CBOR and reloads it after a control-plane restart.
fn through_restart(view: &WorkloadLifecycleView) -> WorkloadLifecycleView {
    let mut bytes = Vec::new();
    ciborium::into_writer(view, &mut bytes).expect("the View encodes");
    ciborium::from_reader(bytes.as_slice()).expect("the persisted View decodes")
}

fn stops_of(actions: &[Action]) -> Vec<(AllocationId, Option<TerminalCondition>)> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::StopAllocation { alloc_id, terminal, .. } => {
                Some((alloc_id.clone(), terminal.clone()))
            }
            _ => None,
        })
        .collect()
}

#[allow(
    clippy::option_option,
    reason = "the outer Option is 'was a stop emitted', the inner the claim it carries"
)]
fn stop_of(actions: &[Action], ordinal: u32) -> Option<Option<TerminalCondition>> {
    let wanted = opaque(ordinal);
    stops_of(actions).into_iter().find(|(id, _)| *id == wanted).map(|(_, terminal)| terminal)
}

fn mints(actions: &[Action]) -> bool {
    actions
        .iter()
        .any(|a| matches!(a, Action::StartAllocation { .. } | Action::RestartAllocation { .. }))
}

/// The teardown schedule, restated: the wait after `attempts` emissions (1, 2, 5, 10, 30, 60 s, the
/// last held; zero emissions read the first entry).
fn backoff_ms(attempts: u32) -> u64 {
    const SCHEDULE_S: [u64; 6] = [1, 2, 5, 10, 30, 60];
    let index = usize::try_from(attempts.saturating_sub(1)).expect("small");
    SCHEDULE_S[index.min(SCHEDULE_S.len() - 1)] * 1_000
}

/// The emission rule, restated from the delta (section 3.4a): what the entry says about `now_ms`.
#[derive(Debug, Clone, Copy, Default)]
struct Model {
    entry: Option<(u32, u64)>,
}

impl Model {
    /// Must a stop owed at `now_ms` go out?
    fn due(self, now_ms: u64) -> bool {
        match self.entry {
            None => true,
            // A wall clock that stepped backwards is past its deadline.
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

/// The exact emission instants of a persistently owed stop, evaluated every second for 240 s.
/// Given a `Running` allocation owed an operator stop whose cleanup never succeeds
/// When the planner is evaluated once a second, the View threaded (and reloaded as after a restart)
/// Then the stop goes out at t, t+1, t+3, t+8, t+18, t+48, t+108, t+168, t+228 and at no other second.
#[test]
#[should_panic(expected = "an owed stop was re-emitted inside its backoff window")]
fn a_persistently_owed_stop_is_emitted_on_the_teardown_schedule() {
    for restart_every_evaluation in [false, true] {
        let (desired, actual) = world(&[1], Some(Phase::Stopped));
        let mut view = WorkloadLifecycleView::default();
        let mut emitted_at = Vec::new();
        for second in 0..=240_u64 {
            let (actions, next) = evaluate(&desired, &actual, &view, second * 1_000);
            if let Some(terminal) = stop_of(&actions, 1) {
                assert_eq!(
                    terminal,
                    Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
                    "the stop carries its own claim"
                );
                emitted_at.push(second);
            }
            view = if restart_every_evaluation { through_restart(&next) } else { next };
        }
        assert_eq!(
            emitted_at,
            [0, 1, 3, 8, 18, 48, 108, 168, 228],
            "{RE_EMITTED_INSIDE_WINDOW} or {HELD_PAST_DEADLINE}: the emission instants of a \
             persistently owed stop (restart between evaluations: {restart_every_evaluation}) \
             must follow the teardown schedule"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Over any sequence of evaluation instants, including a wall clock that steps backwards, with the
    /// View threaded and reloaded through CBOR at a generated subset of the steps
    /// Then a stop owed to the allocation is emitted exactly when the emission rule says it is due.
    #[test]
    #[should_panic(expected = "an owed stop was re-emitted inside its backoff window at step 1")]
    fn an_owed_stop_is_emitted_exactly_when_the_pacing_rule_says_it_is_due(
        instants in proptest::collection::vec(0_u64..400_000, 2..40),
        restarts in proptest::collection::vec(any::<bool>(), 40),
    ) {
        let (desired, actual) = world(&[1], Some(Phase::Stopped));
        let mut view = WorkloadLifecycleView::default();
        let mut model = Model::default();
        for (step, now_ms) in instants.iter().copied().enumerate() {
            let (actions, next) = evaluate(&desired, &actual, &view, now_ms);
            let emitted = stop_of(&actions, 1).is_some();
            let due = model.due(now_ms);
            prop_assert!(
                emitted == due,
                "{} at step {step}, t={now_ms} ms (entry {:?}): emitted {emitted}, due {due}",
                if emitted { RE_EMITTED_INSIDE_WINDOW } else { HELD_PAST_DEADLINE },
                model.entry
            );
            if due {
                model.emitted(now_ms);
            }
            prop_assert!(!mints(&actions), "a stop evaluation mints nothing: {actions:?}");
            view = if restarts[step] { through_restart(&next) } else { next };
        }
    }
}

/// A held-back evaluation mints nothing and is re-evaluated when the deadline falls due.
/// Given a stop emitted at t=0 whose cleanup keeps failing
/// When the planner is evaluated at t=0.5 s, inside the window
/// Then no stop is emitted, nothing is minted, and `next_evaluation_at` names the deadline t=1 s
/// (the trait consults it when the tick emitted no non-`Noop` action), so the evaluation is neither
/// stranded nor spun.
#[test]
#[should_panic(
    expected = "an owed stop was re-emitted inside its backoff window: at 0.5 s of a 1 s window"
)]
fn a_held_back_tick_mints_nothing_and_is_re_evaluated_at_the_deadline() {
    let (desired, actual) = world(&[1], Some(Phase::Stopped));
    let (first, view) = evaluate(&desired, &actual, &WorkloadLifecycleView::default(), 0);
    assert!(stop_of(&first, 1).is_some(), "the first emission is immediate");

    let (held, next) = evaluate(&desired, &actual, &view, 500);

    assert!(
        stop_of(&held, 1).is_none(),
        "{RE_EMITTED_INSIDE_WINDOW}: at 0.5 s of a 1 s window, got {held:?}"
    );
    assert!(!mints(&held), "a held-back tick mints no successor: {held:?}");
    let deadline = WorkloadLifecycle::canonical().next_evaluation_at(
        &desired,
        &actual,
        &next,
        &tick_at_ms(500),
    );
    assert_eq!(
        deadline,
        Some(millis(1_000)),
        "a held-back stop is not re-evaluated at its deadline"
    );
}

/// Per-allocation keys: one allocation's backoff never delays another's cleanup.
/// Given allocation 1 owed a stop since t=0 and allocation 2 that becomes owed one at t=0.5 s
/// When the planner is evaluated at t=0.5 s
/// Then allocation 2's first emission is immediate, and allocation 1's, inside its window, is held.
#[test]
#[should_panic(
    expected = "an owed stop was re-emitted inside its backoff window: allocation 1 is inside its window"
)]
fn an_unrelated_allocations_cleanup_is_not_delayed() {
    let (desired, only_first) = world(&[1], Some(Phase::Stopped));
    let (_, both) = world(&[1, 2], Some(Phase::Stopped));
    let (first, view) = evaluate(&desired, &only_first, &WorkloadLifecycleView::default(), 0);
    assert!(stop_of(&first, 1).is_some(), "the first emission of allocation 1 is immediate");

    let (actions, _) = evaluate(&desired, &both, &view, 500);

    assert!(
        stop_of(&actions, 2).is_some(),
        "{HELD_PAST_DEADLINE}: allocation 2's first emission is immediate whatever allocation 1's backoff"
    );
    assert!(
        stop_of(&actions, 1).is_none(),
        "{RE_EMITTED_INSIDE_WINDOW}: allocation 1 is inside its window at 0.5 s, got {actions:?}"
    );
}

/// The entry is dropped when the stop is no longer planned, so a later need is not delayed.
/// Given a stop emitted at t=0
/// When the stop is held back at t=0.1 s, then withdrawn (the intent reverts, nothing is owed) at
/// t=0.2 s, then owed again at t=0.3 s
/// Then the held tick emits nothing, the withdrawn tick emits nothing, and the renewed stop is the
/// first emission of a new need: immediate, not delayed by the dropped entry.
#[test]
#[should_panic(
    expected = "an owed stop was re-emitted inside its backoff window: at 0.1 s of a 1 s window"
)]
fn an_entry_is_dropped_when_its_stop_is_no_longer_planned() {
    let (stopped, actual) = world(&[1], Some(Phase::Stopped));
    let (running_desired, _) = world(&[1], None);
    let (first, view) = evaluate(&stopped, &actual, &WorkloadLifecycleView::default(), 0);
    assert!(stop_of(&first, 1).is_some(), "the first emission is immediate");

    let (held, view) = evaluate(&stopped, &actual, &view, 100);
    assert!(
        stop_of(&held, 1).is_none(),
        "{RE_EMITTED_INSIDE_WINDOW}: at 0.1 s of a 1 s window, got {held:?}"
    );

    let (reverted, view) = evaluate(&running_desired, &actual, &view, 200);
    assert!(
        stop_of(&reverted, 1).is_none(),
        "a running workload with no stop owed emits nothing: {reverted:?}"
    );

    let (renewed, _) = evaluate(&stopped, &actual, &view, 300);
    assert!(
        stop_of(&renewed, 1).is_some(),
        "{HELD_PAST_DEADLINE}: a renewed need is a first emission, immediate after the entry was dropped"
    );
}

/// A different cause is a different action: its first emission is immediate.
/// Given an operator stop emitted at t=0 whose cleanup keeps failing
/// When the same cause is planned again at t=0.05 s, then the operator's stop is reverted and the
/// allocation is stopped by the replacement stop of a newer generation at t=0.1 s (a `Running` row
/// whose issued generation is older than the desired one: the R2 stop, which carries the operator's
/// claim), then the replacement stop again at t=0.15 s
/// Then the repeated operator stop is held, the replacement stop goes out at once, and the repeated
/// replacement stop is held (the backoff continues for the same cause). The entry's cause is
/// observed through the field in `pending_owner_api/outstanding_launch_planner.rs`; here only the
/// emission instants are.
#[test]
#[should_panic(
    expected = "an owed stop was re-emitted inside its backoff window: the same cause at 0.05 s"
)]
fn a_changed_cause_emits_immediately_and_the_same_cause_continues_the_backoff() {
    let (stopped, actual) = world(&[1], Some(Phase::Stopped));
    let mut replacing = state(&[], true, 1);
    replacing.desired_to_stop = false;
    let (first, view) = evaluate(&stopped, &actual, &WorkloadLifecycleView::default(), 0);
    assert_eq!(
        stop_of(&first, 1),
        Some(Some(TerminalCondition::Stopped { by: StoppedBy::Operator })),
        "the first emission is immediate, with the operator's claim"
    );

    let (same, view) = evaluate(&stopped, &actual, &view, 50);
    assert!(
        stop_of(&same, 1).is_none(),
        "{RE_EMITTED_INSIDE_WINDOW}: the same cause at 0.05 s of a 1 s window, got {same:?}"
    );

    let (changed, view) = evaluate(&replacing, &actual, &view, 100);
    assert_eq!(
        stop_of(&changed, 1),
        Some(Some(TerminalCondition::Stopped { by: StoppedBy::Operator })),
        "{HELD_PAST_DEADLINE}: a changed cause (operator to replacement) emits immediately"
    );

    let (again, _) = evaluate(&replacing, &actual, &view, 150);
    assert!(
        stop_of(&again, 1).is_none(),
        "{RE_EMITTED_INSIDE_WINDOW}: the replacement stop repeated at 0.05 s after its own emission, got {again:?}"
    );
}

/// The restart budget is not a pacing input: a held-back or re-emitted stop charges nothing.
/// Given a stop owed for twelve minutes of evaluations
/// Then the restart counts and the failure instants the View carries are exactly those it carried
/// before the first stop, at every step.
#[test]
fn a_paced_stop_never_draws_on_the_restart_budget() {
    let (desired, actual) = world(&[1], Some(Phase::Stopped));
    let start = WorkloadLifecycleView::default();
    let mut view = start.clone();
    for second in 0..720_u64 {
        let (_, next) = evaluate(&desired, &actual, &view, second * 1_000);
        assert_eq!(next.restart_counts, start.restart_counts, "no restart is charged");
        assert_eq!(next.last_failure_seen_at, start.last_failure_seen_at, "no failure is stamped");
        view = next;
    }
}

/// A `Running` allocation owed no stop emits nothing and the pacing adds no delay to a later one.
/// GUARD: holds at HEAD.
#[test]
fn a_running_allocation_with_no_stop_owed_emits_nothing() {
    let (desired, actual) = world(&[1], None);
    let mut view = WorkloadLifecycleView::default();
    for second in 0..5_u64 {
        let (actions, next) = evaluate(&desired, &actual, &view, second * 1_000);
        assert!(
            stop_of(&actions, 1).is_none(),
            "no stop is owed to a running allocation: {actions:?}"
        );
        view = next;
    }
}

/// A View persisted before the pacing field existed decodes, and the first emission is immediate.
/// GUARD: the blob below carries exactly the fields HEAD's View has; the pacing map is additive and
/// defaulted, so the decoded View behaves as one with no entry.
#[test]
fn a_view_blob_without_the_pacing_field_decodes_and_the_first_emission_is_immediate() {
    #[derive(serde::Serialize)]
    struct PersistedViewWithoutPacing {
        restart_counts: std::collections::BTreeMap<AllocationId, u32>,
        last_failure_seen_at: std::collections::BTreeMap<AllocationId, UnixInstant>,
    }
    let persisted = PersistedViewWithoutPacing {
        restart_counts: std::collections::BTreeMap::from([(opaque(9), 2)]),
        last_failure_seen_at: std::collections::BTreeMap::from([(opaque(9), millis(5_000))]),
    };
    let mut bytes = Vec::new();
    ciborium::into_writer(&persisted, &mut bytes).expect("the blob encodes");
    let view: WorkloadLifecycleView =
        ciborium::from_reader(bytes.as_slice()).expect("a View blob without the field decodes");
    assert_eq!(view.restart_counts.get(&opaque(9)), Some(&2), "the carried fields survive");

    let (desired, actual) = world(&[1], Some(Phase::Stopped));
    let (actions, _) = evaluate(&desired, &actual, &view, 10_000);

    assert!(
        stop_of(&actions, 1).is_some(),
        "a decoded View with no entry emits the first stop immediately: {actions:?}"
    );
}
