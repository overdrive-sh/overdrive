//! ADR-0101: production policy owner -> action dispatch -> observed rows -> consumers.
//! Intent and prober ports supply inputs; no allocation, probe, terminal,
//! backend, fingerprint, or consumer-cache row is fabricated. The original
//! seed-257_209 diagnostic remains unchanged in its separate test binary.
//!
//! State model: submitted/no allocation -> Running without a committed Stable
//! (ineligible when startup is declared) -> Stable or a restartable startup
//! stop. Readiness independently follows unobserved -> Pass threshold -> Fail
//! -> Pass recovery. WorkloadLifecycle may replace a stopped predecessor with
//! a fresh allocation identity; that successor needs its own Stable. A
//! rejected backend-row write leaves that row unchanged, although dispatch
//! drains the independent terminal action and persists the policy View.
//! Subsequent reconciliation repairs observation; consumer convergence follows
//! asynchronously. Repeated ticks are self-loops except readiness Pass counting.

#![allow(
    clippy::redundant_closure_for_method_calls,
    clippy::too_many_lines,
    reason = "DISTILL test support and conformance drivers: handler signatures follow the action map and fixtures assert their preconditions"
)]
#![expect(
    clippy::doc_markdown,
    reason = "repository-mandated CONTRACT_SHAPE tokens and narrative scenario names"
)]
#![expect(
    clippy::future_not_send,
    reason = "bounded current-thread scenarios own a Send-but-not-Sync lag-aware subscription; these futures never cross threads"
)]

use async_trait::async_trait;
use futures::{FutureExt, StreamExt};
use overdrive_control_plane::action_shim::ShimError;
use overdrive_control_plane::dns_responder::name_index::NameIndex;
use overdrive_control_plane::guest_network::SharedGuestNetworkOwner;
use overdrive_control_plane::identity_mgr::IdentityMgr;
use overdrive_control_plane::listener_facts::ListenerFactStore;
use overdrive_control_plane::mtls_resolve_adapter::ServiceBackendsResolve;
use overdrive_control_plane::reconciler_runtime::{
    ConvergenceError, ReconcilerRuntime,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::view_store::redb::RedbViewStore;
use overdrive_control_plane::{
    AppState, service_lifecycle, service_map_hydrator, workload_lifecycle,
};
use overdrive_core::aggregate::probe_descriptor::{ProbeDescriptor, ProbeMechanic};
use overdrive_core::aggregate::{DriverInput, IntentKey, ResourcesInput, Service, WorkloadIntent};
use overdrive_core::api::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::id::{AllocationId, MeshServiceName, NodeId, ServiceId, ServiceVip};
use overdrive_core::observation::{ProbeIdx, ProbeRole};
use overdrive_core::reconcilers::{Action, ReconcilerName, TargetResource, TickContext};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, Resources,
};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
use overdrive_core::traits::observation_store::{
    AllocState, LagAwareSubscription, LogicalTimestamp, ObservationRow, ObservationStore,
    ObservationStoreError, ServiceBackendRow, SubscriptionEvent,
};
use overdrive_core::traits::prober::ProbeOutcome;
use overdrive_reconcilers::AnyReconcilerView;
use overdrive_sim::adapters::{
    ca::SimCa,
    clock::SimClock,
    dataplane::SimDataplane,
    driver::SimDriver,
    entropy::SimEntropy,
    observation_store::SimObservationStore,
    probers::{SimHttpProber, SimTcpProber},
};
use overdrive_store_local::LocalIntentStore;
use overdrive_worker::probe_runner::ProbeRunner;
use std::{
    collections::BTreeSet,
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};

const HOST: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
const WORKLOAD: &str = "backend-projection";

/// Mirrors all production driver-to-ProbeRunner lifecycle hooks. SimDriver
/// substitutes only the external process; lifecycle rows come from dispatch.
struct ProbedDriver {
    inner: SimDriver,
    probes: ProbeRunner,
}

#[async_trait]
impl Driver for ProbedDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }
    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn overdrive_core::traits::LaunchSupersession,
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
        self.inner.release_for_exit_emission(handle).await;
    }
    fn release_supervision(&self, alloc: &AllocationId) {
        self.inner.release_supervision(alloc);
    }
    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.probes.start_alloc(spec);
    }
    fn on_alloc_terminal(&self, alloc: &AllocationId) {
        self.probes.stop_alloc(alloc);
    }
    fn on_alloc_stable(&self, alloc: &AllocationId) {
        self.probes.stop_role(alloc, ProbeRole::Startup);
        self.probes.start_liveness(alloc);
    }
}

struct World {
    state: AppState,
    /// The one guest-network owner instance `AppState` holds; every tick
    /// dispatches through it (the post-#295 guest lane).
    owner: Arc<overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner>,
    /// Kept so the EXEC gate stays open for the activation every start awaits.
    _wiring: overdrive_core::guest_network::GuestNetworkExecWiring,
    obs: Arc<SimObservationStore>,
    clock: Arc<SimClock>,
    driver: Arc<ProbedDriver>,
    tcp: Arc<SimTcpProber>,
    http: Arc<SimHttpProber>,
    guest_dial: Arc<overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial>,
    target: TargetResource,
    name: MeshServiceName,
    frontend: Ipv4Addr,
    vip: Option<ServiceVip>,
    listeners: Vec<(ServiceId, u16, Proto)>,
    views: Arc<RedbViewStore>,
    /// The one entropy source every runtime this world builds draws from, so a
    /// reload continues the draw sequence the way a restarted node keeps drawing.
    entropy: Arc<SimEntropy>,
    events: LagAwareSubscription,
    history: Vec<ObservationRow>,
    seed: u64,
    tick: u64,
    // Declared last: stores/tasks release their handles before TempDir cleanup.
    directory: tempfile::TempDir,
}

