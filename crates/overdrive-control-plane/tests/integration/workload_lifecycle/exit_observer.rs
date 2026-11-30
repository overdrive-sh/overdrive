//! Exit-observer consumer contract — observer behaviour given a
//! present prior `Running` row.
//!
//! Every scenario in this file drives the alloc to `Running` via
//! `drive_to_first_running` BEFORE injecting an `ExitEvent` through
//! `SimDriver::inject_exit_after`, so each test exercises the observer
//! against a present prior row. With Solution 1' (oneshot-gated watcher
//! emission) landed in steps 01-02 / 01-03 of
//! `fix-exit-observer-running-gate`, the watcher cannot emit an
//! `ExitEvent` before `obs.write(Running)` has committed — so the
//! `RetryOutcome::NoPriorRow` arm at `exit_observer.rs::handle_exit_event`
//! is structurally unreachable from production. The producer-ordering
//! race the predecessor RCA flagged is now defended directly by the
//! sibling `exit_observer_running_gate.rs` (step 01-01) and degraded-path
//! sibling `degraded_escalation_still_fires_running_gate` (step 01-03).
//!
//! Step 01-04 triage: every existing scenario in this file was
//! classified KEEP — each one is already shaped to test the observer's
//! receiver contract given a present prior row, so no producer-ordering
//! `NoPriorRow` scenarios needed to be deleted. See the step-01-04
//! commit message for the per-scenario classification rationale.
//!
//! Portable across Linux/macOS — `SimDriver` does not require a real
//! kernel — so this file gates only on `#[cfg(feature =
//! "integration-tests")]` (no `target_os = "linux"`).

#![allow(clippy::large_futures)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::sync::Arc;
use std::time::{Duration, Instant};

use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::reconciler_runtime::{
    ReconcilerRuntime, run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::aggregate::{DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput};
use overdrive_core::guest_network::GuestNetworkExecSupervisor;
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::traits::driver::{AllocationHandle, Driver, DriverType, ExitEvent, ExitKind};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, ObservationStore};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

// The crate path below is the load-bearing GREEN-step landing zone:
// the worker subsystem `exit_observer::spawn` is what consumes
// `ExitEvent`s from the driver and writes `Failed`/`Terminated` rows
// into obs. Step 01-02 will publish it under this exact path.
use overdrive_control_plane::worker::exit_observer;
use overdrive_testing::overdrive_test;

// -----------------------------------------------------------------------
// Helpers — duplicated per the convention in `submit_to_running.rs` /
// `crash_recovery.rs` (each scenario file is self-contained). Builds a
// fully-wired AppState whose convergence loop is driven by `SimDriver`,
// while keeping a typed `Arc<SimDriver>` handle for `inject_exit_after`.
// -----------------------------------------------------------------------

struct Harness {
    seam_owner: Arc<SimSharedGuestNetworkOwner>,
    _seam_supervisor: Arc<GuestNetworkExecSupervisor>,
    state: AppState,
    sim_driver: Arc<SimDriver>,
    target: TargetResource,
    alloc_id: AllocationId,
    /// Shared with `sim_driver` so the background `_ticker` task
    /// advances logical time past `inject_exit_after`'s deadline.
    /// Per `.claude/rules/development.md` § "Production code is not
    /// shaped by simulation": `SimClock::sleep` parks until the
    /// harness ticks; `inject_exit_after`'s spawned task is no
    /// exception. Held on the harness so a future test that wants
    /// fine-grained tick control can read it; not currently consumed
    /// by any test body.
    #[allow(dead_code)]
    sim_clock: Arc<SimClock>,
    /// Background ticker task that advances `sim_clock` continuously
    /// so `inject_exit_after` deadlines fire promptly. Held in the
    /// harness so it lives for the duration of the test; dropped at
    /// test exit. Held by binding (not `_`-prefixed) so clippy's
    /// `used_underscore_binding` is satisfied while we keep the
    /// `JoinHandle` alive — dropping it cancels the spawned task.
    #[allow(dead_code)]
    ticker_handle: tokio::task::JoinHandle<()>,
}

