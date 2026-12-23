#![allow(clippy::expect_used, clippy::unwrap_used)]
//! The `cargo dst` command surface (ADR-0397, ADR-0398): flags, stdout shape, exit status 0, 1 and
//! 2, and the artifacts under `$CARGO_TARGET_DIR/dst/`.
//!
//! Owner path: the `dst` binary (`CARGO_BIN_EXE_dst`), the real entry point behind `cargo dst`,
//! driven as a subprocess with its own target directory. Oracles: exit status, stdout and stderr
//! lines, `output.log` and `summary.json`. Evidence tier: layer-3 example-only; each sad path is a
//! named example (exit 1 and exit 2).
//!
//! Constraint (ADR-0402): every run either selects one scenario with no Quint spec (`--only`) or
//! passes `--validate-every 0`, so no test here reaches the `quint` spawn.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

use overdrive_sim::{Harness, Invariant, InvariantStatus, RootSeed, ScheduleFile};

/// A scenario with no Quint spec: its runs never reach the `quint` spawn.
const CLUSTER_SCENARIO: &str = "sim-observation-lww-converges";

fn dst_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_dst"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root")
        .to_path_buf()
}

fn run_dst(target: &Path, args: &[&str]) -> Output {
    Command::new(dst_bin())
        .args(args)
        .current_dir(workspace_root())
        .env("CARGO_TARGET_DIR", target)
        .output()
        .expect("the dst binary must be invokable")
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn summary(target: &Path) -> Value {
    let path = target.join("dst").join("summary.json");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("summary.json must exist at {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("summary.json must be valid JSON")
}

fn digest_in(line: &str) -> Option<String> {
    line.split(|c: char| c.is_whitespace() || c == '=' || c == ',')
        .find(|t| t.len() == 64 && t.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
        .map(str::to_owned)
}

fn result_lines<'a>(stdout: &'a str, scenario: &str) -> Vec<&'a str> {
    stdout.lines().filter(|line| line.contains(scenario)).collect()
}

/// Walking skeleton. A developer runs `cargo dst --seed 42` on one scenario and gets the seed on
/// the first line, the scenario's full trace digest on its result line, the same line in
/// `output.log`, and a `summary.json` that keeps every field CI parses. Fault stimulus: the
/// scenario's own swarm. CONTRACT_SHAPE: bounded-change (writes only under the target directory).
#[test]
fn walking_skeleton_a_developer_runs_one_seed_and_gets_a_trace_digest_per_scenario() {
    let target = tempfile::tempdir().expect("tempdir");

    let out = run_dst(target.path(), &["--seed", "42", "--only", CLUSTER_SCENARIO]);

    assert!(out.status.success(), "a passing seed exits 0; stderr:\n{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert_eq!(stdout.lines().next(), Some("seed: 42"), "the seed is printed first");
    let lines = result_lines(&stdout, CLUSTER_SCENARIO);
    let digest = lines
        .iter()
        .find_map(|line| digest_in(line))
        .expect("the result line must carry the scenario's full trace digest");

    let log = std::fs::read_to_string(target.path().join("dst/output.log")).expect("output.log");
    assert!(log.contains(&digest), "output.log mirrors stdout, digest included");
    let summary = summary(target.path());
    for field in ["seed", "git_sha", "toolchain", "invariants", "failures", "wall_clock_ms"] {
        assert!(summary.get(field).is_some(), "summary.json must keep `{field}`");
    }
    assert_eq!(summary["seed"].as_u64(), Some(42));
    assert_eq!(summary["invariants"][0]["name"].as_str(), Some(CLUSTER_SCENARIO));
    assert_eq!(summary["failures"].as_array().map(Vec::len), Some(0));
    assert!(summary.get("failing_invariant").is_none(), "a green run carries no failure fields");
}

/// Contract: `--seeds N` replays the corpus, then runs N fresh seeds from a fresh sweep root that
/// is printed first; every result line names its seed; `summary.json` carries `sweep_root_seed`,
/// `seeds_run` and `scenarios[].distinct_traces`. Oracle: stdout and summary.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn a_sweep_prints_its_root_seed_first_and_reports_the_traces_it_saw() {
    let target = tempfile::tempdir().expect("tempdir");

    let out = run_dst(target.path(), &["--seeds", "4", "--only", CLUSTER_SCENARIO]);

    assert!(out.status.success(), "a sweep of 4 seeds must pass; stderr:\n{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    let first = stdout.lines().next().expect("a first line");
    let root =
        first.strip_prefix("sweep root seed: ").expect("the sweep root seed is printed first");
    root.trim().parse::<u64>().expect("the sweep root seed is a decimal u64");

    let seed_lines = result_lines(&stdout, CLUSTER_SCENARIO);
    assert_eq!(seed_lines.len(), 4, "one result line per fresh seed; got {seed_lines:?}");
    assert!(
        seed_lines.iter().all(|line| line.contains("seed")),
        "every result line names its seed"
    );

    let summary = summary(target.path());
    assert_eq!(summary["seeds_run"].as_u64(), Some(4));
    assert_eq!(
        summary["sweep_root_seed"].to_string().trim_matches('"'),
        root.trim(),
        "summary.json records the sweep root seed"
    );
    let entry = summary["scenarios"]
        .as_array()
        .and_then(|all| all.iter().find(|s| s["name"] == CLUSTER_SCENARIO))
        .expect("a scenarios[] entry per scenario");
    let distinct = entry["distinct_traces"].as_u64().expect("distinct_traces");
    assert!((1..=4).contains(&distinct), "between 1 and 4 distinct traces over 4 seeds");
    assert!(summary.get("quint").is_none(), "no validated scenario ran, so no quint field");
}

/// Contract: `--budget` spends wall time on fresh seeds and always finishes the seed in flight, so
/// a budgeted sweep runs at least one seed. Oracle: exit status and `seeds_run`.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn a_budgeted_sweep_runs_at_least_one_seed() {
    let target = tempfile::tempdir().expect("tempdir");

    let out = run_dst(target.path(), &["--budget", "2s", "--only", CLUSTER_SCENARIO]);

    assert!(out.status.success(), "a budgeted sweep must pass; stderr:\n{}", stderr_of(&out));
    assert!(summary(target.path())["seeds_run"].as_u64().unwrap_or(0) >= 1);
}

/// Contract: an unknown scenario name, and the name of a check that left the catalogue, is a usage
/// error raised by clap's value parser over `Invariant::from_str`: exit 2 (not the runtime error's
/// exit 1), the rejected name on stderr, no seed line for a run that never started. Oracle: exit
/// status, stderr and stdout. CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_an_unknown_or_removed_scenario_name_is_a_usage_error() {
    for name in ["no-such-scenario", "single-leader"] {
        let target = tempfile::tempdir().expect("tempdir");

        let out = run_dst(target.path(), &["--seed", "1", "--only", name]);

        assert_eq!(out.status.code(), Some(2), "an unknown scenario name is a usage error: {name}");
        let stderr = stderr_of(&out);
        assert!(stderr.contains(name), "the message names {name}");
        assert!(!stdout_of(&out).contains("seed:"), "no seed line for a run that never started");
    }
}

