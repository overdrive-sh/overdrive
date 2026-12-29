//! Step 01-01 / `fix-noop-self-reenqueue` — RED regression scaffold.
//!
//! Pins the §18 level-triggered re-enqueue gate's *semantic* contract:
//! `NoopHeartbeat::reconcile` returns `vec![Action::Noop]` to signal
//! "nothing to do this tick" (proof-of-life), and `action_shim::dispatch`
//! treats `Action::Noop` as a no-op. The runtime's `has_work` predicate
//! must therefore honour that semantic and NOT re-enqueue purely on
//! `!actions.is_empty()`. The current production code (line 256 of
//! `reconciler_runtime.rs`) does the syntactic check and self-re-enqueues
//! `(noop-heartbeat, target)` perpetually — see
//! `docs/feature/fix-noop-self-reenqueue/deliver/bugfix-rca.md`.
//!
//! This test is `#[ignore]`d in this commit so the lefthook pre-commit
//! gate stays green. Step 01-02 lands the predicate fix and removes the
//! `#[ignore]` to prove the RED → GREEN transition.
//!
//! Tier classification: **Tier 1 DST** per `.claude/rules/testing.md`.
//! Default unit lane (no `#![cfg(feature = "integration-tests")]`) per
//! the `tests/acceptance.rs` entrypoint header — this crate's acceptance
//! suite is in-process serde + sim-adapter only.

// `too_many_lines` on `run_one_tick_with_seeded_view`: the 01-06
// required-field AppState change (adds `ca` + `identity`) tipped this
// fixture-builder fn from 100 → 102 lines via two mechanical wiring
// args; the body is a single linear fixture-assembly with no decomposition
// to extract. Allow it at file scope for the fixture surface.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::too_many_lines)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::reconciler_runtime::{
    ReconcilerRuntime, run_convergence_tick,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{
    DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput, Service, WorkloadIntent,
    WorkloadKind,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::eval_broker::Evaluation;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

use overdrive_testing::placement;

placement!(host_pure);

/// Build an `AppState` whose runtime carries both production reconcilers
/// (`noop-heartbeat` and `workload-lifecycle`) — matching the `run_server`
/// boot path. The `SimClock` is held by the caller so the test can
/// advance logical time between ticks.
async fn build_converged_state(tmp: &TempDir, clock: Arc<SimClock>) -> AppState {
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let guest_owner = crate::acceptance::serve_ports::owner();
    overdrive_control_plane::guest_network::SharedGuestNetworkOwner::converge_shared(
        guest_owner.as_ref(),
    )
    .await
    .expect("the fixture's shared guest-network owner is converged");
    AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        clock,
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::acceptance::serve_ports::worker(),
        guest_owner,
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    )
}

async fn numeric_current_candidate(
    obs: &dyn ObservationStore,
    workload: &WorkloadId,
) -> Option<AllocationId> {
    obs.alloc_status_rows()
        .await
        .expect("read allocation candidates")
        .into_iter()
        .filter(|row| &row.workload_id == workload)
        .filter_map(|row| {
            let attempt = row.alloc_id.as_str().rsplit_once('-')?.1.parse::<u32>().ok()?;
            Some((attempt, row.alloc_id))
        })
        .max_by_key(|(attempt, _)| *attempt)
        .map(|(_, alloc_id)| alloc_id)
}

/// RED — drive the runtime convergence loop end-to-end against a fully
/// converged target. After the initial edge-triggered submit is drained
/// at tick 0, no further dispatches must occur for any reconciler whose
/// emitted actions are exclusively no-op sentinels.
///
/// With the bug present (production code at `reconciler_runtime.rs:256`
/// uses `!actions.is_empty()`): `noop-heartbeat` self-re-enqueues every
/// tick → `dispatched` reaches 10 and `queued` stays at 1.
///
/// With the fix landed: `dispatched == 1` (only the seed eval is drained)
/// and `queued == 0` (convergence is stable).
#[tokio::test]
async fn noop_heartbeat_against_converged_target_does_not_re_enqueue() {
    let tmp = TempDir::new().expect("tempdir");
    let clock = Arc::new(SimClock::new());
    let state = build_converged_state(&tmp, clock.clone()).await;

    // --- Preload IntentStore: one Job, replicas=1 (the converged
    //     desired state for `WorkloadLifecycle` against `workload/payments`).
    let job = Job::from_submit(JobSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .expect("valid job spec");
    declare_workload(&*state.store, &overdrive_core::aggregate::WorkloadIntent::Job(job.clone()))
        .await;

    // --- Preload ObservationStore: one Running alloc against the same
    //     job (so `WorkloadLifecycle::reconcile` sees `desired ≈ actual` and
    //     emits no actions, isolating the assertion to NoopHeartbeat).
    let writer = NodeId::new("local").expect("writer node id");
    let alloc_row = AllocStatusRow {
        alloc_id: AllocationId::new("alloc-payments-0").expect("valid alloc id"),
        workload_id: job.id.clone(),
        node_id: writer.clone(),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter: 1, writer: writer.clone() },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Running state carries fixed wall-clock.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    state
        .obs
        .write_alloc_lifecycle(
            alloc_row,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("seed Running alloc row");

    // --- Submit ONE evaluation. The convergence-tick loop in
    //     `lib.rs::run_server_with_obs_and_driver` drains the broker per
    //     tick and dispatches each drained Evaluation to exactly the
    //     reconciler named in `eval.reconciler` against the eval's
    //     target — N entries collapse to N dispatches per distinct
    //     `(reconciler, target)` key, per whitepaper §18 / ADR-0013 §8.
    let target = TargetResource::new("workload/payments").expect("valid target");
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );

    // --- Drive 10 convergence ticks. Logical time is advanced by 100ms
    //     between ticks via `SimClock::tick` so the per-tick `now` and
    //     `deadline` snapshots remain monotonic and reproducible.
    for tick_n in 0..10_u64 {
        let now = clock.now();
        let deadline = now + Duration::from_millis(100);
        // Drop the MutexGuard before any `.await` per
        // `.claude/rules/development.md` § Concurrency & async.
        let pending = {
            let mut broker = state.runtime.broker();
            broker.drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                now,
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
            )
        };
        for (eval, _) in pending {
            run_convergence_tick(&state, &eval.reconciler, &eval.target, now, tick_n, deadline)
                .await
                .expect("convergence tick succeeds");
        }
        clock.tick(Duration::from_millis(100));
    }

    // --- Assertion 1 (kills the bug): only the seed eval was drained.
    let counters = state.runtime.broker().counters();
    assert_eq!(
        counters.dispatched, 1,
        "noop-heartbeat against a converged target must not self-re-enqueue; \
         expected dispatched == 1, got {}",
        counters.dispatched
    );

    // --- Assertion 2 (kills the inverted-predicate mutation
    //     `!actions.iter().any(...)`): convergence is stable.
    assert_eq!(
        counters.queued, 0,
        "convergence must complete with no pending evaluations; got {}",
        counters.queued
    );
}

