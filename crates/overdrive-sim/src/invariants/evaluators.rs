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
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::UnixInstant;
use overdrive_core::id::{AllocationId, ContentHash, CorrelationKey, NodeId, WorkloadId};
use overdrive_core::reconcilers::Action;
use overdrive_core::reconcilers::Reconciler;
use overdrive_core::testing::workflow::{
    ProvisionRecord, ProvisionRecordWithSignalEmit, ProvisionRecordWithSleep,
};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationRow, ObservationStore,
    ObservationWrite, TransitionSource,
};
use overdrive_core::traits::transport::Transport as TransportTrait;
use overdrive_core::workflow::{
    JournalCursor, RunRetryPolicy, SignalValue, StepError, TerminalError, TerminalErrorKind,
    Workflow, WorkflowCtx, WorkflowName, WorkflowStart, WorkflowStatus,
};
use overdrive_reconcilers::WorkloadLifecycle;

use overdrive_control_plane::journal::{
    JournalCommand, JournalNotification, JournalStore, LoadedEntry, WorkflowId,
};
use overdrive_control_plane::workflow_runtime::{
    JournalCursorHandle, JournalRetryEnv, WORKFLOW_RETRY_BUDGET, WorkflowEngine, WorkflowRegistry,
};

use super::Invariant;
use crate::RootSeed;
use crate::adapters::clock::SimClock;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::journal::SimJournalStore;
use crate::adapters::observation_store::{
    SimObservationCluster, SimObservationStore, check_lww_convergence,
};
use crate::adapters::transport::{SimInbox, SimTransport};
use crate::harness::{
    InvariantResult, InvariantStatus, TimelineWorld, Trace, Violation, drive, failed_result,
};
use crate::schedule::{
    ClusterDraws, ClusterFile, ClusterRow, HealRow, ScheduleFile, WriteRow, WriteState,
};
use crate::seed::StreamKind;
use tokio_util::sync::CancellationToken;

/// Default reporting tick emitted by Phase 1 evaluators. Later phases
/// replace this with the violating tick on failure.
const REPORT_TICK: u64 = 1_000;

/// Default reporting host used when an evaluator produces a
/// cluster-wide verdict (no single host is responsible).
const CLUSTER_HOST: &str = "cluster";

/// Invariant name — owner of the kebab-case mapping lives in
/// [`super::Invariant`]. Helper so every evaluator returns a result
/// pinned to the canonical string.
fn result(
    name: &str,
    status: InvariantStatus,
    host: &str,
    cause: Option<String>,
) -> InvariantResult {
    InvariantResult {
        name: name.to_owned(),
        status,
        tick: REPORT_TICK,
        host: host.to_owned(),
        cause,
        trace_digest: crate::TraceDigest::default(),
        semantic_digest: crate::TraceDigest::default(),
        spec_trace: None,
    }
}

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
pub(crate) async fn run_sim_observation_lww(file: &ClusterFile) -> InvariantResult {
    let name = Invariant::SimObservationLwwConverges.as_canonical();
    match ClusterWorld::build(&file.draws) {
        Ok(mut world) => drive(name, &mut world, &file.row).await,
        Err(violation) => failed_result(name, &violation),
    }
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

    async fn advance(&mut self, delta: Duration) {
        self.cluster.advance(delta).await;
    }

    async fn apply(&mut self, row: &ClusterRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            ClusterRow::Heal(_) => {
                trace.scenario("heal", "faults-cleared=0");
                Ok(())
            }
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

    fn safety(&self) -> Result<(), Violation> {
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

    fn liveness(&self) -> Result<(), Violation> {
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

    fn final_state(&self) -> String {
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

// ---------------------------------------------------------------------------
// ReplayEquivalenceProvisionRecord (workflow-primitive step 01-07, K4)
// ---------------------------------------------------------------------------
//
// Graduates the slice-1 `ReplayEquivalentEmptyWorkflow` placeholder
// (two-SimEntropy-transcripts) into a real journal replay driving the
// `WorkflowEngine` + `SimJournalStore` against the `ProvisionRecord`
// reference workflow. ADR-0064 §3/§6. K4 — the load-bearing KPI on the
// `cargo dst` critical path.

/// The fixed address the `ProvisionRecord` reference workflow's single
/// `ctx.run` provision-write effect is addressed at, in every evaluator
/// below.
const WF_TARGET: &str = "127.0.0.1:9000";

/// Construct the slice-01 instance correlation + id + spec for a
/// `ProvisionRecord` instance. Deterministic — no seed dependence beyond
/// the fixed instance id, so twin runs reproduce bit-for-bit.
fn provision_instance() -> (CorrelationKey, WorkflowId, WorkflowStart) {
    let spec = ProvisionRecord::spec();
    let correlation = CorrelationKey::derive(
        "wf-provision-0001",
        &ContentHash::of(ProvisionRecord::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-provision-0001")
        .unwrap_or_else(|_| unreachable!("wf-provision-0001 is a valid instance id"));
    (correlation, workflow_id, spec)
}

/// The command-index-0 `Started` entry the real `WorkflowEngine::start`
/// uninterrupted path now writes for `spec` (CA-4, ADR-0066 §2 / ADR-0064
/// §5). The crash-run constructors below drive a raw `ctx` via
/// [`JournalCursorHandle::new`] — bypassing `engine.start`, so they never
/// see the engine's `Started` write. Their hand-built crash journals must
/// nonetheless BEGIN with the SAME `Started` the engine writes, or the
/// replay-equivalence oracle (`entry_kinds`) sees the resumed trajectory
/// `[Started, …]` (the resume goes through `engine.start`, which finds the
/// `Started` already present and appends none) diverge from a crash journal
/// that opened with a bare `RunResult`.
///
/// The digests mirror the engine's `started_digests` derivation verbatim —
/// `ContentHash::of(spec.name…)` for both — so the entry is byte-identical
/// to the one `engine.start` would have written. Production is the source
/// of truth (`development.md` § "Production code is not shaped by
/// simulation"); this harness fixture mirrors it.
fn started_entry(spec: &WorkflowStart) -> LoadedEntry {
    let digest = ContentHash::of(spec.name.as_str().as_bytes());
    LoadedEntry::Command(JournalCommand::Started { spec_digest: digest, input_digest: digest })
}

/// Build a `WorkflowEngine` over the SHARED `journal` + `obs`, a fresh set
/// of `Sim*` ports, and a freshly-bound transport inbox so each boot
/// observes its OWN delivered-datagram count. The engine resolves
/// `ProvisionRecord` addressed at [`WF_TARGET`].
async fn provision_engine(
    seed: u64,
    journal: Arc<dyn JournalStore>,
    obs: Arc<dyn ObservationStore>,
) -> (WorkflowEngine, SimInbox) {
    let target: SocketAddr =
        WF_TARGET.parse().unwrap_or_else(|_| unreachable!("WF_TARGET is a valid socket addr"));
    let sim_transport = SimTransport::new();
    let inbox = sim_transport
        .bind_inbox(target)
        .await
        .unwrap_or_else(|_| unreachable!("SimTransport::bind_inbox is total"));

    let transport: Arc<dyn TransportTrait> = Arc::new(sim_transport);
    let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));

    let mut registry = WorkflowRegistry::new();
    registry.register(ProvisionRecord::spec().name, move || ProvisionRecord::new(target));

    let engine = WorkflowEngine::new(journal, clock, transport, entropy, registry, obs);
    (engine, inbox)
}

/// Count datagrams delivered to `inbox` within the drain budget — the
/// per-boot `SimTransport` effect-fire count.
async fn delivered_count(inbox: &mut SimInbox) -> usize {
    let mut count = 0usize;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), inbox.recv()).await {
        count += 1;
    }
    count
}

/// Drain the terminal `WorkflowStatus` for `correlation` off a
/// subscription that was taken BEFORE the engine drove the workflow to
/// terminal. `SimObservationStore::subscribe_all_events` returns a LIVE
/// broadcast stream (it does NOT replay a snapshot — `WorkflowTerminal`
/// rows are fan-out-only, never stored), so the subscription MUST be
/// opened before `engine.start` or the terminal row is missed. Returns
/// `None` if no terminal row arrives within the drain budget.
///
/// A [`SubscriptionEvent::Lagged`] on this stream is a structural
/// impossibility for these invariants — one workflow writes one terminal
/// row, and the drain consumes it well inside the 1024-deep broadcast
/// window. Surfacing it (rather than skipping) catches a real lag bug
/// instead of hiding it; the drain therefore fails loudly on `Lagged`.
async fn drain_terminal(
    subscription: &mut overdrive_core::traits::observation_store::LagAwareSubscription,
    correlation: &CorrelationKey,
) -> Option<WorkflowStatus> {
    use futures::StreamExt;
    use overdrive_core::traits::observation_store::SubscriptionEvent;
    for _ in 0..32 {
        match tokio::time::timeout(Duration::from_millis(100), subscription.next()).await {
            Ok(Some(SubscriptionEvent::Row(ObservationRow::WorkflowTerminal {
                correlation: got,
                status,
            }))) if &got == correlation => {
                return Some(status);
            }
            Ok(Some(SubscriptionEvent::Row(_))) => {}
            Ok(Some(SubscriptionEvent::Lagged { missed })) => {
                // The single-workflow / prompt-drain shape makes broadcast lag
                // impossible here; a `Lagged` means the broadcast window was
                // genuinely overrun — a real bug that would otherwise silently
                // skip the terminal row and weaken the invariant. Fail loudly.
                unreachable!(
                    "drain_terminal observed broadcast Lagged({{missed}}) — single-workflow \
                     terminal drain cannot lag; the broadcast window was overrun (missed={missed})"
                );
            }
            Ok(None) | Err(_) => break,
        }
    }
    None
}

/// Drive an uninterrupted `ProvisionRecord` run to terminal through the
/// engine; return the loaded journal trajectory + terminal result.
async fn run_uninterrupted(seed: u64) -> (Vec<LoadedEntry>, Option<WorkflowStatus>) {
    let (correlation, workflow_id, spec) = provision_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (engine, _inbox) = provision_engine(seed, Arc::clone(&journal), Arc::clone(&obs)).await;
    // Subscribe BEFORE driving — the WorkflowTerminal row is broadcast
    // live (never snapshotted), so a post-run subscriber would miss it.
    let Ok(mut subscription) = obs.subscribe_all_events().await else {
        return (Vec::new(), None);
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    engine.join_all().await;
    let trajectory = journal.load_journal(&workflow_id).await.unwrap_or_default();
    let terminal = drain_terminal(&mut subscription, &correlation).await;
    (trajectory, terminal)
}

/// Drive a crash-injected `ProvisionRecord` run.
///
/// Runs the `ctx.run("provision-write", ...)` step once (records step 0),
/// then drops the future BEFORE terminal — a process-local kill modelled
/// honestly. Returns the persisted journal (carrying the recorded
/// `RunResult`, NO `Terminal`) and the count of effect fires during this
/// pre-crash run.
async fn run_until_crash(seed: u64, journal: &Arc<dyn JournalStore>) -> (Vec<LoadedEntry>, usize) {
    let (_correlation, workflow_id, spec) = provision_instance();
    let target: SocketAddr =
        WF_TARGET.parse().unwrap_or_else(|_| unreachable!("WF_TARGET is a valid socket addr"));
    let sim_transport = SimTransport::new();
    let mut inbox = sim_transport
        .bind_inbox(target)
        .await
        .unwrap_or_else(|_| unreachable!("bind_inbox is total"));
    // The first start writes `Started` at command-index 0 (CA-4); the real
    // `engine.start` does this on the live path. The crash journal must open
    // with the SAME entry so the resumed trajectory (which re-enters through
    // `engine.start`, sees the `Started` already present, and appends none)
    // is byte-identical to an uninterrupted run. The raw-`ctx` step below
    // then records `RunResult` AFTER it — `[Started, RunResult]`.
    let _ = journal.append(&workflow_id, &started_entry(&spec)).await;
    {
        let cursor: Arc<dyn JournalCursor> = Arc::new(JournalCursorHandle::new(
            Arc::clone(journal),
            workflow_id.clone(),
            Vec::new(),
            JournalRetryEnv {
                clock: Arc::new(SimClock::new()),
                entropy: Arc::new(SimEntropy::new(seed)),
                shutdown: CancellationToken::new(),
            },
        ));
        let ctx = WorkflowCtx::new(
            Arc::new(SimClock::new()),
            Arc::new(sim_transport) as Arc<dyn TransportTrait>,
            Arc::new(SimEntropy::new(seed)),
            cursor,
        );
        // The recorded step — the same `ctx.run` durable step
        // `ProvisionRecord` performs. The ctx + future drop at the end of
        // this block model the crash BEFORE terminal.
        let _ = provision_write_step(&ctx, target).await;
    }
    let fires = delivered_count(&mut inbox).await;
    let trajectory = journal.load_journal(&workflow_id).await.unwrap_or_default();
    (trajectory, fires)
}

/// Perform the canonical `provision-write` durable step through `ctx.run`
/// — the same step the `ProvisionRecord` reference workflow runs. Mirrors
/// its body so the evaluators driving a raw ctx exercise the identical
/// recorded-step shape. Under Model Z (ADR-0065 §4) the step's `T` is the
/// transport's `usize` byte-count (the transport error folds into the
/// engine-absorbed transient via the blanket `From`), and `ctx.run` yields
/// `Result<usize, TerminalError>` — byte-identical recorded-step bytes to the
/// `ProvisionRecord` fixture so replay-equivalence (K4) holds.
async fn provision_write_step(
    ctx: &WorkflowCtx,
    target: SocketAddr,
) -> Result<usize, TerminalError> {
    let transport = Arc::clone(ctx.transport());
    let payload = bytes::Bytes::from_static(ProvisionRecord::PAYLOAD);
    ctx.run("provision-write", async move { Ok(transport.send_datagram(target, payload).await?) })
        .await
}

/// Evaluate `ReplayEquivalenceProvisionRecord` (K4).
///
/// Drives the three-run crash-resume shape (ADR-0064 §3): uninterrupted,
/// crash-injected, resumed-from-journal. Asserts the resumed trajectory is
/// byte-identical to the uninterrupted one AND the resumed run reaches a
/// terminal `WorkflowStatus` (bounded progress).
#[must_use]
pub async fn evaluate_replay_equivalence_provision_record(seed: u64) -> InvariantResult {
    let name = "replay-equivalence-provision-record";
    let fail = |cause: String| result(name, InvariantStatus::Fail, "host-0", Some(cause));

    // (1) Uninterrupted run — the reference trajectory.
    let (uninterrupted, uninterrupted_terminal) = run_uninterrupted(seed).await;
    let Some(uninterrupted_terminal) = uninterrupted_terminal else {
        return fail("uninterrupted run did not reach a terminal WorkflowStatus".to_owned());
    };

    // (2) Crash-injected run on a fresh shared journal — records step 0,
    //     no Terminal.
    let (correlation, workflow_id, spec) = provision_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let (pre_resume, _crash_fires) = run_until_crash(seed, &journal).await;
    if !pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
    {
        return fail(format!("crash run left no recorded RunResult: {pre_resume:?}"));
    }
    if pre_resume.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. })))
    {
        return fail(format!("crash run wrote a Terminal before the crash: {pre_resume:?}"));
    }

    // (3) Resume from the persisted journal through the engine.
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (engine, mut resume_inbox) =
        provision_engine(seed, Arc::clone(&journal), Arc::clone(&obs)).await;
    // Subscribe BEFORE driving the resumed run — the terminal row is
    // broadcast live, not snapshotted.
    let mut resume_sub = match obs.subscribe_all_events().await {
        Ok(s) => s,
        Err(err) => return fail(format!("resume subscribe_all_events failed: {err}")),
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    engine.join_all().await;

    // Exactly-once on resume: the resumed boot re-fired the effect ZERO
    // times (replay short-circuited the recorded call).
    let resume_fires = delivered_count(&mut resume_inbox).await;
    if resume_fires != 0 {
        return fail(format!(
            "resume re-fired the recorded ctx.run effect {resume_fires} times (must be 0)"
        ));
    }

    // assert_eventually!(is_terminal): the resumed run reached terminal.
    let Some(resumed_terminal) = drain_terminal(&mut resume_sub, &correlation).await else {
        return fail(
            "resumed run did not reach a terminal WorkflowStatus (no bounded progress)".to_owned(),
        );
    };

    // Replay-equivalence: the resumed trajectory is byte-identical to the
    // uninterrupted one, and the terminal results match.
    let resumed = journal.load_journal(&workflow_id).await.unwrap_or_default();

    // (b) — Started-at-command-index-0 full-command-sequence equality (D6 /
    // ADR-0064 §6; step 01-06). WIDENS the prior "recorded RunResult matches"
    // equality to a FULL command-kind-sequence equality that pins `Started`
    // at command-index 0 in BOTH runs. This is the regression guard that
    // would have caught the trap: a dropped `Started` write (no `Started` at
    // command-index 0) or a divergent command sequence fails here.
    if let Some(cause) =
        assert_started_at_index_0_and_command_sequence_identical(&resumed, &uninterrupted)
    {
        return fail(cause);
    }
    // The recorded-step contents (each RunResult's name + bytes) match — the
    // command-kind sequence equality above pins the SHAPE; this pins the
    // deterministic CONTENT of the replayed steps.
    if recorded_run_steps(&resumed) != recorded_run_steps(&uninterrupted) {
        return fail(format!(
            "resumed recorded RunResult steps differ from uninterrupted: \
             {resumed:?} vs {uninterrupted:?}"
        ));
    }
    if !resumed.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. }))) {
        return fail(format!("resumed run did not append a Terminal entry: {resumed:?}"));
    }
    if resumed_terminal != uninterrupted_terminal {
        return fail(format!(
            "resumed terminal {resumed_terminal:?} != uninterrupted {uninterrupted_terminal:?}"
        ));
    }

    // Slice 02 (step 02-02): extend the SAME named invariant — not a new
    // family (the verbatim constraint) — to also exercise the 3-await
    // `ctx.run → ctx.sleep → ctx.run` shape across a crash that SPANS the
    // sleep window. Replay-equivalence (K4) must hold across the durable
    // sleep, seeded and reproducible. SINGLE-NODE only (D3 / #205).
    if let Some(cause) = check_replay_equivalence_across_sleep(seed).await {
        return fail(cause);
    }

    // Slice 03 (step 03-02): extend the SAME named invariant again — not a
    // new family — to also exercise the `ctx.wait_for_signal →
    // ctx.emit_action → terminal` shape across a crash WHILE blocked on the
    // signal. Replay-equivalence (K4) must hold across the durable signal
    // wait + emit, seeded and reproducible. SINGLE-NODE only (D3 / #205).
    if let Some(cause) = check_replay_equivalence_across_signal_emit(seed).await {
        return fail(cause);
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

// ---------------------------------------------------------------------------
// ReplayEquivalenceProvisionRecord — slice 03 signal+emit extension (03-02)
// ---------------------------------------------------------------------------
//
// Drives `ProvisionRecordWithSignalEmit` (the slice-03 `ctx.wait_for_signal
// → ctx.emit_action → terminal` reference consumer) through a crash-resume
// shape where the crash lands WHILE blocked on the ABSENT signal: the
// pre-crash run records `SignalAwaited` and parks on the absent signal
// (NEVER reaching `SignalSeen` / `ActionEmitted` / `Terminal`); on resume
// the recorded `SignalAwaited` is replayed-past (no duplicate) and the run
// RE-BLOCKS on the SAME signal, then — once the signal is written —
// records `SignalSeen`, emits exactly once, and reaches terminal. The
// resumed trajectory is byte-identical (entry kinds) to an uninterrupted
// run, and the downstream effect fires exactly once across the crash (K1).
// ADR-0066 §2, ADR-0064 §4/§6.

/// The signal value the signal+emit reference workflow's producer writes.
const WF_SIGNAL_VALUE: &str = "provision-signal-ready";

/// Construct the instance correlation + id + spec for a
/// `ProvisionRecordWithSignalEmit` instance. Deterministic — fixed instance
/// id, so twin runs reproduce bit-for-bit.
fn provision_signal_instance() -> (CorrelationKey, WorkflowId, WorkflowStart) {
    let spec = ProvisionRecordWithSignalEmit::spec();
    let correlation = CorrelationKey::derive(
        "wf-provision-signal-inv-0001",
        &ContentHash::of(ProvisionRecordWithSignalEmit::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-provision-signal-inv-0001")
        .unwrap_or_else(|_| unreachable!("wf-provision-signal-inv-0001 is a valid instance id"));
    (correlation, workflow_id, spec)
}

/// Build a `WorkflowEngine` over the SHARED `journal` + `obs`, a fresh set
/// of `Sim*` ports, resolving `ProvisionRecordWithSignalEmit`. Returns the
/// `SimClock` so the caller can advance logical time (the harness owns
/// logical time — `SimClock::sleep` parks, it never auto-advances).
fn provision_signal_engine(
    seed: u64,
    journal: Arc<dyn JournalStore>,
    obs: Arc<dyn ObservationStore>,
) -> (WorkflowEngine, Arc<SimClock>) {
    let sim_clock = Arc::new(SimClock::new());
    let transport: Arc<dyn TransportTrait> = Arc::new(SimTransport::new());
    let clock: Arc<dyn Clock> = sim_clock.clone();
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));

    let mut registry = WorkflowRegistry::new();
    registry.register(ProvisionRecordWithSignalEmit::spec().name, || {
        ProvisionRecordWithSignalEmit::new(
            ProvisionRecordWithSignalEmit::signal_key(),
            Action::Noop,
        )
    });

    let engine = WorkflowEngine::new(journal, clock, transport, entropy, registry, obs);
    (engine, sim_clock)
}

/// Count Actions emitted on the engine's Action channel within a drain
/// budget — the per-boot emit-fire count.
async fn drained_emit_count(
    rx: &mut overdrive_control_plane::workflow_runtime::ActionEmitReceiver,
) -> usize {
    let mut count = 0usize;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(20), rx.recv()).await {
        count += 1;
    }
    count
}

