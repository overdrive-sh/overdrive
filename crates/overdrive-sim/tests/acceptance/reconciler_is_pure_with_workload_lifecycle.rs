//! Step 02-02 / Slice 3A.2 scenario 3.2 — `ReconcilerIsPure` invariant
//! holds for the `WorkloadLifecycle` reconciler.
//!
//! The §18 purity contract requires `reconcile(desired, actual, view,
//! tick)` to produce bit-identical `(Vec<Action>, NextView)` tuples on
//! twin invocation with identical inputs. ADR-0017's
//! `ReconcilerIsPure` invariant is the runtime witness.
//!
//! This scenario exercises the contract specifically against
//! `WorkloadLifecycle` — the first reconciler with a non-trivial `State`
//! and `View`. Twin invocation is performed directly (the harness's
//! `evaluate_reconciler_is_pure` evaluator currently constructs an
//! `AnyState::Unit` for every reconciler; we test `WorkloadLifecycle`
//! against its own typed state directly here).

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{
    DriverInput, Job, JobSpecInput, Node, NodeSpecInput, ResourcesInput, WorkloadKind,
};
use overdrive_core::id::WorkloadId;
use overdrive_core::reconcilers::TickContext;
use overdrive_reconcilers::{
    AnyReconciler, AnyReconcilerView, AnyState, WorkloadLifecycle, WorkloadLifecycleState,
    WorkloadLifecycleView,
};

use overdrive_testing::placement;

placement!(host_pure);

/// Canonical `fresh_tick` signature (uniform across every acceptance
/// suite per step 03-01): callers pass both `now` (monotonic) and
/// `now_unix` (wall-clock) explicitly. Tests that do not exercise the
/// wall-clock domain pass
/// `UnixInstant::from_unix_duration(Duration::from_secs(0))`.
fn fresh_tick(now: Instant, now_unix: UnixInstant) -> TickContext {
    TickContext {
        now,
        now_unix,
        tick: 0,
        deadline: now + Duration::from_secs(1),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    }
}

fn payments_job() -> Job {
    Job::from_submit(JobSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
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
    .expect("valid Job spec")
}

fn node_alpha() -> Node {
    Node::new(NodeSpecInput {
        id: "node-alpha".to_string(),
        region: "local".to_string(),
        cpu: CpuQuantity::from_millis(4000),
        memory: ByteSize::new(8 * 1024 * 1024 * 1024),
    })
    .expect("valid Node spec")
}

fn happy_path_state() -> WorkloadLifecycleState {
    let mut nodes = BTreeMap::new();
    let n = node_alpha();
    nodes.insert(n.id.clone(), n);
    WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
        job: Some(payments_job()),
        desired_to_stop: false,
        generation: 0,
        nodes,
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
    }
}

const fn empty_view() -> WorkloadLifecycleView {
    WorkloadLifecycleView {
        restart_counts: BTreeMap::new(),
        last_failure_seen_at: BTreeMap::new(),
        issued_generation: BTreeMap::new(),
        reclaim_attempts: std::collections::BTreeMap::new(),
        reclaim_emitted_at: std::collections::BTreeMap::new(),
        paced_emissions: std::collections::BTreeMap::new(),
    }
}

#[test]
fn workload_lifecycle_satisfies_reconciler_is_pure_invariant() {
    // Construct AnyReconciler::WorkloadLifecycle and twin-invoke through
    // the AnyReconciler dispatch layer.
    let reconciler = AnyReconciler::WorkloadLifecycle(WorkloadLifecycle::canonical());
    let desired_inner = happy_path_state();
    let actual_inner = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
        job: desired_inner.job.clone(),
        desired_to_stop: false,
        generation: 0,
        nodes: desired_inner.nodes.clone(),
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
    };
    let desired = AnyState::WorkloadLifecycle(desired_inner);
    let actual = AnyState::WorkloadLifecycle(actual_inner);
    let view = AnyReconcilerView::WorkloadLifecycle(empty_view());
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    // Twin invocation per ADR-0013 §2 / §2c — single TickContext shared
    // across both calls.
    let (actions_a, view_a) = reconciler.reconcile(&desired, &actual, &view, &tick);
    let (actions_b, view_b) = reconciler.reconcile(&desired, &actual, &view, &tick);

    assert_eq!(
        actions_a, actions_b,
        "ReconcilerIsPure: WorkloadLifecycle twin invocations must produce bit-identical actions; \
         got first={actions_a:?}, second={actions_b:?}"
    );
    assert_eq!(
        view_a, view_b,
        "ReconcilerIsPure: WorkloadLifecycle twin invocations must produce bit-identical NextView; \
         got first={view_a:?}, second={view_b:?}"
    );
}

