//! Operator TCP tunnel — pure instance selection (feature-delta C5).
//!
//! Story: US-OTT-4 (always land on the live instance; `--alloc` pins one;
//! the choice is deterministic). Boundary scenario 4 in its row-hint half: a
//! stale or foreign row is never selected. Tier 1, default lane.
//!
//! `select_tunnel_allocation` is a scaffold today, so each scenario keeps its
//! full body and is pending via `#[should_panic]` with the scaffold message.
//! `updated_at` orderings are generated with one writer, so only the pinned
//! counter ordering is exercised (the contract does not pin a cross-writer
//! order).

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_control_plane::tunnel::{TunnelRefusal, select_tunnel_allocation};
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use proptest::collection::vec;
use proptest::prelude::*;
use std::net::Ipv4Addr;

use overdrive_testing::placement;

placement!(host_pure);

fn wl(name: &str) -> WorkloadId {
    WorkloadId::new(name).expect("valid workload id")
}
fn node(name: &str) -> NodeId {
    NodeId::new(name).expect("valid node id")
}
fn alloc(index: usize) -> AllocationId {
    AllocationId::new(&format!("alloc-{index:02}")).expect("valid allocation id")
}

/// One generated row: which workload / node it is on, its state, counter, and
/// whether it carries a workload address.
#[derive(Debug, Clone)]
struct Spec {
    workload: u8,
    node: u8,
    state: AllocState,
    counter: u64,
    has_addr: bool,
}

fn row(index: usize, spec: &Spec) -> AllocStatusRow {
    let writer = node("writer");
    AllocStatusRow {
        alloc_id: alloc(index),
        workload_id: wl(["herdr-box", "payments"][usize::from(spec.workload)]),
        node_id: node(["n1", "n2"][usize::from(spec.node)]),
        state: spec.state,
        updated_at: LogicalTimestamp { counter: spec.counter, writer },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: spec
            .has_addr
            .then(|| Ipv4Addr::new(100, 95, 0, 10 + u8::try_from(index).unwrap_or(0))),
        last_terminated: None,
        restart_count: 0,
    }
}

fn rows_of(specs: &[Spec]) -> Vec<AllocStatusRow> {
    specs.iter().enumerate().map(|(i, s)| row(i, s)).collect()
}

fn state_strategy() -> impl Strategy<Value = AllocState> {
    prop_oneof![
        3 => Just(AllocState::Running),
        1 => Just(AllocState::Pending),
        1 => Just(AllocState::Draining),
        1 => Just(AllocState::Suspended),
        1 => Just(AllocState::Terminated),
        1 => Just(AllocState::Failed),
    ]
}

fn spec_strategy() -> impl Strategy<Value = Spec> {
    (0_u8..2, 0_u8..2, state_strategy(), 0_u64..4, any::<bool>()).prop_map(
        |(workload, node, state, counter, has_addr)| Spec {
            workload,
            node,
            state,
            counter,
            has_addr,
        },
    )
}

fn eligible(spec: &Spec) -> bool {
    spec.workload == 0 && spec.node == 0 && spec.state == AllocState::Running && spec.has_addr
}

