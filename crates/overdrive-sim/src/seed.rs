//! Root seed of one DST run (ADR-0392).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. The public shape is the one pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Seed streams and run-time draws".
//! `new` and `get` are the trivial wrapper; every behaviour that needs the derivation panics
//! with a `RED scaffold` message until DELIVER fills it.

use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

/// One run's root seed. `Display` / `FromStr` are the decimal `u64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RootSeed(u64);

impl RootSeed {
    /// Wrap a raw seed.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The raw seed.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Seed `index` of a sweep. Pure.
    #[must_use]
    pub fn sweep_seed(sweep_root: Self, index: u64) -> Self {
        let _ = (sweep_root, index);
        panic!("RED scaffold: RootSeed::sweep_seed is not implemented (ADR-0392, ADR-0397)")
    }
}

impl fmt::Display for RootSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _ = f;
        panic!("RED scaffold: RootSeed Display (decimal u64) is not implemented (ADR-0392)")
    }
}

impl FromStr for RootSeed {
    type Err = ParseIntError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let _ = raw;
        panic!("RED scaffold: RootSeed FromStr (decimal u64) is not implemented (ADR-0392)")
    }
}