#[test]
fn workload_lifecycle_run_emits_start_allocation_when_no_running_alloc() {
    // Sanity check: when desired says "Run" (job present) and actual
    // shows no Running alloc, WorkloadLifecycle must emit a StartAllocation.
    // This is the happy-path Slice 3 acceptance: the first reconciler
    // exercises the scheduler and emits a Start.
    use overdrive_core::reconcilers::Action;

    let reconciler = AnyReconciler::WorkloadLifecycle(WorkloadLifecycle::canonical());
    let desired_inner = happy_path_state();
    let actual_inner = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
        job: desired_inner.job.clone(),
        desired_to_stop: false,
        generation: 0,
        nodes: desired_inner.nodes.clone(),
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
    };
    let desired = AnyState::WorkloadLifecycle(desired_inner);
    let actual = AnyState::WorkloadLifecycle(actual_inner);
    let view = AnyReconcilerView::WorkloadLifecycle(empty_view());
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let (actions, _next_view) = reconciler.reconcile(&desired, &actual, &view, &tick);

    assert_eq!(
        actions.len(),
        3,
        "StartAllocation + service-lifecycle EnqueueEvaluation per GAP-9 + svid-lifecycle EnqueueEvaluation per ADR-0067 D5b (Service kind) expected; got {actions:?}",
    );
    let action = actions.first().expect("one action present");
    match action {
        Action::StartAllocation { workload_id, node_id, .. } => {
            assert_eq!(workload_id.to_string(), "payments");
            assert_eq!(node_id.to_string(), "node-alpha");
        }
        other => panic!("expected StartAllocation, got {other:?}"),
    }
}

/// Two ticks built separately from equal inputs, nonce included, give identical output: the
/// nonce is an input of the pure transition, so equal nonces must not change its answer.
///
/// CONTRACT_SHAPE: pure-function.
#[test]
fn workload_lifecycle_twin_invocations_with_equal_nonces_are_identical() {
    use overdrive_core::reconcilers::TickNonce;

    let reconciler = AnyReconciler::WorkloadLifecycle(WorkloadLifecycle::canonical());
    let desired = AnyState::WorkloadLifecycle(happy_path_state());
    let actual = AnyState::WorkloadLifecycle(happy_path_state());
    let view = AnyReconcilerView::WorkloadLifecycle(empty_view());
    let now = Instant::now();
    let now_unix = UnixInstant::from_unix_duration(Duration::from_secs(0));
    let tick_with = |nonce: [u8; 16]| TickContext {
        now,
        now_unix,
        tick: 0,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes(nonce),
    };

    let nonce = [
        0x0f, 0x1e, 0x2d, 0x3c, 0x4b, 0x5a, 0x69, 0x78, 0x87, 0x96, 0xa5, 0xb4, 0xc3, 0xd2, 0xe1,
        0xf0,
    ];
    let first = reconciler.reconcile(&desired, &actual, &view, &tick_with(nonce));
    let second = reconciler.reconcile(&desired, &actual, &view, &tick_with(nonce));

    assert_eq!(
        first, second,
        "equal ticks (equal nonce included) must give bit-identical actions and next View"
    );
}

// ---------------------------------------------------------------------------
// The runtime draws the nonce: one 16-byte fill per evaluation from the injected entropy,
// before the evaluation's first await.
// ---------------------------------------------------------------------------

/// An `Entropy` that records every call it receives and answers from a seeded `SimEntropy`.
struct RecordingEntropy {
    inner: overdrive_sim::adapters::entropy::SimEntropy,
    fills: parking_lot::Mutex<Vec<usize>>,
    u64_calls: std::sync::atomic::AtomicUsize,
}

