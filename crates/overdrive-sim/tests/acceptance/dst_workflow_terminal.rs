//! DST oracle surface for workflow terminal publication (ADR-0403, ADR-0404, ADR-0407),
//! scenarios #33 `workflow-budget-exhaustion-mints-terminal` and #35
//! `workflow-per-step-retry-policy-governs-redrive`.
//!
//! The planner and replay tests below go through `Harness::plan` and `Harness::replay` and pin
//! that the schedules a seed draws reach the failed-append then restart path and carry the
//! landing draw. The terminal-publication contract itself (P1 to P8) is covered by the
//! control-plane acceptance tests and the `workflow-terminal` conformance driver; DELIVER lifts
//! its checks into the two scenario evaluators. A test that still carries a pending marker is RED until the
//! roadmap step that completes its behaviour lands. Evidence tier: Tier 1, default lane. `CONTRACT_SHAPE`: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use overdrive_control_plane::journal::{JournalCommand, JournalStore, LoadedEntry, WorkflowId};
use overdrive_core::id::ContentHash;
use overdrive_sim::InvariantStatus;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_testing::placement;

use super::dst_support::{
    only_result, op_of, plan_and_replay, planned_table, replay_table, rows, scenario, scratch,
};

placement!(host_pure);

/// The pinned op names (feature-delta § "DST oracle").
const RESTART_ENGINE_OP: &str = "restart-engine";
const JOURNAL_FAULT_OP: &str = "fault-journal-fsync-failure";
const HEAL_OP: &str = "heal";

/// The two scenarios that carry the oracle.
const WORKFLOW_SCENARIOS: [&str; 2] =
    ["workflow-budget-exhaustion-mints-terminal", "workflow-per-step-retry-policy-governs-redrive"];

/// Whether the first failing append of a store built with `journal_landing_seed` lands.
async fn first_failing_append_lands(journal_landing_seed: u64) -> bool {
    let probe = SimJournalStore::with_landing(journal_landing_seed);
    let id = WorkflowId::new("wf-landing-probe").expect("id");
    let entry = LoadedEntry::Command(JournalCommand::Started {
        spec_digest: ContentHash::of(b"landing-probe"),
        input_digest: ContentHash::of(b"landing-probe"),
    });
    probe.inject_fsync_failure();
    probe.append(&id, &entry).await.expect_err("an armed append fails");
    probe.clear_fsync_failure();
    !probe.load_journal(&id).await.expect("a healthy load").is_empty()
}

// ----- planner and replay through the harness --------------------------------------------------

fn seeds(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// Contract: the schedules a seed draws for the two workflow scenarios reach the failed-append
/// then restart path: over 256 seeds some plan holds a `fault-journal-fsync-failure` row followed
/// by a `restart-engine` row, `restart-engine` carries no `fault-` prefix, and the `heal` row is
/// last. Oracle: the written schedule files. `CONTRACT_SHAPE`: pure-function. RED-scaffold.
#[test]
#[should_panic(expected = "some of 256 seeds must plan a restart-engine row after a journal fault")]
fn the_workflow_scenarios_plan_a_restart_after_a_journal_fault_in_some_seeds() {
    let dir = scratch();
    for name in WORKFLOW_SCENARIOS {
        let mut reached = false;
        for seed in seeds(256) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let ops: Vec<&str> = rows(&table).iter().map(op_of).collect();
            assert_eq!(ops.last(), Some(&HEAL_OP), "{name}/{seed}: the heal row is last");
            assert!(!RESTART_ENGINE_OP.starts_with("fault-"), "restart-engine is a workload op");
            if let Some(fault) = ops.iter().position(|op| *op == JOURNAL_FAULT_OP) {
                reached |= ops[fault..].contains(&RESTART_ENGINE_OP);
            }
        }
        assert!(
            reached,
            "{name}: some of 256 seeds must plan a restart-engine row after a journal fault"
        );
    }
}

/// Contract: the landing draw is a seeded draw of the two workflow scenarios only, and a seed
/// sweep exercises both outcomes of the first failing append. Oracle: `[draws].journal_landing_seed`
/// of 64 planned schedules per scenario, replayed through `SimJournalStore::with_landing`.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_planned_landing_seeds_of_a_sweep_exercise_both_outcomes_of_a_failing_append() {
    let dir = scratch();
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    for name in WORKFLOW_SCENARIOS {
        let mut outcomes = std::collections::BTreeSet::new();
        for seed in seeds(64) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let landing: u64 = table["draws"]["journal_landing_seed"]
                .as_str()
                .expect("journal_landing_seed is a decimal string")
                .parse()
                .expect("a decimal u64");
            outcomes.insert(runtime.block_on(first_failing_append_lands(landing)));
        }
        assert_eq!(
            outcomes.len(),
            2,
            "{name}: 64 planned seeds must draw both a landed and an unlanded first failing append"
        );
    }
}

