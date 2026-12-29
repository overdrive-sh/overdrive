//! Integration coverage for fail-closed mTLS cleanup and the shared guest-network lifecycle.
//!
//! The earlier S-MIF-04/05 bodies that armed a per-allocation leg-F bind fault
//! were retired with B-7's per-allocation listener-branch deletion. The
//! action-shim source-local S-MIF-01 test retains the fail-closed row and
//! execution-gate regression for typed installation errors.
//!
//! The same file also drives predecessor-to-fresh-successor restart failure
//! boundaries over the same seam fixture: successor failure unwinds only
//! successor resources before exact-old cleanup, while predecessor stop
//! failure retains both distinct owners.
//!
//! The S-ND295-52 bodies drive the post-#295 action owner through
//! `dispatch_with_guest_network_provisioner_for_test` over the seam fixture of
//! `test-scenarios.md` § *Seam fixture* (one owner instance, one EXEC wiring
//! opened by its paired supervisor, one pool, one worker over sim ports). They
//! observe one ordered journal written by every participant at its own driven
//! port — the owner, the VM-shaped driver, the intercept — plus the pinned
//! structured events (`mtls.intercept.install.success`,
//! `guest_network.lease_retired`, `guest_network.lease_released`). Where an
//! oracle was active before #295, its retained assertions stay in an active
//! body and the #295 additions (lease events, the EXEC-gate wait) are a sibling
//! body pending the step that lands them, so no retained regression goes
//! unguarded in between. These seam bodies use sim ports only and need no
//! privilege.
//!
//! # Retired per-allocation listener-bind stimulus
//!
//! The previous S-MIF-04/05 integration bodies drove `dispatch` with a
//! `SimInterceptFault::TransparentListener` and required
//! `MtlsInterceptInstallFailed(stage = "leg_f_bind")`. B-7 makes listener
//! binding node-owned and deletes the per-allocation listener branch, so that
//! allocation-time bind stimulus has no production caller and those bodies
//! are removed with the branch. Shared-owner listener failures belong to the
//! node startup path. The existing source-local S-MIF-01 action-shim test
//! continues to assert the fail-closed row, stop, and gate outcome for typed
//! installation errors.
//!
//! # SUT state machine
//!
//! ```text
//!   Pending --provision netns--> spec{netns,host_veth,workload_addr} set
//!       |
//!       +-- driver.start Ok --> Running(row written, watcher parked)
//!               |
//!               +-- start_alloc Ok  --> on_alloc_running, release_for_exit_emission
//!               |
//!               +-- start_alloc Err --> [fail_closed_on_mtls_install]
//!                                          stop driver (best effort)
//!                                          write superseding Failed row
//!                                          emit LifecycleEvent
//!                                          RETURN — gate never released,
//!                                          on_alloc_running never fired,
//!                                          structural network torn down
//! ```
//!
//! On the fail-closed path, partial mTLS and structural-network cleanup finish
//! before the superseding Failed disposition is recorded; the exit gate stays
//! closed.
//!
//! # Universe (port-exposed observables only)
//!
//! Every `AllocStatusRow` written for the alloc IN WRITE ORDER, read off the
//! `ObservationStore::subscribe_all_events` stream (the LWW point-lookup
//! collapses a supersession to its winner, so the live subscription is the only
//! surface on which "Running FIRST, then Failed" is OBSERVED rather than
//! inferred); `RecordingDriver::{releases, on_alloc_running_calls}`; and
//! the shared guest-network owner's journalled `provision` / `teardown` calls and
//! the `guest_network.lease_*` events.
//!
//! # Test lane
//!
//! The seam bodies use simulated ports and need no privilege.

#![cfg(target_os = "linux")]
// Skip-on-no-privilege and executed-marker messages are the legitimate way
// these Tier-3 tests communicate their lane to the test log.
#![allow(clippy::print_stderr)]
#![allow(
    clippy::large_futures,
    reason = "GH #295 exact source-honest shared-network errors increase the existing composed dispatch future until the single cut lands"
)]
// A-1'/A-6'/A-8'/A-9' etc. read as prose labels in the scenario docs, not code.
#![allow(clippy::doc_markdown)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_transport::GuestFlowPorts;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use overdrive_control_plane::action_shim::{
    ShimError, dispatch_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::guest_network::{
    ForwardingActivation, ForwardingQuiescence, ForwardingRestore, GuestAddressPool,
    GuestNetworkError, GuestNetworkFact, GuestNetworkOperation, GuestNetworkPlan,
    GuestNetworkProvisioner, OwnerRepairComponent, QuiescenceHold, SharedGuestNetworkAudit,
    SharedGuestNetworkAuditError, SharedGuestNetworkOwner,
};

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::guest_network::{
    GuestNetworkExecGate, GuestNetworkExecSupervisor, GuestNetworkExecWiring,
    SharedGuestNetworkComponent,
};
use overdrive_core::id::{AllocationId, CertSerial, NodeId, SpiffeId, WorkloadId};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::IdentityRead;
use overdrive_core::traits::ca::{
    Ca, CaCertDer, CaCertPem, CaError, CaKeyPem, IntermediateHandle, RootCaHandle, SvidMaterial,
    SvidRequest, TrustBundle,
};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverStartClass,
    DriverStartFailure, DriverType, EndObservation, LaunchSupersession, Resources,
};
use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, ObservationStoreError,
};
use overdrive_core::transition_reason::TransitionReason;

use overdrive_dataplane::allocators::{PersistentServiceVipAllocator, VipRange};
use overdrive_sim::adapters::SimIdentityRead;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::mtls_enforcement::SimMtlsEnforcement;
use overdrive_sim::adapters::mtls_intercept::SimMtlsIntercept;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;
use overdrive_worker::mtls_intercept::InterceptPostcondition;
use overdrive_worker::mtls_intercept_port::{InterceptGuard, InterceptListener, MtlsIntercept};
use overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixture — every builder mirrors the sibling `alloc_netns_lifecycle.rs`, which
// is the only other test driving `dispatch` with `mtls_worker: Some(..)`.
// ---------------------------------------------------------------------------

/// A real `MtlsInterceptWorker` over a CALLER-SUPPLIED `MtlsIntercept`.
///
/// The sibling's own `build_worker()` takes no arguments and hard-wires
/// `HostMtlsIntercept`, so this test-local helper accepts the adapter the
/// scenario uses. The body below is otherwise the sibling's verbatim
/// (`alloc_netns_lifecycle.rs:110-125`): the same `SimIdentityRead` /
/// `SimMtlsEnforcement` / `SimMtlsResolve` / `SimClock` construction with their
/// real required arguments, with `intercept` as the 4th argument.
fn build_worker(intercept: Arc<dyn MtlsIntercept>) -> Arc<MtlsInterceptWorker> {
    let identity: Arc<dyn IdentityRead> = Arc::new(SimIdentityRead::new(BTreeMap::new(), None));
    let enforcement: Arc<dyn MtlsEnforcement> = Arc::new(SimMtlsEnforcement::new(
        identity,
        MtlsLimits::default(),
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
    ));
    let resolve: Arc<dyn overdrive_core::traits::mtls_resolve::MtlsResolve> =
        Arc::new(overdrive_sim::adapters::SimMtlsResolve::new(
            std::collections::BTreeMap::new(),
            overdrive_core::traits::mtls_resolve::MtlsResolution::NonMesh,
        ));
    Arc::new(MtlsInterceptWorker::new(enforcement, resolve, Arc::new(SimClock::new()), intercept))
}

/// A shared in-process `SimObservationStore` — the dispatch path writes the
/// alloc rows here; the assertions read them off its subscription surface.
fn build_obs() -> Arc<SimObservationStore> {
    Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node id")))
}

/// A VIP allocator the dispatch signature requires but neither arm under test
/// touches — a one-address pool suffices.
fn build_vip_allocator(
    store: Arc<dyn overdrive_core::traits::intent_store::IntentStore>,
) -> Arc<tokio::sync::Mutex<PersistentServiceVipAllocator>> {
    let cidr = ipnet::Ipv4Net::new(Ipv4Addr::new(10, 96, 0, 1), 32).expect("/32 prefix");
    let range = VipRange::new(vec![cidr], std::collections::BTreeSet::new()).expect("vip range");
    Arc::new(tokio::sync::Mutex::new(PersistentServiceVipAllocator::new(range, store)))
}

fn tick_now() -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
        tick: 0,
        deadline: now + Duration::from_secs(120),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    }
}

fn build_spec(alloc: &AllocationId) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: overdrive_core::SpiffeId::new("spiffe://overdrive.local/workload/mif")
            .expect("valid spiffe id"),
        driver: overdrive_core::traits::driver::DriverPayload::Vm(
            overdrive_core::traits::driver::VmPayload {
                volume: None,
                command: "/bin/true".to_owned(),
                args: Vec::new(),
                kernel: PathBuf::from("/nonexistent/kernel"),
                rootfs: PathBuf::from("/nonexistent/rootfs"),
                nested_virtualization: false,
            },
        ),
        resources: Resources {
            cpu: CpuQuantity::from_millis(50),
            memory: ByteSize::new(32 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        // The C3 provision seam SETS these — supplied `None` so the seam's own
        // assign/provision/inject runs for real.
        transport: None,
    }
}

