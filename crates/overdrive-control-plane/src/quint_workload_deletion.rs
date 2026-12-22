//! Quint conformance driver — `workload_deletion`, conformance main `wd_conf`
//! (DD-1, DD-2, DD-4, DD-5, DD-6, DD-7; feature delta § "Formal protocol model",
//! "Pinned conformance projection").
//!
//! Replays `specs/quint/workload-deletion/workload_deletion.qnt` (referenced in
//! place) on its recording main `wd_conf` against the production composition
//! `run_server_with_obs_and_driver` (boot, boot reclamation, the convergence loop,
//! the public HTTPS API) over the production `VmDriver` on a `SimVmm`, with the
//! node-local volume pool supplied through `BootAdapters.volume_pool`
//! (`SimVolumePoolProbe::composed(SimVolumeBacking)`, as production supplies
//! `LvmVolumePoolProbe`) and, for the `VmDriver` this driver builds by hand, over the same
//! `SimVolumeBacking`. Every operator action goes through the
//! public route (`POST /v1/workloads`, `POST .../stop`, `POST .../restart`,
//! `DELETE /v1/workloads/:id?volumes=<bool>`); the driver writes no row, intent or
//! sim state the production path writes itself.
//!
//! | Action | Owner driving port or environment stimulus |
//! |---|---|
//! | `Init` | a fresh node and a `serve` process over it (`boot_process`) |
//! | `CreateRead` / `CreateCommit` / `CreateConflict` | `POST /v1/workloads`; the request parks at the intent-store port on its guarded commit (`ScriptedStore`, a driven-port wrapper), is released to commit, or released after another transition moved the head (a 409). `CreateCommit` is the whole submit: the handler acquires the Service's VIP and `F` before the guarded commit and upserts the listener facts after it, so a committed Service create shows all three held |
//! | `StopRead` / `StopCommit` / `StopConflict`, `RestartRead` / `RestartCommit` / `RestartConflict` | the same, through `POST .../stop` and `POST .../restart`; `StopCommit` and `RestartCommit` also take the handler's lane supersession, which it raises before answering (the same driver-side handling as `DeleteSupersede`) |
//! | `DeleteRead(vol)` / `DeleteConflict` | the same, through `DELETE /v1/workloads/:id?volumes=<bool>` |
//! | `DeleteCommit` / `DeleteSupersede` | **one** `DELETE` call. `DeleteCommit` releases the request's guarded commit; the intent-store wrapper then holds the *return* of the committed transaction (a post-commit park, at the same driven port), so the head has left `Declared` while the handler has not yet reached its lane supersession. `DeleteSupersede` releases that return: the handler supersedes the lane and answers `accepted`; a launch before its ensure and a launch at the guest-boot wait end at once (the boot wait observes the signal), a launch mid-create stays `Pending` until `VmmSpawn`. The trace's steps between the two (a launch step, a crash that loses the supersession) interleave exactly as the spec says; no spec change and no production gate |
//! | `WlPlace` | the convergence loop (`WorkloadLifecycle` places), advanced one injected tick at a time until the evaluation is inside its `StartAllocation` dispatch with the `Pending` row write parked at the observation port (`GatedObs`, a driven-port wrapper): production holds the target for the whole dispatch |
//! | `WlPlaceWrite` | releases the parked row write and waits until the row reads `Pending`; when a delete, stop or restart raised the lane's supersession during the dispatch, the held launch is let go and the step waits until the row ends |
//! | `LaunchEnsure(a)` / `VmmSpawn(a)` / `GuestReady(a)` | the `VmDriver`'s `start` held before its ensure and released / its parked `Vmm::create` released and the VMM's claim taken / the guest's READY through `SimBeaconIo` |
//! | `LaunchDeadline(a)` | a launch at the guest-boot wait (VMM spawned, no supersession) reaches `VM_BOOT_DEADLINE`: the injected clock advances until the launch fails and its row reads `Terminated` or `Failed`; not enabled while the create is still held |
//! | `WlEnd(a)` | the convergence loop (stop dispatch, exit observer), advanced until the Running row reads `Terminated` or `Failed`; the model ends the allocation in one step, and production keeps the row Running while the driver stops it, then writes the terminal row |
//! | `ServiceSync` / `HydratorProgram` / `HydratorPurge` | the convergence loop, advanced until the backend rows / the dataplane port change; the backend row write (`GatedObs`) and the dataplane `update_service` (`GatedDataplane`) are each held until the ticks of the step that owns them |
//! | `TickRelFrontend` / `TickRelVip` / `TickRelVipFail` | the convergence loop, advanced until the listener facts and `F` (`FrontendAddrView`) are gone / the allocator's persisted entries change; the failing write is `ScriptedStore::fail_allocator_deletes` at the intent-store port |
//! | `ReclaimBegin` .. `ReclaimRemove`, `LvKill` | the convergence loop (`ReclaimWorkloadVolume` through the pool): each step checks its guard in production first (a guard production does not show is `not enabled`, never a silent pass). The Sim's step gate (`SimVolumeBacking::step_reclaim`, user-approved test support, 2026-12-07) parks the one `reclaim` call after each phase: `ReclaimBegin` advances injected ticks until the planner's reclaim is parked after `Begun` (and, when the frontend release is enabled on that tick, until the listener facts and `F` are gone with it: the planner emits `ReleaseServiceFrontend` together with the reclaim), and each later step releases exactly one phase (`release_reclaim_phase`) and waits for the park after the next phase (`ReclaimClaim` → `Claimed`, `ReclaimZero` → `Zeroed`, `ReclaimRelease` → `Released`), then checks the claim the spec names; `ReclaimHeld` releases from `Begun` and the call ends `Err(Held)`; `ReclaimRemove` releases from `Released` and waits for the report to read absent; `LvKill` arms `SimVolumeBacking::fail_next_command` and releases from `Released`, so the removal fails and the volume is left present and inactive |
//! | `TickComplete` | the convergence loop, advanced (at least one tick) until the head reads `Deleted` |
//! | `GuestWrite` | no owner port (a guest fact, model-only variable `dirty`); the handler checks the action guard against the claim arbiter and fails `not enabled: GuestWrite` when the claim is not held, so the step is never a silent pass |
//! | `Drain` | `SimVolumeBacking::drain` |
//! | `CpCrash` / `Boot` | `ServerHandle::kill_for_test` (its VMMs survive as strays) / a new `serve` process over the same node, whose boot step reclaims them |
//!
//! Projection (feature delta § "Formal protocol model", the variable-to-accessor table). Every
//! non-model-only variable is read through its pinned accessor, from the instances the
//! composition root built (`ServerHandle::hydration_read_ports`, test support):
//!
//! | Variable | Accessor |
//! |---|---|
//! | `ph`, `floor` | `IntentStore::get(IntentKey::for_workload_head)` decoded to `WorkloadHead` (`ph` from `phase`, `floor` from `alloc_floor + 1`, the model index being the production index plus one, and 1 with no head; no incarnation id exists) |
//! | declared spec digest (for `vip`) | the revision the head names (`WorkloadRevisionBody`), `spec_digest` of the declared intent |
//! | `body`, `stopF` | `IntentStore::get` of the declaration and `/stop` keys |
//! | `row` | `ObservationStore::alloc_status_rows` |
//! | `vol` | `VolumeFacts::presence` (active versus inactive from `claim_state`) |
//! | `claim` | `VolumeBacking::claim_state`; `SimVolumeBacking` is the named arbiter (S-VOL-T3-04) |
//! | `vip` | `ServiceVipView::assigned_vip` (a restarted allocator over the durable store while `serve` is down) |
//! | `fr` | `FrontendAddrView::frontend_of` |
//! | `facts` | `ListenerFacts::fact_for` |
//! | `backends` | `ObservationStore::service_backends_rows` (a row with at least one backend) |
//! | `prog` | `ProgrammedServiceView::programmed_fingerprint`; `SimDataplane` is the named arbiter (`programmed_service_view_equivalence.rs`) |
//!
//! `alive`, `dirty`, `leaked`, `stray`, `redeploy`, `cbase`, `creates`, `lp`, `hp`, `hpArg`, `hv`,
//! `supDue`, `nxt`, `down`, `faults`, `rph` and `conf_step` are model-only and not projected.
//! While `serve` is down its in-memory `F` and listener facts do not exist, so the two
//! variables project absent (the spec's `CpCrash`).
//!
//! Residual dependency (DELIVER): the VIP, listener-fact and `F` reads are the `AppState`
//! instances the hydration bundle is built from today; `HydrationContext`'s `FrontendAddrView`
//! and `VolumeFacts` fields do not exist until DELIVER, which must pass the same `AppState`
//! `frontend_addr_allocator` and the pool composed from `BootAdapters.volume_pool`, never a
//! second instance.
//!
//! The spec splits each `Reclaim*` call into steps; the production `reclaim` is one call with no
//! gate between its phases. `SimVolumeBacking`'s step gate (test support only; no port method and
//! no production type carries it) parks the call after each phase, so each spec step advances
//! exactly one phase and is compared with the spec (feature delta, gap G-6). The zero pass itself
//! stays model-only: no port shows a block read back (Tier 3 does).
//!
//! Lane: `integration-tests` (it spawns the `quint` CLI through quint-connect).

#![allow(
    clippy::expect_used,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::large_futures,
    clippy::panic,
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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use itf::Value;
use overdrive_core::aggregate::lineage::{
    WorkloadHead, WorkloadHeadEnvelope, WorkloadRevision, WorkloadRevisionBody,
    WorkloadRevisionEnvelope,
};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, JobSpecInput, ResourcesInput, VmInput, VmVolumeInput, WorkloadIntent,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::dataplane::fingerprint::BackendSetFingerprint;
use overdrive_core::dataplane::service_frontend::ServiceFrontend;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::{GuestCid, LaunchToken, VsockListenPort};
use overdrive_core::id::{
    AllocationId, ContentHash, CorrelationKey, IssuanceOrdinal, MeshServiceName, NodeId, ServiceId,
    ServiceVip, WorkloadId,
};
use overdrive_core::observation::ProbeResultRow;
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::{
    Backend, Dataplane, DataplaneError, FlowEvent, PolicyKey, Verdict,
};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver as ProductionDriver, DriverError,
    DriverType, EndObservation, ExitEvent, LaunchSupersession, Resources,
};
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription, NodeHealthRow,
    ObservationStore, ObservationStoreError, ObservationWrite, ServiceBackendRow, TransitionSource,
    WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmProbeError,
};
use overdrive_core::traits::volume_backing::{
    ClaimState, VolumeBacking, VolumeBackingError, VolumeFacts, VolumePoolProbe, VolumePresence,
    VolumeProbeError,
};
use overdrive_core::traits::{ProgrammedServiceView, ServiceVipView};
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::{Gid, HostArch, VmConfig, VmConfinement, VmmIdentity, VsockPort};
use overdrive_core::volume::VolumeSize;
use overdrive_core::workflow::{SignalKey, SignalValue, WorkflowStatus};
use overdrive_dataplane::allocators::PersistentServiceVipAllocator;
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::{ReclaimPhase, SimCgroupAccounting, SimCgroupFs, SimVolumePoolProbe};
use overdrive_testing::placement;
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::{BeaconIntake, VmDriver, VmHostLayout};
use parking_lot::Mutex;
use quint_connect::{Config, Driver, Result, State, Step, quint_run, quint_test, switch};
use serde::Deserialize;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::error::ControlPlaneError;
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::node_adapters::IntentStoreAdapter;
use crate::quint_node_volume::Node as VolumeNode;
use crate::shared_network_test_ports::composed::ComposedNode;
use crate::shared_network_test_ports::{
    TestDataplaneComposer, TestGuestDnsFactory, shared_guest_network_owner,
};
use crate::vm_reclamation_boot::sim_vm_host::RecordingVmm;
use crate::{
    ComposedDataplane, DataplaneComposer, DataplanePlan, DataplanePorts, HydrationReadPorts,
    ServerHandle, run_server_with_obs_and_driver,
};

placement!(host_pure);

/// The conformance main and the module declaring the variables.
const MAIN: &str = "wd_conf";
const MODULE: &str = "workload_deletion";
/// The conformance main's allocation indices (`NA`).
const NA: i64 = 4;

/// The one workload of the model.
const WORKLOAD: &str = "wd-w";
/// The convergence tick cadence the injected clock is advanced by.
const TICK: Duration = Duration::from_millis(100);
/// Upper bound on injected ticks one wait may take (60 s of logical time).
const MAX_TICKS: usize = 600;
/// How long a step may take to settle (real time; owners read `SimClock`).
const SETTLE_BOUND: Duration = Duration::from_secs(10);
/// The guest's beacon source ports (relabelling only).
const BEACON_PORT_BASE: u32 = 50_000;
/// The redb-key prefix of the persistent service-VIP allocator's entries.
const VIP_ALLOCATOR_PREFIX: &[u8] = b"alloc/v\x01";
/// The declared listener of a Service spec (`declaration`).
const LISTENER_PORT: u16 = 8080;
/// The purpose the listener's `ServiceId` is derived under (`ListenerFactStore`).
const SERVICE_MAP_PURPOSE: &str = "service-map";
/// The spec's head phases.
const H_NONE: i64 = 0;
const H_DECL: i64 = 1;
const H_DELETING: i64 = 2;
const H_DELETED: i64 = 3;
/// The handlers' classes (the spec's `K_CR`, `K_ST`, `K_RS`, `K_DEL`).
const K_CR: i64 = 1;
const K_ST: i64 = 2;
const K_RS: i64 = 3;
const K_DEL: i64 = 4;

