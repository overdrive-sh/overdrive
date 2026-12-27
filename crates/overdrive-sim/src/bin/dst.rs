#![allow(clippy::print_stdout, clippy::print_stderr, clippy::expect_used)]
//! `cargo dst` — DST harness binary (ADR-0006, amended by ADR-0397).
//!
//! * `--seed S` runs one seed plus its twin check; `--seeds N` and `--budget DUR` sweep seeds
//!   derived from a printed sweep root seed; bare `cargo dst` runs one fresh seed from OS entropy.
//! * A single seed run and a sweep print their seed (`seed: S`) or sweep root seed
//!   (`sweep root seed: R`) on **line 1** of stdout (survives a killed run); a replay prints no seed
//!   line, its file carries the seed. Every result line names its seed.
//! * `target/dst/output.log` mirrors the stdout lines in the order they are printed. A sweep writes
//!   each line as it prints it, so a killed run leaves the log up to its last line; a single seed
//!   writes it on completion. On completion `target/dst/summary.json` is written too (schema in
//!   the `Summary` struct below).
//! * `--replay FILE` replays one schedule file (never twinned); a sweep replays the promoted corpus
//!   (`crates/overdrive-sim/dst-corpus`) first and prints `corpus: <path> ok|FAILED` per entry. A
//!   failing fresh seed writes its schedule to `target/dst/failures/<invariant>-<seed>.toml`.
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
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::str::FromStr as _;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::{ArgGroup, Parser};
use color_eyre::eyre::{Result, WrapErr};
use serde::Serialize;

use quint::render::{MAX_RUNS_PER_CHUNK, Spec};
use quint::verdict::Verdict;
use quint::{Quint, Validation as TraceValidation};

use overdrive_sim::{
    Harness, Invariant, InvariantResult, InvariantStatus, RootSeed, RunReport,
    SENSITIVITY_MIN_SEEDS, ScheduleFile, Sensitivity, SpecCoverage, SpecTrace, TraceDigest,
    TwinMismatch, TwinnedReport, sensitivity, shrink::shrink_schedule, spec::SpecBinding,
    spec_coverage,
};

/// Quint trace validation: the mapping, the renderer, the verdicts and the `quint` spawn. The
/// library names none of them (ADR-0401, ADR-0402).
mod quint;

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);

/// Stack for a seed worker: the timeline drivers hold large futures on the calling thread, and a
/// spawned thread gets far less than the main thread by default.
const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

/// The failure files' directory under the artifact directory.
const FAILURES_DIR: &str = "failures";

/// The log file name under the artifact directory.
const LOG_FILE: &str = "output.log";

#[derive(Parser, Debug)]
#[command(
    about = "Run the Overdrive DST harness",
    version,
    group(ArgGroup::new("mode").args(["seed", "seeds", "budget", "replay"]).multiple(false))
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
    /// Replay one schedule file; never twinned. Conflicts with `--seed`, `--seeds`, `--budget`
    /// and `--only`.
    #[arg(long, value_name = "FILE")]
    replay: Option<PathBuf>,
    /// Seeds run in parallel (default: available parallelism).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    jobs: Option<u64>,
    /// Run only the named scenario (e.g. `sim-observation-lww-converges`).
    #[arg(long, value_parser = parse_only, conflicts_with = "replay")]
    only: Option<Invariant>,
    /// Twin-check every Nth fresh seed of a sweep (a single seed is always twin-checked).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
    twin_every: u64,
    /// Validate the Quint trace of every Nth fresh seed (the first included); `0` turns Quint
    /// validation off (no probe, no `quint` required). A corpus entry or replayed file with a spec
    /// is always validated unless `0`.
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
    /// One schedule file replayed; the seed is the file's, absent when the file could not be read.
    Replay(Option<RootSeed>),
}

impl Mode {
    /// The seed the summary names: the run's seed, a sweep's root seed, a replayed file's seed;
    /// absent when the replayed file never replayed.
    const fn seed(self) -> Option<RootSeed> {
        match self {
            Self::Single(seed) | Self::Sweep(seed) | Self::Replay(Some(seed)) => Some(seed),
            Self::Replay(None) => None,
        }
    }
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
    /// A corpus entry's scenario check failed, or it belongs to another scenario's directory.
    Corpus,
    /// A schedule file could not be read, parsed or placed.
    ScheduleFile,
    /// Quint rejected a spec-covered trace of a passing scenario.
    QuintRejected,
    /// The Quint tool failed on a chunk: no verdict on its traces.
    QuintError,
    /// `quint` is missing or unfit (the startup probe refused it).
    Refused,
}

impl FailureKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Invariant => "invariant",
            Self::TwinMismatch => "twin-mismatch",
            Self::Insensitive => "insensitive",
            Self::Harness => "harness",
            Self::Corpus => "corpus",
            Self::ScheduleFile => "schedule-file",
            Self::QuintRejected => "quint-rejected",
            Self::QuintError => "quint-error",
            Self::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone)]
struct FailureRecord {
    kind: FailureKind,
    /// The failing run's seed; absent when no run of a seed happened (a file that never parsed or
    /// replayed, a corpus walk that could not read its directory).
    seed: Option<RootSeed>,
    invariant: Option<String>,
    tick: u64,
    host: String,
    cause: String,
    reproduce: String,
    /// The failure file written for this failure, when one was.
    schedule: Option<PathBuf>,
}

impl FailureRecord {
    /// A failure with no scenario result and no tick.
    fn unplayed(
        kind: FailureKind,
        seed: Option<RootSeed>,
        cause: String,
        reproduce: String,
    ) -> Self {
        Self {
            kind,
            seed,
            invariant: None,
            tick: 0,
            host: "none".to_owned(),
            cause,
            reproduce,
            schedule: None,
        }
    }

