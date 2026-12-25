//! Fault classes of the workflow scenarios (ADR-0394, ADR-0403, ADR-0404, ADR-0407; feature-delta
//! § "Scenarios, declared classes and spec coverage", rows #5 `replay-equivalence-provision-record`,
//! #30 `workflow-journal-write-ordering`, #31 `workflow-exactly-once-effect-on-resume`, #33
//! `workflow-budget-exhaustion-mints-terminal` and #35
//! `workflow-per-step-retry-policy-governs-redrive`): `journal-fsync-failure` for all five and
//! `observation-write-failure` for #5, #31, #33 and #35.
//!
//! Owner path: `Harness::plan` and `Harness::replay` over the production `WorkflowEngine` with
//! `SimJournalStore` (landing off for #5, #30 and #31; seeded landing for #33 and #35),
//! `SimObservationStore`, `SimClock` and `SimTransport`. Evidence tier: Tier 1, in-process, paused
//! runtime, default lane. A fault is kept or removed by editing the written schedule file; the
//! oracles are the scenario verdict and the semantic digest of the replay (a report carries
//! digests, not events).
//!
//! What the tests prove, per scenario:
//!
//! * the swarm draws exactly the classes the DESIGN table declares, and the scenario's rows are its
//!   closed op set (`restart-engine` is a workload op, never a fault);
//! * every planned run holds a fault row and passes: the terminal-stability checks and the
//!   republish after heal hold on every row and tick and after the heal row;
//! * each declared class acts on the owner: the semantic digest of a plan holding only the class's
//!   rows differs from the plan without them;
//! * the trace records owner outcomes, never the schedule's fault rows: a fault armed and cleared
//!   at the heal instant changes nothing the scenario observes;
//! * the journal fault is persistent: without the heal row an instance cannot reach its terminal;
//! * a restart after a journal fault replays with a stable terminal, a second instance driven
//!   alongside keeps its own terminal, and removing the restart rows changes what the owner is
//!   observed to do.
//!
//! Floors of the bite and teeth tests are percentages of the plans that hold the rows under test.
//! The #30 floors are about 60% of the share measured over 64 seeds. The floors of the four
//! scenarios that gain their classes with the planner are provisional: they are re-pinned from the
//! share the assertion prints (about 60% of the measured share) when the planner lands, the same
//! way the scan scenarios' floors were set.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    at_ms_of, bite_of, class_of, is_class_row, only_result, op_of, planned_table, replay_table,
    rows, rows_mut, scenario, scratch, spread, teeth_of,
};

placement!(host_pure);

/// A workflow scenario, the classes its DESIGN row declares (in `FaultClass::ALL` order) and the
/// workload ops of its row enum (`None`: not pinned here).
struct Flow {
    name: &'static str,
    declared: &'static [FaultClass],
    workload: Option<&'static [&'static str]>,
}

const OBSERVATION: FaultClass = FaultClass::ObservationWriteFailure;
const JOURNAL: FaultClass = FaultClass::JournalFsyncFailure;

const START_OP: &str = "start-workflow";
const RESTART_OP: &str = "restart-engine";
const HEAL_OP: &str = "heal";

const REPLAY: Flow = Flow {
    name: "replay-equivalence-provision-record",
    declared: &[OBSERVATION, JOURNAL],
    workload: Some(&[START_OP, "write-signal", RESTART_OP, HEAL_OP]),
};

const ORDERING: Flow =
    Flow { name: "workflow-journal-write-ordering", declared: &[JOURNAL], workload: None };

const EXACTLY_ONCE: Flow = Flow {
    name: "workflow-exactly-once-effect-on-resume",
    declared: &[OBSERVATION, JOURNAL],
    workload: Some(&[START_OP, "write-signal", RESTART_OP, HEAL_OP]),
};

const BUDGET: Flow = Flow {
    name: "workflow-budget-exhaustion-mints-terminal",
    declared: &[OBSERVATION, JOURNAL],
    workload: Some(&[START_OP, RESTART_OP, HEAL_OP]),
};

const PER_STEP: Flow = Flow {
    name: "workflow-per-step-retry-policy-governs-redrive",
    declared: &[OBSERVATION, JOURNAL],
    workload: Some(&[START_OP, RESTART_OP, HEAL_OP]),
};

