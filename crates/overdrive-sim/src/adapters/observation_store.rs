//! `SimObservationStore` — in-memory observation peer for DST.
//!
//! Plus the multi-peer `SimObservationCluster` that wires several peers
//! together with an injectable gossip delay and partition matrix.
//!
//! # Shape
//!
//! A peer owns four pieces of state behind a single mutex each:
//!
//! * a `Vec<ObservationRow>` of every LWW-winning row observed by this
//!   peer (local writes + gossip receives), ordered by receive time,
//! * an `AllocIndex` (`HashMap<AllocationId, AllocStatusRow>`) that
//!   lets queries answer "latest LWW winner for this alloc" in O(1),
//! * a parallel `NodeIndex` (`HashMap<NodeId, NodeHealthRow>`) that
//!   does the same for `node_health` rows, and
//! * a `tokio::sync::broadcast::Sender<ObservationRow>` used to fan
//!   rows out to any active subscriptions on this peer — only rows
//!   that WIN the LWW comparison (or are new) are broadcast; losers
//!   are dropped so subscribers see a convergent view.
//!
//! The peer itself is agnostic to whether it is a lone peer or part of
//! a cluster. The cluster wraps peers with a gossip router (per-peer
//! FIFO of pending deliveries) and a partition matrix; `advance(Duration)`
//! on the cluster drains the router subject to gossip delay and
//! partition rules.
//!
//! # LWW merge
//!
//! On receive (whether a local write or a gossip delivery), the peer
//! compares the incoming row's `updated_at` (alloc-status),
//! `last_heartbeat` (node-health), or producer `run_seq` (probe-result)
//! against the current index entry via the appropriate comparator
//! (`LogicalTimestamp::dominates` for timestamped rows) in
//! `overdrive-core`. Full rows only: losers are dropped wholesale and
//! NEVER fan out on the broadcast channel; winners replace the prior
//! row wholesale. No field-diff merge is ever applied (§4 guardrail).
//! See the `ObservationStore::write` trait docstring in `overdrive-core`
//! for the trait-level contract this implementation honours.
//!
//! # Why `broadcast` rather than a `watch` channel
//!
//! `tokio::sync::watch` holds only the latest value — it would silently
//! drop a second write before the subscriber polled. `broadcast` keeps
//! each row until every subscriber has seen it (modulo capacity). For
//! the Phase 1 sim we care about observing *every convergent row*, not
//! just the latest, so `broadcast` is the correct primitive.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use parking_lot::Mutex;
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::id::{
    AllocationId, CertSerial, CorrelationKey, IssuanceOrdinal, NodeId, ServiceId,
};
use overdrive_core::observation::{ProbeIdx, ProbeResultRow, ProbeRole};
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::traits::observation_store::{
    ALLOC_LIFECYCLE_OCCURRENCES_PER_ALLOC, AllocLifecycleOccurrenceRow, AllocLifecyclePredecessor,
    AllocStatusRow, LagAwareSubscription, LogicalTimestamp, NodeHealthRow, ObservationRow,
    ObservationStore, ObservationStoreError, ObservationWrite, ServiceBackendRow,
    SubscriptionEvent, TransitionSource, WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::workflow::{SignalKey, SignalValue, WorkflowStatus};

/// Default capacity for the fan-out broadcast channel. Writes beyond
/// this count before a subscriber polls cause that subscriber to miss
/// rows — deliberate: it surfaces a sim back-pressure bug rather than
/// letting it hide behind an unbounded buffer.
const DEFAULT_FANOUT_CAPACITY: usize = 1024;

// ---------------------------------------------------------------------------
// Peer
// ---------------------------------------------------------------------------

/// In-memory observation store peer.
///
/// Construct with [`SimObservationStore::single_peer`] for a lone peer,
/// or via [`SimObservationStore::cluster_builder`] for a multi-peer
/// cluster with injectable gossip delay and partitions.
pub struct SimObservationStore {
    node_id: NodeId,
    inner: Arc<PeerState>,
    /// `Some` when this peer belongs to a cluster; `None` when it is a
    /// lone peer constructed via [`SimObservationStore::single_peer`].
    router: Option<Arc<GossipRouter>>,
}

/// Per-peer state. Rows are stored thrice: once in the ordered `rows`
/// vector (for subscription fan-out and debug inspection), once in
/// `by_alloc` (for O(1) latest-LWW queries on alloc-status), and once
/// in `by_node` (for the same on node-health). Both indexes track LWW
/// winners only — losing rows are dropped wholesale before reaching
/// the `rows` vector or the broadcast channel, per the
/// `ObservationStore::write` LWW contract.
struct PeerState {
    rows: Mutex<Vec<ObservationRow>>,
    allocation_lifecycle: Mutex<AllocationLifecycleState>,
    by_node: Mutex<HashMap<NodeId, NodeHealthRow>>,
    /// `service_backends` LWW index — keyed on `ServiceId` alone.
    /// One row per service carrying the full current backend set.
    /// GH #160.
    by_service_backends: Mutex<BTreeMap<ServiceId, ServiceBackendRow>>,
    /// `probe_results` LWW index — keyed on
    /// `(alloc_id, role, probe_idx)` per ADR-0054 §5 as amended by
    /// ADR-0080 § D2. One row per `(alloc_id, role, probe_idx)`
    /// carrying the latest observed outcome; LWW resolution on the
    /// producer's `run_seq` (`last_observed_at_unix_ms` is informational).
    ///
    /// `role` is load-bearing in the key, exactly as in the byte-keyed
    /// `LocalObservationStore`: `probe_idx` is 0-indexed within its
    /// own role array, so without `role` the three roles' probe 0
    /// would collide and clobber each other. `ProbeRole`'s derived
    /// `Ord` (declaration order) agrees with its `as_key_byte`
    /// discriminant, so both adapters iterate an alloc's rows in the
    /// same order per `.claude/rules/development.md` § "Trait
    /// definitions specify behavior, not just signature".
    by_probe_results: Mutex<BTreeMap<(AllocationId, ProbeRole, ProbeIdx), ProbeResultRow>>,
    /// `issued_certificates` audit index — keyed on the issued
    /// certificate's `CertSerial` (ADR-0063 D6). Append-only: serials
    /// are CSPRNG-drawn, so a key collision is the issuance bug, not an
    /// LWW case; there is no `updated_at` to compare. `BTreeMap` for
    /// deterministic iteration across seeds
    /// (`.claude/rules/development.md` § "Ordered-collection choice").
    by_issued_certificate: Mutex<BTreeMap<CertSerial, IssuedCertificateRow>>,
    /// `workflow_signal` index — keyed by [`SignalKey`] per ADR-0064 §4.
    /// One current value per key; a re-write replaces it (the value is
    /// opaque to the primitive). The LIVE surface a `ctx.wait_for_signal`
    /// blocks on (in-process single-node delivery; #207 is OUT).
    /// `BTreeMap` for deterministic iteration per
    /// `.claude/rules/development.md` § "Ordered-collection choice".
    by_signal: Mutex<BTreeMap<SignalKey, SignalValue>>,
    /// Redacted custody status LWW index, keyed on `PublicCertifiedKeyId`.
    by_public_certified_key_status:
        Mutex<BTreeMap<PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1>>,
    /// Gateway Application status LWW index, keyed on the owning `NodeId`.
    by_gateway_application_status: Mutex<BTreeMap<NodeId, GatewayApplicationStatusRowV1>>,
    /// Workload SVID issuance failure rows, keyed on `AllocationId`. Authored
    /// only by `record_workload_svid_issue_failure`; never fanned out.
    by_workload_svid_issue_status: Mutex<BTreeMap<AllocationId, WorkloadSvidIssueStatusRowV1>>,
    /// In-memory durable counter backing
    /// [`ObservationStore::next_issuance_ordinal`] (ADR-0063 D6 rev 8).
    /// Holds the NEXT value to allocate; allocation reads it, returns it
    /// as the ordinal, and increments — all under the `parking_lot::Mutex`
    /// in one critical section with no `.await` across the lock
    /// (`development.md` § "Never hold a lock across `.await`").
    /// DST-deterministic: under a seeded run the allocation order follows
    /// the deterministic call order, so the ordinal trajectory is
    /// bit-identical across replays. The sim's durability domain is the
    /// sim-process lifetime (DST never reconstructs the store mid-run);
    /// the host adapter carries the across-OS-restart guarantee.
    next_issuance_ordinal: Mutex<u64>,
    fan_out: broadcast::Sender<ObservationRow>,
    /// Test-only FIFO of write failures to inject. Each call to
    /// [`SimObservationStore::write`] pops the front entry; when the
    /// queue is empty, writes proceed normally. See
    /// [`SimObservationStore::inject_write_failure`] for the public
    /// surface and queue semantics.
    pending_write_failures: Mutex<VecDeque<ObservationStoreError>>,
    /// Test-only failures consumed only by allocation lifecycle writes, so a
    /// composed tick's earlier backend-row write cannot steal a scripted
    /// stop-row failure.
    pending_alloc_lifecycle_write_failures: Mutex<VecDeque<ObservationStoreError>>,
    /// Test-only FIFO of read failures to inject on
    /// [`ObservationStore::alloc_status_rows`]. Each call pops the front
    /// entry BEFORE reading the LWW snapshot; when the queue is empty the
    /// read proceeds normally. Mirror of `pending_write_failures`. See
    /// [`SimObservationStore::inject_alloc_status_rows_failure`] for the
    /// public surface and queue semantics.
    pending_alloc_status_rows_failures: Mutex<VecDeque<ObservationStoreError>>,
    /// Test-only sticky switch: while armed, `service_backends_rows` and
    /// `all_service_backends_rows` return `Unreachable`. See
    /// [`SimObservationStore::script_service_rows_read_failure`].
    service_rows_read_failure: std::sync::atomic::AtomicBool,
    /// Test-only sticky switch for [`ObservationStore::alloc_status_rows`]; see
    /// [`SimObservationStore::script_alloc_status_rows_read_failure`].
    alloc_status_rows_read_failure: std::sync::atomic::AtomicBool,
    /// Whether `retire_workload_history` answers an I/O failure (test support of
    /// `restart-history-across-replacement`: the reclaim that follows the completion transaction).
    retire_history_failure: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct AllocationLifecycleState {
    current: HashMap<AllocationId, AllocStatusRow>,
    occurrences: BTreeMap<AllocationId, VecDeque<AllocLifecycleOccurrenceRow>>,
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant, reason = "exact DESIGN-pinned unboxed status-row variants")]
enum ObservationDelivery {
    Generic(ObservationWrite),
    AllocLifecycle { current: Box<AllocStatusRow>, source: TransitionSource },
}

/// Emit a structured `observation.lww.rejected` event for a write the
/// LWW comparator discarded. Pure diagnostics — the caller's
/// accept/reject decision, its index mutation, its fan-out, and its
/// return value are unaffected.
///
/// Called from the reject arm of every
/// [`LogicalTimestamp`]-comparing `apply_*` merge below, where BOTH
/// the incoming and the stored stamp are in scope. Funnelling every
/// site through one helper is what keeps the field set from drifting
/// between row kinds — and, more importantly, from drifting against
/// the host adapter's identically-named event.
///
/// # Why `debug!` here and `warn!` in the host adapter
///
/// The `LocalObservationStore` sibling
/// (`overdrive-store-local/src/observation_backend.rs`) emits the same
/// event, with the same field names, at `warn!`. That divergence is
/// deliberate and is NOT an adapter-contract divergence under
/// `.claude/rules/development.md` § "Trait definitions specify
/// behavior, not just signature": the `ObservationStore::write`
/// contract governs *observable* behaviour — no mutation, no emission
/// on a losing write — and says nothing about logging. Both adapters
/// remain byte-identical on every clause the contract does cover.
///
/// The level tracks the **gossip** difference, not a behavioural one.
/// This adapter has a `GossipRouter`, so a re-delivered row losing to
/// the copy it already merged IS the LWW idempotency case the
/// [`LogicalTimestamp::dominates`] docstring calls expected; warning
/// on it would be noise by design. The host adapter is single-node
/// with no gossip surface, so a reject there is always anomalous and
/// earns an operator-visible warning.
fn log_lww_reject(
    row_kind: &'static str,
    key: &str,
    incoming: &LogicalTimestamp,
    stored: &LogicalTimestamp,
) {
    tracing::debug!(
        name: "observation.lww.rejected",
        row_kind = row_kind,
        key = key,
        incoming_counter = incoming.counter,
        incoming_writer = %incoming.writer,
        stored_counter = stored.counter,
        stored_writer = %stored.writer,
        "observation write discarded: incoming row does not dominate the stored row",
    );
}

impl PeerState {
    fn new() -> Arc<Self> {
        let (fan_out, _rx) = broadcast::channel(DEFAULT_FANOUT_CAPACITY);
        Arc::new(Self {
            rows: Mutex::new(Vec::new()),
            allocation_lifecycle: Mutex::new(AllocationLifecycleState::default()),
            by_node: Mutex::new(HashMap::new()),
            by_service_backends: Mutex::new(BTreeMap::new()),
            by_probe_results: Mutex::new(BTreeMap::new()),
            by_issued_certificate: Mutex::new(BTreeMap::new()),
            by_signal: Mutex::new(BTreeMap::new()),
            by_public_certified_key_status: Mutex::new(BTreeMap::new()),
            by_gateway_application_status: Mutex::new(BTreeMap::new()),
            by_workload_svid_issue_status: Mutex::new(BTreeMap::new()),
            // Fresh store: the first allocation returns 0.
            next_issuance_ordinal: Mutex::new(0),
            fan_out,
            pending_write_failures: Mutex::new(VecDeque::new()),
            pending_alloc_lifecycle_write_failures: Mutex::new(VecDeque::new()),
            pending_alloc_status_rows_failures: Mutex::new(VecDeque::new()),
            service_rows_read_failure: std::sync::atomic::AtomicBool::new(false),
            alloc_status_rows_read_failure: std::sync::atomic::AtomicBool::new(false),
            retire_history_failure: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Apply an incoming row (whether a local write or a gossip
    /// delivery) under LWW semantics.
    fn apply(&self, write: ObservationWrite) -> bool {
        let row: ObservationRow = write.into();
        let accepted = match &row {
            ObservationRow::NodeHealth(incoming) => self.apply_node_health(incoming),
            ObservationRow::ServiceBackend(incoming) => self.apply_service_backends(incoming),
            ObservationRow::IssuedCertificate(incoming) => self.apply_issued_certificate(incoming),
            // `WorkflowTerminal` (ADR-0064 §2) — accept and fan out so the
            // workflow-lifecycle reconciler (and tests subscribing via
            // `subscribe_all_events`) observe the terminal off the live stream.
            // Accepted unconditionally: the correlation key is unique per
            // instance terminal, so no LWW collision is possible. The row
            // is pushed to `rows` + broadcast by the shared accept branch
            // below, same as every other accepted row.
            ObservationRow::WorkflowTerminal { .. } => true,
            // `Signal` (ADR-0064 §4) — the LIVE in-process single-node
            // signal surface a `ctx.wait_for_signal` blocks on. Record the
            // current value in the `by_signal` index (one value per key; a
            // re-write replaces it) AND accept so it fans out on the
            // broadcast channel (a subscription-driven wake is possible in
            // later slices). The point-lookup `workflow_signal` reads the
            // index, NOT the broadcast stream.
            ObservationRow::Signal { key, value } => {
                self.by_signal.lock().insert(key.clone(), value.clone());
                true
            }
            ObservationRow::AllocStatus(_) => {
                unreachable!("allocation rows use apply_alloc_lifecycle")
            }
            ObservationRow::ProbeResult(_) => {
                unreachable!("probe-result rows use write_probe_result")
            }
            ObservationRow::PublicCertifiedKeyStatus(incoming) => {
                self.apply_public_certified_key_status(incoming)
            }
            ObservationRow::GatewayApplicationStatus(incoming) => {
                self.apply_gateway_application_status(incoming)
            }
        };

        if accepted {
            self.rows.lock().push(row.clone());
            // `send` only errors when there are zero receivers; that is
            // a valid steady state (no subscriptions yet) and must not
            // fail the write.
            let _ = self.fan_out.send(row);
        }
        accepted
    }

    fn apply_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Option<AllocLifecycleOccurrenceRow> {
        let occurrence = {
            let mut lifecycle = self.allocation_lifecycle.lock();
            let predecessor = match lifecycle.current.get(&current.alloc_id) {
                None => AllocLifecyclePredecessor::Absent,
                Some(existing) if current.updated_at.dominates(&existing.updated_at) => {
                    AllocLifecyclePredecessor::State(existing.state)
                }
                Some(existing) => {
                    log_lww_reject(
                        "alloc_status",
                        current.alloc_id.as_str(),
                        &current.updated_at,
                        &existing.updated_at,
                    );
                    return None;
                }
            };
            let occurrence = AllocLifecycleOccurrenceRow {
                alloc_id: current.alloc_id.clone(),
                workload_id: current.workload_id.clone(),
                from: predecessor,
                to: current.state,
                reason: current.reason.clone(),
                detail: current.detail.clone(),
                source,
                at: current.updated_at.clone(),
                terminal: current.terminal.clone(),
            };
            lifecycle.current.insert(current.alloc_id.clone(), current.clone());
            let occurrences = lifecycle.occurrences.entry(current.alloc_id.clone()).or_default();
            occurrences.push_back(occurrence.clone());
            while occurrences.len() > ALLOC_LIFECYCLE_OCCURRENCES_PER_ALLOC {
                occurrences.pop_front();
            }
            drop(lifecycle);
            occurrence
        };

        let row = ObservationRow::AllocStatus(Box::new(current));
        self.rows.lock().push(row.clone());
        let _ = self.fan_out.send(row);
        Some(occurrence)
    }

    fn apply_delivery(&self, delivery: ObservationDelivery) {
        match delivery {
            ObservationDelivery::Generic(write) => {
                self.apply(write);
            }
            ObservationDelivery::AllocLifecycle { current, source } => {
                self.apply_alloc_lifecycle(*current, source);
            }
        }
    }

    /// LWW merge for the custody status row, keyed on `certified_key_id`.
    fn apply_public_certified_key_status(&self, incoming: &PublicCertifiedKeyStatusRowV1) -> bool {
        let mut index = self.by_public_certified_key_status.lock();
        match index.get(&incoming.certified_key_id) {
            Some(existing) if !incoming.updated_at.dominates(&existing.updated_at) => {
                log_lww_reject(
                    "public_certified_key_status",
                    incoming.certified_key_id.as_str(),
                    &incoming.updated_at,
                    &existing.updated_at,
                );
                false
            }
            _ => {
                index.insert(incoming.certified_key_id.clone(), incoming.clone());
                true
            }
        }
    }

    /// LWW merge for the Gateway Application status row, keyed on `node_id`.
    fn apply_gateway_application_status(&self, incoming: &GatewayApplicationStatusRowV1) -> bool {
        let mut index = self.by_gateway_application_status.lock();
        match index.get(&incoming.node_id) {
            Some(existing) if !incoming.updated_at.dominates(&existing.updated_at) => {
                log_lww_reject(
                    "gateway_application_status",
                    incoming.node_id.as_str(),
                    &incoming.updated_at,
                    &existing.updated_at,
                );
                false
            }
            _ => {
                index.insert(incoming.node_id.clone(), incoming.clone());
                true
            }
        }
    }

    /// LWW merge for `service_backends`. Keyed on `ServiceId` alone —
    /// one row per service. Same `ServiceId` on a later tick wins
    /// under [`LogicalTimestamp::dominates`]. GH #160.
    fn apply_service_backends(&self, incoming: &ServiceBackendRow) -> bool {
        let key = incoming.service_id;
        let mut by_sb = self.by_service_backends.lock();
        match by_sb.get(&key) {
            None => {
                by_sb.insert(key, incoming.clone());
                drop(by_sb);
                true
            }
            Some(existing) if incoming.updated_at.dominates(&existing.updated_at) => {
                by_sb.insert(key, incoming.clone());
                drop(by_sb);
                true
            }
            Some(existing) => {
                log_lww_reject(
                    "service_backends",
                    &incoming.service_id.to_string(),
                    &incoming.updated_at,
                    &existing.updated_at,
                );
                false
            }
        }
    }

    /// Append-only merge for `issued_certificates` (ADR-0063 D6). Keyed
    /// on the issued certificate's `CertSerial`. Unlike the LWW siblings
    /// there is no `updated_at` to compare — the **first** row written at
    /// a given serial is immutable and is never overwritten.
    ///
    /// A serial already present is therefore a no-op: serials are
    /// CSPRNG-drawn, so a collision is an issuance replay / retry / bug,
    /// or (once `issued_certificates` is gossiped, GH #36) idempotent
    /// re-delivery. Returns `true` only on a fresh insert, `false` on a
    /// duplicate — so the duplicate is not re-fanned-out, mirroring the
    /// `LocalObservationStore::apply_issued_certificate` write path.
    fn apply_issued_certificate(&self, incoming: &IssuedCertificateRow) -> bool {
        let mut by_serial = self.by_issued_certificate.lock();
        if by_serial.contains_key(&incoming.serial) {
            return false;
        }
        by_serial.insert(incoming.serial.clone(), incoming.clone());
        true
    }

    /// LWW merge for `node_health`.
    /// keyed by [`NodeHealthRow::node_id`], compares
    /// [`NodeHealthRow::last_heartbeat`].
    fn apply_node_health(&self, incoming: &NodeHealthRow) -> bool {
        let mut by_node = self.by_node.lock();
        match by_node.get(&incoming.node_id) {
            None => {
                by_node.insert(incoming.node_id.clone(), incoming.clone());
                drop(by_node);
                true
            }
            Some(existing) if incoming.last_heartbeat.dominates(&existing.last_heartbeat) => {
                by_node.insert(incoming.node_id.clone(), incoming.clone());
                drop(by_node);
                true
            }
            Some(existing) => {
                log_lww_reject(
                    "node_health",
                    incoming.node_id.as_str(),
                    &incoming.last_heartbeat,
                    &existing.last_heartbeat,
                );
                false
            }
        }
    }

    fn latest_alloc_status(&self, alloc_id: &AllocationId) -> Option<AllocStatusRow> {
        self.allocation_lifecycle.lock().current.get(alloc_id).cloned()
    }

    /// LWW merge for `probe_results`. Keyed on
    /// `(alloc_id, role, probe_idx)` per ADR-0054 §5 as amended by
    /// ADR-0080 § D2. Strictly-dominate on the producer's `run_seq` —
    /// equal sequences are no-ops (idempotent re-write), and observation
    /// time is informational only.
    fn apply_probe_result(&self, incoming: &ProbeResultRow) -> bool {
        let key = (incoming.alloc_id.clone(), incoming.role, incoming.probe_idx);
        let mut by_pr = self.by_probe_results.lock();
        match by_pr.get(&key) {
            None => {
                by_pr.insert(key, incoming.clone());
                true
            }
            Some(existing) if incoming.run_seq > existing.run_seq => {
                by_pr.insert(key, incoming.clone());
                true
            }
            Some(_) => false,
        }
    }

    /// Snapshot every probe-result row for a single allocation, across
    /// every role, grouped by `role` then ascending by `probe_idx`.
    /// Deterministic iteration via the `BTreeMap` key ordering, which
    /// matches the byte-keyed `LocalObservationStore`'s scan order
    /// because `ProbeRole`'s `Ord` agrees with its `as_key_byte`.
    fn probe_results_for_alloc(&self, alloc_id: &AllocationId) -> Vec<ProbeResultRow> {
        let by_pr = self.by_probe_results.lock();
        by_pr
            .iter()
            .filter(|((aid, _, _), _)| aid == alloc_id)
            .map(|(_, row)| row.clone())
            .collect()
    }

    /// Snapshot every `issued_certificates` audit row this peer holds,
    /// ascending by `CertSerial` (deterministic `BTreeMap` iteration).
    fn issued_certificate_snapshot(&self) -> Vec<IssuedCertificateRow> {
        self.by_issued_certificate.lock().values().cloned().collect()
    }

    /// Snapshot every alloc-status row this peer holds as LWW winner,
    /// keyed by `AllocationId` under `BTreeMap` (deterministic iteration
    /// is load-bearing for the bit-identical comparison in
    /// [`check_lww_convergence`]).
    fn alloc_status_snapshot(&self) -> BTreeMap<AllocationId, AllocStatusRow> {
        self.allocation_lifecycle
            .lock()
            .current
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    fn alloc_lifecycle_occurrence_snapshot(
        &self,
        alloc_id: &AllocationId,
    ) -> Vec<AllocLifecycleOccurrenceRow> {
        self.allocation_lifecycle
            .lock()
            .occurrences
            .get(alloc_id)
            .map(|rows| rows.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Snapshot every node-health row this peer holds as LWW winner,
    /// keyed by [`NodeId`] under `BTreeMap`. Same determinism rationale
    /// as [`alloc_status_snapshot`].
    fn node_health_snapshot(&self) -> BTreeMap<NodeId, NodeHealthRow> {
        self.by_node.lock().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}

impl SimObservationStore {
    /// Script `retire_workload_history` to fail (`true`) or to behave normally (`false`), sticky. The
    /// failing reclaim is the fault the completion executor's order is proven against: a failing
    /// reclaim after the head transaction leaves the head `Deleted`.
    pub fn inject_retire_history_failure(&self, failing: bool) {
        self.inner.retire_history_failure.store(failing, std::sync::atomic::Ordering::SeqCst);
    }

    /// Construct a single-peer store for the given node identity.
    #[must_use]
    pub fn single_peer(node_id: NodeId) -> Self {
        Self { node_id, inner: PeerState::new(), router: None }
    }

    /// Start building a multi-peer cluster. See
    /// [`SimObservationClusterBuilder`] for the configurable knobs.
    #[must_use]
    pub const fn cluster_builder() -> SimObservationClusterBuilder {
        SimObservationClusterBuilder::new()
    }

    /// The node identity this peer reports to gossip.
    #[must_use]
    pub const fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    /// Latest LWW winner for an `alloc_status` on this peer, if any.
    /// Reads are local — never cross-peer.
    #[must_use]
    pub fn latest_alloc_status(&self, alloc_id: &AllocationId) -> Option<AllocStatusRow> {
        self.inner.latest_alloc_status(alloc_id)
    }

    /// Snapshot every alloc-status row this peer currently holds as its
    /// LWW winner. Deterministic iteration is guaranteed by the
    /// `BTreeMap` key ordering on [`AllocationId`].
    ///
    /// Used by [`check_lww_convergence`] to build a cross-peer report;
    /// also useful for debugging a single peer's view of the cluster
    /// from test code.
    #[must_use]
    pub fn alloc_status_snapshot(&self) -> BTreeMap<AllocationId, AllocStatusRow> {
        self.inner.alloc_status_snapshot()
    }

    /// Test-only helper: queue a write failure for the next call to
    /// [`ObservationStore::write`].
    ///
    /// # Queue semantics
    ///
    /// Failures are consumed in FIFO order — each call to `write(...)`
    /// pops the front of the queue and returns it as `Err(...)` BEFORE
    /// applying the row to the LWW index or fan-out channel. The row
    /// is dropped wholesale: a write that returns an injected error
    /// has no effect on observed state.
    ///
    /// Once the queue is drained, subsequent writes proceed normally.
    /// Callers can stack multiple failures (e.g. inject one transient
    /// to model retry-then-success, or N consecutive failures to model
    /// retry exhaustion) by calling this method repeatedly before
    /// driving the system under test.
    ///
    /// Used by `crate worker::exit_observer` integration tests to
    /// exercise the bounded retry path without wiring a real fault
    /// injection layer into the observation store. See
    /// `crates/overdrive-control-plane/tests/integration/workload_lifecycle/
    /// crash_recovery_obs_write_rejected.rs` for the canonical
    /// consumer.
    pub fn inject_write_failure(&self, error: ObservationStoreError) {
        self.inner.pending_write_failures.lock().push_back(error);
    }

    /// Script a failure for the next allocation lifecycle write only. Other
    /// observation writes in the same composed tick remain real inputs.
    pub fn inject_alloc_lifecycle_write_failure(&self, error: ObservationStoreError) {
        self.inner.pending_alloc_lifecycle_write_failures.lock().push_back(error);
    }

    /// Test-only helper: discard any queued write failures that no write consumed, so an
    /// armed fault cannot leak into a later write.
    pub fn clear_write_failures(&self) {
        self.inner.pending_write_failures.lock().clear();
        self.inner.pending_alloc_lifecycle_write_failures.lock().clear();
    }

    /// Test-only helper: queue a read failure for the next call to
    /// [`ObservationStore::alloc_status_rows`] — the read-side mirror of
    /// [`inject_write_failure`](Self::inject_write_failure).
    ///
    /// # Queue semantics
    ///
    /// Failures are consumed in FIFO order — each call to
    /// `alloc_status_rows(...)` pops the front of the queue and returns it as
    /// `Err(...)` BEFORE reading the LWW snapshot. The read is skipped
    /// wholesale: a call that returns an injected error observes no rows and
    /// has no other effect. Once the queue is drained, subsequent reads
    /// proceed normally; production is unaffected (the queue is empty on the
    /// non-test path).
    pub fn inject_alloc_status_rows_failure(&self, error: ObservationStoreError) {
        self.inner.pending_alloc_status_rows_failures.lock().push_back(error);
    }

    /// Test-only: discard every queued failure of
    /// [`inject_alloc_status_rows_failure`](Self::inject_alloc_status_rows_failure) that no read
    /// consumed, restoring the read to its behaviour before the injection.
    pub fn clear_alloc_status_rows_failures(&self) {
        self.inner.pending_alloc_status_rows_failures.lock().clear();
    }

    /// Test-only: arm (`true`) or clear (`false`) a sticky failure on the
    /// service-backend row reads, `service_backends_rows` and
    /// `all_service_backends_rows`. While armed each returns
    /// `ObservationStoreError::Unreachable` and observes no rows;
    /// allocation-status reads and every write are unaffected. Models one reconciler family's enumeration read
    /// failing while the rest of the observation store is healthy.
    pub fn script_service_rows_read_failure(&self, armed: bool) {
        self.inner.service_rows_read_failure.store(armed, std::sync::atomic::Ordering::SeqCst);
    }

    /// Test-only: arm (`true`) or clear (`false`) a sticky failure on
    /// [`ObservationStore::alloc_status_rows`]. While armed every call returns
    /// `ObservationStoreError::Unreachable` and observes no rows; clearing it
    /// models the store recovering. Unlike the one-shot queue of
    /// [`inject_alloc_status_rows_failure`](Self::inject_alloc_status_rows_failure)
    /// it does not depend on which reader reaches the store first.
    pub fn script_alloc_status_rows_read_failure(&self, armed: bool) {
        self.inner.alloc_status_rows_read_failure.store(armed, std::sync::atomic::Ordering::SeqCst);
    }

    fn service_rows_read_fault(&self) -> Result<(), ObservationStoreError> {
        if self.inner.service_rows_read_failure.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ObservationStoreError::Unreachable { peer: "sim-service-rows".to_owned() });
        }
        Ok(())
    }
}

#[async_trait]
impl ObservationStore for SimObservationStore {
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        Ok(self.inner.by_public_certified_key_status.lock().get(id).cloned())
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        Ok(self.inner.by_gateway_application_status.lock().get(node_id).cloned())
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        // Read-and-install under one lock acquisition: concurrent recordings
        // on one allocation never lose a count.
        let mut index = self.inner.by_workload_svid_issue_status.lock();
        let prior = index.get(alloc_id);
        let row = WorkloadSvidIssueStatusRowV1 {
            alloc_id: alloc_id.clone(),
            node_id: node_id.clone(),
            issue_failures: prior.map_or(1, |p| p.issue_failures.saturating_add(1)),
            last_issue_failure: failure,
            updated_at: LogicalTimestamp::dominating(
                0,
                node_id.clone(),
                prior.map(|p| &p.updated_at),
            ),
        };
        index.insert(alloc_id.clone(), row);
        drop(index);
        Ok(())
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        Ok(self.inner.by_workload_svid_issue_status.lock().get(alloc_id).cloned())
    }

    async fn write(&self, write: ObservationWrite) -> Result<(), ObservationStoreError> {
        // Test-only injection: if a failure has been queued via
        // `inject_write_failure`, consume the front entry and return
        // it WITHOUT mutating any observed state. Production writes
        // are unaffected — the queue is empty in non-test paths.
        let injected = self.inner.pending_write_failures.lock().pop_front();
        if let Some(injected) = injected {
            return Err(injected);
        }

        // Full-row writes only — §4 guardrail. Apply locally first so
        // the writing peer's own subscribers see the write immediately;
        // the LWW check at `apply` drops a losing local write wholesale.
        self.inner.apply(write.clone());

        // If we belong to a cluster, enqueue the row for gossip to every
        // non-partitioned peer. Losers are also enqueued: a peer that
        // received a losing write locally still has to tell the other
        // peers that this timestamped row exists — remote peers may not
        // have seen the dominant row yet and need to run their own LWW
        // merge. (In practice, for Phase 1 where the only writer is the
        // alloc's owning node, a losing write is rare; we still model
        // it correctly.)
        if let Some(router) = &self.router {
            router.enqueue_from(&self.node_id, &ObservationDelivery::Generic(write));
        }
        Ok(())
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        let targeted = self.inner.pending_alloc_lifecycle_write_failures.lock().pop_front();
        if let Some(injected) = targeted {
            return Err(injected);
        }
        let injected = self.inner.pending_write_failures.lock().pop_front();
        if let Some(injected) = injected {
            return Err(injected);
        }
        let accepted = self.inner.apply_alloc_lifecycle(current.clone(), source);
        if let Some(router) = &self.router {
            router.enqueue_from(
                &self.node_id,
                &ObservationDelivery::AllocLifecycle { current: Box::new(current), source },
            );
        }
        Ok(accepted)
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        Ok(self.inner.alloc_lifecycle_occurrence_snapshot(alloc_id))
    }

    // SCAFFOLD (restart-history-across-replacement): the termination-record family is DELIVER's; an
    // empty history is the semantically wrong answer every acceptance test for it rejects.
    async fn workload_terminations(
        &self,
        _workload_id: &overdrive_core::id::WorkloadId,
        _incarnation: overdrive_core::id::IncarnationId,
    ) -> Result<Vec<overdrive_core::termination_history::TerminationRecord>, ObservationStoreError>
    {
        Ok(Vec::new())
    }

    // SCAFFOLD (restart-history-across-replacement): the refusal tally is DELIVER's.
    async fn workload_placement_refusals(
        &self,
        _workload_id: &overdrive_core::id::WorkloadId,
        _incarnation: overdrive_core::id::IncarnationId,
    ) -> Result<overdrive_core::termination_history::PlacementRefusalHistory, ObservationStoreError>
    {
        Ok(overdrive_core::termination_history::PlacementRefusalHistory::default())
    }

    // SCAFFOLD (restart-history-across-replacement): the refusal tally is DELIVER's; this records
    // nothing.
    async fn record_placement_refusal(
        &self,
        _workload_id: &overdrive_core::id::WorkloadId,
        _incarnation: overdrive_core::id::IncarnationId,
        _node_id: &overdrive_core::id::NodeId,
        _cause: overdrive_core::termination_history::PlacementRefusalCause,
        _refused_at: overdrive_core::UnixInstant,
    ) -> Result<(), ObservationStoreError> {
        Ok(())
    }

    // SCAFFOLD (restart-history-across-replacement): history reclamation is DELIVER's; this
    // reclaims nothing.
    async fn retire_workload_history(
        &self,
        _workload_id: &overdrive_core::id::WorkloadId,
        _below: overdrive_core::id::IncarnationId,
    ) -> Result<(), ObservationStoreError> {
        if self.inner.retire_history_failure.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ObservationStoreError::Io(std::io::Error::other(
                "the history reclamation was scripted to fail",
            )));
        }
        Ok(())
    }

    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        // The single subscription surface (C4 / D-TME-11): map the broadcast
        // `Ok(row) → Row` and SURFACE the loss `Err(Lagged(n)) → Lagged {
        // missed: n }` at the adapter boundary so the core trait never names a
        // tokio error type. Every consumer handles `Lagged` — the resolve
        // index relists; the DST invariants and store conformance harness fail
        // loudly (lag is structurally impossible there, so a `Lagged` is a real
        // bug, never something to swallow).
        let rx = self.inner.fan_out.subscribe();
        let stream = BroadcastStream::new(rx).map(|item| match item {
            Ok(row) => SubscriptionEvent::Row(row),
            Err(BroadcastStreamRecvError::Lagged(missed)) => SubscriptionEvent::Lagged { missed },
        });
        Ok(Box::new(Box::pin(stream)) as LagAwareSubscription)
    }

    async fn alloc_status_rows(&self) -> Result<Vec<AllocStatusRow>, ObservationStoreError> {
        // Test-only injection: if a failure has been queued via
        // `inject_alloc_status_rows_failure`, consume the front entry and
        // return it WITHOUT reading the snapshot. Production reads are
        // unaffected — the queue is empty in non-test paths.
        let injected = self.inner.pending_alloc_status_rows_failures.lock().pop_front();
        if let Some(injected) = injected {
            return Err(injected);
        }
        if self.inner.alloc_status_rows_read_failure.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ObservationStoreError::Unreachable {
                peer: "sim-alloc-status-rows".to_owned(),
            });
        }

        // Deterministic iteration via the BTreeMap ordering on
        // AllocationId — every call on the same state returns rows in
        // the same order, so byte-identical responses across runs are
        // preserved (K3 reproducibility).
        Ok(self.inner.alloc_status_snapshot().into_values().collect())
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        // Direct point lookup against the per-alloc LWW index — never
        // a scan over `alloc_status_snapshot()`. The §4 LWW invariant
        // guarantees at most one winner per key.
        Ok(self.inner.latest_alloc_status(alloc_id))
    }

    async fn node_health_rows(&self) -> Result<Vec<NodeHealthRow>, ObservationStoreError> {
        // LWW winners only — keyed by `NodeId` under `BTreeMap` for
        // deterministic iteration. The `ObservationStore::write` LWW
        // contract requires losers be dropped before reaching either
        // the broadcast channel or the read snapshot; the index is
        // already maintained that way by `apply_node_health`.
        Ok(self.inner.node_health_snapshot().into_values().collect())
    }

    async fn issued_certificate_rows(
        &self,
    ) -> Result<Vec<IssuedCertificateRow>, ObservationStoreError> {
        // Append-only audit surface — every recorded issuance, keyed by
        // `CertSerial` under `BTreeMap` for deterministic iteration
        // across seeds. No LWW winner to resolve (serials are unique
        // per issuance).
        Ok(self.inner.issued_certificate_snapshot())
    }

    async fn next_issuance_ordinal(&self) -> Result<IssuanceOrdinal, ObservationStoreError> {
        // Lock → read → increment → return, one critical section, no
        // `.await` held across the lock. Under a seeded DST run the
        // allocation order follows the deterministic call order, so the
        // ordinal trajectory is bit-identical across replays. The lock
        // makes two concurrent allocators observe distinct values — the
        // collision the former `len()` derivation permitted is
        // unrepresentable.
        let allocated = {
            let mut next = self.inner.next_issuance_ordinal.lock();
            let allocated = *next;
            *next += 1;
            allocated
        };
        Ok(IssuanceOrdinal::new(allocated))
    }

    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.service_rows_read_fault()?;
        // LWW winner for the given `service_id`, if any. At most one
        // row per service — keyed by `ServiceId` alone.
        let by_sb = self.inner.by_service_backends.lock();
        Ok(by_sb.get(service_id).cloned().into_iter().collect())
    }

    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.service_rows_read_fault()?;
        // Every LWW winner across all services — the keyless List leg
        // (C4 / D-TME-11). Deterministic iteration via the `BTreeMap`
        // ordering on `ServiceId`, mirroring `alloc_status_rows`.
        let by_sb = self.inner.by_service_backends.lock();
        Ok(by_sb.values().cloned().collect())
    }

    async fn write_probe_result(&self, row: ProbeResultRow) -> Result<(), ObservationStoreError> {
        // Honour the same injected-write-failure FIFO that `write`
        // honours — probe-result writes are observation writes; the
        // injection surface must be uniform across all observation
        // write paths.
        let injected = self.inner.pending_write_failures.lock().pop_front();
        if let Some(injected) = injected {
            return Err(injected);
        }
        // LWW merge — see `PeerState::apply_probe_result` for the
        // strict-dominate rule.
        let accepted = self.inner.apply_probe_result(&row);
        // Probe results are a live event projection of the dedicated LWW
        // table. They are intentionally not appended to the generic `rows`
        // history and are not sent through the gossip delivery queue. The
        // event is published only after the local LWW merge accepts it.
        if accepted {
            let _ = self.inner.fan_out.send(ObservationRow::ProbeResult(row));
        }
        Ok(())
    }

    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<ProbeResultRow>, ObservationStoreError> {
        Ok(self.inner.probe_results_for_alloc(alloc_id))
    }

    async fn workflow_terminal_rows(
        &self,
    ) -> Result<Vec<(CorrelationKey, WorkflowStatus)>, ObservationStoreError> {
        // `WorkflowTerminal` rows are accepted unconditionally and pushed
        // to the `rows` log (see `PeerState::apply`). A crash-resume can
        // re-write the same instance's terminal under the same stable
        // correlation key, so collapse to one entry per correlation
        // (last-write-wins on log order; the status is identical on
        // idempotent re-write). Collected into a `BTreeMap` for
        // deterministic iteration per `.claude/rules/development.md`
        // § "Ordered-collection choice".
        let mut by_correlation: BTreeMap<CorrelationKey, WorkflowStatus> = BTreeMap::new();
        {
            let rows = self.inner.rows.lock();
            for row in rows.iter() {
                if let ObservationRow::WorkflowTerminal { correlation, status } = row {
                    by_correlation.insert(correlation.clone(), status.clone());
                }
            }
        }
        Ok(by_correlation.into_iter().collect())
    }

    async fn workflow_signal(
        &self,
        key: &SignalKey,
    ) -> Result<Option<SignalValue>, ObservationStoreError> {
        // Point lookup against the `by_signal` index. Absence
        // (`Ok(None)`) is the normal "still blocked" condition the live
        // `ctx.wait_for_signal` path parks on — never an error.
        Ok(self.inner.by_signal.lock().get(key).cloned())
    }
}