async fn build_harness(tmp: &TempDir) -> Harness {
    let mut runtime =
        ReconcilerRuntime::new_with_redb_view_store_for_test(tmp.path()).expect("runtime");
    runtime.register(noop_heartbeat()).await.expect("register noop");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");

    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
    let node_id = NodeId::new("local").expect("node id");
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(node_id.clone(), 0));
    // SimDriver is the deterministic exit-event source under DST. The
    // production `ExecDriver` has its own watcher per RCA §Approved fix
    // items 1-3; the SimDriver injection API mirrors it for test code.
    // Share the SimClock with the harness so the test can drive
    // logical time past `inject_exit_after`'s deadline.
    let sim_clock = Arc::new(SimClock::new());
    let sim_driver = Arc::new(SimDriver::with_clock(DriverType::Vm, sim_clock.clone()));
    let driver: Arc<dyn Driver> = sim_driver.clone();

    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let (seam_owner, seam_gate, seam_supervisor) =
        crate::integration::vm_dispatch::converged_owner_and_open_gate().await;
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
        crate::integration::serve_ports::worker(),
        seam_owner.clone(),
        seam_gate.clone(),
        crate::integration::serve_ports::pool(),
        false,
    );
    crate::integration::vm_dispatch::start_shared_mtls_owner(&state).await;

    // Spawn the worker-side exit observer. Step 01-02 wires this into
    // `run_server_with_obs_and_driver`; tests construct it directly so
    // the assertion surface is unambiguous about which subsystem wrote
    // the obs row. The signature below is the GREEN landing zone — the
    // exact parameter list may evolve, but the test author's view is:
    // "give me the obs sink and the driver's exit-event source, and
    // you'll write classified rows for me."
    exit_observer::spawn(
        state.obs.clone(),
        state
            .drivers
            .get(overdrive_core::traits::driver::DriverType::Vm)
            .cloned()
            .expect("registry has an Exec entry"),
        state.lifecycle_events.clone(),
        sim_clock.clone(),
    );

    let job = Job::from_submit(JobSpecInput {
        id: "exitobs".to_string(),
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
    let archived = overdrive_core::aggregate::WorkloadIntent::Job(job.clone())
        .archive_for_store()
        .expect("rkyv archive");
    let key = IntentKey::for_workload(&job.id);
    state.store.put(key.as_bytes(), archived.as_ref()).await.expect("put job");

    let target = TargetResource::new("workload/exitobs").expect("valid target");
    // Phase 1 alloc id derivation per ADR-0023 — `alloc-{workload_id}-0`.
    let alloc_id = AllocationId::new("alloc-exitobs-0").expect("alloc id");

    // Background ticker: advances logical time so any
    // `clock.sleep(...)` parked inside `SimDriver::inject_exit_after`
    // wakes promptly. The test never drops this handle until the
    // harness itself is dropped at end-of-test.
    let ticker_clock = sim_clock.clone();
    let ticker_handle = tokio::spawn(async move {
        loop {
            ticker_clock.tick(Duration::from_millis(50));
            tokio::task::yield_now().await;
        }
    });

    Harness {
        seam_owner,
        _seam_supervisor: seam_supervisor,
        state,
        sim_driver,
        target,
        alloc_id,
        sim_clock,
        ticker_handle,
    }
}

async fn drive_to_first_running(h: &Harness, start: Instant) -> AllocStatusRow {
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let deadline = start + Duration::from_secs(120);
    let mut tick_n = 0_u64;
    let mut running: Option<AllocStatusRow> = None;
    while tick_n < 30 && running.is_none() {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &h.state,
            &workload_lifecycle_name,
            &h.target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            h.seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = h.state.obs.alloc_status_rows().await.expect("read rows");
        running = rows.into_iter().find(|r| r.state == AllocState::Running);
        tick_n += 1;
    }
    running.expect("alloc must reach Running")
}

async fn drive_ticks(h: &Harness, start: Instant, range: std::ops::Range<u64>) {
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let deadline = start + Duration::from_secs(120);
    for tick_n in range {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &h.state,
            &workload_lifecycle_name,
            &h.target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            h.seam_owner.as_ref(),
        )
        .await
        .expect("tick");
    }
}

