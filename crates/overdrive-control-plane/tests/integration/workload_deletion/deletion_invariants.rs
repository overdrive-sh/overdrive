//! Invariants of the delete over a Service: it survives a `serve` crash at every
//! stage and never reads `deleted` while anything is still held (checked at every
//! observation point), and it touches nothing another workload owns.
//!
//! Tier 1: production composition (`Node`), the injected clock advanced by the
//! test. The crash schedule is derived from its seed alone (`SimEntropy`, a
//! seeded `StdRng` behind the `Entropy` port) and printed with the seed on
//! failure, so a failing run reproduces. The faults enter through driven ports:
//! the allocator's durable delete at the intent store, the dataplane's update
//! failure. Nothing is seeded by hand.
//!
//! Randomised schedules of ticks, restarts and faults are the conformance
//! driver's (`quint_wd_randomized` and the named runs of `wd_conf`, which
//! compare the projected state with the spec's `Safety` at every step); there is
//! no hand-rolled schedule explorer here. The volume part of the honest-state
//! invariant belongs to `erase_volumes.rs`.

use std::collections::BTreeMap;

use overdrive_core::aggregate::lineage::LifecyclePhase;
use overdrive_core::traits::dataplane::DataplaneError;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{
    Node, Universe, assert_delete_accepted, assert_same_universe, hex_of, remaining_of,
    vip_entry_key,
};

/// The seeds each seeded test runs; printed on every run.
const SEEDS: [u64; 3] = [211_001, 211_002, 211_003];
/// Ticks the world may take to reach `deleted` once every fault has stopped
/// (the resync pass is 300 ticks of the injected clock).
const LIVENESS_TICKS: usize = 1_500;
const ID: &str = "dns-resolver";

async fn deploy(node: &Node) {
    node.deploy_running_service_with(ID, &[(53, "udp")]).await;
}

/// What the world holds on behalf of the workload, observed through ports.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per held resource, printed on failure")]
struct Held {
    live_allocation: bool,
    allocator_entry: bool,
    frontend: bool,
    dataplane: bool,
}

impl Held {
    const fn any(&self) -> bool {
        self.live_allocation || self.allocator_entry || self.frontend || self.dataplane
    }
}

async fn held(
    node: &Node,
    vip_entries_at_start: &BTreeMap<String, bytes::Bytes>,
    vip: Option<std::net::Ipv4Addr>,
) -> Held {
    let live_allocation = node.alloc_rows(ID).await.iter().any(|row| {
        matches!(row.state, AllocState::Pending | AllocState::Running | AllocState::Draining)
    });
    let allocator_entry = !vip_entries_at_start.is_empty()
        && node.allocator_entries().await.keys().any(|key| vip_entries_at_start.contains_key(key));
    Held {
        live_allocation,
        allocator_entry,
        frontend: node.frontend_of(ID).is_some(),
        dataplane: vip.is_some_and(|vip| node.dataplane_holds(vip)),
    }
}

/// The honest-state check at one observation point.
async fn check_honest_state(
    node: &Node,
    entries: &BTreeMap<String, bytes::Bytes>,
    vip: Option<std::net::Ipv4Addr>,
    context: &str,
) {
    let head_deleted = node
        .head(ID)
        .await
        .is_some_and(|head| matches!(head.phase, LifecyclePhase::Deleted { .. }));
    let reads_deleted = node.lifecycle_state(ID).await.as_deref() == Some("deleted");
    assert_eq!(
        head_deleted, reads_deleted,
        "describe and the head disagree about whether the workload is deleted ({context})"
    );
    if head_deleted || reads_deleted {
        let held = held(node, entries, vip).await;
        assert!(
            !held.any(),
            "the workload reads deleted (and its id is deployable) while something is still held: {held:?} ({context})"
        );
    }
}

/// The distinct `remaining` lists the world shows, in order, observed per tick.
struct StageWatch {
    seen: Vec<Vec<String>>,
}