    /// A failure of one schedule file, named by its path; replaying the file reproduces it.
    fn of_file(kind: FailureKind, seed: Option<RootSeed>, cause: String, path: &Path) -> Self {
        Self::unplayed(kind, seed, cause, reproduce_replay(path))
    }
}

/// The command that reproduces a failure of the schedule file at `path`. A path the shell would
/// split or expand is single-quoted, so the line pastes as written.
fn reproduce_replay(path: &Path) -> String {
    format!("cargo dst --replay {}", shell_word(&path.display().to_string()))
}

/// `word` as one shell word: bare when it holds nothing the shell treats specially, otherwise
/// single-quoted with an embedded `'` written `'\''`.
fn shell_word(word: &str) -> String {
    const SPECIAL: &str = "$;&|()<>\"'\\*?[]{}~#`";
    if !word.is_empty() && !word.chars().any(|c| c.is_whitespace() || SPECIAL.contains(c)) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// A seed as the artifacts print it: its decimal value, or `none` when no seed ran.
fn seed_text(seed: Option<RootSeed>) -> String {
    seed.map_or_else(|| "none".to_owned(), |seed| seed.to_string())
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
                seed: Some(seed),
                invariant: Some(failure.invariant.clone()),
                tick: failure.tick,
                host: failure.host.clone(),
                cause: failure.cause.clone(),
                reproduce: reproduce_seed(seed, Some(&failure.invariant)),
                schedule: None,
            })
            .collect();
        for mismatch in mismatches {
            let cause = format!("twin-mismatch: {mismatch}");
            let Some(result) =
                report.invariants.iter_mut().find(|result| result.name == mismatch.invariant)
            else {
                failures.push(FailureRecord {
                    invariant: Some(mismatch.invariant.clone()),
                    ..FailureRecord::unplayed(
                        FailureKind::Harness,
                        Some(seed),
                        format!(
                            "DST harness reported a twin mismatch for a scenario with no result \
                             in the report: {mismatch}"
                        ),
                        reproduce_seed(seed, Some(&mismatch.invariant)),
                    )
                });
                continue;
            };
            result.status = InvariantStatus::Fail;
            result.cause.get_or_insert_with(|| cause.clone());
            failures.push(FailureRecord {
                kind: FailureKind::TwinMismatch,
                seed: Some(seed),
                invariant: Some(result.name.clone()),
                tick: result.tick,
                host: result.host.clone(),
                cause,
                reproduce: reproduce_seed(seed, Some(&result.name)),
                schedule: None,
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
    /// Seeds executed, a seed whose harness failed included.
    seeds_run: usize,
    /// The seed runs the summary reads: a single seed's, or a sweep's first seed and, per scenario,
    /// the first seed it failed on (a sweep does not keep the rest), in index order.
    runs: Vec<SeedRun>,
    /// Every failure, in the order a reader should meet them.
    failures: Vec<FailureRecord>,
    /// Distinct semantic digests per scenario over the fresh seeds; sweep only.
    distinct_traces: Option<BTreeMap<String, usize>>,
    /// What Quint validation did; absent when no validation ran.
    quint: Option<QuintReport>,
    wall_clock: Duration,
}

/// The `quint` entry of `summary.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct QuintReport {
    version: String,
    traces_validated: usize,
}

/// Whether the trace of the fresh seed at `index` is validated: every Nth, the first included;
/// `0` validates none.
const fn validates_fresh_seed(validate_every: u64, index: u64) -> bool {
    validate_every != 0 && index.is_multiple_of(validate_every)
}

/// Whether a corpus entry or a replayed file with a spec is validated: always, unless `0`.
const fn validates_stored_schedule(validate_every: u64) -> bool {
    validate_every != 0
}

/// The shrink oracle of a Quint rejection: a candidate stands only when its replay yielded a
/// `spec_trace` and Quint still rejects it. A candidate with no `spec_trace` (an off-spec row, a
/// guard that did not hold) is not a failure and is never sent to Quint.
fn quint_still_rejects(
    spec_trace: Option<&SpecTrace>,
    verdict_of: impl FnOnce(&SpecTrace) -> Verdict,
) -> bool {
    spec_trace.is_some_and(|trace| matches!(verdict_of(trace), Verdict::Rejected { .. }))
}

/// Wall time one chunk of validation is expected to take, for the budget's reserve.
const VALIDATION_ESTIMATE_PER_CHUNK: Duration = Duration::from_secs(5);

/// The wall time a sweep keeps back for validating `traces` already collected: no seed starts
/// once the remaining budget no longer covers it.
fn validation_reserve(traces: usize) -> Duration {
    let chunks = u32::try_from(traces.div_ceil(MAX_RUNS_PER_CHUNK)).unwrap_or(u32::MAX);
    VALIDATION_ESTIMATE_PER_CHUNK.saturating_mul(chunks)
}

/// The mapped spec a scenario is validated against, when it has one: the gateway, until it is
/// bound to its spec. A scenario bound by the library is found through `spec_coverage`.
const fn spec_of_scenario(scenario: Invariant) -> Option<Spec> {
    match scenario {
        Invariant::GatewayApplicationGenerationLifecycleIsSafe
        | Invariant::GatewayApplicationShutdownConverges => Some(Spec::GatewayApplication),
        _ => None,
    }
}

/// Where a trace came from, and so how its failure reproduces.
#[derive(Debug, Clone)]
enum Origin {
    /// A fresh seed.
    Seed(RootSeed),
    /// A schedule file: a corpus entry or a replayed file.
    File(PathBuf),
}

/// A spec-covered trace of a passing scenario, awaiting its verdict.
struct PendingTrace {
    origin: Origin,
    scenario: String,
    trace: SpecTrace,
}

/// The spec binding of a scenario the library binds.
const fn binding_of_scenario(scenario: Invariant) -> Option<&'static SpecBinding> {
    match spec_coverage(scenario) {
        SpecCoverage::Covered(binding) => Some(binding),
        SpecCoverage::Uncovered => None,
    }
}

