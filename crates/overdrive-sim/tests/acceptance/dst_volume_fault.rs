//! Fault classes of the volume scenarios (ADR-0394; feature-delta § "Scenarios, declared classes
//! and spec coverage", rows #44 `volume-single-writer`, #45 `volume-data-survives-restart` and #46
//! `volume-no-drain-failure-charges-budget`): `vmm-fault` and `volume-backing-fault`.
//!
//! Owner path: `Harness::plan` and `Harness::replay` over `VmDriver::start` with `SimVmm`,
//! `SimVolumeBacking` and the recording `Vmm` double. Evidence tier: Tier 1, in-process, paused
//! runtime, default lane. A fault is kept or removed by editing the written schedule file; the
//! oracles are the scenario verdict and the semantic digest of the replay (a report carries
//! digests, not events).
//!
//! What the tests prove:
//!
//! * the swarm draws exactly the declared classes; the one-shot create failure
//!   (`fault-vmm-create-failure`, the only create-failure form a class fires) is planned by all
//!   three scenarios; no persistent form (confinement, persistent create) is a row;
//! * every plan holds a fault row and passes, and passes with the create failure armed;
//! * the faults act on the owner: with the class's rows the semantic digest differs from the same
//!   plan without them for most plans that hold one;
//! * the trace records owner outcomes, never the schedule's fault rows: an arm with no launch to
//!   consume it changes nothing the scenario observes;
//! * the held claim of #46 is persistent: without its drain row and the heal row the successor
//!   never attaches.
//!
//! The criterion tests for the recording double's claim release and for the safety bounds under
//! the create failure live in `volume_launch_invariants.rs`. The no-echo control does not apply to
//! #46: its plan is the structural sequence launch, kill, successor, drain, and removing any of its
//! launches fails its liveness, so there is no world with nothing for an arm to consume; its echo
//! guard is the control on #44 and #45, which share the world's row application. A test marked
//! pending states the semantic text of the assertion it fails on today.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    class_ops, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario, scratch,
};

placement!(host_pure);

const SINGLE_WRITER: &str = "volume-single-writer";
const DATA_SURVIVES: &str = "volume-data-survives-restart";
const NO_DRAIN: &str = "volume-no-drain-failure-charges-budget";

const CREATE_FAILURE_OP: &str = "fault-vmm-create-failure";
const FAIL_NEXT_OP: &str = "fault-volume-backing-fail-next-command";
const PAUSE_OP: &str = "fault-volume-backing-pause-ensure-after-create";
const RESUME_OP: &str = "fault-volume-backing-resume-ensure";
const DRAIN_OP: &str = "fault-volume-backing-drain";
const HEAL_OP: &str = "heal";

/// The workload ops of the two mixed scenarios' row enums and of #46's.
const MIXED_WORKLOAD: [&str; 4] =
    ["launch", "attack-concurrent-launch", "restart-control-plane", HEAL_OP];
const NO_DRAIN_WORKLOAD: [&str; 2] = ["launch", HEAL_OP];