impl StageWatch {
    const fn new() -> Self {
        Self { seen: Vec::new() }
    }

    async fn observe(&mut self, node: &Node) -> bool {
        let Some(lifecycle) = node.lifecycle(ID).await else { return false };
        let remaining = remaining_of(&lifecycle);
        if self.seen.last() != Some(&remaining) {
            self.seen.push(remaining);
            return true;
        }
        false
    }
}

async fn crash_at_each_stage(test: &str) {
    const CRASH_POINTS: usize = 5;
    for seed in SEEDS.iter().take(2).copied() {
        for crash_point in 0..CRASH_POINTS {
            let entropy = SimEntropy::new(seed + crash_point as u64);
            let dataplane_refusals = entropy.u64() % 3;
            let fault_window = entropy.u64().is_multiple_of(2);
            let context = format!(
                "seed={seed} crash_point={crash_point} dataplane_refusals={dataplane_refusals} allocator_fault={fault_window}"
            );
            eprintln!("workload-deletion crash-at-stage {context}");
            let dir = TempDir::new().expect("tempdir");
            let node = Node::boot(&dir).await;
            deploy(&node).await;
            let entries = node.allocator_entries().await;
            let vip = node.programmed_vips().first().copied();
            for _ in 0..dataplane_refusals {
                node.dataplane.script_update_service_failure(DataplaneError::Busy);
            }
            node.faults.fail_allocator_deletes(fault_window);

            let accepted = node.delete(ID, false).await;
            assert_delete_accepted(&accepted, test);
            let mut watch = StageWatch::new();
            let mut changes = 0;
            let mut ticks = 0;
            while changes < crash_point && ticks < 400 {
                node.tick().await;
                ticks += 1;
                if watch.observe(&node).await {
                    changes += 1;
                }
                if node.lifecycle_state(ID).await.as_deref() == Some("deleted") {
                    break;
                }
            }

            let rebooted = node.reboot_frozen(&dir).await;
            check_honest_state(&rebooted, &entries, vip, &context).await;
            let mut deleted = false;
            for _ in 0..LIVENESS_TICKS {
                rebooted.tick().await;
                check_honest_state(&rebooted, &entries, vip, &context).await;
                if rebooted.lifecycle_state(ID).await.as_deref() == Some("deleted") {
                    deleted = true;
                    break;
                }
            }
            assert!(
                deleted,
                "the restarted node did not finish the delete within {LIVENESS_TICKS} ticks without operator action ({context}); stages seen {:?}",
                watch.seen
            );
            let held = held(&rebooted, &entries, vip).await;
            assert!(!held.any(), "the finished delete left something held: {held:?} ({context})");
            rebooted.shutdown().await;
        }
    }
}

/// Outcome anchor: OUT-WD-CRASH-AT-EACH-STAGE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a delete of a Running Service accepted, with a seeded number of
///   refused dataplane updates and a seeded allocator-delete failure window,
///   and `serve` goes down after the n-th change of the remaining stages
/// When `serve` boots again over the same state
/// Then the delete finishes with no operator action, and nothing (allocation,
///      allocator entry, frontend address, dataplane entry) is left held.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot)"
)]
async fn a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot() {
    Box::pin(crash_at_each_stage(
        "a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot",
    ))
    .await;
}

// ---- D13: deleting one workload touches nothing another owns --------------

const TARGET: &str = "svc-target";
const OTHER_SERVICE: &str = "svc-other";
const OTHER_JOB: &str = "job-other";

/// Everything the other workloads own, read through ports, with the target's
/// own entries removed.
#[derive(Debug, PartialEq, Eq)]
struct OthersUniverse {
    stored: Universe,
    allocator_entries: BTreeMap<String, bytes::Bytes>,
    frontends: BTreeMap<String, std::net::Ipv4Addr>,
    dataplane: BTreeMap<String, String>,
    backend_rows: Vec<String>,
}