/// Quint validation across one invocation: which traces are offered, and what Quint said.
struct Validation<'quint> {
    quint: Option<&'quint Quint>,
    every: u64,
    pending: Vec<PendingTrace>,
    /// Passing runs of a spec-covered scenario with no `spec_trace`: a schedule row the spec has
    /// no action for, or a guard that did not hold at apply.
    untraced: Vec<(Origin, String)>,
}

impl<'quint> Validation<'quint> {
    /// No validation: nothing is offered and nothing is reported.
    #[cfg(test)]
    const fn off() -> Self {
        Self { quint: None, every: 0, pending: Vec::new(), untraced: Vec::new() }
    }

    const fn new(quint: Option<&'quint Quint>, every: u64) -> Self {
        Self { quint, every, pending: Vec::new(), untraced: Vec::new() }
    }

    /// Offer the traces of the passing, spec-covered scenarios of `report` under `origin`.
    fn offer(&mut self, origin: &Origin, report: &RunReport) {
        if self.quint.is_none() {
            return;
        }
        for result in report.invariants.iter().filter(|r| r.status == InvariantStatus::Pass) {
            if let Some(trace) = &result.spec_trace {
                self.pending.push(PendingTrace {
                    origin: origin.clone(),
                    scenario: result.name.clone(),
                    trace: trace.clone(),
                });
            } else if result.name.parse().ok().is_some_and(|scenario: Invariant| {
                spec_of_scenario(scenario).is_some() || binding_of_scenario(scenario).is_some()
            }) {
                self.untraced.push((origin.clone(), result.name.clone()));
            }
        }
    }

    /// Offer a fresh seed's report when its index is scheduled.
    fn offer_seed(&mut self, index: u64, run: &SeedRun) {
        if validates_fresh_seed(self.every, index) {
            self.offer(&Origin::Seed(run.seed), &run.report);
        }
    }

    /// Offer a corpus entry's or replayed file's report.
    fn offer_file(&mut self, file: &Path, report: &RunReport) {
        if validates_stored_schedule(self.every) {
            self.offer(&Origin::File(file.to_path_buf()), report);
        }
    }

    /// Validate what was offered: print what was not validated, and add the failures and the
    /// `quint` summary entry to `outcome`.
    fn conclude(self, outcome: &mut Outcome, console: &mut Console) {
        let Some(quint) = self.quint else { return };
        let traces: Vec<SpecTrace> = self.pending.iter().map(|p| p.trace.clone()).collect();
        let verdicts = quint.validate(&traces, true);
        let (mut validated, mut not_validated) = (0_usize, 0_usize);
        let mut tool_errors: BTreeSet<String> = BTreeSet::new();
        for (pending, verdict) in self.pending.iter().zip(verdicts) {
            match verdict {
                TraceValidation::Validated => validated += 1,
                TraceValidation::NotValidated(reason) => {
                    not_validated += 1;
                    console.line(&format!(
                        "quint: {} {} not validated: {reason}",
                        pending.scenario,
                        pending.origin.describe()
                    ));
                }
                TraceValidation::Rejected { spec, run, detail, kept } => {
                    outcome.failures.push(pending.rejected(spec, &run, &detail, kept.as_ref()));
                }
                TraceValidation::ToolError(detail) => {
                    if tool_errors.insert(detail.clone()) {
                        outcome.failures.push(pending.tool_error(&detail));
                    }
                }
            }
        }
        for (origin, scenario) in &self.untraced {
            console.line(&format!(
                "quint: {scenario} {} not validated: no spec trace (a schedule row the spec has \
                 no action for, or a guard that did not hold)",
                origin.describe()
            ));
        }
        not_validated += self.untraced.len();
        if !self.pending.is_empty() || !self.untraced.is_empty() {
            console.line(&format!(
                "quint {}: {validated} validated, {not_validated} not validated",
                quint.version()
            ));
        }
        outcome.quint =
            Some(QuintReport { version: quint.version().to_owned(), traces_validated: validated });
    }
}

impl Origin {
    fn describe(&self) -> String {
        match self {
            Self::Seed(seed) => format!("seed={seed}"),
            Self::File(path) => format!("file={}", path.display()),
        }
    }
}

impl PendingTrace {
    /// The failure of a trace Quint rejected.
    fn rejected(
        &self,
        spec: &str,
        run: &str,
        detail: &str,
        kept: Option<&(PathBuf, PathBuf)>,
    ) -> FailureRecord {
        use std::fmt::Write as _;

        let mut cause = format!("quint rejected {spec} run {run}: {}", detail.trim());
        if let Some((module, output)) = kept {
            write!(cause, " (module {}, output {})", module.display(), output.display()).ok();
        }
        let (seed, reproduce, schedule) = match &self.origin {
            Origin::Seed(seed) => (Some(*seed), reproduce_seed(*seed, Some(&self.scenario)), None),
            Origin::File(path) => (None, reproduce_replay(path), Some(path.clone())),
        };
        FailureRecord {
            invariant: Some(self.scenario.clone()),
            schedule,
            ..FailureRecord::unplayed(FailureKind::QuintRejected, seed, cause, reproduce)
        }
    }