// -----------------------------------------------------------------------
// Test 1 — simulated crash writes Failed within budget.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn simulated_crash_writes_failed_to_obs_within_budget() {
    let tmp = TempDir::new().expect("tempdir");
    let h = build_harness(&tmp).await;
    let start = Instant::now();
    let prior_running_row = drive_to_first_running(&h, start).await;

    // Subscribe to the lifecycle event bus BEFORE injecting the
    // exit. The `Failed` row is transient under LWW: once the
    // observer writes it, the next tick's reconciler emits
    // `RestartAllocation` and the action shim writes a fresh
    // `Running` row at a higher counter, dominating the observer's
    // `Failed` and erasing it from the snapshot. The bus is the
    // permanent record of the transition — every consumer
    // (streaming `submit --watch`, metrics, audit) reads it instead
    // of the snapshot for transient state.
    //
    // The harness wires `exit_observer::spawn` against the same bus
    // the action shim emits on, so subscribers see ordered emissions
    // from both writers.
    let mut events = h.state.lifecycle_events.subscribe();

    // Drain any startup events emitted during `drive_to_first_running`
    // so the test only inspects post-injection emissions.
    while events.try_recv().is_ok() {}

    // Inject a non-zero exit (signal=None means it's a clean wait()
    // result, exit_code=Some(1) ⇒ Crashed classification).
    h.sim_driver.inject_exit_after(
        &h.alloc_id,
        Duration::from_millis(500),
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );

    // Drive ticks ONE AT A TIME and drain bus events between each.
    // The spawned `inject_exit_after` task fires during the tick's
    // awaits; the observer receives the event and broadcasts a
    // `LifecycleEvent { to: Failed }` after the obs write. The test
    // breaks as soon as that event arrives, BEFORE the next tick's
    // reconciler emits `RestartAllocation`.
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let deadline = start + Duration::from_secs(120);
    let mut found_failed_at: Option<String> = None;
    'outer: for tick_n in 30_u64..50 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &h.state,
            &workload_lifecycle_name,
            &h.target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            h.seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        // Yield so the spawned `inject_exit_after` task and the
        // observer task both get a chance to run before we drain
        // the bus. Under single-threaded tokio the inject task
        // double-yields (`SimClock::sleep` → `yield_now`, then
        // `mpsc::send`); the observer needs another scheduling
        // turn to drain the receiver, write obs, and broadcast.
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        while let Ok(ev) = events.try_recv() {
            if ev.alloc_id == h.alloc_id && ev.to == AllocStateWire::Failed {
                found_failed_at = Some(ev.at);
                break 'outer;
            }
        }
    }
    let at = found_failed_at.expect("watcher must emit Failed transition within 2s budget");
    // Strict LWW dominance: the Failed transition's counter must
    // strictly exceed the prior Running row's counter so observers
    // converge. The `at` field carries `counter@writer`.
    let counter: u64 = at
        .split_once('@')
        .and_then(|(c, _)| c.parse().ok())
        .expect("LifecycleEvent.at carries `counter@writer`");
    assert!(
        counter > prior_running_row.updated_at.counter,
        "Failed event counter ({counter}) must strictly dominate prior Running counter ({})",
        prior_running_row.updated_at.counter
    );
}