fn input(listeners: &[(u16, &str)], replicas: u32) -> ServiceSpecInput {
    ServiceSpecInput {
        id: WORKLOAD.into(),
        replicas,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/sleep".into(),
            args: vec!["3600".into()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: listeners
            .iter()
            .map(|(port, protocol)| ListenerInput { port: *port, protocol: (*protocol).into() })
            .collect(),
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

fn startup() -> ProbeDescriptor {
    ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Startup,
        mechanic: ProbeMechanic::Tcp { host: "0.0.0.0".into(), port: 18999 },
        timeout_seconds: 1,
        interval_seconds: 1,
        max_attempts: 3,
        failure_threshold: None,
        success_threshold: None,
    }
}

fn readiness(threshold: u32) -> ProbeDescriptor {
    ProbeDescriptor {
        role: ProbeRole::Readiness,
        mechanic: ProbeMechanic::Http { path: "/ready".into(), port: 18998, host: None },
        success_threshold: Some(threshold),
        ..startup()
    }
}

fn liveness() -> ProbeDescriptor {
    ProbeDescriptor { role: ProbeRole::Liveness, failure_threshold: Some(1), ..startup() }
}

impl World {
    async fn new(seed: u64, input: ServiceSpecInput, allocate: bool) -> Self {
        print_seed(seed);
        let directory = tempfile::tempdir().unwrap();
        let node = NodeId::new("local").unwrap();
        let clock = Arc::new(SimClock::new());
        let obs = Arc::new(SimObservationStore::single_peer(node.clone()));
        let tcp = Arc::new(SimTcpProber::new());
        let http = Arc::new(SimHttpProber::new());
        let guest_dial =
            Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new());
        guest_dial.script_default(
            overdrive_sim::adapters::guest_stream_dial::SimDialScript::Accept {
                reply: b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
            },
        );
        let driver = Arc::new(ProbedDriver {
            inner: SimDriver::with_clock(DriverType::Vm, clock.clone()),
            probes: ProbeRunner::new(
                tcp.clone(),
                http.clone(),
                clock.clone(),
                obs.clone(),
                Arc::clone(&guest_dial)
                    as Arc<dyn overdrive_core::guest_transport::dial::GuestStreamDial>,
                Arc::new(overdrive_worker::GuestListenerBoard::new()),
            ),
        });
        let views = Arc::new(RedbViewStore::open(directory.path()).unwrap());
        let entropy = Arc::new(SimEntropy::new(seed));
        let runtime = registered_runtime(directory.path(), views.clone(), entropy.clone()).await;
        let store = Arc::new(LocalIntentStore::open(directory.path().join("intent.redb")).unwrap());
        let allocator =
            overdrive_control_plane::test_default_allocator(store.clone() as Arc<dyn IntentStore>);
        let dataplane = Arc::new(SimDataplane::new());
        // The guest lane: one owner instance, one EXEC wiring opened by its
        // paired supervisor, and the pool `AppState` holds. A VM allocation's
        // address is the transport the pool assigns (DG-2 rows 1-4).
        let mtls_worker = crate::integration::serve_ports::worker();
        mtls_worker
            .start_shared_owner()
            .await
            .expect("the fixture starts the shared intercept owner before allocation dispatch");
        let owner = crate::integration::serve_ports::owner();
        let wiring = overdrive_core::guest_network::GuestNetworkExecWiring::new(clock.clone());
        owner
            .converge_shared()
            .await
            .expect("the fixture owner reports its bound ports before AppState construction");
        let state = AppState::new(
            store,
            directory.path().join("intent.redb"),
            obs.clone(),
            Arc::new(runtime),
            driver.clone(),
            clock.clone(),
            dataplane.clone(),
            Arc::new(SimCa::new(Arc::new(SimEntropy::new(seed)))),
            Arc::new(IdentityMgr::new(None)),
            node,
            allocator,
            overdrive_control_plane::test_empty_listener_facts(),
            HOST,
            mtls_worker,
            owner.clone(),
            wiring.gate(),
            crate::integration::serve_ports::pool(),
            false,
        );
        assert!(
            wiring.supervisor().open_after_boot(),
            "the EXEC gate opens only after the fixture owner has converged"
        );
        // Same validated driving ports as submit: allocate frontend/VIP, archive
        // canonical intent, and rebuild listener facts from that real intent.
        let svc = Service::from_submit(input).unwrap();
        let declared = svc.listeners.clone();
        let name = MeshServiceName::new(&format!("{WORKLOAD}.svc.overdrive.local")).unwrap();
        let frontend = state.frontend_addr_allocator.assign(&name).unwrap();
        let intent = WorkloadIntent::Service(svc);
        let mut listeners = Vec::new();
        let assigned_vip = if allocate {
            let vip = state
                .allocator
                .lock()
                .await
                .allocate(*intent.spec_digest().unwrap().as_bytes())
                .await
                .unwrap();
            listeners = declared
                .iter()
                .map(|listener| {
                    (
                        ServiceId::derive(&vip, listener.port, listener.protocol, "service-map"),
                        listener.port.get(),
                        listener.protocol,
                    )
                })
                .collect();
            listeners.sort_by_key(|(id, _, _)| *id);
            Some(vip)
        } else {
            None
        };
        declare_workload(&*state.store, &intent).await;
        *state.listener_facts.lock().await = ListenerFactStore::rebuild_from_intent(
            &state.store,
            &state.intent_redb_path,
            &state.allocator,
        )
        .await
        .unwrap();
        let events = obs.subscribe_all_events().await.unwrap();
        Self {
            state,
            owner,
            _wiring: wiring,
            obs,
            clock,
            driver,
            tcp,
            http,
            guest_dial,
            target: TargetResource::new(&format!("workload/{WORKLOAD}")).unwrap(),
            name,
            frontend,
            vip: assigned_vip,
            listeners,
            views,
            entropy,
            events,
            history: Vec::new(),
            seed,
            tick: 10,
            directory,
        }
    }

    async fn run(&mut self, owner: &str) {
        self.run_target(ReconcilerName::new(owner).unwrap(), self.target.clone()).await;
    }

    async fn run_target(&mut self, owner: ReconcilerName, target: TargetResource) {
        self.tick += 1;
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &self.state,
            &owner,
            &target,
            self.clock.now(),
            self.tick,
            self.clock.now() + Duration::from_secs(30),
            self.owner.as_ref(),
        )
        .await
        .unwrap();
        self.drain_events();
    }

    fn drain_events(&mut self) {
        while let Some(Some(event)) = self.events.next().now_or_never() {
            match event {
                SubscriptionEvent::Row(row) => {
                    if let ObservationRow::ServiceBackend(backend_row) = &row {
                        self.assert_vip(backend_row);
                    }
                    self.history.push(row);
                }
                SubscriptionEvent::Lagged { missed } => {
                    panic!("seed={}: publication oracle lost {missed} rows", self.seed)
                }
            }
        }
    }

    async fn reload_runtime(&mut self) {
        // The normal constructor/register load path reads this program's real
        // redb-written View. No old version, migration, or fabricated blob.
        let runtime =
            registered_runtime(self.directory.path(), self.views.clone(), self.entropy.clone())
                .await;
        self.state.runtime = Arc::new(runtime);
    }

    async fn planned_service_actions(&self) -> Vec<Action> {
        use overdrive_control_plane::reconciler_runtime::{
            hydrate_actual_for_test, hydrate_desired_for_test,
        };
        let reconciler = service_lifecycle();
        let actual = hydrate_actual_for_test(&reconciler, &self.target, &self.state).await.unwrap();
        let desired =
            hydrate_desired_for_test(&reconciler, &self.target, &self.state).await.unwrap();
        let mut views = self
            .state
            .runtime
            .loaded_service_lifecycle_views_for_test(
                &ReconcilerName::new("service-lifecycle").unwrap(),
            )
            .unwrap();
        let view =
            AnyReconcilerView::ServiceLifecycle(views.remove(&self.target).unwrap_or_default());
        let mut nonce = [0_u8; 16];
        nonce[..8].copy_from_slice(&(self.tick + 1).to_be_bytes());
        let tick = TickContext {
            now: self.clock.now(),
            now_unix: overdrive_core::UnixInstant::from_clock(self.clock.as_ref()),
            tick: self.tick + 1,
            deadline: self.clock.now() + Duration::from_secs(30),
            nonce: overdrive_core::reconcilers::TickNonce::from_bytes(nonce),
        };
        reconciler.reconcile(&desired, &actual, &view, &tick).0
    }

    async fn rows(&self) -> Vec<ServiceBackendRow> {
        let mut rows = self.obs.all_service_backends_rows().await.unwrap();
        for row in &rows {
            self.assert_vip(row);
        }
        rows.sort_by_key(|row| row.service_id);
        rows
    }

    fn assert_vip(&self, row: &ServiceBackendRow) {
        assert_eq!(
            Some(row.vip),
            self.vip.as_ref().and_then(ServiceVip::try_as_ipv4),
            "seed={}: every published row, including empty/withdrawal, uses the allocator VIP",
            self.seed
        );
    }

    fn assert_planned_stamps(&self, actions: &[Action], prior: &[ServiceBackendRow]) {
        let mut writes = 0;
        for action in actions {
            if let Action::WriteServiceBackendRow { row, .. } = action {
                writes += 1;
                self.assert_vip(row);
                let previous = prior.iter().find(|prior| prior.service_id == row.service_id);
                assert_eq!(
                    row.updated_at,
                    LogicalTimestamp::dominating(
                        self.tick + 1,
                        self.state.node_id.clone(),
                        previous.map(|row| &row.updated_at),
                    ),
                    "seed={}: exact owner writer, evaluation tick floor and observed same-key prior",
                    self.seed
                );
            }
        }
        assert!(writes > 0, "seed={}: stamp oracle must observe a real planned write", self.seed);
    }

    async fn advance_probes(&self) {
        self.settle().await;
        self.clock.tick(Duration::from_millis(1000 + self.seed % 11));
        self.settle().await;
    }

    /// Drive producer Pass rows and the production Stable write before
    /// asserting eligibility or causing a post-Stable liveness failure.
    async fn reach_stable_with_readiness(&mut self) {
        self.advance_probes().await;
        self.run("service-lifecycle").await;
        let allocation = self.obs.alloc_status_rows().await.unwrap().remove(0);
        assert!(
            matches!(
                allocation.terminal,
                Some(overdrive_core::transition_reason::TerminalCondition::Stable { .. })
            ),
            "seed={}: Stable must be committed before backend eligibility or liveness",
            self.seed
        );
        self.run("service-lifecycle").await;
        self.assert_shape(&self.rows().await, 1, true);
    }

    fn script_guest_probe_pass(&self) {
        self.guest_dial.script_default(
            overdrive_sim::adapters::guest_stream_dial::SimDialScript::Accept {
                reply: b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
            },
        );
    }

    fn script_guest_tcp_refused(&self) {
        self.guest_dial.script_default(
            overdrive_sim::adapters::guest_stream_dial::SimDialScript::Refuse(
                overdrive_core::guest_transport::dial::GuestDialError::Refused {
                    errno: overdrive_core::guest_transport::wire::KernelErrno::ECONNREFUSED,
                },
            ),
        );
    }

    fn script_guest_http_failure(&self) {
        self.guest_dial.script_default(
            overdrive_sim::adapters::guest_stream_dial::SimDialScript::Accept {
                reply: b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_vec(),
            },
        );
    }

    async fn settle(&self) {
        for _ in 0..(64 + self.seed % 17) {
            tokio::task::yield_now().await;
        }
    }

    async fn hydrate_published(&mut self) {
        // Drive only the consumer's real queued handoff, never manufacture its
        // evaluation. Other owners remain under this scenario's explicit schedule.
        let pending = self.state.runtime.broker().drain_pending(
            usize::MAX,
            &BTreeSet::new(),
            self.clock.now(),
            overdrive_core::UnixInstant::from_clock(&*self.clock),
        );
        let consumer: Vec<_> = pending
            .into_iter()
            .filter(|(eval, _)| eval.reconciler.as_str() == "service-map-hydrator")
            .map(|(eval, _)| eval)
            .collect();
        assert_eq!(
            consumer.len(),
            self.listeners.len(),
            "seed={}: one hydrator handoff per changed listener",
            self.seed
        );
        for eval in consumer {
            self.run_target(eval.reconciler, eval.target).await;
        }
    }

    fn assert_shape(&self, rows: &[ServiceBackendRow], replicas: usize, healthy: bool) {
        assert_eq!(
            rows.iter().map(|row| row.service_id).collect::<Vec<_>>(),
            self.listeners.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
            "seed={}: exact current listener universe",
            self.seed
        );
        // The VM's address is the transport the pool assigned to the start.
        let vm_guest =
            self.driver.inner.started_specs().last().and_then(|spec| {
                spec.transport.as_ref().map(|transport| transport.workload_addr())
            });
        for (row, (_, port, _)) in rows.iter().zip(&self.listeners) {
            assert_eq!(
                row.backends.len(),
                replicas,
                "seed={}: exact Running allocation universe",
                self.seed
            );
            assert!(
                row.backends.iter().all(|backend| backend.healthy == healthy
                    && backend.weight == 1
                    && backend.addr
                        == std::net::SocketAddr::V4(SocketAddrV4::new(
                            vm_guest.expect("a started VM carries its pool-assigned transport"),
                            *port
                        ))),
                "seed={}: listener-specific address, health and weight: {row:?}",
                self.seed
            );
            assert_eq!(
                row.backends
                    .iter()
                    .map(|backend| &backend.workload_identity)
                    .collect::<BTreeSet<_>>()
                    .len(),
                replicas
            );
        }
    }
}

