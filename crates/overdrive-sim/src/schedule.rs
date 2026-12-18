//! The typed schedule file (ADR-0398): the persisted form of one planned run.
//!
//! `ScheduleFile::read` / `write` and `ScheduleFileError` are the public surface pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file". The fields are
//! private; the error's variants are pinned too. Each scenario with a timeline has its own file
//! type; `read` selects it by the file's `invariant` and deserializes the whole table into it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Invariant, RootSeed};

/// A planned run: invariant, seed, git sha, the run-time draws and the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFile {
    body: Body,
}

/// The scenario-specific file types a schedule can hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// `sim-observation-lww-converges`.
    Cluster(ClusterFile),
}

impl ScheduleFile {
    pub(crate) const fn cluster(file: ClusterFile) -> Self {
        Self { body: Body::Cluster(file) }
    }

    pub(crate) const fn body(&self) -> &Body {
        &self.body
    }

    pub(crate) const fn seed(&self) -> RootSeed {
        match &self.body {
            Body::Cluster(file) => file.seed,
        }
    }

    /// Read and parse a schedule file. A parse failure and an I/O failure are distinct errors;
    /// each carries the path.
    pub fn read(path: &Path) -> Result<Self, ScheduleFileError> {
        let text = std::fs::read_to_string(path)
            .map_err(|source| ScheduleFileError::Io { path: path.to_path_buf(), source })?;
        Self::parse(&text)
            .map_err(|detail| ScheduleFileError::Parse { path: path.to_path_buf(), detail })
    }

    /// Write the schedule as TOML.
    pub fn write(&self, path: &Path) -> Result<(), ScheduleFileError> {
        let text = match &self.body {
            Body::Cluster(file) => toml::to_string(file),
        }
        .unwrap_or_else(|error| {
            unreachable!("a schedule holds only strings, small integers and tables: {error}")
        });
        std::fs::write(path, text)
            .map_err(|source| ScheduleFileError::Io { path: path.to_path_buf(), source })
    }

    fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table =
            text.parse().map_err(|error: toml::de::Error| error.to_string())?;
        let name = table
            .get("invariant")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| "missing string key `invariant`".to_owned())?;
        let invariant: Invariant = name.parse().map_err(|error| format!("{error}"))?;
        match invariant {
            Invariant::SimObservationLwwConverges => {
                let file: ClusterFile =
                    table.try_into().map_err(|error: toml::de::Error| error.to_string())?;
                file.check_offsets()?;
                Ok(Self::cluster(file))
            }
            other => Err(format!("scenario {other} has no schedule file type yet")),
        }
    }
}

/// Distinguishes an I/O failure from a parse failure; each carries the path, and `Display` names
/// it.
#[derive(Debug, thiserror::Error)]
pub enum ScheduleFileError {
    /// The file could not be read or written.
    #[error("schedule file {}: I/O error: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying failure.
        source: std::io::Error,
    },
    /// The file is not a valid schedule.
    #[error("schedule file {}: parse error: {detail}", path.display())]
    Parse {
        /// The file.
        path: PathBuf,
        /// What did not parse.
        detail: String,
    },
}

/// The schedule file of `sim-observation-lww-converges`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterFile {
    #[serde(with = "invariant_name")]
    pub invariant: Invariant,
    #[serde(with = "root_seed_decimal")]
    pub seed: RootSeed,
    pub git_sha: String,
    pub draws: ClusterDraws,
    pub row: Vec<ClusterRow>,
}

/// The latest offset, in whole milliseconds, a row may carry: one day of logical time. The planner
/// places rows within a scenario's fault phase (minutes at most); a larger offset is not a plan
/// of any scenario, and the driver advances a paused clock by the offset, which must not overflow.
pub const MAX_AT_MS: u64 = 86_400_000;

impl ClusterFile {
    /// Reject a row whose `at_ms` exceeds [`MAX_AT_MS`].
    fn check_offsets(&self) -> Result<(), String> {
        match self.row.iter().enumerate().find(|(_, row)| row.at_ms() > MAX_AT_MS) {
            Some((index, row)) => Err(format!(
                "row {index}: at_ms {} exceeds the ceiling of {MAX_AT_MS} ms",
                row.at_ms()
            )),
            None => Ok(()),
        }
    }
}

/// Every run-time draw of the cluster scenario (feature-delta § "Seed streams").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterDraws {
    #[serde(with = "u64_decimal")]
    pub entropy_seed: u64,
    #[serde(with = "u64_decimal")]
    pub ids_seed: u64,
    #[serde(with = "u64_decimal")]
    pub runtime_rng_seed: u64,
    pub gossip_delay_ms: u64,
}

/// One row of the cluster timeline: a workload write or the heal row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClusterRow {
    /// One peer writes an allocation-status row.
    Write(WriteRow),
    /// The fault phase ends.
    Heal(HealRow),
}

impl ClusterRow {
    pub(crate) const fn at_ms(&self) -> u64 {
        match self {
            Self::Write(row) => row.at_ms,
            Self::Heal(row) => row.at_ms,
        }
    }
}

/// `write`: `writer` records an allocation row stamped `(counter, writer)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteRow {
    pub at_ms: u64,
    pub writer: String,
    pub counter: u64,
    pub state: WriteState,
}

/// `heal`: the one row that ends the fault phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealRow {
    pub at_ms: u64,
}

/// The allocation state a `write` row records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WriteState {
    Pending,
    Running,
}

/// `u64` as a decimal string: a `u64` above `i64::MAX` is not a TOML integer.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde `with` serializers take the field by reference"
)]
mod u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(|_| de::Error::custom(format!("not a decimal u64: {raw:?}")))
    }
}

/// `RootSeed` as its decimal string.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde `with` serializers take the field by reference"
)]
mod root_seed_decimal {
    use serde::{Deserialize, Deserializer, Serializer, de};

    use crate::RootSeed;

    pub(super) fn serialize<S: Serializer>(
        value: &RootSeed,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<RootSeed, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(|_| de::Error::custom(format!("not a decimal seed: {raw:?}")))
    }
}

/// `Invariant` as its canonical kebab-case name.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde `with` serializers take the field by reference"
)]
mod invariant_name {
    use serde::{Deserialize, Deserializer, Serializer, de};

    use crate::Invariant;

    pub(super) fn serialize<S: Serializer>(
        value: &Invariant,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.as_canonical())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Invariant, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(de::Error::custom)
    }
}
