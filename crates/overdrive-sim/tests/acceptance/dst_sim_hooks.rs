//! Contracts of the sim fault hooks the swarm fires (ADR-0394, ADR-0395): the gossip router's
//! loss, reorder, stall and heal hooks, and the sim-only clearing hooks of the persistent fault
//! classes.
//!
//! Every test drives the hook through the cluster or port API the production owners use and
//! observes through the adapter's own readers (`alloc_status_snapshot`, the subscription
//! stream, the `Vmm`/`VmHostState` ports), never through a field. Evidence tier: Tier 1,
//! in-process acceptance on a logical clock (layer 2), default lane. The convergence property is
//! a proptest over arbitrary fault sequences.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::{NonZeroU8, NonZeroU16, NonZeroU32};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use overdrive_core::SpiffeId;
use overdrive_core::UnixInstant;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::dataplane::ServiceFrontend;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::dataplane::fingerprint::fingerprint;
use overdrive_core::guest_transport::{GUEST_CID_BASE, GuestCid};
use overdrive_core::id::ServiceVip;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::ProgrammedServiceView;
use overdrive_core::traits::dataplane::{Backend, Dataplane, DataplaneError};
use overdrive_core::traits::driver::ConfinementControl;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationRow, ObservationStore,
    ObservationStoreError, SubscriptionEvent, TransitionSource,
};
use overdrive_core::traits::vm_host_state::VmHostState;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::config::{
    Gid, HostArch, KernelCmdline, KernelImage, MemoryPlan, RootfsPlan, VmConfig, VmConfinement,
    VmRunDir, VmmIdentity,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::observation_store::{
    SimObservationCluster, SimObservationStore, check_lww_convergence,
};
use overdrive_sim::{SimVmHostState, SimVmm};
use overdrive_testing::placement;
use proptest::prelude::*;

placement!(host_pure);

const GOSSIP_DELAY: Duration = Duration::from_millis(50);
const PAST_DELAY: Duration = Duration::from_millis(60);

fn node(name: &str) -> NodeId {
    NodeId::from_str(name).expect("valid node id")
}

fn alloc(name: &str) -> AllocationId {
    AllocationId::from_str(name).expect("valid alloc id")
}

const fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("non-zero")
}

fn cluster(names: &[&str]) -> SimObservationCluster {
    SimObservationStore::cluster_builder()
        .peers(names.iter().map(|n| node(n)))
        .gossip_delay(GOSSIP_DELAY)
        .build()
}

fn row(alloc_name: &str, writer: &str, counter: u64) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc(alloc_name),
        workload_id: WorkloadId::from_str("payments").expect("valid workload id"),
        node_id: node(writer),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter, writer: node(writer) },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
    }
}

async fn write(cluster: &SimObservationCluster, at: &str, alloc_name: &str, counter: u64) {
    cluster
        .peer(&node(at))
        .write_alloc_lifecycle(row(alloc_name, at, counter), TransitionSource::Reconciler)
        .await
        .expect("a local write is accepted");
}

fn held(cluster: &SimObservationCluster, at: &str) -> Vec<String> {
    cluster.peer(&node(at)).alloc_status_snapshot().keys().map(ToString::to_string).collect()
}

/// Subscribe on `at` before any traffic; the returned closure drains the accepted rows seen so
/// far, in the order the peer applied them.
async fn watch(cluster: &SimObservationCluster, at: &str) -> impl FnMut() -> Vec<String> {
    let mut stream = cluster.peer(&node(at)).subscribe_all_events().await.expect("subscribe");
    move || {
        let mut seen = Vec::new();
        while let Some(Some(event)) = stream.next().now_or_never() {
            if let SubscriptionEvent::Row(ObservationRow::AllocStatus(row)) = event {
                seen.push(row.alloc_id.to_string());
            }
        }
        seen
    }
}

// ---------------------------------------------------------------------------
// lose_pending
// ---------------------------------------------------------------------------

