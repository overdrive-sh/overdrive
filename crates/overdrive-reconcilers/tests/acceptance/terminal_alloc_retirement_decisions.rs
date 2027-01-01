//! The decisions of `WorkloadLifecycle` do not depend on the rows retirement removes, and its next
//! View names only rows it holds or ids it issues (terminal-alloc-retirement D2, D6; ADR-0417,
//! ADR-0418; feature-delta section 3.4 "Behaviour-preservation obligation" and "View prune"; gates
//! G-1 and G-2).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)`, the pure surface (no hydration, no store). Oracle: the `Action`s and the next
//! `View` it returns. Tier 1, default lane: layer 1 of the layered discipline, so every property is a
//! proptest (Mandate 9).
//!
//! Everything here compiles against HEAD: none of it names `Action::RetireAllocations`. The
//! equivalence property is a GUARD that holds today (the rows retirement will remove are already
//! decision-irrelevant) and must keep holding; it is the proof the design's retention rule (ADR-0417)
//! is sound, and a falsification would be a design defect. The prune property is PENDING (RED today:
//! the View keeps keys of rows no longer held). The named-set properties, which need the action, are
//! in `pending_owner_api/terminal_alloc_retirement_planner.rs` and reuse the generators here.
//!
//! The teardown stage `RetiringAllocations` is not covered here: `Deletion` has private fields, so no
//! test outside this crate can build a deleting state. RULING (TAR-40): its predicate is specified
//! and tested in the `#[cfg(test)]` module of `src/workload_lifecycle.rs` beside the existing
//! `stage_satisfied` and `plan_teardown` tests, written by the DELIVER step that adds the stage;
//! the end-to-end obligations are the composed tests `deletion.rs` and `leases.rs` of
//! `overdrive-control-plane` (a deleted workload holds no row; a leased row delays completion).
//!
//! The generators restate the retention rule independently of the planner (`retained`); the only
//! drift these files can have is the shape of `WorkloadLifecycleState`: the D8 step removes
//! `ordinal_floor` from `state`, and restart-history's slice adds `incarnation`.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use overdrive_core::aggregate::lineage::AllocFloor;
use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestAttachmentOccupancy;
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, Region, WorkloadId};
use overdrive_core::reconcilers::{Action, Reconciler, TickContext, TickNonce};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::Resources;
use overdrive_core::traits::guest_attachment_view::GuestAttachmentLease;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::TransitionReason;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{
    RESTART_BACKOFF_CEILING, WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView,
};
use proptest::prelude::*;

pub const WORKLOAD: &str = "payments";

pub fn wid() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("valid workload id")
}

pub fn nid() -> NodeId {
    NodeId::new("local").expect("valid node id")
}

pub fn ord(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("a valid ordinal")
}

/// `alloc-` plus 32 hex digits derived from `n`: opaque, random-looking, order unrelated to ordinal.
pub fn opaque(n: u32) -> AllocationId {
    let scrambled = n.wrapping_mul(0x9e37_79b1).rotate_left(7);
    AllocationId::new(&format!(
        "alloc-{scrambled:08x}{scrambled:08x}{scrambled:08x}{scrambled:08x}"
    ))
    .expect("opaque id")
}

pub const fn instant(seconds: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(seconds))
}

pub fn tick() -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: instant(20),
        tick: 20,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

fn job() -> Job {
    Job {
        id: wid(),
        replicas: NonZeroU32::new(1).expect("one replica"),
        resources: Resources {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/sbin/workload".to_owned(),
            args: vec![],
            kernel: "/srv/vm/kernel".to_owned(),
            rootfs: "/srv/vm/rootfs.ext4".to_owned(),
            nested_virtualization: false,
        }),
    }
}

fn node() -> Node {
    Node {
        id: nid(),
        region: Region::new("local").expect("valid region"),
        capacity: Resources {
            cpu: CpuQuantity::from_millis(4_000),
            memory: ByteSize::new(8 * 1024 * 1024 * 1024),
        },
    }
}

/// The class of a generated row; the model's `rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Pending,
    Running,
    Exited,
    Failed,
    Abandoned,
}

impl Class {
    pub const fn terminal(self) -> bool {
        matches!(self, Self::Exited | Self::Failed | Self::Abandoned)
    }
}

#[derive(Debug, Clone)]
pub struct Generated {
    pub ordinal: u32,
    pub class: Class,
    pub leased: bool,
    pub kind_job: bool,
}

