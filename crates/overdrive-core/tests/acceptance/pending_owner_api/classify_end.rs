//! `classify_end`, the one join of an observed end and the standing stop intent (feature
//! `restart-history-across-replacement`, D15; ADR-0441; feature-delta section 3.4c, Gate G-5):
//! totality, the no-intent equality with the HEAD classification, the explained stop reproducing the
//! stopper's row, a crash during a stop staying a crash with the intent alongside, a `Recorded`
//! intent ignored, the platform's kill, the lost execution, and the output carrying the input intent
//! and the event's kind.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs the in-place layout change of `ExitEvent`
//! (`report`, `host_stop`, `oom: OomObservation`), `ObservedEnd`, `EndClass { state, reason, detail,
//! terminal, stderr_tail, stop_intent, observed_exit }`, `TransitionReason::ExecutionLost` and the
//! function `classify_end(ObservedEnd, Option<&StopIntentFact>) -> EndClass`. The delta pins the
//! inputs, the output fields and the totality; it pins no module: this body reads the items as
//! members of `overdrive_core::traits::exit_report` beside `explains`. The activating step moves
//! this file up one directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: pure-function (proptest). Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use overdrive_core::UnixInstant;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::{ExitEvent, ExitKind, OomFacts};
use overdrive_core::traits::exit_report::{
    EndClass, ExitReport, HostStop, ObservedEnd, OomObservation, OomReadFailure, ShutdownMark,
    StopDelivery, classify_end, explains,
};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, IntentState, StopDecider, StopIntentFact,
};
use overdrive_core::transition_reason::{
    FailureReason, StopReason, StoppedBy, TerminalCondition, TransitionReason,
};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn alloc() -> AllocationId {
    AllocationId::new("alloc-a").expect("alloc")
}

fn attempted() -> HostStop {
    HostStop { shutdown: ShutdownMark::Attempted, terminate_sent: true }
}

fn event(
    report: ExitReport,
    host_stop: HostStop,
    kind: ExitKind,
    oom: OomObservation,
) -> ExitEvent {
    ExitEvent {
        alloc: alloc(),
        kind,
        stderr_tail: Some("last words".to_owned()),
        report,
        host_stop,
        oom,
    }
}

fn intent(end: IntendedEnd, state: IntentState) -> StopIntentFact {
    StopIntentFact {
        allocation: alloc(),
        recorded_at: UnixInstant::from_unix_duration(std::time::Duration::from_secs(1_000)),
        end,
        state,
    }
}

/// The decider class of the destroyer that gives each stopper's claim (feature-delta section 3.4d,
/// destroyers table). The join reads no decider; the fixture still carries a consistent one.
const fn decider_of(by: StoppedBy) -> StopDecider {
    match by {
        StoppedBy::Operator => StopDecider::Operator,
        StoppedBy::PlatformReclaimed => StopDecider::PlatformReclaimed,
        StoppedBy::LivenessProbe => StopDecider::LivenessProbe,
        StoppedBy::StartupProbe => StopDecider::StartupProbe,
        _ => StopDecider::System,
    }
}

fn stopped(by: StoppedBy) -> IntendedEnd {
    IntendedEnd::Stopped {
        reason: StopReason::Stopped { by },
        terminal: Some(TerminalCondition::Stopped { by }),
        decider: decider_of(by),
    }
}

fn by() -> impl Strategy<Value = StoppedBy> {
    prop_oneof![
        Just(StoppedBy::Operator),
        Just(StoppedBy::Reconciler),
        Just(StoppedBy::SystemGc),
        Just(StoppedBy::LivenessProbe),
        Just(StoppedBy::StartupProbe),
    ]
}

fn kind() -> impl Strategy<Value = ExitKind> {
    prop_oneof![
        Just(ExitKind::CleanExit),
        (1i32..=255).prop_map(|n| ExitKind::Crashed { exit_code: Some(n), signal: None }),
        (1i32..=64).prop_map(|s| ExitKind::Crashed { exit_code: None, signal: Some(s) }),
    ]
}

fn oom() -> impl Strategy<Value = OomObservation> {
    prop_oneof![
        Just(OomObservation::NotRead),
        Just(OomObservation::Clear),
        Just(OomObservation::Killed(OomFacts { limit_bytes: 1 << 30, oom_kill_count: 2 })),
        Just(OomObservation::Unreadable { failure: OomReadFailure::Denied }),
    ]
}

