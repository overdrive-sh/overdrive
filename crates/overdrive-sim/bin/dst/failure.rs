//! A run's failures: their records, the shrink drivers and the failure files.

use crate::cli::Mode;
use crate::corpus::execute_replay;
use crate::quint::Quint;
use crate::quint::Validation as TraceValidation;
use crate::quint::verdict::Verdict;
use crate::summary::{Outcome, dst_artifact_dir};
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr as _;
use overdrive_sim::{
    Invariant, InvariantStatus, NotValidated, RootSeed, ScheduleFile, SpecRun,
    shrink::shrink_schedule,
};
use std::path::Path;
use std::path::PathBuf;

/// The failure files' directory under the artifact directory.
pub const FAILURES_DIR: &str = "failures";

/// What a failure is (`summary.json` `failures[].kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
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
    pub const fn as_str(self) -> &'static str {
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
pub struct FailureRecord {
    pub kind: FailureKind,
    /// The failing run's seed; absent when no run of a seed happened (a file that never parsed or
    /// replayed, a corpus walk that could not read its directory).
    pub seed: Option<RootSeed>,
    pub invariant: Option<String>,
    pub tick: u64,
    pub host: String,
    pub cause: String,
    pub reproduce: String,
    /// The failure file written for this failure, when one was.
    pub schedule: Option<PathBuf>,
}

impl FailureRecord {
    /// A failure with no scenario result and no tick.
    pub fn unplayed(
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
    pub fn of_file(kind: FailureKind, seed: Option<RootSeed>, cause: String, path: &Path) -> Self {
        Self::unplayed(kind, seed, cause, reproduce_replay(path))
    }
}

/// The command that reproduces a failure of the schedule file at `path`. A path the shell would
/// split or expand is single-quoted, so the line pastes as written.
pub fn reproduce_replay(path: &Path) -> String {
    format!("cargo dst --replay {}", shell_word(&path.display().to_string()))
}

/// `word` as one shell word: bare when it holds nothing the shell treats specially, otherwise
/// single-quoted with an embedded `'` written `'\''`.
pub fn shell_word(word: &str) -> String {
    const SPECIAL: &str = "$;&|()<>\"'\\*?[]{}~#`";
    if !word.is_empty() && !word.chars().any(|c| c.is_whitespace() || SPECIAL.contains(c)) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The shrink oracle of a Quint rejection: a candidate stands only when its replay yielded a
/// replay is `Some(Ok(run))` and Quint still rejects that run. A candidate that is `None` (a world
/// with no spec) or `Some(Err(NotValidated))` (an off-spec row, a guard that did not hold) is not
/// a failure and is never sent to Quint.
pub fn quint_still_rejects(
    spec_trace: Option<&Result<SpecRun, NotValidated>>,
    verdict_of: impl FnOnce(&SpecRun) -> Verdict,
) -> bool {
    spec_trace
        .and_then(|outcome| outcome.as_ref().ok())
        .is_some_and(|run| matches!(verdict_of(run), Verdict::Rejected { .. }))
}

/// Write the schedule of every failing fresh seed to `failures/<invariant>-<seed>.toml` and record
/// the path on the failure. A twin mismatch or an insensitive scenario has no schedule to write; a
/// replayed file and a corpus entry already are one. A file that cannot be written is a
/// `schedule-file` failure of its own, recorded after the others; the failure it belongs to keeps
/// no schedule path.
pub fn write_failure_files(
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
pub fn shrink_failing_plan(plan: &ScheduleFile, invariant: Invariant) -> ScheduleFile {
    let name = invariant.as_canonical();
    shrink_schedule(plan, |candidate| {
        execute_replay(candidate)
            .is_ok_and(|report| report.failures.iter().any(|failure| failure.invariant == name))
    })
}

/// `plan` less every row Quint's rejection does not need (ADR-0399): a candidate stands when its
/// replay is `Some(Ok(run))` and Quint still rejects that run. A candidate that cannot be
/// replayed, or whose replay is not a validated run, does not stand.
pub fn shrink_rejected_plan(
    plan: &ScheduleFile,
    invariant: Invariant,
    quint: &Quint,
) -> ScheduleFile {
    let name = invariant.as_canonical();
    shrink_schedule(plan, |candidate| {
        let Ok(report) = execute_replay(candidate) else { return false };
        let result = report
            .invariants
            .iter()
            .find(|result| result.name == name && result.status == InvariantStatus::Pass);
        quint_still_rejects(result.and_then(|result| result.spec_trace.as_ref()), |run| {
            verdict_of(quint.validate(&[Ok(run.clone())], false).remove(0))
        })
    })
}

/// A trace's validation as the verdict the shrink oracle judges.
pub fn verdict_of(validation: TraceValidation) -> Verdict {
    match validation {
        TraceValidation::Validated => Verdict::Pass,
        TraceValidation::Rejected { detail, .. } => Verdict::Rejected { detail },
        TraceValidation::NotValidated(detail) | TraceValidation::ToolError(detail) => {
            Verdict::ToolError { detail }
        }
    }
}
