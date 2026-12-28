//! Unit tests of the `dst` binary's modules — what cargo-mutants uses to kill mutations in them.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use crate::cli::{Args, Mode};
use crate::corpus::{execute_replay, replay_corpus, run_replay, sweep_with_corpus};
use crate::exit_status;
use crate::failure::{
    FAILURES_DIR, FailureKind, FailureRecord, quint_still_rejects, reproduce_replay,
    write_failure_files,
};
use crate::quint;
use crate::seed::{DigestLedger, SeedRun, fresh_seed, reproduce_seed};
use crate::summary::{
    Console, LOG_FILE, Outcome, QuintReport, build_summary, dst_artifact_dir, failure_block_lines,
    finish, git_sha, toolchain, write_artifacts,
};
use crate::validation::{Validation, validates_fresh_seed, validates_stored_schedule};
use clap::Parser as _;
use color_eyre::eyre::Result;
use overdrive_sim::spec::SpecEffect;
use overdrive_sim::{
    GatewayEffect, Invariant, InvariantResult, InvariantStatus, RootSeed, RunReport, ScheduleFile,
    SpecBinding, TraceDigest, TwinMismatch, VolumeEffect,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr as _;
use std::time::Duration;
use std::time::Instant;

fn outcome_of(report: RunReport) -> Outcome {
    let seed = report.seed;
    let run = SeedRun::new(seed, report, &[]);
    let failures = run.failures.clone();
    Outcome {
        mode: Mode::Single(seed),
        seeds_run: 1,
        runs: vec![run],
        failures,
        distinct_traces: None,
        quint: None,
        wall_clock: Duration::from_millis(5),
    }
}

/// A reproduce line pastes as written: a plain path stays bare, and a path the shell would
/// split or expand is single-quoted, an embedded quote escaped.
#[test]
fn a_reproduce_line_quotes_a_path_the_shell_would_split_or_expand() {
    assert_eq!(
        reproduce_replay(Path::new("/work/dst-corpus/a-1.toml")),
        "cargo dst --replay /work/dst-corpus/a-1.toml"
    );
    assert_eq!(
        reproduce_replay(Path::new("/my checkout/a-1.toml")),
        "cargo dst --replay '/my checkout/a-1.toml'"
    );
    assert_eq!(
        reproduce_replay(Path::new("/it's/a$(x)-1.toml")),
        "cargo dst --replay '/it'\\''s/a$(x)-1.toml'"
    );
}

/// Criterion: a sweep replays the corpus first and prints `corpus: <path> ok|FAILED` for each
/// entry before any fresh-seed result line; an entry that does not parse fails the run with a
/// `schedule-file` failure naming its path.
#[test]
fn a_sweep_replays_the_corpus_first_and_reports_each_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corpus = dir.path().join("corpus");
    let scenario: Invariant = "write-through-ordering".parse().expect("a catalogue scenario");
    let scenario_dir = corpus.join(scenario.as_canonical());
    std::fs::create_dir_all(&scenario_dir).expect("create the scenario directory");
    let good = scenario_dir.join("21.toml");
    overdrive_sim::Harness::plan(RootSeed::new(21), scenario).write(&good).expect("plan writes");
    let bad = scenario_dir.join("bad.toml");
    std::fs::write(&bad, "invariant = [unterminated").expect("write the entry");
    let log_path = dir.path().join("output.log");
    let mut console = logging_console(&log_path);
    let args = Args::parse_from(["dst", "--seeds", "1", "--only", "write-through-ordering"]);

    let outcome = sweep_with_corpus(
        &corpus,
        RootSeed::new(5),
        1,
        &args,
        Instant::now(),
        &mut console,
        &mut Validation::off(),
    );

    let log = std::fs::read_to_string(&log_path).expect("read the log");
    let lines: Vec<&str> = log.lines().collect();
    let position = |needle: &str| lines.iter().position(|line| line.starts_with(needle));
    let ok_line = format!("corpus: {} ok", good.display());
    let failed_line = format!("corpus: {} FAILED", bad.display());
    let good_at = position(&ok_line).unwrap_or_else(|| panic!("{ok_line} missing in {log}"));
    let bad_at = position(&failed_line).unwrap_or_else(|| panic!("{failed_line} missing in {log}"));
    let first_fresh = position("invariant:").expect("a fresh seed result line");
    assert!(good_at < first_fresh && bad_at < first_fresh, "corpus lines come first: {log}");
    assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
    let failure = &outcome.failures[0];
    assert_eq!(failure.kind.as_str(), "schedule-file");
    assert!(failure.cause.contains(&bad.display().to_string()), "{}", failure.cause);
    assert_eq!(failure.reproduce, format!("cargo dst --replay {}", bad.display()));
    assert_eq!(exit_status(&outcome), 1);
}

#[test]
fn exit_status_is_zero_without_failures_and_one_with_any() {
    let green = outcome_of(RunReport {
        seed: RootSeed::new(1),
        invariants: Vec::new(),
        wall_clock: Duration::ZERO,
        failures: Vec::new(),
    });
    assert_eq!(exit_status(&green), 0);
    let mut red = outcome_of(RunReport {
        seed: RootSeed::new(1),
        invariants: Vec::new(),
        wall_clock: Duration::ZERO,
        failures: Vec::new(),
    });
    red.failures.push(FailureRecord {
        kind: FailureKind::Insensitive,
        seed: Some(RootSeed::new(1)),
        invariant: None,
        tick: 0,
        host: "none".to_owned(),
        cause: "c".to_owned(),
        reproduce: "r".to_owned(),
        schedule: None,
    });
    assert_eq!(exit_status(&red), 1);
}

fn passing_result(name: &str, semantic: TraceDigest) -> InvariantResult {
    InvariantResult {
        name: name.to_owned(),
        status: InvariantStatus::Pass,
        tick: 3,
        host: "host-a".to_owned(),
        cause: None,
        trace_digest: semantic,
        semantic_digest: semantic,
        spec_trace: None,
    }
}

fn digest(byte: u8) -> TraceDigest {
    TraceDigest::from_str(&format!("{byte:02x}").repeat(32)).expect("64 lowercase hex")
}

fn gate_of(root: RootSeed, runs: &[SeedRun]) -> (BTreeMap<String, usize>, Vec<FailureRecord>) {
    let mut ledger = DigestLedger::default();
    for run in runs {
        ledger.record(run);
    }
    ledger.gate(root)
}

fn report_of(seed: RootSeed, invariants: Vec<InvariantResult>) -> RunReport {
    RunReport { seed, invariants, wall_clock: Duration::ZERO, failures: Vec::new() }
}

#[test]
fn a_twin_mismatch_turns_the_scenario_into_a_twin_mismatch_failure_and_exit_status_one() {
    let seed = RootSeed::new(9);
    let report = report_of(seed, vec![passing_result("scenario-a", digest(1))]);
    let mismatch = TwinMismatch {
        invariant: "scenario-a".to_owned(),
        index: 4,
        first: Some("t=1ns scenario x: a".to_owned()),
        second: None,
    };
    let run = SeedRun::new(seed, report, std::slice::from_ref(&mismatch));

    assert_eq!(run.failures.len(), 1);
    let failure = &run.failures[0];
    assert_eq!(failure.kind.as_str(), "twin-mismatch");
    assert_eq!(failure.invariant.as_deref(), Some("scenario-a"));
    assert_eq!(failure.seed, Some(seed));
    assert_eq!(failure.cause, format!("twin-mismatch: {mismatch}"));
    assert_eq!(failure.reproduce, "cargo dst --seed 9 --only scenario-a");
    assert_eq!(run.report.invariants[0].status, InvariantStatus::Fail);

    let outcome = Outcome {
        mode: Mode::Single(seed),
        seeds_run: 1,
        failures: run.failures.clone(),
        runs: vec![run],
        distinct_traces: None,
        quint: None,
        wall_clock: Duration::ZERO,
    };
    assert_eq!(exit_status(&outcome), 1);
}

#[test]
fn thirty_two_identical_semantic_digests_yield_an_insensitive_failure_and_exit_status_one() {
    let root = RootSeed::new(5);
    let runs: Vec<SeedRun> = (0..32)
        .map(|i| {
            let seed = RootSeed::sweep_seed(root, i);
            let report = report_of(seed, vec![passing_result("scenario-a", digest(7))]);
            SeedRun::new(seed, report, &[])
        })
        .collect();

    let (distinct, failures) = gate_of(root, &runs);

    assert_eq!(distinct.get("scenario-a"), Some(&1));
    assert_eq!(failures.len(), 1);
    let failure = &failures[0];
    assert_eq!(failure.kind.as_str(), "insensitive");
    assert_eq!(failure.invariant.as_deref(), Some("scenario-a"));
    assert_eq!(failure.seed, Some(root));
    assert_eq!(failure.host, "host-a");
    assert!(failure.cause.starts_with("insensitive: 32 seeds"), "{}", failure.cause);
    assert_eq!(failure.reproduce, "cargo dst --seeds 32 --only scenario-a");

    let outcome = Outcome {
        mode: Mode::Sweep(root),
        seeds_run: runs.len(),
        runs,
        failures,
        distinct_traces: Some(distinct),
        quint: None,
        wall_clock: Duration::ZERO,
    };
    assert_eq!(exit_status(&outcome), 1);
}

#[test]
fn distinct_semantic_digests_over_a_sweep_are_not_insensitive() {
    let root = RootSeed::new(5);
    let runs: Vec<SeedRun> = (0..32_u8)
        .map(|i| {
            let seed = RootSeed::sweep_seed(root, u64::from(i));
            let report = report_of(seed, vec![passing_result("scenario-a", digest(i))]);
            SeedRun::new(seed, report, &[])
        })
        .collect();
    let (distinct, failures) = gate_of(root, &runs);
    assert_eq!(distinct.get("scenario-a"), Some(&32));
    assert!(failures.is_empty());
}

