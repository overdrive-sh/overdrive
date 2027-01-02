//! Deletion completion switches visibility at the head transaction and reclaims after it; the boot
//! step reclaims what that left (ADR-0431; feature-delta section 3.4, Gate G-1).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the workload's history and head, and the reclamation
//! calls the observation store saw. Faults enter at the driven ports: the decorated observation store
//! (`IssueFaultStore`: fail every reclamation, record every call and the order of the boot's reclaim
//! and close) and the intent store (`AllocatorFaultStore`: park and fail the completion's guarded
//! commit). The oracle for "history" is the `alloc_status` handler's `terminations` block.

use overdrive_control_plane::error::ControlPlaneError;
use overdrive_core::aggregate::lineage::WorkloadHeadEnvelope;
use overdrive_core::aggregate::{IntentKey, LifecyclePhase};
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::id::WorkloadId;
use overdrive_testing::overdrive_test;
use serde_json::Value;
use tempfile::TempDir;

use super::super::terminal_alloc_retirement::tick_until_parked;
use super::super::workload_deletion::support::{BootDoubles, Node};
use super::{crash_until_running_at, termination_count, terminations};
use crate::integration::event_capture::EventCapture;
use crate::integration::issue_fault_store::IssueFaultStore;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const ID: &str = "completion-service";

/// A node over the scoped-fault store; the slot fills when the boot builds the decorator.
type Slot = Arc<std::sync::Mutex<Option<Arc<IssueFaultStore>>>>;

fn doubles_into(slot: &Slot) -> BootDoubles {
    let captured = Arc::clone(slot);
    BootDoubles {
        observation: Some(Box::new(move |inner| {
            let faults = IssueFaultStore::over(inner);
            *captured.lock().expect("fault slot") = Some(Arc::clone(&faults));
            faults
        })),
        ca_factory: None,
        driver_wrap: None,
    }
}

fn faults_of(slot: &Slot) -> Arc<IssueFaultStore> {
    slot.lock().expect("fault slot").clone().expect("the boot built the decorator")
}

/// Given a deleted workload whose reclamation failed after the head transaction committed
/// When the id is redeclared, and then the node boots again
/// Then the head was `Deleted`, the redeclared workload shows no history, and the boot step asks for
/// the reclamation again.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the completion executor never asked for the finished incarnation's reclamation"
)]
async fn a_failing_reclaim_after_the_head_transaction_leaves_no_history_visible_and_the_boot_reclaims()
 {
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    let faults = faults_of(&slot);
    faults.fail_retire_workload_history.store(true, Ordering::SeqCst);
    node.deploy_running_service(ID, 8080).await;
    for next in 2..=3 {
        crash_until_running_at(&node, ID, next).await;
    }
    // Read non-fatally: the block is another step's behaviour, asserted after the gate's own.
    let before = terminations(&node, ID).await;

    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok(), "delete {ID}: {}", deleted.raw);
    node.tick_until_deleted(ID).await;
    assert!(
        matches!(node.head(ID).await.map(|head| head.phase), Some(LifecyclePhase::Deleted { .. })),
        "the head stays Deleted when the reclaim after its transaction fails"
    );
    assert!(
        faults.retire_calls().iter().any(|(workload, _)| workload.as_str() == ID),
        "the completion executor never asked for the finished incarnation's reclamation"
    );
    assert_eq!(
        before.as_ref().and_then(|block| block.get("count")).and_then(Value::as_u64),
        Some(2),
        "the first incarnation shows its two terminations"
    );

    node.deploy_running_service(ID, 8080).await;
    assert_eq!(
        termination_count(&node, ID).await,
        0,
        "the finished incarnation's unreclaimed history showed in the redeclared workload"
    );

    // The next boot reclaims what the failed reclaim left: it visits the workload's head.
    let next_slot: Slot = Arc::default();
    let node = node.reboot_frozen_with(&dir, doubles_into(&next_slot)).await;
    assert!(
        faults_of(&next_slot).retire_calls().iter().any(|(workload, _)| workload.as_str() == ID),
        "the boot step did not reclaim the history of {ID}"
    );
    node.shutdown().await;
}

