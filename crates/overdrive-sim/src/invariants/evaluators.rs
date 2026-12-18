//! Per-invariant evaluator functions for the catalogue.
//!
//! Each function takes the minimum state it needs to decide whether its
//! invariant holds, and returns an [`InvariantResult`]. The harness
//! ([`super::super::harness::Harness`]) composes these evaluators over
//! the live [`Host`]s it owns.
//!
//! # Why evaluators are per-function rather than per-trait
//!
//! A single `trait InvariantEvaluator` would have to carry the union of
//! every evaluator's inputs (an intent store, an observation cluster,
//! an entropy seed, ...). Free functions keep each evaluator's surface
//! narrow to the state it actually reads. The harness dispatches on the
//! [`super::Invariant`] enum and calls the matching function directly —
//! no dynamic dispatch, no erased interface, every caller's input list
//! checked at compile time.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::UnixInstant;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::entropy::Entropy as _;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};

use super::Invariant;
use crate::RootSeed;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::observation_store::{
    SimObservationCluster, SimObservationStore, check_lww_convergence,
};
use crate::harness::{Execution, TimelineWorld, Trace, Violation, run_world};
use crate::schedule::{
    ClusterDraws, ClusterFile, ClusterRow, HealRow, ScheduleFile, WriteRow, WriteState,
};
use crate::seed::StreamKind;

/// Default reporting host used when an evaluator produces a
/// cluster-wide verdict (no single host is responsible).
const CLUSTER_HOST: &str = "cluster";

// ---------------------------------------------------------------------------
// SimObservationLwwConverges
// ---------------------------------------------------------------------------
//
// The cluster scenario on the seeded timeline (ADR-0390). Rows are peer writes at logical
// offsets and the `heal` row; the world is one `SimObservationCluster` of three peers.
//
// Safety, after every row and heal tick: every row a peer holds is a row some peer wrote.
// Liveness, from the `heal` row: every peer holds the last-write-wins merge of everything
// written. The bound is `CLUSTER_LIVENESS_BOUND_TICKS` ticks of `CLUSTER_HEAL_TICK`: the
// gossip delay is at most `GOSSIP_DELAY_MS.end()` ms, so a delivery enqueued by the last write
// lands within the first heal tick, and the rest of the bound is slack.

/// The cluster's peers.
const CLUSTER_PEERS: [&str; 3] = ["host-0", "host-1", "host-2"];
/// Workload name every cluster row belongs to.
const CLUSTER_WORKLOAD: &str = "payments";
/// The heal row's offset: the end of the fault phase.
const CLUSTER_FAULT_PHASE_MS: u64 = 1_000;
/// Inclusive range the planner draws `gossip_delay_ms` from; its upper bound is below
/// [`CLUSTER_FAULT_PHASE_MS`] so deliveries land before the heal row.
const GOSSIP_DELAY_MS: std::ops::RangeInclusive<u64> = 10..=100;
/// Writes a plan holds.
const CLUSTER_WRITES: std::ops::RangeInclusive<usize> = 2..=5;
/// Largest counter a planned write carries.
const CLUSTER_COUNTER_MAX: u64 = 8;
/// One heal-phase tick.
const CLUSTER_HEAL_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume.
const CLUSTER_LIVENESS_BOUND_TICKS: u64 = 10;

/// Plan the cluster scenario: a pure function of the seed (ADR-0392). Offsets come from the
/// `schedule` stream, writers, counters and states from `workload`, the gossip delay from
/// `faults`, the allocation id's seed from `ids`.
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

    let write_count = workload.gen_range(CLUSTER_WRITES);
    let mut rows: Vec<ClusterRow> = (0..write_count)
        .map(|_| {
            let writer = CLUSTER_PEERS[workload.gen_range(0..CLUSTER_PEERS.len())];
            ClusterRow::Write(WriteRow {
                at_ms: schedule.gen_range(0..CLUSTER_FAULT_PHASE_MS),
                writer: writer.to_owned(),
                counter: workload.gen_range(1..=CLUSTER_COUNTER_MAX),
                state: if workload.gen_bool(0.5) {
                    WriteState::Running
                } else {
                    WriteState::Pending
                },
            })
        })
        .collect();
    rows.sort_by_key(ClusterRow::at_ms);
    rows.push(ClusterRow::Heal(HealRow { at_ms: CLUSTER_FAULT_PHASE_MS }));

    ScheduleFile::cluster(ClusterFile {
        invariant,
        seed,
        // Planning is pure and reads no git state; the field is informational on replay.
        git_sha: "unknown".to_owned(),
        draws,
        row: rows,
    })
}

/// Run one cluster schedule on the timeline driver.
pub(crate) async fn run_sim_observation_lww(file: &ClusterFile) -> Execution {
    let name = Invariant::SimObservationLwwConverges.as_canonical();
    run_world(name, async { ClusterWorld::build(&file.draws) }, &file.row).await
}

/// The cluster scenario's world.
struct ClusterWorld {
    cluster: SimObservationCluster,
    alloc_id: AllocationId,
    workload_id: WorkloadId,
    written: Vec<AllocStatusRow>,
}

impl ClusterWorld {
    fn build(draws: &ClusterDraws) -> Result<Self, Violation> {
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
        Ok(Self { cluster, alloc_id, workload_id, written: Vec::new() })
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

    fn at_ms(row: &ClusterRow) -> u64 {
        row.at_ms()
    }

    fn op(row: &ClusterRow) -> &'static str {
        match row {
            ClusterRow::Write(_) => "write",
            ClusterRow::Heal(_) => "heal",
        }
    }

    async fn advance(&mut self, delta: Duration, _trace: &mut Trace) -> Result<(), Violation> {
        self.cluster.advance(delta).await;
        Ok(())
    }

    async fn apply(&mut self, row: &ClusterRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            ClusterRow::Heal(_) => Ok(()),
            ClusterRow::Write(write) => {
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
                    updated_at: LogicalTimestamp {
                        counter: write.counter,
                        writer: peer.node_id().clone(),
                    },
                    reason: None,
                    detail: None,
                    terminal: None,
                    stderr_tail: None,
                    kind: overdrive_core::aggregate::WorkloadKind::Service,
                    listeners: Vec::new(),
                    started_at: match state {
                        AllocState::Pending => None,
                        _ => Some(UnixInstant::from_unix_duration(Duration::from_secs(
                            1_700_000_000,
                        ))),
                    },
                    workload_addr: None,
                    last_terminated: None,
                    restart_count: 0,
                };
                peer.write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler)
                    .await
                    .map_err(|error| Violation {
                        host: write.writer.clone(),
                        cause: format!("peer write failed: {error}"),
                    })?;
                trace.scenario(
                    "write",
                    format!("writer={} counter={} state={state:?}", write.writer, write.counter),
                );
                self.written.push(row);
                Ok(())
            }
        }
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
