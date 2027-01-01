// conformance-lint: pending-owner-api ObservationStore::retired_svid_issue_failures, WriteBasis and Action::RetireAllocations (feature-delta sections 3.1 to 3.3) with restart-history's IncarnationId; the DELIVER step that adds `retire_allocations` and the planner action removes this gate and the marker, and the first step that wires the planner marks any run still diverging `#[should_panic(expected = "<semantic RED from a real run>")]`
#![cfg(any())]
//! Quint conformance driver for `specs/quint/terminal-alloc-retirement` (feature
//! `terminal-alloc-retirement`, GH #320; feature-delta sections 8 and 13).
//!
//! Spec: `tar_conf_main` of `terminal_alloc.qnt`, `REC = true`, `NI = 3`, `MAXORD = 3`. The driver
//! drives the PRODUCTION owner: `ReconcilerRuntime` ticks over the real `workload-lifecycle` and
//! `service-lifecycle` reconcilers, the production exit observer, the real action shim, the
//! production `GuestAddressPool`, the handlers for restart, delete and submit; faults and scripts
//! enter only at driven ports (`SimDriver`, `SimCa`, `SimVmHostState`, `SimObservationStore`).
//!
//! Lane: integration-tests (it spawns the quint CLI through quint-connect).
//!
//! # Action to driving port (README "Conformance")
//!
//! | spec action | production |
//! |---|---|
//! | `EvaluateWL`, `EvaluateSL(fire)` | `run_convergence_tick_with_guest_network_provisioner_for_test` for `workload-lifecycle`, `service-lifecycle` on `workload/<id>`; `fire` is a liveness probe row written at the driven port (`write_probe_result` of a failing liveness result) before the tick |
//! | `Boot` | rebuild of the runtime over the same stores plus `vm_reclamation_boot::converge` |
//! | `LaunchOutcome(id, ok)` | scripted start outcome of `SimDriver` on the parked launch |
//! | `WorkloadExit(id)` | `SimDriver::inject_exit_after` delivered to the production exit observer |
//! | `ProbeTick(id)` | `ObservationStore::write_probe_result` |
//! | `ScopeRemoval(id)` | `SimVmHostState::kill_scope` (named arbiter of the fact) |
//! | `SvidIssueFails(id)` | `run_convergence_tick("svid-lifecycle", ..)` with the `Ca` driven port failing issuance; the production issue path records the failure |
//! | `OperatorRestart`, `Delete`, `Redeclare` | `restart_workload`, `delete_workload`, `submit_workload` handlers |
//!
//! `ObserverRead`, `ObserverWrite` and `CrashAfterPersist` are model-only (`not(REC)`): the two runs
//! that need them (`LateObserverWriteDropped`, `CrashAfterPersistOrphanKeyPruned`) run on `tar_main`
//! and are NOT pinned here; the store-level (`Supersede` over an absent row) and the seeded-world
//! tests carry those clauses.
//!
//! # Projection (README, feature-delta section 8; accessor per model variable)
//!
//! `phase` = `handlers::read_head`; `rs`, `ord` = `alloc_status_rows()` filtered to the workload;
//! `probe` = `list_probe_results_for_alloc`; `fails` = `workload_svid_issue_status_row` (`issue_failures`);
//! `tally` = `retired_svid_issue_failures(workload, head incarnation)`; `lease` =
//! `GuestAttachmentView::observe(&ids).leases` on the production pool; `scope` =
//! `SimVmHostState::observe().scopes` (named arbiter, paired with the Tier-3 `vm_host_state_equivalence`
//! case); `wl`, `sl` = `ViewStoreExt::bulk_load` of the persisted Views. Ghosts are not projected.
//! Allocation ids are random in production, so the driver maps the spec's tokens `1..NI` to ids in
//! order of first appearance in `alloc_status_rows()` or in the persisted `workload-lifecycle` View
//! (one id is issued per step at most: the orphan key of a lost dispatch is a token with no row).
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(
    clippy::expect_used,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::large_futures,
    reason = "conformance driver: fixture preconditions panic with their cause; the run table is long"
)]
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    clippy::unnecessary_wraps,
    clippy::unused_self,
    clippy::significant_drop_tightening,
    clippy::type_complexity,
    reason = "driver bookkeeping shared with the sibling conformance drivers"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::HeaderMap;