/// Write the matching signal row, then drive the engine to terminal,
/// advancing the `SimClock` so the live/replay signal poll resolves.
async fn drive_signal_to_terminal(
    engine: &WorkflowEngine,
    obs: &Arc<dyn ObservationStore>,
    clock: &Arc<SimClock>,
) {
    let _ = obs
        .write(ObservationWrite::Signal {
            key: ProvisionRecordWithSignalEmit::signal_key(),
            value: SignalValue::new(WF_SIGNAL_VALUE),
        })
        .await;
    let driver = Arc::clone(clock);
    let ticker = tokio::spawn(async move {
        for _ in 0..16 {
            tokio::task::yield_now().await;
            driver.tick(Duration::from_millis(100));
        }
    });
    engine.join_all().await;
    let _ = ticker.await;
}

/// Drive an uninterrupted `ProvisionRecordWithSignalEmit` run to terminal;
/// return the loaded journal trajectory + terminal result.
async fn run_signal_uninterrupted(seed: u64) -> (Vec<LoadedEntry>, Option<WorkflowStatus>) {
    let (correlation, workflow_id, spec) = provision_signal_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (engine, clock) = provision_signal_engine(seed, Arc::clone(&journal), Arc::clone(&obs));
    let _emits = engine.take_action_emit_receiver().await;
    let Ok(mut subscription) = obs.subscribe_all_events().await else {
        return (Vec::new(), None);
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    drive_signal_to_terminal(&engine, &obs, &clock).await;
    let trajectory = journal.load_journal(&workflow_id).await.unwrap_or_default();
    let terminal = drain_terminal(&mut subscription, &correlation).await;
    (trajectory, terminal)
}

/// Drive a `ProvisionRecordWithSignalEmit` run that crashes WHILE blocked
/// on the ABSENT signal: start the run, advance logical time WITHOUT
/// writing the signal (so the wait stays blocked), then drop the engine +
/// task at the end of this scope — a process-local kill DURING the block.
/// Returns `(pre_crash_emit_count, persisted_journal)` on success, or
/// `Err(cause)` if the emit receiver could not be taken.
async fn run_signal_until_crash_while_blocked(
    seed: u64,
    journal: &Arc<dyn JournalStore>,
    obs: &Arc<dyn ObservationStore>,
    spec: &WorkflowStart,
    correlation: &CorrelationKey,
    workflow_id: &WorkflowId,
) -> Result<(usize, Vec<LoadedEntry>), String> {
    let (engine, clock) = provision_signal_engine(seed, Arc::clone(journal), Arc::clone(obs));
    let Some(mut emits) = engine.take_action_emit_receiver().await else {
        return Err("crash engine had no emit receiver".to_owned());
    };
    let _ = engine.start(spec, correlation, workflow_id).await;
    // Advance logical time WITHOUT writing the signal — the wait must stay
    // blocked. The engine + task drop at the end of this fn model the crash
    // WHILE blocked.
    for _ in 0..8 {
        tokio::task::yield_now().await;
        clock.tick(Duration::from_millis(100));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let emit_count = drained_emit_count(&mut emits).await;
    let trajectory = journal.load_journal(workflow_id).await.unwrap_or_default();
    Ok((emit_count, trajectory))
}

/// Slice-03 signal+emit extension of `ReplayEquivalenceProvisionRecord`
/// (K4). Drives a crash WHILE blocked on the absent signal, then resumes
/// and satisfies the signal. Returns `None` on success, or `Some(cause)`
/// naming the first violated property.
async fn check_replay_equivalence_across_signal_emit(seed: u64) -> Option<String> {
    // (1) Uninterrupted run — the reference trajectory across signal+emit.
    let (uninterrupted, uninterrupted_terminal) = run_signal_uninterrupted(seed).await;
    let uninterrupted_terminal = uninterrupted_terminal?;
    for kind in ["SignalAwaited", "SignalSeen", "ActionEmitted"] {
        if !entry_kinds(&uninterrupted).contains(&kind) {
            return Some(format!(
                "uninterrupted signal+emit run missing {kind}: {uninterrupted:?}"
            ));
        }
    }

    // (2) Crash-injected run on a fresh SHARED journal+obs: start blocked on
    //     the ABSENT signal, advance logical time (which must NOT satisfy
    //     the wait), then crash mid-block. The journal must carry
    //     SignalAwaited with NO SignalSeen / ActionEmitted / Terminal.
    let (correlation, workflow_id, spec) = provision_signal_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (crash_pre_emits, pre_resume) = match run_signal_until_crash_while_blocked(
        seed,
        &journal,
        &obs,
        &spec,
        &correlation,
        &workflow_id,
    )
    .await
    {
        Ok(out) => out,
        Err(cause) => return Some(cause),
    };
    if crash_pre_emits != 0 {
        return Some(format!(
            "crash run emitted {crash_pre_emits} Actions while blocked on the signal (expected 0)"
        ));
    }
    if !pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::SignalAwaited { .. })))
    {
        return Some(format!("crash run did not block (no SignalAwaited): {pre_resume:?}"));
    }
    if pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Notification(JournalNotification::SignalSeen { .. })))
    {
        return Some(format!(
            "crash run was NOT blocked (SignalSeen present) — the signal resolved prematurely: \
             {pre_resume:?}"
        ));
    }
    if pre_resume.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. })))
    {
        return Some(format!("crash run wrote a Terminal before the crash: {pre_resume:?}"));
    }

    // (3) Resume: re-block on the SAME signal (advance time, no signal yet),
    //     then write the signal and drive to terminal. The recorded
    //     SignalAwaited is replayed-past (no duplicate); the emit fires once.
    let (engine, clock) = provision_signal_engine(seed, Arc::clone(&journal), Arc::clone(&obs));
    let Some(mut resume_emits) = engine.take_action_emit_receiver().await else {
        return Some("resume engine had no emit receiver".to_owned());
    };
    let mut resume_sub = match obs.subscribe_all_events().await {
        Ok(s) => s,
        Err(err) => return Some(format!("resume subscribe_all_events failed: {err}")),
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    // Re-block check: advance time WITHOUT the signal — must stay blocked.
    for _ in 0..4 {
        tokio::task::yield_now().await;
        clock.tick(Duration::from_millis(100));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    if drained_emit_count(&mut resume_emits).await != 0 {
        return Some(
            "resumed run emitted before the signal arrived (lost the re-block)".to_owned(),
        );
    }
    // Satisfy the signal; drive to terminal.
    drive_signal_to_terminal(&engine, &obs, &clock).await;
    let resume_fires = drained_emit_count(&mut resume_emits).await;
    if resume_fires != 1 {
        return Some(format!(
            "resumed run emitted {resume_fires} Actions (expected exactly 1 — the post-block emit)"
        ));
    }

    let Some(resumed_terminal) = drain_terminal(&mut resume_sub, &correlation).await else {
        return Some(
            "resumed signal+emit run did not reach a terminal WorkflowStatus (no bounded progress)"
                .to_owned(),
        );
    };

    // (4) K4 — replay-equivalence across signal+emit (extracted helper).
    let resumed = journal.load_journal(&workflow_id).await.unwrap_or_default();
    if let Some(cause) = assert_signal_replay_equivalence(
        &resumed,
        &uninterrupted,
        &resumed_terminal,
        &uninterrupted_terminal,
    ) {
        return Some(cause);
    }

    // (c) — notification-not-as-command cursor-advance guard (D6 / ADR-0064
    // §6; step 01-06). The resumed signal+emit trajectory carries an
    // interleaved `SignalSeen` notification. Drive its author await-points
    // through a real cursor and OBSERVE the `SignalSeen` is resolved by
    // `SignalKey` lookup OFF the positional walk, while the command-cursor
    // advances over the `SignalAwaited` + `ActionEmitted` COMMANDS only. The
    // structural guard for the trap's twin — a notification consumed as a
    // command.
    assert_notification_not_as_command(&resumed).await
}

/// K4 replay-equivalence assertion across the signal+emit shape: the
/// resumed trajectory must match the uninterrupted one in (a) entry-kind
/// sequence and (b) recorded-step contents, carry exactly ONE
/// `SignalAwaited` (the resume re-blocked on the SAME one, appending no
/// duplicate), append a `Terminal`, and reach the same terminal result.
/// Returns `None` on equivalence, `Some(cause)` on the first violation.
fn assert_signal_replay_equivalence(
    resumed: &[LoadedEntry],
    uninterrupted: &[LoadedEntry],
    resumed_terminal: &WorkflowStatus,
    uninterrupted_terminal: &WorkflowStatus,
) -> Option<String> {
    if !entry_kinds_match(resumed, uninterrupted) {
        return Some(format!(
            "resumed signal+emit entry-kind sequence differs from uninterrupted: {resumed:?} vs \
             {uninterrupted:?}"
        ));
    }
    if recorded_run_steps(resumed) != recorded_run_steps(uninterrupted) {
        return Some(format!(
            "resumed signal+emit recorded steps differ from uninterrupted: {resumed:?} vs \
             {uninterrupted:?}"
        ));
    }
    let awaited_count = resumed
        .iter()
        .filter(|e| matches!(e, LoadedEntry::Command(JournalCommand::SignalAwaited { .. })))
        .count();
    if awaited_count != 1 {
        return Some(format!(
            "resumed run has {awaited_count} SignalAwaited entries (expected 1 — re-block appends \
             no duplicate): {resumed:?}"
        ));
    }
    if !resumed.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. }))) {
        return Some(format!("resumed signal+emit run did not append a Terminal: {resumed:?}"));
    }
    if resumed_terminal != uninterrupted_terminal {
        return Some(format!(
            "resumed signal+emit terminal {resumed_terminal:?} != uninterrupted \
             {uninterrupted_terminal:?}"
        ));
    }
    None
}

