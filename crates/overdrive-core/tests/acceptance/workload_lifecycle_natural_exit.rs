//! ADR-0037 Amendment 2026-05-10 / ADR-0047 §1 — `WorkloadLifecycle::reconcile`
//! branches on workload kind for natural-exit terminals.
//!
//! Per `docs/feature/workload-kind-discriminator/deliver/roadmap.json`
//! step 02-04:
//!
//! - On a Job-kind alloc whose terminal observation row arrives with a
//!   clean exit (`state: Terminated`, `reason: Stopped { by: Process }`),
//!   the reconciler emits `Action::FinalizeFailed` carrying
//!   `Some(TerminalCondition::Completed { exit_code: 0 })`.
//! - On a Job-kind alloc whose terminal observation row arrives with a
//!   crash (`state: Failed`, `reason: WorkloadCrashedImmediately { exit_code: Some(N), .. }`),
//!   the reconciler emits `Action::FinalizeFailed` carrying
//!   `Some(TerminalCondition::Failed { exit_code: N })`.
//! - Service-kind preserves its existing semantics: a Failed alloc with
//!   restart budget remaining flows through the `RestartAllocation`
//!   branch; only when budget is exhausted does it emit
//!   `FinalizeFailed { BackoffExhausted }`. The natural-exit branch
//!   does NOT fire for Service kind.

#![allow(clippy::expect_used)]
#![allow(clippy::doc_markdown)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
use overdrive_core::guest_network::GuestAttachmentOccupancy;
use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};

// -------------------------------------------------------------------
// Fixtures (mirror `workload_lifecycle_terminal_decision.rs`)
// -------------------------------------------------------------------

fn nid(s: &str) -> NodeId {
    NodeId::new(s).expect("valid NodeId")
}

fn jid(s: &str) -> WorkloadId {
    WorkloadId::new(s).expect("valid WorkloadId")
}

fn aid(s: &str) -> AllocationId {
    AllocationId::new(s).expect("valid AllocationId")
}

fn local_region() -> Region {
    Region::new("local").expect("valid Region")
}

fn make_node(id: &str) -> Node {
    Node {
        id: nid(id),
        region: local_region(),
        capacity: Resources {
            cpu: CpuQuantity::from_millis(4_000),
            memory: ByteSize::new(8 * 1024 * 1024 * 1024),
        },
    }
}

fn make_job(id: &str) -> Job {
    Job {
        id: jid(id),
        replicas: NonZeroU32::new(1).expect("1 is non-zero"),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    }
}

fn one_node_map(node_id: &str) -> BTreeMap<NodeId, Node> {
    let n = make_node(node_id);
    let mut m = BTreeMap::new();
    m.insert(n.id.clone(), n);
    m
}

fn fresh_tick(now: Instant, now_unix: UnixInstant) -> TickContext {
    TickContext {
        now,
        now_unix,
        tick: 0,
        deadline: now + Duration::from_secs(1),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    }
}

/// Construct a terminal alloc row representing the shape the
/// `ExitObserver` writes today (`AllocState::Terminated` +
/// `TransitionReason::Stopped { by: Process }`) for a clean exit.
fn alloc_clean_exit(alloc_id: &str, workload_id: &str, node_id: &str) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: aid(alloc_id),
        workload_id: jid(workload_id),
        node_id: nid(node_id),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter: 2, writer: nid(node_id) },
        reason: Some(TransitionReason::Stopped { by: StoppedBy::Process }),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Terminated state was Running first.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns acceptance fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

/// Construct a terminal alloc row representing the shape the
/// `ExitObserver` writes (`AllocState::Failed` +
/// `TransitionReason::WorkloadCrashedImmediately { exit_code: Some(N), .. }`) for
/// a crash with non-zero exit code.
fn alloc_crashed_with_exit(
    alloc_id: &str,
    workload_id: &str,
    node_id: &str,
    exit_code: i32,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: aid(alloc_id),
        workload_id: jid(workload_id),
        node_id: nid(node_id),
        state: AllocState::Failed,
        updated_at: LogicalTimestamp { counter: 2, writer: nid(node_id) },
        reason: Some(TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(exit_code),
            signal: None,
            stderr_tail: None,
        }),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Failed-after-crash state was Running first.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns acceptance fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