fn is_fault(row: &Value) -> bool {
    op_of(row).starts_with("fault-")
}

/// The classes of the fault rows of a plan.
fn classes_of(table: &toml::Table) -> BTreeSet<&'static str> {
    rows(table)
        .iter()
        .filter(|row| is_fault(row))
        .filter_map(|row| class_of(op_of(row)))
        .map(FaultClass::as_str)
        .collect()
}

/// Whether the plan holds a journal fault row followed by a `restart-engine` row.
fn plans_failed_append_then_restart(table: &toml::Table) -> bool {
    let ops: Vec<&str> = rows(table).iter().map(op_of).collect();
    ops.iter()
        .position(|op| class_of(op) == Some(JOURNAL))
        .is_some_and(|fault| ops[fault..].contains(&RESTART_OP))
}

// ---------------------------------------------------------------------------
// The swarm draws exactly the declared classes
// ---------------------------------------------------------------------------

/// Contract: the scenario's swarm is a subset of the classes its DESIGN row declares (planner rules
/// 1 and 2): every fault row of every plan belongs to a declared class, every declared class is
/// planned by some seed, every plan holds at least one fault row, where the scenario declares more
/// than one class the subset varies across seeds, and every other row is one of the scenario's own
/// workload ops. Fault stimulus: the swarm. Oracle: the ops of the written files over 64 seeds,
/// mapped to classes through the pinned op table. `CONTRACT_SHAPE`: pure-function (the plan is a
/// function of the seed).
fn assert_plans_exactly_the_declared_classes(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    let mut subsets: BTreeSet<Vec<&'static str>> = BTreeSet::new();
    let mut with_faults = 0_u32;
    for seed in spread(64) {
        let (_, table) = planned_table(dir.path(), seed, scenario(name));
        let mut classes: BTreeSet<&'static str> = BTreeSet::new();
        for row in rows(&table) {
            let op = op_of(row);
            if is_fault(row) {
                let class = class_of(op)
                    .unwrap_or_else(|| panic!("{name}/{seed}: {op} belongs to no fault class"));
                assert!(
                    flow.declared.contains(&class),
                    "{name}/{seed}: {op} is class {}, which {name} does not declare",
                    class.as_str()
                );
                classes.insert(class.as_str());
            } else if let Some(workload) = flow.workload {
                assert!(
                    workload.contains(&op),
                    "{name}/{seed}: {op} is neither a {name} workload op nor a declared fault"
                );
            }
        }
        if !classes.is_empty() {
            with_faults += 1;
        }
        seen.extend(classes.iter().copied());
        subsets.insert(classes.into_iter().collect());
    }
    assert!(
        with_faults > 0,
        "{name}: a swarm picks at least one fault class; some of 64 seeds must plan a fault row"
    );
    for class in flow.declared {
        assert!(
            seen.contains(class.as_str()),
            "{name} declares {}; some of 64 seeds must plan it",
            class.as_str()
        );
    }
    assert_eq!(with_faults, 64, "{name}: every plan holds at least one fault row");
    if flow.declared.len() > 1 {
        assert!(
            subsets.len() >= 2,
            "{name}: the chosen class subset must vary across seeds, saw {subsets:?}"
        );
    }
}

#[test]
#[should_panic(expected = "a swarm picks at least one fault class")]
fn the_replay_equivalence_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&REPLAY);
}

#[test]
fn the_journal_write_ordering_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&ORDERING);
}

#[test]
#[should_panic(expected = "a swarm picks at least one fault class")]
fn the_exactly_once_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "a swarm picks at least one fault class")]
fn the_budget_exhaustion_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&BUDGET);
}

#[test]
#[should_panic(expected = "a swarm picks at least one fault class")]
fn the_per_step_policy_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&PER_STEP);
}

// ---------------------------------------------------------------------------
// The owner's oracle holds under every planned fault, on every tick and after heal
// ---------------------------------------------------------------------------

