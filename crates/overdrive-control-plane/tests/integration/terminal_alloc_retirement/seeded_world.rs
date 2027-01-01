//! Seeded schedules over the production composition: restarts, crashes, lost launch dispatches,
//! late probe writes, deletes and redeploys in an order the seed picks, with the retirement
//! invariants checked after every operation (feature-delta sections 5 and 8). This is the seeded
//! coverage the design hands to `overdrive-sim`: the invariants below are the named safety and
//! liveness properties, run over the production composition (`run_server`) instead of an
//! `overdrive-sim` catalogue entry, because a catalogue entry is a public `Invariant` variant in
//! simulation source the feature-delta does not pin (`distill/wave-decisions.md`, ruling G3).
//!
//! Contract shape: bounded-change. Tier: production composition in process, the injected clock the
//! only time source; faults enter at driven ports (`SimDriver` exits, a failed `Pending` row write and
//! a late probe write at the decorated `ObservationStore`). A printed seed and the operation trace
//! reproduce a failure bit for bit (`splitmix64`, no other entropy).
//!
//! Invariants (each named after the decision it defends; the model's `Safety` conjunction plus its
//! liveness):
//! - `NoResurrection` (D4, D5, D11): an allocation whose row was seen and later absent holds no row
//!   of any family afterwards, whatever wrote late.
//! - `OrdinalNeverRegresses` (D2, D8): within an incarnation every newly seen allocation's ordinal
//!   exceeds every ordinal seen before it.
//! - `NoStopReEmission` (D6): no allocation is stopped twice (pruning a View marker of a live
//!   allocation would re-emit its stop).
//! - `DeletedHoldsNoRows` (D7): once the lifecycle reads `deleted`, the workload holds no row.
//! - `BoundedRows` (D2, D3), eventually (`rowsBoundedEventually`): after the schedule and a settle
//!   the workload holds exactly one row: no lease stands on this harness and the settled count basis
//!   is the current allocation, so nothing else is retained.
//! - `ViewWithinHeld` (D6), eventually: after the settle the persisted `workload-lifecycle` View
//!   names only held allocations.
//!
//! `Idle(n)` is the schedule's stutter: `n` injected ticks with no operator action, which is how the
//! loop gets to evaluate (the model's `EvaluateWL`/`EvaluateSL` are not the test's to schedule, the
//! runtime picks them); it is not a no-op action inserted to pad the trace.
//!
//! PENDING: `DeletedHoldsNoRows`, `BoundedRows` and `ViewWithinHeld` fail today (rows and keys are
//! never removed), and their failure message starts `retirement invariant violated`; the other
//! three are guards whose messages do not, so a regression in a guard fails the test instead of
//! satisfying its `should_panic`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::time::Duration;

use overdrive_core::id::AllocationId;
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::{Node, assert_delete_accepted};
use super::doubles::boot_with_faults;
use super::{ordinal_of, surviving_families, tick_until_running_at, workload_view};
use crate::integration::issue_fault_store::IssueFaultStore;

const ID: &str = "retire-world";
const OPERATIONS: usize = 16;
const SEEDS: [u64; 4] = [0x5eed_0001, 0x5eed_0002, 0x5eed_0003, 0x5eed_0004];

/// One `splitmix64` step: the whole of this test's entropy.
const fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Debug, Clone, Copy)]
enum Operation {
    Restart,
    CrashCurrent,
    /// A restart whose first `Pending` row write is lost at the store port.
    RestartWithLostDispatch,
    /// A probe task of a retired allocation writes its result late.
    LateProbe,
    Idle(u8),
    DeleteAndRedeploy,
}

fn pick(state: &mut u64) -> Operation {
    match next(state) % 14 {
        0..=3 => Operation::Restart,
        4..=5 => Operation::CrashCurrent,
        6 => Operation::RestartWithLostDispatch,
        7..=8 => Operation::LateProbe,
        9..=11 => Operation::Idle(1 + u8::try_from(next(state) % 8).expect("fits")),
        _ => Operation::DeleteAndRedeploy,
    }
}

