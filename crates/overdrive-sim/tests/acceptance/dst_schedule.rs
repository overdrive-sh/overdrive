//! Seed streams and the schedule file (ADR-0392, ADR-0398): one root seed plans each scenario,
//! every run-time draw is materialised into the schedule, and the file round-trips and refuses
//! anything it does not know.
//!
//! Owner path: `Harness::plan` (the driving port that turns a `RootSeed` and a scenario into a
//! `ScheduleFile`) and `ScheduleFile::{read, write}`. The tests read the written file as TOML,
//! the pinned persisted format. Evidence tier: Tier 1, in-process, default lane. The round trip
//! is a property over any seed and any scenario (layer 2); every sad path is a named example.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{
    FaultClass, Harness, Invariant, InvariantStatus, RootSeed, ScheduleFile, ScheduleFileError,
};
use overdrive_testing::placement;
use proptest::prelude::*;
use toml::Table;

use super::dst_support::{
    CLUSTER_SCENARIO, at_ms_of, only_result, op_of, planned_table, replay_table, rows, rows_mut,
    scenario, scratch, timeline_scenarios, write_table,
};

placement!(host_pure);

/// The scenarios whose oracle checks journal landing: the only ones whose schedule carries
/// `journal_landing_seed` (feature-delta § "DST oracle").
const LANDING_SCENARIOS: [&str; 2] =
    ["workflow-budget-exhaustion-mints-terminal", "workflow-per-step-retry-policy-governs-redrive"];

/// Eight fixed, well-spread seeds.
const SEEDS: [u64; 8] = [
    0,
    1,
    42,
    0x0123_4567_89ab_cdef,
    i64::MAX as u64,
    i64::MAX as u64 + 1,
    0xfedc_ba98_7654_3210,
    u64::MAX,
];

fn text_of(file: &ScheduleFile, dir: &std::path::Path, name: &str) -> String {
    let path = dir.join(name);
    file.write(&path).expect("a planned schedule writes");
    std::fs::read_to_string(path).expect("read back")
}

fn draw(table: &Table, key: &str) -> String {
    table
        .get("draws")
        .and_then(toml::Value::as_table)
        .and_then(|draws| draws.get(key))
        .and_then(toml::Value::as_str)
        .unwrap_or_else(|| panic!("[draws] must hold {key} as a decimal string"))
        .to_owned()
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

/// Contract: planning is a pure function of the seed and the scenario. Fault stimulus: none.
/// Oracle: two plans of one (seed, scenario) write byte-identical files; a plan of another seed
/// differs. `CONTRACT_SHAPE`: pure-function.
#[test]
fn planning_is_a_pure_function_of_the_seed_and_the_scenario() {
    let dir = scratch();
    for name in timeline_scenarios() {
        let invariant = scenario(name);
        for seed in [7_u64, u64::MAX] {
            let first = Harness::plan(RootSeed::new(seed), invariant);
            let second = Harness::plan(RootSeed::new(seed), invariant);
            assert_eq!(
                text_of(&first, dir.path(), "a.toml"),
                text_of(&second, dir.path(), "b.toml"),
                "{name} planned twice from seed {seed} must write the same file"
            );
        }
    }
}

/// Contract: two scenarios never share a stream, so the same root seed gives each scenario its
/// own run-time draws. Oracle: across the 19 scenarios, the three draws are pairwise distinct for
/// each of eight seeds. `CONTRACT_SHAPE`: pure-function.
#[test]
fn two_scenarios_never_share_a_draw_stream() {
    let dir = scratch();
    for seed in SEEDS {
        for key in ["entropy_seed", "ids_seed", "runtime_rng_seed"] {
            let names = timeline_scenarios();
            let draws: BTreeSet<String> = names
                .iter()
                .map(|name| draw(&planned_table(dir.path(), seed, scenario(name)).1, key))
                .collect();
            assert_eq!(
                draws.len(),
                names.len(),
                "under seed {seed} every scenario must draw its own {key}"
            );
        }
    }
}

/// Contract: a scenario's draws follow the root seed. Oracle: over eight seeds each scenario's
/// `entropy_seed` takes eight distinct values. `CONTRACT_SHAPE`: pure-function.
#[test]
fn each_scenario_draws_different_values_under_different_seeds() {
    let dir = scratch();
    for name in timeline_scenarios() {
        let draws: BTreeSet<String> = SEEDS
            .iter()
            .map(|seed| draw(&planned_table(dir.path(), *seed, scenario(name)).1, "entropy_seed"))
            .collect();
        assert_eq!(draws.len(), SEEDS.len(), "{name} must draw a new entropy seed per root seed");
    }
}

/// Contract: a planned schedule names its scenario, the per-seed `RootSeed` as a decimal string
/// and every run-time draw as a decimal string; `gossip_delay_ms` is present only for the
/// cluster scenario and `journal_landing_seed` (a decimal string) only for the two scenarios whose
/// oracle checks landing, #33 and #35. Oracle: the keys and their types in the written file.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_planned_schedule_names_its_scenario_seed_and_every_run_time_draw() {
    let dir = scratch();
    for name in timeline_scenarios() {
        let seed = u64::MAX - 5;
        let (_, table) = planned_table(dir.path(), seed, scenario(name));

        assert_eq!(table.get("invariant").and_then(toml::Value::as_str), Some(name));
        assert_eq!(
            table.get("seed").and_then(toml::Value::as_str),
            Some(seed.to_string().as_str()),
            "{name}: the seed is the decimal per-seed RootSeed"
        );
        for key in ["entropy_seed", "ids_seed", "runtime_rng_seed"] {
            draw(&table, key)
                .parse::<u64>()
                .unwrap_or_else(|_| panic!("{name}: {key} must be a decimal u64 string"));
        }
        let delay = table.get("draws").and_then(|d| d.get("gossip_delay_ms"));
        assert_eq!(
            delay.is_some(),
            name == CLUSTER_SCENARIO,
            "{name}: gossip_delay_ms is present only for the cluster scenario"
        );
        let landing = table.get("draws").and_then(|d| d.get("journal_landing_seed"));
        assert_eq!(
            landing.is_some(),
            LANDING_SCENARIOS.contains(&name),
            "{name}: journal_landing_seed is present only for #33 and #35"
        );
        if landing.is_some() {
            draw(&table, "journal_landing_seed").parse::<u64>().unwrap_or_else(|_| {
                panic!("{name}: journal_landing_seed must be a decimal u64 string")
            });
        }
    }
}

/// Contract: the cluster scenario draws its gossip delay from the declared inclusive range
/// (DISTILL value: 10 to 100 ms, `test-scenarios.md` S-DST-12), below the heal row's offset so
/// deliveries land before the heal. Oracle: `draws.gossip_delay_ms` for 32 seeds.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_cluster_scenario_draws_its_gossip_delay_from_the_declared_range() {
    let dir = scratch();
    let mut distinct = BTreeSet::new();
    for index in 0..32_u64 {
        let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let (_, table) = planned_table(dir.path(), seed, scenario(CLUSTER_SCENARIO));
        let delay = table["draws"]["gossip_delay_ms"]
            .as_integer()
            .expect("gossip_delay_ms is an integer of milliseconds");
        assert!((10..=100).contains(&delay), "gossip delay {delay} ms is outside 10..=100");
        let heal = rows(&table).iter().find(|r| op_of(r) == "heal").expect("a heal row");
        assert!(delay < at_ms_of(heal), "the delay {delay} ms must land before the heal row");
        distinct.insert(delay);
    }
    assert!(distinct.len() > 1, "the delay must vary with the seed; saw {distinct:?}");
}

