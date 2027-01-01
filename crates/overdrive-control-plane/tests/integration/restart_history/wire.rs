//! The wire surface of the termination history (feature-delta section 3.3), asserted by JSON field
//! name and by the schema generated from the served types, so no test names a Rust field before it
//! exists.
//!
//! CONTRACT_SHAPE: bounded-change for the served response; pure-function for the schema. The served
//! rows need a node (guest group `cgroup-default`); the generated schema needs none (`host_pure`).

use overdrive_control_plane::openapi::generate_yaml;
use overdrive_testing::overdrive_test;
use serde_json::Value;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::crash_until_running_at;

const ID: &str = "history-wire";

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

fn declares_property(block: &[&str], property: &str) -> bool {
    let key = format!("{property}:");
    block.iter().any(|line| line.trim() == key && line.len() - line.trim_start().len() >= 8)
}

/// Given the OpenAPI document generated from the served types
/// When the allocation-status response and row schemas are read
/// Then the response declares `terminations` and `placement_refusals`, their bodies exist, and the
/// row body no longer declares `restart_count` or `last_terminated`.
#[overdrive_test(host_pure)]
#[test]
#[should_panic(expected = "the served schema lacks AllocStatusResponse.terminations")]
fn the_schema_declares_the_history_bodies_and_drops_the_per_row_crash_fields() {
    let spec = generate_yaml().expect("the spec generates");
    let response = schema_block(&spec, "AllocStatusResponse");
    let row = schema_block(&spec, "AllocStatusRowBody");
    assert!(!response.is_empty() && !row.is_empty(), "both schemas exist");
    assert!(
        declares_property(&response, "terminations"),
        "the served schema lacks AllocStatusResponse.terminations"
    );
    assert!(
        declares_property(&response, "placement_refusals"),
        "the served schema lacks AllocStatusResponse.placement_refusals"
    );
    assert!(
        !schema_block(&spec, "TerminationHistoryBody").is_empty()
            && !schema_block(&spec, "PlacementRefusalBody").is_empty(),
        "the served schema lacks the history bodies"
    );
    for dropped in ["restart_count", "last_terminated"] {
        assert!(
            !declares_property(&row, dropped),
            "the served schema still declares AllocStatusRowBody.{dropped}"
        );
    }
}

/// Given a Service that crashed once and was replaced
/// When its allocation status is read
/// Then the per-row `restart_count` and `last_terminated` are gone from every row, and a workload
/// that was never refused shows zero refused placements and no newest refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a served row still carries restart_count")]
async fn served_rows_carry_no_per_row_crash_fields_and_an_unrefused_workload_shows_zero_refusals() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    crash_until_running_at(&node, ID, 2).await;
    for row in node.allocation_rows_json(ID).await {
        for dropped in ["restart_count", "last_terminated"] {
            assert!(row.get(dropped).is_none(), "a served row still carries {dropped}: {row}");
        }
    }
    let refusals = node
        .describe_lifecycle(ID)
        .await
        .body
        .get("placement_refusals")
        .cloned()
        .expect("alloc_status carries no placement_refusals block");
    assert_eq!(
        refusals.get("count").and_then(Value::as_u64),
        Some(0),
        "an unrefused workload shows zero refused placements"
    );
    assert!(
        refusals.get("last").is_none_or(Value::is_null),
        "an unrefused workload names no newest refusal"
    );
    node.shutdown().await;
}

/// Given the OpenAPI document generated from the served types
/// When the allocation-state schema is read
/// Then it lists no `draining` member: the variant has no writer and is deleted (handoff item 12).
/// The gateway application's `draining` array is a different field and stays (control below).
#[overdrive_test(host_pure)]
#[test]
#[should_panic(expected = "the served AllocStateWire still declares draining")]
fn the_allocation_state_schema_no_longer_declares_draining() {
    let spec = generate_yaml().expect("the spec generates");
    let states = schema_block(&spec, "AllocStateWire");
    assert!(!states.is_empty(), "the AllocStateWire schema exists");
    for kept in ["pending", "running", "suspended", "terminated", "failed"] {
        assert!(
            states.iter().any(|line| line.trim() == format!("- {kept}")),
            "the allocation state {kept} is still listed: {states:?}"
        );
    }
    assert!(
        !states.iter().any(|line| line.trim() == "- draining"),
        "the served AllocStateWire still declares draining: {states:?}"
    );
}

/// The `draining` of the gateway application's status is an unrelated concept and stays.
/// CONTRACT_SHAPE: pure-function. A guard on the deletion above.
#[overdrive_test(host_pure)]
#[test]
fn the_gateway_application_status_keeps_its_draining_generations() {
    let spec = generate_yaml().expect("the spec generates");
    let status = schema_block(&spec, "GatewayApplicationStatusBody");
    assert!(
        declares_property(&status, "draining"),
        "the gateway application status lost its draining generations: {status:?}"
    );
}

/// Given the OpenAPI document generated from the served types
/// When the teardown stage schema is read
/// Then the four existing stages are listed and no stage names the history: this feature adds no
/// teardown stage, the history is reclaimed by the completion step (section 3.4). The guard does
/// not pin the stage count, so the stage another feature adds does not break it.
/// CONTRACT_SHAPE: pure-function.
#[overdrive_test(host_pure)]
#[test]
fn the_teardown_stage_schema_gains_no_history_stage() {
    let spec = generate_yaml().expect("the spec generates");
    let stage = schema_block(&spec, "TeardownStage");
    for existing in
        ["ending_allocations", "purging_service", "releasing_addresses", "erasing_volume"]
    {
        assert!(
            stage.iter().any(|line| line.trim() == format!("- {existing}")),
            "the existing stage {existing} is listed: {stage:?}"
        );
    }
    for line in &stage {
        let member = line.trim();
        assert!(
            !member.contains("histor") && !member.contains("terminat") && !member.contains("refus"),
            "a teardown stage names the history: {member}"
        );
    }
}