/// ADR-0395. Fault: two of three pending deliveries on `a -> b` are withheld. Oracle: the rows each
/// peer holds after the delivery window (the other link is untouched, time does not undo the loss);
/// after `heal_all` the withheld rows are re-offered oldest first, after the one that was
/// delivered. Asking to lose more than is pending withholds everything pending and no more, and
/// losing with nothing pending arms nothing for later. CONTRACT_SHAPE: bounded-change (only the
/// named link's pending deliveries change).
#[tokio::test(flavor = "current_thread")]
async fn losing_pending_deliveries_withholds_the_oldest_on_the_named_link_until_heal_all() {
    let cluster = cluster(&["node-a", "node-b", "node-c"]);
    let mut seen_on_b = watch(&cluster, "node-b").await;
    for (i, name) in ["alloc-1", "alloc-2", "alloc-3"].into_iter().enumerate() {
        write(&cluster, "node-a", name, i as u64 + 1).await;
    }

    cluster.lose_pending(&node("node-a"), &node("node-b"), nz(2)).await;
    cluster.advance(PAST_DELAY).await;
    cluster.advance(PAST_DELAY).await;

    assert_eq!(held(&cluster, "node-b"), vec!["alloc-3"], "the two oldest never reach b");
    assert_eq!(
        held(&cluster, "node-c"),
        vec!["alloc-1", "alloc-2", "alloc-3"],
        "a -> c is untouched"
    );
    assert_eq!(
        held(&cluster, "node-a"),
        vec!["alloc-1", "alloc-2", "alloc-3"],
        "local writes stay"
    );

    cluster.heal_all().await;
    cluster.advance(PAST_DELAY).await;

    assert_eq!(held(&cluster, "node-b"), vec!["alloc-1", "alloc-2", "alloc-3"]);
    assert_eq!(
        seen_on_b(),
        vec!["alloc-3", "alloc-1", "alloc-2"],
        "the withheld rows are re-offered oldest first, after the one that was delivered"
    );

    let over_ask = cluster_of_two();
    write(&over_ask, "node-a", "alloc-1", 1).await;
    over_ask.lose_pending(&node("node-a"), &node("node-b"), nz(5)).await;
    over_ask.advance(PAST_DELAY).await;
    assert_eq!(held(&over_ask, "node-b"), Vec::<String>::new(), "everything pending is withheld");

    let nothing_pending = cluster_of_two();
    nothing_pending.lose_pending(&node("node-a"), &node("node-b"), nz(3)).await;
    write(&nothing_pending, "node-a", "alloc-1", 1).await;
    nothing_pending.advance(PAST_DELAY).await;
    assert_eq!(held(&nothing_pending, "node-b"), vec!["alloc-1"], "nothing was armed for later");
}

fn cluster_of_two() -> SimObservationCluster {
    cluster(&["node-a", "node-b"])
}

// ---------------------------------------------------------------------------
// reorder_pending
// ---------------------------------------------------------------------------

/// The order in which `node-b` applies `writes` offered on `a -> b`, with `reorder_pending` of the
/// given window called before the writes (`before`) and/or after them (`after`).
async fn applied_on_b(writes: &[&str], before: Option<u32>, after: Option<u32>) -> Vec<String> {
    let cluster = cluster_of_two();
    let mut on_b = watch(&cluster, "node-b").await;
    if let Some(window) = before {
        cluster.reorder_pending(&node("node-a"), &node("node-b"), nz(window)).await;
    }
    for (i, name) in writes.iter().enumerate() {
        write(&cluster, "node-a", name, i as u64 + 1).await;
    }
    if let Some(window) = after {
        cluster.reorder_pending(&node("node-a"), &node("node-b"), nz(window)).await;
    }
    cluster.advance(PAST_DELAY).await;
    on_b()
}

