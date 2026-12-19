//! `VmDriver` — `Driver` over `Arc<dyn Vmm>` (ADR-0082 §§D3-D4, GH #42).
//!
//! Owns everything `Vmm` deliberately does not: cgroup/netns placement,
//! the per-VM run directory, the launch's READY session from the node
//! beacon intake (D17, DG-4), the three-way boot race (guest beacon vs. VMM exit
//! vs. boot deadline), the guest-shutdown-then-terminate split in
//! `stop`, and the authorship-claim lifecycle (brief §105a.3) that a
//! future reclamation-shaped consumer reads through the two defaulted
//! `Driver` methods (`live_allocations`, `release_supervision`).
//!
//! Production wiring (a real `overdrive serve` composing
//! `CloudHypervisorVmm` + a real `VmHostLayout`) lands at the
//! `DriverRegistry` step; this step's own evidence is a
//! `VmDriver`-level acceptance suite against `SimVmm`
//! (`tests/acceptance/vm_driver_stop_totality.rs`) — the enforcement
//! vehicle ADR-0082 §D4 names by name, because `vmm_equivalence.rs`
//! drives the `Vmm` port only and structurally cannot reach the
//! relocated guest half of `stop`.

use overdrive_core::byte_size::ByteSize;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_core::guest_network::GuestNetworkExecGate;
use overdrive_core::guest_transport::{GuestCid, GuestTransportAssignment, LaunchToken};
use overdrive_core::id::AllocationId;
use overdrive_core::observation::ProbeRole;
use overdrive_core::traits::CgroupFs;
use overdrive_core::traits::cgroup_accounting::CgroupAccounting;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverPayload,
    DriverStartClass, DriverStartFailure, DriverType, EndObservation, ExitEvent, ExitKind,
    LaunchSupersession, ObservedExit, OomFacts, Resources, STDERR_TAIL_LINES, VmStartFailure,
    VolumePayload,
};
use overdrive_core::traits::vmm::{
    Result as VmmResult, VM_BOOT_DEADLINE, VMM_CONSOLE_TAIL_MAX_BYTES, VmControl, VmExitWatch,
    VmTermination, Vmm, VmmDiagnostics, VmmError, VmmExit,
};
use overdrive_core::traits::volume_backing::{ClaimState, VolumeBackingError};
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo, BeaconMessage, BeaconSocket};
use overdrive_core::vm::config::{
    HostArch, KERNEL_MAGIC_WINDOW, KernelCmdline, KernelImage, MemoryPlan, RootfsPlan, VmConfig,
    VmConfinement, VmRunDir, VolumeAttachment, vcpus_for,
};
use overdrive_core::volume::{VolumeOperation, VolumeUnavailableCause};
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tracing::warn;

use crate::beacon_intake::{BeaconIntake, BeaconState};
use crate::cgroup_manager::{CgroupManager, CgroupPath};
use crate::probe_runner::ProbeRunner;

/// ADR-0082 §D4 — bounds `stop`'s step 1: the `SHUTDOWN` write's chance
/// to take effect before escalating to `Vmm::terminate`. A guest not
/// reading its socket must not block `stop`.
const VM_SHUTDOWN_REQUEST_DEADLINE: Duration = Duration::from_secs(2);

/// ADR-0082 §D4 — bounds `stop`'s step 2 (`Vmm::terminate`'s grace
/// window). Mirrors the previous process-driver stop-grace role rather
/// than inventing a new policy shape.
const VM_STOP_GRACE: Duration = Duration::from_secs(10);

/// Bounded cooperative-yield budget for draining an already-buffered
/// guest `EXIT` report after the VMM's own exit resolves first at a
/// `select!` poll. Mirrors `overdrive_worker::driver::
/// STDERR_DRAIN_MAX_YIELDS` — cooperative yields, never a
/// `Clock::sleep`, per `.claude/rules/development.md` § "Production
/// code is not shaped by simulation".
const GUEST_REPORT_DRAIN_MAX_YIELDS: u32 = 64;

/// Capacity of the per-driver `ExitEvent` channel. Mirrors
/// `overdrive_worker::driver::EXIT_CHANNEL_CAPACITY`.
const EXIT_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, thiserror::Error)]
enum GuestConsoleReadError {
    #[error("open guest console: {0}")]
    Open(std::io::Error),
    #[error("read guest console metadata: {0}")]
    Metadata(std::io::Error),
    #[error("seek guest console tail: {0}")]
    Seek(std::io::Error),
    #[error("read guest console tail: {0}")]
    Read(std::io::Error),
}

#[async_trait]
trait GuestConsoleTailReader: Send + Sync {
    async fn read_tail(&self, path: &Path) -> Result<Option<String>, GuestConsoleReadError>;
}

struct FsGuestConsoleTailReader;

#[async_trait]
impl GuestConsoleTailReader for FsGuestConsoleTailReader {
    async fn read_tail(&self, path: &Path) -> Result<Option<String>, GuestConsoleReadError> {
        let mut file = tokio::fs::File::open(path).await.map_err(GuestConsoleReadError::Open)?;
        let len = file.metadata().await.map_err(GuestConsoleReadError::Metadata)?.len();
        let start = len.saturating_sub(VMM_CONSOLE_TAIL_MAX_BYTES as u64);
        file.seek(SeekFrom::Start(start)).await.map_err(GuestConsoleReadError::Seek)?;
        let capacity = usize::try_from(len.saturating_sub(start)).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity.min(VMM_CONSOLE_TAIL_MAX_BYTES));
        file.take(VMM_CONSOLE_TAIL_MAX_BYTES as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(GuestConsoleReadError::Read)?;
        Ok(bounded_diagnostic_tail(&bytes))
    }
}

/// The launch's platform kernel command line: the platform default plus the
/// one `overdrive.transport=vsock2,addr=<workload_addr>,dns=<gateway>,launch=<LaunchToken>,beacon=<port>,stream=<port>,control=<port>`
/// token (§ *Guest adaptation contract*, replaces `overdrive.net=`).
///
/// The guest-visible platform transport token for this launch.
fn compose_vm_transport(
    arch: HostArch,
    transport: &GuestTransportAssignment,
    beacon_port: overdrive_core::vm::config::VsockPort,
) -> Result<KernelCmdline, DriverError> {
    let flow_ports = transport.flow_ports();
    let token = format!(
        "overdrive.transport=vsock2,addr={},dns={},launch={},beacon={},stream={},control={}",
        transport.workload_addr(),
        transport.gateway(),
        transport.launch(),
        beacon_port.as_u32(),
        flow_ports.stream().as_u32(),
        flow_ports.control().as_u32(),
    );
    let mut cmdline = KernelCmdline::platform_default(arch);
    if !cmdline.append_platform_token(&token) {
        return Err(start_rejected_unclassified(
            "the validated guest transport token could not be appended to the kernel command line",
        ));
    }
    Ok(cmdline)
}

/// Construct a `DriverError::StartRejected` carrying a typed VM cause plus
/// the verbatim low-level diagnostic (ADR-0083 §D5, DWD-24). Mirrors
/// `overdrive_worker::driver::start_rejected`.
fn start_rejected(class: VmStartFailure, detail: impl Into<String>) -> DriverError {
    DriverError::StartRejected {
        failure: DriverStartFailure { class: DriverStartClass::Vm(class), detail: detail.into() },
    }
}

/// How long a launch waits for the volume's previous writer's claim to clear
/// (ADR-0317). A policy constant, not persisted.
const VOLUME_CLAIM_BOUND: Duration = Duration::from_secs(30);

/// The exit status the Cloud Hypervisor fork returns when the volume disk's
/// exclusive open returns `EBUSY` (ADR-0319; `EXIT_DISK_BUSY` in the fork's
/// `cloud-hypervisor/src/main.rs`). Every other start failure exits 1.
const VMM_EXIT_DISK_BUSY: i32 = 111;

/// The claim poll interval of the launch's claim wait.
const VOLUME_CLAIM_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A typed `VolumeUnavailable` start failure. `source` is the underlying pool
/// error, when there is one; its `Display` is kept in the detail so an operator
/// can tell, for example, `EACCES` from `EIO`.
fn volume_unavailable(
    cause: VolumeUnavailableCause,
    source: Option<&VolumeBackingError>,
) -> DriverError {
    let detail = source.map_or_else(
        || format!("workload volume unavailable: {cause:?}"),
        |error| format!("workload volume unavailable: {cause:?}: {error}"),
    );
    start_rejected(VmStartFailure::VolumeUnavailable { cause }, detail)
}

/// The cause of a failed `ensure`. A `NotFound` for a volume `ensure` is
/// asked to create is a bug and maps to the command failure.
const fn ensure_cause(error: &VolumeBackingError) -> VolumeUnavailableCause {
    match error {
        VolumeBackingError::InsufficientSpace { needed, free } => {
            VolumeUnavailableCause::InsufficientSpace { needed: *needed, free: *free }
        }
        VolumeBackingError::PoolCommand { operation, .. } => {
            VolumeUnavailableCause::PoolCommandFailed { operation: *operation }
        }
        // `ensure` creates the volume, so a `NotFound` from it is a bug in the
        // adapter; the nearest named cause is a failed activation.
        VolumeBackingError::NotFound { .. } => {
            VolumeUnavailableCause::PoolCommandFailed { operation: VolumeOperation::Activate }
        }
        // `VolumeBackingError` is `#[non_exhaustive]`; a future variant is an
        // unclassified pool failure, reported as a failed activation.
        _ => VolumeUnavailableCause::PoolCommandFailed { operation: VolumeOperation::Activate },
    }
}

/// Construct a `DriverError::StartRejected` for a VM failure with no named
/// class. Converts to the pre-existing `DriverInternalError` — the only
/// unknown fallback, never a guessed named cause.
fn start_rejected_unclassified(detail: impl Into<String>) -> DriverError {
    DriverError::StartRejected {
        failure: DriverStartFailure {
            class: DriverStartClass::Unclassified { driver: DriverType::Vm },
            detail: detail.into(),
        },
    }
}

/// The STRUCTURAL `VmmError -> DriverStartClass` join (ADR-0082 §D1.1).
/// Selection is by VARIANT only — no `VmmError::Display` string selects a
/// class, so changing an adapter's prose cannot change the operator's
/// diagnosis. `rootfs` is consumed ONLY to enrich the unclassified `Io`
/// arm's free-form detail with the operator's rootfs directory (ADR-0083
/// §D3b); it never participates in class selection. `@mandatory:mutation_target`.
fn classify_vmm_error(err: &VmmError, rootfs: &RootfsPlan) -> DriverError {
    match err {
        // The detail is the WHOLE `VmmError`, not its inner `source`: the
        // adapter's own `Display` is the low-level diagnostic that names
        // every path searched, and dropping to the bare `io::Error`
        // ("No such file or directory") discards exactly the evidence an
        // operator acts on. Still verbatim adapter text, never a
        // classification input.
        VmmError::HypervisorAbsent { searched, .. } => start_rejected(
            VmStartFailure::HypervisorAbsent { searched: searched.clone() },
            err.to_string(),
        ),
        VmmError::RootfsNotFound { path, source } => start_rejected(
            VmStartFailure::RootfsNotFound { path: path.display().to_string() },
            source.to_string(),
        ),
        VmmError::ConfinementUnavailable { control, detail } => start_rejected(
            VmStartFailure::ConfinementUnavailable { control: *control, detail: detail.clone() },
            detail.clone(),
        ),
        // A staging/spawn failure the adapter does not further distinguish
        // reaches the explicit unknown fallback rather than being guessed
        // into an absence class.
        VmmError::Create { detail } => start_rejected_unclassified(detail.clone()),
        // `create`'s ONLY `Io` source is `ficlone_rootfs` — the per-launch
        // rootfs clone (host adapter: "Every other staging failure stays
        // Io / Create", whose sole `Io` producer there is the clone). After
        // ADR-0083 §D3a the clone targets the operator's OWN rootfs directory
        // (the parent of `[vm] rootfs`), which `Vmm::probe`'s boot-time
        // reflink self-test no longer speaks for (§D3b: `FICLONE` is
        // intra-filesystem). Name that directory and the filesystem capability
        // the clone requires, rather than leaving the operator a bare
        // internal-shaped I/O error. Class selection stays by variant
        // (`Io` -> unclassified) — `rootfs` enriches only the detail — and no
        // `VmStartFailure` variant is minted here: S-VM-94 owns that typing.
        VmmError::Io { .. } => {
            let clone_dir = rootfs.master().parent().unwrap_or_else(|| std::path::Path::new(""));
            start_rejected_unclassified(format!(
                "per-launch rootfs clone into {} failed: {err}; this directory's filesystem \
                 must support reflink (FICLONE) and be writable",
                clone_dir.display(),
            ))
        }
    }
}

/// Per-allocation kernel preflight (ADR-0082 §D2.4, ADR-0083 §D3b): open
/// the path THIS allocation's `[vm]` spec names, read a bounded magic
/// window, and run the pure validator immediately before `Vmm::create`.
///
/// This is the ONLY site where a guest kernel is validated. Artifacts are
/// per-allocation (§D3a), so there is no node-wide kernel to have proven
/// once at boot — the proof is scoped to the allocation that names the
/// path, which is the only honest scope for a per-workload input.
/// `KernelImage::validate` stays the sole constructor of [`KernelImage`];
/// this returns the value it built rather than discarding it, so
/// [`VmConfig`] can consume it. Reads only; it never writes the path or
/// its directory.
async fn preflight_kernel(
    path: &std::path::Path,
    arch: HostArch,
) -> Result<KernelImage, DriverError> {
    let path = path.to_path_buf();
    let header = match read_kernel_magic_window(&path).await {
        Ok(header) => header,
        // The detail NAMES the configured path, mirroring the rootfs
        // preflight's `stat rootfs master {configured}: {err}` shape. A
        // bare `io::Error` ("No such file or directory") tells an operator
        // nothing about WHICH artifact went missing.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(start_rejected(
                VmStartFailure::KernelNotFound { path: path.display().to_string() },
                format!("open kernel image {}: {err}", path.display()),
            ));
        }
        Err(err) => {
            return Err(start_rejected_unclassified(format!(
                "read kernel header {}: {err}",
                path.display()
            )));
        }
    };

    // The validator's own diagnosis is the payload — never the
    // hypervisor's misleading firmware-size-cap wording (C-7).
    KernelImage::validate(path.clone(), arch, &header).map_err(|format_err| {
        start_rejected(
            VmStartFailure::KernelFormatUnsupported {
                path: path.display().to_string(),
                arch: arch.to_string(),
                detail: format_err.to_string(),
            },
            format_err.to_string(),
        )
    })
}

/// Read at most [`KERNEL_MAGIC_WINDOW`] bytes off the named kernel.
/// A short file is not an error here — the pure validator decides whether
/// the bytes it got constitute a loadable image.
async fn read_kernel_magic_window(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;

    let file = tokio::fs::File::open(path).await?;
    let mut header = Vec::with_capacity(KERNEL_MAGIC_WINDOW);
    file.take(KERNEL_MAGIC_WINDOW as u64).read_to_end(&mut header).await?;
    Ok(header)
}

/// Record this launch's rootfs clone location in the platform-owned
/// durable index by creating a symlink `index_link -> clone_dest`
/// (ADR-0083 §§D3f-D3h). Called BEFORE the FICLONE so the link's lifetime
/// contains the clone's. Idempotent against a stale link left by a prior
/// crashed launch of the SAME allocation id: the pre-existing link is
/// removed (NotFound-tolerant) before the fresh one is created, since
/// `symlink(2)` fails `EEXIST` otherwise.
async fn create_index_link(rootfs: &RootfsPlan) -> std::io::Result<()> {
    // Ensure the platform-owned clone-staging root exists before the FICLONE
    // writes the clone into it (ADR-0082 2026-08-18 fourth amendment). In
    // production `compose_vm_driver` created it once at node setup with the
    // confined-identity traverse posture (`0710 root:<gid>`); `create_dir_all`
    // is idempotent and NEVER alters an existing directory's mode, so this
    // never disturbs that posture — it is the driver's belt-and-braces (and
    // lets a harness that bypasses composition stage a clone).
    if let Some(staging) = rootfs.clone_dest().parent() {
        tokio::fs::create_dir_all(staging).await?;
    }
    let link = rootfs.index_link();
    if let Some(parent) = link.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    match tokio::fs::remove_file(link).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    tokio::fs::symlink(rootfs.clone_dest(), link).await
}

/// Remove the rootfs clone FIRST, then its index link (ADR-0083 §D3f) —
/// the ordering that makes `no link ⇒ no clone` true across a crash
/// between the two steps. Best-effort and NotFound-tolerant, but the link
/// is dropped ONLY once the clone is gone (removed now, or already
/// absent). If the clone removal fails for any reason OTHER than
/// `NotFound` — the operator's rootfs directory went read-only / `EROFS` /
/// `EACCES` between the FICLONE and stop — the surviving clone MUST keep
/// its index entry, or it becomes an orphan no reclamation sweep can ever
/// enumerate (§D3h `no link ⇒ no clone`; the "clone exists, link absent"
/// state §D3f's crash table marks *unreachable by construction*). The
/// non-`NotFound` error is surfaced, not swallowed
/// (`.claude/rules/development.md` § "Errors"), and the link is left for
/// the sweep to retry — mirroring the sweep-side twin
/// `RealVmHostState::discard_artifacts`, which likewise returns before
/// touching the link on a non-`NotFound` clone-removal failure. Stop stays
/// best-effort: a failed clone removal must not crash stop, but it must NOT
/// actively create the invisible orphan by removing the link.
/// `@mandatory:mutation_target` — swapping the two removals removes the
/// link first and reopens the "clone without a link" window S-VM-85 exists
/// to close (the `stop_keeps_the_index_link_when_the_clone_removal_fails`
/// test drives exactly this).
async fn remove_clone_then_index_link(rootfs: &RootfsPlan) {
    match tokio::fs::remove_file(rootfs.clone_dest()).await {
        // Clone gone (removed now, or already absent) — safe to drop the link.
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        // Clone still on disk for a reason other than absence — removing the
        // link now would strand it invisibly. Keep the link so the sweep
        // retries; surface the cause rather than absorbing it into silence.
        Err(err) => {
            warn!(
                clone = %rootfs.clone_dest().display(),
                error = %err,
                "per-launch rootfs clone removal failed (non-NotFound); keeping the clone-index \
                 link so the reclamation sweep retries — removing it would orphan the clone \
                 (ADR-0083 §§D3f/D3h)"
            );
            return;
        }
    }
    // The clone is gone — now drop its index link. Best-effort and
    // NotFound-tolerant (a concurrent double-stop may have removed it).
    let _ = tokio::fs::remove_file(rootfs.index_link()).await;
}

