//! Shared helpers for the `dst-seed-exploration` acceptance tests: plan a scenario, read its
//! schedule file as a TOML table, edit the table, and replay the edited file.
//!
//! The helpers use only the pinned surface (`Harness::plan`, `Harness::replay`,
//! `ScheduleFile::{read, write}`) and the pinned file format
//! (`docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file").

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use overdrive_sim::{FaultClass, Harness, Invariant, RootSeed, RunReport, ScheduleFile};
use toml::Table;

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