// ---------------------------------------------------------------------------
// fix-eval-reconciler-discarded — RED regression scaffold (Step 01-01).
//
// Pins the dispatch-routing contract that lives at
// `reconciler_runtime.rs::run_convergence_tick`: a drained
// `Evaluation { reconciler, target }` MUST dispatch ONLY the named
// reconciler against the target — not fan out across every registered
// reconciler. The current production loop (`for name in &registered`)
// ignores `eval.reconciler` entirely, so a single eval submitted at
// `(workload-lifecycle, workload/payments)` causes BOTH `WorkloadLifecycle::hydrate_desired`
// AND `NoopHeartbeat::hydrate_desired` to read from the IntentStore — see
// `docs/feature/fix-eval-reconciler-discarded/deliver/bugfix-rca.md` §Defect.
//
// This test is written against the POST-FIX `run_convergence_tick`
// signature (`run_convergence_tick(state, reconciler_name, target, ...)`),
// so it WILL NOT COMPILE against current main — that compile failure IS
// the RED proof per `.claude/rules/testing.md` § "RED scaffolds and
// intentionally-failing commits". The `#[ignore]` attribute only skips
// runtime; cargo check still catches the arity mismatch, which is why
// this commit must land via `git commit --no-verify`.
//
// Step 01-02 lands the production fix in `run_convergence_tick`,
// updates the lib.rs caller and the cascade test sites, and removes
// the `#[ignore]` — the test transitions un-compiled-and-ignored →
// compiled-and-passing in one cohesive commit.
// ---------------------------------------------------------------------------

/// RED — drives the runtime convergence loop with a single
/// `Evaluation { reconciler: workload-lifecycle, target: workload/payments }` and
/// asserts that ONLY `WorkloadLifecycle` is dispatched against the target.
///
/// Counting strategy: the broker's `dispatched` counter is bumped
/// once per `run_convergence_tick` invocation. Submitting one
/// evaluation and asserting `dispatched == 1` distinguishes the
/// pre-fix fan-out (every registered reconciler runs against the
/// target → `dispatched ≥ 2`) from the post-fix dispatch (only the
/// named reconciler runs → `dispatched == 1`).
///
/// Note (May 2026, runtime Eq-diff additive extension per ADR-0035
/// §1): an earlier version of this test additionally asserted on
/// `loaded_workload_lifecycle_views_for_test(...).contains_key(target)`
/// as a secondary witness. Under Eq-diff that side-effect is no
/// longer reliable: a converged-Running target produces a `next_view`
/// equal to the in-memory `default()`, so the runtime correctly
/// elides the in-memory insert. The dispatched counter remains the
/// load-bearing assertion.
///
/// Written against the post-fix `run_convergence_tick(state,
/// reconciler_name, target, now, tick_n, deadline)` signature — the
/// arity mismatch against current main is the proof-of-RED.
#[tokio::test]
async fn eval_dispatch_runs_only_the_named_reconciler() {
    let tmp = TempDir::new().expect("tempdir");
    let clock = Arc::new(SimClock::new());

    // --- Build a converged AppState (same fixture shape as the test
    //     above; both reconcilers registered).
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");

    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        clock.clone(),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::acceptance::serve_ports::worker(),
        crate::acceptance::serve_ports::owner(),
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    );

    // --- Preload IntentStore with one converged Job (replicas=1).
    let job = Job::from_submit(JobSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .expect("valid job spec");
    declare_workload(&*state.store, &overdrive_core::aggregate::WorkloadIntent::Job(job.clone()))
        .await;

    // --- Preload ObservationStore: one Running alloc against the same
    //     job so `WorkloadLifecycle::reconcile` sees `desired ≈ actual` and
    //     emits no actions — keeps the assertion focused on the
    //     dispatch-routing defect rather than convergence work.
    let writer = NodeId::new("local").expect("writer node id");
    let alloc_row = AllocStatusRow {
        alloc_id: AllocationId::new("alloc-payments-0").expect("valid alloc id"),
        workload_id: job.id.clone(),
        node_id: writer.clone(),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter: 1, writer: writer.clone() },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Running state carries fixed wall-clock.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    state
        .obs
        .write_alloc_lifecycle(
            alloc_row,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("seed Running alloc row");

    // --- Submit ONE evaluation naming `workload-lifecycle` only.
    let target = TargetResource::new("workload/payments").expect("valid target");
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );

    // --- Drain and dispatch using the POST-FIX call shape. The
    //     compile error against current main is the RED proof: the
    //     present-day `run_convergence_tick` takes `(&state, &target,
    //     now, tick_n, deadline)` — this call site adds
    //     `&eval.reconciler` as the second arg and won't compile until
    //     the production fix in 01-02 lands the matching signature.
    let now = clock.now();
    let deadline = now + Duration::from_millis(100);
    let tick_n = 0_u64;
    let pending = {
        let mut broker = state.runtime.broker();
        broker.drain_pending(
            usize::MAX,
            &std::collections::BTreeSet::new(),
            now,
            overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
        )
    };
    for (eval, _) in pending {
        let _ = run_convergence_tick(&state, &eval.reconciler, &eval.target, now, tick_n, deadline)
            .await;
    }

    // --- Assertion (kills the bugged behaviour): only `workload-lifecycle`
    //     ran against `workload/payments`. The broker's `dispatched`
    //     counter is bumped once per `run_convergence_tick`: pre-fix
    //     the dispatch loop runs every registered reconciler against
    //     the target, so for one submitted eval the counter would be
    //     ≥ 2 (`WorkloadLifecycle` AND `NoopHeartbeat`); post-fix only the
    //     named reconciler runs and the counter is exactly one.
    //
    //     The runtime's `loaded_workload_lifecycle_views_for_test` is no
    //     longer a reliable side-effect witness here — see the
    //     test's docstring "Note (May 2026, runtime Eq-diff additive
    //     extension per ADR-0035 §1)" for the rationale. We still
    //     check the WorkloadLifecycle map exists (sanity: the reconciler
    //     was registered), but do NOT check `contains_key(&target)`
    //     because a converged-Running target yields
    //     `next_view == default()` and the runtime elides the
    //     in-memory insert.
    let workload_lifecycle_name = ReconcilerName::new("workload-lifecycle").expect("name");
    let _jl_views = state
        .runtime
        .loaded_workload_lifecycle_views_for_test(&workload_lifecycle_name)
        .expect("workload-lifecycle map present after register");
    // Broker dispatched counter: pre-fix would be ≥ 2 (both reconcilers
    // ran); post-fix is exactly 1 (the named reconciler only).
    assert_eq!(
        state.runtime.broker().counters().dispatched,
        1,
        "expected exactly one dispatch per submitted evaluation — \
         pre-fix value ≥ 2 indicates fan-out across both reconcilers"
    );
}

