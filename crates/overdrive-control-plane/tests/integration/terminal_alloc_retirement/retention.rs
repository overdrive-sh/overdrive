//! Retention: a running workload keeps only the rows its decisions and its holders read
//! (D2, ADR-0417), prunes its per-allocation View keys to the hydrated set (D6, ADR-0418) and
//! keeps the next ordinal (feature-delta section 5, scenarios 1, 6, 7, 10).
//!
//! Tier: production composition in process (the `Node` harness). Placement: guest group
//! `cgroup-default`, as every test that boots `run_server`.

use std::time::Duration;

use overdrive_core::traits::driver::ExitKind;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{
    held_ids, held_ordinals, let_retirement_settle, ordinal_of, restart_until_running_at,
    service_view, surviving_families, workload_view,
};

const SERVICE: &str = "retire-service";
/// Operator restarts every scenario issues: five allocations in all.
const RESTARTS: u32 = 4;
/// Ticks the loop is given after the last restart: far above one retirement evaluation plus the
/// follow-up evaluation that prunes the Views, far below the 30 s resync period the lease path uses.
const SETTLE_TICKS: usize = 60;

async fn service_after_restarts(node: &Node) -> Vec<overdrive_core::id::AllocationId> {
    node.deploy_running_service(SERVICE, 8080).await;
    let mut issued = held_ids(node, SERVICE).await.into_iter().collect::<Vec<_>>();
    for ordinal in 2..=(RESTARTS + 1) {
        restart_until_running_at(node, SERVICE, ordinal).await;
        for id in held_ids(node, SERVICE).await {
            if !issued.contains(&id) {
                issued.push(id);
            }
        }
    }
    issued
}