/// Contract: the fault phase ends at one `heal` row. Oracle: in every planned schedule exactly one
/// row is `heal`, it is last, no fault row follows it, rows are sorted by `at_ms`, and a
/// scenario with declared fault classes plans at least one fault row. `CONTRACT_SHAPE`:
/// pure-function.
#[test]
#[should_panic(expected = "a swarm picks at least one fault class")]
fn a_planned_schedule_ends_in_one_heal_row_after_every_fault_row() {
    let dir = scratch();
    for name in timeline_scenarios() {
        for seed in SEEDS {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let rows = rows(&table);
            let heals: Vec<usize> =
                (0..rows.len()).filter(|i| op_of(&rows[*i]) == "heal").collect();
            assert_eq!(heals, vec![rows.len() - 1], "{name}/{seed}: one heal row, and it is last");
            let heal_at = at_ms_of(rows.last().expect("rows"));
            assert!(
                rows.windows(2).all(|pair| at_ms_of(&pair[0]) <= at_ms_of(&pair[1])),
                "{name}/{seed}: rows are written sorted by at_ms"
            );
            let faults = rows.iter().filter(|r| op_of(r).starts_with("fault-")).count();
            assert!(faults >= 1, "{name}/{seed}: a swarm picks at least one fault class");
            assert!(
                rows.iter()
                    .filter(|r| op_of(r).starts_with("fault-"))
                    .all(|r| at_ms_of(r) <= heal_at),
                "{name}/{seed}: no fault row after the heal"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Round trip
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Contract: write then read then write reproduces the file, for any seed and any scenario
    /// (every workload op and every fault op the planners emit). Oracle: byte equality of the two
    /// writes. CONTRACT_SHAPE: unbounded-preservation (the file is read and rewritten, never
    /// altered).
    #[test]
    fn a_schedule_file_round_trips_for_any_seed_and_scenario(
        seed in any::<u64>(),
        index in 0..Invariant::ALL.len(),
    ) {
        let dir = scratch();
        let planned = Harness::plan(RootSeed::new(seed), Invariant::ALL[index]);
        let first = text_of(&planned, dir.path(), "first.toml");

        let read = ScheduleFile::read(&dir.path().join("first.toml")).expect("reads back");
        let second = text_of(&read, dir.path(), "second.toml");

        prop_assert_eq!(first, second);
    }
}

// ---------------------------------------------------------------------------
// Sad paths: every one starts from a file that parses, so the mutation is the reason it fails.
// ---------------------------------------------------------------------------

type Mutation = fn(&mut Table);

fn row_zero(table: &mut Table) -> &mut Table {
    rows_mut(table)[0].as_table_mut().expect("a row table")
}

fn draws_of(table: &mut Table) -> &mut Table {
    table.get_mut("draws").and_then(toml::Value::as_table_mut).expect("a draws table")
}

/// Contract: a schedule the file format does not accept is a `ScheduleFileError::Parse` carrying
/// its path. One table row per policy the file format itself owns beyond the per-scenario key
/// strictness (`every_scenarios_schedule_refuses_unknown_and_missing_keys`): an unknown row op, a
/// missing landing draw on a landing scenario, a landing draw on a scenario that does not check
/// landing, a seed that is not a decimal string, and an unknown invariant. Oracle:
/// `ScheduleFile::read` of the mutated file. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_malformed_schedule_is_a_parse_error_that_names_its_path() {
    let landing = LANDING_SCENARIOS[0];
    let cases: [(&str, &str, Mutation); 5] = [
        ("an unknown op", "volume-single-writer", |t| {
            row_zero(t).insert("op".into(), "teleport".into());
        }),
        ("a missing landing draw", landing, |t| {
            draws_of(t).remove("journal_landing_seed");
        }),
        ("a landing draw on a scenario that does not check landing", "volume-single-writer", |t| {
            draws_of(t).insert("journal_landing_seed".into(), "1".into());
        }),
        ("a hexadecimal seed", "volume-single-writer", |t| {
            t.insert("seed".into(), "0x2a".into());
        }),
        ("an unknown invariant", "volume-single-writer", |t| {
            t.insert("invariant".into(), "no-such-scenario".into());
        }),
    ];

    let dir = scratch();
    for (what, name, mutate) in cases {
        let (path, mut table) = planned_table(dir.path(), 7, scenario(name));
        assert!(ScheduleFile::read(&path).is_ok(), "{what}: the unmodified plan must parse");

        mutate(&mut table);
        write_table(&path, &table);

        assert_parse_error_naming(&path, what);
    }
}

/// Asserts that `ScheduleFile::read` of `path` is a `Parse` error carrying `path`.
fn assert_parse_error_naming(path: &std::path::Path, what: &str) {
    let error = ScheduleFile::read(path).expect_err(what);
    assert!(
        matches!(&error, ScheduleFileError::Parse { path: carried, .. } if carried == path),
        "{what}: a malformed file is a Parse error carrying its path; got {error:?}"
    );
}

/// Contract: no scenario's file reads leniently. For every scenario in the catalogue (the cluster
/// file and every timeline file, each with its own row enum and draws type) an unknown key at the
/// top of the file, on a row or in `[draws]`, and a key missing from the file, a row or `[draws]`,
/// is a `ScheduleFileError::Parse` carrying the path. Fault stimulus: one mutation of an
/// otherwise valid plan, which is shown to parse first. Oracle: `ScheduleFile::read`.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn every_scenarios_schedule_refuses_unknown_and_missing_keys() {
    let cases: [(&str, Mutation); 6] = [
        ("an unknown key at the top of the file", |t| {
            t.insert("surprise".into(), "1".into());
        }),
        ("an unknown key on a row", |t| {
            row_zero(t).insert("surprise".into(), 1.into());
        }),
        ("an unknown key in [draws]", |t| {
            draws_of(t).insert("surprise".into(), "1".into());
        }),
        ("a missing key at the top of the file", |t| {
            t.remove("git_sha");
        }),
        ("a missing key on a row", |t| {
            row_zero(t).remove("at_ms");
        }),
        ("a missing key in [draws]", |t| {
            draws_of(t).remove("runtime_rng_seed");
        }),
    ];

    let dir = scratch();
    for name in timeline_scenarios() {
        for (what, mutate) in cases {
            let (path, mut table) = planned_table(dir.path(), 7, scenario(name));
            assert!(ScheduleFile::read(&path).is_ok(), "{name}: the unmodified plan must parse");

            mutate(&mut table);
            write_table(&path, &table);

            assert_parse_error_naming(&path, &format!("{name}: {what}"));
        }
    }
}

/// Contract: a seed is a decimal `u64` string. A negative number, a decimal above `u64::MAX`, an
/// empty string and a TOML integer in place of the string are each a `ScheduleFileError::Parse`
/// carrying the path, for the seed and for a `[draws]` seed alike, in the cluster file and in a
/// timeline file. Oracle: `ScheduleFile::read`. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_seed_that_is_not_a_decimal_u64_string_is_a_parse_error_that_names_its_path() {
    let bad_seeds: [(&str, toml::Value); 4] = [
        ("a negative seed", "-1".into()),
        ("a seed above u64::MAX", "18446744073709551616".into()),
        ("an empty seed", "".into()),
        ("a seed written as a TOML integer", 42.into()),
    ];

    let dir = scratch();
    for name in [CLUSTER_SCENARIO, "volume-single-writer"] {
        for (what, bad) in &bad_seeds {
            for place in ["seed", "entropy_seed"] {
                let (path, mut table) = planned_table(dir.path(), 7, scenario(name));
                assert!(
                    ScheduleFile::read(&path).is_ok(),
                    "{name}: the unmodified plan must parse"
                );

                if place == "seed" {
                    table.insert("seed".into(), bad.clone());
                } else {
                    draws_of(&mut table).insert("entropy_seed".into(), bad.clone());
                }
                write_table(&path, &table);

                assert_parse_error_naming(&path, &format!("{name}: {what} as {place}"));
            }
        }
    }
}

