//! Replay and determinism of the timeline scenarios (ADR-0390, ADR-0391, ADR-0396, ADR-0398).
//!
//! Owner path: `Harness::plan` and `Harness::replay` over the real production owners
//! (`WorkflowEngine`, `ReconcilerRuntime`, the gateway application, the volume launcher) with
//! `Sim*` adapters at their ports, on one paused current-thread runtime per call. Evidence tier:
//! Tier 1, in-process, default lane, no `cfg`. Process-scoped nondeterminism is the second
//! process in `tests/integration/dst_seeded_reproduction.rs`.
//!
//! Oracles are the two digests the report carries and the scenario's own verdict. Fault stimulus:
//! the swarm the planner draws; a fault is removed or kept by editing the written schedule file.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use overdrive_sim::spec::SpecEffect;
use overdrive_sim::{
    ApplicationStatusRead, ClaimRead, GatewayEffect, Harness, Invariant, InvariantStatus,
    LaunchClaim, NotValidated, RootSeed, ScheduleFile, SpecCoverage, SpecRun, SpecStep,
    StartOutcome, VolumeEffect, spec_coverage,
};
use overdrive_testing::placement;
use proptest::prelude::*;

use super::dst_support::{
    CLUSTER_SCENARIO, SPEC_SCENARIOS, at_ms_of, bite_of, only_result, op_of, plan_and_replay,
    planned_table, replay_table, rows, rows_mut, scenario, scratch, spread, teeth_of,
    timeline_scenarios,
};

placement!(host_pure);

// ---------------------------------------------------------------------------
// Determinism and trace shape (ADR-0390, ADR-0396)
// ---------------------------------------------------------------------------

