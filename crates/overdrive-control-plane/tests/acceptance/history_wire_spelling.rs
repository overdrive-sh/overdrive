//! The wire spellings of the history bodies (feature `restart-history-across-replacement`;
//! feature-delta section 3.7.4): `PlacementRefusalCause`, `ExitKindBody` and `StopCauseBody`, and the
//! projection of the stop cause from the intent's decider alone.
//!
//! CONTRACT_SHAPE: pure-function. The spellings are a wire contract, so each is pinned as the exact
//! JSON text the delta gives (and as a round trip); the projection is pinned over every decider and
//! over generated reason, claim and detail values to show that it reads the decider and nothing else.
//! Tier 1, layer 1, default lane. The spellings hold at HEAD with the scaffold types (GUARD); the
//! projection is RED: the scaffold answers `operator` for every end.

#![allow(clippy::doc_markdown)]

use overdrive_control_plane::api::{ExitKindBody, StopCauseBody};
use overdrive_core::termination_history::PlacementRefusalCause;
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::stop_intent::{FailureDecider, IntendedEnd, StopDecider};
use overdrive_core::transition_reason::{FailureReason, StopReason, StoppedBy, TerminalCondition};
use overdrive_testing::placement;
use proptest::prelude::*;

placement!(host_pure);

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("serialises")
}

