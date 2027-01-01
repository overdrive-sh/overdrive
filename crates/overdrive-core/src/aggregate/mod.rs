//! Intent-side aggregates — `Job`, `Node`, `Allocation`, `Policy`,
//! `Investigation`.
//!
//! Per ADR-0011, intent-side aggregates live here; observation-side row
//! shapes live in `crate::traits::observation_store`. The two never merge.
//!
//! Validating constructors return `Result<Self, AggregateError>`.
//! Step 01-01 (delivered) lands the `Job` / `Node` / `Allocation`
//! validating constructors and the `Resources`-deduplication invariant.
//! Step 01-03 (delivered) lands the canonical `IntentKey` derivation —
//! `workloads/<id>` / `nodes/<id>` / `allocations/<id>`.
//!
//! Still scaffolded (RED — owned by later steps): rkyv/serde derives on
//! the aggregate structs (Phase 2+), and behavioural expansion of
//! `Policy` and `Investigation` (Phase 2+).

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use rkyv::util::AlignedVec;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::byte_size::{BYTES_PER_MIB, ByteSize};
use crate::codec::{EnvelopeError, VersionedEnvelope, decode_envelope_bytes};
use crate::cpu_quantity::CpuQuantity;
use crate::id::{
    AllocationId, ContentHash, CorrelationKey, InvestigationId, NodeId, PolicyId,
    PublicCertifiedKeyId, Region, WorkloadId,
};
use crate::traits::driver::{Resources, VmPayload, VolumePayload};
use crate::traits::intent_store::{IntentStore, IntentStoreError};
use crate::volume::VolumeSize;

// ---------------------------------------------------------------------------
// Re-exports for the workload-kind-discriminator parser surface.
//
// `WorkloadSpec` and friends are the parser-side inputs for the current
// VM-only workload aggregates per ADR-0047.
// ---------------------------------------------------------------------------
pub use self::probe_descriptor::{
    JOB_PROBES_GUIDANCE, ProbeDescriptor, ProbeMechanic, SCHEDULE_PROBES_GUIDANCE,
};
pub use self::service_spec::ServiceSpec;

// Re-export the parser-side `ResourcesInput` and VM input under
// disambiguating aliases. The parser-side variants are what
// `ServiceSpec` carries and what its schema-evolution fixture constructs.
pub use self::workload_spec::{
    CronExpr, JobSpec, Listener, ParseError, ScheduleSpec, ServiceVip, WorkloadKind, WorkloadSpec,
    WorkloadSpecInput,
};
pub use self::workload_spec::{
    DriverInput as ParserDriverInput, ResourcesInput as ParserResourcesInput,
    VmInput as ParserVmInput, VmVolumeInput,
};

mod workload_spec;

// `ProbeDescriptor` aggregate type per ADR-0057. Lands additively
// across the parser's startup, readiness, and liveness roles — TCP and
// HTTP are the supported mechanics.
pub mod probe_descriptor;

// Workload revision lineage (head, revisions, allocation floor) — feature
// `workload-deletion`.
pub mod lineage;

pub use self::lineage::{
    AllocFloor, DeletionActor, DeletionRequest, LifecyclePhase, WORKLOAD_REVISION_RETENTION,
    WorkloadHead, WorkloadRevision, WorkloadRevisionBody,
};

// `ServiceSpec` parser-side aggregate. Carries the three
// `Vec<ProbeDescriptor>` fields (ADR-0057).
mod service_spec;

// ---------------------------------------------------------------------------
// Aggregate error
// ---------------------------------------------------------------------------

/// Errors produced by aggregate validating constructors. Per
/// `development.md` typed-error discipline — variants are pass-through
/// where appropriate and locally-defined otherwise.
#[derive(Debug, Error)]
pub enum AggregateError {
    /// The Service submit payload placed `GuestListeners` outside the sole
    /// correctly tagged startup descriptor.
    #[error(
        "guest listeners at {vector_role:?} probe index {index} has descriptor role {descriptor_role:?}"
    )]
    GuestListenersInvalidRole {
        vector_role: crate::observation::ProbeRole,
        descriptor_role: crate::observation::ProbeRole,
        index: usize,
    },
    /// A `GuestListeners` startup descriptor must be the only startup probe.
    #[error("guest listeners must be the sole startup probe; found {count}")]
    GuestListenersNotSoleStartup { count: usize },
    /// Scalar-field validation failure. `field` names the offending field
    /// in the aggregate's public shape; `message` is the human-readable
    /// reason. Both fire before any store write per US-03 AC.
    #[error("{field}: {message}")]
    Validation { field: &'static str, message: String },

    /// Underlying newtype parse failure — wrapped through `#[from]` per
    /// the pass-through-embedding discipline in `development.md`.
    #[error(transparent)]
    Id(#[from] crate::id::IdParseError),

    /// A resource-shape violation that couldn't be expressed as a simple
    /// field-name / message pair (e.g. cross-field constraint).
    #[error("resources: {0}")]
    Resources(String),
}

// ---------------------------------------------------------------------------
// Job aggregate
// ---------------------------------------------------------------------------

/// The intent-side Job aggregate. Carries the authoritative declaration
/// of what the operator asked the platform to run.
///
/// Per ADR-0031 Amendment 1 the aggregate carries a tagged-enum
/// `driver: WorkloadDriver` field instead of flat `command` / `args`.
/// `WorkloadDriver::Vm(Vm { .. })` is the current microVM execution
/// contract. Future microVM-family variants append additively; validation
/// lives in `JobV3::from_submit`.
///
/// # Canonicalisation (rkyv)
///
/// Per `.claude/rules/development.md` ("Internal data → rkyv"), the
/// archived form of `Job` is THE canonical byte sequence used for
/// content-addressed identity and Raft log payloads. Two archivals of
/// the same logical `Job` MUST produce byte-identical output — the
/// acceptance proptests in `tests/acceptance/aggregate_roundtrip.rs`
/// pin this invariant.
///
/// # Wire form (serde)
///
/// serde + JSON is the wire lane for CLI-to-server and REST ingress.
/// serde is NOT substitutable for rkyv in hashing contexts — see
/// ADR-0002.
///
/// # Envelope wrapping (ADR-0050)
///
/// Per ADR-0050 single-cut migration: the `Job` payload is wrapped
/// at the persistence boundary by [`WorkloadIntentEnvelope`] via
/// the [`WorkloadIntentV3::Job`] variant — NOT by a per-type
/// `JobEnvelope`. Public callers construct `Job { ... }` (= `JobV3`
/// values) via struct-literal syntax and wrap with
/// `WorkloadIntent::Job(job)` at the persistence boundary; the
/// codec ([`WorkloadIntentV3::archive_for_store`]) is the SOLE
/// wrapping site.
pub type Job = JobV3;

/// Validated intent-side counterpart to wire-shape [`DriverInput`].
/// Current VM-only tagged workload driver declaration.
///
/// Naming: `WorkloadDriver`, not `Driver`, to disambiguate from the
/// `Driver` *trait* at `crates/overdrive-core/src/traits/driver.rs`
/// (per ADR-0030 §1). The trait is the driver implementation surface
/// (`Driver::start(&AllocationSpec)`); this enum is the operator's
/// declared driver-class intent on the [`Job`] aggregate.
pub type WorkloadDriver = WorkloadDriverV3;

/// Current workload driver declaration persisted in the VM-only intent
/// envelope.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadDriverV3 {
    /// Cloud Hypervisor microVM driver.
    Vm(Vm),
}

/// **FROZEN.** V1 workload driver declaration, carried only so
/// [`WorkloadIntentEnvelope::V1`] keeps its archived layout (ADR-0048).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadDriverV1 {
    /// Cloud Hypervisor microVM driver.
    Vm(VmV1),
}

impl From<WorkloadDriverV1> for WorkloadDriverV2 {
    fn from(v1: WorkloadDriverV1) -> Self {
        match v1 {
            WorkloadDriverV1::Vm(vm) => Self::Vm(vm.into()),
        }
    }
}

/// microVM-driver invocation fields (ADR-0083 Amendment 2026-08-12,
/// GH #42). Mirrors the runtime `VmPayload` shape (ADR-0083 § D3) —
/// `String`, not `PathBuf`, for both `kernel` and `rootfs`
/// (rkyv/serde-clean). The optional `volume` is the workload's node-local
/// persistent volume (GH #348, ADR-0310).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct VmV3 {
    /// Command run INSIDE the guest.
    pub command: String,
    /// Argv passed verbatim to the in-guest command.
    pub args: Vec<String>,
    /// Operator-supplied kernel artifact path (BYO — host filesystem
    /// path to a kernel image the guest boots).
    pub kernel: String,
    /// Operator-supplied rootfs artifact path (BYO — host filesystem
    /// path to a root filesystem image).
    pub rootfs: String,
    /// The workload's node-local persistent volume, when it declares one.
    pub volume: Option<VmVolume>,
    /// The workload opts in to nested virtualization (ADR-0364): its guest
    /// kernel owns KVM and `/dev/kvm`. `false` is the plain workload.
    pub nested_virtualization: bool,
}