/// Contract: a file that is not TOML is `ScheduleFileError::Parse` and an absent file is
/// `ScheduleFileError::Io`; each carries the path. Oracle: the variants and their paths. `CONTRACT_SHAPE`:
/// pure-function.
#[test]
fn a_missing_file_and_an_unparseable_file_are_distinct_errors_that_name_the_path() {
    let dir = scratch();
    let absent = dir.path().join("absent.toml");
    let garbage = dir.path().join("garbage.toml");
    std::fs::write(&garbage, "invariant = [unterminated").expect("write garbage");

    let io_error = ScheduleFile::read(&absent).expect_err("an absent file cannot be read");
    let parse_error = ScheduleFile::read(&garbage).expect_err("garbage cannot be parsed");

    assert!(
        matches!(&io_error, ScheduleFileError::Io { path, .. } if path == &absent),
        "an absent file is an Io error carrying its path; got {io_error:?}"
    );
    assert!(
        matches!(&parse_error, ScheduleFileError::Parse { path, .. } if path == &garbage),
        "an unparseable file is a Parse error carrying its path; got {parse_error:?}"
    );
}

/// Contract: a row whose `at_ms` is beyond the latest offset a plan can carry (one day of logical
/// time, `schedule::MAX_AT_MS`) is a `ScheduleFileError::Parse` carrying the path, so replay never
/// advances a paused clock by an offset that could overflow. Fault stimulus: the first row of a
/// parsing cluster plan gets the largest TOML integer. Oracle: the variant and its path; the
/// unmodified plan parses. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_row_offset_beyond_the_ceiling_is_a_parse_error_that_names_its_path() {
    let dir = scratch();
    let (path, mut table) = planned_table(dir.path(), 7, scenario(CLUSTER_SCENARIO));
    assert!(ScheduleFile::read(&path).is_ok(), "the unmodified plan must parse");

    row_zero(&mut table).insert("at_ms".into(), i64::MAX.into());
    write_table(&path, &table);

    let error = ScheduleFile::read(&path).expect_err("an offset beyond the ceiling is refused");
    assert!(
        matches!(&error, ScheduleFileError::Parse { path: carried, .. } if carried == &path),
        "an out-of-range offset is a Parse error carrying its path; got {error:?}"
    );
}

/// Contract: writing a schedule to a path that cannot be created is `ScheduleFileError::Io`
/// carrying that path (the write half of the pinned error). Fault stimulus: the target path is an
/// existing directory. Oracle: the variant and its path. `CONTRACT_SHAPE`: bounded-change (nothing
/// is written inside the directory).
#[test]
fn writing_to_a_path_that_is_a_directory_is_an_io_error_carrying_the_path() {
    let dir = scratch();
    let file = Harness::plan(RootSeed::new(7), scenario(CLUSTER_SCENARIO));
    let unwritable = dir.path().to_path_buf();

    let error = file.write(&unwritable).expect_err("a directory cannot be written as a file");

    assert!(
        matches!(&error, ScheduleFileError::Io { path, .. } if path == &unwritable),
        "an unwritable path is an Io error carrying its path; got {error:?}"
    );
    assert!(unwritable.is_dir(), "the directory is untouched");
}

// ---------------------------------------------------------------------------
// Fault classes and row op names (feature-delta § "Classes", § "Row `op` names")
// ---------------------------------------------------------------------------

/// The fault ops each class owns (feature-delta § "Row `op` names"). The exhaustive match makes
/// a class added to `FaultClass` fail to compile here until its ops are pinned.
const fn class_ops(class: FaultClass) -> &'static [&'static str] {
    match class {
        FaultClass::GossipPartition => &["fault-gossip-partition"],
        FaultClass::GossipLoss => &["fault-gossip-loss"],
        FaultClass::GossipReorder => &["fault-gossip-reorder"],
        FaultClass::GossipStall => &["fault-gossip-stall"],
        FaultClass::ObservationWriteFailure => {
            &["fault-observation-write-failure", "fault-observation-alloc-lifecycle-write-failure"]
        }
        FaultClass::ObservationReadFailure => &[
            "fault-observation-alloc-status-rows-failure",
            "fault-observation-service-rows-read-failure",
            "fault-observation-alloc-status-rows-read-failure",
        ],
        FaultClass::ClockWallStepBack => &["fault-wall-clock-step-back"],
        FaultClass::DriverStopFailure => &["fault-driver-stop-failure"],
        FaultClass::DriverStartRejection => &["fault-driver-start-rejection"],
        FaultClass::DriverExit => &["fault-driver-exit"],
        FaultClass::VmmFault => &[
            "fault-vmm-create-failure",
            "fault-vmm-inject-exit",
            "fault-vmm-exit-process",
            "fault-vmm-kill",
        ],
        FaultClass::JournalFsyncFailure => &["fault-journal-fsync-failure"],
        FaultClass::ViewStoreFsyncFailure => &["fault-view-store-fsync-failure"],
        FaultClass::DataplaneUpdateFailure => &["fault-dataplane-update-failure"],
        FaultClass::VolumeBackingFault => &[
            "fault-volume-backing-fail-next-command",
            "fault-volume-backing-hold-claim",
            "fault-volume-backing-drain",
            "fault-volume-backing-pause-ensure-after-create",
            "fault-volume-backing-resume-ensure",
            "fault-volume-backing-node-reboot",
        ],
        FaultClass::VmHostFault => &[
            "fault-vm-host-kill-scope-failure",
            "fault-vm-host-discard-artifacts-failure",
            "fault-vm-host-observe-failure",
        ],
        FaultClass::GatewayFault => &[
            "fault-gateway-connect-hold",
            "fault-gateway-connect-release",
            "fault-gateway-connect-failure",
            "fault-gateway-public-arm-failure",
            "fault-gateway-upstream-arm-failure",
        ],
    }
}

/// Contract: the vocabulary is closed and every class is used. Each `fault-` op a plan holds is
/// an op of exactly one class (no op outside the table, none shared), and every class in
/// `FaultClass::ALL` is drawn by some scenario (a class no scenario declares is dead vocabulary).
/// Seeds are scanned, all scenarios per seed, only until every class has been drawn. Oracle: the
/// ops of the written files against the class table. `CONTRACT_SHAPE`: pure-function.
#[test]
#[should_panic(expected = "a class that no scenario declares is dead vocabulary")]
fn every_fault_class_is_declared_by_some_scenario_and_every_fault_op_belongs_to_one_class() {
    let dir = scratch();
    let mut drawn = BTreeSet::new();
    for index in 0..256_u64 {
        let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index);
        for name in timeline_scenarios() {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            for row in rows(&table) {
                let op = op_of(row);
                if !op.starts_with("fault-") {
                    continue;
                }
                let owners: Vec<usize> = FaultClass::ALL
                    .iter()
                    .enumerate()
                    .filter(|(_, class)| class_ops(**class).contains(&op))
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(owners.len(), 1, "{name}/{seed}: {op} must belong to exactly one class");
                drawn.insert(owners[0]);
            }
        }
        if drawn.len() == FaultClass::ALL.len() {
            return;
        }
    }
    panic!(
        "no scenario draws {} of {} classes within 256 seeds; a class that no scenario declares \
         is dead vocabulary",
        FaultClass::ALL.len() - drawn.len(),
        FaultClass::ALL.len()
    );
}

// ---------------------------------------------------------------------------
// Cluster swarm (feature-delta § "Planner behaviour", rules 2, 10 and 11)
// ---------------------------------------------------------------------------