/// Given a deleting workload whose completion transaction fails once
/// When the failed commit is observed
/// Then the history is still exact, the head is not `Deleted`, and nothing was reclaimed; the next
/// evaluation completes the deletion.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the completion that followed the failed transaction never reclaimed the finished incarnation's history"
)]
async fn a_failing_completion_transaction_leaves_the_history_exact_and_reclaims_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    let faults = faults_of(&slot);
    node.deploy_running_service(ID, 8080).await;
    crash_until_running_at(&node, ID, 2).await;

    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok(), "delete {ID}: {}", deleted.raw);
    // The failed commit is retried by the runtime as soon as its evaluation completes, so the retry
    // is parked too: the head is observed between the failed commit and its successor.
    node.faults.park_next_guarded_commits(2);
    // One evaluation at a time: the dispatch of the tick that plans the completion reaches the
    // store before the next tick plans it again, so exactly one completion commit is in flight.
    for _ in 0..super::super::workload_deletion::support::MAX_TICKS {
        node.tick().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        if node.faults.has_parked_commit() {
            break;
        }
    }
    assert!(
        node.faults.has_parked_commit(),
        "the completion's guarded commit never reached the intent store"
    );
    node.faults.fail_parked_commit();
    for _ in 0..100 {
        if node.faults.has_parked_commit() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        node.faults.has_parked_commit(),
        "the failed completion was not retried: the next evaluation never re-planned it"
    );
    assert!(
        !matches!(node.head(ID).await.map(|head| head.phase), Some(LifecyclePhase::Deleted { .. })),
        "a failed completion transaction must leave the head short of Deleted"
    );
    assert!(
        faults.retire_calls().is_empty(),
        "a failed head transaction was followed by a reclamation: {:?}",
        faults.retire_calls()
    );
    // Read non-fatally: the block is another step's behaviour, asserted after the gate's own.
    let block = terminations(&node, ID).await;
    node.faults.release_parked_commit();
    node.tick_until_deleted(ID).await;
    assert!(
        faults.retire_calls().iter().any(|(workload, _)| workload.as_str() == ID),
        "the completion that followed the failed transaction never reclaimed the finished incarnation's history"
    );
    assert_eq!(
        block.as_ref().and_then(|b| b.get("count")).and_then(Value::as_u64),
        Some(1),
        "the history stays exact after the failed transaction"
    );
    node.shutdown().await;
}

/// Given two workloads' heads on disk, one of them deleted, and a reclamation that always fails
/// When the node boots again
/// Then the boot is not refused, and the boot step asked for the reclamation of every head, before
/// it closed any launch lost with the control plane.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the boot step did not reclaim the history of")]
async fn the_boot_reclaims_every_head_before_it_closes_lost_launches_and_a_failing_head_does_not_refuse_it()
 {
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    let faults = faults_of(&slot);
    node.deploy_running_service("kept-service", 8080).await;
    node.deploy_running_service("gone-service", 8081).await;
    let deleted = node.delete("gone-service", false).await;
    assert!(deleted.ok(), "delete gone-service: {}", deleted.raw);
    node.tick_until_deleted("gone-service").await;
    // A launch left Pending by a crash: its Running write is held at the port when the process dies.
    let held = faults.park_next_lifecycle_write_where(|row| {
        row.workload_id.as_str() == "kept-service"
            && row.state == overdrive_core::traits::observation_store::AllocState::Running
    });
    let restarted = node.restart("kept-service").await;
    assert!(restarted.ok(), "restart kept-service: {}", restarted.raw);
    tick_until_parked(&node, &held, "the restart's Running write").await;
    // The first lifetime's handles must be gone before its data directory is reopened.
    drop(held);
    drop(faults);
    slot.lock().expect("fault slot").take();

    let next_slot: Slot = Arc::default();
    let failing = doubles_into(&next_slot);
    let node = node.reboot_after_crash_with(&dir, failing).await;
    let next = faults_of(&next_slot);
    let visited: Vec<String> = next.retire_calls().iter().map(|(w, _)| w.to_string()).collect();
    for expected in ["kept-service", "gone-service"] {
        assert!(
            visited.iter().any(|w| w == expected),
            "the boot step did not reclaim the history of {expected} (visited {visited:?})"
        );
    }
    let order = next.sequence();
    let first_retire = order.iter().position(|e| e.starts_with("retire:"));
    let first_close = order.iter().position(|e| e.starts_with("lost-launch:"));
    assert!(
        first_retire.is_some() && first_close.is_some() && first_retire < first_close,
        "the boot reclaimed after closing lost launches (order {order:?})"
    );
    node.shutdown().await;
}