/// Well-spread seeds, `count` of them, the first being 0.
fn spread(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// The class a `fault-` op belongs to.
fn class_of(op: &str) -> Option<FaultClass> {
    FaultClass::ALL.into_iter().find(|class| class_ops(*class).contains(&op))
}

fn is_class(row: &Value, class: FaultClass) -> bool {
    class_of(op_of(row)) == Some(class)
}

/// Contract: the scenarios' swarm is drawn from the classes their DESIGN rows declare (`vmm-fault`
/// and `volume-backing-fault`): every `fault-` row of every plan is a row of one of the two, every
/// other op is the scenario's own workload op, no row is a persistent form (the persistent
/// confinement and persistent-create forms are not part of any class), and every plan holds at
/// least one fault row. Both classes occur across seeds; #44 and #45 (whose swarm draws a subset of
/// the two classes) plan some runs of one class only and some of both. Fault stimulus: the swarm.
/// Oracle: the ops of the written files over 64 seeds, mapped to classes through the pinned op
/// table. `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
#[should_panic(expected = "every plan must hold a vmm-fault or volume-backing-fault row")]
fn the_volume_scenarios_plan_exactly_their_declared_classes() {
    let dir = scratch();
    for (name, workload, subsets) in [
        (SINGLE_WRITER, MIXED_WORKLOAD.as_slice(), true),
        (DATA_SURVIVES, MIXED_WORKLOAD.as_slice(), true),
        (NO_DRAIN, NO_DRAIN_WORKLOAD.as_slice(), false),
    ] {
        let mut seen_classes: BTreeSet<&'static str> = BTreeSet::new();
        let (mut one_class_plans, mut both_class_plans) = (0_u32, 0_u32);
        for seed in spread(64) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let mut plan_classes: BTreeSet<&'static str> = BTreeSet::new();
            for row in rows(&table) {
                let op = op_of(row);
                assert!(
                    !op.contains("persistent") && !op.contains("confinement"),
                    "{name}/{seed}: {op} is a persistent form, which no class fires"
                );
                if let Some(class) = class_of(op) {
                    assert!(
                        matches!(class, FaultClass::VmmFault | FaultClass::VolumeBackingFault),
                        "{name}/{seed}: {op} is class {}, which {name} does not declare",
                        class.as_str()
                    );
                    plan_classes.insert(class.as_str());
                } else {
                    assert!(
                        workload.contains(&op),
                        "{name}/{seed}: {op} is neither a {name} workload op nor a declared fault"
                    );
                }
            }
            assert!(
                !plan_classes.is_empty(),
                "{name}/{seed}: every plan must hold a vmm-fault or volume-backing-fault row"
            );
            one_class_plans += u32::from(plan_classes.len() == 1);
            both_class_plans += u32::from(plan_classes.len() == 2);
            seen_classes.extend(plan_classes);
        }
        assert_eq!(
            seen_classes,
            BTreeSet::from(["vmm-fault", "volume-backing-fault"]),
            "{name}: both declared classes must occur across 64 seeds"
        );
        assert!(both_class_plans >= 1, "{name}: some plan must hold rows of both classes");
        if subsets {
            assert!(
                one_class_plans >= 1,
                "{name}: the swarm draws a subset of the classes, so some plan holds one class only"
            );
        }
    }
}

/// Contract: the one-shot create failure is planned: across 64 seeds each of #44, #45 and #46 plans
/// a `fault-vmm-create-failure` row (the form of the class that arms `SimVmm::inject_create_failure`
/// for the next `create`), and a plan never holds an arm it has no `launch` after (an arm no launch
/// follows is a plan whose fault cannot act: the planner places each create failure before a
/// launch). Oracle: the ops of the written files in `at_ms` order. `CONTRACT_SHAPE`: pure-function.
#[test]
#[should_panic(expected = "some of 64 seeds must plan fault-vmm-create-failure")]
fn each_volume_scenario_plans_the_one_shot_create_failure_before_a_launch() {
    let dir = scratch();
    for name in [SINGLE_WRITER, DATA_SURVIVES, NO_DRAIN] {
        let mut planned = 0_u32;
        for seed in spread(64) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let ops: Vec<&str> = rows(&table).iter().map(op_of).collect();
            for (index, op) in ops.iter().enumerate() {
                if *op == CREATE_FAILURE_OP {
                    planned += 1;
                    assert!(
                        ops[index + 1..].contains(&"launch"),
                        "{name}/{seed}: a create failure with no launch after it cannot act"
                    );
                }
            }
        }
        assert!(planned >= 1, "{name}: some of 64 seeds must plan {CREATE_FAILURE_OP}");
    }
}

/// Contract: for every planned run the verdict is a pass, and the oracle is exercised under the
/// create failure: some of 32 plans per scenario hold one. Fault stimulus: the swarm. Oracle: the
/// scenario verdict, tick and cause. `CONTRACT_SHAPE`: bounded-change (the same owner and world as
/// the fault-free scenario; only fault rows are added).
#[test]
#[should_panic(expected = "some of 32 seeds must plan fault-vmm-create-failure")]
fn every_volume_plan_holds_its_oracle_under_the_vmm_and_volume_faults() {
    let dir = scratch();
    for name in [SINGLE_WRITER, DATA_SURVIVES, NO_DRAIN] {
        let mut create_failure_plans = 0_u32;
        for seed in spread(32) {
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            create_failure_plans +=
                u32::from(rows(&table).iter().any(|r| op_of(r) == CREATE_FAILURE_OP));
            let report = replay_table(&path, &table);
            let result = only_result(&report);
            assert_eq!(
                result.status,
                InvariantStatus::Pass,
                "{name}/{seed} failed at tick {} on {}: {:?}",
                result.tick,
                result.host,
                result.cause
            );
        }
        assert!(
            create_failure_plans >= 1,
            "{name}: some of 32 seeds must plan {CREATE_FAILURE_OP}"
        );
    }
}

