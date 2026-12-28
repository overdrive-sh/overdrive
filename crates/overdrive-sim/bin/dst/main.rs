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
//!   `summary::Summary`).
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

mod cli;
mod corpus;
mod failure;
mod seed;
mod summary;
mod validation;

/// Quint trace validation: the renderer, the verdicts and the `quint` spawn. The
/// library names none of them (ADR-0401, ADR-0402).
mod quint;

#[cfg(test)]
mod tests;

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);

use crate::cli::{Args, Limit};
use crate::corpus::{corpus_root, run_replay, sweep_with_corpus};
use crate::seed::{fresh_seed, run_single};
use crate::summary::{Console, Outcome, finish};
use crate::validation::{Validation, probe_quint, refused};
use clap::Parser as _;
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr as _;
use overdrive_sim::ScheduleFile;
use std::process::ExitCode;
use std::time::Instant;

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

/// Exit status of a finished run: 0 iff nothing failed. A usage error (2) never reaches here:
/// clap exits before a run starts.
pub fn exit_status(outcome: &Outcome) -> u8 {
    u8::from(!outcome.failures.is_empty())
}

pub fn run(args: &Args) -> Result<Outcome> {
    let started = Instant::now();
    let replay = args.replay.as_deref().map(ScheduleFile::read);
    let quint = match probe_quint(args, replay.as_ref()) {
        Ok(quint) => quint,
        Err(reason) => {
            let mut outcome = refused(&reason, started);
            finish(&mut outcome, started, Console::stdout_only(), None)?;
            return Ok(outcome);
        }
    };
    let mut validation = Validation::new(quint.as_ref(), args.validate_every, args.worker_jobs());
    if let (Some(path), Some(read)) = (&args.replay, replay) {
        let mut console = Console::stdout_only();
        let mut outcome = run_replay(path, read, started, &mut console, &mut validation);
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
