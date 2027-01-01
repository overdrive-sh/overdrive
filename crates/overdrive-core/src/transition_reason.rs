// `TransitionReason` is the load-bearing single-source-of-truth enum from
// ADR-0032 §3 / ADR-0033 §1. Both the streaming `LifecycleEvent`
// surface and the snapshot `AllocStatusRowBody.last_transition.reason`
// surface serialise the SAME variant; byte-equality across surfaces is a
// structural property guaranteed by the type system, not by discipline.
//
// Variant taxonomy (ADR-0032 §3 amended 2026-04-30, cause-class refactor):
// the enum carries TWO classes of variant:
//
//   1. **Progress markers** — payload-less, name the lifecycle phase
//      (`Scheduling`, `Starting`, `Started`, `BackoffPending`, `Stopped`).
//      Emitted on healthy progress.
//
//   2. **Cause-class failure variants** — typed payloads naming the
//      structured cause (`VmKernelNotFound { path }`,
//      `VmRootfsNotFound { path }`, etc.). Emitted on failure
//      transitions; the payload IS the cause-specific data the operator
//      needs and a free-form `detail: String` cannot encode without
//      stringly-typing.
//
// The enum is NOT `Copy` (cause-class variants carry `String` /
// non-`Copy` payloads) and NOT `Hash` (same reason). Consumers that
// previously relied on `Copy` either clone (cheap for progress markers,
// owned-data for cause variants) or take by reference. The action shim
// is the single writer of `AllocStatusRow.reason` (cf. ADR-0023); the
// reconciler emits the variant on `Action::*` payloads at action emit
// time.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::byte_size::ByteSize;
use crate::cpu_quantity::CpuQuantity;
use crate::traits::driver::{
    ConfinementControl, DriverStartClass, DriverStartFailure, VmStartFailure,
};
use crate::traits::observation_store::{AllocState, AllocStatusRow};
use crate::volume::VolumeUnavailableCause;