// -----------------------------------------------------------------------
// Test 2 — intentional stop classifies as Terminated, NOT Failed.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn simulated_intentional_stop_writes_terminated_to_obs() {
    let tmp = TempDir::new().expect("tempdir");
    let h = build_harness(&tmp).await;
    let start = Instant::now();
    let _prior_running_row = drive_to_first_running(&h, start).await;

    // Stop is operator-driven: the action shim calls Driver::stop with
    // an AllocationHandle whose alloc field matches `alloc_id`. The
    // intentional_stop flag propagates through the watcher.
    let handle = AllocationHandle { alloc: h.alloc_id.clone(), pid: None };
    h.state
        .drivers
        .get(overdrive_core::traits::driver::DriverType::Vm)
        .expect("registry has an Exec entry")
        .stop(&handle)
        .await
        .expect("driver stop");

    // Inject natural exit immediately AFTER stop — the watcher must
    // honour intentional_stop=true and classify as Terminated.
    h.sim_driver.inject_exit_after(&h.alloc_id, Duration::ZERO, ExitKind::CleanExit);

    drive_ticks(&h, start, 30_u64..50).await;

    let rows = h.state.obs.alloc_status_rows().await.expect("read rows");
    let terminated = rows
        .iter()
        .find(|r| r.state == AllocState::Terminated)
        .expect("post-stop natural exit must classify as Terminated");
    assert_eq!(terminated.state, AllocState::Terminated);
    // No Failed row should ever appear for this alloc — the
    // intentional_stop flag is the entire defense.
    assert!(
        !rows.iter().any(|r| matches!(r.state, AllocState::Failed)),
        "no Failed row may appear after operator-stop; intentional_stop discriminator failed"
    );
}

// -----------------------------------------------------------------------
// Test 3 — DST-shaped invariant: crashed alloc eventually leaves Running.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn crashed_alloc_eventually_reaches_non_running() {
    let tmp = TempDir::new().expect("tempdir");
    let h = build_harness(&tmp).await;
    let start = Instant::now();
    let prior = drive_to_first_running(&h, start).await;
    let prior_counter = prior.updated_at.counter;

    h.sim_driver.inject_exit_after(
        &h.alloc_id,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(137), signal: None },
    );

    // RESTART_BACKOFF_CEILING (5) × RESTART_BACKOFF_DURATION (1s) plus
    // slack at 100ms-per-tick cadence ≈ 60 ticks. Any value strictly
    // greater than prior_counter that resolves to Failed or fresh
    // Running is acceptable — what is forbidden is staying stuck at
    // the original Running row's counter.
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let deadline = start + Duration::from_secs(120);
    let mut left_running = false;
    for tick_n in 30_u64..90 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &h.state,
            &workload_lifecycle_name,
            &h.target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            h.seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = h.state.obs.alloc_status_rows().await.expect("read rows");
        let post = rows.iter().find(|r| r.alloc_id == h.alloc_id);
        if let Some(row) = post
            && row.updated_at.counter > prior_counter
            && (matches!(row.state, AllocState::Failed) || row.state == AllocState::Running)
        {
            left_running = true;
            break;
        }
    }
    assert!(
        left_running,
        "crashed alloc must reach Failed or fresh Running within 60 ticks; \
         stuck-at-Running is the bug this test defends"
    );
}

