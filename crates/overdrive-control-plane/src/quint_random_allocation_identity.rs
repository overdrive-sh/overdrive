//! Quint conformance driver — `random_allocation_identity`, conformance main `raid_conf_main`;
//! feature delta § 3.7 "Quint conformance: the driving ports, fault seams and projection" and § 7
//! "Formal protocol model".
//!
//! Replays `specs/quint/random-allocation-identity/random_allocation_identity.qnt` (referenced in
//! place) against the production composition of the allocation-identity owner: the operator
//! handlers (`submit_workload`, `delete_workload`), the `WorkloadLifecycle` reconciler driven
//! through the runtime's convergence tick (the runtime draws the `TickNonce` from the injected
//! `SimEntropy`; the driver never supplies one), the real action shim, `IdentityMgr`, the exit
//! observer and boot reclamation, over `SimDriver`, `SimObservationStore` (behind the delegating
//! `HoldObs` double) and the shared guest-network owner double. The driver writes no row, intent,
//! View entry or sim state the production path writes itself.
//!
//! # The execution model
//!
//! One atomic step of the owner is one `Evaluate` of the `workload-lifecycle` target: hydrate,
//! `reconcile`, `persist_view` (fsync), then dispatch. Every issuing `Evaluate` leaves its
//! dispatch **parked after the `Pending` row write and before identity issuance** (the
//! `LaunchPending` park of `quint_restart_generation.rs`: `HoldObs` parks `next_issuance_ordinal`).
//! `Launch` releases that park; `c3` crashes at it; `c2` crashes at the earlier one-shot hold on the
//! first point read `alloc_status_row`, which follows `persist_view` and precedes the `Pending`
//! write. A crash drops the process's runtime (its tasks, the parked dispatch included, die with
//! it); the stores, the View and the clock survive, and only `Boot` is enabled until it runs.
//!
//! | Action | Owner call or environment stimulus |
//! |---|---|
//! | `init` | a fresh node and a `serve`-shaped composition over it, boot reclamation, then `submit_workload` of a Service (head `Declared`, floor 0) |
//! | `Evaluate(crash)` | `run_convergence_tick_with_guest_network_provisioner_for_test` for `workload-lifecycle` / `workload/<id>` (the `run_convergence_tick` body with the guest-network driven port substituted, as the precedent does), spawned on the process's runtime and run to the park. Under a `Deleting` head with every row terminal the tick runs one teardown stage, dispatched and awaited inside the tick: `ReleaseServiceFrontend`, then `ReleaseServiceVip`, then `CompleteWorkloadDeletion` (head `Deleted`, floor raised). That is the spec's `stages` counter (`TEARDOWN = 2`): three Evaluations, no settle loop and no separate completion step. Before the first `Evaluate` under `Deleting` the driver asserts the fixture the counter abstracts (below) |
//! | (`Evaluate` guard) | enabled only when no row is `Pending` and the process is not down: the target is held from admit through dispatch completion, so the driver never ticks the target while its launch is parked, nor between `DeleteBegin` and the resolving `Launch`. An `Evaluate` the spec could not enable fails the step by name |
//! | `Boot` | a new runtime over the same `ViewStore`, `ObservationStore`, intent store and `SimEntropy`, then `vm_reclamation_boot::converge(&AppState)` (`close_lost_launches` ends every `Pending` row) |
//! | `Launch(ord, ok)` | release the parked dispatch with `SimDriver::script_next_start_rejection` armed when `ok` is false; the shim's arm writes the Running or Failed row |
//! | `Exit(ord)` | `SimDriver::inject_exit_after(.., ExitKind::Crashed)`; the production exit observer writes the terminal row |
//! | `DeleteBegin` | `handlers::delete_workload` |
//! | `Redeclare` | `handlers::submit_workload` of the same id |
//! | `Idle` | the model's stutter step: no production event exists. The handler reads the owner's pinned accessors and fails if any observable moved since the previous step |
//!
//! # Assumption: the model's issue predicate equals production's (feature delta § 3.7)
//!
//! Before every `Evaluate` taken with the head `Declared` the driver asserts the fixture
//! conditions: a Service-kind workload, no operator stop, the restart budget not exhausted, guest
//! capacity available. The `SimClock` advances by `PAST_BACKOFF` before every tick (past every
//! backoff), and `Exit` is injected as a crash exit, which does not suppress restart. A condition
//! that does not hold fails the step, rather than letting the comparison diverge for an unrelated
//! reason.
//!
//! # Projection (feature delta § 3.7)
//!
//! | Model variable | Production accessor |
//! |---|---|
//! | `rows` (ordinal, state) | `ObservationStore::alloc_status_rows()` filtered to the workload: `AllocStatusRow.ordinal`, `.state` |
//! | `phase` | `handlers::read_head`: `HeadRead.head.phase` |
//! | `floor` | `handlers::read_head`: `HeadRead.head.alloc_floor`, read as its base-10 `Display` |
//! | `viewCount` | `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")` on the `ViewStore` the runtime was built over: the number of `restart_counts` keys |
//!
//! The model's `Failed` and `Terminated` are one class here (`Ended`): both are `terminal`, which is
//! the only property any invariant reads, and production labels the same end differently from the
//! model (a crash exit is a `Failed` row where the model's `Exit` writes `Terminated`; a row `Boot`
//! closes is `Terminated` / abandoned where the model writes `Failed`).
//!
//! Model-only (never projected): the id and nonce tokens, `pool`, `kept`, `down`, the ghosts and
//! `conf_step`. `UniqueIds` is asserted separately on the observed values: every allocation id the
//! run observes (the rows' ids and the View's `restart_counts` keys) is first seen once, a row's id
//! is first seen in the step that first issues it, one step issues at most one id, an id's ordinal
//! never changes, and an ended row never reverts.
//!
//! # Assumption: the fixture's teardown has exactly `TEARDOWN = 2` stages (README execution model)
//!
//! Before the first `Evaluate` under `Deleting` the driver asserts, through the owner's read
//! surfaces, the preconditions that make the spec's `stages` counter equal to production's: the
//! frontend address `F` is held (`FrontendAddrView::frontend_of`) and the VIP is assigned
//! (`ServiceVipView::assigned_vip`, keyed by the declared spec's digest read from the revision the
//! head names); no `service_backends` row holds a backend (`ObservationStore::all_service_backends_rows`);
//! nothing is programmed (`ProgrammedServiceView::programmed_fingerprint` of the listener's
//! frontend); the declared spec has no volume. The stage count itself is checked by the per-step
//! `phase` comparison.
//!
//! Lane: `integration-tests` (it spawns the `quint` CLI through quint-connect).