// ---------------------------------------------------------------------------
// fix-stop-branch-backoff-pending — RED regression scaffold (Step 01-01).
//
// Pins the §18 *Level-triggered inside the reconciler* contract for the
// Stop branch of `WorkloadLifecycle::reconcile`: when a stop intent arrives
// while the only alloc is `Failed` mid-restart-backoff
// (`view.last_failure_seen_at` populated, `view.restart_counts < CEILING`),
// the reconciler must clear the transitional view state — otherwise
// `view_has_backoff_pending` keeps `has_work = true` and the broker
// self-re-enqueues every tick until the ceiling is reached
// (~5 s hot spin per the RCA at
// `docs/feature/fix-stop-branch-backoff-pending/deliver/rca.md`).
//
// Pre-fix (current `main`):
//   - Stop branch returns `(stop_actions, view.clone())`. With no
//     Running allocs, `stop_actions` is empty BUT
//     `view.last_failure_seen_at` still names the Failed alloc and
//     `restart_counts < CEILING` ⇒ `view_has_backoff_pending` returns
//     `true` ⇒ `has_work = true` ⇒ re-enqueue. Every subsequent tick
//     repeats — the eval is in the pending set every time the broker
//     is drained.
//   - Observable symptom on this fixture: across 10 ticks after the
//     stop intent is written, `dispatched` advances by ≥5 (the per-alloc
//     `RESTART_BACKOFF_CEILING` budget — see memory note 38682) and
//     `queued` stays at 1.
//
// Post-fix (the GREEN edit at step 01-02 in
// `crates/overdrive-core/src/reconciler.rs:1019-1027`):
//   - Stop branch clears `last_failure_seen_at` when
//     `stop_actions.is_empty()`, so the first post-stop tick sees
//     `view_has_backoff_pending = false`, `has_work = false`, no
//     re-enqueue. The broker drains and stays empty.
//
// This test is `#[ignore]`d in this commit so the lefthook
// pre-commit gate (`nextest-affected`) stays green between the RED
// scaffold commit and the GREEN fix commit. Step 01-02 lands the
// reconciler edit and removes the `#[ignore]` in the same commit; the
// test transitions skipped → executed-and-passing as the proof of the
// RED → GREEN flip.
//
// Tier classification: **Tier 1 DST** per `.claude/rules/testing.md`.
// Default unit lane (in-process sim adapters only).
// ---------------------------------------------------------------------------