use itf::Value;
use overdrive_core::aggregate::{DriverInput, LifecyclePhase, ResourcesInput, VmInput};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::ca::{
    Ca, CaError, IntermediateHandle, RootCaHandle, SvidMaterial, SvidRequest, TrustBundle,
};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, ExitKind, LaunchSupersession, Resources,
};
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::{AllocState, ObservationStore};
use overdrive_core::traits::vm_host_state::VmHostState as _;
use overdrive_reconcilers::WorkloadLifecycleView;
use overdrive_reconcilers::service_lifecycle::ServiceLifecycleView;
use overdrive_sim::SimVmHostState;
use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::{SimDriver, StartPark};
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_testing::placement;
use quint_connect::{Config, Driver as QuintDriver, State, Step, quint_run, quint_test, switch};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::AppState;
use crate::action_shim::ShimError;
use crate::action_shim::issue_svid::IssueSvidDispatchError;
use crate::api::{DeleteWorkloadQuery, SubmitWorkloadRequest};
use crate::ca_issuance::CaIssuanceError;
use crate::guest_network::SharedGuestNetworkOwner as _;
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::handlers::{delete_workload, read_head, restart_workload, submit_workload};
use crate::reconciler_runtime::{
    ConvergenceError, ReconcilerRuntime,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use crate::shared_network_test_ports::{
    TestSharedOwner, guest_pool, mtls_worker, shared_guest_network_owner,
};
use crate::view_store::redb::RedbViewStore;
use crate::view_store::{ViewStore, ViewStoreExt as _};
use crate::vm_reclamation_boot::converge;

placement!(host_pure);

const MAIN: &str = "tar_conf_main";
const MODULE: &str = "terminal_alloc";
const WORKLOAD: &str = "tar-w";
const NODE: &str = "local";
const PAST_BACKOFF: Duration = Duration::from_secs(3_600);
const SETTLE_BOUND: Duration = Duration::from_secs(10);
const NI: usize = 3;

#[derive(Debug, thiserror::Error)]
enum TarError {
    #[error("terminal-alloc-retirement divergence at step {step} {action}: {why}")]
    Step { step: u64, action: &'static str, why: String },
    #[error("terminal-alloc-retirement state divergence: {why} (step {step})")]
    Divergence { step: u64, why: String },
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
}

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

fn wl_name() -> ReconcilerName {
    ReconcilerName::new("workload-lifecycle").expect("a valid reconciler name")
}

fn sl_name() -> ReconcilerName {
    ReconcilerName::new("service-lifecycle").expect("a valid reconciler name")
}

fn svid_name() -> ReconcilerName {
    ReconcilerName::new("svid-lifecycle").expect("a valid reconciler name")
}

fn node_id() -> NodeId {
    NodeId::new(NODE).expect("a valid node id")
}

/// The text of the failure the `Ca` port is scripted to return.
const CA_FAILURE_TEXT: &str = "injected signing failure";

/// A CA whose leaf signing fails while `fail` is set (the `SvidIssueFails` stimulus at the `Ca` port).
struct ToggleCa {
    delegate: SimCa,
    fail: Arc<AtomicBool>,
}

impl Ca for ToggleCa {
    fn root(&self) -> Result<RootCaHandle, CaError> {
        self.delegate.root()
    }

    fn issue_intermediate(&self, node: &NodeId) -> Result<IntermediateHandle, CaError> {
        self.delegate.issue_intermediate(node)
    }

    fn issue_svid(&self, req: &SvidRequest) -> Result<SvidMaterial, CaError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(CaError::signing_failed(CA_FAILURE_TEXT));
        }
        self.delegate.issue_svid(req)
    }

    fn trust_bundle(&self) -> Result<TrustBundle, CaError> {
        self.delegate.trust_bundle()
    }
}

/// What outlives a `serve` process: stores, Views, clock, entropy, the node's OS (the scope arbiter).
struct Node {
    tmp: TempDir,
    clock: Arc<SimClock>,
    obs: Arc<SimObservationStore>,
    ca_fail: Arc<AtomicBool>,
    ca: Arc<ToggleCa>,
    view_store: Arc<RedbViewStore>,
    entropy: Arc<SimEntropy>,
    host: SimVmHostState,
}

impl Node {
    fn new() -> Self {
        let tmp = TempDir::new().expect("tmpdir");
        let view_store = Arc::new(RedbViewStore::open(tmp.path()).expect("open the view store"));
        let ca_fail = Arc::new(AtomicBool::new(false));
        Self {
            tmp,
            clock: Arc::new(SimClock::new()),
            obs: Arc::new(SimObservationStore::single_peer(node_id())),
            ca: Arc::new(ToggleCa {
                delegate: SimCa::new(Arc::new(SimEntropy::new(0x2d1))),
                fail: Arc::clone(&ca_fail),
            }),
            ca_fail,
            view_store,
            entropy: Arc::new(SimEntropy::new(0x7a1d)),
            host: SimVmHostState::new(),
        }
    }
}

/// `Driver` over `SimDriver` that gives a started VMM its host surfaces (a cgroup scope, a run
/// directory, a rootfs clone) and leaves them standing when the VMM ends: only `ScopeRemoval`
/// (vm-reclamation, the environment) removes them (assumption A5: the lease is released only after).
struct ScopedDriver {
    inner: Arc<SimDriver>,
    host: SimVmHostState,
}