/// Public payload alias for the current microVM declaration.
pub type Vm = VmV3;

/// **FROZEN.** V1 microVM declaration, before `[vm.volume]` existed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct VmV1 {
    /// Command run INSIDE the guest.
    pub command: String,
    /// Argv passed verbatim to the in-guest command.
    pub args: Vec<String>,
    /// Operator-supplied kernel artifact path (BYO).
    pub kernel: String,
    /// Operator-supplied rootfs artifact path (BYO).
    pub rootfs: String,
}

impl From<VmV1> for VmV2 {
    fn from(v1: VmV1) -> Self {
        Self {
            command: v1.command,
            args: v1.args,
            kernel: v1.kernel,
            rootfs: v1.rootfs,
            volume: None,
        }
    }
}

/// The node-local persistent volume a workload declares (GH #348, ADR-0310):
/// the validated form of `[vm.volume]`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct VmVolume {
    /// The declared size.
    pub size: VolumeSize,
}

impl VmV3 {
    /// The one projection from the persisted intent to the driver payload
    /// (ADR-0310). Converts `kernel` and `rootfs` to paths and carries the
    /// declared volume, owned by `workload`, when there is one.
    #[must_use]
    pub fn to_payload(&self, workload: &WorkloadId) -> VmPayload {
        VmPayload {
            command: self.command.clone(),
            args: self.args.clone(),
            kernel: PathBuf::from(&self.kernel),
            rootfs: PathBuf::from(&self.rootfs),
            volume: self
                .volume
                .as_ref()
                .map(|volume| VolumePayload { workload: workload.clone(), size: volume.size }),
            nested_virtualization: self.nested_virtualization,
        }
    }
}

// ---------------------------------------------------------------------------
// Job inner payload (envelope relocated to WorkloadIntent per ADR-0050)
// ---------------------------------------------------------------------------
//
// Per ADR-0050 single-cut migration: the persistence-boundary
// envelope on `Job` (`JobEnvelope`, `JobLatest`,
// `Job::archive_for_store`, `Job::from_store_bytes`,
// `Job::spec_digest`) was deleted in this commit. The `Job` payload
// is now persisted as the inner variant of
// [`WorkloadIntent::Job`]; the codec lives on
// [`WorkloadIntent`]. `JobV3` carries the validating constructor and is
// the current payload behind the `Job` alias. Every CLI and server
// handler routes through `Job::from_submit`. Callers wrap the value via
// `WorkloadIntent::Job(job)` at the persistence boundary.

/// Inner V2 payload of the intent-side `Job`: the current VM-only workload
/// intent payload.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct JobV3 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV3,
}

/// **FROZEN.** Inner V1 payload of the intent-side `Job`, before
/// `[vm.volume]` existed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct JobV1 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV1,
}

impl From<JobV1> for JobV2 {
    fn from(v1: JobV1) -> Self {
        Self { id: v1.id, replicas: v1.replicas, resources: v1.resources, driver: v1.driver.into() }
    }
}

/// Admit a workload `memory`: a non-zero whole number of MiB (DD-8). Node capacity
/// is not guest RAM and keeps only the non-zero check in [`Node::new`].
fn validate_workload_memory(memory: ByteSize) -> Result<(), AggregateError> {
    if memory.bytes() == 0 {
        return Err(AggregateError::Validation {
            field: "memory",
            message: "memory must be non-zero".to_string(),
        });
    }
    if !memory.bytes().is_multiple_of(BYTES_PER_MIB) {
        return Err(AggregateError::Validation {
            field: "memory",
            message: format!("memory must be a whole number of MiB; got {memory}"),
        });
    }
    Ok(())
}

impl JobV3 {
    /// Validating constructor for the wire-side
    /// [`crate::api::submit::SubmitSpecInput::Job`] payload per
    /// ADR-0051 § 4 / OQ-6. Renames the legacy `from_spec` entry point
    /// (which dated from the era when the wire and parser shapes were
    /// conflated). Per US-01 AC, this is the single path into the
    /// intent-side `Job` aggregate; every CLI handler and every server
    /// handler routes through here.
    ///
    /// Rejects zero replicas, zero or non-whole-MiB memory, and empty or
    /// whitespace-only VM commands. Wraps
    /// [`WorkloadId`]'s `FromStr` error through `AggregateError::Id(..)` via
    /// `#[from]`.
    pub fn from_submit(spec: JobSpecInput) -> Result<Self, AggregateError> {
        let JobSpecInput { id, replicas, resources, driver } = spec;
        let id = WorkloadId::new(&id)?;
        let replicas = NonZeroU32::new(replicas).ok_or_else(|| AggregateError::Validation {
            field: "replicas",
            message: format!("replica count must be non-zero; got {replicas}"),
        })?;
        validate_workload_memory(resources.memory)?;
        let driver = validate_driver_input(driver, replicas)?;
        Ok(Self {
            id,
            replicas,
            resources: Resources { cpu: resources.cpu, memory: resources.memory },
            driver,
        })
    }
}

// ---------------------------------------------------------------------------
// `WorkloadIntent` — kind-agnostic intent-side workload aggregate (ADR-0050)
// ---------------------------------------------------------------------------
//
// Per ADR-0050 (Accepted 2026-05-14): the intent-side aggregate is a
// kind-discriminated outer enum (`WorkloadIntent::Job | Service |
// Schedule`), distinct from the parser-side `WorkloadSpec`. Pattern C
// (parsed-on-ingress, typed-on-disk) — the two type families evolve
// independently. The persistence-boundary codec lives on
// `WorkloadIntent` (per ADR-0048 § 4b — typed codec on the value);
// the `IntentStore` trait stays generic byte-level.
//
// Per OQ-5 (single-cut), every workload-scoped row sits at
// `workloads/<id>` — see `IntentKey::for_workload*`.
//
// The greenfield cut keeps one current VM-only payload family and one
// incompatible V1 envelope. No historical payload family is decoded.

/// Public payload alias for the intent-side workload aggregate.
///
/// The alias points at the current VM-only V1 payload.
/// Callers construct values via `WorkloadIntent::Job(job)` /
/// `WorkloadIntent::Service(svc)` / `WorkloadIntent::Schedule(sched)`
/// and pass the value to the persistence-boundary codec
/// ([`WorkloadIntentV3::archive_for_store`]).
pub type WorkloadIntent = WorkloadIntentV3;

/// Documentation alias for "the latest payload variant of
/// [`WorkloadIntentEnvelope`].
pub type WorkloadIntentLatest = WorkloadIntentV3;

/// Per-type rkyv versioned envelope for the intent-side workload
/// aggregate per ADR-0048 § 4 + ADR-0050 § 4.
///
/// Codec-internal — named only inside the typed
/// [`WorkloadIntentV3::archive_for_store`] / [`WorkloadIntentV3::from_store_bytes`]
/// codec methods and the persistence-boundary call sites that consume
/// them. Public callers use the [`WorkloadIntent`] alias and
/// construct payloads via the per-variant struct-literal syntax;
/// the persistence boundary wraps via
/// [`WorkloadIntentEnvelope::latest`].
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadIntentEnvelope {
    V1(WorkloadIntentV1),
    V2(WorkloadIntentV2),
    V3(WorkloadIntentV3),
}

/// Current VM-only workload intent payload. Its three variants preserve
/// the workload-kind discriminator while the driver declaration is
/// constrained to the supported microVM family.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadIntentV3 {
    /// Run-to-completion workload.
    Job(JobV3),
    /// Long-running supervised workload — Phase 1 minimal shape per
    /// ADR-0050 OQ-3.
    Service(ServiceV3),
    /// Cron-scheduled Job — embedded-job shape per ADR-0050 OQ-4.
    Schedule(ScheduleV3),
}

/// **FROZEN.** V1 workload intent payload, before `[vm.volume]` existed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadIntentV1 {
    /// Run-to-completion workload.
    Job(JobV1),
    /// Long-running supervised workload.
    Service(ServiceV1),
    /// Cron-scheduled Job.
    Schedule(ScheduleV1),
}

impl From<WorkloadIntentV1> for WorkloadIntentV2 {
    fn from(v1: WorkloadIntentV1) -> Self {
        match v1 {
            WorkloadIntentV1::Job(job) => Self::Job(job.into()),
            WorkloadIntentV1::Service(service) => Self::Service(service.into()),
            WorkloadIntentV1::Schedule(schedule) => Self::Schedule(schedule.into()),
        }
    }
}

/// Current VM-only `Service` payload per ADR-0050 § 2 + OQ-3, extended
/// with health-check probe descriptors per ADR-0057.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ServiceV3 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV3,
    pub listeners: Vec<Listener>,
    pub startup_probes: Vec<ProbeDescriptor>,
    pub readiness_probes: Vec<ProbeDescriptor>,
    pub liveness_probes: Vec<ProbeDescriptor>,
}

