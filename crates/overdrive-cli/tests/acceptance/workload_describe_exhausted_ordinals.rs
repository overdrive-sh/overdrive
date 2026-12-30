//! `overdrive workload describe` says so when no new allocation will be issued because the
//! workload's allocation ordinals are exhausted.
//!
//! The server's alloc-status response carries `ordinals_exhausted: true` for such a workload. The
//! render prints one line, `Exhausted  no new allocation will be issued: this workload's
//! allocation ordinals are exhausted.`, for a Service and for a Job, and prints nothing new when
//! the flag is false or absent.
//!
//! Contract shape: pure-function (`render::workload_describe`). Owner path: the render function
//! the CLI calls over the JSON an operator's server returns; no binary is spawned. Oracle: the
//! rendered text. Evidence tier: unit (layer 1). A test marked GUARD asserts the absence of the
//! line and must keep passing.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::workload_describe;
use overdrive_control_plane::api::AllocStatusResponse;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_testing::placement;

placement!(host_pure);

const EXHAUSTED_LINE: &str = "Exhausted  no new allocation will be issued: this workload's allocation ordinals are exhausted.";

fn response(kind: WorkloadKind, ordinals_exhausted: bool) -> AllocStatusResponse {
    AllocStatusResponse {
        workload_id: Some("web".to_owned()),
        spec_digest: Some("a".repeat(64)),
        kind: Some(kind),
        replicas_desired: 1,
        replicas_running: 0,
        ordinals_exhausted,
        ..Default::default()
    }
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

/// An exhausted workload shows the line verbatim, for a Service and for a Job.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the exhaustion line must be printed")]
fn describe_shows_the_exhaustion_line_for_an_exhausted_service_and_job() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        let text = render(response(kind, true));
        assert!(
            text.lines().any(|line| line == EXHAUSTED_LINE),
            "the exhaustion line must be printed for a workload of kind {kind:?}, got:\n{text}"
        );
    }
}

/// The section adds exactly its own line: removing it leaves the output of the same response
/// without the flag, byte for byte. CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the exhaustion section must add exactly its own line")]
fn the_exhaustion_section_adds_exactly_one_line_and_changes_nothing_else() {
    let without = render(response(WorkloadKind::Service, false));
    let with = render(response(WorkloadKind::Service, true));
    let stripped: String =
        with.split_inclusive('\n').filter(|line| line.trim_end() != EXHAUSTED_LINE).collect();
    assert!(
        with.len() > without.len() && stripped == without,
        "the exhaustion section must add exactly its own line; with the flag:\n{with}"
    );
}

/// GUARD. A workload that is not exhausted renders no exhaustion text, for both kinds.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn guard_a_workload_that_is_not_exhausted_renders_without_the_exhaustion_line() {
    for kind in [WorkloadKind::Service, WorkloadKind::Job] {
        let text = render(response(kind, false));
        assert!(
            !text.contains("ordinals are exhausted"),
            "no exhaustion text for a workload of kind {kind:?}, got:\n{text}"
        );
    }
}