/// ADR-0395. Fault: the pending deliveries on `a -> b` are reordered. Oracle: the order in which
/// each peer applies them: `b` sees the window reversed, `c` sees enqueue order; a window smaller
/// than the pending count reverses only the oldest `window` deliveries; a window of one changes
/// nothing, and a reorder with nothing pending arms nothing for later. CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread")]
async fn reordering_pending_deliveries_reverses_the_window_on_the_named_link_only() {
    let cluster = cluster(&["node-a", "node-b", "node-c"]);
    let mut on_b = watch(&cluster, "node-b").await;
    let mut on_c = watch(&cluster, "node-c").await;
    for (i, name) in ["alloc-1", "alloc-2", "alloc-3"].into_iter().enumerate() {
        write(&cluster, "node-a", name, i as u64 + 1).await;
    }

    cluster.reorder_pending(&node("node-a"), &node("node-b"), nz(3)).await;
    cluster.advance(PAST_DELAY).await;

    assert_eq!(on_b(), vec!["alloc-3", "alloc-2", "alloc-1"], "b sees the window reversed");
    assert_eq!(on_c(), vec!["alloc-1", "alloc-2", "alloc-3"], "c sees enqueue order");
    assert_eq!(
        applied_on_b(&["alloc-1", "alloc-2", "alloc-3"], None, Some(2)).await,
        vec!["alloc-2", "alloc-1", "alloc-3"],
        "only the oldest two are reversed"
    );
    assert_eq!(
        applied_on_b(&["alloc-1", "alloc-2"], None, Some(1)).await,
        vec!["alloc-1", "alloc-2"],
        "a window of one is a no-op"
    );
    assert_eq!(
        applied_on_b(&["alloc-1", "alloc-2", "alloc-3"], Some(4), None).await,
        vec!["alloc-1", "alloc-2", "alloc-3"],
        "a reorder with nothing pending arms nothing for later"
    );
}

// ---------------------------------------------------------------------------
// stall / unstall
// ---------------------------------------------------------------------------

/// ADR-0395. Fault: node b stalls. Oracle: while stalled b applies nothing incoming, emits nothing
/// outgoing, and keeps its own local write; after `unstall` the queued traffic flows, in order.
/// Stalling an idle node changes nothing observable until traffic arrives, and that traffic waits.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread")]
async fn a_stalled_node_applies_and_emits_nothing_but_keeps_its_local_writes() {
    let cluster = cluster(&["node-a", "node-b", "node-c"]);
    let mut on_a = watch(&cluster, "node-a").await;
    cluster.stall(&node("node-b")).await;

    write(&cluster, "node-a", "alloc-in", 1).await;
    write(&cluster, "node-b", "alloc-out-1", 2).await;
    write(&cluster, "node-b", "alloc-out-2", 3).await;
    cluster.advance(PAST_DELAY).await;

    assert_eq!(
        held(&cluster, "node-b"),
        vec!["alloc-out-1", "alloc-out-2"],
        "b applied nothing incoming"
    );
    assert_eq!(held(&cluster, "node-c"), vec!["alloc-in"], "b emitted nothing outgoing");
    assert_eq!(held(&cluster, "node-a"), vec!["alloc-in"]);
    assert_eq!(
        on_a(),
        vec!["alloc-in"],
        "a's stream holds only its own local write: nothing arrived from the stalled b"
    );

    cluster.unstall(&node("node-b")).await;
    cluster.advance(PAST_DELAY).await;

    assert_eq!(held(&cluster, "node-b"), vec!["alloc-in", "alloc-out-1", "alloc-out-2"]);
    assert_eq!(held(&cluster, "node-c"), vec!["alloc-in", "alloc-out-1", "alloc-out-2"]);
    assert_eq!(
        on_a(),
        vec!["alloc-out-1", "alloc-out-2"],
        "b's queued traffic reaches a after the unstall, in the order b wrote it"
    );

    let idle = cluster_of_two();
    write(&idle, "node-a", "alloc-1", 1).await;
    idle.advance(PAST_DELAY).await;
    let before = (held(&idle, "node-a"), held(&idle, "node-b"));
    idle.stall(&node("node-b")).await;
    idle.advance(PAST_DELAY).await;
    assert_eq!((held(&idle, "node-a"), held(&idle, "node-b")), before);
    write(&idle, "node-a", "alloc-2", 2).await;
    idle.advance(PAST_DELAY).await;
    assert_eq!(held(&idle, "node-b"), vec!["alloc-1"], "traffic to a stalled node waits");
}

// ---------------------------------------------------------------------------
// Convergence after heal_all
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum GossipOp {
    Write { at: usize, alloc: usize, counter: u64 },
    Partition { a: usize, b: usize },
    Repair { a: usize, b: usize },
    Lose { from: usize, to: usize, messages: u32 },
    Reorder { from: usize, to: usize, window: u32 },
    Stall { at: usize },
    Unstall { at: usize },
    Advance { millis: u64 },
}