/// Public payload alias for the intent-side `Service` aggregate.
pub type Service = ServiceV3;

/// **FROZEN.** Inner V1 payload of the intent-side `Service`, before
/// `[vm.volume]` existed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ServiceV1 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV1,
    pub listeners: Vec<Listener>,
    pub startup_probes: Vec<ProbeDescriptor>,
    pub readiness_probes: Vec<ProbeDescriptor>,
    pub liveness_probes: Vec<ProbeDescriptor>,
}

impl From<ServiceV1> for ServiceV2 {
    fn from(v1: ServiceV1) -> Self {
        Self {
            id: v1.id,
            replicas: v1.replicas,
            resources: v1.resources,
            driver: v1.driver.into(),
            listeners: v1.listeners,
            startup_probes: v1.startup_probes,
            readiness_probes: v1.readiness_probes,
            liveness_probes: v1.liveness_probes,
        }
    }
}

/// Current VM-only `Schedule` payload per ADR-0050 § 2 + OQ-4.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ScheduleV3 {
    pub id: WorkloadId,
    pub job: JobV3,
    pub cron_expr: CronExpr,
}

pub type Schedule = ScheduleV3;

/// **FROZEN.** Inner V1 payload of the intent-side `Schedule`, before
/// `[vm.volume]` existed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ScheduleV1 {
    pub id: WorkloadId,
    pub job: JobV1,
    pub cron_expr: CronExpr,
}

impl From<ScheduleV1> for ScheduleV2 {
    fn from(v1: ScheduleV1) -> Self {
        Self { id: v1.id, job: v1.job.into(), cron_expr: v1.cron_expr }
    }
}

impl ServiceV3 {
    /// Validating constructor for the wire-side
    /// [`crate::api::submit::SubmitSpecInput::Service`] payload per
    /// ADR-0051 § 4. Mirrors [`Job::from_submit`]'s validation
    /// surface plus Service-specific listener rules:
    ///
    /// * `id` non-empty after trim → [`WorkloadId::new`].
    /// * `replicas > 0` → [`NonZeroU32`].
    /// * `resources.memory` is a non-zero whole number of MiB.
    /// * Driver validation (`vm.command` non-empty after trim, per
    ///   ADR-0083).
    /// * `listeners.len() >= 1`
    ///   ([`crate::aggregate::ParseError::ListenerMissing`] projected
    ///   onto [`AggregateError::Validation`]).
    /// * No two listeners share `(port, protocol)`.
    /// * `port != 0` per listener.
    /// * The guest-reserved intake range is unavailable to listeners.
    /// * `protocol` parses to `Proto` (case-insensitive `tcp` / `udp`).
    /// * The combined dial-bearing startup, readiness and liveness probe
    ///   count does not exceed `GUEST_PROBE_SLOTS`; the fieldless
    ///   `GuestListeners` startup gate consumes no dial slot.
    pub fn from_submit(
        input: crate::api::submit::ServiceSpecInput,
    ) -> Result<Self, AggregateError> {
        let crate::api::submit::ServiceSpecInput {
            id,
            replicas,
            resources,
            driver,
            listeners,
            startup_probes,
            readiness_probes,
            liveness_probes,
        } = input;

        // Identity + scalar field validation — mirrors `Job::from_submit`.
        let id = WorkloadId::new(&id)?;
        let replicas = NonZeroU32::new(replicas).ok_or_else(|| AggregateError::Validation {
            field: "replicas",
            message: format!("replica count must be non-zero; got {replicas}"),
        })?;
        validate_workload_memory(resources.memory)?;

        let driver = validate_driver_input(driver, replicas)?;

        let validated = validate_service_listeners(listeners)?;

        validate_probe_mechanics(&startup_probes, "startup_probes")?;
        validate_probe_mechanics(&readiness_probes, "readiness_probes")?;
        validate_probe_mechanics(&liveness_probes, "liveness_probes")?;

        validate_guest_listener_roles(&startup_probes, &readiness_probes, &liveness_probes)?;
        validate_guest_listener_sole_startup(&startup_probes)?;

        validate_guest_probe_count(&startup_probes, &readiness_probes, &liveness_probes)?;

        // ADR-0080 § D1 — this is the SECOND ingress (the API/wire
        // path; the TOML parser is the first). `ProbeDescriptor.idx`
        // is parser-assigned by contract, so a caller-supplied value
        // is NOT trusted here: it is re-assigned from each vector's
        // own 0-based position. Without this, a wire client could
        // submit two descriptors of one role carrying the same `idx`
        // and collide their durable probe-result rows under the
        // `(alloc_id, role, probe_idx)` key (§ D2), silently losing
        // one probe's observations to LWW.
        let startup_probes = reindex_probes_by_position(startup_probes);
        let readiness_probes = reindex_probes_by_position(readiness_probes);
        let liveness_probes = reindex_probes_by_position(liveness_probes);

        Ok(Self {
            id,
            replicas,
            resources: Resources { cpu: resources.cpu, memory: resources.memory },
            driver,
            listeners: validated,
            startup_probes,
            readiness_probes,
            liveness_probes,
        })
    }
}

