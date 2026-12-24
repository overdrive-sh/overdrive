//! Fault classes of the scan reconcilers and hydrators (ADR-0394; feature-delta § "Scenarios,
//! declared classes and spec coverage"): the seven scenarios #24 `hydrator-eventually-converges`,
//! #26 `exit-event-observable-outcome`, #27 `terminal-contention-converges`, #28
//! `workload-gc-orphan-converges`, #29 `workload-gc-resubmit-creates-fresh`, #36
//! `svid-running-set-holds-valid-svid` and #39 `vm-reclamation-converges`.
//!
//! Owner path: `Harness::plan` and `Harness::replay` over the real production owners
//! (`ServiceMapHydrator`, `WorkloadLifecycle`, the exit observer, `svid-lifecycle`, the VM
//! reclamation sweep) with `Sim*` adapters at their ports. Evidence tier: Tier 1, in-process,
//! paused runtime, default lane. A fault is kept or removed by editing the written schedule file;
//! the oracles are the scenario verdict and the semantic digest of the replay (a report carries
//! digests, not events).
//!
//! What the tests prove, per scenario:
//!
//! * the swarm draws exactly the classes the DESIGN table declares, the ruled drops absent;
//! * every planned run holds at least one fault row and passes (the owner's oracle holds on
//!   every row and tick, and after the heal row);
//! * every declared class that can change what an owner decides does change the semantic digest
//!   (the fault acts on an owner);
//! * a fault armed and then cleared at the same logical instant changes nothing: the clearing
//!   form restores the adapter's earlier behaviour, and the trace records owner outcomes, never an
//!   echo of the schedule's fault rows. The digest comparison of a fault with its absence is
//!   vacuous if a scenario event echoes the plan; this control is the guard against that.
//!
//! The wall-clock step back and the driver exit have no clearing form (a one-off jump, a
//! self-clearing exit), so the arm-and-clear control does not apply to them. Their echo guard is a
//! world with no owner to act on the fault (no workload, or the race already over), where the
//! digest must not move; their bite and bound are judged beside it. A test marked pending states
//! the semantic text of the assertion it fails on today.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_reconcilers::svid_lifecycle::NEAR_EXPIRY_THRESHOLD_SECS;
use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::{Table, Value};

use super::dst_support::{
    at_ms_of, class_ops, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario,
    scratch,
};

placement!(host_pure);

/// A scenario and the classes its DESIGN row declares, in `FaultClass::ALL` order.
struct Scan {
    name: &'static str,
    declared: &'static [FaultClass],
}

const HYDRATOR: Scan =
    Scan { name: "hydrator-eventually-converges", declared: &[FaultClass::DataplaneUpdateFailure] };

const EXIT: Scan = Scan {
    name: "exit-event-observable-outcome",
    declared: &[
        FaultClass::ObservationWriteFailure,
        FaultClass::ObservationReadFailure,
        FaultClass::ClockWallStepBack,
        FaultClass::DriverExit,
    ],
};

const TERMINAL: Scan = Scan {
    name: "terminal-contention-converges",
    declared: &[
        FaultClass::ClockWallStepBack,
        FaultClass::DriverStopFailure,
        FaultClass::DriverExit,
    ],
};

const GC_ORPHAN: Scan = Scan {
    name: "workload-gc-orphan-converges",
    declared: &[FaultClass::ObservationReadFailure, FaultClass::DriverStopFailure],
};

const GC_RESUBMIT: Scan = Scan {
    name: "workload-gc-resubmit-creates-fresh",
    declared: &[
        FaultClass::ObservationReadFailure,
        FaultClass::ClockWallStepBack,
        FaultClass::DriverStopFailure,
        FaultClass::DriverStartRejection,
    ],
};

const SVID: Scan = Scan {
    name: "svid-running-set-holds-valid-svid",
    declared: &[
        FaultClass::ObservationWriteFailure,
        FaultClass::ObservationReadFailure,
        FaultClass::ClockWallStepBack,
    ],
};

const VM_RECLAMATION: Scan =
    Scan { name: "vm-reclamation-converges", declared: &[FaultClass::VmHostFault] };

/// Classes dropped from a scenario by ruling 2026-12-09, as `(scenario, class)`: asserted absent
/// by name in the failure text so a reader sees the ruling, and absent in fact because the plan's
/// classes must be a subset of the declared ones.
const RULED_DROPS: [(&str, FaultClass); 6] = [
    ("workload-gc-orphan-converges", FaultClass::DriverExit),
    ("workload-gc-orphan-converges", FaultClass::ClockWallStepBack),
    ("workload-gc-resubmit-creates-fresh", FaultClass::DriverExit),
    ("exit-event-observable-outcome", FaultClass::DriverStartRejection),
    ("terminal-contention-converges", FaultClass::DriverStartRejection),
    ("vm-reclamation-converges", FaultClass::DriverExit),
];

const WALL_CLOCK_STEP_BACK_OP: &str = "fault-wall-clock-step-back";