async fn remove_clone_then_index_link_for_start(
    rootfs: &RootfsPlan,
    failures: &mut Vec<StartCleanupFailure>,
) {
    match tokio::fs::remove_file(rootfs.clone_dest()).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            failures.push(StartCleanupFailure::new(
                StartCleanupStage::RootfsCloneRemove,
                StartCleanupPathError::RemoveFile {
                    path: rootfs.clone_dest().to_path_buf(),
                    source: err,
                },
            ));
            return;
        }
    }
    match tokio::fs::remove_file(rootfs.index_link()).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => failures.push(StartCleanupFailure::new(
            StartCleanupStage::RootfsIndexRemove,
            StartCleanupPathError::RemoveFile {
                path: rootfs.index_link().to_path_buf(),
                source: err,
            },
        )),
    }
}

#[derive(Debug, Clone, Copy)]
enum StartCleanupStage {
    VmmTerminate,
    RootfsCloneRemove,
    RootfsIndexRemove,
    ScopeKill,
    RunDirectoryRemove,
}

impl StartCleanupStage {
    const fn label(self) -> &'static str {
        match self {
            Self::VmmTerminate => "VMM terminate",
            Self::RootfsCloneRemove => "rootfs clone remove",
            Self::RootfsIndexRemove => "rootfs index remove",
            Self::ScopeKill => "cgroup scope kill",
            Self::RunDirectoryRemove => "run directory remove",
        }
    }
}

#[derive(Debug)]
struct StartCleanupFailure {
    stage: StartCleanupStage,
    detail: String,
}

impl StartCleanupFailure {
    fn new(stage: StartCleanupStage, error: impl std::fmt::Display) -> Self {
        Self { stage, detail: error.to_string() }
    }
}

#[derive(Debug, thiserror::Error)]
enum StartCleanupPathError {
    #[error("remove file {}: {source}", path.display())]
    RemoveFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove directory {}: {source}", path.display())]
    RemoveDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

// ---------------------------------------------------------------------
// VmHostLayout — the per-node, fixed VM-boot template this slice needs
// ---------------------------------------------------------------------

/// The genuinely node-invariant inputs `VmDriver::start` needs to build a
/// [`VmConfig`] that `AllocationSpec` (generic across every driver type)
/// does not carry.
///
/// **Artifacts are NOT here** (ADR-0083 §D3a): the guest kernel and rootfs
/// are per-allocation, read from that allocation's own `VmPayload`
/// (`[vm] kernel` / `[vm] rootfs`), never from node state. There is no
/// node-level artifact configuration anywhere in the process — that is
/// what makes two workloads on one node able to boot two different
/// images, and what lets GH #259's image factory fill the same
/// `VmPayload` fields without `VmDriver` changing at all. Every field
/// that remains is a property of the HOST, not of a workload.
///
/// Every field is `pub` and there is no validating constructor beyond
/// what the field types themselves already enforce — this is
/// `VmDriver`-internal plumbing, not a port or a cross-crate contract.
#[derive(Debug, Clone)]
pub struct VmHostLayout {
    /// Cgroupfs root (`/sys/fs/cgroup` in production). `VmDriver::new`
    /// carries no separate `cgroup_root` parameter (ADR-0082 §D1 pins
    /// its arity at exactly four), so this is where it lives.
    pub cgroup_root: PathBuf,
    /// Root directory under which per-allocation [`VmRunDir`]s are
    /// created (SD-2 — tmpfs in production).
    pub run_dir_root: PathBuf,
    /// The platform-owned clone-index directory
    /// ([`overdrive_core::vm::config::clone_index_dir`] over the node's
    /// durable `data_dir`) where `start` records each launch's rootfs
    /// clone location as a symlink BEFORE the FICLONE (ADR-0083 §§D3f-D3h).
    /// The SAME expression `RealVmHostState`'s `index_dir` is fed, so the
    /// sweep enumerates exactly the links `start` writes.
    pub clone_index_dir: PathBuf,
    /// The platform-owned VM clone-staging root
    /// ([`overdrive_core::vm::config::clone_staging_dir`] over the node's
    /// durable `data_dir`) where each per-launch rootfs clone is FICLONE'd —
    /// a platform-owned directory, never beside the operator's master, so the
    /// confined identity never needs an operator-dir traverse grant (ADR-0082
    /// 2026-08-18 fourth amendment, B1 fix). MUST share the rootfs master's
    /// filesystem (FICLONE is intra-filesystem); `compose_vm_driver` creates
    /// it once with the confined-identity traverse posture at node setup.
    pub clone_staging_dir: PathBuf,
    /// Host CPU architecture — selects the guest cmdline's console
    /// token via [`KernelCmdline::platform_default`], and the
    /// architecture each allocation's kernel is validated against.
    pub arch: HostArch,
    /// The confined identity + rlimits Cloud Hypervisor is spawned
    /// under.
    pub confinement: VmConfinement,
}

// ---------------------------------------------------------------------
// The authorship claim (brief §105a.3) — VmSupervision, LiveVm
// ---------------------------------------------------------------------

/// Terminal acknowledgement for one deferred EXEC command. The writer owns
/// the socket and returns exactly one of these before the async Driver hook can
/// release the exit-event gate.
enum ExecReleaseOutcome {
    Written,
    Stopped,
    Cancelled,
    WriteFailed(String),
}

/// Writer acknowledgement plus the still-owned exit-event gate. The writer
/// returns the gate only after a successful write or after the socket has been
/// closed fail-closed. If the awaiting hook was cancelled, sending this value
/// fails and drops the gate on the writer task at that same safe boundary.
struct ExecReleaseCompletion {
    outcome: ExecReleaseOutcome,
    gate_sender: Option<oneshot::Sender<()>>,
}

/// The only command accepted by the per-session single writer. SHUTDOWN uses
/// the independent stop watch so it can pre-empt a backpressured command even
/// while this bounded queue is full.
struct ExecWriteCommand {
    line: String,
    cancel: watch::Receiver<bool>,
    acknowledged: oneshot::Sender<ExecReleaseCompletion>,
    gate_sender: Option<oneshot::Sender<()>>,
}

/// Cancellation ownership for an in-flight release future. Dropping the
/// future signals the production writer synchronously; the writer selects this
/// signal against its socket write, closes the session, terminates the VMM
/// fail-closed, and only then drops the command-owned exit gate.
struct ExecCancellationGuard {
    cancel: watch::Sender<bool>,
    armed: bool,
}

impl ExecCancellationGuard {
    const fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ExecCancellationGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.cancel.send(true);
        }
    }
}

/// Production-owned single-writer boundary for the accepted guest-initiated
/// beacon session. No mutex protects the socket: the task owns the
/// `OwnedWriteHalf` exclusively, and bounded channels carry commands and
/// acknowledgements. The `JoinHandle` is retained so stop/drop can abort a
/// backpressured write without leaking the task.
struct BeaconWriter {
    commands: mpsc::Sender<ExecWriteCommand>,
    stop: watch::Sender<bool>,
    force_close: watch::Sender<bool>,
    vmm_exited: watch::Sender<bool>,
    closed: watch::Receiver<bool>,
    emergency_gates: Arc<Mutex<Vec<oneshot::Sender<()>>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl BeaconWriter {
    fn spawn(
        io: Arc<dyn BeaconIo>,
        socket: BeaconSocket,
        vmm: Arc<dyn Vmm>,
        control: VmControl,
        alloc: AllocationId,
        guest_listener_board: Arc<crate::GuestListenerBoard>,
    ) -> (Arc<Self>, mpsc::Receiver<io::Result<Option<String>>>) {
        let (commands, command_rx) = mpsc::channel(1);
        let (stop, stop_rx) = watch::channel(false);
        let (force_close, force_close_rx) = watch::channel(false);
        let (vmm_exited, vmm_exited_rx) = watch::channel(false);
        let (closed_tx, closed) = watch::channel(false);
        let (lines_tx, lines_rx) = mpsc::channel(1);
        let emergency_gates = Arc::new(Mutex::new(Vec::new()));
        let state = BeaconWriterTaskState {
            io,
            socket: Some(socket),
            active: None,
            commands: command_rx,
            lines: lines_tx,
            vmm,
            control,
            alloc,
            guest_listener_board,
            exit_seen: false,
            closed: closed_tx,
            emergency_gates: Arc::clone(&emergency_gates),
        };
        let task = tokio::spawn(run_beacon_writer(state, stop_rx, force_close_rx, vmm_exited_rx));
        (
            Arc::new(Self {
                commands,
                stop,
                force_close,
                vmm_exited,
                closed,
                emergency_gates,
                task: Mutex::new(Some(task)),
            }),
            lines_rx,
        )
    }

    async fn release_exec(
        &self,
        message: &BeaconMessage,
        gate_sender: Option<oneshot::Sender<()>>,
    ) -> ExecReleaseCompletion {
        let (cancel, cancel_rx) = watch::channel(false);
        let mut cancellation = ExecCancellationGuard { cancel, armed: true };
        let (acknowledged, acknowledgement) = oneshot::channel();
        let command = ExecWriteCommand {
            line: message.to_string(),
            cancel: cancel_rx,
            acknowledged,
            gate_sender,
        };

        // `pending_exec.take()` admits at most one command per allocation, so
        // the capacity-one queue is empty here by construction. `try_send`
        // transfers the gate without an await/cancellation point: once this
        // hook has taken the gate from `LiveVm`, either the writer owns it or
        // the writer has already closed.
        match self.commands.try_send(command) {
            Ok(()) => {
                let completion = match acknowledgement.await {
                    Ok(completion) => completion,
                    Err(_) if *self.stop.borrow() => ExecReleaseCompletion {
                        outcome: ExecReleaseOutcome::Stopped,
                        gate_sender: None,
                    },
                    Err(_) => ExecReleaseCompletion {
                        outcome: ExecReleaseOutcome::WriteFailed("beacon writer closed".to_owned()),
                        gate_sender: None,
                    },
                };
                cancellation.disarm();
                completion
            }
            Err(mpsc::error::TrySendError::Closed(command)) => {
                cancellation.disarm();
                ExecReleaseCompletion {
                    outcome: ExecReleaseOutcome::WriteFailed(
                        "beacon writer command channel closed".to_owned(),
                    ),
                    gate_sender: command.gate_sender,
                }
            }
            Err(mpsc::error::TrySendError::Full(command)) => {
                // Defensive invariant fallback. A second in-flight command is
                // impossible through `pending_exec.take()`, but if future code
                // violates that invariant, transfer its gate into storage the
                // writer drops only after socket close, then stop the writer.
                if let Some(gate_sender) = command.gate_sender {
                    self.emergency_gates.lock().push(gate_sender);
                }
                let _ = self.stop.send(true);
                let mut closed = self.closed.clone();
                wait_for_signal(&mut closed).await;
                cancellation.disarm();
                ExecReleaseCompletion {
                    outcome: ExecReleaseOutcome::WriteFailed(
                        "beacon writer command queue unexpectedly full".to_owned(),
                    ),
                    gate_sender: None,
                }
            }
        }
    }

    /// Signal stop without waiting for the command queue, then transfer task
    /// ownership to the stop path. The stop path's two-second deadline bounds
    /// only the SHUTDOWN write (and any interrupted EXEC); after SHUTDOWN the
    /// writer keeps reading until EXIT, stream end, or VMM exit.
    fn request_stop(&self) -> Option<JoinHandle<()>> {
        let _ = self.stop.send(true);
        self.task.lock().take()
    }

    /// Cancel an in-flight graceful `SHUTDOWN` write when the driver's
    /// existing shutdown bound expires, so the writer can finish the
    /// required socket close instead of being aborted mid-cleanup.
    fn force_close_after_deadline(&self) {
        let _ = self.force_close.send(true);
    }

    /// The VMM has exited, so no further guest line can be produced. A
    /// stopping writer drains what the guest already buffered, then closes.
    fn vmm_has_exited(&self) {
        let _ = self.vmm_exited.send(true);
    }
}

/// All socket and gate-bearing writer state is dropped through this one owner.
/// Normal termination awaits `BeaconIo::close` before publishing completion.
struct BeaconWriterTaskState {
    io: Arc<dyn BeaconIo>,
    socket: Option<BeaconSocket>,
    active: Option<ExecWriteCommand>,
    commands: mpsc::Receiver<ExecWriteCommand>,
    lines: mpsc::Sender<io::Result<Option<String>>>,
    vmm: Arc<dyn Vmm>,
    control: VmControl,
    alloc: AllocationId,
    guest_listener_board: Arc<crate::GuestListenerBoard>,
    exit_seen: bool,
    closed: watch::Sender<bool>,
    emergency_gates: Arc<Mutex<Vec<oneshot::Sender<()>>>>,
}

impl BeaconWriterTaskState {
    async fn close_socket(&mut self) {
        if let Some(socket) = self.socket.take() {
            self.io.close(socket).await;
        }
    }

    /// Consumes one guest line. `EXIT` is forwarded to the exit watcher. On a
    /// natural exit the watcher records the status; on a stop the stop path
    /// already owns the entry, so the status is consumed but not recorded --
    /// reading it is what lets the guest's EXIT write succeed. Returns
    /// `true` when the session is over: end of stream, a read error, or the
    /// drain receiver gone.
    async fn handle_guest_line(&mut self, line: io::Result<Option<String>>) -> bool {
        match line {
            Ok(Some(_)) if self.exit_seen => false,
            Ok(Some(line)) => match line.parse::<BeaconMessage>() {
                Ok(BeaconMessage::Listen { protocol, port }) => {
                    self.guest_listener_board.record(&self.alloc, protocol, port);
                    false
                }
                Ok(BeaconMessage::Exit { .. }) => {
                    self.exit_seen = true;
                    self.lines.send(Ok(Some(line))).await.is_err()
                }
                Ok(_) => {
                    warn!(
                        name: "vm.beacon.line.dropped",
                        alloc = %self.alloc,
                        raw = %line,
                        "dropping unexpected guest beacon line"
                    );
                    false
                }
                Err(error) => {
                    warn!(
                        name: "vm.beacon.line.dropped",
                        alloc = %self.alloc,
                        raw = %line,
                        error = %error,
                        "dropping malformed guest beacon line"
                    );
                    false
                }
            },
            Ok(None) => {
                let _ = self.lines.send(Ok(None)).await;
                true
            }
            Err(error) => {
                let _ = self.lines.send(Err(error)).await;
                true
            }
        }
    }

    fn acknowledge_active(&mut self, outcome: ExecReleaseOutcome) {
        let Some(command) = self.active.take() else {
            return;
        };
        let completion = ExecReleaseCompletion { outcome, gate_sender: command.gate_sender };
        // A cancelled caller has dropped the receiver. `send` then returns the
        // whole completion value, whose gate drops here on the writer task.
        let _ = command.acknowledged.send(completion);
    }
}

impl Drop for BeaconWriterTaskState {
    fn drop(&mut self) {
        drop(self.active.take());
        self.commands.close();
        while let Ok(command) = self.commands.try_recv() {
            drop(command);
        }
        let emergency_gates = std::mem::take(&mut *self.emergency_gates.lock());
        drop(emergency_gates);
        let _ = self.closed.send(true);
    }
}

impl Drop for BeaconWriter {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.get_mut().take() {
            drop(task);
        }
    }
}

/// Next guest line from the accepted beacon socket. Borrows only the io and
/// socket so a `select!` can poll the writer's other fields beside it.
async fn read_guest_line(
    io: &dyn BeaconIo,
    socket: Option<&BeaconSocket>,
) -> io::Result<Option<String>> {
    let socket =
        socket.unwrap_or_else(|| unreachable!("a live beacon writer owns its accepted socket"));
    io.read_line(socket).await
}

async fn wait_for_signal(signal: &mut watch::Receiver<bool>) {
    if *signal.borrow() {
        return;
    }
    while signal.changed().await.is_ok() {
        if *signal.borrow() {
            return;
        }
    }
}