fn validate_service_listeners(
    listeners: Vec<crate::api::submit::ListenerInput>,
) -> Result<Vec<Listener>, AggregateError> {
    use std::collections::BTreeSet;
    use std::num::NonZeroU16;

    use crate::dataplane::backend_key::Proto;
    use crate::guest_transport::guest_reserved_ports;

    if listeners.is_empty() {
        return Err(AggregateError::Validation {
            field: "listeners",
            message: "a service requires at least one listener".to_string(),
        });
    }
    let mut seen: BTreeSet<(u16, &'static str)> = BTreeSet::new();
    let mut validated = Vec::with_capacity(listeners.len());
    for listener in listeners {
        let port = NonZeroU16::new(listener.port).ok_or_else(|| AggregateError::Validation {
            field: "listeners[].port",
            message: "listener port must be in 1..=65535".to_string(),
        })?;
        let reserved = guest_reserved_ports();
        if reserved.contains(&port.get()) {
            return Err(AggregateError::Validation {
                field: "listeners[].port",
                message: ParseError::ListenerPortReserved {
                    port: port.get(),
                    first: *reserved.start(),
                    last: *reserved.end(),
                }
                .to_string(),
            });
        }
        let protocol = match listener.protocol.to_ascii_lowercase().as_str() {
            "tcp" => Proto::Tcp,
            "udp" => Proto::Udp,
            other => {
                return Err(AggregateError::Validation {
                    field: "listeners[].protocol",
                    message: format!(
                        "unsupported listener protocol {other:?} (supported protocols: tcp, udp)"
                    ),
                });
            }
        };
        let key = (port.get(), protocol.as_str());
        if !seen.insert(key) {
            return Err(AggregateError::Validation {
                field: "listeners",
                message: format!(
                    "duplicate listener (port={}, protocol={})",
                    port.get(),
                    protocol.as_str()
                ),
            });
        }
        validated.push(Listener { port, protocol });
    }
    Ok(validated)
}

fn dial_bearing_probe_count(
    startup: &[ProbeDescriptor],
    readiness: &[ProbeDescriptor],
    liveness: &[ProbeDescriptor],
) -> usize {
    [startup, readiness, liveness]
        .into_iter()
        .flat_map(|probes| probes.iter())
        .filter(|probe| {
            matches!(probe.mechanic, ProbeMechanic::Tcp { .. } | ProbeMechanic::Http { .. })
        })
        .count()
}

fn validate_guest_probe_count(
    startup: &[ProbeDescriptor],
    readiness: &[ProbeDescriptor],
    liveness: &[ProbeDescriptor],
) -> Result<(), AggregateError> {
    let count = dial_bearing_probe_count(startup, readiness, liveness);
    let max = crate::guest_transport::GUEST_PROBE_SLOTS;
    if count <= max as usize {
        return Ok(());
    }
    Err(AggregateError::Validation {
        field: "probes",
        message: ParseError::ProbeCountExceeded { count, max }.to_string(),
    })
}

/// Project the supported wire driver arm into its intent representation.
///
/// Commands must be non-empty after trimming. Kernel and rootfs path
/// existence remains a VMM create-time concern.
fn validate_driver_input(
    driver: DriverInput,
    replicas: NonZeroU32,
) -> Result<WorkloadDriver, AggregateError> {
    match driver {
        DriverInput::Vm(vm) => {
            if vm.command.trim().is_empty() {
                return Err(AggregateError::Validation {
                    field: "vm.command",
                    message: "command must be non-empty".to_string(),
                });
            }
            let volume = validate_volume_input(vm.volume, replicas)?;
            Ok(WorkloadDriver::Vm(Vm {
                command: vm.command,
                args: vm.args,
                kernel: vm.kernel,
                rootfs: vm.rootfs,
                volume,
                nested_virtualization: vm.nested_virtualization,
            }))
        }
    }
}

/// Validate the `[vm.volume]` declaration: the size grammar, then the
/// single-writer rule (a volume requires `replicas = 1`, ADR-0310).
fn validate_volume_input(
    volume: Option<VmVolumeInput>,
    replicas: NonZeroU32,
) -> Result<Option<VmVolume>, AggregateError> {
    let Some(volume) = volume else { return Ok(None) };
    let size = volume.size.parse::<VolumeSize>().map_err(|error| AggregateError::Validation {
        field: "vm.volume.size",
        message: error.to_string(),
    })?;
    if replicas.get() != 1 {
        return Err(AggregateError::Validation {
            field: "vm.volume",
            message: "a volume requires replicas = 1".to_string(),
        });
    }
    Ok(Some(VmVolume { size }))
}

/// The wire spelling of a validated volume declaration.
impl From<&VmVolume> for VmVolumeInput {
    fn from(volume: &VmVolume) -> Self {
        Self { size: volume.size.to_string() }
    }
}

/// Re-assign every descriptor's `idx` from its 0-based position in
/// its own role vector, per ADR-0080 § D1.
///
/// The TOML parser assigns `idx` at `ServiceSpec` construction and
/// the projection carries it verbatim, so for the CLI path this is an
/// identity transform. For the API/wire path it is the enforcement
/// point: `ProbeDescriptor.idx` is parser-assigned by contract, and a
/// caller-supplied duplicate `(role, idx)` pair would collide two
/// probes' durable rows under the composite key.
fn reindex_probes_by_position(probes: Vec<ProbeDescriptor>) -> Vec<ProbeDescriptor> {
    probes
        .into_iter()
        .enumerate()
        .map(|(position, mut probe)| {
            probe.idx =
                crate::observation::ProbeIdx::new(u32::try_from(position).unwrap_or(u32::MAX));
            probe
        })
        .collect()
}

/// Validate probe mechanic content at the API admission boundary.
///
/// The TOML parser validates at parse time in `parse_http_mechanic` /
/// the API path deserialises `ProbeDescriptor`
/// from JSON and must validate here. Both paths converge on
/// `ProbeMechanic::validate()`.
fn validate_probe_mechanics(
    probes: &[ProbeDescriptor],
    field: &'static str,
) -> Result<(), AggregateError> {
    for (idx, probe) in probes.iter().enumerate() {
        probe.mechanic.validate().map_err(|message| AggregateError::Validation {
            field,
            message: format!("[{idx}]: {message}"),
        })?;
    }
    Ok(())
}

fn validate_guest_listener_roles(
    startup: &[ProbeDescriptor],
    readiness: &[ProbeDescriptor],
    liveness: &[ProbeDescriptor],
) -> Result<(), AggregateError> {
    use crate::observation::ProbeRole;

    for (vector_role, probes) in [
        (ProbeRole::Startup, startup),
        (ProbeRole::Readiness, readiness),
        (ProbeRole::Liveness, liveness),
    ] {
        for (index, probe) in probes.iter().enumerate() {
            if matches!(probe.mechanic, ProbeMechanic::GuestListeners)
                && (vector_role != ProbeRole::Startup || probe.role != ProbeRole::Startup)
            {
                return Err(AggregateError::GuestListenersInvalidRole {
                    vector_role,
                    descriptor_role: probe.role,
                    index,
                });
            }
        }
    }
    Ok(())
}

fn validate_guest_listener_sole_startup(startup: &[ProbeDescriptor]) -> Result<(), AggregateError> {
    if startup.iter().any(|probe| matches!(probe.mechanic, ProbeMechanic::GuestListeners))
        && startup.len() != 1
    {
        return Err(AggregateError::GuestListenersNotSoleStartup { count: startup.len() });
    }
    Ok(())
}

impl ScheduleV3 {
    /// Validating constructor for the wire-side
    /// [`crate::api::submit::SubmitSpecInput::Schedule`] payload per
    /// ADR-0051 § 4 / OQ-5.
    ///
    /// RED scaffold per `.claude/rules/testing.md` § "Production-side
    /// scaffolds": Schedule wire-arm submission is intentionally
    /// deferred. The submit handler returns a structured rejection on
    /// `SubmitSpecInput::Schedule(_)` so this body is unreachable from
    /// any existing test. Lands GREEN in a future slice when the
    /// Schedule streaming endpoint ships.
    #[expect(
        clippy::todo,
        reason = "RED scaffold for ScheduleV3::from_submit — lands in a future slice per ADR-0051 OQ-5"
    )]
    pub fn from_submit(
        _input: crate::api::submit::ScheduleSpecInput,
    ) -> Result<Self, AggregateError> {
        todo!(
            "RED scaffold: ScheduleV3::from_submit lands in a future slice — Schedule wire-arm wiring is intentionally deferred per ADR-0051 OQ-5"
        )
    }
}

// ---------------------------------------------------------------------------
// FROZEN V2 payload family (before `[vm] nested_virtualization`, ADR-0364)
// ---------------------------------------------------------------------------

/// **FROZEN.** V2 workload driver declaration, carried only so
/// [`WorkloadIntentEnvelope::V2`] keeps its archived layout (ADR-0048).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadDriverV2 {
    /// Cloud Hypervisor microVM driver.
    Vm(VmV2),
}

impl From<WorkloadDriverV2> for WorkloadDriverV3 {
    fn from(v2: WorkloadDriverV2) -> Self {
        match v2 {
            WorkloadDriverV2::Vm(vm) => Self::Vm(vm.into()),
        }
    }
}

/// **FROZEN.** V2 microVM declaration, before `nested_virtualization`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct VmV2 {
    /// Command run INSIDE the guest.
    pub command: String,
    /// Argv passed verbatim to the in-guest command.
    pub args: Vec<String>,
    /// Operator-supplied kernel artifact path (BYO).
    pub kernel: String,
    /// Operator-supplied rootfs artifact path (BYO).
    pub rootfs: String,
    /// The workload's node-local persistent volume, when it declares one.
    pub volume: Option<VmVolume>,
}

impl From<VmV2> for VmV3 {
    fn from(v2: VmV2) -> Self {
        Self {
            command: v2.command,
            args: v2.args,
            kernel: v2.kernel,
            rootfs: v2.rootfs,
            volume: v2.volume,
            nested_virtualization: false,
        }
    }
}

/// **FROZEN.** Inner V2 payload of the intent-side `Job`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct JobV2 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV2,
}

impl From<JobV2> for JobV3 {
    fn from(v2: JobV2) -> Self {
        Self { id: v2.id, replicas: v2.replicas, resources: v2.resources, driver: v2.driver.into() }
    }
}

/// **FROZEN.** Inner V2 payload of the intent-side `Service`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ServiceV2 {
    pub id: WorkloadId,
    pub replicas: NonZeroU32,
    pub resources: Resources,
    pub driver: WorkloadDriverV2,
    pub listeners: Vec<Listener>,
    pub startup_probes: Vec<ProbeDescriptor>,
    pub readiness_probes: Vec<ProbeDescriptor>,
    pub liveness_probes: Vec<ProbeDescriptor>,
}

impl From<ServiceV2> for ServiceV3 {
    fn from(v2: ServiceV2) -> Self {
        Self {
            id: v2.id,
            replicas: v2.replicas,
            resources: v2.resources,
            driver: v2.driver.into(),
            listeners: v2.listeners,
            startup_probes: v2.startup_probes,
            readiness_probes: v2.readiness_probes,
            liveness_probes: v2.liveness_probes,
        }
    }
}

/// **FROZEN.** Inner V2 payload of the intent-side `Schedule`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ScheduleV2 {
    pub id: WorkloadId,
    pub job: JobV2,
    pub cron_expr: CronExpr,
}

impl From<ScheduleV2> for ScheduleV3 {
    fn from(v2: ScheduleV2) -> Self {
        Self { id: v2.id, job: v2.job.into(), cron_expr: v2.cron_expr }
    }
}

/// **FROZEN.** V2 workload intent payload, before `nested_virtualization`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub enum WorkloadIntentV2 {
    /// Run-to-completion workload.
    Job(JobV2),
    /// Long-running supervised workload.
    Service(ServiceV2),
    /// Cron-scheduled Job.
    Schedule(ScheduleV2),
}

impl From<WorkloadIntentV2> for WorkloadIntentV3 {
    fn from(v2: WorkloadIntentV2) -> Self {
        match v2 {
            WorkloadIntentV2::Job(job) => Self::Job(job.into()),
            WorkloadIntentV2::Service(service) => Self::Service(service.into()),
            WorkloadIntentV2::Schedule(schedule) => Self::Schedule(schedule.into()),
        }
    }
}

impl VersionedEnvelope for WorkloadIntentEnvelope {
    type Latest = WorkloadIntentV3;