/// Well-spread seeds, `count` of them, the first being 0.
fn spread(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// The class a `fault-` op belongs to.
fn class_of(op: &str) -> Option<FaultClass> {
    FaultClass::ALL.into_iter().find(|class| class_ops(*class).contains(&op))
}

fn is_fault(row: &Value) -> bool {
    op_of(row).starts_with("fault-")
}

fn is_class_row(row: &Value, class: FaultClass) -> bool {
    class_ops(class).contains(&op_of(row))
}

/// The classes a scenario's bite and control tests judge: every declared class except the
/// wall-clock step back (no clearing form; judged by verdict and bound) and the driver exit
/// (self-clearing: an armed exit still fires after a clear, so it is not a control candidate).
fn clearable(scan: &Scan) -> Vec<FaultClass> {
    scan.declared
        .iter()
        .copied()
        .filter(|class| !matches!(class, FaultClass::ClockWallStepBack | FaultClass::DriverExit))
        .collect()
}

fn digest_of(path: &std::path::Path, table: &Table) -> overdrive_sim::TraceDigest {
    replay_table(path, table).invariants[0].semantic_digest
}

// ---------------------------------------------------------------------------
// The swarm draws exactly the declared classes
// ---------------------------------------------------------------------------

/// Contract: the scenario's swarm is a subset of the classes its DESIGN row declares (planner
/// rules 1 and 2): every fault row of every plan belongs to a declared class (a class ruled out
/// by the 2026-12-09 drops never appears), every declared class is planned by some seed, every
/// plan holds at least one fault row, and where the scenario declares more than one class the
/// subset varies across seeds. Fault stimulus: the swarm. Oracle: the fault ops of the written
/// files over 64 seeds, mapped to classes through the pinned op table. `CONTRACT_SHAPE`:
/// pure-function (the plan is a function of the seed).
fn assert_plans_exactly_the_declared_classes(scan: &Scan) {
    let dir = scratch();
    let name = scan.name;
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    let mut subsets: BTreeSet<Vec<&'static str>> = BTreeSet::new();
    let mut with_faults = 0_u32;
    for seed in spread(64) {
        let (_, table) = planned_table(dir.path(), seed, scenario(name));
        let mut classes: BTreeSet<&'static str> = BTreeSet::new();
        for row in rows(&table).iter().filter(|row| is_fault(row)) {
            let op = op_of(row);
            let class = class_of(op)
                .unwrap_or_else(|| panic!("{name}/{seed}: {op} belongs to no fault class"));
            let ruled_out = RULED_DROPS.iter().any(|(dropped, c)| *dropped == name && *c == class);
            assert!(
                scan.declared.contains(&class),
                "{name}/{seed}: {op} is class {}, which {name} does not declare{}",
                class.as_str(),
                if ruled_out { " (dropped by ruling 2026-12-09)" } else { "" }
            );
            classes.insert(class.as_str());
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
    for class in scan.declared {
        assert!(
            seen.contains(class.as_str()),
            "{name} declares {}; some of 64 seeds must plan it",
            class.as_str()
        );
    }
    assert_eq!(with_faults, 64, "{name}: every plan holds at least one fault row");
    if scan.declared.len() > 1 {
        assert!(
            subsets.len() >= 2,
            "{name}: the chosen class subset must vary across seeds, saw {subsets:?}"
        );
    }
}

#[test]
fn the_hydrator_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&HYDRATOR);
}

#[test]
fn the_exit_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&EXIT);
}

#[test]
fn the_terminal_contention_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&TERMINAL);
}

#[test]
fn the_workload_gc_orphan_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&GC_ORPHAN);
}

#[test]
fn the_workload_gc_resubmit_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&GC_RESUBMIT);
}

#[test]
fn the_svid_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&SVID);
}

#[test]
fn the_vm_reclamation_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&VM_RECLAMATION);
}

// ---------------------------------------------------------------------------
// The owner's oracle holds under every planned fault, on every tick and after heal
// ---------------------------------------------------------------------------

/// Contract: for every planned run of the scenario the verdict is a pass: the scenario's safety
/// check held after every row and tick (the owner's own contract under the fault) and its
/// liveness check held within the bound after the heal row cleared every remaining fault. Fault
/// stimulus: the swarm. Oracle: the scenario verdict, tick and cause over 32 seeds, every plan
/// holding at least one fault row. `CONTRACT_SHAPE`: bounded-change (the same owner and world
/// as the fault-free scenario; only fault rows are added).
fn assert_every_plan_holds_a_fault_and_passes(scan: &Scan) {
    let dir = scratch();
    let name = scan.name;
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
fn every_hydrator_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&HYDRATOR);
}

#[test]
fn every_exit_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&EXIT);
}

#[test]
fn every_terminal_contention_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&TERMINAL);
}

#[test]
fn every_workload_gc_orphan_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&GC_ORPHAN);
}

