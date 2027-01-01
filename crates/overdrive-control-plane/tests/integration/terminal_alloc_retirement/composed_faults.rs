//! Faults and late writers against the retirement, driven through the production composition
//! (feature-delta section 5, scenarios 4, 5 and 12; gates G-1 late success, G-2, G-4; D5, D6, D11,
//! D12).
//!
//! CONTRACT_SHAPE: bounded-change. Tier: production composition in process (`Node`). Faults enter at
//! driven ports only: a decorated `ObservationStore` (`IssueFaultStore`: fail the next `Pending` row
//! write, park an allocation-row write at the port), the `Ca` port (`SigningSwitch`), `SimDriver`
//! exits and the store's own write surface for a probe task that writes late. No row, View key or
//! total is seeded. Placement: guest group `cgroup-default`.
//!
//! Every test here compiles against HEAD and is RED today for the reason its `should_panic` names;
//! the cases that need API the design adds (`retire_allocations`, restart-history's termination
//! accessor) are in `pending_owner_api/composed_failure.rs`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::doubles::{boot_with_faults, boot_with_signing_switch};
use super::{
    held_ids, held_ordinals, ordinal_of, restart_until_running_at, surviving_families,
    tick_until_parked, workload_view,
};

const ID: &str = "retire-fault";
const SETTLE_TICKS: usize = 60;

