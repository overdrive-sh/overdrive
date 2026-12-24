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
//! world with no write instead. A test marked pending states the semantic text of the assertion
//! it fails on today.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    class_ops, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario, scratch,
};

placement!(host_pure);

const SCENARIO: &str = "write-through-ordering";
const VIEW_WRITE_OP: &str = "view-write";
const HEAL_OP: &str = "heal";

/// Well-spread seeds, `count` of them, the first being 0.
fn spread(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

fn is_fault(row: &Value) -> bool {
    class_ops(FaultClass::ViewStoreFsyncFailure).contains(&op_of(row))
}

/// The class a `fault-` op belongs to.
fn class_of(op: &str) -> Option<FaultClass> {
    FaultClass::ALL.into_iter().find(|class| class_ops(*class).contains(&op))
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
/// the seeds that plan the fault.
///
/// Every plan places a write inside each arm window, so the fault reaches the store on every
/// seed. Measured share (seeds that differ of seeds that plan the class) 64/64 today, which also
/// counts the schedule echo the no-write control below guards against; the floor is set near 60%
/// of it so a legitimate change to where writes fall does not trip it, while a class acting on a
/// few seeds in 64 cannot pass.
const MIN_BITE_PERCENT: u32 = 60;

/// Contract: the fault, when it acts, changes what the scenario observes: with the fault rows
/// kept the run passes, and the semantic digest differs from the replay of the same plan with the
/// fault rows removed. The digest rests on owner outcomes (the store's write results and the
/// loaded views), so a changed digest means the fault reached the store; the no-write control
/// below proves the digest does not move when the fault cannot act. Every seed is replayed (no
/// early exit on the first that differs); at least [`MIN_BITE_PERCENT`] of them must differ.
/// Oracle: verdict and semantic digest with and without the rows, over 64 seeds.
/// `CONTRACT_SHAPE`: bounded-change (only the fault rows differ between the two replays).
#[test]
fn the_fsync_failure_changes_what_the_view_store_scenario_observes() {
    let dir = scratch();
    let mut planned = 0_u32;
    let mut bit = 0_u32;
    for seed in spread(64) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(SCENARIO));
        planned += 1;
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{SCENARIO}/{seed}: with the fsync failure armed the oracle must hold: {:?}",
            faulted.cause
        );
        let with_fault = faulted.semantic_digest;
        rows_mut(&mut table).retain(|row| !is_fault(row));
        let calm = replay_table(&path, &table);
        let calm = only_result(&calm);
        assert_eq!(
            calm.status,
            InvariantStatus::Pass,
            "{SCENARIO}/{seed}: the fault-free plan passes: {:?}",
            calm.cause
        );
        if calm.semantic_digest != with_fault {
            bit += 1;
        }
    }
    assert!(
        bit * 100 >= planned * MIN_BITE_PERCENT,
        "{SCENARIO}: the fsync failure must change what the scenario observes for at least \
         {MIN_BITE_PERCENT}% of seeds (the fault must reach the store); {bit} of {planned} \
         planned seeds differed from their fault-free replay"
    );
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
#[should_panic(expected = "the trace must record a store outcome, never the schedule's fault row")]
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

/// Contract: the fsync failure is persistent (the store fails every write until cleared), so only
/// the heal row's clearing form lets the failed writes through: the plan passes with its heal row
/// and fails liveness without it, because the last arm window is still open when the plan ends and
/// its failed write was never re-applied. Fault stimulus: the plan's own fault rows. Oracle: the
/// verdict with and without the heal row, over 32 seeds. `CONTRACT_SHAPE`: bounded-change (only the
/// heal row differs between the two replays).
#[test]
fn removing_the_heal_row_leaves_the_failed_write_unapplied_under_the_fsync_failure() {
    let dir = scratch();
    let mut failed_without_heal = 0_u32;
    for seed in spread(32) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(SCENARIO));
        let healed = replay_table(&path, &table);
        assert_eq!(
            only_result(&healed).status,
            InvariantStatus::Pass,
            "{SCENARIO}/{seed}: the heal row clears the fsync failure"
        );
        rows_mut(&mut table).retain(|row| op_of(row) != HEAL_OP);
        if only_result(&replay_table(&path, &table)).status == InvariantStatus::Fail {
            failed_without_heal += 1;
        }
    }
    assert!(
        failed_without_heal >= 1,
        "{SCENARIO}: with the heal row removed a persistent fsync failure must fail liveness for \
         some seed"
    );
}