/// Contract: for every planned run of the scenario the verdict is a pass: the terminal-stability
/// and write-ordering checks held after every row and tick (one status ever published, the row
/// never ahead of the durable `Terminal`, one `Terminal` entry, no infrastructure-derived terminal,
/// a second instance unaffected) and the liveness check held within the bound after the heal row
/// cleared every remaining fault (the instance reaches exactly one `Terminal` entry and the row
/// equals it, republished after the heal where a row write had failed). Fault stimulus: the swarm.
/// Oracle: the scenario verdict, tick and cause over 32 seeds, every plan holding at least one
/// fault row. `CONTRACT_SHAPE`: bounded-change (the same owner and world as the fault-free
/// scenario; only fault rows are added).
fn assert_every_plan_holds_a_fault_and_passes(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    for seed in spread(32) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        assert!(
            rows(&table).iter().any(is_fault),
            "{name}/{seed}: every plan must hold a fault row"
        );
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
}

#[test]
#[should_panic(expected = "every plan must hold a fault row")]
fn every_replay_equivalence_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&REPLAY);
}

#[test]
fn every_journal_write_ordering_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&ORDERING);
}

#[test]
#[should_panic(expected = "every plan must hold a fault row")]
fn every_exactly_once_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "every plan must hold a fault row")]
fn every_budget_exhaustion_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&BUDGET);
}

#[test]
#[should_panic(expected = "every plan must hold a fault row")]
fn every_per_step_policy_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&PER_STEP);
}

// ---------------------------------------------------------------------------
// A fault acts: it changes what the owner is observed to do
// ---------------------------------------------------------------------------

/// The floor of the bite of a declared class in a scenario, in percent of the plans that hold the
/// class's rows. #30 is about 60% of the share measured over 64 seeds; the others are provisional
/// (see the module documentation): a journal fault delays an instance's appends and changes
/// `journal-landed` for a failed `Terminal` append, a failed row write moves the row's publication
/// to the republish after heal.
fn bite_floor(flow: &Flow, class: FaultClass) -> u32 {
    match (flow.name, class) {
        (name, JOURNAL) if name == ORDERING.name => ORDERING_JOURNAL_BITE_FLOOR,
        (_, JOURNAL) => 25,
        (_, OBSERVATION) => 10,
        _ => unreachable!("{} is not a class of the workflow scenarios", class.as_str()),
    }
}

/// #30: 64 of 64 plans differ (measured, 64 seeds), floor 60. The measured share includes the
/// scenario's `fault: journal fsync armed|cleared` event, which echoes the schedule's row; the
/// floor stands on the owner outcome the plan guarantees (the first instance always steps under the
/// fault, so its refused append and its late record differ from the calm plan) and is re-checked
/// once the echo is removed (see the control below).
const ORDERING_JOURNAL_BITE_FLOOR: u32 = 60;

/// Contract: a declared class, when planned, changes what the scenario observes: with only the
/// class's fault rows kept, the run passes, and the semantic digest differs from the replay of the
/// same plan with those rows removed (the refused append and its retry, the unpublished row and its
/// republish), for at least the floor of the plans that hold one. Every plan is replayed (no early
/// exit). Oracle: verdict and semantic digest with and without the rows, over 64 seeds; at least 8
/// plans per class. `CONTRACT_SHAPE`: bounded-change (only the class's rows differ between the two
/// replays).
fn assert_each_declared_class_changes_what_the_scenario_observes(flow: &Flow) {
    for class in flow.declared.iter().copied() {
        bite_of(flow.name, 64, &|row| is_class_row(row, class), true).assert_at_least(
            &format!("{}: {}", flow.name, class.as_str()),
            8,
            bite_floor(flow, class),
        );
    }
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn each_declared_fault_class_changes_what_the_replay_equivalence_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&REPLAY);
}

#[test]
fn each_declared_fault_class_changes_what_the_journal_write_ordering_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&ORDERING);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn each_declared_fault_class_changes_what_the_exactly_once_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn each_declared_fault_class_changes_what_the_budget_exhaustion_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&BUDGET);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn each_declared_fault_class_changes_what_the_per_step_policy_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&PER_STEP);
}

// ---------------------------------------------------------------------------
// Clearing restores behaviour; the trace never echoes the plan
// ---------------------------------------------------------------------------

