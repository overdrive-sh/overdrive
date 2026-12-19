//! Root seed of one DST run (ADR-0392).
//!
//! The public shape is the one pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Seed streams and run-time draws".

use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use sha2::{Digest, Sha256};

use crate::Invariant;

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

    /// Seed `index` of a sweep: the first eight bytes (little-endian) of
    /// `derive(sweep_root, "dst-sweep", decimal(index))`. Pure.
    #[must_use]
    pub fn sweep_seed(sweep_root: Self, index: u64) -> Self {
        let digest = derive(sweep_root.0, "dst-sweep", &index.to_string());
        let mut first_eight = [0_u8; 8];
        first_eight.copy_from_slice(&digest[..8]);
        Self(u64::from_le_bytes(first_eight))
    }
}

impl fmt::Display for RootSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for RootSeed {
    type Err = ParseIntError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse().map(Self)
    }
}

/// What a scenario stream is for (ADR-0392). A draw on one kind never moves another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// Offsets and the runtime's own seed.
    Schedule,
    /// Fault parameters and the cluster's gossip delay.
    Faults,
    /// Workload rows and the scenario's entropy seed.
    Workload,
    /// Identifiers the scenario world mints.
    Ids,
}

impl StreamKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Faults => "faults",
            Self::Workload => "workload",
            Self::Ids => "ids",
        }
    }
}

impl RootSeed {
    /// The `kind` stream of `invariant` under this seed: `ChaCha8Rng` seeded with SHA-256 over
    /// the root seed, the invariant's canonical name and the kind, each length-prefixed.
    pub(crate) fn stream(self, invariant: Invariant, kind: StreamKind) -> ChaCha8Rng {
        ChaCha8Rng::from_seed(derive(self.0, invariant.as_canonical(), kind.as_str()))
    }
}

/// SHA-256 over the root seed, the name and the kind, each preceded by its length (`u32`, LE).
fn derive(root: u64, name: &str, kind: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in [&root.to_le_bytes()[..], name.as_bytes(), kind.as_bytes()] {
        let len = u32::try_from(part.len()).unwrap_or(u32::MAX);
        hasher.update(len.to_le_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::RootSeed;

    #[test]
    fn sweep_seeds_are_pairwise_distinct_over_a_range_of_indices() {
        let root = RootSeed::new(42);
        let seeds: BTreeSet<u64> = (0..1024).map(|i| RootSeed::sweep_seed(root, i).get()).collect();
        assert_eq!(seeds.len(), 1024, "sweep seeds of one root must be pairwise distinct");
    }

    #[test]
    fn sweep_seed_matches_the_hand_computed_derivation() {
        // SHA-256 over u32-LE-length-prefixed [root as 8 bytes LE, "dst-sweep", decimal index];
        // first eight digest bytes read little-endian. Values computed independently of the
        // implementation (python hashlib).
        assert_eq!(RootSeed::sweep_seed(RootSeed::new(42), 0).get(), 160_718_262_739_197_998);
        assert_eq!(RootSeed::sweep_seed(RootSeed::new(42), 7).get(), 12_474_829_337_346_684_200);
        assert_eq!(RootSeed::sweep_seed(RootSeed::new(0), 0).get(), 14_190_038_879_094_172_648);
    }
}
