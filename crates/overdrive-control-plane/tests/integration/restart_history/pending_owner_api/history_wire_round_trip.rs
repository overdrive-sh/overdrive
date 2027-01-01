//! The wire bodies of the termination history survive a JSON round trip, carry the fields the delta
//! pins and omit the two optional facts when absent (feature-delta section 3.3, ADR-0441 item 6).
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `restart_history/mod.rs`: it names the
//! bodies `overdrive_control_plane::api::{TerminationHistoryBody, TerminationRecordBody,
//! PlacementRefusalBody, StopIntentBody, StopCauseBody, ExitKindBody}` (section 3.3 pins the names,
//! fields and the `serde(default, skip_serializing_if = "Option::is_none")` of the two optional
//! facts; the module `api` is the file the section names). The serde tagging of `ExitKindBody` is
//! not pinned, so the body never asserts its JSON spelling: it round trips the typed value. The
//! activating step moves this file up one directory, adds its `mod` line and runs it RED first.
//! Placement: `host_pure`.
//!
//! CONTRACT_SHAPE: pure-function.

use overdrive_control_plane::api::{
    AllocStatusResponse, ExitKindBody, StopCauseBody, StopIntentBody, TerminationHistoryBody,
};
use overdrive_testing::overdrive_test;
use serde_json::{Value, json};

const RECORD: &str = r#"{
    "alloc_id": "alloc-payments-3",
    "state": "terminated",
    "reason": {"stopped": {"by": "operator"}},
    "detail": "stopped",
    "stderr_tail": "bye",
    "text_truncated": false,
    "started_at": "1700000000.000000000",
    "ended_at": "1700000005.000000000"
}"#;

/// Given a record body with neither `stop_intent` nor `observed_exit`
/// When it is encoded
/// Then neither key is present, and a body that names both decodes to the same facts after a round
/// trip.
#[overdrive_test(host_pure)]
#[test]
fn the_two_optional_facts_are_omitted_when_absent_and_round_trip_when_present() {
    let record: Value = serde_json::from_str(RECORD).expect("the record fixture is JSON");
    let absent: overdrive_control_plane::api::TerminationRecordBody =
        serde_json::from_value(record.clone()).expect("the record decodes");
    let encoded = serde_json::to_value(&absent).expect("the record encodes");
    assert!(encoded.get("stop_intent").is_none() && encoded.get("observed_exit").is_none());

    let mut present = absent;
    present.stop_intent = Some(StopIntentBody {
        by: StopCauseBody::Operator,
        requested_at: serde_json::from_value(json!("1700000004.000000000")).expect("an instant"),
    });
    present.observed_exit = Some(ExitKindBody::Crashed { exit_code: Some(3), signal: None });
    let round_tripped: overdrive_control_plane::api::TerminationRecordBody =
        serde_json::from_value(serde_json::to_value(&present).expect("encodes")).expect("decodes");
    assert_eq!(round_tripped, present, "the two facts survive the round trip");
}

/// Given a response that names no history
/// When it decodes
/// Then the history is empty and the refusal count is zero (serde default, always present).
#[overdrive_test(host_pure)]
#[test]
fn a_response_without_the_history_blocks_decodes_with_zero_counts() {
    let response: AllocStatusResponse =
        serde_json::from_value(json!({ "rows": [] })).expect("the response decodes");
    let history: &TerminationHistoryBody = &response.terminations;
    assert_eq!(history.count, 0);
    assert_eq!(history.restarts, None);
    assert!(history.retained.is_empty());
    assert_eq!(response.placement_refusals.count, 0);
    assert!(response.placement_refusals.last.is_none());
}