// ---------------------------------------------------------------------------
// Cluster
// ---------------------------------------------------------------------------

/// A multi-peer cluster of [`SimObservationStore`]s wired together with
/// a gossip router. Construct via [`SimObservationStore::cluster_builder`].
///
/// Handing out peers is `Arc`-shared — every call to [`peer`] returns the
/// *same* peer for a given `NodeId`. Subscriptions and writes therefore
/// compose as expected.
///
/// [`peer`]: SimObservationCluster::peer
pub struct SimObservationCluster {
    peers: HashMap<NodeId, Arc<SimObservationStore>>,
    router: Arc<GossipRouter>,
}

impl SimObservationCluster {
    /// The peer with the given node id, shared with every other caller.
    /// Panics if `node_id` is not part of this cluster — construction
    /// time is where unknown peers must be caught.
    #[must_use]
    pub fn peer(&self, node_id: &NodeId) -> Arc<SimObservationStore> {
        self.peers
            .get(node_id)
            .cloned()
            .unwrap_or_else(|| panic!("peer {node_id} not part of this cluster"))
    }

    /// Every peer in this cluster, paired with its [`NodeId`]. Order is
    /// **not** guaranteed — callers that need deterministic iteration
    /// must sort by [`NodeId`] themselves. [`check_lww_convergence`] does
    /// so via `BTreeMap` to keep its output byte-comparable across runs.
    pub fn peers(&self) -> impl Iterator<Item = (&NodeId, &Arc<SimObservationStore>)> {
        self.peers.iter()
    }

