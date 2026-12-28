//! The command line: the flags, their value parsers, and how a run chooses its seeds.

use clap::ArgGroup;
use clap::Parser;
use color_eyre::eyre::Result;
use overdrive_sim::{Invariant, RootSeed};
use std::path::PathBuf;
use std::str::FromStr as _;

#[derive(Parser, Debug)]
#[command(
    about = "Run the Overdrive DST harness",
    version,
    group(ArgGroup::new("mode").args(["seed", "seeds", "replay"]).multiple(false))
)]
pub struct Args {
    /// One run with this seed, plus its twin check.
    #[arg(long)]
    pub seed: Option<RootSeed>,
    /// Sweep: exactly this many fresh seeds derived from a fresh sweep root seed. Every Quint trace
    /// the run selects is validated before it ends.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pub seeds: Option<u64>,
    /// Replay one schedule file; never twinned. Conflicts with `--seed`, `--seeds` and
    /// `--only`.
    #[arg(long, value_name = "FILE")]
    pub replay: Option<PathBuf>,
    /// One bound on concurrent work: seeds in flight plus `quint test` processes in flight never
    /// exceed it (default: available parallelism).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pub jobs: Option<u64>,
    /// Run only the named scenario (e.g. `sim-observation-lww-converges`).
    #[arg(long, value_parser = parse_only, conflicts_with = "replay")]
    pub only: Option<Invariant>,
    /// Twin-check every Nth fresh seed of a sweep (a single seed is always twin-checked).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
    pub twin_every: u64,
    /// Validate the Quint trace of every Nth fresh seed (the first included); `0` turns Quint
    /// validation off (no probe, no `quint` required). A corpus entry or replayed file with a spec
    /// is always validated unless `0`.
    #[arg(long, default_value_t = 1)]
    pub validate_every: u64,
}

impl Args {
    /// `--jobs`, or the available parallelism: the workers that run seeds or `quint test`.
    pub fn worker_jobs(&self) -> usize {
        self.jobs.map_or_else(
            || std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
            |jobs| usize::try_from(jobs).unwrap_or(usize::MAX),
        )
    }
}

/// A scenario name, as clap's value parser: an unknown or removed name is a usage error (exit 2)
/// that lists the valid names.
pub fn parse_only(raw: &str) -> Result<Invariant, String> {
    Invariant::from_str(raw).map_err(|err| {
        let valid: Vec<&str> = Invariant::ALL.iter().map(|inv| inv.as_canonical()).collect();
        format!("{err}; valid names: {}", valid.join(", "))
    })
}

/// How the seeds of a run were chosen.
#[derive(Debug, Clone, Copy)]
pub enum Mode {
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
    pub const fn seed(self) -> Option<RootSeed> {
        match self {
            Self::Single(seed) | Self::Sweep(seed) | Self::Replay(Some(seed)) => Some(seed),
            Self::Replay(None) => None,
        }
    }
}