    fn latest(payload: Self::Latest) -> Self {
        Self::V3(payload)
    }

    fn into_latest(self) -> Result<Self::Latest, EnvelopeError> {
        match self {
            Self::V1(payload) => Ok(WorkloadIntentV2::from(payload).into()),
            Self::V2(payload) => Ok(payload.into()),
            Self::V3(payload) => Ok(payload),
        }
    }

    // mutants: skip — `discriminant_offset_from_end` is intentionally
    // `None`. The pre-decode probe remains unavailable for this envelope, so
    // malformed bytes are classified by the decoder itself.
    //
    // COUPLING: this method and `known_discriminants()` immediately
    // below MUST move together. A future re-pin MUST (1) set this to
    // `Some(N)`, (2) confirm `known_discriminants()` already lists
    // every live tag, and (3) add a golden-bytes
    // test that fires on the newly-`Some` offset — do not re-pin one
    // without the other.
    fn discriminant_offset_from_end() -> Option<usize> {
        // Empirically-pinned offset remains unavailable for
        // `WorkloadIntentEnvelope`; returning `None` leaves malformed
        // bytes to the decoder's bytecheck path. The current V1
        // golden-byte fixtures pin the supported archive layout.
        None
    }

    // mutants: skip — `known_discriminants` is unused when
    // `discriminant_offset_from_end` returns `None` (see the
    // COUPLING note on that method above — the two are pinned
    // together and must be re-derived together). Mutations that
    // replace the `&[0, 1, 2]` slice with `Vec::leak(vec![])` /
    // `Vec::leak(vec![1])` produce no
    // observable behaviour change while the offset probe is a
    // no-op.
    fn known_discriminants() -> &'static [u8] {
        // V1 carries rkyv discriminant 0, V2 carries 1, V3 carries 2.
        &[0, 1, 2]
    }

    // mutants: skip — `type_name` feeds only the `EnvelopeError`
    // `Display` form for operator diagnostics. The string content
    // is not load-bearing for any branch (no caller pattern-matches
    // on it), so mutations to `""` / `"xyzzy"` are observationally
    // equivalent to "WorkloadIntentEnvelope". Operator-visible
    // diagnostic regression would be caught at code review of any
    // future error-message golden-string assertion, not by mutation
    // testing.
    fn type_name() -> &'static str {
        "WorkloadIntentEnvelope"
    }
}

impl WorkloadIntentV3 {
    /// Whether the workload's VM driver input opts in to nested
    /// virtualization (ADR-0364).
    ///
    /// # Postconditions
    ///
    /// `true` iff the driver declaration of the Job, Service, or Schedule's
    /// embedded Job sets `nested_virtualization`. A plain workload (field
    /// absent or `false`) returns `false`. Pure: reads the declaration only.
    #[must_use]
    pub const fn requests_nested_virtualization(&self) -> bool {
        let driver = match self {
            Self::Job(job) => &job.driver,
            Self::Service(service) => &service.driver,
            Self::Schedule(schedule) => &schedule.job.driver,
        };
        match driver {
            WorkloadDriverV3::Vm(vm) => vm.nested_virtualization,
        }
    }

    /// Archive a [`WorkloadIntent`] for persistence through the
    /// [`IntentStore`].
    ///
    /// # Postconditions
    ///
    /// On `Ok(bytes)`, `bytes` is the canonical rkyv-archived byte
    /// sequence of `WorkloadIntentEnvelope::V3(self.clone())`. Two
    /// archivals of the same logical [`WorkloadIntent`] produce
    /// byte-identical output. Callers pass `bytes.as_ref()` to the
    /// `IntentStore` trait's `&[u8]` write surface.
    ///
    /// # Observable invariants
    ///
    /// `WorkloadIntent::from_store_bytes(&self.archive_for_store()?, p, None)`
    /// returns `Ok(self_owned)` bit-equivalent to `self` for any
    /// redb path `p`.
    ///
    /// # Errors
    ///
    /// Returns [`EnvelopeError::Malformed`] when the rkyv serialiser
    /// fails (unreachable for valid payloads).
    pub fn archive_for_store(&self) -> Result<AlignedVec, EnvelopeError> {
        let envelope = WorkloadIntentEnvelope::latest(self.clone());
        rkyv::to_bytes::<rkyv::rancor::Error>(&envelope)
            .map_err(|source| EnvelopeError::Malformed { source })
    }

    /// Decode persisted bytes back into a [`WorkloadIntent`].
    ///
    /// # Edge cases
    ///
    /// * Empty `bytes` → [`EnvelopeError::Malformed`].
    /// * Future-binary `V<N+1>` bytes → [`EnvelopeError::UnknownVersion`].
    /// * Truncated / corrupt bytes → [`EnvelopeError::Malformed`].
    ///
    /// # Observable invariants
    ///
    /// On `Err(...)`, exactly one `tracing::error!` event with
    /// `name: "health.startup.refused"` fires BEFORE the `Err`
    /// return — per ADR-0048 § 3 (intent fail-fast policy). The
    /// event carries the `redb_path`, the optional `key`
    /// (`"<unknown>"` when `None`), and the underlying
    /// `envelope_error` for operator diagnosis.
    pub fn from_store_bytes(
        bytes: &[u8],
        redb_path: &Path,
        key: Option<&str>,
    ) -> Result<Self, IntentStoreError> {
        match decode_envelope_bytes::<WorkloadIntentEnvelope>(bytes) {
            Ok(intent) => Ok(intent),
            Err(envelope_error) => {
                tracing::error!(
                    name: "health.startup.refused",
                    redb_path = %redb_path.display(),
                    key = key.unwrap_or("<unknown>"),
                    envelope_error = ?envelope_error,
                    "intent envelope decode failed; control-plane refusing to start",
                );
                Err(IntentStoreError::Envelope {
                    redb_path: redb_path.to_path_buf(),
                    source: envelope_error,
                })
            }
        }
    }

    /// Canonical content-addressed identity of a [`WorkloadIntent`].
    ///
    /// # Postconditions
    ///
    /// Returns SHA-256 over the rkyv-archived **raw inner payload
    /// bytes** of `self` (`rkyv::to_bytes(self)`) — NOT the
    /// envelope-wrapped bytes. Stable across envelope version bumps.
    ///
    /// Per ADR-0050: `WorkloadIntent::Job(j).spec_digest()` produces
    /// a value distinct from `j.spec_digest()` would have produced
    /// pre-migration — the bytes hashed are now the outer enum's
    /// archive (with discriminant + padding), not the bare `JobV3`.
    /// This is the operator-observable single-cut migration boundary
    /// for content-addressed identity. The `ServiceVipAllocator`
    /// memo (ADR-0049) keys by the value this method returns —
    /// remains stable across reconciler ticks because the input
    /// `WorkloadIntent::Service(_)` value is byte-stable.
    ///
    /// # Errors
    ///
    /// Returns [`EnvelopeError::Malformed`] if the rkyv serialiser
    /// fails (unreachable for valid payloads).
    pub fn spec_digest(&self) -> Result<ContentHash, EnvelopeError> {
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(self)
            .map_err(|source| EnvelopeError::Malformed { source })?;
        Ok(ContentHash::of(bytes.as_ref()))
    }
}

/// Input shape for `Job::from_submit`. The CLI deserialises TOML into this
/// type; the server deserialises JSON into the same type; both route
/// through the same constructor.
///
/// Per ADR-0031 §2 the shape is flat top-level (`id`, `replicas`),
/// `resources: ResourcesInput`, `#[serde(flatten)] driver: DriverInput`.
/// `deny_unknown_fields` on every struct + a tagged enum enforce
/// exactly-one driver table at parse time.
///
/// Carries `Serialize` / `Deserialize` so REST handlers and the CLI can
/// reuse this type verbatim as the body / field shape for
/// `POST /v1/workloads` and `GET /v1/workloads/{id}` (ADR-0014 §Shared types).
/// Carries `utoipa::ToSchema` so the generated `OpenAPI` document
/// (ADR-0009, `cargo openapi-gen`) renders the spec shape
/// consistently across the server and CLI lanes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobSpecInput {
    pub id: String,
    pub replicas: u32,
    pub resources: ResourcesInput,
    #[serde(flatten)]
    pub driver: DriverInput,
}

/// Wire-shape twin of [`Resources`].
///
/// Per ADR-0031 §2 / `.claude/rules/development.md` § State-layer
/// hygiene: the rkyv-archived intent-side `Resources` is kept clean of
/// serde-only / utoipa-only concerns; this twin carries the wire-side
/// derives. The projection onto `Resources` is field-by-field inside
/// `Job::from_submit` (no `From` impl: the ≥3-call-sites rule isn't met,
/// and the validation rules — a non-zero whole-MiB `memory` — must fire on the
/// way through anyway).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResourcesInput {
    /// CPU quantity: `500m`, `0.5` or `2`.
    #[schema(value_type = String, example = "500m")]
    pub cpu: CpuQuantity,
    /// Memory size: `<digits><unit>` over `B`, `KiB`, `MiB`, `GiB`, `TiB`.
    #[schema(value_type = String, example = "128MiB")]
    pub memory: ByteSize,
}

