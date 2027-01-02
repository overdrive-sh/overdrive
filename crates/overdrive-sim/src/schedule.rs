//! The typed schedule file (ADR-0398): the persisted form of one planned run.
//!
//! `ScheduleFile::read` / `write` and `ScheduleFileError` are the public surface pinned in
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file". The fields are
//! private; the error's variants are pinned too. Each scenario with a timeline has its own file
//! type; `read` selects it by the file's `invariant` and deserializes the whole table into it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::invariants::exit_event_observable_outcome::ExitRow;
use crate::invariants::gateway_application::{GatewayLifecycleRow, GatewayShutdownRow};
use crate::invariants::service_map_hydrator::HydratorRow;
use crate::invariants::svid_running_set::SvidRow;
use crate::invariants::teardown_trajectory::TeardownRow;
use crate::invariants::terminal_contention::TerminalRow;
use crate::invariants::view_write_through::ViewRow;
use crate::invariants::vm_reclamation::VmRow;
use crate::invariants::volume_launch::{
    VolumeDataSurvivesRow, VolumeNoDrainRow, VolumeSingleWriterRow,
};
use crate::invariants::workflow_timeline::{
    BudgetExhaustionRow, ExactlyOnceRow, JournalWriteOrderingRow, PerStepPolicyRow,
    ReplayEquivalenceRow,
};
use crate::invariants::workload_gc_absent_intent::{GcOrphanRow, GcResubmitRow};
use crate::{Invariant, RootSeed};

/// A planned run: invariant, seed, git sha, the run-time draws and the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFile {
    body: Body,
}

/// A row of any scenario's timeline: its logical offset in whole milliseconds.
pub trait Row {
    fn at_ms(&self) -> u64;
}

/// Declares a scenario's closed row enum: an internally tagged enum on `op` whose every variant
/// carries its own `at_ms` and the listed fields, with `deny_unknown_fields`. The enum is exactly
/// the scenario's op union, so an op outside it is a parse error for that scenario. The literal
/// after `=` is the variant's kebab-case `op` name, the name the schedule file and the timeline
/// driver use.
macro_rules! row_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident { $($field:ident : $ty:ty),* $(,)? } = $op:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
        $vis enum $name {
            $(
                $(#[$variant_meta])*
                $variant { at_ms: u64 $(, $field: $ty)* }
            ),+
        }

        impl $crate::schedule::Row for $name {
            fn at_ms(&self) -> u64 {
                match self {
                    $(Self::$variant { at_ms, .. } => *at_ms),+
                }
            }
        }

        impl $name {
            /// The row's op name.
            $vis const fn op(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => $op),+
                }
            }
        }
    };
}

pub(crate) use row_enum;

/// The run-time draws every scenario file carries: the stored form of `entropy_seed`, `ids_seed`
/// and `runtime_rng_seed` (feature-delta § "Seed streams and run-time draws").
pub trait DrawSet: Send + Sync {
    fn entropy_seed(&self) -> u64;
    fn runtime_rng_seed(&self) -> u64;
    /// The seed of the journal store's landing decisions; `Some` only for the scenarios whose
    /// oracle checks landing.
    fn journal_landing_seed(&self) -> Option<u64> {
        None
    }
}

/// The schedule file of one scenario: its draws type `D` and its closed row type `R`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineFile<D, R> {
    #[serde(with = "invariant_name")]
    pub invariant: Invariant,
    #[serde(with = "root_seed_decimal")]
    pub seed: RootSeed,
    pub git_sha: String,
    pub draws: D,
    pub row: Vec<R>,
}

/// A plan that names the seed of the runtime it executes on (ADR-0391).
pub trait Seeded {
    fn runtime_rng_seed(&self) -> u64;
}

impl<D: DrawSet, R> Seeded for TimelineFile<D, R> {
    fn runtime_rng_seed(&self) -> u64 {
        self.draws.runtime_rng_seed()
    }
}

impl<D: DrawSet, R: Row> TimelineFile<D, R> {
    /// The planner's constructor: planning reads no git state, so `git_sha` is the informational
    /// placeholder.
    ///
    /// Rows are ordered by `at_ms`, ties kept in the order the planner produced them (feature-delta
    /// § "Schedule file"): this is the one place a plan's row order is defined.
    pub(crate) fn planned(invariant: Invariant, seed: RootSeed, draws: D, mut row: Vec<R>) -> Self {
        row.sort_by_key(Row::at_ms);
        Self { invariant, seed, git_sha: "unknown".to_owned(), draws, row }
    }
}