/// SHA-256 of zero bytes: the semantic digest of a scenario that emitted no scenario event (ADR-0396).
const EMPTY_TRACE_DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Contract: for every timeline scenario and eight fixed seeds, one plan is replayed twice (once
/// directly, once from its written schedule file) and both runs pass, give equal full and
/// semantic digests, the full digest differs from the semantic one (the driver's row-boundary
/// events are in the full digest only), and the semantic digest is not that of an empty trace
/// (the twin check is never a comparison of two empty traces). Fault stimulus: whatever the swarm
/// plans. Oracle: the verdict and both digests of the two replays. `CONTRACT_SHAPE`: pure-function
/// (the run is a function of the schedule).
#[test]
fn every_scenario_replays_green_and_deterministically_with_a_seed_shaped_trace() {
    let dir = scratch();
    for name in timeline_scenarios() {
        for seed in spread(8) {
            let planned = Harness::plan(RootSeed::new(seed), scenario(name));
            let path = dir.path().join("planned.toml");
            planned.write(&path).expect("the plan writes");
            let direct = Harness::replay(&planned).expect("the plan replays");
            let from_file = Harness::replay(&ScheduleFile::read(&path).expect("the file reads"))
                .expect("the file replays");
            let (first, second) = (only_result(&direct), only_result(&from_file));
            let empty: overdrive_sim::TraceDigest =
                EMPTY_TRACE_DIGEST.parse().expect("the empty-trace digest is 64 lowercase hex");

            assert_eq!(
                first.status,
                InvariantStatus::Pass,
                "{name}/{seed} failed at tick {} on {}: {:?}",
                first.tick,
                first.host,
                first.cause
            );
            assert_eq!(first.trace_digest, second.trace_digest, "{name}/{seed}: full digests");
            assert_eq!(
                first.semantic_digest, second.semantic_digest,
                "{name}/{seed}: semantic digests"
            );
            assert_ne!(
                first.trace_digest, first.semantic_digest,
                "{name}/{seed}: the full digest records driver events the semantic digest does not"
            );
            assert_ne!(
                first.semantic_digest, empty,
                "{name}/{seed}: the scenario emitted no event, so its twin check compares two empty traces"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Heal and liveness (ADR-0394)
// ---------------------------------------------------------------------------

/// The pinned row ops of the gossip classes (feature-delta § "Row `op` names").
const GOSSIP_PARTITION_OP: &str = "fault-gossip-partition";
const GOSSIP_LOSS_OP: &str = "fault-gossip-loss";
const GOSSIP_REORDER_OP: &str = "fault-gossip-reorder";
const WALL_CLOCK_STEP_BACK_OP: &str = "fault-wall-clock-step-back";

const GOSSIP_STALL_OP: &str = "fault-gossip-stall";

/// The floors of the heal-row teeth tests, in percent of the plans that hold the class's rows: the
/// share whose replay fails liveness without the heal row, with only that class's fault rows kept
/// so a co-planned fault is not the reason it fails. About 60% of the share measured over 64 seeds
/// (plans that fail of plans that hold the class): partition 22 of 41, loss 17 of 40, stall 29 of
/// 48. A plan whose fault holds back nothing stays converged without the heal row,
/// so the share is below 100%.
const PARTITION_TEETH_FLOOR: u32 = 32;
const LOSS_TEETH_FLOOR: u32 = 25;
const STALL_TEETH_FLOOR: u32 = 36;

/// Contract: the heal row clears every fault, so liveness holds after it; with the heal row
/// removed from a schedule that holds a persistent partition, the liveness check fails (the check
/// has teeth). A partition between two peers holds back only the writes those two peers make, so a
/// plan whose partition cuts no traffic stays converged without the heal row: every healed plan
/// must pass, and the heal row must be load-bearing for at least [`PARTITION_TEETH_FLOOR`] percent
/// of the plans that hold a partition. Fault stimulus: a gossip partition, the plan's other fault
/// rows removed. Oracle: the scenario verdict with and without the heal row, over 64 seeds.
/// `CONTRACT_SHAPE`: bounded-change.
#[test]
fn removing_the_heal_row_from_a_persistent_partition_fails_the_liveness_check() {
    teeth_of(CLUSTER_SCENARIO, 64, &|row| op_of(row) == GOSSIP_PARTITION_OP).assert_at_least(
        "gossip-partition",
        4,
        PARTITION_TEETH_FLOOR,
    );
}

/// Contract: the heal row also clears the two other persistent gossip faults, withheld deliveries
/// (`gossip-loss`) and a stalled node (`gossip-stall`): with that one class's rows kept and every
/// other fault row removed, the plan passes with its heal row and, for at least the class's floor
/// of the plans that hold it, fails liveness without it. Isolating the class keeps a co-planned
/// partition from being the reason the unhealed replay fails. Fault stimulus: the class's own
/// rows. Oracle: the scenario verdict with and without the heal row, over 64 seeds.
/// `CONTRACT_SHAPE`: bounded-change.
#[test]
fn the_heal_row_also_clears_withheld_deliveries_and_stalled_nodes() {
    for (class, class_op, floor) in
        [("loss", GOSSIP_LOSS_OP, LOSS_TEETH_FLOOR), ("stall", GOSSIP_STALL_OP, STALL_TEETH_FLOOR)]
    {
        teeth_of(CLUSTER_SCENARIO, 64, &|row| op_of(row) == class_op).assert_at_least(
            &format!("gossip-{class}"),
            4,
            floor,
        );
    }
}

/// The floors of the loss and reorder bite test, in percent of the plans that hold the class: the
/// share whose semantic digest differs from the replay of the same plan without the class's rows.
/// About 60% of the share measured over 256 seeds (plans that differ of plans that hold the class):
/// loss 92 of 158, reorder 43 of 57. A planner that places rows with nothing pending on their
/// link lowers the share.
const LOSS_BITE_FLOOR: u32 = 34;
const REORDER_BITE_FLOOR: u32 = 45;

/// Contract: the gossip faults bite. Removing the `gossip-loss` rows from a schedule changes what
/// the cluster scenario observes (its semantic digest), and so does removing the `gossip-reorder`
/// rows, for at least the class's floor of the plans that hold them; a planner that places loss or
/// reorder rows with nothing pending fails this. Every plan is replayed (no early exit). The
/// semantic digest rests on what the peers observed (scenario events carry observed outcomes,
/// never an echo of the schedule's rows), so a changed digest means the fault acted on a delivery.
/// Oracle: the verdict and the semantic digest with and without the class's rows, over 256 seeds,
/// per class; the companion test below proves the oracle does not move when the fault has nothing
/// to act on. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn the_gossip_loss_and_reorder_faults_change_what_the_cluster_scenario_observes() {
    for (class, class_op, floor) in [
        ("loss", GOSSIP_LOSS_OP, LOSS_BITE_FLOOR),
        ("reorder", GOSSIP_REORDER_OP, REORDER_BITE_FLOOR),
    ] {
        bite_of(CLUSTER_SCENARIO, 256, &|row| op_of(row) == class_op, false).assert_at_least(
            &format!("gossip-{class}"),
            1,
            floor,
        );
    }
}

/// Contract: the oracle of the test above has teeth against the vacuous case. A loss row, or a
/// reorder row, placed before any write is pending on its link acts on nothing, so adding it to a
/// planned schedule must not change what the cluster scenario observes: the semantic digest with
/// and without the row is the same. A digest that moves anyway is reporting the schedule's rows
/// (a plan echo), not what the peers saw. Fault stimulus: one extra row of the class, inserted
/// ahead of every write. Oracle: the semantic digest with and without it, over 32 seeds, per
/// class. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_gossip_fault_with_nothing_pending_does_not_change_what_the_cluster_scenario_observes() {
    let dir = scratch();
    let invariant = scenario(CLUSTER_SCENARIO);
    for (class, class_op, field) in
        [("loss", GOSSIP_LOSS_OP, "messages"), ("reorder", GOSSIP_REORDER_OP, "window")]
    {
        let mut compared = 0;
        for seed in spread(32) {
            let (path, mut table) = planned_table(dir.path(), seed, invariant);
            let peers: BTreeSet<String> = rows(&table)
                .iter()
                .filter(|row| op_of(row) == "write")
                .filter_map(|row| row["writer"].as_str().map(str::to_owned))
                .collect();
            let [from, to, ..] = peers.iter().collect::<Vec<_>>()[..] else { continue };
            let baseline = replay_table(&path, &table).invariants[0].semantic_digest;

            let first_at = at_ms_of(&rows(&table)[0]);
            let mut idle = toml::Table::new();
            idle.insert("at_ms".to_owned(), toml::Value::Integer(first_at));
            idle.insert("op".to_owned(), toml::Value::String(class_op.to_owned()));
            idle.insert("from".to_owned(), toml::Value::String(from.clone()));
            idle.insert("to".to_owned(), toml::Value::String(to.clone()));
            idle.insert(field.to_owned(), toml::Value::Integer(2));
            rows_mut(&mut table).insert(0, toml::Value::Table(idle));
            let with_idle_fault = replay_table(&path, &table).invariants[0].semantic_digest;

            compared += 1;
            assert_eq!(
                baseline, with_idle_fault,
                "seed {seed}: a gossip-{class} row with nothing pending on its link changed what \
                 the cluster observes"
            );
        }
        assert!(compared > 0, "over 32 seeds the cluster scenario must plan two writing peers");
    }
}

// ---------------------------------------------------------------------------
// Wall-clock step back (ADR-0394)
// ---------------------------------------------------------------------------

/// Contract: after a one-off wall-clock step back the scenario's liveness still holds (the jump is
/// smaller than every wall-clock duration liveness depends on). Fault stimulus: a
/// `fault-wall-clock-step-back` row. Oracle: the scenario verdict of schedules that hold one, for
/// the four scenarios that declare the class. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn liveness_holds_after_a_wall_clock_step_back() {
    let dir = scratch();
    let declaring = [
        "exit-event-observable-outcome",
        "terminal-contention-converges",
        "workload-gc-resubmit-creates-fresh",
        "svid-running-set-holds-valid-svid",
    ];
    for name in declaring {
        let mut held = 0;
        for seed in spread(32) {
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            if !rows(&table).iter().any(|row| op_of(row) == WALL_CLOCK_STEP_BACK_OP) {
                continue;
            }
            held += 1;
            let report = replay_table(&path, &table);
            assert_eq!(
                only_result(&report).status,
                InvariantStatus::Pass,
                "{name}/{seed}: liveness must hold after a wall-clock step back"
            );
            break;
        }
        assert!(held > 0, "{name} declares clock-wall-step-back; some seed must plan it");
    }
}

// ---------------------------------------------------------------------------
// Spec-covered planners (ADR-0401)
// ---------------------------------------------------------------------------

/// The pinned off-spec ops: the volume single-writer attack and the VMM create failure.
fn is_off_spec_row(row: &toml::Value) -> bool {
    matches!(op_of(row), "attack-concurrent-launch" | "fault-vmm-create-failure")
}

/// Whether a not-validated reason is one of the spec's two caps: an allocation ordinal above
/// `TRACE_NA`, or more fault-budget actions than `TRACE_FB`. The contract makes a trace over
/// either cap `Some(Err(NotValidated))` (never a rejection), and the measured maximum of
/// fault-budget actions (6) equals the cap, so an on-spec plan may legitimately be over it.
fn is_cap_reason(reason: &NotValidated) -> bool {
    reason.0.contains("ordinal bound") || reason.0.contains("fault budget")
}

/// What a passing volume scenario's replay concluded: the derived run, or why it was not
/// validated. A volume scenario that passed always carries a volume trace; a failed run carries
/// none.
fn volume_outcome(
    report: &overdrive_sim::RunReport,
    context: &str,
) -> Result<SpecRun, NotValidated> {
    only_result(report).spec_trace.as_ref().map_or_else(
        || panic!("{context}: a passing volume scenario carries a volume trace, got None"),
        |outcome| {
            if let Ok(run) = outcome {
                assert_eq!(
                    run.binding(),
                    VolumeEffect::BINDING,
                    "{context}: a passing volume scenario carries a volume trace"
                );
            }
            outcome.clone()
        },
    )
}

/// What a passing gateway scenario's replay concluded: the derived run, or why it was not
/// validated. A gateway scenario that passed always carries a gateway trace; a failed run
/// carries none.
fn gateway_outcome(
    report: &overdrive_sim::RunReport,
    context: &str,
) -> Result<SpecRun, NotValidated> {
    only_result(report).spec_trace.as_ref().map_or_else(
        || panic!("{context}: a passing gateway scenario carries a gateway trace, got None"),
        |outcome| {
            if let Ok(run) = outcome {
                assert_eq!(
                    run.binding(),
                    GatewayEffect::BINDING,
                    "{context}: a passing gateway scenario carries a gateway trace"
                );
            }
            outcome.clone()
        },
    )
}

/// The derived run of a fresh gateway plan. A fresh plan is validated (the scenario holds no
/// off-spec row, and the planner keeps within the spec's bounds), so a reason here is a planner
/// defect.
fn gateway_run(report: &overdrive_sim::RunReport, seed: u64) -> SpecRun {
    match gateway_outcome(report, &format!("seed {seed}")) {
        Ok(run) => run,
        Err(reason) => panic!("seed {seed}: a fresh gateway plan must be validated, got {reason}"),
    }
}

/// The three volume invariants are covered by the one `VolumeEffect` binding, which names the
/// volume spec's trace module and caps (`TRACE_NA` = `TRACE_FB` = 6); the scenarios of the
/// catalogue that have no spec stay uncovered.
///
/// Contract: `spec_coverage` of each volume invariant is `Covered` with the binding of
/// `node_volume.qnt`'s `vol_trace`; an invariant with no spec stays `Uncovered`. Oracle:
/// `spec_coverage`. `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_three_volume_invariants_are_covered_by_the_node_volume_trace_binding() {
    for name in &SPEC_SCENARIOS[1..] {
        match spec_coverage(scenario(name)) {
            SpecCoverage::Covered(binding) => {
                assert_binding_names_node_volume_spec(binding.file, name);
                assert_eq!(binding.trace, "vol_trace", "{name}");
                assert_eq!(binding.start, "start_trace", "{name}");
                assert_eq!(binding.projection, "vol_projects", "{name}");
            }
            SpecCoverage::Uncovered => panic!("{name}: a volume scenario is covered by its spec"),
        }
    }
    assert_eq!(
        spec_coverage(Invariant::SimObservationLwwConverges),
        SpecCoverage::Uncovered,
        "a scenario with no spec stays uncovered"
    );
}

/// Contract: `spec_coverage` of `gateway-application-generation-lifecycle-is-safe` is `Covered`
/// with the binding of `gateway_application.qnt`'s `app_trace`: the owner module, the trace
/// module, the start action and the projection the feature-delta names, and the generation bound
/// `MAXG` = 4 read from the spec; the gateway binds no allocation ordinal and no fault budget.
/// Oracle: `spec_coverage`. `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_gateway_lifecycle_invariant_is_covered_by_the_gateway_application_trace_binding() {
    let name = SPEC_SCENARIOS[0];
    match spec_coverage(scenario(name)) {
        SpecCoverage::Covered(binding) => {
            assert_binding_names_gateway_application_spec(binding.file, name);
            assert_eq!(binding.owner, "gateway_application", "{name}");
            assert_eq!(binding.trace, "app_trace", "{name}");
            assert_eq!(binding.start, "start_trace", "{name}");
            assert_eq!(binding.projection, "app_projects", "{name}");
            assert_eq!(binding.bound("MAXG"), Some(4), "{name}: the generation bound");
            assert_eq!(binding.ordinal, None, "{name}: the gateway binds no ordinal bound");
            assert_eq!(binding.budget, None, "{name}: the gateway binds no fault budget");
        }
        SpecCoverage::Uncovered => panic!("{name}: the gateway scenario is covered by its spec"),
    }
}

