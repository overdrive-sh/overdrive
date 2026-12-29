//! Step 02-02 integration scenario — `terminal_condition_flows_from_
//! reconciler_through_action_shim_to_row_and_event`.
//!
//! Drives the full action-shim dispatch path under three terminal
//! shapes and asserts the reconciler-emitted `TerminalCondition` lands
//! byte-equal on BOTH `AllocStatusRow.terminal` AND
//! `LifecycleEvent.terminal` from the same dispatch call frame.
//!
//! Per ADR-0037 §4: drift between the two surfaces is structurally
//! impossible because the action shim threads the same Action-derived
//! value onto both writes.
//!
//! Three scenarios:
//!
//! 1. `terminal_backoff_exhausted_appears_on_alloc_status_and_streaming` —
//!    drive a WorkloadLifecycle through the restart budget; both surfaces
//!    carry `Some(BackoffExhausted { attempts: ceiling })`.
//! 2. `terminal_stopped_appears_on_both_surfaces` — issue an explicit
//!    operator stop; both surfaces carry `Some(Stopped { by: Operator })`.
//! 3. `non_terminal_transitions_emit_none` — Pending → Running with
//!    budget remaining: every event/row carries `terminal: None`.
//!
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::sync::Arc;
use std::time::{Duration, Instant};

use overdrive_control_plane::action_shim::LifecycleEvent;
use overdrive_control_plane::guest_network::SharedGuestNetworkOwner;
use overdrive_control_plane::reconciler_runtime::{
    ReconcilerRuntime, run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput, Service, WorkloadIntent,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::guest_network::GuestNetworkExecSupervisor;
use overdrive_core::id::NodeId;
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::observation_store::{AllocState, ObservationStore};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;
use tokio::sync::broadcast;

/// The converged `Sim` shared guest-network owner (the seam's provisioner) and
/// the supervisor that keeps the EXEC gate open for the test's lifetime.
struct GuestNetwork {
    owner: Arc<SimSharedGuestNetworkOwner>,
    _supervisor: Arc<GuestNetworkExecSupervisor>,
}

/// Async bootstrap — wires runtime, store, obs, driver, and state with
/// a broadcast subscriber attached BEFORE any tick runs so no
/// `LifecycleEvent` is missed. Async because `runtime.register(...)` is
/// async.
async fn bootstrap_async(
    tmp: &TempDir,
    fail_starts: bool,
) -> (
    AppState,
    broadcast::Receiver<LifecycleEvent>,
    Arc<overdrive_sim::adapters::clock::SimClock>,
    GuestNetwork,
) {
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    runtime.register(noop_heartbeat()).await.expect("register noop");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");

    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node id")));
    let sim_clock = Arc::new(overdrive_sim::adapters::clock::SimClock::new());
    let simulated_driver = SimDriver::with_clock(DriverType::Vm, sim_clock.clone());
    let simulated_driver = if fail_starts {
        simulated_driver.fail_on_start_with("simulated VM start rejection".to_owned())
    } else {
        simulated_driver
    };
    let driver: Arc<dyn Driver> = Arc::new(simulated_driver);

    // SimClock is passed at construction so the convergence-tick's
    // `tick.now_unix` snapshot advances with simulation time. The
    // WorkloadLifecycle backoff predicate compares `tick.now_unix <
    // last_failure_seen_at + backoff_for_attempt(attempts)`; under
    // SystemClock, a tight 200-tick loop completes in real ~ms so the
    // backoff window (1 s × CEILING) never elapses and restart_counts
    // never reaches CEILING. SimClock advances when the background
    // ticker calls `clock.tick(...)` so the backoff window crosses
    // and the reconciler emits FinalizeFailed within the test budget.
    // `run_server` starts the worker's shared owner at boot; a VM allocation's
    // intercept install is refused until it is healthy.
    let worker = crate::integration::serve_ports::worker();
    worker.start_shared_owner().await.expect("the worker's shared owner starts");
    let (owner, gate, supervisor) =
        crate::integration::vm_dispatch::converged_owner_and_open_gate().await;
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        sim_clock.clone(),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        worker,
        Arc::clone(&owner) as Arc<dyn SharedGuestNetworkOwner>,
        gate,
        crate::integration::serve_ports::pool(),
        false,
    );
    let receiver = state.lifecycle_events.subscribe();
    (state, receiver, sim_clock, GuestNetwork { owner, _supervisor: supervisor })
}