/// The latest offset, in whole milliseconds, a row may carry: one day of logical time. The planner
/// places rows within a scenario's fault phase (minutes at most); a larger offset is not a plan
/// of any scenario, and the driver advances a paused clock by the offset, which must not overflow.
/// Every other duration a row or a draw carries (a field named `*_ms`, `*_ns` or `*_s`) is held to
/// the same ceiling, in its own unit, because the world adds it to a logical time or hands it to a
/// `Duration` constructor.
pub const MAX_AT_MS: u64 = 86_400_000;

/// Nanoseconds in one millisecond.
const NS_PER_MS: u128 = 1_000_000;

/// The nanoseconds in one unit of a duration field, by the suffix of its name; `None` for a field
/// that is not a duration.
fn duration_unit_ns(field: &str) -> Option<u128> {
    if field.ends_with("_ms") {
        Some(NS_PER_MS)
    } else if field.ends_with("_ns") {
        Some(1)
    } else if field.ends_with("_s") {
        Some(1_000 * NS_PER_MS)
    } else {
        None
    }
}

/// Reject a duration field of a row or of the draws that exceeds one day ([`MAX_AT_MS`]).
fn check_durations(table: &toml::Table) -> Result<(), String> {
    if let Some(toml::Value::Table(draws)) = table.get("draws") {
        check_duration_fields("draws", draws)?;
    }
    if let Some(toml::Value::Array(rows)) = table.get("row") {
        for (index, row) in rows.iter().enumerate() {
            if let toml::Value::Table(fields) = row {
                check_duration_fields(&format!("row {index}"), fields)?;
            }
        }
    }
    Ok(())
}

fn check_duration_fields(owner: &str, fields: &toml::Table) -> Result<(), String> {
    for (field, value) in fields {
        let (Some(unit_ns), toml::Value::Integer(amount)) = (duration_unit_ns(field), value) else {
            continue;
        };
        let Ok(amount) = u128::try_from(*amount) else { continue };
        if amount * unit_ns > u128::from(MAX_AT_MS) * NS_PER_MS {
            return Err(format!("{owner}: {field} {amount} exceeds the ceiling of one day"));
        }
    }
    Ok(())
}

/// Declares [`Body`]: one variant per scenario file type, with the dispatch every variant shares.
macro_rules! bodies {
    ($($variant:ident($file:ty)),* $(,)?) => {
        /// The scenario-specific file types a schedule can hold.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Body {
            $(
                #[doc = concat!("The `", stringify!($variant), "` file type.")]
                $variant($file),
            )*
        }

        $(
            impl From<$file> for Body {
                fn from(file: $file) -> Self {
                    Self::$variant(file)
                }
            }
        )*

        impl Body {
            const fn seed(&self) -> RootSeed {
                match self {
                    $(Self::$variant(file) => file.seed,)*
                }
            }

            const fn invariant(&self) -> Invariant {
                match self {
                    $(Self::$variant(file) => file.invariant,)*
                }
            }

            fn to_toml(&self) -> Result<String, toml::ser::Error> {
                match self {
                    $(Self::$variant(file) => toml::to_string(file),)*
                }
            }

            /// This body's schedule less the rows `still_fails` does not need (ADR-0399).
            pub(crate) fn shrunk(
                &self,
                still_fails: &mut dyn FnMut(&ScheduleFile) -> bool,
            ) -> ScheduleFile {
                match self {
                    $(Self::$variant(file) => {
                        ScheduleFile::of(crate::shrink::shrink_file(file, still_fails))
                    })*
                }
            }
        }
    };
}

