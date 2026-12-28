//! What a run prints and writes: the result lines, the console log, `summary.json` and the artifact directory.

use crate::cli::Mode;
use crate::failure::{FailureRecord, write_failure_files};
use crate::quint::Quint;
use crate::seed::{SeedRun, seed_text};
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr as _;
use overdrive_sim::{Harness, InvariantResult, InvariantStatus, RootSeed};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use std::time::Instant;

/// The log file name under the artifact directory.
pub const LOG_FILE: &str = "output.log";

/// Everything one invocation did.
#[derive(Debug)]
pub struct Outcome {
    pub mode: Mode,
    /// Seeds executed, a seed whose harness failed included.
    pub seeds_run: usize,
    /// The seed runs the summary reads: a single seed's, or a sweep's first seed and, per scenario,
    /// the first seed it failed on (a sweep does not keep the rest), in index order.
    pub runs: Vec<SeedRun>,
    /// Every failure, in the order a reader should meet them.
    pub failures: Vec<FailureRecord>,
    /// Distinct semantic digests per scenario over the fresh seeds; sweep only.
    pub distinct_traces: Option<BTreeMap<String, usize>>,
    /// What Quint validation did; absent when no validation ran.
    pub quint: Option<QuintReport>,
    pub wall_clock: Duration,
}

/// The `quint` entry of `summary.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuintReport {
    pub version: String,
    pub traces_validated: usize,
    /// Traces not validated, by reason text: the library's reasons and the binary's own
    /// `"budget exhausted"`; empty when none.
    pub not_validated: BTreeMap<String, usize>,
}

/// Where the run's stdout lines go: stdout, and the log when it is written as the run prints.
pub struct Console {
    pub log: Option<std::fs::File>,
}

impl Console {
    /// Print only; the caller writes the log on completion.
    pub const fn stdout_only() -> Self {
        Self { log: None }
    }

    /// Print, and write each line to a fresh `output.log` as it prints.
    pub fn streaming() -> Result<Self> {
        let dir = dst_artifact_dir();
        std::fs::create_dir_all(&dir)
            .wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;
        let path = dir.join(LOG_FILE);
        let log =
            std::fs::File::create(&path).wrap_err_with(|| format!("create {}", path.display()))?;
        Ok(Self { log: Some(log) })
    }

    pub fn line(&mut self, text: &str) {
        println!("{text}");
        self.mirror(text);
    }

    /// Write `text` to the log only.
    pub fn mirror(&mut self, text: &str) {
        use std::io::Write as _;

        if let Some(log) = &mut self.log
            && let Err(error) = writeln!(log, "{text}")
        {
            eprintln!("dst: cannot write {LOG_FILE}: {error}");
        }
    }
}

/// Write the failure files, stamp the wall clock, write the artifacts and print the failure blocks.
/// The artifacts are written whatever failed before them; a write error is returned once the
/// failure blocks are printed, and in place of the success line.
pub fn finish(
    outcome: &mut Outcome,
    started: Instant,
    mut console: Console,
    quint: Option<&Quint>,
) -> Result<()> {
    write_failure_files(outcome, Harness::plan, quint);
    // Stamped after the failure files, so the wall clock includes the shrink.
    outcome.wall_clock = started.elapsed();
    // Failure artifacts are *always* required (ADR-0006 "Upload both artifacts regardless of
    // success"), so they are written before any failure block is printed.
    let artifacts = if console.log.is_some() {
        for line in tail_lines(outcome) {
            console.mirror(&line);
        }
        write_summary(outcome)
    } else {
        write_artifacts(outcome)
    };
    if outcome.failures.is_empty() {
        // A run is not reported successful when its artifacts could not be written.
        artifacts.wrap_err("writing DST artifacts")?;
        println!("{}", success_line(outcome));
        return Ok(());
    }
    for failure in &outcome.failures {
        print_failure_block(failure);
    }
    artifacts.wrap_err("writing DST artifacts")
}