fn report() -> impl Strategy<Value = ExitReport> {
    prop_oneof![
        Just(ExitReport::VmmOnly),
        prop::sample::select(vec![
            StopDelivery::NotDelivered,
            StopDelivery::TermDelivered,
            StopDelivery::KillDelivered
        ])
        .prop_map(|stop| ExitReport::GuestReported { stop }),
    ]
}

fn host() -> impl Strategy<Value = HostStop> {
    (
        prop::sample::select(vec![
            ShutdownMark::NotAttempted,
            ShutdownMark::Attempted,
            ShutdownMark::Failed,
        ]),
        any::<bool>(),
    )
        .prop_map(|(shutdown, terminate_sent)| HostStop { shutdown, terminate_sent })
}

fn standing() -> impl Strategy<Value = Option<StopIntentFact>> {
    prop_oneof![
        Just(None),
        (by(), prop::sample::select(vec![IntentState::Recorded, IntentState::Committed]))
            .prop_map(|(by, state)| Some(intent(stopped(by), state))),
        Just(Some(intent(
            IntendedEnd::Failed {
                reason: FailureReason::LaunchDispositionLost,
                detail: Some("stage".to_owned()),
                decider: FailureDecider::LaunchEnded,
            },
            IntentState::Committed
        ))),
    ]
}

/// The HEAD classification of an exit with no intent (`exit_observer::classify` with the flag off).
fn head_class(kind: &ExitKind, oom: OomObservation) -> (AllocState, TransitionReason) {
    match kind {
        ExitKind::CleanExit => {
            (AllocState::Terminated, TransitionReason::Stopped { by: StoppedBy::Process })
        }
        ExitKind::Crashed { .. } if matches!(oom, OomObservation::Killed(_)) => {
            let OomObservation::Killed(facts) = oom else { unreachable!("guarded") };
            (
                AllocState::Failed,
                TransitionReason::VmOutOfMemory {
                    limit_bytes: facts.limit_bytes,
                    oom_kill_count: facts.oom_kill_count,
                },
            )
        }
        ExitKind::Crashed { exit_code, signal } => (
            AllocState::Failed,
            TransitionReason::WorkloadCrashedImmediately {
                exit_code: *exit_code,
                signal: signal.map(|s| u8::try_from(s).expect("1..=64")),
                stderr_tail: None,
            },
        ),
    }
}