#[test]
fn every_workload_gc_resubmit_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&GC_RESUBMIT);
}

#[test]
fn every_svid_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&SVID);
}

#[test]
fn every_vm_reclamation_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&VM_RECLAMATION);
}

// ---------------------------------------------------------------------------
// A fault acts: it changes what the owner is observed to do
// ---------------------------------------------------------------------------

/// Retain the plan's non-fault rows and the rows `keep` accepts; every other fault row goes.
fn isolate(table: &mut Table, keep: impl Fn(&Value) -> bool) {
    rows_mut(table).retain(|row| !is_fault(row) || keep(row));
}

/// Contract: a fault row, when it acts, changes what the scenario observes: with only the fault
/// rows of `ops` kept, the run passes, and the semantic digest differs from the replay of the same
/// plan with those rows removed. The semantic digest rests on owner outcomes (rows written,
/// actions emitted, driven-port results), so a changed digest means the fault reached an owner;
/// the controls below prove the digest does not move when a fault cannot act.
///
/// Every seed that plans the rows is replayed (no early exit on the first seed that differs), and
/// the verdict must pass on each. Whether a planned row has something to act on (a workload live
/// when it lands, an operation pending at its instant) is not observable through the public
/// surface, so the bite is a fraction: at least `min_percent` of the seeds that plan the rows must
/// move the digest. The floor is stated per class by [`min_bite_percent`], with the reason.
/// Oracle: verdict and semantic digest with and without the rows, over 64 seeds.
/// `CONTRACT_SHAPE`: bounded-change (only the fault rows differ between the two replays).
fn assert_rows_change_what_the_scenario_observes(
    name: &str,
    label: &str,
    ops: &[&str],
    min_percent: u32,
) {
    let dir = scratch();
    let mut planned = 0_u32;
    let mut bit = 0_u32;
    for seed in spread(64) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(|row| ops.contains(&op_of(row))) {
            continue;
        }
        planned += 1;
        isolate(&mut table, |row| ops.contains(&op_of(row)));
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{name}/{seed}: with {label} armed the owner's oracle must hold: {:?}",
            faulted.cause
        );
        let with_fault = faulted.semantic_digest;
        rows_mut(&mut table).retain(|row| !ops.contains(&op_of(row)));
        if with_fault != digest_of(&path, &table) {
            bit += 1;
        }
    }
    assert!(planned > 0, "{name}: some of 64 seeds must plan {label}");
    assert!(
        bit * 100 >= planned * min_percent,
        "{name}: {label} must change what the scenario observes for at least {min_percent}% of \
         the seeds that plan it (the fault must reach an owner); {bit} of {planned} planned seeds \
         differed from their fault-free replay"
    );
}

/// The floor of [`assert_rows_change_what_the_scenario_observes`] for a class of a scenario, in
/// percent of the seeds that plan it.
///
/// A planned row has something to act on only when its instant finds the owner mid-operation (a
/// workload live and unexited, an update emitted, a stop dispatched), which the public surface
/// does not show, so each floor is calibrated from the digest-moving share measured over the 64
/// seeds and set near 60% of it, rounded down: low enough that a legitimate change to when an
/// owner acts does not trip it, high enough that a class acting on one seed in 64 cannot pass.
/// Measured share (seeds that differ of seeds that plan the class), then the floor:
///
/// * `dataplane-update-failure` (#24) 39/64: 35;
/// * `observation-write-failure` 20/45 in #26 (a write only fails the observer's row write when
///   the exit lands after it is armed), 45/46 in #36: 25;
/// * `observation-read-failure` 39/39 to 46/46 in every scenario: 60;
/// * `driver-stop-failure` 52/52 in #28, 35/43 in #29, 38/47 in #27: 50;
/// * `driver-start-rejection` 44/44: 60;
/// * `vm-host-fault` 57/64 (#39, as a class); `fault-vm-host-kill-scope-failure` 34/44: 45;
///   `fault-vm-host-discard-artifacts-failure` 30/37: 50;
/// * `driver-exit` 36/42 in #27: 50; 6/41 in #26, where the extra exit only moves the digest when
///   it precedes the first live workload's drawn exit: 8;
/// * `clock-wall-step-back`: the trace today records the schedule's own step back, so its measured
///   share (100%) is the echo and calibrates nothing. The owners' reaction to a lagged wall clock
///   (a restart deadline, a failure timestamp) shows in a digest without times only when it
///   reorders events, so the floor is one seed, and the no-owner controls guard the echo.
fn min_bite_percent(scenario: &str, class: FaultClass) -> u32 {
    match class {
        FaultClass::DataplaneUpdateFailure => 35,
        FaultClass::ObservationWriteFailure => 25,
        FaultClass::ObservationReadFailure | FaultClass::DriverStartRejection => 60,
        FaultClass::DriverExit if scenario == EXIT.name => 8,
        FaultClass::DriverStopFailure | FaultClass::VmHostFault | FaultClass::DriverExit => 50,
        FaultClass::ClockWallStepBack => 1,
        _ => unreachable!("{} is not a class of the scan scenarios", class.as_str()),
    }
}