// -----------------------------------------------------------------------
// Test 4 — deterministic stop-vs-natural-exit race serialisation.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn intentional_stop_flag_serialises_with_natural_exit_race() {
    // Subcase A: stop FIRST, then natural exit. The watcher reads
    // intentional_stop=true and classifies as Terminated.
    {
        let tmp = TempDir::new().expect("tempdir");
        let h = build_harness(&tmp).await;
        let start = Instant::now();
        let _prior = drive_to_first_running(&h, start).await;

        let handle = AllocationHandle { alloc: h.alloc_id.clone(), pid: None };
        // Same logical tick: stop sets intentional_stop, exit fires.
        h.state
            .drivers
            .get(overdrive_core::traits::driver::DriverType::Vm)
            .expect("registry has an Exec entry")
            .stop(&handle)
            .await
            .expect("driver stop");
        h.sim_driver.inject_exit_after(
            &h.alloc_id,
            Duration::ZERO,
            ExitKind::Crashed { exit_code: Some(1), signal: None },
        );

        drive_ticks(&h, start, 30_u64..50).await;
        let rows = h.state.obs.alloc_status_rows().await.expect("read rows");
        assert!(
            rows.iter().any(|r| r.state == AllocState::Terminated),
            "operator-stop wins the race when stop precedes exit"
        );
        assert!(
            !rows.iter().any(|r| matches!(r.state, AllocState::Failed)),
            "no Failed row should appear when intentional_stop was set first"
        );
    }

    // Subcase B: natural exit FIRST, then stop. intentional_stop was
    // not yet set when the watcher read it — exit classifies as
    // Crashed → Failed. The post-hoc stop is idempotent.
    {
        let tmp = TempDir::new().expect("tempdir");
        let h = build_harness(&tmp).await;
        let start = Instant::now();
        let _prior = drive_to_first_running(&h, start).await;

        // Subscribe BEFORE injection so we capture every transition
        // the observer broadcasts. Same rationale as test 1: under
        // LWW, the reconciler's restart immediately after Failed
        // erases the Failed row from the snapshot, so the lifecycle
        // bus is the only stable observation surface for transient
        // transitions.
        let mut events = h.state.lifecycle_events.subscribe();
        while events.try_recv().is_ok() {}

        h.sim_driver.inject_exit_after(
            &h.alloc_id,
            Duration::ZERO,
            ExitKind::Crashed { exit_code: Some(1), signal: None },
        );

        let workload_lifecycle_name =
            overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
                .expect("workload-lifecycle reconciler name");
        let deadline = start + Duration::from_secs(120);
        let mut saw_failed = false;
        'outer: for tick_n in 30_u64..50 {
            run_convergence_tick_with_guest_network_provisioner_for_test(
                &h.state,
                &workload_lifecycle_name,
                &h.target,
                start + Duration::from_millis(tick_n.saturating_mul(100)),
                tick_n,
                deadline,
                h.seam_owner.as_ref(),
            )
            .await
            .expect("tick");
            // Yield so the spawned inject task and the observer
            // both get a chance to run before draining the bus
            // (see `simulated_crash_writes_failed_to_obs_within_budget`).
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
            while let Ok(ev) = events.try_recv() {
                if ev.alloc_id == h.alloc_id && ev.to == AllocStateWire::Failed {
                    saw_failed = true;
                    break 'outer;
                }
            }
        }
        assert!(saw_failed, "natural exit before stop must classify as Failed (Crashed)");

        let handle = AllocationHandle { alloc: h.alloc_id.clone(), pid: None };
        let _ = h
            .state
            .drivers
            .get(overdrive_core::traits::driver::DriverType::Vm)
            .expect("registry has an Exec entry")
            .stop(&handle)
            .await; // idempotent
    }

    // Pin the ExitEvent type symbol — Step 01-02 lands the concrete
    // shape; the import alone is enough to make this a RED reference.
    let _ = std::any::type_name::<ExitEvent>();
}

// -----------------------------------------------------------------------
// Regression — exit-observer lifecycle `from` must reflect the prior
// state, not the new state.
//
// Defect: `build_lifecycle_event` set `from: to_wire` (new state) for
// both `from` and `to`, so every exit-observer transition arrived on
// the bus as `from == to` (e.g. `from: "failed", to: "failed"`).
// Operators streaming `submit` saw no state change information.
//
// Fix: read the prior row's state inside `handle_exit_event` and pass
// it to `build_lifecycle_event` as the `from` value, mirroring the
// `action_shim::build_lifecycle_event` pattern.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn exit_observer_lifecycle_from_reflects_prior_running_state() {
    let tmp = TempDir::new().expect("tempdir");
    let h = build_harness(&tmp).await;
    h.state.mtls_worker.start_shared_owner().await.expect("the fixture's shared mTLS owner starts");
    let start = Instant::now();
    // Drive to Running so the prior row exists before the crash.
    let _prior = drive_to_first_running(&h, start).await;

    let mut events = h.state.lifecycle_events.subscribe();
    // Drain any startup events so only post-injection emissions are inspected.
    while events.try_recv().is_ok() {}

    // Inject a crash — the observer must emit from: Running, to: Failed.
    h.sim_driver.inject_exit_after(
        &h.alloc_id,
        Duration::from_millis(500),
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );

    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let deadline = start + Duration::from_secs(120);
    let mut found_ev = None;
    'outer: for tick_n in 30_u64..50 {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &h.state,
            &workload_lifecycle_name,
            &h.target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            h.seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        while let Ok(ev) = events.try_recv() {
            if ev.alloc_id == h.alloc_id && ev.to == AllocStateWire::Failed {
                found_ev = Some(ev);
                break 'outer;
            }
        }
    }
    let ev = found_ev.expect("must observe Failed transition within budget");
    assert_eq!(
        ev.from,
        AllocStateWire::Running,
        "exit-observer from must reflect prior Running state, not the new Failed state \
         (regression guard for build_lifecycle_event from==to bug)"
    );
    assert_eq!(ev.to, AllocStateWire::Failed);
    h.state.mtls_worker.shutdown_owner().await.expect("the fixture's shared mTLS owner shuts down");
}

