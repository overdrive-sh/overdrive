#![allow(clippy::print_stdout, clippy::print_stderr, clippy::expect_used)]
//! `cargo dst` — DST harness binary (ADR-0006, amended by ADR-0397).
//!
//! * `--seed S` runs one seed plus its twin check; `--seeds N` and `--budget DUR` sweep seeds
//!   derived from a printed sweep root seed; bare `cargo dst` runs one fresh seed from OS entropy.
//! * The seed (`seed: S`) or the sweep root seed (`sweep root seed: R`) is printed on **line 1** of
//!   stdout (survives a killed run); every result line names its seed.
//! * On completion, writes `target/dst/output.log` (the stdout lines) and
//!   `target/dst/summary.json` (schema in the `Summary` struct below).
//! * Exit status: 0 every check passed, 1 any DST failure, 2 usage error (clap's own).
//!
//! `overdrive-sim` is a binary boundary for this entry point per ADR-0003; `rand::random` is
//! permitted here (the dst-lint gate only scans `crate_class = "core"` crates). Using OS entropy
//! for the seed is deliberate per ADR-0006 — the seed is the *one* place real entropy enters the
//! DST stack.
//!
//! User-facing invocation: `cargo dst [flags]` via the workspace cargo alias in
//! `.cargo/config.toml`. Direct invocation: `cargo run -p overdrive-sim --bin dst -- [flags]`.

// ADR-0391: the harness seeds its runtime through `tokio::runtime::Builder::rng_seed`, which exists
// only under `--cfg tokio_unstable`. `.cargo/config.toml` sets the cfg for every unix build; a
// `RUSTFLAGS` override replaces every configured rustflag and drops it, so refuse to build rather
// than run an unseeded runtime.
#[cfg(not(tokio_unstable))]
compile_error!(
    "the dst binary needs `--cfg tokio_unstable` (set by `.cargo/config.toml` \
     `[target.'cfg(unix)'] rustflags`); a `RUSTFLAGS` override drops it"
);

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::str::FromStr as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::{ArgGroup, Parser};
use color_eyre::eyre::{Result, WrapErr};
use serde::Serialize;

use overdrive_sim::{
    Harness, Invariant, InvariantResult, InvariantStatus, RootSeed, RunReport, Sensitivity,
    TraceDigest, TwinMismatch, TwinnedReport, sensitivity,
};

// SCAFFOLD (DISTILL, dst-seed-exploration): binary-only pure modules. DELIVER wires them in and
// removes the allow.
#[allow(dead_code)]
mod quint;

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);

/// Stack for a seed worker: the timeline drivers hold large futures on the calling thread, and a
/// spawned thread gets far less than the main thread by default.
const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(
    about = "Run the Overdrive DST harness",
    version,
    group(ArgGroup::new("mode").args(["seed", "seeds", "budget"]).multiple(false))
)]
struct Args {
    /// One run with this seed, plus its twin check.
    #[arg(long)]
    seed: Option<RootSeed>,
    /// Sweep: this many fresh seeds derived from a fresh sweep root seed.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    seeds: Option<u64>,
    /// Sweep: fresh seeds until this much wall time (`45s`, `10m`, `2h`) is spent. The seed in
    /// flight finishes and at least one seed runs.
    #[arg(long, value_parser = parse_budget)]
    budget: Option<Duration>,
    /// Seeds run in parallel (default: available parallelism).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    jobs: Option<u64>,
    /// Run only the named scenario (e.g. `sim-observation-lww-converges`).
    #[arg(long, value_parser = parse_only)]
    only: Option<Invariant>,
    /// Twin-check every Nth fresh seed of a sweep (a single seed is always twin-checked).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
    twin_every: u64,
    /// Validate the Quint trace of every Nth fresh seed; `0` turns Quint validation off.
    #[arg(long, default_value_t = 1)]
    validate_every: u64,
}

