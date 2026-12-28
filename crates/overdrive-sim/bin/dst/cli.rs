//! The command line: the flags, their value parsers, and how a run chooses its seeds.

use clap::ArgGroup;
use clap::Parser;
use color_eyre::eyre::Result;
use overdrive_sim::{Invariant, RootSeed};
use std::path::PathBuf;
use std::str::FromStr as _;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    about = "Run the Overdrive DST harness",
    version,
    group(ArgGroup::new("mode").args(["seed", "seeds", "budget", "replay"]).multiple(false))
)]
pub struct Args {
    /// One run with this seed, plus its twin check.
    #[arg(long)]
    pub seed: Option<RootSeed>,
    /// Sweep: this many fresh seeds derived from a fresh sweep root seed.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pub seeds: Option<u64>,
    /// Sweep: fresh seeds until this much wall time (`45s`, `10m`, `2h`) is spent: one deadline for
    /// the sweep and its Quint validation. Once it passes no seed and no Quint chunk starts, those
    /// in flight finish, and a fresh trace still queued is reported "not validated: budget
    /// exhausted". At least one seed runs; corpus and replayed traces are always validated.
    #[arg(long, value_parser = parse_budget)]
    pub budget: Option<Duration>,
    /// Replay one schedule file; never twinned. Conflicts with `--seed`, `--seeds`, `--budget`
    /// and `--only`.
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

/// `45s`, `10m`, `2h` or `500ms`.
pub fn parse_budget(raw: &str) -> Result<Duration, String> {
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

/// How many fresh seeds a sweep draws.
#[derive(Debug, Clone, Copy)]
pub enum Limit {
    /// Exactly this many.
    Count(u64),
    /// Until this much wall time is spent; the first seed always runs.
    Budget(Duration),
}

impl Limit {
    /// Whether seed `index` may start after `elapsed` wall time.
    pub fn admits(self, index: u64, elapsed: Duration) -> bool {
        match self {
            Self::Count(count) => index < count,
            Self::Budget(budget) => index == 0 || elapsed < budget,
        }
    }

    /// Whether a chunk for a fresh trace may start after `elapsed` wall time: a count always,
    /// a budget iff `elapsed < budget`.
    pub fn chunk_admitted(self, elapsed: Duration) -> bool {
        match self {
            Self::Count(_) => true,
            Self::Budget(budget) => elapsed < budget,
        }
    }
}