/// Structured reason for a lifecycle transition.
///
/// Phase 1 variants per ADR-0032 §3 (additive going forward — `#[non_exhaustive]`).
/// `#[serde(tag = "kind", content = "data", rename_all = "snake_case")]`
/// gives a self-describing wire shape: `{"kind": "vm_kernel_not_found",
/// "data": {"path": "/boot/vmlinux"}}` for cause-class variants;
/// `{"kind": "scheduling"}` for progress markers (serde elides the empty
/// `data` for unit variants by default).
///
/// | Variant | Class | Emitted by | Phase 1 emit? |
/// |---|---|---|---|
/// | `Scheduling` | progress | reconciler — placement decided, action emitted | yes |
/// | `Starting` | progress | reconciler — driver invocation underway | yes |
/// | `Started` | progress | VM driver — driver returned `Ok(handle)` | yes |
/// | `BackoffPending { attempt }` | progress | reconciler — holding off restart | yes |
/// | `Stopped { by }` | progress | reconciler — observed terminal stop | yes |
/// | `DriverInternalError { detail }` | cause | driver — uncategorised failure | yes |
/// | `RestartBudgetExhausted { attempts, last_cause_summary }` | cause | reconciler — restart budget hit | yes |
/// | `Cancelled { by }` | cause | reconciler — operator stop intent observed | yes |
/// | `NoCapacity { requested, free }` | cause | reconciler — scheduler returned `NoCapacity` | NO — emit site is GH #261 |
/// | `WorkloadCrashedImmediately { exit_code, signal, stderr_tail }` | cause | VM driver — post-start exit-code observation | yes |
/// | `MtlsInterceptInstallFailed { stage, detail }` | cause | action shim — per-alloc mTLS intercept install failed fail-closed | yes |
/// | `WorkloadNetnsProvisionFailed { stage, detail }` | cause | action shim — per-workload netns/veth provision failed fail-closed | yes |
/// | `VmOutOfMemory { limit_bytes, oom_kill_count }` | cause | VM exit observer — post-mortem `memory.events` read; the action shim's fail-closed guest-network activation path (the same read, carried by the end read) | yes |
/// | `VmKernelNotFound { path }` | cause | `VmDriver` — per-allocation kernel preflight | yes |
/// | `VmRootfsNotFound { path }` | cause | `VmDriver` — per-allocation rootfs preflight | yes |
/// | `VmHypervisorAbsent { searched }` | cause | `VmDriver` — `VmmError::HypervisorAbsent` join | yes |
/// | `VmBootDeadlineExceeded { deadline_ms, console_tail }` | cause | `VmDriver` — boot-race deadline arm | yes |
/// | `VmKernelFormatUnsupported { path, arch, detail }` | cause | `VmDriver` — `KernelImage::validate` rejection | yes |
/// | `VmConfinementUnavailable { control, detail }` | cause | `VmDriver` — `VmmError::ConfinementUnavailable` join | NO — Slice 03 |
/// | `VmGuestExitUnreported { vmm_exit_code, vmm_signal }` | cause | `VmDriver` — boot-race VMM-exit arm; the action shim's guest-network activation failure | yes |
/// | `VmGuestCommandDispatchFailed { detail }` | cause | `VmDriver` — post-READY `EXEC` write failure | yes |
/// | `VmVolumeUnavailable { cause }` | cause | `TransitionReason::from(&DriverStartFailure)` maps a `VmStartFailure::VolumeUnavailable` start failure | NO — no driver constructs that failure yet |
/// | `LaunchSuperseded` | progress | action shim — a launch superseded by a stop, a restart or node shutdown (ADR-0355) | NO — emit site is a later step |
/// | `LaunchLostWithControlPlane` | progress | boot reclamation — a `Pending` row left by a lost control plane (ADR-0355) | NO — emit site is a later step |
/// | `VmNestedNotOffered` | cause | `VmDriver` — an opted-in launch on a node whose configuration does not declare nested virtualization (ADR-0371) | yes |
/// | `VmGuestExitedBeforeCommand { guest_exit_code }` | cause | action shim — fail-closed guest-network activation path, when the guest reported an exit before its command was released | yes |
///
/// **Phase 2 emit-deferred variants**: `NoCapacity` is deferred until
/// capacity accounting exists, and until 2026-08-11
/// this table claimed it was emitted. It is not: nothing in production
/// constructs `TransitionReason::NoCapacity` — only two acceptance tests do
/// (`alloc_status_row_archive_roundtrip`, `alloc_status_snapshot`). The
/// scheduler's `PlacementError::NoCapacity` **is** constructed
/// (`scheduler.rs`), and being a same-named variant on a different enum is
/// what let the false claim stand: a grep for `NoCapacity` appears to
/// confirm it. Emitting this variant needs real node capacity and
/// cross-workload accounting to exist first — GH #261.
/// `WorkloadCrashedImmediately` is emitted by the VM exit observer when a
/// guest produces `ExitKind::Crashed`; the
/// `ExitObserver` maps that to this variant directly.
///
/// **Cause-class payloads carry typed cause-specific data**, NOT a
/// free-form `detail: String`. The previous state-class shape relied on
/// `AllocStatusRow.detail: Option<String>` to encode the cause, which
/// stringly-typed every renderer and forced re-parsing on every read.
/// The cause-class refactor moves that data into the type system. The
/// `detail` field on the row remains for verbatim driver text the
/// payload does not capture (e.g. the raw `errno`-decorated message
/// from `std::io::Error::Display`).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TransitionReason {
    // -----------------------------------------------------------------
    // Progress markers (payload-less or minimal payload)
    // -----------------------------------------------------------------
    /// Reconciler picked a placement; action was emitted.
    Scheduling,
    /// Driver invocation underway.
    Starting,
    /// Driver returned `Ok(handle)`.
    Started,
    /// Reconciler holding off restart per backoff window.
    /// `attempt` is the 1-indexed retry number that will fire when the
    /// backoff elapses (matches `WorkloadLifecycleView::restart_counts + 1`).
    BackoffPending { attempt: u32 },
    /// Reconciler observed terminal stop. `by` carries who initiated:
    /// `"operator"` for explicit stop intent, `"reconciler"` for
    /// converged terminal state.
    Stopped { by: StoppedBy },

    // -----------------------------------------------------------------
    // Cause-class failure variants.
    // -----------------------------------------------------------------
    /// Driver returned an uncategorised failure that did not fit any
    /// of the more specific cause variants. Falls back on the verbatim
    /// driver `Display` text in `detail`. Operators seeing this variant
    /// have a signal to file an issue — the driver should grow a more
    /// specific variant.
    DriverInternalError { detail: String },
    /// Reconciler hit restart budget; will not emit further restart
    /// actions for this alloc id. `last_cause_summary` carries the
    /// `human_readable()` rendering of the most recent failure cause-
    /// variant the reconciler observed, so the operator sees both
    /// "we gave up" and "this is what kept failing" in one transition.
    /// `attempts` is the count of attempts made (= the budget max in
    /// Phase 1, hard-coded to 5).
    ///
    /// **Why `String` and not `Box<TransitionReason>`**: rkyv's
    /// `Archive` derive cannot resolve a recursive enum — the
    /// archived-size computation overflows. The reconciler renders the
    /// prior cause via `human_readable()` at observe time; the
    /// rendered prose IS the auditable artifact, and the structured
    /// per-attempt history (cause-of-each-attempt) lives in the
    /// reconciler's private libSQL view (`NextView`), not on the wire.
    /// The wire only carries the terminal "we gave up because of X"
    /// summary.
    RestartBudgetExhausted { attempts: u32, last_cause_summary: String },
    /// Operator submitted a stop intent and the reconciler converged
    /// the allocation to the terminal state in response.
    /// `by` distinguishes operator stop from cluster-driven stop
    /// (e.g. node drain — Phase 2+).
    Cancelled { by: CancelledBy },
    /// Scheduler returned `NoCapacity`. Carries the requested vs free
    /// resource envelope at the time of the placement attempt; the
    /// previous string-formatted "requested X / free Y" diagnostic
    /// becomes typed structured data.
    NoCapacity { requested: ResourceEnvelope, free: ResourceEnvelope },

    // -----------------------------------------------------------------
    // Cause-class failure variants.
    // -----------------------------------------------------------------
    /// Workload exited with a non-zero status or signal within the
    /// post-start settle window. Emitted by the `ExitObserver` when
    /// `ExitKind::Crashed` is received from the VM driver — that is exactly
    /// how `ExitKind::Crashed` is produced. The `exit_code` field
    /// carries the process exit status (`None` for signal-only exits);
    /// `signal` carries the signal number cast to `u8` (`None` when
    /// absent); `stderr_tail` carries the last few lines of stderr
    /// captured by the driver's ring buffer.
    WorkloadCrashedImmediately {
        exit_code: Option<i32>,
        signal: Option<u8>,
        stderr_tail: Option<String>,
    },
    /// The per-alloc transparent-mTLS intercept could not be installed, so the
    /// alloc is failed fail-closed rather than run with cleartext (D-MTLS-18).
    /// `stage` is one of `"outbound_attach"`, `"leg_f_bind"`,
    /// `"leg_c_transparent_listener"`, `"inbound_tproxy"` — the install step
    /// that failed; `detail` is the verbatim `Display` of the underlying
    /// `MtlsInterceptInstallError` (which names the privilege / kernel-feature
    /// remediation an operator acts on). The `stage` is a `String` carrying a
    /// closed vocabulary, NOT a sub-enum.
    MtlsInterceptInstallFailed { stage: String, detail: String },
    /// The alloc's guest network could NOT be provisioned or activated, so the
    /// alloc is failed fail-closed rather than spawned without its network
    /// (transparent-mtls-enrollment D-TME-12 / AC14, Path A / ADR-0071). Unlike
    /// `MtlsInterceptInstallFailed` — which supersedes an already-`Running` row
    /// when the post-spawn intercept install fails — this fires at the
    /// PRE-`Running` provision seam (the provision precedes `Driver::start`), so
    /// the alloc never reached Running and a persistent provision failure
    /// drives the alloc to `Failed` instead of looping `Pending` forever.
    /// `stage` is one of `"guest_network"` (the pool assignment or provision
    /// failed) or `"guest_network_activate"` (forwarding activation failed
    /// after the driver reached `Running`); `detail` is the verbatim `Display`
    /// of the underlying guest-network error. Mirrors the
    /// `MtlsInterceptInstallFailed { stage, detail }` cause-class shape — `stage`
    /// is a `String` carrying a closed vocabulary, NOT a sub-enum.
    WorkloadNetnsProvisionFailed { stage: String, detail: String },
    /// A VM allocation's cgroup scope was OOM-killed at any point while the
    /// VMM ran, including before the guest command was released — diagnosed
    /// from a post-mortem `memory.events` `oom_kill` read (ADR-0082 §D8,
    /// the D-3 fold-in; ADR-0083 §D5 row 13). `limit_bytes` is the
    /// `memory.max` ceiling the VM was confined to
    /// (`MemoryPlan::cgroup_max_bytes()`); `oom_kill_count` is the
    /// observed kernel counter at read time. Emitted by the exit
    /// observer's `classify()` precedence check, checked ahead of the
    /// default `WorkloadCrashedImmediately` mapping for the SAME
    /// `ExitKind::Crashed` case — never for `ExitKind::CleanExit`.
    /// The action shim's fail-closed guest-network activation path writes it
    /// from the same read, carried by the driver's end observation.
    /// `StoppedBy` disposition is `Process`, same as any other crash;
    /// **not** `PlatformReclaimed` (DD-1's third ending class is about
    /// the platform losing supervision, never about *why* a supervised
    /// VM died) — so `VmOutOfMemory` consumes restart budget exactly as
    /// any other crash does, no exemption.
    ///
    /// **Additive position**: appended after `WorkloadNetnsProvisionFailed`
    /// to keep every pre-existing rkyv discriminant stable — the same
    /// discipline `StoppedBy` states verbatim at `:237-241`. VM exits
    /// without OOM facts fall through unchanged to
    /// `WorkloadCrashedImmediately`.
    VmOutOfMemory { limit_bytes: u64, oom_kill_count: u64 },

    // -----------------------------------------------------------------
    // VM start-time cause classes (ADR-0083 §D5 rows 1-12 and 15).
    //
    // **Additive position**: appended after `VmOutOfMemory` to keep every
    // pre-existing rkyv discriminant stable, per this enum's own
    // additive-position discipline. Row 15 therefore sits physically
    // after the mid-run rows 13/14 despite being a start-time cause.
    //
    // Every variant below is reachable ONLY through the total, pure
    // `From<&DriverStartFailure>` conversion — the action shim performs no
    // parsing, prefix matching, or path extraction to select one.
    // -----------------------------------------------------------------
    /// The configured guest kernel was absent when this allocation
    /// started. Distinct from `VmRootfsNotFound`: they name different
    /// artifacts and never share a variant.
    VmKernelNotFound { path: String },
    /// The configured rootfs master was absent when this allocation
    /// started. `path` is the exact configured master path.
    VmRootfsNotFound { path: String },
    /// No hypervisor binary was found; `searched` names every path tried.
    VmHypervisorAbsent { searched: Vec<String> },
    /// The guest never signalled READY within `deadline_ms`.
    /// `console_tail` is the live capture snapshot taken at the moment the
    /// deadline fired — never text derived from the timeout itself.
    VmBootDeadlineExceeded { deadline_ms: u64, console_tail: Option<String> },
    /// The configured kernel exists but is not loadable on this arch.
    /// `detail` is the validator's own stable format diagnosis, so the
    /// operator never reads the hypervisor's misleading size-cap wording.
    VmKernelFormatUnsupported { path: String, arch: String, detail: String },
    /// The host could not supply one confinement control.
    VmConfinementUnavailable { control: ConfinementControl, detail: String },
    /// The hypervisor process ended before the guest reported an exit
    /// (before READY, or after READY and before the guest command was
    /// released). Emitted by `VmDriver`'s boot-race arm and by the action
    /// shim's guest-network activation failure. The hypervisor's own stderr
    /// stays in the row's verbatim `detail`.
    VmGuestExitUnreported { vmm_exit_code: Option<i32>, vmm_signal: Option<u8> },
    /// READY arrived but the guest command could not be delivered before
    /// the allocation reached Running.
    VmGuestCommandDispatchFailed { detail: String },
    /// The workload's volume could not be attached (ADR-0317, ADR-0318).
    VmVolumeUnavailable { cause: VolumeUnavailableCause },
    /// A launch ended before it ran because a stop, a restart or node
    /// shutdown superseded it (ADR-0355). Not a start failure.
    LaunchSuperseded,
    /// A launch ended before it ran because the control plane that began it
    /// was lost (ADR-0355). Not a start failure.
    LaunchLostWithControlPlane,
    /// The workload opted into nested virtualization but the node's
    /// configuration does not declare `[node] nested_virtualization`
    /// (ADR-0371).
    VmNestedNotOffered,
    /// The guest reported an exit before its workload command was released,
    /// and the VMM ended. No workload ran. `guest_exit_code` is the status on
    /// the guest's own `EXIT <status>` line (0 included): guest-chosen and
    /// untrusted; `overdrive-init` never sends it before EXEC, so only a
    /// hostile guest produces this reason.
    VmGuestExitedBeforeCommand { guest_exit_code: i32 },
}