#[expect(
    clippy::print_stderr,
    reason = "seeded invariant failures must print their reproduction seed"
)]
fn print_seed(seed: u64) {
    eprintln!("service-backend-projection seed={seed}");
}

async fn registered_runtime(
    directory: &std::path::Path,
    views: Arc<RedbViewStore>,
    entropy: Arc<SimEntropy>,
) -> ReconcilerRuntime {
    let mut runtime = ReconcilerRuntime::new(directory, views, entropy).unwrap();
    runtime.register(workload_lifecycle()).await.unwrap();
    runtime.register(service_lifecycle()).await.unwrap();
    runtime.register(service_map_hydrator()).await.unwrap();
    runtime.register(overdrive_control_plane::vm_reclamation()).await.unwrap();
    runtime
}

/// CONTRACT_SHAPE: bounded-change.
/// Historical control identity: with a declared startup probe and no committed
/// Stable, no readiness gate does not make the backend eligible. Equal rows
/// still do not churn.
#[tokio::test(flavor = "current_thread")]
async fn single_listener_preterminal_control_is_healthy_and_stable() {
    let mut spec = input(&[(18081, "tcp")], 1);
    spec.startup_probes = vec![startup()];
    let mut world = World::new(257_223, spec, true).await;
    world.run("workload-lifecycle").await;
    world.run("service-lifecycle").await;
    let rows = world.rows().await;
    world.assert_shape(&rows, 1, false);
    assert!(
        world.obs.alloc_status_rows().await.unwrap().iter().all(|row| row.terminal.is_none()),
        "the allocation has no committed Stable claim"
    );
    for _ in 0..3 {
        world.run("service-lifecycle").await;
    }
    assert_eq!(world.rows().await, rows);
}

