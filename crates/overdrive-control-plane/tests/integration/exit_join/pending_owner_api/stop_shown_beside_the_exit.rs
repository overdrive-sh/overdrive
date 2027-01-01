//! The standing stop intent and the observed exit ride on the row the join writes (Gate G-5, Gate G-7;
//! D13, D15, D16, R19, R23; feature-delta section 3.4c "Row, record and wire").
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `exit_join/mod.rs`: it needs `AllocStatusRow.stop_intent: Option<StopIntentFact>`
//! and `AllocStatusRow.observed_exit: Option<ExitKind>` (the row's in-place layout change, D5/R23),
//! `TransitionReason::ExecutionLost` and the stop intent this feature records (ADR-0440). The
//! activating step moves this file up one directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's row; the oracle is the stored row.

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{TICKS_PAST_EXIT, row_of, running_alloc, script_exit_during_stop};

const ID: &str = "stopped-service";

fn operator_claim(end: &IntendedEnd) -> bool {
    matches!(
        end,
        IntendedEnd::Stopped {
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
            ..
        }
    )
}

/// Given a running Service whose workload exits with code 1 in its SIGTERM handler
/// When the operator stops it
/// Then the row is the stop's own end (`Terminated`, the operator's claim) with the intent and the
/// code beside it: `stopped by Operator (exited with code 1)`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voluntary_nonzero_exit_after_delivery_is_the_stops_end_with_its_code_beside_it() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;

    let exit = ExitKind::Crashed { exit_code: Some(1), signal: None };
    script_exit_during_stop(&node, &alloc, exit.clone());
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Terminated);
    assert_eq!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::Operator }));
    assert_eq!(row.observed_exit, Some(exit), "the code the workload exited with rides on the row");
    let intent = row.stop_intent.expect("the intent rides beside the exit");
    assert_eq!(intent.state, IntentState::Committed);
    assert!(operator_claim(&intent.end), "the intent carries the operator's claim: {:?}", intent.end);
    node.shutdown().await;
}

/// Given a running Service whose workload dies of SIGSEGV during the operator's stop
/// When the exit lands
/// Then the row is `Failed` with no claim, the signal as `observed_exit` and the stop's intent beside
/// it: `crashed while being stopped by Operator`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_during_a_stop_shows_the_stop_beside_the_crash() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;

    let exit = ExitKind::Crashed { exit_code: None, signal: Some(11) };
    script_exit_during_stop(&node, &alloc, exit.clone());
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Failed);
    assert!(!matches!(row.terminal, Some(TerminalCondition::Stopped { .. })));
    assert!(matches!(
        row.reason,
        Some(TransitionReason::WorkloadCrashedImmediately { signal: Some(11), .. })
    ));
    assert_eq!(row.observed_exit, Some(exit));
    let intent = row.stop_intent.expect("the stop is shown beside the crash");
    assert!(operator_claim(&intent.end), "{:?}", intent.end);
    node.shutdown().await;
}

/// Given an operator stop whose destruction is owed (every driver stop fails) and a process death
/// When the node boots again
/// Then the allocation is ended `Failed` / `ExecutionLost` with the committed operator intent beside
/// it, once.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_owed_across_a_process_death_is_a_lost_execution_with_the_intent_beside_it() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(10).await;

    let rebooted = node.reboot_after_crash(&dir).await;
    rebooted
        .tick_until("the owed stop is ended", || async {
            row_of(&rebooted, ID, &alloc).await.state.is_terminal()
        })
        .await;
    let row = row_of(&rebooted, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Failed);
    assert_eq!(row.reason, Some(TransitionReason::ExecutionLost));
    assert_eq!(row.terminal, None);
    let intent = row.stop_intent.expect("the committed intent is shown beside the lost end");
    assert!(operator_claim(&intent.end), "{:?}", intent.end);
    rebooted.shutdown().await;
}