/// Held identity fixture for paths whose subject was already issued before
/// dispatch. It prevents the SVID-audit write from consuming an injected
/// lifecycle-write refusal, keeping the fault pinned to `Running`.
fn held_svid(workload: &WorkloadId) -> SvidMaterial {
    SvidMaterial::new(
        CaCertPem::new("-----BEGIN CERTIFICATE-----\nLEAF\n-----END CERTIFICATE-----\n".into()),
        CaCertDer::new(vec![0xDE, 0xAD]),
        CertSerial::new("0badc0de").expect("serial parses"),
        SpiffeId::for_workload(workload),
        CaKeyPem::new("-----BEGIN PRIVATE KEY-----\nKEY\n-----END PRIVATE KEY-----\n".into()),
        UnixInstant::from_unix_duration(Duration::from_secs(1_700_003_600)),
    )
}

// ---------------------------------------------------------------------------
// S-ND295-52 test support: one ordered journal written by every participant
// at its own driven port, and the seam fixture of `test-scenarios.md`
// § *Seam fixture*.
// ---------------------------------------------------------------------------

/// One observed step of the action owner's start / cleanup sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The owner's `provision`.
    Provision,
    /// `Driver::start`.
    DriverStart,
    /// `start_alloc` installed the allocation's intercept elements.
    InterceptInstalled,
    /// The synchronous `mtls.intercept.install.success` event.
    InstallSuccessEvent,
    /// The owner's `activate`.
    Activate,
    /// `Driver::stop`.
    DriverStop,
    /// `guest_network.lease_retired`.
    LeaseRetired,
    /// `stop_alloc` released the allocation's intercept elements.
    ElementRelease,
    /// The owner's `teardown`.
    Teardown,
    /// `guest_network.lease_released`.
    LeaseReleased,
    /// `Driver::release_for_exit_emission` (the EXEC release).
    ReleaseForExitEmission,
    /// `Driver::on_alloc_running`.
    OnAllocRunning,
}

#[derive(Clone, Debug)]
struct JournalEntry {
    step: Step,
    /// The allocation the step names, when the participant knows it.
    alloc: Option<String>,
}

/// Append-only, ordered across every participant.
type Journal = Arc<parking_lot::Mutex<Vec<JournalEntry>>>;

fn record(journal: &Journal, step: Step, alloc: Option<&AllocationId>) {
    journal.lock().push(JournalEntry { step, alloc: alloc.map(ToString::to_string) });
}

/// The journal's steps for `alloc` (steps that name no allocation included),
/// with repeated consecutive element steps collapsed to one.
fn steps_for(journal: &Journal, alloc: &AllocationId) -> Vec<Step> {
    let entries = journal.lock().clone();
    for entry in &entries {
        eprintln!("[journal] {:?} {:?}", entry.step, entry.alloc);
    }
    let mut steps: Vec<Step> = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.alloc.as_deref().is_some_and(|named| named != alloc.as_str()) {
            continue;
        }
        let collapses = matches!(entry.step, Step::InterceptInstalled | Step::ElementRelease)
            && steps.last() == Some(&entry.step);
        if !collapses {
            steps.push(entry.step);
        }
    }
    steps
}

#[derive(Default)]
struct EventFields(BTreeMap<String, String>);

impl tracing::field::Visit for EventFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}").trim_matches('"').to_owned());
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }
}

/// Records the install-success event and the pinned lease events
/// (`guest_network.lease_retired` / `lease_released`, FD § "[REF] Component — node-wide guest-attachment admission (D-295-R6, R7, R8) — ACCEPTED 2026-09-24 (R7 user ruling of the same date)" (the lease events)).
#[derive(Clone)]
struct JournalLayer(Journal);

impl<S> Layer<S> for JournalLayer
where
    S: Subscriber,
{
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let mut fields = EventFields::default();
        event.record(&mut fields);
        let name = fields
            .0
            .get("event")
            .or_else(|| fields.0.get("name"))
            .cloned()
            .unwrap_or_else(|| event.metadata().name().to_owned());
        let step = match name.as_str() {
            "mtls.intercept.install.success" => Step::InstallSuccessEvent,
            "guest_network.lease_retired" => Step::LeaseRetired,
            "guest_network.lease_released" => Step::LeaseReleased,
            _ => return,
        };
        self.0.lock().push(JournalEntry { step, alloc: fields.0.get("alloc").cloned() });
    }
}

/// One queued failure of the next observation-store write: the store and the
/// typed error it returns.
struct StoreWriteFailure {
    store: Arc<SimObservationStore>,
    error: ObservationStoreError,
}

impl StoreWriteFailure {
    fn inject(self) {
        self.store.inject_write_failure(self.error);
    }
}

/// VM-shaped sim driver recording every lifecycle call in the journal.
struct JournalDriver {
    inner: SimDriver,
    journal: Journal,
    /// Queued when the driver is started: the shim has written the launch's
    /// `Pending` row by then (ADR-0353) and not yet the `Running` row, so the
    /// store failure lands on the `Running` write.
    fail_store_on_start: parking_lot::Mutex<Option<StoreWriteFailure>>,
}

#[async_trait::async_trait]
impl Driver for JournalDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        record(&self.journal, Step::DriverStart, Some(&spec.alloc));
        let failure = self.fail_store_on_start.lock().take();
        if let Some(failure) = failure {
            failure.inject();
        }
        self.inner.start(spec, supersession).await
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        record(&self.journal, Step::DriverStop, Some(&handle.alloc));
        self.inner.stop(handle).await
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        record(&self.journal, Step::ReleaseForExitEmission, Some(&handle.alloc));
        self.inner.release_for_exit_emission(handle).await;
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        record(&self.journal, Step::OnAllocRunning, Some(&spec.alloc));
        self.inner.on_alloc_running(spec);
    }
}

/// Element guard that journals its release.
struct JournalGuard {
    _inner: Box<dyn InterceptGuard>,
    journal: Journal,
}

impl InterceptGuard for JournalGuard {}

impl Drop for JournalGuard {
    fn drop(&mut self) {
        record(&self.journal, Step::ElementRelease, None);
    }
}

/// The listener type `MtlsIntercept::bind_transparent` returns. The DELIVER
/// step that carries B-7 (05-01 at the latest) changes it to
/// `Arc<dyn InterceptListener>` (FD § "[REF] Driven port — intercept listener (DISTILL gap B-7) — pinned 2026-09-25" (the pinned `bind_transparent` signature)); the delegation below is
/// unchanged by that step.
type BoundListener = Arc<dyn InterceptListener>;

/// Test-local intercept over `SimMtlsIntercept` that journals element
/// installation and release; `bind_transparent` delegates to the sim.
struct JournalIntercept {
    inner: SimMtlsIntercept,
    journal: Journal,
}

impl JournalIntercept {
    fn guard(&self, inner: Box<dyn InterceptGuard>) -> Box<dyn InterceptGuard> {
        Box::new(JournalGuard { _inner: inner, journal: Arc::clone(&self.journal) })
    }
}

impl MtlsIntercept for JournalIntercept {
    fn bind_transparent(
        &self,
        address: SocketAddrV4,
    ) -> overdrive_worker::mtls_intercept::Result<BoundListener> {
        self.inner.bind_transparent(address)
    }

    fn converge_shared(
        &self,
        prior: Option<&InterceptPostcondition>,
        leg_f: SocketAddrV4,
        leg_c: SocketAddrV4,
    ) -> overdrive_worker::mtls_intercept::Result<Box<dyn InterceptGuard>> {
        self.inner.converge_shared(prior, leg_f, leg_c)
    }

    fn observe_shared(
        &self,
    ) -> overdrive_worker::mtls_intercept::Result<Option<InterceptPostcondition>> {
        self.inner.observe_shared()
    }

    fn install_inbound(
        &self,
        virt: SocketAddrV4,
        leg_c_port: u16,
    ) -> overdrive_worker::mtls_intercept::Result<Box<dyn InterceptGuard>> {
        let guard = self.inner.install_inbound(virt, leg_c_port)?;
        record(&self.journal, Step::InterceptInstalled, None);
        Ok(self.guard(guard))
    }

    fn observe_shared_state(
        &self,
    ) -> overdrive_worker::mtls_intercept::Result<
        Option<overdrive_worker::mtls_intercept_port::InterceptState>,
    > {
        self.inner.observe_shared_state()
    }

    fn converge_allocation_elements(
        &self,
        expected: &overdrive_worker::mtls_intercept_port::InterceptMembers,
    ) -> overdrive_worker::mtls_intercept::Result<
        Option<overdrive_worker::mtls_intercept_port::InterceptState>,
    > {
        self.inner.converge_allocation_elements(expected)
    }

