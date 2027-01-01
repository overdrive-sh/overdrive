//! For every stop cause the first and only terminal write of the stopped allocation is the exit
//! observer's, and its effects run in the pinned order: the driver's terminal hook, the row, the
//! intent's clear, then the release of the supervision claim (Gate G-5 "Ordering"; D13, D17, D19;
//! feature-delta section 3.4c, "The observer's effect order"). This is the replacement of the seeded
//! terminal-contention invariant, whose subject (two terminal writers racing one row, the stop arm's
//! proposal parked) does not exist once the arm writes no row.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the stopped allocation's four effects, read from one
//! ledger the driven ports append to (`LedgerDriver`: hook and release; `IssueFaultStore`: each
//! accepted terminal row; `AllocatorFaultStore`: each delete of a stop-intent key). The injected
//! clock is the only time source, so a run is reproducible; the scenarios are examples over the
//! stop causes a node can be driven to (the operator's stop and the replacement stop of a restart).
//! A probe kill, a system stop and a fail-closed stop need a scriptable prober or a failing launch
//! site that the node harness does not expose (see the scenario catalogue).

use std::sync::{Arc, Mutex};

use overdrive_core::id::AllocationId;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::{BootDoubles, Node};
use super::{LedgerDriver, row_of, running_alloc};
use crate::integration::issue_fault_store::IssueFaultStore;

const ID: &str = "ordered-service";

type Ledger = Arc<Mutex<Vec<String>>>;

/// A node whose driver port, observation store and intent store all append to one ledger.
async fn boot_with_ledger(dir: &TempDir) -> (Node, Ledger) {
    let ledger: Ledger = Arc::default();
    let for_driver = Arc::clone(&ledger);
    let for_store = Arc::clone(&ledger);
    let slot: Arc<Mutex<Option<Arc<IssueFaultStore>>>> = Arc::default();
    let captured = Arc::clone(&slot);
    let doubles = BootDoubles {
        observation: Some(Box::new(move |inner| {
            let faults = IssueFaultStore::over(inner);
            faults.record_into(for_store);
            *captured.lock().expect("fault slot") = Some(Arc::clone(&faults));
            faults
        })),
        ca_factory: None,
        driver_wrap: Some(Box::new(move |inner| Arc::new(LedgerDriver::over(inner, for_driver)))),
    };
    let node = Node::boot_with(dir, doubles).await;
    node.faults.record_clears_into(Arc::clone(&ledger));
    (node, ledger)
}

/// The ledger entries that name `alloc`, oldest first, with the allocation's id stripped so a
/// failure names the effect.
fn entries_of(ledger: &Ledger, alloc: &AllocationId) -> Vec<String> {
    ledger
        .lock()
        .expect("ledger")
        .iter()
        .filter(|entry| entry.contains(&alloc.to_string()))
        .map(|entry| {
            let kind = entry.split(':').next().unwrap_or_default();
            match kind {
                "row" => format!("row:{}", entry.rsplit(':').next().unwrap_or_default()),
                other => other.to_owned(),
            }
        })
        .collect()
}

fn assert_observer_order(entries: &[String], cause: &str) {
    let expected = ["hook", "row:Terminated", "clear", "release"];
    assert_eq!(
        entries, expected,
        "a stop's first and only terminal write is not the observer's ({cause}): the effects of the \
         stopped allocation read {entries:?}, expected hook, row, clear, release each once"
    );
}

/// Given a running Service and a node whose hook, row, clear and release are ledgered
/// When the operator stops it
/// Then the allocation's effects are one hook, one terminal row, one clear and one release, in that
/// order, and the row carries the operator's claim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a stop's first and only terminal write is not the observer's (operator stop)"
)]
async fn an_operator_stop_is_written_once_by_the_observer_in_the_pinned_order() {
    let dir = TempDir::new().expect("tempdir");
    let (node, ledger) = boot_with_ledger(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;

    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.tick_until("the stopped allocation ends", || async {
        row_of(&node, ID, &alloc).await.state.is_terminal()
    })
    .await;
    node.settle(30).await;

    assert_observer_order(&entries_of(&ledger, &alloc), "operator stop");
    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Terminated);
    assert_eq!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::Operator }));
    node.shutdown().await;
}

/// Given a running Service
/// When the operator restarts the workload, so the reconciler stops the predecessor
/// Then the predecessor's effects are the same four in the same order, its row carrying the
/// reconciler's claim and not the operator's.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a stop's first and only terminal write is not the observer's (replacement stop)"
)]
async fn a_replacement_stop_is_written_once_by_the_observer_in_the_pinned_order() {
    let dir = TempDir::new().expect("tempdir");
    let (node, ledger) = boot_with_ledger(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let predecessor = running_alloc(&node, ID).await;

    let reply = node.restart(ID).await;
    assert!(reply.ok(), "restart {ID}: {}", reply.raw);
    node.tick_until("the predecessor ends and a successor runs", || async {
        row_of(&node, ID, &predecessor).await.state.is_terminal()
            && node
                .alloc_rows(ID)
                .await
                .iter()
                .any(|row| row.alloc_id != predecessor && row.state == AllocState::Running)
    })
    .await;
    node.settle(30).await;

    assert_observer_order(&entries_of(&ledger, &predecessor), "replacement stop");
    let row = row_of(&node, ID, &predecessor).await;
    assert_eq!(row.state, AllocState::Terminated);
    assert_ne!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "a replacement stop carries the reconciler's claim, never an operator cause it did not intend"
    );
    node.shutdown().await;
}
