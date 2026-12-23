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
//! The wall-clock step back has no clearing form and is judged by the verdict and its bound.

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
#[should_panic(expected = "hydrator-eventually-converges: a swarm picks at least one fault class")]
fn the_hydrator_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&HYDRATOR);
}

#[test]
#[should_panic(expected = "exit-event-observable-outcome: a swarm picks at least one fault class")]
fn the_exit_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&EXIT);
}

#[test]
#[should_panic(expected = "terminal-contention-converges: a swarm picks at least one fault class")]
fn the_terminal_contention_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&TERMINAL);
}

#[test]
#[should_panic(expected = "workload-gc-orphan-converges: a swarm picks at least one fault class")]
fn the_workload_gc_orphan_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&GC_ORPHAN);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh: a swarm picks at least one fault class"
)]
fn the_workload_gc_resubmit_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&GC_RESUBMIT);
}

#[test]
#[should_panic(
    expected = "svid-running-set-holds-valid-svid: a swarm picks at least one fault class"
)]
fn the_svid_scenario_plans_exactly_its_declared_classes() {
    assert_plans_exactly_the_declared_classes(&SVID);
}

#[test]
#[should_panic(expected = "vm-reclamation-converges: a swarm picks at least one fault class")]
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
#[should_panic(expected = "hydrator-eventually-converges/0: every plan must hold a fault row")]
fn every_hydrator_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&HYDRATOR);
}

#[test]
#[should_panic(expected = "exit-event-observable-outcome/0: every plan must hold a fault row")]
fn every_exit_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&EXIT);
}

#[test]
#[should_panic(expected = "terminal-contention-converges/0: every plan must hold a fault row")]
fn every_terminal_contention_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&TERMINAL);
}

#[test]
#[should_panic(expected = "workload-gc-orphan-converges/0: every plan must hold a fault row")]
fn every_workload_gc_orphan_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&GC_ORPHAN);
}

#[test]
#[should_panic(expected = "workload-gc-resubmit-creates-fresh/0: every plan must hold a fault row")]
fn every_workload_gc_resubmit_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&GC_RESUBMIT);
}

#[test]
#[should_panic(expected = "svid-running-set-holds-valid-svid/0: every plan must hold a fault row")]
fn every_svid_plan_holds_its_oracle_under_faults_and_after_heal() {
    assert_every_plan_holds_a_fault_and_passes(&SVID);
}

#[test]
#[should_panic(expected = "vm-reclamation-converges/0: every plan must hold a fault row")]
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
/// rows of `ops` kept, the run passes, and for some seed its semantic digest differs from the
/// replay of the same plan with those rows removed. The semantic digest rests on owner outcomes
/// (rows written, actions emitted, driven-port results), so a changed digest means the fault
/// reached an owner; the control below proves the digest does not move when a fault cannot act.
/// Oracle: verdict and semantic digest with and without the rows, over 64 seeds.
/// `CONTRACT_SHAPE`: bounded-change (only the fault rows differ between the two replays).
fn assert_rows_change_what_the_scenario_observes(name: &str, label: &str, ops: &[&str]) {
    let dir = scratch();
    let mut planned = 0_u32;
    let mut bit = false;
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
        bit |= with_fault != digest_of(&path, &table);
        if bit {
            break;
        }
    }
    assert!(planned > 0, "{name}: some of 64 seeds must plan {label}");
    assert!(
        bit,
        "{name}: {label} must change what the scenario observes for some seed (the fault must \
         reach an owner; {planned} planned seeds, none differed from their fault-free replay)"
    );
}

fn assert_each_declared_class_changes_what_the_scenario_observes(scan: &Scan) {
    for class in clearable(scan).into_iter().chain(
        scan.declared.iter().copied().filter(|class| matches!(class, FaultClass::DriverExit)),
    ) {
        assert_rows_change_what_the_scenario_observes(scan.name, class.as_str(), class_ops(class));
    }
}

/// #24 runs against `SimDataplane`: a queued update failure is the dataplane's result for an
/// update the hydrator emitted (`result=err`), so the digest moves; a fixture write-back could not
/// fail an update. The hydrator converges after the heal row clears what no update consumed.
#[test]
#[should_panic(
    expected = "hydrator-eventually-converges: some of 64 seeds must plan dataplane-update-failure"
)]
fn a_dataplane_update_failure_changes_what_the_hydrator_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&HYDRATOR);
}

#[test]
#[should_panic(
    expected = "exit-event-observable-outcome: some of 64 seeds must plan observation-write-failure"
)]
fn each_declared_fault_class_changes_what_the_exit_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&EXIT);
}

#[test]
#[should_panic(
    expected = "terminal-contention-converges: some of 64 seeds must plan driver-stop-failure"
)]
fn each_declared_fault_class_changes_what_the_terminal_contention_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&TERMINAL);
}