async fn run_beacon_writer(
    mut state: BeaconWriterTaskState,
    mut stop: watch::Receiver<bool>,
    mut force_close: watch::Receiver<bool>,
    mut vmm_exited: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            // Consume an already-ready guest line before observing the
            // out-of-band stop request.  Natural VMM exit and the guest's
            // EXIT write can become ready in the same scheduler turn; the
            // report must reach the drain receiver before stop closes the
            // accepted beacon socket.
            line = read_guest_line(state.io.as_ref(), state.socket.as_ref()) => {
                if state.handle_guest_line(line).await {
                    state.close_socket().await;
                    return;
                }
            }
            () = wait_for_signal(&mut stop) => {
                stop_beacon_writer(&mut state, &mut force_close, &mut vmm_exited).await;
                return;
            }
            command = state.commands.recv() => {
                let Some(command) = command else {
                    state.close_socket().await;
                    return;
                };
                state.active = Some(command);
                let (outcome, keep_session) = {
                    let (Some(active), Some(socket)) =
                        (state.active.as_mut(), state.socket.as_ref())
                    else {
                        return;
                    };
                    let write = state.io.write_line(socket, &active.line);
                    tokio::pin!(write);
                    tokio::select! {
                        biased;
                        () = wait_for_signal(&mut stop) => (ExecReleaseOutcome::Stopped, false),
                        () = wait_for_signal(&mut active.cancel) => {
                            (ExecReleaseOutcome::Cancelled, false)
                        }
                        result = &mut write => match result {
                            Ok(()) => (ExecReleaseOutcome::Written, true),
                            Err(error) => (ExecReleaseOutcome::WriteFailed(error.to_string()), false),
                        },
                    }
                };
                if !keep_session {
                    // A cancelled write may have put a partial record on the
                    // wire. Close it before releasing the Running gate.
                    state.close_socket().await;
                    if matches!(outcome, ExecReleaseOutcome::Cancelled) {
                        let _ = state.vmm.terminate(&state.control, Duration::ZERO).await;
                    }
                }
                state.acknowledge_active(outcome);
                if !keep_session {
                    return;
                }
            }
        }
    }
}

/// Graceful stop of the beacon session: write `SHUTDOWN`, then keep reading
/// until the guest's `EXIT` arrives or the stream ends (the guest powers off,
/// or the VMM exits and the kernel resets the connection), and only then
/// close. Closing right after the write would make the guest's `EXIT` write
/// fail (ADR-0103: the supervisor sends `EXIT` after reaping the group). The
/// driver's shutdown deadline bounds the `SHUTDOWN` write only; the wait for
/// `EXIT` is bounded by the VMM's own termination grace, after which the
/// writer drains what the guest had already buffered and closes.
async fn stop_beacon_writer(
    state: &mut BeaconWriterTaskState,
    force_close: &mut watch::Receiver<bool>,
    vmm_exited: &mut watch::Receiver<bool>,
) {
    let shutdown_written = match state.socket.as_ref() {
        Some(socket) => {
            tokio::select! {
                biased;
                () = wait_for_signal(force_close) => false,
                written = state.io.write_line(socket, "SHUTDOWN") => written.is_ok(),
            }
        }
        None => false,
    };
    while shutdown_written && !state.exit_seen {
        let line = tokio::select! {
            biased;
            line = read_guest_line(state.io.as_ref(), state.socket.as_ref()) => Some(line),
            () = wait_for_signal(vmm_exited) => None,
        };
        let Some(line) = line else {
            drain_buffered_guest_lines(state).await;
            break;
        };
        if state.handle_guest_line(line).await {
            break;
        }
    }
    state.close_socket().await;
}

/// After the VMM's exit, consume a line the guest had already buffered (the
/// same bounded cooperative-yield shape as `drain_guest_report`, never a
/// `Clock::sleep`).
async fn drain_buffered_guest_lines(state: &mut BeaconWriterTaskState) {
    for _ in 0..GUEST_REPORT_DRAIN_MAX_YIELDS {
        if state.exit_seen {
            return;
        }
        tokio::select! {
            biased;
            line = read_guest_line(state.io.as_ref(), state.socket.as_ref()) => {
                if state.handle_guest_line(line).await {
                    return;
                }
            }
            () = tokio::task::yield_now() => {}
        }
    }
}

/// The claim's `Held` payload once `Vmm::create` has returned
/// (ADR-0082 §D4). `beacon` is `None` until the guest dials — the
/// type-level statement of the pre-beacon window
/// (`.claude/rules/development.md` § "Sum types over sentinels").
struct LiveVm {
    control: VmControl,
    /// Production-owned single writer for the accepted guest-initiated beacon
    /// session. Stop is an out-of-band cancellation signal, so it never waits
    /// for a socket mutex or a full command queue before its deadline begins.
    beacon: Option<Arc<BeaconWriter>>,
    /// Existing `BeaconMessage::Exec`, retained until the action shim calls
    /// `release_for_exit_emission` after intercept-install success. Private
    /// driver state only; the beacon Published Language is unchanged.
    pending_exec: Option<Box<BeaconMessage>>,
    scope: CgroupPath,
    run_dir: VmRunDir,
    rootfs: RootfsPlan,
    /// "Running-confirmed" gate sender — the [`Driver::start`]
    /// post-condition every `ExitEvent`-emitting driver must honour
    /// (`overdrive_core::traits::driver`), retaining the same
    /// `LiveAllocation::gate_sender`. The action shim takes it via
    /// [`Driver::release_for_exit_emission`] after
    /// `obs.write(AllocStatus::Running)` commits Ok (or after the May-2
    /// degraded-escalation `LifecycleEvent` path); the matching
    /// `oneshot::Receiver` is handed to [`run_exit_watcher`] and awaited
    /// BEFORE its first `ExitEvent` send. That is the happens-before
    /// edge preventing the exit observer's `find_prior_row → NoPriorRow`
    /// silent-drop when a guest exits sub-millisecond after receiving
    /// its command, before the Running row commits.
    ///
    /// `Some` from the beacon-win arm of `start` until
    /// [`Driver::release_for_exit_emission`] `take()`s and synchronously
    /// transfers it into the bounded writer command; `None` thereafter
    /// (idempotent fire). Caller cancellation cannot drop it locally: the
    /// writer retains it through successful write or fail-closed completion.
    /// Dropped when `stop` /
    /// `release_supervision` replaces or removes this entry — the
    /// watcher's `gate_receiver.await` then resolves `Err(RecvError)`
    /// and emit proceeds (orphan path), per the `Driver::start` rustdoc
    /// § "Sender drop (orphan path)".
    gate_sender: Option<oneshot::Sender<()>>,
    /// The end level [`Driver::await_end_observed`] reads: raised by the exit
    /// watcher once the guest report drained, independent of the exit-event
    /// gate above. The watcher holds a clone of this sender; when both are
    /// dropped a parked reader resolves (the allocation is no longer held).
    end: watch::Sender<Option<ObservedExit>>,
}

/// The authorship claim on one allocation's ending, in one of three
/// phases (brief §105a.3). EVERY variant is supervised —
/// [`VmDriver::live_allocations`] reports all three; reporting only
/// `Live` is exactly the defect DD-1(b.i) refuses.
///
/// `Held` (the transition table's term) means `Starting | Live` — the
/// two variants `VmDriver` itself holds; `EndingInFlight` is the
/// hand-off to an ending-authoring or reclamation path.
enum VmSupervision {
    /// Claimed; the boot race is in progress (step 0, before the run
    /// directory exists). Carries the end-level sender that moves into
    /// [`LiveVm`] on success; a failed start drops it, which resolves a
    /// parked [`Driver::await_end_observed`] reader.
    Starting(watch::Sender<Option<ObservedExit>>),
    /// Running: the claim plus the per-allocation live state.
    Live(LiveVm),
    /// The ending is being authored; the live state has been released.
    /// Reachable via [`ClaimGuard::try_begin_ending`] (transition 3 —
    /// the exit watcher's natural-exit path) OR synchronously from
    /// [`VmDriver::stop`] on the operator-initiated stop path (brief
    /// §105a.3 transition 3b) — two independent producers of this SAME
    /// terminal-pending state, both satisfying the `Driver::stop`
    /// post-condition (driver.rs) that a subsequent `status()` reports
    /// `Err(NotFound)`.
    EndingInFlight,
}

type LiveMap = Mutex<BTreeMap<AllocationId, VmSupervision>>;

/// RAII guard implementing claim transitions 3 and 4 (brief §105a.3).
/// Constructed once per exit-watcher invocation. On successful hand-off
/// ([`Self::try_begin_ending`] returning `Some(LiveVm)`), the guard's `Drop`
/// is a no-op — transition 3 already moved the unique `LiveVm` to the
/// watcher and replaced the entry with `EndingInFlight`. If the watcher task
/// ends WITHOUT a successful hand-off (the entry was not its accepted
/// session's `Live` entry when checked), `Drop` removes the entry — but ONLY
/// if that same session's `Live` entry is still present at drop time
/// (transition 4: "only from originating `Live`"), which also makes an
/// unwind or an abort safe: the guard's Drop still runs and still obeys the
/// same guard.
struct ClaimGuard {
    alloc: AllocationId,
    live: Arc<LiveMap>,
    beacon: Weak<BeaconWriter>,
    emitted: bool,
}

impl ClaimGuard {
    const fn new(alloc: AllocationId, live: Arc<LiveMap>, beacon: Weak<BeaconWriter>) -> Self {
        Self { alloc, live, beacon, emitted: false }
    }

    fn is_originating_live(&self, live: &BTreeMap<AllocationId, VmSupervision>) -> bool {
        matches!(
            live.get(&self.alloc),
            Some(VmSupervision::Live(live_vm))
                if live_vm
                    .beacon
                    .as_ref()
                    .is_some_and(|beacon| Weak::ptr_eq(&Arc::downgrade(beacon), &self.beacon))
        )
    }

    /// Transition 3: an atomic originating-session `Live -> EndingInFlight`
    /// check-and-act
    /// (`.claude/rules/development.md` § "Check-and-act must be
    /// atomic") whose return value IS the unique cleanup capability and
    /// the verdict gating `ExitEvent` emission. `@mandatory:mutation_target`
    /// — a mutation that ignores this verdict re-opens the "ending authored
    /// twice" hazard the atomicity exists to close.
    fn try_begin_ending(&mut self) -> Option<LiveVm> {
        let mut live = self.live.lock();
        let live_vm = if self.is_originating_live(&live) {
            match live.remove(&self.alloc) {
                Some(VmSupervision::Live(live_vm)) => Some(live_vm),
                Some(other) => {
                    live.insert(self.alloc.clone(), other);
                    None
                }
                None => None,
            }
        } else {
            None
        };
        if live_vm.is_some() {
            live.insert(self.alloc.clone(), VmSupervision::EndingInFlight);
            self.emitted = true;
        }
        drop(live);
        live_vm
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if self.emitted {
            return;
        }
        // Transition 4: originating Live -> ∅, ONLY from that same Live
        // session. If some other path already moved the entry away from
        // that session (or it is already absent), this is correctly a no-op.
        let mut live = self.live.lock();
        if self.is_originating_live(&live) {
            live.remove(&self.alloc);
        }
    }
}

// ---------------------------------------------------------------------
// Beacon observation (QPROJ-4)
// ---------------------------------------------------------------------

/// The VM driver's beacon state, as [`VmDriver::beacon_observation`] reports
/// it (QPROJ-4). `BeaconConnKey` is `overdrive_core::vm::beacon::BeaconConnKey`
/// (DG-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeaconObservation {
    /// CIDs with a live launch (started, not stopped) and its token.
    pub live: BTreeMap<GuestCid, LaunchToken>,
    /// Holder of each CID's beacon claim (READY released).
    pub claims: BTreeMap<GuestCid, BeaconConnKey>,
    /// Accepted beacon connections whose first line is not yet read.
    pub unread: BTreeSet<BeaconConnKey>,
}

fn clear_beacon_launch(state: &mut BeaconState, alloc: &AllocationId) {
    if let Some((cid, _)) = state.live.remove(alloc) {
        state.claims.remove(&cid);
    }
}

// ---------------------------------------------------------------------
// VmDriver
// ---------------------------------------------------------------------

/// `Driver` implementation over `Arc<dyn Vmm>` (ADR-0082 §§D1, D3-D4).
#[derive(Clone)]
pub struct VmDriver {
    vmm: Arc<dyn Vmm>,
    clock: Arc<dyn Clock>,
    cgroup_manager: CgroupManager,
    cgroup_accounting: Arc<dyn CgroupAccounting>,
    probe_runner: Arc<ProbeRunner>,
    guest_network_exec: Arc<GuestNetworkExecGate>,
    layout: VmHostLayout,
    /// The node's bound beacon listener (D17, DG-4): every launch's READY
    /// session arrives through it.
    beacon: Arc<BeaconIntake>,
    beacon_state: Arc<Mutex<BeaconState>>,
    /// The host-side board of reported guest listeners (PR-1): the beacon
    /// reader is its writer, and the probe runner reads it through its port.
    guest_listener_board: Arc<crate::GuestListenerBoard>,
    /// The node's probed volume pool; `None` when no pool is composed (GH #348).
    volumes: Option<Arc<dyn overdrive_core::traits::volume_backing::VolumeBacking>>,
    /// The node's host-state port: the one remover of a VM's cgroup scope
    /// (`kill_scope`) the driver's artifact cleanup calls (ADR-0351).
    host_state: Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>,
    live: Arc<LiveMap>,
    exit_tx: mpsc::Sender<ExitEvent>,
    exit_rx: Arc<Mutex<Option<mpsc::Receiver<ExitEvent>>>>,
    guest_console_reader: Arc<dyn GuestConsoleTailReader>,
    /// The node's `[node] nested_virtualization` declaration (ADR-0365); read only by the
    /// launch gate (ADR-0371).
    nested_virtualization: bool,
}