    fn remove_allocation_elements(
        &self,
        source_addr: Ipv4Addr,
        destinations: &[SocketAddrV4],
    ) -> overdrive_worker::mtls_intercept::Result<
        overdrive_worker::mtls_intercept_port::InterceptState,
    > {
        record(&self.journal, Step::ElementRelease, None);
        self.inner.remove_allocation_elements(source_addr, destinations)
    }
}

/// One `activate` refusal as the owner port returned it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActivationRefusal {
    /// The allocation the plan names.
    alloc: AllocationId,
    /// `(operation, expected, observed)` when the refusal is a source-less
    /// `GuestNetworkError::PostconditionMismatch`.
    mismatch: Option<(GuestNetworkOperation, GuestNetworkFact, Option<GuestNetworkFact>)>,
}

/// A workload CA that runs a one-shot hook when it mints a leaf, and delegates
/// every call to the sim CA. The mint is followed by the audit write
/// (`issued_certificates`), so a write failure queued from the hook lands on
/// that audit write and on no earlier observation write of the dispatch (the
/// launch's `Pending` row, ADR-0353, is written before the identity is issued).
struct HookedCa {
    inner: overdrive_sim::adapters::ca::SimCa,
    fail_store_on_issue: parking_lot::Mutex<Option<StoreWriteFailure>>,
}

impl HookedCa {
    fn new() -> Self {
        Self {
            inner: overdrive_sim::adapters::ca::SimCa::new(Arc::new(
                overdrive_sim::adapters::entropy::SimEntropy::new(295),
            )),
            fail_store_on_issue: parking_lot::Mutex::new(None),
        }
    }
}

impl Ca for HookedCa {
    fn root(&self) -> Result<RootCaHandle, CaError> {
        self.inner.root()
    }

    fn issue_intermediate(&self, node: &NodeId) -> Result<IntermediateHandle, CaError> {
        self.inner.issue_intermediate(node)
    }

    fn issue_svid(&self, req: &SvidRequest) -> Result<SvidMaterial, CaError> {
        let failure = self.fail_store_on_issue.lock().take();
        if let Some(failure) = failure {
            failure.inject();
        }
        self.inner.issue_svid(req)
    }

    fn trust_bundle(&self) -> Result<TrustBundle, CaError> {
        self.inner.trust_bundle()
    }
}

/// The one owner instance: a journaling decorator over the pinned
/// `SimSharedGuestNetworkOwner`. With `refuse_activation`, `activate` returns
/// a typed post-set-up mismatch instead of delegating. When an activation hold
/// is armed, the next `activate` is journalled on entry and then waits for one
/// permit before it reaches the owner (an activation in flight). Every
/// activation refusal is recorded as the port returned it.
struct JournalOwner {
    inner: Arc<SimSharedGuestNetworkOwner>,
    journal: Journal,
    refuse_activation: bool,
    refusals: parking_lot::Mutex<Vec<ActivationRefusal>>,
    teardown_probe: parking_lot::Mutex<Option<TeardownProbe>>,
}

/// Watches one allocation's `teardown`: whether the worker had already
/// stop-converged that allocation's interception when the owner tore its
/// attachment down.
struct TeardownProbe {
    worker: Arc<MtlsInterceptWorker>,
    alloc: AllocationId,
    observed_stopped: Option<bool>,
}

impl JournalOwner {
    /// Arm the probe for `alloc`'s teardown.
    fn probe_teardown_of(&self, worker: &Arc<MtlsInterceptWorker>, alloc: &AllocationId) {
        *self.teardown_probe.lock() = Some(TeardownProbe {
            worker: Arc::clone(worker),
            alloc: alloc.clone(),
            observed_stopped: None,
        });
    }

    /// Whether the probed allocation's interception was stop-converged at its
    /// teardown (`false` when its teardown never ran).
    fn teardown_observed_stopped(&self) -> bool {
        self.teardown_probe
            .lock()
            .as_ref()
            .and_then(|probe| probe.observed_stopped)
            .unwrap_or(false)
    }

    const fn new(
        inner: Arc<SimSharedGuestNetworkOwner>,
        journal: Journal,
        refuse_activation: bool,
    ) -> Self {
        Self {
            inner,
            journal,
            refuse_activation,
            refusals: parking_lot::Mutex::new(Vec::new()),
            teardown_probe: parking_lot::Mutex::new(None),
        }
    }

    /// Every activation refusal, in call order.
    fn refusals(&self) -> Vec<ActivationRefusal> {
        self.refusals.lock().clone()
    }

    fn record_refusal(&self, plan: &GuestNetworkPlan, error: &GuestNetworkError) {
        let mismatch = match error {
            GuestNetworkError::PostconditionMismatch { operation, expected, observed } => {
                Some((*operation, expected.clone(), observed.clone()))
            }
            _ => None,
        };
        self.refusals.lock().push(ActivationRefusal { alloc: plan.alloc().clone(), mismatch });
    }
}

#[async_trait::async_trait]
impl GuestNetworkProvisioner for JournalOwner {
    async fn provision(
        &self,
        plan: &GuestNetworkPlan,
    ) -> overdrive_control_plane::guest_network::Result<()> {
        record(&self.journal, Step::Provision, Some(plan.alloc()));
        self.inner.provision(plan).await
    }

    async fn activate(
        &self,
        plan: &GuestNetworkPlan,
    ) -> overdrive_control_plane::guest_network::Result<ForwardingActivation> {
        record(&self.journal, Step::Activate, Some(plan.alloc()));
        let result = if self.refuse_activation {
            Err(GuestNetworkError::PostconditionMismatch {
                operation: GuestNetworkOperation::ForwardingActivate,
                expected: GuestNetworkFact::ControlSession {
                    alloc: plan.alloc().clone(),
                    cid: plan.assignment().cid(),
                    live: true,
                },
                observed: Some(GuestNetworkFact::ControlSession {
                    alloc: plan.alloc().clone(),
                    cid: plan.assignment().cid(),
                    live: false,
                }),
            })
        } else {
            self.inner.activate(plan).await
        };
        if let Err(error) = &result {
            self.record_refusal(plan, error);
        }
        result
    }

    async fn teardown(
        &self,
        plan: &GuestNetworkPlan,
    ) -> overdrive_control_plane::guest_network::Result<()> {
        record(&self.journal, Step::Teardown, Some(plan.alloc()));
        if let Some(probe) = self.teardown_probe.lock().as_mut()
            && probe.alloc == *plan.alloc()
        {
            probe.observed_stopped = Some(
                probe.worker.leg_c_addr(&probe.alloc).is_none()
                    && probe.worker.alloc_stop_converged_for_test(&probe.alloc),
            );
        }
        self.inner.teardown(plan).await
    }

    async fn await_activation_ready(&self, plan: &GuestNetworkPlan) {
        // A refused activation is an `Err` answer, which the wait resolves on.
        if !self.refuse_activation {
            self.inner.await_activation_ready(plan).await;
        }
    }
}

#[async_trait::async_trait]
impl overdrive_core::guest_transport::dial::GuestStreamDial for JournalOwner {
    async fn dial(
        &self,
        target: std::net::SocketAddrV4,
        purpose: overdrive_core::guest_transport::dial::DialPurpose,
    ) -> Result<
        overdrive_core::guest_transport::dial::GuestStream,
        overdrive_core::guest_transport::dial::GuestDialError,
    > {
        self.inner.dial(target, purpose).await
    }
}

#[async_trait::async_trait]
impl SharedGuestNetworkOwner for JournalOwner {
    async fn probe_startup(&self) -> overdrive_control_plane::guest_network::Result<()> {
        self.inner.probe_startup().await
    }

    async fn sweep_stale(&self) -> overdrive_control_plane::guest_network::Result<()> {
        self.inner.sweep_stale().await
    }

    async fn converge_shared(&self) -> overdrive_control_plane::guest_network::Result<()> {
        self.inner.converge_shared().await
    }

    async fn repair_shared(
        &self,
        component: OwnerRepairComponent,
    ) -> overdrive_control_plane::guest_network::Result<()> {
        let _ = component;
        self.inner.converge_shared().await
    }

    fn flow_ports(&self) -> Option<GuestFlowPorts> {
        self.inner.flow_ports()
    }

    fn leaked_quiescence_holds(&self) -> u32 {
        self.inner.leaked_quiescence_holds()
    }

    async fn audit_shared(&self) -> Result<SharedGuestNetworkAudit, SharedGuestNetworkAuditError> {
        self.inner.audit_shared().await
    }

    async fn quiesce(&self) -> (QuiescenceHold, ForwardingQuiescence) {
        self.inner.quiesce().await
    }

    async fn restore(
        &self,
        hold: QuiescenceHold,
    ) -> Result<ForwardingRestore, overdrive_control_plane::guest_network::QuiescenceRestoreError>
    {
        self.inner.restore(hold).await
    }
}