#[async_trait]
impl Driver for ScopedDriver {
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
        let handle = self.inner.start(spec, supersession).await?;
        self.host.set_scope(spec.alloc.clone(), BTreeSet::from([4242]));
        self.host.set_run_dir(spec.alloc.clone());
        self.host.set_clone(
            spec.alloc.clone(),
            std::path::PathBuf::from(format!("/clone/{}.img", spec.alloc)),
        );
        Ok(handle)
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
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

    fn take_exit_receiver(
        &self,
    ) -> Option<tokio::sync::mpsc::Receiver<overdrive_core::traits::driver::ExitEvent>> {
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

/// One `serve` process: its runtime (its tasks die with it) and its composition.
struct Serve {
    rt: Option<Runtime>,
    state: AppState,
    owner: Arc<TestSharedOwner>,
    sim: Arc<SimDriver>,
    tick_n: u64,
    _wiring: GuestNetworkExecWiring,
    _exit_observer: JoinHandle<()>,
}

/// The composition of `quint_random_allocation_identity::boot_serve`, with all three reconcilers
/// the model's actions evaluate registered, the `ToggleCa` at the `Ca` port, the `ScopedDriver`
/// at the `Driver` port, and the production exit observer.
fn boot_serve(node: &Node) -> Serve {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let root = node.tmp.path().to_path_buf();
    let clock = Arc::clone(&node.clock);
    let (state, owner, sim, wiring) = rt.block_on(async {
        let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let owner = shared_guest_network_owner();
        owner.converge_shared().await.expect("the test owner converges");
        assert!(wiring.supervisor().open_after_boot(), "the composition's EXEC gate opens");
        let worker = mtls_worker();
        worker.start_shared_owner().await.expect("the test mTLS owner starts");
        let mut runtime = ReconcilerRuntime::new(
            &root,
            Arc::clone(&node.view_store) as Arc<dyn ViewStore>,
            Arc::clone(&node.entropy) as Arc<dyn Entropy>,
        )
        .expect("the reconciler runtime over the node's view store");
        runtime.register(crate::workload_lifecycle()).await.expect("register workload-lifecycle");
        runtime.register(crate::service_lifecycle()).await.expect("register service-lifecycle");
        runtime.register(crate::svid_lifecycle()).await.expect("register svid-lifecycle");
        let store_path = root.join("intent.redb");
        let store = Arc::new(
            overdrive_store_local::LocalIntentStore::open(&store_path).expect("intent store"),
        );
        let intent_store =
            Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>;
        let allocator = Arc::new(tokio::sync::Mutex::new(
            overdrive_dataplane::allocators::PersistentServiceVipAllocator::bulk_load(
                overdrive_dataplane::allocators::VipRange::default(),
                Arc::clone(&intent_store),
            )
            .await
            .expect("the allocator's bulk_load"),
        ));
        let listener_facts = Arc::new(tokio::sync::Mutex::new(
            crate::listener_facts::ListenerFactStore::rebuild_from_intent(
                &intent_store,
                &store_path,
                &allocator,
            )
            .await
            .expect("the listener-fact rebuild"),
        ));
        let sim =
            Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock) as Arc<dyn Clock>));
        let driver = Arc::new(ScopedDriver { inner: Arc::clone(&sim), host: node.host.clone() });
        let mut state = AppState::new(
            store,
            store_path,
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::new(runtime),
            driver as Arc<dyn Driver>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::new(SimDataplane::new()),
            Arc::clone(&node.ca) as Arc<dyn Ca>,
            Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
            node_id(),
            allocator,
            listener_facts,
            std::net::Ipv4Addr::LOCALHOST,
            worker,
            Arc::clone(&owner) as Arc<dyn crate::guest_network::SharedGuestNetworkOwner>,
            wiring.gate(),
            guest_pool(),
            false,
        );
        // `AppState::new` composes a `NoopVmHostState` that observes no scope. The scope the
        // production lease release reads (`teardown_guest_network` over `state.vm_host_state`) must
        // be the very instance `ScopedDriver` stands scopes on and `ScopeRemoval` removes them
        // from, or the lease would be released without the scope the model says is present.
        state.vm_host_state = Arc::new(node.host.clone());
        crate::dns_responder::boot_rebuild::rebuild_frontend_addrs_from_intent(
            &state.store,
            &state.intent_redb_path,
            &state.frontend_addr_allocator,
        )
        .await
        .expect("the frontend-address rebuild");
        (state, owner, sim, wiring)
    });
    let exit_observer = {
        let _entered = rt.enter();
        crate::worker::exit_observer::spawn(
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::clone(&state.drivers.get(DriverType::Vm).cloned().expect("a VM driver entry")),
            Arc::clone(&state.lifecycle_events),
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
    };
    Serve {
        rt: Some(rt),
        state,
        owner,
        sim,
        tick_n: 0,
        _wiring: wiring,
        _exit_observer: exit_observer,
    }
}

