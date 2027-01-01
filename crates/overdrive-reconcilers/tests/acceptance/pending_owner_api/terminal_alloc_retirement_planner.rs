//! The retirement planner of `WorkloadLifecycle` (terminal-alloc-retirement D2/D3/D6, ADR-0416,
//! ADR-0417, ADR-0418; feature-delta section 3.4; gates G-1 and G-2).
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `WorkloadLifecycle::canonical().reconcile(desired,
//! actual, view, tick)`, the pure surface (no hydration, no store). Oracle: the `Action`s and the
//! next `View` it returns, against an independent restatement of the retention rule below. Tier 1,
//! default lane: layer 1 of the layered discipline, so every property is a proptest (Mandate 9).
//!
//! PENDING OWNER API. This file is NOT declared in `tests/acceptance.rs`: it names
//! `Action::RetireAllocations { alloc_ids }` (feature-delta section 3.3), which does not exist at
//! HEAD, and nothing else; its generators and the retention restatement are the compiled ones of
//! `../terminal_alloc_retirement_decisions.rs`. The DELIVER step that adds the action to the planner
//! (roadmap order: the write basis, then the action) moves this file up one directory, adds
//! `mod terminal_alloc_retirement_planner;` beside the decisions module in `tests/acceptance.rs`, and
//! runs it RED before the planner change. No scaffold is added by DISTILL: testing.md "RED
//! acceptance scaffolds" permits one only when the design pins its exact shape, and this feature's
//! instruction forbids production changes. The decision-equivalence and View-prune properties, which
//! need no new API, are live in the decisions module.
//!
//! The teardown-stage predicate (`RetiringAllocations`) cannot be built from outside the crate
//! (`Deletion` has private fields), so its proptest is a unit test inside `workload_lifecycle.rs`
//! owned by DELIVER; this crate-external file covers it through the production composition
//! (`tests/integration/terminal_alloc_retirement/deletion.rs`, the Quint run `DeleteRetiresBeforeDeleted`).

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::BTreeSet;

use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::Action;
use overdrive_reconcilers::WorkloadLifecycleView;
use proptest::prelude::*;

use super::terminal_alloc_retirement_decisions::{
    Class, Generated, opaque, reconcile, retained, rows_strategy,
};

/// The ordinals `Action::RetireAllocations` names across `actions` (at most one such action).
fn named(actions: &[Action]) -> BTreeSet<AllocationId> {
    let mut all = BTreeSet::new();
    let mut count = 0;
    for action in actions {
        if let Action::RetireAllocations { alloc_ids } = action {
            count += 1;
            assert!(!alloc_ids.is_empty(), "a RetireAllocations is never emitted empty");
            all.extend(alloc_ids.iter().cloned());
        }
    }
    assert!(count <= 1, "one RetireAllocations per tick naming every named row, got {count}");
    all
}

fn without_retire(actions: &[Action]) -> Vec<&Action> {
    actions.iter().filter(|a| !matches!(a, Action::RetireAllocations { .. })).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// G-1 promise: every named allocation is terminal, is not the current allocation, the settled
    /// count basis or a Job's natural exit, and holds no lease; and every such row IS named (a
    /// superseded terminal row is retired at once, no window).
    #[test]
    fn the_named_set_is_exactly_the_terminal_unretained_unleased_rows(
        (rows, kind_job) in rows_strategy(),
    ) {
        let (actions, _) = reconcile(&rows, kind_job, 0, &WorkloadLifecycleView::default());
        let want: BTreeSet<AllocationId> = {
            let keep = retained(&rows, kind_job);
            rows.iter().filter(|g| !keep.contains(&g.ordinal)).map(|g| opaque(g.ordinal)).collect()
        };
        prop_assert_eq!(named(&actions), want);
    }

    /// The retirement never names a row another action of the same tick names: a named row is
    /// terminal (no `StopAllocation`), unleased (no `ReclaimAllocationNetwork`), neither current nor
    /// the count basis (no `Restart`/`FinalizeFailed`), so `validate_reconcile_output` needs no rule.
    #[test]
    fn the_named_set_is_disjoint_from_every_other_actions_ids(
        (rows, kind_job) in rows_strategy(),
    ) {
        let (actions, _) = reconcile(&rows, kind_job, 0, &WorkloadLifecycleView::default());
        let named = named(&actions);
        for action in without_retire(&actions) {
            let text = format!("{action:?}");
            for id in &named {
                prop_assert!(!text.contains(id.as_str()), "{action:?} names the retired {id}");
            }
        }
    }
}

/// A tick whose rows are all retained emits no `RetireAllocations` (scenario 7). A single live row
/// is the whole input space of the claim, so this is an example, not a property.
#[test]
fn a_lone_live_row_emits_no_retirement() {
    let single = [Generated { ordinal: 1, class: Class::Running, leased: false, kind_job: false }];
    let (actions, _) = reconcile(&single, false, 0, &WorkloadLifecycleView::default());
    assert!(named(&actions).is_empty());
}
