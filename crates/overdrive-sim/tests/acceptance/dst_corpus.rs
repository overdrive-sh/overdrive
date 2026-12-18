//! The promoted regression corpus (ADR-0398): every file under `crates/overdrive-sim/dst-corpus/
//! <invariant>/` is a schedule that once failed and now must pass.
//!
//! Contract: the corpus holds only schedule files of catalogue scenarios, each directory is named
//! after the scenario its files select, and every entry replays green through
//! `Harness::replay`. An entry that does not parse, names a scenario that left the catalogue, or
//! sits in another scenario's directory fails the walk with the entry's path; it is never skipped.
//! The walk checks each entry's own scenario checks and never validates a Quint trace. Owner path:
//! `Harness::replay`. Evidence tier: Tier 1, default lane. The corpus is empty until the first
//! failing seed is promoted, and the guard holds from the first entry.
//!
//! The walk is a function over a directory so the guard has a failing path: the real corpus is
//! walked by one test, and temporary directories holding a stale entry or a planned entry by the
//! others. The walk is test-local; no production API carries it.
//! `CONTRACT_SHAPE`: unbounded-preservation (the corpus is read, never rewritten).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use overdrive_sim::{Harness, Invariant, InvariantStatus, RootSeed, ScheduleFile};
use overdrive_testing::placement;

placement!(host_pure);

fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("dst-corpus")
}

fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: cannot read the directory: {e}", dir.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: cannot list the directory: {e}", dir.display()))?;
    entries.sort();
    Ok(entries)
}

/// Walk a corpus rooted at `root`: every entry must parse, select the scenario of its directory
/// and replay green. Returns how many entries replayed, or the first failure naming the entry.
fn walk_corpus(root: &Path) -> Result<usize, String> {
    if !root.exists() {
        return Ok(0);
    }
    let mut replayed = 0;
    for dir in sorted_entries(root)? {
        let name = dir.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
            format!("{}: the corpus holds only utf-8 scenario directories", dir.display())
        })?;
        if !dir.is_dir() {
            return Err(format!("{}: the corpus holds only scenario directories", dir.display()));
        }
        let invariant: Invariant = name.parse().map_err(|e| {
            format!("{}: corpus directory {name} is not a catalogue scenario: {e}", dir.display())
        })?;

        for file in sorted_entries(&dir)? {
            if file.extension().and_then(|e| e.to_str()) != Some("toml") {
                return Err(format!("{}: the corpus holds only schedule files", file.display()));
            }
            let schedule = ScheduleFile::read(&file)
                .map_err(|e| format!("{}: the corpus entry does not parse: {e}", file.display()))?;
            let report = Harness::replay(&schedule).map_err(|e| {
                format!("{}: the corpus entry does not replay: {e}", file.display())
            })?;
            if !report
                .invariants
                .iter()
                .all(|r| r.status == InvariantStatus::Pass && r.name == invariant.as_canonical())
            {
                return Err(format!(
                    "{}: the corpus entry must replay green as its directory's scenario: {:?}",
                    file.display(),
                    report.failures
                ));
            }
            replayed += 1;
        }
    }
    Ok(replayed)
}

fn write_entry(root: &Path, dir: &str, file: &str, text: &str) -> PathBuf {
    let directory = root.join(dir);
    std::fs::create_dir_all(&directory).expect("create the scenario directory");
    let path = directory.join(file);
    std::fs::write(&path, text).expect("write the entry");
    path
}

/// Oracle: every corpus entry parses, selects the scenario of its directory, and replays green.
#[test]
fn every_corpus_entry_replays_green_and_belongs_to_a_catalogue_scenario() {
    if let Err(stale) = walk_corpus(&corpus_root()) {
        panic!("the promoted corpus must replay green: {stale}");
    }
}

/// Fault stimulus: a well-formed entry whose row op no longer exists in the scenario's row enum.
/// Oracle: the schedule reader rejects it and the walk's error names the entry. The entry belongs
/// to the cluster scenario, the one scenario with a schedule file type, so the rejection is the
/// removed row op and nothing else.
#[test]
fn an_entry_with_a_row_op_that_no_longer_exists_is_rejected_with_its_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let entry = write_entry(
        dir.path(),
        "sim-observation-lww-converges",
        "11.toml",
        "invariant = \"sim-observation-lww-converges\"\nseed = \"11\"\ngit_sha = \"0\"\n\n\
         [draws]\nentropy_seed = \"1\"\nids_seed = \"2\"\nruntime_rng_seed = \"3\"\ngossip_delay_ms = 10\n\n\
         [[row]]\nat_ms = 0\nop = \"a-row-op-that-was-removed\"\n",
    );

    let error = walk_corpus(dir.path()).expect_err("a stale row op must fail the walk");

    assert!(error.contains(&entry.display().to_string()), "got {error}");
}

/// A planned entry (planned through `Harness::plan`, written with `ScheduleFile::write`) replays
/// green and is counted. Oracle: the walk's count. RED-scaffold until `Harness::plan` exists.
#[test]
#[should_panic(expected = "RED scaffold: Harness::plan is not implemented")]
fn a_planned_entry_in_its_scenarios_directory_replays_green() {
    let dir = tempfile::tempdir().expect("tempdir");
    let invariant: Invariant = "write-through-ordering".parse().expect("a catalogue scenario");
    let planned = Harness::plan(RootSeed::new(21), invariant);
    let directory = dir.path().join(invariant.as_canonical());
    std::fs::create_dir_all(&directory).expect("create the scenario directory");
    planned.write(&directory.join("21.toml")).expect("a planned schedule writes");

    assert_eq!(walk_corpus(dir.path()), Ok(1), "the planned entry replays green");
}
