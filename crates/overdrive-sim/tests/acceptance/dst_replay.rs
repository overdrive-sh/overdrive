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

use overdrive_sim::{Harness, InvariantStatus, RootSeed, ScheduleFile};
use overdrive_testing::placement;

use super::dst_support::{
    CLUSTER_SCENARIO, SPEC_SCENARIOS, only_result, op_of, planned_table, replay_table, rows,
    rows_mut, scenario, scratch, timeline_scenarios,
};

placement!(host_pure);

/// Fixed, well-spread seeds.
fn seeds() -> impl Iterator<Item = u64> {
    (0..32_u64).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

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
/// plans. Oracle: the verdict and both digests of the two replays. CONTRACT_SHAPE: pure-function
/// (the run is a function of the schedule).
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
fn every_scenario_replays_green_and_deterministically_with_a_seed_shaped_trace() {
    let dir = scratch();
    for name in timeline_scenarios() {
        for seed in seeds().take(8) {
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

fn is_partition_row(row: &toml::Value) -> bool {
    op_of(row) == GOSSIP_PARTITION_OP
}

/// Contract: the heal row clears every fault, so liveness holds after it; with the heal row
/// removed from a schedule that holds a persistent partition, the liveness check fails (the check
/// has teeth). Fault stimulus: a gossip partition. Oracle: the scenario verdict with and without
/// the heal row. Seeds are scanned until one plans a partition. CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
fn removing_the_heal_row_from_a_persistent_partition_fails_the_liveness_check() {
    let dir = scratch();
    let invariant = scenario(CLUSTER_SCENARIO);
    let mut tried = 0;
    for seed in seeds().take(32) {
        let (path, mut table) = planned_table(dir.path(), seed, invariant);
        if !rows(&table).iter().any(is_partition_row) {
            continue;
        }
        tried += 1;
        let with_heal = replay_table(&path, &table);
        assert_eq!(only_result(&with_heal).status, InvariantStatus::Pass, "seed {seed}: healed");

        rows_mut(&mut table).retain(|row| op_of(row) != "heal");
        let without_heal = replay_table(&path, &table);
        assert_eq!(
            only_result(&without_heal).status,
            InvariantStatus::Fail,
            "seed {seed}: with the heal row removed a persistent partition must fail liveness"
        );
        break;
    }
    assert!(tried > 0, "over 32 seeds the cluster scenario must plan a gossip partition");
}

/// Contract: the gossip faults bite. Removing a `gossip-loss` row from a schedule changes what
/// the cluster scenario observes (its semantic digest), and so does removing a `gossip-reorder`
/// row; a planner that places loss or reorder rows with nothing pending fails this. Oracle: the
/// semantic digest with and without the fault row, over 32 seeds, per class.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
fn the_gossip_loss_and_reorder_faults_change_what_the_cluster_scenario_observes() {
    let dir = scratch();
    let invariant = scenario(CLUSTER_SCENARIO);
    for (class, class_op) in [("loss", GOSSIP_LOSS_OP), ("reorder", GOSSIP_REORDER_OP)] {
        let mut bit = false;
        let mut planned = 0;
        for seed in seeds() {
            let (path, mut table) = planned_table(dir.path(), seed, invariant);
            let is_class = |row: &toml::Value| op_of(row) == class_op;
            if !rows(&table).iter().any(is_class) {
                continue;
            }
            planned += 1;
            let with_fault = replay_table(&path, &table).invariants[0].semantic_digest;
            rows_mut(&mut table).retain(|row| !is_class(row));
            let without_fault = replay_table(&path, &table).invariants[0].semantic_digest;
            bit |= with_fault != without_fault;
            if bit {
                break;
            }
        }
        assert!(planned > 0, "over 32 seeds the cluster scenario must plan gossip-{class}");
        assert!(
            bit,
            "gossip-{class} must change the observed trace for at least one seed (the fault must \
             act on a pending delivery)"
        );
    }
}

// ---------------------------------------------------------------------------
// Wall-clock step back (ADR-0394)
// ---------------------------------------------------------------------------

/// Contract: after a one-off wall-clock step back the scenario's liveness still holds (the jump is
/// smaller than every wall-clock duration liveness depends on). Fault stimulus: a
/// `fault-wall-clock-step-back` row. Oracle: the scenario verdict of schedules that hold one, for
/// the four scenarios that declare the class (ruling 2026-12-09 dropped it from the workload-GC
/// orphan scenario and the per-step retry scenario). CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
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
        for seed in seeds() {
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

/// Contract: a planner of a spec-covered scenario stays within the spec's bounds and guards: a
/// fresh plan is never silently dropped from validation, and the on-spec decision is false
/// exactly for schedules holding an attack row or an unmapped fault row. Oracle: `spec_trace`
/// of the replay against the rows of the schedule, over 64 seeds per scenario.
/// CONTRACT_SHAPE: pure-function (the decision is a function of the rows and apply-time guards).
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
fn a_spec_covered_plan_yields_a_spec_trace_exactly_when_every_row_is_on_spec() {
    let dir = scratch();
    for name in SPEC_SCENARIOS {
        let mut on_spec = 0;
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            let off_spec = rows(&table).iter().any(is_off_spec_row);
            let report = replay_table(&path, &table);

            assert_eq!(
                only_result(&report).spec_trace.is_none(),
                off_spec,
                "{name}/{seed}: spec_trace must be None exactly when an attack or unmapped fault \
                 row is planned"
            );
            if !off_spec {
                on_spec += 1;
            }
        }
        assert!(on_spec > 0, "{name}: some of 64 seeds must plan a fully on-spec schedule");
    }
}

/// Contract: removing the off-spec rows from a schedule makes it validated again (the decision is
/// a pure function of the rows, not a stored flag). Oracle: `spec_trace` before and after, on the
/// first seed of each volume scenario that plans an off-spec row. CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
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
            assert!(only_result(&replay_table(&path, &table)).spec_trace.is_none());
            rows_mut(&mut table).retain(|row| !is_off_spec_row(row));
            assert!(
                only_result(&replay_table(&path, &table)).spec_trace.is_some(),
                "{name}/{seed}: without its off-spec rows the schedule is validated again"
            );
            break;
        }
        assert!(found, "{name}: some of 64 seeds must plan an off-spec row (the attack stays)");
    }
}