#[test]
fn fresh_seed_produces_distinct_values_across_calls() {
    let a = fresh_seed();
    let b = fresh_seed();
    // The probability of a 64-bit collision from `OsRng` is 2^-64 —
    // a flake here is signalling a mutation that pinned the seed to
    // a constant, not a real RNG collision.
    assert_ne!(a, b, "fresh_seed must sample OS entropy, not return a constant");
}

#[test]
fn git_sha_is_non_empty_or_unknown_sentinel() {
    let sha = git_sha();
    assert!(!sha.is_empty(), "git_sha must never return an empty string");
    // Accept either a hex-ish short SHA (git available) or the
    // fallback sentinel. A mutation to a fixed non-sentinel string
    // (e.g. "xyzzy") will fail both branches.
    assert!(
        sha == "unknown" || sha.chars().all(|c| c.is_ascii_hexdigit()),
        "git_sha must look like a git short-SHA or the 'unknown' sentinel; got {sha:?}"
    );
}

#[test]
fn toolchain_looks_like_rustc_version_or_unknown_sentinel() {
    let tc = toolchain();
    assert!(!tc.is_empty(), "toolchain must never return an empty string");
    assert!(
        tc.contains("rustc") || tc == "unknown",
        "toolchain must contain 'rustc' or be the 'unknown' sentinel; got {tc:?}"
    );
}

#[test]
fn dst_artifact_dir_ends_in_dst() {
    let dir = dst_artifact_dir();
    assert_eq!(
        dir.file_name().and_then(|s| s.to_str()),
        Some("dst"),
        "artifact directory must end in 'dst' per ADR-0006; got {dir:?}"
    );
}

#[test]
fn write_artifacts_writes_log_and_summary_on_green_run() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // Point CARGO_TARGET_DIR at our tempdir so the artifacts land
    // under tmp/dst/.
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);

    let report = RunReport {
        seed: RootSeed::new(1234),
        invariants: vec![overdrive_sim::InvariantResult {
            name: "sim-observation-lww-converges".to_owned(),
            status: InvariantStatus::Pass,
            tick: 100,
            host: "host-0".to_owned(),
            cause: None,
            trace_digest: "0".repeat(64).parse().expect("64 hex digits"),
            semantic_digest: "0".repeat(64).parse().expect("64 hex digits"),
            spec_trace: None,
        }],
        wall_clock: std::time::Duration::from_millis(5),
        failures: Vec::new(),
    };
    write_artifacts(&outcome_of(report)).expect("write_artifacts");
    drop(guard);

    let log_path = tmp.path().join("dst").join("output.log");
    let summary_path = tmp.path().join("dst").join("summary.json");
    assert!(log_path.is_file());
    assert!(summary_path.is_file());

    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.starts_with("seed: 1234"), "log line 1 must name the seed; got {log}");
    assert!(log.contains("sim-observation-lww-converges"));
    assert!(log.contains("1 invariants passed"));

    let summary: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&summary_path).unwrap()).unwrap();
    assert_eq!(summary["seed"].as_u64(), Some(1234));
    assert_eq!(summary["invariants"][0]["name"].as_str(), Some("sim-observation-lww-converges"));
    assert_eq!(summary["invariants"][0]["status"].as_str(), Some("pass"));
    assert_eq!(summary["failures"].as_array().map(Vec::len), Some(0));
}

#[test]
fn write_artifacts_records_failures_on_red_run() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);

    let report = RunReport {
        seed: RootSeed::new(9),
        invariants: vec![overdrive_sim::InvariantResult {
            name: "sim-observation-lww-converges".to_owned(),
            status: InvariantStatus::Fail,
            tick: 42,
            host: "host-1".to_owned(),
            cause: Some("two leaders".to_owned()),
            trace_digest: "0".repeat(64).parse().expect("64 hex digits"),
            semantic_digest: "0".repeat(64).parse().expect("64 hex digits"),
            spec_trace: None,
        }],
        wall_clock: std::time::Duration::from_millis(5),
        failures: vec![overdrive_sim::Failure {
            invariant: "sim-observation-lww-converges".to_owned(),
            tick: 42,
            host: "host-1".to_owned(),
            cause: "two leaders".to_owned(),
        }],
    };
    write_artifacts(&outcome_of(report)).expect("write_artifacts");
    drop(guard);

    let log_path = tmp.path().join("dst").join("output.log");
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        log.contains("FAILED") && log.contains("two leaders"),
        "failure log must name FAILED and cause; got {log}"
    );

    let summary: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(tmp.path().join("dst").join("summary.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(summary["failures"].as_array().map(Vec::len), Some(1));
    assert_eq!(summary["failures"][0]["invariant"].as_str(), Some("sim-observation-lww-converges"));
    assert_eq!(summary["failures"][0]["cause"].as_str(), Some("two leaders"));
}

const CLUSTER: &str = "sim-observation-lww-converges";

fn cluster() -> Invariant {
    CLUSTER.parse().expect("a catalogue scenario")
}

fn logging_console(path: &Path) -> Console {
    Console { log: Some(std::fs::File::create(path).expect("create the log")) }
}

/// A planned schedule for `scenario`, stored at `path`.
fn write_planned(path: &Path, scenario: Invariant, seed: u64) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("create the directory");
    overdrive_sim::Harness::plan(RootSeed::new(seed), scenario).write(path).expect("plans");
}

/// A cluster schedule whose writes name a peer the cluster does not have: it parses, and its
/// replay fails the scenario's own check.
fn write_ghost_writer_entry(path: &Path, seed: u64) {
    write_planned(path, cluster(), seed);
    let text = std::fs::read_to_string(path).expect("read the plan");
    let edited: Vec<String> = text
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("writer = ") {
                "writer = \"ghost\"".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert_ne!(edited.join("\n"), text.trim_end(), "the plan has write rows to edit");
    std::fs::write(path, edited.join("\n")).expect("write the edited plan");
}

/// Criterion: `--only` restricts the corpus walk: an entry in another scenario's directory is
/// not replayed (here it would fail if it were).
#[test]
fn the_only_restriction_replays_just_that_scenarios_corpus_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corpus = dir.path().join("corpus");
    let kept = cluster();
    let good = corpus.join(kept.as_canonical()).join("21.toml");
    write_planned(&good, kept, 21);
    let other = *Invariant::ALL.iter().find(|inv| **inv != kept).expect("a second scenario");
    let skipped = corpus.join(other.as_canonical()).join("bad.toml");
    std::fs::create_dir_all(skipped.parent().expect("a parent")).expect("create");
    std::fs::write(&skipped, "invariant = [unterminated").expect("write the entry");
    let log_path = dir.path().join("output.log");
    let mut console = logging_console(&log_path);

    let failures = replay_corpus(&corpus, Some(kept), &mut console, &mut Validation::off());

    let log = std::fs::read_to_string(&log_path).expect("read the log");
    assert!(failures.is_empty(), "{failures:?}");
    assert!(log.contains(&format!("corpus: {} ok", good.display())), "{log}");
    assert!(!log.contains(&skipped.display().to_string()), "{log}");
}

/// Criterion: an entry whose scenario is not its directory's is a `corpus` failure.
#[test]
fn an_entry_outside_its_scenarios_directory_is_a_corpus_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corpus = dir.path().join("corpus");
    let entry = corpus.join(cluster().as_canonical()).join("misplaced.toml");
    let selected: Invariant = "write-through-ordering".parse().expect("a catalogue scenario");
    write_planned(&entry, selected, 21);
    let mut console = logging_console(&dir.path().join("output.log"));

    let failures = replay_corpus(&corpus, None, &mut console, &mut Validation::off());

    assert_eq!(failures.len(), 1, "{failures:?}");
    let failure = &failures[0];
    assert_eq!(failure.kind.as_str(), "corpus");
    assert_eq!(failure.invariant.as_deref(), Some(selected.as_canonical()));
    assert!(
        failure.cause.contains(&format!("sits in the directory of {CLUSTER}")),
        "{}",
        failure.cause
    );
    assert_eq!(failure.reproduce, format!("cargo dst --replay {}", entry.display()));
}

/// Criterion: an entry whose scenario check fails is a `corpus` failure that reproduces by
/// replaying the entry.
#[test]
fn a_failing_corpus_entry_is_a_corpus_failure_that_reproduces_by_its_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corpus = dir.path().join("corpus");
    let entry = corpus.join(CLUSTER).join("ghost.toml");
    write_ghost_writer_entry(&entry, 21);
    let mut console = logging_console(&dir.path().join("output.log"));

    let failures = replay_corpus(&corpus, None, &mut console, &mut Validation::off());

    assert_eq!(failures.len(), 1, "{failures:?}");
    let failure = &failures[0];
    assert_eq!(failure.kind.as_str(), "corpus");
    assert_eq!(failure.seed, Some(RootSeed::new(21)));
    assert_eq!(failure.invariant.as_deref(), Some(CLUSTER));
    assert!(failure.cause.contains("ghost"), "{}", failure.cause);
    assert_eq!(failure.reproduce, format!("cargo dst --replay {}", entry.display()));
}

/// Criterion: every failure of a replayed file reproduces by replaying that file, whatever
/// the failure's kind.
#[test]
fn a_failed_replay_reproduces_by_replaying_its_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("ghost.toml");
    write_ghost_writer_entry(&file, 21);

    let outcome = run_replay(
        &file,
        ScheduleFile::read(&file),
        Instant::now(),
        &mut Console::stdout_only(),
        &mut Validation::off(),
    );

    assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
    let failure = &outcome.failures[0];
    assert_eq!(failure.kind.as_str(), "invariant");
    assert_eq!(failure.seed, Some(RootSeed::new(21)), "the file's own seed");
    assert_eq!(failure.invariant.as_deref(), Some(CLUSTER));
    assert_eq!(failure.reproduce, format!("cargo dst --replay {}", file.display()));
    assert_eq!(exit_status(&outcome), 1);
}

