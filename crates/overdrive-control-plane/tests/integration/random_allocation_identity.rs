//! Allocation identity through the operator's whole journey: deploy, a crash
//! loop, operator restarts, delete and a redeploy of the same id.
//!
//! Tier 1: the production composition (`run_server` over the host bundle, the
//! public HTTPS surface, the injected clock), with `SimDriver` at the driver port.
//! Every state is reached through the routes and the driver's scripted exits; no
//! store is written. The wire does not expose the allocation ordinal, so order is
//! observed the way an operator sees it: the rows `GET /v1/allocs?job=<id>`
//! returns, in the order the server returns them, and the allocation that reads
//! as current (the last row, the one `replicas_running` counts).

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::overdrive_test;
use serde_json::Value;
use tempfile::TempDir;

use super::workload_deletion::support::{Node, assert_delete_accepted};

const ID: &str = "ledger-sync";
const PORT: u16 = 8080;
/// Crashes of the running allocation. Below the restart budget ceiling (5), so each
/// is restarted by the lifecycle itself.
const CRASHES: usize = 3;
/// Operator restarts after the crash loop; with the first allocation and the crashes
/// they carry the workload past ten allocations.
const OPERATOR_RESTARTS: usize = 8;

/// Every allocation id the observation store holds for `ID`, every incarnation.
async fn stored_ids(node: &Node) -> BTreeSet<String> {
    node.alloc_rows(ID).await.iter().map(|row| row.alloc_id.to_string()).collect()
}

/// Tick until exactly one allocation that is not in `created` exists and is Running,
/// then append it. `created` is the creation order the test itself observed.
async fn await_successor(node: &Node, created: &mut Vec<String>) {
    let before = created.len();
    node.tick_until("a successor allocation is placed", || async {
        node.alloc_rows(ID).await.len() > before
    })
    .await;
    let mut fresh: Vec<String> =
        stored_ids(node).await.into_iter().filter(|id| !created.contains(id)).collect();
    assert_eq!(fresh.len(), 1, "one successor at a time: {fresh:?}");
    let id = fresh.remove(0);
    node.tick_until("the successor is Running", || async {
        node.alloc_rows(ID)
            .await
            .iter()
            .any(|row| row.alloc_id.to_string() == id && row.state == AllocState::Running)
    })
    .await;
    created.push(id);
}

/// The scripted crash of the newest allocation, then the lifecycle's own successor.
async fn crash_and_await_successor(node: &Node, created: &mut Vec<String>) {
    let newest = created.last().expect("an allocation to crash").clone();
    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id.to_string() == newest)
        .expect("the newest allocation has a row");
    node.driver.inject_exit_after(
        &row.alloc_id,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(3), signal: None },
    );
    await_successor(node, created).await;
}

/// The `alloc_id` of every row of `GET /v1/allocs?job=<id>`, in the order returned.
async fn listed_ids(node: &Node) -> Vec<String> {
    node.allocation_rows_json(ID)
        .await
        .iter()
        .map(|row| row.get("alloc_id").and_then(Value::as_str).expect("an alloc id").to_owned())
        .collect()
}

fn is_opaque(id: &str) -> bool {
    id.strip_prefix("alloc-").is_some_and(|rest| {
        rest.len() == 32 && rest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Outcome anchor: random-allocation-identity end to end
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service that crashed three times, was restarted by the operator eight
///   times (twelve allocations, past ten), then deleted and deployed again under the same id
/// When the operator reads the allocations
/// Then every id is `alloc-` and 32 lowercase hex characters, with no workload name and
///      no attempt number in it, and the ids are pairwise distinct;
///      the server lists the allocations in the order they were created;
///      the allocation that reads as current is the newest one, past ten attempts;
///      after the redeploy the one in-scope allocation is new, current, and the incarnation
///      floor stands one above the twelve earlier allocations, so the new one continues after them.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "allocation id is not opaque")]
async fn allocation_ids_stay_opaque_and_ordered_through_crashes_restarts_delete_and_redeploy() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;

    // Deploy, crash loop, operator restarts: record the creation order as it happens.
    node.deploy_running_service(ID, PORT).await;
    let mut created: Vec<String> = stored_ids(&node).await.into_iter().collect();
    assert_eq!(created.len(), 1, "one allocation after the deploy: {created:?}");
    for _ in 0..CRASHES {
        crash_and_await_successor(&node, &mut created).await;
    }
    for _ in 0..OPERATOR_RESTARTS {
        let reply = node.restart(ID).await;
        assert!(reply.ok(), "workload restart: {} {}", reply.status, reply.raw);
        await_successor(&node, &mut created).await;
    }
    assert!(created.len() > 10, "the loop must pass ten allocations: {created:?}");

    // What the operator reads before the delete.
    let listed = listed_ids(&node).await;
    let replicas_running = node.describe_lifecycle(ID).await.body.get("replicas_running").cloned();
    let current_row_running = node.alloc_rows(ID).await.iter().any(|row| {
        Some(&row.alloc_id.to_string()) == listed.last() && row.state == AllocState::Running
    });

    // Delete, then deploy the same id again.
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "allocation_ids_stay_opaque_and_ordered_through_crashes_restarts_delete_and_redeploy",
    );
    node.tick_until_deleted(ID).await;
    let floor: u32 = node
        .head(ID)
        .await
        .expect("the tombstone head")
        .alloc_floor
        .to_string()
        .parse()
        .expect("a numeric floor");
    node.deploy_running_service(ID, PORT).await;
    let in_scope = listed_ids(&node).await;
    let after_redeploy_total = stored_ids(&node).await;
    let redeployed: Vec<String> =
        after_redeploy_total.iter().filter(|id| !created.contains(id)).cloned().collect();

    // (1) Every id is opaque. This is the first assertion, so a pending marker names it.
    for id in created.iter().chain(&redeployed) {
        assert!(
            is_opaque(id),
            "allocation id is not opaque: `{id}` must be `alloc-` and 32 lowercase hex characters"
        );
        assert!(!id.contains(ID), "the id `{id}` names its workload");
    }
    let distinct: BTreeSet<&String> = created.iter().chain(&redeployed).collect();
    assert_eq!(distinct.len(), created.len() + redeployed.len(), "ids are pairwise distinct");

    // (2) The server lists the allocations in creation order.
    assert_eq!(listed, created, "GET /v1/allocs lists allocations in the order they were created");

    // (3) The current allocation is the newest, past ten attempts.
    assert_eq!(listed.last(), created.last(), "the last listed allocation is the newest");
    assert_eq!(replicas_running, Some(Value::from(1)), "exactly one allocation is Running");
    assert!(current_row_running, "the newest listed allocation is the Running one");

    // (4) The redeploy starts a new incarnation that continues after the earlier one.
    assert_eq!(redeployed.len(), 1, "the redeploy placed one new allocation: {redeployed:?}");
    assert_eq!(in_scope, redeployed, "only the new incarnation's allocation is in scope");
    assert_eq!(
        after_redeploy_total.len(),
        created.len() + 1,
        "the earlier incarnation's rows are still stored beside the new one"
    );
    assert_eq!(
        usize::try_from(floor).expect("a floor fits usize"),
        created.len() + 1,
        "the floor stands one above the earlier incarnation's twelve allocations, so the new \
         allocation's position continues after them"
    );
    node.shutdown().await;
}