#![allow(
    clippy::expect_used,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::large_futures,
    reason = "a conformance driver asserts its own preconditions; CONTRACT_SHAPE lines are machine-read"
)]
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    clippy::unnecessary_wraps,
    clippy::unused_self,
    clippy::significant_drop_tightening,
    clippy::type_complexity,
    reason = "test support and conformance drivers: handler signatures follow the action map"
)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::HeaderMap;
use itf::Value;
use overdrive_core::aggregate::lineage::{
    WorkloadRevision, WorkloadRevisionBody, WorkloadRevisionEnvelope,
};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, LifecyclePhase, ResourcesInput, VmInput, WorkloadDriver,
    WorkloadIntent, WorkloadKind,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::dataplane::service_frontend::ServiceFrontend;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{
    AllocationId, ContentHash, CorrelationKey, IssuanceOrdinal, MeshServiceName, NodeId, ServiceId,
    WorkloadId,
};
use overdrive_core::observation::ProbeResultRow;
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::ca::Ca;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{Driver, DriverType, ExitKind};
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription, NodeHealthRow,
    ObservationStore, ObservationStoreError, ObservationWrite, ServiceBackendRow, TransitionSource,
    WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::workflow::{SignalKey, SignalValue, WorkflowStatus};
use overdrive_dataplane::allocators::{PersistentServiceVipAllocator, VipRange};
use overdrive_reconcilers::{AnyState, RESTART_BACKOFF_CEILING, WorkloadLifecycleView};
use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use parking_lot::Mutex;
use quint_connect::{Config, Driver as QuintDriver, State, Step, quint_run, quint_test, switch};
use serde::Deserialize;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::api::{DeleteWorkloadQuery, SubmitWorkloadRequest};
use crate::dns_responder::boot_rebuild::rebuild_frontend_addrs_from_intent;
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::guest_network::{GuestAddressPool, SharedGuestNetworkOwner as _};
use crate::handlers::{delete_workload, read_head, submit_workload};
use crate::listener_facts::ListenerFactStore;
use crate::reconciler_runtime::{
    ConvergenceError, ReconcilerRuntime, hydrate_desired_for_test,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use crate::shared_network_test_ports::{
    TestSharedOwner, guest_pool, mtls_worker, shared_guest_network_owner,
};
use crate::view_store::ViewStore;
use crate::view_store::ViewStoreExt as _;
use crate::view_store::redb::RedbViewStore;
use crate::vm_reclamation_boot::{ConvergeError, converge};
use crate::{AppState, HydrationReadPorts};

placement!(host_pure);

/// The conformance main and the module that declares the variables.
const MAIN: &str = "raid_conf_main";
const MODULE: &str = "random_allocation_identity";
/// The one workload of the model.
const WORKLOAD: &str = "raid-w";
/// The Phase 1 node id: the reconciler places every allocation on `local`, and boot reclamation
/// closes the `Pending` rows of `AppState`'s own node, so the composition must agree with it.
const NODE: &str = "local";
/// The `SimClock` step before each tick: past every restart backoff window.
const PAST_BACKOFF: Duration = Duration::from_secs(3_600);
/// How long a step may take to settle (real time; owners read `SimClock`).
const SETTLE_BOUND: Duration = Duration::from_secs(10);
/// The seed of the entropy the runtime draws its `TickNonce`s from. The certificate authority has
/// its own, so a nonce draw never depends on how many keys the CA generated.
const NONCE_SEED: u64 = 0x7a1d;
const CA_SEED: u64 = 0x2d1;

/// Why a driver step cannot proceed. Every message names the step it diverges at.
#[derive(Debug, thiserror::Error)]
enum RaidError {
    #[error("random-allocation-identity divergence at step {step} {action}: {why}")]
    Step { step: u64, action: &'static str, why: String },
    #[error("random-allocation-identity divergence at step {step} projection: {why}")]
    Projection { step: u64, why: String },
    #[error("random-allocation-identity state divergence: {why} (step {step})")]
    Divergence { step: u64, why: String },
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
}

/// The step-less failure of a handler body; `RaidCore::at` adds the step and the action.
#[derive(Debug)]
struct Why(String);

impl<T: std::fmt::Display> From<T> for Why {
    fn from(value: T) -> Self {
        Self(value.to_string())
    }
}

fn why(text: impl Into<String>) -> Why {
    Why(text.into())
}

fn workload_id() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

fn target() -> TargetResource {
    TargetResource::new(&format!("workload/{WORKLOAD}")).expect("a valid target")
}

fn reconciler_name() -> ReconcilerName {
    ReconcilerName::new("workload-lifecycle").expect("a valid reconciler name")
}

fn node_id() -> NodeId {
    NodeId::new(NODE).expect("a valid node id")
}

// ----- driven-port doubles ---------------------------------------------------------

/// A hold on the next call: `entered` rises when a call parks, `released` lets it go.
struct Hold {
    entered: watch::Sender<bool>,
    released: watch::Sender<bool>,
}

impl Hold {
    fn has_entered(&self) -> bool {
        *self.entered.borrow()
    }

    fn release(&self) {
        self.released.send_replace(true);
    }
}

/// Delegating `ObservationStore` over `SimObservationStore` with two scripted one-shot holds at the
/// driven port: on the next point read `alloc_status_row`, the first observation call of the
/// shim's launch arm (after `persist_view`, before the `Pending` write: the `c2` crash point), and
/// on the next `next_issuance_ordinal`, the first observation call of identity issuance (after the
/// `Pending` write, before `driver.start`: the launch park and the `c3` crash point).
struct HoldObs {
    inner: Arc<SimObservationStore>,
    hold: Mutex<Option<Arc<Hold>>>,
    issue_hold: Mutex<Option<Arc<Hold>>>,
}

impl HoldObs {
    fn over(inner: Arc<SimObservationStore>) -> Arc<Self> {
        Arc::new(Self { inner, hold: Mutex::new(None), issue_hold: Mutex::new(None) })
    }

    fn new_hold() -> Arc<Hold> {
        let (entered, _) = watch::channel(false);
        let (released, _) = watch::channel(false);
        Arc::new(Hold { entered, released })
    }

    /// Arms the hold before the `Pending` write (the point read of the launch's prior row).
    fn arm(&self) -> Arc<Hold> {
        let hold = Self::new_hold();
        *self.hold.lock() = Some(Arc::clone(&hold));
        hold
    }

    /// Arms the hold after the `Pending` write, before identity issuance.
    fn arm_issue(&self) -> Arc<Hold> {
        let hold = Self::new_hold();
        *self.issue_hold.lock() = Some(Arc::clone(&hold));
        hold
    }

    /// Clears both holds: an evaluation that issued nothing never consumed its arming.
    fn disarm(&self) {
        *self.hold.lock() = None;
        *self.issue_hold.lock() = None;
    }
}

#[async_trait]
impl ObservationStore for HoldObs {
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: overdrive_core::ca::issue_failure::SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        self.inner.write(row).await
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }

    async fn workload_terminations(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        Vec<overdrive_core::termination_history::TerminationRecord>,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_terminations(workload_id, incarnation).await
    }

    async fn workload_placement_refusals(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        overdrive_core::termination_history::PlacementRefusalHistory,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_placement_refusals(workload_id, incarnation).await
    }

    async fn record_placement_refusal(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
        node_id: &overdrive_core::id::NodeId,
        cause: overdrive_core::termination_history::PlacementRefusalCause,
        refused_at: overdrive_core::UnixInstant,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner
            .record_placement_refusal(workload_id, incarnation, node_id, cause, refused_at)
            .await
    }

    async fn retire_workload_history(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        below: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner.retire_workload_history(workload_id, below).await
    }

    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
    }

    async fn alloc_status_rows(&self) -> Result<Vec<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_rows().await
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        let hold = self.hold.lock().take();
        if let Some(hold) = hold {
            hold.entered.send_replace(true);
            let mut released = hold.released.subscribe();
            if released.wait_for(|released| *released).await.is_err() {
                // the hold was dropped without a release: the read proceeds
            }
        }
        self.inner.alloc_status_row(alloc_id).await
    }

    async fn node_health_rows(&self) -> Result<Vec<NodeHealthRow>, ObservationStoreError> {
        self.inner.node_health_rows().await
    }

    async fn issued_certificate_rows(
        &self,
    ) -> Result<Vec<IssuedCertificateRow>, ObservationStoreError> {
        self.inner.issued_certificate_rows().await
    }

    async fn next_issuance_ordinal(&self) -> Result<IssuanceOrdinal, ObservationStoreError> {
        let hold = self.issue_hold.lock().take();
        if let Some(hold) = hold {
            hold.entered.send_replace(true);
            let mut released = hold.released.subscribe();
            if released.wait_for(|released| *released).await.is_err() {
                // the hold was dropped without a release: the call proceeds
            }
        }
        self.inner.next_issuance_ordinal().await
    }

    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }

    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.all_service_backends_rows().await
    }

    async fn write_probe_result(&self, row: ProbeResultRow) -> Result<(), ObservationStoreError> {
        self.inner.write_probe_result(row).await
    }

    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }

    async fn workflow_terminal_rows(
        &self,
    ) -> Result<Vec<(CorrelationKey, WorkflowStatus)>, ObservationStoreError> {
        self.inner.workflow_terminal_rows().await
    }

    async fn workflow_signal(
        &self,
        key: &SignalKey,
    ) -> Result<Option<SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }
}