/// Contract (ruling 2026-12-09): `--validate-every 0` turns Quint validation off: a scenario with
/// a Quint spec runs, passes and prints its digest with no startup probe, no trace validation and
/// no `quint` field in the summary; `quint` is not required. Fault stimulus: `PATH` names an
/// empty directory, so no `quint` exists to be found; if validation ran, the binary would refuse
/// (exit 1, `refused`) instead of passing. The test cannot reach a `quint` spawn. Oracle: exit
/// status, the result line's digest, `summary.json`. CONTRACT_SHAPE: unbounded-preservation (no
/// validation artifact or failure appears anywhere).
#[test]
fn validate_every_zero_runs_a_spec_covered_scenario_without_quint() {
    const SPEC_COVERED: &str = "volume-single-writer";
    let target = tempfile::tempdir().expect("tempdir");
    let no_tools = tempfile::tempdir().expect("an empty directory to stand for PATH");

    let out = Command::new(dst_bin())
        .args(["--seed", "42", "--only", SPEC_COVERED, "--validate-every", "0"])
        .current_dir(workspace_root())
        .env("CARGO_TARGET_DIR", target.path())
        .env("PATH", no_tools.path())
        .output()
        .expect("the dst binary must be invokable");

    assert_eq!(
        out.status.code(),
        Some(0),
        "--validate-every 0 must run a spec-covered scenario without quint; stderr:\n{}",
        stderr_of(&out)
    );
    let stdout = stdout_of(&out);
    assert!(
        result_lines(&stdout, SPEC_COVERED).iter().any(|line| digest_in(line).is_some()),
        "the result line carries the scenario's digest; stdout:\n{stdout}"
    );
    let summary = summary(target.path());
    assert!(summary.get("quint").is_none(), "no validation ran, so no quint field");
    assert_eq!(summary["failures"].as_array().map(Vec::len), Some(0));
}