// ---------------------------------------------------------------------------
// ReplayEquivalenceProvisionRecord — slice 02 sleep extension (step 02-02)
// ---------------------------------------------------------------------------
//
// Drives `ProvisionRecordWithSleep` (the slice-02 `ctx.run → ctx.sleep →
// ctx.run` reference consumer landed in 02-01) through the SAME three-run
// crash-resume shape the slice-01 body above drives — but the crash now
// SPANS the sleep window: it lands AFTER the pre-sleep `ctx.run` records
// and the `ctx.sleep` arms its deadline, but BEFORE the post-sleep
// `ctx.run`. On resume the recorded pre-sleep `RunResult` is replayed
// (exactly-once, K1), the sleep recomputes the remaining wait from the
// recorded `deadline_unix` (an input, never a "remaining" cache; the
// post-sleep `ctx.run` fires only at/after the ORIGINAL deadline, K3), and
// the resumed trajectory is byte-identical to the uninterrupted one (K4).
// ADR-0066 §2, ADR-0064 §3/§6.

/// Two fixed addresses the `ProvisionRecordWithSleep` reference workflow's
/// pre-sleep / post-sleep `ctx.run` effects are addressed at. Distinct from
/// [`WF_TARGET`] so the sleep-shape evaluator's inboxes never collide with
/// the slice-01 single-effect evaluator's inbox.
const WF_SLEEP_PRE_TARGET: &str = "127.0.0.1:9010";
const WF_SLEEP_POST_TARGET: &str = "127.0.0.1:9011";
/// The logical wait the sleep-shape reference workflow arms via `ctx.sleep`.
const WF_SLEEP: Duration = Duration::from_secs(30);

/// Construct the instance correlation + id + spec for a
/// `ProvisionRecordWithSleep` instance. Deterministic — fixed instance id,
/// so twin runs reproduce bit-for-bit.
fn provision_sleep_instance() -> (CorrelationKey, WorkflowId, WorkflowStart) {
    let spec = ProvisionRecordWithSleep::spec();
    let correlation = CorrelationKey::derive(
        "wf-provision-sleep-inv-0001",
        &ContentHash::of(ProvisionRecordWithSleep::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-provision-sleep-inv-0001")
        .unwrap_or_else(|_| unreachable!("wf-provision-sleep-inv-0001 is a valid instance id"));
    (correlation, workflow_id, spec)
}

/// Build a `WorkflowEngine` over the SHARED `journal` + `obs`, a fresh set
/// of `Sim*` ports, and freshly-bound pre/post transport inboxes. Returns
/// the engine's `SimClock` so the caller can advance logical time past the
/// sleep deadline (the harness owns logical time — `SimClock::sleep` parks,
/// it never auto-advances). The engine resolves `ProvisionRecordWithSleep`.
async fn provision_sleep_engine(
    seed: u64,
    journal: Arc<dyn JournalStore>,
    obs: Arc<dyn ObservationStore>,
) -> (WorkflowEngine, Arc<SimClock>, SimInbox, SimInbox) {
    let pre: SocketAddr = WF_SLEEP_PRE_TARGET
        .parse()
        .unwrap_or_else(|_| unreachable!("WF_SLEEP_PRE_TARGET is a valid socket addr"));
    let post: SocketAddr = WF_SLEEP_POST_TARGET
        .parse()
        .unwrap_or_else(|_| unreachable!("WF_SLEEP_POST_TARGET is a valid socket addr"));
    let sim_transport = SimTransport::new();
    let pre_inbox =
        sim_transport.bind_inbox(pre).await.unwrap_or_else(|_| unreachable!("bind_inbox is total"));
    let post_inbox = sim_transport
        .bind_inbox(post)
        .await
        .unwrap_or_else(|_| unreachable!("bind_inbox is total"));

    let sim_clock = Arc::new(SimClock::new());
    let transport: Arc<dyn TransportTrait> = Arc::new(sim_transport);
    let clock: Arc<dyn Clock> = sim_clock.clone();
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));

    let mut registry = WorkflowRegistry::new();
    registry.register(ProvisionRecordWithSleep::spec().name, move || {
        ProvisionRecordWithSleep::new(pre, post, WF_SLEEP)
    });

    let engine = WorkflowEngine::new(journal, clock, transport, entropy, registry, obs);
    (engine, sim_clock, pre_inbox, post_inbox)
}

/// Drive the engine to terminal, advancing the `SimClock` past the sleep
/// deadline on a concurrent task so the live/replay sleep park resolves.
/// `SimClock::sleep` parks on a deadline; only `tick` wakes it — so without
/// this concurrent advance `join_all` would hang on the parked workflow.
async fn drive_sleep_to_terminal(engine: &WorkflowEngine, clock: &Arc<SimClock>) {
    let driver = Arc::clone(clock);
    let ticker = tokio::spawn(async move {
        // Advance well past the deadline in a few ticks; each `tick` wakes
        // any parked `SimClock` timer whose deadline has now passed.
        for _ in 0..8 {
            tokio::task::yield_now().await;
            driver.tick(WF_SLEEP);
        }
    });
    engine.join_all().await;
    let _ = ticker.await;
}

/// Drive a crash-injected `ProvisionRecordWithSleep` run whose crash SPANS
/// the sleep window: the pre-sleep `ctx.run` records (fires the pre effect
/// once) and the `ctx.sleep` arms its `SleepArmed` deadline and parks — then
/// the future is dropped mid-park WITHOUT advancing logical time. A
/// process-local kill DURING the sleep, modelled honestly. Returns the
/// persisted journal (pre-sleep `RunResult` + `SleepArmed`, NO post-sleep
/// run, NO `Terminal`) and the pre/post effect-fire counts of this run.
async fn run_until_crash_in_sleep(
    seed: u64,
    journal: &Arc<dyn JournalStore>,
) -> (Vec<LoadedEntry>, usize, usize) {
    let (_correlation, workflow_id, spec) = provision_sleep_instance();
    let pre: SocketAddr =
        WF_SLEEP_PRE_TARGET.parse().unwrap_or_else(|_| unreachable!("WF_SLEEP_PRE_TARGET valid"));
    let post: SocketAddr =
        WF_SLEEP_POST_TARGET.parse().unwrap_or_else(|_| unreachable!("WF_SLEEP_POST_TARGET valid"));
    let sim_transport = SimTransport::new();
    let mut pre_inbox =
        sim_transport.bind_inbox(pre).await.unwrap_or_else(|_| unreachable!("bind_inbox total"));
    let mut post_inbox =
        sim_transport.bind_inbox(post).await.unwrap_or_else(|_| unreachable!("bind_inbox total"));
    // Open the crash journal with `Started` at command-index 0 (CA-4) — the
    // same leading command `engine.start` writes on the live path — so the
    // resumed sleep-shape trajectory stays byte-identical to an
    // uninterrupted one. The raw-`ctx` `RunResult` + `SleepArmed` follow it.
    let _ = journal.append(&workflow_id, &started_entry(&spec)).await;
    {
        let cursor: Arc<dyn JournalCursor> = Arc::new(JournalCursorHandle::new(
            Arc::clone(journal),
            workflow_id.clone(),
            Vec::new(),
            JournalRetryEnv {
                clock: Arc::new(SimClock::new()),
                entropy: Arc::new(SimEntropy::new(seed)),
                shutdown: CancellationToken::new(),
            },
        ));
        let ctx = WorkflowCtx::new(
            Arc::new(SimClock::new()),
            Arc::new(sim_transport) as Arc<dyn TransportTrait>,
            Arc::new(SimEntropy::new(seed)),
            cursor,
        );
        // Pre-sleep durable step — the same `ctx.run` the author body runs.
        // Model Z shape: `T = usize` (the transport byte-count), so the
        // recorded `RunResult` bytes are byte-identical to the migrated
        // `ProvisionRecordWithSleep` fixture (replay-equivalence, K4).
        let pre_transport = Arc::clone(ctx.transport());
        let pre_payload = bytes::Bytes::from_static(ProvisionRecordWithSleep::FIRST_PAYLOAD);
        let _ = ctx
            .run("provision-write-pre-sleep", async move {
                Ok(pre_transport.send_datagram(pre, pre_payload).await?)
            })
            .await;
        // Arm the sleep + park, then "crash" mid-park: the sleep appends
        // `SleepArmed` and parks (logical time NOT advanced), then the
        // ctx + future are dropped at the end of this block.
        let sleeper = tokio::spawn(async move { ctx.sleep(WF_SLEEP).await });
        tokio::task::yield_now().await;
        sleeper.abort();
        let _ = sleeper.await;
    }
    let pre_fires = delivered_count(&mut pre_inbox).await;
    let post_fires = delivered_count(&mut post_inbox).await;
    let trajectory = journal.load_journal(&workflow_id).await.unwrap_or_default();
    (trajectory, pre_fires, post_fires)
}