/// Given a deleting workload and a second writer that moves its head between the completion
/// executor's read and its guarded transaction (a redeclaration racing the completion)
/// When the conflicted transaction is observed
/// Then it commits nothing and nothing is reclaimed, the history stays exact, and the next
/// evaluation completes the deletion from the head it now reads.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the completion that followed the conflict never reclaimed the finished incarnation"
)]
async fn a_conflicting_head_write_leaves_the_history_exact_and_reclaims_nothing_until_it_completes()
{
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    let faults = faults_of(&slot);
    node.deploy_running_service(ID, 8080).await;
    crash_until_running_at(&node, ID, 2).await;

    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok(), "delete {ID}: {}", deleted.raw);
    let head = node.head(ID).await.expect("the deleting head");
    let moved = overdrive_core::aggregate::lineage::WorkloadHead {
        generation: head.generation + 1,
        ..head
    };
    let moved_bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(moved))
        .expect("the competing head archives");
    node.faults.arm_competing_writes(vec![(
        format!("workloads/{ID}/current").into_bytes(),
        moved_bytes.to_vec(),
    )]);

    for _ in 0..super::super::workload_deletion::support::MAX_TICKS {
        if node.faults.competing_writes_landed() > 0 {
            break;
        }
        node.tick().await;
    }
    assert_eq!(
        node.faults.competing_writes_landed(),
        1,
        "the completion never reached its transaction"
    );
    assert!(
        faults.retire_calls().is_empty(),
        "a conflicted completion transaction was followed by a reclamation: {:?}",
        faults.retire_calls()
    );
    // Read non-fatally: the block is another step's behaviour, asserted after the gate's own.
    let block = terminations(&node, ID).await;

    node.tick_until_deleted(ID).await;
    assert!(
        faults.retire_calls().iter().any(|(workload, _)| workload.as_str() == ID),
        "the completion that followed the conflict never reclaimed the finished incarnation"
    );
    assert_eq!(
        block.as_ref().and_then(|b| b.get("count")).and_then(Value::as_u64),
        Some(1),
        "the history stays exact after the conflicted transaction"
    );
    node.shutdown().await;
}

/// Given two workloads' heads on disk and a reclamation that always fails
/// When the node boots again
/// Then the boot is not refused, each head's failure is reported as `history.reclaim.boot_failed`
/// naming the workload, and the pass continued past the first failing head to the next.
///
/// A failing reclamation is the fault of this case; the corrupt heads are the two cases below.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the boot step did not report the head whose reclamation failed")]
async fn a_failing_reclamation_is_reported_per_head_and_does_not_refuse_the_boot_or_stop_the_pass()
{
    const EVENT: &str = "history.reclaim.boot_failed";
    let capture = EventCapture::install();
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    node.deploy_running_service("first-service", 8080).await;
    node.deploy_running_service("second-service", 8081).await;
    slot.lock().expect("fault slot").take();

    let next_slot: Slot = Arc::default();
    let captured = Arc::clone(&next_slot);
    let failing = BootDoubles {
        observation: Some(Box::new(move |inner| {
            let faults = IssueFaultStore::over(inner);
            faults.fail_retire_workload_history.store(true, Ordering::SeqCst);
            *captured.lock().expect("fault slot") = Some(Arc::clone(&faults));
            faults
        })),
        ca_factory: None,
        driver_wrap: None,
    };
    let node = node.reboot_frozen_with(&dir, failing).await;

    let reported = capture.named(EVENT);
    for expected in ["first-service", "second-service"] {
        assert!(
            reported.iter().any(|event| event.fields.values().any(|v| v.contains(expected))),
            "the boot step did not report the head whose reclamation failed: {expected} ({reported:?})"
        );
    }
    let visited: Vec<String> =
        faults_of(&next_slot).retire_calls().iter().map(|(w, _)| w.to_string()).collect();
    assert!(
        visited.iter().any(|w| w == "first-service")
            && visited.iter().any(|w| w == "second-service"),
        "a failing head stopped the pass before the next head (visited {visited:?})"
    );
    node.shutdown().await;
}

/// The key of `id`'s head (`workloads/<id>/current`).
fn head_key(id: &str) -> Vec<u8> {
    let workload = WorkloadId::new(id).expect("a valid workload id");
    IntentKey::for_workload_head(&workload).as_bytes().to_vec()
}

