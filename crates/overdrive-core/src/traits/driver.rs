//! [`Driver`] — a workload backend (microVM, VM, unikernel, WASM).
//!
//! Each driver is a thin trait object owned by the node agent. Production
//! wires concrete drivers (`CloudHypervisorDriver`, `WasmDriver`);
//! simulation wires `SimDriver` with configurable failure modes for
//! scheduler and reconciler tests.
//!
//! See `docs/whitepaper.md` §6 for the driver catalogue.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;

use crate::aggregate::Listener;
use crate::aggregate::probe_descriptor::ProbeDescriptor;
use crate::byte_size::ByteSize;
use crate::cpu_quantity::CpuQuantity;
use crate::guest_transport::GuestTransportAssignment;
use crate::{AllocationId, SpiffeId};

/// Driver class — the `driver` field in a job spec maps 1:1 to a variant.
///
/// Stable: new drivers are appended; existing variants never change their
/// wire form. [`Display`] and [`FromStr`] emit `vm`, `unikernel`, `wasm` —
/// matching `docs/whitepaper.md` §6.
///
/// `MicroVm` (`"microvm"`) was deleted as a single-cut, greenfield
/// migration (step 01-10, GH #42 — `docs/feature/
/// microvm-driver-cloud-hypervisor/intake.md` Decision I-5): it was never
/// reachable — no [`DriverPayload`] variant, no `Driver` impl, and no
/// operator TOML table ever constructed or consumed it — so its removal is
/// not the "stable wire form" exception the sentence above forbids. The
/// microVM driver this feature ships is `Self::Vm` (`"vm"`); the
/// microVM-vs-full-VM distinction that once justified two variants does not
/// exist (Overdrive does not support full VMs).
///
/// Carries `utoipa::ToSchema` so the wire-typed `TransitionSource::Driver`
/// variant in `overdrive-control-plane::api` can register the schema
/// transitively (DWD-03). `utoipa` is a declarative-derive crate with no
/// runtime I/O — the dst-lint banned-API list does not enumerate it.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum DriverType {
    /// Cloud Hypervisor microVM (hotplug, virtiofs, any OS).
    Vm,
    /// Cloud Hypervisor + Unikraft unikernel.
    Unikernel,
    /// Wasmtime — serverless WASM functions.
    Wasm,
}

impl DriverType {
    /// Canonical string — matches the job-spec `driver` field.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vm => "vm",
            Self::Unikernel => "unikernel",
            Self::Wasm => "wasm",
        }
    }
}

impl Display for DriverType {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DriverType {
    type Err = UnknownDriverType;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw {
            "vm" => Ok(Self::Vm),
            "unikernel" => Ok(Self::Unikernel),
            "wasm" => Ok(Self::Wasm),
            other => Err(UnknownDriverType(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown driver type: {0:?}")]
pub struct UnknownDriverType(pub String);

/// A driver's structured refusal to start one allocation (ADR-0032 §4,
/// ADR-0083 §D5, DWD-24).
///
/// The driver authors both halves where the cause is still known:
/// [`Self::class`] is the machine-readable cause the operator surface
/// renders, and [`Self::detail`] is the verbatim low-level diagnostic the
/// row keeps for audit. They are independent channels — **no consumer may
/// recover the class by inspecting `detail`'s spelling**, which is exactly
/// the text-reparsing coupling this type retires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverStartFailure {
    /// The typed cause. Encodes the driver family, so an independent
    /// `driver` field cannot contradict it.
    pub class: DriverStartClass,
    /// Non-empty verbatim low-level diagnostic, preserved verbatim as
    /// `AllocStatusRow.detail`. NEVER a classification input.
    pub detail: String,
}

impl Display for DriverStartFailure {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "driver {} rejected start: {}", self.class.driver_type(), self.detail)
    }
}

/// The driver-family discriminator for a [`DriverStartFailure`]
/// (ADR-0083 §D5). There is deliberately no sibling `driver` field: the
/// family rides the variant, so a mismatched driver/cause pair is
/// unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DriverStartClass {
    Vm(VmStartFailure),
    /// A failure with no named class for this driver family. Converts to
    /// the pre-existing `DriverInternalError`; the ONLY unknown fallback.
    Unclassified {
        driver: DriverType,
    },
}

impl DriverStartClass {
    /// The driver family this cause belongs to.
    #[must_use]
    pub const fn driver_type(&self) -> DriverType {
        match self {
            Self::Vm(_) => DriverType::Vm,
            Self::Unclassified { driver } => *driver,
        }
    }
}

/// `VmDriver`'s named start causes (ADR-0083 §D5 rows 1-12 and 15). Not
/// every cause originates in `VmmError`: the kernel/rootfs preflight, the
/// boot deadline, `VmmExit`, guest control, and the storage-sidecar facts
/// are `VmDriver`'s own.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VmStartFailure {
    /// A second caller tried to author the same allocation while its first
    /// VM start or supervisor still owned the allocation-scoped resources.
    /// The allocation identity is carried structurally so callers never
    /// need to recover ownership from diagnostic prose.
    AllocationAlreadyOwned { alloc: AllocationId },
    /// The configured kernel path was absent at this allocation's start.
    KernelNotFound { path: String },
    /// The configured rootfs master was absent at this allocation's start.
    RootfsNotFound { path: String },
    /// The hypervisor binary could not be found — spawn-time `NotFound`
    /// only; names every path searched.
    HypervisorAbsent { searched: Vec<String> },
    /// The guest never signalled READY within the driver's boot deadline.
    /// `console_tail` is the live `VmmDiagnostics` snapshot, never text
    /// reconstructed from the timeout.
    BootDeadlineExceeded { deadline_ms: u64, console_tail: Option<String> },
    /// The configured kernel is present but not loadable on this arch.
    /// `detail` is the validator's own stable format diagnosis — never the
    /// hypervisor's misleading firmware-size-cap wording.
    KernelFormatUnsupported { path: String, arch: String, detail: String },
    /// The host cannot supply one confinement control.
    ConfinementUnavailable { control: ConfinementControl, detail: String },
    /// The hypervisor process ended before the guest reported an exit
    /// (before READY, or after READY and before the guest command was
    /// released).
    GuestExitUnreported { vmm_exit_code: Option<i32>, vmm_signal: Option<u8> },
    /// READY arrived but the guest command could not be delivered before
    /// the allocation reached Running.
    GuestCommandDispatchFailed { detail: String },
    /// The workload's volume could not be attached (ADR-0317, ADR-0318).
    VolumeUnavailable { cause: crate::volume::VolumeUnavailableCause },
    /// The workload opted into nested virtualization, but this node's
    /// configuration does not declare `[node] nested_virtualization`
    /// (ADR-0371). Refused before any claim, run directory or process.
    NestedNotOffered,
}