/// Contract: a planner of a spec-covered scenario stays within the spec's bounds and guards: a
/// fresh plan is never silently dropped from validation, and a volume run is not validated
/// exactly for schedules holding an attack row or an unmapped fault row (the gateway holds none:
/// its trace is always carried). Oracle: the spec trace of the replay against the rows of the
/// schedule, over 64 seeds per scenario. `CONTRACT_SHAPE`: pure-function (the decision is a
/// function of the rows and apply-time guards).
#[test]
fn a_spec_covered_plan_yields_a_spec_trace_exactly_when_every_row_is_on_spec() {
    let dir = scratch();
    for name in SPEC_SCENARIOS {
        let (mut on_spec, mut over_cap) = (0_usize, 0_usize);
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            let off_spec = rows(&table).iter().any(is_off_spec_row);
            let report = replay_table(&path, &table);

            if name == SPEC_SCENARIOS[0] {
                assert!(!off_spec, "{name}/{seed}: the gateway plans no off-spec row");
                let outcome = gateway_outcome(&report, &format!("{name}/{seed}"));
                assert!(
                    outcome.is_ok(),
                    "{name}/{seed}: a fresh gateway plan is validated, got {outcome:?}"
                );
            } else {
                let outcome = volume_outcome(&report, &format!("{name}/{seed}"));
                match (&outcome, off_spec) {
                    (Err(reason), true) => assert!(
                        !reason.0.is_empty() && !is_cap_reason(reason),
                        "{name}/{seed}: an off-spec row is not validated for the row, not a cap; \
                         got {reason}"
                    ),
                    (Ok(_), false) => {}
                    (Err(reason), false) if is_cap_reason(reason) => over_cap += 1,
                    (outcome, off_spec) => panic!(
                        "{name}/{seed}: off-spec={off_spec} must be Err naming the row, or an \
                         on-spec Ok / cap Err; got {outcome:?}"
                    ),
                }
            }
            if !off_spec {
                on_spec += 1;
            }
        }
        assert!(on_spec > 0, "{name}: some of 64 seeds must plan a fully on-spec schedule");
        assert!(
            over_cap * 2 < on_spec,
            "{name}: over-cap on-spec runs ({over_cap}) must be a minority of {on_spec}"
        );
    }
}