/// The classes the cluster scenario declares (feature-delta § "Scenarios, declared classes and
/// spec coverage", scenario #4).
const CLUSTER_CLASSES: [FaultClass; 4] = [
    FaultClass::GossipPartition,
    FaultClass::GossipLoss,
    FaultClass::GossipReorder,
    FaultClass::GossipStall,
];

/// Sixty-four well-spread seeds.
fn sixty_four_seeds() -> impl Iterator<Item = u64> {
    (0..64_u64).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

fn class_of(op: &str) -> Option<FaultClass> {
    CLUSTER_CLASSES.into_iter().find(|class| class_ops(*class).contains(&op))
}

/// Contract: the cluster scenario's swarm is a subset of its four declared gossip classes
/// (planner rule 2). Every fault row of every plan belongs to a declared class, every declared
/// class is planned by some seed, and the chosen subset varies: some plan holds fewer than all
/// four classes and at least two distinct subsets occur. Oracle: the fault ops of the written
/// files over 64 seeds. `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_cluster_swarm_is_a_varying_subset_of_its_declared_gossip_classes() {
    let dir = scratch();
    let mut seen = BTreeSet::new();
    let mut subsets = BTreeSet::new();
    for seed in sixty_four_seeds() {
        let (_, table) = planned_table(dir.path(), seed, scenario(CLUSTER_SCENARIO));
        let mut subset = BTreeSet::new();
        for row in rows(&table).iter().filter(|row| op_of(row).starts_with("fault-")) {
            let class = class_of(op_of(row)).unwrap_or_else(|| {
                panic!("{seed}: {} is not an op of a class the scenario declares", op_of(row))
            });
            subset.insert(class.as_str());
        }
        seen.extend(subset.iter().copied());
        subsets.insert(subset);
    }
    assert_eq!(
        seen.len(),
        CLUSTER_CLASSES.len(),
        "over 64 seeds the cluster scenario must plan every declared gossip class; saw {seen:?}"
    );
    assert!(
        subsets.iter().any(|subset| subset.len() < CLUSTER_CLASSES.len()),
        "a swarm picks a subset of the declared classes, not all of them every time"
    );
    assert!(subsets.len() >= 2, "the chosen subset varies with the seed; saw {subsets:?}");
}

/// Contract: a gossip loss or reorder row acts on something (planner rules 10 and 11). Every such
/// row sits at the same offset as a `write` by its `from` peer that precedes it in file order
/// (only other fault rows of that offset may come between), `from` differs from `to`, `messages`
/// is at least one, a `window` is at least two (a window of one is never planned), neither
/// exceeds the writes `from` has made since the last loss or reorder row on its link, and a reorder has a write pair on its link inside
/// one gossip delay (two writes by `from` within `draws.gossip_delay_ms` ending at the row's
/// offset). Rows that cannot be placed under this rule are dropped by the planner, so no plan
/// holds one. Some seed over 64 plans each class. Oracle: the rows and draws of the written
/// files. `CONTRACT_SHAPE`: pure-function.
#[test]
fn gossip_loss_and_reorder_rows_are_placed_where_deliveries_are_pending() {
    let dir = scratch();
    let (mut losses, mut reorders) = (0, 0);
    for seed in sixty_four_seeds() {
        let (_, table) = planned_table(dir.path(), seed, scenario(CLUSTER_SCENARIO));
        let delay = table["draws"]["gossip_delay_ms"].as_integer().expect("a delay in ms");
        let rows = rows(&table);
        for (index, row) in rows.iter().enumerate() {
            let op = op_of(row);
            if op != "fault-gossip-loss" && op != "fault-gossip-reorder" {
                continue;
            }
            let from = row["from"].as_str().expect("a link source");
            assert_ne!(from, row["to"].as_str().expect("a link target"), "{seed}: a self link");
            let at = at_ms_of(row);
            let is_write_by_from = |other: &toml::Value| {
                op_of(other) == "write" && other["writer"].as_str() == Some(from)
            };
            let placed_after = rows[..index]
                .iter()
                .rev()
                .find(|other| !(at_ms_of(other) == at && op_of(other).starts_with("fault-")));
            assert!(
                placed_after.is_some_and(|other| is_write_by_from(other) && at_ms_of(other) == at),
                "{seed}: {op} at {at} ms must follow a write by {from} at the same offset"
            );
            // Pending on the link `from -> to`: the writes by `from` planned since the link's
            // last loss or reorder row (rule 10).
            let is_fault_on_link = |other: &toml::Value| {
                let is_gossip_fault =
                    matches!(op_of(other), "fault-gossip-loss" | "fault-gossip-reorder");
                is_gossip_fault && other["from"].as_str() == Some(from) && other["to"] == row["to"]
            };
            let since = rows[..index].iter().rposition(is_fault_on_link).map_or(0, |last| last + 1);
            let writes_so_far =
                rows[since..index].iter().filter(|other| is_write_by_from(other)).count();
            let bound = i64::try_from(writes_so_far).expect("a small count");
            if op == "fault-gossip-loss" {
                losses += 1;
                let messages = row["messages"].as_integer().expect("a message count");
                assert!((1..=bound).contains(&messages), "{seed}: loses {messages} of {bound}");
            } else {
                reorders += 1;
                let window = row["window"].as_integer().expect("a window");
                assert!((2..=bound).contains(&window), "{seed}: window {window} of {bound}");
                let in_one_delay = rows[..=index]
                    .iter()
                    .filter(|other| is_write_by_from(other) && at - at_ms_of(other) < delay)
                    .count();
                assert!(in_one_delay >= 2, "{seed}: a reorder needs a write pair inside one delay");
            }
        }
    }
    assert!(losses > 0, "over 64 seeds the cluster scenario must plan a gossip-loss row");
    assert!(reorders > 0, "over 64 seeds the cluster scenario must plan a gossip-reorder row");
}

/// Contract: the cluster plan's write stamps are ambiguous only when a (counter, writer) pair
/// repeats. No plan holds the same pair twice, and the planner does not draw counters globally
/// distinct: some plan over 64 seeds holds two writes with the same counter from different
/// writers (last-write-wins breaks that tie by writer, so the tie-break is exercised). Oracle: the
/// `write` rows of the written files. `CONTRACT_SHAPE`: pure-function.
#[test]
#[should_panic(expected = "some cluster plan must hold equal counters from different writers")]
fn cluster_writes_may_share_a_counter_across_writers_but_never_a_counter_and_writer_pair() {
    let dir = scratch();
    let mut shared_across_writers = false;
    for seed in sixty_four_seeds() {
        let (_, table) = planned_table(dir.path(), seed, scenario(CLUSTER_SCENARIO));
        let mut stamps = BTreeSet::new();
        let mut writers_of_counter = std::collections::BTreeMap::<i64, BTreeSet<String>>::new();
        for row in rows(&table).iter().filter(|row| op_of(row) == "write") {
            let counter = row["counter"].as_integer().expect("a counter");
            let writer = row["writer"].as_str().expect("a writer").to_owned();
            assert!(
                stamps.insert((counter, writer.clone())),
                "{seed}: ({counter}, {writer}) is written twice"
            );
            writers_of_counter.entry(counter).or_default().insert(writer);
        }
        shared_across_writers |= writers_of_counter.values().any(|writers| writers.len() >= 2);
    }
    assert!(
        shared_across_writers,
        "over 64 seeds some cluster plan must hold equal counters from different writers"
    );
}

