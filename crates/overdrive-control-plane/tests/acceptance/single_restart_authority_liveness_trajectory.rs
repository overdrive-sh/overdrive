//! S-ROH-A-06 (PRIMARY) — ADR-0087 single-restart-authority end-to-end
//! trajectory: liveness-Fail → `ServiceLifecycle` `StopAllocation` →
//! shim writes `Stopped { by: LivenessProbe }` → `WorkloadLifecycle`
//! `RestartAllocation` (restart_counts++) → … → exhaust →
//! `ServiceFailed { LivenessProbeFailed }`.
//!
//! This composes BOTH reconcilers' pure `reconcile` driving ports across
//! simulated cadences, threading the observed `AllocStatusRow` and the
//! `WorkloadLifecycleView.restart_counts` budget exactly as the runtime
//! + action-shim would (the shim's `StopAllocation` writes the
//! action-supplied `terminal` verbatim; each `RestartAllocation` carries the
//! terminal predecessor and a distinct Running successor). The load-bearing property this pins is
//! the ADR-0087 crux: the liveness cause travels ONLY on the shared
//! observed row's terminal — `ServiceLifecycle` reads no restart budget,
//! `WorkloadLifecycle` owns the single budget spanning the whole loop —
//! and the exhaustion terminal is the cause-aware
//! `ServiceFailed { LivenessProbeFailed }`, NOT `BackoffExhausted`.
//! CONTRACT_SHAPE: bounded-change (emit-only reconcile decisions +
//! View evolution observed across the trajectory).

#![allow(clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::too_many_lines)]
#![allow(
    clippy::doc_markdown,
    clippy::doc_lazy_continuation,
    reason = "acceptance-test docs name bare API identifiers and arrow-continued prose"
)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{
    ServiceFailureReason, StoppedBy, TerminalCondition, TransitionReason,
};
use overdrive_reconcilers::service_lifecycle::{
    ServiceAllocFact, ServiceLifecycleReconciler, ServiceLifecycleState, ServiceLifecycleView,
};
use overdrive_reconcilers::{
    RESTART_BACKOFF_CEILING, WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView,
};

use overdrive_testing::placement;

placement!(host_pure);

const WORKLOAD: &str = "svc";
const NODE: &str = "local";

fn aid(s: &str) -> AllocationId {
    AllocationId::new(s).expect("valid AllocationId")
}
fn jid(s: &str) -> WorkloadId {
    WorkloadId::new(s).expect("valid WorkloadId")
}
fn nid(s: &str) -> NodeId {
    NodeId::new(s).expect("valid NodeId")
}

fn allocation_id(attempt: u32) -> AllocationId {
    aid(&format!("alloc-svc-{attempt}"))
}

fn tick_at(now_unix_secs: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(now_unix_secs)),
        tick: now_unix_secs,
        deadline: now + Duration::from_secs(1),
        // One tick per evaluation, each with its own nonce: the runtime draws a nonce per
        // evaluation, and the evaluation instants of a trajectory are distinct.
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes(
            u128::from(now_unix_secs).to_le_bytes(),
        ),
    }
}

// ---- ServiceLifecycle side ----

fn liveness_running_fact(alloc_id: &AllocationId) -> ServiceAllocFact {
    let status = ProbeStatus::Fail { last_fail_reason: "liveness refused".to_string() };
    let probe_idx = ProbeIdx::new(0);
    ServiceAllocFact {
        stable_committed: false,
        alloc_id: alloc_id.clone(),
        phase: overdrive_reconcilers::service_lifecycle::ServiceAllocPhase::Running(
            overdrive_reconcilers::service_lifecycle::ServiceBackendIdentity {
                spiffe: overdrive_core::SpiffeId::for_workload(&jid(WORKLOAD)),
                ip: std::net::Ipv4Addr::LOCALHOST,
            },
        ),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1))),
        latest_startup_probe: None,
        latest_startup_probe_observed_at: None,
        startup_attempts_required: u32::MAX,
        startup_deadline: Duration::from_secs(60),
        mechanic_summary: "tcp 0.0.0.0:8080".to_string(),
        startup_probes_empty: false,
        latest_readiness_probe: None,
        has_readiness_probe: false,
        readiness_success_threshold: 1,
        latest_liveness_probe: Some(status.clone()),
        has_liveness_probe: true,
        // threshold 1 → a single Fail this tick trips the terminate.
        liveness_failure_threshold: 1,
        probe_rows: BTreeMap::from([(
            (ProbeRole::Liveness, probe_idx),
            ProbeResultRow {
                alloc_id: alloc_id.clone(),
                probe_idx,
                role: ProbeRole::Liveness,
                status,
                last_observed_at_unix_ms: 1,
                run_seq: ProbeRunSeq::FIRST,
                same_status_runs: SameStatusRuns::ONE,
            },
        )]),
    }
}

