//! Quint conformance driver — `workload_deletion`, conformance main `wd_conf`
//! (DD-1, DD-2, DD-4, DD-5, DD-6, DD-7; feature delta § "Formal protocol model",
//! "Pinned conformance projection").
//!
//! Replays `specs/quint/workload-deletion/workload_deletion.qnt` (referenced in
//! place) on its recording main `wd_conf` against the production composition
//! `boot_server` (boot, boot reclamation, the public HTTPS API) over the production
//! `VmDriver` on a `SimVmm`, with the node-local volume pool supplied through
//! `BootAdapters.volume_pool` (`SimVolumePoolProbe::composed(SimVolumeBacking)`, as
//! production supplies `LvmVolumePoolProbe`) and, for the `VmDriver` this driver builds by
//! hand, over the same `SimVolumeBacking`. Every operator action goes through the
//! public route (`POST /v1/workloads`, `POST .../stop`, `POST .../restart`,
//! `DELETE /v1/workloads/:id?volumes=<bool>`); the driver writes no row, intent or
//! sim state the production path writes itself.
//!
//! The convergence loop is never started. `boot_server` builds the production owner of its
//! scheduling, `ConvergenceScheduler`, and holds it unstarted in `ServerHandle.convergence`
//! (`ConvergenceStage::Unstarted`); the driver takes that owner and calls the methods the
//! production task (`ConvergenceScheduler::run`) calls: `moment`, `start_pass_if_due`,
//! `admit_ready` and `record_completion`. Nothing admits an evaluation on its own, so the
//! driver chooses which admitted evaluation is polled, and how far.
//!
//! | Action | Owner driving port or environment stimulus |
//! |---|---|
//! | `Init` | a fresh node and a `serve` process over it (`boot_process`), then the scheduler's boot resync pass |
//! | `CreateRead` / `CreateCommit` / `CreateConflict` | `POST /v1/workloads`; the request parks at the intent-store port on its guarded commit (`ScriptedStore`, a driven-port wrapper), is released to commit, or released after another transition moved the head (a 409). `CreateCommit` is the whole submit: the handler acquires the Service's VIP and `F` before the guarded commit and upserts the listener facts after it, so a committed Service create shows all three held |
//! | `StopRead` / `StopCommit` / `StopConflict`, `RestartRead` / `RestartCommit` / `RestartConflict` | the same, through `POST .../stop` and `POST .../restart`; `StopCommit` and `RestartCommit` also take the handler's lane supersession, which it raises before answering (the same driver-side handling as `DeleteSupersede`) |
//! | `DeleteRead(vol)` / `DeleteConflict` | the same, through `DELETE /v1/workloads/:id?volumes=<bool>` |
//! | `DeleteCommit` / `DeleteSupersede` | **one** `DELETE` call. `DeleteCommit` releases the request's guarded commit; the intent-store wrapper then holds the *return* of the committed transaction (a post-commit park, at the same driven port), so the head has left `Declared` while the handler has not yet reached its lane supersession. `DeleteSupersede` releases that return: the handler supersedes the lane and answers `accepted`; the placing evaluation, polled on, ends a launch before its ensure or at the guest-boot wait at once, and a launch mid-create stays `Pending` until `VmmSpawn` |
//! | `EvaluateWorkload(vipFail)` | `admit_ready` (admission order checked, below), then the `WorkloadLifecycle` evaluation of the workload's target is polled to its end, or to the point where it holds the target for a dispatch that returns later: the placement before its `Pending` row write (`GatedObs`), the reclaim call after `Begun` (`SimVolumeBacking::step_reclaim`). The injected clock first passes the teardown pacing's longest wait (A-PACE). `vipFail` arms `ScriptedStore::fail_deletes`, the failing allocator write at the intent-store port |
//! | `WlPlaceWrite` | the parked row write is released and the placing evaluation polled until the row reads `Pending` and the launch is held before its first effect (the driver's stand-in for the lane's wait); when a delete, stop or restart raised the lane's supersession during the dispatch, the held launch is let go and the evaluation polled until it returns |
//! | `LaunchEnsure(a)` / `VmmSpawn(a)` / `GuestReady(a)` | the placing evaluation polled while the `VmDriver`'s `start` is released past its first effect / its parked `Vmm::create` is released and the VMM's claim taken / the guest's READY through `SimBeaconIo`, until the dispatch returns and the evaluation completes |
//! | `LaunchDeadline(a)` | a launch at the guest-boot wait (VMM spawned, no supersession) reaches `VM_BOOT_DEADLINE`: the injected clock advances (the only step that passes injected time while an evaluation is polled) while the placing evaluation is polled, until the launch fails, its row reads `Terminated` or `Failed` and the evaluation returns; not enabled while the create is still held |
//! | `ResyncPass` | the injected clock passes the pace and the scheduler starts its resync pass (`start_pass_if_due`), driven to its end: it queues the entries and admits none; not enabled while a workload evaluation holds the target |
//! | `EvaluateService` / `EvaluateHydrator` | `admit_ready` (admission order checked, below), then the `ServiceLifecycle` evaluation of `workload/<id>` / the `ServiceMapHydrator` evaluation of `service/<id>` polled to its end |
//! | `ReclaimClaim` .. `ReclaimRemove`, `LvKill` | the reclaim call the evaluation dispatched through the pool: each step checks its guard in production first (a guard production does not show is `not enabled`, never a silent pass). The Sim's step gate (`SimVolumeBacking::step_reclaim`, test support) parks the one `reclaim` call after each phase; each reclaim step releases exactly one phase (`release_reclaim_phase`) and polls the evaluation holding the target until the park after the next phase (`ReclaimClaim` → `Claimed`, `ReclaimZero` → `Zeroed`, `ReclaimRelease` → `Released`), then checks the claim the spec names; `ReclaimHeld` releases from `Begun` and the call ends `Err(Held)`; `ReclaimRemove` releases from `Released` and polls until the report reads absent; `LvKill` arms `SimVolumeBacking::fail_next_command` and releases from `Released`, so the removal fails and the volume is left present and inactive. `ReclaimHeld`, `ReclaimRemove` and `LvKill` end the call, so the evaluation returns |
//! | `GuestWrite` | no owner call: a guest's write reaches the volume through the VMM's block device, a path no Overdrive port carries, and the only variable it moves (`dirty`) is model-only. The handler checks the action guard against the claim arbiter and fails `not enabled: GuestWrite` when the claim is not held; the projection compared after the step shows that no compared variable moved |
//! | `Drain` | `SimVolumeBacking::drain` |
//! | `CpCrash` / `Boot` | `ServerHandle::kill_for_test` (its VMMs survive as strays; the scheduler and every admitted evaluation are dropped with the process) / a new `serve` process over the same node, whose boot step reclaims them, then the new scheduler's boot resync pass |
//!
//! One evaluation per step. The unit of work is the admitted evaluation's future
//! (`ConvergenceScheduler.in_flight`, keyed by target). A step admits (`admit_ready`: broker
//! eligibility, the in-flight cap, the `active_targets` exclusion), takes the future of the
//! reconciler it names and polls only that one; every other admitted evaluation stays
//! unpolled, which is a legal production schedule (completion order among in-flight
//! evaluations is nondeterministic). An evaluation that holds the target for a dispatch that
//! returns later (the placement through the launch, the reclaim call) stays in `in_flight`
//! across steps, and each launch or reclaim step polls it to the point the spec step names; the
//! step that ends the dispatch polls it to completion and hands it to `record_completion`. The
//! scheduler reports each admission as its own `convergence.evaluation.admitted` event; the
//! driver reads the `(reconciler, target)` pair from it (`AdmissionLog`), because the futures
//! are keyed by target and several reconcilers share `workload/<id>`.
//!
//! Admission order is checked as follows. An evaluation step names the reconciler whose
//! evaluation the spec runs; the driver fails the step when the broker admits an evaluation
//! of that target ahead of the named one, unless it is `svid-lifecycle`'s (the spec does not
//! model it, A-SERIAL: it is run to its end as the production loop does, and must move no
//! compared variable and hold no dispatch). The driver does not read the spec's queue
//! (`due`, `sq`, `sOld`, `wlNext`, `svcNext`): that the named evaluation is the one the spec
//! enables is the spec's side of the step, and "the named evaluation is admitted first" is
//! the same choice the spec's `wlNext` / `svcNext` makes. What the check sees is limited:
//! an entry production queues that the spec does not is seen only when a later `Evaluate*`
//! step finds that entry admitted ahead of the named one; a trace that ends, or crashes
//! (a crash drops the queue), before such a step never sees it; and an `svid-lifecycle`
//! evaluation is bounded only by the projection comparison after it. The named evaluation
//! must be queued (the spec enables every evaluation only with its entry queued); the
//! router's submission is awaited within the settle bound, and no resync pass stands in for
//! it: the pass is the spec's own `ResyncPass` step, which the driver maps to the
//! scheduler's `start_pass_if_due` after the injected clock passes the pace, and not while a
//! workload evaluation holds the target for a dispatch (the clock must not cross a modelled
//! deadline). A named evaluation that is still not admitted fails the step.
//! The named runs and the randomized run therefore discharge A-SERIAL's order, A-ROUTE,
//! A-HANDLER and A-BOOT at every `EvaluateWorkload`, `EvaluateService` and `EvaluateHydrator`
//! step they contain.
//!
//! Injected time passes only where the spec action implies it: before an `EvaluateWorkload`
//! (the teardown pacing, `PACE`), in `ResyncPass`, and in `LaunchDeadline`.
//! Polling an evaluation to a step's point pumps the runtime in real time and never ticks the
//! injected clock, so a launch at its boot wait cannot reach `VM_BOOT_DEADLINE` outside a
//! `LaunchDeadline` step.
//!
//! Projection (feature delta § "Formal protocol model", the variable-to-accessor table). Every
//! non-model-only variable is read through its pinned accessor, from the instances the
//! composition root built (`ServerHandle::hydration_read_ports`, test support):
//!
//! | Variable | Accessor |
//! |---|---|
//! | `ph`, `floor` | `IntentStore::get(IntentKey::for_workload_head)` decoded to `WorkloadHead` (`ph` from `phase`, `floor` from `alloc_floor` (at least 1, the model's first index, which is also what no head projects), no incarnation id exists) |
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
//! `supDue`, `down`, `faults`, `place`, `due`, `sq`, `sOld`, `rph` and `conf_step` are
//! model-only and not projected. While `serve` is down its in-memory `F` and listener facts do not exist, so the two
//! variables project absent (the spec's `CpCrash`).
//!
//! The spec splits each `Reclaim*` call into steps; the production `reclaim` is one call with no
//! gate between its phases. `SimVolumeBacking`'s step gate (test support only; no port method and
//! no production type carries it) parks the call after each phase, so each spec step advances
//! exactly one phase and is compared with the spec. The zero pass itself
//! stays model-only: no port shows a block read back (Tier 3 does).
//!
//! Lane: `integration-tests` (it spawns the `quint` CLI through quint-connect).