/// The seam fixture (`test-scenarios.md` § *Seam fixture*): one owner
/// instance, one EXEC wiring over the fixture clock, one pool from
/// `GuestAddressPool::new`, and one worker over sim ports.
///
/// Until DELIVER 05-01 cuts the pinned `AppState` constructors (FD § "[REF] Driven port — TAP activation gate (D-295-R5) — ACCEPTED 2026-09-24" (the `AppState` constructors)),
/// `AppState::new` takes today's inputs, and the owner reaches dispatch only
/// as the seam's `provisioner`; the gate and pool are held here. 05-01 changes
/// only the constructor call in [`SeamFixture::new`]: it passes `worker`,
/// `owner`, `wiring.gate()`, and `guest_pool` to `AppState::new`, so
/// `AppState`'s owner and the seam's provisioner are the one instance.
struct SeamFixture {
    _tmp: TempDir,
    state: Arc<overdrive_control_plane::AppState>,
    obs: Arc<SimObservationStore>,
    worker: Arc<MtlsInterceptWorker>,
    owner: Arc<JournalOwner>,
    supervisor: Arc<GuestNetworkExecSupervisor>,
    _exec_gate: Arc<GuestNetworkExecGate>,
    _guest_pool: Arc<GuestAddressPool>,
}

impl SeamFixture {
    async fn new(
        driver: Arc<dyn Driver>,
        intercept: Arc<dyn MtlsIntercept>,
        owner: Arc<JournalOwner>,
        identity: Arc<overdrive_control_plane::identity_mgr::IdentityMgr>,
    ) -> Self {
        let ca = Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(295),
        )));
        Self::new_with_ca(driver, intercept, owner, identity, ca).await
    }

    /// [`SeamFixture::new`] over a caller-supplied workload CA.
    async fn new_with_ca(
        driver: Arc<dyn Driver>,
        intercept: Arc<dyn MtlsIntercept>,
        owner: Arc<JournalOwner>,
        identity: Arc<overdrive_control_plane::identity_mgr::IdentityMgr>,
        ca: Arc<dyn Ca>,
    ) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let store_path = tmp.path().join("intent.redb");
        let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
        let obs = build_obs();
        let clock: Arc<SimClock> = Arc::new(SimClock::new());
        let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as _);
        let worker = build_worker(intercept);
        let guest_pool = Arc::new(GuestAddressPool::new(
            ipnet::Ipv4Net::new(Ipv4Addr::new(100, 95, 0, 0), 16).expect("node guest prefix"),
            Ipv4Addr::new(100, 95, 0, 1),
            Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0x295)),
        ));
        let mut runtime =
            overdrive_control_plane::reconciler_runtime::ReconcilerRuntime::new_with_redb_view_store_for_test(
                tmp.path(),
             std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)))
            .expect("runtime");
        runtime
            .register(overdrive_control_plane::noop_heartbeat())
            .await
            .expect("register heartbeat");
        owner
            .converge_shared()
            .await
            .expect("the fixture's shared guest-network owner is converged");
        let state = overdrive_control_plane::AppState::new(
            Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>,
            store_path,
            Arc::clone(&obs) as Arc<dyn ObservationStore>,
            Arc::new(runtime),
            driver,
            clock,
            Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
            ca,
            identity,
            NodeId::new("node-001").expect("node id"),
            build_vip_allocator(
                Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
            ),
            overdrive_control_plane::test_empty_listener_facts(),
            Ipv4Addr::LOCALHOST,
            Arc::clone(&worker),
            Arc::clone(&owner) as Arc<dyn SharedGuestNetworkOwner>,
            wiring.gate(),
            Arc::clone(&guest_pool),
            false,
        );
        Self {
            _tmp: tmp,
            state: Arc::new(state),
            obs,
            worker,
            owner,
            supervisor: wiring.supervisor(),
            _exec_gate: wiring.gate(),
            _guest_pool: guest_pool,
        }
    }

    /// Open the fixture's EXEC gate through its paired supervisor, as a
    /// dispatch that reaches `claim_release` requires.
    fn open_exec(&self) {
        assert!(self.supervisor.open_after_boot(), "the fixture's gate leaves BootClosed once");
    }

    async fn dispatch(&self, action: Action) -> Result<(), ShimError> {
        let tick = tick_now();
        Box::pin(dispatch_with_guest_network_provisioner_for_test(
            vec![action],
            self.state.as_ref(),
            &tick,
            self.owner.as_ref(),
        ))
        .await
    }
}

/// A seam fixture over the journaling participants, with the journal layer
/// installed as the thread's default subscriber for the returned guard's
/// lifetime. The journaling driver is returned so a test can arm its store failure.
async fn journaled_fixture(
    inner_owner: Arc<SimSharedGuestNetworkOwner>,
    refuse_activation: bool,
) -> (SeamFixture, Journal, tracing::subscriber::DefaultGuard, Arc<JournalDriver>) {
    let journal: Journal = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let guard = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(JournalLayer(Arc::clone(&journal))),
    );
    let driver = Arc::new(JournalDriver {
        inner: SimDriver::new(DriverType::Vm),
        journal: Arc::clone(&journal),
        fail_store_on_start: parking_lot::Mutex::new(None),
    });
    let fixture = SeamFixture::new(
        Arc::clone(&driver) as Arc<dyn Driver>,
        Arc::new(JournalIntercept {
            inner: SimMtlsIntercept::new(),
            journal: Arc::clone(&journal),
        }),
        Arc::new(JournalOwner::new(inner_owner, Arc::clone(&journal), refuse_activation)),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
    )
    .await;
    (fixture, journal, guard, driver)
}

// ---------------------------------------------------------------------------
// Universe readers
// ---------------------------------------------------------------------------

/// Which production arm to drive. The two carry byte-identical guard blocks
/// TODAY; keeping them as separate drives is what defends against a FUTURE
/// DIVERGENT EDIT to one of them.
#[derive(Clone, Copy)]
enum Arm {
    Start,
    Restart,
}

/// Seed an eligible terminal predecessor so the `RestartAllocation` arm's
/// `find_prior_alloc_row` resolves `(workload_id, node_id)`.
///
/// `counter: 0` supplies a stable accepted predecessor timestamp; successor
/// writes use a distinct key and never dominate or overwrite it.
async fn seed_restart_predecessor(
    obs: &dyn ObservationStore,
    alloc: &AllocationId,
    workload: &WorkloadId,
    node: &NodeId,
) {
    // A predecessor already started through the seam holds a Running row; the
    // terminal row must dominate it under the store's last-write-wins order.
    let counter = obs
        .alloc_status_row(alloc)
        .await
        .expect("prior row read")
        .map_or(0, |prior| prior.updated_at.counter + 1);
    let row = AllocStatusRow {
        alloc_id: alloc.clone(),
        workload_id: workload.clone(),
        node_id: node.clone(),
        state: AllocState::Failed,
        updated_at: LogicalTimestamp { counter, writer: node.clone() },
        reason: Some(TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(17),
            signal: None,
            stderr_tail: None,
        }),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    obs.write_alloc_lifecycle(
        row,
        overdrive_core::traits::observation_store::TransitionSource::Reconciler,
    )
    .await
    .expect("seed prior Running alloc row");
}

// Rejected initial Running writes. Network provisioning precedes
// Driver::start, so the provisioned network owner must unwind even though the
// observation store cannot record the initial Running row.
//
// The two RETAINED bodies keep the structural-unwind oracle they carried while
// active (at `3cc00933`): over the veth provisioner, the rejection surfaces,
// the driver started once, the one provisioned owner is torn down, and its slot
// is released. The lease-event contract that the shared guest-network owner
// adds (FD § "[REF] Component — node-wide guest-attachment admission (D-295-R6, R7, R8) — ACCEPTED 2026-09-24 (R7 user ruling of the same date)" (the retirement points and the lease events)) is
// asserted by the two sibling bodies over the seam fixture, pending 06-03.
// ---------------------------------------------------------------------------

struct LeaseRunningWriteRejectOutcome {
    result: Result<(), ShimError>,
    alloc: AllocationId,
    steps: Vec<Step>,
}