fn assert_each_declared_class_changes_what_the_scenario_observes(scan: &Scan) {
    for class in clearable(scan).into_iter().chain(
        scan.declared.iter().copied().filter(|class| matches!(class, FaultClass::DriverExit)),
    ) {
        assert_rows_change_what_the_scenario_observes(
            scan.name,
            class.as_str(),
            class_ops(class),
            min_bite_percent(scan.name, class),
        );
    }
}

/// #24 runs against `SimDataplane`: a queued update failure is the dataplane's result for an
/// update the hydrator emitted (`result=err`), so the digest moves; a fixture write-back could not
/// fail an update. The hydrator converges after the heal row clears what no update consumed.
#[test]
fn a_dataplane_update_failure_changes_what_the_hydrator_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&HYDRATOR);
}

#[test]
fn each_declared_fault_class_changes_what_the_exit_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&EXIT);
}

#[test]
fn each_declared_fault_class_changes_what_the_terminal_contention_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&TERMINAL);
}

#[test]
fn each_declared_fault_class_changes_what_the_workload_gc_orphan_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&GC_ORPHAN);
}

#[test]
fn each_declared_fault_class_changes_what_the_workload_gc_resubmit_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&GC_RESUBMIT);
}

#[test]
fn each_declared_fault_class_changes_what_the_svid_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&SVID);
}

/// #39 observes the apply errors of the reclamation plan instead of discarding them: a failed
/// `kill_scope` and a failed `discard_artifacts` are each an observed outcome (the sweep retries
/// until the host is reclaimed), not a silent pass and not a violation of the oracle.
#[test]
fn a_failed_kill_scope_or_discard_is_observed_by_the_vm_reclamation_scenario() {
    for op in ["fault-vm-host-kill-scope-failure", "fault-vm-host-discard-artifacts-failure"] {
        let floor = if op.contains("kill-scope") { 45 } else { 50 };
        assert_rows_change_what_the_scenario_observes(VM_RECLAMATION.name, op, &[op], floor);
    }
}

#[test]
fn each_declared_fault_class_changes_what_the_vm_reclamation_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&VM_RECLAMATION);
}

/// Contract: a wall-clock step back acts on an owner. The step has no clearing form (a one-off
/// jump the owners' later reads keep), so the digest of the plan with its step rows must differ
/// from the plan without them for the seeds that plan one, and the run must pass. The trace must
/// record what an owner decided from the lagged wall clock (a restart deadline, a failure
/// timestamp), never the schedule's own step: the controls in the next section hold the digest
/// still where no owner can read the wall clock.
fn assert_wall_step_changes_what_the_scenario_observes(scan: &Scan) {
    assert_rows_change_what_the_scenario_observes(
        scan.name,
        FaultClass::ClockWallStepBack.as_str(),
        class_ops(FaultClass::ClockWallStepBack),
        min_bite_percent(scan.name, FaultClass::ClockWallStepBack),
    );
}

#[test]
fn a_wall_clock_step_back_changes_what_the_exit_scenario_observes() {
    assert_wall_step_changes_what_the_scenario_observes(&EXIT);
}

#[test]
fn a_wall_clock_step_back_changes_what_the_terminal_contention_scenario_observes() {
    assert_wall_step_changes_what_the_scenario_observes(&TERMINAL);
}

#[test]
fn a_wall_clock_step_back_changes_what_the_workload_gc_resubmit_scenario_observes() {
    assert_wall_step_changes_what_the_scenario_observes(&GC_RESUBMIT);
}

#[test]
fn a_wall_clock_step_back_changes_what_the_svid_scenario_observes() {
    assert_wall_step_changes_what_the_scenario_observes(&SVID);
}

// ---------------------------------------------------------------------------
// Clearing restores behaviour; the trace never echoes the plan
// ---------------------------------------------------------------------------