async fn others_universe(
    node: &Node,
    target_entry_key: &[u8],
    target_vip: std::net::Ipv4Addr,
) -> OthersUniverse {
    let mut stored = node.universe().await.without_workload(TARGET);
    stored.intent.remove(&String::from_utf8_lossy(target_entry_key).into_owned());
    let mut allocator_entries = node.allocator_entries().await;
    allocator_entries.remove(&hex_of(target_entry_key));
    let mut backend_rows: Vec<String> = node
        .service_backend_rows()
        .await
        .into_iter()
        .filter(|row| row.vip != target_vip)
        .map(|row| format!("{} {} {:?}", row.service_id, row.vip, row.backends))
        .collect();
    backend_rows.sort();
    let target_name = format!("{TARGET}.");
    OthersUniverse {
        stored,
        allocator_entries,
        frontends: node
            .frontend_snapshot()
            .into_iter()
            .filter(|(name, _)| !name.starts_with(&target_name))
            .collect(),
        dataplane: node
            .dataplane_snapshot()
            .into_iter()
            .filter(|(key, value)| {
                *key != format!("service/{target_vip}") && *value != target_vip.to_string()
            })
            .collect(),
        backend_rows,
    }
}

/// Outcome anchor: OUT-WD-OTHERS-UNTOUCHED (D13)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given three workloads through the production composition: the Service to
///   delete, a second Service holding the other VIP, and a Job
/// When the operator deletes the first Service, with an allocator-delete
///   failure window and refused dataplane updates along the way
/// Then at every tick of the teardown and at completion, everything the other
///      workloads own (heads, bodies, siblings, revision rows, allocator
///      entries, frontend addresses, dataplane entries, `service_backends`
///      rows, allocation rows) equals what it was before the delete.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (deleting_one_workload_touches_nothing_another_workload_owns_at_any_stage)"
)]
async fn deleting_one_workload_touches_nothing_another_workload_owns_at_any_stage() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let target = node.deploy_running_service_with(TARGET, &[(53, "udp")]).await;
    let target_vip: std::net::Ipv4Addr = target
        .text("vip")
        .and_then(|vip| vip.parse().ok())
        .expect("the Service submit echoes its VIP");
    node.deploy_running_service_with(OTHER_SERVICE, &[(8080, "tcp")]).await;
    node.deploy_running_job(OTHER_JOB).await;
    node.settle(30).await;
    let target_entry_key =
        vip_entry_key(target.text("spec_digest").expect("the submit echoes its spec digest"));
    assert!(
        node.allocator_entries().await.contains_key(&hex_of(&target_entry_key)),
        "harness precondition: the target holds its allocator entry"
    );
    let before = others_universe(&node, &target_entry_key, target_vip).await;
    for _ in 0..2 {
        node.dataplane.script_update_service_failure(DataplaneError::Busy);
    }
    node.faults.fail_allocator_deletes(true);

    let accepted = node.delete(TARGET, false).await;
    assert_delete_accepted(
        &accepted,
        "deleting_one_workload_touches_nothing_another_workload_owns_at_any_stage",
    );
    for tick in 0..120 {
        node.tick().await;
        let during = others_universe(&node, &target_entry_key, target_vip).await;
        assert_same_universe(
            &before.stored,
            &during.stored,
            &format!("tick {tick}: stored state of the others"),
        );
        assert_eq!(
            before, during,
            "tick {tick}: another workload's state changed during the delete"
        );
    }
    node.faults.fail_allocator_deletes(false);
    node.tick_until_deleted(TARGET).await;
    let after = others_universe(&node, &target_entry_key, target_vip).await;
    assert_eq!(before, after, "another workload's state changed by the completed delete");
    assert_eq!(node.running_count(OTHER_SERVICE).await, 1, "the other Service is still Running");
    assert_eq!(node.running_count(OTHER_JOB).await, 1, "the other Job is still Running");
    node.shutdown().await;
}