/// Contract: a replay of a file that cannot be read or parsed is a DST failure: exit 1, the
/// failure block on stderr, and `summary.json` records a `schedule-file` failure with its
/// reproduce line. Oracle: exit status, stderr, `failures[0]`. CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_a_replay_of_an_unreadable_or_unparseable_file_exits_one_and_records_a_schedule_file_failure()
{
    for (label, content) in [("garbage", Some("invariant = [unterminated")), ("absent", None)] {
        let target = tempfile::tempdir().expect("tempdir");
        let file = target.path().join(format!("{label}.toml"));
        if let Some(content) = content {
            std::fs::write(&file, content).expect("write the file");
        }

        let out = run_dst(target.path(), &["--replay", file.to_str().expect("utf-8 path")]);

        assert_eq!(
            out.status.code(),
            Some(1),
            "an unreadable schedule file is a DST failure ({label}); stderr:\n{}",
            stderr_of(&out)
        );
        assert!(stderr_of(&out).contains("dst: FAILED"), "the failure block is printed ({label})");
        let failure = &summary(target.path())["failures"][0];
        assert_eq!(failure["kind"].as_str(), Some("schedule-file"), "{label}");
        assert_eq!(
            failure["reproduce"].as_str(),
            Some(format!("cargo dst --replay {}", file.display()).as_str()),
            "{label}"
        );
    }
}

/// Contract: a schedule planned in the library, written to a file and replayed by the binary
/// reproduces the trace the binary's own seed run prints. Owner path: `Harness::plan` into
/// `ScheduleFile::write`, then `dst --replay`, against `dst --seed S --only X`. Oracle: the full
/// digests on the two result lines. CONTRACT_SHAPE: pure-function.
#[test]
fn a_planned_schedule_replayed_by_the_binary_prints_the_digest_of_the_seed_run() {
    let seed = 42_u64;
    let invariant: Invariant = CLUSTER_SCENARIO.parse().expect("a catalogue scenario");
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("planned.toml");
    Harness::plan(RootSeed::new(seed), invariant).write(&file).expect("the plan writes");

    let replayed = run_dst(dir.path(), &["--replay", file.to_str().expect("utf-8 path")]);
    let direct = run_dst(dir.path(), &["--seed", "42", "--only", CLUSTER_SCENARIO]);

    assert!(replayed.status.success(), "a planned schedule replays green");
    let digest = |out: &Output| {
        result_lines(&stdout_of(out), CLUSTER_SCENARIO).into_iter().find_map(digest_in)
    };
    assert_eq!(digest(&replayed), digest(&direct), "the replay prints the digest of the seed run");
    assert!(digest(&direct).is_some(), "and the result line carries one");
}

/// Contract: `--replay` conflicts with `--seed`, `--seeds`, `--budget` and `--only`; a conflict is
/// clap's own usage error, exit 2, raised before any run starts (no seed line on stdout). The file
/// is a readable planned schedule, so a missing conflict would run it instead of refusing it.
/// Oracle: exit status, stderr and stdout. CONTRACT_SHAPE: unbounded-preservation (the file is
/// read at most, never rewritten).
#[test]
fn sad_a_replay_combined_with_another_run_selector_is_a_usage_error() {
    let invariant: Invariant = CLUSTER_SCENARIO.parse().expect("a catalogue scenario");
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("planned.toml");
    Harness::plan(RootSeed::new(7), invariant).write(&file).expect("the plan writes");
    let file = file.to_str().expect("utf-8 path");

    for selector in
        [["--seed", "1"], ["--seeds", "2"], ["--budget", "2s"], ["--only", CLUSTER_SCENARIO]]
    {
        let out = run_dst(dir.path(), &["--replay", file, selector[0], selector[1]]);

        assert_eq!(
            out.status.code(),
            Some(2),
            "a replay combined with another run selector is a usage conflict ({}); stderr:\n{}",
            selector[0],
            stderr_of(&out)
        );
        assert!(
            stderr_of(&out).contains("cannot be used with"),
            "a replay combined with another run selector is a usage conflict ({}), not an \
             unknown flag; stderr:\n{}",
            selector[0],
            stderr_of(&out)
        );
        assert!(!stdout_of(&out).contains("seed:"), "no run started ({})", selector[0]);
    }
}

