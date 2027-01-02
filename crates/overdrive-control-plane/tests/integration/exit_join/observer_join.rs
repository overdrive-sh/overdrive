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
use overdrive_core::traits::exit_report::{ExitReport, StopDelivery};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{TICKS_PAST_EXIT, row_of, running_alloc, script_exit_during_stop};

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
