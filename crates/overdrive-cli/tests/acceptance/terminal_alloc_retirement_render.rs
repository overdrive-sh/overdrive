//! What `overdrive workload describe` shows once superseded allocations are retired
//! (terminal-alloc-retirement D9 ADR-0447, D12 ADR-0449, D7 ADR-0419; feature-delta sections 3.1b
//! and 3.7): the Job Attempt column counts by the row's `ordinal`, not by its place in the list; the
//! workload-level retired failures line; the retiring teardown stage.
//!
//! The server's answer is built from JSON by field name, so no test names a Rust field before it
//! exists; a field HEAD's types do not carry is ignored on the way in and the render is RED for the
//! reason the test names.
//!
//! CONTRACT_SHAPE: pure-function (`render::workload_describe`). Owner path: the render function the
//! CLI calls over the JSON an operator's server returns; no binary is spawned. Oracle: the rendered
//! text. Evidence tier: unit (layer 1). A test marked GUARD holds today and must keep passing.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::workload_describe;
use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use std::time::Duration;

use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_testing::placement;
use serde_json::{Value, json};

placement!(host_pure);

const RETIRED_LINE_PREFIX: &str = "svid issuance failures of retired allocations:";

fn rows(ordinals: &[u32]) -> Vec<Value> {
    ordinals
        .iter()
        .map(|ordinal| {
            json!({
                "alloc_id": format!("alloc-{ordinal:032x}"),
                "workload_id": "web",
                "node_id": "local",
                "state": serde_json::to_value(AllocStateWire::Terminated).expect("state"),
                "resources": { "cpu": "500m", "memory": "128MiB" },
                "ordinal": ordinal,
            })
        })
        .collect()
}

fn response(body: Value) -> AllocStatusResponse {
    serde_json::from_value(body).unwrap_or_else(|error| panic!("the wire does not carry {error}"))
}

fn served(kind: WorkloadKind, ordinals: &[u32], retired: Option<u64>) -> AllocStatusResponse {
    let mut body = json!({
        "workload_id": "web",
        "spec_digest": "a".repeat(64),
        "kind": serde_json::to_value(kind).expect("kind"),
        "replicas_desired": 1,
        "replicas_running": 0,
        "rows": rows(ordinals),
    });
    if let Some(total) = retired {
        body["retired_svid_issue_failures"] = json!(total);
    }
    response(body)
}

fn render(response: AllocStatusResponse) -> String {
    workload_describe(&WorkloadDescribeOutput {
        workload_id: "web".to_owned(),
        spec_digest: "a".repeat(64),
        allocations_total: response.rows.len(),
        empty_state_message: String::new(),
        snapshot: response,
    })
}

/// The first cell of each row line under the Job attempts table header.
fn attempt_cells(text: &str) -> Vec<u32> {
    text.lines()
        .skip_while(|line| !line.trim_start().starts_with("Attempt"))
        .skip(1)
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .collect()
}

/// Given a Job whose rows of ordinals 3 and 5 are held (ordinals 1, 2 and 4 were retired)
/// When it is described
/// Then the Attempt column reads 3 and 5.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the Attempt column counts positions")]
fn the_job_attempt_column_shows_the_ordinal_of_each_listed_row() {
    let text = render(served(WorkloadKind::Job, &[3, 5], None));
    let cells = attempt_cells(&text);
    assert_eq!(cells, vec![3, 5], "the Attempt column counts positions, not ordinals:\n{text}");
}

/// GUARD. A Job whose rows are held from ordinal 1 on keeps its Attempt column.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn guard_the_attempt_column_of_unretired_rows_is_unchanged() {
    let text = render(served(WorkloadKind::Job, &[1, 2, 3], None));
    assert_eq!(attempt_cells(&text), vec![1, 2, 3], "{text}");
}

/// A workload with retired failures prints one line below the table, for a Service and for a Job,
/// and changes nothing else. CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the retired failures line is missing")]
fn describe_shows_the_retired_failures_line_and_changes_nothing_else() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        let without = render(served(kind, &[4], None));
        let with = render(served(kind, &[4], Some(7)));
        let line = format!("{RETIRED_LINE_PREFIX} 7");
        assert!(
            with.lines().any(|candidate| candidate.trim() == line),
            "the retired failures line is missing for a workload of kind {kind:?}:\n{with}"
        );
        let stripped: String =
            with.split_inclusive('\n').filter(|candidate| candidate.trim() != line).collect();
        assert_eq!(stripped, without, "the section adds exactly its own line");
    }
}

/// GUARD. A workload with no retired failures (absent or zero) prints no such line.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn guard_a_workload_without_retired_failures_renders_no_line() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        for total in [None, Some(0)] {
            let text = render(served(kind, &[4], total));
            assert!(!text.contains(RETIRED_LINE_PREFIX), "{kind:?} {total:?}:\n{text}");
        }
    }
}

/// Given a deleting workload whose teardown waits on the retiring stage
/// When it is described
/// Then the Remaining line names `retiring_allocations`.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "unknown variant `retiring_allocations`")]
fn a_deleting_workload_reports_the_retiring_stage_as_remaining() {
    let deleting = response(json!({
        "workload_id": "web",
        "spec_digest": "a".repeat(64),
        "kind": serde_json::to_value(WorkloadKind::Service).expect("kind"),
        "replicas_desired": 0,
        "replicas_running": 0,
        "rows": rows(&[2]),
        "lifecycle": {
            "state": "deleting",
            "requested_at": serde_json::to_value(UnixInstant::from_unix_duration(Duration::from_secs(5)))
                .expect("instant"),
            "volumes": false,
            "remaining": ["retiring_allocations"],
        },
    }));
    let text = render(deleting);
    assert!(
        text.lines().any(|line| line.trim() == "Remaining  retiring_allocations"),
        "the retiring stage is named:\n{text}"
    );
}
