//! The composed cases that name API the accepted design adds and HEAD lacks: a store error on the
//! retire mutation (feature-delta section 5, scenario 2; gate G-1 failure projection) and the
//! termination history that outlives the retired rows (scenario 11; D1).
//!
//! CONTRACT_SHAPE: bounded-change. Tier: production composition in process (`Node`), the fault at
//! the driven observation port (`IssueFaultStore`). Placement: guest group `cgroup-default`.
//!
//! PENDING OWNER API. NOT declared in `terminal_alloc_retirement/mod.rs` (the activating step moves
//! this file up one directory, beside `composed_faults.rs`, and adds its `mod` line), for two reasons that name
//! API no test can reference before its step lands:
//!
//! 1. `a_failed_retirement_keeps_its_rows_and_the_next_evaluation_retires_them` needs the decorator
//!    to fail `ObservationStore::retire_allocations`. The decorator is
//!    `tests/common/issue_fault_store.rs` (the rest of its fixtures, `boot_with_faults`, the parked
//!    write and the failed `Pending` write, are written and compiled now). The step that adds
//!    `retire_allocations` to the trait adds to that file, in the same commit (the trait has no
//!    default, so the decorator cannot compile without the method): the field
//!    `pub fail_retire_allocations: AtomicBool` and
//!    ```ignore
//!    async fn retire_allocations(&self, alloc_ids: &BTreeSet<AllocationId>)
//!        -> Result<(), ObservationStoreError> {
//!        if self.fail_retire_allocations.load(Ordering::SeqCst) { return Err(fault()); }
//!        self.inner.retire_allocations(alloc_ids).await
//!    }
//!    ```
//!    and then adds the `mod` line here. Nothing else changes in the body.
//! 2. `the_termination_history_outlives_the_retired_rows` reads restart-history's
//!    `ObservationStore::workload_terminations` and the head's `incarnation`
//!    (restart-history `feature-delta.md` section 3.1, accepted 2026-12-30); it activates when that
//!    slice has landed (D1 gate, feature-delta section 12.1).
//!
//! The late writers (exit observer, probe), the orphan View key and the SVID failure total do not
//! need either API and are live in `../composed_faults.rs`.

use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{restart_until_running_at, tick_until_running_at};
use super::doubles::boot_with_faults;

const ID: &str = "retire-failure";
const RESTARTS: u32 = 3;

/// Outcome anchor: OUT-TAR-RETIRE-ERROR (boundary scenario 2; gate G-1 failure projection).
///
/// Given a Service restarted three times and the retire mutation failing at the store
/// When the loop runs, then the fault clears
/// Then no row was removed while it failed, and the next evaluation retired every superseded row
///      (the plan is recomputed from rows; nothing was lost or doubled).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_retirement_keeps_its_rows_and_the_next_evaluation_retires_them() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    faults.fail_retire_allocations.store(true, std::sync::atomic::Ordering::SeqCst);
    node.deploy_running_service(ID, 8080).await;
    for ordinal in 2..=(RESTARTS + 1) {
        restart_until_running_at(&node, ID, ordinal).await;
    }
    node.settle(60).await;
    assert_eq!(node.alloc_rows(ID).await.len(), 4, "a failing retirement removes no row");

    faults.fail_retire_allocations.store(false, std::sync::atomic::Ordering::SeqCst);
    node.settle(60).await;
    assert_eq!(
        node.alloc_rows(ID).await.len(),
        1,
        "the next evaluation retired every superseded row"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-DELIVERY-ORDER-GATE (boundary scenario 11; D1).
///
/// Given a Service restarted four times so four superseded rows were retired
/// When the termination history of the workload's incarnation is read through restart-history's accessor
/// Then it holds a record for every ended allocation (the newest ten), so the cause and count of a
///      retired allocation outlive its row.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_termination_history_outlives_the_retired_rows() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    for ordinal in 2..=5 {
        restart_until_running_at(&node, ID, ordinal).await;
    }
    node.settle(60).await;
    let head = node.head(ID).await.expect("the head");
    let records = node
        .obs()
        .workload_terminations(
            &overdrive_core::id::WorkloadId::new(ID).expect("id"),
            head.incarnation,
        )
        .await
        .expect("termination records read");
    assert_eq!(
        records.len(),
        4,
        "one record per ended allocation, whether or not its row survives"
    );
    let held = node.alloc_rows(ID).await;
    assert!(
        held.iter().filter(|row| row.state != AllocState::Running).count() < records.len(),
        "rows were retired"
    );
    tick_until_running_at(&node, ID, 5).await;
    node.shutdown().await;
}