/// Compared state: the projected model variables.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TarState {
    phase: String,
    rs: BTreeMap<i64, String>,
    ord: BTreeMap<i64, i64>,
    lease: BTreeMap<i64, bool>,
    scope: BTreeMap<i64, bool>,
    probe: BTreeMap<i64, bool>,
    wl: BTreeSet<i64>,
    sl: BTreeMap<i64, i64>,
    fails: BTreeMap<i64, i64>,
    tally: i64,
}

impl TarState {
    fn from_value(state: &Value) -> Result<Self, ItfError> {
        let vars = Qualified::of(state, MAIN, MODULE)?;
        Ok(Self {
            phase: quint_itf::string(vars.var("phase")?)?,
            rs: quint_itf::int_map(vars.var("rs")?, quint_itf::string)?,
            ord: quint_itf::int_map(vars.var("ord")?, quint_itf::int)?,
            lease: quint_itf::int_map(vars.var("lease")?, quint_itf::boolean)?,
            scope: quint_itf::int_map(vars.var("scope")?, quint_itf::boolean)?,
            probe: quint_itf::int_map(vars.var("probe")?, quint_itf::boolean)?,
            wl: quint_itf::int_set(vars.var("wl")?)?,
            sl: quint_itf::int_map(vars.var("sl")?, quint_itf::int)?,
            fails: quint_itf::int_map(vars.var("fails")?, quint_itf::int)?,
            tally: quint_itf::int(vars.var("tally")?)?,
        })
    }

    /// The first variable on which spec and production differ.
    fn divergence(&self, production: &Self) -> Option<String> {
        macro_rules! cmp {
            ($($field:ident),+) => {
                $(if self.$field != production.$field {
                    return Some(format!(
                        "{}: spec {:?}, production {:?}", stringify!($field), self.$field, production.$field
                    ));
                })+
            };
        }
        cmp!(phase, rs, ord, lease, scope, probe, wl, sl, fails, tally);
        None
    }
}

thread_local! {
    static SPEC_OF_STEP: std::cell::RefCell<Option<TarState>> = const { std::cell::RefCell::new(None) };
}

/// The driver's core: owns the node, the serve process, the token map and every handler body.
struct TarCore {
    node: Node,
    serve: Option<Serve>,
    reader: Runtime,
    /// Token `n` (1-based) is `ids[n - 1]`: ids in order of first appearance.
    ids: Vec<AllocationId>,
    /// The launch an issuing `EvaluateWL` left parked on its lane, by the token it issued.
    parks: BTreeMap<i64, StartPark>,
    down: bool,
    step_no: u64,
}

impl TarCore {
    fn new() -> Self {
        Self {
            node: Node::new(),
            serve: None,
            reader: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime"),
            ids: Vec::new(),
            parks: BTreeMap::new(),
            down: false,
            step_no: 0,
        }
    }

    fn at<T>(
        &mut self,
        action: &'static str,
        body: impl FnOnce(&mut Self) -> Result<T, Why>,
    ) -> Result<T, TarError> {
        self.step_no += 1;
        let step = self.step_no;
        let out = body(self).map_err(|Why(why)| TarError::Step { step, action, why })?;
        self.discover().map_err(|Why(why)| TarError::Step { step, action, why })?;
        Ok(out)
    }

    fn serve(&self) -> Result<&Serve, Why> {
        self.serve.as_ref().ok_or_else(|| why("no serve process: `init` has not run"))
    }

    fn token(&self, id: i64) -> Result<&AllocationId, Why> {
        usize::try_from(id - 1)
            .ok()
            .and_then(|index| self.ids.get(index))
            .ok_or_else(|| why(format!("the spec names token {id}, which no id has taken yet")))
    }

    /// Takes the next token for every id that appeared in this step (rows, or the persisted
    /// `workload-lifecycle` View: an orphan key is a token with no row).
    fn discover(&mut self) -> Result<(), Why> {
        let mut seen: BTreeSet<AllocationId> =
            self.rows()?.into_iter().map(|row| row.alloc_id).collect();
        seen.extend(self.wl_keys()?);
        let fresh: Vec<AllocationId> =
            seen.into_iter().filter(|id| !self.ids.contains(id)).collect();
        if fresh.len() > 1 {
            return Err(why(format!("one step issued {} ids: {fresh:?}", fresh.len())));
        }
        self.ids.extend(fresh);
        Ok(())
    }