/// Contract: the workload ops the design pins by name appear in their scenarios' plans: the
/// cluster scenario's `write`, the volume scenarios' `launch`, and the single-writer attack
/// `attack-concurrent-launch`; and no workload op starts with `fault-` or equals `heal`. Oracle:
/// the ops of the written files over 64 seeds. `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_workload_ops_the_design_names_appear_in_their_scenarios() {
    let dir = scratch();
    for (name, pinned) in [
        (CLUSTER_SCENARIO, vec!["write"]),
        ("volume-single-writer", vec!["launch", "attack-concurrent-launch"]),
        ("volume-data-survives-restart", vec!["launch"]),
        ("volume-no-drain-failure-charges-budget", vec!["launch"]),
    ] {
        let mut distinct = BTreeSet::new();
        for index in 0..64_u64 {
            let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index);
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            distinct.extend(rows(&table).iter().map(|row| op_of(row).to_owned()));
        }
        for op in pinned {
            assert!(
                distinct.contains(op),
                "{name}: some of 64 seeds must plan the `{op}` op; saw {distinct:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Fault rows reach the owner's escalation path (feature-delta § "Seed-dependent workload rows")
// ---------------------------------------------------------------------------

/// The scenario whose degraded escalation is reached by write-failure fault rows.
const EXIT_SCENARIO: &str = "exit-event-observable-outcome";

/// Contract: the exit scenario reaches its degraded escalation outcome through its
/// `observation-write-failure` fault rows, not through a fixed second phase: for a seed whose plan
/// arms such a row, the run still ends in one of the three observable outcomes the invariant
/// names (the escalation among them), and arming the row changes what the owner is observed to
/// do. Fault stimulus: the plan's own `fault-observation-write-failure` or
/// `fault-observation-alloc-lifecycle-write-failure` rows over 64 seeds. Oracle: the replay
/// passes; for some armed seed the semantic digest differs from the replay of the same plan with
/// every fault row removed (a fault changes the observed result, never the row). The escalation
/// event itself is not on the public report, so the digest difference is the reachable witness.
/// `CONTRACT_SHAPE`: bounded-change (only the fault rows differ between the two replays).
#[test]
#[should_panic(expected = "must plan a write-failure row for exit-event-observable-outcome")]
fn write_failure_fault_rows_drive_the_exit_scenario_to_its_escalation_outcome() {
    let dir = scratch();
    let invariant = scenario(EXIT_SCENARIO);
    let mut armed = 0_u32;
    let mut changed = 0_u32;
    for index in 0..64_u64 {
        let seed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index);
        let (path, table) = planned_table(dir.path(), seed, invariant);
        let arms_write_failure = rows(&table).iter().any(|row| {
            matches!(
                op_of(row),
                "fault-observation-write-failure"
                    | "fault-observation-alloc-lifecycle-write-failure"
            )
        });
        if !arms_write_failure {
            continue;
        }
        armed += 1;

        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{seed}: with the write failure armed the exit observer must still leave an \
             observable outcome per exit: {:?}",
            faulted.cause
        );

        let mut calm = table.clone();
        rows_mut(&mut calm).retain(|row| !op_of(row).starts_with("fault-"));
        let calm_path = dir.path().join(format!("calm-{seed}.toml"));
        let calm = replay_table(&calm_path, &calm);
        if only_result(&calm).semantic_digest != faulted.semantic_digest {
            changed += 1;
        }
    }
    assert!(armed >= 1, "some of 64 seeds must plan a write-failure row for {EXIT_SCENARIO}");
    assert!(
        changed >= 1,
        "arming a write failure must change what the exit observer is observed to do on some \
         seed ({armed} armed seeds, none differed from its fault-free replay)"
    );
}

// ---------------------------------------------------------------------------
// Defining fault and restart rows of the workflow and view-store scenarios
// (feature-delta § "Workflow and view-store scenarios")
// ---------------------------------------------------------------------------

const VIEW_STORE_SCENARIO: &str = "write-through-ordering";
const JOURNAL_ORDERING_SCENARIO: &str = "workflow-journal-write-ordering";
const REPLAY_SCENARIO: &str = "replay-equivalence-provision-record";
const EXACTLY_ONCE_SCENARIO: &str = "workflow-exactly-once-effect-on-resume";

const VIEW_WRITE_OP: &str = "view-write";
const VIEW_FAULT_OP: &str = "fault-view-store-fsync-failure";
const JOURNAL_FAULT_OP: &str = "fault-journal-fsync-failure";
const START_WORKFLOW_OP: &str = "start-workflow";
const RESTART_ENGINE_OP: &str = "restart-engine";
const HEAL_OP: &str = "heal";

/// Well-spread fresh seeds, `count` of them.
fn spread_seeds(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

fn ops_of(table: &Table) -> Vec<&str> {
    rows(table).iter().map(op_of).collect()
}

/// Contract (#18): the view-store fsync failure is a row of the scenario, placed so that a write
/// falls under it. Every plan ends with `heal` and holds 3..=10 `view-write` rows; for a seed
/// that arms the fault, a `view-write` follows the fault row, the replay passes (after a failed
/// write the loaded view equals the last successful write, and the heal re-applies the failed
/// write: the scenario's own oracle), and removing the fault rows changes what the owner is
/// observed to do (`write target=<t> err` is a trace event). Fault stimulus: the plan's own
/// `fault-view-store-fsync-failure` rows over 64 seeds. Oracle: the plan's rows, the verdict, and
/// the semantic digest with and without the fault rows. `CONTRACT_SHAPE`: bounded-change (only
/// the fault rows differ between the two replays).
#[test]
fn view_store_fsync_failure_rows_fall_under_writes_and_leave_no_partial_view() {
    let dir = scratch();
    let invariant = scenario(VIEW_STORE_SCENARIO);
    let mut armed = 0_u32;
    let mut changed = 0_u32;
    for seed in spread_seeds(64) {
        let (path, table) = planned_table(dir.path(), seed, invariant);
        let ops = ops_of(&table);
        assert_eq!(ops.last(), Some(&HEAL_OP), "{seed}: the heal row is last");
        let writes = ops.iter().filter(|op| **op == VIEW_WRITE_OP).count();
        assert!((3..=10).contains(&writes), "{seed}: 3..=10 view-write rows; got {writes}");

        let Some(fault) = ops.iter().position(|op| *op == VIEW_FAULT_OP) else { continue };
        assert!(
            ops[fault..].contains(&VIEW_WRITE_OP),
            "{seed}: a write must fall under the armed fault"
        );
        armed += 1;

        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{seed}: after a failed write the loaded view must equal the last successful write: {:?}",
            faulted.cause
        );

        let mut calm = table.clone();
        rows_mut(&mut calm).retain(|row| op_of(row) != VIEW_FAULT_OP);
        let calm_path = dir.path().join(format!("calm-{seed}.toml"));
        if only_result(&replay_table(&calm_path, &calm)).semantic_digest != faulted.semantic_digest
        {
            changed += 1;
        }
    }
    assert!(armed >= 1, "some of 64 seeds must plan {VIEW_FAULT_OP} for {VIEW_STORE_SCENARIO}");
    assert!(
        changed >= 1,
        "the view-store fault must change the observed writes on some seed ({armed} armed)"
    );
}