fn gossip_op() -> impl Strategy<Value = GossipOp> {
    let peer = 0..3_usize;
    prop_oneof![
        (peer.clone(), 0..4_usize, 1..6_u64).prop_map(|(at, alloc, counter)| GossipOp::Write {
            at,
            alloc,
            counter
        }),
        (peer.clone(), peer.clone()).prop_map(|(a, b)| GossipOp::Partition { a, b }),
        (peer.clone(), peer.clone()).prop_map(|(a, b)| GossipOp::Repair { a, b }),
        (peer.clone(), peer.clone(), 1..4_u32).prop_map(|(from, to, messages)| GossipOp::Lose {
            from,
            to,
            messages
        }),
        (peer.clone(), peer.clone(), 1..4_u32).prop_map(|(from, to, window)| GossipOp::Reorder {
            from,
            to,
            window
        }),
        peer.clone().prop_map(|at| GossipOp::Stall { at }),
        peer.prop_map(|at| GossipOp::Unstall { at }),
        (1..120_u64).prop_map(|millis| GossipOp::Advance { millis }),
    ]
}

/// ADR-0395 observable invariant. Fault: any sequence of writes, partitions, losses, reorders,
/// stalls and time, with counters that may repeat across writers (only an equal counter and
/// writer pair is ambiguous, so none is written twice). Recovery: `heal_all` and a drain. Oracle:
/// every peer's rows equal the last-write-wins merge of all rows ever written. CONTRACT_SHAPE: bounded-change.
#[test]
fn after_heal_all_and_a_drain_every_peer_holds_the_last_write_wins_merge_of_every_write() {
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(64));
    let ops = proptest::collection::vec(gossip_op(), 1..24);
    let outcome = runner.run(&ops, |ops| {
        runtime.block_on(async {
            let names = ["node-a", "node-b", "node-c"];
            let cluster = cluster(&names);
            let mut used: BTreeSet<(u64, usize)> = BTreeSet::new();
            let mut merged: BTreeMap<String, (u64, String)> = BTreeMap::new();
            for op in ops {
                match op {
                    // The same counter may come from two different writers; only an equal
                    // (counter, writer) pair is ambiguous, so a repeated pair is not written.
                    GossipOp::Write { at, alloc: which, counter } if used.insert((counter, at)) => {
                        let name = format!("alloc-{which}");
                        write(&cluster, names[at], &name, counter).await;
                        let stamp = (counter, names[at].to_owned());
                        if merged.get(&name).is_none_or(|held| stamp > *held) {
                            merged.insert(name, stamp);
                        }
                    }
                    GossipOp::Partition { a, b } if a != b => {
                        cluster.partition(&node(names[a]), &node(names[b])).await;
                    }
                    GossipOp::Repair { a, b } if a != b => {
                        cluster.repair(&node(names[a]), &node(names[b])).await;
                    }
                    GossipOp::Lose { from, to, messages } if from != to => {
                        cluster
                            .lose_pending(&node(names[from]), &node(names[to]), nz(messages))
                            .await;
                    }
                    GossipOp::Reorder { from, to, window } if from != to => {
                        cluster
                            .reorder_pending(&node(names[from]), &node(names[to]), nz(window))
                            .await;
                    }
                    GossipOp::Stall { at } => cluster.stall(&node(names[at])).await,
                    GossipOp::Unstall { at } => cluster.unstall(&node(names[at])).await,
                    GossipOp::Advance { millis } => {
                        cluster.advance(Duration::from_millis(millis)).await;
                    }
                    _ => {}
                }
            }

            cluster.heal_all().await;
            cluster.advance(PAST_DELAY).await;
            cluster.advance(PAST_DELAY).await;

            prop_assert!(check_lww_convergence(&cluster).is_converged());
            for at in names {
                let snapshot = cluster.peer(&node(at)).alloc_status_snapshot();
                let winners: BTreeMap<String, (u64, String)> = snapshot
                    .iter()
                    .map(|(id, r)| {
                        (id.to_string(), (r.updated_at.counter, r.updated_at.writer.to_string()))
                    })
                    .collect();
                prop_assert_eq!(&winners, &merged, "{} must hold the LWW merge", at);
            }
            Ok(())
        })
    });
    outcome.expect("the property holds");
}

