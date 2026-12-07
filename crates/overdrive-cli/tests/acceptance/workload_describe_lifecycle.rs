//! Workload deletion (feature `workload-deletion`, approved 2026-12-07):
//! `overdrive workload describe` renders the `lifecycle` block of the
//! alloc-status snapshot. Driven through the render function the CLI calls
//! (`render::workload_describe`) over its real input type
//! (`WorkloadDescribeOutput`), whose snapshot is decoded from the wire JSON an
//! operator's server returns, as the `crates/overdrive-cli/CLAUDE.md`
//! pure-render discipline requires. Today the unknown `lifecycle` key is
//! ignored, so the lines are missing.
//!
//! The pinned rendering is the feature-delta § "Operator surface",
//! "`overdrive workload describe` rendering of `lifecycle`". Evidence tier:
//! unit (layer 1). CONTRACT_SHAPE: pure-function.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::workload_describe;
use overdrive_control_plane::api::AllocStatusResponse;
use overdrive_testing::placement;
use serde_json::{Value, json};

placement!(host_pure);

const SIGNPOST: &str = "0 allocations for workload dev-box - the spec is committed, but no \
                        allocation has converged to a Running instance yet.";

/// The describe output of `dev-box` with no allocation and the wire
/// `lifecycle` given (absent when `None`). The signpost is always supplied, as
/// the command supplies it for a workload with no rows and no capacity wait.
fn describe(lifecycle: Option<Value>) -> String {
    describe_with_message(lifecycle, SIGNPOST)
}

fn describe_with_message(lifecycle: Option<Value>, empty_state_message: &str) -> String {
    let mut wire =
        json!({"workload_id": "dev-box", "replicas_desired": 1, "replicas_running": 0, "rows": []});
    if let Some(lifecycle) = lifecycle {
        wire["lifecycle"] = lifecycle;
    }
    let snapshot: AllocStatusResponse = serde_json::from_value(wire).expect("a describe response");
    workload_describe(&WorkloadDescribeOutput {
        workload_id: "dev-box".to_owned(),
        spec_digest: "0".repeat(64),
        allocations_total: 0,
        empty_state_message: empty_state_message.to_owned(),
        snapshot,
    })
}

/// Pinned rendering of `lifecycle` (US-WD-1a, US-WD-1b, US-WD-3, US-WD-5).
///
/// GIVEN a workload with no allocations whose lifecycle is declared, deleting
///       (with and without stages left, with and without erasing the volume)
///       or deleted
/// WHEN `render::workload_describe` renders it
/// THEN declared is byte-identical to a snapshot with no lifecycle; deleting
///      is two lines (state line with the verbatim request time and
///      `volumes: erase|keep`, then `Remaining` with the stages joined by
///      ", " or `none`) followed by the unchanged body; deleted is exactly
///      one line and nothing else; and the empty-state signpost is rendered
///      for declared only.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "describe must render the deleting lifecycle as two lines")]
fn describe_renders_the_declared_deleting_and_deleted_lifecycle_exactly() {
    // declared: byte-identical to today (and the signpost still shows).
    let today = describe(None);
    assert!(today.contains(SIGNPOST), "no lifecycle keeps the signpost today:\n{today}");
    assert_eq!(
        describe(Some(json!({"state": "declared"}))),
        today,
        "a declared lifecycle must render byte-identical to today"
    );

    // deleting: two lines, then the body unchanged, signpost suppressed.
    let body = describe_with_message(None, "");
    let cases = [
        (
            json!({"state": "deleting", "requested_at": "1700000000.000000007", "volumes": true,
                   "remaining": ["ending_allocations", "erasing_volume"]}),
            "Deleting  dev-box is being deleted (requested at 1700000000.000000007; volumes: erase)",
            "Remaining  ending_allocations, erasing_volume",
        ),
        (
            json!({"state": "deleting", "requested_at": "1700000000.000000007", "volumes": false,
                   "remaining": ["purging_service", "releasing_addresses"]}),
            "Deleting  dev-box is being deleted (requested at 1700000000.000000007; volumes: keep)",
            "Remaining  purging_service, releasing_addresses",
        ),
        (
            json!({"state": "deleting", "requested_at": "1700000000.000000007", "volumes": false,
                   "remaining": []}),
            "Deleting  dev-box is being deleted (requested at 1700000000.000000007; volumes: keep)",
            "Remaining  none",
        ),
    ];
    for (lifecycle, state_line, remaining_line) in cases {
        let text = describe(Some(lifecycle.clone()));
        let mut lines = text.lines();
        assert_eq!(
            (lines.next(), lines.next()),
            (Some(state_line), Some(remaining_line)),
            "describe must render the deleting lifecycle as two lines, first in the output \
             (lifecycle {lifecycle}), got:\n{text}"
        );
        let rest = lines.collect::<Vec<_>>().join("\n");
        assert_eq!(
            rest.trim_end(),
            body.trim_end(),
            "the body after the two deleting lines must be the unchanged kind-aware body"
        );
        assert!(
            !text.contains(SIGNPOST),
            "the empty-state signpost must not render for a deleting workload:\n{text}"
        );
    }

    // deleted: exactly one line, no body, no signpost.
    let deleted = describe(Some(json!({"state": "deleted", "deleted_at": "1700000042.000000000"})));
    assert_eq!(
        deleted.lines().collect::<Vec<_>>(),
        ["Deleted  dev-box was deleted at 1700000042.000000000"],
        "describe must render the deleted lifecycle as exactly one line, got:\n{deleted}"
    );
}