/// CONTRACT_SHAPE: bounded-change.
/// Start and operator Stop keep SVID wakes and also wake the sole backend
/// projection owner. Repeated operator-stopped reconciliation does not restart.
#[tokio::test(flavor = "current_thread")]
async fn workload_start_and_stop_wake_the_service_projection_owner() {
    let mut world = World::new(257_226, input(&[(18081, "tcp")], 1), true).await;
    world.run("workload-lifecycle").await;
    assert_service_and_svid_wakes(&world);
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, true);
    world.state.runtime.broker().drain_pending(
        usize::MAX,
        &BTreeSet::new(),
        world.clock.now(),
        overdrive_core::UnixInstant::from_clock(&*world.clock),
    );
    let workload = overdrive_core::WorkloadId::new(WORKLOAD).unwrap();
    let stop_key = IntentKey::for_workload_stop(&workload);
    world.state.store.put(stop_key.as_bytes(), &[]).await.unwrap();
    world.run("workload-lifecycle").await;
    assert_eq!(world.obs.alloc_status_rows().await.unwrap()[0].state, AllocState::Terminated);
    assert_service_and_svid_wakes(&world);
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 0, false);
    let stopped = world.obs.alloc_status_rows().await.unwrap();
    for _ in 0..3 {
        world.run("workload-lifecycle").await;
        world.run("service-lifecycle").await;
    }
    assert_eq!(world.obs.alloc_status_rows().await.unwrap(), stopped);
}