// ----- the node and its serve process -----------------------------------------------

/// What outlives a `serve` process: the node's stores, the `ViewStore` the runtime is built over,
/// the clock and the entropy the runtime draws nonces from.
struct Node {
    tmp: TempDir,
    clock: Arc<SimClock>,
    obs: Arc<HoldObs>,
    ca: Arc<SimCa>,
    view_store: Arc<RedbViewStore>,
    /// The runtime's entropy: the same instance across every boot, so a re-issue after a crash
    /// draws a nonce the first process never drew.
    entropy: Arc<SimEntropy>,
}

impl Node {
    fn new() -> Self {
        let tmp = TempDir::new().expect("tmpdir");
        let view_store = Arc::new(RedbViewStore::open(tmp.path()).expect("open the view store"));
        Self {
            tmp,
            clock: Arc::new(SimClock::new()),
            obs: HoldObs::over(Arc::new(SimObservationStore::single_peer(node_id()))),
            ca: Arc::new(SimCa::new(Arc::new(SimEntropy::new(CA_SEED)))),
            view_store,
            entropy: Arc::new(SimEntropy::new(NONCE_SEED)),
        }
    }
}

/// One convergence tick held (or run) on a `serve` process's runtime.
type Tick = JoinHandle<std::result::Result<(), ConvergenceError>>;

/// The dispatch an issuing `Evaluate` left parked after its `Pending` row write.
struct Parked {
    tick: Tick,
    hold: Arc<Hold>,
    /// The ordinal of the `Pending` row the evaluation wrote.
    ordinal: i64,
}

/// One `serve` process: its runtime (its tasks die with it) and composition.
struct Serve {
    /// The process's executor. `None` once the process crashed: every task of the process died
    /// with it. The composition stays readable for the projection.
    rt: Option<Runtime>,
    state: AppState,
    owner: Arc<TestSharedOwner>,
    pool: Arc<GuestAddressPool>,
    sim: Arc<SimDriver>,
    parked: Option<Parked>,
    tick_n: u64,
    _wiring: GuestNetworkExecWiring,
    _exit_observer: JoinHandle<()>,
}

