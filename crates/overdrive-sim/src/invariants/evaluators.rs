//! The cluster scenario, `sim-observation-lww-converges`, on the seeded timeline driver: its
//! planner and its world.
//!
//! Every other scenario has its own module under [`super`]; the harness
//! ([`super::super::harness::Harness`]) dispatches on the [`super::Invariant`] enum and executes
//! each plan on the timeline driver.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt as _, StreamExt as _};

use overdrive_core::UnixInstant;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::entropy::Entropy as _;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LagAwareSubscription, LogicalTimestamp, ObservationRow,
    ObservationStore, SubscriptionEvent, TransitionSource,
};

use super::Invariant;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::observation_store::{
    SimObservationCluster, SimObservationStore, check_lww_convergence,
};
use crate::harness::{Execution, TimelineWorld, Trace, Violation, draw_swarm, run_world};
use crate::schedule::{
    ClusterDraws, ClusterFile, ClusterRow, GossipLossRow, GossipPartitionRow, GossipReorderRow,
    GossipStallRow, HealRow, ScheduleFile, TimelineFile, WriteRow, WriteState,
};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// Default reporting host used when an evaluator produces a
/// cluster-wide verdict (no single host is responsible).
const CLUSTER_HOST: &str = "cluster";

// ---------------------------------------------------------------------------
// SimObservationLwwConverges
// ---------------------------------------------------------------------------
//
// The cluster scenario on the seeded timeline (ADR-0390). Rows are peer writes and gossip faults
// at logical offsets and the `heal` row; the world is one `SimObservationCluster` of three peers.
// The trace records every row a peer accepts, in the order the peer accepts it, read from the
// peer's own subscription: a loss, a reorder, a stall or a partition changes what each peer
// observes, never the row.
//
// Safety, after every row and heal tick: every row a peer holds is a row some peer wrote.
// Liveness, from the `heal` row: every peer holds the last-write-wins merge of everything
// written. The bound is `CLUSTER_LIVENESS_BOUND_TICKS` ticks of `CLUSTER_HEAL_TICK`: the
// gossip delay is at most `GOSSIP_DELAY_MS.end()` ms, so a delivery enqueued by the last write
// or re-offered by the heal lands within the first heal tick, which is all the owner needs. The
// scenario declares the four gossip classes; the `heal` row repairs every partition,
// unstalls every node and re-offers every withheld delivery.

/// The cluster's peers.
const CLUSTER_PEERS: [&str; 3] = ["host-0", "host-1", "host-2"];
/// Workload name every cluster row belongs to.
const CLUSTER_WORKLOAD: &str = "payments";
/// The heal row's offset: the end of the fault phase.
const CLUSTER_FAULT_PHASE_MS: u64 = 1_000;
/// Inclusive range the planner draws `gossip_delay_ms` from; its lower bound leaves room for two
/// writes within one delay window and its upper bound is below [`CLUSTER_FAULT_PHASE_MS`], so
/// deliveries land before the heal row.
const GOSSIP_DELAY_MS: std::ops::RangeInclusive<u64> = 10..=100;
/// Writes a plan holds.
const CLUSTER_WRITES: std::ops::RangeInclusive<usize> = 2..=5;
/// Largest counter a planned write carries; at least [`CLUSTER_WRITES`]'s upper bound, so a
/// writer always has a counter left that it has not used in the plan.
const CLUSTER_COUNTER_MAX: u64 = 8;
/// One heal-phase tick.
const CLUSTER_HEAL_TICK: Duration = Duration::from_millis(CLUSTER_HEAL_TICK_MS);
/// [`CLUSTER_HEAL_TICK`] in milliseconds.
const CLUSTER_HEAL_TICK_MS: u64 = 100;
/// Heal ticks the liveness check may consume: after `heal_all` re-offers every withheld delivery
/// at `now + gossip_delay`, and the gossip delay is at most `GOSSIP_DELAY_MS.end()` ms, one
/// heal tick later every delivery is due, so the peers hold the merge by the end of the first
/// heal tick. The bound is the smallest tick count covering that delay.
const CLUSTER_LIVENESS_BOUND_TICKS: u64 = (*GOSSIP_DELAY_MS.end()).div_ceil(CLUSTER_HEAL_TICK_MS);
/// The fault classes the cluster scenario declares: its world holds the router every one of
/// them acts on, and ADR-0395 states what the owner promises under each.
const CLUSTER_CLASSES: [FaultClass; 4] = [
    FaultClass::GossipPartition,
    FaultClass::GossipLoss,
    FaultClass::GossipReorder,
    FaultClass::GossipStall,
];
/// Most fault rows one class plans in a cluster plan.
const CLUSTER_FAULT_ROWS_MAX: usize = 3;