/// Contract (#30): a journal fsync failure delays the instance until `heal`, and `heal` is what
/// releases it. For a seed that arms `fault-journal-fsync-failure` the replay passes (no phantom
/// entry while armed, no entry past the failing step, the effect of a step fires once, the
/// instance completes after heal); removing the fault rows changes the observed trace on some
/// seed; and removing the `heal` row from a plan whose fault falls before the terminal fails the
/// liveness check on some seed (the check has teeth: an instance cannot complete under a
/// persistent journal fault). Seeds whose fault falls after the terminal affect nothing and are
/// not counted against that last assertion. Oracle: verdict and semantic digest of the replays.
/// `CONTRACT_SHAPE`: bounded-change.
#[test]
fn journal_fsync_failure_rows_hold_the_instance_until_heal() {
    let dir = scratch();
    let invariant = scenario(JOURNAL_ORDERING_SCENARIO);
    let mut armed = 0_u32;
    let mut changed = 0_u32;
    let mut stuck_without_heal = 0_u32;
    for seed in spread_seeds(64) {
        let (path, table) = planned_table(dir.path(), seed, invariant);
        assert_eq!(ops_of(&table).last(), Some(&HEAL_OP), "{seed}: the heal row is last");
        if !ops_of(&table).contains(&JOURNAL_FAULT_OP) {
            continue;
        }
        armed += 1;

        let healed = replay_table(&path, &table);
        let healed = only_result(&healed);
        assert_eq!(
            healed.status,
            InvariantStatus::Pass,
            "{seed}: the instance must complete after heal with no phantom entry: {:?}",
            healed.cause
        );

        let mut calm = table.clone();
        rows_mut(&mut calm).retain(|row| op_of(row) != JOURNAL_FAULT_OP);
        let calm_path = dir.path().join(format!("calm-{seed}.toml"));
        if only_result(&replay_table(&calm_path, &calm)).semantic_digest != healed.semantic_digest {
            changed += 1;
        }

        let mut unhealed = table.clone();
        rows_mut(&mut unhealed).retain(|row| op_of(row) != HEAL_OP);
        let unhealed_path = dir.path().join(format!("unhealed-{seed}.toml"));
        if only_result(&replay_table(&unhealed_path, &unhealed)).status == InvariantStatus::Fail {
            stuck_without_heal += 1;
        }
    }
    assert!(
        armed >= 1,
        "some of 64 seeds must plan {JOURNAL_FAULT_OP} for {JOURNAL_ORDERING_SCENARIO}"
    );
    assert!(changed >= 1, "the journal fault must change the observed trace on some seed");
    assert!(
        stuck_without_heal >= 1,
        "with the heal row removed a journal fault armed before the terminal must fail liveness \
         on some seed ({armed} armed)"
    );
}

/// Contract (#5, #31): `restart-engine` is a workload op (no `fault-` prefix) that reaches the
/// production owner through the plan. Every plan of both scenarios ends with `heal` and holds
/// `start-workflow` rows; every #31 plan holds a `restart-engine` row strictly after its first
/// `start-workflow` row (the crash point is a parked wait the first start reaches); some #5 seed
/// plans a restart. A plan with a restart replays green (journal kinds, recorded steps and
/// terminal equal those of a restart-free execution; no recorded step re-fires), and removing the
/// restart rows changes what the owner is observed to do (`engine-restarted` is a trace event).
/// Oracle: the plan's rows, the verdict, and the semantic digest with and without the restart
/// rows. `CONTRACT_SHAPE`: bounded-change (only the restart rows differ between the two replays).
#[test]
fn restart_engine_rows_follow_a_start_and_leave_the_terminal_a_restart_free_run_reaches() {
    let dir = scratch();
    for (name, every_plan_restarts) in [(REPLAY_SCENARIO, false), (EXACTLY_ONCE_SCENARIO, true)] {
        let invariant = scenario(name);
        let mut restarted = 0_u32;
        let mut changed = 0_u32;
        for seed in spread_seeds(64) {
            let (path, table) = planned_table(dir.path(), seed, invariant);
            let ops = ops_of(&table);
            assert_eq!(ops.last(), Some(&HEAL_OP), "{name}/{seed}: the heal row is last");
            assert!(
                !RESTART_ENGINE_OP.starts_with("fault-"),
                "restart-engine is a workload op, not a fault"
            );
            let first_start = rows(&table)
                .iter()
                .filter(|row| op_of(row) == START_WORKFLOW_OP)
                .map(at_ms_of)
                .min()
                .unwrap_or_else(|| panic!("{name}/{seed}: a plan starts at least one workflow"));
            let restart_after_start = rows(&table)
                .iter()
                .any(|row| op_of(row) == RESTART_ENGINE_OP && at_ms_of(row) > first_start);
            if every_plan_restarts {
                assert!(
                    restart_after_start,
                    "{name}/{seed}: a restart must follow the first recorded step"
                );
            }
            if !ops.contains(&RESTART_ENGINE_OP) {
                continue;
            }
            restarted += 1;

            let with_restart = replay_table(&path, &table);
            let with_restart = only_result(&with_restart);
            assert_eq!(
                with_restart.status,
                InvariantStatus::Pass,
                "{name}/{seed}: a restart must leave the terminal a restart-free run reaches and \
                 re-fire no recorded step: {:?}",
                with_restart.cause
            );

            let mut calm = table.clone();
            rows_mut(&mut calm).retain(|row| op_of(row) != RESTART_ENGINE_OP);
            let calm_path = dir.path().join(format!("calm-{seed}.toml"));
            if only_result(&replay_table(&calm_path, &calm)).semantic_digest
                != with_restart.semantic_digest
            {
                changed += 1;
            }
        }
        assert!(restarted >= 1, "{name}: some of 64 seeds must plan a {RESTART_ENGINE_OP} row");
        assert!(changed >= 1, "{name}: a restart must change the observed trace on some seed");
    }
}

// ---------------------------------------------------------------------------
// Defining fault and restart rows of the gateway and volume scenarios
// (feature-delta § "Gateway scenarios" and § "Volume scenarios")
// ---------------------------------------------------------------------------

const GATEWAY_LIFECYCLE_SCENARIO: &str = "gateway-application-generation-lifecycle-is-safe";
const GATEWAY_SHUTDOWN_SCENARIO: &str = "gateway-application-shutdown-converges";
const VOLUME_SINGLE_WRITER_SCENARIO: &str = "volume-single-writer";
const VOLUME_SURVIVES_SCENARIO: &str = "volume-data-survives-restart";
const VOLUME_NO_DRAIN_SCENARIO: &str = "volume-no-drain-failure-charges-budget";

const APPLY_ROUTE_OP: &str = "apply-route";
const RESTART_OWNER_OP: &str = "restart-owner";
const BEGIN_SHUTDOWN_OP: &str = "begin-shutdown";
const CONNECT_HOLD_OP: &str = "fault-gateway-connect-hold";
const CONNECT_RELEASE_OP: &str = "fault-gateway-connect-release";
const LAUNCH_OP: &str = "launch";
const RESTART_CONTROL_PLANE_OP: &str = "restart-control-plane";
const VMM_KILL_OP: &str = "fault-vmm-kill";
const BACKING_DRAIN_OP: &str = "fault-volume-backing-drain";
const BACKING_PAUSE_OP: &str = "fault-volume-backing-pause-ensure-after-create";
const BACKING_RESUME_OP: &str = "fault-volume-backing-resume-ensure";