/// Criterion: a replayed file that never parsed has no seed: the record, the failure block and
/// `summary.json` say so (`null`, `none`) instead of naming a made-up seed.
#[test]
fn a_replayed_file_that_never_parsed_has_no_seed_anywhere() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);
    let file = tmp.path().join("garbage.toml");
    std::fs::write(&file, "invariant = [unterminated").expect("write the file");

    let outcome = run_replay(
        &file,
        ScheduleFile::read(&file),
        Instant::now(),
        &mut Console::stdout_only(),
        &mut Validation::off(),
    );
    write_artifacts(&outcome).expect("write_artifacts");
    drop(guard);

    assert_eq!(outcome.failures.len(), 1, "{:?}", outcome.failures);
    let failure = &outcome.failures[0];
    assert_eq!(failure.kind.as_str(), "schedule-file");
    assert_eq!(failure.seed, None);
    assert!(
        failure_block_lines(failure).contains(&"  seed       = none".to_owned()),
        "{:?}",
        failure_block_lines(failure)
    );
    let log = std::fs::read_to_string(tmp.path().join("dst").join(LOG_FILE)).expect("log");
    assert!(log.contains("seed=none"), "{log}");
    let summary: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(tmp.path().join("dst").join("summary.json")).expect("read"),
    )
    .expect("json");
    assert!(summary["seed"].is_null(), "{summary}");
    assert!(summary["failures"][0]["seed"].is_null(), "{summary}");
}

/// Criterion: a corpus root that is absent is an empty corpus; any other error reading the root
/// (here: the root is a file) is a `schedule-file` failure naming it, reproduced by the sweep
/// that walks the corpus.
#[test]
fn only_an_absent_corpus_root_is_an_empty_corpus() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut console = logging_console(&dir.path().join("output.log"));

    let absent =
        replay_corpus(&dir.path().join("absent"), None, &mut console, &mut Validation::off());
    assert!(absent.is_empty(), "{absent:?}");

    let root = dir.path().join("not-a-directory");
    std::fs::write(&root, "a file").expect("write the file");
    let failures = replay_corpus(&root, None, &mut console, &mut Validation::off());
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].kind.as_str(), "schedule-file");
    assert!(failures[0].cause.contains(&root.display().to_string()), "{}", failures[0].cause);
}

/// Criterion: a structural corpus failure (a file or an unknown directory at the corpus root)
/// is reproduced by the sweep that walks the corpus, not by replaying its path.
#[test]
fn a_structural_corpus_failure_reproduces_by_the_corpus_sweep() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corpus = dir.path().join("corpus");
    std::fs::create_dir_all(corpus.join("not-a-scenario")).expect("create the directory");
    std::fs::write(corpus.join("stray.toml"), "x = 1").expect("write the file");
    let mut console = logging_console(&dir.path().join("output.log"));

    let failures = replay_corpus(&corpus, None, &mut console, &mut Validation::off());

    assert_eq!(failures.len(), 2, "{failures:?}");
    for failure in &failures {
        assert_eq!(failure.kind.as_str(), "schedule-file");
        assert_eq!(failure.reproduce, "cargo dst --seeds 1");
    }
    assert!(failures[0].cause.contains("not-a-scenario"), "{}", failures[0].cause);
    assert!(failures[1].cause.contains("stray.toml"), "{}", failures[1].cause);
}

/// Criterion: a failure-file write error does not lose the artifacts: the summary and the log
/// are written, and the error is a failure of its own.
#[test]
fn a_failure_file_write_error_is_its_own_failure_and_the_summary_is_still_written() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);
    let dst = tmp.path().join("dst");
    std::fs::create_dir_all(&dst).expect("create the artifact directory");
    std::fs::write(dst.join(FAILURES_DIR), "a file where the directory belongs")
        .expect("block the failures directory");
    let mut outcome = outcome_of(failed_cluster_report(RootSeed::new(9)));

    let finished = finish(&mut outcome, Instant::now(), Console::stdout_only(), None);
    drop(guard);

    assert!(finished.is_ok(), "{finished:?}");
    assert_eq!(exit_status(&outcome), 1);
    let summary: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dst.join("summary.json")).expect("summary.json is written"),
    )
    .expect("json");
    assert!(dst.join(LOG_FILE).is_file(), "output.log is written");
    let failures = summary["failures"].as_array().expect("failures");
    assert_eq!(failures.len(), 2, "{summary}");
    assert_eq!(failures[0]["kind"].as_str(), Some("invariant"));
    assert!(failures[0].get("schedule").is_none(), "no failure file was written");
    assert_eq!(failures[1]["kind"].as_str(), Some("schedule-file"));
    assert!(
        failures[1]["cause"].as_str().is_some_and(|cause| cause.contains(FAILURES_DIR)),
        "{summary}"
    );
    assert!(failures[1].get("schedule").is_none());
}

/// The rows of the schedule stored at `path`, in file order.
fn rows_of(path: &Path) -> Vec<toml::Value> {
    let table: toml::Table = std::fs::read_to_string(path)
        .expect("read the schedule")
        .parse()
        .expect("a schedule is toml");
    table["row"].as_array().expect("a schedule has rows").clone()
}

fn op_of(row: &toml::Value) -> &str {
    row["op"].as_str().expect("every row names its op")
}

fn failed_cluster_report(seed: RootSeed) -> RunReport {
    let mut result = passing_result(CLUSTER, digest(1));
    result.status = InvariantStatus::Fail;
    let mut report = report_of(seed, vec![result]);
    report.failures = vec![overdrive_sim::Failure {
        invariant: CLUSTER.to_owned(),
        tick: 3,
        host: "host-a".to_owned(),
        cause: "ghost writer".to_owned(),
    }];
    report
}

/// Criterion: a failing seed writes its shrunk schedule, with the original seed, to the
/// failure path; the block names the file; the file holds exactly the rows the failure needs and
/// the heal row, and still fails on replay.
#[test]
fn a_failing_seed_writes_its_shrunk_schedule_with_the_original_seed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);
    let full = tmp.path().join("full.toml");
    write_ghost_writer_entry(&full, 9);
    let mut outcome = outcome_of(failed_cluster_report(RootSeed::new(9)));

    write_failure_files(&mut outcome, |_, _| ScheduleFile::read(&full).expect("reads"), None);
    drop(guard);

    let written = tmp.path().join("dst").join(FAILURES_DIR).join(format!("{CLUSTER}-9.toml"));
    let failure = &outcome.failures[0];
    assert_eq!(failure.schedule.as_deref(), Some(written.as_path()));
    assert!(
        failure_block_lines(failure)
            .iter()
            .any(|line| line.contains(&format!("failure_file = {}", written.display())))
    );
    // Every write row names the absent peer, so one write row is enough to fail the check;
    // greedy removal in schedule order drops each write while another remains, so the last
    // write row is the one kept, followed by the heal row that is never removed.
    let full_rows = rows_of(&full);
    let ops: Vec<&str> = full_rows.iter().map(op_of).collect();
    assert!(ops.iter().filter(|op| **op == "write").count() > 1, "the plan has many writes");
    let last_write = full_rows.iter().rfind(|row| op_of(row) == "write").expect("a write row");
    let heal = full_rows.iter().find(|row| op_of(row) == "heal").expect("a heal row");
    assert_eq!(
        rows_of(&written),
        vec![last_write.clone(), heal.clone()],
        "the failure file holds the last write row and the heal row, from {ops:?}"
    );
    let text = std::fs::read_to_string(&written).expect("read the failure file");
    assert!(text.lines().any(|line| line == "seed = \"9\""), "original seed kept:\n{text}");
    let shrunk = ScheduleFile::read(&written).expect("the failure file parses");
    let report = execute_replay(&shrunk).expect("replays");
    assert!(report.failures.iter().any(|f| f.invariant == CLUSTER), "{report:?}");
}

/// Criterion: a twin mismatch has no schedule to shrink and writes no file.
#[test]
fn a_twin_mismatch_writes_no_failure_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let guard = EnvGuard::set(&[("CARGO_TARGET_DIR", tmp.path().into())]);
    let seed = RootSeed::new(9);
    let mismatch = TwinMismatch {
        invariant: CLUSTER.to_owned(),
        index: 4,
        first: Some("t=1ns scenario x: a".to_owned()),
        second: None,
    };
    let run = SeedRun::new(
        seed,
        report_of(seed, vec![passing_result(CLUSTER, digest(1))]),
        std::slice::from_ref(&mismatch),
    );
    let mut outcome = Outcome {
        mode: Mode::Single(seed),
        seeds_run: 1,
        failures: run.failures.clone(),
        runs: vec![run],
        distinct_traces: None,
        quint: None,
        wall_clock: Duration::ZERO,
    };

    write_failure_files(&mut outcome, |_, _| unreachable!("a twin mismatch has no plan"), None);
    drop(guard);

    assert!(!tmp.path().join("dst").join(FAILURES_DIR).exists());
    assert!(outcome.failures[0].schedule.is_none());
}

/// Criterion: `--validate-every N` validates the trace of every Nth fresh seed, starting
/// with the first; `0` validates none.
#[test]
fn validation_is_scheduled_on_every_nth_fresh_seed_and_off_at_zero() {
    for index in 0..8 {
        assert!(!validates_fresh_seed(0, index), "0 turns validation off (index {index})");
        assert!(validates_fresh_seed(1, index), "1 validates every seed (index {index})");
    }
    let scheduled: Vec<u64> = (0..10).filter(|index| validates_fresh_seed(3, *index)).collect();
    assert_eq!(scheduled, vec![0, 3, 6, 9]);
}

/// Criterion: for any `N >= 1` a corpus entry or replayed file with a spec is always
/// validated; `0` validates none.
#[test]
fn a_stored_schedule_is_validated_for_every_n_but_zero() {
    assert!(!validates_stored_schedule(0));
    for every in [1, 2, 7, 1000] {
        assert!(validates_stored_schedule(every), "every = {every}");
    }
}