/// The reasons a stop can intend (feature `restart-history-across-replacement`, feature-delta
/// section 3.7.3, R38): a stop whose row ends `Terminated`. It admits only the variants of
/// [`TransitionReason`] that are not failures and that a destroyer can intend; the four progress
/// markers and `LaunchLostWithControlPlane` (written only by boot's closer when no intent stands)
/// are excluded, so a stop that is a failure is unrepresentable.
///
/// SCAFFOLD (restart-history-across-replacement): the type and its conversion are the pinned shape.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum StopReason {
    /// The row's reason is [`TransitionReason::Stopped`] with this stopper.
    Stopped {
        /// Who stopped the allocation.
        by: StoppedBy,
    },
    /// The row's reason is [`TransitionReason::LaunchSuperseded`].
    LaunchSuperseded,
}

impl From<StopReason> for TransitionReason {
    fn from(reason: StopReason) -> Self {
        match reason {
            StopReason::Stopped { by } => Self::Stopped { by },
            StopReason::LaunchSuperseded => Self::LaunchSuperseded,
        }
    }
}

/// The reasons a failing launch site, a fail-closed helper or `EndLaunch` can intend (feature
/// `restart-history-across-replacement`, feature-delta section 3.7.3, R38): a failure whose row
/// ends `Failed`. The payload fields are those of the same-named [`TransitionReason`] variants.
/// Excluded: `RestartBudgetExhausted`, `Cancelled`, `NoCapacity`, `WorkloadCrashedImmediately` and
/// `ExecutionLost`, so a failure that is a stop is unrepresentable.
///
/// SCAFFOLD (restart-history-across-replacement): the type is the pinned shape. Its conversion maps
/// `LaunchDispositionLost` to a `DriverInternalError`, which is semantically wrong on purpose:
/// `TransitionReason::LaunchDispositionLost` is an in-place change of the persisted, wire-visible
/// enum that DELIVER makes with the row layout.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum FailureReason {
    /// See [`TransitionReason::DriverInternalError`].
    DriverInternalError {
        /// Verbatim driver text.
        detail: String,
    },
    /// See [`TransitionReason::MtlsInterceptInstallFailed`].
    MtlsInterceptInstallFailed {
        /// The failing install stage.
        stage: String,
        /// Verbatim detail.
        detail: String,
    },
    /// See [`TransitionReason::WorkloadNetnsProvisionFailed`].
    WorkloadNetnsProvisionFailed {
        /// The failing provision stage.
        stage: String,
        /// Verbatim detail.
        detail: String,
    },
    /// See [`TransitionReason::VmOutOfMemory`].
    VmOutOfMemory {
        /// The memory limit in bytes.
        limit_bytes: u64,
        /// The OOM kill count.
        oom_kill_count: u64,
    },
    /// See [`TransitionReason::VmKernelNotFound`].
    VmKernelNotFound {
        /// The missing kernel path.
        path: String,
    },
    /// See [`TransitionReason::VmRootfsNotFound`].
    VmRootfsNotFound {
        /// The missing rootfs path.
        path: String,
    },
    /// See [`TransitionReason::VmHypervisorAbsent`].
    VmHypervisorAbsent {
        /// The searched locations.
        searched: Vec<String>,
    },
    /// See [`TransitionReason::VmBootDeadlineExceeded`].
    VmBootDeadlineExceeded {
        /// The boot deadline in milliseconds.
        deadline_ms: u64,
        /// The console tail, when captured.
        console_tail: Option<String>,
    },
    /// See [`TransitionReason::VmKernelFormatUnsupported`].
    VmKernelFormatUnsupported {
        /// The kernel path.
        path: String,
        /// The kernel's architecture.
        arch: String,
        /// Verbatim detail.
        detail: String,
    },
    /// See [`TransitionReason::VmConfinementUnavailable`].
    VmConfinementUnavailable {
        /// The unavailable control.
        control: ConfinementControl,
        /// Verbatim detail.
        detail: String,
    },
    /// See [`TransitionReason::VmGuestExitUnreported`].
    VmGuestExitUnreported {
        /// The VMM's exit code.
        vmm_exit_code: Option<i32>,
        /// The VMM's terminating signal.
        vmm_signal: Option<u8>,
    },
    /// See [`TransitionReason::VmGuestCommandDispatchFailed`].
    VmGuestCommandDispatchFailed {
        /// Verbatim detail.
        detail: String,
    },
    /// See [`TransitionReason::VmVolumeUnavailable`].
    VmVolumeUnavailable {
        /// Why the volume is unavailable.
        cause: VolumeUnavailableCause,
    },
    /// See [`TransitionReason::VmNestedNotOffered`].
    VmNestedNotOffered,
    /// See [`TransitionReason::VmGuestExitedBeforeCommand`].
    VmGuestExitedBeforeCommand {
        /// The guest's own exit status.
        guest_exit_code: i32,
    },
    /// The launch's disposition was lost: a `Running` write failed, or no site end could be
    /// recorded (feature-delta section 3.4a).
    LaunchDispositionLost,
}

