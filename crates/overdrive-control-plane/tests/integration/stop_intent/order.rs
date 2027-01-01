//! The order of a stop: its intent is durable before the execution is destroyed, the first intent
//! stands, a failing record destroys nothing, and the end carries the recorded cause (Gate G-6,
//! Gate G-8; feature-delta sections 3.4d and 3.4e).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's intent key, its row and its
//! execution (the driver's stop calls); the oracle is the intent store's key and value, the row read
//! through the store, and the driver's call log at the driven port.

use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::{Node, assert_delete_accepted};
use super::{decode, row_state, running_alloc, stop_intents};

const ID: &str = "stopper";

/// Given a running workload whose stops all fail at the driver
/// When the operator stops it and the arm runs its stop
/// Then the allocation's intent stands `Committed` with the operator's claim while its destruction
/// is owed; after the driver recovers the allocation ends with that claim and the intent is cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "no stop intent stands for an allocation whose destruction is owed")]
async fn a_stop_intent_stands_while_destruction_is_owed_and_the_end_carries_its_cause() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(5).await;

    assert!(
        node.driver.stop_calls().contains(&alloc),
        "the arm must have tried to destroy the execution for the intent to be owed"
    );
    let intents = stop_intents(&node, ID).await;
    let bytes = intents
        .get(&alloc)
        .expect("no stop intent stands for an allocation whose destruction is owed");
    let fact = decode(bytes);
    assert_eq!(fact.allocation, alloc, "the intent names its allocation");
    assert_eq!(fact.state, IntentState::Committed, "an operator stop commits its intent");
    assert!(
        matches!(
            fact.end,
            IntendedEnd::Stopped {
                terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
                decider: StopDecider::Operator,
                ..
            }
        ),
        "the intent carries the operator's claim and the operator's decider class, got {:?}",
        fact.end
    );
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the row stays Running while its destruction is not observed"
    );

    node.release_allocation_stops();
    node.tick_until("the stopped allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == alloc)
        .expect("the ended row");
    assert_eq!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "the end carries the recorded cause"
    );
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "the stop intent outlived its allocation's durable terminal row"
    );
    node.shutdown().await;
}

/// Given a running workload whose stop-intent write fails at the intent store
/// When the operator stops it
/// Then nothing is destroyed and the row stays `Running` while the write fails; once the store
/// accepts the write the allocation ends with the operator's claim and its intent is cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the execution was destroyed while its stop intent could not be recorded"
)]
async fn a_stopper_whose_intent_cannot_be_recorded_destroys_nothing_and_completes_once_it_can() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.faults.fail_stop_intent_writes(true);
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(8).await;

    assert!(
        !node.driver.stop_calls().contains(&alloc),
        "the execution was destroyed while its stop intent could not be recorded"
    );
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the allocation stays Running while its stop intent cannot be recorded"
    );
    assert!(
        node.faults.failed_stop_intent_writes() >= 1,
        "the stopper never tried to record its intent"
    );

    node.faults.fail_stop_intent_writes(false);
    node.tick_until("the stop completes once its intent can be recorded", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == alloc)
        .expect("the ended row");
    assert_eq!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::Operator }));
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "the stop intent outlived its allocation's durable terminal row"
    );
    node.shutdown().await;
}

/// Given an allocation whose operator stop is committed and whose destruction is owed
/// When a second decider (a deletion of the workload) acts on the same allocation
/// Then the standing intent is unchanged: the first committed intent stands, byte for byte.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "no stop intent stands for an allocation whose destruction is owed")]
async fn two_deciders_over_one_allocation_leave_the_first_intent_standing() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(5).await;
    let first = stop_intents(&node, ID)
        .await
        .get(&alloc)
        .cloned()
        .expect("no stop intent stands for an allocation whose destruction is owed");

    let deletion = node.delete(ID, false).await;
    assert_delete_accepted(&deletion, "two_deciders_over_one_allocation");
    node.settle(8).await;

    let after =
        stop_intents(&node, ID).await.get(&alloc).cloned().expect(
            "the standing intent vanished while the allocation is still owed its destruction",
        );
    assert_eq!(first, after, "a second decider replaced the first committed intent");
    node.shutdown().await;
}

/// Given a running workload whose standing stop-intent key holds a value that does not decode
/// When the operator stops it
/// Then the arm destroys nothing, the row stays `Running` and the undecodable value is not replaced.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the execution was destroyed over an undecodable stop intent")]
async fn an_undecodable_standing_intent_blocks_the_destruction_and_is_never_replaced() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;
    let key = super::stopping_key(ID, &alloc);
    let garbage = b"not an envelope";
    node.write_intent_raw(key.as_bytes(), garbage).await;

    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(8).await;

    assert!(
        !node.driver.stop_calls().contains(&alloc),
        "the execution was destroyed over an undecodable stop intent"
    );
    assert_eq!(row_state(&node, ID, &alloc).await, AllocState::Running);
    assert_eq!(
        stop_intents(&node, ID).await.get(&alloc).map(|b| b.to_vec()),
        Some(garbage.to_vec()),
        "no path replaces or deletes an undecodable standing intent"
    );
    node.shutdown().await;
}