fn boot_serve(node: &Node) -> Serve {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current-thread runtime");
    let root = node.tmp.path().to_path_buf();
    let clock = Arc::clone(&node.clock);
    let (state, owner, pool, sim, wiring) = rt.block_on(async {
        let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let owner = shared_guest_network_owner();
        owner.converge_shared().await.expect("the test owner's converge_shared passes");
        assert!(wiring.supervisor().open_after_boot(), "the composition's EXEC gate opens");
        let worker = mtls_worker();
        worker.start_shared_owner().await.expect("the test mTLS owner's start_shared_owner passes");
        // The runtime draws its `TickNonce` from the node's entropy (feature-delta § 3.2).
        let mut runtime = ReconcilerRuntime::new(
            &root,
            Arc::clone(&node.view_store) as Arc<dyn ViewStore>,
            Arc::clone(&node.entropy) as Arc<dyn Entropy>,
        )
        .expect("the reconciler runtime over the node's view store");
        runtime.register(crate::workload_lifecycle()).await.expect("register workload-lifecycle");
        let store_path = root.join("intent.redb");
        let store = Arc::new(LocalIntentStore::open(&store_path).expect("the intent store opens"));
        // The boot rebuilds `serve` runs over the durable intent store, in production's order:
        // the allocator's `bulk_load`, then the listener-fact projection that joins its VIPs.
        let intent_store = Arc::clone(&store) as Arc<dyn IntentStore>;
        let allocator = Arc::new(tokio::sync::Mutex::new(
            PersistentServiceVipAllocator::bulk_load(
                VipRange::default(),
                Arc::clone(&intent_store),
            )
            .await
            .expect("the allocator's bulk_load over the node's intent store"),
        ));
        let listener_facts = Arc::new(tokio::sync::Mutex::new(
            ListenerFactStore::rebuild_from_intent(&intent_store, &store_path, &allocator)
                .await
                .expect("the listener-fact rebuild over the node's intent store"),
        ));
        let sim =
            Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock) as Arc<dyn Clock>));
        let pool = guest_pool();
        let state = AppState::new(
            store,
            store_path,
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::new(runtime),
            Arc::clone(&sim) as Arc<dyn Driver>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::new(SimDataplane::new()),
            Arc::clone(&node.ca) as Arc<dyn Ca>,
            Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
            node_id(),
            allocator,
            listener_facts,
            Ipv4Addr::LOCALHOST,
            worker,
            Arc::clone(&owner) as Arc<dyn crate::guest_network::SharedGuestNetworkOwner>,
            wiring.gate(),
            Arc::clone(&pool),
            false,
        );
        // The frontend-address rebuild `serve` runs after the state is assembled.
        rebuild_frontend_addrs_from_intent(
            &state.store,
            &state.intent_redb_path,
            &state.frontend_addr_allocator,
        )
        .await
        .expect("the frontend-address rebuild over the node's intent store");
        (state, owner, pool, sim, wiring)
    });
    // The production exit observer writes each process exit's terminal row.
    let exit_observer = {
        let _entered = rt.enter();
        crate::worker::exit_observer::spawn(
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::clone(&sim) as Arc<dyn Driver>,
            Arc::clone(&state.lifecycle_events),
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
    };
    Serve {
        rt: Some(rt),
        state,
        owner,
        pool,
        sim,
        parked: None,
        tick_n: 0,
        _wiring: wiring,
        _exit_observer: exit_observer,
    }
}

// ----- the driver --------------------------------------------------------------------

/// The crash point of an `Evaluate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Crash {
    /// The evaluation runs to its launch park (or issues nothing).
    None,
    /// After `persist_view`, before the first row.
    C2,
    /// After the first row, before any launch outcome.
    C3,
}

impl Crash {
    fn parse(text: &str) -> std::result::Result<Self, Why> {
        match text {
            "none" => Ok(Self::None),
            "c2" => Ok(Self::C2),
            "c3" => Ok(Self::C3),
            other => Err(why(format!("the spec names no crash point `{other}`"))),
        }
    }
}

/// The class of a held row the model separates: `Failed` and `Terminated` are both `terminal`.
const PENDING: &str = "Pending";
const RUNNING: &str = "Running";
const ENDED: &str = "Ended";

/// Every observable the run has seen, for the id assertions (`UniqueIds` on observed values).
#[derive(Debug, Default)]
struct Seen {
    /// Every allocation id a held row ever carried, with its ordinal and whether it ended.
    rows: BTreeMap<AllocationId, (i64, bool)>,
    /// Every key the persisted View's `restart_counts` ever held.
    keys: BTreeSet<AllocationId>,
}

/// The driver's body.
struct RaidCore {
    /// The node: its stores, `ViewStore`, clock and entropy. Always present; `init` replaces it.
    node: Node,
    serve: Option<Serve>,
    /// Reads of the owner's accessors run here, so the projection works after a crash dropped the
    /// process's runtime.
    reader: Runtime,
    /// The process crashed and `Boot` has not yet run.
    down: bool,
    step_no: u64,
    seen: Seen,
    /// The compared state after the previous step (for `Idle`).
    last: Option<RaidState>,
    /// The teardown preconditions were asserted for the current deletion (reset by `DeleteBegin`).
    teardown_checked: bool,
}

impl RaidCore {
    fn new() -> Self {
        Self {
            node: Node::new(),
            serve: None,
            reader: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime"),
            down: false,
            step_no: 0,
            seen: Seen::default(),
            last: None,
            teardown_checked: false,
        }
    }

    /// Runs one handler body, then checks the id assertions over what the step made observable.
    fn at<T>(
        &mut self,
        action: &'static str,
        body: impl FnOnce(&mut Self) -> std::result::Result<T, Why>,
    ) -> std::result::Result<T, RaidError> {
        self.step_no += 1;
        let step = self.step_no;
        let out = body(self).map_err(|Why(why)| RaidError::Step { step, action, why })?;
        self.account().map_err(|Why(why)| RaidError::Step { step, action, why })?;
        Ok(out)
    }

    fn serve(&self) -> std::result::Result<&Serve, Why> {
        self.serve.as_ref().ok_or_else(|| why("no serve process: `init` has not run"))
    }

    fn serve_mut(&mut self) -> std::result::Result<&mut Serve, Why> {
        self.serve.as_mut().ok_or_else(|| why("no serve process: `init` has not run"))
    }

    /// The live process's runtime; an `Err` after a crash (only `Boot` is enabled then).
    fn rt(&self) -> std::result::Result<&Runtime, Why> {
        self.serve()?.rt.as_ref().ok_or_else(|| why("the process crashed: only `Boot` is enabled"))
    }

    fn pump(&self) -> std::result::Result<(), Why> {
        self.rt()?.block_on(async { tokio::time::sleep(Duration::from_millis(1)).await });
        Ok(())
    }

    /// Polls `cond` on the serve process's runtime until it holds.
    fn settle(
        &self,
        what: &str,
        mut cond: impl FnMut(&Self) -> bool,
    ) -> std::result::Result<(), Why> {
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        while !cond(self) {
            if std::time::Instant::now() > deadline {
                return Err(why(format!("did not settle within the bound: {what}")));
            }
            self.pump()?;
        }
        Ok(())
    }

    // ----- the owner's pinned accessors ------------------------------------------------

    /// `ObservationStore::alloc_status_rows()` filtered to the workload.
    fn rows(&self) -> std::result::Result<Vec<AllocStatusRow>, Why> {
        let serve = self.serve()?;
        let rows = self
            .reader
            .block_on(serve.state.obs.alloc_status_rows())
            .map_err(|error| why(format!("alloc_status_rows: {error}")))?;
        let workload = workload_id();
        Ok(rows.into_iter().filter(|row| row.workload_id == workload).collect())
    }

    /// `handlers::read_head`: the head's phase and its floor read as base-10 text.
    fn head(&self) -> std::result::Result<(&'static str, i64), Why> {
        let serve = self.serve()?;
        let head = self
            .reader
            .block_on(read_head(&serve.state, &workload_id()))
            .map_err(|error| why(format!("read_head: {error}")))?
            .ok_or_else(|| why("the workload has no head"))?
            .head;
        let phase = match head.phase {
            LifecyclePhase::Declared => "Declared",
            LifecyclePhase::Deleting => "Deleting",
            LifecyclePhase::Deleted { .. } => "Deleted",
        };
        let floor = head
            .alloc_floor
            .to_string()
            .parse::<i64>()
            .map_err(|error| why(format!("the head's floor is not base-10: {error}")))?;
        Ok((phase, floor))
    }