/// Criterion (ADR-0399): when the original failure is a Quint rejection, a shrink candidate
/// counts as still failing only if its replay is `Some(Ok(run))` and Quint still rejects
/// that run; a candidate that is `None` or `Some(Err(NotValidated))` is not a failure and
/// never reaches Quint.
#[test]
fn a_quint_rejection_shrink_candidate_stands_only_with_a_spec_run_that_quint_still_rejects() {
    use overdrive_sim::{ClaimRead, NotValidated, SpecRun, SpecStep, VolumeEffect};
    use quint::verdict::Verdict;

    let run = SpecRun::derive(vec![SpecStep {
        effects: vec![VolumeEffect::Declared],
        state: ClaimRead::NotFound,
    }])
    .expect("a declared volume derives");
    let valid: Result<SpecRun, NotValidated> = Ok(run);
    let rejected = || Verdict::Rejected { detail: "Expect condition does not hold true".into() };

    assert!(quint_still_rejects(Some(&valid), |_| rejected()));
    assert!(!quint_still_rejects(Some(&valid), |_| Verdict::Pass));
    assert!(
        !quint_still_rejects(Some(&valid), |_| Verdict::ToolError { detail: "boom".into() }),
        "a tool error is not a rejection"
    );
    let off_spec: Result<SpecRun, NotValidated> =
        Err(NotValidated("an action argument is above the spec's ordinal bound"));
    assert!(
        !quint_still_rejects(Some(&off_spec), |_| unreachable!(
            "a candidate the library did not validate is not sent to Quint"
        )),
        "Some(Err(NotValidated)) is not a failure"
    );
    assert!(!quint_still_rejects(None, |_| unreachable!(
        "a candidate with no spec run is not sent to Quint"
    )));
}

/// Criterion: a Quint rejection, a Quint tool error and a refusal are DST failures: exit
/// status 1, each under its own `summary.json` kind.
#[test]
fn quint_rejected_quint_error_and_refused_failures_exit_one_under_their_own_kind() {
    let kinds = [
        (FailureKind::QuintRejected, "quint-rejected"),
        (FailureKind::QuintError, "quint-error"),
        (FailureKind::Refused, "refused"),
    ];
    for (kind, name) in kinds {
        assert_eq!(kind.as_str(), name);
        let seed = RootSeed::new(4);
        let mut outcome =
            outcome_of(report_of(seed, vec![passing_result("scenario-a", digest(1))]));
        outcome.failures.push(FailureRecord::unplayed(
            kind,
            Some(seed),
            "cause".to_owned(),
            reproduce_seed(seed, None),
        ));
        assert_eq!(exit_status(&outcome), 1, "{name}");
        let summary = serde_json::to_value(build_summary(&outcome)).expect("serialises");
        assert_eq!(summary["failures"][0]["kind"], name);
    }
}

/// Criterion: `summary.json` gains `quint: {version, traces_validated, not_validated}`, absent when
/// no validation ran.
#[test]
fn summary_json_carries_the_quint_version_and_validated_count_only_when_validation_ran() {
    let seed = RootSeed::new(4);
    let mut outcome = outcome_of(report_of(seed, vec![passing_result("scenario-a", digest(1))]));

    let without = serde_json::to_value(build_summary(&outcome)).expect("serialises");
    assert!(without.get("quint").is_none(), "no validation, no quint field: {without}");

    outcome.quint = Some(QuintReport {
        version: "0.33.1".to_owned(),
        traces_validated: 3,
        not_validated: BTreeMap::from([("a row the spec has no action for".to_owned(), 2)]),
    });
    let with = serde_json::to_value(build_summary(&outcome)).expect("serialises");
    assert_eq!(
        with["quint"],
        serde_json::json!({
            "version": "0.33.1",
            "traces_validated": 3,
            "not_validated": { "a row the spec has no action for": 2 }
        })
    );

    outcome.quint = Some(QuintReport {
        version: "0.33.1".to_owned(),
        traces_validated: 3,
        not_validated: BTreeMap::new(),
    });
    let none_missing = serde_json::to_value(build_summary(&outcome)).expect("serialises");
    assert_eq!(
        none_missing["quint"]["not_validated"],
        serde_json::json!({}),
        "`not_validated` is an empty object, not absent, when every trace was validated"
    );
}

fn gateway() -> &'static SpecBinding {
    <GatewayEffect as SpecEffect>::BINDING
}

fn volume() -> &'static SpecBinding {
    <VolumeEffect as SpecEffect>::BINDING
}