/// Driver dispatch on a [`JobSpecInput`].
///
/// Per ADR-0031 §2 a tagged enum with `#[serde(flatten)]` on the field
/// surfaces the supported `[vm]` table as `DriverInput::Vm(...)`.
/// `deny_unknown_fields` on the enum rejects unsupported driver tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum DriverInput {
    /// Cloud Hypervisor microVM — the `[vm]` table in TOML (ADR-0082 /
    /// ADR-0083, GH #42).
    Vm(VmInput),
    // Future: Wasm(WasmInput)
}

/// Operator-facing `[vm]` table fields (ADR-0082 / ADR-0083, GH #42).
/// Mirrors the runtime `traits::driver::VmPayload` shape — `String`,
/// not `PathBuf`, for both `kernel` and `rootfs` (serde-clean wire
/// shape). The optional `volume` is the workload's node-local persistent
/// volume (GH #348, ADR-0310).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VmInput {
    /// Command run INSIDE the guest.
    pub command: String,
    /// Argv passed verbatim to the in-guest command.
    pub args: Vec<String>,
    /// Operator-supplied kernel artifact path (BYO).
    pub kernel: String,
    /// Operator-supplied rootfs artifact path (BYO).
    pub rootfs: String,
    /// The `[vm.volume]` declaration, when the workload has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<VmVolumeInput>,
    /// The workload opts in to nested virtualization (ADR-0364). Omitted
    /// from the wire when `false`, so a plain spec is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nested_virtualization: bool,
}

/// Reverse conversion — reconstruct the wire-shape `JobSpecInput` from a
/// validated `Job` aggregate. Used by `describe_workload` (ADR-0008 §GET
/// /v1/workloads/{id}) to render the stored spec back onto the wire after
/// rkyv access + deserialize.
///
/// Non-fallible by construction: every field in `JobSpecInput` is a
/// projection of a field already validated by `Job::from_submit`. Cloning
/// the `id` is cheap — `WorkloadId::to_string()` is an owned ASCII string.
impl From<&Job> for JobSpecInput {
    fn from(job: &Job) -> Self {
        // Per ADR-0031 Amendment 1, project the intent-shape
        // `WorkloadDriver` back to the wire-shape `DriverInput` while
        // preserving the VM driver kind.
        let driver = match &job.driver {
            WorkloadDriver::Vm(vm) => DriverInput::Vm(VmInput {
                command: vm.command.clone(),
                args: vm.args.clone(),
                kernel: vm.kernel.clone(),
                rootfs: vm.rootfs.clone(),
                volume: vm.volume.as_ref().map(VmVolumeInput::from),
                nested_virtualization: vm.nested_virtualization,
            }),
        };
        Self {
            id: job.id.to_string(),
            replicas: job.replicas.get(),
            resources: ResourcesInput { cpu: job.resources.cpu, memory: job.resources.memory },
            driver,
        }
    }
}

// ---------------------------------------------------------------------------
// Describe-wire render constructors — the inverse of the `from_submit`
// family per ADR-0064 § 3. Validation lives on the submit side
// (`from_submit`); rendering lives here (`to_describe`). Each projects a
// persisted intent payload onto its describe-wire shape in
// `crate::api::describe`.
// ---------------------------------------------------------------------------

impl JobV3 {
    /// Project a persisted `Job` onto its describe-wire shape per
    /// ADR-0064 § 3. The Job arm carries no platform-derived field, so
    /// this delegates to the existing [`From<&Job>`] impl. (`Job =
    /// Job`.)
    #[must_use]
    pub fn to_describe(&self) -> JobSpecInput {
        JobSpecInput::from(self)
    }
}

impl ServiceV3 {
    /// The **single source** for this Service's operator-declared
    /// listener-port set, in declaration order (D-BLOCKER1
    /// one-source/two-readers, GH #241).
    ///
    /// The projection keeps TCP listeners only, emits each port once, and
    /// preserves the order of each port's first TCP listener. Both the
    /// reconciler producer (`overdrive_reconcilers::project_service_listen_ports`,
    /// the Service arm) and the Slice 05 liveness-restart spec path read
    /// through this one method, so the inbound-TPROXY projection is identical
    /// across the two readers.
    #[must_use]
    pub fn listen_ports(&self) -> Vec<std::num::NonZeroU16> {
        let mut seen = std::collections::BTreeSet::new();
        self.listeners
            .iter()
            .filter(|listener| listener.protocol == crate::dataplane::Proto::Tcp)
            .filter_map(|listener| seen.insert(listener.port).then_some(listener.port))
            .collect()
    }

    /// Project a persisted `Service` plus its platform-issued VIP onto
    /// the describe-wire [`crate::api::describe::ServiceSpecOutput`] per
    /// ADR-0064 § 3.
    ///
    /// The `vip` is passed in by the handler after a read-only
    /// `allocator.get(&spec_digest)` (ADR-0064 OQ-7) — the allocator
    /// memo is the source of truth (ADR-0049 § 5a), so the VIP is NOT
    /// read from the spec (the spec carries no VIP). Keeping the VIP a
    /// parameter keeps this render constructor pure and the dependency
    /// direction correct: `overdrive-core` does not reach into the
    /// control plane (ADR-0064 § 3).
    ///
    /// Listeners project from the intent shape (`NonZeroU16` / `Proto`)
    /// back to the wire shape (`u16` / lowercase protocol string), in
    /// declaration order — the inverse of the projection
    /// [`Service::from_submit`] applies.
    ///
    /// The three probe vectors (`startup_probes`, `readiness_probes`,
    /// `liveness_probes`) project read-only from the persisted intent so
    /// an operator who declared a `[[health_check.startup]]` probe sees
    /// it reflected on describe (the round-trip gap this closes per the
    /// ADR-0064 amendment). Readiness / liveness surface as `[]` until
    /// slices 02-01 / 02-02 populate them.
    #[must_use]
    pub fn to_describe(
        &self,
        vip: crate::id::ServiceVip,
    ) -> crate::api::describe::ServiceSpecOutput {
        // Both persisted driver arms reuse the existing describe union.
        let driver = match &self.driver {
            WorkloadDriver::Vm(vm) => DriverInput::Vm(VmInput {
                command: vm.command.clone(),
                args: vm.args.clone(),
                kernel: vm.kernel.clone(),
                rootfs: vm.rootfs.clone(),
                volume: vm.volume.as_ref().map(VmVolumeInput::from),
                nested_virtualization: vm.nested_virtualization,
            }),
        };
        let listeners = self
            .listeners
            .iter()
            .map(|listener| crate::api::submit::ListenerInput {
                port: listener.port.get(),
                protocol: listener.protocol.as_str().to_owned(),
            })
            .collect();
        crate::api::describe::ServiceSpecOutput {
            id: self.id.to_string(),
            replicas: self.replicas.get(),
            resources: ResourcesInput { cpu: self.resources.cpu, memory: self.resources.memory },
            driver,
            listeners,
            startup_probes: self.startup_probes.clone(),
            readiness_probes: self.readiness_probes.clone(),
            liveness_probes: self.liveness_probes.clone(),
            vip,
        }
    }
}

impl ScheduleV3 {
    /// RED scaffold per `.claude/rules/testing.md` § "Production-side
    /// scaffolds": Schedule describe is unreachable in Phase 1 (no
    /// Schedule can be persisted — [`Schedule::from_submit`] is itself
    /// a scaffold). The describe handler returns a structured rejection
    /// on `WorkloadIntent::Schedule`, so this body is unreachable from
    /// any existing test. Lands GREEN when the Schedule submit path
    /// ships per ADR-0064 OQ-5.
    #[expect(clippy::todo, reason = "RED scaffold — lands with Schedule submit per OQ-5")]
    #[must_use]
    pub fn to_describe(&self) -> crate::api::describe::ScheduleSpecOutput {
        todo!(
            "RED scaffold: Schedule::to_describe lands with the Schedule submit path per ADR-0064 OQ-5"
        )
    }
}

// ---------------------------------------------------------------------------
// Node aggregate
// ---------------------------------------------------------------------------

/// The intent-side Node aggregate. Carries a node's declared identity,
/// region, and capacity envelope.
///
/// rkyv-archived bytes are canonical; serde-JSON is the wire form. See
/// [`Job`] for the full canonicalisation story.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct Node {
    pub id: NodeId,
    pub region: Region,
    pub capacity: Resources,
}