/// Given a deleted workload whose head (`Deleted`, kept for the life of the id) is corrupt on disk
/// (storage corruption through the intent store's driven port), and a second workload that runs
/// When the node boots again
/// Then the boot completes (no boot step refuses it: `vm_reclamation_boot::converge` decodes only
/// the heads of workloads that have allocation rows, and the deletion removed this one's), the boot
/// step reports the corrupt head by workload id, skips its reclamation, and still reclaims the next
/// head.
///
/// The step's undecodable-head arm exists because decoding returns a `Result`; its only producer is
/// storage corruption of a head value, so the corrupt head is observed through the store's fault
/// seam and is not a state production produces. Every declarable workload is a VM workload
/// (`DriverInput` has the one variant `Vm`), so the head with no allocation rows is the one of a
/// workload that is no longer declared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the boot step did not report the corrupt head of")]
async fn a_corrupt_head_no_boot_step_refuses_is_reported_by_id_and_the_pass_continues() {
    const EVENT: &str = "history.reclaim.boot_failed";
    const CORRUPT: &str = "first-service";
    let capture = EventCapture::install();
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    node.deploy_running_service("second-service", 8081).await;
    node.deploy_running_service(CORRUPT, 8080).await;
    let deleted = node.delete(CORRUPT, false).await;
    assert!(deleted.ok(), "delete {CORRUPT}: {}", deleted.raw);
    node.tick_until_deleted(CORRUPT).await;
    assert!(node.head(CORRUPT).await.is_some(), "{CORRUPT} has no head to corrupt");
    assert!(
        !node.workload_keys(CORRUPT).await.contains_key("<body>"),
        "{CORRUPT} is still declared"
    );
    node.write_intent_raw(&head_key(CORRUPT), b"not a head envelope").await;
    slot.lock().expect("fault slot").take();

    let next_slot: Slot = Arc::default();
    let node = node.reboot_frozen_with(&dir, doubles_into(&next_slot)).await;

    let reported = capture.named(EVENT);
    assert!(
        reported.iter().any(|event| event.fields.values().any(|v| v.contains(CORRUPT))),
        "the boot step did not report the corrupt head of {CORRUPT} ({reported:?})"
    );
    let visited: Vec<String> =
        faults_of(&next_slot).retire_calls().iter().map(|(w, _)| w.to_string()).collect();
    assert!(
        visited.iter().any(|w| w == "second-service"),
        "a corrupt head stopped the pass before the next head (visited {visited:?})"
    );
    assert!(
        !visited.iter().any(|w| w == CORRUPT),
        "the boot step reclaimed below a head it could not decode (visited {visited:?})"
    );
    node.shutdown().await;
}

/// Given a running workload whose head is corrupt on disk (storage corruption through the intent
/// store's driven port)
/// When the node boots again
/// Then the boot step reports the corrupt head by workload id, and the boot is then refused by
/// `vm_reclamation_boot::converge` with the typed `VmReclamationBoot` error over the head's
/// `IntentDecode`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the boot step did not report the corrupt head of")]
async fn a_corrupt_head_of_a_workload_with_rows_is_reported_and_then_refuses_the_boot() {
    const EVENT: &str = "history.reclaim.boot_failed";
    const CORRUPT: &str = "running-service";
    let capture = EventCapture::install();
    let dir = TempDir::new().expect("tempdir");
    let slot: Slot = Arc::default();
    let node = Node::boot_with(&dir, doubles_into(&slot)).await;
    node.deploy_running_service(CORRUPT, 8080).await;
    node.write_intent_raw(&head_key(CORRUPT), b"not a head envelope").await;
    slot.lock().expect("fault slot").take();

    let next_slot: Slot = Arc::default();
    let refusal = node.reboot_frozen_refused_with(&dir, doubles_into(&next_slot)).await;

    assert!(
        matches!(refusal, ControlPlaneError::VmReclamationBoot(_)),
        "the boot was refused by another step than the reclamation boot drive: {refusal:?}"
    );
    assert!(
        format!("{refusal:?}").contains("IntentDecode"),
        "the boot refusal is not the head's intent decode: {refusal:?}"
    );
    let reported = capture.named(EVENT);
    assert!(
        reported.iter().any(|event| event.fields.values().any(|v| v.contains(CORRUPT))),
        "the boot step did not report the corrupt head of {CORRUPT} ({reported:?})"
    );
}