/// The confinement control a host failed to supply (ADR-0083 §D5 row 6).
/// One cause class discriminated by a typed field — never a stringly-typed
/// discriminant.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfinementControl {
    Landlock,
    Seccomp,
    UidDrop,
    RlimitFsize,
    RlimitNofile,
    KvmAccess,
}

impl ConfinementControl {
    /// Canonical lowercase label — the enum owns its own vocabulary per
    /// `.claude/rules/development.md` § "Label enums own their string
    /// representation".
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Landlock => "landlock",
            Self::Seccomp => "seccomp",
            Self::UidDrop => "uid_drop",
            Self::RlimitFsize => "rlimit_fsize",
            Self::RlimitNofile => "rlimit_nofile",
            Self::KvmAccess => "kvm_access",
        }
    }
}

impl Display for ConfinementControl {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Error)]
pub enum DriverError {
    #[error("{failure}")]
    StartRejected { failure: DriverStartFailure },
    #[error("allocation {alloc} not found")]
    NotFound { alloc: AllocationId },
    #[error("driver I/O: {0}")]
    Io(#[from] std::io::Error),
    /// `Driver::resize` is not implemented by this driver in this feature.
    /// The `--api-socket` hotplug substrate is kept in `VmConfig` for GH #92
    /// (right-sizing / CPU hotplug) but is not exercised by any path here;
    /// resize therefore rejects honestly rather than silently no-oping.
    /// (ADR-0082 §D4 Amendment 2026-08-18.)
    #[error("driver {driver} does not support resize for allocation {alloc}: {detail}")]
    ResizeUnsupported { driver: DriverType, alloc: AllocationId, detail: String },
    /// A VM start whose spec has no [`GuestTransportAssignment`].
    /// Non-terminal start failure; it arises only from a composition error,
    /// which placement never issues.
    #[error("allocation {alloc} has no guest transport assignment for the VMM")]
    GuestTransportMissing { alloc: AllocationId },
    /// A launch abandoned because an operator `stop` or `restart`, or node
    /// shutdown, raised its lane's [`LaunchSupersession`] signal (ADR-0334).
    ///
    /// A typed outcome, not a failure: it has no [`DriverStartFailure`], no
    /// `TransitionReason`, and so no representation that could be written as a
    /// `Failed` row or charged to a restart budget. It means a clean teardown
    /// with nothing left behind; a teardown that fails is `StartRejected`.
    #[error("start superseded by a newer desired state")]
    StartSuperseded,
}

/// The convergence lane's supersession signal, as a launch sees it (ADR-0334).
///
/// The convergence owner opens a lane for the target of every tick and raises
/// its signal when an operator `workload stop` or `workload restart` commits,
/// or when the node begins shutdown. A driver's `start` reads it at its step
/// boundaries and inside its interruptible waits.
///
/// # Contract
///
/// - **Precondition:** none.
/// - **Postcondition:** [`LaunchSupersession::is_superseded`] is true from the
///   moment the signal is raised, forever after (a level, never an edge).
///   [`LaunchSupersession::superseded`] resolves when `is_superseded()` is true
///   (immediately if it already is) and never resolves otherwise; it is
///   cancel-safe.
/// - **Edge case:** a signal raised before the call, or twice, behaves as once.
/// - **Invariant:** `superseded()` resolves iff `is_superseded()` is true at
///   some instant after the call.
#[async_trait]
pub trait LaunchSupersession: Send + Sync {
    /// True from the moment the signal is raised, forever after.
    fn is_superseded(&self) -> bool;

    /// Resolves when [`LaunchSupersession::is_superseded`] is true (immediately
    /// if it already is); never resolves otherwise. Cancel-safe.
    async fn superseded(&self);
}

/// Resource envelope for an allocation — cgroup limits for processes,
/// virtio-mem / hotplug target for VMs.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct Resources {
    pub cpu: CpuQuantity,
    pub memory: ByteSize,
}