/// Serialises env-var mutation across tests in this module — cargo
/// runs `#[test]` cases in parallel threads by default, which would
/// race two tests both setting `CARGO_TARGET_DIR` to different
/// values and reading back the written artifact. The guard's
/// `MutexGuard` is held for the lifetime of the `EnvGuard`, so the
/// env-var write, the subsequent artifact write, and the artifact
/// read all sit under the same critical section.
static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// RAII guard that sets environment variables and restores (or clears) them on drop, under the
/// module's environment lock. Scoped narrowly to these tests; real DST code reads through the
/// injected traits, not process env.
struct EnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    // Lock field ordering matters: declared last, dropped first per
    // Rust's field-drop order, so the env-var restore in
    // `Drop for EnvGuard` runs while still holding the lock.
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl EnvGuard {
    fn set(vars: &[(&'static str, std::ffi::OsString)]) -> Self {
        // Acquire the env-mutation lock *before* reading or writing
        // the env vars — a concurrent test might be mid-mutation.
        // `.unwrap_or_else(...)` tolerates poisoning: a previous
        // panicked test is still protected against interleaving,
        // the residual env-var state is restored by this guard
        // anyway, and failing here would cascade unrelated tests.
        let lock = ENV_MUTEX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = vars.iter().map(|(key, _)| (*key, std::env::var_os(key))).collect();
        for (key, value) in vars {
            // SAFETY: Rust 2024's set_var is unsafe because concurrent
            // getenv in other threads is UB. `ENV_MUTEX` serialises all
            // env-var mutation in this module's tests; real DST code
            // never touches process env (it reads through injected
            // traits). The lock is held until `drop` has restored the variables.
            unsafe { std::env::set_var(key, value) };
        }
        Self { saved, _lock: lock }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, prior) in self.saved.iter().rev() {
            // SAFETY: see `EnvGuard::set` — we still hold `_lock`.
            unsafe {
                match prior {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Streaming validation, sized by seed count (feature-delta § "Cadence" → "Streaming validation":
// a sweep ends once every selected trace has its verdict). Every test below that drives validation
// runs a stand-in `quint` found through `PATH`: the dst binary starts a process named `quint`, so the stand-in is the only
// testability boundary there is. It records when each `quint test` starts and ends, how many seed
// result lines `output.log` held at that moment, and what the module held, and it answers like
// `quint test` does (a recorded real output is in `tests/fixtures/quint/`).
// ---------------------------------------------------------------------------------------------

/// The stand-in `quint`. Knobs, all environment variables the test sets:
/// `FAKE_QUINT_LOG` (call log), `FAKE_QUINT_SEED_LOG` (the `output.log` whose result lines it
/// counts), `FAKE_QUINT_HOLD_SECS` (every chunk takes this long), `FAKE_QUINT_JITTER` (a chunk's
/// duration varies with its process id, so completion order differs from start order),
/// `FAKE_QUINT_REJECT_MOD` (a run whose text, run name excluded, hashes to a multiple of the value
/// is rejected: a verdict that depends on the trace alone) and `FAKE_QUINT_BREAK_RUNS` (a chunk of
/// exactly this many runs is a tool failure).
const STAND_IN_QUINT: &str = r#"#!/bin/sh
now() { date +%s%N; }
if [ "$1" = "--version" ]; then echo "0.33.1"; exit 0; fi
for file; do :; done
seed_lines() { n=$(grep -c '^invariant:' "$FAKE_QUINT_SEED_LOG" 2>/dev/null); echo "${n:-0}"; }
runs=$(grep -c '^  run trace_' "$file")
kind=chunk
if grep -q '\.expect(false)' "$file"; then kind=canary; fi
module=$(sed -n 's/^  import \([A-Za-z_0-9]*\)\..*/\1/p' "$file" | head -n 1)
vol=$(grep -c 't_Declare\|t_Wl\|t_Launch' "$file")
gw=$(grep -c 't_route_\|t_open_connection' "$file")
printf 'S %s %s %s %s %s %s %s %s\n' "$$" "$(now)" "$kind" "$runs" "$(seed_lines)" "$module" "$vol" "$gw" >> "$FAKE_QUINT_LOG"
finish() { printf 'E %s %s %s\n' "$$" "$(now)" "$(seed_lines)" >> "$FAKE_QUINT_LOG"; }
if [ "$kind" = canary ]; then
  printf '  m\n    ok trace_1 passed 1 test(s)\n    1) trace_2 failed after 1 test(s)\n\n  1) trace_2:\n       Error [QNT508]: Expect condition does not hold true\n'
  finish; exit 1
fi
if [ -n "$FAKE_QUINT_HOLD_SECS" ]; then sleep "$FAKE_QUINT_HOLD_SECS"; fi
if [ -n "$FAKE_QUINT_JITTER" ]; then sleep "0.$(( $$ % 4 ))"; fi
if [ -n "$FAKE_QUINT_BREAK_RUNS" ] && [ "$runs" = "$FAKE_QUINT_BREAK_RUNS" ]; then
  echo "fake quint: the tool failed"; finish; exit 2
fi
report=$(awk -v mod="${FAKE_QUINT_REJECT_MOD:-0}" '
BEGIN { for (i = 1; i < 256; i++) ord[sprintf("%c", i)] = i }
function add(text,   k) { for (k = 1; k <= length(text); k++) h = (h * 31 + ord[substr(text, k, 1)]) % 1000003 }
function close_run() {
  if (name == "") return
  if (mod > 0 && h % mod == 0) { nf++; bad[nf] = name } else { print "    ok " name " passed 1 test(s)" }
  name = ""
}
/^  run trace_[0-9]+ = / { close_run(); name = $2; h = 0; text = $0; sub(/^  run trace_[0-9]+ = /, "", text); add(text); next }
/^}/ { close_run(); next }
name != "" { add($0) }
END {
  close_run()
  for (i = 1; i <= nf; i++) print "    " i ") " bad[i] " failed after 1 test(s)"
  print ""
  for (i = 1; i <= nf; i++) { print "  " i ") " bad[i] ":"; print "       Error [QNT508]: Expect condition does not hold true" }
}' "$file")
printf '%s\n' "$report"
finish
case "$report" in *failed*) exit 1;; esac
exit 0
"#;

/// A scenario with a Quint spec whose every fresh seed derives one gateway run (measured: 100 of
/// 100 seeds derive; the volume scenarios derive for 7 to 26 of 100 and give the library's "a
/// schedule row the spec has no action for" for the rest).
const DERIVING_SCENARIO: &str = "gateway-application-generation-lifecycle-is-safe";

/// A scenario with a Quint spec of the volume binding.
const VOLUME_SCENARIO: &str = "volume-single-writer";

/// Seeds of the sweeps that must derive more than twenty runs of one binding: two full chunks of
/// 20 and a short chunk of 10 in the final drain.
const SWEEP_SEEDS: u64 = 50;

/// One `quint test` process the stand-in recorded.
#[derive(Debug, Clone)]
struct ChunkCall {
    started_ns: u128,
    ended_ns: Option<u128>,
    /// Runs the module declared.
    runs: usize,
    /// Result lines `output.log` held when the process started and when it ended.
    seed_lines_at_start: usize,
    seed_lines_at_end: usize,
    module: String,
    volume_actions: usize,
    gateway_actions: usize,
}

/// A `quint` on `PATH`, a target directory of its own and the knobs of the stand-in.
struct StandIn {
    bin: tempfile::TempDir,
    target: tempfile::TempDir,
    knobs: Vec<(&'static str, String)>,
}

impl StandIn {
    fn new(knobs: &[(&'static str, &str)]) -> Self {
        use std::os::unix::fs::PermissionsExt as _;

        let bin = tempfile::tempdir().expect("tempdir for the stand-in quint");
        let script = bin.path().join("quint");
        std::fs::write(&script, STAND_IN_QUINT).expect("write the stand-in quint");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("make the stand-in quint executable");
        let target = tempfile::tempdir().expect("tempdir for the target directory");
        let knobs = knobs.iter().map(|(key, value)| (*key, (*value).to_owned())).collect();
        Self { bin, target, knobs }
    }

    fn call_log(&self) -> std::path::PathBuf {
        self.bin.path().join("calls.log")
    }

    fn artifacts(&self) -> std::path::PathBuf {
        self.target.path().join("dst")
    }

    fn output_log(&self) -> std::path::PathBuf {
        self.artifacts().join(LOG_FILE)
    }

    /// `PATH` finds the stand-in first, the artifacts go under the stand-in's target directory.
    fn environment(&self) -> EnvGuard {
        let mut path = std::ffi::OsString::from(self.bin.path());
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let mut vars: Vec<(&'static str, std::ffi::OsString)> = vec![
            ("PATH", path),
            ("CARGO_TARGET_DIR", self.target.path().into()),
            ("FAKE_QUINT_LOG", self.call_log().into()),
            ("FAKE_QUINT_SEED_LOG", self.output_log().into()),
        ];
        vars.extend(self.knobs.iter().map(|(key, value)| (*key, value.into())));
        EnvGuard::set(&vars)
    }

    /// The startup probe over `bindings` against the stand-in.
    fn probe(&self, bindings: &[&'static SpecBinding]) -> quint::Quint {
        quint::Quint::probe(bindings, &self.artifacts()).expect("the stand-in passes the probe")
    }

    /// The log lines, in the order the processes wrote them.
    fn log_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.call_log())
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// The chunks (probe canaries excluded), in start order.
    fn chunks(&self) -> Vec<ChunkCall> {
        let mut open: BTreeMap<String, ChunkCall> = BTreeMap::new();
        let mut done: Vec<(usize, ChunkCall)> = Vec::new();
        let mut order = 0_usize;
        let mut starts: BTreeMap<String, usize> = BTreeMap::new();
        for line in self.log_lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["S", pid, ns, "chunk", runs, seeds, module, vol, gw] => {
                    starts.insert((*pid).to_owned(), order);
                    order += 1;
                    open.insert(
                        (*pid).to_owned(),
                        ChunkCall {
                            started_ns: ns.parse().expect("a nanosecond stamp"),
                            ended_ns: None,
                            runs: runs.parse().expect("a run count"),
                            seed_lines_at_start: seeds.parse().expect("a line count"),
                            seed_lines_at_end: 0,
                            module: (*module).to_owned(),
                            volume_actions: vol.parse().expect("a count"),
                            gateway_actions: gw.parse().expect("a count"),
                        },
                    );
                }
                ["E", pid, ns, seeds] => {
                    if let Some(mut call) = open.remove(*pid) {
                        call.ended_ns = Some(ns.parse().expect("a nanosecond stamp"));
                        call.seed_lines_at_end = seeds.parse().expect("a line count");
                        done.push((starts[*pid], call));
                    }
                }
                _ => {}
            }
        }
        done.extend(open.into_iter().map(|(pid, call)| (starts[&pid], call)));
        done.sort_by_key(|(order, _)| *order);
        done.into_iter().map(|(_, call)| call).collect()
    }

    /// The most chunks in flight at once, reading the log in the order it was written.
    fn peak_chunks_in_flight(&self) -> usize {
        let (mut now, mut peak) = (0_usize, 0_usize);
        let mut chunk_pids: BTreeSet<String> = BTreeSet::new();
        for line in self.log_lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["S", pid, _, "chunk", ..] => {
                    chunk_pids.insert((*pid).to_owned());
                    now += 1;
                    peak = peak.max(now);
                }
                ["E", pid, ..] if chunk_pids.contains(*pid) => now = now.saturating_sub(1),
                _ => {}
            }
        }
        peak
    }
}

/// The result lines (`invariant: …`) a log holds.
fn seed_lines_in(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .map_or(0, |text| text.lines().filter(|line| line.starts_with("invariant:")).count())
}

/// A run of the volume spec whose text depends on `n`: distinct runs for distinct `n`.
fn volume_run(n: usize) -> overdrive_sim::SpecRun {
    use overdrive_sim::{ClaimRead, SpecRun, SpecStep};

    let steps: Vec<SpecStep<VolumeEffect>> = (0..=(n % 3))
        .map(|step| SpecStep {
            effects: vec![
                VolumeEffect::Declared,
                VolumeEffect::LaunchBegun { alloc: u32::try_from((n / 3 + step) % 5 + 1).unwrap() },
            ],
            state: if step % 2 == 0 { ClaimRead::Free } else { ClaimRead::Held },
        })
        .collect();
    SpecRun::derive(steps).expect("a declared volume with launches derives")
}

/// A run of the gateway spec.
fn gateway_run() -> overdrive_sim::SpecRun {
    use overdrive_sim::{ApplicationStatusRead, SpecRun, SpecStep};

    SpecRun::derive(vec![SpecStep {
        effects: vec![GatewayEffect::RouteDeclared],
        state: ApplicationStatusRead { staged: None, current: None, draining: Vec::new() },
    }])
    .expect("a declared route derives")
}

/// A passing seed whose one scenario carries `trace`.
fn seed_with_trace(
    seed: u64,
    scenario: &str,
    trace: Result<overdrive_sim::SpecRun, overdrive_sim::NotValidated>,
) -> SeedRun {
    let mut result = passing_result(scenario, digest(1));
    result.spec_trace = Some(trace);
    let seed = RootSeed::new(seed);
    SeedRun::new(seed, report_of(seed, vec![result]), &[])
}

/// One failure as the report orders them: kind, seed, schedule path, scenario, reproduce line.
type ReportedFailure = (String, Option<u64>, Option<String>, Option<String>, String);

/// What one validation of offered traces reported, with what must not depend on `--jobs`, on the
/// order of completion or on which chunk carried a trace.
#[derive(Debug, PartialEq, Eq)]
struct Reported {
    /// `(kind, seed, schedule, invariant, reproduce)` per failure, in report order.
    failures: Vec<ReportedFailure>,
    /// The `quint …` console lines, in print order.
    lines: Vec<String>,
    traces_validated: usize,
    not_validated: BTreeMap<String, usize>,
}

/// Validate the traces `offer` hands to a fresh validation at `jobs`, and report what it said.
fn validate_offered(
    stand_in: &StandIn,
    jobs: usize,
    offer: impl FnOnce(&mut Validation<'_>),
) -> Reported {
    let quint = stand_in.probe(&[volume(), gateway()]);
    let mut validation = Validation::new(Some(&quint), 1, jobs);
    offer(&mut validation);
    let log = stand_in.artifacts().join("conclude.log");
    let mut console = logging_console(&log);
    let mut outcome =
        outcome_of(report_of(RootSeed::new(1), vec![passing_result("scenario-a", digest(1))]));
    validation.conclude(&mut outcome, &mut console);
    let lines = std::fs::read_to_string(&log)
        .expect("read the console log")
        .lines()
        .filter(|line| line.starts_with("quint"))
        .map(str::to_owned)
        .collect();
    let report = outcome.quint.clone().expect("validation ran, so the summary carries `quint`");
    Reported {
        failures: outcome
            .failures
            .iter()
            .map(|failure| {
                (
                    failure.kind.as_str().to_owned(),
                    failure.seed.map(RootSeed::get),
                    failure.schedule.as_ref().map(|path| path.display().to_string()),
                    failure.invariant.clone(),
                    failure.reproduce.clone(),
                )
            })
            .collect(),
        lines,
        traces_validated: report.traces_validated,
        not_validated: report.not_validated,
    }
}

/// Contract (feature-delta § "Streaming validation", "Hand-off"): a seed's derived trace is handed to validation as
/// soon as the seed is absorbed, so the first `quint test` chunk starts before the last seed of the
/// sweep finishes. Oracle: the number of seed result lines `output.log` held when the first chunk
/// started, recorded by the stand-in, against the seeds the sweep ran; `--jobs 1` leaves no seed in
/// flight beside a chunk. Fault stimulus: none; the sweep derives more than twenty volume runs.
/// Tier 3 (the binary's own sweep, a stand-in tool). `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_derived_trace_is_validated_while_the_sweep_is_still_running() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();
    let args = Args::parse_from([
        "dst",
        "--seeds",
        &SWEEP_SEEDS.to_string(),
        "--jobs",
        "1",
        "--only",
        DERIVING_SCENARIO,
    ]);

    let outcome = crate::run(&args).expect("the sweep runs");

    assert!(outcome.failures.is_empty(), "the stand-in judges every trace: {:?}", outcome.failures);
    let seeds = seed_lines_in(&stand_in.output_log());
    assert_eq!(seeds, usize::try_from(SWEEP_SEEDS).unwrap(), "one result line per seed");
    let chunks = stand_in.chunks();
    let first = chunks.first().expect("the sweep derives runs, so at least one chunk is validated");
    assert!(
        first.seed_lines_at_start < seeds,
        "no quint chunk started before the sweep ended: the first of {} chunks started with all \
         {seeds} seed lines printed",
        chunks.len()
    );
}

/// Contract (feature-delta § "Cadence" and § "Streaming validation", "Chunk formation"): a chunk holds at most 20 runs, all of one
/// binding; a full chunk of 20 goes out as soon as 20 runs of its binding are queued, and a shorter
/// chunk only in the final drain, once no more traces can arrive. Oracle: the run counts, modules
/// and actions of the chunks the stand-in saw, and the seed result lines printed when each
/// started. Tier 3. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_full_chunk_leaves_as_soon_as_twenty_runs_are_queued_and_a_short_one_only_in_the_final_drain() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();
    let args = Args::parse_from([
        "dst",
        "--seeds",
        &SWEEP_SEEDS.to_string(),
        "--jobs",
        "2",
        "--only",
        DERIVING_SCENARIO,
    ]);

    let outcome = crate::run(&args).expect("the sweep runs");

    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    let seeds = seed_lines_in(&stand_in.output_log());
    let chunks = stand_in.chunks();
    assert!(!chunks.is_empty(), "the sweep derives gateway runs");
    for chunk in &chunks {
        assert!(chunk.runs <= 20, "a chunk holds at most 20 runs; got {}", chunk.runs);
        assert_eq!(chunk.volume_actions, 0, "a gateway chunk holds no volume action");
        assert_eq!(chunk.module, chunks[0].module, "every chunk of one binding imports one module");
    }
    let total: usize = chunks.iter().map(|chunk| chunk.runs).sum();
    let short: Vec<&ChunkCall> = chunks.iter().filter(|chunk| chunk.runs < 20).collect();
    assert_eq!(
        chunks.len() - short.len(),
        total / 20,
        "{total} derived runs make {} full chunks, the rest one short chunk",
        total / 20
    );
    assert!(short.len() <= 1, "one binding leaves at most one short chunk; got {}", short.len());
    for chunk in short {
        assert_eq!(
            chunk.seed_lines_at_start, seeds,
            "a short chunk leaves only in the final drain, after the last seed"
        );
    }
    let early_full =
        chunks.iter().filter(|chunk| chunk.runs == 20 && chunk.seed_lines_at_start < seeds).count();
    assert!(
        early_full >= 1,
        "a full chunk of 20 must leave as soon as 20 runs are queued, before the sweep ends; \
         {} full chunks, none before the {seeds}th seed line",
        total / 20
    );
}

/// Contract (feature-delta § "Streaming validation", "One bound"): seeds in flight plus `quint test` processes in flight never
/// exceed `--jobs`. Oracle: the peak of chunks in flight, from the order the stand-in logged its
/// starts and ends, at `--jobs 1` and `--jobs 3`; at `--jobs 1` every chunk is held for a second, and
/// no seed is absorbed meanwhile beyond the seeds that were in flight when it started (at most two).
/// The seeds in flight are not observable from outside; a seed that ran beside the held chunk would
/// print its result line during the hold. Tier 3. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn seeds_and_quint_chunks_in_flight_never_exceed_jobs() {
    const SEEDS_IN_FLIGHT_AT_CHUNK_START: usize = 2;
    for jobs in [1_usize, 3] {
        let stand_in = StandIn::new(&[("FAKE_QUINT_HOLD_SECS", "1")]);
        let _env = stand_in.environment();
        let args = Args::parse_from([
            "dst",
            "--seeds",
            &SWEEP_SEEDS.to_string(),
            "--jobs",
            &jobs.to_string(),
            "--only",
            DERIVING_SCENARIO,
        ]);

        let outcome = crate::run(&args).expect("the sweep runs");

        assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
        let seeds = seed_lines_in(&stand_in.output_log());
        let chunks = stand_in.chunks();
        assert!(
            chunks.iter().any(|chunk| chunk.seed_lines_at_start < seeds),
            "a quint chunk must be in flight while seeds are still running (--jobs {jobs}); \
             {} chunks, every one started after the last of {seeds} seed lines",
            chunks.len()
        );
        assert!(
            stand_in.peak_chunks_in_flight() <= jobs,
            "--jobs {jobs}: {} chunks in flight at once",
            stand_in.peak_chunks_in_flight()
        );
        if jobs == 1 {
            for chunk in &chunks {
                let absorbed = chunk.seed_lines_at_end - chunk.seed_lines_at_start;
                assert!(
                    absorbed <= SEEDS_IN_FLIGHT_AT_CHUNK_START,
                    "--jobs 1 runs one unit at a time: {absorbed} seeds finished while a chunk \
                     was in flight"
                );
            }
        }
    }
}

/// Contract (feature-delta § "Streaming validation", "No deadline"; "Results"): every offered
/// trace is validated or has a library not-validated reason before the invocation ends, each
/// receives exactly one verdict, `quint.not_validated` counts each library reason and holds no
/// other, and the console prints one line per not-validated trace and a closing line counting every
/// reason. Oracle: the report, from fresh seeds, a replayed or corpus file and library reasons.
/// Tier 1 (offers into the validation queue, a stand-in tool). `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_full_drain_gives_every_queued_trace_one_verdict_and_counts_each_not_validated_reason() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();
    let reason = "an action argument is above the spec's ordinal bound";
    let file = std::path::PathBuf::from("/corpus/volume-single-writer/9.toml");

    let reported = validate_offered(&stand_in, 4, |validation| {
        for n in 0..23_u64 {
            let run = seed_with_trace(
                100 + n,
                VOLUME_SCENARIO,
                Ok(volume_run(usize::try_from(n).unwrap())),
            );
            validation.offer_seed(n, &run);
        }
        for n in 0..3_u64 {
            let run = seed_with_trace(
                200 + n,
                VOLUME_SCENARIO,
                Err(overdrive_sim::NotValidated(
                    "an action argument is above the spec's ordinal bound",
                )),
            );
            validation.offer_seed(23 + n, &run);
        }
        validation
            .offer_file(&file, &seed_with_trace(1, DERIVING_SCENARIO, Ok(gateway_run())).report);
    });

    assert_eq!(reported.traces_validated, 24, "every derived trace has a verdict");
    assert_eq!(
        reported.not_validated,
        BTreeMap::from([(reason.to_owned(), 3)]),
        "quint.not_validated must count every library not-validated reason and hold no other"
    );
    let not_validated_lines =
        reported.lines.iter().filter(|line| line.contains("not validated:")).count();
    assert_eq!(
        not_validated_lines, 3,
        "one `not validated: <reason>` line per not-validated trace"
    );
    assert_eq!(
        reported.lines.last().map(String::as_str),
        Some("quint 0.33.1: 24 validated, 3 not validated"),
        "the closing line counts every reason"
    );
    assert!(reported.failures.is_empty(), "{:?}", reported.failures);
}

/// Contract (feature-delta § "Streaming validation", "Results and determinism"): the same traces validated with `--jobs 1` and
/// `--jobs 8`, in a different order of completion and offered in a different order (so chunks hold
/// different runs), give the same verdict kind per `(origin, scenario)` key, the same console
/// lines, failure list and not-validated counts, ordered by key: files by path, then seeds by
/// `RootSeed` value, then scenario name. A rejected trace is rejected whichever chunk carries it.
/// Oracle: the report of three validations of one set of traces, a stand-in rejecting runs by their
/// text alone. Tier 1. `CONTRACT_SHAPE`: pure-function.
#[test]
fn verdicts_and_reports_do_not_depend_on_jobs_completion_order_or_the_chunk_that_carries_a_trace() {
    // (origin, trace) of every offered trace; seeds descend in value so offer order is not key
    // order, files descend by path.
    let off_spec = overdrive_sim::NotValidated("a row the spec has no action for");
    let offers: Vec<(
        Result<u64, std::path::PathBuf>,
        Result<overdrive_sim::SpecRun, overdrive_sim::NotValidated>,
    )> = {
        let mut offers = Vec::new();
        for n in 0..24_usize {
            offers.push((Ok(9_000 - 37 * n as u64), Ok(volume_run(n))));
        }
        for n in 0..4_usize {
            offers.push((Ok(8_000 - 11 * n as u64), Ok(gateway_run())));
        }
        for n in 0..3_u64 {
            offers.push((Ok(7_000 - 5 * n), Err(off_spec.clone())));
        }
        for (n, name) in ["c", "b", "a"].iter().enumerate() {
            let path = std::path::PathBuf::from(format!("/corpus/{VOLUME_SCENARIO}/{name}.toml"));
            offers.push((Err(path), Ok(volume_run(40 + n))));
        }
        offers
    };
    let offer_all = |order: &[usize]| {
        let offers = &offers;
        let order = order.to_vec();
        move |validation: &mut Validation<'_>| {
            for index in order {
                let (origin, trace) = &offers[index];
                match origin {
                    Ok(seed) => {
                        let run = seed_with_trace(*seed, VOLUME_SCENARIO, trace.clone());
                        validation.offer_seed(u64::try_from(index).unwrap(), &run);
                    }
                    Err(path) => {
                        let run = seed_with_trace(1, VOLUME_SCENARIO, trace.clone());
                        validation.offer_file(path, &run.report);
                    }
                }
            }
        }
    };
    let forward: Vec<usize> = (0..offers.len()).collect();
    let backward: Vec<usize> = forward.iter().rev().copied().collect();
    let stand_in = StandIn::new(&[("FAKE_QUINT_REJECT_MOD", "3"), ("FAKE_QUINT_JITTER", "1")]);
    let _env = stand_in.environment();

    let serial = validate_offered(&stand_in, 1, offer_all(&forward));
    let wide = validate_offered(&stand_in, 8, offer_all(&forward));
    let reshuffled = validate_offered(&stand_in, 8, offer_all(&backward));

    let rejected = serial.failures.iter().filter(|failure| failure.0 == "quint-rejected").count();
    assert!(
        (3..=offers.len() - 3).contains(&rejected),
        "the stand-in must reject some traces and judge others: {rejected} rejected"
    );
    let keys: Vec<(u8, String, u64)> = serial
        .failures
        .iter()
        .map(|failure| match (&failure.2, failure.1) {
            (Some(path), _) => (0, path.clone(), 0),
            (None, Some(seed)) => (1, String::new(), seed),
            (None, None) => (2, String::new(), 0),
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(
        keys, sorted,
        "the failure list must be ordered by key: files by path, then seeds by RootSeed value"
    );
    let line_seeds: Vec<u64> = serial
        .lines
        .iter()
        .filter_map(|line| line.split("seed=").nth(1))
        .filter_map(|rest| rest.split_whitespace().next()?.parse().ok())
        .collect();
    assert!(
        line_seeds.windows(2).all(|pair| pair[0] < pair[1]) && line_seeds.len() == 3,
        "the console lines must be ordered by key: files by path, then seeds by RootSeed value; \
         got {:?}",
        serial.lines
    );
    assert_eq!(serial, wide, "--jobs 1 and --jobs 8 report the same");
    assert_eq!(serial, reshuffled, "a rejected trace is rejected whichever chunk carries it");
    for chunk in stand_in.chunks() {
        assert!(
            chunk.volume_actions == 0 || chunk.gateway_actions == 0,
            "a chunk holds the runs of one binding, not both: {chunk:?}"
        );
        assert!(chunk.runs <= 20, "a chunk holds at most 20 runs: {chunk:?}");
    }
}

/// Contract (feature-delta § "Streaming validation", "Faults"): a `quint test` tool error is a tool error for every run of
/// that chunk only, attributed to no seed; the other chunks still produce their verdicts and the
/// worker goes on. Oracle: `Quint::validate_chunk` over a chunk the stand-in cannot judge and a
/// chunk it can; then a validation of 25 offered runs, the first chunk of 20 unjudgeable. (A panic in
/// a chunk worker has no seam: the stand-in cannot make the renderer or the spawn panic.) Tier 3.
/// `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_chunk_the_tool_cannot_judge_is_a_tool_error_for_its_own_runs_only() {
    let stand_in = StandIn::new(&[("FAKE_QUINT_BREAK_RUNS", "3")]);
    let env = stand_in.environment();
    let quint = stand_in.probe(&[volume()]);
    let runs: Vec<overdrive_sim::SpecRun> = (0..5).map(volume_run).collect();
    let broken: Vec<&overdrive_sim::SpecRun> = runs[..3].iter().collect();
    let sound: Vec<&overdrive_sim::SpecRun> = runs[3..].iter().collect();

    let judged_broken = quint.validate_chunk(&broken, false);
    let judged_sound = quint.validate_chunk(&sound, false);

    assert_eq!(judged_broken.len(), 3, "one verdict per run of the chunk");
    assert!(
        judged_broken.iter().all(|verdict| matches!(verdict, quint::Validation::ToolError(_))),
        "every run of the chunk the tool failed on is a tool error: {judged_broken:?}"
    );
    assert_eq!(
        judged_sound,
        vec![quint::Validation::Validated, quint::Validation::Validated],
        "the other chunk still produces its verdicts"
    );

    drop(env);
    let broken_twenty = StandIn::new(&[("FAKE_QUINT_BREAK_RUNS", "20")]);
    let _env_twenty = broken_twenty.environment();
    let reported = validate_offered(&broken_twenty, 2, |validation| {
        for n in 0..25_u64 {
            let run = seed_with_trace(
                300 + n,
                VOLUME_SCENARIO,
                Ok(volume_run(usize::try_from(n).unwrap())),
            );
            validation.offer_seed(n, &run);
        }
    });
    assert_eq!(
        reported.traces_validated, 5,
        "the chunk of 5 is judged though the chunk of 20 failed"
    );
    assert_eq!(reported.failures.len(), 1, "one tool error, deduplicated: {:?}", reported.failures);
    assert_eq!(reported.failures[0].0, "quint-error");
    assert_eq!(reported.failures[0].1, None, "a tool error is attributed to no seed");
}

// ---------------------------------------------------------------------------------------------
// Exploration sized by seed count: N seeds run whatever the host's speed (feature-delta
// § "`cargo dst` command surface" and § "Cadence" → "Streaming validation", "No deadline";
// Decision 21).
// ---------------------------------------------------------------------------------------------

/// Contract (feature-delta § "`cargo dst` command surface"): `--budget` does not exist. Whatever
/// its value, and beside any other flag, it is clap's unknown-argument usage error (exit status 2),
/// so the invocation never reaches `run` and no seed runs. Oracle: the parse result and its exit
/// code. Tier 1. `CONTRACT_SHAPE`: pure-function.
#[test]
fn a_budget_flag_is_clap_s_unknown_argument_error_and_no_seed_runs() {
    for argv in [
        vec!["dst", "--budget", "2h"],
        vec!["dst", "--budget", "45s"],
        vec!["dst", "--budget", "0s"],
        vec!["dst", "--budget", "not-a-duration"],
        vec!["dst", "--seeds", "5", "--budget", "2h"],
    ] {
        let err = Args::try_parse_from(&argv).expect_err(&format!(
            "`{}` must be rejected as an unknown argument",
            argv[1..].join(" ")
        ));
        assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument, "{argv:?}: {err}");
        assert_eq!(err.exit_code(), 2, "{argv:?}: a usage error exits 2");
    }
}

/// Contract (feature-delta § "`cargo dst` command surface"): the mode group is `seed | seeds |
/// replay`, mutually exclusive, and `--replay` also conflicts with `--only`; each alone parses.
/// Oracle: the parse result of each pair, a usage error (exit 2) for a conflict. Tier 1.
/// `CONTRACT_SHAPE`: pure-function.
#[test]
fn the_mode_flags_are_seed_seeds_and_replay_and_exclude_each_other() {
    for argv in [
        vec!["dst", "--seed", "1"],
        vec!["dst", "--seeds", "2"],
        vec!["dst", "--replay", "entry.toml"],
    ] {
        assert!(Args::try_parse_from(&argv).is_ok(), "{argv:?} parses alone");
    }
    for argv in [
        vec!["dst", "--seed", "1", "--seeds", "2"],
        vec!["dst", "--seed", "1", "--replay", "entry.toml"],
        vec!["dst", "--seeds", "2", "--replay", "entry.toml"],
        vec!["dst", "--replay", "entry.toml", "--only", "write-through-ordering"],
    ] {
        let err = Args::try_parse_from(&argv).expect_err("two modes, or a replay with --only");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict, "{argv:?}: {err}");
        assert_eq!(err.exit_code(), 2, "{argv:?}");
    }
}

