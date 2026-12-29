//! The allocation ordinal rule, and every place `WorkloadLifecycle` picks "the newest"
//! allocation, at the `WorkloadLifecycle::reconcile` and `current_alloc` driving ports.
//!
//! Allocation ids are opaque (`alloc-` plus 32 lowercase hex): nothing parses a position out of
//! one, and their text order says nothing about creation order. The creation order of a
//! workload's allocations is the `ordinal` its rows carry. Every fixture here gives its rows ids
//! whose text order is the REVERSE of their ordinal order, so a rule that reads the id text, or
//! the iteration order of the id-keyed map, picks the wrong allocation.
//!
//! * Ordinal rule: the ordinal a reconcile issues is `max(floor, 1 + greatest in-scope ordinal)`,
//!   and the first allocation of an empty in-scope set is `max(floor, 1)`.
//! * One reconcile names at most one allocation id that `actual.allocations` does not hold.
//! * `current_alloc` selects the greatest ordinal.
//! * `start_rules`: the highest-ordinal Running row, or the highest-ordinal natural-exit row,
//!   decides.
//! * A redeclare after a completed deletion cannot mint an id an earlier incarnation used.
//!
//! CONTRACT_SHAPE: pure-function over `(desired, actual, view, tick)`; the observable is the
//! returned actions.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::str::FromStr;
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
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::TransitionReason;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_reconcilers::{
    WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView, current_alloc,
};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

const WORKLOAD: &str = "payments-v2";

/// Sixteen distinct hex digits, used to give rows ids that sort in a chosen order.
const HEX: [char; 16] =
    ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f'];

fn config() -> ProptestConfig {
    ProptestConfig { cases: 64, failure_persistence: None, ..ProptestConfig::default() }
}

fn wid(raw: &str) -> WorkloadId {
    WorkloadId::new(raw).expect("valid workload id")
}

fn nid(raw: &str) -> NodeId {
    NodeId::new(raw).expect("valid node id")
}

fn ord(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("a valid ordinal")
}

/// `alloc-` plus 32 repeats of `digit`: opaque ids whose text order is the digit order.
fn opaque(digit: char) -> AllocationId {
    AllocationId::new(&format!("alloc-{}", digit.to_string().repeat(32))).expect("opaque id")
}

const fn instant(seconds: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(seconds))
}

fn tick(seconds: u64) -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: instant(seconds),
        tick: seconds,
        deadline: now + Duration::from_secs(1),
        nonce: TickNonce::from_bytes([7; 16]),
    }
}

fn job() -> Job {
    Job {
        id: wid(WORKLOAD),
        replicas: NonZeroU32::new(1).expect("one replica"),
        resources: Resources {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: WorkloadDriver::Vm(Vm {
            volume: None,
            command: "/sbin/workload".to_owned(),
            args: vec!["--serve".to_owned()],
            kernel: "/srv/vm/kernel".to_owned(),
            rootfs: "/srv/vm/rootfs.ext4".to_owned(),
            nested_virtualization: false,
        }),
    }
}

fn node() -> Node {
    Node {
        id: nid("local"),
        region: Region::new("local").expect("valid region"),
        capacity: Resources {
            cpu: CpuQuantity::from_millis(4_000),
            memory: ByteSize::new(8 * 1024 * 1024 * 1024),
        },
    }
}

/// A row of the workload under `alloc` carrying `ordinal`. The LWW counter is the REVERSE of the
/// ordinal (`1000 - ordinal`), so an `updated_at` read picks the oldest allocation too.
fn row(alloc: &AllocationId, ordinal: u32, state: AllocState) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc.clone(),
        workload_id: wid(WORKLOAD),
        node_id: nid("local"),
        state,
        updated_at: LogicalTimestamp { counter: 1_000 - u64::from(ordinal), writer: nid("local") },
        reason: Some(TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(23),
            signal: None,
            stderr_tail: Some("workload failed".to_owned()),
        }),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(instant(10)),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ord(ordinal),
    }
}