/// RED — drives the runtime convergence loop through the
/// Failed-mid-backoff → Stop sequence and asserts the broker drains
/// after the stop intent lands.
///
/// Sequence:
///   1. Build sim `AppState`. `SimDriver` is configured to reject every
///      `start()` with `DriverError::StartRejected` so the alloc
///      transitions to `AllocState::Failed` on the first tick.
///   2. Submit the job intent and one `Evaluation { reconciler:
///      "workload-lifecycle", target: "workload/payments" }`.
///   3. Drive ticks until the cached view records the alloc's
///      `last_failure_seen_at` observation and `restart_counts == 1` —
///      proof that the reconciler emitted exactly one Restart action and
///      then sat back on the backoff. (We do NOT advance logical time
///      far enough to elapse the 1-second per-attempt backoff window;
///      this is the load-bearing precondition — the alloc is Failed
///      AND mid-backoff when the stop arrives.)
///   4. Submit the stop intent (`IntentKey::for_workload_stop(<id>)`) and
///      capture `dispatched` at this moment.
///   5. Drive 10 more convergence ticks.
///   6. Assert: `queued == 0` (broker drained); `dispatched -
///      dispatched_at_stop_submit <= 2` (the stop converges in 1-2
///      ticks; pre-fix this hits ≥5 from the `RESTART_BACKOFF_CEILING`
///      hot spin).
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
// DST harness setup (build sim AppState, preload IntentStore, drive warm-up
// ticks until Failed-mid-backoff state, submit stop intent, drive post-stop
// ticks, assert) is necessarily long; splitting would obscure the scenario
// shape and force shared-mutable-fixture indirection.
#[allow(clippy::too_many_lines)]
async fn stop_after_failed_alloc_drains_broker() {
    let tmp = TempDir::new().expect("tempdir");
    let clock = Arc::new(SimClock::new());
    let (seam_owner, seam_gate, _seam_supervisor) =
        crate::acceptance::vm_dispatch::converged_owner_and_open_gate().await;

    // --- Build AppState. Reject starts so the action shim writes
    //     `AllocState::Failed` and the reconciler enters the
    //     restart-with-backoff branch.
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    let driver: Arc<dyn Driver> =
        Arc::new(SimDriver::new(DriverType::Vm).fail_on_start_with("binary not found".to_string()));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        clock.clone(),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::acceptance::serve_ports::worker(),
        seam_owner.clone(),
        seam_gate.clone(),
        crate::acceptance::serve_ports::pool(),
        false,
    );
    crate::acceptance::vm_dispatch::start_shared_mtls_owner(&state).await;

    // --- Preload IntentStore: one Job. The driver will reject its
    //     start, the action shim writes `AllocState::Failed`, the
    //     reconciler emits one `RestartAllocation` then sits on the
    //     1-second backoff (`RESTART_BACKOFF_DURATION`).
    let service = Service::from_submit(ServiceSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/does/not/exist".to_string(),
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

    // The workload is declared as a Service: a Service restarts a failed
    // alloc, which is the Failed-mid-backoff behaviour the warm-up below
    // depends on (a Job would natural-exit to FinalizeFailed instead of
    // RestartAllocation, and `restart_counts` would never increment).
    // Post GAP-9 each Service-kind RestartAllocation also dual-emits a
    // bounded `service-lifecycle` EnqueueEvaluation (Shape C); assertion
    // 2 below accounts for that bounded extra dispatch.

    // --- Submit the seed evaluation.
    let target = TargetResource::new("workload/payments").expect("valid target");
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );

    // --- Drive convergence until the view records the alloc's
    //     backoff deadline AND `restart_counts == 1`. We bound the
    //     loop at 30 ticks (>> than the 2-3 we expect — first tick
    //     emits StartAllocation, action shim writes Failed; second
    //     tick emits RestartAllocation, restart_counts becomes 1,
    //     deadline written; third tick sits on the backoff and
    //     re-enqueues).
    //
    //     Logical time advances by 100 ms per tick — well below
    //     `RESTART_BACKOFF_DURATION = 1 s`, so the alloc stays
    //     mid-backoff for the rest of the test.
    let setup_target = target.clone();
    let workload_id = service.id.clone();
    let mut warm_up_ticks = 0_u64;
    while warm_up_ticks < 30 {
        let now = clock.now();
        let deadline = now + Duration::from_millis(100);
        let pending = {
            let mut broker = state.runtime.broker();
            broker.drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                now,
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
            )
        };
        for (eval, _) in pending {
            run_convergence_tick_with_guest_network_provisioner_for_test(
                &state,
                &eval.reconciler,
                &eval.target,
                now,
                warm_up_ticks,
                deadline,
                seam_owner.as_ref(),
            )
            .await
            .expect("convergence tick succeeds");
        }
        clock.tick(Duration::from_millis(100));
        warm_up_ticks += 1;

        // Check whether the cached view shows the desired
        // Failed-mid-backoff state.
        let view = state.runtime.view_for_workload_lifecycle(&setup_target);
        let Some(candidate) = numeric_current_candidate(state.obs.as_ref(), &workload_id).await
        else {
            continue;
        };
        let count = view.restart_counts.get(&candidate).copied().unwrap_or(0);
        let has_deadline = view.last_failure_seen_at.contains_key(&candidate);
        if count >= 1 && has_deadline {
            break;
        }
    }
    assert!(
        warm_up_ticks < 30,
        "warm-up failed to reach Failed-mid-backoff state within 30 ticks; \
         test fixture is misconfigured (broker should self-re-enqueue \
         under both pre-fix and post-fix code while restart_counts \
         < CEILING and now < deadline)",
    );

    // --- Snapshot dispatched counter at the moment the stop intent
    //     is submitted. This isolates the stop-branch behaviour from
    //     the warm-up dispatch traffic.
    let dispatched_at_stop_submit = state.runtime.broker().counters().dispatched;

    // --- Submit the stop intent. Per ADR-0027, presence of the key
    //     is the signal — value is opaque (the runtime probes
    //     `state.store.get(stop_key.as_bytes())` and treats `Some(_)`
    //     as "stop intended"). A single zero byte is sufficient.
    let stop_key = IntentKey::for_workload_stop(&workload_id);
    state.store.put(stop_key.as_bytes(), &[0u8]).await.expect("put stop intent");

    // --- Re-submit the evaluation so the next tick re-evaluates the
    //     target with the new stop signal in scope. This mirrors what
    //     the production handler does on a stop submission.
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );

    // --- Drive 10 convergence ticks. Logical time still advances by
    //     100 ms per tick — well under `RESTART_BACKOFF_DURATION`. The
    //     Failed alloc is still mid-backoff for every one of these
    //     ticks; the only thing that changed is the stop intent.
    for tick_n in 0..10_u64 {
        let now = clock.now();
        let deadline = now + Duration::from_millis(100);
        let pending = {
            let mut broker = state.runtime.broker();
            broker.drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                now,
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
            )
        };
        for (eval, _) in pending {
            run_convergence_tick_with_guest_network_provisioner_for_test(
                &state,
                &eval.reconciler,
                &eval.target,
                now,
                warm_up_ticks + tick_n,
                deadline,
                seam_owner.as_ref(),
            )
            .await
            .expect("convergence tick succeeds");
        }
        clock.tick(Duration::from_millis(100));
    }

    // --- Assertion 1 (kills the bugged behaviour): the broker drained
    //     after the stop converged. Pre-fix:
    //     `view_has_backoff_pending` keeps re-enqueueing every tick →
    //     queued stays at 1. Post-fix: the Stop branch clears
    //     `last_failure_seen_at` so the predicate returns false on the
    //     first tick after the stop, no re-enqueue, queued == 0.
    let counters = state.runtime.broker().counters();
    assert_eq!(
        counters.queued, 0,
        "convergence must complete with no pending evaluations after stop; \
         got {} (pre-fix value: 1 — view_has_backoff_pending kept the \
         eval in the queue)",
        counters.queued
    );

    // --- Assertion 2 (kills the inverted-predicate / always-true
    //     mutation): dispatch traffic is bounded after stop. Post-fix
    //     the stop converges in 1-2 ticks; pre-fix the broker
    //     self-re-enqueues until `restart_counts` reaches the
    //     ceiling — observable as ≥5 extra dispatches.
    //
    //     GAP-9 raised the bound from 2 to 3: the warm-up's last
    //     Service-kind RestartAllocation dual-emits a `service-lifecycle`
    //     EnqueueEvaluation (Shape C) that is still pending when the
    //     stop snapshot is taken; the post-stop ticks drain it exactly
    //     once (`service-lifecycle` is not registered in this test's
    //     runtime, so its drain is a no-op dispatch → no re-enqueue). ADR-0067 D5b raises it again from 3 to 4: the
    //     same alloc-mutating tick now ALSO emits a `svid-lifecycle`
    //     EnqueueEvaluation (ungated by kind), pending at the stop
    //     snapshot, drained exactly once post-stop. `svid-lifecycle` is
    //     not registered in this test's runtime, so its drain is a
    //     bounded single no-op dispatch (`run_convergence_tick` treats an
    //     unregistered reconciler as a no-op, same as the unregistered
    //     `service-lifecycle` above). Both are one bounded extra dispatch
    //     EACH, NOT a busy-loop — assertion 1 above (`queued == 0`) is the
    //     busy-loop guard and still holds. The pre-fix ≥5 signal stays
    //     at/above the new bound, so this still kills the always-true /
    //     inverted-predicate mutation (a busy-loop would blow past 4).
    let dispatched_during_stop = counters.dispatched - dispatched_at_stop_submit;
    assert!(
        dispatched_during_stop <= 4,
        "post-stop dispatch traffic must be bounded; expected <= 4 \
         dispatches between stop submit and broker drain (≤2 workload-lifecycle \
         + ≤1 bounded GAP-9 service-lifecycle drain + ≤1 bounded ADR-0067 \
         D5b svid-lifecycle drain), got {dispatched_during_stop} (pre-fix \
         value: ≥5 — the broker self-re-enqueues until restart_counts \
         reaches RESTART_BACKOFF_CEILING)",
    );
}