/// Contract: a planned failed-append-then-restart schedule replays green, which is DST-1 to DST-6
/// holding inside the scenario's own evaluator. Fails after the harness lands until the engine
/// publishes only from a durable `Terminal`. Oracle: the scenario verdict.
/// `CONTRACT_SHAPE`: bounded-change. RED-scaffold.
#[test]
#[should_panic(expected = "some seed must plan the failed-append-then-restart path")]
fn a_planned_failed_append_then_restart_schedule_replays_with_a_stable_terminal() {
    let dir = scratch();
    for name in WORKFLOW_SCENARIOS {
        let mut replayed = 0;
        for seed in seeds(256) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let ops: Vec<&str> = rows(&table).iter().map(op_of).collect();
            let Some(fault) = ops.iter().position(|op| *op == JOURNAL_FAULT_OP) else { continue };
            if !ops[fault..].contains(&RESTART_ENGINE_OP) {
                continue;
            }
            replayed += 1;
            let report = plan_and_replay(seed, scenario(name));
            let result = only_result(&report);
            assert_eq!(
                result.status,
                InvariantStatus::Pass,
                "{name}/{seed}: the terminal outcome must be stable across the restart: {:?}",
                result.cause
            );
        }
        assert!(replayed > 0, "{name}: some seed must plan the failed-append-then-restart path");
    }
}

/// Contract: the landing draw is observed. For a planned failed-append-then-restart schedule,
/// replaying with a `journal_landing_seed` whose first failing append lands and with one whose
/// first failing append does not land both pass (DST-5b and DST-6 hold in each outcome) and
/// differ in what the owner is observed to do (`journal-landed instance=<id> kind=Terminal
/// yes|no` is a trace event), for some seed of 256. Fault stimulus: the plan's own journal fault
/// and restart rows; the landing seed is edited in the file's `[draws]`. Oracle: verdicts and
/// semantic digests of the two replays. `CONTRACT_SHAPE`: bounded-change (only the landing draw
/// differs). RED-scaffold.
#[test]
#[should_panic(
    expected = "the landing draw must change the observed trace for some failed-append then restart schedule"
)]
fn the_landing_draw_changes_what_a_failed_append_then_restart_schedule_observes() {
    let dir = scratch();
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let landing_seeds = {
        let mut landing = None;
        let mut unlanded = None;
        for candidate in 0_u64.. {
            if runtime.block_on(first_failing_append_lands(candidate)) {
                landing.get_or_insert(candidate);
            } else {
                unlanded.get_or_insert(candidate);
            }
            if landing.is_some() && unlanded.is_some() {
                break;
            }
        }
        [landing.expect("a landing seed"), unlanded.expect("an unlanded seed")]
    };
    for name in WORKFLOW_SCENARIOS {
        let mut differed = false;
        for seed in seeds(256) {
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            let ops: Vec<&str> = rows(&table).iter().map(op_of).collect();
            let Some(fault) = ops.iter().position(|op| *op == JOURNAL_FAULT_OP) else { continue };
            if !ops[fault..].contains(&RESTART_ENGINE_OP) {
                continue;
            }
            let mut digests = Vec::new();
            for landing_seed in landing_seeds {
                let mut edited = table.clone();
                edited
                    .get_mut("draws")
                    .and_then(toml::Value::as_table_mut)
                    .expect("[draws] is a table")
                    .insert("journal_landing_seed".into(), landing_seed.to_string().into());
                let report = replay_table(&path, &edited);
                let result = only_result(&report);
                assert_eq!(
                    result.status,
                    InvariantStatus::Pass,
                    "{name}/{seed}/landing={landing_seed}: the terminal must be stable in both \
                     landing outcomes: {:?}",
                    result.cause
                );
                digests.push(result.semantic_digest);
            }
            if digests[0] != digests[1] {
                differed = true;
                break;
            }
        }
        assert!(
            differed,
            "{name}: the landing draw must change the observed trace for some failed-append \
             then restart schedule"
        );
    }
}