/// A sweep of `seeds` fresh seeds of the gateway scenario through the binary's own `run`, against
/// the stand-in `quint`.
fn sweep_under(stand_in: &StandIn, seeds: u64, jobs: u64, every: u64) -> Outcome {
    let _env = stand_in.environment();
    let args = Args::parse_from([
        "dst",
        "--seeds",
        &seeds.to_string(),
        "--jobs",
        &jobs.to_string(),
        "--validate-every",
        &every.to_string(),
        "--only",
        DERIVING_SCENARIO,
    ]);
    crate::run(&args).expect("the sweep runs")
}

/// The `.toml` corpus entries of the gateway scenario: the stored traces every sweep replays and
/// validates beside its fresh seeds.
fn corpus_traces_of_the_gateway_scenario() -> usize {
    std::fs::read_dir(crate::corpus::corpus_root().join(DERIVING_SCENARIO)).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "toml"))
            .count()
    })
}

/// Contract (feature-delta § "`cargo dst` command surface", `--seeds`; § "Streaming validation",
/// "No deadline"): `--seeds N` explores exactly N fresh seeds, including N = 1, each named once, the
/// sweep root seed first on the log; with `--validate-every K` exactly the seeds with
/// `index % K == 0`, plus the corpus entries, are selected, and each selected trace has one verdict
/// before the invocation ends: `quint.traces_validated + sum(quint.not_validated)` equals the
/// number selected. Oracle: `Outcome` and `output.log` of the binary's own sweep against a stand-in
/// that validates every trace; one case per count and cadence. Tier 3 (the binary's own sweep).
/// `CONTRACT_SHAPE`: bounded-change.
#[test]
fn seeds_n_explores_exactly_n_fresh_seeds_and_every_selected_trace_has_one_verdict() {
    for (seeds, every) in [(1_u64, 1_u64), (7, 3), (21, 1)] {
        let stand_in = StandIn::new(&[]);

        let outcome = sweep_under(&stand_in, seeds, 2, every);

        assert!(outcome.failures.is_empty(), "N={seeds}: {:?}", outcome.failures);
        assert_eq!(outcome.seeds_run, usize::try_from(seeds).unwrap(), "N={seeds}: seeds run");
        let log = std::fs::read_to_string(stand_in.output_log()).expect("the output log");
        assert!(
            log.lines().next().is_some_and(|line| line.starts_with("sweep root seed: ")),
            "N={seeds}: the sweep root seed is the first line: {log}"
        );
        let named: BTreeSet<&str> = log
            .lines()
            .filter(|line| line.starts_with("invariant:"))
            .filter_map(|line| line.split_whitespace().find(|word| word.starts_with("seed=")))
            .collect();
        assert_eq!(
            named.len(),
            usize::try_from(seeds).unwrap(),
            "N={seeds}: every explored seed is named once and none twice"
        );
        let selected = (0..seeds).filter(|index| validates_fresh_seed(every, *index)).count()
            + corpus_traces_of_the_gateway_scenario();
        let report = outcome.quint.expect("validation ran");
        let reasons: usize = report.not_validated.values().sum();
        assert_eq!(
            report.traces_validated + reasons,
            selected,
            "N={seeds} every {every}: each selected trace has one verdict or one counted reason"
        );
        assert!(
            report.not_validated.is_empty(),
            "N={seeds}: the gateway scenario derives for every seed, so no trace is held back: \
             {:?}",
            report.not_validated
        );
    }
}