    // ----- pinned accessors ----------------------------------------------------------
    fn rows(&self) -> Result<Vec<overdrive_core::traits::observation_store::AllocStatusRow>, Why> {
        let serve = self.serve()?;
        let rows = self.reader.block_on(serve.state.obs.alloc_status_rows())?;
        let workload = workload_id();
        Ok(rows.into_iter().filter(|row| row.workload_id == workload).collect())
    }

    fn wl_keys(&self) -> Result<BTreeSet<AllocationId>, Why> {
        let views = self.reader.block_on(
            self.node.view_store.bulk_load::<WorkloadLifecycleView>("workload-lifecycle"),
        )?;
        Ok(views
            .get(&target())
            .map(|v| v.restart_counts.keys().cloned().collect())
            .unwrap_or_default())
    }

    fn sl_markers(&self) -> Result<BTreeMap<AllocationId, i64>, Why> {
        let views = self.reader.block_on(
            self.node.view_store.bulk_load::<ServiceLifecycleView>("service-lifecycle"),
        )?;
        let view = views.get(&target()).cloned().unwrap_or_default();
        let mut out = BTreeMap::new();
        for id in view.observed.iter().chain(view.terminal_announced.iter()) {
            out.entry(id.clone()).or_insert(1);
        }
        for (key, _) in
            view.startup_last_acted_run.iter().chain(view.liveness_last_acted_run.iter())
        {
            out.insert(key.0.clone(), 2);
        }
        Ok(out)
    }

    fn observe(&self) -> Result<TarState, Why> {
        let serve = self.serve()?;
        let head = self
            .reader
            .block_on(read_head(&serve.state, &workload_id()))?
            .ok_or_else(|| why("the workload has no head"))?
            .head;
        let phase = match head.phase {
            LifecyclePhase::Declared => "Declared",
            LifecyclePhase::Deleting => "Deleting",
            LifecyclePhase::Deleted { .. } => "Deleted",
        };
        let rows = self.rows()?;
        let wl = self.wl_keys()?;
        let sl = self.sl_markers()?;
        let (mut rs, mut ord, mut lease, mut scope, mut probe, mut fails, mut wls, mut sls) = (
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeSet::new(),
            BTreeMap::new(),
        );
        let leases = serve.state.guest_pool.observe(&self.ids).leases;
        for (index, id) in self.ids.iter().enumerate() {
            let token = i64::try_from(index + 1).map_err(|_| why("token out of range"))?;
            let row = rows.iter().find(|row| &row.alloc_id == id);
            rs.insert(
                token,
                row.map_or("None", |row| match row.state {
                    AllocState::Pending => "Pending",
                    AllocState::Running | AllocState::Draining => "Running",
                    AllocState::Terminated => {
                        if overdrive_core::transition_reason::is_launch_abandoned(row) {
                            "Abandoned"
                        } else {
                            "Exited"
                        }
                    }
                    AllocState::Failed => "Failed",
                })
                .to_owned(),
            );
            ord.insert(
                token,
                row.map_or(0, |row| row.ordinal.to_string().parse::<i64>().unwrap_or(0)),
            );
            lease.insert(token, leases.contains_key(id));
            // conformance-lint: sim-arbiter-ok SimVmHostState is the authentic arbiter of the cgroup-scope fact (the owner holds none); paired with the Tier-3 vm_host_state_equivalence case
            scope.insert(token, self.node.host.has_scope(id));
            probe.insert(
                token,
                !self.reader.block_on(serve.state.obs.list_probe_results_for_alloc(id))?.is_empty(),
            );
            fails.insert(
                token,
                self.reader
                    .block_on(serve.state.obs.workload_svid_issue_status_row(id))?
                    .map_or(0, |row| i64::try_from(row.issue_failures).unwrap_or(i64::MAX)),
            );
            if wl.contains(id) {
                wls.insert(token);
            }
            sls.insert(token, sl.get(id).copied().unwrap_or(0));
        }
        let tally = i64::try_from(self.reader.block_on(
            serve.state.obs.retired_svid_issue_failures(&workload_id(), head.incarnation),
        )?)
        .map_err(|_| why("tally out of range"))?;
        // Tokens the spec has not issued yet are present in the spec's maps with the empty value.
        for token in 1..=i64::try_from(NI).map_err(|_| why("NI"))? {
            rs.entry(token).or_insert_with(|| "None".to_owned());
            ord.entry(token).or_insert(0);
            lease.entry(token).or_insert(false);
            scope.entry(token).or_insert(false);
            probe.entry(token).or_insert(false);
            fails.entry(token).or_insert(0);
            sls.entry(token).or_insert(0);
        }
        Ok(TarState {
            phase: phase.to_owned(),
            rs,
            ord,
            lease,
            scope,
            probe,
            wl: wls,
            sl: sls,
            fails,
            tally,
        })
    }