fn alloc_unreported_pre_ready_exit(exit_code: Option<i32>) -> AllocStatusRow {
    let mut row =
        alloc_crashed_with_exit("alloc-payments-0", "payments", "local", exit_code.unwrap_or(1));
    row.reason = Some(TransitionReason::VmGuestExitUnreported {
        vmm_exit_code: exit_code,
        vmm_signal: Some(9),
    });
    row.restart_count = 4;
    row
}

// -------------------------------------------------------------------
// Job-kind natural-exit emission (the canonical AC for 02-04)
// -------------------------------------------------------------------

/// Pending → Running → Terminal exit 0 (clean exit) under Job kind:
/// the reconciler emits `Action::FinalizeFailed` carrying
/// `Some(TerminalCondition::Completed { exit_code: 0 })`. This is the
/// canonical AC for step 02-04.
#[test]
fn workload_lifecycle_natural_exit_emits_typed_terminal_unit_completed() {
    let nodes = one_node_map("local");
    let mut allocations = BTreeMap::new();
    allocations
        .insert(aid("alloc-payments-0"), alloc_clean_exit("alloc-payments-0", "payments", "local"));

    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let view = WorkloadLifecycleView::default();
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let r = WorkloadLifecycle::canonical();
    let (actions, _next) = r.reconcile(&desired, &actual, &view, &tick);

    assert_eq!(
        actions.len(),
        2,
        "Job-kind natural clean exit must emit FinalizeFailed + svid-lifecycle EnqueueEvaluation per ADR-0067 D5b; got {actions:?}"
    );
    match &actions[0] {
        Action::FinalizeFailed { alloc_id, terminal } => {
            assert_eq!(alloc_id.as_str(), "alloc-payments-0");
            assert_eq!(
                *terminal,
                Some(TerminalCondition::Completed { exit_code: 0 }),
                "Job-kind clean exit must stamp Completed {{ exit_code: 0 }}",
            );
        }
        other => panic!("expected FinalizeFailed for Job-kind clean exit, got {other:?}"),
    }
}

/// Pending → Running → Terminal exit N (non-zero) under Job kind: the
/// reconciler emits `Action::FinalizeFailed` carrying
/// `Some(TerminalCondition::Failed { exit_code: N })`.
#[test]
fn workload_lifecycle_natural_exit_emits_typed_terminal_unit_failed() {
    let nodes = one_node_map("local");
    let mut allocations = BTreeMap::new();
    allocations.insert(
        aid("alloc-payments-0"),
        alloc_crashed_with_exit("alloc-payments-0", "payments", "local", 1),
    );

    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let view = WorkloadLifecycleView::default();
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let r = WorkloadLifecycle::canonical();
    let (actions, _next) = r.reconcile(&desired, &actual, &view, &tick);

    assert_eq!(
        actions.len(),
        2,
        "Job-kind natural failed exit must emit FinalizeFailed + svid-lifecycle EnqueueEvaluation per ADR-0067 D5b; got {actions:?}"
    );
    match &actions[0] {
        Action::FinalizeFailed { alloc_id, terminal } => {
            assert_eq!(alloc_id.as_str(), "alloc-payments-0");
            assert_eq!(
                *terminal,
                Some(TerminalCondition::Failed { exit_code: Some(1) }),
                "Job-kind exit_code=1 must stamp Failed {{ exit_code: 1 }}",
            );
        }
        other => panic!("expected FinalizeFailed for Job-kind crash, got {other:?}"),
    }
}