/// How many rows each declared class plans, as the swarm drew them.
#[derive(Default)]
struct ClusterSwarm {
    partitions: usize,
    losses: usize,
    reorders: usize,
    stalls: usize,
}

impl ClusterSwarm {
    fn draw(faults: &mut rand_chacha::ChaCha8Rng) -> Self {
        let mut swarm = Self::default();
        for chosen in draw_swarm(faults, &CLUSTER_CLASSES, CLUSTER_FAULT_ROWS_MAX) {
            match chosen.class {
                FaultClass::GossipPartition => swarm.partitions = chosen.rows,
                FaultClass::GossipLoss => swarm.losses = chosen.rows,
                FaultClass::GossipReorder => swarm.reorders = chosen.rows,
                FaultClass::GossipStall => swarm.stalls = chosen.rows,
                FaultClass::ObservationWriteFailure
                | FaultClass::ObservationReadFailure
                | FaultClass::ClockWallStepBack
                | FaultClass::DriverStopFailure
                | FaultClass::DriverStartRejection
                | FaultClass::DriverExit
                | FaultClass::VmmFault
                | FaultClass::JournalFsyncFailure
                | FaultClass::ViewStoreFsyncFailure
                | FaultClass::DataplaneUpdateFailure
                | FaultClass::VolumeBackingFault
                | FaultClass::VmHostFault
                | FaultClass::GatewayFault => {
                    unreachable!("the cluster scenario does not declare {}", chosen.class.as_str())
                }
            }
        }
        swarm
    }

    /// Whether the plan needs two writes by one peer within one gossip delay: a loss or a
    /// reorder acts only on deliveries still pending, and a reorder on at least two.
    const fn needs_write_pair(&self) -> bool {
        self.losses > 0 || self.reorders > 0
    }
}

/// Plan the cluster scenario: a pure function of the seed (ADR-0392). Offsets come from the
/// `schedule` stream, writers, counters and states from `workload`, the gossip delay and the
/// fault swarm from `faults`, the allocation id's seed from `ids`.
pub(crate) fn plan_sim_observation_lww(seed: RootSeed) -> ScheduleFile {
    use rand::{Rng as _, RngCore as _};

    let invariant = Invariant::SimObservationLwwConverges;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = ClusterDraws {
        entropy_seed: workload.next_u64(),
        ids_seed: ids.next_u64(),
        runtime_rng_seed: schedule.next_u64(),
        gossip_delay_ms: faults.gen_range(GOSSIP_DELAY_MS),
    };
    let swarm = ClusterSwarm::draw(&mut faults);

    let mut writes = plan_writes(&mut schedule, &mut workload, &draws, swarm.needs_write_pair());
    writes.sort_by_key(|write| write.at_ms);
    let pending_faults = plan_pending_faults(
        &mut schedule,
        &mut faults,
        &writes,
        draws.gossip_delay_ms,
        (swarm.losses, swarm.reorders),
    );

    let mut rows: Vec<ClusterRow> = Vec::new();
    for (write, placed) in writes.into_iter().zip(pending_faults) {
        rows.push(ClusterRow::Write(write));
        rows.extend(placed);
    }
    rows.extend(plan_partitions(&mut schedule, &mut faults, swarm.partitions));
    rows.extend(plan_stalls(&mut schedule, &mut faults, swarm.stalls));
    rows.push(ClusterRow::Heal(HealRow { at_ms: CLUSTER_FAULT_PHASE_MS }));

    // Planning is pure and reads no git state; the file's `git_sha` is informational on replay.
    ScheduleFile::of(TimelineFile::planned(invariant, seed, draws, rows))
}