proptest! {
    #![proptest_config(config())]

    /// Totality, and the output carries the input: its `stop_intent` equals the intent given and
    /// its `observed_exit` equals the event's `kind`, for every `Exited` end.
    #[test]
    fn an_exited_end_carries_the_standing_intent_and_the_events_kind(
        report in report(), host in host(), kind in kind(), oom in oom(), standing in standing()
    ) {
        let ev = event(report, host, kind.clone(), oom);
        let class: EndClass = classify_end(ObservedEnd::Exited(ev), standing.as_ref());
        prop_assert_eq!(class.stop_intent, standing);
        prop_assert_eq!(class.observed_exit, Some(kind));
    }

    /// With no intent the output equals the HEAD classification of the same facts.
    #[test]
    fn with_no_intent_the_end_is_the_exits_own_classification(
        report in report(), host in host(), kind in kind(), oom in oom()
    ) {
        let (state, reason) = head_class(&kind, oom);
        let class = classify_end(ObservedEnd::Exited(event(report, host, kind, oom)), None);
        prop_assert_eq!(class.state, state);
        prop_assert_eq!(class.reason, reason);
        prop_assert_eq!(class.terminal, None);
        prop_assert!(class.stop_intent.is_none());
    }

    /// An explained stop under a `Committed` intent reproduces the stopper's row exactly; a
    /// non-explained exit is the exit's own end and never carries the intent's claim.
    #[test]
    fn an_exit_is_the_stops_own_end_only_when_explained_and_committed(
        report in report(), host in host(), kind in kind(), oom in oom(), by in by()
    ) {
        let standing = intent(stopped(by), IntentState::Committed);
        let ev = event(report, host, kind.clone(), oom);
        let explained = explains(&ev);
        let class = classify_end(ObservedEnd::Exited(ev), Some(&standing));
        if explained {
            prop_assert_eq!(class.state, AllocState::Terminated);
            prop_assert_eq!(class.reason, TransitionReason::Stopped { by });
            prop_assert_eq!(class.terminal, Some(TerminalCondition::Stopped { by }));
        } else {
            let (state, reason) = head_class(&kind, oom);
            prop_assert_eq!(class.state, state);
            prop_assert_eq!(class.reason, reason);
            prop_assert_eq!(class.terminal, None, "a crash carries no stop claim");
        }
        prop_assert_eq!(class.stop_intent, Some(standing));
    }

    /// A `Recorded` intent is not a stop that reached the workload: the end is the exit's own, as
    /// with no intent, whatever the report says.
    #[test]
    fn a_recorded_intent_does_not_explain_an_exit(
        report in report(), host in host(), kind in kind(), oom in oom()
    ) {
        let standing = intent(stopped(StoppedBy::LivenessProbe), IntentState::Recorded);
        let ev = event(report, host, kind.clone(), oom);
        let class = classify_end(ObservedEnd::Exited(ev), Some(&standing));
        let (state, reason) = head_class(&kind, oom);
        prop_assert_eq!(class.state, state);
        prop_assert_eq!(class.reason, reason);
        prop_assert_eq!(class.terminal, None);
    }

    /// A failed intended end, explained, is the row `Failed` with the intent's reason and detail.
    #[test]
    fn an_explained_exit_under_a_failed_intent_is_that_failure(kind in prop_oneof![Just(ExitKind::CleanExit)]) {
        let end = IntendedEnd::Failed {
            reason: FailureReason::LaunchDispositionLost,
            detail: Some("site".to_owned()),
            decider: FailureDecider::LaunchEnded,
        };
        let standing = intent(end, IntentState::Committed);
        let ev = event(
            ExitReport::GuestReported { stop: StopDelivery::TermDelivered },
            attempted(),
            kind,
            OomObservation::NotRead,
        );
        let class = classify_end(ObservedEnd::Exited(ev), Some(&standing));
        prop_assert_eq!(class.state, AllocState::Failed);
        prop_assert_eq!(class.reason, TransitionReason::LaunchDispositionLost);
        prop_assert_eq!(class.detail, Some("site".to_owned()));
    }

    /// The platform's own confirmed kill is the intent's end as for an explained stop, with no
    /// observed exit; a lost execution is `Failed` / `ExecutionLost` with no claim, the intent
    /// alongside when one stands.
    #[test]
    fn the_platforms_kill_and_a_lost_execution_end_as_the_table_says(by in by(), stands in any::<bool>()) {
        let standing = intent(stopped(StoppedBy::PlatformReclaimed), IntentState::Committed);
        let killed = classify_end(ObservedEnd::KilledByPlatform, Some(&standing));
        prop_assert_eq!(killed.state, AllocState::Terminated);
        prop_assert_eq!(killed.reason, TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed });
        prop_assert_eq!(killed.observed_exit, None);

        let other = intent(stopped(by), IntentState::Committed);
        let given = stands.then_some(&other);
        let lost = classify_end(ObservedEnd::Lost, given);
        prop_assert_eq!(lost.state, AllocState::Failed);
        prop_assert_eq!(lost.reason, TransitionReason::ExecutionLost);
        prop_assert_eq!(lost.terminal, None);
        prop_assert_eq!(lost.observed_exit, None);
        prop_assert_eq!(lost.stop_intent.as_ref(), given);
    }
}

/// Applying `classify_end` twice over an already-capped intent changes nothing (idempotent over the
/// capped strings): the join copies the intent's texts and adds none.
#[test]
fn the_join_is_idempotent_over_capped_strings() {
    let long = "x".repeat(10_000);
    let end = IntendedEnd::Failed {
        reason: FailureReason::LaunchDispositionLost,
        detail: Some(long),
        decider: FailureDecider::LaunchEnded,
    };
    let standing = intent(end, IntentState::Committed);
    let ev = |s| {
        event(
            ExitReport::GuestReported { stop: StopDelivery::TermDelivered },
            attempted(),
            ExitKind::CleanExit,
            s,
        )
    };
    let once = classify_end(ObservedEnd::Exited(ev(OomObservation::NotRead)), Some(&standing));
    let again =
        classify_end(ObservedEnd::Exited(ev(OomObservation::NotRead)), once.stop_intent.as_ref());
    assert_eq!(once.stop_intent, again.stop_intent);
    assert_eq!(once.detail, again.detail);
}
