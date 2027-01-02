//! A stop whose destruction is not finished by the arm's first pass, composed through a node that
//! launches on the production `VmDriver` (Gate G-6; D14, D17, R21; feature-delta sections 3.4c and
//! 3.4e): the intent stands while the execution cannot be shown destroyed, the arm re-drives the
//! cgroup kill on the teardown pace over an entry the driver already holds as ending, and the end
//! lands once the host recovers.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's intent key and value, its row, its
//! `terminations` count and the calls the node's OS saw on its cgroup scope. The oracle is the intent
//! store's key and value, the row read through the store, the alloc-status handler's JSON and the
//! scope-kill counter of the node's simulated OS.
//!
//! Faults enter at driven ports only. The VMM that cannot be reaped is the simulated VMM's own
//! fault (`VmMachine::make_unreapable`, the `Vmm::terminate` answer `KilledNotReaped`), with the
//! node's OS answering `ResourceBusy` on the populated scope while it stands; the late reap is the
//! kernel finally waiting for the process. The failing `kill_scope` is `SimVmHostState`'s scripted
//! failure queue. A held `Vmm::terminate` (`hold_allocation_stops`) keeps a committed intent
//! standing over a running allocation. The end is written by the production exit observer from the
//! driver's event; no row is seeded.
//!
//! Every scenario is PENDING: nothing writes a stop intent at HEAD, so each fails at the assertion
//! that names the missing behaviour and carries `#[should_panic(expected = ...)]` with that text.

use std::io::ErrorKind;
use std::sync::atomic::Ordering;

use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::restart_history::termination_count;
use super::super::workload_deletion::support::{Node, VolumeNode, service_spec};
use super::{VERDICT_TICKS, decode, intent_within, row_state, running_alloc, stop_intents};

const ID: &str = "stopper";

/// A Service running on the production `VmDriver` over the simulated VMM.
async fn running_service(dir: &TempDir) -> Node {
    let node = Node::boot_with_volumes(dir, VolumeNode::NoPool).await;
    let reply = node.submit(service_spec(ID, 8080)).await;
    assert!(reply.ok(), "submit {ID}: {}", reply.raw);
    node.tick_until(&format!("{ID} is Running"), || async { node.running_count(ID).await == 1 })
        .await;
    node
}

/// Given a running workload on the production `VmDriver` whose VMM the kernel cannot reap after the
/// kill, so the driver holds the entry as ending and the scope stays populated
/// When the operator stops it and ten seconds of injected time pass
/// Then the operator's intent stands `Committed` with the operator's claim, the row stays `Running`
/// with no termination recorded (the end follows observed destruction), the arm re-drove the
/// cgroup kill on more than one pass and only on the teardown backoff (as RH-176's bound), and
/// once the kernel reaps the process the allocation ends with the operator's claim, one record and
/// the intent cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "an operator stop committed no stop intent before destroying")]
async fn a_stop_whose_vmm_cannot_be_reaped_keeps_the_row_running_and_re_drives_the_kill_on_the_backoff()
 {
    let dir = TempDir::new().expect("tempdir");
    let node = running_service(&dir).await;
    let alloc = running_alloc(&node, ID).await;
    node.machine().make_unreapable(&alloc);
    let kills = node.count_scope_kills(&alloc, true);

    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    let fact = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("an operator stop committed no stop intent before destroying");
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
    let standing = stop_intents(&node, ID).await.get(&alloc).map(|bytes| decode(bytes));

    node.settle(100).await;

    assert!(node.machine().is_unreaped(&alloc), "the VMM was reaped: the fault is not in force");
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the row was ended while the VMM it runs in is not reaped"
    );
    assert_eq!(
        termination_count(&node, ID).await,
        0,
        "an end was recorded while the execution may still run"
    );
    assert_eq!(
        stop_intents(&node, ID).await.get(&alloc).map(|bytes| decode(bytes)),
        standing,
        "the standing intent changed while the stop was owed"
    );
    let attempts = kills.load(Ordering::SeqCst);
    assert!(
        attempts >= 2,
        "the arm did not re-drive the cgroup kill over the busy scope: {attempts} attempts"
    );
    assert!(
        attempts <= 4,
        "the cgroup kill was re-driven inside its backoff window: {attempts} attempts in ten \
         seconds of injected time"
    );
    assert_eq!(node.alloc_rows(ID).await.len(), 1, "nothing is minted while the stop is owed");

    node.machine().reap_late(&alloc);
    node.tick_until("the allocation ends once its VMM is reaped", || async {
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
    node.settle(30).await;
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}

/// Given a running workload on the production `VmDriver` whose stops are held and whose node's OS
/// fails the first three cgroup kills
/// When the operator stops it and the driver then lets the stop through
/// Then the committed intent stood over the running allocation while the stop was held, the arm
/// attempted the cgroup kill, and the failing kill neither lost nor duplicated the end: the
/// allocation ends once with the operator's claim, one record, the intent cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "an operator stop committed no stop intent before destroying")]
async fn a_kill_scope_that_fails_after_the_record_neither_loses_nor_duplicates_the_end() {
    let dir = TempDir::new().expect("tempdir");
    let node = running_service(&dir).await;
    let alloc = running_alloc(&node, ID).await;
    for _ in 0..3 {
        node.host.script_kill_scope_failure(ErrorKind::PermissionDenied);
    }
    let kills = node.count_scope_kills(&alloc, false);

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    let fact = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("an operator stop committed no stop intent before destroying");
    assert_eq!(fact.state, IntentState::Committed, "an operator stop commits its intent");
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the row stays Running while the destruction is held"
    );

    node.release_allocation_stops();
    node.tick_until("the allocation ends", || async {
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
        "a failing cgroup kill changed the end's claim"
    );
    node.settle(30).await;
    assert!(
        kills.load(Ordering::SeqCst) >= 1,
        "the arm never attempted the cgroup kill of the destroyed execution"
    );
    assert!(stop_intents(&node, ID).await.is_empty(), "the intent outlived the terminal row");
    assert_eq!(termination_count(&node, ID).await, 1, "the allocation's end is recorded once");
    node.shutdown().await;
}