    /// The persisted View's `restart_counts` (the target's entry; empty when none was persisted),
    /// through `ViewStoreExt::bulk_load` on the `ViewStore` the runtime was built over.
    fn view_counts(&self) -> std::result::Result<BTreeMap<AllocationId, u32>, Why> {
        let views = self
            .reader
            .block_on(self.node.view_store.bulk_load::<WorkloadLifecycleView>("workload-lifecycle"))
            .map_err(|error| why(format!("bulk_load: {error}")))?;
        Ok(views.get(&target()).map(|view| view.restart_counts.clone()).unwrap_or_default())
    }

    /// `(a job is declared, desired_to_stop, kind)` as `hydrate_desired` reads them.
    fn desired(&self) -> std::result::Result<(bool, bool, WorkloadKind), Why> {
        let serve = self.serve()?;
        let reconciler = serve
            .state
            .runtime
            .get(&reconciler_name())
            .ok_or_else(|| why("workload-lifecycle is not registered"))?;
        let desired = self
            .reader
            .block_on(hydrate_desired_for_test(reconciler, &target(), &serve.state))
            .map_err(|error| why(format!("hydrate_desired: {error}")))?;
        match desired {
            AnyState::WorkloadLifecycle(state) => {
                Ok((state.job.is_some(), state.desired_to_stop, state.workload_kind))
            }
            other => Err(why(format!("hydrate_desired returned {other:?}"))),
        }
    }

    /// The compared state, projected through the accessors above only.
    fn observe(&self) -> std::result::Result<RaidState, Why> {
        let (phase, floor) = self.head()?;
        let mut rows = BTreeMap::new();
        for row in self.rows()? {
            let ordinal = row
                .ordinal
                .to_string()
                .parse::<i64>()
                .map_err(|error| why(format!("a row's ordinal is not base-10: {error}")))?;
            let class = match row.state {
                AllocState::Pending => PENDING,
                AllocState::Running => RUNNING,
                AllocState::Failed | AllocState::Terminated => ENDED,
                other => {
                    return Err(why(format!(
                        "the row at ordinal {ordinal} is {other:?}, a state the model has no class for"
                    )));
                }
            };
            if rows.insert(ordinal, class.to_owned()).is_some() {
                return Err(why(format!("two held rows carry ordinal {ordinal}")));
            }
        }
        let view_count = i64::try_from(self.view_counts()?.len())
            .map_err(|_| why("the View's key count is out of range"))?;
        Ok(RaidState { phase: phase.to_owned(), floor, rows, view_count })
    }

    // ----- the id assertions (UniqueIds on observed values) ---------------------------------

    /// After every step: every id the run observes is first seen once, a row's id is first seen in
    /// the step that first issues it (its View key is new in the same step), one step issues at
    /// most one id, an id's ordinal never changes, ordinals are unique across held rows, and an
    /// ended row never reverts.
    fn account(&mut self) -> std::result::Result<(), Why> {
        let rows = self.rows()?;
        let keys: BTreeSet<AllocationId> = self.view_counts()?.into_keys().collect();
        let new_keys: BTreeSet<&AllocationId> = keys.difference(&self.seen.keys).collect();
        if new_keys.len() > 1 {
            return Err(why(format!("one step issued {} ids: {new_keys:?}", new_keys.len())));
        }
        let mut ordinals = BTreeSet::new();
        for row in &rows {
            let ordinal = row
                .ordinal
                .to_string()
                .parse::<i64>()
                .map_err(|error| why(format!("a row's ordinal is not base-10: {error}")))?;
            if !ordinals.insert(ordinal) {
                return Err(why(format!("two held rows share ordinal {ordinal}")));
            }
            let ended = matches!(row.state, AllocState::Failed | AllocState::Terminated);
            match self.seen.rows.get(&row.alloc_id) {
                None => {
                    if !new_keys.contains(&row.alloc_id) {
                        return Err(why(format!(
                            "the row of {} first appeared in a step that did not issue it: the id was issued before (reuse)",
                            row.alloc_id
                        )));
                    }
                }
                Some((seen_ordinal, _)) if *seen_ordinal != ordinal => {
                    return Err(why(format!(
                        "the ordinal of {} changed from {seen_ordinal} to {ordinal}",
                        row.alloc_id
                    )));
                }
                Some((_, true)) if !ended => {
                    return Err(why(format!("the ended row of {} reverted", row.alloc_id)));
                }
                Some(_) => {}
            }
            self.seen.rows.insert(row.alloc_id.clone(), (ordinal, ended));
        }
        if let Some(gone) = self.seen.keys.difference(&keys).next() {
            return Err(why(format!("the View lost the key of {gone} (the run removes none)")));
        }
        self.seen.keys = keys;
        self.last = Some(self.observe()?);
        Ok(())
    }

    // ----- ticks ------------------------------------------------------------------

    fn spawn_tick(&mut self) -> std::result::Result<Tick, Why> {
        let clock = Arc::clone(&self.node.clock);
        clock.tick(PAST_BACKOFF);
        let serve = self.serve_mut()?;
        serve.tick_n += 1;
        let tick_n = serve.tick_n;
        let state = serve.state.clone();
        let owner = Arc::clone(&serve.owner);
        let rt =
            serve.rt.as_ref().ok_or_else(|| why("the process crashed: only `Boot` is enabled"))?;
        Ok(rt.spawn(async move {
            let now = clock.now();
            Box::pin(run_convergence_tick_with_guest_network_provisioner_for_test(
                &state,
                &reconciler_name(),
                &target(),
                now,
                tick_n,
                now + Duration::from_secs(1),
                owner.as_ref(),
            ))
            .await
        }))
    }

    /// Reaps a finished tick: its `Err` is a divergence.
    fn reap(&self, tick: Tick, what: &str) -> std::result::Result<(), Why> {
        self.rt()?
            .block_on(tick)
            .map_err(|error| why(format!("the {what} tick panicked: {error}")))?
            .map_err(|error| why(format!("the {what} tick returned `{error}`")))
    }

    // ----- actions ------------------------------------------------------------------

    fn init(&mut self) -> std::result::Result<(), Why> {
        self.serve = None;
        self.node = Node::new();
        self.down = false;
        self.seen = Seen::default();
        self.last = None;
        self.teardown_checked = false;
        self.boot()?;
        self.declare()
    }

