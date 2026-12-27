//! The promoted corpus and `--replay`: walking the corpus, replaying a schedule file.

use crate::cli::{Args, Limit, Mode};
use crate::failure::{FailureKind, FailureRecord, reproduce_replay};
use crate::seed::{SeedRun, run_sweep};
use crate::summary::{Console, Outcome, seed_lines};
use crate::validation::Validation;
use color_eyre::eyre::Result;
use overdrive_sim::{
    Harness, Invariant, InvariantStatus, RootSeed, RunReport, ScheduleFile, ScheduleFileError,
};
use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;

/// Replay the corpus under `corpus` (every entry, whatever the budget), then the fresh seeds of the
/// sweep: the corpus lines print first and its failures lead the outcome's.
pub fn sweep_with_corpus(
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
pub fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("dst-corpus")
}

/// The entries of `dir`, in path order.
pub fn sorted_paths(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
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
pub fn replay_corpus(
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
pub fn replay_corpus_entry(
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

/// Replay one schedule file with no twin check and print its result lines. `read` is the one
/// read of `path`; a failed read is the replay's `schedule-file` failure.
pub fn run_replay(
    path: &Path,
    read: Result<ScheduleFile, ScheduleFileError>,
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
    let schedule = match read {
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
pub fn execute_replay(schedule: &ScheduleFile) -> Result<RunReport, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Harness::replay(schedule))) {
        Ok(result) => result.map_err(|err| format!("DST harness failed to compose: {err}")),
        Err(payload) => Err(format!("DST harness panicked: {}", panic_detail(payload.as_ref()))),
    }
}

/// The text of a panic payload.
pub fn panic_detail(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a non-text panic payload".to_owned())
}