/// The plan's workload writes. With `pair`, the first two writes are by one peer, the second
/// within one gossip delay of the first, so a loss or reorder has two deliveries to act on.
fn plan_writes(
    schedule: &mut rand_chacha::ChaCha8Rng,
    workload: &mut rand_chacha::ChaCha8Rng,
    draws: &ClusterDraws,
    pair: bool,
) -> Vec<WriteRow> {
    use rand::Rng as _;

    let write_count = workload.gen_range(CLUSTER_WRITES);
    let mut writes: Vec<WriteRow> = (0..write_count)
        .map(|_| WriteRow {
            at_ms: schedule.gen_range(0..CLUSTER_FAULT_PHASE_MS),
            writer: CLUSTER_PEERS[workload.gen_range(0..CLUSTER_PEERS.len())].to_owned(),
            counter: 0,
            state: if workload.gen_bool(0.5) { WriteState::Running } else { WriteState::Pending },
        })
        .collect();
    if pair {
        let base = schedule.gen_range(0..CLUSTER_FAULT_PHASE_MS - draws.gossip_delay_ms);
        let within_one_delay = base + schedule.gen_range(0..draws.gossip_delay_ms);
        let first_peer = writes[0].writer.clone();
        writes[0].at_ms = base;
        writes[1].at_ms = within_one_delay;
        writes[1].writer = first_peer;
    }
    // A writer never reuses a counter, as in production, so no two writes carry one
    // `(counter, writer)` stamp: with equal stamps the winner would be whichever delivery a peer
    // applied first, which a reorder or a loss changes. Two writers may carry the same counter;
    // last-write-wins breaks that tie by writer.
    let mut stamped: BTreeSet<(u64, String)> = BTreeSet::new();
    for write in &mut writes {
        write.counter = loop {
            let counter = workload.gen_range(1..=CLUSTER_COUNTER_MAX);
            if stamped.insert((counter, write.writer.clone())) {
                break counter;
            }
        };
    }
    writes
}

/// A loss or a reorder the swarm asked for, anchored on the write it follows.
struct PendingFault {
    anchor: usize,
    reorder: bool,
}

/// Place the swarm's loss and reorder rows (feature-delta § "Planner behaviour", rule 10). Each
/// row follows a write by its `from` peer at that write's offset, so it fires inside the write's
/// gossip delay. Per directed link the planner tracks the writes made since the link's last
/// fault row and draws `messages` and `window` from them; a link with nothing pending, or a
/// reorder with fewer than two writes inside one delay, gets no row. The result holds, per
/// write, the fault rows to place right after it.
fn plan_pending_faults(
    schedule: &mut rand_chacha::ChaCha8Rng,
    faults: &mut rand_chacha::ChaCha8Rng,
    writes: &[WriteRow],
    delay_ms: u64,
    (losses, reorders): (usize, usize),
) -> Vec<Vec<ClusterRow>> {
    use rand::Rng as _;

    // A reorder is anchored only on a write with a same-peer predecessor inside one delay, so a
    // chosen reorder always has two deliveries to act on; `plan_writes` guarantees such a pair
    // whenever the swarm holds a reorder.
    let reorder_anchors: Vec<usize> = (0..writes.len())
        .filter(|&index| {
            writes[..index].iter().any(|earlier| {
                earlier.writer == writes[index].writer
                    && writes[index].at_ms - earlier.at_ms < delay_ms
            })
        })
        .collect();
    let mut wanted: Vec<PendingFault> = Vec::with_capacity(losses + reorders);
    for _ in 0..losses {
        wanted.push(PendingFault { anchor: schedule.gen_range(0..writes.len()), reorder: false });
    }
    for _ in 0..reorders {
        let anchor = reorder_anchors[schedule.gen_range(0..reorder_anchors.len())];
        wanted.push(PendingFault { anchor, reorder: true });
    }
    wanted.sort_by_key(|fault| fault.anchor);

    let mut placed: Vec<Vec<ClusterRow>> = writes.iter().map(|_| Vec::new()).collect();
    let mut last_fault_at: BTreeMap<(String, String), usize> = BTreeMap::new();
    for PendingFault { anchor, reorder } in wanted {
        let anchor_write = &writes[anchor];
        let from = anchor_write.writer.clone();
        let others: Vec<&str> =
            CLUSTER_PEERS.iter().copied().filter(|peer| *peer != from).collect();
        let to = others[faults.gen_range(0..others.len())].to_owned();
        let link = (from.clone(), to.clone());
        let first_pending = last_fault_at.get(&link).map_or(0, |last| last + 1);
        let pending: Vec<&WriteRow> =
            writes[first_pending..=anchor].iter().filter(|write| write.writer == from).collect();
        let row = if reorder {
            let in_one_delay =
                pending.iter().filter(|write| anchor_write.at_ms - write.at_ms < delay_ms).count();
            (in_one_delay >= 2).then(|| {
                let window = faults.gen_range(2..=in_one_delay);
                ClusterRow::GossipReorder(GossipReorderRow {
                    at_ms: anchor_write.at_ms,
                    from,
                    to,
                    window: nonzero(window),
                })
            })
        } else {
            (!pending.is_empty()).then(|| {
                let messages = faults.gen_range(1..=pending.len());
                ClusterRow::GossipLoss(GossipLossRow {
                    at_ms: anchor_write.at_ms,
                    from,
                    to,
                    messages: nonzero(messages),
                })
            })
        };
        if let Some(row) = row {
            placed[anchor].push(row);
            last_fault_at.insert(link, anchor);
        }
    }
    placed
}

