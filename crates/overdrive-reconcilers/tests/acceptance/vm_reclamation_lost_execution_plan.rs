//! `plan_reclamation` over an allocation no host surface names (feature
//! `restart-history-across-replacement`, D16, ADR-0442; feature-delta section 3.4f, Gate G-7): a
//! non-terminal allocation whose supervision claim is free and whose scope, run directory and clone
//! are all gone is a lost execution, and the planner emits `ReclaimAllocation` for it.
//!
//! CONTRACT_SHAPE: pure-function (proptest). Facts in, actions out; the planner reads no port.
//!
//! At HEAD the planner takes its candidates from the host surfaces only, so the allocation is never a
//! candidate and the lost-execution property is RED. The cases that hold at HEAD (a held claim, an
//! unavailable enumeration, a terminal row) are GUARDs: they pin that the new case authorises only on
//! a free claim and a non-terminal row. `VmAllocFacts::terminal: bool` cannot yet tell `Pending` from
//! `Running`; the phase cases (`Pending` and `Terminal` emit nothing) are authored under
//! `pending_owner_api/vm_reclamation_phase_planner.rs`.
//!
//! Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use std::collections::BTreeSet;

use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::Action;
use overdrive_reconcilers::{SupervisionSet, VmAllocFacts, VmReclamationState, plan_reclamation};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn alloc(n: u32) -> AllocationId {
    AllocationId::new(&format!("alloc-lost-{n}")).expect("alloc id")
}

fn workload() -> WorkloadId {
    WorkloadId::new("payments").expect("workload id")
}

/// `desired` holds every allocation of `ids` with the given terminality; `actual` names no host
/// surface at all and holds the given supervision set.
fn state(
    ids: &BTreeSet<u32>,
    terminal: bool,
    supervision: SupervisionSet,
) -> (VmReclamationState, VmReclamationState) {
    let mut desired = VmReclamationState::default();
    for n in ids {
        desired.allocations.insert(alloc(*n), VmAllocFacts { workload_id: workload(), terminal });
    }
    let actual = VmReclamationState { supervision, ..VmReclamationState::default() };
    (desired, actual)
}

proptest! {
    #![proptest_config(config())]

    /// Every non-terminal allocation that holds no claim and that no host surface names is planned
    /// for reclamation, and only those: a supervised one is left alone.
    #[test]
    #[should_panic(expected = "the planner emitted nothing for a Running allocation no host surface names")]
    fn a_non_terminal_allocation_with_no_surface_and_no_claim_is_planned_for_reclamation(
        ids in prop::collection::btree_set(0u32..1000, 1..6),
        held_mask in prop::collection::vec(any::<bool>(), 6),
    ) {
        let held: BTreeSet<AllocationId> = ids
            .iter()
            .zip(held_mask.iter())
            .filter(|(_, held)| **held)
            .map(|(n, _)| alloc(*n))
            .collect();
        let (desired, actual) = state(&ids, false, SupervisionSet::Observed(held.clone()));
        let planned: BTreeSet<AllocationId> = plan_reclamation(&desired, &actual)
            .into_iter()
            .map(|action| match action {
                Action::ReclaimAllocation { alloc_id } => alloc_id,
                other => panic!("unexpected action {other:?}"),
            })
            .collect();
        let expected: BTreeSet<AllocationId> =
            ids.iter().map(|n| alloc(*n)).filter(|a| !held.contains(a)).collect();
        prop_assert_eq!(
            planned,
            expected,
            "the planner emitted nothing for a Running allocation no host surface names"
        );
    }

    /// A terminal row with no surface plans nothing, and an unavailable supervision enumeration
    /// authorises nothing: neither kills an execution on an unknown claim.
    #[test]
    fn a_terminal_row_or_an_unavailable_enumeration_plans_nothing_for_an_allocation_with_no_surface(
        ids in prop::collection::btree_set(0u32..1000, 1..6),
    ) {
        let (desired, actual) = state(&ids, true, SupervisionSet::Observed(BTreeSet::new()));
        prop_assert!(plan_reclamation(&desired, &actual).is_empty(), "a terminal row was planned");
        let (desired, actual) = state(&ids, false, SupervisionSet::Unavailable);
        prop_assert!(plan_reclamation(&desired, &actual).is_empty(), "an unavailable set authorised");
    }
}