bodies! {
    Cluster(ClusterFile),
    Hydrator(TimelineFile<RunDraws, HydratorRow>),
    Exit(TimelineFile<RunDraws, ExitRow>),
    Terminal(TimelineFile<RunDraws, TerminalRow>),
    GcOrphan(TimelineFile<RunDraws, GcOrphanRow>),
    GcResubmit(TimelineFile<RunDraws, GcResubmitRow>),
    Svid(TimelineFile<RunDraws, SvidRow>),
    Vm(TimelineFile<RunDraws, VmRow>),
    View(TimelineFile<RunDraws, ViewRow>),
    WorkflowReplay(TimelineFile<RunDraws, ReplayEquivalenceRow>),
    WorkflowJournal(TimelineFile<RunDraws, JournalWriteOrderingRow>),
    WorkflowExactlyOnce(TimelineFile<RunDraws, ExactlyOnceRow>),
    WorkflowBudget(TimelineFile<LandingDraws, BudgetExhaustionRow>),
    WorkflowPerStep(TimelineFile<LandingDraws, PerStepPolicyRow>),
    GatewayLifecycle(TimelineFile<RunDraws, GatewayLifecycleRow>),
    GatewayShutdown(TimelineFile<RunDraws, GatewayShutdownRow>),
    VolumeSingleWriter(TimelineFile<RunDraws, VolumeSingleWriterRow>),
    VolumeDataSurvives(TimelineFile<RunDraws, VolumeDataSurvivesRow>),
    VolumeNoDrain(TimelineFile<RunDraws, VolumeNoDrainRow>),
    TeardownTrajectory(TimelineFile<RunDraws, TeardownRow>),
}

impl ScheduleFile {
    pub(crate) fn of(body: impl Into<Body>) -> Self {
        Self { body: body.into() }
    }

    pub(crate) const fn body(&self) -> &Body {
        &self.body
    }

    pub(crate) const fn seed(&self) -> RootSeed {
        self.body.seed()
    }

    /// The scenario the schedule names, read from the parsed body.
    pub const fn invariant(&self) -> Invariant {
        self.body.invariant()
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
        let text = self.body.to_toml().unwrap_or_else(|error| {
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
        check_durations(&table)?;
        let body = match invariant {
            Invariant::SimObservationLwwConverges => Body::Cluster(typed(table)?),
            Invariant::HydratorEventuallyConverges => Body::Hydrator(typed(table)?),
            Invariant::ExitEventObservableOutcome => Body::Exit(typed(table)?),
            Invariant::TerminalContentionConverges => Body::Terminal(typed(table)?),
            Invariant::WorkloadGcOrphanConverges => Body::GcOrphan(typed(table)?),
            Invariant::WorkloadGcResubmitCreatesFresh => Body::GcResubmit(typed(table)?),
            Invariant::SvidRunningSetHoldsValidSvid => Body::Svid(typed(table)?),
            Invariant::VmReclamationConverges => Body::Vm(typed(table)?),
            Invariant::WriteThroughOrdering => Body::View(typed(table)?),
            Invariant::ReplayEquivalenceProvisionRecord => Body::WorkflowReplay(typed(table)?),
            Invariant::WorkflowJournalWriteOrdering => Body::WorkflowJournal(typed(table)?),
            Invariant::WorkflowExactlyOnceEffectOnResume => {
                Body::WorkflowExactlyOnce(typed(table)?)
            }
            Invariant::WorkflowBudgetExhaustionMintsTerminal => Body::WorkflowBudget(typed(table)?),
            Invariant::WorkflowPerStepRetryPolicyGovernsRedrive => {
                Body::WorkflowPerStep(typed(table)?)
            }
            Invariant::GatewayApplicationGenerationLifecycleIsSafe => {
                Body::GatewayLifecycle(typed(table)?)
            }
            Invariant::GatewayApplicationShutdownConverges => Body::GatewayShutdown(typed(table)?),
            Invariant::VolumeSingleWriter => Body::VolumeSingleWriter(typed(table)?),
            Invariant::VolumeDataSurvivesRestart => Body::VolumeDataSurvives(typed(table)?),
            Invariant::VolumeNoDrainFailureChargesBudget => Body::VolumeNoDrain(typed(table)?),
            Invariant::TeardownTrajectoryOrdered => Body::TeardownTrajectory(typed(table)?),
        };
        Ok(Self { body })
    }
}

/// Deserialize the whole table into the scenario's file type.
fn typed<T: serde::de::DeserializeOwned>(table: toml::Table) -> Result<T, String> {
    table.try_into().map_err(|error: toml::de::Error| error.to_string())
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
pub type ClusterFile = TimelineFile<ClusterDraws, ClusterRow>;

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

impl DrawSet for ClusterDraws {
    fn entropy_seed(&self) -> u64 {
        self.entropy_seed
    }
    fn runtime_rng_seed(&self) -> u64 {
        self.runtime_rng_seed
    }
}

/// The run-time draws of a scenario with no cluster and no landing store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_field_names,
    reason = "every run-time draw is a seed: the names are the pinned persisted keys"
)]
pub struct RunDraws {
    #[serde(with = "u64_decimal")]
    pub entropy_seed: u64,
    #[serde(with = "u64_decimal")]
    pub ids_seed: u64,
    #[serde(with = "u64_decimal")]
    pub runtime_rng_seed: u64,
}

impl RunDraws {
    /// The run-time draws of a scenario, the first value of its `workload`, `ids` and `schedule`
    /// streams (feature-delta § "Seed streams and run-time draws").
    pub(crate) fn draw(
        schedule: &mut rand_chacha::ChaCha8Rng,
        workload: &mut rand_chacha::ChaCha8Rng,
        ids: &mut rand_chacha::ChaCha8Rng,
    ) -> Self {
        use rand::RngCore as _;
        Self {
            entropy_seed: workload.next_u64(),
            ids_seed: ids.next_u64(),
            runtime_rng_seed: schedule.next_u64(),
        }
    }
}

impl DrawSet for RunDraws {
    fn entropy_seed(&self) -> u64 {
        self.entropy_seed
    }
    fn runtime_rng_seed(&self) -> u64 {
        self.runtime_rng_seed
    }
}

/// The run-time draws of the two scenarios whose oracle checks journal landing: the run draws and
/// the seed the journal store lands failing appends by (drawn from `faults`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_field_names,
    reason = "every run-time draw is a seed: the names are the pinned persisted keys"
)]
pub struct LandingDraws {
    #[serde(with = "u64_decimal")]
    pub entropy_seed: u64,
    #[serde(with = "u64_decimal")]
    pub ids_seed: u64,
    #[serde(with = "u64_decimal")]
    pub runtime_rng_seed: u64,
    #[serde(with = "u64_decimal")]
    pub journal_landing_seed: u64,
}