/// Given each placement-refusal cause
/// Then its JSON is `{"kind":...}` with the `data` object only for the cap, and it round trips.
#[test]
fn a_placement_refusal_cause_is_spelled_kind_and_data() {
    let cap = PlacementRefusalCause::AdmissionCapReached { held: 3, retiring: 1, cap: 4 };
    assert_eq!(
        json(&cap),
        r#"{"kind":"admission_cap_reached","data":{"held":3,"retiring":1,"cap":4}}"#
    );
    assert_eq!(json(&PlacementRefusalCause::LeaseRetiring), r#"{"kind":"lease_retiring"}"#);
    assert_eq!(json(&PlacementRefusalCause::PoolExhausted), r#"{"kind":"pool_exhausted"}"#);
    for cause in [cap, PlacementRefusalCause::LeaseRetiring, PlacementRefusalCause::PoolExhausted] {
        let back: PlacementRefusalCause = serde_json::from_str(&json(&cause)).expect("decodes");
        assert_eq!(back, cause);
    }
}

/// Given a clean exit and crashes with a code, a signal, both absent and both present
/// Then the JSON tags `kind` and omits each absent field, and it round trips; a crash with neither
/// field decodes from `{"kind":"crashed"}`.
#[test]
fn an_exit_kind_body_is_spelled_with_a_kind_tag_and_omits_absent_fields() {
    assert_eq!(json(&ExitKindBody::CleanExit), r#"{"kind":"clean_exit"}"#);
    assert_eq!(
        json(&ExitKindBody::Crashed { exit_code: Some(1), signal: None }),
        r#"{"kind":"crashed","exit_code":1}"#
    );
    assert_eq!(
        json(&ExitKindBody::Crashed { exit_code: None, signal: Some(9) }),
        r#"{"kind":"crashed","signal":9}"#
    );
    assert_eq!(
        json(&ExitKindBody::Crashed { exit_code: None, signal: None }),
        r#"{"kind":"crashed"}"#
    );
    assert_eq!(
        json(&ExitKindBody::Crashed { exit_code: Some(2), signal: Some(15) }),
        r#"{"kind":"crashed","exit_code":2,"signal":15}"#
    );
    let bare: ExitKindBody = serde_json::from_str(r#"{"kind":"crashed"}"#).expect("decodes");
    assert_eq!(bare, ExitKindBody::Crashed { exit_code: None, signal: None });
}

proptest! {
    /// Given any exit kind, the body is its one-to-one image and round trips through JSON.
    #[test]
    fn an_exit_kind_converts_one_to_one_and_round_trips(
        clean in any::<bool>(), code in proptest::option::of(1i32..=255), signal in proptest::option::of(1i32..=64)
    ) {
        let kind = if clean { ExitKind::CleanExit } else { ExitKind::Crashed { exit_code: code, signal } };
        let body = ExitKindBody::from(kind.clone());
        match (&kind, &body) {
            (ExitKind::CleanExit, ExitKindBody::CleanExit) => {}
            (
                ExitKind::Crashed { exit_code, signal },
                ExitKindBody::Crashed { exit_code: body_code, signal: body_signal },
            ) => {
                prop_assert_eq!(exit_code, body_code);
                prop_assert_eq!(signal, body_signal);
            }
            other => prop_assert!(false, "the body is not the kind's image: {:?}", other),
        }
        let back: ExitKindBody = serde_json::from_str(&json(&body)).expect("decodes");
        prop_assert_eq!(back, body);
    }
}

/// Given the eight words
/// Then each is its snake_case name and round trips.
#[test]
fn a_stop_cause_body_has_eight_snake_case_words() {
    let words = [
        (StopCauseBody::Operator, "operator"),
        (StopCauseBody::System, "system"),
        (StopCauseBody::Replacement, "replacement"),
        (StopCauseBody::LivenessProbe, "liveness_probe"),
        (StopCauseBody::StartupProbe, "startup_probe"),
        (StopCauseBody::PlatformReclaimed, "platform_reclaimed"),
        (StopCauseBody::LaunchEnded, "launch_ended"),
        (StopCauseBody::FailClosed, "fail_closed"),
    ];
    for (body, word) in words {
        assert_eq!(json(&body), format!("\"{word}\""));
        let back: StopCauseBody = serde_json::from_str(&json(&body)).expect("decodes");
        assert_eq!(back, body);
    }
}

fn stopped(decider: StopDecider, by: StoppedBy, claims: bool) -> IntendedEnd {
    IntendedEnd::Stopped {
        reason: StopReason::Stopped { by },
        terminal: claims.then_some(TerminalCondition::Stopped { by }),
        decider,
    }
}

/// Given an end of each decider class
/// Then the stop cause is the word of that decider, one to one: the replacement stop and the
/// operator's stop carry the same claim and differ only by their decider.
#[test]
#[should_panic(expected = "StopCauseBody does not project the decider")]
fn the_stop_cause_is_the_word_of_the_decider_one_to_one() {
    let stops = [
        (StopDecider::Operator, StopCauseBody::Operator),
        (StopDecider::System, StopCauseBody::System),
        (StopDecider::Replacement, StopCauseBody::Replacement),
        (StopDecider::LivenessProbe, StopCauseBody::LivenessProbe),
        (StopDecider::StartupProbe, StopCauseBody::StartupProbe),
        (StopDecider::PlatformReclaimed, StopCauseBody::PlatformReclaimed),
        (StopDecider::LaunchEnded, StopCauseBody::LaunchEnded),
    ];
    for (decider, word) in stops {
        let end = stopped(decider, StoppedBy::Operator, true);
        assert_eq!(
            StopCauseBody::from(&end),
            word,
            "StopCauseBody does not project the decider {decider:?}"
        );
    }
    let failed = |decider| IntendedEnd::Failed {
        reason: FailureReason::LaunchDispositionLost,
        detail: None,
        decider,
    };
    assert_eq!(
        StopCauseBody::from(&failed(FailureDecider::LaunchEnded)),
        StopCauseBody::LaunchEnded,
        "StopCauseBody does not project the decider LaunchEnded of a failure"
    );
    assert_eq!(
        StopCauseBody::from(&failed(FailureDecider::FailClosed)),
        StopCauseBody::FailClosed,
        "StopCauseBody does not project the decider FailClosed"
    );
}

proptest! {
    /// Given any decider and any reason, claim and detail, the word depends on the decider alone:
    /// varying the other fields never changes it.
    #[test]
    #[should_panic(expected = "the stop cause does not separate two deciders")]
    fn the_stop_cause_reads_the_decider_and_nothing_else(
        pick in 0usize..7, by in prop_oneof![
            Just(StoppedBy::Operator), Just(StoppedBy::Reconciler), Just(StoppedBy::SystemGc),
            Just(StoppedBy::PlatformReclaimed), Just(StoppedBy::LivenessProbe), Just(StoppedBy::StartupProbe),
        ],
        claims in any::<bool>(),
    ) {
        let deciders = [
            StopDecider::Operator, StopDecider::System, StopDecider::Replacement,
            StopDecider::LivenessProbe, StopDecider::StartupProbe, StopDecider::PlatformReclaimed,
            StopDecider::LaunchEnded,
        ];
        let baseline = StopCauseBody::from(&stopped(deciders[pick], StoppedBy::Operator, true));
        let varied = StopCauseBody::from(&stopped(deciders[pick], by, claims));
        prop_assert_eq!(varied, baseline, "the stop cause read something besides the decider");
        let other = StopCauseBody::from(&stopped(deciders[(pick + 1) % 7], by, claims));
        prop_assert_ne!(other, varied, "the stop cause does not separate two deciders");
    }
}