/// Rows for the given ordinals (ascending), each in `state`, whose ids sort in the reverse of
/// the ordinal order: the lowest ordinal holds the greatest id text.
fn reversed_id_rows(ordinals: &BTreeSet<u32>, state: AllocState) -> Vec<AllocStatusRow> {
    ordinals
        .iter()
        .enumerate()
        .map(|(index, ordinal)| row(&opaque(HEX[15 - 3 * index]), *ordinal, state))
        .collect()
}

fn floor(raw: u32) -> AllocFloor {
    AllocFloor::from_str(&raw.to_string()).expect("a valid floor")
}

fn states(
    kind: WorkloadKind,
    rows: Vec<AllocStatusRow>,
    ordinal_floor: AllocFloor,
) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
    let allocations: BTreeMap<AllocationId, AllocStatusRow> =
        rows.into_iter().map(|row| (row.alloc_id.clone(), row)).collect();
    let make = |allocations: BTreeMap<AllocationId, AllocStatusRow>| WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: wid(WORKLOAD),
        job: Some(job()),
        desired_to_stop: false,
        generation: 0,
        nodes: BTreeMap::from([(nid("local"), node())]),
        allocations,
        workload_kind: kind,
        service_spec_digest: None,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments: GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: BTreeMap::new(),
        },
        deletion: None,
        ordinal_floor,
    };
    (make(BTreeMap::new()), make(allocations))
}

fn reconcile(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
) -> Vec<Action> {
    WorkloadLifecycle::canonical().reconcile(desired, actual, view, &tick(20)).0
}

/// The allocation a launch action issues: its id and its ordinal.
fn issued(actions: &[Action]) -> Option<(AllocationId, AllocationOrdinal)> {
    actions.iter().find_map(|action| match action {
        Action::StartAllocation { alloc_id, ordinal, .. } => Some((alloc_id.clone(), *ordinal)),
        Action::RestartAllocation { spec, ordinal, .. } => Some((spec.alloc.clone(), *ordinal)),
        _ => None,
    })
}

/// Every allocation id the actions name.
fn named_ids(actions: &[Action]) -> BTreeSet<AllocationId> {
    let mut ids = BTreeSet::new();
    for action in actions {
        match action {
            Action::StartAllocation { alloc_id, spec, .. }
            | Action::RestartAllocation { alloc_id, spec, .. } => {
                ids.insert(alloc_id.clone());
                ids.insert(spec.alloc.clone());
            }
            Action::StopAllocation { alloc_id, .. } | Action::FinalizeFailed { alloc_id, .. } => {
                ids.insert(alloc_id.clone());
            }
            _ => {}
        }
    }
    ids
}

fn ordinal_sets() -> impl Strategy<Value = BTreeSet<u32>> {
    proptest::collection::btree_set(1u32..60, 1..=4)
}