/// Why a driver step cannot proceed.
#[derive(Debug, thiserror::Error)]
enum StepError {
    #[error("action `{action}` is not enabled in the production state: {why}")]
    NotEnabled { action: &'static str, why: String },
    #[error("the step did not settle within the settle bound: {0}")]
    Unsettled(String),
    #[error("{0} has no pre-image in the model (the bijection is fixed by the driver)")]
    NoPreImage(String),
    #[error("a production call failed: {0}")]
    Production(String),
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
}

fn not_enabled(action: &'static str, why: impl Into<String>) -> StepError {
    StepError::NotEnabled { action, why: why.into() }
}

fn production(why: impl std::fmt::Display) -> StepError {
    StepError::Production(why.to_string())
}

type Res<T = ()> = std::result::Result<T, StepError>;

fn workload_id() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

fn mesh_name() -> MeshServiceName {
    MeshServiceName::new(&format!("{WORKLOAD}.{}", MeshServiceName::SUFFIX)).expect("a mesh name")
}

// ----- the intent-store port, scripted ----------------------------------------------

/// One parked guarded commit: the handler's transaction waits here until the driver releases it.
struct Park {
    released: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Park {
    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }
}

/// A delegating `IntentStore`. The next `txn` holding a `Require` (the guarded transition
/// commit) parks until the driver releases it, so the spec's read-then-commit gap is a real
/// interleaving of two handlers; while armed, a `delete` (or a `txn` `Delete`) of a service-VIP
/// allocator entry fails `Busy` and is counted. Both enter at the driven port the handlers
/// persist through; nothing is written by hand.
struct ScriptedStore {
    inner: Arc<dyn IntentStore>,
    arm_park: AtomicBool,
    parked: Mutex<Vec<Arc<Park>>>,
    /// While armed, the next committed guarded `txn` holds its *return* to the handler.
    arm_post: AtomicBool,
    parked_post: Mutex<Vec<Arc<Park>>>,
    fail_deletes: AtomicBool,
    failed_deletes: AtomicUsize,
    /// Holds the transaction that completes a deletion (the one that removes the declaration)
    /// until the driver takes `TickComplete`.
    complete: Arc<LoopGate>,
    /// Refuses a delete of a service-VIP allocator entry (`Busy`, not counted) until the driver
    /// takes `TickRelVip` (or `TickRelVipFail`): the planner releases the VIP on the tick after
    /// the frontend release, ahead of the spec's step. A refused write is retried with pacing.
    vip_release: Arc<LoopGate>,
    /// Raised when the process holding this store dies: a request parked at the port goes with
    /// the process, so it never reaches the inner store and lets its handles go.
    dead: AtomicBool,
}

impl ScriptedStore {
    fn over(
        inner: Arc<dyn IntentStore>,
        complete: Arc<LoopGate>,
        vip_release: Arc<LoopGate>,
    ) -> Self {
        Self {
            inner,
            complete,
            vip_release,
            arm_park: AtomicBool::new(false),
            parked: Mutex::new(Vec::new()),
            arm_post: AtomicBool::new(false),
            parked_post: Mutex::new(Vec::new()),
            fail_deletes: AtomicBool::new(false),
            failed_deletes: AtomicUsize::new(0),
            dead: AtomicBool::new(false),
        }
    }

    /// Registers a park in `slot` and waits until the driver releases it. Returns `false` when
    /// the process died while the request was parked.
    async fn hold(slot: &Mutex<Vec<Arc<Park>>>, dead: &AtomicBool) -> bool {
        let park = Arc::new(Park {
            released: AtomicBool::new(false),
            wake: tokio::sync::Notify::default(),
        });
        slot.lock().push(Arc::clone(&park));
        while !park.released.load(Ordering::SeqCst) {
            if dead.load(Ordering::SeqCst) {
                return false;
            }
            tokio::select! {
                () = park.wake.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(1)) => {}
            }
        }
        true
    }

    fn refuses(&self, key: &[u8]) -> bool {
        if !key.starts_with(VIP_ALLOCATOR_PREFIX) {
            return false;
        }
        if !self.vip_release.open.load(Ordering::SeqCst) {
            return true;
        }
        if self.fail_deletes.load(Ordering::SeqCst) {
            self.failed_deletes.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }
}

#[async_trait]
impl IntentStore for ScriptedStore {
    async fn get(&self, key: &[u8]) -> std::result::Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> std::result::Result<(), IntentStoreError> {
        self.inner.put(key, value).await
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> std::result::Result<PutOutcome, IntentStoreError> {
        self.inner.put_if_absent(key, value).await
    }

    async fn delete(&self, key: &[u8]) -> std::result::Result<(), IntentStoreError> {
        if self.refuses(key) {
            return Err(IntentStoreError::Busy);
        }
        self.inner.delete(key).await
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> std::result::Result<TxnOutcome, IntentStoreError> {
        let declaration = IntentKey::for_workload(&workload_id());
        if ops
            .iter()
            .any(|op| matches!(op, TxnOp::Delete { key } if key.as_ref() == declaration.as_bytes()))
        {
            self.complete.pass().await;
        }
        for op in &ops {
            if let TxnOp::Delete { key } = op
                && self.refuses(key)
            {
                return Err(IntentStoreError::Busy);
            }
        }
        let guarded = ops.iter().any(|op| matches!(op, TxnOp::Require { .. }));
        if guarded
            && self.arm_park.swap(false, Ordering::SeqCst)
            && !Self::hold(&self.parked, &self.dead).await
        {
            return Err(IntentStoreError::Busy);
        }
        let outcome = self.inner.txn(ops).await;
        if guarded
            && matches!(outcome, Ok(TxnOutcome::Committed))
            && self.arm_post.swap(false, Ordering::SeqCst)
        {
            Self::hold(&self.parked_post, &self.dead).await;
        }
        outcome
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> std::result::Result<
        Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>,
        IntentStoreError,
    > {
        self.inner.watch(prefix).await
    }

    async fn scan_prefix(
        &self,
        prefix: &[u8],
    ) -> std::result::Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        self.inner.scan_prefix(prefix).await
    }

    async fn export_snapshot(&self) -> std::result::Result<StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }

    async fn bootstrap_from(
        &self,
        snapshot: StateSnapshot,
    ) -> std::result::Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}

// ----- the driven ports the node composes ---------------------------------------------

/// Parks `Vmm::create` of each allocation before the VMM exists until the driver releases it
/// (the spec's launch step before `VmmSpawn`).
#[derive(Default)]
struct CreateGate {
    parked: Mutex<BTreeMap<AllocationId, bool>>,
}

impl CreateGate {
    fn is_parked(&self, alloc: &AllocationId) -> bool {
        self.parked.lock().get(alloc) == Some(&false)
    }

    fn release(&self, alloc: &AllocationId) {
        if let Some(released) = self.parked.lock().get_mut(alloc) {
            *released = true;
        }
    }

    fn clear(&self) {
        self.parked.lock().clear();
    }

    async fn park(&self, alloc: &AllocationId) {
        self.parked.lock().insert(alloc.clone(), false);
        while self.parked.lock().get(alloc) != Some(&true) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        self.parked.lock().remove(alloc);
    }
}

/// The `Vmm` the node composes: the host-recording decorator behind the create gate.
struct GatedVmm {
    inner: RecordingVmm,
    gate: Arc<CreateGate>,
}

#[async_trait]
impl Vmm for GatedVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        self.gate.park(&config.alloc).await;
        self.inner.create(config, cid).await
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

/// `Driver` decorator over the production `VmDriver`: records the transport handoff (guest CID
/// and launch token) of each `start`, which is what the guest's READY must carry.
struct RecordingDriver {
    inner: VmDriver,
    launches: Mutex<BTreeMap<AllocationId, (GuestCid, LaunchToken)>>,
    /// While armed, each `start` parks before the driver's first effect (the volume's ensure)
    /// until the driver releases it: the spec's `LaunchEnsure` creates and activates the volume
    /// as one step, so nothing of the launch beyond its `Pending` row is visible before it.
    hold_start: AtomicBool,
    start_gate: CreateGate,
    /// `stop` ends the allocation: it waits for the driver's `WlEnd`.
    end: Arc<LoopGate>,
}

#[async_trait]
impl ProductionDriver for RecordingDriver {
    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> std::result::Result<AllocationHandle, DriverError> {
        if let Some(transport) = spec.transport.as_ref() {
            self.launches.lock().insert(spec.alloc.clone(), (transport.cid(), transport.launch()));
        }
        if self.hold_start.load(Ordering::SeqCst) {
            self.start_gate.park(&spec.alloc).await;
        }
        self.inner.start(spec, supersession).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
    }

    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    async fn stop(&self, handle: &AllocationHandle) -> std::result::Result<(), DriverError> {
        self.end.pass().await;
        self.inner.stop(handle).await
    }

    async fn status(
        &self,
        handle: &AllocationHandle,
    ) -> std::result::Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> std::result::Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    fn take_exit_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<ExitEvent>> {
        self.inner.take_exit_receiver()
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.inner.on_alloc_running(spec);
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_terminal(alloc_id);
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_stable(alloc_id);
    }

    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        self.inner.live_allocations()
    }

    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        self.inner.try_begin_reclamation(alloc)
    }

    fn release_supervision(&self, alloc: &AllocationId) {
        self.inner.release_supervision(alloc);
    }
}

// ----- the node and its serve processes -----------------------------------------------

/// The wire reply of one operator call.
struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// One operator request held at its guarded commit.
struct Held {
    reply: JoinHandle<Reply>,
    park: Arc<Park>,
    /// The committed transaction's held return (`DeleteCommit` until `DeleteSupersede`).
    post: Option<Arc<Park>>,
}

/// One `serve` process: the production boot over the node, its public API client and the
/// scripted ports it was composed over.
struct Process {
    server: ServerHandle,
    client: reqwest::Client,
    base: String,
    intent: Arc<ScriptedStore>,
    /// The process's intent store as the driver reads it (the scripted port's store).
    view: Arc<IntentStoreAdapter>,
    beacon: Arc<SimBeaconIo>,
    beacon_port: VsockPort,
    recorder: Arc<RecordingDriver>,
}

fn client_trusting(ca_pem: &str) -> reqwest::Client {
    let cert = reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("parse CA PEM");
    reqwest::Client::builder()
        .add_root_certificate(cert)
        .https_only(true)
        .use_rustls_tls()
        .build()
        .expect("build reqwest client")
}

fn read_ca_from_trust_triple(operator_config_dir: &FsPath) -> String {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let config_path = operator_config_dir.join(".overdrive").join("config");
    let text = std::fs::read_to_string(&config_path)
        .unwrap_or_else(|error| panic!("read trust triple at {}: {error}", config_path.display()));
    let doc: toml::Value = toml::from_str(&text).expect("parse trust triple TOML");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| {
            contexts
                .iter()
                .find(|context| context.get("name").and_then(toml::Value::as_str) == Some("local"))
        })
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("[[contexts]] with name=\"local\" must carry a ca field");
    String::from_utf8(BASE64.decode(ca_b64).expect("base64 decode ca")).expect("ca PEM is UTF-8")
}

/// The declaration a spec int denotes: bit 0 declares a volume, bit 1 is a Service.
fn declaration(sp: i64, root: &str) -> serde_json::Value {
    let resources =
        ResourcesInput { cpu: CpuQuantity::from_millis(100), memory: ByteSize::new(134_217_728) };
    let vm = VmInput {
        volume: (sp % 2 == 1).then(|| VmVolumeInput { size: "40GiB".to_owned() }),
        command: "/sbin/init".to_owned(),
        args: vec![],
        kernel: format!("{root}/vmlinuz"),
        rootfs: format!("{root}/master.img"),
        nested_virtualization: false,
    };
    let spec = if sp >= 2 {
        SubmitSpecInput::Service(ServiceSpecInput {
            id: WORKLOAD.to_owned(),
            replicas: 1,
            resources,
            driver: DriverInput::Vm(vm),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: vec![],
            readiness_probes: vec![],
            liveness_probes: vec![],
        })
    } else {
        SubmitSpecInput::Job(JobSpecInput {
            id: WORKLOAD.to_owned(),
            replicas: 1,
            resources,
            driver: DriverInput::Vm(vm),
        })
    };
    serde_json::to_value(crate::api::SubmitWorkloadRequest { spec })
        .expect("the submit request serialises")
}

/// The projected address and dataplane variables of the declared Service.
#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools, reason = "one field per compared spec variable")]
struct Addresses {
    fr: bool,
    vip: bool,
    facts: bool,
    backends: bool,
    prog: bool,
}

/// Holds one observable effect of the loop until the driver advances time for the spec step that
/// owns it. The loop is woken by broker submissions and observation changes as well as by the
/// clock, so without these gates an effect lands the moment its cause does, between two spec
/// steps. A gate sits on the effect (a launch's `Pending` row, the backend row write, the
/// dataplane update), never inside hydration: a hydration parked on a gate would hold the
/// allocator and listener-fact locks the driver's projection reads need. A gate is open only
/// while the driver ticks for the step that owns the effect (and while a process boots).
#[derive(Default)]
struct LoopGate {
    open: AtomicBool,
    /// Effects parked at the gate right now (a guard, so a task dropped with its process leaves).
    waiting: AtomicUsize,
}

