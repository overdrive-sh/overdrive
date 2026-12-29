//! Shared fixtures and proptest strategies for the
//! `overdrive_core::scheduler` acceptance tests.
//!
//! Migrated from the deleted `overdrive-scheduler` crate per ADR-0074.
//! Mirrors `crates/overdrive-core/tests/acceptance/aggregate_roundtrip.rs`
//! generator shape — DNS-1123-style labels for ID newtypes, bounded
//! resource ranges that exercise both fits-everywhere and exhausted
//! cases.
//!
//! # Phase-1 capacity model
//!
//! `AllocStatusRow` carries no per-alloc `Resources` field today (see
//! `overdrive_core::traits::observation_store::AllocStatusRow`; pinned
//! REUSE AS-IS by `docs/feature/phase-1-first-workload/design/wave-
//! decisions.md`). The scheduler therefore treats each `Running`
//! allocation targeting a node as reserving the resource envelope of
//! the *new* workload being placed — adequate for Phase 1's
//! homogeneous-workload first-fit semantics. Phase 2+ will add a
//! `resources` field to `AllocStatusRow` and switch the scheduler to
//! per-alloc accounting.

#![allow(dead_code)] // helpers are referenced from sibling modules; nextest
// sees each module file independently.

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use proptest::prelude::*;

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver};
use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};

// ---------------------------------------------------------------------------
// Hand-built fixtures (used by point-tests that don't need proptest)
// ---------------------------------------------------------------------------

#[must_use]
pub fn nid(s: &str) -> NodeId {
    NodeId::new(s).expect("valid NodeId")
}

#[must_use]
pub fn jid(s: &str) -> WorkloadId {
    WorkloadId::new(s).expect("valid WorkloadId")
}

#[must_use]
pub fn aid(s: &str) -> AllocationId {
    AllocationId::new(s).expect("valid AllocationId")
}

#[must_use]
pub fn region(s: &str) -> Region {
    Region::new(s).expect("valid Region")
}

#[must_use]
pub const fn res(millicores: u32, memory_size: u64) -> Resources {
    Resources { cpu: CpuQuantity::from_millis(millicores), memory: ByteSize::new(memory_size) }
}

#[must_use]
pub fn make_node(id: &str, capacity: Resources) -> Node {
    Node { id: nid(id), region: region("local"), capacity }
}

#[must_use]
pub fn make_job(id: &str, resources: Resources) -> Job {
    Job {
        id: jid(id),
        replicas: NonZeroU32::new(1).expect("1 is non-zero"),
        resources,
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

#[must_use]
pub fn make_alloc_running(alloc_id: &str, workload_id: &str, target_node: &str) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: aid(alloc_id),
        workload_id: jid(workload_id),
        node_id: nid(target_node),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter: 1, writer: nid(target_node) },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Running state carries fixed wall-clock.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Scheduler placement fixtures are host-netns shapes — no
        // canonical workload address (AllocStatusRowV2 additive field,
        // GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

#[must_use]
pub fn make_alloc_terminated(
    alloc_id: &str,
    workload_id: &str,
    target_node: &str,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: aid(alloc_id),
        workload_id: jid(workload_id),
        node_id: nid(target_node),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter: 1, writer: nid(target_node) },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: Terminated state was Running first.
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        // Host-netns fixture — no canonical workload address
        // (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

// ---------------------------------------------------------------------------
// Proptest strategies
// ---------------------------------------------------------------------------

const ALPHA: &str = "abcdefghijklmnopqrstuvwxyz";
const ALNUM_DASH: &str = "abcdefghijklmnopqrstuvwxyz0123456789-";
const ALNUM: &str = "abcdefghijklmnopqrstuvwxyz0123456789";

/// Valid DNS-1123 label matching `WorkloadId` / `NodeId` / `Region` shape.
/// Same generator overdrive-core uses in `aggregate_roundtrip.rs`.
pub fn valid_label() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(ALPHA.chars().collect::<Vec<_>>()).prop_map(|c| c.to_string()),
        (
            proptest::sample::select(ALPHA.chars().collect::<Vec<_>>()),
            prop::collection::vec(
                proptest::sample::select(ALNUM_DASH.chars().collect::<Vec<_>>()),
                0..=10,
            ),
            proptest::sample::select(ALNUM.chars().collect::<Vec<_>>()),
        )
            .prop_map(|(first, interior, last)| {
                let mut s = String::with_capacity(2 + interior.len());
                s.push(first);
                s.extend(interior);
                s.push(last);
                s
            }),
    ]
}