impl VmDriver {
    /// Every port is a mandatory constructor parameter — no
    /// `with_vmm`-style builder override
    /// (`.claude/rules/development.md` § "Port-trait dependencies").
    /// The trusted `probe_runner` is the mandatory fifth constructor argument
    /// (ADR-0090). D13-S1 pins `guest_listener_board` as the mandatory ninth
    /// and last argument, after the bound beacon intake; a driver without
    /// either is unrepresentable.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "D13-S1 pins the constructor's parameters; every port is mandatory"
    )]
    pub fn new(
        vmm: Arc<dyn Vmm>,
        clock: Arc<dyn Clock>,
        fs: Arc<dyn CgroupFs>,
        cgroup_accounting: Arc<dyn CgroupAccounting>,
        probe_runner: Arc<ProbeRunner>,
        guest_network_exec: Arc<GuestNetworkExecGate>,
        layout: VmHostLayout,
        beacon: BeaconIntake,
        guest_listener_board: Arc<crate::GuestListenerBoard>,
        volumes: Option<Arc<dyn overdrive_core::traits::volume_backing::VolumeBacking>>,
        host_state: Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>,
        nested_virtualization: bool,
    ) -> Self {
        let (exit_tx, exit_rx) = mpsc::channel(EXIT_CHANNEL_CAPACITY);
        let cgroup_manager = CgroupManager::new(layout.cgroup_root.clone(), fs);
        let beacon_state = beacon.state();
        Self {
            vmm,
            clock,
            cgroup_manager,
            cgroup_accounting,
            probe_runner,
            guest_network_exec,
            layout,
            beacon: Arc::new(beacon),
            beacon_state,
            guest_listener_board,
            volumes,
            host_state,
            live: Arc::new(Mutex::new(BTreeMap::new())),
            exit_tx,
            exit_rx: Arc::new(Mutex::new(Some(exit_rx))),
            guest_console_reader: Arc::new(FsGuestConsoleTailReader),
            nested_virtualization,
        }
    }

    /// QPROJ-4: an owned copy of the driver's live-launch table and
    /// beacon-claim state.
    ///
    /// - **Preconditions:** none. Infallible; callable at any time on a
    ///   constructed driver, including before any `start`.
    /// - **Postconditions:** taken without holding a lock on return; no beacon
    ///   connection is accepted, read, claimed or closed by the call, and no
    ///   state changes.
    /// - **Consistency point:** between two per-CID beacon steps
    ///   (ATTR-LIVE-CLAIM): a connection's live-launch recheck and its claim
    ///   are one step, so a claim is never reported as taken on a connection
    ///   whose recheck is still pending.
    /// - **Edge cases:** a driver that has started nothing returns three empty
    ///   collections. A CID stopped by `VmDriver::stop` or whose VMM exited is
    ///   absent from `live`. A connection whose READY line was read and whose
    ///   claim was refused is in neither `unread` nor `claims`.
    /// - **Observable invariants:** each `BeaconConnKey` appears at most once
    ///   across `claims` values and `unread`; a repeated call with no
    ///   intervening beacon step returns an equal value.
    pub fn beacon_observation(&self) -> BeaconObservation {
        let state = self.beacon_state.lock();
        BeaconObservation {
            live: state.live.values().map(|(cid, launch)| (*cid, *launch)).collect(),
            claims: state.claims.iter().map(|(cid, (_, key))| (*cid, *key)).collect(),
            unread: state.unread.clone(),
        }
    }

    #[cfg(test)]
    fn with_guest_console_reader(mut self, reader: Arc<dyn GuestConsoleTailReader>) -> Self {
        self.guest_console_reader = reader;
        self
    }

    async fn guest_console_tail(&self, run_dir: &VmRunDir) -> Option<String> {
        match self.guest_console_reader.read_tail(&run_dir.console_log()).await {
            Ok(tail) => tail,
            Err(error) => {
                tracing::debug!(%error, "guest console diagnostics unavailable; retaining fallback");
                None
            }
        }
    }

    async fn attempt_start_cleanup(
        &self,
        run_dir: &VmRunDir,
        scope: Option<&CgroupPath>,
        control: Option<&VmControl>,
        rootfs: Option<&RootfsPlan>,
    ) -> Vec<StartCleanupFailure> {
        let mut failures = Vec::new();
        let mut reap = VmmReap::Reaped;
        if let Some(control) = control {
            let outcome = self.vmm.terminate(control, Duration::ZERO).await;
            reap = VmmReap::after(&outcome);
            if let Err(err) = outcome {
                failures.push(StartCleanupFailure::new(StartCleanupStage::VmmTerminate, err));
            }
        }
        if let Some(rootfs) = rootfs {
            remove_clone_then_index_link_for_start(rootfs, &mut failures).await;
        }
        // A VMM killed but not reaped still populates its scope: no kill, the scope is left to
        // `VmReclamation` (ADR-0348).
        if let Some(scope) = scope.filter(|_| reap == VmmReap::Reaped) {
            // `ResourceBusy` is the cleanup's best effort: the scope is left
            // to `VmReclamation` (ADR-0349, ADR-0351).
            if let Err(err) = self.host_state.kill_scope(scope).await
                && err.kind() != io::ErrorKind::ResourceBusy
            {
                failures.push(StartCleanupFailure::new(StartCleanupStage::ScopeKill, err));
            }
        }
        match tokio::fs::remove_dir_all(run_dir.path()).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => failures.push(StartCleanupFailure::new(
                StartCleanupStage::RunDirectoryRemove,
                StartCleanupPathError::RemoveDirectory {
                    path: run_dir.path().to_path_buf(),
                    source: err,
                },
            )),
        }
        failures
    }

    /// Cleanup shared by every non-`Ok` arm of `start`'s boot sequence:
    /// SIGKILL the VMM (if one was ever spawned), remove the rootfs clone
    /// then its index link, `cgroup.kill` + remove the workload scope,
    /// remove the run directory. Every stage is
    /// attempted and every non-benign failure is retained in the authoritative
    /// unclassified start rejection. The complete cleanup attempt finishes
    /// before `start` returns; the supervision claim remains the action shim's
    /// authorship fence until the resulting Failed-row write resolves.
    ///
    /// `control` and `rootfs` are separate `Option`s, not one bundled
    /// tuple: the index link is created BEFORE `Vmm::create` (ADR-0083
    /// §D3f), so the `Vmm::create`-failure arm has a `RootfsPlan` (whose
    /// link must be removed) but no `VmControl`.
    async fn cleanup_after_start_failure(
        &self,
        _alloc: &AllocationId,
        run_dir: &VmRunDir,
        scope: Option<&CgroupPath>,
        control: Option<&VmControl>,
        rootfs: Option<&RootfsPlan>,
        primary: DriverError,
    ) -> DriverError {
        let failures = self.attempt_start_cleanup(run_dir, scope, control, rootfs).await;
        if failures.is_empty() {
            return primary;
        }

        let mut detail = format!("primary rejection: {primary}");
        for failure in failures {
            detail.push_str("; ");
            detail.push_str(failure.stage.label());
            detail.push_str(": ");
            detail.push_str(&failure.detail);
        }
        start_rejected_unclassified(detail)
    }

    /// Ensure the workload's volume and wait for its claim to clear
    /// (ADR-0317, ADR-0318). `None` states no volume: the pool is never
    /// touched. `ensure` is awaited to its return (the adapter owns its
    /// deadline); `claim_state` is polled on the driver's `Clock` until
    /// `Free` or [`VOLUME_CLAIM_BOUND`]; any `Err` from it ends the launch.
    async fn attach_volume(
        &self,
        declared: Option<&VolumePayload>,
        supersession: &dyn LaunchSupersession,
    ) -> Result<Option<VolumeAttachment>, DriverError> {
        let Some(declared) = declared else {
            return Ok(None);
        };
        let Some(pool) = self.volumes.as_ref() else {
            return Err(volume_unavailable(VolumeUnavailableCause::PoolAbsent, None));
        };
        let device = pool.ensure(&declared.workload, declared.size).await;
        // Observation point 2: `ensure` ran to its end; the signal wins over
        // either of its outcomes, and an ensured volume stays.
        if supersession.is_superseded() {
            return Err(DriverError::StartSuperseded);
        }
        let device =
            device.map_err(|error| volume_unavailable(ensure_cause(&error), Some(&error)))?;
        let deadline = self.clock.now() + VOLUME_CLAIM_BOUND;
        loop {
            // Observation point 3: the signal is read before each claim poll;
            // a poll in flight is never interrupted, and point 4 covers the
            // wait's end.
            if supersession.is_superseded() {
                return Err(DriverError::StartSuperseded);
            }
            let claim = pool.claim_state(&declared.workload).await;
            match claim {
                Ok(ClaimState::Free) => return Ok(Some(VolumeAttachment { device })),
                Ok(ClaimState::Held) => {}
                Err(error) => {
                    let cause = VolumeUnavailableCause::PoolCommandFailed {
                        operation: VolumeOperation::Claim,
                    };
                    return Err(volume_unavailable(cause, Some(&error)));
                }
            }
            if self.clock.now() >= deadline {
                return Err(volume_unavailable(VolumeUnavailableCause::Held, None));
            }
            tokio::select! {
                biased;
                () = supersession.superseded() => return Err(DriverError::StartSuperseded),
                () = self.clock.sleep(VOLUME_CLAIM_POLL_INTERVAL) => {}
            }
        }
    }

    /// Steps 0 through `Vmm::create` of `start`'s boot sequence
    /// (ADR-0082 §D3) — claim the supervision slot, create the run
    /// directory, provision the cgroup scope and
    /// resource limits, stage the rootfs plan, build the [`VmConfig`],
    /// and spawn the confined hypervisor process. Split out of `start`
    /// itself purely to stay under the file's line-count budget; every
    /// cleanup call and its trigger point are unchanged from the
    /// pre-split body.
    #[expect(
        clippy::too_many_lines,
        reason = "linear VM boot sequence (steps 0..Vmm::create, ADR-0082 §D3); rustfmt 1.95.0 wrapping the cleanup_after_start_failure calls tips it past 100"
    )]
    async fn provision_vmm(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<ProvisionedVmm, DriverError> {
        // ADR-0083 §D3a: the kernel and rootfs are THIS allocation's own,
        // read from the `[vm]` block the operator wrote. There is no
        // node-level artifact anywhere to fall back to, which is exactly
        // why the platform can no longer silently ignore what the spec
        // named. `VmPayload`'s fields are already `pub`, so the refutable
        // binding reaches them and states the routing precondition in the
        // same breath — no accessor is added to `DriverPayload`.
        //
        let DriverPayload::Vm(payload) = &spec.driver;
        // A VM start with no transport is a composition defect, never a
        // placement path (§ *Core vocabulary*): a non-terminal start failure.
        let Some(transport) = spec.transport.as_ref() else {
            return Err(DriverError::GuestTransportMissing { alloc: spec.alloc.clone() });
        };
        let cmdline = compose_vm_transport(self.layout.arch, transport, self.beacon.bound_port())?;

        // Gate G-2 (ADR-0371): an opted-in launch on a node whose configuration does not declare
        // nested virtualization is refused before any claim, run directory or process.
        if payload.nested_virtualization && !self.nested_virtualization {
            return Err(start_rejected(
                VmStartFailure::NestedNotOffered,
                "VM requested nested virtualization, but this node's configuration does not \
                 declare it ([node] nested_virtualization)",
            ));
        }

        // Observation point 1: a launch superseded before it began creates
        // nothing, and never touches the volume pool.
        if supersession.is_superseded() {
            return Err(DriverError::StartSuperseded);
        }

        // Step 0 (brief §105a.3, transition 1): take the supervision
        // claim BEFORE the run directory exists. The ordinal is
        // load-bearing — see ADR-0082 §D4 / brief §103's "the claim is
        // step 0" — not tidy sequencing.
        {
            let mut live = self.live.lock();
            match live.entry(spec.alloc.clone()) {
                Entry::Occupied(_) => {
                    return Err(start_rejected(
                        VmStartFailure::AllocationAlreadyOwned { alloc: spec.alloc.clone() },
                        format!(
                            "allocation {} already has an active VM start or supervisor",
                            spec.alloc
                        ),
                    ));
                }
                Entry::Vacant(entry) => {
                    entry.insert(VmSupervision::Starting(watch::channel(None).0));
                }
            }
        }

        // GH #348 (ADR-0317, ADR-0318): the volume steps run after the
        // supervision claim and before the first host artifact, so a launch
        // that fails here has created nothing the shim must clean up beyond
        // the claim it releases.
        let volume = self.attach_volume(payload.volume.as_ref(), supersession).await?;

        // Observation point 4: the claim wait ended (or there was none) and
        // no host artifact exists yet.
        if supersession.is_superseded() {
            return Err(DriverError::StartSuperseded);
        }

        let run_dir = VmRunDir::for_alloc(&self.layout.run_dir_root, &spec.alloc);
        let scope = CgroupPath::for_alloc(&spec.alloc);
        if let Err(err) = tokio::fs::create_dir_all(run_dir.path()).await {
            let primary = start_rejected_unclassified(format!("create VM run directory: {err}"));
            return Err(self
                .cleanup_after_start_failure(
                    &spec.alloc,
                    &run_dir,
                    Some(&scope),
                    None,
                    None,
                    primary,
                )
                .await);
        }

        // Per-allocation artifact preflight (ADR-0082 §D2.4). Runs before
        // anything else is provisioned so a deleted/replaced kernel costs
        // no scope, no clone, and no hypervisor spawn.
        let kernel = match preflight_kernel(&payload.kernel, self.layout.arch).await {
            Ok(kernel) => kernel,
            Err(rejection) => {
                return Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        None,
                        None,
                        rejection,
                    )
                    .await);
            }
        };

        if let Err(err) = self.cgroup_manager.create_workload_scope(&scope).await {
            let primary = start_rejected_unclassified(format!("create workload scope: {err}"));
            return Err(self
                .cleanup_after_start_failure(
                    &spec.alloc,
                    &run_dir,
                    Some(&scope),
                    None,
                    None,
                    primary,
                )
                .await);
        }

        // Resource limits: memory.max MUST be the reserve-padded
        // ceiling, never the guest's declared RAM directly (ADR-0082
        // §D2.3 lie 3 — the whole reason `MemoryPlan` exists). CPU
        // share passes through from the spec unchanged. Warn-and-continue
        // on write failure, retaining the ADR-0026 D9 discipline
        // — a limit-write failure must not abort a boot that is
        // otherwise healthy.
        let memory = MemoryPlan::derive(spec.resources.memory.bytes());
        let cgroup_resources =
            Resources { cpu: spec.resources.cpu, memory: ByteSize::new(memory.cgroup_max_bytes()) };
        if let Err(err) = self.cgroup_manager.write_resource_limits(&scope, &cgroup_resources).await
        {
            warn!(
                alloc = %spec.alloc,
                scope = %scope,
                error = %err,
                "cgroup resource-limit write failed; continuing per ADR-0026 D9"
            );
        }

        // Per-allocation rootfs preflight. `NotFound` is the ONE arm that
        // names the absence class; a permission error / EIO / broken mount
        // is NOT relabelled as absence — it reaches the unknown fallback,
        // so the operator never gets "file missing" remediation for a
        // permissions problem (`.claude/rules/development.md` § Errors).
        let master_bytes = match tokio::fs::metadata(&payload.rootfs).await {
            Ok(meta) => meta.len(),
            Err(err) => {
                let configured = payload.rootfs.display().to_string();
                let detail = format!("stat rootfs master {configured}: {err}");
                let primary = if err.kind() == std::io::ErrorKind::NotFound {
                    start_rejected(VmStartFailure::RootfsNotFound { path: configured }, detail)
                } else {
                    start_rejected_unclassified(detail)
                };
                return Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        None,
                        None,
                        primary,
                    )
                    .await);
            }
        };
        let rootfs = RootfsPlan::for_alloc(
            payload.rootfs.clone(),
            master_bytes,
            &spec.alloc,
            &self.layout.clone_staging_dir,
            &self.layout.clone_index_dir,
        );
        let config = VmConfig {
            volume,
            alloc: spec.alloc.clone(),
            kernel,
            rootfs: rootfs.clone(),
            cmdline,
            memory,
            // vCPUs are DERIVED per-allocation from this allocation's own
            // `[resources] cpu` — `max(1, round_up(millicores/1000))`,
            // floor 1 (US-VM-5, ADR-0082 §D2). `[resources]` is the single
            // source of truth for VM size — there is no per-node vCPU
            // template (step 06-01).
            vcpus: vcpus_for(spec.resources.cpu),
            run_dir: run_dir.clone(),
            confinement: self.layout.confinement.clone(),
            cgroup_scope: scope.clone(),
            nested_virtualization: payload.nested_virtualization,
        };

        // ADR-0083 §D3f: record the clone's location in the platform-owned
        // durable index BEFORE the FICLONE runs (inside `Vmm::create`). The
        // link's lifetime CONTAINS the clone's, so at no instant does a
        // clone exist without a link — enumerating the index enumerates a
        // superset of live clones and the reclamation sweep cannot miss
        // one. The ORDERING is the correctness contract, not sequencing;
        // swapping it reopens the invisible-orphan leak S-VM-85
        // mutation-tests. `@mandatory:mutation_target`.
        if let Err(err) = create_index_link(&rootfs).await {
            let primary = start_rejected_unclassified(format!("create clone-index link: {err}"));
            return Err(self
                .cleanup_after_start_failure(
                    &spec.alloc,
                    &run_dir,
                    Some(&scope),
                    None,
                    Some(&rootfs),
                    primary,
                )
                .await);
        }

        // CID-NOCLAIM: the launch carries the leased CID; the VMM opens its
        // `/dev/vhost-vsock` device itself (§ *VMM backend contract*).
        tracing::info!(name: "vm.lifecycle.create_enter", alloc = %spec.alloc, "creating VMM");
        let (control, exit, diagnostics) = match self.vmm.create(&config, transport.cid()).await {
            Ok(process) => (process.control, process.exit, process.diagnostics),
            Err(err) => {
                // §D6: `Vmm::create`'s own Err contract guarantees no
                // process is left running and no clone is left on disk —
                // but the index link created just above IS ours to remove
                // (the §D3f "after link, before clone" residue), so pass
                // the `RootfsPlan` through to strip the dangling link.
                let primary = classify_vmm_error(&err, &rootfs);
                return Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        None,
                        Some(&rootfs),
                        primary,
                    )
                    .await);
            }
        };

        tracing::info!(
            name: "vm.lifecycle.created",
            alloc = %spec.alloc,
            pid = control.pid,
            "VMM created"
        );

        Ok(ProvisionedVmm {
            run_dir,
            scope,
            control,
            exit,
            diagnostics,
            rootfs,
            memory,
            volume_attached: config.volume.is_some(),
        })
    }

    /// Clone every handle [`run_exit_watcher`] needs off `self` and spawn
    /// it. Split out of `start`'s beacon-win arm purely to stay under the
    /// file's line-count budget; it clones the existing `CgroupManager` so
    /// the watcher can own the same driver-artifact cleanup capability.
    #[allow(clippy::too_many_arguments)]
    fn spawn_exit_watcher_task(
        &self,
        alloc: AllocationId,
        exit: VmExitWatch,
        exit_lines: mpsc::Receiver<io::Result<Option<String>>>,
        scope: CgroupPath,
        limit_bytes: u64,
        gate_receiver: oneshot::Receiver<()>,
        beacon: Weak<BeaconWriter>,
        end_level: watch::Sender<Option<ObservedExit>>,
    ) {
        let watcher_live = Arc::clone(&self.live);
        let watcher_tx = self.exit_tx.clone();
        let watcher_host_state = Arc::clone(&self.host_state);
        let watcher_cgroup_accounting = Arc::clone(&self.cgroup_accounting);
        let watcher_cgroup_root = self.layout.cgroup_root.clone();
        let watcher_beacon_state = Arc::clone(&self.beacon_state);
        let watcher_clock = Arc::clone(&self.clock);
        tokio::spawn(async move {
            run_exit_watcher(
                alloc,
                exit,
                exit_lines,
                watcher_live,
                watcher_tx,
                watcher_host_state,
                watcher_cgroup_accounting,
                watcher_cgroup_root,
                scope,
                limit_bytes,
                gate_receiver,
                beacon,
                watcher_beacon_state,
                end_level,
                watcher_clock,
            )
            .await;
        });
    }
}

/// Whether the VMM process the cleanup follows has been reaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VmmReap {
    /// The process is gone: its scope is empty and the cleanup removes it.
    Reaped,
    /// SIGKILL was delivered and the process is still not reaped: it populates its scope until it
    /// is reaped, so the cleanup leaves the scope to `VmReclamation` (ADR-0348).
    NotReaped,
}

impl VmmReap {
    /// The reap state a terminate outcome leaves. Exhaustive: a new [`VmTermination`] variant
    /// must be classified here. A terminate `Err` maps to `Reaped`: `kill_scope` is the
    /// cgroup-level backstop and tolerates a busy scope, so the cleanup still attempts it.
    const fn after(outcome: &VmmResult<VmTermination>) -> Self {
        match outcome {
            Ok(VmTermination::KilledNotReaped) => Self::NotReaped,
            Ok(VmTermination::ExitedWithinGrace(_) | VmTermination::Killed) | Err(_) => {
                Self::Reaped
            }
        }
    }
}

/// Await the existing driver-owned artifact cleanup sequence in its required
/// order. Results are handled best-effort; completion means every cleanup
/// call has returned, not that each artifact's absence was verified.
async fn cleanup_driver_artifacts(
    host_state: &Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>,
    live_vm: &LiveVm,
    reap: VmmReap,
) {
    // The scope's one remover (ADR-0351). A busy scope is left to
    // `VmReclamation`; no other failure changes the cleanup either. A VMM that is killed but
    // not reaped still populates its scope, so the kill is omitted and the scope is left to
    // `VmReclamation` (ADR-0348).
    if reap == VmmReap::Reaped {
        let _ = host_state.kill_scope(&live_vm.scope).await;
    }
    let _ = tokio::fs::remove_dir_all(live_vm.run_dir.path()).await;
    remove_clone_then_index_link(&live_vm.rootfs).await;
}