    /// The failure of a chunk Quint could not judge: attributed to no seed.
    fn tool_error(&self, detail: &str) -> FailureRecord {
        let reproduce = match &self.origin {
            Origin::Seed(seed) => reproduce_seed(*seed, Some(&self.scenario)),
            Origin::File(path) => reproduce_replay(path),
        };
        FailureRecord::unplayed(
            FailureKind::QuintError,
            None,
            format!("quint failed: {detail}"),
            reproduce,
        )
    }
}

/// The specs the invocation validates against, mapped ones and library bindings; both empty when
/// validation is off or no scenario of the invocation has a spec.
fn specs_involved(args: &Args) -> (Vec<Spec>, Vec<&'static SpecBinding>) {
    if args.validate_every == 0 {
        return (Vec::new(), Vec::new());
    }
    let scenario_of_file = |path: &Path| {
        let text = std::fs::read_to_string(path).ok()?;
        let table: toml::Table = text.parse().ok()?;
        table.get("invariant")?.as_str()?.parse::<Invariant>().ok()
    };
    let scenarios: Vec<Invariant> = args.replay.as_ref().map_or_else(
        || args.only.map_or_else(|| Invariant::ALL.to_vec(), |only| vec![only]),
        |path| scenario_of_file(path).into_iter().collect(),
    );
    let mut specs: Vec<Spec> = scenarios.iter().copied().filter_map(spec_of_scenario).collect();
    specs.dedup();
    let mut bindings: Vec<&'static SpecBinding> = Vec::new();
    for binding in scenarios.into_iter().filter_map(binding_of_scenario) {
        if !bindings.contains(&binding) {
            bindings.push(binding);
        }
    }
    (specs, bindings)
}

/// Probe `quint` for the specs the invocation involves. `Ok(None)` when it involves none.
fn probe_quint(args: &Args) -> Result<Option<Quint>, String> {
    let (specs, bindings) = specs_involved(args);
    if specs.is_empty() && bindings.is_empty() {
        return Ok(None);
    }
    Quint::probe(&specs, &bindings, &dst_artifact_dir()).map(Some)
}

/// The outcome of an invocation `quint` refused before any seed ran.
fn refused(reason: &str, started: Instant) -> Outcome {
    eprintln!("dst: REFUSED quint: {reason}");
    Outcome {
        mode: Mode::Replay(None),
        seeds_run: 0,
        runs: Vec::new(),
        failures: vec![FailureRecord::unplayed(
            FailureKind::Refused,
            None,
            format!("quint: {reason}"),
            "cargo dst --validate-every 0".to_owned(),
        )],
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    }
}

/// Exit status of a finished run: 0 iff nothing failed. A usage error (2) never reaches here:
/// clap exits before a run starts.
fn exit_status(outcome: &Outcome) -> u8 {
    u8::from(!outcome.failures.is_empty())
}

/// Where the run's stdout lines go: stdout, and the log when it is written as the run prints.
struct Console {
    log: Option<std::fs::File>,
}

impl Console {
    /// Print only; the caller writes the log on completion.
    const fn stdout_only() -> Self {
        Self { log: None }
    }

    /// Print, and write each line to a fresh `output.log` as it prints.
    fn streaming() -> Result<Self> {
        let dir = dst_artifact_dir();
        std::fs::create_dir_all(&dir)
            .wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;
        let path = dir.join(LOG_FILE);
        let log =
            std::fs::File::create(&path).wrap_err_with(|| format!("create {}", path.display()))?;
        Ok(Self { log: Some(log) })
    }

    fn line(&mut self, text: &str) {
        println!("{text}");
        self.mirror(text);
    }

    /// Write `text` to the log only.
    fn mirror(&mut self, text: &str) {
        use std::io::Write as _;

        if let Some(log) = &mut self.log
            && let Err(error) = writeln!(log, "{text}")
        {
            eprintln!("dst: cannot write {LOG_FILE}: {error}");
        }
    }
}

fn run(args: &Args) -> Result<Outcome> {
    let started = Instant::now();
    let quint = match probe_quint(args) {
        Ok(quint) => quint,
        Err(reason) => {
            let mut outcome = refused(&reason, started);
            finish(&mut outcome, started, Console::stdout_only(), None)?;
            return Ok(outcome);
        }
    };
    let mut validation = Validation::new(quint.as_ref(), args.validate_every);
    if let Some(path) = &args.replay {
        let mut console = Console::stdout_only();
        let mut outcome = run_replay(path, started, &mut console, &mut validation);
        validation.conclude(&mut outcome, &mut console);
        finish(&mut outcome, started, console, quint.as_ref())?;
        return Ok(outcome);
    }
    match (args.seeds, args.budget) {
        (None, None) => {
            let seed = args.seed.unwrap_or_else(fresh_seed);
            let mut console = Console::stdout_only();
            console.line(&format!("seed: {seed}"));
            let mut outcome = run_single(seed, args.only, started, &mut console, &mut validation);
            validation.conclude(&mut outcome, &mut console);
            finish(&mut outcome, started, console, quint.as_ref())?;
            Ok(outcome)
        }
        (seeds, budget) => {
            let root = fresh_seed();
            let mut console = Console::streaming().wrap_err("creating DST artifacts")?;
            console.line(&format!("sweep root seed: {root}"));
            let limit =
                seeds.map_or_else(|| Limit::Budget(budget.unwrap_or_default()), Limit::Count);
            let mut outcome = sweep_with_corpus(
                &corpus_root(),
                root,
                limit,
                args,
                started,
                &mut console,
                &mut validation,
            );
            validation.conclude(&mut outcome, &mut console);
            finish(&mut outcome, started, console, quint.as_ref())?;
            Ok(outcome)
        }
    }
}