/// What the scheduler handed to the node agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationSpec {
    pub alloc: AllocationId,
    pub identity: SpiffeId,
    /// Tagged per-driver invocation payload (ADR-0083 §D3, GH #42).
    /// Replaces the former flat `command: String` / `args: Vec<String>`
    /// fields — every read goes through [`DriverPayload::command`] /
    /// [`DriverPayload::args`] (or a full `match` where the driver-kind
    /// distinction matters, e.g. the `[vm]`-only fields). The routing
    /// key for [`DriverRegistry::get`] is [`DriverPayload::driver_type`].
    ///
    /// Per `.claude/rules/development.md` § "Type-driven design": a
    /// second, `Option`-shaped field alongside the existing flat ones
    /// (`vm: Option<VmPayload>`) was rejected — it would let `vm:
    /// Some(..)` coexist with a meaningful top-level `command`, the
    /// exact sentinel shape that rule forbids.
    pub driver: DriverPayload,
    pub resources: Resources,
    /// Validated health-check probe declarations per ADR-0054 §3.
    ///
    /// Carried from the reconciler-emitted `Action::StartAllocation`
    /// down to the worker-side `VmDriver` so the driver's
    /// `on_alloc_running` lifecycle hook can hand them to
    /// `ProbeRunner::start_alloc`.
    ///
    /// For Phase 1 Job-kind and Schedule-kind workloads the
    /// reconciler constructs an empty `Vec` — those kinds have no
    /// probes per ADR-0054 §2 ("probes are a Service-kind concern").
    /// Service-kind workloads project the descriptors from
    /// `ServiceSpec.health_check` (per ADR-0057) into the
    /// reconciler-emitted `AllocationSpec`.
    pub probe_descriptors: Vec<ProbeDescriptor>,

    /// The allocation's guest transport handoff (D16-CLAIM): workload
    /// address, gateway, launch token and the claimed guest CID. `None`
    /// means no guest owner is composed (sim-driver fixtures only);
    /// production `StartAllocation` always sets it.
    pub transport: Option<GuestTransportAssignment>,

    /// The full declared Service listener set in declaration order (D14 item
    /// 2). `WorkloadLifecycle` projects the live intent's `listeners` at
    /// hydrate-desired time and clones them into emitted allocations. This is
    /// in-memory only; Job, Schedule and absent intents have no listeners.
    pub declared_listeners: Vec<Listener>,
}

impl AllocationSpec {
    /// The TCP view of [`Self::declared_listeners`]: the TCP-protocol
    /// listeners' ports in declaration order (PR-4).
    #[must_use]
    pub fn tcp_service_ports(&self) -> Vec<NonZeroU16> {
        self.declared_listeners
            .iter()
            .filter(|listener| listener.protocol == crate::dataplane::Proto::Tcp)
            .map(|listener| listener.port)
            .collect()
    }
}

/// Tagged per-driver invocation payload (ADR-0083 §D3). The routing key
/// [`DriverPayload::driver_type`] is what [`DriverRegistry::get`] indexes
/// on; `command()` / `args()` borrow the fields carried by the VM payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverPayload {
    Vm(VmPayload),
}

/// `[vm]` invocation fields — the Cloud Hypervisor microVM driver
/// (ADR-0082 / ADR-0083, GH #42).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmPayload {
    /// Command run INSIDE the guest.
    pub command: String,
    /// Argv passed verbatim to the in-guest command.
    pub args: Vec<String>,
    /// Operator-supplied kernel artifact path (BYO).
    pub kernel: PathBuf,
    /// Operator-supplied rootfs artifact path (BYO).
    pub rootfs: PathBuf,
    /// The workload's node-local volume, when its spec declares one
    /// (GH #348, ADR-0310). `None` states no volume: the launch makes no
    /// `ensure`, no claim wait and no second `--disk`.
    pub volume: Option<VolumePayload>,
    /// The workload opts in to nested virtualization (ADR-0364); the driver
    /// copies it into `VmConfig`, and the launch renders `--cpus boot=N,nested=on`.
    pub nested_virtualization: bool,
}

/// The volume a launch ensures and attaches (GH #348, ADR-0318).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumePayload {
    /// The owning workload; the volume's identity (ADR-0311).
    pub workload: crate::id::WorkloadId,
    /// The declared size.
    pub size: crate::volume::VolumeSize,
}

impl DriverPayload {
    /// The routing key — [`DriverRegistry::get`] indexes on this.
    #[must_use]
    pub const fn driver_type(&self) -> DriverType {
        match self {
            Self::Vm(_) => DriverType::Vm,
        }
    }

    /// Borrow the command carried by the VM payload.
    #[must_use]
    pub fn command(&self) -> &str {
        match self {
            Self::Vm(v) => &v.command,
        }
    }

    /// Borrow the argv carried by the VM payload.
    #[must_use]
    pub fn args(&self) -> &[String] {
        match self {
            Self::Vm(v) => &v.args,
        }
    }
}