/// A scenario name, as clap's value parser: an unknown or removed name is a usage error (exit 2)
/// that lists the valid names.
fn parse_only(raw: &str) -> Result<Invariant, String> {
    Invariant::from_str(raw).map_err(|err| {
        let valid: Vec<&str> = Invariant::ALL.iter().map(|inv| inv.as_canonical()).collect();
        format!("{err}; valid names: {}", valid.join(", "))
    })
}

/// `45s`, `10m`, `2h` or `500ms`.
fn parse_budget(raw: &str) -> Result<Duration, String> {
    let unit_at = raw
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("{raw:?} has no unit; use a form like 45s, 10m or 2h"))?;
    let (digits, unit) = raw.split_at(unit_at);
    let count: u64 =
        digits.parse().map_err(|_| format!("{raw:?} must start with a whole number"))?;
    match unit {
        "ms" => Ok(Duration::from_millis(count)),
        "s" => Ok(Duration::from_secs(count)),
        "m" => Ok(Duration::from_secs(count.saturating_mul(60))),
        "h" => Ok(Duration::from_secs(count.saturating_mul(3600))),
        other => Err(format!("unknown duration unit {other:?}; use ms, s, m or h")),
    }
}

fn main() -> ExitCode {
    if let Err(err) = color_eyre::install() {
        eprintln!("failed to install color-eyre: {err}");
        return ExitCode::FAILURE;
    }
    let args = Args::parse();
    match run(&args) {
        Ok(outcome) => ExitCode::from(exit_status(&outcome)),
        Err(err) => {
            eprintln!("dst failed: {err:?}");
            ExitCode::FAILURE
        }
    }
}

/// How the seeds of a run were chosen.
#[derive(Debug, Clone, Copy)]
enum Mode {
    /// One run with this seed.
    Single(RootSeed),
    /// A sweep from this root seed.
    Sweep(RootSeed),
}

/// How many fresh seeds a sweep draws.
#[derive(Debug, Clone, Copy)]
enum Limit {
    /// Exactly this many.
    Count(u64),
    /// Until this much wall time is spent; the first seed always runs.
    Budget(Duration),
}

impl Limit {
    /// Whether seed `index` may start after `elapsed` wall time.
    fn admits(self, index: u64, elapsed: Duration) -> bool {
        match self {
            Self::Count(count) => index < count,
            Self::Budget(budget) => index == 0 || elapsed < budget,
        }
    }
}

/// What a failure is (`summary.json` `failures[].kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    /// A scenario's own check failed.
    Invariant,
    /// Two executions of one plan differ.
    TwinMismatch,
    /// One distinct semantic digest over enough seeds.
    Insensitive,
    /// The harness could not be composed.
    Harness,
}

impl FailureKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Invariant => "invariant",
            Self::TwinMismatch => "twin-mismatch",
            Self::Insensitive => "insensitive",
            Self::Harness => "harness",
        }
    }
}

#[derive(Debug, Clone)]
struct FailureRecord {
    kind: FailureKind,
    seed: RootSeed,
    invariant: Option<String>,
    tick: u64,
    host: String,
    cause: String,
    reproduce: String,
}

/// One seed's executions: its report and the failures it produced.
#[derive(Debug, Clone)]
struct SeedRun {
    seed: RootSeed,
    report: RunReport,
    failures: Vec<FailureRecord>,
}

impl SeedRun {
    /// A scenario whose two executions of one plan differ did not pass: its result turns to a
    /// failure, and the failure names the first diverging event.
    fn new(seed: RootSeed, mut report: RunReport, mismatches: &[TwinMismatch]) -> Self {
        let mut failures: Vec<FailureRecord> = report
            .failures
            .iter()
            .map(|failure| FailureRecord {
                kind: FailureKind::Invariant,
                seed,
                invariant: Some(failure.invariant.clone()),
                tick: failure.tick,
                host: failure.host.clone(),
                cause: failure.cause.clone(),
                reproduce: reproduce_seed(seed, Some(&failure.invariant)),
            })
            .collect();
        for mismatch in mismatches {
            let cause = format!("twin-mismatch: {mismatch}");
            let Some(result) =
                report.invariants.iter_mut().find(|result| result.name == mismatch.invariant)
            else {
                continue;
            };
            result.status = InvariantStatus::Fail;
            result.cause.get_or_insert_with(|| cause.clone());
            failures.push(FailureRecord {
                kind: FailureKind::TwinMismatch,
                seed,
                invariant: Some(result.name.clone()),
                tick: result.tick,
                host: result.host.clone(),
                cause,
                reproduce: reproduce_seed(seed, Some(&result.name)),
            });
        }
        Self { seed, report, failures }
    }
}