impl From<FailureReason> for TransitionReason {
    fn from(reason: FailureReason) -> Self {
        match reason {
            FailureReason::DriverInternalError { detail } => Self::DriverInternalError { detail },
            FailureReason::MtlsInterceptInstallFailed { stage, detail } => {
                Self::MtlsInterceptInstallFailed { stage, detail }
            }
            FailureReason::WorkloadNetnsProvisionFailed { stage, detail } => {
                Self::WorkloadNetnsProvisionFailed { stage, detail }
            }
            FailureReason::VmOutOfMemory { limit_bytes, oom_kill_count } => {
                Self::VmOutOfMemory { limit_bytes, oom_kill_count }
            }
            FailureReason::VmKernelNotFound { path } => Self::VmKernelNotFound { path },
            FailureReason::VmRootfsNotFound { path } => Self::VmRootfsNotFound { path },
            FailureReason::VmHypervisorAbsent { searched } => Self::VmHypervisorAbsent { searched },
            FailureReason::VmBootDeadlineExceeded { deadline_ms, console_tail } => {
                Self::VmBootDeadlineExceeded { deadline_ms, console_tail }
            }
            FailureReason::VmKernelFormatUnsupported { path, arch, detail } => {
                Self::VmKernelFormatUnsupported { path, arch, detail }
            }
            FailureReason::VmConfinementUnavailable { control, detail } => {
                Self::VmConfinementUnavailable { control, detail }
            }
            FailureReason::VmGuestExitUnreported { vmm_exit_code, vmm_signal } => {
                Self::VmGuestExitUnreported { vmm_exit_code, vmm_signal }
            }
            FailureReason::VmGuestCommandDispatchFailed { detail } => {
                Self::VmGuestCommandDispatchFailed { detail }
            }
            FailureReason::VmVolumeUnavailable { cause } => Self::VmVolumeUnavailable { cause },
            FailureReason::VmNestedNotOffered => Self::VmNestedNotOffered,
            FailureReason::VmGuestExitedBeforeCommand { guest_exit_code } => {
                Self::VmGuestExitedBeforeCommand { guest_exit_code }
            }
            // SCAFFOLD (restart-history-across-replacement): semantically wrong on purpose;
            // DELIVER maps this to `TransitionReason::LaunchDispositionLost`, which it adds to the
            // persisted and wire-visible enum in place.
            FailureReason::LaunchDispositionLost => {
                Self::DriverInternalError { detail: "SCAFFOLD: launch disposition lost".to_owned() }
            }
        }
    }
}

/// The total, pure driver-start conversion (ADR-0032 §4, ADR-0083 §D5).
///
/// This is the ONLY driver-start path into [`TransitionReason`]. It is
/// exhaustive over the closed `DriverStartClass` / `VmStartFailure` variant
/// set, so adding a class without extending this
/// conversion fails at COMPILE time rather than silently degrading an
/// operator's diagnosis to the unknown fallback.
///
/// Two properties this impl exists to guarantee:
///
/// 1. **Wording independence.** Only `failure.class` selects the variant.
///    `failure.detail` is copied into the unknown fallback and nowhere
///    else, so changing a driver's diagnostic prose can never change the
///    operator-visible cause.
/// 2. **VM classification.** Every VM classification maps directly to its
///    typed `TransitionReason` payload without reparsing diagnostic text.
impl From<&DriverStartFailure> for TransitionReason {
    fn from(failure: &DriverStartFailure) -> Self {
        match &failure.class {
            DriverStartClass::Vm(vm) => match vm {
                VmStartFailure::AllocationAlreadyOwned { alloc } => Self::DriverInternalError {
                    detail: format!("allocation {alloc} already has an active VM owner"),
                },
                VmStartFailure::KernelNotFound { path } => {
                    Self::VmKernelNotFound { path: path.clone() }
                }
                VmStartFailure::RootfsNotFound { path } => {
                    Self::VmRootfsNotFound { path: path.clone() }
                }
                VmStartFailure::HypervisorAbsent { searched } => {
                    Self::VmHypervisorAbsent { searched: searched.clone() }
                }
                VmStartFailure::BootDeadlineExceeded { deadline_ms, console_tail } => {
                    Self::VmBootDeadlineExceeded {
                        deadline_ms: *deadline_ms,
                        console_tail: console_tail.clone(),
                    }
                }
                VmStartFailure::KernelFormatUnsupported { path, arch, detail } => {
                    Self::VmKernelFormatUnsupported {
                        path: path.clone(),
                        arch: arch.clone(),
                        detail: detail.clone(),
                    }
                }
                VmStartFailure::ConfinementUnavailable { control, detail } => {
                    Self::VmConfinementUnavailable { control: *control, detail: detail.clone() }
                }
                VmStartFailure::GuestExitUnreported { vmm_exit_code, vmm_signal } => {
                    Self::VmGuestExitUnreported {
                        vmm_exit_code: *vmm_exit_code,
                        vmm_signal: *vmm_signal,
                    }
                }
                VmStartFailure::GuestCommandDispatchFailed { detail } => {
                    Self::VmGuestCommandDispatchFailed { detail: detail.clone() }
                }
                VmStartFailure::VolumeUnavailable { cause } => {
                    Self::VmVolumeUnavailable { cause: cause.clone() }
                }
                VmStartFailure::NestedNotOffered => Self::VmNestedNotOffered,
            },
            // The ONLY unknown fallback, for both an unmapped driver and
            // an unmapped VMM failure. Carries the diagnostic verbatim.
            DriverStartClass::Unclassified { .. } => {
                Self::DriverInternalError { detail: failure.detail.clone() }
            }
        }
    }
}

/// Operator wording for a volume-unavailable cause: the volume, the cause and the remedy.
///
/// The appliance has no SSH and no operator shell, so every remedy is an action the operator can
/// take from outside the node: re-provision it, change the declared size, or stop a workload.
fn volume_unavailable_wording(cause: &VolumeUnavailableCause) -> String {
    match cause {
        VolumeUnavailableCause::PoolAbsent => "VM volume unavailable: this node has no volume pool; \
             re-provision this node with a volume pool, or deploy to a node that has one"
            .to_owned(),
        VolumeUnavailableCause::InsufficientSpace { needed, free } => format!(
            "VM volume unavailable: the volume needs {needed} but the pool has only {free} free; \
             declare a smaller size, no larger than the free space, or re-provision this node with a larger pool",
        ),
        VolumeUnavailableCause::PoolCommandFailed { operation } => format!(
            "VM volume unavailable: the {} operation on the volume failed; \
             the start is retried under the restart budget, and if it keeps failing \
             re-provision this node",
            operation.as_str(),
        ),
        VolumeUnavailableCause::Held => "VM volume unavailable: the volume is still held by another launch past the wait bound; \
             stop the workload holding the volume with `overdrive job stop`, then redeploy"
            .to_owned(),
    }
}