/// Replay the corpus under `corpus` (every entry, whatever the budget), then the fresh seeds of the
/// sweep: the corpus lines print first and its failures lead the outcome's.
fn sweep_with_corpus(
    corpus: &Path,
    root: RootSeed,
    limit: Limit,
    args: &Args,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let corpus_failures = replay_corpus(corpus, args.only, console, validation);
    let mut outcome = run_sweep(root, limit, args, started, console, validation);
    outcome.failures.splice(0..0, corpus_failures);
    outcome
}

/// The promoted corpus (ADR-0398): one directory per scenario, one schedule file per entry.
fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("dst-corpus")
}

/// The entries of `dir`, in path order.
fn sorted_paths(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = std::fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<PathBuf>>>()?;
    paths.sort();
    Ok(paths)
}

/// Replay every corpus entry under `root` (only `only`'s directory when set), printing
/// `corpus: <path> ok|FAILED` as each finishes. A root that does not exist is an empty corpus; any
/// other error reading it fails. An entry that does not parse, or sits outside a scenario
/// directory, fails; nothing is skipped.
fn replay_corpus(
    root: &Path,
    only: Option<Invariant>,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Vec<FailureRecord> {
    let mut failures = Vec::new();
    let mut report = |path: &Path, failure: Option<FailureRecord>| {
        let state = if failure.is_none() { "ok" } else { "FAILED" };
        console.line(&format!("corpus: {} {state}", path.display()));
        failures.extend(failure);
    };
    // A failure of the corpus walk's structure: no file replay reproduces it, any sweep does.
    let structural = |cause: String| {
        Some(FailureRecord::unplayed(
            FailureKind::ScheduleFile,
            None,
            cause,
            "cargo dst --seeds 1".to_owned(),
        ))
    };
    let directories = match sorted_paths(root) {
        Ok(directories) => directories,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return failures,
        Err(error) => {
            let cause = format!("{}: cannot list the corpus: {error}", root.display());
            report(root, structural(cause));
            return failures;
        }
    };
    for directory in directories {
        let scenario = directory
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.parse::<Invariant>().ok());
        let Some(scenario) = scenario.filter(|_| directory.is_dir()) else {
            let cause = format!(
                "{}: the corpus holds only directories named after a catalogue scenario",
                directory.display()
            );
            report(&directory, structural(cause));
            continue;
        };
        if only.is_some_and(|only| only != scenario) {
            continue;
        }
        let files = match sorted_paths(&directory) {
            Ok(files) => files,
            Err(error) => {
                let cause = format!("{}: cannot list the directory: {error}", directory.display());
                report(&directory, structural(cause));
                continue;
            }
        };
        for file in files {
            report(&file, replay_corpus_entry(&file, scenario, validation));
        }
    }
    failures
}

/// Replay one corpus entry: it must parse and replay green as the scenario of its directory. The
/// failure, when it does not.
fn replay_corpus_entry(
    file: &Path,
    scenario: Invariant,
    validation: &mut Validation<'_>,
) -> Option<FailureRecord> {
    let unreplayed = |kind, cause| Some(FailureRecord::of_file(kind, None, cause, file));
    let schedule = match ScheduleFile::read(file) {
        Ok(schedule) => schedule,
        Err(error) => return unreplayed(FailureKind::ScheduleFile, error.to_string()),
    };
    let report = match execute_replay(&schedule) {
        Ok(report) => report,
        Err(cause) => return unreplayed(FailureKind::Harness, cause),
    };
    validation.offer_file(file, &report);
    let name = scenario.as_canonical();
    let result = report
        .invariants
        .iter()
        .find(|result| result.status == InvariantStatus::Fail || result.name != name)?;
    let cause = match (&result.status, &result.cause) {
        (InvariantStatus::Fail, Some(cause)) => cause.clone(),
        (InvariantStatus::Fail, None) => "invariant evaluator reported failure".to_owned(),
        (InvariantStatus::Pass, _) => {
            format!("the entry selects {} but sits in the directory of {name}", result.name)
        }
    };
    Some(FailureRecord {
        invariant: Some(result.name.clone()),
        tick: result.tick,
        host: result.host.clone(),
        ..FailureRecord::of_file(FailureKind::Corpus, Some(report.seed), cause, file)
    })
}

/// Replay one schedule file with no twin check and print its result lines.
fn run_replay(
    path: &Path,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let failed = |failure: FailureRecord| Outcome {
        mode: Mode::Replay(None),
        seeds_run: 0,
        runs: Vec::new(),
        failures: vec![failure],
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    };
    let schedule = match ScheduleFile::read(path) {
        Ok(schedule) => schedule,
        Err(error) => {
            let cause = error.to_string();
            return failed(FailureRecord::of_file(FailureKind::ScheduleFile, None, cause, path));
        }
    };
    let report = match execute_replay(&schedule) {
        Ok(report) => report,
        Err(cause) => {
            return failed(FailureRecord::of_file(FailureKind::Harness, None, cause, path));
        }
    };
    let seed = report.seed;
    validation.offer_file(path, &report);
    let mut run = SeedRun::new(seed, report, &[]);
    // Whatever failed, replaying the same file reproduces it; re-planning the seed would not.
    for failure in &mut run.failures {
        failure.reproduce = reproduce_replay(path);
    }
    for line in seed_lines(&run) {
        console.line(&line);
    }
    Outcome {
        mode: Mode::Replay(Some(seed)),
        seeds_run: 1,
        failures: run.failures.clone(),
        runs: vec![run],
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    }
}

/// Execute a stored schedule once; a harness that cannot be composed, or that panics, is an `Err`
/// naming what happened.
fn execute_replay(schedule: &ScheduleFile) -> Result<RunReport, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Harness::replay(schedule))) {
        Ok(result) => result.map_err(|err| format!("DST harness failed to compose: {err}")),
        Err(payload) => Err(format!("DST harness panicked: {}", panic_detail(payload.as_ref()))),
    }
}