/// Regression: signal-killed alloc (exit_code: None) must carry
/// `TerminalCondition::Failed { exit_code: None }`, not `Some(0)`.
#[test]
fn signal_killed_alloc_carries_none_exit_code_in_failed_terminal() {
    let nodes = one_node_map("local");
    let mut allocations = BTreeMap::new();
    let mut row = alloc_crashed_with_exit("alloc-payments-0", "payments", "local", 1);
    row.reason = Some(TransitionReason::WorkloadCrashedImmediately {
        exit_code: None,
        signal: None,
        stderr_tail: None,
    });
    allocations.insert(aid("alloc-payments-0"), row);

    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let view = WorkloadLifecycleView::default();
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let r = WorkloadLifecycle::canonical();
    let (actions, _next) = r.reconcile(&desired, &actual, &view, &tick);

    match &actions[0] {
        Action::FinalizeFailed { terminal, .. } => {
            assert_eq!(
                *terminal,
                Some(TerminalCondition::Failed { exit_code: None }),
                "signal-killed alloc must carry exit_code: None, not Some(0)",
            );
        }
        other => panic!("expected FinalizeFailed with None exit_code, got {other:?}"),
    }
}

/// CONTRACT_SHAPE: bounded-change (one finalization, exact exit code, unchanged private View).
/// Outcome anchor: DISCUSS Elevator Pitch
#[test]
fn unreported_pre_ready_vmm_exit_finalizes_once_without_restart_or_view_change() {
    let nodes = one_node_map("local");
    let alloc = alloc_unreported_pre_ready_exit(None);
    let allocations = BTreeMap::from([(alloc.alloc_id.clone(), alloc)]);
    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState { allocations, ..desired.clone() };
    let mut restart_counts = BTreeMap::new();
    restart_counts.insert(aid("alloc-payments-0"), 4);
    let view = WorkloadLifecycleView {
        restart_counts,
        last_failure_seen_at: BTreeMap::new(),
        issued_generation: BTreeMap::from([(aid("alloc-payments-0"), 17)]),
        reclaim_attempts: BTreeMap::new(),
        reclaim_emitted_at: BTreeMap::new(),
        paced_emissions: BTreeMap::new(),
    };
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::ZERO));

    let (actions, next_view) =
        WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick);

    let finalizations = actions
        .iter()
        .filter(|action| matches!(action, Action::FinalizeFailed { .. }))
        .collect::<Vec<_>>();
    assert_eq!(finalizations.len(), 1, "exactly one finalization is allowed");
    assert_eq!(actions.len(), 2, "one finalization plus the svid-lifecycle evaluation");
    assert!(matches!(
        finalizations[0],
        Action::FinalizeFailed {
            terminal: Some(TerminalCondition::Failed { exit_code: None }),
            ..
        }
    ));
    assert!(!actions.iter().any(|action| matches!(action, Action::RestartAllocation { .. })));
    assert_eq!(
        actions.iter().filter(|action| matches!(action, Action::EnqueueEvaluation { .. })).count(),
        1,
        "the bounded complement is exactly the svid-lifecycle evaluation",
    );
    assert_eq!(next_view, view, "classification must not mutate private reconciliation View");
}

/// A Job whose VM was killed for exceeding its memory limit (a host observation: the VM's
/// cgroup `oom_kill` counter rose). The kill happened after the guest command ran, or before it
/// was released: the row is the same either way (feature `guest-network-activation-bound`,
/// ADR-0380 D4.6, obligation T-19 (e); the during-activation half is driven through the shim in
/// `action_shim::guest_activation_acceptance::bound::exit_facts`).
fn alloc_oom_killed() -> AllocStatusRow {
    let mut row = alloc_crashed_with_exit("alloc-payments-0", "payments", "local", 1);
    row.reason =
        Some(TransitionReason::VmOutOfMemory { limit_bytes: 134_217_728, oom_kill_count: 1 });
    row.restart_count = 0;
    row
}