// ---------------------------------------------------------------------------
// Step 03-02 — issue #141 final gate: runtime convergence loop is idempotent
// across simulated control-plane restart.
//
// Pins the load-bearing property of "persist inputs, not derived state" at
// the runtime boundary: a freshly-rehydrated `WorkloadLifecycleView` constructed
// from only the persisted *inputs* `(restart_counts, last_failure_seen_at)`
// produces a reconcile output bit-equivalent to the live in-memory view at
// the same `TickContext`, when `backoff_for_attempt` is unchanged.
//
// Step 02-02 pinned the same property at the `WorkloadLifecycle::reconcile`
// boundary (`crates/overdrive-core/tests/acceptance/workload_lifecycle_recompute_deadline.rs`
// `restart_survival_idempotence`). 03-02 is the runtime-boundary
// counterpart: drive the runtime convergence loop until the cached view
// has accumulated non-trivial backoff state, then prove that wiping the
// cache and reseeding from `(restart_counts, last_failure_seen_at)` —
// exactly the persist-inputs shape that libSQL hydrate would produce —
// yields an identical reconcile trajectory at the same TickContext.
//
// Why this matters: under the rejected alternative where
// `WorkloadLifecycleView` persisted a precomputed `next_attempt_at` deadline,
// this property would still pass *today* but would silently no-op when
// `backoff_for_attempt` evolves (a future per-tenant backoff override,
// a tier-based schedule swap, a deferred attempt-count adjustment).
// The persist-inputs shape makes the property structural: same inputs +
// same policy + same tick → same output by purity, regardless of how
// the policy evolves between persistence and rehydration.
// ---------------------------------------------------------------------------