    /// Advance simulated time by `duration`. Drains any gossip messages
    /// whose delay has elapsed, subject to the partition matrix.
    ///
    /// The router carries its own logical clock (`RouterState::now`);
    /// this call bumps that clock and then drains every message whose
    /// `deliver_at` is now `<= now`. No `tokio::time::sleep` happens
    /// here — the router's clock is explicit state, not wall time, and
    /// gossip delivery is a synchronous in-memory fan-out via the
    /// broadcast channel. This keeps the cluster fully deterministic
    /// under DST regardless of whether callers use a paused runtime.
    ///
    /// The `async` signature is kept for forward-compat with step 05-01
    /// when `SimClock` lands and `advance` coordinates with the shared
    /// logical clock.
    #[allow(clippy::unused_async)]
    pub async fn advance(&self, duration: Duration) {
        self.router.advance_clock(duration);
        self.router.drain_pending(&self.peers);
        // Yield once so any task awaiting a subscription stream is
        // polled after the fan-out has published winners. Without
        // this, a `next().await` started synchronously before the
        // advance could miss the freshly-published row on the first
        // wake. `yield_now` is wall-clock-free.
        tokio::task::yield_now().await;
    }

    /// Install a bidirectional partition between `a` and `b`. While the
    /// partition is in place, gossip neither delivers A→B nor B→A.
    /// Multiple overlapping partition calls are idempotent.
    ///
    /// `async` is preserved for forward-compat with step 05-01 when
    /// `SimClock` lands — partition and repair will coordinate with the
    /// harness's logical clock at that point.
    #[allow(clippy::unused_async)]
    pub async fn partition(&self, a: &NodeId, b: &NodeId) {
        self.assert_known(a);
        self.assert_known(b);
        self.router.partition(a.clone(), b.clone());
    }