/// Contract (feature-delta § "Streaming validation", "No deadline"; criterion "No time bound"): no
/// deadline, timeout or elapsed-time comparison gates a seed or a chunk, so a stand-in `quint`
/// that holds every chunk for a second delays the invocation's end and changes no verdict and no
/// count. Oracle: the same sweep against a stand-in that answers at once and one that holds each
/// chunk 1 s; the seeds run, traces validated, not-validated reasons and failures are equal, every
/// held chunk's recorded duration is at least the hold, and the chunks of both are the same: every
/// full chunk holds 20 runs, the final drain the remainder (25 fresh traces and the corpus entries
/// make 20, then the rest). A recorded duration of the stand-in, not a timing assertion on a real
/// `quint`. Tier 3. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_quint_that_holds_a_chunk_delays_the_end_and_changes_no_verdict_or_count() {
    const SEEDS: u64 = 25;
    let prompt = StandIn::new(&[]);
    let held = StandIn::new(&[("FAKE_QUINT_HOLD_SECS", "1")]);

    let quick = sweep_under(&prompt, SEEDS, 2, 1);
    let slow = sweep_under(&held, SEEDS, 2, 1);

    assert!(quick.failures.is_empty() && slow.failures.is_empty(), "{:?}", slow.failures);
    assert_eq!(quick.seeds_run, slow.seeds_run, "the same seeds are explored");
    assert_eq!(slow.seeds_run, usize::try_from(SEEDS).unwrap());
    let (quick_report, slow_report) =
        (quick.quint.expect("validation ran"), slow.quint.expect("validation ran"));
    assert_eq!(
        (slow_report.traces_validated, &slow_report.not_validated),
        (quick_report.traces_validated, &quick_report.not_validated),
        "a held chunk changes no verdict and no count"
    );
    assert_eq!(
        slow_report.traces_validated,
        usize::try_from(SEEDS).unwrap() + corpus_traces_of_the_gateway_scenario(),
        "every selected trace is judged however long a chunk takes"
    );
    assert!(slow_report.not_validated.is_empty(), "{:?}", slow_report.not_validated);
    let total = usize::try_from(SEEDS).unwrap() + corpus_traces_of_the_gateway_scenario();
    let mut expected_sizes = vec![20; total / 20];
    if !total.is_multiple_of(20) {
        expected_sizes.push(total % 20);
    }
    for (name, stand_in) in [("prompt", &prompt), ("held", &held)] {
        let mut sizes: Vec<usize> = stand_in.chunks().iter().map(|chunk| chunk.runs).collect();
        sizes.sort_unstable();
        expected_sizes.sort_unstable();
        assert_eq!(
            sizes, expected_sizes,
            "the {name} sweep's chunks: full ones of 20, then a drain"
        );
    }
    let chunks = held.chunks();
    for chunk in &chunks {
        let held_for = chunk.ended_ns.expect("every chunk ran to completion") - chunk.started_ns;
        assert!(
            held_for >= 1_000_000_000,
            "the stand-in held the chunk for 1 s and the binary waited it out: {held_for} ns"
        );
    }
}