/// The three-way race's outcome (ADR-0082 §D3), named so `start`'s
/// `match` reads as the design's own three arms rather than an
/// anonymous tuple.
enum BootRaceOutcome {
    Beacon(io::Result<(BeaconSocket, BeaconConnKey)>),
    /// Carries the RESOLVED [`VmmExit`] rather than discarding it: the
    /// hypervisor's exit code, terminating signal, and final stderr tail
    /// are the operator-visible facts this arm exists to preserve
    /// (ADR-0082 §D3). `None` means the watch closed without reporting.
    VmmExited(Option<VmmExit>),
    Deadline,
    /// The lane's supersession signal ended the wait (ADR-0334 point 5).
    Superseded,
}

/// What [`VmDriver::provision_vmm`] hands to `start`'s three-way race:
/// the spawned, confined hypervisor process plus every host-footprint
/// handle `start`'s non-`Ok` race arms clean up (ADR-0082 §D3).
struct ProvisionedVmm {
    run_dir: VmRunDir,
    scope: CgroupPath,
    control: VmControl,
    exit: VmExitWatch,
    /// READ handle on this process's bounded capture. The deadline arm
    /// snapshots it live — the only way to report what an unresponsive
    /// guest printed, since `VmmExit` exists only after termination.
    diagnostics: VmmDiagnostics,
    rootfs: RootfsPlan,
    /// Whether this launch attached a volume disk; a VMM exit with
    /// [`VMM_EXIT_DISK_BUSY`] is a held volume only then.
    volume_attached: bool,
    /// Carried through to the exit watcher so its post-mortem
    /// `CgroupAccounting::oom_kill_count` read (ADR-0082 §D8) can report
    /// `OomFacts::limit_bytes` at zero extra I/O —
    /// `MemoryPlan::cgroup_max_bytes()` is already known from `start`.
    memory: MemoryPlan,
}

// `too_many_lines` allow: the lint measures the whole `#[async_trait]`-
// expanded impl, not one method, and `start`'s body IS the ADR-0082 §D3
// boot sequence — provision, the three-way race, and one cleanup-and-
// reject arm per outcome. Splitting the arms apart to satisfy a line
// count would scatter the cleanup contract (`@mandatory:mutation_target`
// on every non-Ok arm) across call sites, which is the property this
// file is most at risk of leaking. `allow`, not `expect`: the flagged
// length depends on `#[cfg(target_os = "linux")]` code that is absent on
// a macOS host check, so an `expect` would itself go unfulfilled there.
#[allow(clippy::too_many_lines)]
#[async_trait]
impl Driver for VmDriver {
    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    /// Reads the lane's supersession signal at ADR-0334's six observation
    /// points: entry, after `ensure`, each claim poll and its sleep, after the
    /// claim wait, the guest-boot race, and the second boot wait. A superseded
    /// launch tears down through the start-failure path and returns
    /// [`DriverError::StartSuperseded`]; the volume is kept. `ensure` and
    /// `Vmm::create` always run to their end.
    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        let ProvisionedVmm {
            run_dir,
            scope,
            control,
            mut exit,
            diagnostics,
            rootfs,
            memory,
            volume_attached,
        } = self.provision_vmm(spec, supersession).await?;

        // Transition Starting -> Live (still §103 step 0's Held phase;
        // brief §105a.3's transition table treats Starting|Live as one
        // "Held" state — this is the internal refinement, not a new
        // transition).
        let Some(transport) = spec.transport.as_ref() else {
            unreachable!("provision_vmm rejects a VM launch with no guest transport")
        };
        {
            let mut live = self.live.lock();
            let mut beacon_state = self.beacon_state.lock();
            // The end level the claim created carries over, so a reader
            // parked during the boot race keeps watching the same channel.
            let end = match live.remove(&spec.alloc) {
                Some(VmSupervision::Starting(end)) => end,
                _ => watch::channel(None).0,
            };
            live.insert(
                spec.alloc.clone(),
                VmSupervision::Live(LiveVm {
                    control: control.clone(),
                    beacon: None,
                    pending_exec: None,
                    scope: scope.clone(),
                    run_dir: run_dir.clone(),
                    rootfs: rootfs.clone(),
                    // Minted in the beacon-win arm below, once the guest has
                    // dialled and the exit watcher is about to spawn — there
                    // is no watcher to gate until then.
                    gate_sender: None,
                    end,
                }),
            );
            drop(live);
            beacon_state.live.insert(spec.alloc.clone(), (transport.cid(), transport.launch()));
        }

        // The three-way race (ADR-0082 §D3). `biased;` is load-bearing:
        // if the beacon and the VMM exit are both ready, the beacon
        // wins — a guest that beaconed and then died is a STARTED VM
        // whose ending belongs to the exit watcher, not to `start`.
        let outcome = tokio::select! {
            biased;
            accepted = accept_ready(&self.beacon, spec) => {
                BootRaceOutcome::Beacon(accepted)
            },
            () = supersession.superseded() => BootRaceOutcome::Superseded,
            ended = exit.recv() => BootRaceOutcome::VmmExited(ended),
            () = self.clock.sleep(VM_BOOT_DEADLINE) => BootRaceOutcome::Deadline,
        };

        match outcome {
            BootRaceOutcome::Beacon(Ok((socket, _key))) => {
                tracing::info!(name: "vm.lifecycle.ready", alloc = %spec.alloc, "VM READY accepted");
                self.guest_listener_board.open(&spec.alloc, &spec.declared_listeners);
                // ADR-0089 §1 / Q9: retain the existing EXEC reply on the
                // guest-initiated session, but do NOT write it here. `start`
                // returns once READY is accepted; the action shim installs
                // the intercept in its existing Running arm and only then
                // calls `release_for_exit_emission`, which releases this
                // pending reply. On an install error that hook is never
                // called, `stop` signals the session's single writer out of
                // band, and EXEC is never written. No host-initiated vsock
                // connection is introduced.
                let argv: Vec<String> = std::iter::once(spec.driver.command().to_owned())
                    .chain(spec.driver.args().iter().cloned())
                    .collect();
                let exec_message = BeaconMessage::Exec { argv };

                // Mint the Running-confirmed gate (the `Driver::start`
                // post-condition). The sender is
                // stashed on the `LiveVm` entry; the action shim takes it
                // via `Driver::release_for_exit_emission` after
                // `obs.write(Running)` commits Ok (or via the exit
                // observer's May-2 degraded path). The receiver is handed
                // to the watcher and awaited BEFORE its first `ExitEvent`
                // send — the happens-before edge that stops a
                // sub-millisecond-lifetime guest's exit racing the Running
                // write into the observer's `find_prior_row → NoPriorRow`
                // silent-drop.
                let (gate_sender, gate_receiver) = oneshot::channel::<()>();
                let (beacon, exit_lines) = BeaconWriter::spawn(
                    self.beacon.io(),
                    socket,
                    Arc::clone(&self.vmm),
                    control.clone(),
                    spec.alloc.clone(),
                    Arc::clone(&self.guest_listener_board),
                );
                let beacon_witness = Arc::downgrade(&beacon);
                let end_level = {
                    let mut live = self.live.lock();
                    let end_level =
                        if let Some(VmSupervision::Live(live_vm)) = live.get_mut(&spec.alloc) {
                            live_vm.beacon = Some(beacon);
                            live_vm.pending_exec = Some(Box::new(exec_message));
                            live_vm.gate_sender = Some(gate_sender);
                            live_vm.end.clone()
                        } else {
                            // No `Live` entry: nobody can observe this level.
                            watch::channel(None).0
                        };
                    // If the entry is no longer `Live` (a concurrent stop
                    // raced in), `gate_sender` drops here — the watcher's
                    // `gate_receiver.await` then resolves `Err(RecvError)`
                    // and emit proceeds via the orphan path, which is
                    // correct: there is no Running row to gate against.
                    drop(live);
                    end_level
                };
                self.spawn_exit_watcher_task(
                    spec.alloc.clone(),
                    exit,
                    exit_lines,
                    scope,
                    memory.cgroup_max_bytes(),
                    gate_receiver,
                    beacon_witness,
                    end_level,
                );
                Ok(AllocationHandle { alloc: spec.alloc.clone(), pid: Some(control.pid) })
            }
            // @mandatory:mutation_target — every non-Ok race arm below
            // MUST clean up the scope/dir/clone/VMM and release the
            // claim (brief §113 / ADR-0082 §D3's "the arm an
            // implementation is most likely to leak on").
            BootRaceOutcome::Beacon(Err(err)) => {
                clear_beacon_launch(&mut self.beacon_state.lock(), &spec.alloc);
                // A session was accepted but closed before a complete READY
                // line. PID 1's emergency path powers the guest off in this
                // shape, so consume the VMM ending before cleanup and retain
                // its exact code/signal in the existing typed class. Bound the
                // wait so an arbitrary peer cannot hold `start` forever merely
                // by connecting and closing while the guest keeps running.
                // Observation point 6: the signal ends this wait too, and wins
                // over the boot deadline and the VMM's own ending.
                let primary = tokio::select! {
                    biased;
                    () = supersession.superseded() => DriverError::StartSuperseded,
                    ended = exit.recv() => {
                        let guest_console = self.guest_console_tail(&run_dir).await;
                        guest_exit_unreported_failure(ended, guest_console.as_deref())
                    },
                    () = self.clock.sleep(VM_BOOT_DEADLINE) => {
                        start_rejected_unclassified(format!(
                            "beacon accept failed and VMM did not exit before the boot deadline: {err}"
                        ))
                    },
                };
                Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        Some(&control),
                        Some(&rootfs),
                        primary,
                    )
                    .await)
            }
            // The VMM's own ending is CONSUMED, never discarded: the exit
            // code and terminating signal become the typed cause, and the
            // hypervisor's captured stderr becomes the verbatim detail.
            BootRaceOutcome::VmmExited(ended) => {
                clear_beacon_launch(&mut self.beacon_state.lock(), &spec.alloc);
                let guest_console = self.guest_console_tail(&run_dir).await;
                let primary = if volume_attached
                    && ended.as_ref().is_some_and(|exit| exit.exit_code == Some(VMM_EXIT_DISK_BUSY))
                {
                    volume_unavailable(VolumeUnavailableCause::Held, None)
                } else {
                    guest_exit_unreported_failure(ended, guest_console.as_deref())
                };
                Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        Some(&control),
                        Some(&rootfs),
                        primary,
                    )
                    .await)
            }
            BootRaceOutcome::Superseded => {
                clear_beacon_launch(&mut self.beacon_state.lock(), &spec.alloc);
                Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        Some(&control),
                        Some(&rootfs),
                        DriverError::StartSuperseded,
                    )
                    .await)
            }
            // The live capture is snapshotted HERE, while the process is
            // still up — `VmmExit` does not exist yet on this arm, so the
            // tail can come from nowhere else.
            BootRaceOutcome::Deadline => {
                clear_beacon_launch(&mut self.beacon_state.lock(), &spec.alloc);
                let console_tail = diagnostics.console_tail();
                let deadline_ms = u64::try_from(VM_BOOT_DEADLINE.as_millis()).unwrap_or(u64::MAX);
                let primary = start_rejected(
                    VmStartFailure::BootDeadlineExceeded {
                        deadline_ms,
                        console_tail: console_tail.clone(),
                    },
                    console_tail.unwrap_or_else(|| {
                        format!(
                            "boot deadline ({deadline_ms}ms) elapsed with no beacon; no console output captured"
                        )
                    }),
                );
                Err(self
                    .cleanup_after_start_failure(
                        &spec.alloc,
                        &run_dir,
                        Some(&scope),
                        Some(&control),
                        Some(&rootfs),
                        primary,
                    )
                    .await)
            }
        }
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        let (extracted, ready_candidate) = {
            let mut live = self.live.lock();
            let mut beacon_state = self.beacon_state.lock();
            let owns_live_entry = matches!(live.get(&handle.alloc), Some(VmSupervision::Live(_)));
            let live_vm = if owns_live_entry {
                match live.remove(&handle.alloc) {
                    Some(VmSupervision::Live(live_vm)) => Some(live_vm),
                    Some(other) => {
                        live.insert(handle.alloc.clone(), other);
                        None
                    }
                    None => None,
                }
            } else {
                None
            };
            // Transition 3b (brief §105a.3): the operator-stop path's
            // OWN synchronous Live -> EndingInFlight move, under the
            // SAME lock as the extraction above. Required by the
            // `Driver::stop` post-condition (driver.rs) — a subsequent
            // `status()` must report `Err(NotFound)` immediately, not
            // only once the exit watcher's independent transition 3
            // eventually runs. Never a full remove: `status` and
            // `live_allocations` both already treat `EndingInFlight`
            // as "not Held", and a full remove would reopen a second
            // authorship path onto the SAME allocation's ending
            // (`VmReclamation`'s future `PlatformReclaimed`, ADR-0082
            // §D4) — exactly the hazard `EndingInFlightIsNeverReclaimed`
            // exists to forbid.
            //
            // This replace also RELEASES THE RUNNING-GATE: after the whole
            // `LiveVm` moves out of the map, the explicit
            // `gate_sender.take()`/drop below the lock resolves the
            // watcher's `gate_receiver.await` to `Err(RecvError)` when the
            // action shim never fired it (`obs.write(Running)` failed).
            // That is the `Driver::start` "Sender drop" orphan path and the
            // same explicit gate ownership used by the VM stop path;
            // `release_supervision` releases the gate by removing the entry.
            // `@mandatory:mutation_target` — a mutant that drops or
            // no-ops this insert leaves the entry `Live` after `stop`
            // returns `Ok`, so `status` keeps reporting `Running`
            // instead of the `Driver::stop` post-condition's
            // `Err(NotFound)`; `stop_ok_then_status_reports_not_found`
            // exists to catch exactly that.
            if live_vm.is_some() {
                live.insert(handle.alloc.clone(), VmSupervision::EndingInFlight);
                drop(live);
                let cid = beacon_state.live.get(&handle.alloc).map(|(cid, _)| *cid);
                let ready_candidate = cid.and_then(|cid| beacon_state.ready.remove(&cid));
                clear_beacon_launch(&mut beacon_state, &handle.alloc);
                drop(beacon_state);
                (live_vm, ready_candidate)
            } else {
                drop(live);
                drop(beacon_state);
                (live_vm, None)
            }
        };
        let Some(mut live_vm) = extracted else {
            return Err(DriverError::NotFound { alloc: handle.alloc.clone() });
        };
        if let Some(candidate) = ready_candidate {
            self.beacon.close(candidate.socket).await;
        }
        drop(live_vm.gate_sender.take());
        let control = live_vm.control.clone();
        let beacon = live_vm.beacon.take();

        tracing::info!(
            name: "vm.lifecycle.stop_enter",
            alloc = %handle.alloc,
            pid = control.pid,
            "VM stop claimed Live supervision"
        );

        // The writer bound and the sole VMM grace begin together. A completed
        // writer never turns its two-second maximum into a sleep; an early
        // VMM completion ends the writer's read-until-EXIT wait immediately,
        // and the deadline only force-closes an in-flight SHUTDOWN write
        // while the same VMM wait continues.
        let termination =
            async { VmmReap::after(&self.vmm.terminate(&control, VM_STOP_GRACE).await) };
        tokio::pin!(termination);
        let reap;
        match beacon.as_ref().and_then(|writer| writer.request_stop()) {
            None => {
                tracing::info!(
                    name: "vm.lifecycle.writer_finished",
                    alloc = %handle.alloc,
                    disposition = "absent",
                    "VM beacon writer consumed"
                );
                reap = termination.await;
            }
            Some(mut writer_task) => {
                let writer_deadline = self.clock.sleep(VM_SHUTDOWN_REQUEST_DEADLINE);
                tokio::pin!(writer_deadline);
                let writer = beacon.as_ref();
                // The writer keeps reading after SHUTDOWN so the guest's EXIT
                // arrives; the VMM's exit is what ends that wait, so
                // termination is always driven alongside the writer.
                tokio::select! {
                    biased;
                    outcome = &mut termination => {
                        reap = outcome;
                        if let Some(writer) = writer {
                            writer.vmm_has_exited();
                        }
                        tokio::select! {
                            biased;
                            _ = &mut writer_task => {}
                            () = &mut writer_deadline => {
                                if let Some(writer) = writer {
                                    writer.force_close_after_deadline();
                                }
                                let _ = writer_task.await;
                            }
                        }
                    }
                    _ = &mut writer_task => {
                        reap = termination.await;
                    }
                    () = &mut writer_deadline => {
                        if let Some(writer) = writer {
                            writer.force_close_after_deadline();
                        }
                        tokio::select! {
                            biased;
                            _ = &mut writer_task => {
                                reap = termination.await;
                            }
                            outcome = &mut termination => {
                                reap = outcome;
                                if let Some(writer) = writer {
                                    writer.vmm_has_exited();
                                }
                                let _ = writer_task.await;
                            }
                        }
                    }
                }
                tracing::info!(
                    name: "vm.lifecycle.writer_finished",
                    alloc = %handle.alloc,
                    disposition = "completed",
                    "VM beacon writer consumed"
                );
            }
        }

        // Step 3: tear down the host footprint. Best-effort — benign if
        // already gone (a concurrent double-stop, S-VM-76 sequence (d)).
        // The clone is removed FIRST and its index link SECOND (ADR-0083
        // §D3f), so `no link ⇒ no clone` holds at every interruption point
        // of the stop sequence — a crash after the clone's removal leaves
        // at most a dangling link the next sweep disposes idempotently.
        // `VmDriver::stop` still removes the clone DIRECTLY (it holds this
        // allocation's own `RootfsPlan`); the sweep is the backstop for the
        // without-stop endings, not a replacement for this.
        cleanup_driver_artifacts(&self.host_state, &live_vm, reap).await;

        tracing::info!(
            name: "vm.lifecycle.cleanup_calls_finished",
            alloc = %handle.alloc,
            "VM cleanup calls finished"
        );

        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        let live = self.live.lock();
        match live.get(&handle.alloc) {
            Some(VmSupervision::Starting(_) | VmSupervision::Live(_)) => {
                Ok(AllocationState::Running)
            }
            Some(VmSupervision::EndingInFlight) | None => {
                Err(DriverError::NotFound { alloc: handle.alloc.clone() })
            }
        }
    }

    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        // `None`: not supervised (the cases `status()` answers `NotFound`) —
        // resolved `NotObserved`. A `Starting` claim shares its channel with
        // the `Live` entry it becomes; a failed start drops it and resolves
        // the reader `NotObserved`.
        let held = {
            let live = self.live.lock();
            match live.get(&handle.alloc) {
                Some(VmSupervision::Live(live_vm)) => Some(live_vm.end.subscribe()),
                Some(VmSupervision::Starting(end)) => Some(end.subscribe()),
                Some(VmSupervision::EndingInFlight) | None => None,
            }
        };
        let Some(mut end) = held else {
            return EndObservation::NotObserved;
        };
        // `Err` means every sender dropped: the allocation is no longer held.
        let Ok(observed) = end.wait_for(Option::is_some).await else {
            return EndObservation::NotObserved;
        };
        observed.clone().map_or(EndObservation::NotObserved, EndObservation::Exited)
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        _resources: Resources,
    ) -> Result<(), DriverError> {
        // Resize is NOT implemented by this driver in this feature. The
        // hotplug substrate — Cloud Hypervisor's `--api-socket` — is kept
        // in `VmConfig` for GH #92 (right-sizing / CPU hotplug) but is
        // exercised by no path here (ADR-0082 §D4 Amendment 2026-08-18),
        // so resize REJECTS HONESTLY rather than silently no-oping — a
        // silent `Ok(())` would falsely tell the operator a resource
        // change landed. UNCONDITIONAL: the driver has no resize mechanism
        // at all, so a live-or-not allocation is refused identically;
        // `NotFound` would wrongly assert the allocation is absent when
        // resize is called on a running VM, and `Ok(())` would fabricate a
        // change no path implements. A resize-refusal is its own failure
        // mode, so it gets its own typed variant callers can `matches!` on
        // (`.claude/rules/development.md` § "Errors").
        Err(DriverError::ResizeUnsupported {
            driver: DriverType::Vm,
            alloc: handle.alloc.clone(),
            detail: "resize (right-sizing / CPU hotplug) is deferred to GH #92; the \
                     --api-socket hotplug substrate is kept in VmConfig for that work but is \
                     not exercised by any path in this feature"
                .to_owned(),
        })
    }

    fn take_exit_receiver(&self) -> Option<mpsc::Receiver<ExitEvent>> {
        self.exit_rx.lock().take()
    }

    /// Fire the Running-confirmed release for `handle.alloc`. For VM allocs
    /// this one existing action-shim hook owns two private consequences in
    /// order: write the deferred EXEC reply on the guest-initiated beacon
    /// session, then release the exit watcher's pre-emit await. The shim calls
    /// the hook only after `MtlsInterceptWorker::start_alloc` succeeds, so the
    /// write establishes `intercept-install-success < EXEC-release` without a
    /// new public Driver method. Idempotency remains `Option::take` on both
    /// pending values.
    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        let Some(_exec_claim) = self.guest_network_exec.claim_release().await else {
            return;
        };

        // Hold the supervision lock only long enough to clone/take the
        // release state. The socket itself is exclusively owned by the
        // production writer task; no mutex guard crosses socket I/O.
        let release = self.live.lock().get_mut(&handle.alloc).and_then(|sup| match sup {
            VmSupervision::Live(live_vm) => Some((
                live_vm.beacon.clone(),
                live_vm.pending_exec.take(),
                live_vm.gate_sender.take(),
                live_vm.control.clone(),
            )),
            VmSupervision::Starting(_) | VmSupervision::EndingInFlight => None,
        });
        let Some((beacon, pending_exec, gate_sender, control)) = release else {
            return;
        };

        let (Some(beacon), Some(exec_message)) = (beacon, pending_exec) else {
            if let Some(sender) = gate_sender {
                let _ = sender.send(());
            }
            return;
        };
        let alloc = handle.alloc.clone();
        let ExecReleaseCompletion { outcome, gate_sender } =
            beacon.release_exec(&exec_message, gate_sender).await;
        match outcome {
            ExecReleaseOutcome::Written => tracing::info!(
                name: "vm.beacon.exec.released",
                alloc = %alloc,
                "released guest EXEC after intercept install"
            ),
            ExecReleaseOutcome::Stopped => tracing::debug!(
                alloc = %alloc,
                "guest stop won the beacon writer before EXEC release completed"
            ),
            ExecReleaseOutcome::Cancelled => tracing::debug!(
                alloc = %alloc,
                "EXEC release future was cancelled; beacon writer closed fail-closed"
            ),
            ExecReleaseOutcome::WriteFailed(error) => {
                warn!(
                    name: "vm.beacon.exec.release_failed",
                    alloc = %alloc,
                    error = %error,
                    "guest EXEC write failed; terminating the VMM fail-closed"
                );
                let _ = self.vmm.terminate(&control, Duration::ZERO).await;
            }
        }
        if let Some(sender) = gate_sender {
            // `send` consumes self — double-fire is structurally impossible.
            // It occurs only after the actual write outcome and any
            // fail-closed termination have completed.
            let _ = sender.send(());
        }
    }

    /// EVERY variant of [`VmSupervision`] is supervised — reporting
    /// only `Live` is exactly the defect this method's trait-level
    /// contract refuses.
    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        Some(self.live.lock().keys().cloned().collect())
    }

    /// Atomically turn an unclaimed allocation into a reclamation-owned
    /// ending. `start` uses this same map for its `Vacant` admission gate,
    /// so either the action/cleanup owner or the reclaimer wins — never both.
    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        match self.live.lock().entry(alloc.clone()) {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                entry.insert(VmSupervision::EndingInFlight);
                true
            }
        }
    }

    /// Idempotent by construction: removing an absent key from a
    /// `BTreeMap` is already a safe no-op.
    fn release_supervision(&self, alloc: &AllocationId) {
        let mut live = self.live.lock();
        let mut beacon_state = self.beacon_state.lock();
        live.remove(alloc);
        drop(live);
        clear_beacon_launch(&mut beacon_state, alloc);
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        let _token = self.probe_runner.start_alloc(spec);
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.probe_runner.stop_alloc(alloc_id);
        self.guest_listener_board.close(alloc_id);
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.probe_runner.stop_role(alloc_id, ProbeRole::Startup);
        self.probe_runner.start_liveness(alloc_id);
    }
}

