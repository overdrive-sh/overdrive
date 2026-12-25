//! Fault class of the view-store scenario (ADR-0394; feature-delta § "Scenarios, declared classes
//! and spec coverage", row #18 `write-through-ordering`): `view-store-fsync-failure`.
//!
//! Owner path: `Harness::plan` and `Harness::replay` over the `ViewStore` port (`SimViewStore`
//! models the contract the redb view store honours; the runtime-level ordering has its own
//! integration test). Evidence tier: Tier 1, in-process, default lane. A fault is kept or removed
//! by editing the written schedule file; the oracles are the scenario verdict and the semantic
//! digest of the replay (a report carries digests, not events).
//!
//! What the tests prove:
//!
//! * the swarm draws exactly the declared class (`view-store-fsync-failure`), one or two arm
//!   windows per plan;
//! * every planned run holds a fault row and passes: after a failed write the loaded view is the
//!   last successful write, and the heal tick re-applies the failed write, which then loads;
//! * the fault acts on the owner: with the fault rows the semantic digest differs from the same
//!   plan without them for most seeds;
//! * the trace records owner outcomes, never the schedule's fault rows: in a world with no write
//!   for the store to fail, an armed and healed fault changes nothing the scenario observes;
//! * the fault is persistent, so only the heal row clears it: without the heal row liveness fails.
//!
//! The arm-and-clear control of the scan scenarios (a copy of the fault row at the heal instant)
//! does not apply here: every row of this scenario is followed by a `bulk_load` read of every
//! written target, so an extra row adds read events by design, and an arm landing in an open
//! window closes it (re-applying the failed writes) before it re-opens it. The echo guard is the
//! world with no write instead.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    bite_of, class_of, class_ops, only_result, op_of, planned_table, replay_table, rows, rows_mut,
    scenario, scratch, spread, teeth_of,
};

placement!(host_pure);

const SCENARIO: &str = "write-through-ordering";
const VIEW_WRITE_OP: &str = "view-write";
const HEAL_OP: &str = "heal";

fn is_fault(row: &Value) -> bool {
    class_ops(FaultClass::ViewStoreFsyncFailure).contains(&op_of(row))
}

/// Contract: the scenario's swarm is the one class its DESIGN row declares: every `fault-` row of
/// every plan is `fault-view-store-fsync-failure`, every plan holds at least one (the scenario
/// plans one or two arm windows), and both counts occur across seeds. Fault stimulus: the swarm.
/// Oracle: the ops of the written files over 64 seeds, mapped to classes through the pinned op
/// table. `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
fn the_view_store_scenario_plans_exactly_its_declared_class() {
    let dir = scratch();
    let mut window_counts: BTreeSet<usize> = BTreeSet::new();
    for seed in spread(64) {
        let (_, table) = planned_table(dir.path(), seed, scenario(SCENARIO));
        let mut windows = 0_usize;
        for row in rows(&table) {
            let op = op_of(row);
            if let Some(class) = class_of(op) {
                assert_eq!(
                    class,
                    FaultClass::ViewStoreFsyncFailure,
                    "{SCENARIO}/{seed}: {op} is class {}, which {SCENARIO} does not declare",
                    class.as_str()
                );
                windows += 1;
            } else {
                assert!(
                    [VIEW_WRITE_OP, HEAL_OP].contains(&op),
                    "{SCENARIO}/{seed}: {op} is neither a view write, the heal nor a declared fault"
                );
            }
        }
        assert!(
            (1..=2).contains(&windows),
            "{SCENARIO}/{seed}: every plan holds one or two fault rows; got {windows}"
        );
        window_counts.insert(windows);
    }
    assert_eq!(
        window_counts,
        BTreeSet::from([1, 2]),
        "{SCENARIO}: both one and two arm windows must occur across 64 seeds"
    );
}

/// Contract: for every planned run the verdict is a pass: after every row and tick each target's
/// loaded view equals its last successful write (a failed write persisted nothing, nothing
/// partial), and the heal tick re-applies each target's last failed write, which then is the
/// loaded view (the next write after the fault clears succeeds). Fault stimulus: the swarm.
/// Oracle: the scenario verdict, tick and cause over 32 seeds, every plan holding a fault row.
/// `CONTRACT_SHAPE`: bounded-change (the same owner and world as the fault-free scenario; only
/// fault rows are added).
#[test]
fn every_view_store_plan_holds_its_oracle_under_the_fsync_failure_and_after_heal() {
    let dir = scratch();
    for seed in spread(32) {
        let (path, table) = planned_table(dir.path(), seed, scenario(SCENARIO));
        assert!(
            rows(&table).iter().any(is_fault),
            "{SCENARIO}/{seed}: every plan must hold a fault row"
        );
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{SCENARIO}/{seed} failed at tick {} on {}: {:?}",
            result.tick,
            result.host,
            result.cause
        );
    }
}