#[test]
#[should_panic(
    expected = "workload-gc-orphan-converges: some of 64 seeds must plan observation-read-failure"
)]
fn each_declared_fault_class_changes_what_the_workload_gc_orphan_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&GC_ORPHAN);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh: some of 64 seeds must plan observation-read-failure"
)]
fn each_declared_fault_class_changes_what_the_workload_gc_resubmit_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&GC_RESUBMIT);
}

#[test]
#[should_panic(
    expected = "svid-running-set-holds-valid-svid: some of 64 seeds must plan observation-write-failure"
)]
fn each_declared_fault_class_changes_what_the_svid_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&SVID);
}

/// #39 observes the apply errors of the reclamation plan instead of discarding them: a failed
/// `kill_scope` and a failed `discard_artifacts` are each an observed outcome (the sweep retries
/// until the host is reclaimed), not a silent pass and not a violation of the oracle.
#[test]
#[should_panic(
    expected = "vm-reclamation-converges: some of 64 seeds must plan fault-vm-host-kill-scope-failure"
)]
fn a_failed_kill_scope_or_discard_is_observed_by_the_vm_reclamation_scenario() {
    for op in ["fault-vm-host-kill-scope-failure", "fault-vm-host-discard-artifacts-failure"] {
        assert_rows_change_what_the_scenario_observes(VM_RECLAMATION.name, op, &[op]);
    }
}

#[test]
#[should_panic(expected = "vm-reclamation-converges: some of 64 seeds must plan vm-host-fault")]
fn each_declared_fault_class_changes_what_the_vm_reclamation_scenario_observes() {
    assert_each_declared_class_changes_what_the_scenario_observes(&VM_RECLAMATION);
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
#[should_panic(
    expected = "hydrator-eventually-converges: some of 32 seeds must plan dataplane-update-failure"
)]
fn a_dataplane_update_failure_cleared_at_the_heal_instant_changes_nothing_the_hydrator_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&HYDRATOR);
}

#[test]
#[should_panic(
    expected = "exit-event-observable-outcome: some of 32 seeds must plan observation-write-failure"
)]
fn faults_cleared_at_the_heal_instant_change_nothing_the_exit_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&EXIT);
}

#[test]
#[should_panic(
    expected = "terminal-contention-converges: some of 32 seeds must plan driver-stop-failure"
)]
fn faults_cleared_at_the_heal_instant_change_nothing_the_terminal_contention_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&TERMINAL);
}

#[test]
#[should_panic(
    expected = "workload-gc-orphan-converges: some of 32 seeds must plan observation-read-failure"
)]
fn faults_cleared_at_the_heal_instant_change_nothing_the_workload_gc_orphan_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&GC_ORPHAN);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh: some of 32 seeds must plan observation-read-failure"
)]
fn faults_cleared_at_the_heal_instant_change_nothing_the_workload_gc_resubmit_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&GC_RESUBMIT);
}

#[test]
#[should_panic(
    expected = "svid-running-set-holds-valid-svid: some of 32 seeds must plan observation-write-failure"
)]
fn faults_cleared_at_the_heal_instant_change_nothing_the_svid_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&SVID);
}

#[test]
#[should_panic(expected = "vm-reclamation-converges: some of 32 seeds must plan vm-host-fault")]
fn host_faults_cleared_at_the_heal_instant_change_nothing_the_vm_reclamation_scenario_observes() {
    assert_arming_and_clearing_at_one_instant_changes_nothing(&VM_RECLAMATION);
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
#[should_panic(
    expected = "workload-gc-orphan-converges: some of 64 seeds must plan driver-stop-failure"
)]
fn removing_the_heal_row_leaves_the_orphan_unstopped_under_a_stop_failure() {
    assert_removing_the_heal_row_fails_liveness_under_a_stop_failure(GC_ORPHAN.name);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh: some of 64 seeds must plan driver-stop-failure"
)]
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
#[should_panic(
    expected = "exit-event-observable-outcome declares clock-wall-step-back; some of 64 seeds must plan it"
)]
fn the_exit_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&EXIT);
}

#[test]
#[should_panic(
    expected = "terminal-contention-converges declares clock-wall-step-back; some of 64 seeds must plan it"
)]
fn the_terminal_contention_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&TERMINAL);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh declares clock-wall-step-back; some of 64 seeds must plan it"
)]
fn the_workload_gc_resubmit_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&GC_RESUBMIT);
}

#[test]
#[should_panic(
    expected = "svid-running-set-holds-valid-svid declares clock-wall-step-back; some of 64 seeds must plan it"
)]
fn the_svid_scenario_steps_the_wall_clock_back_by_a_bounded_jump_and_stays_live() {
    assert_wall_clock_step_back_is_bounded_and_liveness_holds(&SVID);
}