impl Node {
    /// Validating constructor. Rejects zero-memory capacity per US-01 AC.
    ///
    /// Wraps [`NodeId`] and [`Region`] `FromStr` errors through
    /// `AggregateError::Id(..)` via `#[from]`.
    pub fn new(spec: NodeSpecInput) -> Result<Self, AggregateError> {
        let NodeSpecInput { id, region, cpu, memory } = spec;
        let id = NodeId::new(&id)?;
        let region = Region::new(&region)?;
        if memory.bytes() == 0 {
            return Err(AggregateError::Validation {
                field: "memory",
                message: "node capacity must not declare zero memory".to_string(),
            });
        }
        let capacity = Resources { cpu, memory };
        Ok(Self { id, region, capacity })
    }
}

/// Input shape for `Node::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSpecInput {
    pub id: String,
    pub region: String,
    pub cpu: CpuQuantity,
    pub memory: ByteSize,
}

// ---------------------------------------------------------------------------
// Allocation aggregate
// ---------------------------------------------------------------------------

/// The intent-side Allocation aggregate. Links a Job and a Node through
/// typed newtypes only — no raw String / u64 identifiers per US-01 AC.
///
/// rkyv-archived bytes are canonical; serde-JSON is the wire form. See
/// [`Job`] for the full canonicalisation story.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct Allocation {
    pub id: AllocationId,
    pub workload_id: WorkloadId,
    pub node_id: NodeId,
}

impl Allocation {
    /// Validating constructor. The `AllocationId` is typically freshly
    /// minted by the caller; this constructor validates each newtype
    /// parse via their `FromStr` impls, wrapping failures through
    /// `AggregateError::Id(..)`.
    pub fn new(spec: AllocationSpecInput) -> Result<Self, AggregateError> {
        let AllocationSpecInput { id, workload_id, node_id } = spec;
        let id = AllocationId::new(&id)?;
        let workload_id = WorkloadId::new(&workload_id)?;
        let node_id = NodeId::new(&node_id)?;
        Ok(Self { id, workload_id, node_id })
    }
}

/// Input shape for `Allocation::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationSpecInput {
    pub id: String,
    pub workload_id: String,
    pub node_id: String,
}

// ---------------------------------------------------------------------------
// Policy / Investigation stubs
// ---------------------------------------------------------------------------

/// Policy aggregate stub. Per ADR-0011, this carries only the ID newtype
/// as primary field in Phase 1; behavioural fields land Phase 2+.
///
/// SCAFFOLD: true
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub id: PolicyId,
}

/// Investigation aggregate stub. Per ADR-0011 and whitepaper §12, this
/// carries only the ID newtype in Phase 1.
///
/// SCAFFOLD: true
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Investigation {
    pub id: InvestigationId,
}

// ---------------------------------------------------------------------------
// Intent-key derivation
// ---------------------------------------------------------------------------

/// Canonical intent-key derivation surface.
///
/// Every caller (CLI, handler, describe) routes through these functions —
/// any drift-prone second copy in production code violates US-01's
/// shared-artifacts-registry entry for `intent_key`. The string form is
/// `workloads/<WorkloadId::display>`, `nodes/<NodeId::display>`, or
/// `allocations/<AllocationId::display>` per ADR-0011.
///
/// The wrapped bytes are always valid UTF-8 by construction — the `<id>`
/// half flows through `Display` for a newtype whose `validate_label`
/// guarantees ASCII-only output (see `id::validate_label`), and the
/// prefix is a fixed ASCII literal.
pub struct IntentKey(Vec<u8>);