/// Initiator of a `Stopped` transition.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StoppedBy {
    /// Operator submitted explicit stop intent.
    Operator,
    /// Reconciler converged the allocation to a terminal state (the
    /// reconciler actioned a stop, not the process itself).
    Reconciler,
    /// The workload process exited naturally (clean exit with no stop
    /// intent from the operator or reconciler).
    ///
    /// **Additive position**: variants are append-only to preserve
    /// pre-existing rkyv discriminants (`Operator=0`, `Reconciler=1`,
    /// `Process=2`). New variants land at the tail of the
    /// discriminant space; existing archived rows decode unchanged.
    Process,
    /// The system garbage-collected an allocation whose desired
    /// intent disappeared (per ADR-0037 Amendment 2026-05-14;
    /// `workload-gc-absent-stale-allocs`). Distinct from
    /// [`Self::Reconciler`] (which represents an explicit
    /// reconciler-actioned stop with desired intent still present)
    /// — `SystemGc` records that the allocation was withdrawn
    /// because no operator intent referenced it any longer.
    ///
    /// Appended after `Process` to keep the pre-existing rkyv
    /// discriminants stable. This variant takes discriminant `3`.
    /// Existing archived rows decode unchanged.
    SystemGc,
    /// The platform (a `VmReclamation` reclamation tick) authored this
    /// allocation's ending — DD-1's third Ending Class, Platform
    /// Reclamation. Distinct from every other variant: the workload's
    /// intent still stands (the platform owes a replacement) rather
    /// than the workload itself having failed or an operator/reconciler
    /// having stopped it deliberately. The FIRST real producer is
    /// `action_shim::reclamation::execute_reclaim_allocation`
    /// (`brief.md` §105a.5, ADR-0083 §D7, GH #42); this disposition is
    /// otherwise a *constant* on that executor's terminal-row write —
    /// never caller-supplied (DD-5).
    ///
    /// Appended after `SystemGc` (discriminant `4`) to keep every
    /// pre-existing rkyv discriminant stable, per this enum's own
    /// additive-position discipline stated above. Existing archived
    /// rows decode unchanged.
    PlatformReclaimed,
    /// A liveness probe (via `ServiceLifecycle`) terminated this
    /// instance; the workload's intent still stands and
    /// `WorkloadLifecycle` restarts it under its single restart budget
    /// (ADR-0087 D3). Restartable — NOT an intentional stop (so
    /// `is_intentionally_stopped` never matches it) — and crash-class,
    /// NOT platform-reclaim (so `is_platform_reclaimed` reads `false`
    /// for it and a liveness kill consumes restart budget exactly as a
    /// crash does).
    ///
    /// The `ServiceLifecycle` reconciler emits
    /// `StopAllocation { terminal: Stopped { by: LivenessProbe } }`; the
    /// termination IS the signal (kubelet: a liveness kill restarts the
    /// container under the same `restartPolicy` + backoff). The cause
    /// travels on the shared observed `AllocStatusRow.terminal`, never
    /// in memory or a cross-reconciler read.
    ///
    /// Appended after `PlatformReclaimed` (discriminant `5`) to keep
    /// every pre-existing rkyv discriminant stable, per this enum's own
    /// additive-position discipline. A fieldless tail variant adds no
    /// layout size, so existing archived rows decode unchanged.
    LivenessProbe,
    /// A startup-probe failure (detected by `ServiceLifecycle`) stopped
    /// this instance; the workload's intent still stands and
    /// `WorkloadLifecycle` restarts it under its single budget;
    /// restartable, not an intentional stop, not a platform reclaim.
    ///
    /// Appended after `LivenessProbe` (rkyv discriminant `6`); fieldless,
    /// so existing archived rows decode unchanged.
    StartupProbe,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_by_process_human_readable() {
        let reason = TransitionReason::Stopped { by: StoppedBy::Process };
        assert_eq!(reason.human_readable(), "stopped (by process)");
    }

    #[test]
    fn is_failure_false_for_stopped_variants() {
        assert!(!TransitionReason::Stopped { by: StoppedBy::Operator }.is_failure());
        assert!(!TransitionReason::Stopped { by: StoppedBy::Reconciler }.is_failure());
        assert!(!TransitionReason::Stopped { by: StoppedBy::Process }.is_failure());
        assert!(!TransitionReason::Stopped { by: StoppedBy::SystemGc }.is_failure());
    }

    #[test]
    fn is_failure_true_for_cause_class_variants() {
        assert!(TransitionReason::DriverInternalError { detail: "test".into() }.is_failure());
        assert!(
            TransitionReason::RestartBudgetExhausted {
                attempts: 3,
                last_cause_summary: "signal 9".into(),
            }
            .is_failure()
        );
    }

    // ----------------------------------------------------------------
    // ADR-0037 prerequisite — `TerminalCondition` enum surface tests.
    // The variant equality cases below pin the closed first-party
    // shape (`BackoffExhausted`, `Stopped`, `Custom`); the rkyv
    // roundtrip property at the row level lives in
    // `tests/acceptance/terminal_condition_roundtrip.rs`.
    // ----------------------------------------------------------------

    #[test]
    fn terminal_condition_backoff_exhausted_carries_attempts() {
        let a = TerminalCondition::BackoffExhausted { attempts: 5 };
        let b = TerminalCondition::BackoffExhausted { attempts: 5 };
        let c = TerminalCondition::BackoffExhausted { attempts: 6 };
        assert_eq!(a, b, "equal-attempts BackoffExhausted variants must compare equal");
        assert_ne!(a, c, "differing-attempts BackoffExhausted variants must compare unequal");
    }

    #[test]
    fn terminal_condition_stopped_reuses_existing_stopped_by() {
        let by_op = TerminalCondition::Stopped { by: StoppedBy::Operator };
        let by_re = TerminalCondition::Stopped { by: StoppedBy::Reconciler };
        let by_pr = TerminalCondition::Stopped { by: StoppedBy::Process };
        assert_ne!(by_op, by_re, "Operator vs Reconciler must compare unequal");
        assert_ne!(by_re, by_pr, "Reconciler vs Process must compare unequal");
    }

    #[test]
    fn terminal_condition_custom_carries_type_name_and_optional_detail() {
        let with_payload = TerminalCondition::Custom {
            type_name: "vendor.io/quota.QuotaExhausted".to_owned(),
            detail: Some(vec![1, 2, 3]),
        };
        let same = TerminalCondition::Custom {
            type_name: "vendor.io/quota.QuotaExhausted".to_owned(),
            detail: Some(vec![1, 2, 3]),
        };
        let no_detail = TerminalCondition::Custom {
            type_name: "vendor.io/quota.QuotaExhausted".to_owned(),
            detail: None,
        };
        assert_eq!(with_payload, same, "structurally identical Custom must compare equal");
        assert_ne!(
            with_payload, no_detail,
            "Custom with vs without detail payload must compare unequal"
        );
    }
}