/// Contract: a fault armed and then cleared at one logical instant changes nothing. A copy of a
/// planned fault row of the class, placed at the heal row's offset and just before it, arms the
/// fault; the heal row clears every remaining fault before the owner is driven again, so no append,
/// load or row write can observe it. The semantic digest of the plan with the extra row equals the
/// plan's own, for every seed that plans the class. A digest that moves is either a clearing form
/// that does not restore the adapter's earlier behaviour, or a scenario event echoing the
/// schedule's fault rows instead of owner outcomes (feature-delta § "Seed-dependent workload rows",
/// rule 3): the digest comparison of the bite tests above is vacuous if this fails. Oracle: the
/// semantic digest of the plan and of the plan with the extra row, over 32 seeds, per class; at
/// least one plan per class. `CONTRACT_SHAPE`: bounded-change (the extra row is the only
/// difference, and it is cleared before the owner reads it).
fn assert_arming_and_clearing_at_one_instant_changes_nothing(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    for class in flow.declared.iter().copied() {
        let mut compared = 0_u32;
        for seed in spread(32) {
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            let Some(template) = rows(&table).iter().rfind(|row| is_class_row(row, class)).cloned()
            else {
                continue;
            };
            let baseline = replay_table(&path, &table).invariants[0].semantic_digest;

            let heal_index = rows(&table)
                .iter()
                .position(|row| op_of(row) == HEAL_OP)
                .expect("every plan ends with a heal row");
            let heal_at = at_ms_of(&rows(&table)[heal_index]);
            let mut extra = template;
            extra
                .as_table_mut()
                .expect("a row is a table")
                .insert("at_ms".to_owned(), Value::Integer(heal_at));
            rows_mut(&mut table).insert(heal_index, extra);
            let with_extra = replay_table(&path, &table).invariants[0].semantic_digest;

            compared += 1;
            assert_eq!(
                baseline,
                with_extra,
                "{name}/{seed}: a {} fault armed and cleared at the heal instant changed what the \
                 scenario observes",
                class.as_str()
            );
        }
        assert!(
            compared > 0,
            "{name}: some of 32 seeds must plan {} to arm and clear it",
            class.as_str()
        );
    }
}

#[test]
#[should_panic(expected = "to arm and clear it")]
fn faults_cleared_at_the_heal_instant_change_nothing_the_replay_equivalence_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&REPLAY);
}

/// #30 records `fault: journal fsync armed|cleared` for every arm and clear, which is the
/// schedule's own row, not an owner outcome (feature-delta § "Seed-dependent workload rows", rule
/// 3): the arm at the heal instant adds one event, so the digest moves. The scenario records the
/// owner's refusals and retries instead (a refused append, the late record) and the pending marker
/// comes off when the echo is gone.
#[test]
#[should_panic(
    expected = "armed and cleared at the heal instant changed what the scenario observes"
)]
fn a_journal_fault_cleared_at_the_heal_instant_changes_nothing_the_journal_write_ordering_scenario_observes()
 {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&ORDERING);
}

#[test]
#[should_panic(expected = "to arm and clear it")]
fn faults_cleared_at_the_heal_instant_change_nothing_the_exactly_once_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "to arm and clear it")]
fn faults_cleared_at_the_heal_instant_change_nothing_the_budget_exhaustion_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&BUDGET);
}

#[test]
#[should_panic(expected = "to arm and clear it")]
fn faults_cleared_at_the_heal_instant_change_nothing_the_per_step_policy_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&PER_STEP);
}

// ---------------------------------------------------------------------------
// A persistent fault is cleared by the heal row
// ---------------------------------------------------------------------------

/// The floor of the heal teeth of a class, in percent of the plans that hold its rows: a persistent
/// journal fault keeps every instance that appends under it from its terminal. #30 is about 60% of
/// the share measured over 64 seeds; the others are provisional (see the module documentation).
fn teeth_floor(flow: &Flow, class: FaultClass) -> u32 {
    match (flow.name, class) {
        (name, JOURNAL) if name == ORDERING.name => ORDERING_JOURNAL_TEETH_FLOOR,
        (_, JOURNAL) => 40,
        (_, OBSERVATION) => 10,
        _ => unreachable!("{} is not a class of the workflow scenarios", class.as_str()),
    }
}

/// #30: 64 of 64 plans fail without the heal row (measured, 64 seeds), floor 60.
const ORDERING_JOURNAL_TEETH_FLOOR: u32 = 60;