#[cfg(test)]
async fn guest_console_tail_from_path(path: &Path) -> Option<String> {
    FsGuestConsoleTailReader.read_tail(path).await.ok().flatten()
}

fn bounded_diagnostic_tail(bytes: &[u8]) -> Option<String> {
    let start = bytes.len().saturating_sub(VMM_CONSOLE_TAIL_MAX_BYTES);
    let bytes = &bytes[start..];
    let bounded_without_terminator = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let mut remaining_fragments = STDERR_TAIL_LINES;
    let mut fragment_start = 0;
    for (index, &byte) in bounded_without_terminator.iter().enumerate().rev() {
        if byte == b'\n' {
            remaining_fragments -= 1;
            if remaining_fragments == 0 {
                fragment_start = index + 1;
                break;
            }
        }
    }
    let bounded = &bounded_without_terminator[fragment_start..];
    let text = String::from_utf8_lossy(bounded).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

fn guest_exit_unreported_failure(
    ended: Option<VmmExit>,
    guest_console: Option<&str>,
) -> DriverError {
    let (vmm_exit_code, vmm_signal, vmm_stderr, fallback) = match ended {
        Some(VmmExit { exit_code, signal, stderr_tail }) => (
            exit_code,
            signal,
            stderr_tail,
            "VMM exited before the guest signalled ready; no stderr captured",
        ),
        None => (None, None, None, "VMM exit watch closed before reporting an exit"),
    };
    let guest_console = guest_console.and_then(|text| bounded_diagnostic_tail(text.as_bytes()));
    if let Some(console) = guest_console.as_deref() {
        warn!(
            name: "vm.guest.pre_ready_failed",
            guest_console = %console,
            "guest powered off before READY; preserving its console diagnostic"
        );
    }
    let detail = guest_console
        .or_else(|| vmm_stderr.as_deref().and_then(|text| bounded_diagnostic_tail(text.as_bytes())))
        .unwrap_or_else(|| fallback.to_owned());
    start_rejected(VmStartFailure::GuestExitUnreported { vmm_exit_code, vmm_signal }, detail)
}

/// The beacon arm of the three-way race: this launch's READY session from the
/// node beacon intake (D17, ATTR-LIVE-CLAIM). A connection is attributed by its
/// kernel-reported peer CID together with the launch token its READY carries,
/// both equal to `spec.transport`'s; the CID's beacon claim is taken in one
/// per-CID step. Any other connection closes without effect (`StaleLaunch`,
/// `NoLiveLaunch`, `SessionHeld`). A cancelled call (the exit or deadline arm
/// wins instead) takes nothing.
///
/// Returns the session socket and its kernel-reported peer after the intake
/// has validated READY against this launch's live token.
async fn accept_ready(
    intake: &BeaconIntake,
    spec: &AllocationSpec,
) -> io::Result<(BeaconSocket, BeaconConnKey)> {
    let Some(transport) = spec.transport.as_ref() else {
        unreachable!("provision_vmm rejects a VM launch with no guest transport")
    };
    let candidate = intake.take_ready(transport.cid()).await?;
    Ok((candidate.socket, candidate.key))
}

/// ADR-0082 §D3 / brief §103's exit-classification join. The guest's
/// OWN report is authoritative; the hypervisor PROCESS's own exit
/// status (`VmmExit::exit_code`) is NEVER consulted — intake precedent
/// warning #3's bug (a guest that boots, panics, and powers off cleanly
/// still exits the VMM `0`). `vmm_signal` (never `exit_code`) is
/// consulted ONLY in the no-report fallback row.
/// `@mandatory:mutation_target`.
fn classify_vm_exit(guest_report: Option<i32>, vmm_signal: Option<u8>) -> ExitKind {
    match guest_report {
        Some(0) => ExitKind::CleanExit,
        Some(status) => ExitKind::Crashed { exit_code: Some(status), signal: None },
        None => ExitKind::Crashed { exit_code: None, signal: vmm_signal.map(i32::from) },
    }
}

/// Race the guest's `EXIT <status>` beacon line against the VMM's own
/// process exit, with the read side preferred (`biased;`) and a bounded
/// cooperative-yield drain if the VMM's exit resolves first at a poll —
/// preserves the driver's stderr-drain-before-emit shape
/// (`driver.rs::spawn_exit_watcher`), never a `Clock::sleep`. Returns
/// `(guest_reported_status, vmm_own_signal)`; the caller,
/// `classify_vm_exit`, never reads the VMM's own `exit_code`.
async fn drain_guest_report(
    exit: &mut VmExitWatch,
    mut lines: mpsc::Receiver<io::Result<Option<String>>>,
) -> (Option<i32>, Option<u8>) {
    let vmm_signal = tokio::select! {
        biased;
        line = next_beacon_line(&mut lines) => {
            let (guest_report, _) = finish_guest_report_line(line, None);
            let vmm_signal = exit.recv().await.and_then(|e| e.signal);
            return (guest_report, vmm_signal);
        }
        vmm_exit = exit.recv() => vmm_exit.and_then(|e| e.signal),
    };

    for _ in 0..GUEST_REPORT_DRAIN_MAX_YIELDS {
        tokio::select! {
            biased;
            line = next_beacon_line(&mut lines) => {
                let (guest_report, _) = finish_guest_report_line(line, vmm_signal);
                return (guest_report, vmm_signal);
            }
            () = tokio::task::yield_now() => {}
        }
    }

    // VMM exit has closed the guest's vsock device.  Let the existing
    // BeaconWriter consume the resulting line or EOF before its caller asks
    // it to close; otherwise the writer's stop signal can win the same poll
    // as a final EXIT already buffered by the guest transport.
    let (guest_report, _) =
        finish_guest_report_line(next_beacon_line(&mut lines).await, vmm_signal);
    (guest_report, vmm_signal)
}

async fn next_beacon_line(
    lines: &mut mpsc::Receiver<io::Result<Option<String>>>,
) -> io::Result<Option<String>> {
    lines.recv().await.unwrap_or(Ok(None))
}

/// Parses one drained line into the guest-reported exit status, if
/// any. `Ok(None)` (EOF) or an I/O error both mean "no report" — the
/// no-report fallback row.
fn finish_guest_report_line(
    line: std::io::Result<Option<String>>,
    vmm_signal: Option<u8>,
) -> (Option<i32>, Option<u8>) {
    match line {
        Ok(Some(line)) => match line.parse::<BeaconMessage>() {
            Ok(BeaconMessage::Exit { status }) => (Some(status), None),
            _ => (None, vmm_signal),
        },
        Ok(None) | Err(_) => (None, vmm_signal),
    }
}

/// The bound on the one out-of-memory read, on the injected `Clock`. A stalled
/// `memory.events` read counts as "not observed" so the end is still published.
const OOM_READ_BOUND: Duration = Duration::from_secs(1);

/// The single out-of-memory read of an end with no guest report. A read error,
/// a zero counter, or a read still pending after [`OOM_READ_BOUND`] all mean
/// "not observed to be OOM" (`ExitEvent::oom`'s documented contract).
async fn read_oom_facts(
    cgroup_accounting: &dyn CgroupAccounting,
    clock: &dyn Clock,
    cgroup_root: &Path,
    scope: &CgroupPath,
    limit_bytes: u64,
) -> Option<OomFacts> {
    let memory_events_path = scope.resolve(cgroup_root).join("memory.events");
    let read = cgroup_accounting.oom_kill_count(&memory_events_path);
    tokio::select! {
        biased;
        counted = read => match counted {
            Ok(count) if count > 0 => Some(OomFacts { limit_bytes, oom_kill_count: count }),
            _ => None,
        },
        () = clock.sleep(OOM_READ_BOUND) => None,
    }
}

/// The per-allocation exit watcher spawned by `start`'s beacon-win arm.
/// Owns `exit` (the `VmExitWatch` moved intact out of the boot race —
/// ADR-0082 §D3's correction: `VmExitWatch::recv` borrows so it can be
/// raced and then handed on) and the accepted connection's read half.
///
/// # OOM diagnosis (ADR-0082 §D8, the D-3 fold-in)
///
/// Immediately after `drain_guest_report` resolves and BEFORE driver
/// artifact teardown, this watcher reads
/// `cgroup_accounting.oom_kill_count` against
/// this allocation's own `memory.events`, but ONLY on the "no agent EXIT
/// report, VMM died" branch (`guest_report.is_none()`). A guest that
/// self-reported an exit status is never second-guessed by a cgroup
/// read: the guest's own report is authoritative (the same precedence
/// `classify_vm_exit` already gives it over the VMM's own signal).
#[allow(clippy::too_many_arguments)]
async fn run_exit_watcher(
    alloc: AllocationId,
    mut exit: VmExitWatch,
    exit_lines: mpsc::Receiver<io::Result<Option<String>>>,
    live: Arc<LiveMap>,
    exit_tx: mpsc::Sender<ExitEvent>,
    host_state: Arc<dyn overdrive_core::traits::vm_host_state::VmHostState>,
    cgroup_accounting: Arc<dyn CgroupAccounting>,
    cgroup_root: PathBuf,
    scope: CgroupPath,
    limit_bytes: u64,
    gate_receiver: oneshot::Receiver<()>,
    beacon: Weak<BeaconWriter>,
    beacon_state: Arc<Mutex<BeaconState>>,
    end_level: watch::Sender<Option<ObservedExit>>,
    clock: Arc<dyn Clock>,
) {
    let (guest_report, vmm_signal) = drain_guest_report(&mut exit, exit_lines).await;
    let kind = classify_vm_exit(guest_report, vmm_signal);
    let oom = if guest_report.is_none() {
        read_oom_facts(&*cgroup_accounting, &*clock, &cgroup_root, &scope, limit_bytes).await
    } else {
        None
    };
    // The end is observed. Publish the level and the facts in ONE write
    // BEFORE the Running-confirmed gate below: the activation wait must learn
    // of the end, with how it ended, while the gate is still closed. A reader
    // never sees the end without its facts. Publishing neither releases the
    // gate nor touches the exit event or `status()`.
    end_level.send_replace(Some(ObservedExit { kind: kind.clone(), oom }));
    if let Some(writer) = beacon.upgrade()
        && let Some(task) = writer.request_stop()
    {
        // The VMM is gone, so the read loop must not wait for further lines.
        writer.vmm_has_exited();
        let _ = task.await;
    }
    {
        let mut state = beacon_state.lock();
        clear_beacon_launch(&mut state, &alloc);
    }

    // Running-confirmed gate: block until the action shim signals that
    // `obs.write(Running)` has committed (`release_for_exit_emission`),
    // or until the gate sender is dropped (orphan path: `RecvError`).
    // This is the structural happens-before edge the `Driver::start`
    // post-condition mandates for every `ExitEvent`-emitting driver;
    // without it a guest that exits before the Running row commits has
    // its only exit event dropped by the observer's `find_prior_row →
    // NoPriorRow` arm, stranding the allocation as Running forever.
    //
    // ORDERING is load-bearing: the await MUST precede
    // `try_begin_ending` below. That transition moves the unique
    // `LiveVm` into this watcher while replacing the map entry with
    // `EndingInFlight`; awaiting after it would always resolve
    // `RecvError` and the gate would never actually block.
    // `tokio::sync::oneshot` is not
    // `Clock`-dependent — this is a logical edge, identical under
    // `SimClock` and real tokio (`.claude/rules/development.md`
    // § "Production code is not shaped by simulation").
    if gate_receiver.await.is_err() {
        tracing::debug!(
            alloc = %alloc,
            "vm exit_watcher: gate sender dropped before fire; \
             proceeding with ExitEvent emission (orphan path)",
        );
    }

    let mut guard = ClaimGuard::new(alloc.clone(), live, beacon);
    let Some(live_vm) = guard.try_begin_ending() else {
        // The entry was no longer this watcher's originating accepted
        // session's Live entry. The guard's Drop still covers transition 4.
        return;
    };
    cleanup_driver_artifacts(&host_state, &live_vm, VmmReap::Reaped).await;
    tracing::info!(
        name: "vm.lifecycle.cleanup_calls_finished",
        alloc = %alloc,
        "VM cleanup calls finished"
    );
    let event = ExitEvent {
        alloc,
        kind,
        // Distinguishing an operator-initiated stop from a natural
        // guest exit needs a signal `VmDriver::stop` does not yet
        // thread to this watcher, and no consumer reads this field
        // until the exit-observer wiring lands (a later,
        // DriverRegistry-dependent step) — `false` is the honest
        // value for the surface this step ships, not a
        // misclassification of anything this step's ACs assert on.
        intentional_stop: false,
        stderr_tail: None,
        oom,
    };
    let _ = exit_tx.send(event).await;
}

// GH #295 (QPROJ-1, QPROJ-4): the source-local Quint conformance driver of
// `specs/quint/guest-flow-owner/owner_flows.qnt`, conformance main
// `flows_beacon_conf` — the VM driver's beacon intake (D17, ATTR-TOKEN,
// ATTR-LIVE-CLAIM, D-UP-9).
#[cfg(all(test, feature = "integration-tests"))]
mod quint_flows_beacon;

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use overdrive_core::SpiffeId;
    use overdrive_core::guest_transport::{
        GUEST_CID_BASE, GUEST_FLOW_CONTROL_PORT, GUEST_FLOW_STREAM_PORT, GuestFlowPorts,
        VsockListenPort,
    };
    use overdrive_core::id::NodeId;
    use overdrive_core::traits::driver::{DriverPayload, VmPayload};
    use overdrive_core::traits::observation_store::ObservationStore;
    use overdrive_core::traits::vmm::{VmProcess, VmTermination, VmmProbeError};
    use overdrive_core::vm::config::{Gid, VmmIdentity};
    use overdrive_sim::adapters::beacon_io::SimBeaconIo;
    use overdrive_sim::adapters::cgroup_accounting::SimCgroupAccounting;
    use overdrive_sim::adapters::clock::SimClock;
    use overdrive_sim::adapters::observation_store::SimObservationStore;
    use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
    use overdrive_sim::{SimCgroupFs, SimVmm};

    use super::*;

    fn test_probe_runner(board: &Arc<crate::GuestListenerBoard>) -> Arc<ProbeRunner> {
        Arc::new(ProbeRunner::new(
            Arc::new(SimTcpProber::new()),
            Arc::new(SimHttpProber::new()),
            Arc::new(SimClock::new()),
            Arc::new(SimObservationStore::single_peer(
                NodeId::new("vm-driver-unit").expect("valid node ID"),
            )) as Arc<dyn ObservationStore>,
            Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
            Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
        ))
    }

    /// CONTRACT_SHAPE: pure-function.
    #[allow(
        clippy::doc_markdown,
        clippy::too_many_lines,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[test]
    fn guest_console_is_the_primary_unreported_exit_diagnostic() {
        let error = guest_exit_unreported_failure(
            Some(VmmExit {
                exit_code: Some(0),
                signal: None,
                stderr_tail: Some("bounded VMM stderr".to_owned()),
            }),
            Some("guest network setup failed"),
        );

        let DriverError::StartRejected { failure } = error else {
            panic!("unreported guest exit must stay a typed start rejection");
        };
        assert_eq!(
            failure.class,
            DriverStartClass::Vm(VmStartFailure::GuestExitUnreported {
                vmm_exit_code: Some(0),
                vmm_signal: None,
            }),
        );
        assert_eq!(failure.detail, "guest network setup failed");
    }

    /// CONTRACT_SHAPE: pure-function.
    #[allow(
        clippy::doc_markdown,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[test]
    fn diagnostic_tail_enforces_byte_and_fragment_bounds_lossily() {
        assert_eq!(
            bounded_diagnostic_tail(b"one\ntwo\nthree\nfour\nfive\nsix\n"),
            Some("two\nthree\nfour\nfive\nsix".to_owned()),
        );
        assert_eq!(
            bounded_diagnostic_tail(b"one\ntwo\nthree\nfour\nfive\nunterminated"),
            Some("two\nthree\nfour\nfive\nunterminated".to_owned()),
        );
        assert_eq!(
            bounded_diagnostic_tail(&[b'c', b'o', b'n', b's', b'o', b'l', b'e', b':', 0xff]),
            Some("console:\u{fffd}".to_owned()),
        );
        assert_eq!(
            bounded_diagnostic_tail(&vec![b'x'; VMM_CONSOLE_TAIL_MAX_BYTES + 1])
                .expect("nonempty bounded tail")
                .len(),
            VMM_CONSOLE_TAIL_MAX_BYTES,
        );
    }

    /// CONTRACT_SHAPE: bounded-change (async snapshot is total over readable, absent, and unreadable paths).
    #[allow(
        clippy::doc_markdown,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[tokio::test]
    async fn async_guest_console_snapshot_never_masks_the_typed_fallback() {
        let temp = tempfile::TempDir::new().expect("console fixture");
        let console = temp.path().join("console.log");
        tokio::fs::write(&console, b"first\nsecond\nthird\nfourth\nfifth\nunterminated")
            .await
            .expect("write console fixture");
        assert_eq!(
            guest_console_tail_from_path(&console).await,
            Some("second\nthird\nfourth\nfifth\nunterminated".to_owned()),
        );
        assert_eq!(guest_console_tail_from_path(&temp.path().join("absent")).await, None);
        assert_eq!(guest_console_tail_from_path(temp.path()).await, None);

        let DriverError::StartRejected { failure } = guest_exit_unreported_failure(None, None)
        else {
            panic!("diagnostic absence must retain the typed start rejection");
        };
        assert_eq!(
            failure.class,
            DriverStartClass::Vm(VmStartFailure::GuestExitUnreported {
                vmm_exit_code: None,
                vmm_signal: None,
            }),
        );
        assert_eq!(failure.detail, "VMM exit watch closed before reporting an exit");
    }

    #[derive(Clone, Copy)]
    enum ConsoleOutcome {
        Content,
        Empty,
        OpenFailure,
        MetadataFailure,
        ReadFailure,
        MidReadFailure,
    }

    struct ScriptedConsoleReader {
        outcome: ConsoleOutcome,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl GuestConsoleTailReader for ScriptedConsoleReader {
        async fn read_tail(&self, _path: &Path) -> Result<Option<String>, GuestConsoleReadError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.outcome {
                ConsoleOutcome::Content => Ok(Some("guest resolver setup failed".to_owned())),
                ConsoleOutcome::Empty => Ok(None),
                ConsoleOutcome::OpenFailure => Err(GuestConsoleReadError::Open(
                    std::io::Error::new(std::io::ErrorKind::NotFound, "console absent"),
                )),
                ConsoleOutcome::MetadataFailure => Err(GuestConsoleReadError::Metadata(
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "metadata denied"),
                )),
                ConsoleOutcome::ReadFailure => Err(GuestConsoleReadError::Read(
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read denied"),
                )),
                ConsoleOutcome::MidReadFailure => Err(GuestConsoleReadError::Read(
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "mid-read failure"),
                )),
            }
        }
    }

    struct ExitsBeforeReady {
        terminate_calls: Arc<AtomicUsize>,
    }

    /// The node beacon intake over a simulated beacon listener (DG-4).
    async fn test_beacon_intake() -> BeaconIntake {
        BeaconIntake::bind(
            Arc::new(SimBeaconIo::new(SimVmm::new(std::sync::Arc::new(
                overdrive_sim::adapters::clock::SimClock::new(),
            )))),
            VsockListenPort::KernelAssigned,
        )
        .await
        .expect("bind the simulated beacon listener")
    }

    /// A guest transport handoff on the leased CID `GUEST_CID_BASE`
    /// (CID-NOCLAIM: no claim; the VMM opens its device itself).
    fn test_transport() -> GuestTransportAssignment {
        let cid = GuestCid::new(GUEST_CID_BASE).expect("an in-range guest CID");
        let launch = LaunchToken::from_bytes([0x5a; 16]).expect("a non-zero launch token");
        GuestTransportAssignment::new(
            "100.95.0.6".parse().expect("valid workload address"),
            "100.95.0.1".parse().expect("valid gateway"),
            cid,
            launch,
            GuestFlowPorts::new(GUEST_FLOW_STREAM_PORT, GUEST_FLOW_CONTROL_PORT)
                .expect("the default guest-flow listener ports"),
        )
    }

    struct CleanupTerminateFails {
        attempts: AtomicUsize,
    }

    #[async_trait]
    impl Vmm for CleanupTerminateFails {
        fn kind(&self) -> &'static str {
            "cleanup-terminate-fails"
        }

        async fn probe(&self) -> Result<(), VmmProbeError> {
            Ok(())
        }

        async fn create(
            &self,
            _config: &VmConfig,
            _cid: GuestCid,
        ) -> overdrive_core::traits::vmm::Result<VmProcess> {
            Err(VmmError::Create { detail: "unused create".to_owned() })
        }

        async fn terminate(
            &self,
            _control: &VmControl,
            _grace: Duration,
        ) -> overdrive_core::traits::vmm::Result<VmTermination> {
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(VmmError::Create { detail: "terminate residue".to_owned() })
            } else {
                Ok(VmTermination::Killed)
            }
        }
    }

    #[async_trait]
    impl Vmm for ExitsBeforeReady {
        fn kind(&self) -> &'static str {
            "exits-before-ready"
        }

        async fn probe(&self) -> Result<(), VmmProbeError> {
            Ok(())
        }

        async fn create(
            &self,
            config: &VmConfig,
            _cid: GuestCid,
        ) -> overdrive_core::traits::vmm::Result<VmProcess> {
            std::fs::create_dir_all(config.rootfs.clone_dest().parent().expect("clone has parent"))
                .expect("create clone parent");
            std::fs::copy(config.rootfs.master(), config.rootfs.clone_dest())
                .expect("stage fake VMM rootfs clone");
            let (diagnostics, _writer) = VmmDiagnostics::new();
            let (sender, receiver) = oneshot::channel();
            sender
                .send(VmmExit {
                    exit_code: Some(0),
                    signal: None,
                    stderr_tail: Some("bounded VMM stderr fallback".to_owned()),
                })
                .expect("send immediate VMM exit");
            Ok(VmProcess {
                control: VmControl { pid: 424_244, api_socket: config.run_dir.api_socket() },
                exit: VmExitWatch::new(receiver),
                diagnostics,
            })
        }

        async fn terminate(
            &self,
            _control: &VmControl,
            _grace: Duration,
        ) -> overdrive_core::traits::vmm::Result<VmTermination> {
            self.terminate_calls.fetch_add(1, Ordering::SeqCst);
            Ok(VmTermination::Killed)
        }
    }

    async fn diagnostic_start_fixture(
        temp: &tempfile::TempDir,
        outcome: ConsoleOutcome,
    ) -> (
        VmDriver,
        AllocationSpec,
        Arc<ScriptedConsoleReader>,
        Arc<AtomicUsize>,
        RootfsPlan,
        VmRunDir,
    ) {
        let kernel = temp.path().join("vmlinuz");
        let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
        header[..4].copy_from_slice(b"\x7fELF");
        std::fs::write(&kernel, header).expect("stage fixture kernel");
        let master = temp.path().join("master.img");
        std::fs::write(&master, b"fixture rootfs").expect("stage fixture rootfs");
        let layout = VmHostLayout {
            cgroup_root: temp.path().join("cgroup"),
            run_dir_root: temp.path().join("run"),
            clone_index_dir: temp.path().join("clone-index"),
            clone_staging_dir: temp.path().join("clone-staging"),
            arch: HostArch::X86_64,
            confinement: VmConfinement::confined(
                VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
                1024,
            ),
        };
        let alloc = AllocationId::new("alloc-diagnostic-totality").expect("valid alloc id");
        let rootfs = RootfsPlan::for_alloc(
            master.clone(),
            std::fs::metadata(&master).expect("rootfs metadata").len(),
            &alloc,
            &layout.clone_staging_dir,
            &layout.clone_index_dir,
        );
        let run_dir = VmRunDir::for_alloc(&layout.run_dir_root, &alloc);
        let spec = AllocationSpec {
            declared_listeners: Vec::new(),
            alloc,
            identity: SpiffeId::new("spiffe://overdrive.local/workload/diagnostic-totality")
                .expect("valid identity"),
            driver: DriverPayload::Vm(VmPayload {
                volume: None,
                command: "/sbin/init".to_owned(),
                args: vec![],
                kernel,
                rootfs: master,
                nested_virtualization: false,
            }),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            probe_descriptors: vec![],
            transport: Some(test_transport()),
        };
        let terminate_calls = Arc::new(AtomicUsize::new(0));
        let vmm: Arc<dyn Vmm> =
            Arc::new(ExitsBeforeReady { terminate_calls: Arc::clone(&terminate_calls) });
        let cgroup_fs: Arc<dyn CgroupFs> = Arc::new(SimCgroupFs::new());
        let accounting: Arc<dyn CgroupAccounting> = Arc::new(SimCgroupAccounting::new());
        let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
        let wiring = overdrive_core::guest_network::GuestNetworkExecWiring::new(clock.clone());
        assert!(wiring.supervisor().open_after_boot());
        let reader = Arc::new(ScriptedConsoleReader { outcome, calls: AtomicUsize::new(0) });
        let guest_listener_board = Arc::new(crate::GuestListenerBoard::new());
        let driver = VmDriver::new(
            vmm,
            Arc::clone(&clock),
            cgroup_fs,
            accounting,
            test_probe_runner(&guest_listener_board),
            wiring.gate(),
            layout,
            test_beacon_intake().await,
            guest_listener_board,
            None,
            std::sync::Arc::new(overdrive_sim::SimVmHostState::new()),
            false,
        )
        .with_guest_console_reader(reader.clone());
        (driver, spec, reader, terminate_calls, rootfs, run_dir)
    }

    /// Outcome anchor: DISCUSS Elevator Pitch
    /// CONTRACT_SHAPE: bounded-change.
    #[allow(
        clippy::doc_markdown,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[tokio::test]
    async fn diagnostic_selection_is_total_and_never_masks_rejection_or_cleanup() {
        let cases = [
            (ConsoleOutcome::Content, "guest resolver setup failed"),
            (ConsoleOutcome::Empty, "bounded VMM stderr fallback"),
            (ConsoleOutcome::OpenFailure, "bounded VMM stderr fallback"),
            (ConsoleOutcome::MetadataFailure, "bounded VMM stderr fallback"),
            (ConsoleOutcome::ReadFailure, "bounded VMM stderr fallback"),
            (ConsoleOutcome::MidReadFailure, "bounded VMM stderr fallback"),
        ];
        for (outcome, expected_detail) in cases {
            let temp = tempfile::TempDir::new().expect("diagnostic start fixture");
            let (driver, spec, reader, terminate_calls, rootfs, run_dir) =
                diagnostic_start_fixture(&temp, outcome).await;
            let error = driver
                .start(&spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
                .await
                .expect_err("pre-READY exit rejects start");
            let DriverError::StartRejected { failure } = error else {
                panic!("diagnostic failure must not change the typed rejection");
            };
            assert_eq!(
                failure.class,
                DriverStartClass::Vm(VmStartFailure::GuestExitUnreported {
                    vmm_exit_code: Some(0),
                    vmm_signal: None,
                })
            );
            assert_eq!(failure.detail, expected_detail);
            assert_eq!(reader.calls.load(Ordering::SeqCst), 1, "diagnostic read occurs once");
            assert_eq!(terminate_calls.load(Ordering::SeqCst), 1, "VMM cleanup occurs once");
            assert!(!run_dir.path().exists(), "run directory is cleaned");
            assert!(!rootfs.clone_dest().exists(), "rootfs clone is cleaned");
            assert!(!rootfs.index_link().exists(), "clone index is cleaned");
            assert_eq!(
                driver.live_allocations(),
                Some(vec![spec.alloc.clone()]),
                "only the disposition-authorship claim remains after total cleanup",
            );
            driver.release_supervision(&spec.alloc);
            assert_eq!(driver.live_allocations(), Some(Vec::new()));
        }
    }

    /// Outcome anchor: DISCUSS Elevator Pitch
    /// CONTRACT_SHAPE: bounded-change.
    #[allow(
        clippy::doc_markdown,
        clippy::too_many_lines,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[tokio::test]
    async fn cleanup_failures_are_total_and_make_the_composite_rejection_authoritative() {
        let temp = tempfile::TempDir::new().expect("cleanup fixture");
        let layout = VmHostLayout {
            cgroup_root: temp.path().join("cgroup"),
            run_dir_root: temp.path().join("run"),
            clone_index_dir: temp.path().join("clone-index"),
            clone_staging_dir: temp.path().join("clone-staging"),
            arch: HostArch::X86_64,
            confinement: VmConfinement::confined(
                VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
                1024,
            ),
        };
        let fs = SimCgroupFs::new();
        let host_state = Arc::new(overdrive_sim::SimVmHostState::new());
        host_state.script_kill_scope_failure(std::io::ErrorKind::PermissionDenied);
        let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
        let wiring = overdrive_core::guest_network::GuestNetworkExecWiring::new(clock.clone());
        assert!(wiring.supervisor().open_after_boot());
        let guest_listener_board = Arc::new(crate::GuestListenerBoard::new());
        let driver = VmDriver::new(
            Arc::new(CleanupTerminateFails { attempts: AtomicUsize::new(0) }),
            Arc::clone(&clock),
            Arc::new(fs.clone()),
            Arc::new(SimCgroupAccounting::new()),
            test_probe_runner(&guest_listener_board),
            wiring.gate(),
            layout.clone(),
            test_beacon_intake().await,
            guest_listener_board,
            None,
            host_state,
            false,
        );
        let alloc = AllocationId::new("alloc-cleanup-partitions").expect("valid allocation");
        driver.live.lock().insert(alloc.clone(), VmSupervision::Starting(watch::channel(None).0));
        let scope = CgroupPath::for_alloc(&alloc);
        let master = temp.path().join("master.img");
        std::fs::write(&master, b"master").expect("write master");
        let rootfs = RootfsPlan::for_alloc(
            master,
            6,
            &alloc,
            &layout.clone_staging_dir,
            &layout.clone_index_dir,
        );
        std::fs::create_dir_all(rootfs.clone_dest()).expect("directory makes remove_file fail");
        std::fs::create_dir_all(rootfs.index_link().parent().expect("index parent"))
            .expect("create index parent");
        std::os::unix::fs::symlink(rootfs.clone_dest(), rootfs.index_link())
            .expect("write retained index");
        let run_dir = VmRunDir::for_alloc(&layout.run_dir_root, &alloc);
        std::fs::create_dir_all(run_dir.path().parent().expect("run parent"))
            .expect("create run parent");
        std::fs::write(run_dir.path(), b"not a directory").expect("force remove_dir_all failure");
        let control = VmControl { pid: 4242, api_socket: run_dir.api_socket() };
        let primary = start_rejected(
            VmStartFailure::GuestExitUnreported { vmm_exit_code: Some(7), vmm_signal: None },
            "primary diagnostic",
        );

        let result = driver
            .cleanup_after_start_failure(
                &alloc,
                &run_dir,
                Some(&scope),
                Some(&control),
                Some(&rootfs),
                primary,
            )
            .await;
        let DriverError::StartRejected { failure } = result else {
            panic!("cleanup failure must remain a start rejection: {result:?}");
        };
        assert_eq!(
            failure.class,
            DriverStartClass::Unclassified { driver: DriverType::Vm },
            "cleanup failure supersedes the original typed rejection without inventing a public error shape",
        );
        let expected_in_order = [
            "primary rejection:",
            "primary diagnostic",
            "VMM terminate:",
            "terminate residue",
            "rootfs clone remove:",
            "cgroup scope kill:",
            "run directory remove:",
        ];
        let mut prior = 0;
        for expected in expected_in_order {
            let offset = failure.detail[prior..]
                .find(expected)
                .unwrap_or_else(|| panic!("missing `{expected}` from `{}`", failure.detail));
            prior += offset + expected.len();
        }
        assert_eq!(
            driver.live_allocations(),
            Some(vec![alloc.clone()]),
            "the cleaned start claim remains the disposition-authorship fence",
        );
        assert!(rootfs.clone_dest().is_dir(), "clone residue remains indexed");
        assert!(rootfs.index_link().is_symlink(), "failed clone removal retains its index");
        driver.release_supervision(&alloc);
        assert_eq!(driver.live_allocations(), Some(Vec::new()));
    }

    /// The Running-gate ORPHAN path (greptile PR #268 P1). The happy
    /// path — the action shim firing `release_for_exit_emission` after
    /// `obs.write(Running)` commits — is proven by
    /// `tests/acceptance/vm_driver_stop_totality.rs::
    /// exit_event_is_gated_until_running_confirmed_release`. This pins its
    /// COMPLEMENT: the branch that STRANDS a watcher if it is wrong.
    ///
    /// When `obs.write(Running)` FAILS, `release_for_exit_emission` is
    /// skipped and the gate is never fired. The watcher must not block on
    /// `gate_receiver.await` forever — `VmDriver::stop` (its
    /// `Live -> EndingInFlight` replace) and `release_supervision` (its
    /// remove) both DROP the stashed `LiveVm.gate_sender`, and the drop
    /// MUST resolve the await to `Err(RecvError)` so the watcher proceeds
    /// (the `Driver::start` § "Sender drop (orphan path)" contract).
    ///
    /// This test drops the gate sender WITHOUT firing it and asserts the
    /// watcher completes AND emits — with a matching accepted-session `Live`
    /// entry left in the map so `try_begin_ending` fires the post-release
    /// emit path.
    /// A watcher stranded on the gate would never reach the send, so the
    /// `timeout` elapsing IS the strand detector. Black-box coverage is
    /// impossible here: after `stop`/`release_supervision` the entry is no
    /// longer `Held`, so the released watcher emits nothing and "released"
    /// is indistinguishable from "stranded" through the public surface.
    /// CONTRACT_SHAPE: bounded-change.
    #[expect(clippy::doc_markdown, reason = "CONTRACT_SHAPE is repository-required test metadata")]
    #[tokio::test]
    async fn dropped_gate_sender_releases_watcher_without_stranding() {
        let alloc = AllocationId::new("orphan-gate").expect("valid alloc id");

        // The released watcher's `try_begin_ending` must see the matching
        // accepted-session `Live` entry and emit (transition 3). `Starting`
        // is intentionally not a valid watcher claim; the source-local
        // ownership complement below pins that refusal.
        let (beacon, beacon_witness, line_rx) = test_beacon_writer().await;
        let live: Arc<LiveMap> = Arc::new(Mutex::new(BTreeMap::from([(
            alloc.clone(),
            VmSupervision::Live(LiveVm {
                control: VmControl { pid: 0, api_socket: PathBuf::new() },
                beacon: Some(beacon),
                pending_exec: None,
                scope: CgroupPath::for_alloc(&alloc),
                run_dir: VmRunDir::for_alloc(Path::new("/tmp"), &alloc),
                rootfs: RootfsPlan::for_alloc(
                    PathBuf::from("/tmp/rootfs"),
                    0,
                    &alloc,
                    Path::new("/tmp"),
                    Path::new("/tmp"),
                ),
                gate_sender: None,
                end: tokio::sync::watch::channel(None).0,
            }),
        )])));

        // Closed simulated beacon connection -> immediate `Ok(None)` from the
        // writer actor, so `drain_guest_report` resolves on its biased line arm
        // with no guest report and routes through the cgroup OOM read.

        // A `VmExitWatch` the biased read arm never consults (EOF wins
        // first), but the watcher requires one; the unused sender half
        // drops at the end of this statement.
        let exit = VmExitWatch::new(oneshot::channel::<VmmExit>().1);

        let (exit_tx, mut exit_rx) = mpsc::channel::<ExitEvent>(1);
        let cgroup_accounting: Arc<dyn CgroupAccounting> = Arc::new(SimCgroupAccounting::new());

        // Orphan: mint the gate, then DROP the sender WITHOUT firing it —
        // exactly what `stop` (replace) and `release_supervision` (remove)
        // do to the stashed `LiveVm.gate_sender`.
        let (gate_sender, gate_receiver) = oneshot::channel::<()>();
        drop(gate_sender);

        let event = tokio::time::timeout(Duration::from_secs(5), async {
            run_exit_watcher(
                alloc.clone(),
                exit,
                line_rx,
                Arc::clone(&live),
                exit_tx,
                Arc::new(overdrive_sim::SimVmHostState::new()),
                cgroup_accounting,
                PathBuf::from("/sys/fs/cgroup"),
                CgroupPath::for_alloc(&alloc),
                0,
                gate_receiver,
                beacon_witness,
                Arc::new(Mutex::new(BeaconState::default())),
                tokio::sync::watch::channel(None).0,
                Arc::new(SimClock::new()),
            )
            .await;
            exit_rx.recv().await
        })
        .await
        .expect("dropped gate sender must release the watcher; it stranded on the gate")
        .expect("the released watcher emits its ExitEvent (matching accepted-session Live entry)");

        assert_eq!(event.alloc, alloc, "the emitted event is this allocation's");
        // EOF beacon (no guest EXIT report) + no VMM signal -> an
        // unreported crash with neither an exit code nor a signal.
        assert!(
            matches!(event.kind, ExitKind::Crashed { exit_code: None, signal: None }),
            "EOF beacon + no VMM signal classifies as an unreported crash; got {:?}",
            event.kind
        );
    }

    async fn test_beacon_writer()
    -> (Arc<BeaconWriter>, Weak<BeaconWriter>, mpsc::Receiver<std::io::Result<Option<String>>>)
    {
        let vmm = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
        let io = Arc::new(SimBeaconIo::new(vmm.clone()));
        overdrive_core::vm::beacon::BeaconIo::bind(&*io, VsockListenPort::KernelAssigned)
            .await
            .expect("bind the simulated beacon listener");
        let key = BeaconConnKey {
            peer_cid: GuestCid::new(GUEST_CID_BASE).expect("an in-range guest CID"),
            peer_port: overdrive_core::vm::config::VsockPort::new(50_001),
        };
        io.queue_connection(key, 0, &[]).expect("queue the test beacon connection");
        assert!(io.guest_close(key), "the test guest closes its beacon side");
        let (socket, accepted) = overdrive_core::vm::beacon::BeaconIo::accept(&*io)
            .await
            .expect("accept the test beacon connection");
        assert_eq!(accepted, key);
        let io: Arc<dyn overdrive_core::vm::beacon::BeaconIo> = io;
        let (beacon, line_rx) = BeaconWriter::spawn(
            io,
            socket,
            Arc::new(vmm),
            VmControl { pid: 0, api_socket: PathBuf::new() },
            AllocationId::new("beacon-writer-test").expect("valid test allocation"),
            Arc::new(crate::GuestListenerBoard::new()),
        );
        let witness = Arc::downgrade(&beacon);
        (beacon, witness, line_rx)
    }

    /// CONTRACT_SHAPE: bounded-change.
    #[expect(
        clippy::doc_markdown,
        clippy::too_many_lines,
        reason = "bounded ownership regression retains its complete session proof"
    )]
    #[tokio::test]
    async fn claim_guard_requires_the_originating_live_session_and_preserves_other_entries() {
        let alloc = AllocationId::new("claim-session").expect("valid allocation");

        // Starting is still Held for supervision, but an exit watcher may
        // claim only a Live entry carrying its own accepted-session writer.
        let (starting_beacon, starting_witness, _starting_lines) = test_beacon_writer().await;
        let starting_live = Arc::new(Mutex::new(BTreeMap::from([(
            alloc.clone(),
            VmSupervision::Starting(watch::channel(None).0),
        )])));
        let mut starting_guard =
            ClaimGuard::new(alloc.clone(), Arc::clone(&starting_live), starting_witness);
        assert!(starting_guard.try_begin_ending().is_none());
        drop(starting_guard);
        {
            let starting_map = starting_live.lock();
            assert_eq!(starting_map.len(), 1);
            assert!(matches!(starting_map.get(&alloc), Some(VmSupervision::Starting(_))));
            drop(starting_map);
        }
        drop(starting_beacon);

        // A pre-beacon Live entry is not an accepted session and remains
        // unchanged when this watcher refuses it.
        let (pre_beacon, pre_beacon_witness, _pre_beacon_lines) = test_beacon_writer().await;
        let pre_beacon_live = Arc::new(Mutex::new(BTreeMap::from([(
            alloc.clone(),
            VmSupervision::Live(LiveVm {
                control: VmControl { pid: 0, api_socket: PathBuf::new() },
                beacon: None,
                pending_exec: None,
                scope: CgroupPath::for_alloc(&alloc),
                run_dir: VmRunDir::for_alloc(Path::new("/tmp"), &alloc),
                rootfs: RootfsPlan::for_alloc(
                    PathBuf::from("/tmp/rootfs"),
                    0,
                    &alloc,
                    Path::new("/tmp"),
                    Path::new("/tmp"),
                ),
                gate_sender: None,
                end: tokio::sync::watch::channel(None).0,
            }),
        )])));
        let mut pre_beacon_guard =
            ClaimGuard::new(alloc.clone(), Arc::clone(&pre_beacon_live), pre_beacon_witness);
        assert!(pre_beacon_guard.try_begin_ending().is_none());
        drop(pre_beacon_guard);
        {
            let pre_beacon_map = pre_beacon_live.lock();
            assert_eq!(pre_beacon_map.len(), 1);
            assert!(matches!(
                pre_beacon_map.get(&alloc),
                Some(VmSupervision::Live(LiveVm { beacon: None, .. }))
            ));
            drop(pre_beacon_map);
        }
        drop(pre_beacon);

        // A different accepted session occupying the same allocation key is
        // not this watcher's claim and must survive both refusal and Drop.
        let (watcher_beacon, watcher_witness, _watcher_lines) = test_beacon_writer().await;
        let (replacement_beacon, replacement_witness, _replacement_lines) =
            test_beacon_writer().await;
        let replacement_live = Arc::new(Mutex::new(BTreeMap::from([(
            alloc.clone(),
            VmSupervision::Live(LiveVm {
                control: VmControl { pid: 0, api_socket: PathBuf::new() },
                beacon: Some(Arc::clone(&replacement_beacon)),
                pending_exec: None,
                scope: CgroupPath::for_alloc(&alloc),
                run_dir: VmRunDir::for_alloc(Path::new("/tmp"), &alloc),
                rootfs: RootfsPlan::for_alloc(
                    PathBuf::from("/tmp/rootfs"),
                    0,
                    &alloc,
                    Path::new("/tmp"),
                    Path::new("/tmp"),
                ),
                gate_sender: None,
                end: tokio::sync::watch::channel(None).0,
            }),
        )])));
        let mut replacement_guard =
            ClaimGuard::new(alloc.clone(), Arc::clone(&replacement_live), watcher_witness);
        assert!(replacement_guard.try_begin_ending().is_none());
        drop(replacement_guard);
        {
            let replacement_map = replacement_live.lock();
            assert_eq!(replacement_map.len(), 1);
            assert!(matches!(
                replacement_map.get(&alloc),
                Some(VmSupervision::Live(LiveVm { beacon: Some(beacon), .. }))
                    if Arc::ptr_eq(beacon, &replacement_beacon)
            ));
            drop(replacement_map);
        }
        drop(watcher_beacon);
        drop(replacement_witness);

        // A matching accepted session transitions exactly once to
        // EndingInFlight; the guard's Drop then leaves that terminal-pending
        // state intact.
        let (original_beacon, original_witness, _original_lines) = test_beacon_writer().await;
        let original_live = Arc::new(Mutex::new(BTreeMap::from([(
            alloc.clone(),
            VmSupervision::Live(LiveVm {
                control: VmControl { pid: 0, api_socket: PathBuf::new() },
                beacon: Some(Arc::clone(&original_beacon)),
                pending_exec: None,
                scope: CgroupPath::for_alloc(&alloc),
                run_dir: VmRunDir::for_alloc(Path::new("/tmp"), &alloc),
                rootfs: RootfsPlan::for_alloc(
                    PathBuf::from("/tmp/rootfs"),
                    0,
                    &alloc,
                    Path::new("/tmp"),
                    Path::new("/tmp"),
                ),
                gate_sender: None,
                end: tokio::sync::watch::channel(None).0,
            }),
        )])));
        let mut original_guard =
            ClaimGuard::new(alloc.clone(), Arc::clone(&original_live), original_witness);
        assert!(original_guard.try_begin_ending().is_some());
        {
            let ending_map = original_live.lock();
            assert_eq!(ending_map.len(), 1);
            assert!(matches!(ending_map.get(&alloc), Some(VmSupervision::EndingInFlight)));
            drop(ending_map);
        }
        drop(original_guard);

        // EndingInFlight and an absent allocation are exact no-ops for a
        // late watcher and its failed-claim Drop.
        let (ending_beacon, ending_witness, _ending_lines) = test_beacon_writer().await;
        let ending_live =
            Arc::new(Mutex::new(BTreeMap::from([(alloc.clone(), VmSupervision::EndingInFlight)])));
        let mut ending_guard =
            ClaimGuard::new(alloc.clone(), Arc::clone(&ending_live), ending_witness);
        assert!(ending_guard.try_begin_ending().is_none());
        drop(ending_guard);
        {
            let ending_map = ending_live.lock();
            assert_eq!(ending_map.len(), 1);
            assert!(matches!(ending_map.get(&alloc), Some(VmSupervision::EndingInFlight)));
            drop(ending_map);
        }
        drop(ending_beacon);

        let (absent_beacon, absent_witness, _absent_lines) = test_beacon_writer().await;
        let absent_live = Arc::new(Mutex::new(BTreeMap::new()));
        let mut absent_guard = ClaimGuard::new(alloc, absent_live.clone(), absent_witness);
        assert!(absent_guard.try_begin_ending().is_none());
        drop(absent_guard);
        assert!(absent_live.lock().is_empty());
        drop(absent_beacon);
    }
}