#![allow(
    non_snake_case,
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
use std::path::Path as FsPath;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::Poll;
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
use overdrive_core::traits::ServiceVipView;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver as ProductionDriver, DriverError,
    DriverRegistry, DriverType, EndObservation, ExitEvent, LaunchSupersession, Resources,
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
};
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::{Gid, HostArch, VmConfig, VmConfinement, VmmIdentity, VsockPort};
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
use tracing::field::{Field, Visit};
use tracing_subscriber::Registry;
use tracing_subscriber::layer::{Context as LayerContext, Layer, SubscriberExt};

use crate::convergence_scheduler::ConvergenceScheduler;
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::node_adapters::IntentStoreAdapter;
use crate::quint_node_volume::Node as VolumeNode;
use crate::shared_network_test_ports::composed::ComposedNode;
use crate::shared_network_test_ports::{
    TestDataplaneComposer, TestGuestDnsFactory, shared_guest_network_owner,
};
use crate::vm_reclamation_boot::sim_vm_host::RecordingVmm;
use crate::{ConvergenceStage, GuestNetworkSource, HydrationReadPorts, ServerHandle};

placement!(host_pure);

/// The conformance main and the module declaring the variables.
const MAIN: &str = "wd_conf";
const MODULE: &str = "workload_deletion";
/// The conformance main's allocation indices (`NA`).
const NA: i64 = 4;

/// The reconcilers whose evaluations the driver steps (`Reconciler::NAME`).
const WORKLOAD_LIFECYCLE: &str = "workload-lifecycle";
const SERVICE_LIFECYCLE: &str = "service-lifecycle";
const SERVICE_MAP_HYDRATOR: &str = "service-map-hydrator";
/// The reconciler the spec does not model (A-SERIAL): the only evaluation allowed to run ahead of
/// the one a step names.
const SVID_LIFECYCLE: &str = "svid-lifecycle";

/// The one workload of the model.
const WORKLOAD: &str = "wd-w";
/// The convergence tick cadence the injected clock is advanced by.
const TICK: Duration = Duration::from_millis(100);
/// What the injected clock passes before a workload evaluation is admitted: one second more than
/// the teardown pacing's longest wait (`TEARDOWN_BACKOFF_SCHEDULE`, 60 s), so every paced
/// deadline has passed and the planner emits every paced action it plans (A-PACE).
const PACE: Duration = Duration::from_secs(61);
/// Real 1 ms pauses the driver lets the runtime's own tasks run for, between polls of an
/// evaluation, before the injected clock passes one tick in a `LaunchDeadline` step.
const PUMPS_PER_TICK: usize = 5;
/// Real 1 ms pauses before the first admission of an evaluation step, so the interest router's
/// submissions for the previous step's row writes have reached the broker.
const PUMPS_BEFORE_ADMISSION: usize = 3;
/// How long a step may take to settle (real time; owners read `SimClock`).
const SETTLE_BOUND: Duration = Duration::from_secs(10);
/// How many of the preceding steps a failure's message names.
const TRAIL: usize = 40;
/// The most evaluations of a shared target the driver completes ahead of the one a step names.
const IN_THE_WAY_BOUND: usize = 8;
/// How long a polled evaluation may take to reach the point a step names (real time; the launch's
/// 30 s boot deadline passes in about 300 injected ticks).
const DRIVE_BOUND: Duration = Duration::from_secs(60);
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
    #[error("projection divergence: {0}")]
    Divergence(String),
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
/// interleaving of two handlers; while armed (`EvaluateWorkload(vipFail)`), a `delete` (or a `txn`
/// `Delete`) of a service-VIP allocator entry fails `Busy` and is counted. Both enter at the driven port the handlers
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
    /// Raised when the process holding this store dies: a request parked at the port goes with
    /// the process, so it never reaches the inner store and lets its handles go.
    dead: AtomicBool,
    /// Signalled when a request registers its park, so the driver awaits the park instead of
    /// polling for it.
    registered: tokio::sync::Notify,
}

impl ScriptedStore {
    fn over(inner: Arc<dyn IntentStore>) -> Self {
        Self {
            inner,
            arm_park: AtomicBool::new(false),
            parked: Mutex::new(Vec::new()),
            arm_post: AtomicBool::new(false),
            parked_post: Mutex::new(Vec::new()),
            fail_deletes: AtomicBool::new(false),
            failed_deletes: AtomicUsize::new(0),
            dead: AtomicBool::new(false),
            registered: tokio::sync::Notify::new(),
        }
    }