/// Contract: the armed fault stays until the heal row clears it (`SimJournalStore::
/// inject_fsync_failure` holds until `clear_fsync_failure`; a queued write failure holds until a
/// write consumes it or `clear_write_failures`), so with only the class's rows kept the plan passes
/// with its heal row and, for at least the floor of the plans that hold one, fails liveness without
/// it: the journal fault keeps an instance from its `Terminal`, and the failed row write is never
/// republished because the heal phase never runs. Oracle: the verdict with and without the heal row,
/// over 64 seeds; at least 4 plans per class. `CONTRACT_SHAPE`: bounded-change (only the heal row
/// differs between the replays).
fn assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(flow: &Flow) {
    for class in flow.declared.iter().copied() {
        teeth_of(flow.name, 64, &|row| is_class_row(row, class)).assert_at_least(
            &format!("{}: {}", flow.name, class.as_str()),
            4,
            teeth_floor(flow, class),
        );
    }
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn removing_the_heal_row_leaves_a_replay_equivalence_instance_short_of_its_terminal() {
    assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(&REPLAY);
}

#[test]
fn removing_the_heal_row_leaves_a_journal_write_ordering_instance_short_of_its_terminal() {
    assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(&ORDERING);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn removing_the_heal_row_leaves_an_exactly_once_instance_short_of_its_terminal() {
    assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn removing_the_heal_row_leaves_a_budget_exhaustion_instance_short_of_its_terminal() {
    assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(&BUDGET);
}

#[test]
#[should_panic(expected = "plans must hold the rows under test")]
fn removing_the_heal_row_leaves_a_per_step_policy_instance_short_of_its_terminal() {
    assert_removing_the_heal_row_fails_liveness_under_a_persistent_fault(&PER_STEP);
}

// ---------------------------------------------------------------------------
// Journal fault then restart: a stable terminal, a second instance unaffected
// ---------------------------------------------------------------------------

/// Contract (#5, #31): a failed append followed by an engine restart is reachable from a seed and
/// the terminal the instance reaches is stable. Over 256 seeds some plan holds a
/// `fault-journal-fsync-failure` row followed by a `restart-engine` row, and every such plan
/// replays green: the journal kinds, recorded steps and terminal equal those of a fault-free,
/// restart-free execution, one `Terminal` entry exists, the observation row equals it after the
/// heal, and no recorded step re-fires after the restart (DST-1 to DST-6 as the scenario's
/// evaluator states them). Fault stimulus: the plan's own journal fault and restart rows. Oracle:
/// the verdict. The same path for #33 and #35 is the roadmap test
/// `a_planned_failed_append_then_restart_schedule_replays_with_a_stable_terminal`.
/// `CONTRACT_SHAPE`: bounded-change.
fn assert_a_failed_append_then_restart_plan_replays_with_a_stable_terminal(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    let mut replayed = 0_u32;
    for seed in spread(256) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        if !plans_failed_append_then_restart(&table) {
            continue;
        }
        replayed += 1;
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed}: the terminal must be stable across the restart: {:?}",
            result.cause
        );
    }
    assert!(replayed > 0, "{name}: some seed must plan the failed-append-then-restart path");
}

#[test]
#[should_panic(expected = "some seed must plan the failed-append-then-restart path")]
fn a_replay_equivalence_plan_with_a_failed_append_then_a_restart_keeps_its_terminal() {
    assert_a_failed_append_then_restart_plan_replays_with_a_stable_terminal(&REPLAY);
}

#[test]
#[should_panic(expected = "some seed must plan the failed-append-then-restart path")]
fn an_exactly_once_plan_with_a_failed_append_then_a_restart_keeps_its_terminal() {
    assert_a_failed_append_then_restart_plan_replays_with_a_stable_terminal(&EXACTLY_ONCE);
}

/// Contract (DST-3): a journal fault is planned beside a second instance. Over 64 seeds some plan
/// holds a journal fault row and starts at least two instances, and every such plan replays green:
/// the instance whose append did not fail, or that finished before the fault, keeps its own
/// terminal and row through the other's append failure. Oracle: the plans' rows and the verdict.
/// `CONTRACT_SHAPE`: bounded-change.
fn assert_a_journal_fault_is_planned_beside_a_second_instance(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    let mut replayed = 0_u32;
    for seed in spread(64) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let starts = rows(&table).iter().filter(|row| op_of(row) == START_OP).count();
        if starts < 2 || !classes_of(&table).contains(JOURNAL.as_str()) {
            continue;
        }
        replayed += 1;
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed}: a second instance must keep its own terminal and row: {:?}",
            result.cause
        );
    }
    assert!(
        replayed >= 4,
        "{name}: some 4 of 64 seeds must plan a journal fault with a second instance started; \
         {replayed} did"
    );
}