/// A count drawn from a range that starts at one or more.
fn nonzero(count: usize) -> NonZeroU32 {
    u32::try_from(count)
        .ok()
        .and_then(NonZeroU32::new)
        .unwrap_or_else(|| unreachable!("a planned count is a small positive number: {count}"))
}

/// `count` partitions, each between two distinct peers, at offsets inside the fault phase.
fn plan_partitions(
    schedule: &mut rand_chacha::ChaCha8Rng,
    faults: &mut rand_chacha::ChaCha8Rng,
    count: usize,
) -> Vec<ClusterRow> {
    use rand::Rng as _;

    (0..count)
        .map(|_| {
            let a = faults.gen_range(0..CLUSTER_PEERS.len());
            let b = (a + 1 + faults.gen_range(0..CLUSTER_PEERS.len() - 1)) % CLUSTER_PEERS.len();
            ClusterRow::GossipPartition(GossipPartitionRow {
                at_ms: schedule.gen_range(0..CLUSTER_FAULT_PHASE_MS),
                a: CLUSTER_PEERS[a].to_owned(),
                b: CLUSTER_PEERS[b].to_owned(),
            })
        })
        .collect()
}

/// `count` stalls, each of one peer, at offsets inside the fault phase.
fn plan_stalls(
    schedule: &mut rand_chacha::ChaCha8Rng,
    faults: &mut rand_chacha::ChaCha8Rng,
    count: usize,
) -> Vec<ClusterRow> {
    use rand::Rng as _;

    (0..count)
        .map(|_| {
            ClusterRow::GossipStall(GossipStallRow {
                at_ms: schedule.gen_range(0..CLUSTER_FAULT_PHASE_MS),
                node: CLUSTER_PEERS[faults.gen_range(0..CLUSTER_PEERS.len())].to_owned(),
            })
        })
        .collect()
}

/// Run one cluster schedule on the timeline driver.
pub(crate) async fn run_sim_observation_lww(file: &ClusterFile) -> Execution {
    let name = Invariant::SimObservationLwwConverges.as_canonical();
    run_world(name, ClusterWorld::build(&file.draws), &file.row).await
}

/// The cluster scenario's world.
struct ClusterWorld {
    cluster: SimObservationCluster,
    alloc_id: AllocationId,
    workload_id: WorkloadId,
    written: Vec<AllocStatusRow>,
    /// One subscription per peer, opened before any traffic, in peer-name order.
    subscriptions: BTreeMap<String, LagAwareSubscription>,
}

impl ClusterWorld {
    async fn build(draws: &ClusterDraws) -> Result<Self, Violation> {
        use std::str::FromStr as _;

        let invalid = |what: &str, error: &dyn std::fmt::Display| Violation {
            host: CLUSTER_HOST.to_owned(),
            cause: format!("could not construct {what}: {error}"),
        };
        let peers = CLUSTER_PEERS
            .iter()
            .map(|peer| NodeId::new(peer).map_err(|error| invalid("a peer id", &error)))
            .collect::<Result<Vec<_>, _>>()?;
        let ids = SimEntropy::new(draws.ids_seed);
        let alloc_id = AllocationId::from_str(&format!("a{:06x}", ids.u64() & 0x00ff_ffff))
            .map_err(|error| invalid("an alloc id", &error))?;
        let workload_id = WorkloadId::from_str(CLUSTER_WORKLOAD)
            .map_err(|error| invalid("a workload id", &error))?;
        let cluster = SimObservationStore::cluster_builder()
            .peers(peers)
            .gossip_delay(Duration::from_millis(draws.gossip_delay_ms))
            .build();
        let mut subscriptions = BTreeMap::new();
        for (node, peer) in cluster.peers() {
            let stream = peer
                .subscribe_all_events()
                .await
                .map_err(|error| invalid("a peer subscription", &error))?;
            subscriptions.insert(node.to_string(), stream);
        }
        Ok(Self { cluster, alloc_id, workload_id, written: Vec::new(), subscriptions })
    }