/// Contract: removing the off-spec rows from a schedule makes it validated again (the decision is
/// a pure function of the rows, not a stored flag): the run goes from `Some(Err(NotValidated))`
/// to a derived run. Oracle: the volume spec trace before and after, on the first seed of each
/// volume scenario that plans an off-spec row. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_shrunk_schedule_that_loses_its_off_spec_rows_is_validated_again() {
    let dir = scratch();
    for name in ["volume-single-writer", "volume-data-survives-restart"] {
        let mut found = false;
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            if !rows(&table).iter().any(is_off_spec_row) {
                continue;
            }
            found = true;
            let before = volume_outcome(&replay_table(&path, &table), name);
            assert!(
                before.is_err(),
                "{name}/{seed}: a schedule holding an off-spec row is not validated"
            );
            rows_mut(&mut table).retain(|row| !is_off_spec_row(row));
            let after = volume_outcome(&replay_table(&path, &table), name);
            assert!(
                after.is_ok(),
                "{name}/{seed}: without its off-spec rows the schedule is validated again, got \
                 {after:?}"
            );
            break;
        }
        assert!(found, "{name}: some of 64 seeds must plan an off-spec row (the attack stays)");
    }
}

/// A schedule of one launch, `reboots` node reboots two seconds apart, and the heal: every row is
/// on-spec, the launch finishes before the first reboot, and each reboot is one fault-budget
/// action of the spec.
fn launch_then_reboots(table: &mut toml::Table, reboots: i64) {
    let row = |at_ms: i64, op: &str| {
        let mut row = toml::Table::new();
        row.insert("at_ms".to_owned(), toml::Value::Integer(at_ms));
        row.insert("op".to_owned(), toml::Value::String(op.to_owned()));
        toml::Value::Table(row)
    };
    let schedule = rows_mut(table);
    schedule.clear();
    schedule.push(row(1_000, "launch"));
    for reboot in 0..reboots {
        schedule.push(row(10_000 + 2_000 * reboot, "fault-volume-backing-node-reboot"));
    }
    schedule.push(row(10_000 + 2_000 * reboots + 1_000, "heal"));
}