pub fn row(generated: &Generated) -> AllocStatusRow {
    let (state, reason) = match generated.class {
        Class::Pending => (AllocState::Pending, None),
        Class::Running => (AllocState::Running, None),
        Class::Exited => (AllocState::Terminated, None),
        Class::Failed => (
            AllocState::Failed,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(23),
                signal: None,
                stderr_tail: None,
            }),
        ),
        Class::Abandoned => (AllocState::Terminated, Some(TransitionReason::LaunchSuperseded)),
    };
    AllocStatusRow {
        alloc_id: opaque(generated.ordinal),
        workload_id: wid(),
        node_id: nid(),
        state,
        updated_at: LogicalTimestamp {
            counter: 1_000 - u64::from(generated.ordinal),
            writer: nid(),
        },
        reason,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: if generated.kind_job { WorkloadKind::Job } else { WorkloadKind::Service },
        listeners: Vec::new(),
        started_at: Some(instant(10)),
        workload_addr: None,
        ordinal: ord(generated.ordinal),
        last_terminated: None,
        restart_count: 0,
    }
}

pub fn state(rows: &[Generated], kind_job: bool, generation: u64) -> WorkloadLifecycleState {
    let allocations: BTreeMap<AllocationId, AllocStatusRow> =
        rows.iter().map(|g| (opaque(g.ordinal), row(g))).collect();
    let leases: BTreeMap<AllocationId, GuestAttachmentLease> = rows
        .iter()
        .filter(|g| g.leased)
        .map(|g| (opaque(g.ordinal), GuestAttachmentLease::Retiring))
        .collect();
    WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: wid(),
        job: Some(job()),
        desired_to_stop: false,
        generation,
        nodes: BTreeMap::from([(nid(), node())]),
        allocations,
        workload_kind: if kind_job { WorkloadKind::Job } else { WorkloadKind::Service },
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy {
                held: 0,
                retiring: u32::try_from(leases.len()).expect("small"),
            },
            leases,
        },
        deletion: None,
        // D8 deletes this field; restart-history's slice adds `incarnation`.
        ordinal_floor: AllocFloor::ZERO,
    }
}

pub fn reconcile(
    rows: &[Generated],
    kind_job: bool,
    generation: u64,
    view: &WorkloadLifecycleView,
) -> (Vec<Action>, WorkloadLifecycleView) {
    let empty = state(&[], kind_job, generation);
    WorkloadLifecycle::canonical().reconcile(
        &empty,
        &state(rows, kind_job, generation),
        view,
        &tick(),
    )
}

/// A workload's rows: distinct ordinals 1..=N ascending, each with a class; the planner must be
/// total, so more than one live row is generated too.
pub fn rows_strategy() -> impl Strategy<Value = (Vec<Generated>, bool)> {
    (any::<bool>(), 1_usize..=6).prop_flat_map(|(kind_job, len)| {
        let class = prop_oneof![
            1 => Just(Class::Pending),
            1 => Just(Class::Running),
            3 => Just(Class::Exited),
            3 => Just(Class::Failed),
            2 => Just(Class::Abandoned),
        ];
        proptest::collection::vec((class, prop::bool::weighted(0.25)), len).prop_map(
            move |picked| {
                let rows = picked
                    .into_iter()
                    .enumerate()
                    .map(|(index, (class, leased))| Generated {
                        ordinal: u32::try_from(index + 1).expect("small"),
                        class,
                        // only a terminal row can be pinned by a lease the reclaim has yet to release
                        leased: leased && class.terminal(),
                        kind_job,
                    })
                    .collect();
                (rows, kind_job)
            },
        )
    })
}

/// Restart counts around the ceiling: the decision `restart_decision` turns on is
/// `attempts < RESTART_BACKOFF_CEILING`, so the values that matter are one below, at and above it.
fn counts_strategy() -> impl Strategy<Value = Vec<u32>> {
    let near = prop_oneof![
        Just(0),
        Just(1),
        Just(RESTART_BACKOFF_CEILING - 1),
        Just(RESTART_BACKOFF_CEILING),
        Just(RESTART_BACKOFF_CEILING + 1),
        Just(2 * RESTART_BACKOFF_CEILING),
    ];
    proptest::collection::vec(near, 6)
}

