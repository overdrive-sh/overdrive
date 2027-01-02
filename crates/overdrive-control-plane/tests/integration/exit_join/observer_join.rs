//! The observer's join of an exit and the standing stop intent, driven through the production
//! composition with the guest's report scripted at the driven port (Gate G-5; D15, ADR-0441;
//! feature-delta section 3.4c "The join" and its `explains` table).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's row and the workload's allocation
//! set. The guest's report is scripted on `SimDriver` (`script_exit_report`); the exit's kind is the
//! driver's `inject_exit_after`; the host's stop mark is not scripted (the driver records it as the
//! first step of `stop`). The oracle is the stored row.
//!
//! A status number alone never explains a stop: `Signaled(9)` with only `TERM` delivered is a crash,
//! and with `KILL` delivered it is the stop's own end.

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::exit_report::{
    ExitReport, OomObservation, OomReadFailure, StopDelivery,
};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{
    StopPark, TICKS_PAST_EXIT, boot_with_parked_stops, row_of, running_alloc,
    script_exit_during_stop,
};

const ID: &str = "joined-service";

/// Given a running Service whose guest reports that only `TERM` was delivered
/// When the operator stops it and the workload dies of `SIGKILL` (status 137 to a shell)
/// Then the row is the crash it is: `Failed`, no stop claim. A signal number is not a delivery.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a SIGKILL after only TERM was delivered was recorded as the stop's own end"
)]
async fn a_sigkill_after_only_term_was_delivered_is_a_crash_not_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(
        &alloc,
        ExitReport::GuestReported { stop: StopDelivery::TermDelivered },
    );

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert!(
        row.state == AllocState::Failed
            && !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "a SIGKILL after only TERM was delivered was recorded as the stop's own end: {:?} {:?}",
        row.state,
        row.terminal
    );
    node.shutdown().await;
}

/// Given a running Service whose guest reports that `KILL` was delivered
/// When the operator stops it and the workload dies of `SIGKILL`
/// Then the row is the stop's own end: `Terminated` with the operator's claim. RED at HEAD: the
/// exit's row carries no stopper's claim, because the join reads no intent.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the end carries the stopper's claim")]
async fn a_sigkill_after_kill_was_delivered_is_the_stops_own_end() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(
        &alloc,
        ExitReport::GuestReported { stop: StopDelivery::KillDelivered },
    );

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Terminated, "a delivered KILL is the stop's own end");
    assert_eq!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "the end carries the stopper's claim"
    );
    node.shutdown().await;
}

/// The exit lands while the operator's stop is parked before the driver (its host stop mark is
/// `NotAttempted`): let the stop reach the gate, then the injected clock carry the exit in.
async fn exit_over_a_parked_stop(node: &Node, park: &StopPark, id: &str) {
    let reply = node.stop(id).await;
    assert!(reply.ok(), "stop {id}: {}", reply.raw);
    node.tick_until("the stop reached the driver's gate", || async { park.reached() >= 1 }).await;
    node.settle(TICKS_PAST_EXIT).await;
}

/// The row is the crash it is: `Failed`, and no claim of a stop.
fn assert_a_crash(row: &overdrive_core::traits::observation_store::AllocStatusRow, when: &str) {
    assert!(
        row.state == AllocState::Failed
            && !matches!(row.terminal, Some(TerminalCondition::Stopped { .. })),
        "{when}: {:?} {:?}",
        row.state,
        row.terminal
    );
}

/// Given a running Service whose guest claims `KILL` was delivered, and an operator stop that has
/// asked for the stop but not reached the driver (the host's mark is `NotAttempted`)
/// When the workload dies of `SIGKILL` over that stop, and the stop is then let through
/// Then the forged claim is not believed: the row is the crash it is (`Failed`, no stop claim), both
/// while the stop is parked and after it runs.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the arm's stop, run after the exit, re-stamped the crash with its own claim"
)]
async fn a_kill_claim_over_a_stop_that_never_ran_is_a_crash_not_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let (node, park) = boot_with_parked_stops(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(
        &alloc,
        ExitReport::GuestReported { stop: StopDelivery::KillDelivered },
    );

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    exit_over_a_parked_stop(&node, &park, ID).await;
    assert_a_crash(
        &row_of(&node, ID, &alloc).await,
        "a claim over a stop that never ran was recorded as the stop's own end",
    );

    park.release();
    node.settle(TICKS_PAST_EXIT).await;
    assert_a_crash(
        &row_of(&node, ID, &alloc).await,
        "the arm's stop, run after the exit, re-stamped the crash with its own claim",
    );
    node.shutdown().await;
}