/// Contract: a volume run that draws on the spec's fault budget more often than its cap
/// (`TRACE_FB` = 6) is not a failure of the scenario and not a rejection: the scenario passes
/// and the run is `Some(Err(NotValidated))` with a reason naming the budget; a run with exactly
/// six fault-budget actions is derived and records its six node reboots. Fault stimulus: the
/// schedule's reboot rows, edited into the written file. Oracle: the scenario's status and
/// volume spec trace for six and for seven reboots. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_volume_run_over_the_specs_fault_budget_is_not_validated_with_its_reason_never_a_rejection() {
    let dir = scratch();
    for (reboots, within) in [(6_i64, true), (7, false)] {
        let (path, mut table) =
            planned_table(dir.path(), 1, scenario("volume-data-survives-restart"));
        launch_then_reboots(&mut table, reboots);

        let report = replay_table(&path, &table);

        assert_eq!(
            only_result(&report).status,
            InvariantStatus::Pass,
            "{reboots} reboots: the scenario itself passes whatever the cap"
        );
        match (volume_outcome(&report, "reboots"), within) {
            (Ok(run), true) => {
                let steps = run.recorded::<VolumeEffect>().expect("the run records volume steps");
                let rebooted = steps
                    .iter()
                    .flat_map(|step| &step.effects)
                    .filter(|effect| matches!(effect, VolumeEffect::NodeRebooted))
                    .count();
                assert_eq!(rebooted, 6, "six node reboots are recorded as observed");
            }
            (Err(reason), false) => assert!(
                reason.0.contains("fault budget"),
                "the reason names the fault budget; got {reason}"
            ),
            (outcome, _) => panic!("{reboots} reboots: unexpected volume outcome {outcome:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Planner bounds of the spec-covered scenarios (obligation 13d, ADR-0401)
// ---------------------------------------------------------------------------

/// `gateway_application.qnt`: `MAXR`, `MAXG`, `MAXC` of the conformance main.
const MAX_ROUTE_DECLARES: usize = 3;
const MAX_APPLICATION_GENERATIONS: usize = 4;
const MAX_RETAINED_CONNECTIONS: i64 = 2;

/// Cases the volume guard property has seen, and how many of them were on-spec runs over a cap.
static GUARD_CASES: AtomicUsize = AtomicUsize::new(0);
static GUARD_OVER_CAP: AtomicUsize = AtomicUsize::new(0);

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Contract: the gateway planner stays within the spec instance the trace is validated
    /// against: at most 3 Route declares, at most 4 application generations ever reported, and at
    /// most 2 retained connections open at once; and a fresh plan is validated (the scenario holds
    /// no off-spec row), so its `spec_trace` is never dropped, and its derivation stages at most
    /// `MAXG` times. Oracle: the derived run of the replay (owner effects and
    /// `application_status()` reads as recorded, and the derived `stage` actions), for any seed.
    /// CONTRACT_SHAPE: pure-function (the plan is a function of the seed).
    #[test]
    fn the_gateway_planner_stays_within_the_specs_route_generation_and_connection_bounds(
        seed in any::<u64>(),
    ) {
        let report = plan_and_replay(seed, scenario(SPEC_SCENARIOS[0]));

        let run = match gateway_outcome(&report, &format!("seed {seed}")) {
            Ok(run) => run,
            Err(reason) => {
                return Err(TestCaseError::fail(format!(
                    "seed {seed}: a fresh gateway plan must yield a derived run, got {reason}"
                )));
            }
        };
        let steps = run.recorded::<GatewayEffect>().expect("the run records gateway steps");
        let declares = steps
            .iter()
            .flat_map(|step| &step.effects)
            .filter(|effect| matches!(effect, GatewayEffect::RouteDeclared))
            .count();
        prop_assert!(declares <= MAX_ROUTE_DECLARES, "seed {seed}: {declares} Route declares");

        let generations: BTreeSet<u64> = steps
            .iter()
            .flat_map(|step| step.state.current.iter().chain(step.state.draining.iter()))
            .copied()
            .collect();
        prop_assert!(
            generations.len() <= MAX_APPLICATION_GENERATIONS,
            "seed {seed}: generations {generations:?}"
        );

        let stages = run
            .steps()
            .iter()
            .flat_map(|step| &step.actions)
            .filter(|call| call.name == "stage")
            .count();
        let bound = run.binding().bound("MAXG").expect("the gateway binding reads MAXG");
        prop_assert!(
            u64::try_from(stages).is_ok_and(|stages| stages <= bound),
            "seed {seed}: {stages} stages beyond the spec's generation bound {bound}"
        );

        let mut open = 0_i64;
        for effect in steps.iter().flat_map(|step| &step.effects) {
            match effect {
                GatewayEffect::ConnectionOpened => open += 1,
                GatewayEffect::ConnectionClosed { .. } => open -= 1,
                _ => {}
            }
            prop_assert!(
                (0..=MAX_RETAINED_CONNECTIONS).contains(&open),
                "seed {seed}: {open} retained connections open"
            );
        }
    }

    /// Contract: the volume planners respect the spec's guards: a run is not validated
    /// (`Some(Err(NotValidated))`) only when the plan holds an attack or an unmapped fault row, or
    /// is an on-spec trace over a cap (allocation ordinal / fault-budget actions); otherwise launches begin in mint order (allocation ordinals 1, 2, 3, ...: the `WlStart`
    /// ordering guard) and a reclaimed orphan is one whose VMM was accepted, survived a
    /// control-plane restart and was not killed or lost to a node reboot (the `Reclaim` guard).
    /// Whether each `WlStart` found the earlier allocations terminal is the apply-time guard
    /// re-check: a violated one makes the run not validated, which the first arm rejects for an
    /// on-spec plan unless the reason is a cap. Oracle: the rows and the recorded `SpecRun` effects of the replay, for any
    /// seed, over the three volume scenarios.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn the_volume_planners_respect_the_specs_launch_and_reclaim_guards(
        seed in any::<u64>(),
        index in 1..SPEC_SCENARIOS.len(),
    ) {
        let name = SPEC_SCENARIOS[index];
        let dir = scratch();
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let off_spec = rows(&table).iter().any(is_off_spec_row);
        let report = replay_table(&path, &table);

        let total = GUARD_CASES.fetch_add(1, Ordering::Relaxed) + 1;
        let run = match volume_outcome(&report, &format!("{name}/{seed}")) {
            Err(reason) => {
                prop_assert!(
                    off_spec || is_cap_reason(&reason),
                    "{name}/{seed}: a fresh on-spec plan was not validated for a cap: {reason}"
                );
                if !off_spec {
                    // An `Err` carries no run, so an over-cap trace is not walked; a minority
                    // check keeps a regression that makes every trace `Err` from passing vacuously.
                    let over = GUARD_OVER_CAP.fetch_add(1, Ordering::Relaxed) + 1;
                    if total >= 32 {
                        prop_assert!(
                            over * 2 < total,
                            "over-cap on-spec runs ({over}) must be a minority of {total} cases"
                        );
                    }
                }
                return Ok(());
            }
            Ok(run) => run,
        };
        let steps = run.recorded::<VolumeEffect>().expect("the run records volume steps");

        let mut launches = 0_u32;
        let mut alive: BTreeSet<u32> = BTreeSet::new();
        let mut orphans: BTreeSet<u32> = BTreeSet::new();
        for effect in steps.iter().flat_map(|step| &step.effects) {
            match effect {
                VolumeEffect::LaunchBegun { alloc } => {
                    launches += 1;
                    prop_assert_eq!(*alloc, launches, "{}/{}: launches begin in mint order", name, seed);
                }
                VolumeEffect::VmmCreateAccepted { alloc } => {
                    alive.insert(*alloc);
                }
                VolumeEffect::VmmKilled { alloc } => {
                    alive.remove(alloc);
                    orphans.remove(alloc);
                }
                VolumeEffect::ControlPlaneRestarted => orphans.extend(alive.iter().copied()),
                VolumeEffect::NodeRebooted => {
                    alive.clear();
                    orphans.clear();
                }
                VolumeEffect::OrphanReclaimed { alloc } => {
                    prop_assert!(
                        orphans.remove(alloc),
                        "{name}/{seed}: allocation {alloc} reclaimed without a surviving VMM"
                    );
                    alive.remove(alloc);
                }
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// What the recorded steps are made of (ADR-0401: observed effects, pinned accessor reads)
// ---------------------------------------------------------------------------

/// The volume steps a fresh plan recorded (`SpecRun::recorded`), or `None` for a plan an
/// off-spec row disqualifies or an on-spec trace over a cap (`Err` carries no run). An on-spec
/// plan not validated for any other reason is a planner defect.
fn volume_steps_of(dir: &Path, seed: u64, name: &str) -> Option<Vec<SpecStep<VolumeEffect>>> {
    let (path, table) = planned_table(dir, seed, scenario(name));
    let off_spec = rows(&table).iter().any(is_off_spec_row);
    match volume_outcome(&replay_table(&path, &table), &format!("{name}/{seed}")) {
        Err(reason) => {
            assert!(
                off_spec || is_cap_reason(&reason),
                "{name}/{seed}: a fresh on-spec plan was not validated for a cap: {reason}"
            );
            None
        }
        Ok(run) => {
            assert!(!off_spec, "{name}/{seed}: an off-spec plan must not be validated");
            Some(
                run.recorded::<VolumeEffect>().expect("a volume run records volume steps").to_vec(),
            )
        }
    }
}

/// Contract: the gateway's status read lists the draining generations ascending
/// (`ApplicationStatusRead`), at every step of every fresh plan. Oracle: the status read of each
/// recorded step, for any seed. `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
fn the_gateway_status_read_lists_draining_generations_ascending_at_every_step() {
    let dir = scratch();
    let mut draining_seen = 0_usize;
    for index in 0..64_u64 {
        let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
        let (path, table) = planned_table(dir.path(), seed, scenario(SPEC_SCENARIOS[0]));
        let report = replay_table(&path, &table);
        let run = gateway_run(&report, seed);
        let steps = run.recorded::<GatewayEffect>().expect("the run records gateway steps");
        for (position, step) in steps.iter().enumerate() {
            assert!(
                step.state.draining.windows(2).all(|pair| pair[0] < pair[1]),
                "seed {seed} step {position}: draining {:?} is not ascending",
                step.state.draining
            );
            draining_seen += step.state.draining.len();
        }
    }
    assert!(draining_seen > 0, "some of 64 seeds must read a draining generation");
}

/// Contract: an effect is an observation at the owner or its driven ports, never the schedule
/// row's intent. A launch aborted by a control-plane restart or a node reboot never returns from
/// `start`; a launch returns once; every effect of an allocation follows the observation of its
/// own launch, and a VMM's ready or kill follows its accepted create. Fault stimulus: the
/// planned restarts and reboots. Oracle: the effect order of the recorded steps, over 64 seeds
/// per volume scenario. `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_volume_effects_follow_what_each_launch_actually_did() {
    let dir = scratch();
    let mut restarts_seen = 0_usize;
    for name in &SPEC_SCENARIOS[1..] {
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
            let Some(steps) = volume_steps_of(dir.path(), seed, name) else { continue };
            let mut begun: BTreeSet<u32> = BTreeSet::new();
            let mut running: BTreeSet<u32> = BTreeSet::new();
            let mut accepted: BTreeSet<u32> = BTreeSet::new();
            for effect in steps.iter().flat_map(|step| &step.effects) {
                match effect {
                    VolumeEffect::LaunchBegun { alloc } => {
                        begun.insert(*alloc);
                        running.insert(*alloc);
                    }
                    VolumeEffect::ControlPlaneRestarted | VolumeEffect::NodeRebooted => {
                        restarts_seen += 1;
                        running.clear();
                    }
                    VolumeEffect::StartReturned { alloc, .. } => assert!(
                        running.remove(alloc),
                        "{name}/{seed}: start returned for allocation {alloc}, whose launch was \
                         aborted by a restart, never began, or had already returned"
                    ),
                    VolumeEffect::VmmCreateAccepted { alloc } => {
                        assert!(begun.contains(alloc), "{name}/{seed}: create before launch");
                        accepted.insert(*alloc);
                    }
                    VolumeEffect::GuestReady { alloc } | VolumeEffect::VmmKilled { alloc } => {
                        assert!(
                            accepted.contains(alloc),
                            "{name}/{seed}: allocation {alloc} ready or killed with no accepted create"
                        );
                    }
                    VolumeEffect::EnsureCreated { alloc }
                    | VolumeEffect::EnsureActivated { alloc }
                    | VolumeEffect::ClaimObserved { alloc, .. }
                    | VolumeEffect::VmmCreateRefused { alloc } => {
                        assert!(begun.contains(alloc), "{name}/{seed}: effect before launch");
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(restarts_seen > 0, "some on-spec plan must restart the control plane or the node");
}

/// Contract: the claim a step ends with is read through `VolumeBacking::claim_state`, not derived
/// from the launch's bookkeeping, so it agrees with the facts the launch itself observed at the
/// recording double: after a launch saw the claim held (or `start` returned `HeldVolume`) it is
/// `Held` unless a drain or a node reboot follows in the step; after a launch saw it `Free` it is
/// `Free` unless a VMM create or a node reboot follows; after a spawn it is `Held`; after a drain
/// it is `Free`. Oracle: the step's last claim-fixing effect against the step's claim read, over
/// 64 seeds per volume scenario, with both a held and a free expectation exercised.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_step_claim_read_agrees_with_what_the_launch_observed_of_the_claim() {
    let dir = scratch();
    let (mut held_checked, mut free_checked) = (0_usize, 0_usize);
    for name in &SPEC_SCENARIOS[1..] {
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
            let Some(steps) = volume_steps_of(dir.path(), seed, name) else { continue };
            for (position, step) in steps.iter().enumerate() {
                let mut expected: Option<ClaimRead> = None;
                for effect in &step.effects {
                    expected = match effect {
                        VolumeEffect::ClaimObserved {
                            claim: LaunchClaim::HeldLive | LaunchClaim::HeldDead,
                            ..
                        }
                        | VolumeEffect::StartReturned {
                            outcome: StartOutcome::HeldVolume, ..
                        }
                        | VolumeEffect::VmmCreateAccepted { .. } => Some(ClaimRead::Held),
                        VolumeEffect::ClaimObserved { claim: LaunchClaim::Free, .. }
                        | VolumeEffect::ClaimDrained => Some(ClaimRead::Free),
                        VolumeEffect::NodeRebooted => None,
                        _ => expected,
                    };
                }
                match expected {
                    Some(ClaimRead::Held) => held_checked += 1,
                    Some(ClaimRead::Free) => free_checked += 1,
                    _ => {}
                }
                if let Some(expected) = expected {
                    assert_eq!(
                        step.state, expected,
                        "{name}/{seed} step {position}: the claim read disagrees with the launch's \
                         own observation"
                    );
                }
            }
        }
    }
    assert!(held_checked > 0 && free_checked > 0, "both a held and a free claim must be observed");
}

// ---------------------------------------------------------------------------
// The gateway trace is the owner's published status rows (ruling Q6)
// ---------------------------------------------------------------------------

/// The gateway steps of a replayed plan, as the world recorded them (`SpecRun::recorded`).
fn gateway_steps(report: &overdrive_sim::RunReport, seed: u64) -> Vec<SpecStep<GatewayEffect>> {
    gateway_run(report, seed)
        .recorded::<GatewayEffect>()
        .expect("a gateway run records gateway steps")
        .to_vec()
}

/// The status rows the owner published in a trace, in observation order.
fn published_rows(steps: &[SpecStep<GatewayEffect>]) -> Vec<&ApplicationStatusRead> {
    steps
        .iter()
        .flat_map(|step| &step.effects)
        .filter_map(|effect| match effect {
            GatewayEffect::StatusPublished(row) => Some(row),
            _ => None,
        })
        .collect()
}

/// Contract: the only evidence of a connect probe in a gateway trace is an accepted status row
/// the owner published. The effect vocabulary holds no probe result (the exhaustive match below
/// stops compiling if one is added back), the first appearance of every generation id is as
/// `staged`, and at the end of every step the status the accessor reads equals the last row the
/// owner had published by then. Fault stimulus: the plans' own holds, probe failures and
/// withdrawals. Oracle: the effects and end-of-step status reads of the recorded steps, over 64
/// seeds. `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
fn the_gateway_trace_holds_the_owners_published_rows_and_no_probe_result_of_the_worlds_own() {
    let mut published_total = 0_usize;
    for seed in spread(64) {
        let report = plan_and_replay(seed, scenario(SPEC_SCENARIOS[0]));
        let steps = gateway_steps(&report, seed);

        let mut shown: BTreeSet<u64> = BTreeSet::new();
        let mut last: Option<&ApplicationStatusRead> = None;
        for (position, step) in steps.iter().enumerate() {
            for effect in &step.effects {
                match effect {
                    GatewayEffect::StatusPublished(row) => {
                        published_total += 1;
                        assert!(
                            row.draining.windows(2).all(|pair| pair[0] < pair[1]),
                            "seed {seed} step {position}: draining {:?} is not ascending",
                            row.draining
                        );
                        for id in row.current.iter().chain(&row.draining) {
                            assert!(
                                shown.contains(id),
                                "seed {seed} step {position}: generation {id} first appears as \
                                 current or draining, never as staged"
                            );
                        }
                        shown.extend(row.staged);
                        last = Some(row);
                    }
                    // Exhaustive on purpose: no probe result is an effect the world can record.
                    GatewayEffect::RouteDeclared
                    | GatewayEffect::RouteWithdrawn
                    | GatewayEffect::ConnectionOpened
                    | GatewayEffect::ConnectionClosed { .. }
                    | GatewayEffect::GatewayShutdownBegan
                    | GatewayEffect::GatewayRestarted => {}
                }
            }
            if let Some(last) = last {
                assert_eq!(
                    &step.state, last,
                    "seed {seed} step {position}: the status read at the end of the step is not the \
                     last row the owner published"
                );
            }
        }
    }
    assert!(published_total > 0, "the gateway trace recorded no StatusPublished row in 64 seeds");
}

/// What became of one staged generation, read from the owner's published rows alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Promoted,
    Failed,
    Withdrawn,
    Superseded,
    /// Still staged in the last row of the trace.
    Pending,
}

/// The fate of every staged generation, in stage order. A generation staged in two separate
/// episodes is a recording defect and panics.
fn staged_fates(steps: &[SpecStep<GatewayEffect>], seed: u64) -> Vec<(u64, Fate)> {
    let mut fates: Vec<(u64, Fate)> = Vec::new();
    let mut previous: Option<&ApplicationStatusRead> = None;
    let mut withdrawn_before_row = false;
    for effect in steps.iter().flat_map(|step| &step.effects) {
        match effect {
            GatewayEffect::RouteWithdrawn => withdrawn_before_row = true,
            GatewayEffect::StatusPublished(row) => {
                if let Some(ended) = previous.and_then(|prior| prior.staged)
                    && row.staged != Some(ended)
                {
                    let fate = if row.current == Some(ended) {
                        Fate::Promoted
                    } else if row.staged.is_some() {
                        Fate::Superseded
                    } else if withdrawn_before_row {
                        Fate::Withdrawn
                    } else {
                        Fate::Failed
                    };
                    let slot = fates.iter_mut().find(|(id, _)| *id == ended).expect("staged");
                    slot.1 = fate;
                }
                if let Some(staged) = row.staged
                    && previous.and_then(|prior| prior.staged) != Some(staged)
                {
                    assert!(
                        fates.iter().all(|(id, _)| *id != staged),
                        "seed {seed}: generation {staged} was staged twice"
                    );
                    fates.push((staged, Fate::Pending));
                }
                previous = Some(row);
                withdrawn_before_row = false;
            }
            _ => {}
        }
    }
    fates
}

/// The two plan shapes the test below covers, each free of an owner restart.
/// Seeds planned at most, and plans of each shape replayed at most, by the fate test.
const SEEDS_SCANNED: u64 = 8192;
const PLANS_PER_SHAPE: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A connect probe failure is armed and no Route is withdrawn.
    ProbeFailure,
    /// A Route is applied while a hold is open and withdrawn before the hold is released, and no
    /// probe failure is armed.
    WithdrawUnderHold,
}

/// The covered shape of a gateway plan's rows (a schedule's file order is its time order), if any.
fn shape_of(table: &toml::Table) -> Option<Shape> {
    let (mut restarts, mut probe_failure, mut withdraws, mut withdrawn_under_hold) =
        (false, false, false, false);
    let (mut held, mut applied_under_hold) = (false, false);
    for row in rows(table) {
        match op_of(row) {
            "restart-owner" => restarts = true,
            "fault-gateway-connect-failure" => {
                probe_failure |=
                    row.get("operation").and_then(toml::Value::as_str) == Some("Probe");
            }
            "fault-gateway-connect-hold" => held = true,
            "fault-gateway-connect-release" | "heal" => (held, applied_under_hold) = (false, false),
            "apply-route" => applied_under_hold |= held,
            "withdraw-route" => {
                withdraws = true;
                withdrawn_under_hold |= held && applied_under_hold;
            }
            _ => {}
        }
    }
    match (restarts, probe_failure, withdraws, withdrawn_under_hold) {
        (false, true, false, _) => Some(Shape::ProbeFailure),
        (false, false, true, true) => Some(Shape::WithdrawUnderHold),
        _ => None,
    }
}

/// Contract: a hold plus a probe failure and a hold plus a Route withdraw (the two shapes a
/// probe-completion effect recorded wrongly) each leave a published-row stream in which every
/// staged generation has exactly one fate: staged once, then promoted, failed, withdrawn or
/// superseded, or still staged at the end of the trace. A withdrawn Route is never recorded as a
/// failed probe, and a failed probe never as a withdrawal. Fault stimulus: connect hold with an
/// armed probe failure; connect hold with a Route withdrawn while the staged generation is held.
/// Oracle: the fates the recorded rows give, over plans free of an owner restart.
///
/// Sampling: planning a schedule is cheap and replaying it is not, so the test plans seeds in
/// `spread` order until it holds `PLANS_PER_SHAPE` plans of each shape (or `SEEDS_SCANNED` seeds
/// are planned) and replays only those. A withdraw under a hold is the rare shape: the planner
/// draws it for about 0.5% of seeds (measured: 3 of the first 512 seeds, and 12 of the first 2289,
/// against 53 probe-failure plans in the first 512). The cap of 12 is reached after 2289 seeds, and
/// the 8192-seed limit holds about 40 withdraw plans against a floor of 4. The measured counts are
/// in the failure message.
/// `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
fn a_hold_with_a_probe_failure_and_a_hold_with_a_withdraw_leave_one_fate_per_staged_generation() {
    let dir = scratch();
    let (mut failed_seen, mut withdrawn_seen) = (0_usize, 0_usize);
    let (mut failure_plans, mut withdraw_plans) = (0_usize, 0_usize);
    let mut scanned = 0_u64;
    for seed in spread(SEEDS_SCANNED) {
        if failure_plans >= PLANS_PER_SHAPE && withdraw_plans >= PLANS_PER_SHAPE {
            break;
        }
        scanned += 1;
        let (path, table) = planned_table(dir.path(), seed, scenario(SPEC_SCENARIOS[0]));
        let Some(shape) = shape_of(&table) else { continue };
        let with_failure = shape == Shape::ProbeFailure;
        let with_withdraw = shape == Shape::WithdrawUnderHold;
        if (with_failure && failure_plans >= PLANS_PER_SHAPE)
            || (with_withdraw && withdraw_plans >= PLANS_PER_SHAPE)
        {
            continue;
        }
        let steps = gateway_steps(&replay_table(&path, &table), seed);
        assert!(
            !published_rows(&steps).is_empty(),
            "seed {seed}: the gateway trace recorded no StatusPublished row"
        );
        let fates = staged_fates(&steps, seed);
        let last_staged = published_rows(&steps).last().and_then(|row| row.staged);
        for (id, fate) in &fates {
            assert!(
                *fate != Fate::Pending || last_staged == Some(*id),
                "seed {seed}: generation {id} is neither classified nor the one still staged"
            );
            if with_failure {
                assert!(
                    *fate != Fate::Withdrawn,
                    "seed {seed}: no Route was withdrawn, yet {id} is"
                );
            }
            if with_withdraw {
                assert!(*fate != Fate::Failed, "seed {seed}: no probe failed, yet {id} is failed");
            }
        }
        if with_failure {
            failure_plans += 1;
            failed_seen += fates.iter().filter(|(_, fate)| *fate == Fate::Failed).count();
        }
        if with_withdraw {
            withdraw_plans += 1;
            withdrawn_seen += fates.iter().filter(|(_, fate)| *fate == Fate::Withdrawn).count();
        }
    }
    assert!(
        failure_plans >= 4 && withdraw_plans >= 4,
        "too few plans of each shape in {scanned} seeds: {failure_plans} probe-failure, \
         {withdraw_plans} withdraw-under-hold"
    );
    assert!(failed_seen > 0, "no held probe failure ended as a failed generation");
    assert!(withdrawn_seen > 0, "no Route withdrawn under a hold ended as a withdrawn generation");
}

/// Plans of each kind the restart test replays at most: planning is cheap and replaying is not.
const RESTART_PLANS: usize = 4;

/// Contract: a gateway plan holding a restart-owner row yields `Some(Ok(run))` (a fresh plan is
/// validated, the restart window included), and the world records, for each restart-owner row,
/// `GatewayShutdownBegan` and then `GatewayRestarted`, in that order and in pairs; the final
/// shutdown records neither, so a plan with no restart-owner row records neither. The derived run
/// performs `restart_owner` once per restart-owner row. Fault stimulus: the plans' own
/// restart-owner rows, driven through the scenario world. Oracle: the recorded effects and the
/// derived actions of the replay, over the first `RESTART_PLANS` plans of each kind found.
/// `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
fn a_gateway_plan_with_an_owner_restart_records_the_shutdown_beginning_then_the_restart() {
    let dir = scratch();
    let (mut restart_plans, mut plain_plans) = (0_usize, 0_usize);
    for seed in spread(SEEDS_SCANNED) {
        if restart_plans >= RESTART_PLANS && plain_plans >= 1 {
            break;
        }
        let (path, table) = planned_table(dir.path(), seed, scenario(SPEC_SCENARIOS[0]));
        let restart_rows = rows(&table).iter().filter(|row| op_of(row) == "restart-owner").count();
        if (restart_rows > 0 && restart_plans >= RESTART_PLANS)
            || (restart_rows == 0 && plain_plans >= 1)
        {
            continue;
        }
        let run = gateway_run(&replay_table(&path, &table), seed);
        let steps = run.recorded::<GatewayEffect>().expect("the run records gateway steps");
        let markers: Vec<&GatewayEffect> = steps
            .iter()
            .flat_map(|step| &step.effects)
            .filter(|effect| {
                matches!(
                    effect,
                    GatewayEffect::GatewayShutdownBegan | GatewayEffect::GatewayRestarted
                )
            })
            .collect();
        assert_eq!(
            markers.len(),
            2 * restart_rows,
            "seed {seed}: {restart_rows} restart-owner rows record a beginning and a restart \
             each and the final shutdown records neither; got {markers:?}"
        );
        for pair in markers.chunks(2) {
            assert_eq!(
                pair,
                [&GatewayEffect::GatewayShutdownBegan, &GatewayEffect::GatewayRestarted],
                "seed {seed}: the shutdown beginning precedes its restart"
            );
        }
        let restarts_derived = run
            .steps()
            .iter()
            .flat_map(|step| &step.actions)
            .filter(|call| call.name == "restart_owner")
            .count();
        assert_eq!(restarts_derived, restart_rows, "seed {seed}: one restart_owner per restart");
        if restart_rows > 0 {
            restart_plans += 1;
        } else {
            plain_plans += 1;
        }
    }
    assert!(
        restart_plans >= RESTART_PLANS && plain_plans >= 1,
        "too few plans in {SEEDS_SCANNED} seeds: {restart_plans} with a restart-owner row, \
         {plain_plans} without"
    );
}

/// Asserts the binding's spec file is `gateway_application` under the public-ingress-gateway spec
/// directory and exists in the repository: the path is walked as components so no spec-path
/// literal appears.
fn assert_binding_names_gateway_application_spec(file: &str, context: &str) {
    let path = std::path::Path::new(file);
    assert_eq!(
        path.file_stem(),
        Some(std::ffi::OsStr::new("gateway_application")),
        "{context}: the binding names the gateway_application spec"
    );
    assert_eq!(
        path.extension(),
        Some(std::ffi::OsStr::new("qnt")),
        "{context}: the binding names a Quint module"
    );
    let directory = path
        .parent()
        .and_then(std::path::Path::file_name)
        .unwrap_or_else(|| panic!("{context}: the binding has a parent directory"));
    assert_eq!(directory, "public-ingress-gateway", "{context}: the spec directory");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .ancestors()
        .find(|dir| dir.join("specs").join("quint").is_dir())
        .unwrap_or_else(|| panic!("{context}: no ancestor of the crate holds the spec tree"));
    assert!(root.join(path).is_file(), "{context}: {file} resolves under {}", root.display());
}

/// Asserts the binding's spec file is `node_volume` under the node-local-volume spec directory
/// and exists in the repository: the path is walked as components so no spec-path literal appears.
fn assert_binding_names_node_volume_spec(file: &str, context: &str) {
    let path = std::path::Path::new(file);
    assert_eq!(
        path.file_stem(),
        Some(std::ffi::OsStr::new("node_volume")),
        "{context}: the binding names the node_volume spec"
    );
    assert_eq!(
        path.extension(),
        Some(std::ffi::OsStr::new("qnt")),
        "{context}: the binding names a Quint module"
    );
    let directory = path
        .parent()
        .and_then(std::path::Path::file_name)
        .unwrap_or_else(|| panic!("{context}: the binding has a parent directory"));
    assert_eq!(directory, "node-local-volume", "{context}: the spec directory");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .ancestors()
        .find(|dir| dir.join("specs").join("quint").is_dir())
        .unwrap_or_else(|| panic!("{context}: no ancestor of the crate holds the spec tree"));
    assert!(root.join(path).is_file(), "{context}: {file} resolves under {}", root.display());
}