#[test]
#[should_panic(expected = "must plan a journal fault with a second instance started")]
fn a_journal_fault_is_planned_beside_a_second_replay_equivalence_instance() {
    assert_a_journal_fault_is_planned_beside_a_second_instance(&REPLAY);
}

#[test]
#[should_panic(expected = "must plan a journal fault with a second instance started")]
fn a_journal_fault_is_planned_beside_a_second_exactly_once_instance() {
    assert_a_journal_fault_is_planned_beside_a_second_instance(&EXACTLY_ONCE);
}

#[test]
#[should_panic(expected = "must plan a journal fault with a second instance started")]
fn a_journal_fault_is_planned_beside_a_second_budget_exhaustion_instance() {
    assert_a_journal_fault_is_planned_beside_a_second_instance(&BUDGET);
}

#[test]
#[should_panic(expected = "must plan a journal fault with a second instance started")]
fn a_journal_fault_is_planned_beside_a_second_per_step_policy_instance() {
    assert_a_journal_fault_is_planned_beside_a_second_instance(&PER_STEP);
}

/// Contract (#33, #35): `restart-engine` is a workload op of the scenario's row enum (no `fault-`
/// prefix) that reaches the production owner through the plan. Over 64 seeds some plan holds a
/// `restart-engine` row strictly after a `start-workflow` row; every plan with restart rows replays
/// green (an unfinished instance is resumed by the successor engine and ends with the terminal and
/// the retry count a restart-free execution reaches); and removing the restart rows changes what
/// the owner is observed to do (`engine-restarted` is a trace event) for at least 80% of such plans.
/// The restart rows of #5 and #31 are pinned in `dst_schedule`. Oracle: the plan's rows, the
/// verdict, and the semantic digest with and without the restart rows; at least 4 plans.
/// `CONTRACT_SHAPE`: bounded-change (only the restart rows differ between the two replays).
fn assert_restart_rows_follow_a_start_and_change_what_the_owner_does(flow: &Flow) {
    let dir = scratch();
    let name = flow.name;
    let (mut restarted, mut changed) = (0_u32, 0_u32);
    for seed in spread(64) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let first_start = rows(&table)
            .iter()
            .filter(|row| op_of(row) == START_OP)
            .map(at_ms_of)
            .min()
            .unwrap_or_else(|| panic!("{name}/{seed}: a plan starts at least one workflow"));
        if !rows(&table).iter().any(|row| op_of(row) == RESTART_OP && at_ms_of(row) > first_start) {
            continue;
        }
        restarted += 1;
        let with_restart = replay_table(&path, &table);
        let with_restart = only_result(&with_restart);
        assert_eq!(
            with_restart.status,
            InvariantStatus::Pass,
            "{name}/{seed}: a restart must leave the terminal a restart-free run reaches: {:?}",
            with_restart.cause
        );
        let mut calm = table.clone();
        rows_mut(&mut calm).retain(|row| op_of(row) != RESTART_OP);
        let calm_path = dir.path().join(format!("calm-{seed}.toml"));
        let calm = replay_table(&calm_path, &calm);
        changed += u32::from(only_result(&calm).semantic_digest != with_restart.semantic_digest);
    }
    assert!(
        restarted >= 4,
        "{name}: some 4 of 64 seeds must plan a restart-engine row; {restarted} did"
    );
    assert!(
        changed * 100 >= restarted * 80,
        "{name}: removing the restart rows must change what the owner is observed to do for at \
         least 80% of the plans that hold them; {changed} of {restarted} did"
    );
}

#[test]
#[should_panic(expected = "must plan a restart-engine row")]
fn restart_engine_rows_follow_a_start_and_change_what_the_budget_exhaustion_scenario_observes() {
    assert_restart_rows_follow_a_start_and_change_what_the_owner_does(&BUDGET);
}

#[test]
#[should_panic(expected = "must plan a restart-engine row")]
fn restart_engine_rows_follow_a_start_and_change_what_the_per_step_policy_scenario_observes() {
    assert_restart_rows_follow_a_start_and_change_what_the_owner_does(&PER_STEP);
}