/// The floor of the bite tests, in percent of the plans that hold the rows under test. The
/// class-level share measured 100% today for every set of #44 and #45 (a launch follows or a
/// process exists for each row to act on, and the legacy events also record the rows); the floor
/// is set well below it so a legitimate change to where rows fall does not trip it. The create
/// failure is not planned today, so its floor is unmeasured and is re-pinned from the measured
/// share after the planner lands.
const MIN_BITE_PERCENT: u32 = 60;

/// Replay every plan of `name` over 64 seeds that holds a row matching `under_test`, with and
/// without those rows, and return `(plans that hold one, plans whose semantic digest differs)`.
/// Both replays must pass.
fn bite_of(name: &str, under_test: fn(&Value) -> bool) -> (u32, u32) {
    let dir = scratch();
    let (mut planned, mut bit) = (0_u32, 0_u32);
    for seed in spread(64) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(under_test) {
            continue;
        }
        planned += 1;
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{name}/{seed}: with the faults armed the oracle must hold: {:?}",
            faulted.cause
        );
        let with_rows = faulted.semantic_digest;
        rows_mut(&mut table).retain(|row| !under_test(row));
        let calm = replay_table(&path, &table);
        let calm = only_result(&calm);
        assert_eq!(
            calm.status,
            InvariantStatus::Pass,
            "{name}/{seed}: the plan without the rows passes: {:?}",
            calm.cause
        );
        bit += u32::from(calm.semantic_digest != with_rows);
    }
    (planned, bit)
}

/// Contract: the one-shot create failure, when planned, changes what the scenario observes: the
/// plan passes with it, and its semantic digest differs from the replay of the same plan without
/// the row (the refused `create` and the start that returns), for at least [`MIN_BITE_PERCENT`] of
/// the plans that hold one. Every plan is replayed (no early exit). Oracle: verdict and semantic
/// digest with and without the row, over 64 seeds per scenario; at least 4 plans per scenario.
/// `CONTRACT_SHAPE`: bounded-change (only the create-failure rows differ between the two replays).
#[test]
#[should_panic(expected = "some 4 of 64 seeds must plan fault-vmm-create-failure")]
fn the_create_failure_changes_what_the_volume_scenarios_observe() {
    for name in [SINGLE_WRITER, DATA_SURVIVES, NO_DRAIN] {
        let (planned, bit) = bite_of(name, |row| op_of(row) == CREATE_FAILURE_OP);
        assert!(planned >= 4, "{name}: some 4 of 64 seeds must plan {CREATE_FAILURE_OP}");
        assert!(
            bit * 100 >= planned * MIN_BITE_PERCENT,
            "{name}: the create failure must change what the scenario observes for at least \
             {MIN_BITE_PERCENT}% of plans that hold one; {bit} of {planned} differed from their \
             failure-free replay"
        );
    }
}

/// Contract: each declared class acts on the owner in the two mixed scenarios: removing every
/// `vmm-fault` row, or every `volume-backing-fault` row, of a plan that holds one changes the
/// semantic digest for at least [`MIN_BITE_PERCENT`] of such plans, and both replays pass. #46 is
/// not part of the class-level removal: its kill and drain rows are the structure its liveness
/// needs (removing the kill fails the scenario). Oracle: verdict and semantic digest over 64 seeds
/// per scenario and class. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn each_declared_class_changes_what_the_mixed_volume_scenarios_observe() {
    for name in [SINGLE_WRITER, DATA_SURVIVES] {
        for (class, under_test) in [
            (
                FaultClass::VmmFault,
                (|row: &Value| is_class(row, FaultClass::VmmFault)) as fn(&Value) -> bool,
            ),
            (FaultClass::VolumeBackingFault, |row: &Value| {
                is_class(row, FaultClass::VolumeBackingFault)
            }),
        ] {
            let (planned, bit) = bite_of(name, under_test);
            assert!(planned >= 4, "{name}: some 4 of 64 seeds must plan {}", class.as_str());
            assert!(
                bit * 100 >= planned * MIN_BITE_PERCENT,
                "{name}: {} must change what the scenario observes for at least \
                 {MIN_BITE_PERCENT}% of plans that hold it; {bit} of {planned} differed",
                class.as_str()
            );
        }
    }
}