fn reproduce_seed(seed: RootSeed, invariant: Option<&str>) -> String {
    invariant.map_or_else(
        || format!("cargo dst --seed {seed}"),
        |name| format!("cargo dst --seed {seed} --only {name}"),
    )
}

/// Everything one invocation did.
#[derive(Debug)]
struct Outcome {
    mode: Mode,
    /// Seed runs in index order.
    runs: Vec<SeedRun>,
    /// Every failure, in the order a reader should meet them.
    failures: Vec<FailureRecord>,
    /// Distinct semantic digests per scenario over the fresh seeds; sweep only.
    distinct_traces: Option<BTreeMap<String, usize>>,
    wall_clock: Duration,
}

impl Outcome {
    const fn seeds_run(&self) -> usize {
        self.runs.len()
    }
}

/// Exit status of a finished run: 0 iff nothing failed. A usage error (2) never reaches here:
/// clap exits before a run starts.
fn exit_status(outcome: &Outcome) -> u8 {
    u8::from(!outcome.failures.is_empty())
}

fn run(args: &Args) -> Result<Outcome> {
    let started = Instant::now();
    match (args.seeds, args.budget) {
        (None, None) => {
            let seed = args.seed.unwrap_or_else(fresh_seed);
            println!("seed: {seed}");
            let mut outcome = run_single(seed, args.only, started);
            finish(&mut outcome, started)?;
            Ok(outcome)
        }
        (seeds, budget) => {
            let root = fresh_seed();
            println!("sweep root seed: {root}");
            let limit =
                seeds.map_or_else(|| Limit::Budget(budget.unwrap_or_default()), Limit::Count);
            let mut outcome = run_sweep(root, limit, args, started);
            finish(&mut outcome, started)?;
            Ok(outcome)
        }
    }
}

/// Stamp the wall clock, write the artifacts and print the failure blocks.
fn finish(outcome: &mut Outcome, started: Instant) -> Result<()> {
    outcome.wall_clock = started.elapsed();
    // Failure artifacts are *always* required (ADR-0006 "Upload both artifacts regardless of
    // success"), so they are written before any failure block is printed.
    write_artifacts(outcome).wrap_err("writing DST artifacts")?;
    if outcome.failures.is_empty() {
        println!("{}", success_line(outcome));
    } else {
        for failure in &outcome.failures {
            print_failure_block(failure);
        }
    }
    Ok(())
}

/// A seed worker's answer.
struct SeedAnswer {
    index: u64,
    seed: RootSeed,
    result: Result<(RunReport, Vec<TwinMismatch>), String>,
}

fn execute_seed(
    seed: RootSeed,
    only: Option<Invariant>,
    twin: bool,
) -> Result<(RunReport, Vec<TwinMismatch>), String> {
    let harness = only.map_or_else(Harness::new, |inv| Harness::new().only(inv));
    if twin {
        let TwinnedReport { report, mismatches } =
            harness.run_twinned(seed).map_err(|err| err.to_string())?;
        Ok((report, mismatches))
    } else {
        Ok((harness.run(seed).map_err(|err| err.to_string())?, Vec::new()))
    }
}

/// Run `seed` with its twin check and print its result lines.
fn run_single(seed: RootSeed, only: Option<Invariant>, started: Instant) -> Outcome {
    let answer = SeedAnswer { index: 0, seed, result: execute_seed(seed, only, true) };
    let (run, failures) = absorb(answer);
    let runs: Vec<SeedRun> = run.into_iter().collect();
    let failures = runs.iter().flat_map(|run| run.failures.clone()).chain(failures).collect();
    Outcome {
        mode: Mode::Single(seed),
        runs,
        failures,
        distinct_traces: None,
        wall_clock: started.elapsed(),
    }
}

