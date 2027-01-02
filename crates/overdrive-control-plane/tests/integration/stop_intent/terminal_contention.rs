//! Terminal contention composed through a node: two causes reach the same allocation, and it ends
//! once, with one record, carrying the claim of the intent that committed first (Gate G-6, Gate
//! G-8; D13, D14, D19, D20; feature-delta sections 3.4c, 3.4d and 3.4g). The causes are the probe
//! kill, the system stop (the `Deleting` teardown), the operator's stop and a natural crash.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's intent key and value, its row,
//! the workload's allocation set and its `terminations` count; the oracle is the intent store's key
//! and value, the rows read through the store and the alloc-status handler's JSON.
//!
//! Every cause is driven through its production owner: the probe kill by the production probe runner
//! over the scripted guest-stream dial (`probes_fail`), the system stop by `DELETE` on the public
//! surface, the operator's stop by `POST .../stop`, the crash by the simulated VMM dying
//! (`machine().crash`). Faults enter at driven ports only: a held `Vmm::terminate`
//! (`hold_allocation_stops`) keeps a committed intent standing over a running allocation, and the
//! intent-store decorator's `fail_probe_commits` leaves a probe kill recorded and not committed.
//! Nothing is seeded.
//!
//! Every scenario is PENDING: nothing writes a stop intent at HEAD, so each fails at the assertion
//! that names the missing behaviour and carries `#[should_panic(expected = ...)]` with that text.

use overdrive_core::id::AllocationId;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::restart_history::termination_count;
use super::super::workload_deletion::support::{Node, assert_delete_accepted};
use super::{
    VERDICT_TICKS, boot_probed_service, decode, holds_within, intent_within, row_state,
    stop_intents,
};

const ID: &str = "probed";

async fn row_of(node: &Node, alloc: &AllocationId) -> AllocStatusRow {
    node.alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| &row.alloc_id == alloc)
        .expect("the allocation's row")
}

/// Fail the probe and wait for the kill to stand `Recorded`: the commit fails at the intent store
/// and the verdict holds.
async fn recorded_probe_kill(node: &Node, alloc: &AllocationId) {
    node.faults.fail_probe_commits(true);
    node.probes_fail();
    let fact = intent_within(node, ID, alloc, VERDICT_TICKS)
        .await
        .expect("a liveness verdict past its threshold recorded no stop intent");
    assert_eq!(fact.state, IntentState::Recorded, "a probe kill is recorded before it commits");
}

/// Fail the probe with every stop held and wait for the kill to stand `Committed` over the running
/// allocation.
async fn committed_probe_kill(node: &Node, alloc: &AllocationId) {
    node.hold_allocation_stops();
    node.probes_fail();
    let fact = intent_within(node, ID, alloc, VERDICT_TICKS)
        .await
        .expect("a liveness verdict past its threshold committed no stop intent");
    assert_eq!(fact.state, IntentState::Committed, "an unfaulted probe kill commits");
}

/// Given a running, stable Service whose liveness kill has committed and whose stops are held
/// When the operator stops the workload
/// Then the committed intent stands as the probe kill's, and the allocation ends exactly once with
/// the liveness probe's claim, one termination record and the intent cleared (first committed wins).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold committed no stop intent")]
async fn a_probe_kill_that_committed_first_outranks_a_later_operator_stop() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    committed_probe_kill(&node, &alloc).await;
    let standing = stop_intents(&node, ID).await.get(&alloc).map(|bytes| decode(bytes));
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(30).await;
    assert_eq!(
        stop_intents(&node, ID).await.get(&alloc).map(|bytes| decode(bytes)),
        standing,
        "a later operator stop replaced the intent that committed first"
    );

    node.release_allocation_stops();
    node.tick_until("the allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    assert_eq!(
        row_of(&node, &alloc).await.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        "the end carries the claim of the intent that committed first, not the operator's"
    );
    node.settle(30).await;
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}

/// Given a running, stable Service whose liveness kill is recorded and not committed
/// When the operator stops the workload
/// Then the operator's stop supersedes the recorded probe intent: the allocation ends once with the
/// operator's claim, one termination record, the intent cleared, and the probe's cause is not the
/// one shown.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold recorded no stop intent")]
async fn an_operator_stop_supersedes_a_recorded_probe_kill() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    recorded_probe_kill(&node, &alloc).await;
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.tick_until("the allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;

    assert_eq!(
        row_of(&node, &alloc).await.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "the operator's stop did not supersede the recorded probe intent"
    );
    node.settle(30).await;
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}

