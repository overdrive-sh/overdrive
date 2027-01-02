//! `plan_reclamation` over the allocation's phase (feature `restart-history-across-replacement`, D16,
//! ADR-0442; feature-delta section 3.4f "Facts" and "Planner", Gate G-7).
//!
//! At activation, delete its HEAD-compilable twin `vm_reclamation_lost_execution_plan.rs` (this file
//! supersedes it with `VmAllocPhase`).
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs `VmAllocFacts.phase: VmAllocPhase` (`Pending`,
//! `Running`, `Terminal`), the in-place replacement of `VmAllocFacts.terminal: bool`. The activating
//! step moves this file up one directory, adds its `mod` line and runs it RED first (the `Pending`
//! case fails while the bool cannot tell it from `Running`).
//!
//! CONTRACT_SHAPE: pure-function (proptest). Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use std::collections::BTreeSet;

use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::Action;
use overdrive_core::traits::vm_host_state::ScopeFacts;
use overdrive_reconcilers::{
    SupervisionSet, VmAllocFacts, VmAllocPhase, VmReclamationState, plan_reclamation,
};
use proptest::prelude::*;

fn alloc() -> AllocationId {
    AllocationId::new("alloc-lost-0").expect("alloc id")
}

fn facts(phase: VmAllocPhase) -> VmAllocFacts {
    VmAllocFacts { workload_id: WorkloadId::new("payments").expect("workload id"), phase }
}

fn plan(phase: VmAllocPhase, supervision: SupervisionSet, surface: bool) -> Vec<Action> {
    let mut desired = VmReclamationState::default();
    desired.allocations.insert(alloc(), facts(phase));
    let mut actual = VmReclamationState { supervision, ..VmReclamationState::default() };
    if surface {
        actual.host.scopes.insert(alloc(), ScopeFacts::default());
    }
    plan_reclamation(&desired, &actual)
}

fn free() -> SupervisionSet {
    SupervisionSet::Observed(BTreeSet::new())
}

/// `Running`, no surface, claim free: emits. Claim held or enumeration unavailable: nothing.
#[test]
fn a_running_allocation_with_no_surface_is_reclaimed_only_on_a_free_claim() {
    assert_eq!(
        plan(VmAllocPhase::Running, free(), false),
        vec![Action::ReclaimAllocation { alloc_id: alloc() }]
    );
    assert!(plan(VmAllocPhase::Running, SupervisionSet::Observed(BTreeSet::from([alloc()])), false).is_empty());
    assert!(plan(VmAllocPhase::Running, SupervisionSet::Unavailable, false).is_empty());
}

/// `Pending` (`EndLaunch` and boot's closer own it) and `Terminal` allocations with no surface emit
/// nothing, over any supervision set.
#[test]
fn a_pending_or_terminal_allocation_with_no_surface_emits_nothing() {
    for phase in [VmAllocPhase::Pending, VmAllocPhase::Terminal] {
        for supervision in [free(), SupervisionSet::Unavailable, SupervisionSet::Observed(BTreeSet::from([alloc()]))] {
            assert!(plan(phase, supervision, false).is_empty(), "{phase:?} planned a reclaim");
        }
    }
}

proptest! {
    /// With a surface present, the existing table is unchanged for `Running`.
    #[test]
    fn a_running_allocation_with_a_surface_keeps_the_existing_table(held in any::<bool>()) {
        let supervision = if held {
            SupervisionSet::Observed(BTreeSet::from([alloc()]))
        } else {
            free()
        };
        let expect = if held { Vec::new() } else { vec![Action::ReclaimAllocation { alloc_id: alloc() }] };
        prop_assert_eq!(plan(VmAllocPhase::Running, supervision, true), expect);
    }
}