impl RecordingEntropy {
    fn new(seed: u64) -> Self {
        Self {
            inner: overdrive_sim::adapters::entropy::SimEntropy::new(seed),
            fills: parking_lot::Mutex::new(Vec::new()),
            u64_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn fill_lengths(&self) -> Vec<usize> {
        self.fills.lock().clone()
    }

    fn u64_call_count(&self) -> usize {
        self.u64_calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl overdrive_core::traits::entropy::Entropy for RecordingEntropy {
    fn u64(&self) -> u64 {
        self.u64_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.u64()
    }

    fn fill(&self, buf: &mut [u8]) {
        self.fills.lock().push(buf.len());
        self.inner.fill(buf);
    }
}

/// A runtime over `entropy` with `WorkloadLifecycle` registered, and a declared `payments`
/// workload, ready to evaluate.
async fn runtime_state(
    tmp: &tempfile::TempDir,
    entropy: std::sync::Arc<RecordingEntropy>,
) -> (overdrive_control_plane::AppState, overdrive_core::guest_network::GuestNetworkExecWiring) {
    use std::sync::Arc;

    use overdrive_control_plane::AppState;
    use overdrive_control_plane::guest_network::SharedGuestNetworkOwner as _;
    use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
    use overdrive_core::aggregate::WorkloadIntent;
    use overdrive_core::id::NodeId;
    use overdrive_core::testing::workload::declare_workload;
    use overdrive_core::traits::driver::{Driver, DriverType};
    use overdrive_core::traits::intent_store::IntentStore;
    use overdrive_core::traits::observation_store::ObservationStore;
    use overdrive_sim::adapters::clock::SimClock;
    use overdrive_sim::adapters::dataplane::SimDataplane;
    use overdrive_sim::adapters::driver::SimDriver;
    use overdrive_sim::adapters::observation_store::SimObservationStore;
    use overdrive_store_local::LocalIntentStore;

    let mut runtime =
        ReconcilerRuntime::new_with_redb_view_store_for_test(tmp.path(), entropy).expect("runtime");
    runtime
        .register(overdrive_control_plane::workload_lifecycle())
        .await
        .expect("register WorkloadLifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let node = NodeId::new("local").expect("node id");
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator =
        overdrive_control_plane::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
    let guest_network =
        Arc::new(overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner::default());
    guest_network.converge_shared().await.expect("the fixture owner converges");
    let mtls_worker = crate::acceptance::serve_ports::worker();
    mtls_worker.start_shared_owner().await.expect("the fixture starts the shared owner");
    let wiring =
        overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::new(SimClock::new()));
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        Arc::new(SimClock::new()),
        Arc::new(SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        NodeId::new("writer-1").expect("node id"),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        mtls_worker,
        guest_network as Arc<dyn overdrive_control_plane::guest_network::SharedGuestNetworkOwner>,
        wiring.gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    );
    assert!(wiring.supervisor().open_after_boot(), "the EXEC gate opens once");
    declare_workload(&*state.store, &WorkloadIntent::Job(payments_job())).await;
    (state, wiring)
}

fn evaluation_target()
-> (overdrive_core::reconcilers::ReconcilerName, overdrive_core::reconcilers::TargetResource) {
    (
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle").expect("name"),
        overdrive_core::reconcilers::TargetResource::new("workload/payments").expect("target"),
    )
}

/// Each evaluation the runtime runs fills exactly 16 bytes from the injected entropy, and
/// asks it for nothing else.
///
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn runtime_draws_one_sixteen_byte_nonce_per_evaluation() {
    use overdrive_control_plane::reconciler_runtime::run_convergence_tick;

    let tmp = tempfile::TempDir::new().expect("tmpdir");
    let entropy = std::sync::Arc::new(RecordingEntropy::new(7));
    let (state, _wiring) = runtime_state(&tmp, std::sync::Arc::clone(&entropy)).await;
    let (name, target) = evaluation_target();
    assert!(
        entropy.fill_lengths().is_empty() && entropy.u64_call_count() == 0,
        "building the runtime draws nothing"
    );

    let now = Instant::now();
    run_convergence_tick(&state, &name, &target, now, 1, now + Duration::from_secs(1))
        .await
        .expect("first evaluation");
    assert_eq!(entropy.fill_lengths(), vec![16], "one 16-byte fill for the first evaluation");

    run_convergence_tick(&state, &name, &target, now, 2, now + Duration::from_secs(1))
        .await
        .expect("second evaluation");
    assert_eq!(
        entropy.fill_lengths(),
        vec![16, 16],
        "one more 16-byte fill, and only that, for the second evaluation"
    );
    assert_eq!(entropy.u64_call_count(), 0, "the draw asks for bytes, never for a u64");
}

/// The draw happens before the evaluation's first await: with the evaluation held at its
/// first contended lock, the nonce is already drawn.
///
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn runtime_draws_the_nonce_before_the_evaluation_first_awaits() {
    use futures::FutureExt as _;
    use overdrive_control_plane::reconciler_runtime::run_convergence_tick;

    let tmp = tempfile::TempDir::new().expect("tmpdir");
    let entropy = std::sync::Arc::new(RecordingEntropy::new(7));
    let (state, _wiring) = runtime_state(&tmp, std::sync::Arc::clone(&entropy)).await;
    let (name, target) = evaluation_target();

    // Hold the lock the evaluation takes to hydrate, so its first poll cannot get past it.
    let held = state.allocator.lock().await;
    let now = Instant::now();
    let polled = run_convergence_tick(&state, &name, &target, now, 1, now + Duration::from_secs(1))
        .now_or_never();
    assert!(polled.is_none(), "the evaluation is parked at the contended lock after one poll");
    assert_eq!(
        entropy.fill_lengths(),
        vec![16],
        "the nonce is drawn before the evaluation first awaits"
    );
    drop(held);
}