    // ----- actions: each reaches a driving port of the production owner ---------------
    fn init(&mut self) -> Result<(), Why> {
        self.node = Node::new();
        self.ids.clear();
        self.parks.clear();
        self.serve = Some(boot_serve(&self.node));
        self.down = false;
        let serve = self.serve()?;
        self.reader
            .block_on(converge(&serve.state))
            .map_err(|e| why(format!("boot reclamation: {e}")))?;
        self.declare()
    }

    fn declare(&mut self) -> Result<(), Why> {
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
        let response = self.reader.block_on(submit_workload(
            AxumState(serve.state.clone()),
            HeaderMap::new(),
            Json(SubmitWorkloadRequest { spec }),
        ))?;
        if !response.status().is_success() {
            return Err(why(format!("submit_workload answered {}", response.status())));
        }
        Ok(())
    }

    /// One tick of `reconciler` on the workload's target, run to completion (`EvaluateWL`, `EvaluateSL`,
    /// `SvidIssueFails`). An evaluation that issues parks its launch (`SimDriver::park_next_start`)
    /// and returns when the dispatch is parked; `LaunchOutcome` releases it.
    /// Whether `error` is the failure the `Ca` driven port was scripted to produce.
    fn ca_failure_scripted(&self, error: &CaError) -> bool {
        self.node.ca_fail.load(Ordering::SeqCst) && error.to_string().contains(CA_FAILURE_TEXT)
    }

    fn tick(&mut self, reconciler: &ReconcilerName) -> Result<(), Why> {
        if self.down {
            return Err(why("the process is down: only `Boot` is enabled"));
        }
        self.node.clock.tick(PAST_BACKOFF);
        let serve = self.serve.as_mut().ok_or_else(|| why("no serve process"))?;
        serve.tick_n += 1;
        let (state, tick_n) = (serve.state.clone(), serve.tick_n);
        let clock = Arc::clone(&self.node.clock);
        let rt = serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?;
        let name = reconciler.clone();
        let outcome = rt.block_on(async move {
            let now = clock.now();
            tokio::time::timeout(
                SETTLE_BOUND,
                Box::pin(run_convergence_tick_with_guest_network_provisioner_for_test(
                    &state,
                    &name,
                    &target(),
                    now,
                    tick_n,
                    now + Duration::from_secs(1),
                    crate::shared_network_test_ports::shared_guest_network_owner().as_ref(),
                )),
            )
            .await
        });
        match outcome {
            Ok(Ok(())) => Ok(()),
            Ok(Err(ConvergenceError::Shim(ShimError::IssueSvid(
                IssueSvidDispatchError::Issuance { source: CaIssuanceError::Ca { source } },
            )))) if reconciler == &svid_name() && self.ca_failure_scripted(&source) => {
                // Only the scripted CA signing failure is the tick's expected shim error; the
                // production issue path has already recorded it. Any other shim error is a
                // divergence and falls through to the arm below.
                Ok(())
            }
            Ok(Err(error)) => Err(why(format!("the {reconciler} tick returned `{error}`"))),
            Err(_) => Err(why(format!("the {reconciler} tick did not settle within the bound"))),
        }
    }

    /// `EvaluateWL`: the next start parks on its lane after the `Pending` row is written, so the
    /// tick returns with the launch in flight (a `Pending` row does not block another Evaluate).
    fn evaluate_wl(&mut self) -> Result<(), Why> {
        let before = self.ids.len();
        let park = self.serve()?.sim.park_next_start(false);
        self.tick(&wl_name())?;
        self.discover()?;
        if self.ids.len() > before {
            let token = i64::try_from(self.ids.len()).map_err(|_| why("token out of range"))?;
            let id = self.ids[self.ids.len() - 1].clone();
            // A key with no row is an orphan: only a `Pending` row has a parked launch.
            if self.rows()?.iter().any(|row| row.alloc_id == id && row.state == AllocState::Pending)
            {
                self.parks.insert(token, park);
            }
        }
        Ok(())
    }

    fn evaluate_sl(&mut self, fire: bool) -> Result<(), Why> {
        if fire {
            // A failing liveness result for every Running allocation, written at the driven port;
            // the production reconciler decides what to emit.
            for row in self.rows()?.into_iter().filter(|row| row.state == AllocState::Running) {
                self.write_liveness_failure(&row.alloc_id)?;
            }
        }
        self.tick(&sl_name())
    }