fn service_state(fact: ServiceAllocFact) -> ServiceLifecycleState {
    let mut allocs = BTreeMap::new();
    allocs.insert(fact.alloc_id.clone(), fact);
    ServiceLifecycleState {
        allocs,
        service_dataplane: BTreeMap::new(),
        observed_backend_rows: BTreeMap::new(),
    }
}

// ---- WorkloadLifecycle side ----

fn make_job() -> Job {
    Job {
        id: jid(WORKLOAD),
        replicas: NonZeroU32::new(1).expect("1 is non-zero"),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/bin/serve".to_string(),
            args: vec![],
            kernel: "/kernel".to_string(),
            rootfs: "/rootfs".to_string(),
            nested_virtualization: false,
        }),
    }
}

fn one_node_map() -> BTreeMap<NodeId, Node> {
    let mut m = BTreeMap::new();
    m.insert(
        nid(NODE),
        Node {
            id: nid(NODE),
            region: Region::new("local").expect("valid Region"),
            capacity: Resources {
                cpu: CpuQuantity::from_millis(4_000),
                memory: ByteSize::new(8 * 1024 * 1024 * 1024),
            },
        },
    );
    m
}

/// A Terminated alloc row carrying the liveness terminal the shim writes
/// after a `ServiceLifecycle` liveness `StopAllocation`: `reason =
/// Stopped { by: Reconciler }` (shim hardcode), cause on `terminal`.
fn terminated_by_liveness(alloc_id: &AllocationId, counter: u64) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc_id.clone(),
        workload_id: jid(WORKLOAD),
        node_id: nid(NODE),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter, writer: nid(NODE) },
        reason: Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
        detail: None,
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

fn workload_states(row: AllocStatusRow) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let base = |allocs: BTreeMap<AllocationId, AllocStatusRow>| WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid(WORKLOAD),
        job: Some(make_job()),
        desired_to_stop: false,
        generation: 1,
        nodes: one_node_map(),
        allocations: allocs,
        workload_kind: WorkloadKind::Service,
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
    let mut actual_allocs = BTreeMap::new();
    actual_allocs.insert(row.alloc_id.clone(), row);
    // max issued_generation == desired.generation is set on the View; the
    // desired/actual states both carry generation 1.
    (base(BTreeMap::new()), base(actual_allocs))
}

