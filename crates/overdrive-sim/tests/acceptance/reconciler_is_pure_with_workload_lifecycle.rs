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

#![allow(clippy::expect_used, clippy::unwrap_used)]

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