/// Contract: a DST failure (here a scenario's own liveness check, not a schedule file that cannot
/// be read) is exit 1, the failure block on stderr, and a `summary.json` that keeps every field
/// `.github/workflows/ci.yml` parses at the top level (`seed`, `invariant`, `tick`, `host`,
/// `reproduce`, plus `failing_invariant` and `cause`) and carries the failure record
/// (`failures[]` with `kind`, `seed`, `invariant`, `reproduce`). Fault stimulus: a planned
/// cluster schedule with a gossip partition whose `heal` row is removed, replayed by the binary.
/// Oracle: exit status, stderr, `summary.json`. CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "over 32 seeds the cluster scenario must plan a gossip partition")]
fn sad_a_replay_that_fails_a_scenario_check_exits_one_and_keeps_the_summary_fields_ci_parses() {
    let invariant: Invariant = CLUSTER_SCENARIO.parse().expect("a catalogue scenario");
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("unhealed.toml");
    let has_partition = |table: &toml::Table| {
        table["row"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| row["op"].as_str() == Some("fault-gossip-partition"))
        })
    };
    let plan_text = |seed: u64| {
        Harness::plan(RootSeed::new(seed), invariant).write(&file).expect("the plan writes");
        std::fs::read_to_string(&file).expect("read").parse::<toml::Table>().expect("a TOML table")
    };
    let candidates: Vec<u64> = (0..32_u64)
        .map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(i))
        .filter(|seed| has_partition(&plan_text(*seed)))
        .collect();
    assert!(
        !candidates.is_empty(),
        "over 32 seeds the cluster scenario must plan a gossip partition"
    );
    // A partition holds back only the traffic of the two peers it cuts, so a plan whose
    // partition cuts nothing stays converged without its heal row: take the first plan whose
    // unhealed replay fails its liveness check.
    let seed = candidates
        .into_iter()
        .find(|seed| {
            let mut unhealed = plan_text(*seed);
            unhealed["row"]
                .as_array_mut()
                .expect("rows")
                .retain(|row| row["op"].as_str() != Some("heal"));
            std::fs::write(&file, toml::to_string(&unhealed).expect("serialises")).expect("write");
            let report = Harness::replay(&ScheduleFile::read(&file).expect("the file reads"))
                .expect("the file replays");
            report.invariants[0].status == InvariantStatus::Fail
        })
        .expect("a persistent partition with its heal row removed must fail liveness for a seed");

    let out = run_dst(dir.path(), &["--replay", file.to_str().expect("utf-8 path")]);

    assert_eq!(
        out.status.code(),
        Some(1),
        "a failed scenario check is exit 1; stderr:\n{}",
        stderr_of(&out)
    );
    let stderr = stderr_of(&out);
    for field in ["dst: FAILED", "seed", "invariant", "tick", "host", "cause", "reproduce"] {
        assert!(stderr.contains(field), "the failure block names `{field}`; stderr:\n{stderr}");
    }
    let summary = summary(dir.path());
    assert_eq!(summary["seed"].to_string().trim_matches('"'), seed.to_string());
    assert_eq!(summary["invariant"].as_str(), Some(CLUSTER_SCENARIO));
    assert_eq!(summary["failing_invariant"].as_str(), Some(CLUSTER_SCENARIO));
    assert!(summary["tick"].is_u64(), "tick stays a number CI can print");
    assert!(summary["host"].as_str().is_some_and(|h| !h.is_empty()), "host stays");
    assert!(summary["cause"].as_str().is_some_and(|c| !c.is_empty()), "cause stays");
    let replay_line = format!("cargo dst --replay {}", file.display());
    assert_eq!(
        summary["reproduce"].as_str(),
        Some(replay_line.as_str()),
        "a failed replay reproduces by replaying its (edited) file, never by re-planning the seed"
    );
    let failure = &summary["failures"][0];
    assert_eq!(
        failure["kind"].as_str(),
        Some("invariant"),
        "the failure kind names a scenario failure; got {failure}"
    );
    assert_eq!(failure["seed"].to_string().trim_matches('"'), seed.to_string());
    assert_eq!(failure["invariant"].as_str(), Some(CLUSTER_SCENARIO));
    assert_eq!(failure["reproduce"].as_str(), Some(replay_line.as_str()));
    assert!(
        failure.get("schedule").is_none_or(Value::is_null),
        "a replay writes no failure file, so the failure records none; got {failure}"
    );
}
