//! `WorkloadLifecycle::reconcile` **retains** a Service-kind workload's VIP
//! across a transient stop while the workload stays declared.
//!
//! Per ADR-0049 (amendment 2026-06-28 — **withhold-not-release**): the
//! `ServiceVipAllocator` holds a content-addressed memo keyed by
//! `spec_digest`. The VIP is an identity bound to the *declared*
//! workload, released ONLY on intent withdrawal (`desired.job.is_none()`)
//! — symmetric with the dial-by-name frontend `F` (ADR-0072
//! `FrontendAddrAllocator::release` = deletion-only). A
//! stopped-or-crashed-but-still-declared Service (`desired.job.is_some()`)
//! RETAINS its VIP. This SUPERSEDES the prior release-on-terminal trigger
//! (§ 6 / amendment 2026-05-15) that fired on any terminal alloc; #251
//! (RCA: `docs/analysis/rca-251-withhold-on-stop.md`) is the defect that
//! motivated the reversal — releasing on stop nulled the bridge's
//! name-retraction input and the stopped name resolved forever.
//!
//! Per-layer scope: this step exercises the reconciler's emission
//! contract only. It does NOT instantiate an action shim or an
//! allocator.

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
use overdrive_core::id::{AllocationId, ContentHash, NodeId, Region, WorkloadId};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};

// -------------------------------------------------------------------
// Fixtures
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
    TickContext { now, now_unix, tick: 0, deadline: now + Duration::from_secs(1) }
}

/// Construct an alloc row in a terminal state — `state: Terminated`
/// with a `terminal: Some(Stopped { by: Operator })` claim — matching
/// the shape the action shim writes after a `StopAllocation` for a
/// service workload.
fn alloc_terminal_operator_stopped(
    alloc_id: &str,
    workload_id: &str,
    node_id: &str,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: aid(alloc_id),
        workload_id: jid(workload_id),
        node_id: nid(node_id),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter: 2, writer: nid(node_id) },
        reason: Some(TransitionReason::Stopped { by: StoppedBy::Operator }),
        detail: None,
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Terminated state was Running first.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns acceptance fixture — no canonical workload address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
    }
}

fn fake_spec_digest() -> ContentHash {
    ContentHash::of(b"service-vip-03-01-fixture-digest")
}

/// Build a Service `(desired, actual)` pair whose only observed
/// allocation is terminal.
///
/// `declared` selects the intent-presence axis the new
/// withhold-not-release gate keys on:
/// - `declared == true`  → `desired.job = Some(_)` (intent retained; a
///   stop retains the spec key, so `desired_to_stop` is also true). The
///   VIP MUST be retained.
/// - `declared == false` → `desired.job = None` (intent withdrawn /
///   logical deletion). The VIP MUST be released.
fn service_state_with_terminal_alloc(
    workload_id: &str,
    spec_digest: Option<ContentHash>,
    declared: bool,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let nodes = one_node_map("local");
    let mut allocations = BTreeMap::new();
    allocations.insert(
        aid("alloc-payments-0"),
        alloc_terminal_operator_stopped("alloc-payments-0", workload_id, "local"),
    );

    let desired = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid(workload_id),
        job: if declared { Some(make_job(workload_id)) } else { None },
        // A stop intent retains the spec key, so a declared-but-stopped
        // Service carries both desired_to_stop AND desired.job.is_some().
        desired_to_stop: declared,
        generation: 0,
        nodes: nodes.clone(),
        allocations: BTreeMap::new(),
        workload_kind: WorkloadKind::Service,
        service_spec_digest: spec_digest,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
    };
    let actual = WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: jid(workload_id),
        job: Some(make_job(workload_id)),
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind: WorkloadKind::Service,
        service_spec_digest: spec_digest,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
    };
    (desired, actual)
}

// -------------------------------------------------------------------
// Withhold-not-release (ADR-0049 amendment 2026-06-28) — scenarios
// -------------------------------------------------------------------

/// WITHHOLD (#251 regression — RED on the old release-on-terminal gate):
/// a Service whose intent is STILL DECLARED (`desired.job.is_some()`)
/// but whose alloc reached a terminal stop MUST NOT emit
/// `Action::ReleaseServiceVip`. The VIP is an identity retained across
/// the stopped-but-declared window, symmetric with the frontend `F`.
///
/// On the superseded gate this emitted a release (which evicted the VIP
/// memo mid-stop and broke the bridge's name-retraction → #251). On the
/// new deletion gate it emits nothing and the View is unchanged.
#[test]
fn declared_service_with_terminal_alloc_retains_vip() {
    let digest = fake_spec_digest();
    let (desired, actual) =
        service_state_with_terminal_alloc("payments", Some(digest), /* declared */ true);
    let view = WorkloadLifecycleView::default();
    let tick = fresh_tick(Instant::now(), UnixInstant::from_unix_duration(Duration::from_secs(0)));

    let r = WorkloadLifecycle::canonical();
    let (actions, _) = r.reconcile(&desired, &actual, &view, &tick);

    let release_count =
        actions.iter().filter(|a| matches!(a, Action::ReleaseServiceVip { .. })).count();
    assert_eq!(
        release_count, 0,
        "a still-declared Service (desired.job.is_some()) with a terminal alloc MUST \
         retain its VIP — release is deletion-only per ADR-0049 (2026-06-28); got {actions:?}",
    );
}