    /// Waits until a request has registered a park in `slot` and takes the oldest, or `None`
    /// when none registers within `bound` (real time).
    async fn take_park(&self, slot: &Mutex<Vec<Arc<Park>>>, bound: Duration) -> Option<Arc<Park>> {
        let wait = async {
            loop {
                {
                    let mut parked = slot.lock();
                    if !parked.is_empty() {
                        return parked.remove(0);
                    }
                }
                self.registered.notified().await;
            }
        };
        tokio::time::timeout(bound, wait).await.ok()
    }

    /// Registers a park in `slot` and waits until the driver releases it. Returns `false` when
    /// the process died while the request was parked.
    async fn hold(
        slot: &Mutex<Vec<Arc<Park>>>,
        registered: &tokio::sync::Notify,
        dead: &AtomicBool,
    ) -> bool {
        let park = Arc::new(Park {
            released: AtomicBool::new(false),
            wake: tokio::sync::Notify::default(),
        });
        slot.lock().push(Arc::clone(&park));
        registered.notify_one();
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
            && !Self::hold(&self.parked, &self.registered, &self.dead).await
        {
            return Err(IntentStoreError::Busy);
        }
        let outcome = self.inner.txn(ops).await;
        if guarded
            && matches!(outcome, Ok(TxnOutcome::Committed))
            && self.arm_post.swap(false, Ordering::SeqCst)
        {
            Self::hold(&self.parked_post, &self.registered, &self.dead).await;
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

/// The admissions the scheduler reports: which reconciler's evaluation of which target
/// `ConvergenceScheduler::admit_ready` admitted. The scheduler keeps the admitted futures
/// keyed by target only, and several reconcilers share `workload/<id>`, so its own
/// `convergence.evaluation.admitted` event is where the pair is visible. The driver reads
/// it synchronously after each admission; nothing is counted, gated or timed from it.
#[derive(Default)]
struct AdmissionLog {
    admitted: Mutex<Vec<(String, String)>>,
}

impl AdmissionLog {
    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.admitted.lock())
    }
}

#[derive(Default)]
struct AdmittedFields {
    reconciler: Option<String>,
    target: Option<String>,
}

impl Visit for AdmittedFields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "reconciler" => self.reconciler = Some(format!("{value:?}")),
            "target" => self.target = Some(format!("{value:?}")),
            _ => {}
        }
    }
}

struct AdmissionLayer(Arc<AdmissionLog>);

impl<S: tracing::Subscriber> Layer<S> for AdmissionLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: LayerContext<'_, S>) {
        if event.metadata().name() != "convergence.evaluation.admitted" {
            return;
        }
        let mut fields = AdmittedFields::default();
        event.record(&mut fields);
        if let (Some(reconciler), Some(target)) = (fields.reconciler, fields.target) {
            self.0.admitted.lock().push((reconciler, target));
        }
    }
}

/// Holds a launch's `Pending` row write inside the placement dispatch until the driver steps
/// `WlPlaceWrite`. A gate sits on the effect, never inside hydration: a hydration parked on a
/// gate would hold the allocator and listener-fact locks the driver's projection reads need.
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

/// The node's observation store as the serve process holds it: the write of a launch's `Pending`
/// row waits for the `place` gate; everything else delegates. The driver's own projection reads
/// the node's store directly and never waits.
struct GatedObs {
    inner: Arc<SimObservationStore>,
    place: Arc<LoopGate>,
}

#[async_trait]
impl ObservationStore for GatedObs {
    async fn write(&self, row: ObservationWrite) -> std::result::Result<(), ObservationStoreError> {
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
            self.place.pass().await;
        }
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> std::result::Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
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
    /// Holds a launch's `Pending` row write inside the placement dispatch until `WlPlaceWrite`.
    place: Arc<LoopGate>,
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
    /// The steps replayed so far in the trace, for a failure's message.
    trail: Arc<Mutex<Vec<String>>>,
    /// The `(reconciler, target)` pairs the scheduler reports as it admits (read from its own event).
    log: Arc<AdmissionLog>,
    /// The admitted evaluations that have not returned: target ↦ reconciler. Mirrors the scheduler's
    /// `in_flight`, which is keyed by target alone.
    admitted: Mutex<BTreeMap<String, String>>,
    /// The admitted evaluations the driver has polled at least once: a polled evaluation has
    /// hydrated and dispatched, so it holds its target for what its dispatch awaits.
    started: Mutex<BTreeSet<String>>,
    _trace: tracing::subscriber::DefaultGuard,
}