/// The set of workload drivers this node composed (ADR-0022's
/// pre-committed registry migration; ADR-0083 §D1, GH #42).
///
/// **Absence of a key is a first-class answer**, not an error state: a
/// node with no `cloud-hypervisor` installed simply has no [`DriverType::Vm`]
/// entry, and that absence *is* SD-5's capability gate.
pub struct DriverRegistry {
    by_type: BTreeMap<DriverType, Arc<dyn Driver>>,
}

impl DriverRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self { by_type: BTreeMap::new() }
    }

    /// Keyed on `driver.r#type()` — the driver names itself; no second
    /// source of truth to drift.
    pub fn insert(&mut self, driver: Arc<dyn Driver>) {
        self.by_type.insert(driver.r#type(), driver);
    }

    #[must_use]
    pub fn get(&self, t: DriverType) -> Option<&Arc<dyn Driver>> {
        self.by_type.get(&t)
    }

    #[must_use]
    pub fn supports(&self, t: DriverType) -> bool {
        self.by_type.contains_key(&t)
    }

    /// `BTreeMap`, not `HashMap`: iterated for the admission-rejection
    /// message and `health.startup` logging — ordering is observed
    /// (`.claude/rules/development.md` § "Ordered-collection choice").
    pub fn kinds(&self) -> impl Iterator<Item = DriverType> + '_ {
        self.by_type.keys().copied()
    }
}

impl Default for DriverRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Opaque handle returned by the driver at start. The node agent does not
/// inspect its contents — it is the driver's private tracking state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationHandle {
    pub alloc: AllocationId,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllocationState {
    Pending,
    Running,
    Draining,
    Terminated,
    Failed { reason: String },
}

/// Classified exit observed by the driver-internal watcher when the
/// underlying workload process exits naturally (the watcher's
/// `child.wait()` resolves) or under a stop signal.
///
/// `CleanExit` covers `wait()` returning `ExitStatus::success()` (exit
/// code 0). `Crashed` carries either an `exit_code` (non-zero `wait()`
/// result) or a `signal` (the kernel killed the process); never both
/// populated, never both `None`.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum ExitKind {
    /// Process exited with status 0 — successful natural completion.
    CleanExit,
    /// Process exited non-zero, was signalled by the kernel, or both.
    /// Watcher constructs from `ExitStatus::code()` /
    /// `ExitStatus::signal()`.
    Crashed { exit_code: Option<i32>, signal: Option<i32> },
}

/// Exit observation for a driver-owned allocation.
///
/// Emitted by the driver's per-alloc watcher task on `child.wait()`
/// resolution and consumed by the worker-side `exit_observer`
/// subsystem, which classifies the event into an `AllocStatusRow` and
/// writes it to the `ObservationStore`.
///
/// `intentional_stop` is the load-bearing discriminator that
/// distinguishes operator-driven termination (`Driver::stop` was
/// called — the workload's exit, even if it was via SIGTERM/SIGKILL,
/// is `Terminated`) from natural crashes (the watcher saw
/// `child.wait()` resolve without a prior `stop` call —
/// classified as `Failed`). Per RCA §Approved fix item 4.
///
/// # Invariants
///
/// - **LWW dominance.** When the worker subsystem writes an obs row
///   in response to this event, it MUST source the row's
///   `LogicalTimestamp` from the same `Clock` instance the action
///   shim uses for its `Running` writes. A watcher that mints
///   timestamps from a divergent clock loses LWW races against
///   stale shim writes (see RCA §Risk).
/// - **`intentional_stop` ordering.** `Driver::stop` MUST set the
///   shared `intentional_stop` flag to `true` BEFORE delivering
///   SIGTERM. Otherwise the watcher reads the flag while it is
///   still `false`, classifies the SIGTERM-induced `wait()`
///   resolution as `Crashed`, and writes a `Failed` row for an
///   operator-stop. Per RCA §Risk "`stop` vs natural exit race".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitEvent {
    pub alloc: AllocationId,
    pub kind: ExitKind,
    pub intentional_stop: bool,
    /// Newline-joined tail of the last [`STDERR_TAIL_LINES`] lines the
    /// workload wrote to stderr before exiting. `None` when the driver
    /// could not capture stderr (no `Stdio::piped()` wiring, the pipe
    /// was closed by the workload, or the watcher detected an I/O
    /// error mid-stream). Per ADR-0033 Amendment 2026-05-10.
    ///
    /// Producers:
    /// - `VmDriver` (production): consumes the VMM stderr stream line-by-
    ///   line into a bounded ring buffer of capacity
    ///   `STDERR_TAIL_LINES`; on exit emits the ring contents joined by
    ///   `\n` (no trailing newline).
    /// - `SimDriver` (tests): emits `None` by default; tests that
    ///   want to exercise the tail-rendering path inject explicit
    ///   stderr via the sim driver's tail-injection API.
    pub stderr_tail: Option<String>,
    /// Set only when the driver observed, immediately after exit and
    /// before any teardown, that the allocation's cgroup scope had a
    /// nonzero `oom_kill` counter (ADR-0082 §D8, the D-3 fold-in).
    /// `VmDriver` sets this only on its VMM-died branch. `None` means "not
    /// observed to be OOM" -- it does NOT mean "confirmed not OOM": a
    /// read error also yields `None`, per this fold-in's best-effort
    /// scope.
    ///
    /// Producer: `VmDriver`'s per-alloc exit watcher
    /// (`overdrive_worker::vm_driver::run_exit_watcher`) — read via
    /// [`crate::traits::cgroup_accounting::CgroupAccounting::oom_kill_count`]
    /// exactly once, on the "no agent EXIT report, VMM died" branch
    /// only (never when the guest self-reported an exit status).
    pub oom: Option<OomFacts>,
}