/// One effect parked at a [`LoopGate`]; leaves the count when the effect passes or is dropped.
struct Parked<'a>(&'a AtomicUsize);

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl LoopGate {
    fn set(&self, open: bool) {
        self.open.store(open, Ordering::SeqCst);
    }

    /// Whether an effect is parked at the gate.
    fn is_parked(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }

    async fn pass(&self) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _parked = Parked(&self.waiting);
        while !self.open.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

/// The effect gates and the spec step that opens each. The delete route (like stop and restart)
/// enqueues the reconciler's evaluation as soon as its commit returns, so the evaluation runs
/// ahead of the spec's separate steps; the effects of the teardown wait here for the step that
/// owns each, which maps each model action to one owner call.
#[derive(Clone, Default)]
struct Gates {
    /// A launch's `Pending` row write inside the placement dispatch (`WlPlace` runs the
    /// evaluation up to it; `WlPlaceWrite` releases it).
    place: Arc<LoopGate>,
    /// The Service's backend row write (`ServiceSync`).
    backends: Arc<LoopGate>,
    /// The dataplane's `update_service`: program (`HydratorProgram`) and purge (`HydratorPurge`).
    dataplane: Arc<LoopGate>,
    /// The driver's `stop` of an allocation (`WlEnd`).
    end: Arc<LoopGate>,
    /// The pool's `reclaim` call, held before its first phase (`ReclaimBegin`).
    reclaim: Arc<LoopGate>,
    /// The transaction completing a deletion (`TickComplete`).
    complete: Arc<LoopGate>,
    /// The allocator's removal of the Service's VIP entry (`TickRelVip`, `TickRelVipFail`).
    vip_release: Arc<LoopGate>,
}

impl Gates {
    fn owned_by(&self, action: &str) -> Option<&LoopGate> {
        match action {
            "WlPlaceWrite" => Some(&self.place),
            "ServiceSync" => Some(&self.backends),
            "HydratorProgram" | "HydratorPurge" => Some(&self.dataplane),
            "WlEnd" => Some(&self.end),
            "TickComplete" => Some(&self.complete),
            "TickRelVip" | "TickRelVipFail" => Some(&self.vip_release),
            "ReclaimBegin" => Some(&self.reclaim),
            _ => None,
        }
    }

    fn set_all(&self, open: bool) {
        self.place.set(open);
        self.backends.set(open);
        self.dataplane.set(open);
        self.end.set(open);
        self.complete.set(open);
        self.vip_release.set(open);
        self.reclaim.set(open);
    }
}

/// The node's volume pool probe as the serve process holds it: the backing it returns holds
/// each `reclaim` call before its first phase until the driver's `ReclaimBegin` ticks, so the
/// planner's emission (which production makes the moment the allocation has ended) does not
/// enter the pool ahead of the spec's step. Everything else delegates.
struct GatedPool {
    inner: SimVolumePoolProbe,
    gate: Arc<LoopGate>,
}

#[async_trait]
impl VolumePoolProbe for GatedPool {
    async fn probe(&self) -> std::result::Result<Option<Arc<dyn VolumeBacking>>, VolumeProbeError> {
        Ok(self.inner.probe().await?.map(|inner| {
            Arc::new(GatedBacking { inner, gate: Arc::clone(&self.gate) }) as Arc<dyn VolumeBacking>
        }))
    }
}

struct GatedBacking {
    inner: Arc<dyn VolumeBacking>,
    gate: Arc<LoopGate>,
}

#[async_trait]
impl VolumeFacts for GatedBacking {
    async fn presence(
        &self,
        workload: &WorkloadId,
    ) -> std::result::Result<VolumePresence, VolumeBackingError> {
        self.inner.presence(workload).await
    }
}

#[async_trait]
impl VolumeBacking for GatedBacking {
    async fn ensure(
        &self,
        workload: &WorkloadId,
        size: VolumeSize,
    ) -> std::result::Result<PathBuf, VolumeBackingError> {
        self.inner.ensure(workload, size).await
    }

    async fn claim_state(
        &self,
        workload: &WorkloadId,
    ) -> std::result::Result<ClaimState, VolumeBackingError> {
        self.inner.claim_state(workload).await
    }

    async fn reclaim(&self, workload: &WorkloadId) -> std::result::Result<(), VolumeBackingError> {
        // The planner emits the reclaim as soon as the allocation has ended, but the spec's
        // `ReclaimBegin` owns its start. A call parked here would hold the workload's
        // evaluation (one at a time per target), and with it the release of the addresses,
        // which the spec orders independently of the reclaim. So a closed gate answers at once
        // with the pool's `Held` answer, the pool untouched: the paced retry brings the call
        // back, and it enters the pool once `ReclaimBegin` opens the gate.
        if !self.gate.open.load(Ordering::SeqCst) {
            return Err(VolumeBackingError::Held { workload: workload.clone() });
        }
        self.inner.reclaim(workload).await
    }
}

/// The node's observation store as the serve process holds it: the write of a launch's `Pending`
/// row and of a backend row wait for their gates; everything else delegates. The driver's own
/// projection reads the node's store directly and never waits.
struct GatedObs {
    inner: Arc<SimObservationStore>,
    gates: Gates,
}

#[async_trait]
impl ObservationStore for GatedObs {
    async fn write(&self, row: ObservationWrite) -> std::result::Result<(), ObservationStoreError> {
        // Only a write that changes whether the service has a backend is the spec's
        // `ServiceSync`; a rewrite of the same membership is no step of the model, and must
        // not park its evaluation (a parked evaluation holds its target, so the workload's
        // other reconcilers would wait behind it).
        if let ObservationWrite::ServiceBackend(backend_row) = &row {
            let held = self
                .inner
                .service_backends_rows(&backend_row.service_id)
                .await?
                .iter()
                .any(|stored| !stored.backends.is_empty());
            let will_hold = !backend_row.backends.is_empty();
            if held != will_hold {
                self.gates.backends.pass().await;
            }
        }
        self.inner.write(row).await
    }

    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> std::result::Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> std::result::Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> std::result::Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> std::result::Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> std::result::Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        if current.state == AllocState::Pending {
            self.gates.place.pass().await;
        }
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> std::result::Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }

    async fn subscribe_all_events(
        &self,
    ) -> std::result::Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
    }

    async fn alloc_status_rows(
        &self,
    ) -> std::result::Result<Vec<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_rows().await
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> std::result::Result<Option<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_row(alloc_id).await
    }

    async fn node_health_rows(
        &self,
    ) -> std::result::Result<Vec<NodeHealthRow>, ObservationStoreError> {
        self.inner.node_health_rows().await
    }

    async fn issued_certificate_rows(
        &self,
    ) -> std::result::Result<Vec<IssuedCertificateRow>, ObservationStoreError> {
        self.inner.issued_certificate_rows().await
    }

    async fn next_issuance_ordinal(
        &self,
    ) -> std::result::Result<IssuanceOrdinal, ObservationStoreError> {
        self.inner.next_issuance_ordinal().await
    }

    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> std::result::Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }

    async fn all_service_backends_rows(
        &self,
    ) -> std::result::Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.all_service_backends_rows().await
    }

    async fn write_probe_result(
        &self,
        row: ProbeResultRow,
    ) -> std::result::Result<(), ObservationStoreError> {
        self.inner.write_probe_result(row).await
    }

    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> std::result::Result<Vec<ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }

    async fn workflow_terminal_rows(
        &self,
    ) -> std::result::Result<Vec<(CorrelationKey, WorkflowStatus)>, ObservationStoreError> {
        self.inner.workflow_terminal_rows().await
    }

    async fn workflow_signal(
        &self,
        key: &SignalKey,
    ) -> std::result::Result<Option<SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }
}

/// The node's dataplane as the serve process composes it: `update_service` waits for its gate;
/// the read port and the rest delegate to the one `SimDataplane` the node keeps.
struct GatedDataplane {
    inner: Arc<SimDataplane>,
    gate: Arc<LoopGate>,
}

#[async_trait]
impl Dataplane for GatedDataplane {
    async fn update_policy(
        &self,
        key: PolicyKey,
        verdict: Verdict,
    ) -> std::result::Result<(), DataplaneError> {
        self.inner.update_policy(key, verdict).await
    }

    async fn update_service(
        &self,
        frontend: ServiceFrontend,
        backends: Vec<Backend>,
    ) -> std::result::Result<(), DataplaneError> {
        self.gate.pass().await;
        self.inner.update_service(frontend, backends).await
    }

    async fn drain_flow_events(&self) -> std::result::Result<Vec<FlowEvent>, DataplaneError> {
        self.inner.drain_flow_events().await
    }
}

#[async_trait]
impl ProgrammedServiceView for GatedDataplane {
    async fn programmed_fingerprint(
        &self,
        frontend: &ServiceFrontend,
    ) -> std::result::Result<Option<BackendSetFingerprint>, DataplaneError> {
        ProgrammedServiceView::programmed_fingerprint(self.inner.as_ref(), frontend).await
    }
}

/// Composes the node's one `SimDataplane` behind the gated write port.
struct GatedComposer {
    inner: TestDataplaneComposer,
    dataplane: Arc<SimDataplane>,
    gate: Arc<LoopGate>,
}

#[async_trait]
impl DataplaneComposer for GatedComposer {
    async fn compose(
        &self,
        plan: DataplanePlan<'_>,
    ) -> std::result::Result<ComposedDataplane, ControlPlaneError> {
        let composed = self.inner.compose(plan).await?;
        Ok(ComposedDataplane {
            dataplane: DataplanePorts::new(Arc::new(GatedDataplane {
                inner: Arc::clone(&self.dataplane),
                gate: Arc::clone(&self.gate),
            })),
            ..composed
        })
    }
}

struct WdDriver {
    /// The named run (or `randomized`) this driver replays: it labels every projection failure.
    run: &'static str,
    rt: Runtime,
    /// The node's observation store: the one `ObservationStore` every allocation row is read
    /// from, replaced at `Init` by the fresh node's.
    obs: Mutex<Arc<dyn ObservationStore>>,
    /// The node's intent store, as the process holds it while up (the same store the server
    /// uses, behind the scripted port) and a fresh read handle over the node's file while down.
    intent: Mutex<Arc<IntentStoreAdapter>>,
    /// Holds the placeholder stores that free the node's file between processes.
    placeholder: TempDir,
    /// A fresh node per `Init` (the runner reuses one driver per trace).
    node: Option<VolumeNode>,
    /// The last VIP the allocator reported held: a lookup key for the listener-fact port only.
    last_vip: Mutex<Option<ServiceVip>>,
    /// The dataplane the node's maps live in: one instance per node, handed to every boot's
    /// composer, standing in for the bpffs-pinned maps a restart finds again.
    dataplane: Arc<SimDataplane>,
    composed: Option<ComposedNode>,
    process: Option<Process>,
    boots: u32,
    /// The spec int of the current incarnation (the model's `spec`).
    spec: i64,
    /// Allocation ↦ model index (relabelling, fixed when first seen).
    alloc_of: BTreeMap<AllocationId, i64>,
    /// The operator requests parked at their guarded commit, by class.
    held: BTreeMap<i64, Held>,
    /// The baseline a parked create's live address reads are checked against (read just before
    /// its request started); never the projected value.
    pre_create: Option<Addresses>,
    /// Hold the loop's effects between the ticks of the steps that own them.
    gates: Gates,
    /// Parks each `Vmm::create` until the driver releases it; outlives a `serve` process.
    gate: Arc<CreateGate>,
    /// Allocation indices whose launch the driver has taken past its ensure (`LaunchEnsure`,
    /// `VmmSpawn`).
    past_ensure: Mutex<BTreeSet<i64>>,
    /// Allocation indices whose `Vmm::create` was held when the lane's supersession was raised
    /// (the spec's `LP_SUP`): the create runs to its end and the boot wait then abandons.
    superseded: Mutex<BTreeSet<i64>>,
    /// A delete, stop or restart raised the lane's supersession while the placement dispatch was in flight (the
    /// spec's `place == 2`): the launch the dispatch writes ends at once.
    place_superseded: bool,
    next_beacon_port: u32,
    step_no: usize,
}

impl WdDriver {
    fn for_run(run: &'static str) -> Self {
        let placeholder = TempDir::new().expect("tmpdir");
        let intent = IntentStoreAdapter::open(&placeholder.path().join("init"))
            .expect("a placeholder intent store");
        Self {
            run,
            intent: Mutex::new(Arc::new(intent)),
            placeholder,
            rt: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("current-thread runtime"),
            obs: Mutex::new(Arc::new(SimObservationStore::single_peer(
                NodeId::new("node-wd").expect("a valid node id"),
            ))),
            node: None,
            last_vip: Mutex::new(None),
            dataplane: Arc::new(SimDataplane::new()),
            composed: None,
            process: None,
            boots: 0,
            spec: 0,
            alloc_of: BTreeMap::new(),
            held: BTreeMap::new(),
            pre_create: None,
            gates: Gates::default(),
            gate: Arc::new(CreateGate::default()),
            past_ensure: Mutex::new(BTreeSet::new()),
            superseded: Mutex::new(BTreeSet::new()),
            place_superseded: false,
            next_beacon_port: BEACON_PORT_BASE,
            step_no: 0,
        }
    }

    fn at(run: &str, step_no: usize, action: &'static str, outcome: Res) -> Res {
        outcome.map_err(|error| {
            let message = match error {
                StepError::Production(message) => message,
                StepError::NotEnabled { why, .. } => format!("the action is not enabled: {why}"),
                other => other.to_string(),
            };
            StepError::Production(format!("[run {run}] step {step_no} {action}: {message}"))
        })
    }

    fn node(&self, action: &'static str) -> Res<&VolumeNode> {
        self.node.as_ref().ok_or_else(|| not_enabled(action, "no node: `Init` has not run"))
    }

    fn process(&self, action: &'static str) -> Res<&Process> {
        self.process.as_ref().ok_or_else(|| not_enabled(action, "serve is down"))
    }

    fn has_volume(&self) -> bool {
        self.spec % 2 == 1
    }

    // ----- time ----------------------------------------------------------------------

    fn pump(&self) {
        self.rt.block_on(async { tokio::time::sleep(Duration::from_millis(1)).await });
    }

    /// One injected convergence tick, then a real pause for the loop's tasks to run.
    fn tick(&self, action: &'static str) -> Res {
        let node = self.node(action)?;
        let gate = self.gates.owned_by(action);
        if let Some(gate) = gate {
            gate.set(true);
        }
        node.clock.tick(TICK);
        for _ in 0..5 {
            self.pump();
        }
        if let Some(gate) = gate {
            gate.set(false);
        }
        Ok(())
    }