proptest! {
    #![proptest_config(config())]

    /// With allocations held, the ordinal a reconcile issues is one above the greatest in-scope
    /// ordinal, or the incarnation floor when that is higher.
    ///
    /// Pending-RED until the issue rule reads ordinals (activating step: 03-01): today the
    /// ordinal is derived from the id's text, which an opaque id does not carry.
    #[test]
    #[should_panic(expected = "the issued ordinal must be max(floor, 1 + greatest in-scope ordinal)")]
    fn the_issued_ordinal_is_one_above_the_greatest_held_ordinal_or_the_floor(
        ordinals in ordinal_sets(),
        raw_floor in 0u32..80,
    ) {
        let rows = reversed_id_rows(&ordinals, AllocState::Failed);
        let (desired, actual) = states(WorkloadKind::Service, rows, floor(raw_floor));

        let actions = reconcile(&desired, &actual, &WorkloadLifecycleView::default());

        let greatest = *ordinals.iter().next_back().expect("at least one ordinal");
        let expected = ord(raw_floor.max(greatest + 1));
        let got = issued(&actions).map(|(_, ordinal)| ordinal);
        prop_assert_eq!(
            got,
            Some(expected),
            "the issued ordinal must be max(floor, 1 + greatest in-scope ordinal): \
             held {:?}, floor {}, actions {:?}",
            ordinals,
            raw_floor,
            actions,
        );
    }

    /// The first allocation of an empty in-scope set is numbered `max(floor, 1)`: a redeclared
    /// workload continues from its floor, never from 1.
    ///
    /// Pending-RED until the issue rule reads the floor (activating step: 03-01): today a
    /// workload with no rows is always numbered 1.
    #[test]
    #[should_panic(expected = "the first ordinal of an empty scope must be max(floor, 1)")]
    fn the_first_ordinal_of_an_empty_scope_is_the_floor_or_one(raw_floor in 0u32..80) {
        let (desired, actual) =
            states(WorkloadKind::Service, Vec::new(), floor(raw_floor));

        let actions = reconcile(&desired, &actual, &WorkloadLifecycleView::default());

        let got = issued(&actions).map(|(_, ordinal)| ordinal);
        prop_assert_eq!(
            got,
            Some(ord(raw_floor.max(1))),
            "the first ordinal of an empty scope must be max(floor, 1): floor {}, actions {:?}",
            raw_floor,
            actions,
        );
    }

    /// One reconcile names at most one allocation id that the rows it was given do not hold,
    /// whatever the rows' states, the View's restart counts and the desired generation.
    ///
    /// GREEN on arrival, no activator: the reconciler places one successor per tick today and
    /// keeps doing so.
    #[test]
    fn one_reconcile_names_at_most_one_allocation_id_absent_from_actual(
        ordinals in ordinal_sets(),
        state_picks in proptest::collection::vec(0usize..5, 4),
        generation in 0u64..3,
        counted in proptest::collection::vec(0u32..6, 4),
        raw_floor in 0u32..80,
    ) {
        const STATES: [AllocState; 5] = [
            AllocState::Pending,
            AllocState::Running,
            AllocState::Failed,
            AllocState::Terminated,
            AllocState::Draining,
        ];
        let mut rows = reversed_id_rows(&ordinals, AllocState::Failed);
        let mut view = WorkloadLifecycleView::default();
        for (index, held) in rows.iter_mut().enumerate() {
            held.state = STATES[state_picks[index]];
            view.restart_counts.insert(held.alloc_id.clone(), counted[index]);
        }
        let (desired, mut actual) = states(WorkloadKind::Service, rows, floor(raw_floor));
        actual.generation = generation;
        let mut desired = desired;
        desired.generation = generation;

        let actions = reconcile(&desired, &actual, &view);

        let held: BTreeSet<AllocationId> = actual.allocations.keys().cloned().collect();
        let absent: Vec<AllocationId> =
            named_ids(&actions).into_iter().filter(|id| !held.contains(id)).collect();
        prop_assert!(
            absent.len() <= 1,
            "at most one allocation id absent from actual may be named: {:?}",
            absent,
        );
    }

    /// `current_alloc` picks the row with the greatest ordinal, whatever the order of the slice
    /// and whatever the ids' text and the LWW counters say.
    ///
    /// Pending-RED until selection reads ordinals (activating step: 02-01): today it parses the
    /// id's attempt suffix, which an opaque id does not carry.
    #[test]
    #[should_panic(expected = "current_alloc must pick the greatest ordinal")]
    fn current_alloc_picks_the_greatest_ordinal(
        ordinals in ordinal_sets(),
        rotation in 0usize..4,
    ) {
        let mut rows = reversed_id_rows(&ordinals, AllocState::Failed);
        let len = rows.len();
        rows.rotate_left(rotation % len);
        let refs: Vec<&AllocStatusRow> = rows.iter().collect();

        let current = current_alloc(&refs).map(|picked| picked.ordinal);

        let greatest = *ordinals.iter().next_back().expect("at least one ordinal");
        prop_assert_eq!(
            current,
            Some(ord(greatest)),
            "current_alloc must pick the greatest ordinal: held {:?}",
            ordinals,
        );
    }

    /// A workload redeclared after a completed deletion mints an id that no allocation of an
    /// earlier incarnation held.
    ///
    /// The earlier incarnation's rows are out of scope (`actual.allocations` is empty) and the
    /// floor is raised, so the rows say nothing. What keeps the id fresh is the View: its
    /// `restart_counts` keys are the chain of every id an earlier incarnation issued, and they
    /// are not scoped by the floor. While ids are minted from an attempt suffix the mint steps
    /// above the greatest suffix in that chain; once ids are random it holds by the nonce
    /// differing from every earlier nonce. GREEN on arrival and kept GREEN by every later step.
    #[test]
    fn a_redeclared_workload_never_mints_an_id_an_earlier_incarnation_held(
        earlier_attempts in proptest::collection::btree_set(0u32..40, 1..=6),
        earlier_opaque in proptest::collection::btree_set(0usize..16, 0..=3),
        raw_floor in 1u32..120,
    ) {
        let mut earlier: BTreeSet<AllocationId> = earlier_attempts
            .iter()
            .map(|attempt| {
                AllocationId::new(&format!("alloc-{WORKLOAD}-{attempt}")).expect("id")
            })
            .collect();
        earlier.extend(earlier_opaque.iter().map(|digit| opaque(HEX[*digit])));
        let mut view = WorkloadLifecycleView::default();
        for id in &earlier {
            view.restart_counts.insert(id.clone(), 1);
        }
        let (desired, actual) = states(WorkloadKind::Service, Vec::new(), floor(raw_floor));

        let actions = reconcile(&desired, &actual, &view);

        let minted = issued(&actions).map(|(id, _)| id);
        prop_assert!(minted.is_some(), "a redeclared workload must place an allocation: {:?}", actions);
        let minted = minted.expect("checked above");
        prop_assert!(
            !earlier.contains(&minted),
            "a redeclared workload must not reuse an earlier incarnation's id: minted {}, earlier {:?}",
            minted,
            earlier,
        );
    }
}