impl DrawSet for LandingDraws {
    fn entropy_seed(&self) -> u64 {
        self.entropy_seed
    }
    fn runtime_rng_seed(&self) -> u64 {
        self.runtime_rng_seed
    }
    fn journal_landing_seed(&self) -> Option<u64> {
        Some(self.journal_landing_seed)
    }
}

/// One row of the cluster timeline: a workload write, a gossip fault or the heal row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClusterRow {
    /// One peer writes an allocation-status row.
    Write(WriteRow),
    /// A symmetric gossip partition between two peers.
    #[serde(rename = "fault-gossip-partition")]
    GossipPartition(GossipPartitionRow),
    /// Withhold pending deliveries on one directed link.
    #[serde(rename = "fault-gossip-loss")]
    GossipLoss(GossipLossRow),
    /// Reverse the pending deliveries on one directed link.
    #[serde(rename = "fault-gossip-reorder")]
    GossipReorder(GossipReorderRow),
    /// One peer stops applying and emitting gossip.
    #[serde(rename = "fault-gossip-stall")]
    GossipStall(GossipStallRow),
    /// The fault phase ends.
    Heal(HealRow),
}

impl Row for ClusterRow {
    fn at_ms(&self) -> u64 {
        match self {
            Self::Write(row) => row.at_ms,
            Self::GossipPartition(row) => row.at_ms,
            Self::GossipLoss(row) => row.at_ms,
            Self::GossipReorder(row) => row.at_ms,
            Self::GossipStall(row) => row.at_ms,
            Self::Heal(row) => row.at_ms,
        }
    }
}

/// `fault-gossip-partition`: the unordered pair `a`, `b` stops exchanging gossip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GossipPartitionRow {
    pub at_ms: u64,
    pub a: String,
    pub b: String,
}

/// `fault-gossip-loss`: withhold up to `messages` pending deliveries on `from -> to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GossipLossRow {
    pub at_ms: u64,
    pub from: String,
    pub to: String,
    pub messages: std::num::NonZeroU32,
}

/// `fault-gossip-reorder`: reverse up to `window` pending deliveries on `from -> to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GossipReorderRow {
    pub at_ms: u64,
    pub from: String,
    pub to: String,
    pub window: std::num::NonZeroU32,
}

/// `fault-gossip-stall`: `node` applies and emits no gossip until the heal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GossipStallRow {
    pub at_ms: u64,
    pub node: String,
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
pub mod u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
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