    /// Lets the process's tasks run (no injected time) until `cond` holds.
    fn settle(&self, what: &str, mut cond: impl FnMut(&Self) -> bool) -> Res {
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        while !cond(self) {
            if std::time::Instant::now() > deadline {
                return Err(StepError::Unsettled(what.to_owned()));
            }
            self.pump();
        }
        Ok(())
    }

    /// Advances the injected clock one tick at a time until `cond` holds.
    fn tick_until(
        &self,
        action: &'static str,
        what: &str,
        mut cond: impl FnMut(&Self) -> bool,
    ) -> Res {
        for _ in 0..MAX_TICKS {
            if cond(self) {
                return Ok(());
            }
            self.tick(action)?;
        }
        Err(StepError::Unsettled(format!("{what} within {MAX_TICKS} ticks")))
    }

    // ----- the accessors the projection reads --------------------------------------------

    /// The intent store while up; a fresh handle over the node's file while `serve` is down (the
    /// held handles are released when the process is killed, so the reopen cannot collide).
    fn read_intent<T>(
        &self,
        _action: &'static str,
        read: impl FnOnce(Arc<dyn IntentStore>) -> T,
    ) -> Res<T> {
        let store = Arc::clone(self.intent.lock().store());
        Ok(read(store))
    }

    fn get_key(&self, action: &'static str, key: &[u8]) -> Res<Option<Bytes>> {
        let key = key.to_vec();
        self.read_intent(action, |store| self.rt.block_on(async move { store.get(&key).await }))?
            .map_err(|error| production(format!("intent get: {error}")))
    }

    /// The head, read through `IntentStore::get(IntentKey::for_workload_head)`.
    fn head(&self, action: &'static str) -> Res<Option<WorkloadHead>> {
        let key = IntentKey::for_workload_head(&workload_id());
        let Some(bytes) = self.get_key(action, key.as_bytes())? else { return Ok(None) };
        let envelope = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
            .map_err(|error| production(format!("the head does not decode: {error}")))?;
        let head = envelope
            .into_latest()
            .map_err(|error| production(format!("the head envelope does not project: {error}")))?;
        Ok(Some(head))
    }

    fn rows(&self, _action: &'static str) -> Res<Vec<AllocStatusRow>> {
        let obs = Arc::clone(&*self.obs.lock());
        self.rt
            .block_on(async move { obs.alloc_status_rows().await })
            .map_err(|error| production(format!("alloc_status_rows: {error}")))
    }

    fn state_of(&self, a: i64) -> Option<AllocState> {
        let alloc = self.alloc_id(a)?;
        self.rows("rows").ok()?.into_iter().find(|row| row.alloc_id == alloc).map(|row| row.state)
    }

    fn alloc_id(&self, a: i64) -> Option<AllocationId> {
        self.alloc_of.iter().find(|(_, model)| **model == a).map(|(alloc, _)| alloc.clone())
    }

    /// The claim arbiter's report for the workload's volume.
    fn claim(
        &self,
        action: &'static str,
    ) -> Res<std::result::Result<ClaimState, VolumeBackingError>> {
        let node = self.node(action)?;
        let backing = node.backing.clone();
        // conformance-lint: sim-arbiter-ok the kernel's claim table is a driven-port fact the owner does not hold; Tier-3 pairing test S-VOL-T3-04, crates/overdrive-host/tests/integration/volume_pool_backing.rs::claim_state_reports_held_free_and_not_found_as_the_kernel_does
        Ok(self.rt.block_on(async move { backing.claim_state(&workload_id()).await }))
    }

    fn presence(&self, action: &'static str) -> Res<VolumePresence> {
        let node = self.node(action)?;
        let backing = node.backing.clone();
        let outcome = self.rt.block_on(async move { backing.presence(&workload_id()).await });
        outcome.map_err(|error| production(format!("presence: {error}")))
    }

    /// The read handles on the instances the running composition built (`None` while `serve`
    /// is down: its in-memory owners do not exist).
    fn ports(&self) -> Option<HydrationReadPorts> {
        self.process.as_ref().map(|process| process.server.hydration_read_ports())
    }

    /// `F` through `FrontendAddrView::frontend_of`.
    fn frontend_held(&self) -> bool {
        self.ports().is_some_and(|ports| ports.frontend_of(&mesh_name()).is_some())
    }