    /// Remove a partition between `a` and `b`. Idempotent: repairing an
    /// unpartitioned pair is a no-op. See [`partition`] for the `async`
    /// rationale.
    ///
    /// [`partition`]: Self::partition
    #[allow(clippy::unused_async)]
    pub async fn repair(&self, a: &NodeId, b: &NodeId) {
        self.assert_known(a);
        self.assert_known(b);
        self.router.repair(a, b);
    }

    /// Withhold up to `messages` of the deliveries pending on the directed link `from -> to`,
    /// oldest first. Withheld deliveries are never delivered by `advance`. Fewer pending: all
    /// of them are withheld. (ADR-0395.)
    #[allow(clippy::unused_async)]
    pub async fn lose_pending(&self, from: &NodeId, to: &NodeId, messages: NonZeroU32) {
        self.assert_known(from);
        self.assert_known(to);
        self.router.lose_pending(from, to, messages.get() as usize);
    }

    /// Up to `window` of the deliveries pending on `from -> to` become deliverable in reverse
    /// enqueue order. (ADR-0395.)
    #[allow(clippy::unused_async)]
    pub async fn reorder_pending(&self, from: &NodeId, to: &NodeId, window: NonZeroU32) {
        self.assert_known(from);
        self.assert_known(to);
        self.router.reorder_pending(from, to, window.get() as usize);
    }

