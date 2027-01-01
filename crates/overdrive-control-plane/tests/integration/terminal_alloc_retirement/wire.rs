//! The wire surface of retirement (D9 ADR-0447, D12 ADR-0449, D7 ADR-0419; feature-delta sections
//! 3.7 and 3.1b), asserted by JSON field name and by the schema generated from the types, so no
//! test names a Rust field before it exists.
//!
//! CONTRACT_SHAPE: bounded-change for the served rows; pure-function for the schema. Tier: the
//! production composition in process for the served rows (guest group `cgroup-default`); the
//! generated schema needs no node (`host_pure`). The CLI's rendering of these fields is in
//! `crates/overdrive-cli/tests/acceptance/terminal_alloc_retirement_render.rs`.

use overdrive_control_plane::openapi::generate_yaml;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{ordinal_of, restart_until_running_at};

const ID: &str = "retire-wire";

/// The lines of the component schema `name`, from its header to the next schema at the same indent.
fn schema_block<'a>(spec: &'a str, name: &str) -> Vec<&'a str> {
    let header = format!("    {name}:");
    let mut lines = spec.lines().skip_while(|line| *line != header);
    let Some(first) = lines.next() else { return Vec::new() };
    let mut block = vec![first];
    for line in lines {
        if line.starts_with("    ") && !line.starts_with("     ") && !line.trim().is_empty() {
            break;
        }
        block.push(line);
    }
    block
}

/// Whether `block` declares `property` under a `properties:` map (any nesting of a `oneOf` arm).
fn declares_property(block: &[&str], property: &str) -> bool {
    let key = format!("{property}:");
    block.iter().any(|line| line.trim() == key && line.len() - line.trim_start().len() >= 8)
}

/// Whether `property` is listed in a `required:` sequence of `block`.
fn requires_property(block: &[&str], property: &str) -> bool {
    let item = format!("- {property}");
    let mut in_required = false;
    for line in block {
        let trimmed = line.trim();
        if trimmed == "required:" {
            in_required = true;
        } else if in_required && trimmed == item {
            return true;
        } else if in_required && !trimmed.starts_with("- ") {
            in_required = false;
        }
    }
    false
}

/// Outcome anchor: OUT-TAR-ORDINAL-ON-WIRE (D9).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service restarted twice
/// When `GET /v1/allocs?job=<id>` is read
/// Then every row carries `ordinal`, equal to the allocation's ordinal in the store, and the
///      greatest is 3 (a row's place in the list is not its ordinal once rows are retired).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "carries no ordinal on the wire")]
async fn every_served_row_carries_its_ordinal() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    restart_until_running_at(&node, ID, 2).await;
    restart_until_running_at(&node, ID, 3).await;
    node.settle(60).await;

    let stored = node.alloc_rows(ID).await;
    let served = node.allocation_rows_json(ID).await;
    assert!(!served.is_empty(), "the listing serves rows");
    let mut greatest = 0_u64;
    for row in &served {
        let alloc = row["alloc_id"].as_str().expect("alloc_id");
        let ordinal = row
            .get("ordinal")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_else(|| panic!("row {alloc} carries no ordinal on the wire: {row}"));
        let held = stored.iter().find(|held| held.alloc_id.as_str() == alloc).expect("stored row");
        assert_eq!(ordinal, u64::from(ordinal_of(held)), "the wire ordinal is the row's ordinal");
        greatest = greatest.max(ordinal);
    }
    assert_eq!(greatest, 3, "the newest allocation is the third");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-SCHEMA-ORDINAL (D9) and OUT-TAR-SCHEMA-TOTAL (D12).
/// CONTRACT_SHAPE: pure-function.
///
/// Given the OpenAPI document generated from the served types
/// When the row body and the allocation-status response schemas are read
/// Then the row body declares `ordinal`, and the response declares `retired_svid_issue_failures`
///      without requiring it (absent reads as zero).
#[overdrive_test(host_pure)]
#[test]
#[should_panic(expected = "the served schema lacks")]
fn the_schema_declares_the_ordinal_and_the_optional_retired_failures_total() {
    let spec = generate_yaml().expect("the spec generates");
    let row = schema_block(&spec, "AllocStatusRowBody");
    let response = schema_block(&spec, "AllocStatusResponse");
    assert!(!row.is_empty() && !response.is_empty(), "both schemas exist");
    assert!(
        declares_property(&row, "ordinal"),
        "the served schema lacks AllocStatusRowBody.ordinal"
    );
    assert!(
        declares_property(&response, "retired_svid_issue_failures"),
        "the served schema lacks AllocStatusResponse.retired_svid_issue_failures"
    );
    assert!(
        !requires_property(&response, "retired_svid_issue_failures"),
        "retired_svid_issue_failures is additive: absent reads as zero"
    );
}

/// Outcome anchor: OUT-TAR-SCHEMA-STAGE (D7).
/// CONTRACT_SHAPE: pure-function.
///
/// Given the OpenAPI document generated from the served types
/// When the teardown stage schema is read
/// Then it lists `retiring_allocations` beside the four stages that exist today.
#[overdrive_test(host_pure)]
#[test]
#[should_panic(expected = "the served TeardownStage lacks retiring_allocations")]
fn the_teardown_stage_schema_lists_the_retiring_stage() {
    let spec = generate_yaml().expect("the spec generates");
    let stage = schema_block(&spec, "TeardownStage");
    for existing in
        ["ending_allocations", "purging_service", "releasing_addresses", "erasing_volume"]
    {
        assert!(
            stage.iter().any(|line| line.trim() == format!("- {existing}")),
            "the existing stage {existing} is listed"
        );
    }
    assert!(
        stage.iter().any(|line| line.trim() == "- retiring_allocations"),
        "the served TeardownStage lacks retiring_allocations: {stage:?}"
    );
}