/// The observed cgroup-OOM facts threaded onto [`ExitEvent::oom`]
/// (ADR-0082 §D8). `limit_bytes` costs no I/O — it is
/// `MemoryPlan::cgroup_max_bytes()`, already held by `VmDriver` from
/// `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OomFacts {
    pub limit_bytes: u64,
    pub oom_kill_count: u64,
}

/// The exit facts a driver's own watcher observed for one end, read through
/// [`Driver::await_end_observed`]. `kind` and `oom` are exactly the
/// [`ExitEvent::kind`] and [`ExitEvent::oom`] the watcher puts on the
/// `ExitEvent` for the same end. `ExitEvent::intentional_stop` and
/// `stderr_tail` are not part of the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedExit {
    pub kind: ExitKind,
    pub oom: Option<OomFacts>,
}

/// What [`Driver::await_end_observed`] resolved with.
///
/// `Exited` when the driver's own watcher observed and classified the end.
/// `NotObserved` when the allocation is not supervised at the read and no
/// watcher published for it, or a double has no scripted exit facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndObservation {
    Exited(ObservedExit),
    NotObserved,
}

/// Number of trailing stderr lines `VmDriver` retains for inclusion
/// on the [`ExitEvent`]. The constant is the project-wide SSOT so the
/// driver-side ring buffer (which fills it) and the renderer (which
/// displays it as "stderr (last N lines):") read from one source.
/// Per ADR-0033 Amendment 2026-05-10 / step 02-05 of
/// `workload-kind-discriminator`.
pub const STDERR_TAIL_LINES: usize = 5;