    /// While stalled, `node` applies no incoming and emits no outgoing delivery; traffic stays
    /// queued in order. Writes the node accepts locally are kept. (ADR-0395.)
    #[allow(clippy::unused_async)]
    pub async fn stall(&self, node: &NodeId) {
        self.assert_known(node);
        self.router.stall(node);
    }

    /// Undo [`stall`](Self::stall) for `node`. (ADR-0395.)
    #[allow(clippy::unused_async)]
    pub async fn unstall(&self, node: &NodeId) {
        self.assert_known(node);
        self.router.unstall(node);
    }

    /// Repair every partition, unstall every node, and re-offer every delivery loss withheld,
    /// in original order, with `deliver_at = now + gossip_delay`. (ADR-0395.)
    #[allow(clippy::unused_async)]
    pub async fn heal_all(&self) {
        self.router.heal_all();
    }

    /// Panic when `node_id` is not part of this cluster, as [`peer`](Self::peer) does.
    fn assert_known(&self, node_id: &NodeId) {
        assert!(self.peers.contains_key(node_id), "peer {node_id} not part of this cluster");
    }
}

// ---------------------------------------------------------------------------
// Convergence helper — shared between proptest and US-06 invariant
// ---------------------------------------------------------------------------

/// Snapshot of the LWW state of every peer in a cluster.
///
/// Keyed by [`NodeId`] under `BTreeMap` so that iteration order — and
/// therefore equality comparison — is deterministic across runs.
/// See [`SimObservationCluster`].
///
/// Produced by [`check_lww_convergence`]. Step 04-03's proptest compares
/// two reports across seeded runs for bit-identity; step 06-02 re-uses
/// the same helper inside the `SimObservationLwwConverges`
/// `assert_always!` invariant body. The assertion logic lives in one
/// place — this type — and never duplicated across the two call sites.
///
/// # Equality
///
/// `ConvergenceReport::eq` compares the full nested map structure. Two
/// reports are equal when and only when every peer holds the same set
/// of `(alloc_id → AllocStatusRow)` entries. The `AllocStatusRow` fields
/// are compared wholesale (no field-diff semantics — the §4 guardrail
/// applies to the report just as it applies to the stored rows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvergenceReport {
    peer_views: BTreeMap<NodeId, BTreeMap<AllocationId, AllocStatusRow>>,
}