// -----------------------------------------------------------------------
// ADR-0084 §5 single-cut migration — the exit observer WRITES the Failed
// `AllocStatusRow` and broadcasts the `LifecycleEvent`, but NO LONGER names
// its consumers. The three current `alloc_status` consumers
// (`workload-lifecycle`, `service-lifecycle`, `svid-lifecycle`) are woken
// declaratively by the interest router's fan-out on the accepted write
// (S-266-10) — no producer-push here. `workload-lifecycle` and
// `svid-lifecycle` declare `interests() = &[ObservationRowKind::AllocStatus]`;
// `service-lifecycle` declares
// `interests() = &[ObservationRowKind::AllocStatus, ObservationRowKind::ProbeResult]`.
//
// This is the faithful rewrite of the deleted producer-push contract (the
// old `exit_observer` broker submits at `exit_observer.rs:234/254/295/320`).
// It wires the runtime via `spawn_with_runtime(Some(runtime), …)` — the SAME
// path production uses — and asserts BOTH halves of the cut: (retained) the
// Failed transition is broadcast, and (removed) the observer submits NOTHING
// to the broker on the observed exit.
// -----------------------------------------------------------------------

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[allow(clippy::too_many_lines)] // self-contained harness (runtime wired into the observer,
// exercising the SAME production path) + drive-to-Running + inject-exit + broadcast/broker
// inspection in one cohesive body; splitting it would obscure the single-cut contract.
async fn exit_observer_writes_failed_and_does_not_name_consumers_on_observed_exit() {
    let tmp = TempDir::new().expect("tempdir");

    let mut runtime =
        ReconcilerRuntime::new_with_redb_view_store_for_test(tmp.path()).expect("runtime");
    runtime.register(noop_heartbeat()).await.expect("register noop");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let runtime = Arc::new(runtime);

    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
    let node_id = NodeId::new("local").expect("node id");
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(node_id.clone(), 0));
    let sim_clock = Arc::new(SimClock::new());
    let sim_driver = Arc::new(SimDriver::with_clock(DriverType::Vm, sim_clock.clone()));
    let driver: Arc<dyn Driver> = sim_driver.clone();

    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let (seam_owner, seam_gate, _seam_supervisor) =
        crate::integration::vm_dispatch::converged_owner_and_open_gate().await;
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::clone(&runtime),
        driver,
        sim_clock.clone(),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::integration::serve_ports::worker(),
        seam_owner.clone(),
        seam_gate.clone(),
        crate::integration::serve_ports::pool(),
        false,
    );
    crate::integration::vm_dispatch::start_shared_mtls_owner(&state).await;

    // Wire the runtime into the observer via the SAME production path
    // (`spawn_with_runtime(Some(runtime), …)`). After the single cut the
    // observer ignores the runtime — proving that EVEN WITH a runtime wired,
    // it submits nothing to the broker.
    exit_observer::spawn_with_runtime(
        state.obs.clone(),
        state
            .drivers
            .get(overdrive_core::traits::driver::DriverType::Vm)
            .cloned()
            .expect("registry has an Exec entry"),
        state.lifecycle_events.clone(),
        sim_clock.clone(),
        Some(Arc::clone(&runtime)),
        tokio_util::sync::CancellationToken::new(),
    );

    let job = Job::from_submit(JobSpecInput {
        id: "exitobs".to_string(),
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
    let archived = overdrive_core::aggregate::WorkloadIntent::Job(job.clone())
        .archive_for_store()
        .expect("rkyv archive");
    let key = IntentKey::for_workload(&job.id);
    state.store.put(key.as_bytes(), archived.as_ref()).await.expect("put job");

    let target = TargetResource::new("workload/exitobs").expect("valid target");
    let alloc_id = AllocationId::new("alloc-exitobs-0").expect("alloc id");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");

    // Background ticker so any `SimClock::sleep` parked inside
    // `inject_exit_after` wakes promptly.
    let ticker_clock = sim_clock.clone();
    let _ticker = tokio::spawn(async move {
        loop {
            ticker_clock.tick(Duration::from_millis(50));
            tokio::task::yield_now().await;
        }
    });

    let start = Instant::now();
    let deadline = start + Duration::from_secs(120);

    // Drive to Running.
    let mut tick_n = 0_u64;
    let mut running = false;
    while tick_n < 30 && !running {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        let rows = state.obs.alloc_status_rows().await.expect("read rows");
        running = rows.iter().any(|r| r.state == AllocState::Running);
        tick_n += 1;
    }
    assert!(running, "alloc must reach Running before the injected exit");

    // Subscribe to the lifecycle bus BEFORE injecting (the Failed row is
    // transient under LWW; the bus is its permanent record) and drain any
    // startup events.
    let mut events = state.lifecycle_events.subscribe();
    while events.try_recv().is_ok() {}

    // Drain any pending evals from the broker so the post-exit assertion
    // observes ONLY what the observer does (no manual poke) — which, after
    // the single cut, is NOTHING.
    {
        let mut broker = runtime.broker();
        while !broker
            .drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                std::time::Instant::now(),
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::MAX),
            )
            .is_empty()
        {}
    }

    // Inject a crash — the observer classifies it as Failed, WRITES the row,
    // and broadcasts the transition. It no longer names any consumer.
    sim_driver.inject_exit_after(
        &alloc_id,
        Duration::from_millis(500),
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );

    // Let the observer task observe the exit, write Failed, and broadcast —
    // WITHOUT calling run_convergence_tick_with_guest_network_provisioner_for_test (no manual broker poke). Drive
    // logical time via the ticker and yield repeatedly. Assert BOTH halves of
    // the cut: (retained) the Failed transition is broadcast, and (removed)
    // the observer submits NOTHING to the broker.
    let mut saw_failed_broadcast = false;
    let mut observer_broker_submits = 0_usize;
    'outer: for _ in 0..200 {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        // The observer no longer submits, so anything draining here is a
        // migration regression. Count non-consumingly (re-submit is a no-op
        // because there should be nothing to re-submit).
        let drained = {
            let mut broker = runtime.broker();
            broker.drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                std::time::Instant::now(),
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::MAX),
            )
        };
        observer_broker_submits += drained.len();
        while let Ok(ev) = events.try_recv() {
            if ev.alloc_id == alloc_id && ev.to == AllocStateWire::Failed {
                saw_failed_broadcast = true;
            }
        }
        if saw_failed_broadcast {
            break 'outer;
        }
    }

    // (retained) the exit observer still writes/broadcasts the Failed transition.
    assert!(
        saw_failed_broadcast,
        "the exit observer MUST still write the Failed AllocStatusRow and broadcast the \
         LifecycleEvent on an observed exit (retained behaviour after the single cut)",
    );
    // (removed) the exit observer names NO consumers — the four consumers are
    // woken by the interest router's fan-out (S-266-10), not by a producer-push
    // here. Even with the runtime wired via the production path, the broker
    // stays empty of observer submits.
    assert_eq!(
        observer_broker_submits, 0,
        "after the ADR-0084 §5 single cut the exit observer MUST NOT submit any Evaluation to \
         the broker — consumer-waking is the interest router's declarative fan-out, not a \
         producer-push here (got {observer_broker_submits} unexpected observer submit(s))",
    );
}