    /// One revision of the workload's lineage, through `IntentStore::get`.
    fn revision(&self, action: &'static str, hash: &ContentHash) -> Res<WorkloadRevision> {
        let key = IntentKey::for_workload_revision(&workload_id(), hash);
        let bytes = self.get_key(action, key.as_bytes())?.ok_or_else(|| {
            production(format!("the head names revision {hash}, which is absent"))
        })?;
        rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)
            .map_err(|error| production(format!("the revision does not decode: {error}")))?
            .into_latest()
            .map_err(|error| production(format!("the revision envelope does not project: {error}")))
    }

    /// The `spec_digest` of the declared revision the head names (the VIP's key), from the
    /// revision the head names or, for a deletion, the Declared revision it names.
    fn declared_digest(&self, action: &'static str, head: &WorkloadHead) -> Res<ContentHash> {
        let intent = match self.revision(action, &head.revision)?.body {
            WorkloadRevisionBody::Declared { intent } => intent,
            WorkloadRevisionBody::DeletionRequested { declared, .. } => {
                match self.revision(action, &declared)?.body {
                    WorkloadRevisionBody::Declared { intent } => intent,
                    WorkloadRevisionBody::DeletionRequested { .. } => {
                        return Err(production("a deletion revision names a deletion revision"));
                    }
                }
            }
        };
        WorkloadIntent::from_store_bytes(&intent, FsPath::new("<conformance>"), None)
            .map_err(|error| production(format!("the declared intent does not decode: {error}")))?
            .spec_digest()
            .map_err(|error| production(format!("the declared intent has no digest: {error}")))
    }

    /// `ServiceVipView::assigned_vip`. While `serve` is down there is no live allocator: the
    /// durable allocator is read as the next boot reads it (`bulk_load` over the node's store).
    fn assigned_vip(&self, action: &'static str, digest: &ContentHash) -> Res<Option<ServiceVip>> {
        if let Some(ports) = self.ports() {
            return Ok(self.rt.block_on(async move { ports.assigned_vip(digest).await }));
        }
        let composed = self.composed.as_ref().ok_or_else(|| not_enabled(action, "no node"))?;
        let range = composed.config().vip_range;
        let store = Arc::clone(self.intent.lock().store());
        let allocator = self
            .rt
            .block_on(PersistentServiceVipAllocator::bulk_load(range, store))
            .map_err(|error| production(format!("the durable allocator does not load: {error}")))?;
        Ok(self.rt.block_on(async move { allocator.assigned_vip(digest).await }))
    }

    /// The Service's declared listener as the dataplane and the fact store key it.
    fn listener(vip: &ServiceVip) -> Res<(ServiceId, ServiceFrontend)> {
        let port = std::num::NonZeroU16::new(LISTENER_PORT).expect("a non-zero port");
        let frontend = ServiceFrontend::new(*vip, port, Proto::Tcp)
            .map_err(|error| production(format!("the VIP is not a V4 frontend: {error}")))?;
        Ok((ServiceId::derive(vip, port, Proto::Tcp, SERVICE_MAP_PURPOSE), frontend))
    }

    /// `ListenerFacts::fact_for` for the VIP's listener; absent while `serve` is down.
    fn fact_held(&self, vip: &ServiceVip) -> Res<bool> {
        let Some(ports) = self.ports() else { return Ok(false) };
        let (service_id, _) = Self::listener(vip)?;
        Ok(self.rt.block_on(async move { ports.fact_for(service_id).await }).is_some())
    }

    /// `ObservationStore::service_backends_rows`: a row with at least one backend.
    fn backends_held(&self, vip: &ServiceVip) -> Res<bool> {
        let (service_id, _) = Self::listener(vip)?;
        let obs = Arc::clone(&*self.obs.lock());
        let rows = self
            .rt
            .block_on(async move { obs.service_backends_rows(&service_id).await })
            .map_err(|error| production(format!("service_backends_rows: {error}")))?;
        Ok(rows.iter().any(|row| !row.backends.is_empty()))
    }

    /// `ProgrammedServiceView::programmed_fingerprint(frontend)` is `Some`. While `serve` is
    /// down the maps live on in the dataplane the node keeps (`SimDataplane`, the named arbiter).
    fn programmed(&self, vip: &ServiceVip) -> Res<bool> {
        let (_, frontend) = Self::listener(vip)?;
        let fingerprint = if let Some(ports) = self.ports() {
            self.rt.block_on(async move { ports.programmed_fingerprint(&frontend).await })
        } else {
            // conformance-lint: sim-arbiter-ok the dataplane's programmed maps are a driven-port fact the owner does not hold while it is down; Tier-3 pairing test crates/overdrive-dataplane/tests/integration/programmed_service_view_equivalence.rs
            let dataplane = Arc::clone(&self.dataplane);
            self.rt.block_on(async move {
                overdrive_core::traits::ProgrammedServiceView::programmed_fingerprint(
                    dataplane.as_ref(),
                    &frontend,
                )
                .await
            })
        };
        Ok(fingerprint
            .map_err(|error| production(format!("programmed_fingerprint: {error}")))?
            .is_some())
    }

    /// The declared Service's VIP is not held (`ServiceVipView::assigned_vip` is `None`).
    fn declared_vip_is_free(&self) -> bool {
        let Ok(Some(head)) = self.head("TickRelVip") else { return false };
        let Ok(digest) = self.declared_digest("TickRelVip", &head) else { return false };
        self.assigned_vip("TickRelVip", &digest).is_ok_and(|vip| vip.is_none())
    }

    /// `fr`, `vip`, `facts`, `backends` and `prog`. The Service's addresses and dataplane state
    /// are keyed by the declared spec's VIP: a head none holds none; otherwise the digest is read
    /// from the revision the head names.
    fn addresses(&self, head: Option<&WorkloadHead>) -> Res<Addresses> {
        let fr = self.frontend_held();
        let (vip, facts, backends, prog) = match head {
            None => (false, self.facts_through_port()?, false, false),
            Some(head) => {
                let digest = self.declared_digest("project", head)?;
                match self.assigned_vip("project", &digest)? {
                    None => (false, self.facts_through_port()?, false, false),
                    Some(vip) => (
                        true,
                        self.fact_held(&vip)?,
                        self.backends_held(&vip)?,
                        self.programmed(&vip)?,
                    ),
                }
            }
        };
        Ok(Addresses { fr, vip, facts, backends, prog })
    }

    /// The allocation ids production minted that the model has not labelled yet.
    fn fresh_allocs(&self, action: &'static str) -> Res<Vec<AllocationId>> {
        Ok(self
            .rows(action)?
            .into_iter()
            .map(|row| row.alloc_id)
            .filter(|id| !self.alloc_of.contains_key(id))
            .collect())
    }

    // ----- the process lifecycle -----------------------------------------------------------

    fn boot_process(&mut self) -> Res {
        self.boots += 1;
        // Free the node's intent file: the read handle of a down process must not hold it.
        *self.intent.lock() = Arc::new(
            IntentStoreAdapter::open(&self.placeholder.path().join(format!("boot-{}", self.boots)))
                .map_err(|error| production(format!("placeholder intent store: {error}")))?,
        );
        let boots = self.boots;
        let gate = Arc::clone(&self.gate);
        let dataplane = Arc::clone(&self.dataplane);
        let gates = self.gates.clone();
        let node = self.node.as_ref().ok_or_else(|| not_enabled("Boot", "no node"))?;
        let composed = self.composed.as_ref().ok_or_else(|| not_enabled("Boot", "no node"))?;
        // Boot reclamation reads the rows before the first step: the loop runs while it boots.
        self.gates.set_all(true);
        // The boot's resync evaluation places a Declared workload with nothing live (the spec's `due`
        // after `Boot`): its dispatch holds the target at the row write until `WlPlaceWrite`.
        self.gates.place.set(false);
        let boot_fut = async {
            let clock = Arc::clone(&node.clock);
            let mut config = composed.config();
            config.tick_cadence = TICK;
            let mut boot = composed
                .boot_adapters(&config, Arc::new(TestGuestDnsFactory::default()))
                .map_err(|error| production(format!("open the node's stores: {error}")))?;
            boot.clock = Arc::clone(&clock) as Arc<dyn Clock>;
            boot.observation =
                Arc::new(GatedObs { inner: Arc::clone(&node.obs), gates: gates.clone() })
                    as Arc<dyn ObservationStore>;
            boot.vm_host_state = Arc::clone(&node.host)
                as Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>;
            boot.dataplane = Arc::new(GatedComposer {
                inner: TestDataplaneComposer::with_dataplane(
                    Arc::clone(&dataplane),
                    std::net::Ipv4Addr::LOCALHOST,
                ),
                dataplane: Arc::clone(&dataplane),
                gate: Arc::clone(&gates.dataplane),
            });
            // The pool the node supplies through `BootAdapters.volume_pool`, as production
            // supplies `LvmVolumePoolProbe`; the hand-built `VmDriver` below is over the same
            // `SimVolumeBacking`.
            boot.volume_pool = Arc::new(GatedPool {
                inner: SimVolumePoolProbe::composed(node.backing.clone()),
                gate: Arc::clone(&gates.reclaim),
            });
            let intent = Arc::new(ScriptedStore::over(
                Arc::clone(boot.stores.intent.store()),
                Arc::clone(&gates.complete),
                Arc::clone(&gates.vip_release),
            ));
            let intent_path = boot.stores.intent.path().to_path_buf();
            boot.stores.intent = IntentStoreAdapter::new(
                Arc::clone(&intent) as Arc<dyn IntentStore>,
                intent_path.clone(),
            );
            let view = Arc::new(IntentStoreAdapter::new(
                Arc::clone(&intent) as Arc<dyn IntentStore>,
                intent_path,
            ));

            let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as Arc<dyn Clock>);
            let root = node.root().join(format!("serve-{boots}"));
            tokio::fs::create_dir_all(&root).await.expect("per-process root");
            let beacon = Arc::new(SimBeaconIo::stepped(node.vmm.clone()));
            let intake = BeaconIntake::bind(
                Arc::clone(&beacon) as Arc<dyn BeaconIo>,
                VsockListenPort::KernelAssigned,
            )
            .await
            .expect("the sim beacon listener binds");
            let beacon_port = intake.bound_port();
            let guest_listener_board = Arc::new(overdrive_worker::GuestListenerBoard::new());
            let probe_runner = Arc::new(ProbeRunner::new(
                Arc::new(SimTcpProber::new()),
                Arc::new(SimHttpProber::new()),
                Arc::clone(&clock) as Arc<dyn Clock>,
                Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
                Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
                Arc::clone(&guest_listener_board)
                    as Arc<dyn overdrive_core::traits::GuestListenerReports>,
            ));
            let volumes = SimVolumePoolProbe::composed(node.backing.clone())
                .probe()
                .await
                .expect("the sim pool probe passes");
            let vmm = Arc::new(GatedVmm {
                inner: RecordingVmm { inner: node.vmm.clone(), host: Arc::clone(&node.host) },
                gate: Arc::clone(&gate),
            });
            let vm_driver = VmDriver::new(
                vmm as Arc<dyn Vmm>,
                Arc::clone(&clock) as Arc<dyn Clock>,
                Arc::new(SimCgroupFs::new()),
                Arc::new(SimCgroupAccounting::new()),
                probe_runner,
                wiring.gate(),
                VmHostLayout {
                    cgroup_root: root.join("cgroup"),
                    run_dir_root: root.join("run"),
                    clone_index_dir: root.join("clone-index"),
                    clone_staging_dir: root.join("clone-staging"),
                    arch: HostArch::X86_64,
                    confinement: VmConfinement::confined(
                        VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
                        1024,
                    ),
                },
                intake,
                guest_listener_board,
                volumes,
                Arc::new(overdrive_sim::SimVmHostState::new()),
                false,
            );
            let recorder = Arc::new(RecordingDriver {
                inner: vm_driver,
                launches: Mutex::new(BTreeMap::new()),
                hold_start: AtomicBool::new(false),
                start_gate: CreateGate::default(),
                end: Arc::clone(&gates.end),
            });
            let operator_config_dir = config.operator_config_dir.clone();
            let server = run_server_with_obs_and_driver(
                config,
                boot,
                Arc::clone(&recorder) as Arc<dyn ProductionDriver>,
                shared_guest_network_owner(),
                wiring,
            )
            .await
            .map_err(|error| production(format!("the production boot: {error}")))?;
            let bound = server.local_addr().await.expect("server bound address");
            Ok::<_, StepError>(Process {
                server,
                client: client_trusting(&read_ca_from_trust_triple(&operator_config_dir)),
                base: format!("https://localhost:{}", bound.port()),
                intent,
                view,
                beacon,
                beacon_port,
                recorder,
            })
        };
        // Boot reclamation kills each stray VMM through the node's gated host, which holds every
        // kill until the driver grants it (the spec's `Boot` carries the kills: its post-state has
        // the strays dead). The driver grants them while the boot runs, and a boot that does not
        // return within the settle bound fails the step instead of hanging the test.
        let host = Arc::clone(&node.host);
        let vmm = node.vmm.clone();
        let process = self.rt.block_on(async move {
            tokio::pin!(boot_fut);
            let deadline = tokio::time::Instant::now() + SETTLE_BOUND;
            loop {
                tokio::select! {
                    booted = &mut boot_fut => break booted,
                    () = tokio::time::sleep(Duration::from_millis(1)) => {
                        for pid in host.kills_requested() {
                            if vmm.is_live(pid) {
                                host.grant_kill(pid);
                            }
                        }
                        if tokio::time::Instant::now() > deadline {
                            break Err(StepError::Unsettled(
                                "Boot: the production boot did not complete: boot reclamation did not return within the settle bound".to_owned(),
                            ));
                        }
                    }
                }
            }
        });
        self.gates.set_all(false);
        let process = process?;
        *self.intent.lock() = Arc::clone(&process.view);
        self.process = Some(process);
        Ok(())
    }

    /// The `serve` process dies: its tasks, handles and parked requests go with it; its VMMs
    /// survive as strays.
    fn crash_process(&mut self) -> Res {
        self.held.clear();
        self.gate.clear();
        let down = self.placeholder.path().join(format!("down-{}", self.boots));
        *self.intent.lock() = Arc::new(
            IntentStoreAdapter::open(&down)
                .map_err(|error| production(format!("placeholder intent store: {error}")))?,
        );
        if let Some(process) = self.process.take() {
            process.intent.dead.store(true, Ordering::SeqCst);
            let Process { server, .. } = process;
            let _residue = self.rt.block_on(server.kill_for_test());
        }
        // The process released the node's file with its handles: read it through a fresh handle.
        // The aborted connection tasks drop their handler futures (and with them the process's
        // store handles) only when the runtime next polls them, so the runtime is driven until
        // the dead process has let the file go, within the settle bound.
        if let Some(composed) = &self.composed {
            let deadline = std::time::Instant::now() + SETTLE_BOUND;
            let reopened = loop {
                match IntentStoreAdapter::open(&composed.config().data_dir) {
                    Ok(adapter) => break Ok(adapter),
                    Err(error) if std::time::Instant::now() > deadline => break Err(error),
                    Err(_) => self.pump(),
                }
            };
            *self.intent.lock() =
                Arc::new(reopened.map_err(|error| {
                    production(format!("reopen the node's intent store: {error}"))
                })?);
        }
        Ok(())
    }

    // ----- operator requests -----------------------------------------------------------------

    fn spawn_request(
        &self,
        action: &'static str,
        request: impl FnOnce(&reqwest::Client, &str) -> reqwest::RequestBuilder,
    ) -> Res<JoinHandle<Reply>> {
        let process = self.process(action)?;
        let builder = request(&process.client, &process.base);
        Ok(self.rt.spawn(async move {
            let response = builder.send().await.expect("the request reaches the public API");
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            Reply { status, body }
        }))
    }

    /// Starts an operator request and parks it at its guarded commit (the spec's `*Read`).
    fn read_op(
        &mut self,
        action: &'static str,
        class: i64,
        request: impl FnOnce(&reqwest::Client, &str) -> reqwest::RequestBuilder,
    ) -> Res {
        let process = self.process(action)?;
        let intent = Arc::clone(&process.intent);
        intent.arm_park.store(true, Ordering::SeqCst);
        let reply = self.spawn_request(action, request)?;
        self.settle("the handler reaches its guarded commit and parks", |_| {
            !intent.parked.lock().is_empty()
        })
        .map_err(|_| {
            StepError::Unsettled(format!(
                "{action}: the handler did not reach a guarded commit (a transaction holding a Require)"
            ))
        })?;
        let park = intent.parked.lock().remove(0);
        self.held.insert(class, Held { reply, park, post: None });
        Ok(())
    }

    fn take_held(&mut self, action: &'static str, class: i64) -> Res<Held> {
        self.held.remove(&class).ok_or_else(|| not_enabled(action, "no handler read the head"))
    }

    fn join(&self, action: &'static str, reply: JoinHandle<Reply>) -> Res<Reply> {
        self.settle("the handler's response", |_| reply.is_finished())
            .map_err(|_| StepError::Unsettled(format!("{action}: the handler never answered")))?;
        self.rt.block_on(reply).map_err(|error| production(format!("{action}: {error}")))
    }

    /// `*Commit`: the held request's guarded transaction runs; the handler answers 2xx.
    fn commit_op(&mut self, action: &'static str, class: i64) -> Res {
        let held = self.take_held(action, class)?;
        held.park.release();
        let reply = self.join(action, held.reply)?;
        if reply.ok() {
            Ok(())
        } else {
            Err(production(format!("{action}: {} {}", reply.status, reply.body)))
        }
    }

    /// `*Conflict`: the held request's guarded transaction runs against a moved head: 409, no write.
    fn conflict_op(&mut self, action: &'static str, class: i64) -> Res {
        let held = self.take_held(action, class)?;
        held.park.release();
        let reply = self.join(action, held.reply)?;
        if reply.status == 409 {
            Ok(())
        } else {
            Err(production(format!(
                "{action}: the guarded commit must conflict with 409, got {} {}",
                reply.status, reply.body
            )))
        }
    }

    fn create_read(&mut self, sp: i64) -> Res {
        let root = self.node("CreateRead")?.root().display().to_string();
        let body = declaration(sp, &root);
        let head = self.head("CreateRead")?;
        self.pre_create = Some(self.addresses(head.as_ref())?);
        self.spec = sp;
        self.read_op("CreateRead", K_CR, move |client, base| {
            client.post(format!("{base}/v1/workloads")).json(&body)
        })
    }

    fn stop_read(&mut self) -> Res {
        self.read_op("StopRead", K_ST, |client, base| {
            client.post(format!("{base}/v1/workloads/{WORKLOAD}/stop"))
        })
    }

    fn restart_read(&mut self) -> Res {
        self.read_op("RestartRead", K_RS, |client, base| {
            client.post(format!("{base}/v1/workloads/{WORKLOAD}/restart"))
        })
    }

    fn delete_read(&mut self, vol: bool) -> Res {
        self.read_op("DeleteRead", K_DEL, move |client, base| {
            client
                .delete(format!("{base}/v1/workloads/{WORKLOAD}?volumes={vol}"))
                .header("Accept", "application/json")
        })
    }

    /// `DeleteCommit`: the guarded transaction commits and the head leaves `Declared`; the
    /// intent-store port holds the transaction's return, so the handler (one `DELETE` call) has
    /// not yet reached its lane supersession. `DeleteSupersede` releases it.
    fn delete_commit(&mut self) -> Res {
        let process = self.process("DeleteCommit")?;
        let intent = Arc::clone(&process.intent);
        let mut held = self.take_held("DeleteCommit", K_DEL)?;
        intent.arm_post.store(true, Ordering::SeqCst);
        held.park.release();
        self.settle("the delete commits and its return is held at the intent-store port", |_| {
            !intent.parked_post.lock().is_empty()
        })
        .map_err(|_| {
            StepError::Unsettled(
                "DeleteCommit: the delete handler's guarded transaction did not commit".to_owned(),
            )
        })?;
        held.post = Some(intent.parked_post.lock().remove(0));
        self.held.insert(K_DEL, held);
        Ok(())
    }

    /// The handler's `supersede_workload_lane` call (the spec's `laneSupersede`): delete raises it in
    /// `DeleteSupersede`, stop and restart right after their commit (`lane_commit`). The driver's side of
    /// it is the same for all three, so it is written once.
    fn supersede_lane(&mut self, action: &'static str) -> Res {
        if self.gates.place.is_parked() {
            self.place_superseded = true;
        }
        // A launch held before its first effect has begun nothing: letting it go lets production
        // read the raised signal at its first boundary and abandon (the hold is the driver's
        // stand-in for the lane's wait before its first effect).
        let recorder = Arc::clone(&self.process(action)?.recorder);
        for (alloc, a) in &self.alloc_of {
            if !self.past_ensure.lock().contains(a) && recorder.start_gate.is_parked(alloc) {
                recorder.start_gate.release(alloc);
            }
        }
        // A launch past its ensure with no VMM yet is mid-create: its create runs to its end
        // (ADR-0334) and the boot wait then observes the signal (the spec's `LP_SUP`, read by
        // `VmmSpawn`).
        let node = self.node(action)?;
        for (alloc, a) in &self.alloc_of {
            if self.past_ensure.lock().contains(a) && node.host.pids_of(alloc).is_empty() {
                self.superseded.lock().insert(*a);
            }
        }
        // The handler's wake enqueues the reconciler's evaluation. Its effects (ending the
        // allocation, completing the deletion) wait at their gates for the steps that own them
        // (`WlEnd`, `TickComplete`), so nothing of it lands before this step is projected.
        // The lane's supersession is the one effect of this step itself: a launch that has not
        // begun its effect abandons at its next step boundary, and a launch at the guest-boot wait
        // (VMM spawned) observes the signal there and ends (ADR-0334 / ADR-0355: row ended, VMM
        // killed), which production reaches after the handler has answered. A launch mid-create
        // stays `Pending` until `VmmSpawn`, so the step ends when no other allocation is left
        // `Pending`.
        self.settle(
            "an in-flight launch before its create ends or is mid-create (no other allocation is left Pending)",
            |driver| {
                driver.rows(action).is_ok_and(|rows| {
                    let mid_create = driver.superseded.lock();
                    rows.iter().all(|row| {
                        row.state != AllocState::Pending
                            || driver.alloc_of.get(&row.alloc_id).is_some_and(|a| mid_create.contains(a))
                    })
                })
            },
        )?;
        Ok(())
    }

    /// `StopCommit` / `RestartCommit`: the guarded commit runs and the handler raises the lane's
    /// supersession before it answers.
    fn lane_commit(&mut self, action: &'static str, class: i64) -> Res {
        self.commit_op(action, class)?;
        self.supersede_lane(action)
    }

    /// `DeleteSupersede`: the held return is released; the handler raises the lane's supersession
    /// and answers `accepted`.
    fn delete_supersede(&mut self) -> Res {
        let held = self.take_held("DeleteSupersede", K_DEL)?;
        let post = held
            .post
            .ok_or_else(|| not_enabled("DeleteSupersede", "the delete has not committed"))?;
        post.release();
        let reply = self.join("DeleteSupersede", held.reply)?;
        self.supersede_lane("DeleteSupersede")?;
        if reply.ok() && reply.body.contains("accepted") {
            Ok(())
        } else {
            Err(production(format!(
                "workload delete route did not accept the request: {} {}",
                reply.status, reply.body
            )))
        }
    }

    // ----- placement and launch ----------------------------------------------------------------

    /// `WlPlace`: the placement evaluation is admitted and runs up to its `StartAllocation`
    /// dispatch; the `Pending` row write inside the dispatch is parked at the observation port
    /// (`GatedObs`), so the evaluation holds the target as production does. The create's commit
    /// already woke the loop, so the dispatch may be in flight before this step: it then has
    /// begun.
    fn wl_place(&mut self) -> Res {
        // Every launch holds before its first effect (its ensure, or its `Vmm::create` when it
        // declares no volume) until the step that owns it: `LaunchEnsure` / `VmmSpawn`, or the
        // delete's supersession, which lets the launch observe the signal at its first boundary.
        let process = self.process("WlPlace")?;
        process.recorder.hold_start.store(true, Ordering::SeqCst);
        self.tick_until("WlPlace", "the loop begins a placement dispatch", |driver| {
            driver.gates.place.is_parked()
        })
    }

    /// `WlPlaceWrite`: the parked row write is released and the step waits until the row reads
    /// `Pending` (or ended, when a delete, stop or restart superseded the lane during the dispatch).
    fn wl_place_write(&mut self) -> Res {
        self.process("WlPlaceWrite")?;
        if !self.gates.place.is_parked() {
            return Err(not_enabled("WlPlaceWrite", "no placement dispatch is in flight"));
        }
        self.gates.place.set(true);
        let written = self.settle("the dispatch writes the allocation's row", |driver| {
            driver.fresh_allocs("WlPlaceWrite").is_ok_and(|fresh| !fresh.is_empty())
        });
        self.gates.place.set(false);
        written.map_err(|error| production(format!("WlPlaceWrite: {error}")))?;
        let mut fresh = self.fresh_allocs("WlPlaceWrite")?;
        if fresh.len() != 1 {
            return Err(StepError::NoPreImage(format!(
                "placement minted {} allocations in one step",
                fresh.len()
            )));
        }
        let alloc = fresh.remove(0);
        // The dispatch reserved its index before the row (the spec's `nxt - 1`): the model index is
        // the production index in the allocation's id plus one, so an index a dropped dispatch
        // reserved without a row is skipped here exactly as production skips it.
        let index = alloc
            .to_string()
            .rsplit('-')
            .next()
            .and_then(|tail| tail.parse::<i64>().ok())
            .ok_or_else(|| {
                production(format!("WlPlaceWrite: allocation id {alloc} has no index"))
            })?
            + 1;
        self.alloc_of.insert(alloc.clone(), index);
        if std::mem::take(&mut self.place_superseded) {
            // The lane's signal was raised during the dispatch: the launch abandons at its first
            // boundary, so the held launch is let go and the row ends.
            let recorder = Arc::clone(&self.process("WlPlaceWrite")?.recorder);
            self.settle("the superseded launch ends", |driver| {
                if recorder.start_gate.is_parked(&alloc) {
                    recorder.start_gate.release(&alloc);
                }
                driver.state_of(index).is_some_and(|state| state != AllocState::Pending)
            })
            .map_err(|error| production(format!("WlPlaceWrite: {error}")))?;
        }
        Ok(())
    }

    fn launch_ensure(&self, a: i64) -> Res {
        if !self.has_volume() {
            return Err(not_enabled("LaunchEnsure", "the spec declares no volume"));
        }
        let alloc = self
            .alloc_id(a)
            .ok_or_else(|| not_enabled("LaunchEnsure", format!("{a} has no allocation")))?;
        let recorder = Arc::clone(&self.process("LaunchEnsure")?.recorder);
        self.settle("the launch parks before its ensure", |_| {
            recorder.start_gate.is_parked(&alloc)
        })
        .map_err(|_| {
            not_enabled("LaunchEnsure", format!("{a}'s launch is not before its ensure"))
        })?;
        recorder.start_gate.release(&alloc);
        self.past_ensure.lock().insert(a);
        self.settle("the launch's ensure activates the volume", |driver| {
            matches!(driver.claim("LaunchEnsure"), Ok(Ok(ClaimState::Held | ClaimState::Free)))
        })
        .map_err(|error| production(format!("LaunchEnsure({a}): {error}")))
    }

    fn vmm_spawn(&self, a: i64) -> Res {
        let alloc = self
            .alloc_id(a)
            .ok_or_else(|| not_enabled("VmmSpawn", format!("{a} has no allocation")))?;
        let node = self.node("VmmSpawn")?;
        if !self.has_volume() {
            // A volume-less launch has no effect before its create: the held launch proceeds to it.
            let recorder = Arc::clone(&self.process("VmmSpawn")?.recorder);
            if recorder.start_gate.is_parked(&alloc) {
                recorder.start_gate.release(&alloc);
            }
        }
        self.tick_until("VmmSpawn", "the launch's Vmm::create parks at the gate", |driver| {
            driver.gate.is_parked(&alloc)
        })?;
        self.gate.release(&alloc);
        self.past_ensure.lock().insert(a);
        let superseded = self.superseded.lock().contains(&a);
        self.settle("the parked create proceeds and the VMM exists", |driver| {
            // Waiting for the released `create` to reach the recording `Vmm` double; not a projection.
            // A superseded launch's boot wait observes the signal and ends the row (VMM killed).
            if superseded {
                driver.row_is(a, &[AllocState::Terminated, AllocState::Failed])
            } else {
                driver.node.as_ref().is_some_and(|node| !node.host.pids_of(&alloc).is_empty())
            }
        })?;
        if self.has_volume() {
            // The VMM's open of the device takes the kernel claim (`SimVmm::create` does not touch the pool).
            node.backing.hold_claim(&workload_id());
        }
        self.pump();
        Ok(())
    }

    /// `LaunchDeadline`: a launch at the guest-boot wait (VMM spawned, guest not ready, no
    /// supersession) reaches `VM_BOOT_DEADLINE`, read from the injected clock; the launch fails
    /// and its row ends. A launch whose create the driver still holds is not at the boot wait.
    fn launch_deadline(&self, a: i64) -> Res {
        let alloc = self
            .alloc_id(a)
            .ok_or_else(|| not_enabled("LaunchDeadline", format!("{a} has no allocation")))?;
        if !self.past_ensure.lock().contains(&a)
            || !self.row_is(a, &[AllocState::Pending])
            || self.gate.is_parked(&alloc)
        {
            return Err(not_enabled(
                "LaunchDeadline",
                format!("{a}'s launch is not at its guest-boot wait"),
            ));
        }
        self.advance(
            "LaunchDeadline",
            (|d: &Self| d.row_is(a, &[AllocState::Pending]), "the row is not Pending"),
            (
                |d: &Self| d.row_is(a, &[AllocState::Terminated, AllocState::Failed]),
                "the launch's deadline ends its row",
            ),
        )
    }

    fn guest_ready(&mut self, a: i64) -> Res {
        let alloc = self
            .alloc_id(a)
            .ok_or_else(|| not_enabled("GuestReady", format!("{a} has no allocation")))?;
        let node = self.node("GuestReady")?;
        let pid = node
            .host
            .pids_of(&alloc)
            .into_iter()
            .next()
            .ok_or_else(|| not_enabled("GuestReady", format!("{a} has no VMM")))?;
        self.next_beacon_port += 1;
        let port = self.next_beacon_port;
        let process = self.process("GuestReady")?;
        let (cid, launch) =
            process.recorder.launches.lock().get(&alloc).copied().ok_or_else(|| {
                not_enabled("GuestReady", format!("{alloc} was started without a transport"))
            })?;
        let key = BeaconConnKey { peer_cid: cid, peer_port: VsockPort::new(port) };
        let ready = format!("READY pid=1 port={} launch={launch}", process.beacon_port);
        process
            .beacon
            .queue_connection(key, pid, &[ready.as_str()])
            .map_err(|error| production(format!("the guest's beacon: {error}")))?;
        process.beacon.release_accept();
        self.settle("the beacon connection is accepted", |driver| {
            driver.process.as_ref().is_some_and(|process| process.beacon.release_read(key))
        })?;
        self.tick_until("GuestReady", "the shim writes Running", |driver| {
            driver.state_of(a) == Some(AllocState::Running)
        })
    }

    // ----- the staged teardown (the convergence loop) -----------------------------------------

    /// A step whose guard production must show: the guard is checked first (a guard production
    /// does not show is `not enabled`, never a silent pass), then the injected clock advances at
    /// least one tick, and the step ends when the observable it names holds. A step never
    /// succeeds in zero ticks.
    fn advance(
        &self,
        action: &'static str,
        guard: (impl Fn(&Self) -> bool, &str),
        observable: (impl Fn(&Self) -> bool, &str),
    ) -> Res {
        let (enabled, why) = guard;
        if !enabled(self) {
            return Err(not_enabled(action, why));
        }
        let (done, what) = observable;
        for _ in 0..MAX_TICKS {
            self.tick(action)?;
            if done(self) {
                return Ok(());
            }
        }
        Err(StepError::Unsettled(format!("{action}: {what} within {MAX_TICKS} ticks")))
    }

    /// The declared Service's VIP while the allocator holds it. A held VIP is remembered as a
    /// lookup key only (see `fact_vip`); no projected value comes from the memory.
    fn held_vip(&self) -> Option<ServiceVip> {
        let head = self.head("vip").ok().flatten()?;
        let digest = self.declared_digest("vip", &head).ok()?;
        let vip = self.assigned_vip("vip", &digest).ok().flatten();
        if let Some(vip) = vip {
            *self.last_vip.lock() = Some(vip);
        }
        vip
    }

    /// The key the listener-fact port is read with: the held VIP, else the last VIP the allocator
    /// held. The spec lets the VIP be held while the facts are gone, and a release that left a
    /// fact held after the VIP was freed (the ordering DD-6 forbids) must still read as a held
    /// fact, so the fact is read through the port, never inferred from the VIP.
    fn fact_vip(&self) -> Option<ServiceVip> {
        self.held_vip().or_else(|| *self.last_vip.lock())
    }

    fn vip_held(&self) -> bool {
        self.held_vip().is_some()
    }

    fn prog_held(&self) -> bool {
        self.held_vip().is_some_and(|vip| self.programmed(&vip).unwrap_or(false))
    }

    fn facts_held(&self) -> bool {
        self.fact_vip().is_some_and(|vip| self.fact_held(&vip).unwrap_or(false))
    }

    /// The listener facts as the port reports them, keyed by `fact_vip`; false with no key.
    fn facts_through_port(&self) -> Res<bool> {
        self.fact_vip().map_or(Ok(false), |vip| self.fact_held(&vip))
    }

    fn backends_now(&self) -> bool {
        self.held_vip().is_some_and(|vip| self.backends_held(&vip).unwrap_or(false))
    }

    fn row_is(&self, a: i64, want: &[AllocState]) -> bool {
        self.state_of(a).is_some_and(|state| want.contains(&state))
    }

    fn head_is(&self, phase: &str) -> bool {
        self.head("head").ok().flatten().is_some_and(|head| head.phase.as_str() == phase)
    }

    fn present(&self) -> bool {
        matches!(self.presence("presence"), Ok(VolumePresence::Present))
    }

    fn wl_end(&self, a: i64) -> Res {
        self.advance(
            "WlEnd",
            (|d: &Self| d.row_is(a, &[AllocState::Running]), "the row is not Running"),
            (
                |d: &Self| d.row_is(a, &[AllocState::Terminated, AllocState::Failed]),
                "the Deleting branch stops the Running row and it ends",
            ),
        )
    }

    fn hydrator_program(&self) -> Res {
        self.advance(
            "HydratorProgram",
            (
                |d: &Self| d.backends_now() && d.facts_held() && !d.prog_held(),
                "the dataplane already programs the frontend, or the service has no backend row or listener fact",
            ),
            (|d: &Self| d.prog_held(), "the hydrator programs the frontend"),
        )
    }

    fn hydrator_purge(&self) -> Res {
        self.advance(
            "HydratorPurge",
            (
                |d: &Self| d.prog_held() && !d.backends_now() && d.facts_held(),
                "the dataplane does not program the frontend, backends remain, or the listener fact is gone",
            ),
            (|d: &Self| !d.prog_held(), "the hydrator purges the frontend"),
        )
    }

    fn tick_rel_frontend(&self) -> Res {
        self.advance(
            "TickRelFrontend",
            (
                |d: &Self| d.facts_held() || d.frontend_held(),
                "neither a listener fact nor the frontend address is held",
            ),
            (
                |d: &Self| !d.facts_held() && !d.frontend_held(),
                "the listener facts are removed and the frontend address is released",
            ),
        )
    }

    fn tick_rel_vip(&self) -> Res {
        self.advance(
            "TickRelVip",
            (
                |d: &Self| d.vip_held() && !d.facts_held() && !d.frontend_held(),
                "the allocator does not hold the VIP, or a listener fact or the frontend address is still held (the VIP is released last)",
            ),
            (|d: &Self| d.declared_vip_is_free(), "the allocator reports the VIP free"),
        )
    }

    /// The phase the Sim's gated `reclaim` is parked after (`None`: none in flight).
    fn reclaim_parked(&self) -> Option<ReclaimPhase> {
        self.node.as_ref().and_then(|node| node.backing.reclaim_parked_at(&workload_id()))
    }

    /// One spec step of the reclaim: the guard, then release exactly one phase and wait for the
    /// park after the next one.
    fn reclaim_phase(
        &self,
        action: &'static str,
        guard: (impl Fn(&Self) -> bool, &str),
        parks_after: ReclaimPhase,
    ) -> Res {
        let (enabled, why) = guard;
        if !enabled(self) {
            return Err(not_enabled(action, why));
        }
        self.node(action)?.backing.release_reclaim_phase(&workload_id());
        self.settle(&format!("the reclaim parks after {parks_after:?}"), |d| {
            d.reclaim_parked() == Some(parks_after)
        })
    }

    /// `ReclaimBegin`: the guard (the head is Deleting, the volume is present, no reclaim in
    /// flight), then ticks until the planner's reclaim is called and parked after `Begun`. When
    /// the frontend release is enabled on that tick (the purge landed and a listener fact or `F`
    /// is held), the planner emits `ReleaseServiceFrontend` together with the reclaim, so the
    /// same step ends with both gone; otherwise the facts and `F` are left as they were.
    fn reclaim_begin(&self) -> Res {
        let together = self.release_enabled();
        self.advance(
            "ReclaimBegin",
            (
                |d: &Self| d.head_is("deleting") && d.present() && d.reclaim_parked().is_none(),
                "the head is not Deleting, the pool does not report the volume present, or a reclaim is in flight",
            ),
            (
                move |d: &Self| {
                    d.reclaim_parked() == Some(ReclaimPhase::Begun)
                        && (!together || (!d.facts_held() && !d.frontend_held()))
                },
                "the planner emits the reclaim, it parks after Begun, and the frontend release it was enabled with lands",
            ),
        )
    }

    /// The spec's `relGate and (facts or fr)`: the head is Deleting, the frontend purge landed
    /// (no backend row, nothing programmed), and a listener fact or `F` is held.
    fn release_enabled(&self) -> bool {
        self.head_is("deleting")
            && !self.prog_held()
            && !self.backends_now()
            && (self.facts_held() || self.frontend_held())
    }

    fn reclaim_claim(&self) -> Res {
        self.reclaim_phase(
            "ReclaimClaim",
            (
                |d: &Self| {
                    d.reclaim_parked() == Some(ReclaimPhase::Begun)
                        && d.present()
                        && d.claim_is(ClaimState::Free)
                },
                "no reclaim is parked after Begun, the volume is absent, or its claim is not free",
            ),
            ReclaimPhase::Claimed,
        )?;
        self.expect_claim(
            "ReclaimClaim",
            ClaimState::Held,
            "the reclaimer holds the exclusive claim",
        )
    }

    /// `Err(Held)`: released from `Begun` with another opener holding the claim, the call ends
    /// with nothing zeroed or removed; the claim is still held and the volume present.
    fn reclaim_held(&self) -> Res {
        let guard = |d: &Self| {
            d.reclaim_parked() == Some(ReclaimPhase::Begun)
                && d.present()
                && d.claim_is(ClaimState::Held)
        };
        if !guard(self) {
            return Err(not_enabled(
                "ReclaimHeld",
                "no reclaim is parked after Begun, the volume is absent, or its claim is not held by another opener",
            ));
        }
        self.node("ReclaimHeld")?.backing.release_reclaim_phase(&workload_id());
        self.settle("the refused reclaim ends", |d| d.reclaim_parked().is_none())?;
        if self.present() && self.claim_is(ClaimState::Held) {
            Ok(())
        } else {
            Err(production(
                "a reclaim refused with Held must leave the claim held and the volume present",
            ))
        }
    }

    /// The zero pass writes blocks no production port reads (the Tier-3 read-back is its
    /// observable, and the model's `dirty` is model-only): the step's observable is the park
    /// after `Zeroed` with the claim still held.
    fn reclaim_zero(&self) -> Res {
        self.reclaim_phase(
            "ReclaimZero",
            (
                |d: &Self| {
                    d.reclaim_parked() == Some(ReclaimPhase::Claimed)
                        && d.claim_is(ClaimState::Held)
                },
                "no reclaim is parked after Claimed, or the reclaimer does not hold the claim",
            ),
            ReclaimPhase::Zeroed,
        )?;
        self.expect_claim("ReclaimZero", ClaimState::Held, "the claim is held across the zero pass")
    }

    fn reclaim_release(&self) -> Res {
        self.reclaim_phase(
            "ReclaimRelease",
            (
                |d: &Self| {
                    d.reclaim_parked() == Some(ReclaimPhase::Zeroed) && d.claim_is(ClaimState::Held)
                },
                "no reclaim is parked after Zeroed, or the claim is not held",
            ),
            ReclaimPhase::Released,
        )?;
        self.expect_claim("ReclaimRelease", ClaimState::Free, "the reclaimer releases the claim")
    }

    fn reclaim_remove(&self) -> Res {
        let guard = |d: &Self| d.reclaim_parked() == Some(ReclaimPhase::Released) && d.present();
        if !guard(self) {
            return Err(not_enabled(
                "ReclaimRemove",
                "no reclaim is parked after Released, or the pool does not report the volume present",
            ));
        }
        self.node("ReclaimRemove")?.backing.release_reclaim_phase(&workload_id());
        self.settle("the pool reports the volume absent", |d| {
            matches!(d.presence("presence"), Ok(VolumePresence::Absent))
        })
    }

    /// The claim now reads `want`, or the step fails as a production mismatch.
    fn expect_claim(&self, action: &'static str, want: ClaimState, what: &str) -> Res {
        if self.claim_is(want) {
            Ok(())
        } else {
            Err(production(format!("{action}: {what}: the claim does not read {want:?}")))
        }
    }

    fn service_sync(&self) -> Res {
        let before = self.backends_now();
        self.advance(
            "ServiceSync",
            (|d: &Self| d.vip_held(), "the allocator does not hold the Service's VIP"),
            (move |d: &Self| d.backends_now() != before, "the backend row's membership changes"),
        )
    }

    fn tick_rel_vip_fail(&self) -> Res {
        let process = self.process("TickRelVipFail")?;
        if !self.vip_held() || self.facts_held() || self.frontend_held() {
            return Err(not_enabled(
                "TickRelVipFail",
                "the allocator does not hold the VIP, or a listener fact or the frontend address is still held (the VIP is released last)",
            ));
        }
        let intent = Arc::clone(&process.intent);
        let before = intent.failed_deletes.load(Ordering::SeqCst);
        intent.fail_deletes.store(true, Ordering::SeqCst);
        let outcome =
            self.tick_until("TickRelVipFail", "the allocator write is attempted and fails", |_| {
                intent.failed_deletes.load(Ordering::SeqCst) > before
            });
        intent.fail_deletes.store(false, Ordering::SeqCst);
        outcome
    }

    fn claim_is(&self, want: ClaimState) -> bool {
        matches!(self.claim("claim"), Ok(Ok(state)) if state == want)
    }

    /// `lvremove` is killed after the claim is released: the failed command leaves the volume
    /// present and inactive (a reclaim parked after `Released`, the removal fails).
    fn lv_kill(&self) -> Res {
        if self.reclaim_parked() != Some(ReclaimPhase::Released) || !self.present() {
            return Err(not_enabled(
                "LvKill",
                "no reclaim is parked after Released, or the pool does not report the volume present",
            ));
        }
        let backing = &self.node("LvKill")?.backing;
        backing.fail_next_command();
        backing.release_reclaim_phase(&workload_id());
        // The release un-parks the call before its removal runs, so the reclaim reads as not
        // parked while the removal is still to come; the killed removal leaves the volume with no
        // device node, which the claim read reports. `presence` is read only afterwards: it
        // would consume the armed failure the removal is waiting for.
        self.settle("the failed removal ends the reclaim", |d| {
            d.reclaim_parked().is_none()
                && matches!(d.claim("LvKill"), Ok(Err(VolumeBackingError::NotFound { .. })))
        })?;
        let present = self.present();
        let claim = self.claim("LvKill");
        if present && matches!(claim, Ok(Err(VolumeBackingError::NotFound { .. }))) {
            Ok(())
        } else {
            Err(production(format!(
                "a killed lvremove must leave the volume present and inactive (no device node): present={present}, claim={claim:?}"
            )))
        }
    }

    fn tick_complete(&self) -> Res {
        self.advance(
            "TickComplete",
            (|d: &Self| d.head_is("deleting"), "the head is not Deleting"),
            (|d: &Self| d.head_is("deleted"), "the head reads Deleted"),
        )
    }

    /// `GuestWrite` has no owner port (the dirty bit is a guest fact, model-only), so the step
    /// moves nothing in production. It is intentionally not a silent pass: the action's guard
    /// (a VMM holds the kernel claim on a present volume) is checked against the claim
    /// arbiter, and a claim that is not held fails the step as `not enabled: GuestWrite`.
    fn guest_write(&self) -> Res {
        match self.claim("GuestWrite")? {
            Ok(ClaimState::Held) => Ok(()),
            other => Err(not_enabled(
                "GuestWrite",
                format!("the kernel claim is {other:?}, not held by a VMM"),
            )),
        }
    }

    fn drain(&self) -> Res {
        self.node("Drain")?.backing.drain(&workload_id());
        self.pump();
        Ok(())
    }

    fn init(&mut self) -> Res {
        self.crash_process()?;
        self.alloc_of.clear();
        self.past_ensure.lock().clear();
        self.superseded.lock().clear();
        self.held.clear();
        self.pre_create = None;
        self.spec = 0;
        self.boots = 0;
        let node = VolumeNode::new();
        // Every reclaim of the workload parks after each phase until the driver steps it.
        node.backing.step_reclaim(&workload_id());
        *self.last_vip.lock() = None;
        self.dataplane = Arc::new(SimDataplane::new());
        *self.obs.lock() = Arc::clone(&node.obs) as Arc<dyn ObservationStore>;
        self.node = Some(node);
        self.composed = Some(ComposedNode::fresh());
        self.boot_process()
    }

    fn cp_crash(&mut self) -> Res {
        self.place_superseded = false;
        self.crash_process()
    }

    /// `Boot`: the new process comes up and its boot resync evaluation runs to quiescence for the
    /// frontend release. When the spec's `relGate and (facts or fr)` holds after the rebuild (the
    /// head is Deleting, nothing is programmed, no backend row, a listener fact or `F` is held),
    /// the boot evaluation releases both on its own; the step waits, by ticking the owner, until
    /// both are gone. Otherwise the facts and `F` are left as the rebuild produced them.
    fn boot(&mut self) -> Res {
        self.boot_process()?;
        if self.release_enabled() {
            self.tick_until(
                "Boot",
                "the boot evaluation releases the listener facts and the frontend address",
                |d| !d.facts_held() && !d.frontend_held(),
            )?;
        }
        Ok(())
    }
}