/// The text of a panic payload.
fn panic_detail(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a non-text panic payload".to_owned())
}

/// Write the failure files, stamp the wall clock, write the artifacts and print the failure blocks.
/// The artifacts are written whatever failed before them; a write error is returned once the
/// failure blocks are printed, and in place of the success line.
fn finish(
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

/// Write the schedule of every failing fresh seed to `failures/<invariant>-<seed>.toml` and record
/// the path on the failure. A twin mismatch or an insensitive scenario has no schedule to write; a
/// replayed file and a corpus entry already are one. A file that cannot be written is a
/// `schedule-file` failure of its own, recorded after the others; the failure it belongs to keeps
/// no schedule path.
fn write_failure_files(
    outcome: &mut Outcome,
    plan_of: impl Fn(RootSeed, Invariant) -> ScheduleFile,
    quint: Option<&Quint>,
) {
    if matches!(outcome.mode, Mode::Replay(_)) {
        return;
    }
    let dir = dst_artifact_dir().join(FAILURES_DIR);
    let mut write_errors = Vec::new();
    let shrinkable = |failure: &&mut FailureRecord| {
        failure.schedule.is_none()
            && matches!(failure.kind, FailureKind::Invariant | FailureKind::QuintRejected)
    };
    for failure in outcome.failures.iter_mut().filter(shrinkable) {
        let (Some(seed), Some(invariant)) = (
            failure.seed,
            failure.invariant.as_deref().and_then(|name| name.parse::<Invariant>().ok()),
        ) else {
            continue;
        };
        let path = dir.join(format!("{}-{seed}.toml", invariant.as_canonical()));
        let written = std::fs::create_dir_all(&dir)
            .wrap_err_with(|| format!("create_dir_all({})", dir.display()))
            .and_then(|()| {
                let plan = plan_of(seed, invariant);
                let shrunk = match (failure.kind, quint) {
                    (FailureKind::QuintRejected, Some(quint)) => {
                        shrink_rejected_plan(&plan, invariant, quint)
                    }
                    _ => shrink_failing_plan(&plan, invariant),
                };
                shrunk.write(&path).wrap_err_with(|| format!("write {}", path.display()))
            });
        match written {
            Ok(()) => failure.schedule = Some(path),
            Err(error) => write_errors.push(FailureRecord {
                invariant: failure.invariant.clone(),
                ..FailureRecord::unplayed(
                    FailureKind::ScheduleFile,
                    failure.seed,
                    format!("cannot write the failure file {}: {error:#}", path.display()),
                    failure.reproduce.clone(),
                )
            }),
        }
    }
    outcome.failures.extend(write_errors);
}

/// `plan` less every row the failure of `invariant` does not need (ADR-0399): a candidate stands
/// when its replay still fails `invariant`, by any cause. A candidate that cannot be replayed does
/// not stand.
fn shrink_failing_plan(plan: &ScheduleFile, invariant: Invariant) -> ScheduleFile {
    let name = invariant.as_canonical();
    shrink_schedule(plan, |candidate| {
        execute_replay(candidate)
            .is_ok_and(|report| report.failures.iter().any(|failure| failure.invariant == name))
    })
}

/// `plan` less every row Quint's rejection does not need (ADR-0399): a candidate stands when its
/// replay yields a `spec_trace` and Quint still rejects it. A candidate that cannot be replayed,
/// or that has no `spec_trace`, does not stand.
fn shrink_rejected_plan(plan: &ScheduleFile, invariant: Invariant, quint: &Quint) -> ScheduleFile {
    let name = invariant.as_canonical();
    shrink_schedule(plan, |candidate| {
        let Ok(report) = execute_replay(candidate) else { return false };
        let result = report
            .invariants
            .iter()
            .find(|result| result.name == name && result.status == InvariantStatus::Pass);
        quint_still_rejects(result.and_then(|result| result.spec_trace.as_ref()), |trace| {
            verdict_of(quint.validate(std::slice::from_ref(trace), false).remove(0))
        })
    })
}

/// A trace's validation as the verdict the shrink oracle judges.
fn verdict_of(validation: TraceValidation) -> Verdict {
    match validation {
        TraceValidation::Validated => Verdict::Pass,
        TraceValidation::Rejected { detail, .. } => Verdict::Rejected { detail },
        TraceValidation::NotValidated(detail) | TraceValidation::ToolError(detail) => {
            Verdict::ToolError { detail }
        }
    }
}

/// A seed worker's answer.
struct SeedAnswer {
    index: u64,
    seed: RootSeed,
    result: Result<(RunReport, Vec<TwinMismatch>), String>,
}

/// Run one seed, its twin check when `twin`. A harness that cannot be composed, or that panics, is
/// an `Err` naming what happened; the seed's reproduce line is the failure record's.
fn execute_seed(
    seed: RootSeed,
    only: Option<Invariant>,
    twin: bool,
) -> Result<(RunReport, Vec<TwinMismatch>), String> {
    std::panic::catch_unwind(|| run_seed(seed, only, twin)).unwrap_or_else(|payload| {
        Err(format!("DST harness panicked: {}", panic_detail(payload.as_ref())))
    })
}

fn run_seed(
    seed: RootSeed,
    only: Option<Invariant>,
    twin: bool,
) -> Result<(RunReport, Vec<TwinMismatch>), String> {
    let compose =
        |err: overdrive_sim::harness::HarnessError| format!("DST harness failed to compose: {err}");
    let harness = only.map_or_else(Harness::new, |inv| Harness::new().only(inv));
    if twin {
        let TwinnedReport { report, mismatches } = harness.run_twinned(seed).map_err(compose)?;
        Ok((report, mismatches))
    } else {
        Ok((harness.run(seed).map_err(compose)?, Vec::new()))
    }
}

/// Run `seed` with its twin check and print its result lines.
fn run_single(
    seed: RootSeed,
    only: Option<Invariant>,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let answer = SeedAnswer { index: 0, seed, result: execute_seed(seed, only, true) };
    let (run, failures) = absorb(answer, console);
    if let Some(run) = &run {
        validation.offer_seed(0, run);
    }
    let runs: Vec<SeedRun> = run.into_iter().collect();
    let failures = runs.iter().flat_map(|run| run.failures.clone()).chain(failures).collect();
    Outcome {
        mode: Mode::Single(seed),
        seeds_run: 1,
        runs,
        failures,
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    }
}

/// Turn a worker's answer into a seed run (printing its lines) or a harness failure.
fn absorb(answer: SeedAnswer, console: &mut Console) -> (Option<SeedRun>, Vec<FailureRecord>) {
    match answer.result {
        Ok((report, mismatches)) => {
            let run = SeedRun::new(answer.seed, report, &mismatches);
            for line in seed_lines(&run) {
                console.line(&line);
            }
            (Some(run), Vec::new())
        }
        Err(cause) => {
            let failure = FailureRecord::unplayed(
                FailureKind::Harness,
                Some(answer.seed),
                cause,
                reproduce_seed(answer.seed, None),
            );
            (None, vec![failure])
        }
    }
}

/// What a sweep keeps of the seeds it ran: counts, failures, the digests the sensitivity gate
/// needs and the few runs the summary reads, never every seed's report.
#[derive(Default)]
struct SweepLedger {
    seeds_run: usize,
    first: Option<(u64, SeedRun)>,
    earliest_failing: BTreeMap<String, (u64, SeedRun)>,
    run_failures: Vec<(u64, FailureRecord)>,
    harness_failures: Vec<(u64, FailureRecord)>,
    digests: DigestLedger,
}

impl SweepLedger {
    fn record(&mut self, index: u64, run: Option<SeedRun>, harness_failures: Vec<FailureRecord>) {
        self.seeds_run += 1;
        self.harness_failures.extend(harness_failures.into_iter().map(|failure| (index, failure)));
        let Some(run) = run else { return };
        self.digests.record(&run);
        self.run_failures.extend(run.failures.iter().cloned().map(|failure| (index, failure)));
        for result in run.report.invariants.iter().filter(|r| r.status == InvariantStatus::Fail) {
            let earlier =
                self.earliest_failing.get(&result.name).is_some_and(|(seen, _)| *seen <= index);
            if !earlier {
                self.earliest_failing.insert(result.name.clone(), (index, run.clone()));
            }
        }
        if self.first.as_ref().is_none_or(|(seen, _)| index < *seen) {
            self.first = Some((index, run));
        }
    }

    fn into_outcome(mut self, root: RootSeed, started: Instant) -> Outcome {
        let (distinct, insensitive) = self.digests.gate(root);
        let mut retained: BTreeMap<u64, SeedRun> = self.earliest_failing.into_values().collect();
        retained.extend(self.first);
        self.run_failures.sort_by_key(|(index, _)| *index);
        self.harness_failures.sort_by_key(|(index, _)| *index);
        let failures = self
            .run_failures
            .into_iter()
            .chain(self.harness_failures)
            .map(|(_, failure)| failure)
            .chain(insensitive)
            .collect();
        Outcome {
            mode: Mode::Sweep(root),
            seeds_run: self.seeds_run,
            runs: retained.into_values().collect(),
            failures,
            distinct_traces: Some(distinct),
            quint: None,
            wall_clock: started.elapsed(),
        }
    }
}

/// Run a sweep of fresh seeds `RootSeed::sweep_seed(root, i)` on `--jobs` workers, each seed on
/// its own runtime, then apply the sensitivity gate.
fn run_sweep(
    root: RootSeed,
    limit: Limit,
    args: &Args,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let jobs = args.jobs.map_or_else(
        || std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        |jobs| usize::try_from(jobs).unwrap_or(usize::MAX),
    );
    let next = AtomicU64::new(0);
    // The traces collected so far: a budgeted sweep keeps back the time to validate them.
    let collected = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel::<SeedAnswer>();
    let mut ledger = SweepLedger::default();

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let sender = sender.clone();
            let next = &next;
            let collected = &collected;
            std::thread::Builder::new()
                .stack_size(WORKER_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let reserve = validation_reserve(collected.load(Ordering::SeqCst));
                        if !limit.admits(index, started.elapsed() + reserve) {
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
            let (run, failures) = absorb(answer, console);
            if let Some(run) = &run {
                validation.offer_seed(index, run);
                collected.store(validation.pending.len(), Ordering::SeqCst);
            }
            ledger.record(index, run, failures);
        }
    });

    ledger.into_outcome(root, started)
}