/// Drive an uninterrupted `ProvisionRecordWithSleep` run to terminal through
/// the engine; return the loaded journal trajectory + terminal result.
async fn run_sleep_uninterrupted(seed: u64) -> (Vec<LoadedEntry>, Option<WorkflowStatus>) {
    let (correlation, workflow_id, spec) = provision_sleep_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (engine, clock, _pre, _post) =
        provision_sleep_engine(seed, Arc::clone(&journal), Arc::clone(&obs)).await;
    let Ok(mut subscription) = obs.subscribe_all_events().await else {
        return (Vec::new(), None);
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    drive_sleep_to_terminal(&engine, &clock).await;
    let trajectory = journal.load_journal(&workflow_id).await.unwrap_or_default();
    let terminal = drain_terminal(&mut subscription, &correlation).await;
    (trajectory, terminal)
}

/// Slice-02 sleep extension of `ReplayEquivalenceProvisionRecord` (K4).
///
/// Drives the three-run crash-resume shape over the `ctx.run → ctx.sleep →
/// ctx.run` workflow, with the crash SPANNING the sleep window. Returns
/// `None` on success, or `Some(cause)` naming the first violated property.
async fn check_replay_equivalence_across_sleep(seed: u64) -> Option<String> {
    // (1) Uninterrupted run — the reference trajectory across the sleep.
    let (uninterrupted, uninterrupted_terminal) = run_sleep_uninterrupted(seed).await;
    let uninterrupted_terminal = uninterrupted_terminal?;
    if !uninterrupted
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::SleepArmed { .. })))
    {
        return Some(format!(
            "uninterrupted sleep run recorded no SleepArmed entry: {uninterrupted:?}"
        ));
    }

    // (2) Crash-injected run on a fresh shared journal — pre-sleep RunResult
    //     + SleepArmed, no post-sleep run, no Terminal. The pre-sleep effect
    //     fires exactly once; the post-sleep effect never fires (the crash
    //     is DURING the sleep).
    let (_correlation, workflow_id, spec) = provision_sleep_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let (pre_resume, crash_pre_fires, crash_post_fires) =
        run_until_crash_in_sleep(seed, &journal).await;
    if crash_pre_fires != 1 {
        return Some(format!(
            "crash run fired the pre-sleep effect {crash_pre_fires} times (expected 1)"
        ));
    }
    if crash_post_fires != 0 {
        return Some(format!(
            "crash run fired the post-sleep effect {crash_post_fires} times (the crash spans the \
             sleep — it must be 0)"
        ));
    }
    if let Some(cause) = crash_journal_spans_sleep_shape(&pre_resume) {
        return Some(cause);
    }

    // (3) Resume from the persisted journal through the engine. The recorded
    //     pre-sleep RunResult is replayed (NO re-fire, K1); the sleep
    //     recomputes the remaining wait from the recorded deadline; the
    //     post-sleep run fires once (K3); the run reaches terminal.
    let (correlation, _wid, _spec2) = provision_sleep_instance();
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let (engine, clock, mut resume_pre_inbox, mut resume_post_inbox) =
        provision_sleep_engine(seed, Arc::clone(&journal), Arc::clone(&obs)).await;
    let mut resume_sub = match obs.subscribe_all_events().await {
        Ok(s) => s,
        Err(err) => return Some(format!("resume subscribe_all_events failed: {err}")),
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    drive_sleep_to_terminal(&engine, &clock).await;

    // K1 — the pre-sleep `ctx.run` is replayed on resume: ZERO re-fires.
    let resume_pre_fires = delivered_count(&mut resume_pre_inbox).await;
    if resume_pre_fires != 0 {
        return Some(format!(
            "resume re-fired the recorded pre-sleep effect {resume_pre_fires} times (must be 0)"
        ));
    }
    // The post-sleep `ctx.run` was never recorded pre-crash → it is live on
    // resume and fires exactly once at/after the original deadline (K3).
    let resume_post_fires = delivered_count(&mut resume_post_inbox).await;
    if resume_post_fires != 1 {
        return Some(format!(
            "post-sleep effect fired {resume_post_fires} times on resume (expected exactly 1)"
        ));
    }

    let Some(resumed_terminal) = drain_terminal(&mut resume_sub, &correlation).await else {
        return Some(
            "resumed sleep run did not reach a terminal WorkflowStatus (no bounded progress)"
                .to_owned(),
        );
    };

    // K4 — replay-equivalence across the sleep. The resumed trajectory must
    // match the uninterrupted one in (a) the ordered sequence of entry
    // KINDS and (b) the deterministic recorded-step CONTENTS (each
    // `RunResult`'s name + result bytes). The clock-derived `SleepArmed
    // { deadline_unix }` is an INPUT computed from the live clock, so its
    // absolute value differs between two independently-constructed
    // `SimClock`s (each captures its own wall-clock `unix_epoch`); requiring
    // it to be byte-identical across the uninterrupted vs resumed clocks
    // would be asserting clock-epoch identity, not replay-equivalence. The
    // load-bearing replay property is instead: the resumed run REPLAYS the
    // crash run's recorded `SleepArmed` (it does NOT re-arm a fresh
    // deadline) — proven by the resumed trajectory carrying exactly the
    // crash run's recorded deadline.
    let resumed = journal.load_journal(&workflow_id).await.unwrap_or_default();
    if !entry_kinds_match(&resumed, &uninterrupted) {
        return Some(format!(
            "resumed sleep entry-kind sequence differs from uninterrupted: {resumed:?} vs \
             {uninterrupted:?}"
        ));
    }
    if recorded_run_steps(&resumed) != recorded_run_steps(&uninterrupted) {
        return Some(format!(
            "resumed sleep recorded RunResult steps differ from uninterrupted: {resumed:?} vs \
             {uninterrupted:?}"
        ));
    }
    // The resumed SleepArmed deadline is the crash run's recorded one
    // (replay re-armed nothing) — pre_resume is the crash journal.
    if sleep_armed_deadline(&resumed) != sleep_armed_deadline(&pre_resume) {
        return Some(format!(
            "resumed run re-armed the sleep instead of replaying the recorded deadline: \
             resumed={resumed:?} crash={pre_resume:?}"
        ));
    }
    if !resumed.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. }))) {
        return Some(format!("resumed sleep run did not append a Terminal entry: {resumed:?}"));
    }
    if resumed_terminal != uninterrupted_terminal {
        return Some(format!(
            "resumed sleep terminal {resumed_terminal:?} != uninterrupted {uninterrupted_terminal:?}"
        ));
    }

    None
}

/// Assert the crash-injected sleep run's persisted journal has the
/// pre-sleep crash shape: a recorded pre-sleep `RunResult` AND a
/// `SleepArmed` (the crash spanned the sleep window) AND NO `Terminal`
/// (the crash landed before terminal). Returns `Some(cause)` on the first
/// violation, `None` when all three hold.
fn crash_journal_spans_sleep_shape(pre_resume: &[LoadedEntry]) -> Option<String> {
    if !pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
    {
        return Some(format!("crash run left no recorded pre-sleep RunResult: {pre_resume:?}"));
    }
    if !pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::SleepArmed { .. })))
    {
        return Some(format!("crash run did not span the sleep (no SleepArmed): {pre_resume:?}"));
    }
    if pre_resume.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. })))
    {
        return Some(format!("crash run wrote a Terminal before the crash: {pre_resume:?}"));
    }
    None
}

/// The stable kind label of a single [`JournalCommand`] — the per-variant
/// projection both [`entry_kinds`] and [`command_kinds`] share so the six
/// command arms live in exactly ONE place (they drifted as two verbatim
/// copies before). Mirrors the production `command_kind` determinism-gate
/// label (`workflow_runtime`), but is defined here independently: that one
/// is crate-private to the control-plane and serves the fail-closed gate;
/// this serves the sim replay-equivalence oracle.
const fn journal_command_kind(command: &JournalCommand) -> &'static str {
    match command {
        JournalCommand::Started { .. } => "Started",
        JournalCommand::RunResult { .. } => "RunResult",
        JournalCommand::SleepArmed { .. } => "SleepArmed",
        JournalCommand::SignalAwaited { .. } => "SignalAwaited",
        JournalCommand::ActionEmitted { .. } => "ActionEmitted",
        JournalCommand::RetryAttempted { .. } => "RetryAttempted",
        JournalCommand::Terminal { .. } => "Terminal",
    }
}

/// The ordered sequence of journal-entry KINDS — the replay-equivalence
/// shape oracle that ignores clock-derived absolute values (a `SleepArmed`
/// deadline is computed from the live clock's wall-clock epoch).
///
/// Classifies the typed [`LoadedEntry`] boundary sum (D1): commands and
/// notifications interleave in one ordered run; the kind string names the
/// inner variant regardless of class — `SignalSeen` is a notification,
/// every other kind is a command (delegated to [`journal_command_kind`]).
fn entry_kinds(run: &[LoadedEntry]) -> Vec<&'static str> {
    run.iter()
        .map(|e| match e {
            LoadedEntry::Command(command) => journal_command_kind(command),
            LoadedEntry::Notification(JournalNotification::SignalSeen { .. }) => "SignalSeen",
        })
        .collect()
}

/// Whether two runs have the same ordered sequence of entry kinds.
fn entry_kinds_match(a: &[LoadedEntry], b: &[LoadedEntry]) -> bool {
    entry_kinds(a) == entry_kinds(b)
}

/// The ordered command-kind sequence of `run` — the kinds of the
/// `LoadedEntry::Command`s ONLY, in append order (step 01-06, D6 / ADR-0064
/// §6). This is the positional command walk the cursor consumes: the
/// `Vec<JournalCommand>` partition `partition_loaded_run` produces.
/// Notifications (`SignalSeen`) are OFF the walk and are excluded — they are
/// `SignalKey`-correlated, never walked as a command (D2). A command-cursor
/// advances by exactly 1 per command and ZERO per notification, so the
/// length of this sequence IS the total command-cursor advance count for a
/// full replay of `run`.
fn command_kinds(run: &[LoadedEntry]) -> Vec<&'static str> {
    run.iter()
        .filter_map(|e| match e {
            LoadedEntry::Command(command) => Some(journal_command_kind(command)),
            LoadedEntry::Notification(JournalNotification::SignalSeen { .. }) => None,
        })
        .collect()
}

/// The number of `LoadedEntry::Notification`s in `run` — the
/// `SignalKey`-correlated entries that live OFF the positional command walk
/// (step 01-06, D6). These NEVER advance the command-cursor; the
/// [`assert_notification_not_as_command`] guard requires ≥1 so the probe
/// exercises the notification path rather than a notification-free run.
fn notification_count(run: &[LoadedEntry]) -> usize {
    run.iter().filter(|e| matches!(e, LoadedEntry::Notification(_))).count()
}

/// (b) — Started-at-command-index-0 full-command-sequence equality (D6 /
/// ADR-0064 §6; step 01-06). The structural regression guard that would
/// have caught the trap: a dropped `Started` write, or a divergent command
/// sequence between the resumed and uninterrupted runs, fails this.
///
/// Widens the slice-01 "recorded `RunResult` matches" equality to a FULL
/// command-kind-sequence equality that pins `Started` at command-index 0 in
/// BOTH runs. Returns `None` on equivalence, `Some(cause)` naming the first
/// violation:
///
/// - either run's command sequence does NOT begin with `Started` at index 0
///   (the trap: `WorkflowEngine::start` failing to write the `Started`
///   command), or
/// - the two command-kind sequences diverge (a non-byte-identical replay).
fn assert_started_at_index_0_and_command_sequence_identical(
    resumed: &[LoadedEntry],
    uninterrupted: &[LoadedEntry],
) -> Option<String> {
    let resumed_kinds = command_kinds(resumed);
    let uninterrupted_kinds = command_kinds(uninterrupted);
    if resumed_kinds.first() != Some(&"Started") {
        return Some(format!(
            "resumed command sequence does not begin with `Started` at command-index 0 \
             (the trap — a dropped Started write): {resumed:?}"
        ));
    }
    if uninterrupted_kinds.first() != Some(&"Started") {
        return Some(format!(
            "uninterrupted command sequence does not begin with `Started` at command-index 0 \
             (the trap — a dropped Started write): {uninterrupted:?}"
        ));
    }
    if resumed_kinds != uninterrupted_kinds {
        return Some(format!(
            "resumed command-kind sequence diverges from uninterrupted (not byte-identical): \
             {resumed_kinds:?} vs {uninterrupted_kinds:?}"
        ));
    }
    None
}

/// The `SignalKey` of the first `SignalAwaited` command in `run`, if any —
/// the key the signal+emit author await replays its `ctx.wait_for_signal`
/// against (step 01-06).
fn first_awaited_signal_key(run: &[LoadedEntry]) -> Option<overdrive_core::workflow::SignalKey> {
    run.iter().find_map(|e| match e {
        LoadedEntry::Command(JournalCommand::SignalAwaited { signal_key }) => {
            Some(signal_key.clone())
        }
        _ => None,
    })
}