/// Contract: a fault armed and then cleared at one logical instant changes nothing. A copy of a
/// planned fault row of the class, placed at the heal row's offset and just before it, arms the
/// fault; the heal row clears every remaining fault before the owners tick again, so no owner
/// can observe it. The semantic digest of the plan with the extra row equals the plan's own, for
/// every seed that plans the class. A digest that moves is either a clearing form that does not
/// restore the adapter's earlier behaviour, or a scenario event echoing the schedule's fault
/// rows instead of owner outcomes. Oracle: the semantic digest of the plan and of the plan with
/// the extra row, over 32 seeds, per class. `CONTRACT_SHAPE`: bounded-change (the extra row is
/// the only difference, and it is cleared before any owner reads it).
fn assert_arming_and_clearing_at_one_instant_changes_nothing(scan: &Scan) {
    let dir = scratch();
    let name = scan.name;
    for class in clearable(scan) {
        let mut compared = 0_u32;
        for seed in spread(32) {
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            let Some(template) = rows(&table).iter().rfind(|row| is_class_row(row, class)).cloned()
            else {
                continue;
            };
            let baseline = digest_of(&path, &table);

            let heal_index = rows(&table)
                .iter()
                .position(|row| op_of(row) == "heal")
                .expect("every plan ends with a heal row");
            let heal_at = at_ms_of(&rows(&table)[heal_index]);
            let mut extra = template;
            extra
                .as_table_mut()
                .expect("a row is a table")
                .insert("at_ms".to_owned(), Value::Integer(heal_at));
            rows_mut(&mut table).insert(heal_index, extra);
            let with_extra = digest_of(&path, &table);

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
fn a_dataplane_update_failure_cleared_at_the_heal_instant_changes_nothing_the_hydrator_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&HYDRATOR);
}

#[test]
fn faults_cleared_at_the_heal_instant_change_nothing_the_exit_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&EXIT);
}

#[test]
fn faults_cleared_at_the_heal_instant_change_nothing_the_terminal_contention_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&TERMINAL);
}

#[test]
fn faults_cleared_at_the_heal_instant_change_nothing_the_workload_gc_orphan_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&GC_ORPHAN);
}

#[test]
fn faults_cleared_at_the_heal_instant_change_nothing_the_workload_gc_resubmit_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&GC_RESUBMIT);
}

#[test]
fn faults_cleared_at_the_heal_instant_change_nothing_the_svid_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&SVID);
}

#[test]
fn host_faults_cleared_at_the_heal_instant_change_nothing_the_vm_reclamation_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&VM_RECLAMATION);
}

// ---------------------------------------------------------------------------
// Faults with no clearing form: nothing for an owner to act on, nothing observed
// ---------------------------------------------------------------------------

fn is_heal(row: &Value) -> bool {
    op_of(row) == "heal"
}

/// Contract: the wall-clock step back and the driver exit cannot be cleared (a one-off jump, a
/// self-clearing exit), so the arm-and-clear control above does not apply to them: a step back
/// placed at the heal instant is read by every owner decision after it, and an armed exit still
/// fires. The control that guards them against a trace echoing the schedule is the world with no
/// owner to act on the fault: with every workload row removed, a plan holding the class's rows
/// must replay to the same semantic digest as the plan holding only its heal row. A digest that
/// moves means the trace records the schedule's fault row, not an outcome an owner decided from
/// the lagged clock or the scheduled exit. Oracle: the semantic digest of the two plans over 32
/// seeds. `CONTRACT_SHAPE`: bounded-change (only the fault rows differ, and no owner exists to
/// read them).
fn assert_a_fault_with_no_workload_to_act_on_changes_nothing(scan: &Scan, class: FaultClass) {
    let dir = scratch();
    let name = scan.name;
    let mut compared = 0_u32;
    for seed in spread(32) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(|row| is_class_row(row, class)) {
            continue;
        }
        rows_mut(&mut table).retain(|row| is_class_row(row, class) || is_heal(row));
        let armed = digest_of(&path, &table);
        rows_mut(&mut table).retain(is_heal);
        let quiet = digest_of(&path, &table);
        compared += 1;
        assert_eq!(
            armed,
            quiet,
            "{name}/{seed}: a {} fault with no workload to act on changed what the scenario \
             observes: the trace must record an owner's outcome, never the schedule's fault row",
            class.as_str()
        );
    }
    assert!(compared > 0, "{name}: some of 32 seeds must plan {}", class.as_str());
}

/// Pending: the trace records the scenario's own step back, not an owner outcome
#[test]
#[should_panic(expected = "fault with no workload to act on changed what the scenario observes")]
fn a_wall_clock_step_back_with_no_workload_changes_nothing_the_exit_scenario_observes() {
    assert_a_fault_with_no_workload_to_act_on_changes_nothing(&EXIT, FaultClass::ClockWallStepBack);
}

#[test]
fn a_driver_exit_with_no_workload_changes_nothing_the_exit_scenario_observes() {
    assert_a_fault_with_no_workload_to_act_on_changes_nothing(&EXIT, FaultClass::DriverExit);
}

/// Pending: the trace records the scenario's own step back, not an owner outcome
#[test]
#[should_panic(expected = "fault with no workload to act on changed what the scenario observes")]
fn a_wall_clock_step_back_with_no_workload_changes_nothing_the_workload_gc_resubmit_scenario_observes()
 {
    assert_a_fault_with_no_workload_to_act_on_changes_nothing(
        &GC_RESUBMIT,
        FaultClass::ClockWallStepBack,
    );
}

/// Pending: the trace records the scenario's own step back, not an owner outcome
#[test]
#[should_panic(expected = "fault with no workload to act on changed what the scenario observes")]
fn a_wall_clock_step_back_with_no_allocation_changes_nothing_the_svid_scenario_observes() {
    assert_a_fault_with_no_workload_to_act_on_changes_nothing(&SVID, FaultClass::ClockWallStepBack);
}