/// One scenario's semantic digests over the fresh seeds, kept as the count and the distinct set.
struct ScenarioDigests {
    seeds: usize,
    distinct: BTreeSet<TraceDigest>,
    host: String,
}

/// Semantic digests per scenario over the fresh seeds, for the sensitivity gate.
#[derive(Default)]
struct DigestLedger {
    scenarios: BTreeMap<String, ScenarioDigests>,
}

impl DigestLedger {
    fn record(&mut self, run: &SeedRun) {
        for result in &run.report.invariants {
            let seen = self.scenarios.entry(result.name.clone()).or_insert_with(|| {
                ScenarioDigests { seeds: 0, distinct: BTreeSet::new(), host: result.host.clone() }
            });
            seen.seeds += 1;
            seen.distinct.insert(result.semantic_digest);
        }
    }

    /// Distinct semantic digests per scenario, and a failure for every scenario that saw one
    /// digest over enough seeds.
    fn gate(&self, root: RootSeed) -> (BTreeMap<String, usize>, Vec<FailureRecord>) {
        let mut distinct = BTreeMap::new();
        let mut failures = Vec::new();
        for (name, seen) in &self.scenarios {
            distinct.insert(name.clone(), seen.distinct.len());
            if sensitivity(&seen.digests_for_gate()) != Sensitivity::Insensitive {
                continue;
            }
            failures.push(FailureRecord {
                kind: FailureKind::Insensitive,
                seed: Some(root),
                invariant: Some(name.clone()),
                tick: 0,
                host: seen.host.clone(),
                cause: format!(
                    "insensitive: {n} seeds produced one semantic trace digest; no seed changes \
                     what this scenario does",
                    n = seen.seeds
                ),
                reproduce: format!("cargo dst --seeds 32 --only {name}"),
                schedule: None,
            });
        }
        (distinct, failures)
    }
}

