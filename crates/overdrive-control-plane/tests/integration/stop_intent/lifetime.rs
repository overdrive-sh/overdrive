//! The lifetime of a stop intent: cleared once its allocation's terminal row is durable, swept at
//! boot when a clear failed, and completed after a restart (Gate G-6; ADR-0445; feature-delta
//! sections 3.4d and 3.4e).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the workload's stop-intent keys and its allocation
//! rows; the oracle is the intent store's keys and the row states.

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{row_state, running_alloc, stop_intents};

const ID: &str = "stopper";

/// Given a workload whose stop-intent clear fails at the intent store
/// When it is stopped and its allocation ends
/// Then the intent stands as an orphan over the terminal row, and the next boot's sweep removes it.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a failed clear left no orphan: no stop intent was recorded for the stop"
)]
async fn a_failed_clear_leaves_an_orphan_that_the_boot_sweep_removes() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.faults.fail_stop_intent_clears(true);
    node.stop_until_terminated(ID).await;
    node.settle(3).await;

    assert!(
        stop_intents(&node, ID).await.contains_key(&alloc),
        "a failed clear left no orphan: no stop intent was recorded for the stop"
    );
    assert!(
        node.faults.failed_stop_intent_clears() >= 1,
        "the end's writer never tried to clear the intent"
    );

    let node = node.reboot_frozen(&dir).await;
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "the boot sweep left a stop intent over a terminal row"
    );
    node.shutdown().await;
}

/// Given a committed stop whose destruction is owed
/// When the control plane dies and boots again over the same data
/// Then the intent still stands after the boot (its row is not terminal), and the stop completes:
/// the allocation ends and the intent is cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "no stop intent stands for an allocation whose destruction is owed")]
async fn a_restart_over_a_running_row_with_a_standing_intent_completes_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(5).await;
    let before = stop_intents(&node, ID)
        .await
        .get(&alloc)
        .cloned()
        .expect("no stop intent stands for an allocation whose destruction is owed");

    let node = node.reboot_after_crash(&dir).await;
    assert_eq!(
        stop_intents(&node, ID).await.get(&alloc).cloned(),
        Some(before),
        "the boot removed or changed an intent standing over a non-terminal row"
    );

    node.tick_until("the owed stop completes after the restart", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "the stop intent outlived its allocation's durable terminal row"
    );
    node.shutdown().await;
}