/// S-ROH-A-06 — the full liveness restart-loop trajectory converges to
/// `ServiceFailed { LivenessProbeFailed }` under one unified restart
/// budget, cross-read-free.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn liveness_restart_loop_trajectory_exhausts_to_service_failed() {
    let sl = ServiceLifecycleReconciler::new();
    let wl = WorkloadLifecycle::canonical();

    // Single shared budget lives here, threaded across every cadence.
    let mut wl_view = WorkloadLifecycleView {
        issued_generation: BTreeMap::from([(allocation_id(0), 1)]),
        ..WorkloadLifecycleView::default()
    };
    // ServiceLifecycle's private counter View (never carries budget).
    let sl_view = ServiceLifecycleView::default();

    // Cycles 0..CEILING each restart; the CEILING-th cycle finalises. The first allocation is a
    // fixture; every later one is the successor the previous cycle's restart issued.
    let mut current = allocation_id(0);
    let mut seen = vec![current.clone()];
    for cycle in 0..=RESTART_BACKOFF_CEILING {
        let now_secs = 100 + u64::from(cycle) * 10; // advance well past the 1s backoff window

        // --- ServiceLifecycle: liveness threshold → StopAllocation ---
        let (sl_actions, _sl_next) = sl.reconcile(
            &ServiceLifecycleState::default(),
            &service_state(liveness_running_fact(&current)),
            &sl_view,
            &tick_at(now_secs),
        );
        let sl_stops: Vec<_> =
            sl_actions.iter().filter(|a| matches!(a, Action::StopAllocation { .. })).collect();
        assert_eq!(
            sl_stops.len(),
            1,
            "cycle {cycle}: ServiceLifecycle emits exactly one StopAllocation; got {sl_actions:?}",
        );
        assert!(
            matches!(
                sl_stops[0],
                Action::StopAllocation {
                    terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
                    ..
                }
            ),
            "cycle {cycle}: the terminate carries Stopped {{ by: LivenessProbe }}; got {sl_actions:?}",
        );
        assert!(
            !sl_actions.iter().any(|a| matches!(
                a,
                Action::RestartAllocation { .. } | Action::FinalizeFailed { .. }
            )),
            "cycle {cycle}: ServiceLifecycle reads no budget and makes no restart/finalize decision",
        );

        // --- shim: write the Terminated row (cause on `terminal`) ---
        let row = terminated_by_liveness(&current, 2 + u64::from(cycle));
        let (desired, actual) = workload_states(row);

        // --- WorkloadLifecycle: sole restart authority ---
        let (wl_actions, wl_next) = wl.reconcile(&desired, &actual, &wl_view, &tick_at(now_secs));
        wl_view = wl_next;

        if cycle < RESTART_BACKOFF_CEILING {
            let restarts: Vec<_> = wl_actions
                .iter()
                .filter(|a| matches!(a, Action::RestartAllocation { .. }))
                .collect();
            assert_eq!(
                restarts.len(),
                1,
                "cycle {cycle}: below ceiling WorkloadLifecycle restarts under its single budget; got {wl_actions:?}",
            );
            let successor = match restarts[0] {
                Action::RestartAllocation { alloc_id, spec, .. } => {
                    assert_eq!(
                        alloc_id, &current,
                        "cycle {cycle}: current accepted row is predecessor"
                    );
                    assert!(
                        !seen.contains(&spec.alloc),
                        "cycle {cycle}: replacement uses fresh successor"
                    );
                    spec.alloc.clone()
                }
                other => panic!("expected RestartAllocation, got {other:?}"),
            };
            assert_eq!(
                wl_view.restart_counts.get(&successor).copied(),
                Some(cycle + 1),
                "cycle {cycle}: the shared budget is carried and incremented on the successor",
            );
            assert_eq!(
                wl_view.restart_counts.get(&current).copied(),
                (cycle > 0).then_some(cycle),
                "cycle {cycle}: earlier accepted successor remains immutable issued-ID history",
            );
            assert_eq!(
                wl_view.last_failure_seen_at.get(&successor),
                Some(&UnixInstant::from_unix_duration(Duration::from_secs(now_secs)))
            );
            assert!(
                !wl_actions.iter().any(|a| matches!(a, Action::FinalizeFailed { .. })),
                "cycle {cycle}: below ceiling nothing is finalised; got {wl_actions:?}",
            );
            // The accepted successor becomes the current Running fixture for
            // the next cadence; the predecessor remains historical.
            seen.push(successor.clone());
            current = successor;
        } else {
            // Ceiling: cause-aware exhaustion terminal, NOT BackoffExhausted.
            let terminal = wl_actions.iter().find_map(|a| match a {
                Action::FinalizeFailed { terminal: Some(t), .. } => Some(t),
                _ => None,
            });
            assert_eq!(
                terminal,
                Some(&TerminalCondition::ServiceFailed {
                    reason: ServiceFailureReason::LivenessProbeFailed {
                        probe_idx: 0,
                        attempts: RESTART_BACKOFF_CEILING,
                    },
                }),
                "ceiling: the liveness loop finalises ServiceFailed(LivenessProbeFailed), \
                 NOT BackoffExhausted; got {wl_actions:?}",
            );
            assert!(
                !wl_actions.iter().any(|a| matches!(a, Action::RestartAllocation { .. })),
                "ceiling: no further RestartAllocation; got {wl_actions:?}",
            );
            assert!(wl_actions.iter().any(|action| matches!(
                action,
                Action::FinalizeFailed { alloc_id, .. } if alloc_id == &current
            )));
        }
    }

    // The unified budget was drawn down entirely by liveness kills.
    assert_eq!(
        wl_view.restart_counts.get(&current).copied(),
        Some(RESTART_BACKOFF_CEILING),
        "the current successor carries the one workload budget at exhaustion",
    );
}