impl IntentKey {
    /// Derive the intent key for a workload aggregate body —
    /// `workloads/<id>`. Per ADR-0050 OQ-5 single-cut migration: this
    /// replaces the legacy `for_job` derivation. The aggregate body
    /// at this key carries `WorkloadIntentEnvelope` rkyv-archived
    /// bytes (Job / Service / Schedule).
    pub fn for_workload(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}").into_bytes())
    }

    /// The `workloads/` key prefix — the scan root the reconciler
    /// hydration + boot-rebuild paths use to read every persisted
    /// workload-aggregate intent (paired with [`Self::for_workload`]).
    ///
    /// This is the single occurrence of the `workloads/` literal used as
    /// a *scan prefix* — every scan site consumes it (and the companion
    /// [`Self::is_canonical_workload_record`] predicate) rather than
    /// re-spelling the string, so the prefix and its sub-key skip rule
    /// cannot drift out of sync across crates. The only other in-tree
    /// uses of the literal are the sibling key *constructors*
    /// ([`Self::for_workload`], [`Self::for_workload_stop`],
    /// [`Self::for_workload_generation`], [`Self::for_workload_kind`]),
    /// which build canonical keys rather than participate in scan/skip
    /// logic; all live in this file (`intent_key_canonical` asserts the
    /// literal stays confined to it).
    #[must_use]
    pub const fn workload_prefix() -> &'static [u8] {
        b"workloads/"
    }

    /// Whether `key` is a canonical `workloads/<id>` aggregate-body
    /// record — the ONLY key shape under the [`Self::workload_prefix`]
    /// scan root that carries a `WorkloadIntent` envelope body.
    ///
    /// Returns `true` iff `key` starts with `workloads/` AND the
    /// remaining `<id>` suffix is non-empty and contains no `/` byte.
    /// The generic `/`-exclusion is the anti-drift core of this rule:
    /// it makes every sub-key sibling — `workloads/<id>/stop`,
    /// `workloads/<id>/kind`, `workloads/<id>/generation` (ADR-0073),
    /// and every FUTURE `workloads/<id>/<subkey>` — return `false` with
    /// no further edits, so no scan site can silently mis-decode a
    /// sentinel / scalar sub-key value as an aggregate envelope. Pure,
    /// synchronous, no allocation.
    pub fn is_canonical_workload_record(key: &[u8]) -> bool {
        let Some(suffix) = key.strip_prefix(Self::workload_prefix()) else {
            return false;
        };
        !suffix.is_empty() && !suffix.contains(&b'/')
    }

    /// The head key of a workload's revision lineage (`<workload key>/current`).
    pub fn for_workload_head(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}/current").into_bytes())
    }

    /// The key of one revision row of a workload's lineage
    /// (`<workload key>/revisions/<lowercase hex>`).
    pub fn for_workload_revision(id: &WorkloadId, hash: &ContentHash) -> Self {
        Self(format!("workloads/{id}/revisions/{hash}").into_bytes())
    }

    /// The scan prefix of a workload's revision rows
    /// (`<workload key>/revisions/`).
    pub fn workload_revision_prefix(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}/revisions/").into_bytes())
    }

    /// Whether the raw stored key `key` is the head (`workloads/<id>/current`) or a revision
    /// row (`workloads/<id>/revisions/<non-empty>`) of a workload's lineage; false for the
    /// body, every other sibling and any key outside `workloads/`. An associated fn over the
    /// scan's raw key bytes, as `is_canonical_workload_record` is: no key constructor from
    /// raw bytes exists.
    ///
    /// Structural: the `<id>` segment carries no `/` (the id grammar forbids it), so the
    /// segment after the first `/` alone decides; no sibling list is enumerated.
    pub fn is_lineage_key(key: &[u8]) -> bool {
        let Some(suffix) = key.strip_prefix(Self::workload_prefix()) else {
            return false;
        };
        let Some(split) = suffix.iter().position(|byte| *byte == b'/') else {
            return false;
        };
        let (id, rest) = suffix.split_at(split);
        let Some(rest) = rest.strip_prefix(b"/") else {
            return false;
        };
        if id.is_empty() {
            return false;
        }
        rest == b"current" || rest.strip_prefix(b"revisions/").is_some_and(|hash| !hash.is_empty())
    }

    /// The workload id of a stored head key (`workloads/<id>/current`), `None` for every other key:
    /// `Some` iff [`Self::is_lineage_key`] holds, the segment after the id is exactly `current`, and
    /// the id validates. Pure; no key is spelled by hand and no sibling list is enumerated.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the classifier from
    // `is_lineage_key`; this body accepts nothing.
    #[allow(
        clippy::missing_const_for_fn,
        reason = "SCAFFOLD: the real body parses the key and is not const"
    )]
    #[must_use]
    pub fn workload_id_of_head_key(_key: &[u8]) -> Option<WorkloadId> {
        None
    }

    /// Derive the intent key for a workload's stop signal —
    /// `workloads/<id>/stop`. Per ADR-0050 OQ-5 single-cut migration:
    /// this replaces the legacy `for_job_stop` derivation. The stop
    /// sentinel is a separate intent record so the original aggregate
    /// stays readable for audit / rollback / debug; the value is the
    /// empty byte slice — the existence is the signal.
    pub fn for_workload_stop(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}/stop").into_bytes())
    }

    /// Derive the intent key of one allocation's stop intent —
    /// `workloads/<workload_id>/stopping/<allocation_id>` (a persisted format, ADR-0440). A
    /// non-lineage sibling: neither [`Self::is_canonical_workload_record`] nor
    /// [`Self::is_lineage_key`] holds for it.
    #[must_use]
    pub fn for_workload_stopping(workload: &WorkloadId, alloc: &AllocationId) -> Self {
        Self(format!("workloads/{workload}/stopping/{alloc}").into_bytes())
    }

    /// The ids of a stop-intent key: `Some` iff `key` is `workloads/<id>/stopping/<id>` with both
    /// ids valid and the suffix after `stopping/` non-empty and free of `/`. Pure; no sibling list.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the classifier; this body
    // accepts nothing.
    #[allow(
        clippy::missing_const_for_fn,
        reason = "SCAFFOLD: the real body parses the key and is not const"
    )]
    #[must_use]
    pub fn stopping_ids_of(_key: &[u8]) -> Option<(WorkloadId, AllocationId)> {
        None
    }

    /// Derive the intent key for a workload's desired-run generation —
    /// `workloads/<id>/generation`.
    ///
    /// A monotonic `u64` bumped by `overdrive workload restart` (ADR-0073
    /// item 4); the `WorkloadLifecycle` reconciler places a fresh instance
    /// until the generation's successor allocation row is observed (ADR-0335). The value is
    /// 8-byte big-endian; an absent key decodes as generation `0`. Stored
    /// as a separate intent record (sibling-key precedent:
    /// `workloads/<id>/stop` is an empty-byte sentinel, `workloads/<id>/kind`
    /// is a single ASCII discriminator — neither is rkyv-envelope-wrapped,
    /// and neither is this).
    ///
    /// Aligns with #180's `workloads/<id>/current` pointer vocabulary;
    /// folds into that pointer row when #180's revision lineage lands (a
    /// single-cut migration already anticipated in ADR-0050 § Consequences).
    pub fn for_workload_generation(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}/generation").into_bytes())
    }

    /// Derive the intent key for a workload's kind discriminator —
    /// `workloads/<id>/kind`.
    ///
    /// Per ADR-0047 §1 / slice 02 of `workload-kind-discriminator`: the
    /// workload-kind discriminator (`service` / `job` / `schedule`) is
    /// persisted as a separate intent record alongside the `Job`
    /// aggregate. The streaming endpoint reads this key at submit-stream
    /// open time to dispatch on per-kind streaming-event sibling enums
    /// (ADR-0047 §3 [D7]); the reconciler runtime reads it at
    /// `hydrate_desired` time to populate `WorkloadLifecycleState.workload_kind`
    /// so the natural-exit emission path (ADR-0037 Amendment 2026-05-10)
    /// fires for Job-kind workloads.
    ///
    /// The value at this key is a single ASCII byte: `s` for Service,
    /// `j` for Job, `c` for sChedule. A single-byte discriminator (vs
    /// rkyv-archived enum) keeps the read path branch-free at every
    /// consumer and makes the file shape trivially debuggable with
    /// `bpftool` / `redb-cli` / hex dumps.
    pub fn for_workload_kind(id: &WorkloadId) -> Self {
        Self(format!("workloads/{id}/kind").into_bytes())
    }

    /// Derive the intent key for a Schedule. Stable for any valid
    /// `WorkloadId` per the same ASCII-only invariants that govern
    /// [`Self::for_workload`]. The string form is `schedules/<WorkloadId::Display>`.
    ///
    /// Per ADR-0047 §1 / slice 05 of `workload-kind-discriminator`,
    /// Schedule is a third workload kind alongside Service and Job;
    /// it persists alongside `[job]` in TOML but lives at its own
    /// canonical key prefix so a job-named-the-same and a
    /// schedule-named-the-same remain distinct intents at the
    /// IntentStore level (no key collision, no "stop the schedule"
    /// shape stops the standalone job, ...).
    pub fn for_schedule(id: &WorkloadId) -> Self {
        Self(format!("schedules/{id}").into_bytes())
    }

    /// Derive the intent key for a Node.
    pub fn for_node(id: &NodeId) -> Self {
        Self(format!("nodes/{id}").into_bytes())
    }

    /// Derive the intent key for a workflow *instance* —
    /// `workflows/<correlation>`. Per ADR-0064 §5: a committed
    /// `Action::StartWorkflow` persists a workflow-instance desired-intent
    /// keyed by the instance [`CorrelationKey`], mirroring how
    /// `StartAllocation` persists workload intent. The
    /// `WorkflowLifecycle` reconciler's `hydrate_desired` scans the
    /// `workflows/` prefix to read every desired instance back; the value
    /// at this key is the workflow spec's inputs (the kind name), NOT a
    /// derived status (`development.md` § "Persist inputs, not derived
    /// state").
    ///
    /// The `<correlation>` half flows through the `CorrelationKey`'s
    /// canonical string form, which is valid UTF-8 by construction, so the
    /// wrapped bytes stay UTF-8 (the struct-level invariant).
    pub fn for_workflow_instance(correlation: &CorrelationKey) -> Self {
        Self(format!("workflows/{correlation}").into_bytes())
    }

    /// The `workflows/` key prefix — the scan root the
    /// `WorkflowLifecycle` reconciler's `hydrate_desired` uses to read
    /// every persisted workflow-instance intent (paired with
    /// [`Self::for_workflow_instance`]).
    #[must_use]
    pub const fn workflow_instance_prefix() -> &'static [u8] {
        b"workflows/"
    }

    /// The one intent key holding the singleton public-ingress Route set.
    /// The only production definition of this literal.
    pub fn public_route_set() -> Self {
        Self(b"public-ingress/route-set".to_vec())
    }

    /// The prefix under which public certified-key custody records are
    /// stored (`public-ingress/certified-key/<PublicCertifiedKeyId>`). The
    /// only production definition of this literal.
    #[must_use]
    pub const fn public_certified_key_prefix() -> &'static [u8] {
        b"public-ingress/certified-key/"
    }

    /// The custody record key of one public certified key
    /// (`public-ingress/certified-key/<PublicCertifiedKeyId>`), built from
    /// [`Self::public_certified_key_prefix`].
    pub fn for_public_certified_key(id: &PublicCertifiedKeyId) -> Self {
        let mut key = Self::public_certified_key_prefix().to_vec();
        key.extend_from_slice(id.as_str().as_bytes());
        Self(key)
    }

    /// Derive the intent key for an Allocation.
    pub fn for_allocation(id: &AllocationId) -> Self {
        Self(format!("allocations/{id}").into_bytes())
    }

    /// Raw bytes view of the intent key. Used by `IntentStore::put` /
    /// `get`.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Canonical string form — `workloads/<WorkloadId>`, `nodes/<NodeId>`, or
    /// `allocations/<AllocationId>`. Always succeeds: the byte buffer is
    /// UTF-8 by construction (see the struct-level docs).
    ///
    /// `expect` is the right idiom here: the buffer is built entirely
    /// from a fixed ASCII prefix and the lowercased-ASCII output of
    /// `validate_label`, so `from_utf8` cannot fail without violating a
    /// type-system invariant the `id.rs` proptests pin.
    #[allow(clippy::expect_used)]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0)
            .expect("IntentKey bytes are always valid UTF-8 by construction")
    }
}

/// Scan the `workloads/` intent prefix and decode every canonical
/// aggregate-body record into `(key, WorkloadIntent)` pairs.
///
/// This is the shared desired-side scan for the three trait-based
/// consumers — `VmReclamation` hydration, `ListenerFactStore` boot
/// rebuild, and the DNS-frontend boot rebuild. Its policy is
/// **SKIP-on-undecodable**: a row is dropped (never fatal) when its key
/// is not valid UTF-8, is not a canonical `workloads/<id>` record (per
/// [`IntentKey::is_canonical_workload_record`] — every
/// `workloads/<id>/<subkey>` sibling is excluded), or whose value fails
/// the [`WorkloadIntent::from_store_bytes`] decode. The ONLY error this
/// returns is the underlying [`IntentStore::scan_prefix`] failure.
///
/// It is deliberately NOT used by the store's own boot-validation walks
/// in `overdrive-store-local`'s `redb_backend.rs`, which REFUSE on an
/// undecodable envelope and iterate raw redb before a store object even
/// exists — those share only the
/// [`IntentKey::is_canonical_workload_record`] predicate with this loop,
/// not the loop itself.
pub async fn scan_workload_intents(
    store: &dyn IntentStore,
    redb_path: &Path,
) -> Result<Vec<(String, WorkloadIntent)>, IntentStoreError> {
    let rows = store.scan_prefix(IntentKey::workload_prefix()).await?;
    let mut records = Vec::with_capacity(rows.len());
    for (key_bytes, value_bytes) in rows {
        let Ok(key_str) = std::str::from_utf8(&key_bytes) else { continue };
        if !IntentKey::is_canonical_workload_record(&key_bytes) {
            continue;
        }
        let Ok(intent) =
            WorkloadIntent::from_store_bytes(value_bytes.as_ref(), redb_path, Some(key_str))
        else {
            continue;
        };
        records.push((key_str.to_owned(), intent));
    }
    Ok(records)
}