/// Two Running allocations, the lower ordinal holding the lexically first id. The workload has a
/// newer generation pending, so the reconciler ends the Running instance it finds: the one it
/// finds is the highest-ordinal Running row, never the first by id text.
///
/// Pending-RED until selection reads ordinals (activating step: 02-01): today the current row of
/// an opaque id is unknown and the Running row found is the lexically first.
#[test]
#[should_panic(expected = "the highest-ordinal Running allocation must be the one ended")]
fn the_highest_ordinal_running_allocation_decides() {
    let lower = opaque('2');
    let higher = opaque('d');
    let rows = vec![row(&lower, 1, AllocState::Running), row(&higher, 2, AllocState::Running)];
    let (mut desired, mut actual) = states(WorkloadKind::Service, rows, AllocFloor::ZERO);
    desired.generation = 1;
    actual.generation = 1;

    let actions = reconcile(&desired, &actual, &WorkloadLifecycleView::default());

    let stopped: Vec<AllocationId> = actions
        .iter()
        .filter_map(|action| match action {
            Action::StopAllocation { alloc_id, .. } => Some(alloc_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        stopped,
        vec![higher],
        "the highest-ordinal Running allocation must be the one ended, not the first by id: {actions:?}",
    );
}

/// A Job holds two allocations that both exited on their own, the lower ordinal holding the
/// lexically first id. The reconciler finalises the Job on the exit it finds: the
/// highest-ordinal one.
///
/// Pending-RED until selection reads ordinals (activating step: 02-01): today the exit found is
/// the lexically first.
#[test]
#[should_panic(expected = "the highest-ordinal natural exit must be the one finalised")]
fn the_highest_ordinal_natural_exit_decides() {
    let lower = opaque('2');
    let higher = opaque('d');
    let rows =
        vec![row(&lower, 1, AllocState::Terminated), row(&higher, 2, AllocState::Terminated)];
    let (desired, actual) = states(WorkloadKind::Job, rows, AllocFloor::ZERO);

    let actions = reconcile(&desired, &actual, &WorkloadLifecycleView::default());

    let finalised: Vec<AllocationId> = actions
        .iter()
        .filter_map(|action| match action {
            Action::FinalizeFailed { alloc_id, .. } => Some(alloc_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        finalised,
        vec![higher],
        "the highest-ordinal natural exit must be the one finalised, not the first by id: {actions:?}",
    );
}