/// What the invariants remember between operations.
#[derive(Default)]
struct Witness {
    /// Rows seen held and later absent; kept across a redeploy (ids are random and never reused).
    gone: BTreeSet<AllocationId>,
    held_before: BTreeSet<AllocationId>,
    /// Greatest ordinal seen in the current incarnation.
    max_ordinal: u32,
}

impl Witness {
    async fn observe(&mut self, node: &Node, seed: u64, trace: &[Operation]) {
        let rows = node.alloc_rows(ID).await;
        let held: BTreeSet<AllocationId> = rows.iter().map(|row| row.alloc_id.clone()).collect();
        for vanished in self.held_before.difference(&held) {
            self.gone.insert(vanished.clone());
        }
        assert!(
            self.gone.is_disjoint(&held),
            "NoResurrection: a retired allocation's row returned (seed {seed:#x}, trace {trace:?})"
        );
        for alloc in &self.gone {
            let families = surviving_families(node, alloc).await;
            assert!(
                families.is_empty(),
                "NoResurrection: retired allocation {alloc} holds {families:?} (seed {seed:#x}, \
                 trace {trace:?})"
            );
        }
        for row in &rows {
            if !self.held_before.contains(&row.alloc_id) {
                let ordinal = ordinal_of(row);
                assert!(
                    ordinal > self.max_ordinal,
                    "OrdinalNeverRegresses: ordinal {ordinal} after {} (seed {seed:#x}, trace {trace:?})",
                    self.max_ordinal
                );
                self.max_ordinal = ordinal;
            }
        }
        self.held_before = held;
        let mut stops: BTreeMap<AllocationId, usize> = BTreeMap::new();
        for stopped in node.driver.stop_calls() {
            *stops.entry(stopped).or_default() += 1;
        }
        assert!(
            stops.values().all(|count| *count == 1),
            "NoStopReEmission: an allocation was stopped more than once: {stops:?} (seed {seed:#x}, \
             trace {trace:?})"
        );
    }
}

async fn running_current(node: &Node) -> Option<AllocationId> {
    node.alloc_rows(ID)
        .await
        .into_iter()
        .filter(|row| row.state == AllocState::Running)
        .max_by_key(ordinal_of)
        .map(|row| row.alloc_id)
}

async fn greatest_ordinal(node: &Node) -> u32 {
    node.alloc_rows(ID).await.iter().map(ordinal_of).max().unwrap_or(0)
}

