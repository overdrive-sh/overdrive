//! The typed cases of the termination-history render (feature-delta section 3.3, ADR-0441 item 6).
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `tests/acceptance.rs`. It needs
//! `overdrive_control_plane::api::{TerminationRecordBody, ExitKindBody}` (pinned by section 3.3: the
//! `observed_exit` field of the record body and the `Crashed { exit_code, signal }` variant), and
//! for the refusal line `PlacementRefusalCause` on the wire: section 3.3 names the type and not its
//! serde spelling, so the refusal case builds the block through the typed bodies
//! `PlacementRefusalBody` / `PlacementRefusalLastBody` (pinned fields `count`, `last`, `node_id`,
//! `cause`, `refused_at`). The activating step moves this file up one directory, adds its `mod`
//! line and runs it RED first. Placement: `host_pure` (the directory's `placement!`).
//!
//! CONTRACT_SHAPE: pure-function.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use std::time::Duration;

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::workload_describe;
use overdrive_control_plane::api::{
    AllocStatusResponse, ExitKindBody, PlacementRefusalBody, PlacementRefusalLastBody,
    StopCauseBody, StopIntentBody, TerminationHistoryBody, TerminationRecordBody,
};
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::NodeId;
use overdrive_core::termination_history::PlacementRefusalCause;
use overdrive_testing::placement;
use serde_json::json;

placement!(host_pure);

fn instant(seconds: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(seconds))
}

fn record() -> TerminationRecordBody {
    serde_json::from_value(json!({
        "alloc_id": "alloc-payments-3",
        "state": "terminated",
        "text_truncated": false,
        "ended_at": instant(1_700_000_100),
    }))
    .expect("the record decodes")
}

fn describe(terminations: TerminationHistoryBody, refusals: PlacementRefusalBody) -> String {
    workload_describe(&WorkloadDescribeOutput {
        workload_id: "payments".to_owned(),
        spec_digest: "0".repeat(64),
        allocations_total: 0,
        empty_state_message: String::new(),
        snapshot: AllocStatusResponse {
            workload_id: Some("payments".to_owned()),
            kind: Some(WorkloadKind::Service),
            terminations,
            placement_refusals: refusals,
            ..Default::default()
        },
    })
}

/// Given an entry stopped by the operator whose workload then exited with code 3
/// When `describe` renders it
/// Then it reads "stopped by operator (exited with code 3)".
#[test]
fn describe_shows_the_exit_code_of_a_stopped_workload() {
    let mut entry = record();
    entry.stop_intent = Some(StopIntentBody { by: StopCauseBody::Operator, requested_at: instant(1_700_000_099) });
    entry.observed_exit = Some(ExitKindBody::Crashed { exit_code: Some(3), signal: None });
    let rendered = describe(
        TerminationHistoryBody { count: 1, restarts: Some(1), retained: vec![entry] },
        PlacementRefusalBody { count: 0, last: None },
    );
    assert!(
        rendered.lines().any(|line| {
            let line = line.to_lowercase();
            line.contains("stopped by") && line.contains("operator") && line.contains("exited with code 3")
        }),
        "describe does not read `stopped by operator (exited with code 3)`:\n{rendered}"
    );
}

/// Given three refused placements, the newest on node-b for a full admission cap
/// When `describe` renders the counts
/// Then the `Refused placements` line reads 3 and names the newest refusal's node and cause.
#[test]
fn describe_shows_the_newest_refusal_on_the_refused_placements_line() {
    let refusals = PlacementRefusalBody {
        count: 3,
        last: Some(PlacementRefusalLastBody {
            node_id: NodeId::new("node-b").expect("a node id"),
            cause: PlacementRefusalCause::AdmissionCapReached { held: 3, retiring: 1, cap: 4 },
            refused_at: instant(1_700_000_200),
        }),
    };
    let rendered = describe(TerminationHistoryBody { count: 0, restarts: Some(0), retained: Vec::new() }, refusals);
    let line = rendered
        .lines()
        .find(|line| line.trim_start().starts_with("Refused placements"))
        .expect("describe prints a Refused placements line");
    assert!(line.contains('3') && line.contains("node-b"), "the line does not name the count and node: {line}");
}