/// Reconciler-emitted classification of *why* an allocation reached a
/// terminal lifecycle state.
///
/// Per ADR-0037 §1, this enum is the *publication boundary* between
/// reconciler-private View state (`restart_counts`,
/// `last_failure_seen_at`, the live backoff policy) and downstream
/// consumers (the durable `AllocStatusRow.terminal` field, the
/// streaming `LifecycleEvent.terminal` field, the HTTP
/// `RestartBudget.exhausted` projection). The reconciler's *decision*
/// rides on this type — it is not a derived value computed by
/// downstream consumers from inputs they would otherwise need to read
/// out of reconciler memory. See `.claude/rules/development.md`
/// §"Persist inputs, not derived state" for the layering rule the
/// ADR honours.
///
/// # Variants
///
/// - [`Self::BackoffExhausted`] — `WorkloadLifecycle` reached its restart
///   budget at the deciding tick. `attempts` is the count *consumed*
///   at that moment (in Phase 1, the budget is hard-coded; in
///   future phases the same variant carries the post-policy attempts).
/// - [`Self::Stopped`] — explicit operator stop converged. The
///   allocation reached `Stopped` because the operator (or the
///   reconciler itself) requested it, not because of a failure. The
///   inner [`StoppedBy`] reuses ADR-0032's existing initiator enum.
/// - [`Self::Custom`] — forward-compat for WASM third-party
///   reconcilers per whitepaper §18 (*Extension Model*). `type_name`
///   is a CamelCase identifier scoped by the reconciler's canonical
///   name (e.g. `"vendor.io/quota.QuotaExhausted"`); `detail` is
///   opaque rkyv-encoded bytes the reconciler may attach. Streaming
///   forwards `Custom` verbatim; well-known first-party variants stay
///   in the closed set above and are compile-time-checked at every
///   consumer.
///
/// # `SemVer` convention
///
/// Per ADR-0037 §3 (mirroring K8s `Condition.Reason` shape):
///
/// - **Adding a new well-known variant** — additive minor; existing
///   consumers use [`Self::Custom`] / a wildcard arm + warn-and-skip
///   shape until they explicitly handle the new variant.
/// - **Renaming or removing a variant** — major-bump breaking change.
///   The `#[non_exhaustive]` attribute on this enum is what makes the
///   minor-bump path safe: external `match` sites are required to
///   carry a wildcard arm, so adding a new variant cannot silently
///   change their behaviour.
///
/// # Field-shape rationale
///
/// `String` (not `Box<TerminalCondition>` or a recursive enum) is
/// chosen for `Custom.type_name` for the same reason
/// `RestartBudgetExhausted.last_cause_summary` is `String` on
/// [`TransitionReason`]: rkyv's `Archive` derive cannot resolve a
/// recursive enum, and the type-name is meant to be opaque to the
/// platform anyway — the reconciler emits a stable string id, the
/// consumer renders it. `Option<Vec<u8>>` for `detail` mirrors
/// rkyv-supported sum types and lets a reconciler attach a structured
/// payload if it has one without forcing every emitter to.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TerminalCondition {
    /// `WorkloadLifecycle`: restart budget reached; no further attempts
    /// will be scheduled. `attempts` is the count consumed at the
    /// moment of the deciding tick.
    BackoffExhausted { attempts: u32 },
    /// `WorkloadLifecycle`: explicit operator stop converged. The
    /// allocation reached `Stopped` because the operator (or the
    /// reconciler itself) requested it, not because of a failure.
    Stopped { by: StoppedBy },
    /// Forward-compat for WASM third-party reconcilers per
    /// whitepaper §18. `type_name` is a CamelCase identifier scoped
    /// by the reconciler (e.g. `"vendor.io/quota.QuotaExhausted"`);
    /// `detail` is opaque bytes the reconciler may attach.
    Custom { type_name: String, detail: Option<Vec<u8>> },
    /// `WorkloadLifecycle`: workload exited cleanly (Job-kind natural
    /// termination, exit code `0` is the canonical success but the
    /// variant carries the observed `exit_code` verbatim because the
    /// publication boundary owns the cleanliness classification —
    /// downstream consumers must not redo the comparison from a row
    /// they no longer hold the policy for). Per ADR-0037 Amendment
    /// 2026-05-10: typed natural-exit terminals replace the previous
    /// reliance on `AllocStatusRow.exit_code` + heuristic mapping at
    /// every consumer.
    ///
    /// Emission lands in slice 02-04 (WorkloadLifecycle reconciler
    /// natural-exit emission); the row-shape change lands in 02-05.
    /// This variant exists at the type level from slice 02a (this
    /// step) so every downstream `match` site is forward-compatible
    /// with the additive shape ahead of runtime emission.
    ///
    /// **Additive position**: appended after `Custom` to keep the
    /// pre-existing rkyv discriminants (`BackoffExhausted=0`,
    /// `Stopped=1`, `Custom=2`) stable. This variant takes
    /// discriminant `3`, `Failed` takes discriminant `4`. The existing
    /// variant tags remain unchanged in the current `TerminalCondition`
    /// declaration.
    Completed { exit_code: i32 },
    /// `WorkloadLifecycle`: workload exited with a non-zero status (Job-kind
    /// natural termination interpreted as failure by the reconciler).
    /// Per ADR-0037 Amendment 2026-05-10. The `exit_code` field
    /// carries the observed status verbatim — the reconciler does
    /// the success/failure classification at the publication
    /// boundary and the variant identity (`Completed` vs `Failed`)
    /// IS the classification. Downstream consumers branch on the
    /// variant, never on `exit_code != 0`.
    ///
    /// Common Unix exit codes operators see in this variant:
    /// `1` (generic failure), `127` (command-not-found),
    /// `137` (SIGKILL — typically OOM under cgroup-v2),
    /// `255` (generic shell failure). The full `i32` range is
    /// supported so the variant can carry signal-encoded statuses
    /// if a future driver emits them. `None` means the process was
    /// killed by a signal without producing an exit code (OOM-killer,
    /// external SIGKILL).
    Failed { exit_code: Option<i32> },
    /// `ServiceLifecycle`: the Service alloc has converged to a
    /// stable, fully-probed Running state per ADR-0055 / ADR-0056.
    /// All declared startup probes reported Pass; this includes D15's
    /// TOML-synthesized `GuestListeners` descriptor when the Service
    /// startup section was omitted. The alloc is considered Stable
    /// from the publication boundary onward.
    ///
    /// `settled_in_ms` is the elapsed wall-clock duration (in
    /// milliseconds) from alloc start to the deciding tick that
    /// observed the last-to-Pass startup probe. `witness` names
    /// which probe's Pass moved the reconciler to Stable (see
    /// [`ProbeWitness`] for the per-field semantics).
    ///
    /// **Additive position**: appended after `Failed` to keep the
    /// pre-existing rkyv discriminants (`BackoffExhausted=0`,
    /// `Stopped=1`, `Custom=2`, `Completed=3`, `Failed=4`) stable.
    /// This variant takes discriminant `5`. D16-G1 removes the witness
    /// provenance field in place, so the current `AllocStatusRowEnvelope::V1`
    /// and `AllocLifecycleOccurrenceRowEnvelope::V1` layouts are rebaselined
    /// under the existing tags. Pre-D16 archived bytes under those tags have
    /// no backward-read guarantee under the greenfield waiver.
    Stable { settled_in_ms: u64, witness: ProbeWitness },
    /// `ServiceLifecycle`: the Service alloc transitioned to a
    /// terminal Failed state per ADR-0055 / ADR-0056. The `reason`
    /// carries the typed failure cause (startup-timeout / startup-
    /// probe-failed / early-exit / liveness-probe-failed); see
    /// [`ServiceFailureReason`] for the per-variant semantics.
    ///
    /// **Additive position**: appended after `Stable` and takes
    /// discriminant `6`. Same greenfield rationale as `Stable`.
    ServiceFailed { reason: ServiceFailureReason },
}

// Companion types `ServiceFailureReason` and `ProbeWitness` are
// defined below. `TerminalCondition::Stable` / `::ServiceFailed`
// carry these types as payloads; the Service-lifecycle reconciler
// (slice 01-03+ per ADR-0055) is the sole emitter, and downstream
// consumers branch on the variant for operator-facing render.

/// Reason a Service alloc transitioned to a terminal Failed state.
///
/// Per ADR-0055 § 4 + ADR-0056 (wire projection): single
/// `#[non_exhaustive]` enum; additive variants only.
///
/// Lives in `transition_reason.rs` (and is re-exported from
/// `service_lifecycle.rs`) so it can be carried inside
/// [`TerminalCondition::ServiceFailed`] without inducing a module-
/// dependency cycle. The Service-lifecycle reconciler is the sole
/// constructor; downstream consumers branch on the variant for
/// operator-facing render.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(tag = "reason", content = "data", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceFailureReason {
    /// Startup deadline elapsed before any successful probe.
    /// `probe_idx` names the last-attempted probe; `attempts`
    /// records how many attempts were made.
    StartupTimeout { probe_idx: u32, attempts: u32 },
    /// The final attempt was stopped after its startup probe failed, and the
    /// restart budget was spent. `attempts` is the consumed restart budget at
    /// give-up, not the startup probe's consecutive-failure count. `last_fail`
    /// carries the final attempt's observed `ProbeStatus::Fail.last_fail_reason`
    /// for direct operator-renderable surface.
    StartupProbeFailed { probe_idx: u32, last_fail: String, attempts: u32 },
    /// The Service's final restart attempt crashed before any declared
    /// startup probe passed, and the restart budget was then spent. The
    /// reason is classified at the give-up decision; it carries no timing
    /// claim against `startup_deadline`.
    EarlyExit { exit_code: Option<i32> },
    /// Liveness probe consecutive-failure count reached its
    /// threshold AND restart-budget reached
    /// `RESTART_BACKOFF_CEILING`. Composes with the existing
    /// `BackoffExhausted` WorkloadLifecycle pathway for Service-kind
    /// liveness-driven restart attempts.
    LivenessProbeFailed { probe_idx: u32, attempts: u32 },
    /// Service-kind workload exhausted the general restart-attempt
    /// budget (`WorkloadLifecycleView::restart_counts >=
    /// RESTART_BACKOFF_CEILING`). Distinct from
    /// [`Self::LivenessProbeFailed`] (which fires when liveness
    /// consecutive-failures + restart-budget jointly exhaust).
    ///
    /// `attempts` is the count at the deciding tick. `cause`
    /// disambiguates the budget that ran out; `last_exit_code` is
    /// read from the latest `AllocStatusRow.exit_code` observation
    /// at projection time. Per ADR-0059 Q2.
    BackoffExhausted { attempts: u32, cause: BackoffCause, last_exit_code: Option<i32> },
    /// Fallback projection for third-party WASM reconciler terminals
    /// (`TerminalCondition::Custom`). `source` carries the
    /// reconciler's canonical name (`type_name`); `message` carries
    /// the rendered detail bytes (UTF-8 if valid, lowercase-hex
    /// otherwise). Per ADR-0059 Q3.
    Other { source: String, message: String },
    /// Streaming-loop wall-clock cap timer expired before any
    /// terminal arrived. Synthesised by `build_stream`; the
    /// reconciler MUST NOT emit this variant. Per ADR-0059 Q4.
    Timeout { after_seconds: u32 },
    /// Broadcast channel closed mid-stream (server shutdown / action
    /// shim teardown). Synthesised by `build_stream`; the reconciler
    /// MUST NOT emit this variant. Per ADR-0059 Q4.
    StreamInterrupted,
}