/// (c) — notification-not-as-command cursor-advance guard (D6 / ADR-0064 §6;
/// step 01-06). The structural regression guard for the trap's twin: a
/// `SignalSeen` notification entering the positional command walk.
///
/// Drives the signal+emit `run`'s author await-points through a REAL
/// [`JournalCursorHandle`] — the SAME `partition_loaded_run` the production
/// engine uses — and OBSERVES that the `SignalSeen` notification is resolved
/// by `SignalKey` lookup OFF the positional command walk, while the
/// command-cursor advances over the `SignalAwaited` and `ActionEmitted`
/// COMMANDS only:
///
/// 1. `replay_signal(key)` — the `ctx.wait_for_signal` await replays: the
///    cursor points at the `SignalAwaited` command, resolves the recorded
///    `SignalSeen` value by KEY (never by position), and advances the
///    command-cursor by EXACTLY 1 (past `SignalAwaited` only — the
///    notification is off the walk). A replay hit returns `Ok(Some(value))`.
/// 2. `replay_emit()` — the subsequent `ctx.emit_action` await replays: the
///    cursor now points at the `ActionEmitted` command and returns
///    `Ok(true)`. **This is the load-bearing observation:** if the
///    `SignalSeen` had been walked as a COMMAND, step 1's single advance
///    would have landed the cursor ON the `SignalSeen`, and step 2 would
///    trip the Layer-1 type-at-index gate (`NonDeterministic`, expected
///    `ActionEmitted`, actual `SignalSeen`) — `Err`, NOT `Ok(true)`.
///
/// The guard requires the run to carry an interleaved notification AND a
/// `SignalAwaited` + `ActionEmitted` command pair (the signal+emit shape).
/// Returns `None` when the notification stays off the walk and both await
/// replays hit, `Some(cause)` otherwise.
async fn assert_notification_not_as_command(run: &[LoadedEntry]) -> Option<String> {
    if notification_count(run) == 0 {
        return Some(format!(
            "notification-not-as-command guard requires a run with an interleaved SignalSeen \
             notification, but `run` carries none: {run:?}"
        ));
    }
    let Some(signal_key) = first_awaited_signal_key(run) else {
        return Some(format!(
            "notification-not-as-command guard requires a SignalAwaited command in `run`: {run:?}"
        ));
    };

    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let workflow_id = WorkflowId::new("wf-notif-not-cmd-probe-0001")
        .unwrap_or_else(|_| unreachable!("wf-notif-not-cmd-probe-0001 is a valid instance id"));
    let cursor = JournalCursorHandle::new(
        journal,
        workflow_id,
        run.to_vec(),
        JournalRetryEnv {
            clock: Arc::new(SimClock::new()),
            entropy: Arc::new(SimEntropy::new(0x5eed)),
            shutdown: CancellationToken::new(),
        },
    );

    // (1) The `ctx.wait_for_signal` await replays: SignalSeen resolved by
    //     KEY (off the walk), command-cursor advances by exactly 1 past the
    //     SignalAwaited command.
    match cursor.replay_signal(&signal_key).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Some(format!(
                "replay_signal did not resolve the recorded SignalSeen by key — the notification \
                 was not in the off-the-walk lookup map (consumed as a command?): {run:?}"
            ));
        }
        Err(err) => {
            return Some(format!(
                "replay_signal tripped the determinism gate at the SignalAwaited cursor \
                 ({err:?}) — a notification leaked into the command walk: {run:?}"
            ));
        }
    }

    // (2) The subsequent `ctx.emit_action` await replays against the
    //     ActionEmitted COMMAND — NOT against the SignalSeen. A notification
    //     walked as a command would have landed the cursor ON the SignalSeen
    //     here, tripping the Layer-1 gate (Err), not returning Ok(true).
    match cursor.replay_emit().await {
        Ok(true) => None,
        Ok(false) => Some(format!(
            "replay_emit fell to the live path after replay_signal — the command-cursor \
             over-advanced (a notification consumed as a command displaced ActionEmitted): {run:?}"
        )),
        Err(err) => Some(format!(
            "replay_emit tripped the determinism gate after replay_signal ({err:?}) — the \
             command-cursor landed on the SignalSeen notification (consumed as a command, the \
             trap's twin): {run:?}"
        )),
    }
}

