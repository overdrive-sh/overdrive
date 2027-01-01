//! A crash during a stop is the crash it is, and an exit that precedes a stop stays its own end (Gate
//! G-5; D13, D15; feature-delta section 3.4c "Rows keep their reader shape" and the observable
//! behaviour "A natural exit that lands before an operator stop ...").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's row and the workload's allocation
//! set; the oracle is the stored row and the workload's rows.

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::{TerminalCondition, TransitionReason};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{TICKS_PAST_EXIT, row_of, running_alloc, script_exit_during_stop};

const ID: &str = "stopped-service";

/// Given a running Service whose workload dies of SIGSEGV two seconds after the operator's stop
/// When the operator stops it and the exit lands
/// Then the row is `Failed` with no stop claim, the crash it is, and no successor starts under the
/// stop; at HEAD the exit is collapsed into the stop's own end.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a crash during a stop was recorded as the stop's own end")]
async fn a_crash_during_an_operator_stop_is_recorded_as_the_crash_it_is() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(11) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(
        row.state,
        AllocState::Failed,
        "a crash during a stop was recorded as the stop's own end: state {:?}, reason {:?}",
        row.state,
        row.reason
    );
    assert!(
        !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "a crash carries no stop claim, got {:?}",
        row.terminal
    );
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadCrashedImmediately { signal: Some(11), .. })
        ),
        "the row names the signal the crash died of, got {:?}",
        row.reason
    );
    assert_eq!(
        node.alloc_rows(ID).await.len(),
        1,
        "a crash during an operator stop starts nothing: the stop intent stands over the workload"
    );
    node.shutdown().await;
}

/// Given a running Service that crashes before any stop is asked for
/// When the operator then stops the workload
/// Then the first allocation's row stays the crash it recorded: the stop neither rewrites nor
/// re-ends it (first exit wins).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_natural_crash_before_an_operator_stop_stays_its_own_end() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let crashed = running_alloc(&node, ID).await;

    node.driver.inject_exit_after(
        &crashed,
        std::time::Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(7), signal: None },
    );
    node.tick_until("the crash is recorded", || async {
        row_of(&node, ID, &crashed).await.state == AllocState::Failed
    })
    .await;
    let before = row_of(&node, ID, &crashed).await;

    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let after = row_of(&node, ID, &crashed).await;
    assert_eq!(after.state, AllocState::Failed, "the stop overwrote a natural exit's terminal row");
    assert_eq!(
        after.terminal, before.terminal,
        "the stop rewrote the claim a natural exit's row carried"
    );
    assert!(
        !matches!(after.terminal, Some(TerminalCondition::Stopped { .. })),
        "the stop's claim landed on a natural exit's row: {:?}",
        after.terminal
    );
    assert_eq!(after.reason, before.reason, "the stop rewrote the crash's cause");
    assert_eq!(
        after.updated_at, before.updated_at,
        "a stop over an already-ended allocation wrote its row again"
    );
    node.shutdown().await;
}