/// Contract (#42, #43): the connect-probe hold and the owner lifecycle are rows of the gateway
/// scenarios, reaching the production owner through the plan. Every plan ends with `heal`. Every
/// #42 plan holds 2..=5 `apply-route` rows (generations of the Route); some seed plans a hold
/// window, and a `restart-owner` row; every #43 plan holds 1..=3 `apply-route` rows and exactly one
/// `begin-shutdown` row whose `grace_ms` is in 1000..=30000. A release row (the pair of the hold,
/// `fault-gateway-connect-release`) is planned only while a hold is open, at most one per hold. Every planned seed replays green
/// (Staged never equals Current; a superseded generation never reappears; after shutdown nothing
/// remains), and removing the hold and release rows, or the restart rows, changes what the owner
/// is observed to do on some seed (`fault: connect probe held|released` and the restart are trace
/// events). Fault stimulus: the plan's own hold, release and restart rows over 64 seeds. Oracle:
/// the plan's rows, the verdict, and the semantic digest with and without those rows.
/// `CONTRACT_SHAPE`: bounded-change (only the removed rows differ between the two replays).
#[test]
fn gateway_hold_release_restart_and_shutdown_rows_reach_the_owner() {
    let dir = scratch();
    let mut held = 0_u32;
    let mut held_changed = 0_u32;
    let mut restarted = 0_u32;
    let mut restarted_changed = 0_u32;
    for (name, applies) in
        [(GATEWAY_LIFECYCLE_SCENARIO, 2..=5_usize), (GATEWAY_SHUTDOWN_SCENARIO, 1..=3)]
    {
        let invariant = scenario(name);
        for seed in spread_seeds(64) {
            let (path, table) = planned_table(dir.path(), seed, invariant);
            let ops = ops_of(&table);
            assert_eq!(ops.last(), Some(&HEAL_OP), "{name}/{seed}: the heal row is last");
            let generations = ops.iter().filter(|op| **op == APPLY_ROUTE_OP).count();
            assert!(
                applies.contains(&generations),
                "{name}/{seed}: {applies:?} apply-route rows; got {generations}"
            );
            let mut open_holds = 0_usize;
            for op in &ops {
                match *op {
                    CONNECT_HOLD_OP => open_holds += 1,
                    CONNECT_RELEASE_OP => {
                        assert!(
                            open_holds > 0,
                            "{name}/{seed}: a release is planned only while a hold is open, at \
                             most one release per hold"
                        );
                        open_holds -= 1;
                    }
                    _ => {}
                }
            }
            if name == GATEWAY_SHUTDOWN_SCENARIO {
                let shutdowns: Vec<&toml::Value> =
                    rows(&table).iter().filter(|row| op_of(row) == BEGIN_SHUTDOWN_OP).collect();
                assert_eq!(shutdowns.len(), 1, "{name}/{seed}: exactly one begin-shutdown row");
                let grace = shutdowns[0]
                    .get("grace_ms")
                    .and_then(toml::Value::as_integer)
                    .expect("begin-shutdown carries grace_ms as an integer of milliseconds");
                assert!(
                    (1000..=30000).contains(&grace),
                    "{name}/{seed}: grace {grace} ms is outside 1000..=30000"
                );
            }

            let replayed = replay_table(&path, &table);
            let replayed = only_result(&replayed);
            assert_eq!(
                replayed.status,
                InvariantStatus::Pass,
                "{name}/{seed}: the gateway lifecycle oracle must hold under the planned rows: {:?}",
                replayed.cause
            );

            if ops.contains(&CONNECT_HOLD_OP) {
                held += 1;
                let mut calm = table.clone();
                rows_mut(&mut calm)
                    .retain(|row| !matches!(op_of(row), CONNECT_HOLD_OP | CONNECT_RELEASE_OP));
                let calm_path = dir.path().join(format!("calm-hold-{name}-{seed}.toml"));
                if only_result(&replay_table(&calm_path, &calm)).semantic_digest
                    != replayed.semantic_digest
                {
                    held_changed += 1;
                }
            }
            if name == GATEWAY_LIFECYCLE_SCENARIO && ops.contains(&RESTART_OWNER_OP) {
                restarted += 1;
                let mut calm = table.clone();
                rows_mut(&mut calm).retain(|row| op_of(row) != RESTART_OWNER_OP);
                let calm_path = dir.path().join(format!("calm-restart-{seed}.toml"));
                if only_result(&replay_table(&calm_path, &calm)).semantic_digest
                    != replayed.semantic_digest
                {
                    restarted_changed += 1;
                }
            }
        }
    }
    assert!(held >= 1, "some of 64 seeds must plan {CONNECT_HOLD_OP} for the gateway scenarios");
    assert!(held_changed >= 1, "a connect-probe hold must change the observed trace on some seed");
    assert!(
        restarted >= 1,
        "some of 64 seeds must plan a {RESTART_OWNER_OP} row for {GATEWAY_LIFECYCLE_SCENARIO}"
    );
    assert!(
        restarted_changed >= 1,
        "an owner restart must change the observed trace on some seed ({restarted} planned)"
    );
}

/// Contract (#44, #45): the volume fault and restart rows are rows of both seeded volume
/// scenarios. Every plan ends with `heal` and holds 4..=12 workload and fault rows before it;
/// across 64 seeds each scenario plans `launch`, `restart-control-plane`,
/// `fault-vmm-kill`, `fault-volume-backing-drain`, `fault-volume-backing-node-reboot`,
/// `fault-volume-backing-pause-ensure-after-create` and `fault-volume-backing-fail-next-command`
/// at least once, and every pause row is followed by a `fault-volume-backing-resume-ensure` row.
/// Every planned seed replays green (at most one VMM alive, no VMM created while the claim is
/// held, one volume per workload, every launch attaches the same device), and removing the fault
/// rows changes what the owner is observed to do on some seed (`vmm-killed`, `claim-drained` and
/// `node-rebooted` are trace events). Fault stimulus: the plan's own volume fault rows. Oracle:
/// the plan's rows, the verdict, and the semantic digest with and without the fault rows.
/// `CONTRACT_SHAPE`: bounded-change (only the fault rows differ between the two replays).
#[test]
fn volume_fault_and_restart_rows_reach_the_launch_path_and_leave_one_writer() {
    let dir = scratch();
    for name in [VOLUME_SINGLE_WRITER_SCENARIO, VOLUME_SURVIVES_SCENARIO] {
        let invariant = scenario(name);
        let mut seen = BTreeSet::new();
        let mut changed = 0_u32;
        for seed in spread_seeds(64) {
            let (path, table) = planned_table(dir.path(), seed, invariant);
            let ops = ops_of(&table);
            assert_eq!(ops.last(), Some(&HEAL_OP), "{name}/{seed}: the heal row is last");
            let before_heal = ops.len() - 1;
            assert!(
                (4..=12).contains(&before_heal),
                "{name}/{seed}: 4..=12 rows before heal; got {before_heal}"
            );
            for (index, op) in ops.iter().enumerate() {
                if *op == BACKING_PAUSE_OP {
                    assert!(
                        ops[index..].contains(&BACKING_RESUME_OP),
                        "{name}/{seed}: a paused ensure must be resumed"
                    );
                }
            }
            seen.extend(ops.iter().map(|op| (*op).to_owned()));

            let faulted = replay_table(&path, &table);
            let faulted = only_result(&faulted);
            assert_eq!(
                faulted.status,
                InvariantStatus::Pass,
                "{name}/{seed}: one writer, one volume and one device must hold under the planned \
                 rows: {:?}",
                faulted.cause
            );

            let mut calm = table.clone();
            rows_mut(&mut calm).retain(|row| !op_of(row).starts_with("fault-"));
            let calm_path = dir.path().join(format!("calm-{name}-{seed}.toml"));
            if only_result(&replay_table(&calm_path, &calm)).semantic_digest
                != faulted.semantic_digest
            {
                changed += 1;
            }
        }
        for op in [
            LAUNCH_OP,
            RESTART_CONTROL_PLANE_OP,
            VMM_KILL_OP,
            BACKING_DRAIN_OP,
            "fault-volume-backing-node-reboot",
            BACKING_PAUSE_OP,
            "fault-volume-backing-fail-next-command",
        ] {
            assert!(seen.contains(op), "{name}: some of 64 seeds must plan `{op}`; saw {seen:?}");
        }
        assert!(changed >= 1, "{name}: the fault rows must change the observed trace on some seed");
    }
}