fn assert_service_and_svid_wakes(world: &World) {
    let mut pending = Vec::new();
    loop {
        let round = world.state.runtime.broker().drain_pending(
            usize::MAX,
            &BTreeSet::new(),
            world.clock.now(),
            overdrive_core::UnixInstant::from_clock(&*world.clock),
        );
        if round.is_empty() {
            break;
        }
        pending.extend(round);
    }
    for owner in ["service-lifecycle", "svid-lifecycle"] {
        assert!(
            pending
                .iter()
                .any(|(eval, _)| eval.reconciler.as_str() == owner && eval.target == world.target),
            "seed={}: required {owner} handoff for the same workload: {pending:?}",
            world.seed
        );
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// Real liveness failure retains the normal Stop -> WorkloadLifecycle
/// predecessor-to-fresh-successor budget, then that owner's FinalizeFailed
/// also wakes ServiceLifecycle. No retry count, terminal row, restart view, or
/// replacement Action is seeded to reach exhaustion.
#[tokio::test(flavor = "current_thread")]
async fn liveness_restart_budget_and_finalization_keep_projection_handoffs() {
    use overdrive_core::transition_reason::{ServiceFailureReason, TerminalCondition};
    let mut spec = input(&[(18081, "tcp")], 1);
    spec.liveness_probes = vec![ProbeDescriptor {
        role: ProbeRole::Liveness,
        failure_threshold: Some(1),
        ..startup()
    }];
    let mut world = World::new(257_227, spec, true).await;
    for _ in 0..32 {
        world.tcp.enqueue_outcome(ProbeOutcome::Fail { reason: "seeded liveness refusal".into() });
    }
    world.script_guest_tcp_refused();
    world.run("workload-lifecycle").await;
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, true);
    let original = world.obs.alloc_status_rows().await.unwrap().remove(0).alloc_id;
    let mut current = original.clone();
    let mut restarts = 0;
    for _ in 0..12 {
        // D9: a fresh successor must commit its own Stable row before the
        // runner begins liveness sampling for that physical allocation.
        world.run("service-lifecycle").await;
        world.advance_probes().await;
        world.run("service-lifecycle").await;
        world.state.runtime.broker().drain_pending(
            usize::MAX,
            &BTreeSet::new(),
            world.clock.now(),
            overdrive_core::UnixInstant::from_clock(&*world.clock),
        );
        world.clock.tick(Duration::from_secs(60));
        world.run("workload-lifecycle").await;
        let rows = world.obs.alloc_status_rows().await.unwrap();
        let row = rows
            .iter()
            .max_by_key(|row| row.ordinal)
            .expect("at least the accepted predecessor row remains")
            .clone();
        if row.state == AllocState::Running && row.alloc_id != current {
            assert_ne!(
                row.alloc_id, current,
                "every liveness replacement receives a fresh physical allocation identity"
            );
            assert!(
                rows.iter().any(|candidate| candidate.alloc_id == current),
                "the predecessor row remains immutable history"
            );
            current = row.alloc_id.clone();
            restarts += 1;
            assert_service_and_svid_wakes(&world);
        } else if row.state == AllocState::Running {
            assert!(
                matches!(row.terminal, Some(TerminalCondition::Stable { .. })),
                "D9 permits an unchanged Running attempt only after its Stable row commits"
            );
            assert!(world.driver.probes.is_role_live(&current, ProbeRole::Liveness));
        } else if matches!(
            row.terminal,
            Some(TerminalCondition::ServiceFailed {
                reason: ServiceFailureReason::LivenessProbeFailed { attempts: 5, .. }
            })
        ) {
            assert_eq!(restarts, 5, "the existing WorkloadLifecycle restart budget remains five");
            assert_ne!(row.alloc_id, original, "budget follows the fresh successor lineage");
            assert_service_and_svid_wakes(&world);
            world.run("service-lifecycle").await;
            world.assert_shape(&world.rows().await, 0, false);
            return;
        }
    }
    panic!("seed=257_227: liveness budget did not converge within 12 owner cycles");
}

/// CONTRACT_SHAPE: bounded-change.
/// Structural complement over facts hydrated from the composed owner path:
/// after committed Stable, readiness withdrawal produces full changed-listener
/// write/handoff pairs ordered by ServiceId before the liveness stop. Exact
/// stamps cover first publication, tick-ahead readback, and prior-ahead
/// readback after normal runtime/tick reload.
/// Correlation identity is content-derived from the allocator-issued VIP.
#[tokio::test(flavor = "current_thread")]
async fn deciding_tick_orders_complete_row_handoffs_before_failure() {
    use overdrive_core::dataplane::fingerprint::fingerprint;
    use overdrive_core::id::{ContentHash, CorrelationKey};
    let mut spec = input(&[(18082, "udp"), (18081, "tcp")], 1);
    spec.startup_probes = vec![startup()];
    spec.readiness_probes = vec![readiness(1)];
    spec.liveness_probes = vec![liveness()];
    let mut world = World::new(257_225, spec, true).await;
    world.run("workload-lifecycle").await;
    let initial = world.rows().await;
    assert!(initial.is_empty());
    world.assert_planned_stamps(&world.planned_service_actions().await, &initial);
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, false);
    world.reach_stable_with_readiness().await;
    let healthy = world.rows().await;
    world.run("service-lifecycle").await;
    assert_eq!(world.rows().await, healthy, "an equal healthy row does not churn its stamp");
    // D9 starts liveness only after Stable; a later readiness failure changes
    // the backend row in the same tick that liveness requests its stop.
    world.script_guest_tcp_refused();
    world.advance_probes().await;
    let prior = world.rows().await;
    assert!(!prior.is_empty(), "baseline must contain production-authored rows");
    assert!(prior.iter().all(|row| row.updated_at.counter < world.tick + 1));
    world.assert_planned_stamps(&world.planned_service_actions().await, &prior);

    // The production convergence loop starts its process-local tick at zero
    // (control-plane/lib.rs), while observation rows survive. Re-register the
    // real persisted View, then model only that existing tick reset through
    // the same tick argument used by run_convergence_tick. No row is seeded.
    world.reload_runtime().await;
    world.tick = 0;
    assert_eq!(world.rows().await, prior, "reload must not manufacture a prior stamp");
    assert!(prior.iter().all(|row| row.updated_at.counter > world.tick + 1));
    let actions = world.planned_service_actions().await;
    world.assert_planned_stamps(&actions, &prior);
    let terminal = actions
        .iter()
        .position(|action| {
            matches!(
                action,
                Action::StopAllocation {
                    terminal: Some(overdrive_core::transition_reason::TerminalCondition::Stopped {
                        by: overdrive_core::transition_reason::StoppedBy::LivenessProbe
                    }),
                    ..
                }
            )
        })
        .expect("real deciding post-Stable liveness stop");
    let pairs = &actions[..terminal];
    assert_eq!(
        pairs.len(),
        world.listeners.len() * 2,
        "seed=257_225: complete withdrawal/handoff group before liveness stop: {actions:?}"
    );
    for (pair, (id, port, _)) in pairs.chunks_exact(2).zip(&world.listeners) {
        let Action::WriteServiceBackendRow { row, correlation } = &pair[0] else {
            panic!("write starts each pair")
        };
        assert_eq!(row.service_id, *id);
        assert_eq!(row.backends.len(), 1);
        assert!(!row.backends[0].healthy);
        assert_eq!(row.backends[0].addr.port(), *port);
        world.assert_vip(row);
        let vip = world.vip.as_ref().unwrap();
        let target = format!("service-lifecycle/backends/{id}");
        let hash = ContentHash::of(fingerprint(vip, &row.backends).to_le_bytes());
        assert_eq!(
            *correlation,
            CorrelationKey::derive(&target, &hash, "write-service-backend-row")
        );
        assert!(
            matches!(&pair[1], Action::EnqueueEvaluation { reconciler, target } if reconciler.as_str() == "service-map-hydrator" && target.as_str() == format!("service/{id}"))
        );
    }
    // Commit through the real serial dispatcher as well; the action-level
    // oracle above never substitutes for resulting observed behavior.
    let start = world.history.len();
    world.run("service-lifecycle").await;
    let events = &world.history[start..];
    let stopped = events.iter().position(|row| matches!(row, ObservationRow::AllocStatus(row) if row.state == AllocState::Terminated && matches!(row.terminal, Some(overdrive_core::transition_reason::TerminalCondition::Stopped { by: overdrive_core::transition_reason::StoppedBy::LivenessProbe })))).unwrap();
    let withdrawals: Vec<_> = events[..stopped]
        .iter()
        .filter_map(|row| match row {
            ObservationRow::ServiceBackend(row) => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(
        withdrawals.iter().map(|row| row.service_id).collect::<Vec<_>>(),
        world.listeners.iter().map(|(id, _, _)| *id).collect::<Vec<_>>()
    );
    assert!(withdrawals.iter().all(|row| row.backends.iter().all(|backend| !backend.healthy)));
}

/// CONTRACT_SHAPE: bounded-change.
/// A failed post-Stable readiness withdrawal does not prevent the separately
/// dispatched liveness stop. The normally reloaded policy View retains the
/// acted liveness run; a fresh startup-probed successor stays ineligible until
/// its own Stable commits. Reconciliation repairs the rejected backend row.
#[tokio::test(flavor = "current_thread")]
async fn failed_withdrawal_drains_terminal_and_repairs_after_view_reload() {
    let mut spec = input(&[(18081, "tcp")], 1);
    spec.startup_probes = vec![startup()];
    spec.readiness_probes = vec![readiness(1)];
    spec.liveness_probes = vec![liveness()];
    let mut world = World::new(257_224, spec, true).await;
    world.run("workload-lifecycle").await;
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, false);
    world.reach_stable_with_readiness().await;
    assert_eq!(world.obs.alloc_status_rows().await.unwrap()[0].state, AllocState::Running);
    world.script_guest_tcp_refused();
    world.advance_probes().await;
    world.obs.inject_write_failure(ObservationStoreError::Unreachable {
        peer: "deciding-withdrawal-fault".into(),
    });
    world.tick += 1;
    let outcome = run_convergence_tick_with_guest_network_provisioner_for_test(
        &world.state,
        &ReconcilerName::new("service-lifecycle").unwrap(),
        &world.target,
        world.clock.now(),
        world.tick,
        world.clock.now() + Duration::from_secs(30),
        world.owner.as_ref(),
    )
    .await;
    assert!(
        matches!(outcome, Err(ConvergenceError::Shim(ShimError::Observation(ObservationStoreError::Unreachable { ref peer }))) if peer == "deciding-withdrawal-fault"),
        "exact injected error: {outcome:?}"
    );
    world.drain_events();
    let ended = world.obs.alloc_status_rows().await.unwrap().remove(0);
    assert_eq!(
        ended.state,
        AllocState::Terminated,
        "per-action isolation must drain the liveness stop despite rejected withdrawal"
    );
    assert!(matches!(
        ended.terminal,
        Some(overdrive_core::transition_reason::TerminalCondition::Stopped {
            by: overdrive_core::transition_reason::StoppedBy::LivenessProbe
        })
    ));
    world.assert_shape(&world.rows().await, 1, true);
    let before = world
        .state
        .runtime
        .loaded_service_lifecycle_views_for_test(&ReconcilerName::new("service-lifecycle").unwrap())
        .unwrap();
    assert!(
        before[&world.target]
            .liveness_last_acted_run
            .contains_key(&(ended.alloc_id.clone(), ProbeIdx::new(0))),
        "the acted liveness row is persisted even when a backend write fails"
    );
    world.reload_runtime().await;
    assert_eq!(
        world
            .state
            .runtime
            .loaded_service_lifecycle_views_for_test(
                &ReconcilerName::new("service-lifecycle").unwrap()
            )
            .unwrap(),
        before
    );
    world.clock.tick(Duration::from_secs(60));
    world.run("workload-lifecycle").await;
    let allocations = world.obs.alloc_status_rows().await.unwrap();
    let restarted = allocations
        .iter()
        .find(|row| row.state == AllocState::Running)
        .expect("fresh successor is Running");
    assert_ne!(
        restarted.alloc_id, ended.alloc_id,
        "replacement must not reuse the predecessor physical identity"
    );
    assert!(
        allocations.iter().any(|row| row == &ended),
        "terminal predecessor remains immutable observation history"
    );
    let service_views = world
        .state
        .runtime
        .loaded_service_lifecycle_views_for_test(&ReconcilerName::new("service-lifecycle").unwrap())
        .unwrap();
    assert!(
        service_views[&world.target]
            .liveness_last_acted_run
            .contains_key(&(ended.alloc_id.clone(), ProbeIdx::new(0)))
    );
    let publication_start = world.history.len();
    for _ in 0..3 {
        world.run("service-lifecycle").await;
    }
    world.assert_shape(&world.rows().await, 1, false);
    let repaired_views = world
        .state
        .runtime
        .loaded_service_lifecycle_views_for_test(&ReconcilerName::new("service-lifecycle").unwrap())
        .unwrap();
    assert!(repaired_views[&world.target].terminal_announced.contains(&ended.alloc_id));
    assert!(!repaired_views[&world.target].terminal_announced.contains(&restarted.alloc_id));
    assert!(
        world.history[publication_start..]
            .iter()
            .filter_map(|row| match row {
                ObservationRow::ServiceBackend(row) => Some(row),
                _ => None,
            })
            .all(|row| row.backends.iter().all(|backend| !backend.healthy)),
        "no newly eligible publication before the successor's Stable commits"
    );
}

impl Drop for World {
    fn drop(&mut self) {
        // ProbeRunner's stop hook cancels all scenario-owned probe tasks. There
        // is no spawned production binary and no externally owned resource.
        for view in self
            .state
            .runtime
            .loaded_service_lifecycle_views_for_test(
                &ReconcilerName::new("service-lifecycle").unwrap(),
            )
            .into_iter()
            .flat_map(std::collections::BTreeMap::into_values)
        {
            for alloc in view.observed {
                self.driver.probes.stop_alloc(&alloc);
            }
        }
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// Given 1/N current TCP/UDP listeners and one real Running allocation, when
/// ServiceLifecycle runs repeatedly, every listener has exactly its complete
/// row; no-readiness is eligible and an equal row is not rewritten.
/// Multi-allocation membership/order coverage is deferred to GitHub issue #282.
#[tokio::test(flavor = "current_thread")]
async fn complete_listener_projection_is_idempotent() {
    for (seed, listeners, replicas) in [
        (257_210, vec![(18081, "tcp")], 1),
        (257_211, vec![(18082, "udp"), (18081, "tcp"), (18081, "udp")], 1),
    ] {
        let mut world = World::new(seed, input(&listeners, replicas), true).await;
        world.run("workload-lifecycle").await;
        world.run("service-lifecycle").await;
        let baseline = world.rows().await;
        world.assert_shape(&baseline, replicas as usize, true);
        let mut allocs = world.obs.alloc_status_rows().await.unwrap();
        allocs.sort_by(|left, right| left.alloc_id.cmp(&right.alloc_id));
        let identities: Vec<_> = allocs
            .iter()
            .map(|alloc| overdrive_core::SpiffeId::for_workload(&alloc.workload_id))
            .collect();
        for row in &baseline {
            assert_eq!(
                row.backends
                    .iter()
                    .map(|backend| backend.workload_identity.clone())
                    .collect::<Vec<_>>(),
                identities,
                "seed={seed}: exact allocation identities in allocation-ID order"
            );
        }
        for _ in 0..3 {
            world.run("service-lifecycle").await;
        }
        assert_eq!(
            world.rows().await,
            baseline,
            "seed={seed}: equality excludes advancing tick; no write or stamp churn"
        );
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// A current listener has a real desired empty row before any allocation exists;
/// the no-allocator case produces no row, not historical-row GC. Empty listener
/// declarations are admission-invalid and are not fabricated inside this fixture.
#[tokio::test(flavor = "current_thread")]
async fn empty_membership_and_absent_dataplane_are_distinct() {
    for (seed, listeners, allocate) in
        [(257_213, vec![(18081, "tcp")], false), (257_214, vec![(18081, "tcp")], true)]
    {
        let mut world = World::new(seed, input(&listeners, 1), allocate).await;
        world.run("service-lifecycle").await;
        let rows = world.rows().await;
        world.assert_shape(&rows, 0, false);
        world.run("service-lifecycle").await;
        assert_eq!(world.rows().await, rows, "seed={seed}: equal empty projection is stable");
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// Given a healthy no-readiness baseline, when the first changed-row write
/// fails, the next observed-state reconciliation repairs it without inventing
/// retry scheduling or depending on a readiness transition.
#[tokio::test(flavor = "current_thread")]
async fn rejected_first_publication_is_repaired_from_observed_state() {
    let mut spec = input(&[(18081, "tcp")], 1);
    spec.startup_probes = vec![startup()];
    let mut world = World::new(257_215, spec, true).await;
    world.run("workload-lifecycle").await;
    world.obs.inject_write_failure(ObservationStoreError::Unreachable {
        peer: "seeded-write-fault".into(),
    });
    world.tick += 1;
    let outcome = run_convergence_tick_with_guest_network_provisioner_for_test(
        &world.state,
        &ReconcilerName::new("service-lifecycle").unwrap(),
        &world.target,
        world.clock.now(),
        world.tick,
        world.clock.now() + Duration::from_secs(30),
        world.owner.as_ref(),
    )
    .await;
    assert!(
        matches!(outcome, Err(ConvergenceError::Shim(ShimError::Observation(ObservationStoreError::Unreachable { ref peer }))) if peer == "seeded-write-fault"),
        "exact injected write error: {outcome:?}"
    );
    assert!(world.rows().await.is_empty(), "fault must reject the publication, not setup");
    for _ in 0..3 {
        world.run("service-lifecycle").await;
    }
    world.assert_shape(&world.rows().await, 1, false);
    assert!(
        world.obs.alloc_status_rows().await.unwrap().iter().all(|row| row.terminal.is_none()),
        "the repaired row stays ineligible before Stable"
    );
}

/// CONTRACT_SHAPE: bounded-change.
/// Startup exhaustion is caused by ProbeRunner. D7 stops the attempt without
/// a failure verdict; WorkloadLifecycle places a fresh successor. The
/// successor stays ineligible until its own Stable is committed, independent
/// of the predecessor's terminal-announced bookkeeping.
#[tokio::test(flavor = "current_thread")]
async fn startup_failure_withdraws_then_fresh_successor_starts_unobserved() {
    for seed in [257_209, 257_216] {
        let mut spec = input(&[(18081, "tcp")], 1);
        spec.startup_probes = vec![startup()];
        let mut world = World::new(seed, spec, true).await;
        for _ in 0..32 {
            world
                .tcp
                .enqueue_outcome(ProbeOutcome::Fail { reason: "seeded connection refused".into() });
        }
        world.script_guest_tcp_refused();
        world.run("workload-lifecycle").await;
        world.run("service-lifecycle").await;
        world.assert_shape(&world.rows().await, 1, false);
        let original = world.obs.alloc_status_rows().await.unwrap().remove(0);
        for _ in 0..4 {
            world.advance_probes().await;
            world.run("service-lifecycle").await;
        }
        let ended = world.obs.alloc_status_rows().await.unwrap().remove(0);
        assert_eq!(
            ended.state,
            AllocState::Terminated,
            "seed={seed}: D7 stops the failed startup attempt"
        );
        assert!(matches!(
            ended.terminal,
            Some(overdrive_core::transition_reason::TerminalCondition::Stopped {
                by: overdrive_core::transition_reason::StoppedBy::StartupProbe
            })
        ));
        assert_eq!(ended.alloc_id, original.alloc_id);
        world.run("service-lifecycle").await;
        world.assert_shape(&world.rows().await, 0, false);
        world.run("workload-lifecycle").await;
        let allocations = world.obs.alloc_status_rows().await.unwrap();
        let restarted = allocations
            .iter()
            .find(|row| row.state == AllocState::Running)
            .expect("fresh successor is Running");
        assert_ne!(
            restarted.alloc_id, original.alloc_id,
            "startup replacement must use a fresh physical identity"
        );
        assert!(allocations.iter().any(|row| row == &ended));
        for _ in 0..6 {
            world.run("service-lifecycle").await;
            world.assert_shape(&world.rows().await, 1, false);
        }
        let views = world
            .state
            .runtime
            .loaded_service_lifecycle_views_for_test(
                &ReconcilerName::new("service-lifecycle").unwrap(),
            )
            .unwrap();
        assert!(views[&world.target].terminal_announced.contains(&original.alloc_id));
        assert!(!views[&world.target].terminal_announced.contains(&restarted.alloc_id));
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// Readiness Pass increments once per allocation/tick, not once per listener;
/// a real failing probe withdraws and later Pass observations recover without
/// marking startup terminal or altering the normal allocation identity.
#[tokio::test(flavor = "current_thread")]
async fn readiness_threshold_is_listener_independent_and_recovers() {
    for listener_count in [1, 3] {
        let listeners = [(18081, "tcp"), (18082, "tcp"), (18081, "udp")];
        let mut spec = input(&listeners[..listener_count], 1);
        spec.readiness_probes = vec![readiness(3)];
        let mut world = World::new(257_217 + listener_count as u64, spec, true).await;
        world.run("workload-lifecycle").await;
        for pass in 1..=3 {
            world.advance_probes().await;
            world.run("service-lifecycle").await;
            world.assert_shape(&world.rows().await, 1, pass == 3);
        }
        world.http.enqueue_outcome(ProbeOutcome::Fail { reason: "seeded readiness outage".into() });
        world.script_guest_http_failure();
        world.advance_probes().await;
        world.script_guest_probe_pass();
        world.run("service-lifecycle").await;
        world.assert_shape(&world.rows().await, 1, false);
        for pass in 1..=3 {
            world.advance_probes().await;
            world.run("service-lifecycle").await;
            world.assert_shape(&world.rows().await, 1, pass == 3);
        }
        assert_eq!(world.obs.alloc_status_rows().await.unwrap()[0].state, AllocState::Running);
        let views = world
            .state
            .runtime
            .loaded_service_lifecycle_views_for_test(
                &ReconcilerName::new("service-lifecycle").unwrap(),
            )
            .unwrap();
        assert!(views[&world.target].terminal_announced.is_empty());
    }
}

/// CONTRACT_SHAPE: bounded-change.
/// Healthy control -> prober fault -> authoritative withdrawal -> independent
/// List/Watch and queued hydrator convergence -> prober recovery. DNS and new
/// mesh resolves are observed; established connections and VM map paths are not.
#[tokio::test(flavor = "current_thread")]
async fn existing_consumers_follow_withdrawal_and_recovery_asynchronously() {
    Box::pin(consumer_trajectory(true)).await;
}

/// CONTRACT_SHAPE: bounded-change.
/// Existing List/Watch control proves that the actual production resolver and
/// DNS projection follow healthy -> failing -> recovering ProbeRunner outcomes,
/// independently of the new direct hydrator handoff being implemented.
#[tokio::test(flavor = "current_thread")]
async fn mesh_and_dns_watch_control_follows_real_readiness_outcomes() {
    Box::pin(consumer_trajectory(false)).await;
}

async fn consumer_trajectory(include_hydrator: bool) {
    let mut spec = input(&[(18081, "tcp")], 1);
    spec.readiness_probes = vec![readiness(1)];
    let mut world = World::new(257_221, spec, true).await;
    world.run("workload-lifecycle").await;
    world.advance_probes().await;
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, true);
    let resolve = ServiceBackendsResolve::new(
        world.obs.clone(),
        world.state.frontend_addr_allocator.clone(),
        overdrive_dataplane::allocators::VipRange::default(),
    );
    let dns = NameIndex::new(world.obs.clone(), world.state.frontend_addr_allocator.clone());
    resolve.probe().await.unwrap();
    dns.probe().await.unwrap();
    let destination = SocketAddrV4::new(world.frontend, 18081);
    assert!(matches!(resolve.resolve(destination).await.unwrap(), MtlsResolution::Mesh(_)));
    assert_eq!(dns.frontend_for(&world.name), Some(world.frontend));
    if include_hydrator {
        world.hydrate_published().await;
    }
    world.http.enqueue_outcome(ProbeOutcome::Fail { reason: "seeded readiness outage".into() });
    world.script_guest_http_failure();
    world.advance_probes().await;
    world.script_guest_probe_pass();
    world.run("service-lifecycle").await;
    world.assert_shape(&world.rows().await, 1, false);
    // Do not require synchronous observer state at publication's return.
    world.settle().await;
    assert_eq!(resolve.resolve(destination).await.unwrap(), MtlsResolution::MeshUnreachable);
    assert_eq!(dns.frontend_for(&world.name), None);
    if include_hydrator {
        world.hydrate_published().await;
    }
    world.advance_probes().await;
    world.run("service-lifecycle").await;
    world.settle().await;
    assert!(matches!(resolve.resolve(destination).await.unwrap(), MtlsResolution::Mesh(_)));
    assert_eq!(dns.frontend_for(&world.name), Some(world.frontend));
    if include_hydrator {
        world.hydrate_published().await;
    }
    drop(dns);
    drop(resolve);
    world.settle().await;
}