impl Driver for WdDriver {
    type State = WdState;

    fn config() -> Config {
        Config { state: &[], nondet: &["wd_conf::workload_deletion::conf_step"] }
    }

    fn step(&mut self, step: &Step) -> Result {
        self.step_no += 1;
        let n = self.step_no;
        let run = self.run;
        switch!(step {
            Init => Self::at(run, n, "Init", self.init())?,
            CreateRead(sp: i64) => Self::at(run, n, "CreateRead", self.create_read(sp))?,
            CreateCommit => Self::at(run, n, "CreateCommit", self.commit_op("CreateCommit", K_CR))?,
            CreateConflict => Self::at(run, n, "CreateConflict", self.conflict_op("CreateConflict", K_CR))?,
            StopRead => Self::at(run, n, "StopRead", self.stop_read())?,
            StopCommit => Self::at(run, n, "StopCommit", self.lane_commit("StopCommit", K_ST))?,
            StopConflict => Self::at(run, n, "StopConflict", self.conflict_op("StopConflict", K_ST))?,
            RestartRead => Self::at(run, n, "RestartRead", self.restart_read())?,
            RestartCommit => Self::at(run, n, "RestartCommit", self.lane_commit("RestartCommit", K_RS))?,
            RestartConflict => {
                Self::at(run, n, "RestartConflict", self.conflict_op("RestartConflict", K_RS))?;
            }
            DeleteRead(vol: bool) => Self::at(run, n, "DeleteRead", self.delete_read(vol))?,
            DeleteCommit => Self::at(run, n, "DeleteCommit", self.delete_commit())?,
            DeleteConflict => Self::at(run, n, "DeleteConflict", self.conflict_op("DeleteConflict", K_DEL))?,
            DeleteSupersede => Self::at(run, n, "DeleteSupersede", self.delete_supersede())?,
            WlPlace => Self::at(run, n, "WlPlace", self.wl_place())?,
            WlPlaceWrite => Self::at(run, n, "WlPlaceWrite", self.wl_place_write())?,
            LaunchEnsure(a: i64) => Self::at(run, n, "LaunchEnsure", self.launch_ensure(a))?,
            VmmSpawn(a: i64) => Self::at(run, n, "VmmSpawn", self.vmm_spawn(a))?,
            GuestReady(a: i64) => Self::at(run, n, "GuestReady", self.guest_ready(a))?,
            WlEnd(a: i64) => Self::at(run, n, "WlEnd", self.wl_end(a))?,
            LaunchDeadline(a: i64) => {
                Self::at(run, n, "LaunchDeadline", self.launch_deadline(a))?;
            }
            ServiceSync => Self::at(run, n, "ServiceSync", self.service_sync())?,
            HydratorProgram => Self::at(run, n, "HydratorProgram", self.hydrator_program())?,
            HydratorPurge => Self::at(run, n, "HydratorPurge", self.hydrator_purge())?,
            TickRelFrontend => Self::at(run, n, "TickRelFrontend", self.tick_rel_frontend())?,
            TickRelVip => Self::at(run, n, "TickRelVip", self.tick_rel_vip())?,
            TickRelVipFail => Self::at(run, n, "TickRelVipFail", self.tick_rel_vip_fail())?,
            ReclaimBegin => Self::at(run, n, "ReclaimBegin", self.reclaim_begin())?,
            ReclaimClaim => Self::at(run, n, "ReclaimClaim", self.reclaim_claim())?,
            ReclaimHeld => Self::at(run, n, "ReclaimHeld", self.reclaim_held())?,
            ReclaimZero => Self::at(run, n, "ReclaimZero", self.reclaim_zero())?,
            ReclaimRelease => Self::at(run, n, "ReclaimRelease", self.reclaim_release())?,
            ReclaimRemove => Self::at(run, n, "ReclaimRemove", self.reclaim_remove())?,
            LvKill => Self::at(run, n, "LvKill", self.lv_kill())?,
            TickComplete => Self::at(run, n, "TickComplete", self.tick_complete())?,
            GuestWrite => Self::at(run, n, "GuestWrite", self.guest_write())?,
            Drain => Self::at(run, n, "Drain", self.drain())?,
            CpCrash => Self::at(run, n, "CpCrash", self.cp_crash())?,
            Boot => Self::at(run, n, "Boot", self.boot())?,
        })
    }
}

