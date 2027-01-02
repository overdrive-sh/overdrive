//! What the row shows of an exit the join did not explain: the exit itself and the stop that stood
//! beside it (Gate G-5; D15, D18, R19, R23, X-1; feature-delta section 3.4c, the `explains` tables
//! and "Row, record and wire"). The classification half of each case (the row is the crash it is) is
//! in `observer_join.rs`; this file is the reader half.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `exit_join/mod.rs`: it needs `AllocStatusRow.stop_intent: Option<StopIntentFact>`
//! and `AllocStatusRow.observed_exit: Option<ExitKind>` (the row's in-place layout change, D5/R23).
//! The activating step moves this file up one directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's row; the oracle is the stored row.
//! The guest's report and the OOM read are scripted on `SimDriver` (`script_exit_report`,
//! `script_oom_observation`); the exit's kind is the driver's `inject_exit_after`; a stop that has
//! asked and not run is the parked `Driver::stop` (`boot_with_parked_stops`). The host's stop mark is
//! not scripted: the driver records it.

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::exit_report::{
    ExitReport, OomObservation, OomReadFailure, StopDelivery,
};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{
    StopPark, TICKS_PAST_EXIT, boot_with_parked_stops, row_of, running_alloc,
    script_exit_during_stop,
};

const ID: &str = "unexplained-service";

/// The stop asked for and not yet run: the exit lands over it, then the stop is let through.
async fn exit_over_a_parked_stop(node: &Node, park: &StopPark) {
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.tick_until("the stop reached the driver's gate", || async { park.reached() >= 1 }).await;
    node.settle(TICKS_PAST_EXIT).await;
    park.release();
    node.settle(TICKS_PAST_EXIT).await;
}

/// The row is a crash that shows the exit and the operator's committed stop beside it.
fn assert_a_crash_beside_the_stop(row: &AllocStatusRow, exit: &ExitKind) {
    assert_eq!(row.state, AllocState::Failed, "the exit is a crash");
    assert!(
        !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "the crash carries no stop claim: {:?}",
        row.terminal
    );
    assert_eq!(row.observed_exit.as_ref(), Some(exit), "the exit is recorded as observed");
    let intent = row.stop_intent.as_ref().expect("the stop is shown beside the crash");
    assert_eq!(intent.state, IntentState::Committed, "the operator's stop had committed");
    assert!(
        matches!(
            intent.end,
            IntendedEnd::Stopped {
                terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
                ..
            }
        ),
        "the intent carries the operator's claim: {:?}",
        intent.end
    );
}

/// Given a guest that claims `KILL` was delivered over a stop that never ran (the host's mark is
/// `NotAttempted`)
/// When the workload dies of `SIGKILL`
/// Then the row is the crash, with the exit and the operator's committed stop beside it: `crashed
/// while being stopped by Operator`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_claim_shows_the_crash_with_the_stop_beside_it() {
    let dir = TempDir::new().expect("tempdir");
    let (node, park) = boot_with_parked_stops(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(
        &alloc,
        ExitReport::GuestReported { stop: StopDelivery::KillDelivered },
    );
    let exit = ExitKind::Crashed { exit_code: None, signal: Some(9) };

    script_exit_during_stop(&node, &alloc, exit.clone());
    exit_over_a_parked_stop(&node, &park).await;

    assert_a_crash_beside_the_stop(&row_of(&node, ID, &alloc).await, &exit);
    node.shutdown().await;
}

/// Given a VMM that reports no guest exit and an operator stop that has asked and not run (the host
/// sent no terminate)
/// When the VMM dies of `SIGKILL`
/// Then the row is the crash, with the exit and the operator's committed stop beside it.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vmm_only_exit_without_a_terminate_shows_the_crash_with_the_stop_beside_it() {
    let dir = TempDir::new().expect("tempdir");
    let (node, park) = boot_with_parked_stops(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(&alloc, ExitReport::VmmOnly);
    node.driver.script_oom_observation(&alloc, OomObservation::Clear);
    let exit = ExitKind::Crashed { exit_code: None, signal: Some(9) };

    script_exit_during_stop(&node, &alloc, exit.clone());
    exit_over_a_parked_stop(&node, &park).await;

    assert_a_crash_beside_the_stop(&row_of(&node, ID, &alloc).await, &exit);
    node.shutdown().await;
}

/// Given a VMM that reports no guest exit, whose OOM read of the scope failed (`Denied`), and an
/// operator stop that runs
/// When the VMM dies of `SIGKILL`
/// Then the row is the crash, the typed read failure is on it, and the exit and the committed stop
/// are beside it (an unreadable read is never read as clear).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_oom_read_shows_the_crash_with_the_failure_and_the_stop_beside_it() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(&alloc, ExitReport::VmmOnly);
    node.driver.script_oom_observation(
        &alloc,
        OomObservation::Unreadable { failure: OomReadFailure::Denied },
    );
    let exit = ExitKind::Crashed { exit_code: None, signal: Some(9) };

    script_exit_during_stop(&node, &alloc, exit.clone());
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_a_crash_beside_the_stop(&row, &exit);
    assert!(row.detail.is_some(), "the typed OOM read failure is on the row");
    node.shutdown().await;
}