/// Turn a worker's answer into a seed run (printing its lines) or a harness failure.
fn absorb(answer: SeedAnswer) -> (Option<SeedRun>, Vec<FailureRecord>) {
    match answer.result {
        Ok((report, mismatches)) => {
            let run = SeedRun::new(answer.seed, report, &mismatches);
            for line in seed_lines(&run) {
                println!("{line}");
            }
            (Some(run), Vec::new())
        }
        Err(err) => {
            let failure = FailureRecord {
                kind: FailureKind::Harness,
                seed: answer.seed,
                invariant: None,
                tick: 0,
                host: "none".to_owned(),
                cause: format!("DST harness failed to compose: {err}"),
                reproduce: reproduce_seed(answer.seed, None),
            };
            (None, vec![failure])
        }
    }
}

/// Run a sweep of fresh seeds `RootSeed::sweep_seed(root, i)` on `--jobs` workers, each seed on
/// its own runtime, then apply the sensitivity gate.
fn run_sweep(root: RootSeed, limit: Limit, args: &Args, started: Instant) -> Outcome {
    let jobs = args.jobs.map_or_else(
        || std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        |jobs| usize::try_from(jobs).unwrap_or(usize::MAX),
    );
    let next = AtomicU64::new(0);
    let (sender, receiver) = mpsc::channel::<SeedAnswer>();
    let mut answers: Vec<(u64, Option<SeedRun>, Vec<FailureRecord>)> = Vec::new();

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let sender = sender.clone();
            let next = &next;
            std::thread::Builder::new()
                .stack_size(WORKER_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        if !limit.admits(index, started.elapsed()) {
                            break;
                        }
                        let seed = RootSeed::sweep_seed(root, index);
                        let twin = index.is_multiple_of(args.twin_every);
                        let result = execute_seed(seed, args.only, twin);
                        if sender.send(SeedAnswer { index, seed, result }).is_err() {
                            break;
                        }
                    }
                })
                .expect("the OS must grant a worker thread");
        }
        drop(sender);
        for answer in receiver {
            let index = answer.index;
            let (run, failures) = absorb(answer);
            answers.push((index, run, failures));
        }
    });

    answers.sort_by_key(|(index, ..)| *index);
    let mut runs = Vec::with_capacity(answers.len());
    let mut failures = Vec::new();
    for (_, run, harness_failures) in answers {
        failures.extend(harness_failures);
        runs.extend(run);
    }
    let (distinct, insensitive) = sensitivity_gate(root, &runs);
    failures.splice(0..0, runs.iter().flat_map(|run| run.failures.clone()));
    failures.extend(insensitive);
    Outcome {
        mode: Mode::Sweep(root),
        runs,
        failures,
        distinct_traces: Some(distinct),
        wall_clock: started.elapsed(),
    }
}

/// Distinct semantic digests per scenario over the fresh seeds, and a failure for every scenario
/// that saw one digest over enough seeds.
fn sensitivity_gate(
    root: RootSeed,
    runs: &[SeedRun],
) -> (BTreeMap<String, usize>, Vec<FailureRecord>) {
    let mut digests: BTreeMap<&str, Vec<TraceDigest>> = BTreeMap::new();
    let mut hosts: BTreeMap<&str, &str> = BTreeMap::new();
    for result in runs.iter().flat_map(|run| &run.report.invariants) {
        digests.entry(&result.name).or_default().push(result.semantic_digest);
        hosts.entry(&result.name).or_insert(&result.host);
    }
    let mut distinct = BTreeMap::new();
    let mut failures = Vec::new();
    for (name, seen) in digests {
        distinct.insert(name.to_owned(), seen.iter().collect::<BTreeSet<_>>().len());
        if sensitivity(&seen) != Sensitivity::Insensitive {
            continue;
        }
        failures.push(FailureRecord {
            kind: FailureKind::Insensitive,
            seed: root,
            invariant: Some(name.to_owned()),
            tick: 0,
            host: hosts.get(name).copied().unwrap_or("none").to_owned(),
            cause: format!(
                "insensitive: {n} seeds produced one semantic trace digest; no seed changes what \
                 this scenario does",
                n = seen.len()
            ),
            reproduce: format!("cargo dst --seeds 32 --only {name}"),
        });
    }
    (distinct, failures)
}