/// One progress line per scenario: its verdict, its seed and its full trace digest.
pub fn result_line(seed: RootSeed, result: &InvariantResult) -> String {
    format!(
        "invariant: {name} seed={seed} status={status} tick={tick} host={host} digest={digest}",
        name = result.name,
        status = result.status.as_str(),
        tick = result.tick,
        host = result.host,
        digest = result.trace_digest,
    )
}

pub fn seed_lines(run: &SeedRun) -> Vec<String> {
    run.report.invariants.iter().map(|result| result_line(run.seed, result)).collect()
}

pub fn scenario_count(outcome: &Outcome) -> usize {
    outcome.runs.first().map_or(0, |run| run.report.invariants.len())
}

pub fn success_line(outcome: &Outcome) -> String {
    let ms = outcome.wall_clock.as_millis();
    match outcome.mode {
        Mode::Single(seed) => {
            format!("dst: {} invariants passed in {ms} ms (seed={seed})", scenario_count(outcome))
        }
        Mode::Replay(seed) => {
            format!(
                "dst: {} invariants passed in {ms} ms (seed={})",
                scenario_count(outcome),
                seed_text(seed)
            )
        }
        Mode::Sweep(root) => format!(
            "dst: {seeds} seeds x {n} scenarios passed in {ms} ms (sweep root seed={root})",
            seeds = outcome.seeds_run,
            n = scenario_count(outcome),
        ),
    }
}

/// The failure block on stderr, ADR-0006's shape; a failure with no seed prints `seed = none`.
pub fn failure_block_lines(failure: &FailureRecord) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        "dst: FAILED".to_owned(),
        format!("  kind       = {}", failure.kind.as_str()),
        format!("  seed       = {}", seed_text(failure.seed)),
        format!("  invariant  = {}", failure.invariant.as_deref().unwrap_or("-")),
        format!("  tick       = {}", failure.tick),
        format!("  host       = {}", failure.host),
        format!("  cause      = {}", failure.cause),
        format!("  reproduce  = {}", failure.reproduce),
    ];
    if let Some(schedule) = &failure.schedule {
        lines.push(format!("  failure_file = {}", schedule.display()));
    }
    lines
}

pub fn print_failure_block(failure: &FailureRecord) {
    for line in failure_block_lines(failure) {
        eprintln!("{line}");
    }
}