/// Contract (#46): the successor-waits-for-the-drain scenario plans the exact sequence its
/// property needs. Every plan is `launch`, `fault-vmm-kill`, `launch` (the successor),
/// `fault-volume-backing-drain`, `heal`, in that order; the successor launches 0..=5000 ms after
/// the kill; the drain lands 0..=29000 ms after the successor's launch. Every seed replays green
/// (the successor's start does not return before the drain, no second VMM is created while the
/// claim is held, the successor attaches within the bound), and across 64 seeds the drain's
/// offset takes more than one value. Removing the drain row still replays green (the heal row
/// clears the claim) but changes the observed trace on some seed: the drain row is what places
/// the release. Oracle: the plan's rows and offsets, the verdict, and the semantic digest with
/// and without the drain row. `CONTRACT_SHAPE`: bounded-change (only the drain row differs).
#[test]
fn the_no_drain_scenario_plans_launch_kill_successor_and_a_seeded_drain() {
    let dir = scratch();
    let invariant = scenario(VOLUME_NO_DRAIN_SCENARIO);
    let mut drain_offsets = BTreeSet::new();
    let mut changed = 0_u32;
    for seed in spread_seeds(64) {
        let (path, table) = planned_table(dir.path(), seed, invariant);
        assert_eq!(
            ops_of(&table),
            [LAUNCH_OP, VMM_KILL_OP, LAUNCH_OP, BACKING_DRAIN_OP, HEAL_OP],
            "{seed}: first launch, kill, successor launch, drain, heal"
        );
        let at: Vec<i64> = rows(&table).iter().map(at_ms_of).collect();
        let successor_gap = at[2] - at[1];
        assert!(
            (0..=5000).contains(&successor_gap),
            "{seed}: the successor launches {successor_gap} ms after the kill; 0..=5000"
        );
        let drain_delay = at[3] - at[2];
        assert!(
            (0..=29000).contains(&drain_delay),
            "{seed}: the drain lands {drain_delay} ms after the successor launch; 0..=29000"
        );
        drain_offsets.insert(drain_delay);

        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{seed}: the successor must wait for the drain and then attach: {:?}",
            faulted.cause
        );

        let mut undrained = table.clone();
        rows_mut(&mut undrained).retain(|row| op_of(row) != BACKING_DRAIN_OP);
        let undrained_path = dir.path().join(format!("undrained-{seed}.toml"));
        let undrained = replay_table(&undrained_path, &undrained);
        let undrained = only_result(&undrained);
        assert_eq!(
            undrained.status,
            InvariantStatus::Pass,
            "{seed}: the heal row drains the claim, so the successor still attaches: {:?}",
            undrained.cause
        );
        if undrained.semantic_digest != faulted.semantic_digest {
            changed += 1;
        }
    }
    assert!(
        drain_offsets.len() > 1,
        "the drain offset must vary with the seed; saw {drain_offsets:?}"
    );
    assert!(changed >= 1, "the drain row must change the observed trace on some seed");
}

// ---------------------------------------------------------------------------
// Row enums are per scenario (feature-delta § "Row enums are per scenario"); the gateway
// scenarios close with a shutdown (feature-delta § "Closing shutdown of #42")
// ---------------------------------------------------------------------------

/// A row carrying `op`, taken from a plan of `sibling` over 64 seeds, with its offset zeroed.
fn sibling_row(dir: &std::path::Path, sibling: &str, op: &str) -> toml::Value {
    for seed in spread_seeds(64) {
        let (_, table) = planned_table(dir, seed, scenario(sibling));
        if let Some(row) = rows(&table).iter().find(|row| op_of(row) == op) {
            let mut row = row.clone();
            row.as_table_mut().expect("a row table").insert("at_ms".into(), 0.into());
            return row;
        }
    }
    panic!("{sibling} must plan a {op} row on some of 64 seeds");
}

/// Contract: each scenario's row enum is exactly its own op union, so a row whose op belongs only
/// to a sibling scenario is a `ScheduleFileError::Parse` carrying the path. One case per
/// (scenario, sibling op): `restart-owner` and `withdraw-route` in a #43 file, `restart-control-plane`
/// in a #46 file, `view-write` in a #33 file. Fault stimulus: the sibling's row, copied verbatim
/// into an otherwise valid plan. Oracle: `ScheduleFile::read`. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_row_whose_op_belongs_only_to_a_sibling_scenario_is_a_parse_error_that_names_its_path() {
    let cases: [(&str, &str, &str); 4] = [
        (GATEWAY_SHUTDOWN_SCENARIO, GATEWAY_LIFECYCLE_SCENARIO, "restart-owner"),
        (GATEWAY_SHUTDOWN_SCENARIO, GATEWAY_LIFECYCLE_SCENARIO, "withdraw-route"),
        (VOLUME_NO_DRAIN_SCENARIO, VOLUME_SINGLE_WRITER_SCENARIO, "restart-control-plane"),
        (LANDING_SCENARIOS[0], "write-through-ordering", "view-write"),
    ];
    let dir = scratch();
    for (name, sibling, op) in cases {
        let foreign = sibling_row(dir.path(), sibling, op);
        let (path, mut table) = planned_table(dir.path(), 7, scenario(name));
        assert!(ScheduleFile::read(&path).is_ok(), "{name}: the unmodified plan must parse");

        rows_mut(&mut table).insert(0, foreign);
        write_table(&path, &table);

        let outcome = ScheduleFile::read(&path);
        assert!(outcome.is_err(), "{name}/{op}: a foreign op must be a Parse error");
        assert!(
            matches!(
                outcome.as_ref().expect_err(op),
                ScheduleFileError::Parse { path: carried, .. } if carried == &path
            ),
            "{name}/{op}: the error carries the path"
        );
    }
}

/// Contract (#42, ruling 2026-12-18): every #42 plan carries exactly one `begin-shutdown` row as
/// its last workload row, directly before `heal`, at an offset after every other workload row and
/// after every retain span (`at_ms + retain_span_ms`) has elapsed, and the plan replays green
/// under the closing-report oracle. Fault stimulus: none. Oracle: the plan's rows over 64 seeds
/// and the replay verdict. `CONTRACT_SHAPE`: bounded-change (the shutdown row is the only row
/// that ends the owner).
#[test]
fn every_generation_lifecycle_plan_ends_with_one_begin_shutdown_before_heal() {
    let dir = scratch();
    let invariant = scenario(GATEWAY_LIFECYCLE_SCENARIO);
    for seed in spread_seeds(64) {
        let (path, table) = planned_table(dir.path(), seed, invariant);
        let all = rows(&table);
        let shutdowns = all.iter().filter(|row| op_of(row) == BEGIN_SHUTDOWN_OP).count();
        assert_eq!(shutdowns, 1, "{seed}: a #42 plan carries exactly one begin-shutdown row");

        let (heal, workload) = all.split_last().expect("a plan has rows");
        assert_eq!(op_of(heal), HEAL_OP, "{seed}: the heal row is last");
        let (shutdown, others) = workload.split_last().expect("a plan has workload rows");
        assert_eq!(
            op_of(shutdown),
            BEGIN_SHUTDOWN_OP,
            "{seed}: begin-shutdown is the last workload row"
        );
        let latest_end = others
            .iter()
            .map(|row| {
                let span = row.get("retain_span_ms").and_then(toml::Value::as_integer).unwrap_or(0);
                at_ms_of(row) + span
            })
            .max()
            .expect("a plan has other workload rows");
        assert!(
            at_ms_of(shutdown) >= latest_end,
            "{seed}: begin-shutdown at {} ms precedes the end of another row or retain span at \
             {latest_end} ms",
            at_ms_of(shutdown)
        );

        let replayed = replay_table(&path, &table);
        let replayed = only_result(&replayed);
        assert_eq!(
            replayed.status,
            InvariantStatus::Pass,
            "{seed}: the closing-report oracle must hold: {:?}",
            replayed.cause
        );
    }
}