    fn write_liveness_failure(&self, alloc: &AllocationId) -> Result<(), Why> {
        let serve = self.serve()?;
        let prior = self
            .reader
            .block_on(serve.state.obs.list_probe_results_for_alloc(alloc))?
            .into_iter()
            .map(|row| row.run_seq)
            .max();
        let seq = prior.map_or(1, |s| s.get() + 1);
        let row = ProbeResultRow {
            alloc_id: alloc.clone(),
            probe_idx: ProbeIdx::new(0),
            role: ProbeRole::Liveness,
            status: ProbeStatus::Fail {
                last_fail_reason: "the spec's liveness failure".to_owned(),
            },
            last_observed_at_unix_ms: seq * 1_000,
            run_seq: ProbeRunSeq::new(seq).unwrap_or(ProbeRunSeq::FIRST),
            same_status_runs: SameStatusRuns::ONE,
        };
        self.reader.block_on(serve.state.obs.write_probe_result(row))?;
        Ok(())
    }

    fn boot(&mut self) -> Result<(), Why> {
        if let Some(serve) = self.serve.as_mut() {
            drop(serve.rt.take());
        }
        self.serve = Some(boot_serve(&self.node));
        self.down = false;
        let serve = self.serve()?;
        self.reader
            .block_on(converge(&serve.state))
            .map_err(|e| why(format!("boot reclamation: {e}")))
    }

    fn launch_outcome(&mut self, id: i64, ok: bool) -> Result<(), Why> {
        let alloc = self.token(id)?.clone();
        let park = self
            .parks
            .remove(&id)
            .ok_or_else(|| why(format!("token {id} has no launch in flight")))?;
        self.reader.block_on(park.entered());
        if ok {
            park.release();
        } else {
            park.release_rejected("start rejected by the spec's LaunchOutcome");
        }
        self.settle("the launch outcome lands", |core| {
            core.rows().is_ok_and(|rows| {
                rows.iter().any(|row| row.alloc_id == alloc && row.state != AllocState::Pending)
            })
        })
    }

    fn settle(&self, what: &str, mut cond: impl FnMut(&Self) -> bool) -> Result<(), Why> {
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        while !cond(self) {
            if std::time::Instant::now() > deadline {
                return Err(why(format!("did not settle within the bound: {what}")));
            }
            let serve = self.serve()?;
            serve
                .rt
                .as_ref()
                .ok_or_else(|| why("the process crashed"))?
                .block_on(async { tokio::time::sleep(Duration::from_millis(1)).await });
        }
        Ok(())
    }

    fn workload_exit(&mut self, id: i64) -> Result<(), Why> {
        let alloc = self.token(id)?.clone();
        let serve = self.serve()?;
        let _entered = serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?.enter();
        serve.sim.inject_exit_after(
            &alloc,
            Duration::ZERO,
            ExitKind::Crashed { exit_code: Some(1), signal: None },
        );
        Ok(())
    }

    fn probe_tick(&mut self, id: i64) -> Result<(), Why> {
        let alloc = self.token(id)?.clone();
        self.write_probe_pass(&alloc)
    }

    /// The write a probe tick in flight makes when it finishes: a passing result with a fresh run.
    fn write_probe_pass(&self, alloc: &AllocationId) -> Result<(), Why> {
        let serve = self.serve()?;
        let seq = self
            .reader
            .block_on(serve.state.obs.list_probe_results_for_alloc(alloc))?
            .into_iter()
            .map(|row| row.run_seq.get())
            .max()
            .map_or(1, |s| s + 1);
        let row = ProbeResultRow {
            alloc_id: alloc.clone(),
            probe_idx: ProbeIdx::new(0),
            role: ProbeRole::Liveness,
            status: ProbeStatus::Pass,
            last_observed_at_unix_ms: seq * 1_000,
            run_seq: ProbeRunSeq::new(seq).unwrap_or(ProbeRunSeq::FIRST),
            same_status_runs: SameStatusRuns::ONE,
        };
        self.reader.block_on(serve.state.obs.write_probe_result(row))?;
        Ok(())
    }

    fn scope_removal(&mut self, id: i64) -> Result<(), Why> {
        let alloc = self.token(id)?.clone();
        let host = self.node.host.clone();
        self.reader.block_on(async move {
            host.kill_scope(&CgroupPath::for_alloc(&alloc)).await?;
            host.discard_artifacts(&alloc).await
        })?;
        Ok(())
    }

    fn operator_restart(&mut self) -> Result<(), Why> {
        let serve = self.serve()?;
        self.reader.block_on(restart_workload(
            AxumState(serve.state.clone()),
            Path(WORKLOAD.to_owned()),
        ))?;
        Ok(())
    }

    fn delete(&mut self) -> Result<(), Why> {
        let serve = self.serve()?;
        self.reader.block_on(delete_workload(
            AxumState(serve.state.clone()),
            HeaderMap::new(),
            Path(WORKLOAD.to_owned()),
            Query(DeleteWorkloadQuery { volumes: false }),
        ))?;
        Ok(())
    }