/// Drive the production start/restart arm through a rejected initial Running
/// write after provision and driver start, over the seam fixture and its one
/// shared guest-network owner.
async fn drive_running_write_rejection_over_the_seam(arm: Arm) -> LeaseRunningWriteRejectOutcome {
    let (fixture, journal, _trace_guard, driver) =
        journaled_fixture(Arc::new(SimSharedGuestNetworkOwner::default()), false).await;
    fixture.open_exec();
    let alloc = AllocationId::new(match arm {
        Arm::Start => "running-write-reject-start",
        Arm::Restart => "running-write-reject-restart",
    })
    .expect("valid allocation id");
    let predecessor = AllocationId::new("running-write-reject-restart-predecessor")
        .expect("valid predecessor allocation id");
    let successor = AllocationId::new("running-write-reject-restart-successor")
        .expect("valid successor allocation id");
    let effect_alloc = if matches!(arm, Arm::Start) { alloc.clone() } else { successor.clone() };
    let workload = WorkloadId::new("svc-running-write-reject").expect("valid workload id");
    let node = NodeId::new("node-001").expect("valid node id");
    fixture.state.identity.hold(effect_alloc.clone(), held_svid(&workload));
    let action = match arm {
        Arm::Start => Action::StartAllocation {
            alloc_id: alloc.clone(),
            workload_id: workload,
            node_id: node,
            spec: build_spec(&alloc),
            kind: WorkloadKind::Service,
            ordinal: overdrive_core::id::AllocationOrdinal::first(),
        },
        Arm::Restart => {
            seed_restart_predecessor(fixture.obs.as_ref(), &predecessor, &workload, &node).await;
            Action::RestartAllocation {
                alloc_id: predecessor,
                spec: build_spec(&successor),
                kind: WorkloadKind::Service,
                ordinal: overdrive_core::id::AllocationOrdinal::first(),
            }
        }
    };
    // ADR-0353: the launch's `Pending` row is written before the driver starts,
    // so the rejection is queued when the driver starts, ahead of the `Running`
    // write only (the store's existing `inject_write_failure` seam).
    let obs = Arc::clone(&fixture.obs);
    *driver.fail_store_on_start.lock() = Some(StoreWriteFailure {
        store: obs,
        error: ObservationStoreError::Unreachable { peer: "rejected-running-write".to_owned() },
    });
    let result = fixture.dispatch(action).await;
    let steps = steps_for(&journal, &effect_alloc);
    LeaseRunningWriteRejectOutcome { result, alloc: effect_alloc, steps }
}

fn position(steps: &[Step], step: Step) -> Option<usize> {
    steps.iter().position(|candidate| *candidate == step)
}

fn assert_running_write_rejection_retires_then_releases(
    scenario: &str,
    outcome: &LeaseRunningWriteRejectOutcome,
) {
    assert!(
        matches!(&outcome.result, Err(ShimError::Observation(_))),
        "{scenario}: the injected initial Running write rejection must surface; got {:?}",
        outcome.result
    );
    let steps = &outcome.steps;
    assert_eq!(
        steps.get(..2),
        Some([Step::Provision, Step::DriverStart].as_slice()),
        "{scenario}: provision precedes the one driver start of {}; journal {steps:?}",
        outcome.alloc
    );
    for once in [Step::DriverStop, Step::LeaseRetired, Step::Teardown, Step::LeaseReleased] {
        assert_eq!(
            steps.iter().filter(|step| **step == once).count(),
            1,
            "{scenario}: exactly one {once:?} for {}; journal {steps:?}",
            outcome.alloc
        );
    }
    let driver_stop = position(steps, Step::DriverStop);
    let retired = position(steps, Step::LeaseRetired);
    let teardown = position(steps, Step::Teardown);
    let released = position(steps, Step::LeaseReleased);
    assert!(
        retired < driver_stop && driver_stop < teardown && teardown < released,
        "{scenario}: the lease is Retiring before the driver stops and the attachment's teardown, which precedes its \
         release; journal {steps:?}"
    );
    assert_eq!(
        steps.last(),
        Some(&Step::LeaseReleased),
        "{scenario}: the lease is released last; journal {steps:?}"
    );
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-06 — Start publishes no partial attachment
/// A rejected fresh-start Running write over the shared guest-network owner
/// retires the lease before its attachment's teardown and releases it last.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn start_running_write_rejection_retires_the_lease_before_teardown_and_releases_it_last() {
    let outcome = drive_running_write_rejection_over_the_seam(Arm::Start).await;
    assert_running_write_rejection_retires_then_releases("fresh start", &outcome);
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-06 — Start publishes no partial attachment
/// A rejected restarted Running write over the shared guest-network owner
/// follows the same retire-then-release unwind for the successor.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn restart_running_write_rejection_retires_the_lease_before_teardown_and_releases_it_last() {
    let outcome = drive_running_write_rejection_over_the_seam(Arm::Restart).await;
    assert_running_write_rejection_retires_then_releases("restart", &outcome);
}

/// The accepted failure projection of an activation `Err` (FD § "[REF] Driven port — TAP activation gate (D-295-R5) — ACCEPTED 2026-09-24" (the activation failure projection)):
/// lease retired, `driver.stop`, `stop_alloc`, teardown, lease released last;
/// a dominating Failed row; zero EXEC release.
async fn assert_activation_failure_projection(
    scenario: &str,
    fixture: &SeamFixture,
    journal: &Journal,
    alloc: &AllocationId,
) {
    let steps = steps_for(journal, alloc);
    assert_eq!(
        steps,
        [
            Step::Provision,
            Step::DriverStart,
            Step::InstallSuccessEvent,
            Step::Activate,
            Step::LeaseRetired,
            Step::DriverStop,
            Step::ElementRelease,
            Step::Teardown,
            Step::LeaseReleased,
        ],
        "{scenario}: an activation failure retires the lease, stops the VMM, stops protection, \
         tears down, and releases the lease last, never releasing EXEC"
    );
    assert_eq!(fixture.worker.stop_alloc_calls_for_test(), 1, "{scenario}: one protection stop");
    let row = fixture
        .obs
        .alloc_status_row(alloc)
        .await
        .expect("activation-failure row read succeeds")
        .expect("activation-failure row is retained");
    assert_eq!(row.state, AllocState::Failed, "{scenario}: the Failed row dominates Running");
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadNetnsProvisionFailed { ref stage, .. })
                if stage == "guest_network_activate"
        ),
        "{scenario}: the Failed row names the activation stage; got {:?}",
        row.reason
    );
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-52 — The action shim raises the TAP after the protection-live event and before the command
/// CONTRACT_SHAPE: bounded-change.
///
/// The RETAINED ordering: start_alloc, the protection-live event, activation,
/// the running hook, then the EXEC release — probe supervision is registered
/// before the exit-event gate opens, so an exit emitted the instant the gate
/// releases always finds its supervisor (service-allocation-readiness-and-ending
/// D3, ADR-0256). It holds with or without the EXEC
/// gate wait; the wait itself is the sibling body pending 12-01. The seam
/// fixture is all sim ports and needs no privilege.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn tap_activation_occurs_after_intercept_success_and_before_exec_release() {
    let (fixture, journal, _trace_guard, _driver) =
        journaled_fixture(Arc::new(SimSharedGuestNetworkOwner::default()), false).await;
    fixture.worker.start_shared_owner().await.expect("the worker's shared owner is healthy");
    fixture.open_exec();
    let alloc = AllocationId::new("gti-activation-order").expect("valid alloc id");
    let action = Action::StartAllocation {
        alloc_id: alloc.clone(),
        workload_id: WorkloadId::new("svc-gti-activation-order").expect("valid workload id"),
        node_id: NodeId::new("node-001").expect("valid node id"),
        spec: build_spec(&alloc),
        kind: WorkloadKind::Service,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };

    fixture.dispatch(action).await.expect("the activated start completes");

    assert_eq!(
        steps_for(&journal, &alloc),
        [
            Step::Provision,
            Step::DriverStart,
            Step::InstallSuccessEvent,
            Step::Activate,
            Step::OnAllocRunning,
            Step::ReleaseForExitEmission,
        ],
        "start_alloc, then the protection-live event, then activation, then the running hook \
         (probe supervision registered), then the EXEC release"
    );

    fixture.worker.stop_alloc(&alloc).await.expect("allocation protection teardown succeeds");
    fixture.worker.shutdown_owner().await.expect("the shared owner shuts down");
}