/// GIVEN the runtime has driven `WorkloadLifecycle` into a Failed-mid-backoff
/// state where the cached `WorkloadLifecycleView` carries
/// `restart_counts > 0` and `last_failure_seen_at` populated —
/// WHEN the cached view is replaced with a freshly-constructed
/// `WorkloadLifecycleView` containing ONLY the persisted inputs from the
/// snapshot (simulating a control-plane restart that rehydrates view
/// state from libSQL columns) AND reconcile is invoked at an identical
/// `TickContext` —
/// THEN the resulting `Vec<Action>` and `NextView` are bit-equivalent
/// to the pre-restart pair.
///
/// This proves the persist-inputs design is structurally idempotent
/// across restart at the runtime boundary: the rehydration ceremony
/// (libSQL → fresh view → reconcile) is indistinguishable from a
/// continuous in-memory tick when the underlying inputs and policy
/// are unchanged.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn runtime_reconcile_is_idempotent_across_simulated_control_plane_restart() {
    use std::collections::BTreeMap;
    use std::time::Instant;

    use overdrive_core::UnixInstant;
    use overdrive_core::reconcilers::TickContext;
    use overdrive_core::traits::driver::Resources;
    use overdrive_reconcilers::{
        AnyReconciler, AnyReconcilerView, AnyState, WorkloadLifecycle, WorkloadLifecycleState,
        WorkloadLifecycleView,
    };

    let tmp = TempDir::new().expect("tempdir");
    let sim_clock = Arc::new(SimClock::new());

    // --- Build AppState with the SimClock injected. The runtime's
    //     `run_convergence_tick` reads `state.clock.unix_now()` to
    //     populate `tick.now_unix`, so the sim clock must be the
    //     authoritative wall-clock source for this test — passed in at
    //     construction so the test fails to compile if a future refactor
    //     forgets to thread it through (per `.claude/rules/development.md`
    //     § "Port-trait dependencies").
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    let driver: Arc<dyn Driver> =
        Arc::new(SimDriver::new(DriverType::Vm).fail_on_start_with("binary not found".to_string()));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let restart_guest_owner = crate::acceptance::serve_ports::owner();
    overdrive_control_plane::guest_network::SharedGuestNetworkOwner::converge_shared(
        restart_guest_owner.as_ref(),
    )
    .await
    .expect("the restart fixture's shared guest owner reports its bound ports");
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
        crate::acceptance::serve_ports::worker(),
        restart_guest_owner,
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    );
    crate::acceptance::vm_dispatch::start_shared_mtls_owner(&state).await;

    // --- Preload a Job that the SimDriver will reject — this drives
    //     the alloc into Failed and exercises the restart-with-backoff
    //     branch where `WorkloadLifecycleView` accumulates state.
    let service = Service::from_submit(ServiceSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/does/not/exist".to_string(),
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

    // Declared as a Service (see the note in
    // `stop_after_failed_alloc_drains_broker` above), giving the alloc the
    // restart-on-failure semantics this warm-up depends on.

    // --- Submit the seed evaluation.
    let target = TargetResource::new("workload/payments").expect("valid target");
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );

    // --- Warm up: drive ticks until the cached view has non-trivial
    //     state (restart_counts > 0 AND last_failure_seen_at populated).
    //     Mirror the warm-up loop from `stop_after_failed_alloc_drains_broker`
    //     above. Logical time advances by 100 ms per tick — well below
    //     `RESTART_BACKOFF_DURATION = 1 s`, so the alloc stays mid-backoff
    //     across the warm-up.
    let workload_id = service.id.clone();
    let mut warm_up_ticks = 0_u64;
    while warm_up_ticks < 30 {
        let now = sim_clock.now();
        let deadline = now + Duration::from_millis(100);
        let pending = {
            let mut broker = state.runtime.broker();
            broker.drain_pending(
                usize::MAX,
                &std::collections::BTreeSet::new(),
                now,
                overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
            )
        };
        for (eval, _) in pending {
            run_convergence_tick(
                &state,
                &eval.reconciler,
                &eval.target,
                now,
                warm_up_ticks,
                deadline,
            )
            .await
            .expect("convergence tick succeeds");
        }
        sim_clock.tick(Duration::from_millis(100));
        warm_up_ticks += 1;

        let view = state.runtime.view_for_workload_lifecycle(&target);
        let Some(candidate) = numeric_current_candidate(state.obs.as_ref(), &workload_id).await
        else {
            continue;
        };
        let count = view.restart_counts.get(&candidate).copied().unwrap_or(0);
        let has_seen_at = view.last_failure_seen_at.contains_key(&candidate);
        if count >= 1 && has_seen_at {
            break;
        }
    }
    assert!(
        warm_up_ticks < 30,
        "warm-up failed to populate WorkloadLifecycleView with backoff inputs in 30 ticks; \
         test fixture is misconfigured (SimDriver should reject starts and the \
         action_shim should write Failed allocs that the reconciler then restarts)",
    );

    // --- Snapshot the cached view's persisted inputs. These are the
    //     ONLY two fields a libSQL hydrate would produce: `restart_counts`
    //     and `last_failure_seen_at`. The view holds nothing else — by
    //     construction (issue #141 §"Persist inputs, not derived state").
    let view_pre: WorkloadLifecycleView = state.runtime.view_for_workload_lifecycle(&target);
    assert!(
        !view_pre.restart_counts.is_empty() || !view_pre.last_failure_seen_at.is_empty(),
        "expected non-default WorkloadLifecycle view after warm-up; got default"
    );
    let restart_counts_persisted: BTreeMap<AllocationId, u32> = view_pre.restart_counts.clone();
    let last_failure_seen_at_persisted: BTreeMap<AllocationId, UnixInstant> =
        view_pre.last_failure_seen_at.clone();

    // Sanity: the test fixture actually exercises the non-trivial path.
    // If the warm-up missed the backoff state we want to know loudly,
    // not silently pass on a vacuous BTreeMap-equality assertion.
    assert!(
        !restart_counts_persisted.is_empty(),
        "snapshot must carry at least one restart_counts entry; got empty map"
    );
    assert!(
        !last_failure_seen_at_persisted.is_empty(),
        "snapshot must carry at least one last_failure_seen_at entry; got empty map"
    );

    // --- Capture pre-restart Actions and NextView. We rebuild the
    //     desired/actual states inline (mirroring what
    //     `run_convergence_tick`'s private `hydrate_desired` /
    //     `hydrate_actual` helpers produce against the seeded
    //     IntentStore + ObservationStore) and call `reconcile` through
    //     the same `AnyReconciler` dispatch the runtime uses. This
    //     pins the runtime-boundary contract without dispatching
    //     actions through `action_shim` (which would mutate the
    //     ObservationStore and invalidate the post-restart comparison).
    let alloc_rows = state.obs.alloc_status_rows().await.expect("read alloc rows");
    let mut allocations = BTreeMap::new();
    for row in alloc_rows.into_iter().filter(|r| r.workload_id == workload_id) {
        allocations.insert(row.alloc_id.clone(), row);
    }
    let mut nodes = BTreeMap::new();
    let local_node =
        overdrive_core::aggregate::Node::new(overdrive_core::aggregate::NodeSpecInput {
            id: "local".to_string(),
            region: "local".to_string(),
            cpu: CpuQuantity::from_millis(4_000),
            memory: ByteSize::new(8 * 1024 * 1024 * 1024),
        })
        .expect("baseline node spec");
    let _ =
        Resources { cpu: CpuQuantity::from_millis(100), memory: ByteSize::new(256 * 1024 * 1024) }; // type used by job spec
    nodes.insert(local_node.id.clone(), local_node);

    // The Job-shaped projection of the declared Service, as hydrate-desired
    // builds it (field-for-field over id, replicas, resources, driver).
    let job = Job {
        id: service.id.clone(),
        replicas: service.replicas,
        resources: service.resources,
        driver: service.driver.clone(),
    };
    let desired = AnyState::WorkloadLifecycle(WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
        job: Some(job),
        desired_to_stop: false,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::default(),
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: overdrive_core::traits::GuestAttachmentObservation {
            occupancy: overdrive_core::guest_network::GuestAttachmentOccupancy {
                held: 0,
                retiring: 0,
            },
            leases: std::collections::BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    });
    let actual = AnyState::WorkloadLifecycle(WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
        job: None,
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::default(),
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: overdrive_core::traits::GuestAttachmentObservation {
            occupancy: overdrive_core::guest_network::GuestAttachmentOccupancy {
                held: 0,
                retiring: 0,
            },
            leases: std::collections::BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    });

    // Single TickContext shared across both reconcile calls — same
    // monotonic `now`, same wall-clock `now_unix`, same `tick`, same
    // `deadline`. The wall-clock comes from the SimClock so it is
    // deterministic across the test.
    let now: Instant = sim_clock.now();
    let now_unix = UnixInstant::from_clock(&*sim_clock);
    let tick = TickContext {
        now,
        now_unix,
        tick: 99,
        deadline: now + Duration::from_millis(100),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    };

    let reconciler = AnyReconciler::WorkloadLifecycle(WorkloadLifecycle::canonical());
    let view_live = AnyReconcilerView::WorkloadLifecycle(view_pre.clone());
    let (actions_pre, next_view_pre) = reconciler.reconcile(&desired, &actual, &view_live, &tick);

    // --- Simulate control-plane restart: drop the cached view (the
    //     in-memory derived state) and rehydrate a fresh
    //     `WorkloadLifecycleView` from ONLY the persisted inputs. This is
    //     the exact rehydration shape libSQL would produce —
    //     `restart_counts` and `last_failure_seen_at` are the row
    //     columns; the view struct holds nothing else.
    state.runtime.drop_workload_lifecycle_view_for_test(&target);
    let view_post = WorkloadLifecycleView {
        restart_counts: restart_counts_persisted.clone(),
        last_failure_seen_at: last_failure_seen_at_persisted.clone(),
        // `issued_generation` is a persisted input with the lifetime of
        // `restart_counts` (ADR-0335): it rehydrates with them.
        issued_generation: view_pre.issued_generation.clone(),
        reclaim_attempts: std::collections::BTreeMap::new(),
        reclaim_emitted_at: std::collections::BTreeMap::new(),
        paced_emissions: std::collections::BTreeMap::new(),
    };
    state.runtime.seed_workload_lifecycle_view_for_test(&target, view_post.clone());

    // --- Run reconcile against the rehydrated view at the SAME
    //     TickContext. Same desired, same actual, same tick — the only
    //     difference is the view came from a "freshly bootstrapped
    //     process" rather than a continuous in-memory accumulation.
    let view_rehydrated = AnyReconcilerView::WorkloadLifecycle(view_post);
    let (actions_post, next_view_post) =
        reconciler.reconcile(&desired, &actual, &view_rehydrated, &tick);

    // --- The load-bearing assertion: rehydration from persisted
    //     inputs at the same TickContext produces identical Actions
    //     and identical NextView. This is the runtime-boundary witness
    //     for issue #141's "no-op policy change in code produces
    //     identical reconcile output across restart" acceptance bullet.
    //
    //     Under the persist-inputs shape this is structural:
    //       same `(restart_counts, last_failure_seen_at)` inputs
    //       + same `backoff_for_attempt` policy
    //       + same TickContext (notably same `tick.now_unix`)
    //       → same recomputed deadline
    //       → same gate decision
    //       → same Actions and NextView by purity.
    //
    //     Under the rejected alternative (persisting a precomputed
    //     `next_attempt_at` deadline) the property would still hold
    //     today, but a future change to `backoff_for_attempt` between
    //     persistence and rehydration would make it fail — the
    //     persisted deadline would lock in stale policy, while the
    //     freshly-rehydrated view would recompute against the new
    //     policy. The persist-inputs design eliminates that failure
    //     mode by construction.
    assert_eq!(
        actions_pre, actions_post,
        "runtime reconcile against rehydrated view must produce identical Actions; \
         pre-restart={actions_pre:?}, post-restart={actions_post:?}"
    );
    assert_eq!(
        next_view_pre, next_view_post,
        "runtime reconcile against rehydrated view must produce identical NextView; \
         pre-restart={next_view_pre:?}, post-restart={next_view_post:?}"
    );
}