/// Contract: the trace records the owner's outcomes, never the schedule's fault rows. The
/// one-shot arms (`fault-volume-backing-fail-next-command`, `fault-volume-backing-pause-ensure-after-create`
/// with its `fault-volume-backing-resume-ensure`, `fault-vmm-create-failure`) are consumed only by
/// a `launch`; in a world with no launch (every other row removed but `heal`) they have nothing to
/// act on, so the plan with its arm rows replays to the same semantic digest as the plan with only
/// its heal row, and both pass. A digest that moves means a scenario event echoes the schedule's
/// arm instead of an owner outcome (feature-delta § "Trace" rule: Scenario-origin events carry
/// observed outcomes, never plan echoes): the digest comparison of the bite tests above is vacuous
/// if this fails. The kill, drain and node-reboot rows are not part of the control: each acts on
/// the node even when no VMM exists and records that. Oracle: the semantic digest of the two plans
/// over the arm plans of 64 seeds per mixed scenario; at least 4 exist. `CONTRACT_SHAPE`:
/// bounded-change (only the arm rows differ, and no launch exists to consume them).
#[test]
#[should_panic(expected = "must record an owner outcome, never the schedule's fault row")]
fn an_arm_with_no_launch_to_consume_it_changes_nothing_the_volume_scenarios_observe() {
    let arms = [CREATE_FAILURE_OP, FAIL_NEXT_OP, PAUSE_OP, RESUME_OP];
    let dir = scratch();
    let mut compared = 0_u32;
    for name in [SINGLE_WRITER, DATA_SURVIVES] {
        for seed in spread(64) {
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            if !rows(&table).iter().any(|row| arms.contains(&op_of(row))) {
                continue;
            }
            rows_mut(&mut table).retain(|row| arms.contains(&op_of(row)) || op_of(row) == HEAL_OP);
            let armed = replay_table(&path, &table);
            let armed = only_result(&armed);
            assert_eq!(armed.status, InvariantStatus::Pass, "{name}/{seed}: {:?}", armed.cause);
            let armed_digest = armed.semantic_digest;
            rows_mut(&mut table).retain(|row| op_of(row) == HEAL_OP);
            let quiet = replay_table(&path, &table);
            let quiet = only_result(&quiet);
            assert_eq!(quiet.status, InvariantStatus::Pass, "{name}/{seed}: {:?}", quiet.cause);
            compared += 1;
            assert_eq!(
                armed_digest, quiet.semantic_digest,
                "{name}/{seed}: an arm with no launch to consume it changed what the scenario \
                 observes: the trace must record an owner outcome, never the schedule's fault row"
            );
        }
    }
    assert!(compared >= 4, "some 4 plans of 128 seeds must hold an arm row");
}

/// Contract: the held claim is persistent (a dead holder's claim lingers until a drain), so only the
/// drain row or the heal row's drain lets the successor attach: removing both fails #46's liveness
/// for every plan (the successor waits for a claim nothing releases and never attaches within the
/// bound), while removing the drain row alone keeps the verdict green (the heal drains). Oracle: the
/// verdict with and without the drain row and heal row over 32 seeds. `CONTRACT_SHAPE`:
/// bounded-change (only the drain and heal rows differ between the replays).
#[test]
fn without_the_drain_row_and_the_heal_row_the_held_claim_keeps_the_successor_from_attaching() {
    let dir = scratch();
    for seed in spread(32) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(NO_DRAIN));
        rows_mut(&mut table).retain(|row| op_of(row) != DRAIN_OP);
        assert_eq!(
            only_result(&replay_table(&path, &table)).status,
            InvariantStatus::Pass,
            "{NO_DRAIN}/{seed}: the heal row drains the claim, so the successor attaches"
        );
        rows_mut(&mut table).retain(|row| op_of(row) != HEAL_OP);
        assert_eq!(
            only_result(&replay_table(&path, &table)).status,
            InvariantStatus::Fail,
            "{NO_DRAIN}/{seed}: with nothing to drain the claim the successor must not attach"
        );
    }
}