impl ConvergenceReport {
    /// Construct an empty report — a cluster with no writes at all.
    /// Kept `pub(crate)` so tests in this crate can stub a report
    /// without going through the cluster path when they want to assert
    /// on the `is_converged` logic in isolation.
    pub(crate) const fn new() -> Self {
        Self { peer_views: BTreeMap::new() }
    }

    /// Borrow the per-peer views. The outer `BTreeMap` is keyed by
    /// [`NodeId`]; the inner `BTreeMap` is keyed by [`AllocationId`].
    /// Iteration order is deterministic on both axes.
    #[must_use]
    pub const fn peer_views(&self) -> &BTreeMap<NodeId, BTreeMap<AllocationId, AllocStatusRow>> {
        &self.peer_views
    }

    /// True when every peer that has observed an allocation holds the
    /// same `AllocStatusRow` for it as every other peer that has
    /// observed it.
    ///
    /// A peer that has never seen a given allocation is not a
    /// violation — the allocation's winning row may simply not have
    /// reached that peer yet (partition, gossip still draining).
    /// Convergence means *there is no disagreement among peers that
    /// have seen a row*, not *every peer has seen every row*.
    ///
    /// This definition matches the §5.1 scenario 3 AC: "every peer's
    /// final row set is bit-identical across two runs" is the stronger
    /// cross-run property, enforced by `ConvergenceReport::eq`.
    /// `is_converged` is the within-run property: for each `alloc_id`,
    /// every peer that has a row for it has the **same** row.
    #[must_use]
    pub fn is_converged(&self) -> bool {
        // Collect the union of alloc_ids seen across all peers; for
        // each, verify every peer that has an entry agrees on the row.
        let mut per_alloc: BTreeMap<&AllocationId, &AllocStatusRow> = BTreeMap::new();
        for view in self.peer_views.values() {
            for (alloc_id, row) in view {
                match per_alloc.get(alloc_id) {
                    None => {
                        per_alloc.insert(alloc_id, row);
                    }
                    Some(existing) if *existing == row => {
                        // Agreement so far — continue.
                    }
                    Some(_) => return false,
                }
            }
        }
        true
    }
}