/// Drain all currently-buffered events from the receiver into a Vec.
/// Used after convergence runs to inspect every emitted event.
fn drain(rx: &mut broadcast::Receiver<LifecycleEvent>) -> Vec<LifecycleEvent> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(ev) => out.push(ev),
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                break;
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// AC #7 — terminal_backoff_exhausted_appears_on_alloc_status_and_streaming
// ---------------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn terminal_backoff_exhausted_appears_on_alloc_status_and_streaming() {
    let tmp = TempDir::new().expect("tempdir");
    let (state, mut rx, sim_clock, guest_network) = bootstrap_async(&tmp, true).await;

    // Background ticker — advances logical time so any clock.sleep(...)
    // parked inside the driver wakes promptly.
    let ticker_clock = sim_clock.clone();
    let _ticker = tokio::spawn(async move {
        loop {
            ticker_clock.tick(Duration::from_millis(100));
            tokio::task::yield_now().await;
        }
    });

    // A service spec whose binary does not exist — every start attempt
    // fails with `StartRejected`, the reconciler increments
    // `restart_counts`, and after `RESTART_BACKOFF_CEILING (5)` the
    // WorkloadLifecycle emits `Action::FinalizeFailed { terminal:
    // BackoffExhausted { attempts: 5 } }`.
    //
    // The kind is a Service on purpose. A Job is run-to-completion: its first
    // terminal row is a natural exit (`start_rules`'s `NaturalExit` arm runs
    // before the restart budget is consulted), so a Job whose start is
    // rejected finalises `Failed { exit_code: Some(0) }` on its first row and
    // never spends a restart budget into `BackoffExhausted`. This test has
    // always run the Service path (the fixture it replaced wrote no kind row,
    // which reads as a Service); the declaration now names that kind.
    let service = Service::from_submit(ServiceSpecInput {
        id: "backoff-exhaust".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(50),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/nonexistent/binary".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_string() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
    .expect("valid service spec");
    declare_workload(&*state.store, &WorkloadIntent::Service(service.clone())).await;

    let target = TargetResource::new("workload/backoff-exhaust").expect("valid target");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle").expect("valid name");
    let now = Instant::now();
    let deadline = now + Duration::from_secs(120);

    // Drive convergence until an alloc row carries a terminal claim.
    // The WorkloadLifecycle needs ceiling+1 ticks (5 failed starts + 1 to
    // emit FinalizeFailed) plus headroom for backoff timer ticks.
    let mut terminal_row = None;
    for tick_n in 0..200_u64 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            now + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            guest_network.owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = state.obs.alloc_status_rows().await.expect("read rows");
        if let Some(row) = rows.iter().find(|r| {
            r.workload_id == service.id
                && matches!(r.terminal, Some(TerminalCondition::BackoffExhausted { .. }))
        }) {
            terminal_row = Some(row.clone());
            break;
        }
    }

    let row = terminal_row.expect(
        "WorkloadLifecycle must produce an AllocStatusRow with terminal = BackoffExhausted within 200 ticks",
    );

    // AC #1 / AC #7 — durable surface carries the terminal claim.
    let row_terminal = row.terminal.clone();
    assert!(
        matches!(row_terminal, Some(TerminalCondition::BackoffExhausted { .. })),
        "AllocStatusRow.terminal must be Some(BackoffExhausted), got {row_terminal:?}",
    );

    // AC #1 / AC #7 — broadcast surface carries byte-equal terminal
    // (constructed in the same dispatch call frame).
    let events = drain(&mut rx);
    let backoff_event = events.iter().find(|ev| {
        ev.alloc_id == row.alloc_id
            && matches!(ev.terminal, Some(TerminalCondition::BackoffExhausted { .. }))
    });
    let event = backoff_event.expect(
        "LifecycleEvent.terminal must carry BackoffExhausted on the same dispatch as the row",
    );

    assert_eq!(
        row.terminal, event.terminal,
        "AllocStatusRow.terminal and LifecycleEvent.terminal must be byte-equal — \
         both surfaces are written from the same Action.terminal in the same call frame",
    );
}