/// Generate a fresh seed from OS entropy. The `dst` binary is a
/// boundary crate per ADR-0003, so `rand::random` is permitted here —
/// the dst-lint gate only scans `crate_class = "core"` crates.
fn fresh_seed() -> RootSeed {
    RootSeed::new(rand::random())
}

/// One progress line per scenario: its verdict, its seed and its full trace digest.
fn result_line(seed: RootSeed, result: &InvariantResult) -> String {
    format!(
        "invariant: {name} seed={seed} status={status} tick={tick} host={host} digest={digest}",
        name = result.name,
        status = result.status.as_str(),
        tick = result.tick,
        host = result.host,
        digest = result.trace_digest,
    )
}

fn seed_lines(run: &SeedRun) -> Vec<String> {
    run.report.invariants.iter().map(|result| result_line(run.seed, result)).collect()
}

fn scenario_count(outcome: &Outcome) -> usize {
    outcome.runs.first().map_or(0, |run| run.report.invariants.len())
}

fn success_line(outcome: &Outcome) -> String {
    let ms = outcome.wall_clock.as_millis();
    match outcome.mode {
        Mode::Single(seed) => {
            format!("dst: {} invariants passed in {ms} ms (seed={seed})", scenario_count(outcome))
        }
        Mode::Sweep(root) => format!(
            "dst: {seeds} seeds x {n} scenarios passed in {ms} ms (sweep root seed={root})",
            seeds = outcome.seeds_run(),
            n = scenario_count(outcome),
        ),
    }
}

/// The failure block on stderr, ADR-0006's shape.
fn print_failure_block(failure: &FailureRecord) {
    eprintln!();
    eprintln!("dst: FAILED");
    eprintln!("  kind       = {}", failure.kind.as_str());
    eprintln!("  seed       = {}", failure.seed);
    eprintln!("  invariant  = {}", failure.invariant.as_deref().unwrap_or("-"));
    eprintln!("  tick       = {}", failure.tick);
    eprintln!("  host       = {}", failure.host);
    eprintln!("  cause      = {}", failure.cause);
    eprintln!("  reproduce  = {}", failure.reproduce);
}

/// Directory artifacts land in: `$CARGO_TARGET_DIR/dst/` per ADR-0006
/// (post-rename — the artifact directory follows the producer rather
/// than the historical xtask wrapper). Respects `CARGO_TARGET_DIR`
/// when set (so per-test tempdirs work); otherwise falls back to
/// `target/`.
fn dst_artifact_dir() -> PathBuf {
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| PathBuf::from("target"), PathBuf::from);
    target.join("dst")
}

/// Structured summary written to `summary.json`.
///
/// The top-level failure fields (`invariant`, `failing_invariant`,
/// `tick`, `host`, `cause`, `reproduce`) are populated from the first
/// failure on a red run, and omitted on a green run. They exist so CI
/// dashboards can read the failure without descending into the
/// `failures` array. `seed` is the first failure's seed, so it is the seed to reproduce; on a
/// green run it is the run's seed (a sweep's root seed).
///
/// # Field-naming compatibility
///
/// `.github/workflows/ci.yml` parses the top-level `.seed`, `.invariant`,
/// `.tick`, `.host`, `.reproduce` fields. The roadmap AC additionally
/// requires `.failing_invariant` + `.cause` under the same shape. Both
/// are emitted so neither consumer has to pick one — renaming any field
/// requires a matching update to the CI workflow (and the WS-3
/// acceptance test).
#[derive(Serialize)]
struct Summary {
    seed: u64,
    git_sha: String,
    toolchain: String,
    invariants: Vec<InvariantEntry>,
    failures: Vec<FailureEntry>,
    wall_clock_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    sweep_root_seed: Option<u64>,
    seeds_run: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    scenarios: Option<Vec<ScenarioEntry>>,
    // Top-level failure fields — populated only on red runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failing_invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tick: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reproduce: Option<String>,
}