/// A Job killed for exceeding its memory limit is a natural exit that is never restarted and
/// finalises `Failed { exit_code: None }`: the kill is a host observation and no exit code
/// exists, so the terminal never carries the fabricated `Some(0)`.
///
/// Pending (D4.6): `classify_natural_exit_terminal` has no `VmOutOfMemory` arm today and falls
/// through to `Failed { exit_code: Some(0) }`.
/// CONTRACT_SHAPE: bounded-change (one finalization, no exit code, no restart, unchanged View).
#[test]
fn a_job_killed_for_out_of_memory_finalises_failed_with_no_exit_code() {
    let nodes = one_node_map("local");
    let alloc = alloc_oom_killed();
    let allocations = BTreeMap::from([(alloc.alloc_id.clone(), alloc)]);
    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("payments"),
        job: Some(make_job("payments")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Job,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState { allocations, ..desired.clone() };
    let view = WorkloadLifecycleView {
        restart_counts: BTreeMap::new(),
        last_failure_seen_at: BTreeMap::new(),
        issued_generation: BTreeMap::new(),
        reclaim_attempts: BTreeMap::new(),
        reclaim_emitted_at: BTreeMap::new(),
        paced_emissions: BTreeMap::new(),
    };
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::ZERO));

    let (actions, next_view) =
        WorkloadLifecycle::canonical().reconcile(&desired, &actual, &view, &tick);

    assert!(
        !actions.iter().any(|action| matches!(action, Action::RestartAllocation { .. })),
        "an out-of-memory-killed Job is a natural exit and is never restarted: {actions:?}"
    );
    let finalizations = actions
        .iter()
        .filter(|action| matches!(action, Action::FinalizeFailed { .. }))
        .collect::<Vec<_>>();
    assert_eq!(finalizations.len(), 1, "exactly one finalization is allowed: {actions:?}");
    assert!(
        matches!(
            finalizations[0],
            Action::FinalizeFailed {
                terminal: Some(TerminalCondition::Failed { exit_code: None }),
                ..
            }
        ),
        "an out-of-memory-killed Job finalises Failed with no exit code: {finalizations:?}"
    );
    assert_eq!(next_view, view, "classification must not mutate the private reconciliation View");
}

// -------------------------------------------------------------------
// Service-kind regression guard — existing semantics preserved
// -------------------------------------------------------------------

/// Service-kind preserves its existing semantics: a Failed alloc with
/// restart budget remaining flows through the `RestartAllocation`
/// branch (NOT the natural-exit branch). This test pins the
/// no-regression invariant of step 02-04.
#[test]
fn service_kind_failed_alloc_preserves_restart_branch() {
    let nodes = one_node_map("local");
    let mut allocations = BTreeMap::new();
    allocations
        .insert(aid("alloc-svc-0"), alloc_crashed_with_exit("alloc-svc-0", "svc", "local", 1));

    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("svc"),
        job: Some(make_job("svc")),
        desired_to_stop: false,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Service,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid("svc"),
        job: Some(make_job("svc")),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::Service,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor: overdrive_core::aggregate::lineage::AllocFloor::ZERO,
    };
    // Budget remaining: attempts == 0 < ceiling.
    let mut restart_counts = BTreeMap::new();
    restart_counts.insert(aid("alloc-svc-0"), 0);
    let view = WorkloadLifecycleView {
        restart_counts,
        last_failure_seen_at: BTreeMap::new(),
        issued_generation: BTreeMap::new(),
        reclaim_attempts: BTreeMap::new(),
        reclaim_emitted_at: BTreeMap::new(),
        paced_emissions: BTreeMap::new(),
    };
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let r = WorkloadLifecycle::canonical();
    let (actions, _next) = r.reconcile(&desired, &actual, &view, &tick);

    assert_eq!(
        actions.len(),
        3,
        "Service-kind Failed-with-budget must emit RestartAllocation + service-lifecycle EnqueueEvaluation per GAP-9 + svid-lifecycle EnqueueEvaluation per ADR-0067 D5b; got {actions:?}"
    );
    match &actions[0] {
        Action::RestartAllocation { .. } => {}
        other => panic!("Service-kind regression: expected RestartAllocation, got {other:?}"),
    }
}
