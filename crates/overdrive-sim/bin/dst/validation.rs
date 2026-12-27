//! The Quint validation offering by cadence: which traces of which runs are offered, what Quint said, and the refusal when `quint` cannot be probed.

use crate::cli::{Args, Mode};
use crate::failure::{FailureKind, FailureRecord, reproduce_replay};
use crate::quint::Quint;
use crate::quint::Validation as TraceValidation;
use crate::quint::render::MAX_RUNS_PER_CHUNK;
use crate::seed::{SeedRun, reproduce_seed};
use crate::summary::{Console, Outcome, QuintReport, dst_artifact_dir};
use color_eyre::eyre::Result;
use overdrive_sim::{
    Invariant, InvariantStatus, NotValidated, RootSeed, RunReport, SpecCoverage, SpecRun,
    spec::SpecBinding, spec_coverage,
};
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

/// Whether the trace of the fresh seed at `index` is validated: every Nth, the first included;
/// `0` validates none.
pub const fn validates_fresh_seed(validate_every: u64, index: u64) -> bool {
    validate_every != 0 && index.is_multiple_of(validate_every)
}

/// Whether a corpus entry or a replayed file with a spec is validated: always, unless `0`.
pub const fn validates_stored_schedule(validate_every: u64) -> bool {
    validate_every != 0
}

/// Wall time one chunk of validation is expected to take, for the budget's reserve.
pub const VALIDATION_ESTIMATE_PER_CHUNK: Duration = Duration::from_secs(5);

/// The wall time a sweep keeps back for validating `traces` already collected: no seed starts
/// once the remaining budget no longer covers it.
pub fn validation_reserve(traces: usize) -> Duration {
    let chunks = u32::try_from(traces.div_ceil(MAX_RUNS_PER_CHUNK)).unwrap_or(u32::MAX);
    VALIDATION_ESTIMATE_PER_CHUNK.saturating_mul(chunks)
}

/// Where a trace came from, and so how its failure reproduces.
#[derive(Debug, Clone)]
pub enum Origin {
    /// A fresh seed.
    Seed(RootSeed),
    /// A schedule file: a corpus entry or a replayed file.
    File(PathBuf),
}

/// A spec-covered trace of a passing scenario, awaiting its verdict.
pub struct PendingTrace {
    pub origin: Origin,
    pub scenario: String,
    pub trace: Result<SpecRun, NotValidated>,
}

/// The spec binding of a scenario the library binds.
pub const fn binding_of_scenario(scenario: Invariant) -> Option<&'static SpecBinding> {
    match spec_coverage(scenario) {
        SpecCoverage::Covered(binding) => Some(binding),
        SpecCoverage::Uncovered => None,
    }
}

/// Quint validation across one invocation: which traces are offered, and what Quint said.
pub struct Validation<'quint> {
    pub quint: Option<&'quint Quint>,
    pub every: u64,
    pub pending: Vec<PendingTrace>,
}

impl<'quint> Validation<'quint> {
    /// No validation: nothing is offered and nothing is reported.
    #[cfg(test)]
    pub const fn off() -> Self {
        Self { quint: None, every: 0, pending: Vec::new() }
    }

    pub const fn new(quint: Option<&'quint Quint>, every: u64) -> Self {
        Self { quint, every, pending: Vec::new() }
    }

    /// Offer the traces of the passing, spec-covered scenarios of `report` under `origin`.
    pub fn offer(&mut self, origin: &Origin, report: &RunReport) {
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
            }
        }
    }

    /// The offered traces that derived a run: only those spawn a `quint` run.
    pub fn derived(&self) -> usize {
        self.pending.iter().filter(|pending| pending.trace.is_ok()).count()
    }

    /// Offer a fresh seed's report when its index is scheduled.
    pub fn offer_seed(&mut self, index: u64, run: &SeedRun) {
        if validates_fresh_seed(self.every, index) {
            self.offer(&Origin::Seed(run.seed), &run.report);
        }
    }

    /// Offer a corpus entry's or replayed file's report.
    pub fn offer_file(&mut self, file: &Path, report: &RunReport) {
        if validates_stored_schedule(self.every) {
            self.offer(&Origin::File(file.to_path_buf()), report);
        }
    }

    /// Validate what was offered: print what was not validated, and add the failures and the
    /// `quint` summary entry to `outcome`.
    pub fn conclude(self, outcome: &mut Outcome, console: &mut Console) {
        let Some(quint) = self.quint else { return };
        let traces: Vec<Result<SpecRun, NotValidated>> =
            self.pending.iter().map(|p| p.trace.clone()).collect();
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
        if !self.pending.is_empty() {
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
    pub fn describe(&self) -> String {
        match self {
            Self::Seed(seed) => format!("seed={seed}"),
            Self::File(path) => format!("file={}", path.display()),
        }
    }
}

impl PendingTrace {
    /// The failure of a trace Quint rejected.
    pub fn rejected(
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
    pub fn tool_error(&self, detail: &str) -> FailureRecord {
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

/// Why the scenario of a replay file cannot be read, so validation cannot be planned for it.
#[derive(Debug, thiserror::Error)]
pub enum ReplayFileError {
    #[error("replay file {} cannot be read: {source}", path.display())]
    Unreadable { path: PathBuf, source: std::io::Error },
    #[error("replay file {} is not TOML: {source}", path.display())]
    NotToml { path: PathBuf, source: toml::de::Error },
    #[error("replay file {} has no `invariant` text", path.display())]
    NoInvariant { path: PathBuf },
    #[error("replay file {} names the unknown invariant `{name}`", path.display())]
    UnknownInvariant { path: PathBuf, name: String },
}

/// The scenario a replay file holds.
fn scenario_of_file(path: &Path) -> Result<Invariant, ReplayFileError> {
    let text = std::fs::read_to_string(path)
        .map_err(|source| ReplayFileError::Unreadable { path: path.to_path_buf(), source })?;
    let table: toml::Table = text
        .parse()
        .map_err(|source| ReplayFileError::NotToml { path: path.to_path_buf(), source })?;
    let name = table
        .get("invariant")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| ReplayFileError::NoInvariant { path: path.to_path_buf() })?;
    name.parse().map_err(|_| ReplayFileError::UnknownInvariant {
        path: path.to_path_buf(),
        name: name.to_owned(),
    })
}

/// The spec bindings the invocation validates against; empty when validation is off or no
/// scenario of the invocation has a spec.
pub fn bindings_involved(args: &Args) -> Result<Vec<&'static SpecBinding>, ReplayFileError> {
    if args.validate_every == 0 {
        return Ok(Vec::new());
    }
    let scenarios: Vec<Invariant> = match (&args.replay, args.only) {
        (Some(path), _) => vec![scenario_of_file(path)?],
        (None, Some(only)) => vec![only],
        (None, None) => Invariant::ALL.to_vec(),
    };
    let mut bindings: Vec<&'static SpecBinding> = Vec::new();
    for binding in scenarios.into_iter().filter_map(binding_of_scenario) {
        if !bindings.contains(&binding) {
            bindings.push(binding);
        }
    }
    Ok(bindings)
}

/// Probe `quint` for the bindings the invocation involves. `Ok(None)` when it involves none.
pub fn probe_quint(args: &Args) -> Result<Option<Quint>, String> {
    let bindings = bindings_involved(args).map_err(|error| error.to_string())?;
    if bindings.is_empty() {
        return Ok(None);
    }
    Quint::probe(&bindings, &dst_artifact_dir()).map(Some)
}

/// The outcome of an invocation `quint` refused before any seed ran.
pub fn refused(reason: &str, started: Instant) -> Outcome {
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
