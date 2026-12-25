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

use overdrive_sim::{
    ClaimRead, GatewayEffect, Harness, InvariantStatus, LaunchClaim, RootSeed, ScheduleFile,
    SpecTrace, StartOutcome, VolumeEffect, VolumeStep,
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

/// Contract: a planner of a spec-covered scenario stays within the spec's bounds and guards: a
/// fresh plan is never silently dropped from validation, and the on-spec decision is false
/// exactly for schedules holding an attack row or an unmapped fault row. Oracle: `spec_trace`
/// of the replay against the rows of the schedule, over 64 seeds per scenario.
/// `CONTRACT_SHAPE`: pure-function (the decision is a function of the rows and apply-time guards).
#[test]
#[should_panic(
    expected = "spec_trace must be None exactly when an attack or unmapped fault row is planned"
)]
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
/// first seed of each volume scenario that plans an off-spec row. `CONTRACT_SHAPE`: pure-function.
#[test]
#[should_panic(expected = "without its off-spec rows the schedule is validated again")]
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

// ---------------------------------------------------------------------------
// Planner bounds of the spec-covered scenarios (obligation 13d, ADR-0401)
// ---------------------------------------------------------------------------

/// `gateway_application.qnt`: `MAXR`, `MAXG`, `MAXC` of the conformance main.
const MAX_ROUTE_DECLARES: usize = 3;
const MAX_APPLICATION_GENERATIONS: usize = 4;
const MAX_RETAINED_CONNECTIONS: i64 = 2;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Contract: the gateway planner stays within the spec instance the trace is validated
    /// against: at most 3 Route declares, at most 4 application generations ever reported, and at
    /// most 2 retained connections open at once; and a fresh plan is validated (the scenario holds
    /// no off-spec row), so its `spec_trace` is never dropped. Oracle: the `SpecTrace` of the
    /// replay (owner effects and `application_status()` reads), for any seed.
    /// CONTRACT_SHAPE: pure-function (the plan is a function of the seed).
    #[test]
    #[should_panic(expected = "a fresh gateway plan must yield a gateway spec trace")]
    fn the_gateway_planner_stays_within_the_specs_route_generation_and_connection_bounds(
        seed in any::<u64>(),
    ) {
        let report = plan_and_replay(seed, scenario(SPEC_SCENARIOS[0]));

        let Some(SpecTrace::GatewayApplication(steps)) = &only_result(&report).spec_trace else {
            return Err(TestCaseError::fail(format!(
                "seed {seed}: a fresh gateway plan must yield a gateway spec trace"
            )));
        };
        let declares = steps
            .iter()
            .flat_map(|step| &step.effects)
            .filter(|effect| matches!(effect, GatewayEffect::RouteDeclared))
            .count();
        prop_assert!(declares <= MAX_ROUTE_DECLARES, "seed {seed}: {declares} Route declares");

        let generations: BTreeSet<u64> = steps
            .iter()
            .flat_map(|step| step.status.current.iter().chain(step.status.draining.iter()))
            .copied()
            .collect();
        prop_assert!(
            generations.len() <= MAX_APPLICATION_GENERATIONS,
            "seed {seed}: generations {generations:?}"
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

    /// Contract: the volume planners respect the spec's guards: a plan is dropped from validation
    /// only when it holds an attack or an unmapped fault row; otherwise launches begin in mint
    /// order (allocation ordinals 1, 2, 3, ...: the `WlStart` ordering guard) and a reclaimed
    /// orphan is one whose VMM was accepted, survived a control-plane restart and was not killed
    /// or lost to a node reboot (the `Reclaim` guard). Whether each `WlStart` found the earlier
    /// allocations terminal is the apply-time guard re-check: a violated one makes `spec_trace`
    /// `None`, which the first arm rejects for an on-spec plan. Oracle: the rows and the
    /// `SpecTrace` of the replay, for any seed, over the three volume scenarios.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    #[should_panic(expected = "a fresh on-spec plan lost its spec trace")]
    fn the_volume_planners_respect_the_specs_launch_and_reclaim_guards(
        seed in any::<u64>(),
        index in 1..SPEC_SCENARIOS.len(),
    ) {
        let name = SPEC_SCENARIOS[index];
        let dir = scratch();
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let off_spec = rows(&table).iter().any(is_off_spec_row);
        let report = replay_table(&path, &table);

        let steps = match &only_result(&report).spec_trace {
            None => {
                prop_assert!(off_spec, "{name}/{seed}: a fresh on-spec plan lost its spec trace");
                return Ok(());
            }
            Some(SpecTrace::NodeVolume(steps)) => steps,
            Some(other) => {
                return Err(TestCaseError::fail(format!("{name}/{seed}: wrong trace {other:?}")));
            }
        };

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

/// The volume steps of a fresh plan, or `None` for a plan an off-spec row disqualifies. A plan
/// with no off-spec row and no spec trace is a planner defect.
fn volume_steps_of(dir: &Path, seed: u64, name: &str) -> Option<Vec<VolumeStep>> {
    let (path, table) = planned_table(dir, seed, scenario(name));
    let off_spec = rows(&table).iter().any(is_off_spec_row);
    match only_result(&replay_table(&path, &table)).spec_trace.clone() {
        None => {
            assert!(off_spec, "{name}/{seed}: a fresh on-spec plan lost its spec trace");
            None
        }
        Some(SpecTrace::NodeVolume(steps)) => Some(steps),
        Some(other) => panic!("{name}/{seed}: wrong trace {other:?}"),
    }
}

/// Contract: the gateway's status read lists the draining generations ascending
/// (`ApplicationStatusRead`), at every step of every fresh plan. Oracle: the status read of each
/// recorded step, for any seed. `CONTRACT_SHAPE`: pure-function (the plan is a function of the seed).
#[test]
#[should_panic(expected = "a fresh gateway plan must yield a gateway spec trace")]
fn the_gateway_status_read_lists_draining_generations_ascending_at_every_step() {
    let dir = scratch();
    let mut draining_seen = 0_usize;
    for index in 0..64_u64 {
        let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
        let (path, table) = planned_table(dir.path(), seed, scenario(SPEC_SCENARIOS[0]));
        let report = replay_table(&path, &table);
        let Some(SpecTrace::GatewayApplication(steps)) = &only_result(&report).spec_trace else {
            panic!("seed {seed}: a fresh gateway plan must yield a gateway spec trace");
        };
        for (position, step) in steps.iter().enumerate() {
            assert!(
                step.status.draining.windows(2).all(|pair| pair[0] < pair[1]),
                "seed {seed} step {position}: draining {:?} is not ascending",
                step.status.draining
            );
            draining_seen += step.status.draining.len();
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
#[should_panic(expected = "a fresh on-spec plan lost its spec trace")]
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
#[should_panic(expected = "a fresh on-spec plan lost its spec trace")]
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
                        step.claim, expected,
                        "{name}/{seed} step {position}: the claim read disagrees with the launch's \
                         own observation"
                    );
                }
            }
        }
    }
    assert!(held_checked > 0 && free_checked > 0, "both a held and a free claim must be observed");
}