/// Contract: the terminal contention scenario cannot lose its one race (its world is built from
/// the `stop-race` row), so its control for the classes with no clearing form is a row placed at
/// the heal instant, after the race has been dispatched and resolved: with only the race kept, a
/// copy of a planned row of the class placed at the heal offset changes nothing. The exit row
/// arms "the next dispatch" and the step back lags reads of a clock no owner reads after the
/// race; a digest that moves records the schedule's row, not an owner outcome. Oracle: the
/// semantic digest of the race-only plan and of the same plan with the extra row, over 32 seeds.
/// `CONTRACT_SHAPE`: bounded-change (the extra row is the only difference).
fn assert_a_class_row_after_the_race_changes_nothing(scan: &Scan, class: FaultClass) {
    let dir = scratch();
    let name = scan.name;
    let mut compared = 0_u32;
    for seed in spread(32) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        let Some(template) = rows(&table).iter().rfind(|row| is_class_row(row, class)).cloned()
        else {
            continue;
        };
        rows_mut(&mut table).retain(|row| !is_fault(row));
        let baseline = digest_of(&path, &table);

        let heal_index =
            rows(&table).iter().position(is_heal).expect("every plan ends with a heal row");
        let heal_at = at_ms_of(&rows(&table)[heal_index]);
        let mut extra = template;
        extra
            .as_table_mut()
            .expect("a row is a table")
            .insert("at_ms".to_owned(), Value::Integer(heal_at));
        rows_mut(&mut table).insert(heal_index, extra);
        let with_extra = digest_of(&path, &table);

        compared += 1;
        assert_eq!(
            baseline,
            with_extra,
            "{name}/{seed}: a {} row placed at the heal instant, after the race, changed what \
             the scenario observes: the trace must record an owner outcome, never the schedule's \
             fault row",
            class.as_str()
        );
    }
    assert!(compared > 0, "{name}: some of 32 seeds must plan {}", class.as_str());
}

/// Pending: the trace records the scenario's own step back, not an owner outcome
#[test]
#[should_panic(expected = "after the race, changed what the scenario observes")]
fn a_wall_clock_step_back_after_the_race_changes_nothing_the_terminal_contention_scenario_observes()
{
    assert_a_class_row_after_the_race_changes_nothing(&TERMINAL, FaultClass::ClockWallStepBack);
}

#[test]
fn a_driver_exit_after_the_race_changes_nothing_the_terminal_contention_scenario_observes() {
    assert_a_class_row_after_the_race_changes_nothing(&TERMINAL, FaultClass::DriverExit);
}

// ---------------------------------------------------------------------------
// The owners recover from a rejected or faulted start: the liveness check does not waive it
// ---------------------------------------------------------------------------

/// A fault row of `op` at `at_ms`, a field-free row.
fn bare_row(op: &str, at_ms: i64) -> Value {
    let mut row = Table::new();
    row.insert("op".to_owned(), Value::String(op.to_owned()));
    row.insert("at_ms".to_owned(), Value::Integer(at_ms));
    Value::Table(row)
}

/// The workload a row names, when it has one.
fn workload_of(row: &Value) -> Option<&str> {
    row.get("workload").and_then(Value::as_str)
}