impl ScenarioDigests {
    /// A digest list with this scenario's verdict under `sensitivity`: the distinct set, padded
    /// with repeats to `SENSITIVITY_MIN_SEEDS` (or to the seed count, when fewer).
    fn digests_for_gate(&self) -> Vec<TraceDigest> {
        let mut digests: Vec<TraceDigest> = self.distinct.iter().copied().collect();
        let wanted = self.seeds.min(SENSITIVITY_MIN_SEEDS).max(digests.len());
        if let Some(first) = digests.first().copied() {
            digests.resize(wanted, first);
        }
        digests
    }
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
fn failure_block_lines(failure: &FailureRecord) -> Vec<String> {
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

fn print_failure_block(failure: &FailureRecord) {
    for line in failure_block_lines(failure) {
        eprintln!("{line}");
    }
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
struct Summary {
    seed: Option<u64>,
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
    /// Quint validation: absent when none ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    quint: Option<QuintReport>,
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
    seed: Option<u64>,
    invariant: Option<String>,
    tick: u64,
    host: String,
    cause: String,
    reproduce: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule: Option<String>,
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

/// The closing lines of the log: the success line, or one `FAILED` line per failure.
fn tail_lines(outcome: &Outcome) -> Vec<String> {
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
fn log_text(outcome: &Outcome) -> String {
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
fn write_artifacts(outcome: &Outcome) -> Result<()> {
    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;
    let log_path = dir.join(LOG_FILE);
    std::fs::write(&log_path, log_text(outcome))
        .wrap_err_with(|| format!("write {}", log_path.display()))?;
    write_summary(outcome)
}

/// The `summary.json` content of a finished run.
fn build_summary(outcome: &Outcome) -> Summary {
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

fn write_summary(outcome: &Outcome) -> Result<()> {
    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;

    let summary = build_summary(outcome);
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
        overdrive_sim::Harness::plan(RootSeed::new(21), scenario)
            .write(&good)
            .expect("plan writes");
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
        let bad_at =
            position(&failed_line).unwrap_or_else(|| panic!("{failed_line} missing in {log}"));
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

        let outcome =
            run_replay(&file, Instant::now(), &mut Console::stdout_only(), &mut Validation::off());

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

        let outcome =
            run_replay(&file, Instant::now(), &mut Console::stdout_only(), &mut Validation::off());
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
    /// counts as still failing only if its replay yields a `spec_trace` and Quint still rejects
    /// it; a candidate whose `spec_trace` is `None` is not a failure and never reaches Quint.
    #[test]
    fn a_quint_rejection_shrink_candidate_stands_only_with_a_spec_trace_that_quint_still_rejects() {
        use quint::verdict::Verdict;

        let trace =
            SpecTrace::NodeVolume(Err(overdrive_sim::NotValidated("a trace for the oracle")));
        let rejected =
            || Verdict::Rejected { detail: "Expect condition does not hold true".into() };

        assert!(quint_still_rejects(Some(&trace), |_| rejected()));
        assert!(!quint_still_rejects(Some(&trace), |_| Verdict::Pass));
        assert!(
            !quint_still_rejects(Some(&trace), |_| Verdict::ToolError { detail: "boom".into() }),
            "a tool error is not a rejection"
        );
        assert!(!quint_still_rejects(None, |_| unreachable!(
            "a candidate with no spec_trace is not sent to Quint"
        )),);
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
        let mut outcome =
            outcome_of(report_of(seed, vec![passing_result("scenario-a", digest(1))]));

        let without = serde_json::to_value(build_summary(&outcome)).expect("serialises");
        assert!(without.get("quint").is_none(), "no validation, no quint field: {without}");

        outcome.quint = Some(QuintReport { version: "0.33.1".to_owned(), traces_validated: 3 });
        let with = serde_json::to_value(build_summary(&outcome)).expect("serialises");
        assert_eq!(
            with["quint"],
            serde_json::json!({ "version": "0.33.1", "traces_validated": 3 })
        );
    }

    /// Criterion: a budgeted sweep keeps back the time to validate the traces it collected: one
    /// chunk's estimate per ten traces, none when nothing was collected.
    #[test]
    fn a_budgeted_sweep_reserves_time_for_the_chunks_it_has_collected() {
        assert_eq!(validation_reserve(0), Duration::ZERO);
        assert_eq!(validation_reserve(1), VALIDATION_ESTIMATE_PER_CHUNK);
        assert_eq!(validation_reserve(10), VALIDATION_ESTIMATE_PER_CHUNK);
        assert_eq!(validation_reserve(11), VALIDATION_ESTIMATE_PER_CHUNK * 2);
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