/// Whether the journal holds `step` for `alloc` (silent, for polling).
fn journal_has(journal: &Journal, alloc: &AllocationId, step: Step) -> bool {
    journal.lock().iter().any(|entry| {
        entry.step == step && entry.alloc.as_deref().is_none_or(|a| a == alloc.as_str())
    })
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-52 — The action shim raises the TAP after the protection-live event and before the command
/// CONTRACT_SHAPE: bounded-change.
///
/// The activation step claims the EXEC gate first (FD § "[REF] Driven port — TAP activation gate (D-295-R5) — ACCEPTED 2026-09-24" (the
/// action-shim order; waiting on the EXEC gate)): with the fixture's gate
/// Recovering, the start parks after the protection-live event and reaches no
/// `activate`, no EXEC release, and no running hook; the reopen lets it
/// activate exactly once, release the command, and keep its Running row.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn tap_activation_waits_on_a_recovering_exec_gate_and_runs_once_after_reopen() {
    let (fixture, journal, _trace_guard, _driver) =
        journaled_fixture(Arc::new(SimSharedGuestNetworkOwner::default()), false).await;
    let fixture = Arc::new(fixture);
    fixture.worker.start_shared_owner().await.expect("the worker's shared owner is healthy");
    fixture.open_exec();
    assert!(
        fixture.supervisor.begin_recovery(SharedGuestNetworkComponent::FlowListeners),
        "the fixture's paired supervisor moves the gate from Open to Recovering"
    );
    let alloc = AllocationId::new("gti-activation-waits").expect("valid alloc id");
    let action = Action::StartAllocation {
        alloc_id: alloc.clone(),
        workload_id: WorkloadId::new("svc-gti-activation-waits").expect("valid workload id"),
        node_id: NodeId::new("node-001").expect("valid node id"),
        spec: build_spec(&alloc),
        kind: WorkloadKind::Service,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    let task = {
        let fixture = Arc::clone(&fixture);
        tokio::spawn(async move { fixture.dispatch(action).await })
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while !journal_has(&journal, &alloc, Step::InstallSuccessEvent) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the start reaches the protection-live event");
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    assert!(!task.is_finished(), "the start waits on the recovering EXEC gate");
    assert_eq!(
        steps_for(&journal, &alloc),
        [Step::Provision, Step::DriverStart, Step::InstallSuccessEvent],
        "while Recovering there is no activation, no EXEC release, and no running hook"
    );

    assert!(
        fixture.supervisor.complete_attempt(std::collections::BTreeSet::new()),
        "the recovery completes and reopens the gate"
    );
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the start completes after the reopen")
        .expect("the dispatch task joins")
        .expect("the activated start completes");
    assert_eq!(
        steps_for(&journal, &alloc),
        [
            Step::Provision,
            Step::DriverStart,
            Step::InstallSuccessEvent,
            Step::Activate,
            Step::OnAllocRunning,
            Step::ReleaseForExitEmission,
        ],
        "after the reopen: exactly one activation, then the running hook, then the EXEC release"
    );
    let row = fixture
        .obs
        .alloc_status_row(&alloc)
        .await
        .expect("row read succeeds")
        .expect("the started allocation has a row");
    assert_eq!(row.state, AllocState::Running, "an observed recovery writes no Failed row");

    fixture.worker.stop_alloc(&alloc).await.expect("allocation protection teardown succeeds");
    fixture.worker.shutdown_owner().await.expect("the shared owner shuts down");
}

/// Driver double whose async EXEC release is deliberately held. Its drop
/// marker makes cancellation observable without starting a second task inside
/// the method.
struct HoldingReleaseDriver {
    inner: SimDriver,
    release_entered: tokio::sync::Semaphore,
    release_permit: tokio::sync::Semaphore,
    release_cancelled: AtomicBool,
    release_completed: AtomicBool,
    on_alloc_running_called: AtomicBool,
    release_started: AtomicBool,
}

impl HoldingReleaseDriver {
    fn new() -> Self {
        Self {
            inner: SimDriver::new(DriverType::Vm),
            release_entered: tokio::sync::Semaphore::new(0),
            release_permit: tokio::sync::Semaphore::new(0),
            release_cancelled: AtomicBool::new(false),
            release_completed: AtomicBool::new(false),
            on_alloc_running_called: AtomicBool::new(false),
            release_started: AtomicBool::new(false),
        }
    }
}

struct HeldReleaseDrop<'a> {
    cancelled: &'a AtomicBool,
    completed: bool,
}

impl Drop for HeldReleaseDrop<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

#[async_trait::async_trait]
impl Driver for HoldingReleaseDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        self.inner.start(spec, supersession).await
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        self.inner.stop(handle).await
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        let mut drop_marker =
            HeldReleaseDrop { cancelled: &self.release_cancelled, completed: false };
        self.release_started.store(true, Ordering::SeqCst);
        self.release_entered.add_permits(1);
        self.release_permit.acquire().await.expect("release permit remains open").forget();
        self.inner.release_for_exit_emission(handle).await;
        self.release_completed.store(true, Ordering::SeqCst);
        drop_marker.completed = true;
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        assert!(
            !self.release_started.load(Ordering::SeqCst),
            "on_alloc_running must precede the async release for {}",
            spec.alloc
        );
        self.on_alloc_running_called.store(true, Ordering::SeqCst);
    }
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-27 / S-ND295-28 — One guest-command gate; recovery never leaks or wrongly releases a command
/// CONTRACT_SHAPE: bounded-change.
///
/// The RETAINED action-shim await/cancellation contract, kept as its own body
/// when S-ND295-52 retargeted its former home: after activation the start arm
/// registers the running hook and then awaits the async EXEC release in place;
/// cancelling the dispatch while that release is held drops the same release
/// future, and the release never completes afterwards. The running hook already
/// ran before the release began and is not undone.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn cancelling_dispatch_while_the_exec_release_is_held_drops_that_release() {
    let journal: Journal = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let _trace_guard = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(JournalLayer(Arc::clone(&journal))),
    );
    let driver = Arc::new(HoldingReleaseDriver::new());
    let fixture = Arc::new(
        SeamFixture::new(
            Arc::clone(&driver) as Arc<dyn Driver>,
            Arc::new(JournalIntercept {
                inner: SimMtlsIntercept::new(),
                journal: Arc::clone(&journal),
            }),
            Arc::new(JournalOwner::new(
                Arc::new(SimSharedGuestNetworkOwner::default()),
                Arc::clone(&journal),
                false,
            )),
            Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        )
        .await,
    );
    fixture.worker.start_shared_owner().await.expect("the worker's shared owner is healthy");
    fixture.open_exec();
    let alloc = AllocationId::new("gti-held-release").expect("valid alloc id");
    let action = Action::StartAllocation {
        alloc_id: alloc.clone(),
        workload_id: WorkloadId::new("svc-gti-held-release").expect("valid workload id"),
        node_id: NodeId::new("node-001").expect("valid node id"),
        spec: build_spec(&alloc),
        kind: WorkloadKind::Service,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };

    let task = {
        let fixture = Arc::clone(&fixture);
        tokio::spawn(async move { fixture.dispatch(action).await })
    };
    tokio::time::timeout(Duration::from_secs(10), driver.release_entered.acquire())
        .await
        .expect("dispatch reaches the post-activation async release")
        .expect("release-entered semaphore remains open")
        .forget();
    assert!(!task.is_finished(), "dispatch remains pending inside the held release future");
    assert_eq!(
        steps_for(&journal, &alloc),
        [Step::Provision, Step::InstallSuccessEvent, Step::Activate],
        "provision, protection, the protection-live event, and activation precede the release"
    );
    assert!(!driver.release_completed.load(Ordering::SeqCst));
    assert!(
        driver.on_alloc_running_called.load(Ordering::SeqCst),
        "the running hook precedes the held release"
    );

    task.abort();
    assert!(task.await.expect_err("dispatch task is cancelled").is_cancelled());
    tokio::task::yield_now().await;
    assert!(
        driver.release_cancelled.load(Ordering::SeqCst),
        "cancelling dispatch must drop the same release future"
    );
    assert!(!driver.release_completed.load(Ordering::SeqCst));
    assert!(
        driver.on_alloc_running_called.load(Ordering::SeqCst),
        "the running hook was registered before the release and is not undone by cancellation"
    );

    fixture.worker.stop_alloc(&alloc).await.expect("allocation protection teardown succeeds");
    fixture.worker.shutdown_owner().await.expect("the shared owner shuts down");
}

/// Drive one `StartAllocation` whose activation the owner refuses with a typed
/// post-set-up mismatch, over the seam fixture.
async fn drive_refused_activation(
    alloc_name: &str,
) -> (SeamFixture, Journal, tracing::subscriber::DefaultGuard, AllocationId) {
    let (fixture, journal, trace_guard, _driver) =
        journaled_fixture(Arc::new(SimSharedGuestNetworkOwner::default()), true).await;
    fixture.worker.start_shared_owner().await.expect("the worker's shared owner is healthy");
    fixture.open_exec();
    let alloc = AllocationId::new(alloc_name).expect("valid alloc id");
    let action = Action::StartAllocation {
        alloc_id: alloc.clone(),
        workload_id: WorkloadId::new(&format!("svc-{alloc_name}")).expect("workload id"),
        node_id: NodeId::new("node-001").expect("node id"),
        spec: build_spec(&alloc),
        kind: WorkloadKind::Service,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    fixture.dispatch(action).await.expect("the activation refusal is durably projected as Failed");
    (fixture, journal, trace_guard, alloc)
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-52 — The action shim raises the TAP after the protection-live event and before the command
/// CONTRACT_SHAPE: bounded-change.
///
/// The RETAINED activation-refusal projection (active at `3cc00933`): the
/// owner sees provision, then the refused activation, then the structural
/// teardown; the driver starts and stops the allocation once each; EXEC is
/// never released and the running hook never fires; protection is stopped
/// once; and a dominating Failed row names the activation stage. The lease
/// events and the EXEC-gate claim are the sibling body pending 12-01.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn tap_activation_failure_stops_vmm_cleans_mtls_and_network_and_dominates_running() {
    let (fixture, journal, _trace_guard, alloc) =
        drive_refused_activation("gti-activation-refused").await;

    let steps = steps_for(&journal, &alloc);
    let owner_steps: Vec<Step> = steps
        .iter()
        .copied()
        .filter(|step| matches!(step, Step::Provision | Step::Activate | Step::Teardown))
        .collect();
    assert_eq!(
        owner_steps,
        [Step::Provision, Step::Activate, Step::Teardown],
        "activation refusal cleanup is provision -> activate -> structural teardown"
    );
    for once in [Step::DriverStart, Step::DriverStop] {
        assert_eq!(
            steps.iter().filter(|step| **step == once).count(),
            1,
            "the driver sees exactly one {once:?}; journal {steps:?}"
        );
    }
    assert!(!steps.contains(&Step::ReleaseForExitEmission), "EXEC is never released: {steps:?}");
    assert!(!steps.contains(&Step::OnAllocRunning), "the running hook never fires: {steps:?}");
    // The three orderings the body asserted at `3cc00933` from inside the
    // owner double: the protection-live event precedes activation, and both
    // the VMM stop and the protection stop precede the structural teardown.
    let at = |step: Step| {
        position(&steps, step).unwrap_or_else(|| panic!("the journal holds {step:?}: {steps:?}"))
    };
    assert!(
        at(Step::InstallSuccessEvent) < at(Step::Activate),
        "the protection-live event precedes activation: {steps:?}"
    );
    assert!(
        at(Step::DriverStop) < at(Step::Teardown),
        "the VMM is stopped before the structural teardown: {steps:?}"
    );
    assert!(
        at(Step::ElementRelease) < at(Step::Teardown),
        "protection is stopped before the structural teardown: {steps:?}"
    );
    assert_eq!(fixture.worker.stop_alloc_calls_for_test(), 1, "one protection stop");
    let row = fixture
        .obs
        .alloc_status_row(&alloc)
        .await
        .expect("activation-failure row read succeeds")
        .expect("activation-failure row is retained");
    assert_eq!(row.state, AllocState::Failed, "the Failed row dominates Running");
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadNetnsProvisionFailed { ref stage, .. })
                if stage == "guest_network_activate"
        ),
        "the Failed row names the activation stage; got {:?}",
        row.reason
    );
    fixture.worker.shutdown_owner().await.expect("the shared owner shuts down");
}