/// The retention rule of ADR-0417, restated independently of the planner: the rows (a) to (e).
pub fn retained(rows: &[Generated], kind_job: bool) -> BTreeSet<u32> {
    let current = rows.iter().map(|g| g.ordinal).max();
    let settled = rows
        .iter()
        .filter(|g| !matches!(g.class, Class::Abandoned | Class::Pending))
        .map(|g| g.ordinal)
        .max();
    // A Job's natural exit (`is_natural_exit`): the highest-ordinal terminal row that is neither an
    // abandoned launch, an operator stop nor a platform reclaim, so an `Exited` or a `Failed` row.
    let natural = if kind_job {
        rows.iter()
            .filter(|g| matches!(g.class, Class::Exited | Class::Failed))
            .map(|g| g.ordinal)
            .max()
    } else {
        None
    };
    rows.iter()
        .filter(|g| {
            !g.class.terminal()
                || Some(g.ordinal) == current
                || Some(g.ordinal) == settled
                || Some(g.ordinal) == natural
                || g.leased
        })
        .map(|g| g.ordinal)
        .collect()
}

/// A View that holds a key for every row whose ordinal `keep` accepts, with restart counts taken
/// from `counts` (near the ceiling), a failure instant for every ended row and the generation each
/// was issued under.
fn view_for(
    rows: &[Generated],
    counts: &[u32],
    issued_generation: u64,
    keep: impl Fn(u32) -> bool,
) -> WorkloadLifecycleView {
    let mut view = WorkloadLifecycleView::default();
    for (index, g) in rows.iter().enumerate().filter(|(_, g)| keep(g.ordinal)) {
        let id = opaque(g.ordinal);
        view.restart_counts.insert(id.clone(), counts[index % counts.len()]);
        view.issued_generation.insert(id.clone(), issued_generation);
        if g.class.terminal() {
            view.last_failure_seen_at.insert(id, instant(5));
        }
    }
    view
}

/// The per-allocation maps of `view` restricted to `ids`.
fn restricted(view: &WorkloadLifecycleView, ids: &BTreeSet<AllocationId>) -> WorkloadLifecycleView {
    let mut out = view.clone();
    out.restart_counts.retain(|id, _| ids.contains(id));
    out.last_failure_seen_at.retain(|id, _| ids.contains(id));
    out.issued_generation.retain(|id, _| ids.contains(id));
    out.reclaim_attempts.retain(|id, _| ids.contains(id));
    out.reclaim_emitted_at.retain(|id, _| ids.contains(id));
    out
}

/// The allocation ids a tick issues.
pub fn issued(actions: &[Action]) -> BTreeSet<AllocationId> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::StartAllocation { alloc_id, .. } => Some(alloc_id.clone()),
            Action::RestartAllocation { spec, .. } => Some(spec.alloc.clone()),
            _ => None,
        })
        .collect()
}