#[derive(Serialize)]
struct InvariantEntry {
    name: String,
    status: String,
    tick: u64,
    host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

#[derive(Serialize)]
struct ScenarioEntry {
    name: String,
    distinct_traces: usize,
}

#[derive(Serialize)]
struct FailureEntry {
    kind: &'static str,
    seed: u64,
    invariant: Option<String>,
    tick: u64,
    host: String,
    cause: String,
    reproduce: String,
}

/// One entry per scenario: the first failing seed's result, else the first seed's.
fn invariant_entries(outcome: &Outcome) -> Vec<InvariantEntry> {
    let Some(first) = outcome.runs.first() else {
        return Vec::new();
    };
    first
        .report
        .invariants
        .iter()
        .map(|leading| {
            let results = outcome
                .runs
                .iter()
                .filter_map(|run| run.report.invariants.iter().find(|r| r.name == leading.name));
            let shown = results
                .clone()
                .find(|r| r.status == InvariantStatus::Fail)
                .or_else(|| results.clone().next())
                .unwrap_or(leading);
            InvariantEntry {
                name: shown.name.clone(),
                status: shown.status.as_str().to_owned(),
                tick: shown.tick,
                host: shown.host.clone(),
                cause: shown.cause.clone(),
            }
        })
        .collect()
}

/// The `output.log` mirror of stdout: the seed line, every seed's result lines in index order,
/// and either the success line or the failures.
fn log_text(outcome: &Outcome) -> String {
    use std::fmt::Write as _;

    let mut log = String::new();
    match outcome.mode {
        Mode::Single(seed) => writeln!(log, "seed: {seed}").ok(),
        Mode::Sweep(root) => writeln!(log, "sweep root seed: {root}").ok(),
    };
    for line in outcome.runs.iter().flat_map(seed_lines) {
        writeln!(log, "{line}").ok();
    }
    if outcome.failures.is_empty() {
        writeln!(log, "{}", success_line(outcome)).ok();
    }
    for failure in &outcome.failures {
        writeln!(
            log,
            "FAILED: kind={kind} seed={seed} invariant={invariant} tick={tick} host={host} \
             cause={cause}",
            kind = failure.kind.as_str(),
            seed = failure.seed,
            invariant = failure.invariant.as_deref().unwrap_or("-"),
            tick = failure.tick,
            host = failure.host,
            cause = failure.cause,
        )
        .ok();
    }
    log
}

fn write_artifacts(outcome: &Outcome) -> Result<()> {
    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;

    let log_path = dir.join("output.log");
    std::fs::write(&log_path, log_text(outcome))
        .wrap_err_with(|| format!("write {}", log_path.display()))?;

    let first_failure = outcome.failures.first();
    let (seed, sweep_root_seed) = match outcome.mode {
        Mode::Single(seed) => (seed, None),
        Mode::Sweep(root) => (root, Some(root.get())),
    };
    let summary = Summary {
        seed: first_failure.map_or(seed, |f| f.seed).get(),
        git_sha: git_sha(),
        toolchain: toolchain(),
        invariants: invariant_entries(outcome),
        failures: outcome
            .failures
            .iter()
            .map(|f| FailureEntry {
                kind: f.kind.as_str(),
                seed: f.seed.get(),
                invariant: f.invariant.clone(),
                tick: f.tick,
                host: f.host.clone(),
                cause: f.cause.clone(),
                reproduce: f.reproduce.clone(),
            })
            .collect(),
        wall_clock_ms: outcome.wall_clock.as_millis(),
        sweep_root_seed,
        seeds_run: outcome.seeds_run(),
        scenarios: outcome.distinct_traces.as_ref().map(|distinct| {
            distinct
                .iter()
                .map(|(name, count)| ScenarioEntry { name: name.clone(), distinct_traces: *count })
                .collect()
        }),
        invariant: first_failure.and_then(|f| f.invariant.clone()),
        failing_invariant: first_failure.and_then(|f| f.invariant.clone()),
        tick: first_failure.map(|f| f.tick),
        host: first_failure.map(|f| f.host.clone()),
        cause: first_failure.map(|f| f.cause.clone()),
        reproduce: first_failure.map(|f| f.reproduce.clone()),
    };
    let summary_path = dir.join("summary.json");
    let serialised = serde_json::to_string_pretty(&summary).wrap_err("serialise summary.json")?;
    std::fs::write(&summary_path, serialised)
        .wrap_err_with(|| format!("write {}", summary_path.display()))?;

    Ok(())
}

fn git_sha() -> String {
    Command::new("git").args(["rev-parse", "--short", "HEAD"]).output().ok().map_or_else(
        || "unknown".to_owned(),
        |out| {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                "unknown".to_owned()
            }
        },
    )
}

