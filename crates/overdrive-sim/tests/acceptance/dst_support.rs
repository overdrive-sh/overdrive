//! Shared helpers for the `dst-seed-exploration` acceptance tests: plan a scenario, read its
//! schedule file as a TOML table, edit the table, and replay the edited file.
//!
//! The helpers use only the pinned surface (`Harness::plan`, `Harness::replay`,
//! `ScheduleFile::{read, write}`) and the pinned file format
//! (`docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file").

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::print_stderr)]

use std::path::{Path, PathBuf};

use overdrive_sim::{
    FaultClass, Harness, Invariant, InvariantStatus, RootSeed, RunReport, ScheduleFile,
};
use toml::{Table, Value};

/// The canonical names of the catalogue's scenarios (`Invariant::ALL`).
pub fn timeline_scenarios() -> Vec<&'static str> {
    Invariant::ALL.iter().map(|invariant| invariant.as_canonical()).collect()
}

/// The scenarios whose owner has a Quint spec (ADR-0401).
pub const SPEC_SCENARIOS: [&str; 4] = [
    "gateway-application-generation-lifecycle-is-safe",
    "volume-single-writer",
    "volume-data-survives-restart",
    "volume-no-drain-failure-charges-budget",
];

/// The one scenario that runs a gossip cluster.
pub const CLUSTER_SCENARIO: &str = "sim-observation-lww-converges";

/// Resolve a scenario by its canonical name.
pub fn scenario(name: &str) -> Invariant {
    name.parse().unwrap_or_else(|e| panic!("{name} must be a catalogue scenario: {e}"))
}

/// A scratch directory for schedule files.
pub fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

/// Plan `invariant` for `seed` and return the file, written to `dir`, as a TOML table.
pub fn planned_table(dir: &Path, seed: u64, invariant: Invariant) -> (PathBuf, Table) {
    let file = Harness::plan(RootSeed::new(seed), invariant);
    let path = dir.join(format!("{}-{seed}.toml", invariant.as_canonical()));
    file.write(&path).expect("a planned schedule writes");
    let text = std::fs::read_to_string(&path).expect("the written schedule reads back as text");
    let table = text.parse::<Table>().expect("a written schedule is a TOML table");
    (path, table)
}

/// Write `table` to `path`.
pub fn write_table(path: &Path, table: &Table) {
    std::fs::write(path, toml::to_string(table).expect("a table serialises")).expect("write");
}

/// The `[[row]]` tables of a schedule.
pub fn rows(table: &Table) -> &Vec<toml::Value> {
    table.get("row").and_then(toml::Value::as_array).expect("a schedule holds [[row]] tables")
}

/// The rows, mutable.
pub fn rows_mut(table: &mut Table) -> &mut Vec<toml::Value> {
    table.get_mut("row").and_then(toml::Value::as_array_mut).expect("a schedule holds [[row]]")
}

/// A row's `op`.
pub fn op_of(row: &toml::Value) -> &str {
    row.get("op").and_then(toml::Value::as_str).expect("every row has an op")
}

/// A row's `at_ms`.
pub fn at_ms_of(row: &toml::Value) -> i64 {
    row.get("at_ms").and_then(toml::Value::as_integer).expect("every row has at_ms")
}

/// Replay an edited table and return the report.
pub fn replay_table(path: &Path, table: &Table) -> RunReport {
    write_table(path, table);
    let file = ScheduleFile::read(path).expect("an edited schedule still parses");
    Harness::replay(&file).expect("a schedule replays")
}

/// Plan and replay in one call.
pub fn plan_and_replay(seed: u64, invariant: Invariant) -> RunReport {
    Harness::replay(&Harness::plan(RootSeed::new(seed), invariant)).expect("a schedule replays")
}

/// The single result of a one-scenario report.
pub fn only_result(report: &RunReport) -> &overdrive_sim::InvariantResult {
    assert_eq!(report.invariants.len(), 1, "a replay runs exactly the schedule's scenario");
    &report.invariants[0]
}