fn dataplane_frontend() -> ServiceFrontend {
    let vip = ServiceVip::new(IpAddr::V4(Ipv4Addr::new(10, 96, 0, 10))).expect("IPv4 service VIP");
    ServiceFrontend::new(vip, NonZeroU16::new(8080).expect("non-zero port"), Proto::Tcp)
        .expect("IPv4 frontend")
}

fn dataplane_backend(last: u8) -> Backend {
    Backend {
        workload_identity: SpiffeId::new("spiffe://overdrive.local/workload/svc-0")
            .expect("SPIFFE id"),
        addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 1, 0, last)), 8080),
        weight: 1,
        healthy: true,
    }
}

/// ADR-0394 (ruling 2026-12-09). Fault: two update failures are queued and one `update_service`
/// call consumes the first. Oracle: the call outcomes and `programmed_fingerprint` through the
/// `Dataplane` and `ProgrammedServiceView` ports. After `clear_update_service_failures` the
/// unconsumed second entry is gone: the next `update_service` succeeds and the read equals the
/// fingerprint of the applied set; the consumed failure left the map unchanged; scripting a new
/// failure afterwards still fails the next call (the hook empties the queue, it does not disable
/// scripting). CONTRACT_SHAPE: bounded-change (only the queue changes; the service map is
/// untouched by the hook).
#[tokio::test(flavor = "current_thread")]
async fn clearing_update_failures_drops_the_unconsumed_ones_and_restores_normal_updates() {
    let dp = SimDataplane::new();
    let fe = dataplane_frontend();
    let applied = vec![dataplane_backend(5)];

    dp.script_update_service_failure(DataplaneError::LoadFailed("first".to_owned()));
    dp.script_update_service_failure(DataplaneError::Busy);
    dp.update_service(fe, applied.clone()).await.expect_err("the first queued failure is consumed");
    assert_eq!(
        dp.programmed_fingerprint(&fe).await.expect("the read succeeds"),
        None,
        "a consumed failure leaves the map unchanged"
    );

    dp.clear_update_service_failures();

    dp.update_service(fe, applied.clone()).await.expect("the unconsumed failure was dropped");
    assert_eq!(
        dp.programmed_fingerprint(&fe).await.expect("the read succeeds"),
        Some(fingerprint(&fe.vip(), &applied)),
        "the update after the clear is applied"
    );

    dp.script_update_service_failure(DataplaneError::Busy);
    dp.update_service(fe, vec![dataplane_backend(6)])
        .await
        .expect_err("scripting still works after a clear");
}

/// ADR-0394. Fault: two read failures are queued on `alloc_status_rows` and one read consumes the
/// first. Oracle: the `ObservationStore` port's read outcomes. After
/// `clear_alloc_status_rows_failures` the unconsumed second failure is gone: the next read
/// succeeds and returns the row the store holds, exactly as before any injection; the consumed
/// failure observed no rows; injecting again afterwards still fails the next read (the hook empties
/// the queue, it does not disable injection); and clearing with nothing queued changes nothing.
/// CONTRACT_SHAPE: bounded-change (only the failure queue changes; the rows are untouched).
#[tokio::test(flavor = "current_thread")]
async fn clearing_read_failures_drops_the_unconsumed_ones_and_restores_normal_reads() {
    let store = SimObservationStore::single_peer(node("node-a"));
    store
        .write_alloc_lifecycle(row("alloc-a", "node-a", 1), TransitionSource::Reconciler)
        .await
        .expect("a local write is accepted");
    let unreachable = |peer: &str| ObservationStoreError::Unreachable { peer: peer.to_owned() };

    store.inject_alloc_status_rows_failure(unreachable("first"));
    store.inject_alloc_status_rows_failure(unreachable("second"));
    store.alloc_status_rows().await.expect_err("the first queued failure is consumed");

    store.clear_alloc_status_rows_failures();

    let rows = store.alloc_status_rows().await.expect("the unconsumed failure was dropped");
    assert_eq!(
        rows.iter().map(|r| r.alloc_id.to_string()).collect::<Vec<_>>(),
        vec!["alloc-a".to_owned()],
        "the read after the clear returns the row the store holds"
    );

    store.clear_alloc_status_rows_failures();
    store.alloc_status_rows().await.expect("clearing an empty queue changes nothing");

    store.inject_alloc_status_rows_failure(unreachable("third"));
    store.alloc_status_rows().await.expect_err("injecting still works after a clear");
}

