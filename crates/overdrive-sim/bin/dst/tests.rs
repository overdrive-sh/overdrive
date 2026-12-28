//! Unit tests of the `dst` binary's modules — what cargo-mutants uses to kill mutations in them.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use crate::cli::{Args, Limit, Mode, parse_budget};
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
use crate::validation::{
    Validation, validates_fresh_seed, validates_stored_schedule, validation_reserve,
};
use clap::Parser as _;
use color_eyre::eyre::Result;
use overdrive_sim::spec::SpecEffect;
use overdrive_sim::{
    GatewayEffect, Invariant, InvariantResult, InvariantStatus, RootSeed, RunReport, ScheduleFile,
    SpecBinding, TraceDigest, TwinMismatch, VolumeEffect,
};
use std::collections::BTreeMap;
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
        Limit::Count(1),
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
fn a_budget_always_admits_the_first_seed_and_stops_once_spent() {
    let limit = Limit::Budget(Duration::from_secs(2));
    assert!(limit.admits(0, Duration::from_secs(60)));
    assert!(limit.admits(5, Duration::from_millis(1999)));
    assert!(!limit.admits(5, Duration::from_secs(2)));
    assert!(Limit::Count(3).admits(2, Duration::from_secs(60)));
    assert!(!Limit::Count(3).admits(3, Duration::ZERO));
}

#[test]
fn budgets_parse_with_a_unit_and_reject_everything_else() {
    assert_eq!(parse_budget("45s"), Ok(Duration::from_secs(45)));
    assert_eq!(parse_budget("10m"), Ok(Duration::from_secs(600)));
    assert_eq!(parse_budget("2h"), Ok(Duration::from_secs(7200)));
    assert_eq!(parse_budget("500ms"), Ok(Duration::from_millis(500)));
    for bad in ["45", "s", "", "4x", "-3s"] {
        assert!(parse_budget(bad).is_err(), "{bad:?} must be rejected");
    }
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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());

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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());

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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());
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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());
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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());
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
    let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());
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

/// Criterion: `summary.json` gains `quint: {version, traces_validated}`, absent when no
/// validation ran.
#[test]
fn summary_json_carries_the_quint_version_and_validated_count_only_when_validation_ran() {
    let seed = RootSeed::new(4);
    let mut outcome = outcome_of(report_of(seed, vec![passing_result("scenario-a", digest(1))]));

    let without = serde_json::to_value(build_summary(&outcome)).expect("serialises");
    assert!(without.get("quint").is_none(), "no validation, no quint field: {without}");

    outcome.quint = Some(QuintReport { version: "0.33.1".to_owned(), traces_validated: 3 });
    let with = serde_json::to_value(build_summary(&outcome)).expect("serialises");
    assert_eq!(with["quint"], serde_json::json!({ "version": "0.33.1", "traces_validated": 3 }));
}

/// The wall one concurrent batch of `binding` is estimated to take: by contract the reserve for a
/// single derived run with one job is one batch of that binding (`QUINT_BATCH_WALL_ESTIMATE`).
fn batch_wall(binding: &'static SpecBinding) -> Duration {
    validation_reserve(&[(binding, 1)], 1)
}

fn gateway() -> &'static SpecBinding {
    <GatewayEffect as SpecEffect>::BINDING
}

fn volume() -> &'static SpecBinding {
    <VolumeEffect as SpecEffect>::BINDING
}

/// Criterion (Decision 12): each binding's batch wall estimate is the named constant from the
/// measured fits for a chunk of twenty runs: the gateway about 4.2 s, the volume about 8.5 s. The
/// two differ, and the volume's is the longer.
#[test]
fn each_binding_has_its_own_batch_wall_estimate_from_the_measured_fit() {
    let (gateway, volume) = (batch_wall(gateway()), batch_wall(volume()));

    assert!(
        (Duration::from_millis(4_000)..=Duration::from_millis(4_500)).contains(&gateway),
        "the gateway batch wall is about 4.2 s; got {gateway:?}"
    );
    assert!(
        (Duration::from_millis(8_000)..=Duration::from_millis(9_000)).contains(&volume),
        "the volume batch wall is about 8.5 s; got {volume:?}"
    );
}