// ---------------------------------------------------------------------------
// Step 03-02 mutation-gate kill targets — `view_has_backoff_pending`
// boundary semantics at the runtime level.
//
// `view_has_backoff_pending` (private to `reconciler_runtime`) gates the
// runtime's self-re-enqueue when `reconcile` returns no actions but the
// view carries a Failed alloc still mid-backoff (`restart_counts < CEILING
// AND last_failure_seen_at populated`). Without this, the broker drains
// empty during the backoff window and the deadline never fires.
//
// The two scenarios below probe the function's boundary semantics
// indirectly through observable broker re-enqueue behaviour, killing
// the four mutants the diff-scoped mutation gate flagged on
// `reconciler_runtime.rs:436` (whole function → false) and
// `reconciler_runtime.rs:441` (`<` → `==`, `>`, `<=`):
//
//   * `view_below_ceiling_with_seen_at_re_enqueues` — count=1 is strictly
//     below CEILING (5); correct semantics return true → broker
//     re-enqueues → queued == 1. Kills `false`, `==`, `>`.
//   * `view_at_ceiling_with_seen_at_does_not_re_enqueue` — count=CEILING
//     means exhausted; correct semantics return false → broker stays
//     empty → queued == 0. Kills `<=` (which would still re-enqueue
//     at-ceiling and is the only mutant the first scenario does not
//     distinguish from `<`).
//
// Together the pair pins `<` strictly: any of `false`, `==`, `>`, or
// `<=` substituted for `<` flips at least one assertion.
// ---------------------------------------------------------------------------