    /// Record, per peer in name order, every row the peer accepted since the last call. The
    /// subscription carries accepted rows only, so a delivery the router withheld, held back or
    /// reordered shows up as a row that is missing, late or out of order.
    ///
    /// A peer whose subscription lagged missed rows it should have seen: in DST that is a real
    /// bug in the sim, so the run fails.
    fn observe(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        for (name, stream) in &mut self.subscriptions {
            while let Some(Some(event)) = stream.next().now_or_never() {
                match event {
                    SubscriptionEvent::Row(ObservationRow::AllocStatus(row)) => trace.scenario(
                        "accepted",
                        format!(
                            "peer={name} counter={} writer={} state={:?}",
                            row.updated_at.counter, row.updated_at.writer, row.state
                        ),
                    ),
                    SubscriptionEvent::Row(_) => {}
                    SubscriptionEvent::Lagged { missed } => {
                        return Err(Violation {
                            host: name.clone(),
                            cause: format!(
                                "the peer's subscription lagged and missed {missed} rows"
                            ),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn node_id(&self, name: &str) -> Result<NodeId, Violation> {
        Ok(self.peer(name)?.node_id().clone())
    }

    fn peer(&self, name: &str) -> Result<Arc<SimObservationStore>, Violation> {
        self.cluster
            .peers()
            .find_map(|(id, peer)| (id.to_string() == name).then(|| Arc::clone(peer)))
            .ok_or_else(|| Violation {
                host: CLUSTER_HOST.to_owned(),
                cause: format!("row names a peer {name:?} that is not in the cluster"),
            })
    }

    /// Apply one row to the cluster. Fault rows call the router hook of their class; `heal`
    /// repairs every partition, unstalls every node and re-offers every withheld delivery.
    async fn apply_row(&mut self, row: &ClusterRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            // The driver cleared the remaining faults through `heal` before this row.
            ClusterRow::Heal(_) => Ok(()),
            ClusterRow::GossipPartition(partition) => {
                let (a, b) = (self.node_id(&partition.a)?, self.node_id(&partition.b)?);
                self.cluster.partition(&a, &b).await;
                Ok(())
            }
            ClusterRow::GossipLoss(loss) => {
                let (from, to) = (self.node_id(&loss.from)?, self.node_id(&loss.to)?);
                self.cluster.lose_pending(&from, &to, loss.messages).await;
                Ok(())
            }
            ClusterRow::GossipReorder(reorder) => {
                let (from, to) = (self.node_id(&reorder.from)?, self.node_id(&reorder.to)?);
                self.cluster.reorder_pending(&from, &to, reorder.window).await;
                Ok(())
            }
            ClusterRow::GossipStall(stall) => {
                let node = self.node_id(&stall.node)?;
                self.cluster.stall(&node).await;
                Ok(())
            }
            ClusterRow::Write(write) => self.write(write, trace).await,
        }
    }

    /// One peer records an allocation row.
    async fn write(&mut self, write: &WriteRow, trace: &mut Trace) -> Result<(), Violation> {
        let peer = self.peer(&write.writer)?;
        let state = match write.state {
            WriteState::Pending => AllocState::Pending,
            WriteState::Running => AllocState::Running,
        };
        let row = AllocStatusRow {
            alloc_id: self.alloc_id.clone(),
            workload_id: self.workload_id.clone(),
            node_id: peer.node_id().clone(),
            state,
            updated_at: LogicalTimestamp { counter: write.counter, writer: peer.node_id().clone() },
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: overdrive_core::aggregate::WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: match state {
                AllocState::Pending => None,
                _ => Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
            },
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        };
        peer.write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler).await.map_err(
            |error| Violation {
                host: write.writer.clone(),
                cause: format!("peer write failed: {error}"),
            },
        )?;
        trace.scenario(
            "write",
            format!("writer={} counter={} state={state:?}", write.writer, write.counter),
        );
        self.written.push(row);
        Ok(())
    }

    /// The row the cluster must converge to: the last-write-wins merge of everything written.
    fn merged(&self) -> BTreeMap<AllocationId, AllocStatusRow> {
        let mut merged: BTreeMap<AllocationId, AllocStatusRow> = BTreeMap::new();
        for row in &self.written {
            let wins = merged
                .get(&row.alloc_id)
                .is_none_or(|held| row.updated_at.dominates(&held.updated_at));
            if wins {
                merged.insert(row.alloc_id.clone(), row.clone());
            }
        }
        merged
    }
}

impl TimelineWorld for ClusterWorld {
    type Row = ClusterRow;

    const HOST: &'static str = CLUSTER_HOST;
    const HEAL_TICK: Duration = CLUSTER_HEAL_TICK;
    const LIVENESS_BOUND_TICKS: u64 = CLUSTER_LIVENESS_BOUND_TICKS;

    fn op(row: &ClusterRow) -> &'static str {
        match row {
            ClusterRow::Write(_) => "write",
            ClusterRow::GossipPartition(_) => "fault-gossip-partition",
            ClusterRow::GossipLoss(_) => "fault-gossip-loss",
            ClusterRow::GossipReorder(_) => "fault-gossip-reorder",
            ClusterRow::GossipStall(_) => "fault-gossip-stall",
            ClusterRow::Heal(_) => "heal",
        }
    }

    fn fault_class(row: &ClusterRow) -> Option<FaultClass> {
        match row {
            ClusterRow::GossipPartition(_) => Some(FaultClass::GossipPartition),
            ClusterRow::GossipLoss(_) => Some(FaultClass::GossipLoss),
            ClusterRow::GossipReorder(_) => Some(FaultClass::GossipReorder),
            ClusterRow::GossipStall(_) => Some(FaultClass::GossipStall),
            ClusterRow::Write(_) | ClusterRow::Heal(_) => None,
        }
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        self.cluster.advance(delta).await;
        self.observe(trace)
    }

    /// Every cluster class clears through the gossip router: `heal_all` repairs every
    /// partition, unstalls every node and re-offers every withheld delivery, so it runs when a
    /// gossip class remains. The re-offered deliveries show up as the rows the peers accept.
    async fn heal(&mut self, remaining: &[FaultClass], trace: &mut Trace) -> Result<(), Violation> {
        if remaining.iter().any(|class| CLUSTER_CLASSES.contains(class)) {
            self.cluster.heal_all().await;
        }
        self.observe(trace)
    }

    async fn apply(&mut self, row: &ClusterRow, trace: &mut Trace) -> Result<(), Violation> {
        self.apply_row(row, trace).await?;
        self.observe(trace)
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for (node, peer) in self.cluster.peers() {
            let held_unwritten =
                peer.alloc_status_snapshot().values().any(|row| !self.written.contains(row));
            if held_unwritten {
                return Err(Violation {
                    host: node.to_string(),
                    cause: "a peer holds a row no peer wrote".to_owned(),
                });
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        let merged = self.merged();
        let report = check_lww_convergence(&self.cluster);
        let diverged = report.peer_views().iter().find(|(_, view)| **view != merged);
        match diverged {
            None => Ok(()),
            Some((node, _)) => Err(Violation {
                host: node.to_string(),
                cause: "peers disagree with the last-write-wins merge after the gossip drain"
                    .to_owned(),
            }),
        }
    }

    async fn final_state(&mut self) -> String {
        let report = check_lww_convergence(&self.cluster);
        report
            .peer_views()
            .iter()
            .map(|(node, view)| {
                let rows: Vec<String> = view
                    .values()
                    .map(|row| {
                        format!(
                            "{}:{:?}@{}/{}",
                            row.alloc_id, row.state, row.updated_at.counter, row.updated_at.writer
                        )
                    })
                    .collect();
                format!("{node}=[{}]", rows.join(","))
            })
            .collect::<Vec<_>>()
            .join(";")
    }
}