/// ADR-0394. Fault: a one-shot probe fault is armed and no `probe` consumes it. Oracle: the
/// `VmHostState` port's `probe` outcome. After `clear_probe_fault` the next `probe` succeeds, as
/// before the injection; arming again afterwards still fails exactly the next probe (the hook
/// disarms, it does not disable injection) and the one after succeeds (one-shot); clearing after a
/// probe consumed the fault changes nothing. CONTRACT_SHAPE: bounded-change (only the armed fault
/// changes).
#[tokio::test(flavor = "current_thread")]
async fn clearing_a_probe_fault_disarms_the_unconsumed_one_and_restores_a_healthy_probe() {
    let host = SimVmHostState::new();

    host.inject_probe_fault(io::ErrorKind::PermissionDenied);
    host.clear_probe_fault();
    host.probe().await.expect("the cleared fault no longer fails the probe");

    host.inject_probe_fault(io::ErrorKind::PermissionDenied);
    host.probe().await.expect_err("arming still works after a clear");
    host.clear_probe_fault();
    host.probe().await.expect("the fault was consumed once; a clear after it changes nothing");
}

/// ADR-0394 (ruling 2026-12-08). Fault: two failures are queued for each of `kill_scope`,
/// `discard_artifacts` and `observe`, and one call of each consumes its first. Oracle: the call
/// outcomes and the host state seen through `observe` and the sim's `has_scope` and
/// `artifacts_absent` readers. Each consumed failure changed nothing; after
/// `clear_scripted_failures` all three queues are empty: the next `kill_scope` removes the scope,
/// the next `discard_artifacts` removes the run directory, the next `observe` reports the host as
/// it is; scripting still works afterwards. CONTRACT_SHAPE: bounded-change (only the three queues
/// change; the host state moves only through the later successful calls).
#[tokio::test(flavor = "current_thread")]
async fn clearing_scripted_host_failures_empties_all_three_queues_and_restores_normal_calls() {
    let host = SimVmHostState::new();
    let vm = alloc("alloc-vm-0");
    let scope = CgroupPath::for_alloc(&vm);
    host.set_scope(vm.clone(), BTreeSet::from([4242]));
    host.set_run_dir(vm.clone());

    for _ in 0..2 {
        host.script_kill_scope_failure(io::ErrorKind::PermissionDenied);
        host.script_discard_artifacts_failure(io::ErrorKind::PermissionDenied);
        host.script_observe_failure(io::ErrorKind::PermissionDenied);
    }
    host.kill_scope(&scope).await.expect_err("the first queued kill-scope failure is consumed");
    host.discard_artifacts(&vm).await.expect_err("the first queued discard failure is consumed");
    host.observe().await.expect_err("the first queued observe failure is consumed");
    assert!(host.has_scope(&vm), "a failed kill-scope leaves the scope");
    assert!(!host.artifacts_absent(&vm), "a failed discard leaves the run directory");

    host.clear_scripted_failures();

    let seen = host.observe().await.expect("the unconsumed observe failure was dropped");
    assert!(seen.scopes.contains_key(&vm), "observe reports the host as it is");
    host.kill_scope(&scope).await.expect("the unconsumed kill-scope failure was dropped");
    host.discard_artifacts(&vm).await.expect("the unconsumed discard failure was dropped");
    assert!(!host.has_scope(&vm), "the kill-scope after the clear removed the scope");
    assert!(host.artifacts_absent(&vm), "the discard after the clear removed the run directory");

    host.script_kill_scope_failure(io::ErrorKind::TimedOut);
    host.kill_scope(&scope).await.expect_err("scripting still works after a clear");
}