/// The tick over `all` rows (with the View that holds a key for each) and over `kept` rows (with the
/// View a retained-only workload carries) decides the same actions and the same View on the kept
/// rows' keys and the ids the tick issued.
fn assert_equivalent(
    all: &[Generated],
    kept: &[Generated],
    kind_job: bool,
    counts: &[u32],
    generation: u64,
    issued_generation: u64,
) -> Result<(), TestCaseError> {
    let view_all = view_for(all, counts, issued_generation, |_| true);
    // Counts are indexed by the row's position among all rows, as in `view_all`.
    let kept_ids: BTreeSet<AllocationId> = kept.iter().map(|g| opaque(g.ordinal)).collect();
    let view_kept = restricted(&view_all, &kept_ids);
    let (over_all, next_all) = reconcile(all, kind_job, generation, &view_all);
    let (over_kept, next_kept) = reconcile(kept, kind_job, generation, &view_kept);
    prop_assert_eq!(&over_all, &over_kept, "the actions differ");
    // A restart names the current allocation, the greatest-ordinal row, which is always retained.
    if let Some(current) = all.iter().map(|g| g.ordinal).max() {
        for action in &over_all {
            if let Action::RestartAllocation { alloc_id, .. } = action {
                prop_assert_eq!(
                    alloc_id,
                    &opaque(current),
                    "a restart names a row other than the greatest-ordinal row"
                );
            }
        }
    }
    let mut ids = kept_ids;
    ids.extend(issued(&over_all));
    prop_assert_eq!(
        restricted(&next_all, &ids),
        restricted(&next_kept, &ids),
        "the View differs on the retained and issued keys"
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// D2 behaviour preservation (GUARD): the decisions of the tick over the retained rows, with the
    /// View a retained-only workload carries, equal those over all rows with the View that holds a key
    /// for every row: every action and every per-allocation View key of a retained row or of an id the
    /// tick issued, for restart counts at, below and above `RESTART_BACKOFF_CEILING` and for a desired
    /// generation ahead of or equal to the one each id was issued under.
    #[test]
    fn decisions_over_the_retained_rows_equal_those_over_all_rows(
        (rows, kind_job) in rows_strategy(),
        counts in counts_strategy(),
        generation in 0_u64..=1,
        issued_generation in 0_u64..=1,
    ) {
        let keep = retained(&rows, kind_job);
        let held: Vec<Generated> = rows.iter().filter(|g| keep.contains(&g.ordinal)).cloned().collect();
        assert_equivalent(&rows, &held, kind_job, &counts, generation, issued_generation)?;
    }

    /// D2 behaviour preservation under every `Pending` resolution: the same claim holds for every set
    /// reached from either by resolving any subset of the `Pending` rows to an abandoned launch, a
    /// failure or `Running` (the model's first counterexample, ADR-0417 rule (c); feature-delta
    /// section 3.4). A `Pending` row's resolution is a function of its ordinal, never of its position
    /// in a set, so the two sets resolve the same row the same way. A restart names the current
    /// allocation, which is always retained, so the predecessor is the same in both sets.
    #[test]
    fn decisions_over_the_retained_rows_equal_those_over_all_rows_under_every_pending_resolution(
        (rows, kind_job) in rows_strategy(),
        resolution in proptest::collection::vec(0_u8..4, 6),
        counts in counts_strategy(),
        generation in 0_u64..=1,
        issued_generation in 0_u64..=1,
    ) {
        let keep = retained(&rows, kind_job);
        let resolve = |input: &[Generated]| -> Vec<Generated> {
            input.iter().map(|g| {
                let mut g = g.clone();
                if g.class == Class::Pending {
                    let slot = usize::try_from(g.ordinal - 1).expect("small") % resolution.len();
                    g.class = match resolution[slot] {
                        0 => g.class,
                        1 => Class::Abandoned,
                        2 => Class::Failed,
                        _ => Class::Running,
                    };
                }
                g
            }).collect()
        };
        let held: Vec<Generated> = rows.iter().filter(|g| keep.contains(&g.ordinal)).cloned().collect();
        assert_equivalent(
            &resolve(&rows),
            &resolve(&held),
            kind_job,
            &counts,
            generation,
            issued_generation,
        )?;
    }

    /// D6 (PENDING, RED today): after any tick, every per-allocation key of the next View is a
    /// hydrated row or an id the tick itself issued, whatever stale keys the incoming View held;
    /// and reconciling again over the pruned View changes nothing (fixed point).
    #[test]
    #[should_panic(expected = "stale per-allocation View key")]
    fn the_next_view_names_only_hydrated_rows_or_this_ticks_issue_and_is_a_fixed_point(
        (rows, kind_job) in rows_strategy(),
        stale in proptest::collection::btree_set(100_u32..140, 1..=4),
        counts in counts_strategy(),
        generation in 0_u64..=1,
    ) {
        let mut view = view_for(&rows, &counts, generation, |_| true);
        for s in &stale {
            view.restart_counts.insert(opaque(*s), 1);
            view.last_failure_seen_at.insert(opaque(*s), instant(5));
            view.issued_generation.insert(opaque(*s), 0);
        }
        let (actions, next) = reconcile(&rows, kind_job, generation, &view);
        let held: BTreeSet<AllocationId> = rows.iter().map(|g| opaque(g.ordinal)).collect();
        let issued = issued(&actions);
        for key in next.restart_counts.keys()
            .chain(next.last_failure_seen_at.keys())
            .chain(next.issued_generation.keys())
        {
            prop_assert!(
                held.contains(key) || issued.contains(key),
                "stale per-allocation View key {key}"
            );
        }
        let (_, again) = reconcile(&rows, kind_job, generation, &next);
        prop_assert_eq!(
            again.restart_counts.keys().collect::<Vec<_>>(),
            next.restart_counts.keys().collect::<Vec<_>>()
        );
    }
}