/// Outcome anchor: OUT-ND295-SHARED-SWITCH.
/// S-ND295-52 — The action shim raises the TAP after the protection-live event and before the command
/// CONTRACT_SHAPE: bounded-change.
///
/// A genuine activation failure takes the full failure projection with its
/// lease events: the lease retired, `driver.stop`, protection stopped, the
/// teardown, and the lease released last, then a dominating Failed row
/// carrying the typed refusal the owner port returned.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn tap_activation_failure_retires_the_lease_and_releases_it_last() {
    let (fixture, journal, _trace_guard, alloc) =
        drive_refused_activation("gti-activation-refused-lease").await;

    assert_activation_failure_projection("typed activation error", &fixture, &journal, &alloc)
        .await;
    let refusals = fixture.owner.refusals();
    let [refusal] = refusals.as_slice() else {
        panic!("exactly one activation refusal reached the port: {refusals:?}");
    };
    assert_projection_carries_the_refusal("typed activation error", &fixture, &alloc, refusal)
        .await;
    fixture.worker.shutdown_owner().await.expect("the shared owner shuts down");
}

/// The Failed row is `WorkloadNetnsProvisionFailed { stage, detail }` naming
/// the activation stage, after exactly the refusal the owner port returned.
/// The `detail` wording is not pinned (FD § "[REF] Driven port — TAP activation
/// gate (D-295-R5) — ACCEPTED 2026-09-24" (the activation failure projection:
/// "the existing `WorkloadNetnsProvisionFailed { stage:
/// \"guest_network_activate\", detail }`")), so nothing about it is asserted
/// (DISTILL review DR-18).
async fn assert_projection_carries_the_refusal(
    scenario: &str,
    fixture: &SeamFixture,
    alloc: &AllocationId,
    refusal: &ActivationRefusal,
) {
    let row = fixture
        .obs
        .alloc_status_row(alloc)
        .await
        .expect("row read succeeds")
        .expect("the Failed row is retained");
    assert_eq!(&refusal.alloc, alloc, "{scenario}: the refusal the port returned names {alloc}");
    match &row.reason {
        Some(TransitionReason::WorkloadNetnsProvisionFailed { stage, .. }) => {
            assert_eq!(stage, "guest_network_activate", "{scenario}: the activation stage");
        }
        other => panic!(
            "{scenario}: the Failed row is WorkloadNetnsProvisionFailed \
             {{ stage: \"guest_network_activate\", .. }}; got {other:?}"
        ),
    }
}

// ---------------------------------------------------------------------------
// Fresh-successor restart abort cleanup. The network adapter asserts exact-old
// mTLS-before-network ordering at its driven port boundary; successor failure
// cuts retain their existing fail-closed cleanup behavior.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestartAbortScenario {
    Provision,
    Identity,
    DriverStart,
    DriverStop,
}

struct RestartAbortDriver {
    scenario: RestartAbortScenario,
    /// The scenario's fault applies only once armed, so the predecessor's own
    /// start (which leases its guest address and registers its driver handle
    /// through the seam) completes cleanly first.
    armed: std::sync::atomic::AtomicBool,
    starts: parking_lot::Mutex<Vec<AllocationId>>,
    stops: parking_lot::Mutex<Vec<AllocationId>>,
}

#[async_trait::async_trait]
impl Driver for RestartAbortDriver {
    async fn await_end_observed(&self, _handle: &AllocationHandle) -> EndObservation {
        std::future::pending::<EndObservation>().await
    }

    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        _supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        self.starts.lock().push(spec.alloc.clone());
        if self.armed.load(std::sync::atomic::Ordering::SeqCst)
            && self.scenario == RestartAbortScenario::DriverStart
        {
            return Err(DriverError::StartRejected {
                failure: DriverStartFailure {
                    class: DriverStartClass::Unclassified { driver: DriverType::Vm },
                    detail: "injected restart driver-start rejection".to_owned(),
                },
            });
        }
        Ok(AllocationHandle { alloc: spec.alloc.clone(), pid: Some(4242) })
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        self.stops.lock().push(handle.alloc.clone());
        if self.armed.load(std::sync::atomic::Ordering::SeqCst)
            && self.scenario == RestartAbortScenario::DriverStop
        {
            return Err(DriverError::Io(std::io::Error::other(
                "injected prior-driver stop failure",
            )));
        }
        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        Err(DriverError::NotFound { alloc: handle.alloc.clone() })
    }

    async fn resize(
        &self,
        _handle: &AllocationHandle,
        _resources: Resources,
    ) -> Result<(), DriverError> {
        Ok(())
    }
}