// ---------------------------------------------------------------------------
// AC #8 — terminal_stopped_appears_on_both_surfaces
// ---------------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn terminal_stopped_appears_on_both_surfaces() {
    let tmp = TempDir::new().expect("tempdir");
    let (state, mut rx, sim_clock, guest_network) = bootstrap_async(&tmp, false).await;

    let ticker_clock = sim_clock.clone();
    let _ticker = tokio::spawn(async move {
        loop {
            ticker_clock.tick(Duration::from_millis(100));
            tokio::task::yield_now().await;
        }
    });

    // Distinct workload_id so cgroup scope name does not collide with
    // sibling tests under nextest.
    let job = Job::from_submit(JobSpecInput {
        id: "term-stop".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/sleep".to_string(),
            args: vec!["3600".to_string()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .expect("valid job spec");
    declare_workload(&*state.store, &WorkloadIntent::Job(job.clone())).await;

    let target = TargetResource::new("workload/term-stop").expect("valid target");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle").expect("valid name");
    let now = Instant::now();
    let deadline = now + Duration::from_secs(120);

    // Drive until Running.
    let mut converged_running = false;
    for tick_n in 0..30_u64 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            now + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            guest_network.owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = state.obs.alloc_status_rows().await.expect("read rows");
        if rows.iter().any(|r| r.state == AllocState::Running) {
            converged_running = true;
            break;
        }
    }
    assert!(converged_running, "must reach Running before issuing stop");

    // Issue operator stop.
    let stop_key = IntentKey::for_workload_stop(&job.id);
    state.store.put(stop_key.as_bytes(), b"").await.expect("put stop intent");

    // Drain any pre-stop events; we only care about events from this
    // point forward (operator-stop terminal events).
    let _pre_stop = drain(&mut rx);

    // Drive convergence again — alloc must transition to Terminated
    // and the row + event must carry terminal=Stopped{by:Operator}.
    let mut terminal_row = None;
    for tick_n in 30..120_u64 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            now + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            guest_network.owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = state.obs.alloc_status_rows().await.expect("read rows");
        if let Some(row) = rows.iter().find(|r| {
            r.workload_id == job.id
                && r.state == AllocState::Terminated
                && matches!(
                    r.terminal,
                    Some(TerminalCondition::Stopped { by: StoppedBy::Operator })
                )
        }) {
            terminal_row = Some(row.clone());
            break;
        }
    }

    let row = terminal_row
        .expect("operator stop must produce a Terminated row with terminal=Stopped{Operator}");

    let events = drain(&mut rx);
    let stop_event = events.iter().find(|ev| {
        ev.alloc_id == row.alloc_id
            && matches!(ev.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::Operator }))
    });
    let event = stop_event
        .expect("LifecycleEvent.terminal must carry Stopped{Operator} from the same dispatch");

    assert_eq!(
        row.terminal, event.terminal,
        "AllocStatusRow.terminal and LifecycleEvent.terminal must be byte-equal on stop",
    );
}

// ---------------------------------------------------------------------------
// AC #9 — non_terminal_transitions_emit_none
// ---------------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn non_terminal_transitions_emit_none() {
    let tmp = TempDir::new().expect("tempdir");
    let (state, mut rx, sim_clock, guest_network) = bootstrap_async(&tmp, false).await;

    let ticker_clock = sim_clock.clone();
    let _ticker = tokio::spawn(async move {
        loop {
            ticker_clock.tick(Duration::from_millis(100));
            tokio::task::yield_now().await;
        }
    });

    // Distinct workload_id; long-running /bin/sleep so we observe the
    // Pending → Running transition and stop early before any restart
    // budget would be consumed.
    let job = Job::from_submit(JobSpecInput {
        id: "non-term".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/sleep".to_string(),
            args: vec!["3600".to_string()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .expect("valid job spec");
    declare_workload(&*state.store, &WorkloadIntent::Job(job.clone())).await;

    let target = TargetResource::new("workload/non-term").expect("valid target");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle").expect("valid name");
    let now = Instant::now();
    let deadline = now + Duration::from_secs(60);

    // Drive until Running, then stop early.
    let mut converged_running = false;
    for tick_n in 0..30_u64 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            now + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            guest_network.owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = state.obs.alloc_status_rows().await.expect("read rows");
        if rows.iter().any(|r| r.state == AllocState::Running) {
            converged_running = true;
            break;
        }
    }
    assert!(converged_running, "must reach Running");

    // Every emitted event up to this point must carry terminal=None.
    let events = drain(&mut rx);
    assert!(!events.is_empty(), "at least one LifecycleEvent must have been emitted");
    for ev in &events {
        assert_eq!(
            ev.terminal, None,
            "non-terminal LifecycleEvent must carry terminal=None, got {:?} for alloc {}",
            ev.terminal, ev.alloc_id,
        );
    }

    // Every observation row must also carry terminal=None.
    let rows = state.obs.alloc_status_rows().await.expect("read rows");
    for row in &rows {
        assert_eq!(
            row.terminal, None,
            "non-terminal AllocStatusRow must carry terminal=None, got {:?} for alloc {}",
            row.terminal, row.alloc_id,
        );
    }
}