/// Given a running Service whose guest claims `KILL` was delivered, and an operator stop whose
/// `SHUTDOWN` write failed (every driver stop fails: the host's mark is `Failed`)
/// When the workload dies of `SIGKILL`
/// Then the claim is contradicted by the host's own mark: the row is the crash it is. GUARD if the
/// activating driver marks a failed stop `Failed`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kill_claim_over_a_failed_shutdown_write_is_a_crash_not_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(
        &alloc,
        ExitReport::GuestReported { stop: StopDelivery::KillDelivered },
    );

    node.hold_allocation_stops();
    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    assert_a_crash(
        &row_of(&node, ID, &alloc).await,
        "a claim over a failed SHUTDOWN write was recorded as the stop's own end",
    );
    node.shutdown().await;
}

/// Given a running Service whose VMM reports no guest exit (`VmmOnly`), and an operator stop that
/// has not reached the driver (the host sent no terminate)
/// When the VMM dies of `SIGKILL` over that stop, and the stop is then let through
/// Then the host sent nothing, so the signal death is not the stop's: the row is the crash it is,
/// before and after the stop runs.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the arm's stop, run after the exit, re-stamped the crash with its own claim"
)]
async fn a_vmm_only_exit_without_a_terminate_is_a_crash_not_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let (node, park) = boot_with_parked_stops(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(&alloc, ExitReport::VmmOnly);
    node.driver.script_oom_observation(&alloc, OomObservation::Clear);

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    exit_over_a_parked_stop(&node, &park, ID).await;
    assert_a_crash(
        &row_of(&node, ID, &alloc).await,
        "a VMM death with no terminate sent was recorded as the stop's own end",
    );

    park.release();
    node.settle(TICKS_PAST_EXIT).await;
    assert_a_crash(
        &row_of(&node, ID, &alloc).await,
        "the arm's stop, run after the exit, re-stamped the crash with its own claim",
    );
    node.shutdown().await;
}

/// Given a running Service whose VMM reports no guest exit and whose OOM read is clear, and an
/// operator stop that runs (the host sent its terminate)
/// When the VMM dies of `SIGTERM`
/// Then the host's own terminate explains the death: the row is the stop's own end with the
/// operator's claim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the end carries the stopper's claim")]
async fn a_vmm_only_exit_after_the_hosts_terminate_with_a_clear_oom_read_is_the_stops_own_end() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(&alloc, ExitReport::VmmOnly);
    node.driver.script_oom_observation(&alloc, OomObservation::Clear);

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(15) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Terminated, "the host's terminate is the stop's own end");
    assert_eq!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "the end carries the stopper's claim"
    );
    node.shutdown().await;
}

/// Given a running Service whose VMM reports no guest exit and whose OOM read of the scope failed
/// (`Denied`), and an operator stop that runs
/// When the VMM dies of `SIGKILL`
/// Then an unreadable OOM read explains nothing (it is never read as clear): the row is the crash it
/// is, and the typed failure is on it.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a VMM death with an unreadable OOM read was recorded as the stop's own end"
)]
async fn a_vmm_only_exit_with_an_unreadable_oom_read_is_a_crash_not_the_stop() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.driver.script_exit_report(&alloc, ExitReport::VmmOnly);
    node.driver.script_oom_observation(
        &alloc,
        OomObservation::Unreadable { failure: OomReadFailure::Denied },
    );

    script_exit_during_stop(&node, &alloc, ExitKind::Crashed { exit_code: None, signal: Some(9) });
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(TICKS_PAST_EXIT).await;

    let row = row_of(&node, ID, &alloc).await;
    assert_a_crash(
        &row,
        "a VMM death with an unreadable OOM read was recorded as the stop's own end",
    );
    assert!(row.detail.is_some(), "the unreadable OOM read is not on the row: {:?}", row.detail);
    node.shutdown().await;
}