    /// A new `serve` process over the node, boot reclamation run.
    fn boot(&mut self) -> std::result::Result<(), Why> {
        self.serve = Some(boot_serve(&self.node));
        self.down = false;
        let serve = self.serve()?;
        self.rt()?
            .block_on(converge(&serve.state))
            .map_err(|error: ConvergeError| why(format!("boot reclamation: {error}")))
    }

    /// `Declare`d Service of the model: submitted through the operator handler.
    fn declare(&mut self) -> std::result::Result<(), Why> {
        let spec = SubmitSpecInput::Service(ServiceSpecInput {
            id: WORKLOAD.to_owned(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(134_217_728),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/sbin/init".to_owned(),
                args: vec![],
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: vec![],
            readiness_probes: vec![],
            liveness_probes: vec![],
        });
        let serve = self.serve()?;
        let response = self
            .rt()?
            .block_on(submit_workload(
                AxumState(serve.state.clone()),
                HeaderMap::new(),
                Json(SubmitWorkloadRequest { spec }),
            ))
            .map_err(|error| why(format!("submit_workload: {error}")))?;
        if !response.status().is_success() {
            return Err(why(format!("submit_workload answered {}", response.status())));
        }
        Ok(())
    }

    /// The fixture conditions under which the model's issue predicate equals production's
    /// (feature-delta § 3.7), asserted before every `Evaluate` taken with the head `Declared`
    /// (the only phase in which anything can issue).
    fn assert_fixture_conditions(&self) -> std::result::Result<(), Why> {
        if self.head()?.0 != "Declared" {
            return Ok(());
        }
        let (_, stopped, kind) = self.desired()?;
        if kind != WorkloadKind::Service {
            return Err(why(format!("fixture condition: the workload is {kind:?}, not a Service")));
        }
        if stopped {
            return Err(why("fixture condition: an operator stop stands"));
        }
        let ceiling = RESTART_BACKOFF_CEILING;
        if let Some((alloc, count)) = self.view_counts()?.into_iter().find(|(_, n)| *n >= ceiling) {
            return Err(why(format!(
                "fixture condition: the restart budget is exhausted ({alloc} counts {count} of {ceiling})"
            )));
        }
        if self.serve()?.pool.observe(&[]).occupancy.at_cap() {
            return Err(why("fixture condition: the guest pool is at its cap (no capacity)"));
        }
        Ok(())
    }

    /// One revision of the workload's lineage, through `IntentStore::get`.
    fn revision(&self, hash: &ContentHash) -> std::result::Result<WorkloadRevision, Why> {
        let serve = self.serve()?;
        let key = IntentKey::for_workload_revision(&workload_id(), hash);
        let bytes = self
            .reader
            .block_on(serve.state.store.get(key.as_bytes()))?
            .ok_or_else(|| why(format!("the head names revision {hash}, which is absent")))?;
        Ok(rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)?
            .into_latest()?)
    }

    /// The declared intent the head names: a `Declared` head names it, a `Deleting` head names the
    /// deletion revision whose `declared` field names it.
    fn declared_intent(&self) -> std::result::Result<WorkloadIntent, Why> {
        let serve = self.serve()?;
        let head = self
            .reader
            .block_on(read_head(&serve.state, &workload_id()))?
            .ok_or_else(|| why("the workload has no head"))?
            .head;
        let bytes = match self.revision(&head.revision)?.body {
            WorkloadRevisionBody::Declared { intent } => intent,
            WorkloadRevisionBody::DeletionRequested { declared, .. } => {
                match self.revision(&declared)?.body {
                    WorkloadRevisionBody::Declared { intent } => intent,
                    WorkloadRevisionBody::DeletionRequested { .. } => {
                        return Err(why("a deletion revision names a deletion revision"));
                    }
                }
            }
        };
        Ok(WorkloadIntent::from_store_bytes(&bytes, self.node.tmp.path(), None)?)
    }

    /// Before the first `Evaluate` under `Deleting`: the fixture the spec's `TEARDOWN = 2`
    /// abstracts. `F` held and the VIP assigned, no backend row, nothing programmed, no volume.
    fn assert_teardown_preconditions(&mut self) -> std::result::Result<(), Why> {
        if self.teardown_checked || self.head()?.0 != "Deleting" {
            return Ok(());
        }
        let intent = self.declared_intent()?;
        let WorkloadIntent::Service(service) = &intent else {
            return Err(why("teardown precondition: the declared workload is not a Service"));
        };
        let WorkloadDriver::Vm(vm) = &service.driver;
        if vm.volume.is_some() {
            return Err(why("teardown precondition: the declared spec has a volume"));
        }
        let digest = intent.spec_digest()?;
        let serve = self.serve()?;
        let ports = HydrationReadPorts::of(&serve.state);
        let vip = self
            .reader
            .block_on(ports.assigned_vip(&digest))
            .ok_or_else(|| why("teardown precondition: the VIP is not assigned"))?;
        let mesh = MeshServiceName::new(&format!("{WORKLOAD}.{}", MeshServiceName::SUFFIX))
            .map_err(|error| why(format!("the mesh name is not valid: {error}")))?;
        if ports.frontend_of(&mesh).is_none() {
            return Err(why("teardown precondition: the frontend address F is not held"));
        }
        let backends = self.reader.block_on(serve.state.obs.all_service_backends_rows())?;
        if backends.iter().any(|row| !row.backends.is_empty()) {
            return Err(why("teardown precondition: a service_backends row holds backends"));
        }
        let port = std::num::NonZeroU16::new(8080).ok_or_else(|| why("a zero listener port"))?;
        let frontend = ServiceFrontend::new(vip, port, Proto::Tcp)
            .map_err(|error| why(format!("the VIP is not a V4 frontend: {error}")))?;
        if self.reader.block_on(ports.programmed_fingerprint(&frontend))?.is_some() {
            return Err(why("teardown precondition: the dataplane has the frontend programmed"));
        }
        self.teardown_checked = true;
        Ok(())
    }