/// Prepare a converged-shaped runtime + Failed alloc + cached
/// `WorkloadLifecycleView` with the supplied `restart_counts` for the
/// alloc, and `last_failure_seen_at` very close to "now" (so the
/// backoff window has NOT elapsed regardless of attempt count). Drives
/// the broker to empty, then runs ONE convergence tick. Returns
/// `queued` after the tick — the load-bearing observable.
async fn run_one_tick_with_seeded_view(restart_counts_value: u32) -> u64 {
    use std::collections::BTreeMap;

    use overdrive_core::UnixInstant;
    use overdrive_reconcilers::WorkloadLifecycleView;

    let tmp = TempDir::new().expect("tempdir");
    let sim_clock = Arc::new(SimClock::new());

    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    // SimDriver doesn't matter — no Start/Restart action will be
    // dispatched in this test (we seed Failed directly + restart_counts
    // via the cached view to keep the reconcile output empty).
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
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
        crate::acceptance::serve_ports::worker(),
        crate::acceptance::serve_ports::owner(),
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    );
    crate::acceptance::vm_dispatch::start_shared_mtls_owner(&state).await;

    // Seed Job (intent) so hydrate_desired returns Some(job).
    let service = Service::from_submit(ServiceSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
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

    // Seed Failed alloc (observation) so hydrate_actual sees a Failed
    // alloc that needs restarting.
    //
    // Per ADR-0037 §4 the reconciler is idempotent on the row's
    // `terminal` field: an at-ceiling Failed row that already
    // carries `Some(BackoffExhausted)` is treated as already-finalised
    // — `reconcile` returns `(Vec::new(), view.clone())`, and the
    // ONLY remaining re-enqueue path is the `view_has_backoff_pending`
    // predicate this test pins. Seeding the terminal field ensures the
    // mutation-killing power of the test holds: the FinalizeFailed
    // path is short-circuited so the predicate's strict-`<` boundary
    // semantics are the load-bearing observable.
    let writer = NodeId::new("local").expect("writer node id");
    let alloc_id = AllocationId::new("alloc-payments-0").expect("valid alloc id");
    let seeded_terminal = if restart_counts_value >= overdrive_reconcilers::RESTART_BACKOFF_CEILING
    {
        Some(overdrive_core::transition_reason::TerminalCondition::BackoffExhausted {
            attempts: restart_counts_value,
        })
    } else {
        None
    };
    let alloc_row = AllocStatusRow {
        alloc_id: alloc_id.clone(),
        workload_id: service.id.clone(),
        node_id: writer.clone(),
        state: AllocState::Failed,
        updated_at: LogicalTimestamp { counter: 1, writer: writer.clone() },
        reason: None,
        detail: None,
        terminal: seeded_terminal,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Failed-after-running carries fixed wall-clock.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    state
        .obs
        .write_alloc_lifecycle(
            alloc_row,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("seed Failed alloc row");

    // Seed cached view with the supplied restart_counts and
    // last_failure_seen_at = now_unix (zero — the backoff window has
    // NOT elapsed for any non-trivial RESTART_BACKOFF_DURATION).
    let target = TargetResource::new("workload/payments").expect("valid target");
    let mut restart_counts = BTreeMap::new();
    restart_counts.insert(alloc_id.clone(), restart_counts_value);
    let mut last_failure_seen_at = BTreeMap::new();
    last_failure_seen_at.insert(alloc_id, UnixInstant::from_clock(&*sim_clock));
    let view = WorkloadLifecycleView {
        restart_counts,
        last_failure_seen_at,
        issued_generation: std::collections::BTreeMap::new(),
        reclaim_attempts: std::collections::BTreeMap::new(),
        reclaim_emitted_at: std::collections::BTreeMap::new(),
        paced_emissions: std::collections::BTreeMap::new(),
    };
    state.runtime.seed_workload_lifecycle_view_for_test(&target, view);

    // Submit and drain the seed eval — without re-submitting, the
    // broker is empty going into the tick. After the tick, queued
    // reflects ONLY whether `has_work` re-enqueued.
    state.runtime.submit_evaluation(
        Evaluation {
            reconciler: ReconcilerName::new("workload-lifecycle").expect("valid reconciler name"),
            target: target.clone(),
        },
        std::time::Instant::now(),
        overdrive_core::eval_broker::EvaluationEligibility::Immediate,
    );
    let now = sim_clock.now();
    let deadline = now + Duration::from_millis(100);
    let pending = {
        let mut broker = state.runtime.broker();
        broker.drain_pending(
            usize::MAX,
            &std::collections::BTreeSet::new(),
            now,
            overdrive_core::UnixInstant::from_unix_duration(std::time::Duration::ZERO),
        )
    };
    for (eval, _) in pending {
        run_convergence_tick(&state, &eval.reconciler, &eval.target, now, 0, deadline)
            .await
            .expect("convergence tick succeeds");
    }

    state.runtime.broker().counters().queued
}

/// GIVEN a `WorkloadLifecycleView` with `restart_counts={alloc→1}` (strictly
/// below the CEILING of 5) and `last_failure_seen_at` populated within
/// the unelapsed backoff window —
/// WHEN one convergence tick runs against a Failed alloc whose
/// `reconcile` output is empty (mid-backoff) —
/// THEN the broker is re-enqueued (queued == 1) because
/// `view_has_backoff_pending` returned true under the strict-`<`
/// boundary semantics.
///
/// Kills three of the four diff-scoped mutants on `view_has_backoff_pending`:
///   * the whole function → `false` (would make queued == 0)
///   * `<` → `==` (`1 == 5` is false → queued == 0)
///   * `<` → `>` (`1 > 5` is false → queued == 0)
#[tokio::test]
async fn view_below_ceiling_with_seen_at_re_enqueues() {
    let queued = Box::pin(run_one_tick_with_seeded_view(1)).await;
    assert_eq!(
        queued, 1,
        "restart_counts=1 (below CEILING=5) with last_failure_seen_at populated \
         must keep the eval queued via view_has_backoff_pending; got queued={queued}"
    );
}

/// GIVEN a `WorkloadLifecycleView` with `restart_counts={alloc→CEILING}`
/// (exactly the ceiling — backoff budget exhausted) and
/// `last_failure_seen_at` populated —
/// WHEN one convergence tick runs against a Failed alloc whose
/// `reconcile` output is empty —
/// THEN the broker is NOT re-enqueued (queued == 0) because
/// `view_has_backoff_pending` returned false under the strict-`<`
/// boundary semantics (the alloc is terminal-failed, no further
/// restart will fire, so the level-triggered re-enqueue is correctly
/// withheld).
///
/// Kills the fourth diff-scoped mutant on `view_has_backoff_pending`:
///   * `<` → `<=` (`5 <= 5` is true → would re-enqueue → queued == 1)
///
/// Together with `view_below_ceiling_with_seen_at_re_enqueues` above,
/// this pins the `<` semantics strictly at the boundary.
#[tokio::test]
async fn view_at_ceiling_with_seen_at_does_not_re_enqueue() {
    let queued =
        Box::pin(run_one_tick_with_seeded_view(overdrive_reconcilers::RESTART_BACKOFF_CEILING))
            .await;
    assert_eq!(
        queued, 0,
        "restart_counts=CEILING (terminal-failed) must NOT re-enqueue via \
         view_has_backoff_pending; got queued={queued}"
    );
}

// ---------------------------------------------------------------------------
// drop_workload_lifecycle_view_for_test — mutation-gate kill target
//
// Kills the `replace drop_workload_lifecycle_view_for_test with ()` mutation
// (reconciler_runtime.rs:499). Without this test, the mutation is invisible
// because the only existing call site immediately re-seeds the view, so the
// drop effect is fully masked.
// ---------------------------------------------------------------------------

/// Seeding a `WorkloadLifecycleView` then dropping it via
/// `drop_workload_lifecycle_view_for_test` must leave `view_for_workload_lifecycle`
/// returning the default (empty) view. If `drop` is replaced with a no-op,
/// `view_for_workload_lifecycle` would still return the previously-seeded
/// non-default view and the assertion below would fail.
#[tokio::test]
async fn drop_workload_lifecycle_view_removes_seeded_view() {
    use overdrive_core::reconcilers::TargetResource;
    use overdrive_reconcilers::WorkloadLifecycleView;
    use std::collections::BTreeMap;

    let tmp = TempDir::new().expect("tmpdir");
    let clock = Arc::new(SimClock::new());
    let state = build_converged_state(&tmp, clock).await;

    let target = TargetResource::new("workload/payments").expect("valid target");
    let alloc_id =
        overdrive_core::id::AllocationId::new("alloc-payments-0").expect("valid alloc id");

    // Seed a non-default view (restart_counts non-empty).
    let mut counts = BTreeMap::new();
    counts.insert(alloc_id.clone(), 2u32);
    let seeded = WorkloadLifecycleView {
        restart_counts: counts,
        last_failure_seen_at: BTreeMap::new(),
        issued_generation: std::collections::BTreeMap::new(),
        reclaim_attempts: std::collections::BTreeMap::new(),
        reclaim_emitted_at: std::collections::BTreeMap::new(),
        paced_emissions: std::collections::BTreeMap::new(),
    };
    state.runtime.seed_workload_lifecycle_view_for_test(&target, seeded);

    // Verify the seed is visible before drop.
    let before = state.runtime.view_for_workload_lifecycle(&target);
    assert_eq!(
        before.restart_counts.get(&alloc_id).copied(),
        Some(2),
        "seeded view must be visible before drop"
    );

    // Drop the view — after this, view_for_workload_lifecycle must return default().
    state.runtime.drop_workload_lifecycle_view_for_test(&target);

    let after = state.runtime.view_for_workload_lifecycle(&target);
    assert_eq!(
        after,
        WorkloadLifecycleView::default(),
        "view_for_workload_lifecycle must return default() after drop_workload_lifecycle_view_for_test; \
         got {after:?}"
    );
}
