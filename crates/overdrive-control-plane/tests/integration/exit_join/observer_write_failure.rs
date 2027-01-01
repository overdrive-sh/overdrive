//! The observer's write failing keeps the exit's facts until the row is durable, and a process death
//! in that state ends the row as a lost execution (Gate G-5 "write fails past an attempt round", Gate
//! G-7; D13, D16, R27; feature-delta section 3.4c "The observer retains an exit's facts until the row
//! is durable").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the failing allocation's row and its occurrence count,
//! the other workload's row, and the restarted node's view of the failing allocation. The fault is the
//! observation store refusing one allocation's terminal row write (`IssueFaultStore`), a driven port.

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::TransitionReason;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::restart_history::termination_count;
use super::{boot_with_faults, row_of, running_alloc};

const FAILING: &str = "retained-exit";
const OTHER: &str = "other-workload";

/// Given two running Services and a store that refuses one allocation's terminal row
/// When that allocation exits (code 7) and then the other one exits (code 3)
/// Then the other's exit is recorded meanwhile, the failing allocation stays `Running` with no
/// reclamation and no successor, and once the store accepts the write the row ends once with the
/// exit's own code.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the retained exit was never written: the row stayed Running")]
async fn an_exit_whose_row_write_fails_is_retained_and_written_once_when_the_store_recovers() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    let ledger = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    faults.record_into(std::sync::Arc::clone(&ledger));
    node.deploy_running_service(FAILING, 8080).await;
    node.deploy_running_service(OTHER, 8081).await;
    let failing = running_alloc(&node, FAILING).await;
    let other = running_alloc(&node, OTHER).await;

    faults.fail_terminal_writes_for([failing.clone()]);
    node.driver.inject_exit_after(
        &failing,
        std::time::Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(7), signal: None },
    );
    node.settle(20).await;
    node.driver.inject_exit_after(
        &other,
        std::time::Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(3), signal: None },
    );
    node.tick_until(
        "the other allocation's exit is recorded while the first is refused",
        || async { row_of(&node, OTHER, &other).await.state == AllocState::Failed },
    )
    .await;
    assert!(faults.refused_terminal_writes() >= 1, "the store never refused the failing row");
    let meanwhile = row_of(&node, FAILING, &failing).await;
    assert_eq!(
        meanwhile.state,
        AllocState::Running,
        "the row of an exit whose write is refused stays Running, not {:?} / {:?}",
        meanwhile.state,
        meanwhile.reason
    );
    node.settle(320).await;
    let after_a_resync = row_of(&node, FAILING, &failing).await;
    assert_eq!(
        after_a_resync.state,
        AllocState::Running,
        "the platform ended a row whose observer still holds its exit: {:?}",
        after_a_resync.reason
    );
    assert_eq!(
        node.alloc_rows(FAILING).await.len(),
        1,
        "no successor starts over an unwritten exit"
    );

    faults.fail_terminal_writes_for([]);
    let mut landed = None;
    for _ in 0..200 {
        let row = row_of(&node, FAILING, &failing).await;
        if row.state.is_terminal() {
            landed = Some(row);
            break;
        }
        node.tick().await;
    }
    let row = landed.expect("the retained exit was never written: the row stayed Running");
    assert_eq!(row.state, AllocState::Failed);
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadCrashedImmediately { exit_code: Some(7), .. })
        ),
        "the row carries the exit's own code, got {:?}",
        row.reason
    );
    let written = ledger
        .lock()
        .expect("ledger")
        .iter()
        .filter(|entry| entry.starts_with(&format!("row:{failing}:")))
        .count();
    assert_eq!(written, 1, "the retained exit was written {written} times");
    node.shutdown().await;
}

/// Given an exit whose row write is refused and a process that dies in that state
/// When the node boots again over the same data
/// Then the allocation is ended `Failed` with `ExecutionLost` (its exit's facts are the one loss a
/// process death causes), once, and one termination is recorded.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the allocation whose exit was never written stayed Running after the restart"
)]
async fn a_process_death_with_an_unwritten_exit_ends_the_allocation_as_a_lost_execution_at_boot() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    node.deploy_running_service(FAILING, 8080).await;
    let failing = running_alloc(&node, FAILING).await;
    faults.fail_terminal_writes_for([failing.clone()]);
    node.driver.inject_exit_after(
        &failing,
        std::time::Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(7), signal: None },
    );
    node.settle(30).await;
    assert_eq!(row_of(&node, FAILING, &failing).await.state, AllocState::Running);
    // The decorator holds the first lifetime's store open; the process death releases it.
    drop(faults);

    let rebooted = node.reboot_after_crash(&dir).await;
    let mut ended = None;
    for _ in 0..200 {
        let row = row_of(&rebooted, FAILING, &failing).await;
        if row.state.is_terminal() {
            ended = Some(row);
            break;
        }
        rebooted.tick().await;
    }
    let row = ended
        .expect("the allocation whose exit was never written stayed Running after the restart");
    assert_eq!(row.state, AllocState::Failed);
    assert!(
        format!("{:?}", row.reason).contains("ExecutionLost"),
        "a lost execution is ended as ExecutionLost, got {:?}",
        row.reason
    );
    assert_eq!(row.terminal, None, "a lost execution carries no stop claim");
    assert_eq!(termination_count(&rebooted, FAILING).await, 1, "one termination is recorded");
    rebooted.shutdown().await;
}