/// Outcome anchor: OUT-TAR-ROWS-BOUNDED (feature-delta section 5, scenario 1; gate G-1; D2, D3).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service that the operator restarted four times, so five allocations were issued
/// When the loop settles
/// Then the store holds the current allocation's row and at most one more row (a holder or the
///      settled basis), the current allocation is the fifth and still runs.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "superseded terminal rows were not retired")]
async fn operator_restarts_leave_only_the_current_row_of_a_service() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    service_after_restarts(&node).await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    let ordinals = held_ordinals(&node, SERVICE).await;
    assert_eq!(
        ordinals,
        vec![RESTARTS + 1],
        "superseded terminal rows were not retired: the store holds ordinals {ordinals:?}, only \
         the current allocation's row is expected after {RESTARTS} operator restarts"
    );
    assert_eq!(node.running_count(SERVICE).await, 1, "retirement leaves the live allocation alone");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-FAMILIES (D4, ADR-0415: the alloc row, occurrences, probe rows and
/// SVID-status row of a retired allocation go together).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service that was restarted four times and settled
/// When the allocations the store no longer lists are examined
/// Then none of them holds an occurrence, a probe row or an SVID-status row either, and the
///      allocation that still runs keeps all of its own.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "superseded allocation still holds rows")]
async fn a_retired_allocation_leaves_no_row_in_any_family() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let issued = service_after_restarts(&node).await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    let rows = node.alloc_rows(SERVICE).await;
    let current_alloc = rows
        .iter()
        .max_by_key(|row| ordinal_of(row))
        .map(|row| row.alloc_id.clone())
        .expect("the current allocation's row");
    let mut superseded_with_rows = Vec::new();
    for alloc in issued.iter().filter(|alloc| **alloc != current_alloc) {
        let families = surviving_families(&node, alloc).await;
        if !families.is_empty() {
            superseded_with_rows.push((alloc.to_string(), families));
        }
    }
    // A superseded allocation keeps its rows only while it holds a lease or is the settled count
    // basis; neither applies on this harness (no lease stands, the basis is the current allocation).
    assert!(
        superseded_with_rows.is_empty(),
        "superseded allocation still holds rows: {superseded_with_rows:?}"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-VIEW-PRUNE (feature-delta section 5, scenarios 1 and 5; gate G-2; D6).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service restarted four times and settled
/// When the persisted `workload-lifecycle` View is read
/// Then every per-allocation key names a row the store still holds (the keys follow the rows one
///      evaluation later; none names a retired or never-rowed id).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "superseded terminal rows were not retired")]
async fn the_workload_view_keeps_no_key_of_a_retired_allocation() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    service_after_restarts(&node).await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    let ordinals = held_ordinals(&node, SERVICE).await;
    assert_eq!(
        ordinals,
        vec![RESTARTS + 1],
        "superseded terminal rows were not retired: the store holds ordinals {ordinals:?}; the \
         View prune is only observable once rows are retired"
    );
    let held = held_ids(&node, SERVICE).await;
    let view = workload_view(&node, SERVICE).await;
    let stale: Vec<String> = view
        .restart_counts
        .keys()
        .chain(view.last_failure_seen_at.keys())
        .chain(view.issued_generation.keys())
        .filter(|alloc| !held.contains(*alloc))
        .map(ToString::to_string)
        .collect();
    assert!(stale.is_empty(), "View keys outlive their rows: {stale:?} (held: {held:?})");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-VIEW-PRUNE-SL (gate G-2; D6, ADR-0418 section 3.5).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose predecessors the service-lifecycle reconciler watched end
/// When the loop settles after the rows are retired
/// Then the persisted `service-lifecycle` View names only held allocations, and the live
///      allocation's markers are still there (no stop is re-emitted for it).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "superseded terminal rows were not retired")]
async fn the_service_view_keeps_no_marker_of_a_retired_allocation() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    service_after_restarts(&node).await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    let ordinals = held_ordinals(&node, SERVICE).await;
    assert_eq!(
        ordinals,
        vec![RESTARTS + 1],
        "superseded terminal rows were not retired: the store holds ordinals {ordinals:?}; the \
         View prune is only observable once rows are retired"
    );
    let held = held_ids(&node, SERVICE).await;
    let view = service_view(&node, SERVICE).await;
    let stale: Vec<String> = view
        .observed
        .iter()
        .chain(view.terminal_announced.iter())
        .filter(|alloc| !held.contains(*alloc))
        .map(ToString::to_string)
        .collect();
    assert!(stale.is_empty(), "service-lifecycle markers outlive their rows: {stale:?}");
    assert_eq!(
        node.running_count(SERVICE).await,
        1,
        "the live allocation is not stopped by the prune"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-ORDINAL (feature-delta section 5, scenario 10; D2 rule (b), D8).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service restarted twice whose superseded rows were retired
/// When the operator restarts it once more
/// Then the new allocation's ordinal is the current one plus one; ordinals never regress.
/// This guard holds today (no row is retired) and must keep holding when rows are.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_next_ordinal_after_retirement_is_the_current_one_plus_one() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(SERVICE, 8080).await;
    restart_until_running_at(&node, SERVICE, 2).await;
    restart_until_running_at(&node, SERVICE, 3).await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    restart_until_running_at(&node, SERVICE, 4).await;
    let ordinals = held_ordinals(&node, SERVICE).await;
    assert_eq!(ordinals.last().copied(), Some(4), "ordinals ascend by one: {ordinals:?}");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-NOTHING-TO-RETIRE (feature-delta section 5, scenario 7).
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Service that was deployed once and never restarted
/// When the loop runs for a long time
/// Then its one row is still there and still Running: nothing is retired when every row is
///      retained. (The row's own timestamps may move as probes report; its identity and state may not.)
/// This guard holds today and must keep holding.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workload_whose_rows_are_all_retained_keeps_every_row() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(SERVICE, 8080).await;
    let identity_and_state =
        |rows: Vec<overdrive_core::traits::observation_store::AllocStatusRow>| {
            rows.into_iter().map(|row| (row.alloc_id, row.state)).collect::<Vec<_>>()
        };
    let before = identity_and_state(node.alloc_rows(SERVICE).await);
    let_retirement_settle(&node, SETTLE_TICKS).await;
    assert_eq!(
        identity_and_state(node.alloc_rows(SERVICE).await),
        before,
        "the lone live allocation keeps its row and stays Running"
    );
    assert_eq!(before.len(), 1, "one row");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-BUDGET-DISPLAY (feature-delta section 5, scenario 6).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose restart budget is exhausted
/// When the operator restarts it and the replacement runs
/// Then `restart_budget` no longer reports the retired row's exhausting claim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "restart budget still reports exhausted")]
async fn the_budget_display_drops_the_exhausting_claim_of_a_retired_row() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(SERVICE, 8080).await;
    let running =
        node.alloc_rows(SERVICE).await.into_iter().next().expect("a Running allocation").alloc_id;
    node.driver.script_next_start_rejection(Some("start rejected by the test"));
    node.driver.inject_exit_after(
        &running,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(3), signal: None },
    );
    let mut exhausted = false;
    for _ in 0..super::super::workload_deletion::support::MAX_TICKS {
        node.driver.script_next_start_rejection(Some("start rejected by the test"));
        node.tick().await;
        if node.restart_budget(SERVICE).await.is_some_and(|(_, done)| done) {
            exhausted = true;
            break;
        }
    }
    node.driver.script_next_start_rejection(None);
    assert!(exhausted, "the restart budget is exhausted before the operator restarts");

    let reply = node.restart(SERVICE).await;
    assert!(reply.ok(), "restart: {}", reply.raw);
    node.tick_until("a replacement runs", || async { node.running_count(SERVICE).await == 1 })
        .await;
    let_retirement_settle(&node, SETTLE_TICKS).await;

    let budget = node.restart_budget(SERVICE).await;
    assert!(
        budget.is_none_or(|(_, exhausted)| !exhausted),
        "restart budget still reports exhausted after a successful restart: {budget:?}"
    );
    node.shutdown().await;
}
