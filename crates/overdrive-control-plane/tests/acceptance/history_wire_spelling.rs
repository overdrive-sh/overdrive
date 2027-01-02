//! The wire spellings of the history bodies (feature `restart-history-across-replacement`;
//! feature-delta section 3.7.4): `PlacementRefusalCause`, `ExitKindBody` and `StopCauseBody`, and the
//! projection of the stop cause from the intent's decider alone.
//!
//! CONTRACT_SHAPE: pure-function. The spellings are a wire contract, so each is pinned as the exact
//! JSON text the delta gives (and as a round trip); the projection is pinned over every decider and
//! over generated reason, claim and detail values to show that it reads the decider and nothing else.
//! Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use overdrive_control_plane::api::{ExitKindBody, StopCauseBody};
use overdrive_core::termination_history::PlacementRefusalCause;
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::stop_intent::{FailureDecider, IntendedEnd, StopDecider};
use overdrive_core::transition_reason::FailureReason;
use overdrive_testing::placement;
use proptest::prelude::*;

placement!(host_pure);

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("serialises")
}

/// Given the placement-refusal cause, the only one a production node produces
/// Then its JSON is `{"kind":"admission_cap_reached","data":{...}}`, and it round trips.
#[test]
fn a_placement_refusal_cause_is_spelled_kind_and_data() {
    let cap = PlacementRefusalCause::AdmissionCapReached { held: 3, retiring: 1, cap: 4 };
    assert_eq!(
        json(&cap),
        r#"{"kind":"admission_cap_reached","data":{"held":3,"retiring":1,"cap":4}}"#
    );
    let back: PlacementRefusalCause = serde_json::from_str(&json(&cap)).expect("decodes");
    assert_eq!(back, cap);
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

/// Given an end of each decider class
/// Then the stop cause is the word of that decider, one to one: the replacement stop and the
/// operator's stop carry the same claim, so only their decider separates them.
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
        let end = IntendedEnd::Stopped { decider };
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
    /// Given any failure decider and any reason and detail, the word depends on the decider alone:
    /// varying the other fields never changes it, and the two failure deciders have two words.
    #[test]
    #[should_panic(expected = "the stop cause read something besides the decider")]
    fn the_stop_cause_of_a_failure_reads_the_decider_and_nothing_else(
        fail_closed in any::<bool>(), detail in proptest::option::of("[a-z ]{0,16}"), lost in any::<bool>(),
    ) {
        let decider = if fail_closed { FailureDecider::FailClosed } else { FailureDecider::LaunchEnded };
        let word = if fail_closed { StopCauseBody::FailClosed } else { StopCauseBody::LaunchEnded };
        let reason = if lost {
            FailureReason::LaunchDispositionLost
        } else {
            FailureReason::DriverInternalError { detail: "x".to_owned() }
        };
        let end = IntendedEnd::Failed { reason, detail, decider };
        prop_assert_eq!(
            StopCauseBody::from(&end),
            word,
            "the stop cause read something besides the decider"
        );
    }
}