struct RestartAbortOutcome {
    result: Result<(), ShimError>,
    row: Option<AllocStatusRow>,
    predecessor_row: AllocStatusRow,
    predecessor_after: Option<AllocStatusRow>,
    predecessor: AllocationId,
    successor: AllocationId,
    starts: Vec<AllocationId>,
    stops: Vec<AllocationId>,
    /// Owner `provision` calls naming the successor.
    provisions: usize,
    /// Owner `teardown` calls, any allocation.
    teardowns: usize,
    /// The predecessor's interception was stop-converged when the owner
    /// tore the predecessor's attachment down.
    teardown_observed_intercept_stopped: bool,
    prior_intercept: PriorInterceptState,
    stop_alloc_calls: u64,
    predecessor_lease_released: bool,
    successor_lease_released: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriorInterceptState {
    Live,
    StopConverged,
}

#[allow(
    clippy::too_many_lines,
    reason = "the shared four-partition fixture records both fresh-successor and exact-old outcomes"
)]
async fn drive_restart_abort(scenario: RestartAbortScenario) -> RestartAbortOutcome {
    let journal: Journal = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let _trace_guard = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(JournalLayer(Arc::clone(&journal))),
    );
    let stem = format!("restart-abort-{scenario:?}").to_ascii_lowercase();
    let predecessor = AllocationId::new(&format!("{stem}-0")).expect("valid predecessor alloc id");
    let successor = AllocationId::new(&format!("{stem}-1")).expect("valid successor alloc id");
    let workload = WorkloadId::new("svc-restart-abort").expect("valid workload id");
    let node = NodeId::new("node-001").expect("valid node id");
    let driver = Arc::new(RestartAbortDriver {
        scenario,
        armed: std::sync::atomic::AtomicBool::new(false),
        starts: parking_lot::Mutex::new(Vec::new()),
        stops: parking_lot::Mutex::new(Vec::new()),
    });
    let inner_owner = Arc::new(SimSharedGuestNetworkOwner::default());
    let owner = Arc::new(JournalOwner::new(Arc::clone(&inner_owner), Arc::clone(&journal), false));
    let ca = Arc::new(HookedCa::new());
    let fixture = SeamFixture::new_with_ca(
        Arc::clone(&driver) as Arc<dyn Driver>,
        Arc::new(JournalIntercept {
            inner: SimMtlsIntercept::new(),
            journal: Arc::clone(&journal),
        }),
        Arc::clone(&owner),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        Arc::clone(&ca) as Arc<dyn Ca>,
    )
    .await;
    fixture.open_exec();
    let worker = Arc::clone(&fixture.worker);
    owner.probe_teardown_of(&worker, &predecessor);
    worker.start_shared_owner().await.expect("the predecessor's shared owner is healthy");
    // The predecessor is a started VM allocation: its own StartAllocation
    // through the seam leases its guest address, registers its driver handle
    // and installs its interception, exactly as it held them before restart.
    fixture
        .dispatch(Action::StartAllocation {
            alloc_id: predecessor.clone(),
            workload_id: workload.clone(),
            node_id: node.clone(),
            spec: build_spec(&predecessor),
            kind: WorkloadKind::Service,
            ordinal: overdrive_core::id::AllocationOrdinal::first(),
        })
        .await
        .expect("the predecessor starts");
    assert!(worker.leg_c_addr(&predecessor).is_some(), "fixture owns a prior interception");
    // The restart's own effects are the oracle: drop the predecessor's start.
    journal.lock().clear();
    driver.starts.lock().clear();
    driver.stops.lock().clear();
    driver.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    seed_restart_predecessor(fixture.obs.as_ref(), &predecessor, &workload, &node).await;
    let predecessor_row = fixture
        .obs
        .alloc_status_row(&predecessor)
        .await
        .expect("predecessor row read")
        .expect("eligible terminal predecessor row");
    if scenario == RestartAbortScenario::Identity {
        // The successor's `Pending` row is written first; the failure is queued when the
        // CA mints the successor's leaf, ahead of the `issued_certificates` audit write.
        let obs = Arc::clone(&fixture.obs);
        *ca.fail_store_on_issue.lock() = Some(StoreWriteFailure {
            store: obs,
            error: ObservationStoreError::Io(std::io::Error::other("injected SVID audit failure")),
        });
    }
    if scenario == RestartAbortScenario::Provision {
        inner_owner.script_provision_failure(true);
    }
    let result = fixture
        .dispatch(Action::RestartAllocation {
            alloc_id: predecessor.clone(),
            spec: build_spec(&successor),
            kind: WorkloadKind::Service,
            ordinal: overdrive_core::id::AllocationOrdinal::first(),
        })
        .await;

    let prior_intercept = match (
        worker.leg_c_addr(&predecessor).is_some(),
        worker.alloc_stop_converged_for_test(&predecessor),
    ) {
        (true, false) => PriorInterceptState::Live,
        (false, true) => PriorInterceptState::StopConverged,
        state => panic!("restart abort left an invalid prior-intercept state: {state:?}"),
    };
    let successor_steps = steps_for(&journal, &successor);
    let predecessor_steps = steps_for(&journal, &predecessor);
    let outcome = RestartAbortOutcome {
        result,
        row: fixture.obs.alloc_status_row(&successor).await.expect("successor row read succeeds"),
        predecessor_after: fixture
            .obs
            .alloc_status_row(&predecessor)
            .await
            .expect("predecessor row re-read succeeds"),
        predecessor_row,
        predecessor: predecessor.clone(),
        successor: successor.clone(),
        starts: driver.starts.lock().clone(),
        stops: driver.stops.lock().clone(),
        provisions: successor_steps.iter().filter(|step| **step == Step::Provision).count(),
        teardowns: journal.lock().iter().filter(|entry| entry.step == Step::Teardown).count(),
        teardown_observed_intercept_stopped: owner.teardown_observed_stopped(),
        prior_intercept,
        stop_alloc_calls: worker.stop_alloc_calls_for_test(),
        predecessor_lease_released: predecessor_steps.contains(&Step::LeaseReleased),
        successor_lease_released: successor_steps.contains(&Step::LeaseReleased),
    };
    worker.stop_alloc(&successor).await.expect("successor fixture cleanup converges");
    worker.stop_alloc(&predecessor).await.expect("predecessor fixture cleanup converges");
    worker.shutdown_owner().await.expect("the fixture's shared owner shuts down");
    outcome
}

fn assert_restart_abort_identities(outcome: &RestartAbortOutcome) {
    assert_eq!(outcome.predecessor_after.as_ref(), Some(&outcome.predecessor_row));
    assert_ne!(outcome.predecessor, outcome.successor);
}

/// Provision failure unwinds the fresh successor structural owner before
/// exact-old predecessor cleanup, releasing both leases.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn restart_provision_failure_tears_down_old_and_replacement_networks_and_releases_the_slot() {
    let outcome = drive_restart_abort(RestartAbortScenario::Provision).await;
    assert_restart_abort_identities(&outcome);
    assert!(outcome.result.is_ok());
    assert!(outcome.starts.is_empty());
    assert_eq!(outcome.stops, vec![outcome.predecessor.clone()]);
    assert_eq!(outcome.provisions, 1);
    assert_eq!(
        outcome.teardowns, 2,
        "failed successor provision unwind and exact-old teardown each run once"
    );
    assert!(outcome.teardown_observed_intercept_stopped);
    assert_eq!(outcome.prior_intercept, PriorInterceptState::StopConverged);
    assert_eq!(outcome.stop_alloc_calls, 1);
    assert!(outcome.predecessor_lease_released);
    assert!(outcome.successor_lease_released);
    assert!(matches!(
        outcome.row.and_then(|row| row.reason),
        Some(TransitionReason::WorkloadNetnsProvisionFailed { .. })
    ));
}

/// Identity issuance failure is recorded as a `Failed` successor row and the
/// dispatch returns `Ok` (the row's reason and address are pinned by the
/// pre-launch outcome acceptance tests); the fresh successor is
/// unwound, then the exact-old predecessor cleanup stops the prior intercept
/// before the network release.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn restart_identity_failure_stops_prior_intercept_before_network_release() {
    let outcome = drive_restart_abort(RestartAbortScenario::Identity).await;
    assert_restart_abort_identities(&outcome);
    assert!(
        outcome.result.is_ok(),
        "the identity failure is recorded as a row, so the dispatch returns Ok: {:?}",
        outcome.result
    );
    assert!(outcome.starts.is_empty());
    assert_eq!(outcome.stops, vec![outcome.predecessor.clone()]);
    assert_eq!(outcome.provisions, 1);
    assert_eq!(outcome.teardowns, 2);
    assert!(outcome.teardown_observed_intercept_stopped);
    assert_eq!(outcome.prior_intercept, PriorInterceptState::StopConverged);
    assert_eq!(outcome.stop_alloc_calls, 1);
    assert!(outcome.predecessor_lease_released);
    assert!(outcome.successor_lease_released);
    let row = outcome.row.expect("the successor's Failed row is on record");
    assert_eq!(row.state, AllocState::Failed);
}

/// Driver-start rejection records a fresh Failed successor after its unwind,
/// then completes exact-old predecessor cleanup.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn restart_driver_start_failure_stops_prior_intercept_before_network_release() {
    let outcome = drive_restart_abort(RestartAbortScenario::DriverStart).await;
    assert_restart_abort_identities(&outcome);
    assert!(outcome.result.is_ok(), "the rejection is durably recorded as Failed");
    assert_eq!(outcome.starts, vec![outcome.successor.clone()]);
    assert_eq!(outcome.stops, vec![outcome.predecessor.clone()]);
    assert_eq!(outcome.provisions, 1);
    assert_eq!(outcome.teardowns, 2);
    assert!(outcome.teardown_observed_intercept_stopped);
    assert_eq!(outcome.prior_intercept, PriorInterceptState::StopConverged);
    assert_eq!(outcome.stop_alloc_calls, 1);
    assert!(outcome.predecessor_lease_released);
    assert!(outcome.successor_lease_released);
    assert!(
        outcome
            .row
            .and_then(|row| row.detail)
            .is_some_and(|detail| detail.contains("injected restart driver-start rejection")),
        "the durable failure preserves the primary driver-start rejection",
    );
}

/// A predecessor driver-stop failure occurs only after the fresh successor is
/// accepted Running, and retains both distinct owners for later convergence.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn restart_driver_stop_failure_retains_mtls_and_network_protection() {
    let outcome = drive_restart_abort(RestartAbortScenario::DriverStop).await;
    assert_restart_abort_identities(&outcome);
    assert!(matches!(outcome.result, Err(ShimError::Driver(_))));
    assert_eq!(outcome.starts, vec![outcome.successor.clone()]);
    assert_eq!(outcome.stops, vec![outcome.predecessor.clone()]);
    assert_eq!(outcome.provisions, 1);
    assert_eq!(outcome.teardowns, 0);
    assert_eq!(outcome.prior_intercept, PriorInterceptState::Live);
    assert_eq!(outcome.stop_alloc_calls, 0);
    assert!(!outcome.predecessor_lease_released);
    assert!(!outcome.successor_lease_released);
    let successor_row = outcome.row.expect("accepted successor Running row survives old failure");
    assert_eq!(successor_row.alloc_id, outcome.successor);
    assert_eq!(successor_row.state, AllocState::Running);
    assert_eq!(successor_row.restart_count, 0);
    assert!(successor_row.last_terminated.is_none());
}