    fn svid_issue_fails(&mut self, _id: i64) -> Result<(), Why> {
        self.node.ca_fail.store(true, Ordering::SeqCst);
        let result = self.tick(&svid_name());
        self.node.ca_fail.store(false, Ordering::SeqCst);
        result
    }
}

struct TarDriver {
    core: TarCore,
    run: Option<&'static str>,
}

impl TarDriver {
    fn new() -> Self {
        Self { core: TarCore::new(), run: None }
    }
}

impl QuintDriver for TarDriver {
    type State = TarState;

    fn config() -> Config {
        Config { state: &[], nondet: &[concat!("tar_conf_main::", "terminal_alloc::conf_step")] }
    }

    fn step(&mut self, step: &Step) -> quint_connect::Result {
        let core = &mut self.core;
        switch!(step {
            init => core.at("init", TarCore::init)?,
            EvaluateWL => core.at("EvaluateWL", TarCore::evaluate_wl)?,
            EvaluateSL(fire: bool) => core.at("EvaluateSL", |c| c.evaluate_sl(fire))?,
            Boot => core.at("Boot", TarCore::boot)?,
            LaunchOutcome(id: i64, ok: bool) => core.at("LaunchOutcome", |c| c.launch_outcome(id, ok))?,
            WorkloadExit(id: i64) => core.at("WorkloadExit", |c| c.workload_exit(id))?,
            ProbeTick(id: i64) => core.at("ProbeTick", |c| c.probe_tick(id))?,
            ScopeRemoval(id: i64) => core.at("ScopeRemoval", |c| c.scope_removal(id))?,
            OperatorRestart => core.at("OperatorRestart", TarCore::operator_restart)?,
            SvidIssueFails(id: i64) => core.at("SvidIssueFails", |c| c.svid_issue_fails(id))?,
            Delete => core.at("Delete", TarCore::delete)?,
            Redeclare => core.at("Redeclare", TarCore::declare)?,
            Idle => core.at("Idle", |_| Ok(()))?,
        })
    }
}

impl State<TarDriver> for TarState {
    fn from_spec(value: Value) -> quint_connect::Result<Self> {
        let spec = Self::from_value(&value)?;
        SPEC_OF_STEP.with(|cell| *cell.borrow_mut() = Some(spec.clone()));
        Ok(spec)
    }

    fn from_driver(driver: &TarDriver) -> quint_connect::Result<Self> {
        let step = driver.core.step_no;
        let projected = driver.core.observe().map_err(|Why(why)| TarError::Step {
            step,
            action: "projection",
            why,
        })?;
        let spec = SPEC_OF_STEP.with(|cell| cell.borrow().clone());
        if let Some(why) = spec.and_then(|spec| spec.divergence(&projected)) {
            return Err(TarError::Divergence { step, why }.into());
        }
        Ok(projected)
    }
}

impl<'de> serde::Deserialize<'de> for TarState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

// ----- the pinned runs: one `#[quint_test]` per conformance named run, then the randomized run -----

/// Named run `CrashLoopRetiresSuperseded`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "CrashLoopRetiresSuperseded",
    max_samples = 1
)]
fn quint_tar_crash_loop_retires_superseded() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `LateProbeWriteDropped`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "LateProbeWriteDropped",
    max_samples = 1
)]
fn quint_tar_late_probe_write_dropped() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `LeaseHolderStaysThenRetires`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "LeaseHolderStaysThenRetires",
    max_samples = 1
)]
fn quint_tar_lease_holder_stays_then_retires() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `ServiceViewPrunedAfterRetire`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "ServiceViewPrunedAfterRetire",
    max_samples = 1
)]
fn quint_tar_service_view_pruned_after_retire() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `DeleteRetiresBeforeDeleted`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "DeleteRetiresBeforeDeleted",
    max_samples = 1
)]
fn quint_tar_delete_retires_before_deleted() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `DeleteWaitsForLease`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "DeleteWaitsForLease",
    max_samples = 1
)]
fn quint_tar_delete_waits_for_lease() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `RedeployStartsAtOrdinalOne`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "RedeployStartsAtOrdinalOne",
    max_samples = 1
)]
fn quint_tar_redeploy_starts_at_ordinal_one() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `CountBasisRetained`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "CountBasisRetained",
    max_samples = 1
)]
fn quint_tar_count_basis_retained() -> impl QuintDriver {
    TarDriver::new()
}

/// Named run `RetireFoldsFailureCount`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    test = "RetireFoldsFailureCount",
    max_samples = 1
)]
fn quint_tar_retire_folds_failure_count() -> impl QuintDriver {
    TarDriver::new()
}

#[quint_run(
    spec = "../../specs/quint/terminal-alloc-retirement/terminal_alloc.qnt",
    main = "tar_conf_main",
    max_samples = 20,
    max_steps = 14
)]
fn quint_tar_randomized() -> impl QuintDriver {
    TarDriver::new()
}