/// The fault ops each class owns (feature-delta § "Row `op` names"). The exhaustive match makes
/// a class added to `FaultClass` fail to compile here until its ops are pinned.
pub const fn class_ops(class: FaultClass) -> &'static [&'static str] {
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

/// The class a `fault-` op belongs to.
pub fn class_of(op: &str) -> Option<FaultClass> {
    FaultClass::ALL.into_iter().find(|class| class_ops(*class).contains(&op))
}

/// Whether `row` is a row of `class`.
pub fn is_class_row(row: &Value, class: FaultClass) -> bool {
    class_ops(class).contains(&op_of(row))
}

/// Well-spread seeds, `count` of them, the first being 0.
pub fn spread(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// How often a set of rows changed what a scenario observed: over the plans that hold one of the
/// rows, the plans whose semantic digest differs from the replay of the same plan without them.
#[derive(Debug, Clone, Copy)]
pub struct Bite {
    pub planned: u32,
    pub bit: u32,
}

impl Bite {
    /// The share of planned plans that differed, in percent, rounded down.
    pub const fn percent(self) -> u32 {
        match (self.bit * 100).checked_div(self.planned) {
            Some(percent) => percent,
            None => 0,
        }
    }

    /// Assert at least `min_planned` plans held the rows and at least `floor_percent` of them
    /// differed; print the measured share, so a floor is re-pinned from a run, not a guess.
    pub fn assert_at_least(self, label: &str, min_planned: u32, floor_percent: u32) {
        eprintln!(
            "bite {label}: {} of {} plans differ ({}%), floor {floor_percent}%",
            self.bit,
            self.planned,
            self.percent()
        );
        assert!(
            self.planned >= min_planned,
            "{label}: some {min_planned} plans must hold the rows under test; {} did",
            self.planned
        );
        assert!(
            self.bit * 100 >= self.planned * floor_percent,
            "{label}: the rows must change what the scenario observes for at least \
             {floor_percent}% of the plans that hold them; {} of {} differed from their \
             replay without the rows",
            self.bit,
            self.planned
        );
    }
}

/// Replay every plan of `name` over `seeds` seeds that holds a row `under_test` accepts, with and
/// without those rows, and count the plans whose semantic digest differs. Both replays must pass.
/// `alone` keeps only the rows under test among the plan's fault rows in the replay that holds
/// them, so a co-planned fault of another class is not the reason the digest moves.
pub fn bite_of(name: &str, seeds: u64, under_test: &dyn Fn(&Value) -> bool, alone: bool) -> Bite {
    let dir = scratch();
    let mut bite = Bite { planned: 0, bit: 0 };
    for seed in spread(seeds) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(under_test) {
            continue;
        }
        bite.planned += 1;
        if alone {
            rows_mut(&mut table).retain(|row| !op_of(row).starts_with("fault-") || under_test(row));
        }
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{name}/{seed}: with the rows under test the oracle must hold: {:?}",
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
        bite.bit += u32::from(calm.semantic_digest != with_rows);
    }
    bite
}

/// How often removing the heal row failed liveness, over the plans that hold a row under test.
#[derive(Debug, Clone, Copy)]
pub struct Teeth {
    pub planned: u32,
    pub failed_without_heal: u32,
}

impl Teeth {
    pub const fn percent(self) -> u32 {
        match (self.failed_without_heal * 100).checked_div(self.planned) {
            Some(percent) => percent,
            None => 0,
        }
    }

    pub fn assert_at_least(self, label: &str, min_planned: u32, floor_percent: u32) {
        eprintln!(
            "teeth {label}: {} of {} plans fail without the heal row ({}%), floor {floor_percent}%",
            self.failed_without_heal,
            self.planned,
            self.percent()
        );
        assert!(
            self.planned >= min_planned,
            "{label}: some {min_planned} plans must hold the rows under test; {} did",
            self.planned
        );
        assert!(
            self.failed_without_heal * 100 >= self.planned * floor_percent,
            "{label}: removing the heal row must fail liveness for at least {floor_percent}% of \
             the plans that hold the rows; {} of {} did",
            self.failed_without_heal,
            self.planned
        );
    }
}

/// Replay every plan of `name` over `seeds` seeds that holds a row `under_test` accepts, with only
/// the fault rows under test kept: it must pass with its heal row, and the number that fail
/// liveness without it is the teeth.
pub fn teeth_of(name: &str, seeds: u64, under_test: &dyn Fn(&Value) -> bool) -> Teeth {
    let dir = scratch();
    let mut teeth = Teeth { planned: 0, failed_without_heal: 0 };
    for seed in spread(seeds) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(under_test) {
            continue;
        }
        teeth.planned += 1;
        rows_mut(&mut table).retain(|row| !op_of(row).starts_with("fault-") || under_test(row));
        let healed = replay_table(&path, &table);
        assert_eq!(
            only_result(&healed).status,
            InvariantStatus::Pass,
            "{name}/{seed}: the heal row clears the rows under test"
        );
        rows_mut(&mut table).retain(|row| op_of(row) != "heal");
        teeth.failed_without_heal +=
            u32::from(only_result(&replay_table(&path, &table)).status == InvariantStatus::Fail);
    }
    teeth
}

/// A field-free row of `op` at `at_ms`.
pub fn bare_row(op: &str, at_ms: i64) -> Value {
    let mut row = Table::new();
    row.insert("op".to_owned(), Value::String(op.to_owned()));
    row.insert("at_ms".to_owned(), Value::Integer(at_ms));
    Value::Table(row)
}