/// Contract: a workload whose allocation's start was rejected is eventually Running under a new
/// allocation id. The lifecycle reconciler restarts a failed allocation after
/// `RESTART_BACKOFF_DURATION`, so a rejected-start row alone does not satisfy liveness for a
/// workload whose intent is present (never orphaned) or present again (resubmitted).
///
/// Fault stimulus: one `fault-driver-start-rejection` row, armed just before the start it must
/// reject: at the first instant for a present workload, at the resubmit instant for a resubmitted
/// one. The plan is cut to that one workload and its heal row follows its last row by
/// `HEAL_AFTER_LAST_ROW_MS`, so the run ends at the first heal tick at which the scenario's
/// liveness check passes. Oracle: the verdict passes, and the heal ticks consumed (`tick` of the
/// result: the run ends at the first tick liveness holds) are at least those the restart needs: a
/// fresh allocation cannot be Running before the failure plus the restart backoff, and the failure
/// is not observed before the last row's instant, so no fewer than
/// `(RESTART_BACKOFF_MS - HEAL_AFTER_LAST_ROW_MS) / OWNER_TICK_MS` heal ticks can precede it. A
/// check satisfied by the rejected row ends the run on the first tick. `CONTRACT_SHAPE`:
/// bounded-change (the same owner and world as the fault-free scenario; one fault row).
fn assert_a_rejected_start_ends_the_run_only_after_a_fresh_allocation_runs(
    seeds: impl Iterator<Item = u64>,
    resubmitted: bool,
) -> u32 {
    /// The restart backoff the owner waits after a failed allocation, in milliseconds.
    const RESTART_BACKOFF_MS: i64 = 1_000;
    /// The heal row's offset after the last row of the cut plan, in milliseconds.
    const HEAL_AFTER_LAST_ROW_MS: i64 = 200;
    /// The owner tick period, in milliseconds.
    const OWNER_TICK_MS: i64 = 100;
    let min_ticks = u64::try_from((RESTART_BACKOFF_MS - HEAL_AFTER_LAST_ROW_MS) / OWNER_TICK_MS)
        .expect("positive");
    let dir = scratch();
    let name = GC_RESUBMIT.name;
    let mut compared = 0_u32;
    for seed in seeds {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        let first = rows(&table)
            .iter()
            .filter(|row| op_of(row) == "submit")
            .min_by_key(|row| at_ms_of(row))
            .and_then(workload_of)
            .expect("every plan submits a workload")
            .to_owned();
        let has = |table: &Table, op: &str| {
            rows(table)
                .iter()
                .any(|row| op_of(row) == op && workload_of(row) == Some(first.as_str()))
        };
        if has(&table, "resubmit") != resubmitted {
            continue;
        }
        rows_mut(&mut table).retain(|row| match op_of(row) {
            "submit" => workload_of(row) == Some(first.as_str()),
            "orphan" | "resubmit" => resubmitted && workload_of(row) == Some(first.as_str()),
            _ => false,
        });
        let arm_at = if resubmitted {
            rows(&table).iter().find(|row| op_of(row) == "resubmit").map_or(0, at_ms_of)
        } else {
            0
        };
        let last_at = rows(&table).iter().map(at_ms_of).max().expect("a submit row");
        rows_mut(&mut table).insert(0, bare_row("fault-driver-start-rejection", arm_at));
        rows_mut(&mut table).push(bare_row("heal", last_at.max(arm_at) + HEAL_AFTER_LAST_ROW_MS));

        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed}: a rejected start is recovered by the owner: {:?}",
            result.cause
        );
        assert!(
            result.tick >= min_ticks,
            "{name}/{seed}: a workload whose start was rejected must be Running under a fresh \
             allocation before the run ends: a rejected-start row alone does not satisfy \
             liveness (the run ended after {} heal ticks, the restart needs at least {min_ticks})",
            result.tick
        );
        compared += 1;
    }
    compared
}

/// Pending: the scenario's liveness check accepts the rejected-start row of a present workload as
/// its outcome, so the run ends on the first heal tick, before the restart.
#[test]
#[should_panic(expected = "a rejected-start row alone does not satisfy liveness")]
fn a_rejected_start_of_a_present_workload_ends_the_run_only_after_its_fresh_allocation_runs() {
    let compared =
        assert_a_rejected_start_ends_the_run_only_after_a_fresh_allocation_runs(spread(16), false);
    assert!(compared >= 4, "at least 4 of 16 seeds must keep the first workload present");
}

/// Pending: the same, for a workload resubmitted after its garbage collection.
#[test]
#[should_panic(expected = "a rejected-start row alone does not satisfy liveness")]
fn a_rejected_start_of_a_resubmitted_workload_ends_the_run_only_after_its_fresh_allocation_runs() {
    let compared =
        assert_a_rejected_start_ends_the_run_only_after_a_fresh_allocation_runs(spread(32), true);
    assert!(compared >= 8, "at least 8 of 32 seeds must resubmit the first workload");
}

/// Contract: a workload whose reconcile ticks all faulted before it was placed is still placed
/// and observed once the fault clears: the liveness check does not waive it. Fault stimulus: a
/// sticky `alloc_status` read failure from the first instant, with every other fault row removed,
/// so every owner tick of every workload fails until the heal row. Oracle: with the heal row the
/// run passes (each workload is placed after the heal and its consumed exit has an outcome); the
/// same plan without the heal row fails liveness, because workloads that were never placed are not
/// a vacuous pass. Over 16 seeds. `CONTRACT_SHAPE`: bounded-change.
fn exit_plan_with_a_read_fault_from_the_start(
    dir: &std::path::Path,
    seed: u64,
) -> (std::path::PathBuf, Table) {
    let (path, mut table) = planned_table(dir, seed, scenario(EXIT.name));
    rows_mut(&mut table).retain(|row| !is_fault(row));
    rows_mut(&mut table).insert(0, bare_row("fault-observation-alloc-status-rows-read-failure", 0));
    (path, table)
}

#[test]
fn a_workload_whose_ticks_all_faulted_is_placed_and_observed_after_heal() {
    let dir = scratch();
    for seed in spread(16) {
        let (path, table) = exit_plan_with_a_read_fault_from_the_start(dir.path(), seed);
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{}/{seed}: workloads unplaced until the heal must be placed and observed after it: \
             {:?}",
            EXIT.name,
            result.cause
        );
    }
}