/// Criterion (Decision 12): per binding the reserve is `ceil(chunks / jobs)` batches times the
/// binding's batch wall, with `chunks = ceil(derived / 20)`: below, at and above one batch, and
/// with one job. Nothing collected reserves nothing.
#[test]
fn a_binding_reserves_ceil_chunks_over_jobs_batches_of_its_batch_wall() {
    // (derived runs, jobs, expected concurrent batches)
    let cases: [(usize, usize, u32); 12] = [
        (0, 4, 0),
        (1, 4, 1),
        (20, 4, 1),
        (21, 4, 1),
        (80, 4, 1),
        (81, 4, 2),
        (160, 4, 2),
        (161, 4, 3),
        (21, 1, 2),
        (20, 1, 1),
        (100, 1, 5),
        (41, 64, 1),
    ];
    for binding in [gateway(), volume()] {
        for (derived, jobs, batches) in cases {
            assert_eq!(
                validation_reserve(&[(binding, derived)], jobs),
                batch_wall(binding) * batches,
                "{} derived runs of {} at --jobs {jobs} is {batches} batch(es)",
                derived,
                binding.owner
            );
        }
    }
}

/// Criterion (Decision 12): the reserve of several bindings is the sum of each binding's own
/// batches at its own batch wall, whatever order the counts are given in; a binding with no
/// collected derived run holds none.
#[test]
fn the_reserve_sums_each_bindings_batches_at_its_own_batch_wall() {
    let (gateway, volume) = (gateway(), volume());

    // gateway: 21 runs = 2 chunks = 1 batch at 4 jobs; volume: 81 runs = 5 chunks = 2 batches.
    let expected = batch_wall(gateway) + batch_wall(volume) * 2;
    assert_eq!(validation_reserve(&[(gateway, 21), (volume, 81)], 4), expected);
    assert_eq!(validation_reserve(&[(volume, 81), (gateway, 21)], 4), expected);

    // One job: gateway 2 batches, volume 5.
    assert_eq!(
        validation_reserve(&[(gateway, 21), (volume, 81)], 1),
        batch_wall(gateway) * 2 + batch_wall(volume) * 5
    );

    assert_eq!(
        validation_reserve(&[(gateway, 0), (volume, 21)], 4),
        batch_wall(volume),
        "a binding with no derived run reserves nothing"
    );
    assert_eq!(validation_reserve(&[], 4), Duration::ZERO);
}

/// Serialises env-var mutation across tests in this module — cargo
/// runs `#[test]` cases in parallel threads by default, which would
/// race two tests both setting `CARGO_TARGET_DIR` to different
/// values and reading back the written artifact. The guard's
/// `MutexGuard` is held for the lifetime of the `EnvGuard`, so the
/// env-var write, the subsequent artifact write, and the artifact
/// read all sit under the same critical section.
static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// RAII guard that restores (or clears) an env var on drop. Scoped
/// narrowly to these tests; real DST code reads through the
/// injected traits, not process env.
struct EnvGuard {
    key: &'static str,
    prior: Option<String>,
    // Lock field ordering matters: declared last, dropped first per
    // Rust's field-drop order, so the env-var restore in
    // `Drop for EnvGuard` runs while still holding the lock.
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        // Acquire the env-mutation lock *before* reading or writing
        // the env var — a concurrent test might be mid-mutation.
        // `.unwrap_or_else(...)` tolerates poisoning: a previous
        // panicked test is still protected against interleaving,
        // the residual env-var state is restored by this guard
        // anyway, and failing here would cascade unrelated tests.
        let lock = ENV_MUTEX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let prior = std::env::var(key).ok();
        // SAFETY: Rust 2024's set_var is unsafe because concurrent
        // getenv in other threads is UB. `ENV_MUTEX` serialises all
        // env-var mutation in this module's tests; real DST code
        // never touches process env (it reads through injected
        // traits). No other thread in this process reads
        // `CARGO_TARGET_DIR` concurrently.
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, prior, _lock: lock }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: see EnvGuard::set — we still hold `_lock`.
        unsafe {
            match &self.prior {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}