/// Given a running, stable Service whose liveness kill is recorded and not committed
/// When the workload is deleted and the teardown's system stop runs
/// Then the system stop supersedes the recorded probe intent: the allocation ends once with the
/// system's claim, one termination record, the intent cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold recorded no stop intent")]
async fn a_system_stop_supersedes_a_recorded_probe_kill() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    recorded_probe_kill(&node, &alloc).await;
    assert_delete_accepted(&node.delete(ID, false).await, "system stop over a recorded probe kill");
    node.tick_until("the allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;

    assert_eq!(
        row_of(&node, &alloc).await.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
        "the teardown's system stop did not supersede the recorded probe intent"
    );
    node.tick_until_deleted(ID).await;
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}

/// Given a running, stable Service whose liveness kill is recorded and not committed
/// When the allocation's VMM dies on its own before the kill commits
/// Then the exit is the end: the row is `Failed` with no stop claim, one termination record, the
/// recorded intent cleared after the row, and the dead allocation is not killed again.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold recorded no stop intent")]
async fn a_natural_crash_before_a_probe_kill_commits_is_the_exits_own_end() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    recorded_probe_kill(&node, &alloc).await;
    node.faults.fail_probe_commits(false);
    node.probes_pass();
    node.machine().crash(&alloc);
    node.tick_until("the crashed allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;

    let row = row_of(&node, &alloc).await;
    assert_eq!(row.state, AllocState::Failed, "a crash is the crash it is, got {:?}", row.state);
    assert!(
        !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "a natural exit carries no stop claim, got {:?}",
        row.terminal
    );
    assert!(
        holds_within(&node, VERDICT_TICKS, || async { stop_intents(&node, ID).await.is_empty() })
            .await,
        "the recorded probe intent outlived the allocation's durable terminal row"
    );
    assert_eq!(
        termination_count(&node, ID).await,
        1,
        "a crash that beat the probe kill is recorded exactly once"
    );
    node.shutdown().await;
}

/// Given a running, stable Service that is deleted while every stop is held
/// When the allocation's VMM dies on its own during the teardown
/// Then the committed system intent stood over the running allocation before the crash, the exit is
/// the end (`Failed`, no `SystemGc` claim), one termination record, the intent cleared, and the
/// deletion completes.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the Deleting teardown committed no stop intent before destroying")]
async fn a_natural_crash_during_a_system_stop_is_the_exits_own_end() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    node.hold_allocation_stops();
    assert_delete_accepted(&node.delete(ID, false).await, "system stop held");
    let fact = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("the Deleting teardown committed no stop intent before destroying");
    assert_eq!(fact.state, IntentState::Committed, "a system stop commits its intent");
    assert!(
        matches!(
            fact.end,
            IntendedEnd::Stopped {
                terminal: Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
                decider: StopDecider::System,
                ..
            }
        ),
        "the intent carries the system's claim and decider class, got {:?}",
        fact.end
    );

    node.machine().crash(&alloc);
    node.tick_until("the crashed allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    let row = row_of(&node, &alloc).await;
    assert_eq!(row.state, AllocState::Failed, "a crash is the crash it is, got {:?}", row.state);
    assert!(
        !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "a crash carries no stop claim, got {:?}",
        row.terminal
    );
    node.release_allocation_stops();
    node.tick_until_deleted(ID).await;
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}

/// Given a running, stable Service whose operator stop has committed and whose stops are held
/// When the workload is deleted
/// Then the operator's committed intent stands, and the allocation ends exactly once with the
/// operator's claim, one termination record, the intent cleared; the deletion completes.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the operator's stop committed no stop intent before the deletion")]
async fn an_operator_stop_that_committed_first_outranks_a_later_system_stop() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    let standing = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("the operator's stop committed no stop intent before the deletion");
    assert_delete_accepted(&node.delete(ID, false).await, "system stop after an operator stop");
    node.settle(30).await;
    assert_eq!(
        stop_intents(&node, ID).await.get(&alloc).map(|bytes| decode(bytes)),
        Some(standing),
        "the deletion's system stop replaced the operator's committed intent"
    );

    node.release_allocation_stops();
    node.tick_until_deleted(ID).await;
    assert_eq!(
        row_of(&node, &alloc).await.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "the end carries the claim of the intent that committed first, not the system's"
    );
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}