async fn run_schedule(seed: u64) {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = boot_with_faults(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let mut state = seed;
    let mut witness = Witness::default();
    let mut trace = Vec::new();
    witness.observe(&node, seed, &trace).await;

    for _ in 0..OPERATIONS {
        let operation = pick(&mut state);
        trace.push(operation);
        match operation {
            Operation::Restart => {
                if running_current(&node).await.is_some() {
                    let ordinal = greatest_ordinal(&node).await + 1;
                    let reply = node.restart(ID).await;
                    assert!(reply.ok(), "restart: {} (seed {seed:#x})", reply.raw);
                    tick_until_running_at(&node, ID, ordinal).await;
                }
            }
            Operation::RestartWithLostDispatch => {
                if running_current(&node).await.is_some() {
                    let before = greatest_ordinal(&node).await;
                    faults.fail_next_pending_row_write.store(true, Ordering::SeqCst);
                    let reply = node.restart(ID).await;
                    assert!(reply.ok(), "restart: {} (seed {seed:#x})", reply.raw);
                    node.tick_until("a replacement runs after the lost dispatch", || async {
                        node.alloc_rows(ID)
                            .await
                            .iter()
                            .any(|row| row.state == AllocState::Running && ordinal_of(row) > before)
                    })
                    .await;
                    faults.fail_next_pending_row_write.store(false, Ordering::SeqCst);
                }
            }
            Operation::CrashCurrent => {
                if let Some(current) = running_current(&node).await {
                    node.driver.inject_exit_after(
                        &current,
                        Duration::ZERO,
                        ExitKind::Crashed { exit_code: Some(3), signal: None },
                    );
                    node.tick_until("a crashed allocation is replaced or ends", || async {
                        running_current(&node).await.as_ref() != Some(&current)
                    })
                    .await;
                }
            }
            Operation::LateProbe => {
                if let Some(retired) = witness.gone.iter().next().cloned() {
                    write_late_probe(&node, &retired).await;
                }
            }
            Operation::Idle(ticks) => node.settle(usize::from(ticks)).await,
            Operation::DeleteAndRedeploy => delete_and_redeploy(&node, seed, &trace).await,
        }
        if matches!(operation, Operation::DeleteAndRedeploy) {
            witness.max_ordinal = 0;
        }
        witness.observe(&node, seed, &trace).await;
    }

    settle_and_check_liveness(&node, &faults, seed, &trace).await;
    node.shutdown().await;
}

async fn write_late_probe(node: &Node, retired: &AllocationId) {
    node.obs()
        .write_probe_result(ProbeResultRow {
            alloc_id: retired.clone(),
            probe_idx: ProbeIdx::new(0),
            role: ProbeRole::Liveness,
            status: ProbeStatus::Pass,
            last_observed_at_unix_ms: 1_000,
            run_seq: ProbeRunSeq::new(2).unwrap_or(ProbeRunSeq::FIRST),
            same_status_runs: SameStatusRuns::ONE,
        })
        .await
        .expect("a late probe write is accepted by the store port");
}

async fn delete_and_redeploy(node: &Node, seed: u64, trace: &[Operation]) {
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "the seeded world");
    node.tick_until_deleted(ID).await;
    let held = node.alloc_rows(ID).await.len();
    assert!(
        held == 0,
        "retirement invariant violated: DeletedHoldsNoRows, {held} rows held after the delete \
         completed (seed {seed:#x}, trace {trace:?})"
    );
    node.deploy_running_service(ID, 8080).await;
}

async fn settle_and_check_liveness(
    node: &Node,
    faults: &IssueFaultStore,
    seed: u64,
    trace: &[Operation],
) {
    assert!(
        !faults.fail_next_pending_row_write.load(Ordering::SeqCst),
        "a scheduled lost dispatch was armed and never consumed (seed {seed:#x}, trace {trace:?})"
    );
    node.settle(80).await;
    let held_ordinals: Vec<u32> = {
        let mut ordinals: Vec<u32> = node.alloc_rows(ID).await.iter().map(ordinal_of).collect();
        ordinals.sort_unstable();
        ordinals
    };
    assert!(
        held_ordinals.len() == 1,
        "retirement invariant violated: BoundedRows, the workload holds ordinals {held_ordinals:?} \
         after the schedule settled, exactly one row expected (seed {seed:#x}, trace {trace:?})"
    );
    let held: BTreeSet<AllocationId> =
        node.alloc_rows(ID).await.into_iter().map(|row| row.alloc_id).collect();
    let view = workload_view(node, ID).await;
    let stale: Vec<String> = view
        .restart_counts
        .keys()
        .chain(view.last_failure_seen_at.keys())
        .chain(view.issued_generation.keys())
        .filter(|alloc| !held.contains(*alloc))
        .map(ToString::to_string)
        .collect();
    assert!(
        stale.is_empty(),
        "retirement invariant violated: ViewWithinHeld, View keys {stale:?} name no held row \
         (seed {seed:#x}, trace {trace:?})"
    );
}

/// Outcome anchor: OUT-TAR-SEEDED-WORLD (feature-delta sections 5 and 8; boundary scenarios 1, 4, 5, 9).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service driven through a seed-chosen schedule of restarts, crashes, lost launch
///       dispatches, late probe writes, idles and deletes
/// When every operation completes
/// Then no retired row or row family reappears, ordinals only ascend within an incarnation, no
///      allocation is stopped twice, a deleted workload holds no row, and the held rows and View
///      keys are bounded once the schedule settles.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "retirement invariant violated")]
async fn the_retirement_invariants_hold_across_seeded_schedules() {
    for seed in SEEDS {
        run_schedule(seed).await;
    }
}