/// Pending: the exit liveness check waives a workload whose every tick faulted before placement.
#[test]
#[should_panic(expected = "must fail liveness, not be waived")]
fn a_workload_that_never_got_placed_fails_the_exit_liveness_check() {
    let dir = scratch();
    for seed in spread(16) {
        let (path, mut table) = exit_plan_with_a_read_fault_from_the_start(dir.path(), seed);
        rows_mut(&mut table).retain(|row| !is_heal(row));
        let report = replay_table(&path, &table);
        assert_eq!(
            only_result(&report).status,
            InvariantStatus::Fail,
            "{}/{seed}: a workload whose every tick faulted and which was never placed must fail \
             liveness, not be waived",
            EXIT.name
        );
    }
}

// ---------------------------------------------------------------------------
// A persistent fault is cleared by the heal row
// ---------------------------------------------------------------------------

/// Contract: the scripted stop failure is sticky (`SimDriver::script_stop_failure` holds until
/// re-scripted), so only the heal row's clearing form lets the garbage collector's stop through:
/// with only the class's rows kept, the plan passes with its heal row and, for some seed, fails
/// liveness without it. Fault stimulus: the class's own rows. Oracle: the verdict with and
/// without the heal row, over 64 seeds. `CONTRACT_SHAPE`: bounded-change.
fn assert_removing_the_heal_row_fails_liveness_under_a_stop_failure(name: &str) {
    let dir = scratch();
    let class = FaultClass::DriverStopFailure;
    let mut planned = 0_u32;
    let mut has_teeth = false;
    for seed in spread(64) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(|row| is_class_row(row, class)) {
            continue;
        }
        planned += 1;
        isolate(&mut table, |row| is_class_row(row, class));
        let healed = replay_table(&path, &table);
        assert_eq!(
            only_result(&healed).status,
            InvariantStatus::Pass,
            "{name}/{seed}: the heal row clears driver-stop-failure"
        );
        rows_mut(&mut table).retain(|row| op_of(row) != "heal");
        if only_result(&replay_table(&path, &table)).status == InvariantStatus::Fail {
            has_teeth = true;
            break;
        }
    }
    assert!(planned > 0, "{name}: some of 64 seeds must plan driver-stop-failure");
    assert!(
        has_teeth,
        "{name}: with the heal row removed a sticky stop failure must fail liveness for some seed"
    );
}

#[test]
fn removing_the_heal_row_leaves_the_orphan_unstopped_under_a_stop_failure() {
    assert_removing_the_heal_row_fails_liveness_under_a_stop_failure(GC_ORPHAN.name);
}

#[test]
fn removing_the_heal_row_leaves_the_orphan_unstopped_under_a_stop_failure_before_a_resubmit() {
    assert_removing_the_heal_row_fails_liveness_under_a_stop_failure(GC_RESUBMIT.name);
}

// ---------------------------------------------------------------------------
// Wall-clock step back (criterion 3)
// ---------------------------------------------------------------------------

/// Contract: the step back is a one-off jump of whole seconds, at least one and smaller than the
/// SVID near-expiry threshold (`NEAR_EXPIRY_THRESHOLD_SECS`, half the workload SVID TTL), the one
/// wall-clock duration every scenario's liveness check can depend on; every plan holding one
/// passes (liveness runs on the logical clock and holds after the jump). The per-scenario
/// `max_back` itself is private to each scenario; the bound is observed through the drawn
/// `by_s` of every plan over 64 seeds. Fault stimulus: `fault-wall-clock-step-back` rows.
/// Oracle: the row's `by_s` and the scenario verdict. `CONTRACT_SHAPE`: bounded-change.
fn assert_wall_clock_step_back_is_bounded_and_liveness_holds(scan: &Scan) {
    let dir = scratch();
    let name = scan.name;
    let mut planned = 0_u32;
    for seed in spread(64) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let steps: Vec<&Value> =
            rows(&table).iter().filter(|row| op_of(row) == WALL_CLOCK_STEP_BACK_OP).collect();
        if steps.is_empty() {
            continue;
        }
        planned += 1;
        for step in steps {
            let by = step
                .get("by_s")
                .and_then(Value::as_integer)
                .unwrap_or_else(|| panic!("{name}/{seed}: a step back carries whole seconds by_s"));
            assert!(
                (1..i64::try_from(NEAR_EXPIRY_THRESHOLD_SECS).expect("the threshold fits"))
                    .contains(&by),
                "{name}/{seed}: by_s {by} must be at least 1 and below the SVID near-expiry \
                 threshold of {NEAR_EXPIRY_THRESHOLD_SECS} s"
            );
        }
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed}: liveness must hold after a wall-clock step back: {:?}",
            result.cause
        );
    }
    assert!(planned > 0, "{name} declares clock-wall-step-back; some of 64 seeds must plan it");
}

#[test]
fn the_exit_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&EXIT);
}

#[test]
fn the_terminal_contention_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&TERMINAL);
}

#[test]
fn the_workload_gc_resubmit_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&GC_RESUBMIT);
}

#[test]
fn the_svid_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&SVID);
}