// ----- the compared state ------------------------------------------------------------

/// The compared `wd_conf` variables, each read through its pinned accessor.
#[derive(Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "one field per compared spec variable")]
struct WdState {
    /// Head phase: 0 none, 1 Declared, 2 Deleting, 3 Deleted (`IntentStore::get(for_workload_head)`).
    ph: i64,
    /// The head's alloc floor (model `floor`).
    floor: i64,
    /// The declaration is stored (model `body`).
    body: bool,
    /// The `/stop` key is stored (model `stopF`).
    stop_flag: bool,
    /// Allocation index (1..=`NA`) → model row state (0 unminted, 1 pending, 2 running, 3 draining, 4 ended).
    row: BTreeMap<i64, i64>,
    /// Volume: 0 absent, 1 present and active, 2 present and inactive (`VolumeFacts::presence`, `claim_state`).
    vol: i64,
    /// The kernel claim is held (`claim_state == Held`; the arbiter).
    claimed: bool,
    /// `F` is held (`FrontendAddrView::frontend_of`).
    fr: bool,
    /// The Service's VIP is held (`ServiceVipView::assigned_vip`).
    vip: bool,
    /// The listener fact is held (`ListenerFacts::fact_for`).
    facts: bool,
    /// A `service_backends` row with a backend exists (`ObservationStore::service_backends_rows`).
    backends: bool,
    /// The dataplane programs the frontend (`ProgrammedServiceView::programmed_fingerprint`).
    prog: bool,
}