fn cfg() -> ProptestConfig {
    ProptestConfig {
        cases: 64,
        max_shrink_iters: 0,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(cfg())]

    /// US-OTT-4: the selected allocation is always an eligible row (this
    /// workload, this node, Running, with a workload address); a row of any
    /// other workload, node or state, or without an address, is never chosen.
    ///
    /// Boundary scenario: 3 (an unrelated sibling is untouched). Tier 1.
    /// Contract shape: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn selection_never_returns_an_ineligible_row(specs in vec(spec_strategy(), 0..10)) {
        let rows = rows_of(&specs);
        if let Ok(chosen) = select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None) {
            let index = rows.iter().position(|r| r.alloc_id == chosen).expect("a chosen row exists");
            prop_assert!(eligible(&specs[index]), "chose {:?}", specs[index]);
        }
    }

    /// US-OTT-4: with no pin, an eligible row exists iff selection succeeds,
    /// and the choice is the eligible row with the greatest `updated_at`
    /// (ties: the greatest `AllocationId`).
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn selection_picks_the_newest_eligible_row_and_breaks_ties_by_allocation_id(
        specs in vec(spec_strategy(), 0..10),
    ) {
        let rows = rows_of(&specs);
        let best = specs
            .iter()
            .enumerate()
            .filter(|(_, s)| eligible(s))
            .max_by_key(|(i, s)| (s.counter, alloc(*i)))
            .map(|(i, _)| alloc(i));
        let outcome = select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None);
        if let Some(expected) = best {
            prop_assert_eq!(outcome, Ok(expected));
        } else {
            let refused = matches!(outcome, Err(TunnelRefusal::NoRunningInstance { .. }));
            prop_assert!(refused);
        }
    }

    /// US-OTT-4 (deterministic): the answer does not depend on the order the
    /// observation store lists rows in.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn selection_is_independent_of_row_order(
        specs in vec(spec_strategy(), 0..10),
        seed in any::<u64>(),
    ) {
        let rows = rows_of(&specs);
        let mut shuffled = rows.clone();
        // A deterministic permutation derived from the seed (rotate and reverse).
        if !shuffled.is_empty() {
            let by = usize::try_from(seed % shuffled.len() as u64).unwrap_or(0);
            shuffled.rotate_left(by);
            if seed % 2 == 0 {
                shuffled.reverse();
            }
        }
        prop_assert_eq!(
            select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None),
            select_tunnel_allocation(&shuffled, &wl("herdr-box"), &node("n1"), None)
        );
    }

    /// US-OTT-4 (pin): a pinned allocation is returned when eligible, however
    /// many newer eligible rows exist; otherwise the refusal is
    /// `AllocNotRunning`, never a silent fall back to another instance.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn a_pin_selects_exactly_that_instance_or_is_refused(
        specs in vec(spec_strategy(), 1..10),
        pick in 0_usize..10,
    ) {
        let rows = rows_of(&specs);
        let pin = alloc(pick % specs.len());
        let outcome = select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), Some(&pin));
        if eligible(&specs[pick % specs.len()]) {
            prop_assert_eq!(outcome, Ok(pin));
        } else {
            prop_assert_eq!(outcome, Err(TunnelRefusal::AllocNotRunning));
        }
    }

    /// US-OTT-1 / US-OTT-4: `NoRunningInstance` names the distinct states the
    /// workload's rows have on this node (rows of other workloads or nodes
    /// are not reported), each state once.
    ///
    /// Contract shape: pure-function. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn no_running_instance_reports_the_distinct_observed_states(
        specs in vec(spec_strategy(), 0..10),
    ) {
        let rows = rows_of(&specs);
        prop_assume!(!specs.iter().any(eligible));
        let expected: BTreeSet<String> = specs
            .iter()
            .filter(|s| s.workload == 0 && s.node == 0)
            .map(|s| format!("{:?}", s.state))
            .collect();
        let Err(TunnelRefusal::NoRunningInstance { workload, observed }) =
            select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None)
        else {
            return Err(TestCaseError::fail("expected NoRunningInstance"));
        };
        prop_assert_eq!(workload, wl("herdr-box"), "the refusal names the workload asked for");
        let reported: Vec<String> = observed.iter().map(|s| format!("{s:?}")).collect();
        prop_assert_eq!(reported.len(), expected.len(), "each state is reported once");
        // Pinned ordering: ascending in `AllocState`'s declaration (`Ord`)
        // order, deduplicated; strictly ascending also proves no duplicate.
        let ranks: Vec<u8> = observed.iter().map(|s| state_rank(*s)).collect();
        prop_assert!(ranks.windows(2).all(|w| w[0] < w[1]), "observed is strictly ascending: {observed:?}");
        prop_assert_eq!(reported.into_iter().collect::<BTreeSet<_>>(), expected);
    }
}

/// US-OTT-1 edge: a workload with no rows at all is `NoRunningInstance` with
/// nothing observed.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_workload_with_no_rows_has_no_running_instance() {
    assert_eq!(
        select_tunnel_allocation(&[], &wl("herdr-box"), &node("n1"), None),
        Err(TunnelRefusal::NoRunningInstance { workload: wl("herdr-box"), observed: Vec::new() })
    );
}

/// US-OTT-4 edge: a pin takes precedence over emptiness: pinning on a node
/// with no rows is `AllocNotRunning` (the operator named something that is
/// not a Running instance), not `NoRunningInstance`.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn pinning_with_no_rows_is_an_unrunning_allocation() {
    assert_eq!(
        select_tunnel_allocation(&[], &wl("herdr-box"), &node("n1"), Some(&alloc(0))),
        Err(TunnelRefusal::AllocNotRunning)
    );
}

/// US-OTT-4 (boundary scenario 3): a Running instance of another workload on
/// this node cannot be reached by pinning it under this workload's name.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn pinning_another_workloads_instance_is_refused() {
    let rows = rows_of(&[Spec {
        workload: 1,
        node: 0,
        state: AllocState::Running,
        counter: 3,
        has_addr: true,
    }]);
    assert_eq!(
        select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), Some(&alloc(0))),
        Err(TunnelRefusal::AllocNotRunning)
    );
}

/// US-OTT-4 edge: a Running row with no workload address is not dialable and
/// is skipped in favour of an older addressed Running row.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_running_row_without_an_address_is_skipped() {
    let rows = rows_of(&[
        Spec { workload: 0, node: 0, state: AllocState::Running, counter: 1, has_addr: true },
        Spec { workload: 0, node: 0, state: AllocState::Running, counter: 9, has_addr: false },
    ]);
    assert_eq!(select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None), Ok(alloc(0)));
}

/// US-OTT-4: two Running instances with equal `updated_at` resolve to the
/// greatest `AllocationId`, the documented tie-break.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn equal_timestamps_resolve_to_the_greatest_allocation_id() {
    let rows = rows_of(&[
        Spec { workload: 0, node: 0, state: AllocState::Running, counter: 5, has_addr: true },
        Spec { workload: 0, node: 0, state: AllocState::Running, counter: 5, has_addr: true },
    ]);
    assert_eq!(select_tunnel_allocation(&rows, &wl("herdr-box"), &node("n1"), None), Ok(alloc(1)));
}

/// Position of a state in `AllocState`'s declaration order, the order the
/// design pins for the refusal's `observed` list.
const fn state_rank(state: AllocState) -> u8 {
    match state {
        AllocState::Pending => 0,
        AllocState::Running => 1,
        AllocState::Draining => 2,
        AllocState::Suspended => 3,
        AllocState::Terminated => 4,
        AllocState::Failed => 5,
    }
}