/// Directory artifacts land in: `$CARGO_TARGET_DIR/dst/` per ADR-0006
/// (post-rename — the artifact directory follows the producer rather
/// than the historical xtask wrapper). Respects `CARGO_TARGET_DIR`
/// when set (so per-test tempdirs work); otherwise falls back to
/// `target/`.
pub fn dst_artifact_dir() -> PathBuf {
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
/// green run it is the run's seed (a sweep's root seed). It is `null` (so is a failure's) when no
/// seed ran: a replayed file that never parsed or replayed.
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
pub struct Summary {
    pub seed: Option<u64>,
    pub git_sha: String,
    pub toolchain: String,
    pub invariants: Vec<InvariantEntry>,
    pub failures: Vec<FailureEntry>,
    pub wall_clock_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_root_seed: Option<u64>,
    pub seeds_run: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenarios: Option<Vec<ScenarioEntry>>,
    /// Quint validation: absent when none ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quint: Option<QuintReport>,
    // Top-level failure fields — populated only on red runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failing_invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tick: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reproduce: Option<String>,
}

#[derive(Serialize)]
pub struct InvariantEntry {
    pub name: String,
    pub status: String,
    pub tick: u64,
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

#[derive(Serialize)]
pub struct ScenarioEntry {
    pub name: String,
    pub distinct_traces: usize,
}

#[derive(Serialize)]
pub struct FailureEntry {
    pub kind: &'static str,
    pub seed: Option<u64>,
    pub invariant: Option<String>,
    pub tick: u64,
    pub host: String,
    pub cause: String,
    pub reproduce: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
}

/// One entry per scenario: the first failing seed's result, else the first seed's.
pub fn invariant_entries(outcome: &Outcome) -> Vec<InvariantEntry> {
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

/// The closing lines of the log: the success line, or one `FAILED` line per failure.
pub fn tail_lines(outcome: &Outcome) -> Vec<String> {
    if outcome.failures.is_empty() {
        return vec![success_line(outcome)];
    }
    outcome
        .failures
        .iter()
        .map(|failure| {
            format!(
                "FAILED: kind={kind} seed={seed} invariant={invariant} tick={tick} host={host} \
                 cause={cause}",
                kind = failure.kind.as_str(),
                seed = seed_text(failure.seed),
                invariant = failure.invariant.as_deref().unwrap_or("-"),
                tick = failure.tick,
                host = failure.host,
                cause = failure.cause,
            )
        })
        .collect()
}

/// The `output.log` mirror of stdout for a run that did not stream it: the seed line, the seed's
/// result lines and the closing lines.
pub fn log_text(outcome: &Outcome) -> String {
    use std::fmt::Write as _;

    let mut log = String::new();
    match outcome.mode {
        Mode::Single(seed) => writeln!(log, "seed: {seed}").ok(),
        Mode::Sweep(root) => writeln!(log, "sweep root seed: {root}").ok(),
        Mode::Replay(_) => None,
    };
    for line in outcome.runs.iter().flat_map(seed_lines).chain(tail_lines(outcome)) {
        writeln!(log, "{line}").ok();
    }
    log
}

/// Write `output.log` and `summary.json`.
pub fn write_artifacts(outcome: &Outcome) -> Result<()> {
    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;
    let log_path = dir.join(LOG_FILE);
    std::fs::write(&log_path, log_text(outcome))
        .wrap_err_with(|| format!("write {}", log_path.display()))?;
    write_summary(outcome)
}

/// The `summary.json` content of a finished run.
pub fn build_summary(outcome: &Outcome) -> Summary {
    let first_failure = outcome.failures.first();
    let sweep_root_seed = match outcome.mode {
        Mode::Sweep(root) => Some(root.get()),
        Mode::Single(_) | Mode::Replay(_) => None,
    };
    Summary {
        seed: first_failure.map_or_else(|| outcome.mode.seed(), |f| f.seed).map(RootSeed::get),
        git_sha: git_sha(),
        toolchain: toolchain(),
        invariants: invariant_entries(outcome),
        failures: outcome
            .failures
            .iter()
            .map(|f| FailureEntry {
                kind: f.kind.as_str(),
                seed: f.seed.map(RootSeed::get),
                invariant: f.invariant.clone(),
                tick: f.tick,
                host: f.host.clone(),
                cause: f.cause.clone(),
                reproduce: f.reproduce.clone(),
                schedule: f.schedule.as_ref().map(|path| path.display().to_string()),
            })
            .collect(),
        wall_clock_ms: outcome.wall_clock.as_millis(),
        sweep_root_seed,
        seeds_run: outcome.seeds_run,
        scenarios: outcome.distinct_traces.as_ref().map(|distinct| {
            distinct
                .iter()
                .map(|(name, count)| ScenarioEntry { name: name.clone(), distinct_traces: *count })
                .collect()
        }),
        quint: outcome.quint.clone(),
        invariant: first_failure.and_then(|f| f.invariant.clone()),
        failing_invariant: first_failure.and_then(|f| f.invariant.clone()),
        tick: first_failure.map(|f| f.tick),
        host: first_failure.map(|f| f.host.clone()),
        cause: first_failure.map(|f| f.cause.clone()),
        reproduce: first_failure.map(|f| f.reproduce.clone()),
    }
}

pub fn write_summary(outcome: &Outcome) -> Result<()> {
    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;

    let summary = build_summary(outcome);
    let summary_path = dir.join("summary.json");
    let serialised = serde_json::to_string_pretty(&summary).wrap_err("serialise summary.json")?;
    std::fs::write(&summary_path, serialised)
        .wrap_err_with(|| format!("write {}", summary_path.display()))?;

    Ok(())
}

pub fn git_sha() -> String {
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

pub fn toolchain() -> String {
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