/// An arbitrary valid `Resources` envelope. Bounded so the proptest
/// exercises both "fits everywhere" and "exhausted" cases.
pub fn arb_resources() -> impl Strategy<Value = Resources> {
    (0u32..=64_000u32, 1u64..=(64u64 * 1024 * 1024 * 1024)).prop_map(|(millicores, memory_size)| {
        Resources { cpu: CpuQuantity::from_millis(millicores), memory: ByteSize::new(memory_size) }
    })
}

/// An arbitrary valid `Node` with the given id label.
fn arb_node_with_id(id: String) -> impl Strategy<Value = Node> {
    arb_resources().prop_map(move |capacity| Node {
        id: NodeId::new(&id).expect("valid NodeId"),
        region: Region::new("local").expect("'local' is a valid Region"),
        capacity,
    })
}

/// A small `BTreeMap<NodeId, Node>` (1..=4 entries) suitable for
/// per-scenario placement testing.
pub fn arb_node_map() -> BoxedStrategy<BTreeMap<NodeId, Node>> {
    prop::collection::vec(valid_label(), 1..=4)
        .prop_flat_map(|labels| {
            let dedup: Vec<String> = {
                let mut seen = std::collections::BTreeSet::new();
                labels.into_iter().filter(|l| seen.insert(l.clone())).collect()
            };
            let strategies: Vec<_> = dedup.into_iter().map(arb_node_with_id).collect();
            strategies.prop_map(|nodes| {
                let mut map = BTreeMap::new();
                for n in nodes {
                    map.insert(n.id.clone(), n);
                }
                map
            })
        })
        .boxed()
}

/// An arbitrary valid `Job`.
pub fn arb_job() -> impl Strategy<Value = Job> {
    (valid_label(), 1u32..=64u32, arb_resources()).prop_map(|(id, replicas, resources)| Job {
        id: WorkloadId::new(&id).expect("valid WorkloadId"),
        replicas: NonZeroU32::new(replicas).expect("replicas > 0"),
        resources,
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
}

/// A small `Vec<AllocStatusRow>` (0..=4 entries) referencing the given
/// node ID set. Each alloc targets one of the input nodes uniformly at
/// random — this matches the §18 observation row shape: only allocations
/// pinned to a node by the placement reconciler appear here.
pub fn arb_allocs_for_nodes(node_ids: Vec<NodeId>) -> BoxedStrategy<Vec<AllocStatusRow>> {
    if node_ids.is_empty() {
        return Just(Vec::<AllocStatusRow>::new()).boxed();
    }
    let max_idx = node_ids.len() - 1;
    (prop::collection::vec((0usize..=max_idx, valid_label(), valid_label(), any::<bool>()), 0..=4),)
        .prop_map(move |(rows,)| {
            rows.into_iter()
                .map(|(idx, alloc_label, job_label, is_running)| {
                    let target = node_ids[idx].clone();
                    AllocStatusRow {
                        alloc_id: AllocationId::new(&alloc_label).expect("valid AllocationId"),
                        workload_id: WorkloadId::new(&job_label).expect("valid WorkloadId"),
                        node_id: target.clone(),
                        reason: None,
                        detail: None,
                        terminal: None,
                        stderr_tail: None,
                        kind: overdrive_core::aggregate::WorkloadKind::Service,
                        state: if is_running {
                            AllocState::Running
                        } else {
                            AllocState::Terminated
                        },
                        updated_at: LogicalTimestamp { counter: 1, writer: target },
                        listeners: Vec::new(),
                        // GAP-1 subsidiary: Running/Terminated both
                        // carry the fixed wall-clock (Terminated was
                        // Running first).
                        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(
                            1_700_000_000,
                        ))),
                        // Host-netns placement fixture — no canonical
                        // workload address (AllocStatusRowV2 additive
                        // field, GH #241).
                        workload_addr: None,
                        last_terminated: None,
                        restart_count: 0,
                        ordinal: overdrive_core::id::AllocationOrdinal::first(),
                    }
                })
                .collect()
        })
        .boxed()
}