/// The floor of [`the_fsync_failure_changes_what_the_view_store_scenario_observes`], in percent of
/// the plans that hold the fault. Every plan places a write inside each arm window, so the fault
/// reaches the store on every plan. Measured at 64 of 64 plans differing: the floor is set near
/// 60% of it, so a legitimate change to where writes fall does not trip it while a class acting on
/// a few plans in 64 cannot pass.
const FSYNC_FAILURE_BITE_FLOOR: u32 = 60;

/// Contract: the fault, when it acts, changes what the scenario observes: the plan passes with it,
/// and its semantic digest differs from the replay of the same plan without the fault rows, for at
/// least [`FSYNC_FAILURE_BITE_FLOOR`] percent of the plans. Every plan is replayed (no early
/// exit), and every plan holds the fault. The digest rests on owner outcomes (the store's write
/// results and the loaded views), so a changed digest means the fault reached the store; the
/// no-write control below proves the digest does not move when the fault cannot act. Oracle:
/// verdict and semantic digest with and without the rows, over 64 seeds. `CONTRACT_SHAPE`:
/// bounded-change (only the fault rows differ between the two replays).
#[test]
fn the_fsync_failure_changes_what_the_view_store_scenario_observes() {
    let bite = bite_of(SCENARIO, 64, &is_fault, false);
    assert_eq!(bite.planned, 64, "{SCENARIO}: every plan holds a fault row");
    bite.assert_at_least("view-store-fsync-failure", 64, FSYNC_FAILURE_BITE_FLOOR);
}

/// Contract: the trace records the store's outcomes, never the schedule's fault rows. In a world
/// with no write for the store to fail (every `view-write` row removed, so no target is ever
/// loaded), a plan holding the fault rows and the heal row replays to the same semantic digest as
/// the plan holding only its heal row, and both pass. A digest that moves means a scenario event
/// echoes the schedule's arm or clear instead of an owner outcome (feature-delta § "Trace"
/// rule: Scenario-origin events carry observed outcomes, never plan echoes): the digest
/// comparison of the bite test above is vacuous if this fails. Oracle: the semantic digest of the
/// two plans over 32 seeds. `CONTRACT_SHAPE`: bounded-change (only the fault rows differ, and no
/// write exists for them to fail).
#[test]
fn a_fsync_failure_with_no_write_to_fail_changes_nothing_the_view_store_scenario_observes() {
    let dir = scratch();
    let mut compared = 0_u32;
    for seed in spread(32) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(SCENARIO));
        rows_mut(&mut table).retain(|row| op_of(row) != VIEW_WRITE_OP);
        assert!(rows(&table).iter().any(is_fault), "{SCENARIO}/{seed}: the fault rows are kept");
        let armed = replay_table(&path, &table);
        let armed = only_result(&armed);
        assert_eq!(armed.status, InvariantStatus::Pass, "{SCENARIO}/{seed}: {:?}", armed.cause);
        let armed_digest = armed.semantic_digest;
        rows_mut(&mut table).retain(|row| op_of(row) == HEAL_OP);
        let quiet = replay_table(&path, &table);
        let quiet = only_result(&quiet);
        assert_eq!(quiet.status, InvariantStatus::Pass, "{SCENARIO}/{seed}: {:?}", quiet.cause);
        compared += 1;
        assert_eq!(
            armed_digest, quiet.semantic_digest,
            "{SCENARIO}/{seed}: a fsync failure with no write to fail changed what the scenario \
             observes: the trace must record a store outcome, never the schedule's fault row"
        );
    }
    assert_eq!(compared, 32);
}

/// The floor of [`removing_the_heal_row_leaves_the_failed_write_unapplied_under_the_fsync_failure`],
/// in percent of the plans. The last arm window of a plan is open when the plan ends only when a
/// write fell under it; measured at 32 of 32 plans failing, the floor is 60%.
const HEAL_TEETH_FLOOR: u32 = 60;

/// Contract: the fsync failure is persistent (the store fails every write until cleared), so only
/// the heal row's clearing form lets the failed writes through: the plan passes with its heal row
/// and fails liveness without it, because the last arm window is still open when the plan ends and
/// its failed write was never re-applied. Fault stimulus: the plan's own fault rows. Oracle: the
/// verdict with and without the heal row, over 32 seeds; every plan must pass with its heal row
/// and at least [`HEAL_TEETH_FLOOR`] percent must fail without it. `CONTRACT_SHAPE`:
/// bounded-change (only the heal row differs between the two replays).
#[test]
fn removing_the_heal_row_leaves_the_failed_write_unapplied_under_the_fsync_failure() {
    let teeth = teeth_of(SCENARIO, 32, &is_fault);
    assert_eq!(teeth.planned, 32, "{SCENARIO}: every plan holds a fault row");
    teeth.assert_at_least("view-store-fsync-failure", 32, HEAL_TEETH_FLOOR);
}