/// The deterministic recorded-step contents — each `RunResult`'s name +
/// result bytes (clock-independent, so byte-comparable across runs).
fn recorded_run_steps(run: &[LoadedEntry]) -> Vec<(String, Vec<u8>)> {
    run.iter()
        .filter_map(|e| match e {
            LoadedEntry::Command(JournalCommand::RunResult { name, result_bytes, .. }) => {
                Some((name.clone(), result_bytes.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The recorded `SleepArmed` deadline in a run, if any.
fn sleep_armed_deadline(run: &[LoadedEntry]) -> Option<Duration> {
    run.iter().find_map(|e| match e {
        LoadedEntry::Command(JournalCommand::SleepArmed { deadline_unix, .. }) => {
            Some(*deadline_unix)
        }
        _ => None,
    })
}

// ---------------------------------------------------------------------------
// WorkflowJournalWriteOrdering (workflow-primitive step 01-07)
// ---------------------------------------------------------------------------

/// Evaluate `WorkflowJournalWriteOrdering` (ADR-0064 §6).
///
/// Mirrors ADR-0035 `WriteThroughOrdering`. Under an injected
/// fsync-failure, the live-path `ctx.run` record FAILS, the cursor does
/// NOT advance (a retry is still a LIVE call), and the journal carries no
/// phantom entry.
#[must_use]
pub async fn evaluate_workflow_journal_write_ordering(seed: u64) -> InvariantResult {
    let name = "workflow-journal-write-ordering";
    let fail = |cause: String| result(name, InvariantStatus::Fail, "host-0", Some(cause));

    let store = Arc::new(SimJournalStore::new());
    let journal: Arc<dyn JournalStore> = Arc::clone(&store) as Arc<dyn JournalStore>;
    let workflow_id =
        WorkflowId::new("wf-ordering-0001").unwrap_or_else(|_| unreachable!("valid id"));
    let target: SocketAddr = WF_TARGET.parse().unwrap_or_else(|_| unreachable!("WF_TARGET valid"));

    let sim_transport = SimTransport::new();
    let mut inbox =
        sim_transport.bind_inbox(target).await.unwrap_or_else(|_| unreachable!("bind_inbox total"));

    let cursor: Arc<dyn JournalCursor> = Arc::new(JournalCursorHandle::new(
        Arc::clone(&journal),
        workflow_id.clone(),
        Vec::new(),
        JournalRetryEnv {
            clock: Arc::new(SimClock::new()),
            entropy: Arc::new(SimEntropy::new(seed)),
            shutdown: CancellationToken::new(),
        },
    ));
    let ctx = WorkflowCtx::new(
        Arc::new(SimClock::new()),
        Arc::new(sim_transport) as Arc<dyn TransportTrait>,
        Arc::new(SimEntropy::new(seed)),
        Arc::clone(&cursor),
    );
    // The provision-write `ctx.run` durable step; the raw ctx result is
    // observed so the injected fsync failure surfaces as a JournalRecord
    // error (the success type `T` is `Result<usize, String>`, so a
    // record failure is distinguishable from an effect failure).
    let run_step = || {
        let transport = Arc::clone(ctx.transport());
        let payload = bytes::Bytes::from_static(ProvisionRecord::PAYLOAD);
        ctx.run("provision-write", async move {
            Ok(transport.send_datagram(target, payload).await.map_err(|e| e.to_string()))
        })
    };

    // Arm the fsync failure — the next live record (append) fails.
    store.inject_fsync_failure();
    match run_step().await {
        Ok(_) => return fail("live record succeeded under injected fsync failure".to_owned()),
        Err(_err) => {}
    }

    // No phantom entry.
    let after_fail = journal.load_journal(&workflow_id).await.unwrap_or_default();
    if !after_fail.is_empty() {
        return fail(format!("failed fsync left a phantom entry: {after_fail:?}"));
    }

    // Cursor did NOT advance: clear the failure and retry through the SAME
    // cursor. The load-bearing observable is that the retry is a LIVE call
    // (cursor stayed at step 0 over an empty buffer), NOT a replay. A
    // replay would fire ZERO datagrams and record nothing; a live call
    // fires the transport effect and records exactly one journal entry.
    //
    // The transport effect is at-least-once by design (ADR-0064: the
    // failed live-path call ALREADY fired its datagram before the append
    // failed; exactly-once is the replay/resume guarantee, not the
    // within-boot retry guarantee). So the failed call + the retry deliver
    // TWO datagrams total — and that the retry contributed a fresh live
    // fire (the count rose past the single pre-clear fire) is the proof
    // the cursor did not advance into a spurious replay.
    let fires_before_retry = delivered_count(&mut inbox).await;
    store.clear_fsync_failure();
    match run_step().await {
        Ok(Ok(bytes_sent)) if bytes_sent == ProvisionRecord::PAYLOAD.len() => {}
        Ok(Ok(bytes_sent)) => {
            return fail(format!("retry response had wrong byte count: {bytes_sent}"));
        }
        Ok(Err(effect_err)) => {
            return fail(format!("retry effect failed: {effect_err}"));
        }
        Err(err) => return fail(format!("retry after clear failed: {err}")),
    }
    let fires_from_retry = delivered_count(&mut inbox).await;
    if fires_from_retry != 1 {
        return fail(format!(
            "retry was not a single LIVE fire: it delivered {fires_from_retry} datagrams \
             (expected exactly 1 — a replay would deliver 0, proving the cursor wrongly advanced)"
        ));
    }
    // The pre-clear failed call fired at-least-once (its datagram landed
    // before the append failed); the retry then fired exactly once more.
    if fires_before_retry != 1 {
        return fail(format!(
            "the failed live-path call should have fired its datagram once before the append \
             failed (at-least-once transport); observed {fires_before_retry}"
        ));
    }
    let after_clear = journal.load_journal(&workflow_id).await.unwrap_or_default();
    if after_clear.len() != 1 {
        return fail(format!("expected exactly one recorded entry after retry: {after_clear:?}"));
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

// ---------------------------------------------------------------------------
// WorkflowExactlyOnceEffectOnResume (workflow-primitive step 01-07, K1)
// ---------------------------------------------------------------------------

/// Evaluate `WorkflowExactlyOnceEffectOnResume` (ADR-0064 §6; US-WP-3 AC1 / K1).
///
/// Crash after `ctx.run` records → resume → the recorded effect is
/// replayed WITHOUT re-firing the transport (zero datagrams on the resumed
/// boot's inbox) and the run reaches terminal.
#[must_use]
pub async fn evaluate_workflow_exactly_once_effect_on_resume(seed: u64) -> InvariantResult {
    let name = "workflow-exactly-once-effect-on-resume";
    let fail = |cause: String| result(name, InvariantStatus::Fail, "host-0", Some(cause));

    let (correlation, workflow_id, spec) = provision_instance();
    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());

    // Crash run: fire + record step 0, no terminal.
    let (pre_resume, crash_fires) = run_until_crash(seed, &journal).await;
    if crash_fires != 1 {
        return fail(format!("pre-crash run fired the effect {crash_fires} times (expected 1)"));
    }
    if !pre_resume
        .iter()
        .any(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
    {
        return fail(format!("crash run recorded no RunResult: {pre_resume:?}"));
    }

    // Resume: zero additional fires, reach terminal.
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local valid")),
    ));
    let (engine, mut inbox) = provision_engine(seed, Arc::clone(&journal), Arc::clone(&obs)).await;
    // Subscribe BEFORE driving — the terminal row is broadcast live.
    let mut subscription = match obs.subscribe_all_events().await {
        Ok(s) => s,
        Err(err) => return fail(format!("resume subscribe_all_events failed: {err}")),
    };
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    engine.join_all().await;

    let resume_fires = delivered_count(&mut inbox).await;
    if resume_fires != 0 {
        return fail(format!(
            "resume re-fired the recorded effect {resume_fires} times (exactly-once violated)"
        ));
    }
    if drain_terminal(&mut subscription, &correlation).await.is_none() {
        return fail("resumed run did not reach terminal".to_owned());
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

// ---------------------------------------------------------------------------
// WorkflowBudgetExhaustionMintsTerminal (workflow-result-error-model step 04-02)
// ---------------------------------------------------------------------------
//
// The DST sibling of NEW-5 (the example-based acceptance at
// `crates/overdrive-control-plane/tests/acceptance/workflow_budget_exhaustion_mints_terminal.rs`)
// and the DST counterpart to `WorkflowTerminalStatusProjection`. Pins the
// ADR-0065 §D4 engine-owns-retry / body-owns-only-terminal split as a forever
// property over the harness trajectory: a workflow whose body ALWAYS fails
// transiently is re-driven by the engine up to the engine-constant
// `WORKFLOW_RETRY_BUDGET`, then the engine MINTS `WorkflowStatus::Failed {
// terminal: BudgetExhausted }`. The body authors NO failure of its own — every
// drive returns a transient the engine absorbs and re-drives; the
// `BudgetExhausted` terminal is engine-minted (D4).
//
// The invariant asserts the OUTCOME (budget → engine-minted
// `Failed{BudgetExhausted}`; body authored no terminal), which holds
// regardless of HOW the transient is signalled — so when the Phase-4 review
// (Option A, ADR-0065 §2 fidelity) moved the transient channel from a
// since-deleted body-return retryable kind to a `ctx.run` step whose closure
// resolves to `Err(StepError::Retryable)`, this invariant stayed green: the
// engine-minted-terminal contract is unchanged.

/// The instance address bound for the always-transient workflow's engine.
/// Never receives a datagram (the body returns the transient before any
/// `ctx` send), but a bound inbox keeps the engine builder shape identical to
/// the slice-01/02 builders.
const WF_BUDGET_TARGET: &str = "127.0.0.1:9021";

/// The detail the always-transient reference workflow's `ctx.run`
/// step signals via `StepError::retryable`. A fixed, deterministic string so the
/// run replays bit-identically across seeds. NOTE: this is the STEP's
/// transient signal — the engine absorbs it and never surfaces it on the
/// terminal; the minted `BudgetExhausted` terminal carries the engine's own
/// detail.
const WF_BUDGET_TRANSIENT_DETAIL: &str = "transient: provision call failed (step 04-02 D4)";

/// A reference workflow whose `ctx.run` STEP always fails
/// transiently: each drive bumps a shared `AtomicUsize` (so the evaluator can
/// count how many times the engine re-drove the body) and the step closure
/// returns `Err(StepError::Retryable)` — the engine-absorbed TRANSIENT channel
/// (ADR-0065 §4), NEVER a terminal the body authors. The body's
/// `Result<(), TerminalError>` return type carries NO failure. The engine
/// re-drives up to `WORKFLOW_RETRY_BUDGET`, then mints `BudgetExhausted`.
///
/// Mirrors NEW-5's `AlwaysTransientWorkflow` — the DST invariant drives the
/// identical fixture shape the example-based acceptance does, so both tiers
/// pin the same engine-owned-retry behaviour.
struct AlwaysTransientFailure {
    /// Bumped once per drive (inside the `ctx.run` step). The engine
    /// re-drives the whole body from the journal on each retry; the transient
    /// step is NOT journaled, so it re-fires every drive. The total count
    /// across all re-drives is the observable proof the engine — not the body
    /// — owned the retry loop.
    attempts: Arc<std::sync::atomic::AtomicUsize>,
}

impl AlwaysTransientFailure {
    /// The workflow name this fixture registers under. Kebab-case, matching
    /// the `WorkflowName` grammar.
    const WORKFLOW_NAME: &'static str = "always-transient-failure";

    /// The concrete [`WorkflowStart`] this fixture corresponds to — a unit
    /// `Input` (the 1-byte CBOR encoding of `()`).
    fn spec() -> WorkflowStart {
        let mut input: Vec<u8> = Vec::new();
        ciborium::into_writer(&(), &mut input)
            .unwrap_or_else(|_| unreachable!("CBOR-encoding the unit type is total"));
        WorkflowStart {
            name: WorkflowName::new(Self::WORKFLOW_NAME)
                .unwrap_or_else(|_| unreachable!("WORKFLOW_NAME is a valid kebab constant")),
            input,
        }
    }
}

#[async_trait::async_trait]
impl Workflow for AlwaysTransientFailure {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        // The transient failure is signalled at the STEP level: the
        // `ctx.run` closure bumps the drive counter and returns
        // `Err(StepError::Retryable)`. The engine ABSORBS it (the step is not
        // journaled; the ctx records a TransientStep; `run_erased` surfaces
        // WorkflowDriveError::Transient) and re-drives. The body authors NO
        // terminal — a step transient cannot become a `TerminalError`; the
        // engine mints `BudgetExhausted` once the budget is consumed (D4).
        let attempts = Arc::clone(&self.attempts);
        let _step: Result<(), _> = ctx
            .run("provision", async move {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err::<(), StepError>(StepError::retryable(WF_BUDGET_TRANSIENT_DETAIL))
            })
            .await;
        // Unreachable in practice — the engine re-drives off the recorded ctx
        // transient before the body's return value is consulted. Returning Ok
        // keeps the body's terminal channel empty, proving the body authored
        // no failure (the OUTCOME the invariant asserts).
        Ok(())
    }
}

/// Count `RetryAttempted` commands in a loaded run — the engine's durable
/// retry bookkeeping (one per re-drive, the recomputed attempt INPUTS per
/// `development.md` § "Persist inputs, not derived state").
fn retry_attempted_count(run: &[LoadedEntry]) -> usize {
    run.iter()
        .filter(|e| matches!(e, LoadedEntry::Command(JournalCommand::RetryAttempted { .. })))
        .count()
}

/// Spawn a concurrent ticker that advances `clock` past each backoff window
/// until `stop` is set, so the engine's `clock.sleep(backoff)` re-drive parks
/// release under `SimClock`. The harness — never the SUT — drives logical
/// time (`.claude/rules/testing.md` § "Tier 1 — Deterministic Simulation
/// Testing"); the production engine parks on the injected `Clock` with no
/// DST-only branch (`development.md` § "Production code is not shaped by
/// simulation"). Mirrors NEW-5's `spawn_clock_ticker`.
fn spawn_budget_clock_ticker(
    clock: Arc<SimClock>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            // Advance well past the largest backoff so every parked re-drive
            // wakes promptly; `yield_now` hands control to the engine task
            // between ticks on the single-threaded runtime.
            clock.tick(Duration::from_secs(1));
            tokio::task::yield_now().await;
        }
    })
}

/// Evaluate `WorkflowBudgetExhaustionMintsTerminal` (ADR-0065 §D4).
///
/// Drives an `AlwaysTransientFailure` workflow (a `ctx.run` step
/// that returns `Err(StepError::Retryable)` on every drive) through the real
/// `WorkflowEngine` + `SimJournalStore`, advancing `SimClock` past each
/// backoff window via a concurrent ticker so the parked re-drives fire, then
/// asserts:
///   1. the engine re-drove the body up to `WORKFLOW_RETRY_BUDGET` — observed
///      as `attempts == budget + 1` (the initial drive + `budget` re-drives,
///      the `exit_observer` "1 initial + N retries" precedent) AND
///      `RetryAttempted` count == `budget` in the durable journal (AC2);
///   2. the engine MINTED `WorkflowStatus::Failed { terminal }` with
///      `terminal.kind() == BudgetExhausted` (AC2);
///   3. the body NEVER authored a failure of its own — the engine-minted
///      `BudgetExhausted` kind (a kind only the engine produces; the step
///      transient is absorbed and never surfaces on the terminal) IS the
///      observable proof of the engine-owns-retry / body-owns-only-terminal
///      split (AC3 — D4).
///
/// Asserts the OUTCOME (engine-minted `BudgetExhausted`), not the step
/// transient channel, so the invariant stays green regardless of how the
/// transient is signalled.
#[must_use]
pub async fn evaluate_workflow_budget_exhaustion_mints_terminal(seed: u64) -> InvariantResult {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let name = "workflow-budget-exhaustion-mints-terminal";
    // The seed is echoed by the harness's RunReport on failure; embedding it
    // in the cause string makes a `cargo dst --seed <N>` reproduction
    // self-describing from the failure line alone.
    let fail = |cause: String| {
        result(name, InvariantStatus::Fail, "host-0", Some(format!("[seed={seed}] {cause}")))
    };

    let spec = AlwaysTransientFailure::spec();
    let correlation = CorrelationKey::derive(
        "wf-budget-exhaustion-0001",
        &ContentHash::of(AlwaysTransientFailure::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-budget-exhaustion-0001")
        .unwrap_or_else(|_| unreachable!("wf-budget-exhaustion-0001 is a valid instance id"));

    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));

    // Build the engine over the SHARED journal + obs, with the attempts
    // counter wired into the registered fixture so the evaluator can count
    // how many times the engine re-drove the body.
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_factory = Arc::clone(&attempts);

    let target: SocketAddr = WF_BUDGET_TARGET
        .parse()
        .unwrap_or_else(|_| unreachable!("WF_BUDGET_TARGET is a valid socket addr"));
    let sim_transport = SimTransport::new();
    let _inbox = sim_transport
        .bind_inbox(target)
        .await
        .unwrap_or_else(|_| unreachable!("SimTransport::bind_inbox is total"));

    let sim_clock = Arc::new(SimClock::new());
    let transport: Arc<dyn TransportTrait> = Arc::new(sim_transport);
    let clock: Arc<dyn Clock> = Arc::clone(&sim_clock) as Arc<dyn Clock>;
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));

    let mut registry = WorkflowRegistry::new();
    registry.register(AlwaysTransientFailure::spec().name, move || AlwaysTransientFailure {
        attempts: Arc::clone(&attempts_for_factory),
    });

    let engine =
        WorkflowEngine::new(journal.clone(), clock, transport, entropy, registry, obs.clone());

    // Drive the SimClock concurrently so the engine's backoff parks release —
    // the harness driving logical time, the canonical DST shape.
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = spawn_budget_clock_ticker(Arc::clone(&sim_clock), Arc::clone(&stop));

    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    engine.join_all().await;
    stop.store(true, Ordering::SeqCst);
    let _ = ticker.await;

    // AC2 (re-drove to budget — drive count): the body ran `budget + 1` times,
    // the INITIAL drive plus `WORKFLOW_RETRY_BUDGET` re-drives. The budget
    // bounds the number of RE-DRIVES (the durable `RetryAttempted` count
    // below), not the total drive count; the (budget+1)-th drive is the one
    // that observes the exhausted budget and the engine mints `BudgetExhausted`.
    let drives = attempts.load(Ordering::SeqCst);
    let expected_drives = WORKFLOW_RETRY_BUDGET as usize + 1;
    if drives != expected_drives {
        return fail(format!(
            "body ran {drives} times; expected the initial drive + WORKFLOW_RETRY_BUDGET \
             ({WORKFLOW_RETRY_BUDGET}) re-drives = {expected_drives}"
        ));
    }

    // AC2 (re-drove to budget — durable SSOT): the journal carries
    // `budget`-many `RetryAttempted` commands — the recomputed attempt INPUTS
    // (D4). This is the durable record of exactly how many re-drives the
    // engine performed before minting `BudgetExhausted`.
    let run = journal.load_journal(&workflow_id).await.unwrap_or_default();
    let retries = retry_attempted_count(&run);
    if retries != WORKFLOW_RETRY_BUDGET as usize {
        return fail(format!(
            "journal carries {retries} RetryAttempted commands; expected WORKFLOW_RETRY_BUDGET \
             ({WORKFLOW_RETRY_BUDGET}) — one per re-drive: {run:?}"
        ));
    }

    // AC2 + AC3 (engine-minted terminal): the observable `WorkflowTerminal`
    // row carries `Failed { terminal }` with `kind() == BudgetExhausted`.
    let terminals = match obs.workflow_terminal_rows().await {
        Ok(rows) => rows,
        Err(err) => return fail(format!("workflow_terminal_rows read failed: {err}")),
    };
    let Some((_, status)) = terminals.iter().find(|(corr, _)| *corr == correlation) else {
        return fail(
            "engine wrote no WorkflowTerminal observation row for the budget-exhaustion run"
                .to_owned(),
        );
    };

    let WorkflowStatus::Failed { terminal } = status else {
        return fail(format!(
            "expected WorkflowStatus::Failed on budget exhaustion, got {status:?}"
        ));
    };

    // AC3 — the body authored NO failure: its `ctx.run` step failed
    // transiently on every drive, which the engine absorbed and re-drove.
    // `BudgetExhausted` is a kind ONLY the engine mints (the body cannot author
    // it — it has no access to the budget, and a step transient is not a
    // `TerminalError`); observing it on the terminal IS the proof the terminal
    // is engine-minted, not body-authored (D4). Asserting the OUTCOME (the
    // minted kind) keeps the invariant robust regardless of how the transient
    // is signalled.
    if terminal.kind() != TerminalErrorKind::BudgetExhausted {
        return fail(format!(
            "expected engine-minted TerminalErrorKind::BudgetExhausted (the body authored no \
             terminal — its step failed transiently, which the engine absorbed), got {:?}",
            terminal.kind()
        ));
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

// ---------------------------------------------------------------------------
// WorkflowPerStepRetryPolicyGovernsRedrive (ADR-0065 Amendment 2026-06-07, Gap 2)
// ---------------------------------------------------------------------------
//
// The DST sibling of the example-based acceptance at
// `crates/overdrive-control-plane/tests/acceptance/workflow_per_step_retry_policy_governs_redrive.rs`.
// Pins the per-`ctx.run` `RunRetryPolicy` (Gap 2) as a forever property over the
// harness trajectory: the FAILING step's policy — NOT the engine-global
// `WORKFLOW_RETRY_BUDGET` — gates the engine's whole-workflow re-drive decision.
// Two sub-drives:
//   (1) attempt-count gate — a step with `max_attempts = N` (N ≠ budget)
//       re-drives exactly N times before minting `BudgetExhausted`;
//   (2) duration gate — a step with a tight `max_duration` (generous
//       `max_attempts`) exhausts on the elapsed window, recomputed from the
//       journaled first-attempt `started_at_unix`, BEFORE the attempt budget.

/// The per-step `max_attempts` the attempt-gate sub-drive sets — `1`,
/// deliberately distinct from `WORKFLOW_RETRY_BUDGET` (3) so the sub-drive
/// proves the PER-STEP policy governs, not the global constant.
const WF_PERSTEP_MAX_ATTEMPTS: u32 = 1;

/// A reference workflow whose `ctx.run` step always fails transiently and
/// carries a CONFIGURABLE per-step [`RunRetryPolicy`] (set on the `RunStep`
/// builder; ADR-0065 Gap 2). Each drive bumps a shared `AtomicUsize`; the
/// engine re-drives per THIS step's policy. Used for BOTH the attempt-gate and
/// the duration-gate sub-drives by varying the injected policy.
struct PerStepPolicyTransient {
    /// Bumped once per drive (inside the `ctx.run` step).
    attempts: Arc<std::sync::atomic::AtomicUsize>,
    /// The per-step policy this fixture's step sets via `.retry_policy(..)`.
    policy: RunRetryPolicy,
}

impl PerStepPolicyTransient {
    /// The workflow name this fixture registers under. Kebab-case.
    const WORKFLOW_NAME: &'static str = "per-step-policy-transient";

    /// The concrete [`WorkflowStart`] — a unit `Input`.
    fn spec() -> WorkflowStart {
        let mut input: Vec<u8> = Vec::new();
        ciborium::into_writer(&(), &mut input)
            .unwrap_or_else(|_| unreachable!("CBOR-encoding the unit type is total"));
        WorkflowStart {
            name: WorkflowName::new(Self::WORKFLOW_NAME)
                .unwrap_or_else(|_| unreachable!("WORKFLOW_NAME is a valid kebab constant")),
            input,
        }
    }
}

#[async_trait::async_trait]
impl Workflow for PerStepPolicyTransient {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        let attempts = Arc::clone(&self.attempts);
        let policy = self.policy;
        // The `.retry_policy(policy)` builder sets the FAILING step's policy;
        // the transient parks the body and the engine re-drives per IT, not the
        // global `WORKFLOW_RETRY_BUDGET`.
        ctx.run("provision", async move {
            attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err::<(), StepError>(StepError::retryable("transient: provision call failed (Gap 2)"))
        })
        .retry_policy(policy)
        .await?;
        Ok(())
    }
}

/// The observable outcome of one per-step-policy drive through the real
/// `WorkflowEngine` — the inputs the two gate assertions consult.
struct PerStepDriveOutcome {
    /// Number of times the body's `ctx.run` step ran (initial + re-drives).
    drives: usize,
    /// Number of `RetryAttempted` commands the engine durably recorded.
    retries: usize,
    /// The terminal status the engine projected (`None` if no row was written).
    status: Option<WorkflowStatus>,
}

/// Drive a `PerStepPolicyTransient` workflow carrying `policy` through the real
/// `WorkflowEngine` + `SimJournalStore`, advancing `SimClock` past each backoff
/// window via a concurrent ticker so the parked re-drives fire, and collect the
/// observable outcome. Shared by both Gap-2 gate sub-drives.
async fn run_per_step_policy_drive(
    seed: u64,
    policy: RunRetryPolicy,
    instance: &str,
) -> PerStepDriveOutcome {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_factory = Arc::clone(&attempts);

    let journal: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").unwrap_or_else(|_| unreachable!("local is a valid node id")),
    ));
    let sim_clock = Arc::new(SimClock::new());
    let clock: Arc<dyn Clock> = Arc::clone(&sim_clock) as Arc<dyn Clock>;
    let transport: Arc<dyn TransportTrait> = Arc::new(SimTransport::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));

    let mut registry = WorkflowRegistry::new();
    registry.register(PerStepPolicyTransient::spec().name, move || PerStepPolicyTransient {
        attempts: Arc::clone(&attempts_for_factory),
        policy,
    });
    let engine =
        WorkflowEngine::new(journal.clone(), clock, transport, entropy, registry, obs.clone());

    let spec = PerStepPolicyTransient::spec();
    let correlation = CorrelationKey::derive(
        instance,
        &ContentHash::of(PerStepPolicyTransient::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id =
        WorkflowId::new(instance).unwrap_or_else(|_| unreachable!("valid instance id"));

    let stop = Arc::new(AtomicBool::new(false));
    let ticker = spawn_budget_clock_ticker(Arc::clone(&sim_clock), Arc::clone(&stop));
    let _ = engine.start(&spec, &correlation, &workflow_id).await;
    engine.join_all().await;
    stop.store(true, Ordering::SeqCst);
    let _ = ticker.await;

    let run = journal.load_journal(&workflow_id).await.unwrap_or_default();
    let status = obs
        .workflow_terminal_rows()
        .await
        .unwrap_or_default()
        .into_iter()
        .find(|(corr, _)| *corr == correlation)
        .map(|(_, status)| status);

    PerStepDriveOutcome {
        drives: attempts.load(Ordering::SeqCst),
        retries: retry_attempted_count(&run),
        status,
    }
}

/// Evaluate `WorkflowPerStepRetryPolicyGovernsRedrive` (ADR-0065 Gap 2).
///
/// Sub-drive (1) — attempt-count gate: a step with `max_attempts =
/// WF_PERSTEP_MAX_ATTEMPTS` (1, ≠ `WORKFLOW_RETRY_BUDGET`) re-drives exactly
/// `WF_PERSTEP_MAX_ATTEMPTS` times (the journal holds that many
/// `RetryAttempted`) before the engine mints `BudgetExhausted` — proving the
/// PER-STEP policy, not the global constant, gates the count.
///
/// Sub-drive (2) — duration gate: a step with a tight `max_duration` and a
/// generous `max_attempts` exhausts on the elapsed retry window (recomputed
/// from the journaled first-attempt `started_at_unix`) BEFORE the attempt
/// budget — the journal holds strictly FEWER `RetryAttempted` than
/// `max_attempts`, and the terminal is `BudgetExhausted`.
#[must_use]
pub async fn evaluate_workflow_per_step_retry_policy_governs_redrive(seed: u64) -> InvariantResult {
    let name = "workflow-per-step-retry-policy-governs-redrive";
    let fail = |cause: String| {
        result(name, InvariantStatus::Fail, "host-0", Some(format!("[seed={seed}] {cause}")))
    };

    // The premise: the per-step attempt budget must DIFFER from the global one
    // for sub-drive (1) to prove per-step governance.
    if WF_PERSTEP_MAX_ATTEMPTS == WORKFLOW_RETRY_BUDGET {
        return fail(format!(
            "WF_PERSTEP_MAX_ATTEMPTS ({WF_PERSTEP_MAX_ATTEMPTS}) must differ from \
             WORKFLOW_RETRY_BUDGET ({WORKFLOW_RETRY_BUDGET}) to prove per-step governance"
        ));
    }

    // ----- Sub-drive (1): attempt-count gate -----
    let policy = RunRetryPolicy { max_attempts: WF_PERSTEP_MAX_ATTEMPTS, ..Default::default() };
    let attempt_gate = run_per_step_policy_drive(seed, policy, "wf-perstep-attempts-0001").await;

    // The body ran `max_attempts + 1` times (initial + N re-drives), NOT
    // `WORKFLOW_RETRY_BUDGET + 1` — the per-step policy governed.
    let expected = WF_PERSTEP_MAX_ATTEMPTS as usize + 1;
    if attempt_gate.drives != expected {
        return fail(format!(
            "attempt-gate: body ran {} times; expected the per-step max_attempts \
             ({WF_PERSTEP_MAX_ATTEMPTS}) + 1 = {expected}, NOT the global WORKFLOW_RETRY_BUDGET \
             ({WORKFLOW_RETRY_BUDGET}) + 1",
            attempt_gate.drives
        ));
    }
    if attempt_gate.retries != WF_PERSTEP_MAX_ATTEMPTS as usize {
        return fail(format!(
            "attempt-gate: journal carries {} RetryAttempted; expected the per-step max_attempts \
             ({WF_PERSTEP_MAX_ATTEMPTS})",
            attempt_gate.retries
        ));
    }
    match attempt_gate.status {
        Some(WorkflowStatus::Failed { terminal })
            if terminal.kind() == TerminalErrorKind::BudgetExhausted => {}
        other => {
            return fail(format!(
                "attempt-gate: expected engine-minted Failed{{BudgetExhausted}}, got {other:?}"
            ));
        }
    }

    // ----- Sub-drive (2): duration gate -----
    // A generous attempt budget but a tight duration window: the 1s/tick ticker
    // advances the clock past `max_duration` after the first re-drive, so
    // exhaustion fires on the ELAPSED-WINDOW gate (recomputed from the journaled
    // first `started_at_unix`) before the attempt budget.
    let big_attempts: u32 = 100;
    let duration_policy = RunRetryPolicy {
        max_attempts: big_attempts,
        max_duration: Duration::from_millis(1),
        ..Default::default()
    };
    let duration_gate =
        run_per_step_policy_drive(seed, duration_policy, "wf-perstep-duration-0001").await;

    // The journal holds STRICTLY FEWER RetryAttempted than `max_attempts` —
    // proving the DURATION gate (the elapsed window), not the attempt gate,
    // fired. (With the 1s ticker and a 1ms window, the second drive's elapsed
    // exceeds max_duration, so exactly 1 RetryAttempted is recorded — well
    // under 100.)
    if duration_gate.retries >= big_attempts as usize {
        return fail(format!(
            "duration-gate: journal carries {} RetryAttempted; expected strictly fewer than \
             max_attempts ({big_attempts}) — the duration gate must fire first",
            duration_gate.retries
        ));
    }
    match duration_gate.status {
        Some(WorkflowStatus::Failed { terminal })
            if terminal.kind() == TerminalErrorKind::BudgetExhausted => {}
        other => {
            return fail(format!(
                "duration-gate: expected engine-minted Failed{{BudgetExhausted}} on the elapsed \
                 window, got {other:?}"
            ));
        }
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

// ---------------------------------------------------------------------------
// reconciler-memory-redb step 01-07 — ViewStore DST invariants
// ---------------------------------------------------------------------------

/// Verdict shape for the `WriteThroughOrdering` in-memory check.
///
/// Three observable outcomes after a failed `write_through`:
/// `OrderingHeld` (in-memory still carries the original — the contract
/// holds), `Advanced` (in-memory carries the would-be `next_view` — the
/// contract is violated), `UnexpectedView` (in-memory carries something
/// other than original or `next_view` — corrupt state), or `Absent` (no
/// entry — register did not bulk-load).
#[derive(Debug, PartialEq, Eq)]
pub enum OrderingVerdict {
    /// In-memory still carries the original — fsync-then-memory ordering held.
    OrderingHeld,
    /// In-memory advanced to `next_view` despite fsync failure — violation.
    Advanced,
    /// In-memory carries an unexpected view — corrupt state.
    UnexpectedView,
    /// No in-memory entry for the target — register did not bulk-load.
    Absent,
}

/// Pure verdict for the in-memory ordering check.
///
/// Compares `loaded` against the `original` (pre-injection value) and
/// the `would_be_next_view` (post-injection candidate that should NOT
/// have landed). Mutation-testable: each branch fires under a distinct
/// fixture, so flipping any guard surfaces immediately.
#[must_use]
pub fn ordering_verdict<V: PartialEq>(
    loaded: Option<&V>,
    original: &V,
    would_be_next_view: &V,
) -> OrderingVerdict {
    match loaded {
        Some(v) if v == original => OrderingVerdict::OrderingHeld,
        Some(v) if v == would_be_next_view => OrderingVerdict::Advanced,
        Some(_) => OrderingVerdict::UnexpectedView,
        None => OrderingVerdict::Absent,
    }
}

/// Evaluate `WriteThroughOrdering`.
///
/// Drives the load-bearing crash-durability primitive from ADR-0035
/// §5 at the `ViewStore` boundary directly: the runtime's
/// fsync-then-memory ordering rule depends on `write_through` being
/// atomic w.r.t. the underlying storage — when fsync fails,
/// `write_through_bytes` MUST return Err AND a subsequent `bulk_load`
/// MUST still return the pre-injection value (NOT the would-be
/// `next_view`).
///
/// The evaluator:
///
/// 1. Seeds an `original` `WorkloadLifecycleView` via `write_through`.
/// 2. Calls `inject_fsync_failure` on the `SimViewStore`.
/// 3. Attempts a second `write_through` with a divergent `next_view`.
///    The call MUST error.
/// 4. Clears the injection and reads back via `bulk_load`. The loaded
///    value MUST still equal `original`, NOT `next_view`.
///
/// This pins the `SimViewStore` contract the runtime relies on for
/// its fsync-first ordering. The runtime-side end-to-end version of
/// this contract is exercised in
/// `crates/overdrive-control-plane/tests/integration/reconciler_runtime_view_store.rs::runtime_writes_through_before_in_memory_update`
/// — that test takes the dependency on the runtime's test-only
/// accessors; the DST invariant stays at the `SimViewStore` level so
/// it can run in any harness composition without the
/// `integration-tests` feature being globally enabled.
#[allow(clippy::too_many_lines)]
// Justification: every match block is a structured-cause early-return
// with a distinct error message. Splitting into helpers would force
// passing `name` + captured fixture values through extra arguments
// without making the seed→inject→assert flow clearer.
pub async fn evaluate_write_through_ordering() -> InvariantResult {
    use overdrive_control_plane::view_store::ViewStoreExt;
    use overdrive_core::id::AllocationId;
    use overdrive_core::reconcilers::TargetResource;
    use overdrive_reconcilers::WorkloadLifecycleView;

    use crate::adapters::view_store::SimViewStore;

    let name = "write-through-ordering";

    let sim = SimViewStore::new();
    // Reconciler name flows through the ViewStore byte surface as
    // `<WorkloadLifecycle as Reconciler>::NAME` directly per the
    // `refactor-reconciler-static-name` RCA — no `ReconcilerName::new`
    // wrapping needed.
    let target = match TargetResource::new("workload/payments") {
        Ok(t) => t,
        Err(err) => {
            return result(
                name,
                InvariantStatus::Fail,
                "host-0",
                Some(format!("target construction failed: {err}")),
            );
        }
    };

    // STEP 1 — seed the `original` view via a clean `write_through`.
    let original = {
        let mut v = WorkloadLifecycleView::default();
        let id = match AllocationId::new("alloc-payments-0") {
            Ok(a) => a,
            Err(err) => {
                return result(
                    name,
                    InvariantStatus::Fail,
                    "host-0",
                    Some(format!("alloc id construction failed: {err}")),
                );
            }
        };
        v.restart_counts.insert(id, 7);
        v
    };
    if let Err(err) =
        sim.write_through(<WorkloadLifecycle as Reconciler>::NAME, &target, &original).await
    {
        return result(
            name,
            InvariantStatus::Fail,
            "host-0",
            Some(format!("seed write_through failed: {err}")),
        );
    }

    // STEP 2 — construct a divergent `next_view` and inject fsync
    // failure. The follow-on `write_through` MUST error.
    let next_view = {
        let mut v = original.clone();
        let id = match AllocationId::new("alloc-payments-0") {
            Ok(a) => a,
            Err(err) => {
                return result(
                    name,
                    InvariantStatus::Fail,
                    "host-0",
                    Some(format!("alloc id construction failed: {err}")),
                );
            }
        };
        v.restart_counts.insert(id, 99);
        v
    };

    sim.inject_fsync_failure();
    let write_result =
        sim.write_through(<WorkloadLifecycle as Reconciler>::NAME, &target, &next_view).await;
    sim.clear_fsync_failure();

    if write_result.is_ok() {
        return result(
            name,
            InvariantStatus::Fail,
            "host-0",
            Some(
                "write_through returned Ok under fsync injection — \
                 the SimViewStore should have surfaced the fsync error"
                    .to_owned(),
            ),
        );
    }

    // STEP 3 — read back via `bulk_load`. The loaded value MUST still
    // equal `original`, NOT `next_view`. This is the load-bearing
    // contract: the runtime's in-memory `BTreeMap` is updated only
    // after `write_through` returns Ok, so the underlying storage
    // MUST roll back any partial write when fsync fails.
    let loaded: std::collections::BTreeMap<TargetResource, WorkloadLifecycleView> =
        match sim.bulk_load(<WorkloadLifecycle as Reconciler>::NAME).await {
            Ok(m) => m,
            Err(err) => {
                return result(
                    name,
                    InvariantStatus::Fail,
                    "host-0",
                    Some(format!("post-injection bulk_load failed: {err}")),
                );
            }
        };
    match ordering_verdict(loaded.get(&target), &original, &next_view) {
        OrderingVerdict::OrderingHeld => {}
        OrderingVerdict::Advanced => {
            let observed = loaded.get(&target);
            return result(
                name,
                InvariantStatus::Fail,
                "host-0",
                Some(format!(
                    "storage advanced to next_view despite fsync failure — \
                     ordering violation; observed={observed:?}",
                )),
            );
        }
        OrderingVerdict::UnexpectedView => {
            let observed = loaded.get(&target);
            return result(
                name,
                InvariantStatus::Fail,
                "host-0",
                Some(format!(
                    "storage carries unexpected view after failed write — \
                     observed={observed:?} expected={original:?}",
                )),
            );
        }
        OrderingVerdict::Absent => {
            return result(
                name,
                InvariantStatus::Fail,
                "host-0",
                Some(format!(
                    "storage has no entry for target {target} — \
                     seed write_through must have rolled back too",
                )),
            );
        }
    }

    result(name, InvariantStatus::Pass, "host-0", None)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    //! Library-level witnesses for each evaluator. Paired with the
    //! integration tests under `crates/overdrive-sim/tests/invariant_evaluators.rs`
    //! — the integration tests prove the full contract, these tests
    //! kill the low-hanging mutations in this file.

    use super::*;

    // workflow-primitive step 01-07 graduated the
    // `ReplayEquivalentEmptyWorkflow` two-SimEntropy-transcripts
    // placeholder into a real journal replay (the
    // `evaluate_replay_equivalence_provision_record` evaluator + its two
    // sibling workflow durability evaluators). The transcript-stub unit
    // tests that defended the deleted placeholder are gone with it; the
    // graduated evaluators are exercised through
    // `tests/invariant_evaluators.rs` (direct, async) and
    // `tests/acceptance/replay_equivalence_provision_record_invariant.rs`
    // (port-to-port through the harness).

    // -----------------------------------------------------------------
    // Step 04-05 — reconciler-primitive invariant witnesses
    // -----------------------------------------------------------------

    // -----------------------------------------------------------------
    // Step 01-05 — BrokerDrainOrderIsDeterministic witnesses
    // -----------------------------------------------------------------

    // -----------------------------------------------------------------
    // fix-dst-dispatch-routing-invariant 01-01 — DispatchRoutingIsNameRestricted witnesses
    //
    // Cover all four evaluator branches: (a) vacuous-pass on empty
    // input, (b) cardinality, (c) per-eval routing, (d) smoking-gun.
    // Mutations on any branch predicate are killed by at least one of
    // these witnesses — paired with the end-to-end tests under
    // `tests/invariant_evaluators.rs` (the regression-test proof).
    // -----------------------------------------------------------------

    // -----------------------------------------------------------------
    // phase-1-first-workload — slice 3 (US-03) — convergence invariants
    // -----------------------------------------------------------------

    // -----------------------------------------------------------------
    // reconciler-memory-redb step 01-07 — ViewStore DST invariant
    // witnesses. Library-level pins for each new evaluator. Paired with
    // the acceptance tests under
    // `tests/acceptance/reconciler_invariants_pass.rs`.
    // -----------------------------------------------------------------

    #[tokio::test]
    async fn write_through_ordering_passes_when_runtime_obeys_fsync_first() {
        // The runtime fsyncs THEN updates the in-memory map per
        // ADR-0035 §5. Under fsync injection, the in-memory map
        // MUST still hold the pre-injection value. Pass on the
        // clean default runtime build proves the invariant fires
        // green when the contract holds.
        let r = evaluate_write_through_ordering().await;
        assert_eq!(r.status, InvariantStatus::Pass, "fsync-first runtime passes; got {r:?}");
    }

    #[tokio::test]
    async fn write_through_ordering_emits_canonical_name() {
        // The result name MUST match the canonical kebab-case form
        // — DST summary parsers (CI, dst-summary.json schema) key on
        // this string.
        let r = evaluate_write_through_ordering().await;
        assert_eq!(r.name, "write-through-ordering");
    }

    // -----------------------------------------------------------------
    // Pure helper unit tests — kill mutations on the comparison guards
    // inside the larger async evaluators.
    //
    // The evaluator bodies always pass on a clean SimViewStore, so a
    // mutation that flips `==` to `!=` (or replaces a guard with
    // `true`/`false`) on the verdict comparison goes uncaught at the
    // evaluator level — every input matches by construction. Splitting
    // the comparison into a typed `RoundtripVerdict` /
    // `OrderingVerdict` pair lets these unit tests pass DELIBERATELY-
    // mismatched inputs and assert the right verdict variant fires.
    // -----------------------------------------------------------------

    #[test]
    fn ordering_verdict_returns_held_when_loaded_equals_original() {
        let original: u32 = 1;
        let next: u32 = 2;
        assert_eq!(
            ordering_verdict(Some(&original), &original, &next),
            OrderingVerdict::OrderingHeld,
        );
    }

    #[test]
    fn ordering_verdict_returns_advanced_when_loaded_equals_next_view() {
        let original: u32 = 1;
        let next: u32 = 2;
        // Loaded carries the would-be next_view — the runtime advanced
        // its in-memory map despite the fsync failure. This is the
        // exact ordering violation the invariant catches.
        assert_eq!(ordering_verdict(Some(&next), &original, &next), OrderingVerdict::Advanced);
    }

    #[test]
    fn ordering_verdict_returns_unexpected_when_loaded_matches_neither() {
        let original: u32 = 1;
        let next: u32 = 2;
        let other: u32 = 99;
        assert_eq!(
            ordering_verdict(Some(&other), &original, &next),
            OrderingVerdict::UnexpectedView,
        );
    }

    #[test]
    fn ordering_verdict_returns_absent_when_no_loaded_value() {
        let original: u32 = 1;
        let next: u32 = 2;
        let absent: Option<&u32> = None;
        assert_eq!(ordering_verdict(absent, &original, &next), OrderingVerdict::Absent);
    }

    #[test]
    fn ordering_verdict_distinguishes_held_from_advanced_under_jobview() {
        // Under realistic WorkloadLifecycleView shapes, OrderingHeld and
        // Advanced must remain distinguishable. A mutation flipping
        // the `==` on either guard would collapse one of these two
        // assertions.
        use overdrive_core::id::AllocationId;
        use overdrive_reconcilers::WorkloadLifecycleView;

        let id = AllocationId::new("alloc-payments-0").expect("valid");
        let mut original = WorkloadLifecycleView::default();
        original.restart_counts.insert(id.clone(), 7);
        let mut next = WorkloadLifecycleView::default();
        next.restart_counts.insert(id, 99);

        assert_eq!(
            ordering_verdict(Some(&original), &original, &next),
            OrderingVerdict::OrderingHeld,
        );
        assert_eq!(ordering_verdict(Some(&next), &original, &next), OrderingVerdict::Advanced,);
    }

    // ---------------------------------------------------------------------
    // Step 01-06 (D6 / ADR-0064 §6) — the EXTENDED replay-equivalence guard
    // helpers. These prove the guards BITE: a dropped `Started` at command-
    // index 0 fails (b); a `SignalSeen` consumed as a command fails (c).
    // ---------------------------------------------------------------------

    use overdrive_core::id::ContentHash;
    use overdrive_core::workflow::{SignalKey, SignalValue};

    /// A `Started` command-index-0 entry.
    fn started() -> LoadedEntry {
        let d = ContentHash::of(b"spec");
        LoadedEntry::Command(JournalCommand::Started { spec_digest: d, input_digest: d })
    }

    /// A `RunResult` command with the given name + result bytes.
    fn run_result(name: &str, bytes: &[u8]) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::RunResult {
            name: name.to_owned(),
            result_digest: ContentHash::of(bytes),
            result_bytes: bytes.to_vec(),
        })
    }

    /// A `Terminal` command carrying a `WorkflowStatus::Completed` with an
    /// empty erased `Output` — the contentless-success terminal the
    /// reference `ProvisionRecord` fixture (`Output = ()`) projects to under
    /// the migrated terminal model (ADR-0065 §3). These guard tests compare
    /// entry-KIND sequences, so the opaque `output` bytes are immaterial; an
    /// empty `Vec` keeps the fixture minimal.
    fn terminal() -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::Terminal {
            status: WorkflowStatus::Completed { output: Vec::new() },
        })
    }

    /// A `SignalAwaited` command for `key`.
    fn signal_awaited(key: &SignalKey) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::SignalAwaited { signal_key: key.clone() })
    }

    /// An `ActionEmitted` command.
    fn action_emitted() -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::ActionEmitted { action_digest: ContentHash::of(b"a") })
    }

    /// A `SignalSeen` NOTIFICATION for `key` (off the positional walk).
    fn signal_seen(key: &SignalKey) -> LoadedEntry {
        LoadedEntry::Notification(JournalNotification::SignalSeen {
            signal_key: key.clone(),
            value_digest: ContentHash::of(b"v"),
            value: SignalValue::new("v"),
        })
    }

    fn sig_key() -> SignalKey {
        SignalKey::new("provision-signal").expect("valid signal key")
    }

    // ---- (b) Started-at-index-0 full-command-sequence equality ----

    #[test]
    fn b_guard_passes_when_both_runs_begin_with_started_and_sequences_match() {
        let uninterrupted = vec![started(), run_result("provision-write", b"ok"), terminal()];
        let resumed = uninterrupted.clone();
        assert_eq!(
            assert_started_at_index_0_and_command_sequence_identical(&resumed, &uninterrupted),
            None,
            "identical runs both opening with Started pass the guard",
        );
    }

    #[test]
    fn b_guard_bites_when_resumed_run_drops_started_at_index_0() {
        // The TRAP: the resumed run's command sequence does NOT begin with
        // `Started` (a dropped engine.start Started write). The guard MUST
        // fail.
        let uninterrupted = vec![started(), run_result("provision-write", b"ok"), terminal()];
        let resumed = vec![run_result("provision-write", b"ok"), terminal()];
        let cause =
            assert_started_at_index_0_and_command_sequence_identical(&resumed, &uninterrupted)
                .expect("a resumed run missing Started at index 0 MUST fail the guard");
        assert!(
            cause.contains("does not begin with `Started`"),
            "the cause names the dropped Started write: {cause}",
        );
    }

    #[test]
    fn b_guard_bites_when_command_sequences_diverge() {
        // Both open with Started, but the resumed sequence diverges (an extra
        // command). The full-sequence equality MUST fail (the narrow prior
        // "recorded RunResult matches" equality would have missed this).
        let uninterrupted = vec![started(), run_result("provision-write", b"ok"), terminal()];
        let resumed = vec![
            started(),
            run_result("provision-write", b"ok"),
            run_result("extra", b"x"),
            terminal(),
        ];
        let cause =
            assert_started_at_index_0_and_command_sequence_identical(&resumed, &uninterrupted)
                .expect("a divergent command sequence MUST fail the guard");
        assert!(
            cause.contains("diverges from uninterrupted"),
            "the cause names the divergence: {cause}",
        );
    }

    // ---- (c) notification-not-as-command cursor-advance guard ----

    #[tokio::test]
    async fn c_guard_passes_when_signal_seen_is_off_the_command_walk() {
        // The signal+emit shape: SignalSeen is a NOTIFICATION interleaved in
        // the run, resolved by SignalKey OFF the positional walk. The command
        // walk is [Started, SignalAwaited, ActionEmitted, Terminal]. The
        // cursor walks commands only; the guard PASSES.
        let key = sig_key();
        let run = vec![
            started(),
            signal_awaited(&key),
            signal_seen(&key), // the notification — off the walk
            action_emitted(),
            terminal(),
        ];
        assert_eq!(
            assert_notification_not_as_command(&run).await,
            None,
            "a SignalSeen resolved by key (off the walk) passes the guard",
        );
    }

    #[tokio::test]
    async fn c_guard_is_not_vacuous_on_a_notification_free_run() {
        // The guard requires ≥1 interleaved notification so it genuinely
        // exercises the off-the-walk lookup — it does NOT vacuously pass a
        // notification-free run (which would be a meaningless green).
        let key = sig_key();
        let run = vec![started(), signal_awaited(&key), action_emitted(), terminal()];
        let cause = assert_notification_not_as_command(&run)
            .await
            .expect("a run with no off-the-walk notification MUST NOT pass the guard");
        assert!(
            cause.contains("requires a run with an interleaved SignalSeen"),
            "a notification-free run trips the precondition arm: {cause}",
        );
    }

    #[tokio::test]
    async fn c_guard_bites_when_notification_present_but_not_resolvable_by_key() {
        // The TRAP's TWIN, sharper: a SignalSeen notification IS present in
        // the run (so the precondition is satisfied) but its SignalKey does
        // NOT match the SignalAwaited command's key — modelling a notification
        // that the cursor cannot resolve off the walk because the correlation
        // broke (equivalent to it being mis-routed into the command walk
        // rather than the key-correlated map). replay_signal(awaited_key)
        // returns Ok(None) (no matching SignalSeen by key) → the guard fails.
        let awaited_key = sig_key();
        let other_key = SignalKey::new("unrelated-signal").expect("valid");
        let run = vec![
            started(),
            signal_awaited(&awaited_key),
            signal_seen(&other_key), // present, but keyed to a DIFFERENT signal
            action_emitted(),
            terminal(),
        ];
        let cause = assert_notification_not_as_command(&run)
            .await
            .expect("a notification not resolvable by the awaited key MUST fail the guard");
        assert!(
            cause.contains("did not resolve the recorded SignalSeen by key"),
            "the cause names the off-the-walk resolution failure: {cause}",
        );
    }
}