/// Contract (feature-delta § "Streaming validation", "Hand-off" and "No deadline"): the corpus
/// entries' traces are queued and judged like any other, in chunks of at most 20 runs of one
/// binding, a shorter chunk only in the drain, and each has its verdict. Oracle: 22 corpus-origin
/// traces of one binding offered to a validation, the stand-in sees a chunk of 20 and a chunk of
/// 2, every trace is validated, none is held back. Tier 1 (offers into the validation queue, a
/// stand-in tool). `CONTRACT_SHAPE`: bounded-change.
#[test]
fn twenty_two_corpus_traces_make_a_chunk_of_twenty_and_a_chunk_of_two_all_validated() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();

    let reported = validate_offered(&stand_in, 2, |validation| {
        for n in 0..22_u32 {
            let path = std::path::PathBuf::from(format!("/corpus/{DERIVING_SCENARIO}/{n}.toml"));
            let run = seed_with_trace(1, DERIVING_SCENARIO, Ok(gateway_run()));
            validation.offer_file(&path, &run.report);
        }
    });

    let mut runs: Vec<usize> = stand_in.chunks().iter().map(|chunk| chunk.runs).collect();
    runs.sort_unstable();
    assert_eq!(runs, vec![2, 20], "22 runs make a full chunk and a short one in the drain");
    assert_eq!(reported.traces_validated, 22, "every corpus trace has its verdict");
    assert!(reported.not_validated.is_empty(), "{:?}", reported.not_validated);
    assert!(reported.failures.is_empty(), "{:?}", reported.failures);
}

/// Contract (feature-delta § "Streaming validation", "Hand-off"): a sweep's corpus replay hands
/// each entry's trace to validation, so every corpus entry has exactly one verdict before the
/// invocation ends. Oracle: `sweep_with_corpus` over four planned corpus entries of one binding and
/// one fresh seed, with a real `Validation` against the stand-in `quint`: the stand-in judges five
/// runs in all (the entries and the fresh seed's trace), the report counts five verdicts and no
/// reason, and no failure arises. Tier 3. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_sweep_hands_each_corpus_entry_s_trace_to_validation_for_one_verdict() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();
    let corpus = stand_in.target.path().join("corpus");
    let scenario: Invariant = DERIVING_SCENARIO.parse().expect("a catalogue scenario");
    let entries = [11_u64, 12, 13, 14];
    for seed in entries {
        write_planned(&corpus.join(DERIVING_SCENARIO).join(format!("{seed}.toml")), scenario, seed);
    }
    let args =
        Args::parse_from(["dst", "--seeds", "1", "--jobs", "2", "--only", DERIVING_SCENARIO]);
    let quint = stand_in.probe(&[gateway()]);
    let mut validation = Validation::new(Some(&quint), 1, 2);
    let mut console = logging_console(&stand_in.target.path().join("sweep.log"));

    let mut outcome = sweep_with_corpus(
        &corpus,
        RootSeed::new(5),
        1,
        &args,
        Instant::now(),
        &mut console,
        &mut validation,
    );
    validation.conclude(&mut outcome, &mut console);

    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    let judged: usize = stand_in.chunks().iter().map(|chunk| chunk.runs).sum();
    assert_eq!(
        judged,
        entries.len() + 1,
        "the entries' traces and the fresh seed's reach the tool"
    );
    let report = outcome.quint.expect("validation ran");
    assert_eq!(report.traces_validated, entries.len() + 1, "each trace has one verdict");
    assert!(report.not_validated.is_empty(), "{:?}", report.not_validated);
}

/// Contract (feature-delta § "Streaming validation", "No deadline"): `--seed` and `--replay`
/// validate their one trace before the invocation ends, with one verdict and no reason of the
/// binary's own. Oracle: the report of `crate::run` over `--seed` and over `--replay` of a planned
/// file, against a stand-in that validates every trace. Tier 3. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn a_seed_and_a_replayed_file_each_validate_their_trace() {
    let stand_in = StandIn::new(&[]);
    let _env = stand_in.environment();
    let file = stand_in.target.path().join("replayed.toml");
    let scenario: Invariant = DERIVING_SCENARIO.parse().expect("a catalogue scenario");
    write_planned(&file, scenario, 21);
    let seed_args = Args::parse_from(["dst", "--seed", "7", "--only", DERIVING_SCENARIO]);
    let replay_args = Args::parse_from(["dst", "--replay", file.to_str().unwrap()]);

    for (entry, args) in [("--seed", seed_args), ("--replay", replay_args)] {
        let outcome = crate::run(&args).expect("the invocation runs");

        assert!(outcome.failures.is_empty(), "{entry}: {:?}", outcome.failures);
        let report = outcome.quint.expect("validation ran");
        assert_eq!(report.traces_validated, 1, "{entry}: the selected trace has its verdict");
        assert!(
            report.not_validated.is_empty(),
            "{entry}: nothing is not validated: {:?}",
            report.not_validated
        );
    }
}