/// Disambiguator on [`ServiceFailureReason::BackoffExhausted`]
/// naming the budget that ran out. Per ADR-0059 Q2.
///
/// Phase 1 emits only [`Self::AttemptBudget`].
/// [`Self::LivenessBudget`] is defined for forward-compat with
/// the future `LivenessRestartGovernor` (ADR-0055 §7) — Phase 2+.
/// Including the discriminator now keeps the wire shape additive
/// without splitting the variant later.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BackoffCause {
    /// General post-spawn crash loop — driver exit + WorkloadLifecycle
    /// restart budget ran out. Phase 1 emit site.
    AttemptBudget,
    /// Liveness-probe-driven restart budget ran out. Reserved for
    /// Phase 2+ when the `LivenessRestartGovernor` (ADR-0055 §7)
    /// lands; today the `LivenessProbeFailed` variant covers this
    /// case end-to-end.
    LivenessBudget,
}

/// Names which probe's Pass moved the reconciler to Stable.
///
/// Per DDD-7 (multi-probe AND-of-all semantic): when N startup
/// probes are declared, all must Pass; the witness names the
/// **last-to-Pass** probe. Renderer surfaces as `witness:
/// startup probe #<idx> (<mechanic_summary>)`.
///
/// Lives in `transition_reason.rs` (and is re-exported from
/// `service_lifecycle.rs`) so it can be carried inside
/// [`TerminalCondition::Stable`] without inducing a module-
/// dependency cycle.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ProbeWitness {
    /// 0-indexed position of the witnessing probe within its role
    /// array.
    pub probe_idx: u32,
    /// Operator-facing role name (`"startup"` / `"readiness"` /
    /// `"liveness"`). Carried as `String` to keep
    /// `transition_reason.rs` decoupled from `observation::ProbeRole`
    /// (which lives in a separate module — projection happens at the
    /// reconciler's emission site).
    pub role: String,
    /// Operator-facing summary (e.g. `"tcp 0.0.0.0:8080"`,
    /// `"http GET http://0.0.0.0:8080/healthz"`). Reconciler
    /// composes from `ProbeDescriptor.mechanic` at the deciding
    /// tick.
    pub mechanic_summary: String,
}

/// Initiator of a `Cancelled` transition.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CancelledBy {
    /// Operator submitted explicit stop intent.
    Operator,
    /// Cluster-driven cancellation (Phase 2+: node drain, eviction).
    Cluster,
}

/// Resource envelope carried by the `NoCapacity` cause variant.
///
/// Mirrors the production `Resources` shape from
/// `overdrive_core::traits::driver` but is defined here to keep the
/// `TransitionReason` self-contained without pulling the full driver
/// trait surface into wire-typed contexts. The crafter wires the
/// `From<&Resources> for ResourceEnvelope` projection in slice 01
/// GREEN.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
pub struct ResourceEnvelope {
    #[schema(value_type = String, example = "500m")]
    pub cpu: CpuQuantity,
    #[schema(value_type = String, example = "128MiB")]
    pub memory: ByteSize,
}