/// A launch config whose rootfs master is a real file under `root` (the sim clones it).
fn vm_config(root: &Path, name: &str) -> VmConfig {
    let alloc = alloc(name);
    let master = root.join(format!("{alloc}-master.img"));
    std::fs::write(&master, [0_u8; 512]).expect("write the rootfs master");
    let kernel = KernelImage::validate(root.join("vmlinux"), HostArch::X86_64, b"\x7fELF")
        .expect("an ELF header validates");
    VmConfig {
        nested_virtualization: false,
        volume: None,
        alloc: alloc.clone(),
        kernel,
        rootfs: RootfsPlan::for_alloc(master, 512, &alloc, root, &root.join("clone-index")),
        cmdline: KernelCmdline::platform_default(HostArch::X86_64),
        memory: MemoryPlan::derive(128 * 1024 * 1024),
        vcpus: NonZeroU8::new(1).expect("nonzero"),
        run_dir: VmRunDir::for_alloc(root, &alloc),
        confinement: VmConfinement::confined(
            VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
            1024,
        ),
        cgroup_scope: CgroupPath::for_alloc(&alloc),
    }
}

/// One `inject_*` form of the create-fault slot.
type CreateFaultForm = fn(&SimVmm);

/// Whether the `launch`th `create` succeeds; each launch is its own allocation and CID.
async fn create_succeeds(vmm: &SimVmm, root: &Path, launch: &mut u32) -> bool {
    let cid = GuestCid::new(GUEST_CID_BASE + *launch).expect("an in-range guest CID");
    let config = vm_config(root, &format!("alloc-create-{launch}"));
    *launch += 1;
    vmm.create(&config, cid).await.is_ok()
}

/// ADR-0394 (clearing hooks, `SimVmm::clear_create_failure`). Fault: the create-fault slot is armed
/// by each `inject_*` form in turn: the one-shot `inject_create_failure`, the persistent
/// `inject_persistent_create_failure` and the persistent
/// `inject_persistent_confinement_unavailable`. Oracle: `Vmm::create` outcomes through the port.
/// An armed form refuses (the persistent forms refuse again); after `clear_create_failure` the next
/// `create`, and the one after, succeed whichever form armed the slot; clearing an empty slot
/// changes nothing; arming still works afterwards (the hook empties the slot, it does not disable
/// injection): the one-shot refuses exactly the next `create` and the one after succeeds.
/// CONTRACT_SHAPE: bounded-change (only the create-fault slot changes; each successful create adds
/// only its own process).
#[tokio::test(flavor = "current_thread")]
#[should_panic(expected = "RED scaffold: SimVmm::clear_create_failure is not implemented")]
async fn clearing_a_create_failure_empties_the_slot_whichever_form_armed_it() {
    let root = tempfile::tempdir().expect("tempdir");
    let vmm = SimVmm::new(Arc::new(SimClock::new()));
    let mut launch = 0_u32;

    vmm.clear_create_failure();
    assert!(
        create_succeeds(&vmm, root.path(), &mut launch).await,
        "clearing an empty slot changes nothing: the next create succeeds"
    );

    let forms: [(&str, CreateFaultForm); 3] = [
        ("one-shot create failure", SimVmm::inject_create_failure),
        ("persistent create failure", |vmm| vmm.inject_persistent_create_failure("sim: disk full")),
        ("persistent confinement refusal", |vmm| {
            vmm.inject_persistent_confinement_unavailable(
                ConfinementControl::Landlock,
                "no landlock",
            );
        }),
    ];
    for (form, arm) in forms {
        arm(&vmm);
        assert!(
            !create_succeeds(&vmm, root.path(), &mut launch).await,
            "{form}: an armed slot refuses the next create"
        );
        arm(&vmm);
        vmm.clear_create_failure();
        assert!(
            create_succeeds(&vmm, root.path(), &mut launch).await,
            "{form}: after the clear the next create succeeds"
        );
        assert!(
            create_succeeds(&vmm, root.path(), &mut launch).await,
            "{form}: after the clear the create after that succeeds too (no persistent refusal)"
        );
    }

    vmm.inject_create_failure();
    assert!(
        !create_succeeds(&vmm, root.path(), &mut launch).await,
        "arming still works after a clear: the one-shot refuses the next create"
    );
    assert!(
        create_succeeds(&vmm, root.path(), &mut launch).await,
        "and the create after the one-shot succeeds"
    );
}