impl WdDriver {
    fn for_run(run: &'static str) -> Self {
        let placeholder = TempDir::new().expect("tmpdir");
        let log = Arc::new(AdmissionLog::default());
        let trace = tracing::subscriber::set_default(
            Registry::default().with(AdmissionLayer(Arc::clone(&log))),
        );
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
            place: Arc::new(LoopGate::default()),
            gate: Arc::new(CreateGate::default()),
            past_ensure: Mutex::new(BTreeSet::new()),
            superseded: Mutex::new(BTreeSet::new()),
            place_superseded: false,
            next_beacon_port: BEACON_PORT_BASE,
            step_no: 0,
            trail: Arc::new(Mutex::new(Vec::new())),
            log,
            admitted: Mutex::new(BTreeMap::new()),
            started: Mutex::new(BTreeSet::new()),
            _trace: trace,
        }
    }

    fn at(
        trail: &Mutex<Vec<String>>,
        run: &str,
        step_no: usize,
        action: &'static str,
        outcome: Res,
    ) -> Res {
        outcome.map_err(|error| {
            let message = match error {
                StepError::Production(message) => message,
                StepError::NotEnabled { why, .. } => format!("the action is not enabled: {why}"),
                other => other.to_string(),
            };
            let trail = trail.lock();
            let recent = &trail[trail.len().saturating_sub(TRAIL)..];
            StepError::Production(format!(
                "[run {run}] step {step_no} {action}: {message} (the steps before it, oldest first: {})",
                recent.join(" ; ")
            ))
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

    // ----- the accessors the projection reads --------------------------------------------

    /// Reads through the intent handle the driver holds for the process's current state: the
    /// running process's store while up, the fresh read handle `crash_process` opens over the
    /// node's file while `serve` is down (the dead process released its handles, so the reopen
    /// cannot collide).
    fn read_intent<T>(&self, read: impl FnOnce(Arc<dyn IntentStore>) -> T) -> T {
        let store = Arc::clone(self.intent.lock().store());
        read(store)
    }

    fn get_key(&self, key: &[u8]) -> Res<Option<Bytes>> {
        let key = key.to_vec();
        self.read_intent(|store| self.rt.block_on(async move { store.get(&key).await }))
            .map_err(|error| production(format!("intent get: {error}")))
    }

    /// The head, read through `IntentStore::get(IntentKey::for_workload_head)`.
    fn head(&self) -> Res<Option<WorkloadHead>> {
        let key = IntentKey::for_workload_head(&workload_id());
        let Some(bytes) = self.get_key(key.as_bytes())? else { return Ok(None) };
        let envelope = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
            .map_err(|error| production(format!("the head does not decode: {error}")))?;
        let head = envelope
            .into_latest()
            .map_err(|error| production(format!("the head envelope does not project: {error}")))?;
        Ok(Some(head))
    }

    fn rows(&self) -> Res<Vec<AllocStatusRow>> {
        let obs = Arc::clone(&*self.obs.lock());
        self.rt
            .block_on(async move { obs.alloc_status_rows().await })
            .map_err(|error| production(format!("alloc_status_rows: {error}")))
    }

    fn state_of(&self, a: i64) -> Option<AllocState> {
        let alloc = self.alloc_id(a)?;
        self.rows().ok()?.into_iter().find(|row| row.alloc_id == alloc).map(|row| row.state)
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
    fn revision(&self, hash: &ContentHash) -> Res<WorkloadRevision> {
        let key = IntentKey::for_workload_revision(&workload_id(), hash);
        let bytes = self.get_key(key.as_bytes())?.ok_or_else(|| {
            production(format!("the head names revision {hash}, which is absent"))
        })?;
        rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)
            .map_err(|error| production(format!("the revision does not decode: {error}")))?
            .into_latest()
            .map_err(|error| production(format!("the revision envelope does not project: {error}")))
    }

    /// The `spec_digest` of the declared revision the head names (the VIP's key), from the
    /// revision the head names or, for a deletion, the Declared revision it names.
    fn declared_digest(&self, head: &WorkloadHead) -> Res<ContentHash> {
        let intent = match self.revision(&head.revision)?.body {
            WorkloadRevisionBody::Declared { intent } => intent,
            WorkloadRevisionBody::DeletionRequested { declared, .. } => {
                match self.revision(&declared)?.body {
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

    /// `fr`, `vip`, `facts`, `backends` and `prog`. The Service's addresses and dataplane state
    /// are keyed by the declared spec's VIP: a head none holds none; otherwise the digest is read
    /// from the revision the head names.
    fn addresses(&self, head: Option<&WorkloadHead>) -> Res<Addresses> {
        let fr = self.frontend_held();
        let (vip, facts, backends, prog) = match head {
            None => (false, self.facts_through_port()?, false, false),
            Some(head) => {
                let digest = self.declared_digest(head)?;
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
    fn fresh_allocs(&self) -> Res<Vec<AllocationId>> {
        Ok(self
            .rows()?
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
        let place = Arc::clone(&self.place);
        let node = self.node.as_ref().ok_or_else(|| not_enabled("Boot", "no node"))?;
        let composed = self.composed.as_ref().ok_or_else(|| not_enabled("Boot", "no node"))?;
        // The placement's row write parks at its gate, closed through the boot.
        self.place.set(false);
        let boot_fut = async {
            let clock = Arc::clone(&node.clock);
            let mut config = composed.config();
            config.tick_cadence = TICK;
            let mut boot = composed
                .boot_adapters(&config, Arc::new(TestGuestDnsFactory::default()))
                .map_err(|error| production(format!("open the node's stores: {error}")))?;
            boot.clock = Arc::clone(&clock) as Arc<dyn Clock>;
            boot.observation = Arc::new(GatedObs { inner: Arc::clone(&node.obs), place })
                as Arc<dyn ObservationStore>;
            boot.vm_host_state = Arc::clone(&node.host)
                as Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>;
            boot.dataplane = Arc::new(TestDataplaneComposer::with_dataplane(
                Arc::clone(&dataplane),
                std::net::Ipv4Addr::LOCALHOST,
            ));
            // The pool the node supplies through `BootAdapters.volume_pool`, as production
            // supplies `LvmVolumePoolProbe`; the hand-built `VmDriver` below is over the same
            // `SimVolumeBacking`.
            boot.volume_pool = Arc::new(SimVolumePoolProbe::composed(node.backing.clone()));
            let intent = Arc::new(ScriptedStore::over(Arc::clone(boot.stores.intent.store())));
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
            });
            let operator_config_dir = config.operator_config_dir.clone();
            // The production boot, without the entry point's `start_convergence`: the node comes up
            // with its scheduler built and unstarted, and the driver steps it.
            let mut registry = DriverRegistry::new();
            registry.insert(Arc::clone(&recorder) as Arc<dyn ProductionDriver>);
            let server = crate::boot_server(
                config,
                boot,
                Arc::new(registry),
                GuestNetworkSource::Supplied(shared_guest_network_owner()),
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
        let process = process?;
        // Every launch holds before its first effect until the step that owns it.
        process.recorder.hold_start.store(true, Ordering::SeqCst);
        *self.intent.lock() = Arc::clone(&process.view);
        self.process = Some(process);
        // The loop's first iteration runs the boot resync pass at once; the evaluations it queues
        // are admitted by the steps that take them.
        self.resync_pass("boot")
    }

    /// The `serve` process dies: its tasks, handles and parked requests go with it; its VMMs
    /// survive as strays.
    fn crash_process(&mut self) -> Res {
        self.held.clear();
        // The scheduler and every evaluation it admitted die with the process (`kill_for_test`
        // drops the unstarted owner and its futures): none is ever polled again.
        self.admitted.lock().clear();
        self.started.lock().clear();
        self.log.take();
        self.place.set(false);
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
        let park = self
            .rt
            .block_on(intent.take_park(&intent.parked, SETTLE_BOUND))
            .ok_or_else(|| {
                StepError::Unsettled(format!(
                    "{action}: the handler did not reach a guarded commit (a transaction holding a Require)"
                ))
            })?;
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

    /// `*Conflict`: the held request's guarded transaction runs against a moved head and writes
    /// nothing. The handler re-reads and re-decides after a conflict: a head that is still
    /// declared or deleting answers 409, and a head that completed its deletion in the meantime
    /// has no workload to act on and answers 404 `not_found`, as for any undeclared id (feature
    /// delta, "Wire formats" and DD-2). Either refusal is the spec's no-write step; the
    /// comparison that follows checks that nothing moved.
    fn conflict_op(&mut self, action: &'static str, class: i64) -> Res {
        let held = self.take_held(action, class)?;
        held.park.release();
        let reply = self.join(action, held.reply)?;
        if matches!(reply.status, 404 | 409) {
            Ok(())
        } else {
            Err(production(format!(
                "{action}: the guarded commit must conflict and be refused (409, or 404 once the workload is deleted), got {} {}",
                reply.status, reply.body
            )))
        }
    }

    fn create_read(&mut self, sp: i64) -> Res {
        let root = self.node("CreateRead")?.root().display().to_string();
        let body = declaration(sp, &root);
        let head = self.head()?;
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
        let post = self
            .rt
            .block_on(intent.take_park(&intent.parked_post, SETTLE_BOUND))
            .ok_or_else(|| {
                StepError::Unsettled(
                    "DeleteCommit: the delete handler's guarded transaction did not commit"
                        .to_owned(),
                )
            })?;
        held.post = Some(post);
        self.held.insert(K_DEL, held);
        Ok(())
    }

    /// The handler's `supersede_workload_lane` call (the spec's `laneSupersede`): delete raises it in
    /// `DeleteSupersede`, stop and restart right after their commit (`lane_commit`). The driver's side of
    /// it is the same for all three, so it is written once.
    fn supersede_lane(&mut self, action: &'static str) -> Res {
        if self.place.is_parked() {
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
        // The launch is inside the placing evaluation's dispatch, which the driver polls: a launch
        // that has not begun its effect abandons at its next step boundary, and a launch at the
        // guest-boot wait (VMM spawned) observes the signal there and ends (ADR-0334 / ADR-0355:
        // row ended, VMM killed); the dispatch then returns and the evaluation completes. A launch
        // mid-create stays `Pending` until `VmmSpawn`, so the step ends when no other allocation
        // is left `Pending`. A placement still before its row write (`place`) stays parked.
        let Some(target) = self.started_workload_evaluation() else { return Ok(()) };
        let launching = self.rows()?.iter().any(|row| row.state == AllocState::Pending);
        if !launching || self.place.is_parked() {
            return Ok(());
        }
        self.drive(
            action,
            &target,
            "an in-flight launch before its create ends or is mid-create (no other allocation is left Pending)",
            |driver, done| {
                driver.rows().is_ok_and(|rows| {
                    let mid_create = driver.superseded.lock();
                    let mid_create_pending = |row: &AllocStatusRow| {
                        row.state == AllocState::Pending
                            && driver.alloc_of.get(&row.alloc_id).is_some_and(|a| mid_create.contains(a))
                    };
                    rows.iter().all(|row| row.state != AllocState::Pending || mid_create_pending(row))
                        && (done || rows.iter().any(mid_create_pending))
                })
            },
        )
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

    /// `WlPlaceWrite`: the parked row write is released and the placing evaluation polled until the
    /// row reads `Pending` and the launch is held before its first effect (or, when a delete, stop
    /// or restart superseded the lane during the dispatch, until the launch ends and the
    /// evaluation returns).
    fn wl_place_write(&mut self) -> Res {
        self.process("WlPlaceWrite")?;
        let target = self
            .started_workload_evaluation()
            .filter(|_| self.place.is_parked())
            .ok_or_else(|| not_enabled("WlPlaceWrite", "no placement dispatch is in flight"))?;
        self.place.set(true);
        let written = self.drive(
            "WlPlaceWrite",
            &target,
            "the dispatch writes the allocation's row",
            |driver, _| driver.fresh_allocs().is_ok_and(|fresh| !fresh.is_empty()),
        );
        self.place.set(false);
        written?;
        let mut fresh = self.fresh_allocs()?;
        if fresh.len() != 1 {
            return Err(StepError::NoPreImage(format!(
                "placement minted {} allocations in one step",
                fresh.len()
            )));
        }
        let alloc = fresh.remove(0);
        // The spec issues an index as `max(floor, 1 + greatest in-scope row index)`: the model
        // index is the ordinal the allocation's row carries, as production issues it.
        let ordinal = self
            .rows()?
            .into_iter()
            .find(|row| row.alloc_id == alloc)
            .map(|row| row.ordinal)
            .ok_or_else(|| production(format!("WlPlaceWrite: allocation {alloc} has no row")))?;
        let index = ordinal.to_string().parse::<i64>().map_err(|error| {
            production(format!("WlPlaceWrite: ordinal {ordinal} is not a number: {error}"))
        })?;
        self.alloc_of.insert(alloc.clone(), index);
        let recorder = Arc::clone(&self.process("WlPlaceWrite")?.recorder);
        if std::mem::take(&mut self.place_superseded) {
            // The lane's signal was raised during the dispatch: the launch abandons at its first
            // boundary, so the held launch is let go and the row ends with the evaluation.
            self.drive("WlPlaceWrite", &target, "the superseded launch ends", |driver, done| {
                if recorder.start_gate.is_parked(&alloc) {
                    recorder.start_gate.release(&alloc);
                }
                done && driver.state_of(index).is_some_and(|state| state != AllocState::Pending)
            })
        } else {
            self.drive(
                "WlPlaceWrite",
                &target,
                "the launch is held before its first effect",
                |_, _| recorder.start_gate.is_parked(&alloc),
            )
        }
    }

    fn launch_ensure(&self, a: i64) -> Res {
        if !self.has_volume() {
            return Err(not_enabled("LaunchEnsure", "the spec declares no volume"));
        }
        let alloc = self
            .alloc_id(a)
            .ok_or_else(|| not_enabled("LaunchEnsure", format!("{a} has no allocation")))?;
        let recorder = Arc::clone(&self.process("LaunchEnsure")?.recorder);
        if !recorder.start_gate.is_parked(&alloc) {
            return Err(not_enabled(
                "LaunchEnsure",
                format!("{a}'s launch is not before its ensure"),
            ));
        }
        recorder.start_gate.release(&alloc);
        self.past_ensure.lock().insert(a);
        self.drive_workload_evaluation(
            "LaunchEnsure",
            "the launch's ensure activates the volume",
            |driver, _| {
                matches!(driver.claim("LaunchEnsure"), Ok(Ok(ClaimState::Held | ClaimState::Free)))
            },
        )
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
        self.drive_workload_evaluation(
            "VmmSpawn",
            "the launch's Vmm::create parks at the gate",
            |driver, _| driver.gate.is_parked(&alloc),
        )?;
        self.gate.release(&alloc);
        self.past_ensure.lock().insert(a);
        let superseded = self.superseded.lock().contains(&a);
        self.drive_workload_evaluation(
            "VmmSpawn",
            "the parked create proceeds and the VMM exists",
            |driver, done| {
                // A superseded launch's boot wait observes the signal and ends the row (VMM killed),
                // and the dispatch returns with it.
                if superseded {
                    done && driver.row_is(a, &[AllocState::Terminated, AllocState::Failed])
                } else {
                    driver.node.as_ref().is_some_and(|node| !node.host.pids_of(&alloc).is_empty())
                }
            },
        )?;
        if self.has_volume() {
            // The VMM's open of the device takes the kernel claim (`SimVmm::create` does not touch the pool).
            node.backing.hold_claim(&workload_id());
        }
        self.pump();
        Ok(())
    }

    /// `LaunchDeadline`: a launch at the guest-boot wait (VMM spawned, guest not ready, no
    /// supersession) reaches `VM_BOOT_DEADLINE`, read from the injected clock; the launch fails,
    /// its row ends and the dispatch returns. A launch whose create the driver still holds is not
    /// at the boot wait.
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
        self.drive_through_deadline(
            "LaunchDeadline",
            "the launch's deadline ends its row",
            |driver, done| done && driver.row_is(a, &[AllocState::Terminated, AllocState::Failed]),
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
        self.drive_workload_evaluation(
            "GuestReady",
            "the shim writes Running and the dispatch returns",
            |driver, done| done && driver.state_of(a) == Some(AllocState::Running),
        )
    }

    // ----- the convergence scheduler, stepped ----------------------------------------------------

    /// The production owner of the convergence loop's scheduling, held unstarted by `boot_server`.
    fn scheduler(&self, action: &'static str) -> Res<&Mutex<ConvergenceScheduler>> {
        match &self.process(action)?.server.convergence {
            ConvergenceStage::Unstarted(scheduler) => Ok(&**scheduler),
            ConvergenceStage::Running(_) => Err(production(
                "the convergence loop is running: the driver steps an unstarted owner",
            )),
        }
    }

    /// The scheduler's resync pass (`start_pass_if_due` when its period has passed on the
    /// injected clock; the boot pass is due at once), driven to its end: it queues every
    /// reconciler's managed targets through the broker and admits none.
    fn resync_pass(&self, action: &'static str) -> Res {
        let scheduler = self.scheduler(action)?;
        {
            let mut scheduler = scheduler.lock();
            let at = scheduler.moment();
            scheduler.start_pass_if_due(at);
        }
        let deadline = std::time::Instant::now() + DRIVE_BOUND;
        loop {
            let done = self.rt.block_on(std::future::poll_fn(|cx| {
                let mut scheduler = scheduler.lock();
                let finished =
                    scheduler.pass.as_mut().is_none_or(|pass| pass.as_mut().poll(cx).is_ready());
                if finished {
                    scheduler.pass = None;
                }
                Poll::Ready(finished)
            }));
            if done {
                return Ok(());
            }
            if std::time::Instant::now() > deadline {
                return Err(StepError::Unsettled(format!("{action}: the resync pass did not end")));
            }
            self.pump();
        }
    }

    /// The scheduler's admission (`admit_ready`) at the injected clock's moment; the admitted
    /// `(reconciler, target)` pairs join the driver's record of what is in flight.
    fn admit(&self, action: &'static str) -> Res {
        {
            let mut scheduler = self.scheduler(action)?.lock();
            let at = scheduler.moment();
            scheduler.admit_ready(at);
        }
        let mut admitted = self.admitted.lock();
        for (reconciler, target) in self.log.take() {
            admitted.insert(target, reconciler);
        }
        Ok(())
    }

    /// The target of the admitted evaluation of `reconciler`.
    fn admitted_target(&self, reconciler: &str) -> Option<String> {
        self.admitted
            .lock()
            .iter()
            .find(|(_, admitted)| admitted.as_str() == reconciler)
            .map(|(target, _)| target.clone())
    }

    /// The target of the `WorkloadLifecycle` evaluation the driver has polled and that has not
    /// returned: the one holding the target for a dispatch.
    fn started_workload_evaluation(&self) -> Option<String> {
        let started = self.started.lock();
        self.admitted
            .lock()
            .iter()
            .find(|(target, reconciler)| {
                reconciler.as_str() == WORKLOAD_LIFECYCLE && started.contains(*target)
            })
            .map(|(target, _)| target.clone())
    }

    /// One poll of the admitted evaluation of `target`, inside the runtime. Pending leaves it
    /// where it is, unpolled until the next call; Ready hands its completion back to the scheduler
    /// (`record_completion`), which frees the target. Returns whether it completed.
    fn poll_evaluation(&self, action: &'static str, target: &str) -> Res<bool> {
        let scheduler = self.scheduler(action)?;
        let completion = self.rt.block_on(std::future::poll_fn(|cx| {
            let mut scheduler = scheduler.lock();
            let evaluation = scheduler
                .in_flight
                .iter_mut()
                .find(|(key, _)| key.as_str() == target)
                .map(|(_, evaluation)| evaluation);
            let Some(evaluation) = evaluation else { return Poll::Ready(None) };
            match evaluation.as_mut().poll(cx) {
                Poll::Ready(completion) => Poll::Ready(Some(completion)),
                Poll::Pending => Poll::Ready(None),
            }
        }));
        if self.admitted.lock().contains_key(target) {
            self.started.lock().insert(target.to_owned());
        }
        let Some(completion) = completion else { return Ok(false) };
        scheduler.lock().record_completion(completion);
        self.admitted.lock().remove(target);
        self.started.lock().remove(target);
        Ok(true)
    }

    /// Polls the evaluation of `target` until `cond(driver, returned)` holds, letting the runtime's
    /// own tasks run between polls. The injected clock does not move: the step's spec action
    /// passes no time (see `drive_through_deadline` for the one that does).
    fn drive(
        &self,
        action: &'static str,
        target: &str,
        what: &str,
        cond: impl FnMut(&Self, bool) -> bool,
    ) -> Res {
        self.drive_clocked(action, target, what, false, cond)
    }

    /// [`Self::drive`] with the injected clock passing one tick per `PUMPS_PER_TICK` pumps: only
    /// the step whose spec action is the passing of time (`LaunchDeadline`) uses it.
    fn drive_clocked(
        &self,
        action: &'static str,
        target: &str,
        what: &str,
        time_passes: bool,
        mut cond: impl FnMut(&Self, bool) -> bool,
    ) -> Res {
        let deadline = std::time::Instant::now() + DRIVE_BOUND;
        let mut idle = 0_usize;
        loop {
            self.poll_evaluation(action, target)?;
            let returned = !self.admitted.lock().contains_key(target);
            if cond(self, returned) {
                return Ok(());
            }
            if std::time::Instant::now() > deadline {
                return Err(StepError::Unsettled(format!("{action}: {what}")));
            }
            self.pump();
            idle += 1;
            if time_passes && idle.is_multiple_of(PUMPS_PER_TICK) {
                self.node(action)?.clock.tick(TICK);
            }
        }
    }

    /// `LaunchDeadline`: the workload evaluation holding the target, polled while the injected
    /// clock passes until `cond` holds.
    fn drive_through_deadline(
        &self,
        action: &'static str,
        what: &str,
        cond: impl FnMut(&Self, bool) -> bool,
    ) -> Res {
        let target = self.started_workload_evaluation().ok_or_else(|| {
            not_enabled(action, "no workload evaluation is holding the target for a dispatch")
        })?;
        self.drive_clocked(action, &target, what, true, cond)
    }

    /// [`Self::drive`] on the `WorkloadLifecycle` evaluation holding the target.
    fn drive_workload_evaluation(
        &self,
        action: &'static str,
        what: &str,
        cond: impl FnMut(&Self, bool) -> bool,
    ) -> Res {
        let target = self.started_workload_evaluation().ok_or_else(|| {
            not_enabled(action, "no workload evaluation is holding the target for a dispatch")
        })?;
        self.drive(action, &target, what, cond)
    }

    /// The target of the evaluation `reconciler` names: `workload/<id>` is shared by the
    /// workload, service and svid lifecycle reconcilers (A-SERIAL); the hydrator's is
    /// `service/<id>`.
    fn target_of(reconciler: &str) -> String {
        if reconciler == SERVICE_MAP_HYDRATOR {
            format!("service/{WORKLOAD}")
        } else {
            format!("workload/{WORKLOAD}")
        }
    }

    /// The evaluation `reconciler` names, admitted first.
    ///
    /// The broker admits one evaluation per target, oldest entry first. An evaluation of the
    /// named one's target admitted ahead of it fails the step, unless it is
    /// `svid-lifecycle`'s, which the spec does not model: that one is run to its end as the
    /// production loop does, and must move no compared variable and hold no dispatch. The
    /// check sees an entry the spec lacks only when this step finds it ahead of the named
    /// one (module doc).
    ///
    /// Every evaluation the spec enables has its entry queued, so production must have queued
    /// it: the interest router's submission is awaited within the settle bound, and a resync
    /// pass never stands in for it (the pass is the spec's `ResyncPass` step).
    fn evaluation_of(&self, action: &'static str, reconciler: &'static str) -> Res<String> {
        let target = Self::target_of(reconciler);
        for _ in 0..PUMPS_BEFORE_ADMISSION {
            self.pump();
        }
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        for _ in 0..IN_THE_WAY_BOUND {
            let holder = loop {
                if let Some(admitted) = self.admitted_target(reconciler) {
                    return Ok(admitted);
                }
                self.admit(action)?;
                if let Some(admitted) = self.admitted_target(reconciler) {
                    return Ok(admitted);
                }
                let holder = self.admitted.lock().get(&target).cloned();
                if holder.is_some() || std::time::Instant::now() > deadline {
                    break holder;
                }
                // Every evaluation the spec enables has its entry queued (A-SERIAL): the
                // router's submission may still be on its way to the broker.
                self.pump();
            };
            let Some(holder) = holder else {
                return Err(not_enabled(
                    action,
                    format!(
                        "the spec enables the {reconciler} evaluation of {target}, so its entry is queued; production queued none within the settle bound"
                    ),
                ));
            };
            if holder != SVID_LIFECYCLE {
                return Err(not_enabled(
                    action,
                    format!(
                        "the broker admitted the {holder} evaluation of {target} ahead of the {reconciler} evaluation the spec names; production queued an entry the spec does not have"
                    ),
                ));
            }
            let before = <WdState as State<Self>>::from_driver(self)
                .map_err(|error| production(format!("projection: {error}")))?;
            self.drive(action, &target, "the evaluation in the way ends", |driver, done| {
                done || driver.place.is_parked() || driver.reclaim_parked().is_some()
            })?;
            if self.admitted.lock().contains_key(&target) {
                return Err(not_enabled(
                    action,
                    format!(
                        "the {holder} evaluation of {target} was admitted ahead of the {reconciler} evaluation and holds the target for a dispatch"
                    ),
                ));
            }
            let after = <WdState as State<Self>>::from_driver(self)
                .map_err(|error| production(format!("projection: {error}")))?;
            if before != after {
                return Err(not_enabled(
                    action,
                    format!(
                        "the {holder} evaluation of {target} was admitted ahead of the {reconciler} evaluation and moved the compared state: {before:?} -> {after:?}"
                    ),
                ));
            }
        }
        Err(not_enabled(
            action,
            format!(
                "the broker admitted no {reconciler} evaluation (the spec enables the action): in flight {:?}",
                self.admitted.lock()
            ),
        ))
    }

    /// The declared Service's VIP while the allocator holds it. A held VIP is remembered as a
    /// lookup key only (see `fact_vip`); no projected value comes from the memory.
    fn held_vip(&self) -> Option<ServiceVip> {
        let head = self.head().ok().flatten()?;
        let digest = self.declared_digest(&head).ok()?;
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

    /// The listener facts as the port reports them, keyed by `fact_vip`; false with no key.
    fn facts_through_port(&self) -> Res<bool> {
        self.fact_vip().map_or(Ok(false), |vip| self.fact_held(&vip))
    }

    fn row_is(&self, a: i64, want: &[AllocState]) -> bool {
        self.state_of(a).is_some_and(|state| want.contains(&state))
    }

    fn present(&self) -> bool {
        matches!(self.presence("presence"), Ok(VolumePresence::Present))
    }

    /// The phase the Sim's gated `reclaim` is parked after (`None`: none in flight).
    fn reclaim_parked(&self) -> Option<ReclaimPhase> {
        self.node.as_ref().and_then(|node| node.backing.reclaim_parked_at(&workload_id()))
    }

    /// One spec step of the reclaim: the guard, then release exactly one phase and poll the
    /// evaluation holding the target until the pool parks the call after the next one.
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
        self.drive_workload_evaluation(
            action,
            &format!("the reclaim parks after {parks_after:?}"),
            |driver, _| driver.reclaim_parked() == Some(parks_after),
        )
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
    /// with nothing zeroed or removed and its evaluation returns; the claim is still held and the
    /// volume present.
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
        self.drive_workload_evaluation(
            "ReclaimHeld",
            "the refused reclaim ends and its evaluation returns",
            |driver, done| done && driver.reclaim_parked().is_none(),
        )?;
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
        self.drive_workload_evaluation(
            "ReclaimRemove",
            "the pool reports the volume absent and the evaluation returns",
            |driver, done| {
                done && matches!(driver.presence("presence"), Ok(VolumePresence::Absent))
            },
        )
    }

    /// The claim now reads `want`, or the step fails as a production mismatch.
    fn expect_claim(&self, action: &'static str, want: ClaimState, what: &str) -> Res {
        if self.claim_is(want) {
            Ok(())
        } else {
            Err(production(format!("{action}: {what}: the claim does not read {want:?}")))
        }
    }

    // ----- the reconcilers' evaluations ---------------------------------------------------------

    /// `EvaluateWorkload`: one WorkloadLifecycle evaluation of the workload's target. The
    /// injected clock first passes the teardown pacing's longest wait, so every paced action the
    /// planner plans is emitted (A-PACE). The evaluation is polled to its end, or to the point it
    /// holds the target for a dispatch that returns later: a placement parked before its row
    /// write (`WlPlaceWrite`) or the reclaim call parked after `Begun` (the reclaim steps).
    fn evaluate_workload(&self, vip_fail: bool) -> Res {
        let process = self.process("EvaluateWorkload")?;
        let intent = Arc::clone(&process.intent);
        self.node("EvaluateWorkload")?.clock.tick(PACE);
        let target = self.evaluation_of("EvaluateWorkload", WORKLOAD_LIFECYCLE)?;
        let before = intent.failed_deletes.load(Ordering::SeqCst);
        intent.fail_deletes.store(vip_fail, Ordering::SeqCst);
        let outcome = self.drive(
            "EvaluateWorkload",
            &target,
            "the evaluation ends or holds the target for its dispatch",
            |driver, done| done || driver.place.is_parked() || driver.reclaim_parked().is_some(),
        );
        intent.fail_deletes.store(false, Ordering::SeqCst);
        outcome?;
        if vip_fail && intent.failed_deletes.load(Ordering::SeqCst) == before {
            return Err(production(
                "EvaluateWorkload(vipFail): the evaluation did not attempt the allocator write",
            ));
        }
        Ok(())
    }

    /// `EvaluateService`: one ServiceLifecycle evaluation of the workload's target (the backend
    /// row write), polled to its end.
    fn evaluate_service(&self) -> Res {
        let target = self.evaluation_of("EvaluateService", SERVICE_LIFECYCLE)?;
        self.drive("EvaluateService", &target, "the evaluation ends", |_, done| done)
    }

    /// `ResyncPass`: the scheduler's periodic pass on the injected clock, which queues the
    /// entries of the shared target. The spec enables it with the target free; the pass is not
    /// started while a workload evaluation holds the target for a dispatch (the pace would
    /// cross a modelled deadline).
    fn resync_step(&self) -> Res {
        if self.started_workload_evaluation().is_some() {
            return Err(not_enabled(
                "ResyncPass",
                "a workload evaluation holds the target for a dispatch: the pass's clock would cross a modelled deadline",
            ));
        }
        self.node("ResyncPass")?.clock.tick(PACE);
        self.resync_pass("ResyncPass")
    }

    /// `EvaluateHydrator`: one ServiceMapHydrator evaluation of the service's target (the
    /// dataplane entry), polled to its end.
    fn evaluate_hydrator(&self) -> Res {
        let target = self.evaluation_of("EvaluateHydrator", SERVICE_MAP_HYDRATOR)?;
        self.drive("EvaluateHydrator", &target, "the evaluation ends", |_, done| done)
    }

    fn claim_is(&self, want: ClaimState) -> bool {
        matches!(self.claim("claim"), Ok(Ok(state)) if state == want)
    }

    /// `lvremove` is killed after the claim is released: the failed command leaves the volume
    /// present and inactive (a reclaim parked after `Released`, the removal fails and the call
    /// returns).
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
        // The killed removal leaves the volume with no device node, which the claim read reports.
        // `presence` is read only afterwards: it would consume the armed failure the removal is
        // waiting for.
        self.drive_workload_evaluation(
            "LvKill",
            "the failed removal ends the reclaim and its evaluation returns",
            |driver, done| {
                done && driver.reclaim_parked().is_none()
                    && matches!(
                        driver.claim("LvKill"),
                        Ok(Err(VolumeBackingError::NotFound { .. }))
                    )
            },
        )?;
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

    /// `GuestWrite` calls no production owner: a guest's write reaches the volume through the
    /// VMM's block device, a path no Overdrive port carries, and the only spec variable it moves
    /// (`dirty`) is model-only. The step is not a silent pass: the action's guard (a VMM holds
    /// the kernel claim on a present volume) is checked against the claim arbiter and a claim
    /// that is not held fails the step as `not enabled: GuestWrite`, and the projection the
    /// runner compares after the step shows that no compared variable moved in production.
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
        self.place_superseded = false;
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

    /// `Boot`: the new process comes up and boot reclamation ends the strays; the resync pass
    /// queues the workload's evaluation, which the next `EvaluateWorkload` takes (the spec's `due`).
    fn boot(&mut self) -> Res {
        self.boot_process()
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
        let trail = Arc::clone(&self.trail);
        if n == 1 {
            trail.lock().clear();
        }
        trail.lock().push(format!("{n}:{}", step.action_taken));
        switch!(step {
            Init => Self::at(&trail, run, n, "Init", self.init())?,
            CreateRead(sp: i64) => Self::at(&trail, run, n, "CreateRead", self.create_read(sp))?,
            CreateCommit => Self::at(&trail, run, n, "CreateCommit", self.commit_op("CreateCommit", K_CR))?,
            CreateConflict => Self::at(&trail, run, n, "CreateConflict", self.conflict_op("CreateConflict", K_CR))?,
            StopRead => Self::at(&trail, run, n, "StopRead", self.stop_read())?,
            StopCommit => Self::at(&trail, run, n, "StopCommit", self.lane_commit("StopCommit", K_ST))?,
            StopConflict => Self::at(&trail, run, n, "StopConflict", self.conflict_op("StopConflict", K_ST))?,
            RestartRead => Self::at(&trail, run, n, "RestartRead", self.restart_read())?,
            RestartCommit => Self::at(&trail, run, n, "RestartCommit", self.lane_commit("RestartCommit", K_RS))?,
            RestartConflict => {
                Self::at(&trail, run, n, "RestartConflict", self.conflict_op("RestartConflict", K_RS))?;
            }
            DeleteRead(vol: bool) => Self::at(&trail, run, n, "DeleteRead", self.delete_read(vol))?,
            DeleteCommit => Self::at(&trail, run, n, "DeleteCommit", self.delete_commit())?,
            DeleteConflict => Self::at(&trail, run, n, "DeleteConflict", self.conflict_op("DeleteConflict", K_DEL))?,
            DeleteSupersede => Self::at(&trail, run, n, "DeleteSupersede", self.delete_supersede())?,
            EvaluateWorkload(vipFail: bool) => {
                Self::at(&trail, run, n, "EvaluateWorkload", self.evaluate_workload(vipFail))?;
            }
            EvaluateService => Self::at(&trail, run, n, "EvaluateService", self.evaluate_service())?,
            EvaluateHydrator => Self::at(&trail, run, n, "EvaluateHydrator", self.evaluate_hydrator())?,
            ResyncPass => Self::at(&trail, run, n, "ResyncPass", self.resync_step())?,
            WlPlaceWrite => Self::at(&trail, run, n, "WlPlaceWrite", self.wl_place_write())?,
            LaunchEnsure(a: i64) => Self::at(&trail, run, n, "LaunchEnsure", self.launch_ensure(a))?,
            VmmSpawn(a: i64) => Self::at(&trail, run, n, "VmmSpawn", self.vmm_spawn(a))?,
            GuestReady(a: i64) => Self::at(&trail, run, n, "GuestReady", self.guest_ready(a))?,
            LaunchDeadline(a: i64) => {
                Self::at(&trail, run, n, "LaunchDeadline", self.launch_deadline(a))?;
            }
            ReclaimClaim => Self::at(&trail, run, n, "ReclaimClaim", self.reclaim_claim())?,
            ReclaimHeld => Self::at(&trail, run, n, "ReclaimHeld", self.reclaim_held())?,
            ReclaimZero => Self::at(&trail, run, n, "ReclaimZero", self.reclaim_zero())?,
            ReclaimRelease => Self::at(&trail, run, n, "ReclaimRelease", self.reclaim_release())?,
            ReclaimRemove => Self::at(&trail, run, n, "ReclaimRemove", self.reclaim_remove())?,
            LvKill => Self::at(&trail, run, n, "LvKill", self.lv_kill())?,
            GuestWrite => Self::at(&trail, run, n, "GuestWrite", self.guest_write())?,
            Drain => Self::at(&trail, run, n, "Drain", self.drain())?,
            CpCrash => Self::at(&trail, run, n, "CpCrash", self.cp_crash())?,
            Boot => Self::at(&trail, run, n, "Boot", self.boot())?,
        })
    }
}

// ----- the compared state ------------------------------------------------------------

/// The compared `wd_conf` variables, each read through its pinned accessor.
#[derive(Debug, Clone, PartialEq, Eq)]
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

impl WdState {
    /// The first variable on which the spec and production differ, named as
    /// `<variable>: spec <x>, production <y>`; `None` when they agree.
    fn divergence(&self, production: &Self) -> Option<String> {
        macro_rules! compare {
            ($($field:ident => $name:literal),+ $(,)?) => {
                $(
                    if self.$field != production.$field {
                        return Some(format!(
                            "{}: spec {:?}, production {:?}",
                            $name, self.$field, production.$field
                        ));
                    }
                )+
            };
        }
        compare!(
            ph => "ph", floor => "floor", body => "body", stop_flag => "stopF", row => "row",
            vol => "vol", claimed => "claimed", fr => "fr", vip => "vip", facts => "facts",
            backends => "backends", prog => "prog",
        );
        None
    }
}

thread_local! {
    /// The spec state of the step being checked: quint-connect derives it (`from_spec`) immediately
    /// before the driver's (`from_driver`) on one thread, and `from_driver` names the divergence
    /// (quint-connect reports any state difference as one generic message).
    static SPEC_OF_STEP: std::cell::RefCell<Option<WdState>> = const { std::cell::RefCell::new(None) };
}

impl State<WdDriver> for WdState {
    fn from_spec(value: Value) -> Result<Self> {
        let spec = Self::from_value(&value)?;
        SPEC_OF_STEP.with(|cell| *cell.borrow_mut() = Some(spec.clone()));
        Ok(spec)
    }

    fn from_driver(driver: &WdDriver) -> Result<Self> {
        // Each named run labels its own failures, so a pending run's RED names the run that
        // stopped, never a message another run shares.
        let projected = (|| -> Res<Self> {
            // The head first: every other variable is read only once the head is readable.
            let head = driver.head()?;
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
                    // The model's allocation index is the allocation ordinal, and the head's
                    // floor is one above the greatest ordinal it scoped (0 before any
                    // completion): the model's first index, 1, is the floor of a head that
                    // never completed a deletion.
                    let floor = head
                        .alloc_floor
                        .to_string()
                        .parse::<i64>()
                        .map_err(|error| {
                            StepError::Production(format!("the alloc floor: {error}"))
                        })?
                        .max(1);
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
            let projected = Self {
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
            };
            let spec = SPEC_OF_STEP.with(|cell| cell.borrow().clone());
            spec.and_then(|spec| spec.divergence(&projected))
                .map_or_else(|| Ok(projected), |text| Err(StepError::Divergence(text)))
        })();
        Ok(projected.map_err(|error| match error {
            StepError::Divergence(text) => {
                StepError::Divergence(format!("[run {}] {text}", driver.run))
            }
            other => StepError::Production(format!("[run {}] {other}", driver.run)),
        })?)
    }
}

// ----- named runs (critical scenarios, one per `wd_conf` run) -----------------------------
//
// Every run completes a deletion over at least one allocation row, so each projects the head's
// floor as one above the greatest ordinal the head scoped (the model's index is the ordinal).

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
/// I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC (via `Safety`). I_NO_LEAK and I_ZERO_ONLY_WITHOUT_LIVE_ALLOC rest on the model-only `dirty` / `leaked` and hold on the spec side only.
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
/// (via `Safety`; both rest on the model-only `dirty` / `leaked` and hold on the spec side only).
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
/// I_NO_LEAK, L_DELETE_COMPLETES' resume obligation (via `Safety`). I_NO_LEAK rests on the
/// model-only `leaked` and holds on the spec side only.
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
/// I_NO_LEAK rests on the model-only `leaked` and holds on the spec side only.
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
/// I_NO_LEAK and I_ZERO_ONLY_WITHOUT_LIVE_ALLOC rest on the model-only `dirty` / `leaked` and hold on the spec side only.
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

/// Randomized `wd_conf` traces (seed printed on failure). Invariants: every one of `Safety`; the ones resting on model-only variables (`dirty`, `leaked`)
/// hold on the spec side only.
/// CONTRACT_SHAPE: bounded-change.
///
/// The model index of an allocation is the ordinal its row carries; the spec issues it by the same
/// ordinal rule production uses (`max(floor, 1 + greatest in-scope row index)`).
#[quint_run(
    spec = "../../specs/quint/workload-deletion/workload_deletion.qnt",
    main = "wd_conf",
    seed = "1"
)]
fn quint_wd_randomized() -> impl Driver {
    WdDriver::for_run("randomized")
}