impl TransitionReason {
    /// This reason with every string payload bounded to `max_bytes`, and whether anything was
    /// shortened (feature-delta section 3.1). A `Vec<String>` payload keeps whole leading elements up
    /// to `max_bytes` in total.
    // SCAFFOLD (restart-history-across-replacement): DELIVER replaces this body with the exhaustive
    // `match` the contract pins; this body caps nothing.
    #[allow(
        clippy::unused_self,
        clippy::missing_const_for_fn,
        reason = "SCAFFOLD: the inert body caps nothing; the pinned signature is `&self`"
    )]
    #[must_use]
    pub fn capped(&self, _max_bytes: usize) -> (Self, bool) {
        (self.clone(), false)
    }

    /// Human-readable rendering for the snapshot's `Last transition:`
    /// block (ADR-0033 §4 mapping table). The streaming surface
    /// serialises the `snake_case` discriminator + structured payload
    /// via serde; the CLI renderer maps the enum to this human-readable
    /// shape on the snapshot side AND on the streaming-line render side
    /// (operators see the same prose in both surfaces).
    ///
    /// Returns `String` rather than `&'static str` because cause-class
    /// variants interpolate their payloads (`"binary not found:
    /// /usr/local/bin/payments"`); progress markers return owned copies
    /// of static strings to keep the return type uniform.
    ///
    /// Reference rendering shapes (per ADR-0033 §4 amendment 2026-04-30):
    ///
    /// | Variant | Rendering |
    /// |---|---|
    /// | `Scheduling` | `"scheduling"` |
    /// | `Starting` | `"starting"` |
    /// | `Started` | `"driver started"` |
    /// | `BackoffPending { attempt }` | `format!("backoff (attempt {attempt})")` |
    /// | `Stopped { by: Operator }` | `"stopped (by operator)"` |
    /// | `Stopped { by: Reconciler }` | `"stopped"` |
    /// | `Stopped { by: Process }` | `"stopped (by process)"` |
    /// | `DriverInternalError { detail }` | `format!("driver internal error: {detail}")` |
    /// | `RestartBudgetExhausted { attempts, last_cause_summary }` | `format!("restart budget exhausted after {attempts} attempts (last: {last_cause_summary})")` |
    /// | `Cancelled { by: Operator }` | `"cancelled (by operator)"` |
    /// | `Cancelled { by: Cluster }` | `"cancelled (by cluster)"` |
    /// | `NoCapacity { requested, free }` | `format!("no capacity (requested {requested:?} / free {free:?})")` |
    /// | `WorkloadCrashedImmediately { exit_code, signal, .. }` | `format!("crashed (exit {exit_code:?}, signal {signal:?})")` |
    #[must_use]
    pub fn human_readable(&self) -> String {
        match self {
            // Progress markers
            Self::Scheduling => "scheduling".to_owned(),
            Self::Starting => "starting".to_owned(),
            Self::Started => "driver started".to_owned(),
            Self::BackoffPending { attempt } => {
                format!("backoff (attempt {attempt})")
            }
            Self::Stopped { by: StoppedBy::Operator } => "stopped (by operator)".to_owned(),
            Self::Stopped { by: StoppedBy::Reconciler } => "stopped".to_owned(),
            Self::Stopped { by: StoppedBy::Process } => "stopped (by process)".to_owned(),
            Self::Stopped { by: StoppedBy::SystemGc } => "stopped (by system gc)".to_owned(),
            Self::Stopped { by: StoppedBy::PlatformReclaimed } => {
                "stopped (platform reclaimed)".to_owned()
            }
            Self::Stopped { by: StoppedBy::LivenessProbe } => "stopped (liveness probe)".to_owned(),
            Self::Stopped { by: StoppedBy::StartupProbe } => "stopped (startup probe)".to_owned(),

            // Cause-class failures
            Self::DriverInternalError { detail } => {
                format!("driver internal error: {detail}")
            }
            Self::RestartBudgetExhausted { attempts, last_cause_summary } => {
                format!(
                    "restart budget exhausted after {attempts} attempts (last: {last_cause_summary})",
                )
            }
            Self::Cancelled { by: CancelledBy::Operator } => "cancelled (by operator)".to_owned(),
            Self::Cancelled { by: CancelledBy::Cluster } => "cancelled (by cluster)".to_owned(),
            Self::NoCapacity { requested, free } => {
                format!(
                    "no capacity (requested cpu={req_cpu} mem={req_mem} / free cpu={free_cpu} mem={free_mem})",
                    req_cpu = requested.cpu,
                    req_mem = requested.memory,
                    free_cpu = free.cpu,
                    free_mem = free.memory,
                )
            }

            Self::WorkloadCrashedImmediately { exit_code, signal, .. } => {
                format!("crashed (exit {exit_code:?}, signal {signal:?})")
            }
            Self::MtlsInterceptInstallFailed { stage, detail } => {
                format!("mTLS intercept install failed ({stage}): {detail}")
            }
            Self::WorkloadNetnsProvisionFailed { stage, detail } => {
                format!("workload netns provision failed ({stage}): {detail}")
            }
            Self::VmOutOfMemory { limit_bytes, oom_kill_count } => {
                format!("VM out of memory (limit {limit_bytes}b, oom_kill_count {oom_kill_count})")
            }

            // VM start-time cause classes (ADR-0083 §D5 rows 1-12, 15).
            Self::VmKernelNotFound { path } => format!("VM kernel not found: {path}"),
            Self::VmRootfsNotFound { path } => format!("VM rootfs not found: {path}"),
            Self::VmHypervisorAbsent { searched } => {
                format!("VM hypervisor not found (searched: {})", searched.join(", "))
            }
            Self::VmBootDeadlineExceeded { deadline_ms, .. } => {
                format!("VM boot deadline exceeded after {deadline_ms}ms with no guest beacon")
            }
            Self::VmKernelFormatUnsupported { path, arch, detail } => {
                format!("VM kernel format unsupported on {arch} ({detail}): {path}")
            }
            Self::VmConfinementUnavailable { control, detail } => {
                format!("VM confinement control {control} unavailable: {detail}")
            }
            Self::VmGuestExitUnreported { vmm_exit_code, vmm_signal } => {
                format!(
                    "VM hypervisor exited without a guest exit report (exit {vmm_exit_code:?}, signal {vmm_signal:?})",
                )
            }
            Self::VmGuestCommandDispatchFailed { detail } => {
                format!("VM guest command dispatch failed: {detail}")
            }
            Self::VmVolumeUnavailable { cause } => volume_unavailable_wording(cause),
            Self::LaunchSuperseded => {
                "launch abandoned: superseded by a stop, a restart or node shutdown".to_owned()
            }
            Self::LaunchLostWithControlPlane => {
                "launch abandoned: lost with the control plane".to_owned()
            }
            Self::VmNestedNotOffered => "VM requested nested virtualization, but this node's \
                 configuration does not declare it ([node] nested_virtualization); declare it and \
                 restart the node, or redeploy without nested_virtualization"
                .to_owned(),
            Self::VmGuestExitedBeforeCommand { guest_exit_code } => format!(
                "VM guest reported an exit (status {guest_exit_code}) before its command was released"
            ),
        }
    }

    /// Returns `true` for cause-class variants (failure transitions);
    /// `false` for progress markers.
    ///
    /// Useful for renderers that distinguish "tell me the phase" from
    /// "tell me what went wrong." The streaming `LifecycleTransition`
    /// line carries either class; the snapshot's `last_transition`
    /// renders both with the same `human_readable()` output but the
    /// CLI's `Error:` block in `submit` only fires on cause-class
    /// terminal events.
    #[must_use]
    pub const fn is_failure(&self) -> bool {
        match self {
            // Progress markers — healthy lifecycle progress.
            Self::Scheduling
            | Self::Starting
            | Self::Started
            | Self::BackoffPending { .. }
            | Self::Stopped { .. }
            // A launch that ended before it ran is not a start failure (ADR-0355).
            | Self::LaunchSuperseded
            | Self::LaunchLostWithControlPlane => false,
            // Cause-class failures.
            Self::DriverInternalError { .. }
            | Self::RestartBudgetExhausted { .. }
            | Self::Cancelled { .. }
            | Self::NoCapacity { .. }
            | Self::WorkloadCrashedImmediately { .. }
            | Self::MtlsInterceptInstallFailed { .. }
            | Self::WorkloadNetnsProvisionFailed { .. }
            | Self::VmOutOfMemory { .. }
            // VM start-time cause classes — every one is a failure.
            | Self::VmKernelNotFound { .. }
            | Self::VmRootfsNotFound { .. }
            | Self::VmHypervisorAbsent { .. }
            | Self::VmBootDeadlineExceeded { .. }
            | Self::VmKernelFormatUnsupported { .. }
            | Self::VmConfinementUnavailable { .. }
            | Self::VmGuestExitUnreported { .. }
            | Self::VmGuestCommandDispatchFailed { .. }
            | Self::VmVolumeUnavailable { .. }
            | Self::VmNestedNotOffered
            | Self::VmGuestExitedBeforeCommand { .. } => true,
        }
    }
}

/// True iff this row is a launch that ended before it ran (ADR-0355):
/// `Terminated` with [`TransitionReason::LaunchSuperseded`] or
/// [`TransitionReason::LaunchLostWithControlPlane`]. The one place the two
/// reasons are named as a set; no other site enumerates them.
#[must_use]
pub fn is_launch_abandoned(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Terminated
        && matches!(
            row.reason,
            Some(TransitionReason::LaunchSuperseded | TransitionReason::LaunchLostWithControlPlane)
        )
}

/// True iff this terminal row is a Platform Reclamation (DD-1): the platform
/// destroyed one runtime instance while the workload's intent still stands.
/// Reads `reason` OR `terminal`, mirroring `is_intentionally_stopped`'s
/// shape (`overdrive_reconcilers::workload_lifecycle`, module-private
/// by design — ADR-0083 §D6 names exactly ONE new PUBLIC Ending-Class
/// predicate, this one).
///
/// `StoppedBy::PlatformReclaimed` (ADR-0081 D5) is the one disposition
/// `by_reclaims_platform` reads `true` for; every other `StoppedBy`
/// variant reads `false`. The variant's first real producer is
/// `action_shim::reclamation::execute_reclaim_allocation`
/// (ADR-0083 §D6/§D7, `brief.md` §105a.5, GH #42), landed in the same
/// step as this predicate's completion — before that, the match was
/// exhaustive-but-`false` over the four pre-existing `StoppedBy`
/// variants, a deliberate compile error on the new variant's addition
/// rather than a silent no-op (the smallest possible future diff).
#[must_use]
pub fn is_platform_reclaimed(row: &AllocStatusRow) -> bool {
    const fn by_reclaims_platform(by: StoppedBy) -> bool {
        match by {
            // A liveness kill is crash-class, not platform reclamation —
            // it consumes restart budget exactly as a crash does
            // (ADR-0087 D5). Only genuine platform reclamation is exempt
            // from the ceiling check.
            StoppedBy::Operator
            | StoppedBy::Reconciler
            | StoppedBy::Process
            | StoppedBy::SystemGc
            | StoppedBy::LivenessProbe
            | StoppedBy::StartupProbe => false,
            StoppedBy::PlatformReclaimed => true,
        }
    }

    row.state == AllocState::Terminated
        && (matches!(
            row.terminal,
            Some(TerminalCondition::Stopped { by }) if by_reclaims_platform(by)
        ) || matches!(
            row.reason,
            Some(TransitionReason::Stopped { by }) if by_reclaims_platform(by)
        ))
}