    /// `Evaluate(crash)`: one evaluation of the target. An evaluation that issues parks its
    /// dispatch (`none`) or crashes the process at the park (`c3`) or at the earlier hold (`c2`).
    fn evaluate(&mut self, crash: &str) -> std::result::Result<(), Why> {
        if self.down {
            return Err(why("the process is down: only `Boot` is enabled"));
        }
        let crash = Crash::parse(crash)?;
        // The spec's `not(parked(rows))` guard: production holds the target from admit through
        // dispatch completion (README, execution model; V-5), so no evaluation of the target runs
        // while a launch is parked, and none runs between `DeleteBegin` and the resolving `Launch`.
        // A step the spec could not enable is a divergence, never skipped.
        let pending = self.rows()?.iter().any(|row| row.state == AllocState::Pending);
        if pending || self.serve()?.parked.is_some() {
            return Err(why(
                "Evaluate received while a launch is parked (a row is Pending): the spec disables it (`not(parked(rows))`)",
            ));
        }
        self.assert_fixture_conditions()?;
        self.assert_teardown_preconditions()?;
        let obs = Arc::clone(&self.node.obs);
        let hold = match crash {
            Crash::C2 => obs.arm(),
            Crash::None | Crash::C3 => obs.arm_issue(),
        };
        let tick = self.spawn_tick()?;
        self.settle("the evaluation parks or ends", |_| hold.has_entered() || tick.is_finished())?;
        if !hold.has_entered() {
            // Nothing issued: the evaluation ran to its end.
            obs.disarm();
            self.reap(tick, "non-issuing evaluation")?;
            if crash == Crash::None {
                return Ok(());
            }
            return Err(why(format!(
                "the evaluation issued nothing, so it cannot crash at {crash:?}"
            )));
        }
        match crash {
            Crash::None => {
                // The `Pending` row is written before the park: the newest ordinal is the issue's.
                let ordinal = self
                    .rows()?
                    .iter()
                    .filter(|row| row.state == AllocState::Pending)
                    .map(|row| row.ordinal.to_string().parse::<i64>())
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(|error| why(format!("a row's ordinal is not base-10: {error}")))?
                    .into_iter()
                    .max()
                    .ok_or_else(|| why("the parked evaluation wrote no `Pending` row"))?;
                self.serve_mut()?.parked = Some(Parked { tick, hold, ordinal });
                Ok(())
            }
            Crash::C2 | Crash::C3 => {
                self.crash();
                Ok(())
            }
        }
    }

    /// The process dies: its runtime (every task, the parked dispatch included) is dropped. The
    /// persisted View, the observation store and the clock survive. Only `Boot` is enabled.
    fn crash(&mut self) {
        if let Some(serve) = self.serve.as_mut() {
            drop(serve.rt.take());
            serve.parked = None;
        }
        self.down = true;
    }

    /// `Boot`: a new process over the same stores and entropy, boot reclamation run.
    fn boot_after_crash(&mut self) -> std::result::Result<(), Why> {
        if !self.down {
            return Err(why("`Boot` is enabled only after a crash"));
        }
        drop(self.serve.take());
        self.boot()
    }

    /// `Launch(ord, ok)`: releases the parked dispatch of the allocation at `ord`.
    fn launch(&mut self, ord: i64, ok: bool) -> std::result::Result<(), Why> {
        let parked = self
            .serve_mut()?
            .parked
            .take()
            .ok_or_else(|| why(format!("no launch is parked for the row at ordinal {ord}")))?;
        if parked.ordinal != ord {
            return Err(why(format!(
                "the parked launch is the row at ordinal {}, not {ord}",
                parked.ordinal
            )));
        }
        // A launch parked when the head enters `Deleting` is abandoned by lane supersession,
        // whatever `ok` says: the sim's start observes the lane signal `delete_workload` raised
        // (README, execution model).
        let deleting = self.head()?.0 == "Deleting";
        if deleting {
            self.serve()?.sim.park_next_start(true);
        } else if !ok {
            self.serve()?.sim.script_next_start_rejection(Some("raid-typed-start-failure"));
        }
        parked.hold.release();
        self.settle("the released dispatch ends", |_| parked.tick.is_finished())?;
        self.reap(parked.tick, "released launch")?;
        let row_state = self
            .rows()?
            .iter()
            .find(|row| row.ordinal.to_string() == ord.to_string())
            .map(|row| row.state);
        match (row_state, ok) {
            (Some(AllocState::Terminated), _) if deleting => Ok(()),
            (Some(AllocState::Running), true) | (Some(AllocState::Failed), false) if !deleting => {
                Ok(())
            }
            (other, _) => Err(why(format!(
                "the launch of the row at ordinal {ord} (ok = {ok}) left it {other:?}"
            ))),
        }
    }

    /// `Exit(ord)`: the process of the `Running` row at `ord` exits as a crash; the production
    /// exit observer writes the terminal row.
    fn exit(&mut self, ord: i64) -> std::result::Result<(), Why> {
        let alloc = self
            .rows()?
            .into_iter()
            .find(|row| row.ordinal.to_string() == ord.to_string())
            .filter(|row| row.state == AllocState::Running)
            .map(|row| row.alloc_id)
            .ok_or_else(|| why(format!("no `Running` row at ordinal {ord} to exit")))?;
        {
            // `inject_exit_after` spawns its emit task: it needs the serve runtime's context.
            let serve = self.serve()?;
            let _entered = self.rt()?.enter();
            serve.sim.inject_exit_after(
                &alloc,
                Duration::ZERO,
                ExitKind::Crashed { exit_code: Some(1), signal: None },
            );
        }
        self.settle("the exit observer writes the terminal row", |core| {
            core.rows().is_ok_and(|rows| {
                rows.iter().any(|row| row.alloc_id == alloc && row.state != AllocState::Running)
            })
        })
    }

    /// `DeleteBegin`: the delete route commits and the head leaves `Declared`.
    fn delete_begin(&mut self) -> std::result::Result<(), Why> {
        self.teardown_checked = false;
        let serve = self.serve()?;
        let response = self
            .rt()?
            .block_on(delete_workload(
                AxumState(serve.state.clone()),
                HeaderMap::new(),
                Path(WORKLOAD.to_owned()),
                Query(DeleteWorkloadQuery { volumes: false }),
            ))
            .map_err(|error| why(format!("delete_workload: {error}")))?;
        if !response.status().is_success() {
            return Err(why(format!("delete_workload answered {}", response.status())));
        }
        Ok(())
    }

    /// `Idle`: the model's stutter step. No production event corresponds to it, so the handler
    /// observes the owner's accessors and fails when any moved with no action taken.
    fn idle(&mut self) -> std::result::Result<(), Why> {
        let now = self.observe()?;
        match &self.last {
            Some(before) if *before == now => Ok(()),
            Some(before) => {
                Err(why(format!("the observables moved with no action: {before:?} then {now:?}")))
            }
            None => Err(why("`Idle` before any step")),
        }
    }
}

/// The driver of `raid_conf_main`.
struct RaidDriver {
    core: RaidCore,
}

impl RaidDriver {
    fn new() -> Self {
        Self { core: RaidCore::new() }
    }
}