fn toolchain() -> String {
    Command::new("rustc").arg("--version").output().ok().map_or_else(
        || "unknown".to_owned(),
        |out| {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                "unknown".to_owned()
            }
        },
    )
}

/// Guard against the status enum's kebab-case serialisation silently
/// drifting — `InvariantStatus::Pass.as_str()` MUST stay "pass".
#[allow(dead_code)]
const fn _status_enum_used() -> InvariantStatus {
    InvariantStatus::Pass
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    //! Library-level unit tests — these are what cargo-mutants uses to
    //! kill mutations in this file.

    use super::*;

    fn outcome_of(report: RunReport) -> Outcome {
        let seed = report.seed;
        let run = SeedRun::new(seed, report, &[]);
        let failures = run.failures.clone();
        Outcome {
            mode: Mode::Single(seed),
            runs: vec![run],
            failures,
            distinct_traces: None,
            wall_clock: Duration::from_millis(5),
        }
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
            seed: RootSeed::new(1),
            invariant: None,
            tick: 0,
            host: "none".to_owned(),
            cause: "c".to_owned(),
            reproduce: "r".to_owned(),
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
        assert_eq!(failure.seed, seed);
        assert_eq!(failure.cause, format!("twin-mismatch: {mismatch}"));
        assert_eq!(failure.reproduce, "cargo dst --seed 9 --only scenario-a");
        assert_eq!(run.report.invariants[0].status, InvariantStatus::Fail);

        let outcome = Outcome {
            mode: Mode::Single(seed),
            failures: run.failures.clone(),
            runs: vec![run],
            distinct_traces: None,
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

        let (distinct, failures) = sensitivity_gate(root, &runs);

        assert_eq!(distinct.get("scenario-a"), Some(&1));
        assert_eq!(failures.len(), 1);
        let failure = &failures[0];
        assert_eq!(failure.kind.as_str(), "insensitive");
        assert_eq!(failure.invariant.as_deref(), Some("scenario-a"));
        assert_eq!(failure.seed, root);
        assert_eq!(failure.host, "host-a");
        assert!(failure.cause.starts_with("insensitive: 32 seeds"), "{}", failure.cause);
        assert_eq!(failure.reproduce, "cargo dst --seeds 32 --only scenario-a");

        let outcome = Outcome {
            mode: Mode::Sweep(root),
            runs,
            failures,
            distinct_traces: Some(distinct),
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
        let (distinct, failures) = sensitivity_gate(root, &runs);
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
        assert_eq!(
            summary["invariants"][0]["name"].as_str(),
            Some("sim-observation-lww-converges")
        );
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
        assert_eq!(
            summary["failures"][0]["invariant"].as_str(),
            Some("sim-observation-lww-converges")
        );
        assert_eq!(summary["failures"][0]["cause"].as_str(), Some("two leaders"));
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
}