/// Snapshot every peer's LWW state in `cluster` and return a
/// deterministic [`ConvergenceReport`].
///
/// The returned report is read-only: it captures the cluster state at
/// the moment of the call. Call after `cluster.advance(...)` has
/// drained the gossip window — otherwise the report reflects an
/// in-flight state, which is valid but usually not what a convergence
/// check wants to assert on.
///
/// # Used by
///
/// * The §5.1 scenario 3 proptest in
///   `tests/acceptance/sim_observation_lww_converges.rs` — two reports
///   across two seeded runs must be `==` (bit-identical).
/// * The `SimObservationLwwConverges` `assert_always!` invariant
///   evaluator added in step 06-02 — the invariant body checks
///   `check_lww_convergence(cluster).is_converged()` on every tick.
#[must_use]
pub fn check_lww_convergence(cluster: &SimObservationCluster) -> ConvergenceReport {
    let mut peer_views = BTreeMap::new();
    for (node_id, peer) in cluster.peers() {
        peer_views.insert(node_id.clone(), peer.alloc_status_snapshot());
    }
    ConvergenceReport { peer_views }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

/// Builder for [`SimObservationCluster`]. Every knob is explicit; there
/// is no hidden default for the gossip delay — forgetting it would
/// silently yield a non-deterministic test.
pub struct SimObservationClusterBuilder {
    peers: Vec<NodeId>,
    gossip_delay: Option<Duration>,
    partitions: Vec<(NodeId, NodeId)>,
}

impl SimObservationClusterBuilder {
    const fn new() -> Self {
        Self { peers: Vec::new(), gossip_delay: None, partitions: Vec::new() }
    }

    /// Declare the peers in this cluster. Panics at [`build`] if called
    /// with fewer than two peers — single-peer tests should use
    /// [`SimObservationStore::single_peer`] directly.
    ///
    /// [`build`]: Self::build
    #[must_use]
    pub fn peers<I>(mut self, peers: I) -> Self
    where
        I: IntoIterator<Item = NodeId>,
    {
        self.peers = peers.into_iter().collect();
        self
    }

    /// Fixed gossip propagation delay. Every inter-peer message waits
    /// this long in the router's FIFO before becoming eligible for
    /// delivery on the next `advance` pass.
    #[must_use]
    pub const fn gossip_delay(mut self, delay: Duration) -> Self {
        self.gossip_delay = Some(delay);
        self
    }

    /// Install a bidirectional partition between `a` and `b` at build
    /// time. Equivalent to calling
    /// [`SimObservationCluster::partition`] immediately after `build`.
    #[must_use]
    pub fn partition(mut self, a: NodeId, b: NodeId) -> Self {
        self.partitions.push((a, b));
        self
    }

    /// Finalise the cluster. Panics when required fields are missing or
    /// the peer set is degenerate — these are test-author bugs.
    #[must_use]
    pub fn build(self) -> SimObservationCluster {
        assert!(
            self.peers.len() >= 2,
            "SimObservationCluster requires at least 2 peers; use \
             SimObservationStore::single_peer for a lone peer"
        );
        let Some(gossip_delay) = self.gossip_delay else {
            panic!("cluster builder requires .gossip_delay(_)");
        };

        let router = Arc::new(GossipRouter::new(gossip_delay));
        router.set_peers(self.peers.clone());
        for (a, b) in self.partitions {
            router.partition(a, b);
        }

        let mut peers = HashMap::with_capacity(self.peers.len());
        for node_id in self.peers {
            let store = Arc::new(SimObservationStore {
                node_id: node_id.clone(),
                inner: PeerState::new(),
                router: Some(Arc::clone(&router)),
            });
            peers.insert(node_id, store);
        }

        SimObservationCluster { peers, router }
    }
}

// ---------------------------------------------------------------------------
// Gossip router — per-peer FIFO + partition matrix + logical clock
// ---------------------------------------------------------------------------

/// Router for inter-peer gossip. Owns a logical clock, a per-peer FIFO
/// of `(deliver_at, row)` entries, and a symmetric partition matrix.
/// All state lives behind a single mutex — the cluster is not trying to
/// be a performance-optimal gossip impl, it is trying to be correct and
/// deterministic under DST.
struct GossipRouter {
    state: Mutex<RouterState>,
    gossip_delay: Duration,
}

struct RouterState {
    /// Simulated "now" — advances monotonically via
    /// [`GossipRouter::advance_clock`].
    now: Duration,
    /// The full peer set, populated at cluster build time via
    /// [`GossipRouter::set_peers`]. Required so `enqueue_from` can fan
    /// a source's write out across per-recipient queues at enqueue
    /// time.
    known_peers: Vec<NodeId>,
    /// Pending deliveries keyed by `(source, recipient)`. Each queue
    /// is FIFO per source-recipient pair, matching gossip semantics:
    /// writes from one source arrive at each peer in the order they
    /// were made. Different source-recipient pairs are independent.
    ///
    /// Keyed this way so we can leave partition-blocked entries in
    /// place until the partition heals: a head-of-line entry that
    /// cannot be delivered to a specific recipient does not prevent
    /// later entries from different sources reaching a different
    /// recipient.
    ///
    /// `BTreeMap` rather than `HashMap` so `drain_pending` iterates
    /// pairs in a deterministic `(source, recipient)` order. A
    /// `HashMap` iteration order varies per-run via Rust's default
    /// `RandomState` hasher — under Phase 2 multi-writer scenarios,
    /// that randomness would change the order in which peers observe
    /// each row and therefore the LWW winner, breaking K3 bit-for-bit
    /// reproducibility at the router level.
    queues: BTreeMap<(NodeId, NodeId), VecDeque<Pending>>,
    /// Unordered pairs of partitioned nodes. Stored canonicalised so
    /// insertion and lookup are symmetric regardless of argument order.
    partitions: HashSet<PartitionPair>,
    /// Nodes that apply no incoming and emit no outgoing delivery until unstalled. Their
    /// traffic stays in its queue, in order.
    stalled: BTreeSet<NodeId>,
    /// Deliveries `lose_pending` took out of a link's queue, oldest first, until `heal_all`
    /// re-offers them.
    withheld: BTreeMap<(NodeId, NodeId), VecDeque<ObservationDelivery>>,
}

struct Pending {
    deliver_at: Duration,
    delivery: ObservationDelivery,
}

impl RouterState {
    /// Move up to `messages` of the oldest deliveries queued on `from -> to` into the withheld
    /// set, keeping their order.
    fn lose_pending(&mut self, from: &NodeId, to: &NodeId, messages: usize) {
        let key = (from.clone(), to.clone());
        let Some(queue) = self.queues.get_mut(&key) else { return };
        let taken = messages.min(queue.len());
        let lost: Vec<ObservationDelivery> =
            queue.drain(..taken).map(|pending| pending.delivery).collect();
        if !lost.is_empty() {
            self.withheld.entry(key).or_default().extend(lost);
        }
    }

    /// Reverse the order of the oldest `window` deliveries queued on `from -> to`. The
    /// delivery times stay in place, so the queue stays ordered by `deliver_at`.
    fn reorder_pending(&mut self, from: &NodeId, to: &NodeId, window: usize) {
        let Some(queue) = self.queues.get_mut(&(from.clone(), to.clone())) else { return };
        let reversed: Vec<ObservationDelivery> =
            queue.iter().take(window).rev().map(|pending| pending.delivery.clone()).collect();
        for (pending, delivery) in queue.iter_mut().zip(reversed) {
            pending.delivery = delivery;
        }
    }

    /// Repair every partition, unstall every node and re-offer every withheld delivery behind
    /// the traffic already queued on its link, in its original order.
    fn heal_all(&mut self, gossip_delay: Duration) {
        let deliver_at = self.now.saturating_add(gossip_delay);
        self.partitions.clear();
        self.stalled.clear();
        for (link, deliveries) in std::mem::take(&mut self.withheld) {
            let queue = self.queues.entry(link).or_default();
            queue.extend(deliveries.into_iter().map(|delivery| Pending { deliver_at, delivery }));
        }
    }
}

/// Unordered pair of `NodeId`s. Two `PartitionPair`s are equal iff they
/// contain the same two ids, regardless of which argument was `a` and
/// which was `b` at construction time.
#[derive(Clone, PartialEq, Eq, Hash)]
struct PartitionPair(NodeId, NodeId);

impl PartitionPair {
    fn new(a: NodeId, b: NodeId) -> Self {
        // Canonicalise by `Display` string ordering so that
        // `PartitionPair::new(a, b) == PartitionPair::new(b, a)`.
        if a.to_string() <= b.to_string() { Self(a, b) } else { Self(b, a) }
    }
}

impl GossipRouter {
    fn new(gossip_delay: Duration) -> Self {
        Self {
            state: Mutex::new(RouterState {
                now: Duration::from_secs(0),
                known_peers: Vec::new(),
                queues: BTreeMap::new(),
                partitions: HashSet::new(),
                stalled: BTreeSet::new(),
                withheld: BTreeMap::new(),
            }),
            gossip_delay,
        }
    }

    /// Register the full peer set. Called once by
    /// [`SimObservationClusterBuilder::build`] after all peers have
    /// been instantiated — the router needs the full list to fan out
    /// writes across per-recipient queues at enqueue time.
    fn set_peers(&self, peers: Vec<NodeId>) {
        self.state.lock().known_peers = peers;
    }

    fn advance_clock(&self, duration: Duration) {
        let mut s = self.state.lock();
        s.now = s.now.saturating_add(duration);
    }

    fn partition(&self, a: NodeId, b: NodeId) {
        self.state.lock().partitions.insert(PartitionPair::new(a, b));
    }

    fn repair(&self, a: &NodeId, b: &NodeId) {
        // `HashSet::remove` returns `bool` — we don't care, repair is
        // idempotent and a no-op on an unpartitioned pair is correct
        // behaviour (not a panic).
        self.state.lock().partitions.remove(&PartitionPair::new(a.clone(), b.clone()));
    }

    fn lose_pending(&self, from: &NodeId, to: &NodeId, messages: usize) {
        self.state.lock().lose_pending(from, to, messages);
    }

    fn reorder_pending(&self, from: &NodeId, to: &NodeId, window: usize) {
        self.state.lock().reorder_pending(from, to, window);
    }

    fn stall(&self, node: &NodeId) {
        self.state.lock().stalled.insert(node.clone());
    }

    fn unstall(&self, node: &NodeId) {
        self.state.lock().stalled.remove(node);
    }

    fn heal_all(&self) {
        self.state.lock().heal_all(self.gossip_delay);
    }

    /// Enqueue a row emitted by `source` for delivery to every other
    /// known peer. Fans out at enqueue time: one pending entry per
    /// `(source, recipient)` queue. This shape lets `drain_pending`
    /// leave partition-blocked entries in their own queue without
    /// head-of-line-blocking deliveries to other recipients.
    fn enqueue_from(&self, source: &NodeId, delivery: &ObservationDelivery) {
        let mut s = self.state.lock();
        let deliver_at = s.now.saturating_add(self.gossip_delay);
        // Take a snapshot of known peers under the lock; cloning the
        // `Vec<NodeId>` is cheap and lets us drop the lock before the
        // `entry()` calls below would otherwise hold it twice.
        let recipients: Vec<NodeId> =
            s.known_peers.iter().filter(|p| *p != source).cloned().collect();
        for recipient in recipients {
            let pending = Pending { deliver_at, delivery: delivery.clone() };
            s.queues.entry((source.clone(), recipient)).or_default().push_back(pending);
        }
    }

    /// Drain any pending gossip whose `deliver_at` has been reached by
    /// the router's logical clock, subject to the partition matrix.
    ///
    /// Partition-blocked entries are LEFT in their queue — they do
    /// not block other queues, and they become deliverable once the
    /// partition is repaired. This is what makes the §5.3 "partition
    /// heals, B and C see A's row" scenario work without re-enqueueing
    /// at repair time.
    fn drain_pending(&self, peers: &HashMap<NodeId, Arc<SimObservationStore>>) {
        // We drain under a lock, but must not call `peer.apply` under
        // the router lock — `apply` takes the peer's own mutex and
        // could deadlock against a concurrent subscribe. So we copy
        // out the eligible deliveries first, drop the lock, then apply.
        let mut s = self.state.lock();
        let now = s.now;
        let partitions = s.partitions.clone();
        let stalled = s.stalled.clone();
        let mut eligible: Vec<(NodeId, ObservationDelivery)> = Vec::new();

        for ((source, recipient), queue) in &mut s.queues {
            // Skip the whole queue if the partition is in place —
            // entries stay in place for delivery after repair.
            if partitions.contains(&PartitionPair::new(source.clone(), recipient.clone())) {
                continue;
            }
            // A stalled node neither emits nor applies: its traffic waits in order.
            if stalled.contains(source) || stalled.contains(recipient) {
                continue;
            }
            while let Some(front) = queue.front() {
                if front.deliver_at <= now {
                    let Some(pending) = queue.pop_front() else { break };
                    eligible.push((recipient.clone(), pending.delivery));
                } else {
                    break;
                }
            }
        }
        drop(s);

        // Apply each eligible delivery to its recipient.
        for (recipient_id, delivery) in eligible {
            if let Some(recipient) = peers.get(&recipient_id) {
                recipient.inner.apply_delivery(delivery);
            }
        }
    }
}