impl QuintDriver for RaidDriver {
    type State = RaidState;

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &[concat!("raid_conf_main::", "random_allocation_identity::conf_step")],
        }
    }

    fn step(&mut self, step: &Step) -> quint_connect::Result {
        let core = &mut self.core;
        switch!(step {
            init => core.at("init", RaidCore::init)?,
            Evaluate(crash: String) => core.at("Evaluate", |c| c.evaluate(&crash))?,
            Boot => core.at("Boot", RaidCore::boot_after_crash)?,
            Launch(ord: i64, ok: bool) => core.at("Launch", |c| c.launch(ord, ok))?,
            Exit(ord: i64) => core.at("Exit", |c| c.exit(ord))?,
            DeleteBegin => core.at("DeleteBegin", RaidCore::delete_begin)?,
            Redeclare => core.at("Redeclare", RaidCore::declare)?,
            Idle => core.at("Idle", RaidCore::idle)?,
        })
    }
}

impl State<RaidDriver> for RaidState {
    fn from_spec(value: Value) -> quint_connect::Result<Self> {
        let spec = Self::from_value(&value)?;
        SPEC_OF_STEP.with(|cell| *cell.borrow_mut() = Some(spec.clone()));
        Ok(spec)
    }

    fn from_driver(driver: &RaidDriver) -> quint_connect::Result<Self> {
        let step = driver.core.step_no;
        let projected =
            driver.core.observe().map_err(|Why(text)| RaidError::Projection { step, why: text })?;
        // quint-connect reports any state difference as one generic message; the diverging
        // variable is named here.
        let spec = SPEC_OF_STEP.with(|cell| cell.borrow().clone());
        if let Some(text) = spec.and_then(|spec| spec.divergence(&projected)) {
            return Err(RaidError::Divergence { step, why: text }.into());
        }
        Ok(projected)
    }
}

// ----- the compared state ------------------------------------------------------------

/// The compared `raid_conf_main` variables.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RaidState {
    /// The head's phase: `Declared`, `Deleting` or `Deleted`.
    phase: String,
    /// The incarnation floor.
    floor: i64,
    /// The held rows, by ordinal, as the class of their state (`Pending`, `Running`, `Ended`).
    rows: BTreeMap<i64, String>,
    /// The number of persisted `restart_counts` keys.
    view_count: i64,
}

impl RaidState {
    /// The spec side: the qualified variables `raid_conf_main::random_allocation_identity::<var>`.
    fn from_value(state: &Value) -> std::result::Result<Self, ItfError> {
        let vars = Qualified::of(state, MAIN, MODULE)?;
        let class = |value: &Value| -> std::result::Result<String, ItfError> {
            Ok(match quint_itf::string(value)?.as_str() {
                "Pending" => PENDING,
                "Running" => RUNNING,
                // The model's `Failed` and `Terminated` are both `terminal`.
                _ => ENDED,
            }
            .to_owned())
        };
        Ok(Self {
            phase: quint_itf::string(vars.var("phase")?)?,
            floor: quint_itf::int(vars.var("floor")?)?,
            rows: quint_itf::int_map(vars.var("rows")?, class)?,
            view_count: quint_itf::int(vars.var("viewCount")?)?,
        })
    }

    /// The first variable on which the spec and production differ, named as
    /// `<variable>: spec <x>, production <y>`; `None` when they agree.
    fn divergence(&self, production: &Self) -> Option<String> {
        if self.phase != production.phase {
            return Some(format!("phase: spec {}, production {}", self.phase, production.phase));
        }
        if self.floor != production.floor {
            return Some(format!("floor: spec {}, production {}", self.floor, production.floor));
        }
        if self.rows != production.rows {
            return Some(format!("rows: spec {:?}, production {:?}", self.rows, production.rows));
        }
        if self.view_count != production.view_count {
            return Some(format!(
                "viewCount: spec {}, production {}",
                self.view_count, production.view_count
            ));
        }
        None
    }
}

thread_local! {
    /// The spec state of the step being checked: quint-connect derives it (`from_spec`) immediately
    /// before the driver's (`from_driver`) on one thread, and `from_driver` names the divergence.
    static SPEC_OF_STEP: std::cell::RefCell<Option<RaidState>> = const { std::cell::RefCell::new(None) };
}

impl<'de> Deserialize<'de> for RaidState {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

// ----- named runs (critical scenarios, one per run of the spec) ------------------------

/// Named run `CrashLoopOrdinalsAscend`: initial placement, failure, restart twice; ordinals ascend
/// 1, 2, 3 and the current allocation is always the highest.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/random-allocation-identity/random_allocation_identity.qnt",
    main = "raid_conf_main",
    test = "CrashLoopOrdinalsAscend",
    max_samples = 1
)]
fn quint_raid_crash_loop_ordinals_ascend() -> impl QuintDriver {
    RaidDriver::new()
}

/// Named run `CrashAfterViewWriteBeforeRowReissues` (c2): the View holds an entry for an id that
/// never got a row; the re-issue uses a fresh id and the same ordinal.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/random-allocation-identity/random_allocation_identity.qnt",
    main = "raid_conf_main",
    test = "CrashAfterViewWriteBeforeRowReissues",
    max_samples = 1
)]
fn quint_raid_crash_after_view_write_before_row_reissues() -> impl QuintDriver {
    RaidDriver::new()
}

/// Named run `CrashAfterFirstRowKeepsCurrent` (c3): the first row exists and is current; boot ends
/// it terminal; the next issue continues above it.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/random-allocation-identity/random_allocation_identity.qnt",
    main = "raid_conf_main",
    test = "CrashAfterFirstRowKeepsCurrent",
    max_samples = 1
)]
fn quint_raid_crash_after_first_row_keeps_current() -> impl QuintDriver {
    RaidDriver::new()
}

/// Named run `RedeclareContinuesAboveFloor`: delete (three Evaluations under `Deleting`: release
/// the frontend address, release the VIP, complete the deletion), redeclare; the floor is carried
/// and the first new ordinal is at or above it.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/random-allocation-identity/random_allocation_identity.qnt",
    main = "raid_conf_main",
    test = "RedeclareContinuesAboveFloor",
    max_samples = 1
)]
fn quint_raid_redeclare_continues_above_floor() -> impl QuintDriver {
    RaidDriver::new()
}

/// Randomized `raid_conf_main` traces (seed printed on failure): every trace replays the spec's
/// ordinal issuance against production and compares the state after each step.
/// CONTRACT_SHAPE: bounded-change.
#[quint_run(
    spec = "../../specs/quint/random-allocation-identity/random_allocation_identity.qnt",
    main = "raid_conf_main"
)]
fn quint_raid_randomized() -> impl QuintDriver {
    RaidDriver::new()
}