/// Outcome anchor: OUT-TAR-LATE-OBSERVER (boundary scenario 4; gate G-4; D5).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose current allocation crashed, the exit observer's row write for it parked at
///       the port after the observer read the row, and the operator then replaced the allocation
/// When the loop has retired the superseded allocation and the observer's write is released
/// Then the store answered the write as a no-op, and no row, occurrence, probe row or SVID-status
///      row exists for that allocation afterwards.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "was not retired before the observer's late write")]
async fn an_exit_observer_write_over_a_retired_allocation_is_a_no_op() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let first =
        node.alloc_rows(ID).await.into_iter().next().expect("the first allocation").alloc_id;
    let observer_write = {
        let first = first.clone();
        faults.park_next_lifecycle_write_where(move |row| {
            row.alloc_id == first && row.state == AllocState::Failed
        })
    };
    node.driver.inject_exit_after(
        &first,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );
    tick_until_parked(
        &node,
        &observer_write,
        "the exit observer's write for the crashed allocation",
    )
    .await;

    restart_until_running_at(&node, ID, 2).await;
    node.settle(SETTLE_TICKS).await;
    assert!(
        !held_ids(&node, ID).await.contains(&first),
        "the superseded allocation {first} was not retired before the observer's late write"
    );

    observer_write.release();
    let answer = tokio::time::timeout(Duration::from_secs(10), observer_write.completed())
        .await
        .expect("the released write returned");
    assert_eq!(answer, Ok(None), "the late write over a retired row is answered as a no-op");
    node.settle(30).await;
    assert_eq!(
        surviving_families(&node, &first).await,
        Vec::<&str>::new(),
        "a retired allocation stays retired after the observer's late write"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-LATE-PROBE (boundary scenario 4; D11; gate G-1 late success).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose first allocation was replaced and retired
/// When a probe task of that allocation writes its result after the retirement
/// Then no probe row exists for the retired allocation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "was not retired before the late probe result")]
async fn a_probe_result_written_after_retirement_leaves_no_probe_row() {
    let dir = TempDir::new().expect("tempdir");
    let (node, _faults) = boot_with_faults(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let first =
        node.alloc_rows(ID).await.into_iter().next().expect("the first allocation").alloc_id;
    restart_until_running_at(&node, ID, 2).await;
    node.settle(SETTLE_TICKS).await;
    assert!(
        !held_ids(&node, ID).await.contains(&first),
        "the superseded allocation {first} was not retired before the late probe result"
    );

    node.obs()
        .write_probe_result(ProbeResultRow {
            alloc_id: first.clone(),
            probe_idx: ProbeIdx::new(0),
            role: ProbeRole::Liveness,
            status: ProbeStatus::Pass,
            last_observed_at_unix_ms: 7_000,
            run_seq: ProbeRunSeq::new(9).unwrap_or(ProbeRunSeq::FIRST),
            same_status_runs: SameStatusRuns::ONE,
        })
        .await
        .expect("the late probe write is accepted as a no-op");
    assert!(
        node.obs().list_probe_results_for_alloc(&first).await.expect("probe read").is_empty(),
        "a late probe result created a row for a retired allocation"
    );
    node.settle(30).await;
    assert_eq!(surviving_families(&node, &first).await, Vec::<&str>::new());
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-ORPHAN-KEY (boundary scenario 5; gate G-2; D6).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose next `Pending` row write fails once at the driven port, so the restart's
///       successor id is issued and persisted in the View but its dispatch never stored a row
/// When the loop recovers and a replacement runs
/// Then the persisted `workload-lifecycle` View names no allocation that no row holds: the orphan
///      key of the lost dispatch is pruned.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "an orphan View key outlived the lost dispatch")]
async fn a_lost_launch_dispatch_leaves_no_orphan_view_key() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    faults.fail_next_pending_row_write.store(true, Ordering::SeqCst);
    let reply = node.restart(ID).await;
    assert!(reply.ok(), "restart {ID}: {}", reply.raw);
    node.tick_until("a replacement allocation runs after the lost dispatch", || async {
        node.alloc_rows(ID)
            .await
            .iter()
            .any(|row| row.state == AllocState::Running && ordinal_of(row) >= 2)
    })
    .await;
    node.settle(SETTLE_TICKS).await;
    assert!(
        !faults.fail_next_pending_row_write.load(Ordering::SeqCst),
        "the lost dispatch never happened: the Pending row write was not failed"
    );

    let held = held_ids(&node, ID).await;
    let view = workload_view(&node, ID).await;
    let orphans: Vec<String> = view
        .restart_counts
        .keys()
        .chain(view.last_failure_seen_at.keys())
        .chain(view.issued_generation.keys())
        .filter(|alloc| !held.contains(*alloc))
        .map(ToString::to_string)
        .collect();
    assert!(
        orphans.is_empty(),
        "an orphan View key outlived the lost dispatch: {orphans:?} (held ordinals {:?})",
        held_ordinals(&node, ID).await
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-SVID-FAILURES-SURVIVE (boundary scenario 12; D12, ADR-0449).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service that crash-looped through a CA outage (every launch failed closed and each failed
///       issuance was recorded), then the outage ended and the operator restarted it
/// When `GET /v1/allocs?job=<id>` is read
/// Then `retired_svid_issue_failures` plus the held rows' own counts equals the issuances the CA
///      refused (the ground truth at the driven port), a later evaluation folds nothing twice, a
///      workload that never failed carries no total, and a redeclared id reports no total.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "superseded allocations' failures were not moved into the workload total"
)]
async fn retired_allocations_failure_counts_survive_in_the_workload_total() {
    let dir = TempDir::new().expect("tempdir");
    let (node, signing) = boot_with_signing_switch(&dir).await;
    signing.fail();
    let reply = node.submit_service(ID, 8080).await;
    assert!(reply.ok(), "submit {ID}: {}", reply.raw);
    node.tick_until("the restart budget is exhausted during the CA outage", || async {
        node.restart_budget(ID).await.is_some_and(|(_, exhausted)| exhausted)
    })
    .await;
    signing.recover();
    let next = held_ordinals(&node, ID).await.last().copied().expect("a row") + 1;
    restart_until_running_at(&node, ID, next).await;
    node.settle(SETTLE_TICKS).await;

    let recorded = signing.refused_issuances();
    assert!(recorded > 1, "the outage refused several issuances: {recorded}");
    let body = node.describe_lifecycle(ID).await.body;
    let retired =
        body.get("retired_svid_issue_failures").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let held: u64 = body["rows"].as_array().map_or(0, |rows| {
        rows.iter()
            .filter_map(|row| row.get("svid_issue_failures").and_then(serde_json::Value::as_u64))
            .sum()
    });
    assert_eq!(
        retired + held,
        recorded,
        "every refused issuance is counted once: retired {retired}, held {held}"
    );
    assert!(
        retired > 0,
        "superseded allocations' failures were not moved into the workload total (held rows {:?})",
        held_ordinals(&node, ID).await
    );

    node.settle(SETTLE_TICKS).await;
    let again = node.describe_lifecycle(ID).await.body;
    assert_eq!(
        again.get("retired_svid_issue_failures"),
        body.get("retired_svid_issue_failures"),
        "a later evaluation folds nothing twice"
    );

    node.deploy_running_service("retire-quiet", 8081).await;
    node.settle(SETTLE_TICKS).await;
    assert!(
        node.describe_lifecycle("retire-quiet")
            .await
            .body
            .get("retired_svid_issue_failures")
            .is_none(),
        "a workload with no failure carries no total"
    );

    let accepted = node.delete(ID, false).await;
    assert!(accepted.ok(), "delete accepted: {}", accepted.raw);
    node.tick_until_deleted(ID).await;
    node.deploy_running_service(ID, 8080).await;
    assert!(
        node.describe_lifecycle(ID).await.body.get("retired_svid_issue_failures").is_none(),
        "a redeclared id starts at zero"
    );
    node.shutdown().await;
}