impl WdState {
    /// The spec side: the qualified variable `wd_conf::workload_deletion::st`.
    fn from_value(state: &Value) -> std::result::Result<Self, ItfError> {
        let vars = Qualified::of(state, MAIN, MODULE)?;
        let st = vars.var("st")?;
        let ph = quint_itf::int(quint_itf::field(st, "ph")?)?;
        let rows = quint_itf::int_map(quint_itf::field(st, "row")?, quint_itf::int)?;
        let vol = quint_itf::int(quint_itf::field(st, "vol")?)?;
        let claim = quint_itf::int(quint_itf::field(st, "claim")?)?;
        Ok(Self {
            ph,
            floor: quint_itf::int(quint_itf::field(st, "floor")?)?,
            body: quint_itf::boolean(quint_itf::field(st, "body")?)?,
            stop_flag: quint_itf::boolean(quint_itf::field(st, "stopF")?)?,
            row: rows,
            vol,
            claimed: claim != 0,
            fr: quint_itf::boolean(quint_itf::field(st, "fr")?)?,
            vip: quint_itf::boolean(quint_itf::field(st, "vip")?)?,
            facts: quint_itf::boolean(quint_itf::field(st, "facts")?)?,
            backends: quint_itf::boolean(quint_itf::field(st, "backends")?)?,
            prog: quint_itf::boolean(quint_itf::field(st, "prog")?)?,
        })
    }
}

impl<'de> Deserialize<'de> for WdState {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

impl WdState {
    /// The one-sided check of a create parked before its guarded commit, `baseline` read before
    /// the request started and `live` read now. `facts`, `backends` and `prog` are written
    /// only after the commit, so they must equal the baseline. `fr` and `vip` are acquired by
    /// this call before the commit (README M5), so each may rise from false to true, and a true
    /// baseline must never fall. A permitted rise is outside the model's pre-commit window: it
    /// is projected as the baseline, which is the value the uncommitted model holds; every
    /// other read is projected live.
    fn check_parked_create(baseline: Addresses, live: Addresses) -> Res<Addresses> {
        let same = |name: &str, before: bool, now: bool| -> Res {
            if before == now {
                Ok(())
            } else {
                Err(production(format!(
                    "a parked create changed `{name}` before its guarded commit: {before} -> {now}"
                )))
            }
        };
        same("facts", baseline.facts, live.facts)?;
        same("backends", baseline.backends, live.backends)?;
        same("prog", baseline.prog, live.prog)?;
        let one_sided = |name: &str, before: bool, now: bool| -> Res<bool> {
            if before && !now {
                Err(production(format!("a parked create released `{name}`: true -> false")))
            } else if !before && now {
                Ok(before)
            } else {
                Ok(now)
            }
        };
        Ok(Addresses {
            fr: one_sided("fr", baseline.fr, live.fr)?,
            vip: one_sided("vip", baseline.vip, live.vip)?,
            facts: live.facts,
            backends: live.backends,
            prog: live.prog,
        })
    }
}

impl State<WdDriver> for WdState {
    fn from_spec(value: Value) -> Result<Self> {
        Ok(Self::from_value(&value)?)
    }

    fn from_driver(driver: &WdDriver) -> Result<Self> {
        // Each named run labels its own failures, so a pending run's RED names the run that
        // stopped, never a message another run shares.
        let projected = (|| -> Res<Self> {
            // The head first: every other variable is read only once the head is readable.
            let head = driver.head("project")?;
            let (ph, floor) = match &head {
                None => (H_NONE, 1),
                Some(head) => {
                    let phase = match head.phase.as_str() {
                        "declared" => H_DECL,
                        "deleting" => H_DELETING,
                        "deleted" => H_DELETED,
                        other => {
                            return Err(StepError::NoPreImage(format!("lifecycle phase {other}")));
                        }
                    };
                    // The model's allocation index is the production index plus one.
                    let floor = head.alloc_floor.to_string().parse::<i64>().map_err(|error| {
                        StepError::Production(format!("the alloc floor: {error}"))
                    })? + 1;
                    (phase, floor)
                }
            };
            let body_key = IntentKey::for_workload(&workload_id());
            let stop_key = IntentKey::for_workload_stop(&workload_id());
            let store = Arc::clone(driver.intent.lock().store());
            let (body, stop_flag) = driver.rt.block_on(async {
                let body = store.get(body_key.as_bytes()).await.map(|value| value.is_some());
                let stop = store.get(stop_key.as_bytes()).await.map(|value| value.is_some());
                (body, stop)
            });
            let body =
                body.map_err(|error| StepError::Production(format!("intent get: {error}")))?;
            let stop_flag =
                stop_flag.map_err(|error| StepError::Production(format!("intent get: {error}")))?;

            let rows = {
                let obs = Arc::clone(&*driver.obs.lock());
                driver
                    .rt
                    .block_on(async move { obs.alloc_status_rows().await })
                    .map_err(|error| StepError::Production(format!("alloc_status_rows: {error}")))?
            };
            if let Some(row) = rows.iter().find(|row| !driver.alloc_of.contains_key(&row.alloc_id))
            {
                return Err(StepError::NoPreImage(format!(
                    "allocation row {} has no model id: production minted an allocation the model did not",
                    row.alloc_id
                )));
            }
            let mut row = BTreeMap::new();
            for a in 1..=NA {
                let model = match driver.alloc_id(a) {
                    None => 0,
                    Some(id) => {
                        match rows.iter().find(|row| row.alloc_id == id).map(|row| row.state) {
                            Some(AllocState::Pending) => 1,
                            Some(AllocState::Running) => 2,
                            Some(AllocState::Draining) => {
                                return Err(StepError::NoPreImage(format!(
                                    "allocation {id} is Draining: the model ends an allocation in one step"
                                )));
                            }
                            Some(AllocState::Terminated | AllocState::Failed) => 4,
                            Some(other) => {
                                return Err(StepError::NoPreImage(format!(
                                    "allocation state {other:?}"
                                )));
                            }
                            None => {
                                return Err(StepError::NoPreImage(format!(
                                    "allocation {id} was labelled and has no row"
                                )));
                            }
                        }
                    }
                };
                row.insert(a, model);
            }

            let claim = driver.claim("project")?;
            let presence = driver.presence("project")?;
            let claimed = matches!(claim, Ok(ClaimState::Held));
            let vol = match presence {
                VolumePresence::Absent | VolumePresence::PoolUnavailable => 0,
                VolumePresence::Present => match claim {
                    Err(VolumeBackingError::NotFound { .. }) => 2,
                    _ => 1,
                },
            };
            // A create parked at its guarded commit has not committed, so the model has not moved
            // (README M5 abstracts the pre-commit window). Every address variable is read live
            // from its pinned accessor; the pre-create baseline only bounds what the read may
            // show (`check_parked_create`).
            let live = driver.addresses(head.as_ref())?;
            let Addresses { fr, vip, facts, backends, prog } =
                match driver.pre_create.as_ref().filter(|_| driver.held.contains_key(&K_CR)) {
                    Some(baseline) => Self::check_parked_create(*baseline, live)?,
                    None => live,
                };
            Ok(Self {
                ph,
                floor,
                body,
                stop_flag,
                row,
                vol,
                claimed,
                fr,
                vip,
                facts,
                backends,
                prog,
            })
        })();
        Ok(projected
            .map_err(|error| StepError::Production(format!("[run {}] {error}", driver.run)))?)
    }
}

// ----- named runs (critical scenarios, one per `wd_conf` run) -----------------------------

/// Named run `delete_volume_less_job` of `workload_deletion.qnt`. Invariants it asserts:
/// `Safety` (I_COMPLETE_LAST, I_NO_STRAY_STOP, I_FRESH_INCARNATION) at each `expect`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "delete_volume_less_job",
    max_samples = 1
)]
fn quint_wd_delete_volume_less_job() -> impl Driver {
    WdDriver::for_run("delete_volume_less_job")
}

/// Named run `delete_service_with_volume`. Invariants: I_COMPLETE_LAST, I_ADDRESSES_FREE_AT_COMPLETE,
/// I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC (via `Safety`).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "delete_service_with_volume",
    max_samples = 1
)]
fn quint_wd_delete_service_with_volume() -> impl Driver {
    WdDriver::for_run("delete_service_with_volume")
}

/// Named run `delete_during_launch_supersedes`. Invariants: I_ZERO_ONLY_WITHOUT_LIVE_ALLOC, I_NO_LEAK
/// (via `Safety`).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "delete_during_launch_supersedes",
    max_samples = 1
)]
fn quint_wd_delete_during_launch_supersedes() -> impl Driver {
    WdDriver::for_run("delete_during_launch_supersedes")
}

/// Named run `crash_at_each_stage_resumes`. Invariants: I_COMPLETE_LAST, I_ADDRESSES_FREE_AT_COMPLETE,
/// I_NO_LEAK, L_DELETE_COMPLETES' resume obligation (via `Safety`).
/// `Boot` carries the frontend release: when the gate holds after the rebuild, the step ticks the
/// owner until the listener facts and `F` are gone.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "crash_at_each_stage_resumes",
    max_samples = 1
)]
fn quint_wd_crash_at_each_stage_resumes() -> impl Driver {
    WdDriver::for_run("crash_at_each_stage_resumes")
}

/// Named run `redeploy_refused_then_fresh`. Invariants: I_REDEPLOY_REFUSED, I_FRESH_INCARNATION.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "redeploy_refused_then_fresh",
    max_samples = 1
)]
fn quint_wd_redeploy_refused_then_fresh() -> impl Driver {
    WdDriver::for_run("redeploy_refused_then_fresh")
}

/// Named run `release_failure_retried_until_free`. Invariants: I_ADDRESSES_FREE_AT_COMPLETE,
/// I_COMPLETE_LAST.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "release_failure_retried_until_free",
    max_samples = 1
)]
fn quint_wd_release_failure_retried_until_free() -> impl Driver {
    WdDriver::for_run("release_failure_retried_until_free")
}

/// Named run `stop_racing_delete_conflicts`. Invariants: I_NO_STRAY_STOP.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "stop_racing_delete_conflicts",
    max_samples = 1
)]
fn quint_wd_stop_racing_delete_conflicts() -> impl Driver {
    WdDriver::for_run("stop_racing_delete_conflicts")
}

/// Named run `present_inactive_volume_reclaimed`. Invariants: I_NO_LEAK, I_COMPLETE_LAST.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "present_inactive_volume_reclaimed",
    max_samples = 1
)]
fn quint_wd_present_inactive_volume_reclaimed() -> impl Driver {
    WdDriver::for_run("present_inactive_volume_reclaimed")
}

/// Named run `volume_held_by_draining_vmm_waits`. Invariants: I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    test = "volume_held_by_draining_vmm_waits",
    max_samples = 1
)]
fn quint_wd_volume_held_by_draining_vmm_waits() -> impl Driver {
    WdDriver::for_run("volume_held_by_draining_vmm_waits")
}

/// Randomized `wd_conf` traces (seed printed on failure). Invariants: every one of `Safety`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_run(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    seed = "1"
)]
#[should_panic(expected = "State invariant failed")]
fn quint_wd_randomized() -> impl Driver {
    WdDriver::for_run("randomized")
}