#[async_trait]
pub trait Driver: Send + Sync + 'static {
    /// Which driver this is. Stable — the `driver` field of a job spec
    /// deserialises to the same variant.
    fn r#type(&self) -> DriverType;

    /// Spawn the workload described by `spec` and return an opaque
    /// `AllocationHandle` the operator uses to address it.
    ///
    /// # Running-confirmed gate (post-condition)
    ///
    /// Drivers that emit `ExitEvent`s via [`Driver::take_exit_receiver`]
    /// (i.e. those whose `start` spawns a per-alloc watcher / scheduled
    /// emitter) MUST stash a `tokio::sync::oneshot::Sender<()>` whose
    /// receiver is awaited by the watcher BEFORE its first
    /// `ExitEvent` send on the channel. The action shim fires the
    /// gate via [`Driver::release_for_exit_emission`] exactly once,
    /// after one of:
    ///
    /// - the corresponding `obs.write(AllocStatus::Running)` has
    ///   committed Ok, or
    /// - the May-2 retry path has exhausted retries and degraded to a
    ///   `LifecycleEvent`-only emission (the gate must STILL fire on
    ///   that liveness rail — otherwise the watcher leaks forever
    ///   waiting on a oneshot that nothing will ever send).
    ///
    /// This is the structural happens-before edge between the action
    /// shim's "Running row committed" and the watcher's first
    /// `ExitEvent` emission. Without it, a sub-millisecond-lifetime
    /// workload's exit event can race the action shim's `Running`
    /// write and be silently dropped by the observer's
    /// `find_prior_row → NoPriorRow` arm. See
    /// `docs/feature/fix-exit-observer-running-gate/deliver/rca.md`
    /// (Solution 1') for the full RCA.
    ///
    /// # Idempotency
    ///
    /// `release_for_exit_emission` is idempotent: a call against an
    /// alloc whose gate has already fired (or whose alloc is unknown
    /// to the driver) is a no-op, NOT a panic. This protects against
    /// future call sites firing the gate twice (e.g. a successful
    /// retry AND the May-2 degraded-escalation path both firing).
    /// `tokio::sync::oneshot::Sender::send` consumes the sender, so
    /// double-fire is structurally impossible at the type level —
    /// the idempotency guarantee here is about the lookup-and-take
    /// path in this method, not the channel itself.
    ///
    /// # Observable invariant
    ///
    /// No `ExitEvent` reaches the consumer of
    /// [`Driver::take_exit_receiver`] before the corresponding gate
    /// has fired (or, equivalently, before the gate's
    /// `oneshot::Sender` has been dropped — see "Sender drop"
    /// below).
    ///
    /// # Sender drop (orphan path)
    ///
    /// If the action shim crashes or otherwise panics between
    /// `driver.start` resolving and the gate firing, the stashed
    /// `oneshot::Sender` is eventually dropped (when the driver is
    /// dropped, or when the alloc's slot is evicted). The watcher's
    /// `oneshot::Receiver::await` then resolves to `Err(RecvError)`,
    /// which the watcher treats as "proceed and emit the event". The
    /// observer's `find_prior_row` then handles the present-or-absent
    /// row case as today (May-2 RCA). This matches the today-reality
    /// orphan-process condition the predecessor RCA accepts as out of
    /// scope.
    ///
    /// # Default implementation
    ///
    /// Drivers that have no watcher (no `ExitEvent` emission path)
    /// do not need to override [`Driver::release_for_exit_emission`];
    /// the default no-op is correct for them.
    ///
    /// # Supersession (ADR-0334)
    ///
    /// `supersession` is the convergence lane's signal for this launch. A driver
    /// with an interruptible wait reads it at its step boundaries and inside the
    /// wait; a driver with none names the parameter `_supersession` and says so.
    /// [`DriverError::StartSuperseded`] is returnable only after the driver
    /// observed the signal and means a clean teardown with nothing left behind
    /// (a teardown that fails is `StartRejected`, never `StartSuperseded`). A
    /// driver with no interruptible wait never returns it.
    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError>;

    /// Complete the Running-confirmed release for `handle.alloc`. See the
    /// post-condition section on [`Driver::start`] for the full contract:
    /// idempotent, exactly-once-per-alloc by construction, and a no-op for an
    /// unknown allocation.
    ///
    /// The action shim calls this after `obs.write(Running)`
    /// resolves Ok, OR after the May-2 retry-exhaustion-degraded
    /// `LifecycleEvent` path runs. Either firing site is sufficient
    /// for the watcher's gate-await to release.
    ///
    /// A VM implementation may additionally release its deferred
    /// guest-initiated beacon `EXEC` reply. In that case this future MUST NOT
    /// resolve until the socket write either completed or was handled
    /// fail-closed, and only then may it fire the exit-event gate. The future
    /// owns that work: implementations must not detach it onto the ambient
    /// runtime. Cancellation must transfer gate ownership to the supervised
    /// writer, stop any still-incomplete release, complete socket closure or
    /// equivalent fail-closed termination, and only then release the gate; it
    /// must not leave an independently-running command sender or open the gate
    /// through premature sender drop.
    ///
    /// Default: async no-op (drivers with no watcher or deferred reply).
    async fn release_for_exit_emission(&self, _handle: &AllocationHandle) {}

    /// Stop the allocation.
    ///
    /// # Postconditions on Ok
    /// - The workload has been killed and its process is reaped, **or**
    ///   killed and not yet reaped (a VMM that ended
    ///   `VmTermination::KilledNotReaped` after the kill was delivered). In
    ///   the second case the process releases its resources when it is
    ///   reaped and the allocation's host artifacts are removed by
    ///   `VmReclamation` after that; the stop is complete and the
    ///   allocation is stopped.
    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError>;

    /// Pre-existing observation surface — retained for tests and
    /// status queries that prefer point lookup over the obs row
    /// stream. The supported observation seam for crash detection is
    /// the watcher-emitted `ExitEvent` consumed by the
    /// `exit_observer` worker subsystem; production callers do not
    /// poll `status()` to detect crashes.
    ///
    /// # Post-stop contract
    ///
    /// After [`Driver::stop`] returns `Ok(())`, a subsequent
    /// `status()` against the same handle returns
    /// `Err(DriverError::NotFound)`. Drivers do not retain
    /// terminal-state memory for stopped allocations — durable
    /// terminal-state truth lives in the `ObservationStore`
    /// (`AllocStatusRow`), per the §18 three-layer state taxonomy
    /// and `.claude/rules/development.md` § State-layer hygiene.
    /// A driver that retained a `Terminated` slot would duplicate
    /// observation's job and accumulate one entry per finally-stopped
    /// allocation across a long-running node session.
    ///
    /// Tests that assert on the post-stop state must therefore expect
    /// `Err(DriverError::NotFound { alloc })`, not
    /// `Ok(AllocationState::Terminated)`.
    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError>;

    /// Resolve when the driver no longer holds a running workload for `handle`,
    /// with the exit facts its watcher observed for that end.
    ///
    /// Required, no default: a default could only resolve at once or never, and
    /// either is a wrong answer for some driver. The action shim's guest
    /// activation wait reads it as the "the VMM ended" input.
    ///
    /// # Postconditions
    /// - Resolves when (a) the driver's exit watcher observed the end of the
    ///   workload (for the VM driver: the guest report drained, or the VMM
    ///   ended; a guest reset ends the VMM, so it counts), or (b) the
    ///   allocation is not supervised (stopped, ended, reclaimed, never
    ///   started: the cases `status()` answers `NotFound` for).
    /// - `Exited(facts)` when the driver's own watcher observed and classified
    ///   the end: `facts.kind` and `facts.oom` are exactly the `kind` and `oom`
    ///   that watcher puts on the [`ExitEvent`] for that same end (same
    ///   classification, same single out-of-memory read; `oom` is `None` for
    ///   "not observed to be out of memory", including a failed read, as
    ///   [`ExitEvent::oom`] documents). `NotObserved` when the allocation is
    ///   not supervised at the read and no watcher published for it, or a
    ///   double has no scripted exit facts.
    /// - "Ended" and "how it ended" are one atomic read: for an `Exited` end
    ///   the level and the facts are published in one write, so a reader never
    ///   sees the end without its facts.
    /// - A level, not an edge: if the end is already observed, or the
    ///   allocation is not supervised, it resolves on its first poll with no
    ///   scheduler turn.
    ///
    /// # Independence from the exit-event gate
    /// Resolving neither requires nor causes `release_for_exit_emission`; it
    /// does not take, consume, emit or reorder an `ExitEvent`; and it does not
    /// change `status()`. A driver whose exit watcher is parked at the
    /// Running-confirmed gate still resolves this read once the end is
    /// observed, while `status()` keeps answering `Running`.
    ///
    /// # Edge cases
    /// - Unknown allocation (never started, or already released): resolves on
    ///   its first poll with `NotObserved`.
    /// - Start in progress (claimed, `start` not yet returned): stays
    ///   unresolved until the end is observed, or resolves if the start fails
    ///   and the claim is released.
    /// - A driver with no separable end observation (a scripted double):
    ///   resolves when its scripted exit is raised.
    /// - Never errors. Cancel-safe: dropping the future loses nothing. It is
    ///   not `status()` polling and not a read of the exit-event channel.
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation;

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError>;

    /// Take the single `Receiver<ExitEvent>` this driver emits to.
    /// Returns `Some` on first call, `None` on every subsequent call.
    ///
    /// The `exit_observer` subsystem (in
    /// `overdrive-control-plane::worker::exit_observer`) consumes this
    /// receiver at startup. Drivers that emit exit events
    /// (`VmDriver`, `SimDriver`) override this to return their
    /// internal receiver exactly once.
    ///
    /// Default: `None` — drivers that have no watcher (e.g.
    /// future implementations that do not buffer events) continue to
    /// compile with no extra surface to override.
    ///
    /// # Invariants
    ///
    /// - **LWW dominance.** When the worker subsystem writes an obs
    ///   row in response to an event from this receiver, it MUST
    ///   source the row's `LogicalTimestamp` from the same `Clock`
    ///   instance the action shim uses for its `Running` writes —
    ///   otherwise a watcher write may lose to a stale shim write
    ///   under last-write-wins (RCA §Risk).
    /// - **`intentional_stop` ordering.** `Driver::stop` MUST set the
    ///   shared `intentional_stop` flag to `true` BEFORE delivering
    ///   any termination signal. The watcher reads this when
    ///   classifying the exit so an operator-stop is not
    ///   misclassified as a crash.
    fn take_exit_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<ExitEvent>> {
        None
    }

    /// Lifecycle hook fired by the action shim when an allocation
    /// transitions to `Running` (i.e. immediately after the action
    /// shim writes the `AllocStatusRow { state: Running, .. }` row
    /// via `obs.write`).
    ///
    /// Production [`crate::traits::driver::Driver`] implementations
    /// that hold a reference to the worker's `ProbeRunner` (today:
    /// `overdrive_worker::VmDriver`) override this to call
    /// `probe_runner.start_alloc(spec)`, handing the allocation facts and
    /// validated probe descriptors to the per-alloc supervisor per ADR-0054
    /// § 3.
    ///
    /// Default no-op for drivers that do not run probes
    /// (`overdrive_sim::SimDriver`, future Phase-2 driver types).
    /// Per ADR-0054 § 2 probes are a worker-level concern; sim /
    /// future drivers that delegate to other observation surfaces
    /// continue to compile.
    /// The action shim calls this before it calls
    /// [`Self::release_for_exit_emission`] for the same allocation, so any
    /// `ExitEvent` for the allocation is emitted only after its probe
    /// supervision is registered.
    fn on_alloc_running(&self, _spec: &AllocationSpec) {}

    /// Lifecycle hook: this allocation's workload has ended, or its terminal
    /// state is being claimed. Release every per-allocation supervision
    /// resource the driver holds for `alloc_id`.
    ///
    /// Production drivers that hold the worker's `ProbeRunner` override this
    /// to call `probe_runner.stop_alloc(alloc_id)`, cooperatively cancelling
    /// every per-probe task and dropping the allocation's supervisor
    /// (ADR-0054 § 2).
    ///
    /// # Who calls it
    ///
    /// Whoever ends an allocation or observes its end, for the driver that
    /// owns it: the exit observer once per `ExitEvent` it consumes, before and
    /// independently of any row write; the action shim after `StopAllocation`
    /// and after a genuine-terminal `FinalizeFailed`. A caller never needs a
    /// terminal `AllocStatusRow` to exist first, and there is no ordering
    /// relative to the row write. A restart's predecessor needs no separate
    /// call: its end was already announced by one of the callers above.
    ///
    /// # Preconditions
    ///
    /// - `alloc_id` names one physical execution attempt that will not be
    ///   started again under the same id (allocation ids are not reused after
    ///   a terminal, ADR-0105). A fresh replacement has a different id.
    /// - Called from a synchronous context. The caller holds no lock the
    ///   implementation may need.
    ///
    /// # Postconditions
    ///
    /// - After return, the driver holds no probe supervisor for `alloc_id`: no
    ///   further probe task is started for it, and each task parked on its
    ///   interval exits at its next scheduling point. A probe attempt already
    ///   past its interval wait at the time of the call may complete and write
    ///   one `ProbeResultRow` for `alloc_id`. This is bounded by one attempt
    ///   per task and by the descriptor timeout, and no reader acts on it (see
    ///   Q3).
    /// - Supervision of every other allocation, including the successor of a
    ///   restarted allocation, is unchanged.
    ///
    /// # Edge cases
    ///
    /// - **Unknown, never-registered, or already-stopped `alloc_id`: no-op.**
    ///   This is the normal case for a second author and for non-VM drivers.
    /// - **Repeated calls, from the same or different callers, in any order:
    ///   idempotent.** Concurrent calls are safe.
    /// - **A driver with no probe runner: default no-op.**
    /// - Infallible and non-blocking: it does no I/O and no `.await`, and
    ///   writes no observation row.
    ///
    /// # Observable invariants
    ///
    /// - For a driver with a `ProbeRunner`: the supervised-allocation count
    ///   falls by exactly one when `alloc_id` was supervised, and is unchanged
    ///   otherwise.
    /// - A call never changes the `AllocStatusRow` of any allocation.
    ///
    /// Default no-op, symmetric with [`Self::on_alloc_running`].
    fn on_alloc_terminal(&self, _alloc_id: &AllocationId) {}

    /// Lifecycle hook fired by the action shim when an allocation is
    /// announced `Stable` (ADR-0055 — a NON-terminal condition).
    ///
    /// Startup probing is bounded by the startup window and is
    /// complete at Stable; readiness and liveness are continuous
    /// post-Stable per [`crate::observation::ProbeRole`]'s contract.
    /// Implementations stop ONLY the startup-role tasks and leave the
    /// supervisor alive.
    /// The production driver also starts the allocation's liveness
    /// supervision.
    ///
    /// Per ADR-0080 § D4 this hook exists because routing `Stable`
    /// through [`Self::on_alloc_terminal`] was a category error: it
    /// tore down the whole probe supervisor, making readiness and
    /// liveness structurally unreachable for their entire intended
    /// lifetime.
    ///
    /// Default no-op — symmetric with [`Self::on_alloc_running`] /
    /// [`Self::on_alloc_terminal`].
    fn on_alloc_stable(&self, _alloc_id: &AllocationId) {}

    /// The allocations for which this driver currently holds a live
    /// supervision handle — an authorship claim on that allocation's
    /// ending, in EITHER phase (claimed-and-running, or
    /// ending-being-authored). Reporting only the running phase is
    /// exactly the defect this method's contract refuses (microvm-driver
    /// brief §105a.3 DD-1(b.i)): a reclamation-shaped consumer that reads
    /// this set to decide whether it may safely kill a survivor must see
    /// an allocation whose ending is already in flight as SUPERVISED,
    /// not as abandoned.
    ///
    /// `None` = "this driver does not report supervision" — the caller
    /// MUST read that as "supervision is unavailable", never as
    /// "supervises nothing". An empty `Some(vec![])` and a `None` are
    /// different claims; conflating them authorises a kill-capable
    /// consumer to act on absence of evidence as if it were evidence of
    /// absence.
    ///
    /// Sync deliberately: the live map behind this accessor is a
    /// `parking_lot` guard, and a lock must not be held across
    /// `.await` (`.claude/rules/development.md` § "Concurrency &
    /// async").
    ///
    /// Default: `None`, for drivers that do not report supervision
    /// (`overdrive_worker::VmDriver` keeps the default — correct
    /// rather than an omission, since a reclamation-shaped consumer
    /// only ever acts on VM allocations).
    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        None
    }

    /// Atomically claim authorship of host reclamation for `alloc`.
    ///
    /// The reclamation planner's [`Self::live_allocations`] read is a
    /// snapshot, not a lock: an allocation action may claim the same VM
    /// after planning and before a kill-capable executor runs. A VM driver
    /// therefore implements this as one check-and-insert against the same
    /// supervision map used by `start`. `true` means the caller exclusively
    /// owns cleanup until it calls [`Self::release_supervision`]; `false`
    /// means another ending or start-cleanup owner exists and reclamation
    /// must be a total no-op.
    ///
    /// The claim is deliberately process-local. After a crash, a fresh
    /// driver has no in-memory owner and boot reclamation may adopt durable
    /// host residue. Implementations must make the check-and-insert atomic
    /// and non-blocking; callers hold the claim across asynchronous host I/O.
    ///
    /// Default: refuse. Drivers which do not report VM supervision cannot
    /// safely manufacture an exclusive cleanup lease. A registry with no VM
    /// driver at all remains a distinct, authorising composition fact at the
    /// caller.
    fn try_begin_reclamation(&self, _alloc: &AllocationId) -> bool {
        false
    }

    /// Retire this driver's claim to author `alloc`'s ending. The
    /// reporter of a claim ([`Self::live_allocations`]) is its releaser
    /// — symmetric by design.
    ///
    /// Called strictly AFTER the ending has been authored (a terminal
    /// row committed) or authorship has been abandoned as impossible;
    /// never at process death, never at a watcher's return, and never
    /// while an exit report is still in flight. The intended callers
    /// are: an exit-observer-shaped consumer, once per exit event, on
    /// every retry-outcome arm — not only a successful write — and any
    /// ending-authoring path that writes a terminal row, strictly after
    /// that write resolves `Ok`.
    ///
    /// IDEMPOTENT: an unknown or already-released `alloc` is a no-op,
    /// never a panic. This is load-bearing — both an exit-observer-shaped
    /// caller and an ending-authoring caller may race to release the
    /// same allocation's claim, and both must be safe to call.
    ///
    /// Sync, for the same reason [`Self::live_allocations`] is: the live
    /// map is a `parking_lot` guard.
    ///
    /// Default: no-op, for drivers that do not report supervision.
    fn release_supervision(&self, _alloc: &AllocationId) {}
}
