//! Seeded node-local persistent volume launch scenarios on the timeline driver (GH #348, ADR-0317,
//! ADR-0318, ADR-0390): `VolumeSingleWriter`, `VolumeDataSurvivesRestart` and
//! `VolumeNoDrainFailureChargesBudget`.
//!
//! The composition is the production one at the driver boundary: `VmDriver::start` over `SimVmm`,
//! a stepped `SimBeaconIo`, `SimClock`, and the pool reaching the driver through
//! `SimVolumePoolProbe::probe` and `VmDriver::new(.., volumes, ..)`. Faults enter only at driven
//! ports: `SimVolumeBacking` (a claim held until a drain, a command failure, a crash between the
//! create and the activation, a node reboot) and `SimVmm` (a killed process). The only
//! observations are each start's result, the recording `Vmm` double's view of the `VmConfig` it was
//! asked to create, the pool's volume count and the live processes; no row, claim or volume is
//! seeded.
//!
//! # Rows and the world's responses
//!
//! A `launch` row spawns `VmDriver::start` of the next allocation behind the workload's launch
//! lane (one `start` at a time, as one convergence lane runs them in production, ADR-0102); the
//! world keeps the handle. `restart-control-plane` aborts every pending handle (the process that
//! ran them died; the abort models the death and is not a shutdown mechanism) and rebuilds the
//! driver over the same node. The guest's READY is the world's response to a VMM appearing, not a
//! row: after every row and every owner tick it plays READY (queue, accept, read: three releases)
//! for each pending launch whose VMM exists. The driver owns ticking: simulated time moves only
//! through the driver's advances, in `OWNER_TICK` steps.
//!
//! # The owner's restart of a failed create
//!
//! A `Vmm::create` the VMM refuses ends the start with `StartRejected`, leaves no process and
//! closes the claim's descriptor, so the workload lifecycle writes a failed row for a launch that
//! ran. The world models the owner's answer to it as production gives it: the failed launch is
//! restarted after `RESTART_BACKOFF_DURATION` of sim time as a fresh allocation (the next
//! ordinal) through the same `start` path, which re-acquires the claim, up to
//! `RESTART_BACKOFF_CEILING` restarts. The restart is owed by the control plane's persisted
//! state, so it survives a control-plane restart and a node reboot.
//!
//! # Real files
//!
//! The launch path's file work runs under `VmHostLayout` paths (`tokio::fs`), so the world gives it
//! a `TempDir` holding the staged rootfs and a kernel header. The timeline runtime has one
//! blocking-pool thread, so the file work completes in the order it started, and a settle covers
//! it. No path, pid or CID reaches a trace event: allocations are named by launch ordinal.

#![allow(
    clippy::too_many_lines,
    clippy::doc_markdown,
    clippy::large_futures,
    clippy::cast_possible_truncation,
    clippy::similar_names,
    clippy::too_long_first_doc_paragraph,
    reason = "long owner-driving world; doc comments name pinned identifiers"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_transport::{
    GUEST_CID_BASE, GuestCid, GuestFlowPorts, GuestTransportAssignment, LaunchToken,
    VsockListenPort,
};
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::testing::volume::volume_size_gib;
use overdrive_core::traits::driver::{
    AllocationSpec, Driver as _, DriverError, DriverPayload, DriverStartClass, Resources,
    VmPayload, VmStartFailure, VolumePayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmError, VmmProbeError,
};
use overdrive_core::traits::volume_backing::{
    ClaimState, VolumeBacking, VolumeBackingError, VolumeFacts, VolumePoolProbe, VolumePresence,
};
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::{
    Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfig, VmConfinement, VmmIdentity, VolumeAttachment,
    VsockPort,
};
use overdrive_core::volume::{VolumeSize, VolumeUnavailableCause};
use overdrive_reconcilers::workload_lifecycle::{
    RESTART_BACKOFF_CEILING, RESTART_BACKOFF_DURATION,
};
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use overdrive_worker::{BeaconIntake, GuestListenerBoard, VmDriver};
use parking_lot::Mutex;
use rand::{Rng as _, RngCore as _, SeedableRng as _};
use tempfile::TempDir;
use tokio::sync::Mutex as LaneMutex;

use crate::adapters::beacon_io::SimBeaconIo;
use crate::adapters::clock::SimClock;
use crate::adapters::guest_stream_dial::SimGuestStreamDial;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::probers::{SimHttpProber, SimTcpProber};
use crate::adapters::vmm::SimVmm;
use crate::adapters::volume_backing::{SimVolumeBacking, SimVolumePoolProbe};
use crate::adapters::{SimCgroupAccounting, SimCgroupFs};
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{HOST, violation};
use crate::schedule::{Row, RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::spec::{
    NotValidated, SpecCoverage, SpecEffect, SpecRun, SpecSelect, SpecState, SpecStep,
};
use crate::{FaultClass, RootSeed};

// ---------------------------------------------------------------------------
// The effect vocabulary and its spec binding (ADR-0422)
// ---------------------------------------------------------------------------

/// The effects a volume scenario observes at the owner and its driven ports, bound to
/// the trace file `vol_trace.qnt`. The attributes are the effect-to-action table: there is no other.
///
/// `alloc` is the scenario-local allocation ordinal, 1-based, in mint order.
#[derive(Clone, Debug, PartialEq, Eq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/vol_trace.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = ClaimRead,
    ordinal(bound = "TRACE_NA"),
    budget(bound = "TRACE_FB")
)]
pub enum VolumeEffect {
    /// The volume was declared.
    #[spec(action = "Declare")]
    Declared,
    /// A `VmDriver::start` was spawned for the allocation.
    #[spec(action = "WlStart", args(alloc))]
    LaunchBegun {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The create call recorded at `SimVolumeBacking`.
    #[spec(action = "LaunchEnsureCreate", args(alloc))]
    EnsureCreated {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The activate call recorded at `SimVolumeBacking`.
    #[spec(action = "LaunchEnsureActivate", args(alloc))]
    EnsureActivated {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The launch's own `claim_state` read.
    #[spec(select = claim, args(alloc))]
    ClaimObserved {
        /// Allocation ordinal.
        alloc: u32,
        /// What the read found.
        claim: LaunchClaim,
    },
    /// `Vmm::create` result at the recording double.
    #[spec(action = "VmmSpawn", args(alloc))]
    VmmCreateAccepted {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// `Vmm::create` refused.
    #[spec(action = "VmmSpawnFail", args(alloc))]
    VmmCreateRefused {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// The guest signalled ready.
    #[spec(action = "GuestReady", args(alloc))]
    GuestReady {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// `VmDriver::start` returned.
    #[spec(select = outcome, args(alloc))]
    StartReturned {
        /// Allocation ordinal.
        alloc: u32,
        /// The outcome.
        outcome: StartOutcome,
    },
    /// Recorded by the step that invoked `exit_process`/`kill`.
    #[spec(action = "VmmSigkill", args(alloc), budget)]
    VmmKilled {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// Recorded by the step that invoked `drain`; none when already Free or a VMM is alive.
    #[spec(action = "Drain")]
    ClaimDrained,
    /// The restart's reclamation ended a VMM of an earlier allocation.
    #[spec(action = "Reclaim", args(alloc))]
    OrphanReclaimed {
        /// Allocation ordinal.
        alloc: u32,
    },
    /// One step: VMMs exited, pool rebooted, control plane restarted.
    #[spec(action = "NodeReboot", budget)]
    NodeRebooted,
    /// The control plane restarted.
    #[spec(action = "CpCrash", budget)]
    ControlPlaneRestarted,
}

/// Holder liveness read at the recording `Vmm` double.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum LaunchClaim {
    /// No holder.
    #[spec(then("LaunchCheck"))]
    Free,
    /// Held by a live process.
    #[spec(then("LaunchPoll"))]
    HeldLive,
    /// Held by a dead process: a dead holder before the launch bound is no step; the outcome that
    /// follows says what the launch did.
    #[spec(none)]
    HeldDead,
}

/// What `VmDriver::start` returned. `BootDeadlineExceeded` is `VmStartFailure::BootDeadlineExceeded`
/// (no READY within `VM_BOOT_DEADLINE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum StartOutcome {
    /// Started: the launch finished, its `GuestReady` was its own effect.
    #[spec(none)]
    Ok,
    /// The volume is held.
    #[spec(
        then("DeviceSlow", budget, bare),
        then("LaunchPoll"),
        then("LaunchPoll"),
        then("LaunchHeldFail")
    )]
    HeldVolume,
    /// The volume is unavailable.
    #[spec(then("LaunchUnavailable"))]
    VolumeUnavailable,
    /// A volume command failed.
    #[spec(then("LaunchCmdFail", budget))]
    CommandFailed,
    /// `VmDriver::start` returned `VmStartFailure::BootDeadlineExceeded`: the guest sent no READY
    /// within `VM_BOOT_DEADLINE`.
    #[spec(then("BootDeadline"))]
    BootDeadlineExceeded,
}

/// `VolumeBacking::claim_state`: `Err(NotFound)`, `Ok(Free)`, `Ok(Held)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum ClaimRead {
    /// `Err(NotFound)`; projection `vol_projects(active, held)`.
    #[spec(args(false, false))]
    NotFound,
    /// `Ok(Free)`.
    #[spec(args(true, false))]
    Free,
    /// `Ok(Held)`.
    #[spec(args(true, true))]
    Held,
}

const GUEST_SOURCE_PORT: u32 = 49_152;
/// The owner tick period: the world's response to a driver advance, once per elapsed period.
const OWNER_TICK: Duration = Duration::from_secs(1);
/// Heal ticks the liveness check may consume: the claim and `ensure` bound of the launch path
/// (ADR-0317, ADR-0318), 30 s.
const LIVENESS_BOUND_TICKS: u64 = 30;
/// Rows a single-writer or data-survives plan holds before `heal`.
const PLAN_ROWS: std::ops::RangeInclusive<usize> = 4..=12;
/// A pass of simulated time between groups of rows, whole milliseconds.
const PASS_MS: std::ops::RangeInclusive<u64> = 1_000..=40_000;
/// The gap between rows of one group, whole milliseconds.
const GROUP_GAP_MS: std::ops::RangeInclusive<u64> = 50..=500;
/// The gap before a group that follows no pass, whole milliseconds.
const SHORT_GAP_MS: std::ops::RangeInclusive<u64> = 100..=2_000;
/// The first launch's READY precedes the kill by this much, whole milliseconds (no-drain plan).
const KILL_AFTER_LAUNCH_MS: std::ops::RangeInclusive<u64> = 1_000..=5_000;
/// The successor launches this long after the kill, whole milliseconds (no-drain plan).
const SUCCESSOR_AFTER_KILL_MS: std::ops::RangeInclusive<u64> = 0..=5_000;
/// The drain lands this long after the successor's launch, whole milliseconds (no-drain plan).
const DRAIN_AFTER_SUCCESSOR_MS: std::ops::RangeInclusive<u64> = 0..=29_000;
/// Live VMM slots a kill row may name.
const KILL_SLOTS: std::ops::RangeInclusive<u32> = 0..=1;
/// The heal row follows the last row by this much, whole milliseconds.
const HEAL_AFTER_MS: u64 = 1_000;

/// Which of the three scenarios a world runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    SingleWriter,
    DataSurvives,
    NoDrain,
}

impl Kind {
    const fn invariant(self) -> Invariant {
        match self {
            Self::SingleWriter => Invariant::VolumeSingleWriter,
            Self::DataSurvives => Invariant::VolumeDataSurvivesRestart,
            Self::NoDrain => Invariant::VolumeNoDrainFailureChargesBudget,
        }
    }
}

// ---------------------------------------------------------------------------
// Rows and plans
// ---------------------------------------------------------------------------

/// A scenario's row enum: it applies each of its rows to the world by calling the world's shared
/// helpers.
pub(crate) trait VolumeRows: Row + Send + Sync + Sized + 'static {
    fn op(&self) -> &'static str;

    fn apply(
        &self,
        world: &mut VolumeWorld<Self>,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
}

/// The rows the mixed plan draws from: the constructors its planner calls.
pub(crate) trait MixedRows: VolumeRows {
    /// A launch; `attack` when an earlier launch is pending or its VMM is alive.
    fn launch(at_ms: u64, attack: bool) -> Self;
    fn restart(at_ms: u64) -> Self;
    fn kill(at_ms: u64, slot: u32) -> Self;
    fn drain(at_ms: u64) -> Self;
    fn reboot(at_ms: u64) -> Self;
    fn pause_ensure(at_ms: u64) -> Self;
    fn resume_ensure(at_ms: u64) -> Self;
    fn fail_next_command(at_ms: u64) -> Self;
    fn create_failure(at_ms: u64) -> Self;
    fn heal(at_ms: u64) -> Self;
}

/// Declares the row enum of a scenario that draws the mixed plan, with its constructors and its
/// application to the world. Each name is its own enum, so a file for one scenario parses only
/// that scenario's op union.
macro_rules! mixed_rows {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {$(
        row_enum! {
            $(#[$meta])*
            pub(crate) enum $name {
                /// Launch the next allocation of the workload.
                Launch {} = "launch",
                /// A launch placed while an earlier launch is pending or its VMM is alive. It
                /// applies exactly as `launch` does and differs only in spec-trace eligibility.
                AttackConcurrentLaunch {} = "attack-concurrent-launch",
                /// The control plane restarts: every in-flight launch ends.
                RestartControlPlane {} = "restart-control-plane",
                /// Kill the live VMM at `slot`; a no-op with none. Its claim lingers until a drain.
                FaultVmmKill { slot: u32 } = "fault-vmm-kill",
                /// The dead holder's in-flight I/O drains. A no-op while a VMM is alive.
                FaultVolumeBackingDrain {} = "fault-volume-backing-drain",
                /// The node reboots: every VMM is gone, the volume inactive, the control plane
                /// restarts.
                FaultVolumeBackingNodeReboot {} = "fault-volume-backing-node-reboot",
                /// The next `ensure` parks after its create effect.
                FaultVolumeBackingPauseEnsureAfterCreate {} =
                    "fault-volume-backing-pause-ensure-after-create",
                /// A parked `ensure` resumes.
                FaultVolumeBackingResumeEnsure {} = "fault-volume-backing-resume-ensure",
                /// The next `lvm` command fails.
                FaultVolumeBackingFailNextCommand {} = "fault-volume-backing-fail-next-command",
                /// The next `Vmm::create` fails once.
                FaultVmmCreateFailure {} = "fault-vmm-create-failure",
                /// The fault phase ends: a parked `ensure` resumes and a claim whose holder is
                /// dead drains.
                Heal {} = "heal",
            }
        }

        impl VolumeRows for $name {
            fn op(&self) -> &'static str {
                Self::op(self)
            }

            async fn apply(
                &self,
                world: &mut VolumeWorld<Self>,
                trace: &mut Trace,
            ) -> Result<(), Violation> {
                match self {
                    Self::Launch { .. } | Self::AttackConcurrentLaunch { .. } => world.begin(),
                    Self::RestartControlPlane { .. } => world.control_plane_restart(trace).await,
                    Self::FaultVmmKill { slot, .. } => {
                        world.kill_vmm(*slot, trace);
                        Ok(())
                    }
                    Self::FaultVolumeBackingDrain { .. } => {
                        world.drain(trace).await;
                        Ok(())
                    }
                    Self::FaultVolumeBackingNodeReboot { .. } => world.node_reboot(trace).await,
                    Self::FaultVolumeBackingPauseEnsureAfterCreate { .. } => {
                        world.pause_ensure_after_create();
                        Ok(())
                    }
                    Self::FaultVolumeBackingResumeEnsure { .. } => {
                        world.resume_ensure();
                        Ok(())
                    }
                    Self::FaultVolumeBackingFailNextCommand { .. } => {
                        world.fail_next_command();
                        Ok(())
                    }
                    Self::FaultVmmCreateFailure { .. } => {
                        world.fail_next_create();
                        Ok(())
                    }
                    // The driver cleared the faults through `TimelineWorld::heal`.
                    Self::Heal { .. } => Ok(()),
                }
            }
        }

        impl MixedRows for $name {
            fn launch(at_ms: u64, attack: bool) -> Self {
                if attack { Self::AttackConcurrentLaunch { at_ms } } else { Self::Launch { at_ms } }
            }

            fn restart(at_ms: u64) -> Self {
                Self::RestartControlPlane { at_ms }
            }

            fn kill(at_ms: u64, slot: u32) -> Self {
                Self::FaultVmmKill { at_ms, slot }
            }

            fn drain(at_ms: u64) -> Self {
                Self::FaultVolumeBackingDrain { at_ms }
            }

            fn reboot(at_ms: u64) -> Self {
                Self::FaultVolumeBackingNodeReboot { at_ms }
            }

            fn pause_ensure(at_ms: u64) -> Self {
                Self::FaultVolumeBackingPauseEnsureAfterCreate { at_ms }
            }

            fn resume_ensure(at_ms: u64) -> Self {
                Self::FaultVolumeBackingResumeEnsure { at_ms }
            }

            fn fail_next_command(at_ms: u64) -> Self {
                Self::FaultVolumeBackingFailNextCommand { at_ms }
            }

            fn create_failure(at_ms: u64) -> Self {
                Self::FaultVmmCreateFailure { at_ms }
            }

            fn heal(at_ms: u64) -> Self {
                Self::Heal { at_ms }
            }
        }
    )+};
}

mixed_rows! {
    /// One row of `volume-single-writer`.
    VolumeSingleWriterRow,
    /// One row of `volume-data-survives-restart`.
    VolumeDataSurvivesRow,
}

row_enum! {
    /// One row of `volume-no-drain-failure-charges-budget`.
    pub(crate) enum VolumeNoDrainRow {
        /// Launch the next allocation of the workload.
        Launch {} = "launch",
        /// Kill the live VMM at `slot`; a no-op with none. Its claim lingers until a drain.
        FaultVmmKill { slot: u32 } = "fault-vmm-kill",
        /// The dead holder's in-flight I/O drains. A no-op while a VMM is alive.
        FaultVolumeBackingDrain {} = "fault-volume-backing-drain",
        /// The next `Vmm::create` fails once.
        FaultVmmCreateFailure {} = "fault-vmm-create-failure",
        /// The fault phase ends: a claim whose holder is dead drains.
        Heal {} = "heal",
    }
}

impl VolumeRows for VolumeNoDrainRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    async fn apply(
        &self,
        world: &mut VolumeWorld<Self>,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        match self {
            Self::Launch { .. } => world.begin(),
            Self::FaultVmmKill { slot, .. } => {
                world.kill_vmm(*slot, trace);
                Ok(())
            }
            Self::FaultVolumeBackingDrain { .. } => {
                world.drain(trace).await;
                Ok(())
            }
            Self::FaultVmmCreateFailure { .. } => {
                world.fail_next_create();
                Ok(())
            }
            // The driver cleared the faults through `TimelineWorld::heal`.
            Self::Heal { .. } => Ok(()),
        }
    }
}

/// A planned run: the schedule file of scenario row type `R`.
pub(crate) type VolumePlan<R> = TimelineFile<RunDraws, R>;

/// The classes the volume scenarios declare.
const DECLARED: [FaultClass; 2] = [FaultClass::VmmFault, FaultClass::VolumeBackingFault];
/// Fault units a class plans at most (feature-delta § "Planner behaviour" rule 3).
const FAULT_ROWS_MAX: usize = 6;
/// The op of the one-shot create failure row.
const CREATE_FAILURE_OP: &str = "fault-vmm-create-failure";
/// The op of the launch placed while an earlier launch is pending or its VMM is alive.
const ATTACK_OP: &str = "attack-concurrent-launch";
/// The create failures a no-drain plan arms at most: the successor launch has one inject slot, so
/// a second failure before it would overwrite the first.
const NO_DRAIN_CREATE_FAILURES_MAX: usize = 1;

/// What a row group does, before its offsets are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Launch,
    Kill,
    Drain,
    Reboot,
    Restart,
    /// Pause the next `ensure`, launch into it, restart the control plane, resume.
    CrashMidEnsure,
    /// The next `lvm` command fails, then a launch runs into it.
    CommandFailure,
}

impl Step {
    const fn rows(self) -> usize {
        match self {
            Self::CrashMidEnsure => 4,
            Self::CommandFailure => 2,
            _ => 1,
        }
    }
}

/// A fault the swarm planned: a group of rows, or a create failure armed before a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Step(Step),
    /// The one-shot create failure, armed right before a plain `launch` row.
    CreateFailure,
}

impl Fault {
    const fn rows(self) -> usize {
        match self {
            Self::Step(step) => step.rows(),
            Self::CreateFailure => 1,
        }
    }
}

/// The fault units the swarm draws for a mixed plan, those that open a chosen class first so a
/// small row budget still holds a row of every chosen class.
fn draw_faults(faults: &mut rand_chacha::ChaCha8Rng) -> Vec<Fault> {
    let mut opening = Vec::new();
    let mut rest = Vec::new();
    for chosen in draw_swarm(faults, &DECLARED, FAULT_ROWS_MAX) {
        for index in 0..chosen.rows {
            let fault = match chosen.class {
                FaultClass::VmmFault if faults.gen_bool(0.5) => Fault::Step(Step::Kill),
                FaultClass::VmmFault => Fault::CreateFailure,
                FaultClass::VolumeBackingFault if index == 0 => {
                    Fault::Step(if faults.gen_bool(0.5) { Step::Drain } else { Step::Reboot })
                }
                FaultClass::VolumeBackingFault => Fault::Step(match faults.gen_range(0..4_u8) {
                    0 => Step::Drain,
                    1 => Step::Reboot,
                    2 => Step::CrashMidEnsure,
                    _ => Step::CommandFailure,
                }),
                undeclared @ (FaultClass::GossipPartition
                | FaultClass::GossipLoss
                | FaultClass::GossipReorder
                | FaultClass::GossipStall
                | FaultClass::ObservationWriteFailure
                | FaultClass::ObservationReadFailure
                | FaultClass::ClockWallStepBack
                | FaultClass::DriverStopFailure
                | FaultClass::DriverStartRejection
                | FaultClass::DriverExit
                | FaultClass::JournalFsyncFailure
                | FaultClass::ViewStoreFsyncFailure
                | FaultClass::DataplaneUpdateFailure
                | FaultClass::VmHostFault
                | FaultClass::GatewayFault) => {
                    unreachable!("the scenario does not declare {}", undeclared.as_str())
                }
            };
            if index == 0 { opening.push(fault) } else { rest.push(fault) }
        }
    }
    opening.extend(rest);
    opening
}

/// Insert a create failure right before a plain `launch` row of `rows`, drawn from `faults`. A
/// plan holds a plain `launch` (the first launch of a plan is never an attack). A launch already
/// preceded by a create failure is not drawn again: `SimVmm` has one inject slot, so a second
/// failure before the same launch would overwrite the first. Returns whether a launch was left to
/// arm.
fn arm_create_failure<R: MixedRows>(
    rows: &mut Vec<R>,
    faults: &mut rand_chacha::ChaCha8Rng,
) -> bool {
    let armed_before = |index: usize| {
        index.checked_sub(1).is_some_and(|prior| VolumeRows::op(&rows[prior]) == CREATE_FAILURE_OP)
    };
    let launches: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(index, row)| VolumeRows::op(*row) == "launch" && !armed_before(*index))
        .map(|(index, _)| index)
        .collect();
    let Some(at) = launches.get(faults.gen_range(0..launches.len().max(1))).copied() else {
        return false;
    };
    let at_ms = Row::at_ms(&rows[at]);
    rows.insert(at, R::create_failure(at_ms));
    true
}

/// How long after a drain a launch that waited on the claim is Running: the claim poll (250 ms,
/// less than an owner tick) wakes it at the clock step that follows, it creates its VMM, and the
/// guest is ready at the next owner tick. Two owner ticks cover both.
const CLAIM_RESUME_MS: u64 = 2 * OWNER_TICK.as_secs() * 1_000;

/// What the planner knows of the node while it places rows: whether a launch is pending or its VMM
/// is alive (`occupied`), and whether a dead VMM's claim lingers undrained. The model errs toward
/// occupied: a launch it cannot prove finished stays pending, so a later launch is planned as an
/// attack (off-spec, dropped from validation) and never as a start the spec's `WlStart` guard
/// forbids.
#[derive(Default)]
struct PlannedNode {
    /// A VMM is alive (a launch that found the claim free finished and booted).
    vmm: bool,
    /// A launch is pending on a claim a dead VMM holds. A drain row ends the wait (the launch then
    /// boots, see `ready_at_ms`); the claim bound would end it too, which the planner does not
    /// count on, so until a drain, a control-plane restart or a node reboot the launch stays
    /// pending.
    waiting: bool,
    /// When a launch a drain released is Running: a kill lands on a VMM that is still booting
    /// (the start fails with an exit the spec has no action for) or before it exists (no VMM to
    /// kill, the launch boots after). Zero when no launch is booting.
    ready_at_ms: u64,
    /// A killed or reclaimed VMM's claim lingers until a drain.
    claim_held: bool,
}

impl PlannedNode {
    const fn occupied(&self) -> bool {
        self.vmm || self.waiting
    }

    /// Place a launch; true when it is an attack (an earlier launch is pending or its VMM alive).
    const fn launch(&mut self) -> bool {
        if self.occupied() {
            return true;
        }
        if self.claim_held {
            self.waiting = true;
        } else {
            self.vmm = true;
        }
        false
    }

    /// `fault-vmm-kill` ends a live VMM and leaves its claim; with none alive it does nothing.
    /// Returns the row's offset, moved to when the VMM it ends is Running.
    fn kill(&mut self, at_ms: u64) -> u64 {
        if !self.vmm {
            return at_ms;
        }
        self.vmm = false;
        self.claim_held = true;
        at_ms.max(self.ready_at_ms)
    }

    /// `fault-volume-backing-drain` frees the claim unless a VMM is alive (the world skips it). A
    /// launch waiting on that claim polls it within a poll interval, creates its VMM, and the
    /// guest is ready at the next owner tick after.
    const fn drain(&mut self, at_ms: u64) {
        if self.vmm {
            return;
        }
        self.claim_held = false;
        if self.waiting {
            self.waiting = false;
            self.vmm = true;
            self.ready_at_ms = at_ms + CLAIM_RESUME_MS;
        }
    }

    /// `fault-volume-backing-node-reboot` ends every VMM and launch and releases every claim.
    fn reboot(&mut self) {
        *self = Self::default();
    }

    /// `restart-control-plane` ends every in-flight launch; a surviving VMM is reclaimed, which
    /// leaves its claim.
    const fn restart(&mut self) {
        self.claim_held |= self.occupied();
        self.vmm = false;
        self.waiting = false;
    }

    /// A launch that ends before its VMM exists (a failing command, or a control-plane restart
    /// while its `ensure` is parked) leaves nothing pending, unless it was an attack beside an
    /// earlier launch that is still there.
    const fn ended_before_vmm(&mut self, attack: bool) {
        if !attack {
            self.vmm = false;
            self.waiting = false;
        }
    }
}

/// Plan the single-writer or data-survives scenario: a pure function of the seed (ADR-0392).
/// Offsets and the runtime seed come from `schedule`; the op mix and slots from `workload`; the
/// classes, the number of fault units per class and their kinds from `faults`.
fn plan_mixed<R: MixedRows>(seed: RootSeed, kind: Kind) -> VolumePlan<R> {
    let invariant = kind.invariant();
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let budget = workload.gen_range(PLAN_ROWS);
    // One row of the budget is a launch, so a create failure always has one to precede.
    let capacity = budget - 1;
    let mut used = 0;
    let mut steps = Vec::new();
    let mut create_failures = 0_usize;
    for fault in draw_faults(&mut faults) {
        if used + fault.rows() > capacity {
            continue;
        }
        used += fault.rows();
        match fault {
            Fault::Step(step) => steps.push(step),
            Fault::CreateFailure => create_failures += 1,
        }
    }
    let mut fillers = 0_usize;
    while used < budget {
        steps.push(if fillers > 0 && workload.gen_range(0..8_u8) == 0 {
            Step::Restart
        } else {
            Step::Launch
        });
        fillers += 1;
        used += 1;
    }
    // Fisher-Yates over the steps: the order the groups fall in is part of the plan.
    for index in (1..steps.len()).rev() {
        steps.swap(index, workload.gen_range(0..=index));
    }

    let mut rows = Vec::new();
    let mut at_ms = 0_u64;
    let mut node = PlannedNode::default();
    for step in steps {
        at_ms += if workload.gen_range(0..16_u8) < 3 {
            schedule.gen_range(PASS_MS)
        } else {
            schedule.gen_range(SHORT_GAP_MS)
        };
        match step {
            Step::Launch => {
                let attack = node.launch();
                rows.push(R::launch(at_ms, attack));
            }
            Step::Kill => {
                at_ms = node.kill(at_ms);
                rows.push(R::kill(at_ms, workload.gen_range(KILL_SLOTS)));
            }
            Step::Drain => {
                node.drain(at_ms);
                rows.push(R::drain(at_ms));
            }
            Step::Reboot => {
                node.reboot();
                rows.push(R::reboot(at_ms));
            }
            Step::Restart => {
                node.restart();
                rows.push(R::restart(at_ms));
            }
            Step::CrashMidEnsure => {
                rows.push(R::pause_ensure(at_ms));
                let attack = node.launch();
                let mut next = at_ms + schedule.gen_range(GROUP_GAP_MS);
                rows.push(R::launch(next, attack));
                next += schedule.gen_range(GROUP_GAP_MS);
                rows.push(R::restart(next));
                node.ended_before_vmm(attack);
                node.restart();
                next += schedule.gen_range(GROUP_GAP_MS);
                rows.push(R::resume_ensure(next));
                at_ms = next;
            }
            Step::CommandFailure => {
                rows.push(R::fail_next_command(at_ms));
                let attack = node.launch();
                let next = at_ms + schedule.gen_range(GROUP_GAP_MS);
                rows.push(R::launch(next, attack));
                // The failed command leaves no VMM and no allocation in flight.
                node.ended_before_vmm(attack);
                at_ms = next;
            }
        }
    }
    for _ in 0..create_failures {
        if !arm_create_failure(&mut rows, &mut faults) {
            // Every plain launch already has its failure: the unplaced row is one more launch,
            // so the plan keeps the row budget it drew.
            at_ms += schedule.gen_range(SHORT_GAP_MS);
            let attack = node.launch();
            rows.push(R::launch(at_ms, attack));
        }
    }
    rows.push(R::heal(at_ms + HEAL_AFTER_MS));
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// Plan the no-drain scenario: the first launch, the kill of its VMM, the successor, and the drain
/// at a seeded offset inside the bound. The `vmm-fault` class, when the swarm chooses it, arms the
/// create failure right before the successor's launch.
fn plan_no_drain(seed: RootSeed) -> VolumePlan<VolumeNoDrainRow> {
    let invariant = Kind::NoDrain.invariant();
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let kill_at = schedule.gen_range(KILL_AFTER_LAUNCH_MS);
    let successor_at = kill_at + schedule.gen_range(SUCCESSOR_AFTER_KILL_MS);
    let drain_at = successor_at + schedule.gen_range(DRAIN_AFTER_SUCCESSOR_MS);
    let mut rows = vec![
        VolumeNoDrainRow::Launch { at_ms: 0 },
        VolumeNoDrainRow::FaultVmmKill { at_ms: kill_at, slot: 0 },
        VolumeNoDrainRow::Launch { at_ms: successor_at },
        VolumeNoDrainRow::FaultVolumeBackingDrain { at_ms: drain_at },
    ];
    for chosen in draw_swarm(&mut faults, &DECLARED, NO_DRAIN_CREATE_FAILURES_MAX) {
        if chosen.class != FaultClass::VmmFault {
            continue;
        }
        for _ in 0..chosen.rows {
            // Right before the successor's launch, never before the first: the first launch must
            // create its VMM, so the kill leaves the dead claim the scenario is about. The
            // successor waits on that claim, then its create (after the drain) is the one the
            // VMM refuses; the owner restarts it and the retry attaches.
            let successor = rows
                .iter()
                .rposition(|row| matches!(row, VolumeNoDrainRow::Launch { .. }))
                .unwrap_or_else(|| unreachable!("a no-drain plan holds its successor launch"));
            let at_ms = Row::at_ms(&rows[successor]);
            rows.insert(successor, VolumeNoDrainRow::FaultVmmCreateFailure { at_ms });
        }
    }
    rows.push(VolumeNoDrainRow::Heal { at_ms: drain_at + HEAL_AFTER_MS });
    TimelineFile::planned(invariant, seed, draws, rows)
}

// ---------------------------------------------------------------------------
// The oracles: pure functions over what the world observed
// ---------------------------------------------------------------------------

/// What the world observed of the node at a read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Observed {
    /// The volume each `Vmm::create` was asked to attach, in order.
    attachments: Vec<Option<VolumeAttachment>>,
    volumes_created: usize,
    /// Creates that found the claim held.
    refused_while_held: usize,
    alive: usize,
    /// The most VMM processes alive at once at any sampled point of the run.
    peak_alive: usize,
}

/// A launch only creates its VMM once the claim was free, and at most one VMM is alive.
fn check_single_writer(seen: &Observed) -> Result<(), String> {
    if seen.attachments.iter().any(Option::is_none) {
        return Err("a launch that declares a volume must hold it through its VMM".to_owned());
    }
    if seen.alive.max(seen.peak_alive) > 1 {
        return Err("two writers were alive at once".to_owned());
    }
    if seen.refused_while_held > 0 {
        return Err("a launch reached the VMM while the claim was held".to_owned());
    }
    Ok(())
}

/// One volume is ever created and every launch attaches its one device.
fn check_data_survives(seen: &Observed) -> Result<(), String> {
    let devices: BTreeSet<_> =
        seen.attachments.iter().flatten().map(|a| a.device.clone()).collect();
    if seen.attachments.iter().any(Option::is_none) {
        return Err("every launch must attach the volume's one device".to_owned());
    }
    if seen.volumes_created > 1 {
        return Err("a second volume was created for the workload".to_owned());
    }
    if !seen.attachments.is_empty() && seen.volumes_created == 0 {
        return Err("a launch attached a volume nobody created".to_owned());
    }
    if devices.len() > 1 {
        return Err("launches attached different devices".to_owned());
    }
    Ok(())
}

/// While the dead holder's claim is undrained the successor neither returns nor creates a second
/// VMM; no `start` ever returns a failure charged to the claim or the pool. `drained` is false
/// only while the successor is waiting on a dead holder's claim it met when it began.
fn check_no_drain_safety(
    seen: &Observed,
    drained: bool,
    successor_finished: bool,
    failures: usize,
) -> Result<(), String> {
    if failures > 0 {
        return Err("a start returned a failure: a drain failure is charged".to_owned());
    }
    if !drained && successor_finished {
        return Err("the successor ended before the claim drained".to_owned());
    }
    if !drained && seen.attachments.len() > 1 {
        return Err("the replacement must wait for the claim, not create a second VMM".to_owned());
    }
    Ok(())
}

/// After the drain the successor attaches: the VMM accepted its create. A create the claim
/// refused, or the injected failure, leaves no VMM behind, however many creates it asked for.
const fn check_successor_attached(accepted: bool) -> Result<(), &'static str> {
    if accepted {
        Ok(())
    } else {
        Err("a successor whose create failed after the drain never attached")
    }
}

/// Once the claim drained, the replacement attached and its start completed.
fn check_no_drain_liveness(seen: &Observed, successor_finished: bool) -> Result<(), String> {
    if seen.attachments.len() < 2 {
        return Err("the replacement must eventually attach once the claim drains".to_owned());
    }
    if !successor_finished {
        return Err("the replacement's start must complete once its guest is ready".to_owned());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The world
// ---------------------------------------------------------------------------

/// The 1-based allocation ordinal of the spec trace for the 0-based launch `index`.
const fn spec_ordinal(index: u32) -> u32 {
    index + 1
}

/// The raw effects the world observed at the owner and its driven ports, in observation order,
/// shared by the ports that observe them (ADR-0401). The world's own steps are closed over it.
#[derive(Debug, Default)]
struct EffectLog {
    /// Effects of the step in progress.
    effects: Vec<VolumeEffect>,
    /// An observation with no spec effect: the trace leaves validation.
    unmapped: bool,
    /// The allocation ordinal whose `start` holds the launch lane; 0 before any.
    current: u32,
    /// The `ensure` in flight was seen parked after its create, which is already recorded.
    created_logged: bool,
    /// The last claim each allocation's launch read, so a poll that finds the same claim is one
    /// observation.
    last_claim: BTreeMap<u32, LaunchClaim>,
}

type SharedLog = Arc<Mutex<EffectLog>>;

impl EffectLog {
    /// A `VmDriver::start` returned. An outcome with no spec action (a failure the driver
    /// classifies no further) takes the trace out of validation.
    fn returned(&mut self, alloc: u32, outcome: Outcome) {
        let outcome = match outcome {
            Outcome::Ok => StartOutcome::Ok,
            Outcome::HeldVolume => StartOutcome::HeldVolume,
            Outcome::VolumeUnavailable => StartOutcome::VolumeUnavailable,
            Outcome::CommandFailed => StartOutcome::CommandFailed,
            Outcome::BootDeadlineExceeded => StartOutcome::BootDeadlineExceeded,
            // The failure is already recorded as `VmmCreateRefused` at the `Vmm` double, which is
            // the spec's `VmmSpawnFail` and ends the launch: the return carries no outcome of its
            // own.
            Outcome::CreateFailed => return,
            // No pinned effect maps this outcome to a spec action (any other failure): the trace
            // leaves validation.
            Outcome::Other => {
                self.unmapped = true;
                return;
            }
        };
        self.effects.push(VolumeEffect::StartReturned { alloc, outcome });
    }
}

/// The pool as the driver sees it: the probe's backing underneath, recording the calls the launch
/// makes (`ensure`'s create and activate, each claim read it makes) in the order it made them.
struct RecordingBacking {
    inner: Arc<dyn VolumeBacking>,
    /// The holders' liveness: the `Vmm` double's view of the claim.
    vmm: SimVmm,
    pool: SimVolumeBacking,
    log: SharedLog,
}

#[async_trait]
impl VolumeFacts for RecordingBacking {
    async fn presence(&self, workload: &WorkloadId) -> Result<VolumePresence, VolumeBackingError> {
        self.inner.presence(workload).await
    }
}

#[async_trait]
impl VolumeBacking for RecordingBacking {
    async fn ensure(
        &self,
        workload: &WorkloadId,
        size: VolumeSize,
    ) -> Result<PathBuf, VolumeBackingError> {
        let before = self.pool.volumes_created();
        self.log.lock().created_logged = false;
        let result = self.inner.ensure(workload, size).await;
        let created = self.pool.volumes_created() > before;
        let mut log = self.log.lock();
        let alloc = log.current;
        let create_pending = !log.created_logged;
        if result.is_ok() || created {
            if create_pending {
                log.effects.push(VolumeEffect::EnsureCreated { alloc });
            }
            if result.is_ok() {
                log.effects.push(VolumeEffect::EnsureActivated { alloc });
            }
        }
        drop(log);
        result
    }

    async fn claim_state(&self, workload: &WorkloadId) -> Result<ClaimState, VolumeBackingError> {
        let state = self.inner.claim_state(workload).await?;
        let claim = match state {
            ClaimState::Free => LaunchClaim::Free,
            ClaimState::Held if self.vmm.live_pids().is_empty() => LaunchClaim::HeldDead,
            ClaimState::Held => LaunchClaim::HeldLive,
        };
        let mut log = self.log.lock();
        let alloc = log.current;
        if log.last_claim.insert(alloc, claim) != Some(claim) {
            log.effects.push(VolumeEffect::ClaimObserved { alloc, claim });
        }
        drop(log);
        Ok(state)
    }

    async fn reclaim(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        self.inner.reclaim(workload).await
    }
}

/// An effect the recording `Vmm` double saw, in the order it saw them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Claim {
        alloc: u32,
        claim: &'static str,
    },
    Accepted {
        alloc: u32,
    },
    Refused {
        alloc: u32,
    },
    /// The VMM refused the create for a reason of its own (no process was left behind).
    Failed {
        alloc: u32,
    },
}

/// The `Vmm` the node composes in simulation: `SimVmm` underneath, recording the volume each
/// `create` was asked to attach, and playing the kernel's verdict on the claim (Cloud Hypervisor's
/// `O_EXCL` open: refused while the claim is held, taken otherwise).
struct RecordingVmm {
    inner: SimVmm,
    pool: SimVolumeBacking,
    workload: WorkloadId,
    creates: Mutex<Vec<Option<VolumeAttachment>>>,
    events: Mutex<Vec<Seen>>,
    refused_while_held: AtomicUsize,
    log: SharedLog,
}

impl RecordingVmm {
    /// Whether the double failed the create of launch `alloc` by injection.
    fn create_failed(&self, alloc: u32) -> bool {
        self.events.lock().contains(&Seen::Failed { alloc })
    }
}

const fn alloc_ordinal(cid: GuestCid) -> u32 {
    cid.get().saturating_sub(GUEST_CID_BASE + 2)
}

#[async_trait]
impl Vmm for RecordingVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> Result<(), VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        let alloc = alloc_ordinal(cid);
        self.creates.lock().push(config.volume.clone());
        let mut holds_claim = false;
        if config.volume.is_some() {
            match self.pool.claim_state(&self.workload).await {
                Ok(ClaimState::Free) => {
                    self.events.lock().push(Seen::Claim { alloc, claim: "free" });
                    self.pool.hold_claim(&self.workload);
                    holds_claim = true;
                }
                Ok(ClaimState::Held) => {
                    let claim =
                        if self.inner.live_pids().is_empty() { "held-dead" } else { "held-live" };
                    self.events.lock().push(Seen::Claim { alloc, claim });
                    self.events.lock().push(Seen::Refused { alloc });
                    self.refused_while_held.fetch_add(1, Ordering::SeqCst);
                    return Err(VmmError::Create {
                        detail: "the volume's exclusive claim is held (EBUSY)".to_owned(),
                    });
                }
                Err(error) => {
                    self.events.lock().push(Seen::Refused { alloc });
                    return Err(VmmError::Create { detail: format!("no device node: {error}") });
                }
            }
        }
        let created = self.inner.create(config, cid).await;
        if created.is_ok() {
            self.events.lock().push(Seen::Accepted { alloc });
            self.log
                .lock()
                .effects
                .push(VolumeEffect::VmmCreateAccepted { alloc: spec_ordinal(alloc) });
        } else {
            self.log
                .lock()
                .effects
                .push(VolumeEffect::VmmCreateRefused { alloc: spec_ordinal(alloc) });
            // A create that fails leaves no process behind, so the claim it took is closed with
            // it (a failed spawn closes the device's file descriptor).
            if holds_claim {
                self.pool.drain(&self.workload);
            }
            self.events.lock().push(Seen::Failed { alloc });
        }
        created
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

/// What `VmDriver::start` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    HeldVolume,
    VolumeUnavailable,
    CommandFailed,
    /// The guest sent no READY within the boot deadline.
    BootDeadlineExceeded,
    /// The `Vmm` double failed the create by injection (a failure of its own, not a held claim).
    CreateFailed,
    Other,
}

impl Outcome {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::HeldVolume => "held-volume",
            Self::VolumeUnavailable => "volume-unavailable",
            Self::CommandFailed => "command-failed",
            Self::BootDeadlineExceeded => "boot-deadline-exceeded",
            Self::CreateFailed => "create-failed",
            Self::Other => "other",
        }
    }

    /// The outcome of a start that was not an injected create failure; that one is observed at the
    /// `Vmm` double ([`RecordingVmm::create_failed`]), not read from the error's class.
    const fn of(result: &Result<(), DriverError>) -> Self {
        match result {
            Ok(()) => Self::Ok,
            Err(DriverError::StartRejected { failure }) => match &failure.class {
                DriverStartClass::Vm(VmStartFailure::VolumeUnavailable { cause }) => match cause {
                    VolumeUnavailableCause::Held => Self::HeldVolume,
                    VolumeUnavailableCause::PoolCommandFailed { .. } => Self::CommandFailed,
                    _ => Self::VolumeUnavailable,
                },
                DriverStartClass::Vm(VmStartFailure::BootDeadlineExceeded { .. }) => {
                    Self::BootDeadlineExceeded
                }
                _ => Self::Other,
            },
            Err(_) => Self::Other,
        }
    }
}

/// One spawned `VmDriver::start`. It holds its workload's launch lane for the whole start.
struct Launch {
    index: u32,
    token: LaunchToken,
    start: Option<tokio::task::JoinHandle<Outcome>>,
    outcome: Option<Outcome>,
    /// Restarts that led to this launch: 0 for a row's launch.
    attempt: u32,
}

/// A restart the owner owes a launch whose create the VMM refused.
struct Restart {
    /// The sim time the backoff ends.
    due: Duration,
    /// The launch ordinal that failed.
    parent: u32,
    attempt: u32,
}

pub(crate) struct VolumeWorld<R> {
    scenario: PhantomData<fn(&R)>,
    kind: Kind,
    _tmp: TempDir,
    root: PathBuf,
    workload: WorkloadId,
    ids: rand_chacha::ChaCha8Rng,
    vmm: SimVmm,
    recorder: Arc<RecordingVmm>,
    io: Arc<SimBeaconIo>,
    clock: SimClock,
    pool: SimVolumeBacking,
    driver: VmDriver,
    next: u32,
    /// The workload's launch lane: one `start` at a time, in arrival order.
    lane: Arc<LaneMutex<()>>,
    /// Launches the control plane has begun and not ended; a restart ends them all.
    pending: Vec<Launch>,
    /// Launches whose guest READY has been played.
    readied: BTreeSet<u32>,
    pacer: TickPacer,
    /// How many of the recorder's events and of the pool's created volumes the trace holds.
    reported_events: usize,
    reported_volumes: usize,
    /// What the world observed at the last read; the creates it holds grow with the recorder's.
    seen: Observed,
    /// A killed VMM's claim lingers undrained.
    dead_claim: bool,
    /// The successor of the no-drain plan began while a dead holder's claim was undrained.
    successor_met_dead_claim: bool,
    /// Starts that returned a failure other than a create the VMM double failed by injection: a
    /// held-claim refusal is charged here.
    failures: usize,
    /// The launch ordinals of the successor in the no-drain plan: the successor and the restarts
    /// the owner made of it, in order.
    successor: Vec<u32>,
    /// Sim time elapsed through the driver's advances.
    elapsed: Duration,
    /// Restarts owed to launches whose create failed; they outlive a control-plane restart.
    restarts: Vec<Restart>,
    /// The most VMM processes alive at once at any point the world sampled: every owner tick and
    /// row response, and before any row that ends a process.
    peak_alive: usize,
    /// The effects the ports and the world observed in the step in progress.
    log: SharedLog,
    /// The closed steps of the run: each with an effect, and the claim read at its end.
    steps: Vec<SpecStep<VolumeEffect>>,
    /// A launch began while an earlier launch was in flight or its VMM was alive: the spec's
    /// `WlStart` guard did not hold, so the trace leaves validation (never a Quint rejection).
    guard_violated: bool,
    /// The launches that ran and returned: the spec's count basis (a launch the control plane
    /// lost before it returned is abandoned and charges nothing).
    ran: u32,
}

impl<R: VolumeRows> VolumeWorld<R> {
    async fn build(plan: &VolumePlan<R>, kind: Kind) -> Result<Self, Violation> {
        Self::start(plan, kind).await.map_err(violation)
    }

    async fn start(plan: &VolumePlan<R>, kind: Kind) -> Result<Self, String> {
        let mut ids = rand_chacha::ChaCha8Rng::seed_from_u64(plan.draws.ids_seed);
        let workload = WorkloadId::new(&format!("vol-{:08x}", ids.next_u32()))
            .map_err(|error| format!("workload id: {error}"))?;
        let tmp = TempDir::new().map_err(|e| format!("tempdir: {}", e.kind()))?;
        let root = tmp.path().to_path_buf();
        std::fs::write(root.join("master.img"), b"deterministic-fixture-rootfs-bytes")
            .map_err(|e| format!("stage rootfs: {}", e.kind()))?;
        let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
        header[..4].copy_from_slice(b"\x7fELF");
        std::fs::write(root.join("vmlinuz"), &header)
            .map_err(|e| format!("stage kernel: {}", e.kind()))?;
        let clock = SimClock::new();
        let vmm = SimVmm::new(Arc::new(clock.clone()));
        let pool = SimVolumeBacking::with_capacity(volume_size_gib(1024));
        let log: SharedLog = Arc::new(Mutex::new(EffectLog::default()));
        let recorder = Arc::new(RecordingVmm {
            inner: vmm.clone(),
            pool: pool.clone(),
            workload: workload.clone(),
            creates: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            refused_while_held: AtomicUsize::new(0),
            log: Arc::clone(&log),
        });
        let io = Arc::new(SimBeaconIo::stepped(vmm.clone()));
        let driver = Self::build_driver(&root, &recorder, &io, &clock, &pool).await?;
        let mut world = Self {
            scenario: PhantomData,
            kind,
            _tmp: tmp,
            root,
            workload,
            ids,
            vmm,
            recorder,
            io,
            clock,
            pool,
            driver,
            next: 0,
            lane: Arc::new(LaneMutex::new(())),
            pending: Vec::new(),
            readied: BTreeSet::new(),
            pacer: TickPacer::new(OWNER_TICK),
            reported_events: 0,
            reported_volumes: 0,
            seen: Observed {
                attachments: Vec::new(),
                volumes_created: 0,
                refused_while_held: 0,
                alive: 0,
                peak_alive: 0,
            },
            dead_claim: false,
            successor_met_dead_claim: false,
            failures: 0,
            successor: Vec::new(),
            elapsed: Duration::ZERO,
            restarts: Vec::new(),
            peak_alive: 0,
            log,
            steps: Vec::new(),
            guard_violated: false,
            ran: 0,
        };
        world.log.lock().effects.push(VolumeEffect::Declared);
        world.close_step().await.map_err(|violation| violation.cause)?;
        Ok(world)
    }

    async fn build_driver(
        root: &std::path::Path,
        recorder: &Arc<RecordingVmm>,
        io: &Arc<SimBeaconIo>,
        clock: &SimClock,
        pool: &SimVolumeBacking,
    ) -> Result<VmDriver, String> {
        // The pinned seam: the pool reaches the driver as a probe result.
        let volumes = SimVolumePoolProbe::composed(pool.clone())
            .probe()
            .await
            .map_err(|e| format!("the sim pool probe composes: {e}"))?
            .map(|inner| {
                Arc::new(RecordingBacking {
                    inner,
                    vmm: recorder.inner.clone(),
                    pool: pool.clone(),
                    log: Arc::clone(&recorder.log),
                }) as Arc<dyn VolumeBacking>
            });
        let intake = BeaconIntake::bind(
            Arc::clone(io) as Arc<dyn BeaconIo>,
            VsockListenPort::KernelAssigned,
        )
        .await
        .map_err(|e| format!("the sim beacon listener binds: {e}"))?;
        let wiring =
            overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::new(clock.clone()));
        if !wiring.supervisor().open_after_boot() {
            return Err("the EXEC gate did not open".to_owned());
        }
        let board = Arc::new(GuestListenerBoard::new());
        let probe_runner = Arc::new(ProbeRunner::new(
            Arc::new(SimTcpProber::new()),
            Arc::new(SimHttpProber::new()),
            Arc::new(SimClock::new()),
            Arc::new(SimObservationStore::single_peer(
                NodeId::new("node-volume-launch").map_err(|e| format!("node id: {e}"))?,
            )) as Arc<dyn ObservationStore>,
            Arc::new(SimGuestStreamDial::new()),
            Arc::clone(&board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
        ));
        Ok(VmDriver::new(
            Arc::clone(recorder) as Arc<dyn Vmm>,
            Arc::new(clock.clone()),
            Arc::new(SimCgroupFs::new()),
            Arc::new(SimCgroupAccounting::new()),
            probe_runner,
            wiring.gate(),
            VmHostLayout {
                cgroup_root: root.join("cgroup"),
                run_dir_root: root.join("run"),
                clone_index_dir: root.join("clone-index"),
                clone_staging_dir: root.join("clone-staging"),
                arch: HostArch::X86_64,
                confinement: VmConfinement::confined(
                    VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
                    1024,
                ),
            },
            intake,
            board,
            volumes,
            Arc::new(crate::SimVmHostState::new()),
            false,
        ))
    }

    fn cid(index: u32) -> Result<GuestCid, String> {
        GuestCid::new(GUEST_CID_BASE + 2 + index)
            .map_err(|error| format!("guest CID of launch {index}: {error:?}"))
    }

    /// A launch token from the `ids` draws: sixteen non-zero-in-aggregate bytes.
    fn token(&mut self) -> Result<LaunchToken, String> {
        let mut bytes = [0_u8; 16];
        self.ids.fill_bytes(&mut bytes);
        bytes[0] |= 1;
        LaunchToken::from_bytes(bytes).map_err(|error| format!("launch token: {error:?}"))
    }

    fn spec(&self, index: u32, token: LaunchToken) -> Result<AllocationSpec, String> {
        Ok(AllocationSpec {
            declared_listeners: Vec::new(),
            alloc: AllocationId::new(&format!("vol-alloc-{index}"))
                .map_err(|error| format!("alloc id: {error}"))?,
            identity: SpiffeId::for_workload(&self.workload),
            driver: DriverPayload::Vm(VmPayload {
                volume: Some(VolumePayload {
                    workload: self.workload.clone(),
                    size: volume_size_gib(40),
                }),
                command: "/sbin/init".to_owned(),
                args: vec![],
                kernel: self.root.join("vmlinuz"),
                rootfs: self.root.join("master.img"),
                nested_virtualization: false,
            }),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            probe_descriptors: Vec::new(),
            transport: Some(GuestTransportAssignment::new(
                Ipv4Addr::new(100, 95, 0, 2 + (index % 200) as u8),
                Ipv4Addr::new(100, 95, 0, 1),
                Self::cid(index)?,
                token,
                GuestFlowPorts::new(VsockPort::new(50_240), VsockPort::new(50_243))
                    .map_err(|error| format!("flow ports: {error:?}"))?,
            )),
        })
    }

    /// Spawn `VmDriver::start` of the next allocation, declaring the workload's volume. The task
    /// takes the workload's launch lane first, so it starts only once every earlier launch of the
    /// workload has returned or been ended.
    fn begin(&mut self) -> Result<(), Violation> {
        self.spawn(0, None)
    }

    /// Spawn the next allocation's start: a row's launch (`attempt` 0) or the owner's restart of
    /// the launch `parent` (a fresh allocation, the same path, so the claim is acquired anew).
    fn spawn(&mut self, attempt: u32, parent: Option<u32>) -> Result<(), Violation> {
        let index = self.next;
        self.next += 1;
        let token = self.token().map_err(violation)?;
        let spec = self.spec(index, token).map_err(violation)?;
        // The spec's `WlStart` guards: no allocation is non-terminal (no start in flight, no VMM
        // alive: a surviving orphan is a live VMM too) and the restart budget admits a launch
        // (`budgetMayRestart`: the launches that ran are below the spec's ceiling).
        let in_flight = self
            .pending
            .iter()
            .any(|launch| launch.start.as_ref().is_some_and(|start| !start.is_finished()));
        let budget_spent = self.ran > RESTART_BACKOFF_CEILING;
        if in_flight || !self.vmm.live_pids().is_empty() || budget_spent {
            self.guard_violated = true;
        }
        let alloc = spec_ordinal(index);
        self.log.lock().effects.push(VolumeEffect::LaunchBegun { alloc });
        let driver = self.driver.clone();
        let lane = Arc::clone(&self.lane);
        let log = Arc::clone(&self.log);
        let recorder = Arc::clone(&self.recorder);
        let start = tokio::spawn(async move {
            let _lane = lane.lock_owned().await;
            log.lock().current = alloc;
            let result = driver
                .start(&spec, &crate::adapters::SimLaunchSupersession::new())
                .await
                .map(|_| ());
            let outcome = if recorder.create_failed(index) {
                Outcome::CreateFailed
            } else {
                Outcome::of(&result)
            };
            log.lock().returned(alloc, outcome);
            outcome
        });
        self.pending.push(Launch { index, token, start: Some(start), outcome: None, attempt });
        if self.kind == Kind::NoDrain {
            if index == 1 {
                self.successor_met_dead_claim = self.dead_claim;
            }
            if index == 1 || parent.is_some_and(|parent| self.successor.contains(&parent)) {
                self.successor.push(index);
            }
        }
        Ok(())
    }

    /// The owner's restarts whose backoff ended: each is a fresh allocation through `start`.
    fn restart_failed_creates(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let now = self.elapsed;
        let (due, later): (Vec<Restart>, Vec<Restart>) =
            std::mem::take(&mut self.restarts).into_iter().partition(|restart| restart.due <= now);
        self.restarts = later;
        for restart in due {
            trace.scenario(
                "owner-restarted-failed-launch",
                format!("alloc={} after={}", self.next, restart.parent),
            );
            self.spawn(restart.attempt, Some(restart.parent))?;
        }
        Ok(())
    }

    /// A control-plane restart: every in-flight launch is gone (the process that ran them is), and
    /// the driver is rebuilt over the same node (the same VMM processes, the same pool) and probes
    /// the pool again.
    async fn control_plane_restart(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.log.lock().effects.push(VolumeEffect::ControlPlaneRestarted);
        self.reclaim_orphans();
        self.rebuild_after_restart(trace).await
    }

    /// The restart's boot reclamation: a VMM that outlived the control plane that launched it is
    /// ended (its claim lingers until a drain, as a killed VMM's does).
    fn reclaim_orphans(&mut self) {
        for pid in self.vmm.live_pids() {
            let index = self.alloc_of(pid);
            self.vmm.exit_process(pid, Some(9), None);
            self.dead_claim = true;
            self.log
                .lock()
                .effects
                .push(VolumeEffect::OrphanReclaimed { alloc: spec_ordinal(index) });
        }
    }

    /// End every in-flight launch and rebuild the driver over the same node.
    async fn rebuild_after_restart(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let mut ended = 0_usize;
        for launch in &mut self.pending {
            if let Some(start) = launch.start.take() {
                start.abort();
                ended += 1;
            }
        }
        self.pending.clear();
        self.lane = Arc::new(LaneMutex::new(()));
        // Let the aborted tasks drop before the successor driver exists.
        settle().await;
        self.driver =
            Self::build_driver(&self.root, &self.recorder, &self.io, &self.clock, &self.pool)
                .await
                .map_err(violation)?;
        trace.scenario("control-plane-restarted", format!("launches-ended={ended}"));
        Ok(())
    }

    /// The VMM process holding `cid`'s vsock device, once the launch reached `Vmm::create`.
    fn holder(&self, index: u32) -> Option<u32> {
        let cid = Self::cid(index).ok()?;
        self.vmm.vsock_device_holders().get(&cid).copied()
    }

    /// Play the guest's READY for a launch whose VMM exists, so its start completes: queue,
    /// accept, read.
    async fn play_ready(&self, index: u32, token: LaunchToken, pid: u32) {
        let Ok(cid) = Self::cid(index) else { return };
        let key =
            BeaconConnKey { peer_cid: cid, peer_port: VsockPort::new(GUEST_SOURCE_PORT + index) };
        let ready = format!("READY pid=1 port=1234 launch={token}");
        if self.io.queue_connection(key, pid, &[ready.as_str()]).is_err() {
            return;
        }
        settle().await;
        self.io.release_accept();
        settle().await;
        if self.io.release_read(key) {
            self.log.lock().effects.push(VolumeEffect::GuestReady { alloc: spec_ordinal(index) });
            settle().await;
        }
    }

    /// The world's response to a VMM appearing: play READY for every in-flight launch whose VMM
    /// exists, run the node to quiescence, and trace what the owners and ports did since the last
    /// response.
    async fn respond(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.restart_failed_creates(trace)?;
        settle().await;
        self.record_parked_create();
        let attached: Vec<(u32, LaunchToken, u32)> = self
            .pending
            .iter()
            .filter(|launch| !self.readied.contains(&launch.index))
            .filter_map(|launch| Some((launch.index, launch.token, self.holder(launch.index)?)))
            .collect();
        for (index, token, pid) in attached {
            self.readied.insert(index);
            self.play_ready(index, token, pid).await;
            trace.scenario("guest-ready", format!("alloc={index}"));
        }
        settle().await;
        self.sample_alive();
        self.report(trace).await;
        Ok(())
    }

    /// An `ensure` parked after its create has made its create call: that call is an effect now,
    /// and the call's own return then records only the activation.
    fn record_parked_create(&self) {
        if !self.pool.ensure_parked(&self.workload) {
            return;
        }
        let mut log = self.log.lock();
        if !log.created_logged {
            let alloc = log.current;
            log.effects.push(VolumeEffect::EnsureCreated { alloc });
            log.created_logged = true;
        }
    }

    /// Close the step in progress: with any effect observed, record it with the claim read at its
    /// end through the pool's `claim_state`; a step with no effect (time passing) is not recorded.
    async fn close_step(&mut self) -> Result<(), Violation> {
        let effects = std::mem::take(&mut self.log.lock().effects);
        if effects.is_empty() {
            return Ok(());
        }
        let claim = match self.pool.claim_state(&self.workload).await {
            Ok(ClaimState::Free) => ClaimRead::Free,
            Ok(_) => ClaimRead::Held,
            Err(VolumeBackingError::NotFound { .. }) => ClaimRead::NotFound,
            Err(error) => return Err(violation(format!("claim state read: {error}"))),
        };
        self.steps.push(SpecStep { effects, state: claim });
        Ok(())
    }

    /// Trace the effects the recording double saw, the volumes the pool created and the starts
    /// that returned, in the order the ports saw them.
    async fn report(&mut self, trace: &mut Trace) {
        let unreported: Vec<Seen> = self.recorder.events.lock()[self.reported_events..].to_vec();
        self.reported_events += unreported.len();
        for seen in unreported {
            match seen {
                Seen::Claim { alloc, claim } => {
                    trace.scenario("claim-observed", format!("alloc={alloc} claim={claim}"));
                }
                Seen::Accepted { alloc } => {
                    trace.scenario("vmm-create-accepted", format!("alloc={alloc}"));
                }
                Seen::Refused { alloc } => {
                    trace.scenario("vmm-create-refused", format!("alloc={alloc}"));
                }
                Seen::Failed { alloc } => {
                    trace.scenario("vmm-create-failed", format!("alloc={alloc}"));
                }
            }
        }
        let volumes = self.pool.volumes_created();
        if volumes > self.reported_volumes {
            let holder = self
                .pending
                .iter()
                .find(|launch| launch.outcome.is_none())
                .map_or_else(|| "-".to_owned(), |launch| launch.index.to_string());
            trace.scenario("ensure-created", format!("alloc={holder} volumes={volumes}"));
            self.reported_volumes = volumes;
        }
        for launch in &mut self.pending {
            if launch.outcome.is_some()
                || !launch.start.as_ref().is_some_and(tokio::task::JoinHandle::is_finished)
            {
                continue;
            }
            let Some(start) = launch.start.take() else { continue };
            let outcome = start.await.unwrap_or(Outcome::Other);
            launch.outcome = Some(outcome);
            self.ran += 1;
            if outcome == Outcome::CreateFailed && launch.attempt < RESTART_BACKOFF_CEILING {
                self.restarts.push(Restart {
                    due: self.elapsed + RESTART_BACKOFF_DURATION,
                    parent: launch.index,
                    attempt: launch.attempt + 1,
                });
            }
            // An injected create failure is a start failure of its own cause; the oracle counts
            // every other failure, a held-claim refusal included.
            if !matches!(outcome, Outcome::Ok | Outcome::CreateFailed) {
                self.failures += 1;
            }
            trace.scenario(
                "start-returned",
                format!("alloc={} outcome={}", launch.index, outcome.as_str()),
            );
        }
    }

    /// What the world observes of the node now. The creates the recorder saw since the last read
    /// are appended; the earlier ones are not copied again.
    fn observed(&mut self) -> &Observed {
        {
            let creates = self.recorder.creates.lock();
            self.seen.attachments.extend(creates[self.seen.attachments.len()..].iter().cloned());
        }
        self.seen.volumes_created = self.pool.volumes_created();
        self.seen.refused_while_held = self.recorder.refused_while_held.load(Ordering::SeqCst);
        self.seen.alive = self.vmm.live_pids().len();
        self.seen.peak_alive = self.peak_alive;
        &self.seen
    }

    /// Record the live VMM count: the peak is what the single-writer oracle checks, so a writer
    /// that a later kill ends is still seen.
    fn sample_alive(&mut self) {
        self.peak_alive = self.peak_alive.max(self.vmm.live_pids().len());
    }

    /// Whether the VMM accepted the successor's create.
    fn successor_attached(&self) -> bool {
        self.recorder
            .events
            .lock()
            .iter()
            .any(|seen| matches!(seen, Seen::Accepted { alloc } if self.successor.contains(alloc)))
    }

    /// The successor's latest launch returned and the owner owes it no restart.
    fn successor_finished(&self) -> bool {
        self.successor.last().is_some_and(|index| {
            self.pending.iter().any(|launch| launch.index == *index && launch.outcome.is_some())
                && !self.restarts.iter().any(|restart| restart.parent == *index)
        })
    }

    /// The allocation ordinal whose VMM is the live process `pid`. Every VMM this world creates
    /// holds its CID's vsock device from `Vmm::create` until it exits, and the world creates no
    /// bare process, so a live process always holds one.
    fn alloc_of(&self, pid: u32) -> u32 {
        self.vmm.vsock_device_holders().into_iter().find(|(_, holder)| *holder == pid).map_or_else(
            || unreachable!("live VMM process {pid} holds no vsock device"),
            |(cid, _)| alloc_ordinal(cid),
        )
    }

    fn kill_all(&self) {
        for pid in self.vmm.live_pids() {
            self.vmm.exit_process(pid, Some(9), None);
        }
    }

    /// Drain the dead holder's claim: a live process's `O_EXCL` open cannot be released, so the
    /// drain has no effect while a VMM is alive. The trace records what the drain released.
    async fn drain(&mut self, trace: &mut Trace) {
        let live = self.vmm.live_pids().len();
        if live > 0 {
            trace.scenario("claim-drain-skipped", format!("live-vmms={live}"));
            return;
        }
        let held = matches!(self.pool.claim_state(&self.workload).await, Ok(ClaimState::Held));
        self.pool.drain(&self.workload);
        self.dead_claim = false;
        if held {
            self.log.lock().effects.push(VolumeEffect::ClaimDrained);
            trace.scenario("claim-drained", "claim=held->free");
        }
    }

    /// The `fault-vmm-kill` row: kill the live VMM at `slot`, if any.
    fn kill_vmm(&mut self, slot: u32, trace: &mut Trace) {
        let live = self.vmm.live_pids();
        let victim =
            usize::try_from(slot).ok().and_then(|slot| live.get(slot % live.len().max(1)).copied());
        match victim {
            Some(pid) => {
                let index = self.alloc_of(pid);
                self.vmm.exit_process(pid, Some(9), None);
                self.dead_claim = true;
                self.log
                    .lock()
                    .effects
                    .push(VolumeEffect::VmmKilled { alloc: spec_ordinal(index) });
                trace.scenario("vmm-killed", format!("alloc={index}"));
            }
            None => trace.scenario("vmm-kill-skipped", "no live VMM"),
        }
    }

    /// The `fault-volume-backing-node-reboot` row.
    async fn node_reboot(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let ended = self.vmm.live_pids().len();
        self.kill_all();
        self.pool.node_reboot();
        self.dead_claim = false;
        trace.scenario("node-rebooted", format!("vmms-ended={ended}"));
        self.log.lock().effects.push(VolumeEffect::NodeRebooted);
        // A reboot takes the control plane with it.
        self.rebuild_after_restart(trace).await
    }

    fn pause_ensure_after_create(&self) {
        self.pool.pause_ensure_after_create(&self.workload);
    }

    fn resume_ensure(&self) {
        self.pool.resume_ensure(&self.workload);
    }

    fn fail_next_command(&self) {
        self.pool.fail_next_command();
    }

    /// The `fault-vmm-create-failure` row: the next `Vmm::create` fails once.
    fn fail_next_create(&self) {
        self.vmm.inject_create_failure();
    }

    /// The run the recorded steps derive, or why the scenario is not validated: a row the spec has
    /// no action for (the attack, a create failure), a launch that began off the spec's guard, or
    /// a start outcome no pinned effect maps. A pure function of the rows and what the world
    /// observed, so a shrunk schedule that loses its disqualifying row is validated again.
    fn volume_run(&self, rows: &[R]) -> Result<SpecRun, NotValidated> {
        if rows.iter().any(|row| matches!(row.op(), ATTACK_OP | CREATE_FAILURE_OP)) {
            return Err(NotValidated("a schedule row the spec has no action for"));
        }
        if self.guard_violated {
            return Err(NotValidated("a launch began while the spec's launch guard did not hold"));
        }
        if self.log.lock().unmapped {
            return Err(NotValidated("a start outcome the spec has no action for"));
        }
        SpecRun::derive(self.steps.clone())
    }
}

impl<R: VolumeRows> TimelineWorld for VolumeWorld<R> {
    type Row = R;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;
    const SPEC: SpecCoverage = SpecCoverage::Covered(VolumeEffect::BINDING);

    fn op(row: &R) -> &'static str {
        row.op()
    }

    fn fault_class(row: &R) -> Option<FaultClass> {
        let op = row.op();
        if op.starts_with("fault-vmm-") {
            Some(FaultClass::VmmFault)
        } else if op.starts_with("fault-volume-backing-") {
            Some(FaultClass::VolumeBackingFault)
        } else {
            None
        }
    }

    /// A plan holding a create failure waits out the owner's restart backoff before the retry
    /// attaches; a plan without one keeps the fault-free bound.
    fn liveness_bound_ticks(rows: &[R]) -> u64 {
        let restarts = rows.iter().any(|row| VolumeRows::op(row) == CREATE_FAILURE_OP);
        let backoff_ticks = if restarts {
            RESTART_BACKOFF_DURATION.as_secs().div_ceil(OWNER_TICK.as_secs())
        } else {
            0
        };
        LIVENESS_BOUND_TICKS + backoff_ticks
    }

    /// `vmm-fault` clears through `SimVmm::clear_create_failure`; `volume-backing-fault` clears
    /// through `resume_ensure` and `drain`. The no-drain scenario's successor waits on the dead
    /// holder's claim, so its heal drains too, whichever classes remain.
    async fn heal(&mut self, remaining: &[FaultClass], trace: &mut Trace) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::VmmFault) {
            self.vmm.clear_create_failure();
        }
        let backing = remaining.contains(&FaultClass::VolumeBackingFault);
        if backing {
            self.pool.resume_ensure(&self.workload);
        }
        if backing || self.kind == Kind::NoDrain {
            self.drain(trace).await;
        }
        self.close_step().await
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, owner_tick) in self.pacer.steps(delta) {
            self.clock.tick(step);
            self.elapsed += step;
            trace.advance(step);
            settle().await;
            if owner_tick {
                self.respond(trace).await?;
            }
        }
        self.close_step().await
    }

    async fn apply(&mut self, row: &R, trace: &mut Trace) -> Result<(), Violation> {
        // A row that ends a process or the node comes after a sample, so the writers alive just
        // before it count.
        self.sample_alive();
        row.apply(self, trace).await?;
        self.respond(trace).await?;
        self.close_step().await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        let drained = !(self.successor_met_dead_claim && self.dead_claim);
        let (successor_finished, failures, kind) =
            (self.successor_finished(), self.failures, self.kind);
        let seen = self.observed();
        let verdict = match kind {
            Kind::SingleWriter => check_single_writer(seen),
            Kind::DataSurvives => check_data_survives(seen),
            Kind::NoDrain => check_no_drain_safety(seen, drained, successor_finished, failures),
        };
        verdict.map_err(violation)
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        match self.kind {
            Kind::SingleWriter | Kind::DataSurvives => Ok(()),
            Kind::NoDrain => {
                let (finished, attached) = (self.successor_finished(), self.successor_attached());
                check_no_drain_liveness(self.observed(), finished).map_err(violation)?;
                check_successor_attached(attached).map_err(|cause| violation(cause.to_owned()))
            }
        }
    }

    fn spec_trace(&self, rows: &[R]) -> Result<SpecRun, NotValidated> {
        self.volume_run(rows)
    }

    async fn final_state(&mut self) -> String {
        let (launches, failures) = (self.next, self.failures);
        let seen = self.observed();
        format!(
            "launches={launches} creates={} volumes={} alive={} refused={} failures={failures}",
            seen.attachments.len(),
            seen.volumes_created,
            seen.alive,
            seen.refused_while_held,
        )
    }
}

/// `volume-single-writer` on the timeline driver.
pub(crate) struct VolumeSingleWriterScenario;

impl TimelineScenario for VolumeSingleWriterScenario {
    type Plan = VolumePlan<VolumeSingleWriterRow>;
    type World = VolumeWorld<VolumeSingleWriterRow>;

    fn plan(seed: RootSeed) -> VolumePlan<VolumeSingleWriterRow> {
        plan_mixed(seed, Kind::SingleWriter)
    }

    async fn execute(plan: &VolumePlan<VolumeSingleWriterRow>) -> Execution {
        let name = Kind::SingleWriter.invariant().as_canonical();
        run_world(name, VolumeWorld::build(plan, Kind::SingleWriter), &plan.row).await
    }
}

/// `volume-data-survives-restart` on the timeline driver.
pub(crate) struct VolumeDataSurvivesScenario;

impl TimelineScenario for VolumeDataSurvivesScenario {
    type Plan = VolumePlan<VolumeDataSurvivesRow>;
    type World = VolumeWorld<VolumeDataSurvivesRow>;

    fn plan(seed: RootSeed) -> VolumePlan<VolumeDataSurvivesRow> {
        plan_mixed(seed, Kind::DataSurvives)
    }

    async fn execute(plan: &VolumePlan<VolumeDataSurvivesRow>) -> Execution {
        let name = Kind::DataSurvives.invariant().as_canonical();
        run_world(name, VolumeWorld::build(plan, Kind::DataSurvives), &plan.row).await
    }
}

/// `volume-no-drain-failure-charges-budget` on the timeline driver.
pub(crate) struct VolumeNoDrainScenario;

impl TimelineScenario for VolumeNoDrainScenario {
    type Plan = VolumePlan<VolumeNoDrainRow>;
    type World = VolumeWorld<VolumeNoDrainRow>;

    fn plan(seed: RootSeed) -> VolumePlan<VolumeNoDrainRow> {
        plan_no_drain(seed)
    }

    async fn execute(plan: &VolumePlan<VolumeNoDrainRow>) -> Execution {
        let name = Kind::NoDrain.invariant().as_canonical();
        run_world(name, VolumeWorld::build(plan, Kind::NoDrain), &plan.row).await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "tests fail by panicking on a violated precondition")]
mod tests {
    use super::*;

    fn seen(attachments: usize, volumes: usize, refused: usize, alive: usize) -> Observed {
        Observed {
            attachments: vec![None; 0].into_iter().chain((0..attachments).map(|_| None)).collect(),
            volumes_created: volumes,
            refused_while_held: refused,
            alive,
            peak_alive: alive,
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn two_live_writers_and_a_create_against_a_held_claim_are_refused() {
        let mut healthy = seen(0, 0, 0, 1);
        assert!(check_single_writer(&healthy).is_ok());
        healthy.alive = 2;
        assert!(check_single_writer(&healthy).is_err());
        assert!(check_single_writer(&seen(0, 0, 1, 0)).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn two_writers_alive_at_once_earlier_in_the_run_are_refused_even_if_one_remains() {
        let mut overlapped = seen(0, 0, 0, 1);
        overlapped.peak_alive = 2;
        assert!(check_single_writer(&overlapped).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_single_writer_throughout_the_run_is_accepted() {
        let mut steady = seen(0, 0, 0, 1);
        steady.peak_alive = 1;
        assert!(check_single_writer(&steady).is_ok());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_second_volume_is_refused() {
        assert!(check_data_survives(&seen(0, 1, 0, 0)).is_ok());
        assert!(check_data_survives(&seen(0, 2, 0, 0)).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_successor_that_ends_or_creates_before_the_drain_is_refused() {
        assert!(check_no_drain_safety(&seen(0, 0, 0, 0), false, false, 0).is_ok());
        assert!(check_no_drain_safety(&seen(0, 0, 0, 0), false, true, 0).is_err());
        assert!(check_no_drain_safety(&seen(0, 0, 0, 0), true, true, 1).is_err());
    }

    fn attached(devices: &[&str]) -> Observed {
        Observed {
            attachments: devices
                .iter()
                .map(|device| Some(VolumeAttachment { device: PathBuf::from(device) }))
                .collect(),
            volumes_created: 1,
            refused_while_held: 0,
            alive: 0,
            peak_alive: 0,
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_launch_that_attached_no_volume_is_refused_by_both_volume_oracles() {
        let mut observed = attached(&["/dev/mapper/a"]);
        observed.attachments.push(None);
        assert!(check_single_writer(&attached(&["/dev/mapper/a"])).is_ok());
        assert!(check_data_survives(&attached(&["/dev/mapper/a"])).is_ok());
        assert!(check_single_writer(&observed).is_err());
        assert!(check_data_survives(&observed).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn launches_that_attach_different_devices_are_refused() {
        assert!(check_data_survives(&attached(&["/dev/mapper/a", "/dev/mapper/a"])).is_ok());
        assert!(check_data_survives(&attached(&["/dev/mapper/a", "/dev/mapper/b"])).is_err());
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_replacement_that_never_attaches_or_never_finishes_fails_the_liveness_check() {
        let one = attached(&["/dev/mapper/a"]);
        let two = attached(&["/dev/mapper/a", "/dev/mapper/a"]);
        assert!(check_no_drain_liveness(&one, true).is_err());
        assert!(check_no_drain_liveness(&two, false).is_err());
        assert!(check_no_drain_liveness(&two, true).is_ok());
    }

    // -----------------------------------------------------------------------------------------
    // The volume vocabulary's spec derivation (feature-delta "Vocabularies and bindings" and
    // "Volume derivation"): `VolumeEffect` uses the default `Stateless` derivation, so a step's
    // actions are the `calls()` of its effects in order and its expectation is `vol_projects`
    // over `ClaimRead::args()`.
    // -----------------------------------------------------------------------------------------

    use crate::harness::drive;
    use crate::spec::{ActionCall, Arg, DerivedStep, SpecBound, SpecEffect, SpecState};
    use crate::{SpecCoverage, SpecRun, SpecStep, spec_coverage};

    fn int(value: u64) -> Arg {
        Arg::Int(value)
    }

    /// A call that draws on no fault budget.
    fn plain(name: &'static str, args: Vec<Arg>) -> ActionCall {
        ActionCall { name, args, budget: false }
    }

    /// A call that draws on the spec's fault budget.
    fn charged(name: &'static str, args: Vec<Arg>) -> ActionCall {
        ActionCall { name, args, budget: true }
    }

    fn step(effects: Vec<VolumeEffect>, state: ClaimRead) -> SpecStep<VolumeEffect> {
        SpecStep { effects, state }
    }

    /// Contract: every effect that names one spec action performs exactly that action, in the
    /// attribute's argument order, with the allocation ordinal as its argument where the spec
    /// action takes one; the three fault effects that draw on the fault budget say so and no
    /// other does. Oracle: `SpecEffect::calls` against the feature-delta's effect-to-action
    /// table. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn each_effect_performs_the_spec_actions_its_attribute_names() {
        let table: Vec<(VolumeEffect, Vec<ActionCall>)> = vec![
            (VolumeEffect::Declared, vec![plain("Declare", vec![])]),
            (VolumeEffect::LaunchBegun { alloc: 3 }, vec![plain("WlStart", vec![int(3)])]),
            (
                VolumeEffect::EnsureCreated { alloc: 2 },
                vec![plain("LaunchEnsureCreate", vec![int(2)])],
            ),
            (
                VolumeEffect::EnsureActivated { alloc: 2 },
                vec![plain("LaunchEnsureActivate", vec![int(2)])],
            ),
            (VolumeEffect::VmmCreateAccepted { alloc: 4 }, vec![plain("VmmSpawn", vec![int(4)])]),
            (
                VolumeEffect::VmmCreateRefused { alloc: 4 },
                vec![plain("VmmSpawnFail", vec![int(4)])],
            ),
            (VolumeEffect::GuestReady { alloc: 4 }, vec![plain("GuestReady", vec![int(4)])]),
            (VolumeEffect::VmmKilled { alloc: 5 }, vec![charged("VmmSigkill", vec![int(5)])]),
            (VolumeEffect::ClaimDrained, vec![plain("Drain", vec![])]),
            (VolumeEffect::OrphanReclaimed { alloc: 2 }, vec![plain("Reclaim", vec![int(2)])]),
            (VolumeEffect::NodeRebooted, vec![charged("NodeReboot", vec![])]),
            (VolumeEffect::ControlPlaneRestarted, vec![charged("CpCrash", vec![])]),
        ];

        for (effect, calls) in table {
            assert_eq!(effect.calls(), Some(calls), "{effect:?}");
        }
    }

    /// Contract: a claim read by the launch expands per `LaunchClaim`: a free claim is
    /// `LaunchCheck(a)`, a live holder `LaunchPoll(a)`, and a dead holder performs no action
    /// (the outcome that follows says what the launch did); none of them draws on the fault
    /// budget, and a variant that performs nothing still declares its mapping (`Some`, empty),
    /// since only a `derived` variant has `None`. Oracle: `SpecEffect::calls`. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_claim_observed_by_the_launch_expands_per_its_liveness() {
        let observed = |claim| VolumeEffect::ClaimObserved { alloc: 2, claim };

        assert_eq!(
            observed(LaunchClaim::Free).calls(),
            Some(vec![plain("LaunchCheck", vec![int(2)])])
        );
        assert_eq!(
            observed(LaunchClaim::HeldLive).calls(),
            Some(vec![plain("LaunchPoll", vec![int(2)])])
        );
        assert_eq!(observed(LaunchClaim::HeldDead).calls(), Some(vec![]));
    }

    /// Contract: what `VmDriver::start` returned expands per `StartOutcome`: a finished launch
    /// performs nothing (its `GuestReady` was its own effect); a held volume is the charged,
    /// argument-less `DeviceSlow`, two `LaunchPoll(a)` and `LaunchHeldFail(a)`; an unavailable
    /// volume `LaunchUnavailable(a)`; a failed command the charged `LaunchCmdFail(a)`; and a boot
    /// deadline `BootDeadline(a)`, which draws no fault budget. Oracle: `SpecEffect::calls`.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_start_returned_expands_per_its_outcome() {
        let returned = |outcome| VolumeEffect::StartReturned { alloc: 3, outcome };

        assert_eq!(returned(StartOutcome::Ok).calls(), Some(vec![]));
        assert_eq!(
            returned(StartOutcome::HeldVolume).calls(),
            Some(vec![
                charged("DeviceSlow", vec![]),
                plain("LaunchPoll", vec![int(3)]),
                plain("LaunchPoll", vec![int(3)]),
                plain("LaunchHeldFail", vec![int(3)]),
            ])
        );
        assert_eq!(
            returned(StartOutcome::VolumeUnavailable).calls(),
            Some(vec![plain("LaunchUnavailable", vec![int(3)])])
        );
        assert_eq!(
            returned(StartOutcome::CommandFailed).calls(),
            Some(vec![charged("LaunchCmdFail", vec![int(3)])])
        );
        assert_eq!(
            returned(StartOutcome::BootDeadlineExceeded).calls(),
            Some(vec![plain("BootDeadline", vec![int(3)])])
        );
    }

    /// Contract: the state a step ends in projects to `vol_projects(active, held)`: not found
    /// is `(false, false)`, free `(true, false)`, held `(true, true)`, two arguments each.
    /// Oracle: `SpecState::args`. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_claim_read_projects_to_active_and_held() {
        assert_eq!(ClaimRead::ARITY, 2);
        assert_eq!(ClaimRead::NotFound.args(), vec![Arg::Bool(false), Arg::Bool(false)]);
        assert_eq!(ClaimRead::Free.args(), vec![Arg::Bool(true), Arg::Bool(false)]);
        assert_eq!(ClaimRead::Held.args(), vec![Arg::Bool(true), Arg::Bool(true)]);
    }

    /// Contract: the binding names the trace file `vol_trace.qnt`, its owner `node_volume`, trace module
    /// `vol_trace`, start action `start_trace` and projection `vol_projects`; the ordinal cap
    /// and the fault budget are `TRACE_NA` and `TRACE_FB`, both 6; no further bounds. And the
    /// three volume invariants are covered by that binding while a scenario with no spec is not.
    /// Oracle: `SpecEffect::BINDING` and `spec_coverage`. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn the_three_volume_invariants_are_covered_by_the_node_volume_binding() {
        let binding = VolumeEffect::BINDING;

        crate::spec::tests::assert_binding_names_trace_file(
            binding.file,
            "node-local-volume",
            "vol_trace",
            "VolumeEffect::BINDING",
        );
        assert_eq!(binding.owner, "node_volume");
        assert_eq!(binding.trace, "vol_trace");
        assert_eq!(binding.start, "start_trace");
        assert_eq!(binding.projection, "vol_projects");
        assert_eq!(binding.ordinal, Some(SpecBound { name: "TRACE_NA", value: 6 }));
        assert_eq!(binding.budget, Some(SpecBound { name: "TRACE_FB", value: 6 }));
        assert!(binding.bounds.is_empty());

        for invariant in [
            Invariant::VolumeSingleWriter,
            Invariant::VolumeDataSurvivesRestart,
            Invariant::VolumeNoDrainFailureChargesBudget,
        ] {
            match spec_coverage(invariant) {
                SpecCoverage::Covered(covered) => {
                    assert_eq!(covered, binding, "{invariant:?} binds the volume spec");
                }
                SpecCoverage::Uncovered => panic!("{invariant:?} must be covered"),
            }
        }
        assert_eq!(
            spec_coverage(Invariant::SimObservationLwwConverges),
            SpecCoverage::Uncovered,
            "a scenario with no spec stays uncovered"
        );
    }

    /// Contract: `SpecRun::derive` over a recorded run gives, per step, the `calls()` of its
    /// effects in order and `vol_projects` over the step's claim read, and the run keeps the
    /// steps as recorded. A held-volume start performs `DeviceSlow` (charged), two polls and
    /// `LaunchHeldFail`; a launch that finished (`StartOutcome::Ok`) adds no action of its own.
    /// Oracle: `SpecRun::steps`, `recorded` and `binding` over a small run. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn deriving_a_recorded_run_gives_each_steps_calls_and_projection() {
        let recorded = vec![
            step(vec![VolumeEffect::Declared], ClaimRead::NotFound),
            step(
                vec![
                    VolumeEffect::LaunchBegun { alloc: 1 },
                    VolumeEffect::EnsureCreated { alloc: 1 },
                    VolumeEffect::EnsureActivated { alloc: 1 },
                    VolumeEffect::ClaimObserved { alloc: 1, claim: LaunchClaim::Free },
                ],
                ClaimRead::Free,
            ),
            step(
                vec![
                    VolumeEffect::VmmCreateAccepted { alloc: 1 },
                    VolumeEffect::GuestReady { alloc: 1 },
                    VolumeEffect::StartReturned { alloc: 1, outcome: StartOutcome::Ok },
                ],
                ClaimRead::Held,
            ),
            step(
                vec![
                    VolumeEffect::LaunchBegun { alloc: 2 },
                    VolumeEffect::StartReturned { alloc: 2, outcome: StartOutcome::HeldVolume },
                ],
                ClaimRead::Held,
            ),
        ];

        let run = SpecRun::derive(recorded.clone()).expect("an on-spec run derives");

        let expected = vec![
            DerivedStep {
                actions: vec![plain("Declare", vec![])],
                expect: Some(vec![Arg::Bool(false), Arg::Bool(false)]),
            },
            DerivedStep {
                actions: vec![
                    plain("WlStart", vec![int(1)]),
                    plain("LaunchEnsureCreate", vec![int(1)]),
                    plain("LaunchEnsureActivate", vec![int(1)]),
                    plain("LaunchCheck", vec![int(1)]),
                ],
                expect: Some(vec![Arg::Bool(true), Arg::Bool(false)]),
            },
            DerivedStep {
                actions: vec![plain("VmmSpawn", vec![int(1)]), plain("GuestReady", vec![int(1)])],
                expect: Some(vec![Arg::Bool(true), Arg::Bool(true)]),
            },
            DerivedStep {
                actions: vec![
                    plain("WlStart", vec![int(2)]),
                    charged("DeviceSlow", vec![]),
                    plain("LaunchPoll", vec![int(2)]),
                    plain("LaunchPoll", vec![int(2)]),
                    plain("LaunchHeldFail", vec![int(2)]),
                ],
                expect: Some(vec![Arg::Bool(true), Arg::Bool(true)]),
            },
        ];
        assert_eq!(run.steps(), expected.as_slice());
        assert_eq!(run.binding(), VolumeEffect::BINDING);
        assert_eq!(run.recorded::<VolumeEffect>(), Some(recorded.as_slice()));
    }

    /// Contract: a launch whose start returned `BootDeadlineExceeded` is on-spec: it derives to
    /// `BootDeadline(a)` and is never dropped from validation. Oracle: `SpecRun::derive` over a
    /// boot-deadline launch. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_boot_deadline_start_derives_to_the_boot_deadline_action() {
        let run = SpecRun::derive(vec![
            step(vec![VolumeEffect::Declared], ClaimRead::NotFound),
            step(
                vec![
                    VolumeEffect::LaunchBegun { alloc: 1 },
                    VolumeEffect::VmmCreateAccepted { alloc: 1 },
                    VolumeEffect::StartReturned {
                        alloc: 1,
                        outcome: StartOutcome::BootDeadlineExceeded,
                    },
                ],
                ClaimRead::Held,
            ),
        ])
        .expect("a boot-deadline start is on-spec");

        let last = run.steps().last().expect("two steps");
        assert_eq!(
            last.actions,
            vec![
                plain("WlStart", vec![int(1)]),
                plain("VmmSpawn", vec![int(1)]),
                plain("BootDeadline", vec![int(1)]),
            ]
        );
    }

    /// Drive `rows` against a world built for `kind` through the timeline driver's own path, then
    /// hand back the world; `before` runs on the built world first (an armed fault hook).
    async fn driven_world(
        kind: Kind,
        rows: Vec<VolumeSingleWriterRow>,
        before: impl FnOnce(&VolumeWorld<VolumeSingleWriterRow>),
    ) -> (VolumeWorld<VolumeSingleWriterRow>, Vec<VolumeSingleWriterRow>) {
        let mut plan = VolumeSingleWriterScenario::plan(RootSeed::new(1));
        plan.row = rows;
        let mut world = match VolumeWorld::build(&plan, kind).await {
            Ok(world) => world,
            Err(violation) => panic!("the volume world did not build: {}", violation.cause),
        };
        before(&world);
        let name = kind.invariant().as_canonical();
        let _ = drive(name, &mut world, &plan.row).await;
        (world, plan.row)
    }

    /// Contract: a launch spawned while the spec's launch guard does not hold (a second plain
    /// `launch` row while the first allocation's VMM is alive; no row is off-spec) makes the run
    /// `NotValidated` with the guard's reason. Oracle: `volume_run` over the world the rows
    /// drove. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_launch_spawned_while_the_specs_launch_guard_does_not_hold_is_not_validated() {
        let rows = vec![
            VolumeSingleWriterRow::launch(1_000, false),
            VolumeSingleWriterRow::launch(20_000, false),
            VolumeSingleWriterRow::heal(40_000),
        ];

        let (world, rows) = driven_world(Kind::SingleWriter, rows, |_| {}).await;

        assert_eq!(
            world.volume_run(&rows).expect_err("the second launch began off the guard"),
            NotValidated("a launch began while the spec's launch guard did not hold")
        );
    }

    /// Contract: a create the recording `Vmm` double fails by injection (the failure the
    /// `fault-vmm-create-failure` row arms, here armed on the built world so the run stays
    /// on-spec) records `VmmCreateRefused` for that allocation and derives `VmmSpawnFail`; the
    /// launch ends there, so no `StartReturned` is recorded for it and no start-outcome action
    /// is derived for it. Oracle: `volume_run` over the world the rows drove, the recorded
    /// effects and the derived actions. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn an_injected_create_failure_derives_a_spawn_failure_and_no_start_outcome() {
        const OUTCOME_ACTIONS: [&str; 5] =
            ["LaunchHeldFail", "LaunchUnavailable", "LaunchCmdFail", "BootDeadline", "DeviceSlow"];
        let rows =
            vec![VolumeSingleWriterRow::launch(1_000, false), VolumeSingleWriterRow::heal(60_000)];

        let (world, rows) =
            driven_world(Kind::SingleWriter, rows, VolumeWorld::fail_next_create).await;

        let run = world.volume_run(&rows).expect("an injected create failure stays on-spec");
        let recorded = run.recorded::<VolumeEffect>().expect("recorded for the volume vocabulary");
        let effects: Vec<&VolumeEffect> = recorded.iter().flat_map(|s| &s.effects).collect();
        assert!(
            effects.contains(&&VolumeEffect::VmmCreateRefused { alloc: 1 }),
            "the refused create of allocation 1 is recorded; got {effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, VolumeEffect::StartReturned { alloc: 1, .. })),
            "the failed create ends the launch with no start outcome; got {effects:?}"
        );
        let actions: Vec<&ActionCall> = run.steps().iter().flat_map(|s| &s.actions).collect();
        assert!(
            actions.contains(&&plain("VmmSpawnFail", vec![int(1)])),
            "the refused create derives VmmSpawnFail(1); got {actions:?}"
        );
        assert!(
            !actions.iter().any(|call| OUTCOME_ACTIONS.contains(&call.name)),
            "no start-outcome action is derived for the failed create; got {actions:?}"
        );
        assert_eq!(world.failures, 0, "an injected create failure is not a charged start failure");
    }

    /// Contract: a start refused by a held claim stays a charged failure: the no-drain safety
    /// check reports it. A second launch placed while the first allocation's VMM is alive meets
    /// a live holder and returns `VolumeUnavailable { Held }` (the world's own path, no new seam).
    /// Oracle: `TimelineWorld::safety` over the world the rows drove. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_start_refused_by_a_held_claim_is_charged_to_the_no_drain_safety_check() {
        let rows = vec![
            VolumeSingleWriterRow::launch(1_000, false),
            VolumeSingleWriterRow::launch(20_000, false),
            VolumeSingleWriterRow::heal(60_000),
        ];

        let (mut world, _rows) = driven_world(Kind::NoDrain, rows, |_| {}).await;

        assert!(world.failures >= 1, "the held-claim refusal is charged; got {}", world.failures);
        let refusal = world.safety().await.expect_err("a charged start failure is a violation");
        assert!(
            refusal.cause.contains("a drain failure is charged"),
            "the safety check names the charged failure; got {}",
            refusal.cause
        );
    }

    /// Contract: an allocation ordinal above `TRACE_NA` (6) makes the run `NotValidated` with
    /// its reason, never a rejection; an ordinal of exactly 6 derives. Oracle: `SpecRun::derive`.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn an_allocation_ordinal_above_the_spec_cap_is_not_validated() {
        let launch = |alloc| {
            vec![
                step(vec![VolumeEffect::Declared], ClaimRead::NotFound),
                step(vec![VolumeEffect::LaunchBegun { alloc }], ClaimRead::Free),
            ]
        };

        assert!(SpecRun::derive(launch(6)).is_ok(), "ordinal 6 is within TRACE_NA");
        let refused = SpecRun::derive(launch(7)).expect_err("ordinal 7 is above TRACE_NA");
        assert!(refused.0.contains("ordinal"), "the reason names the cause; got {refused}");
    }

    /// Contract: more fault-budget actions than `TRACE_FB` (6) make the run `NotValidated` with
    /// its reason, never a rejection; exactly 6 derive. The budget counts every charged call,
    /// whichever effect performs it: a node reboot, a kill, a control-plane crash, and the
    /// charged `DeviceSlow` and `LaunchCmdFail` of a start's outcome. Oracle: `SpecRun::derive`.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn more_fault_budget_actions_than_the_spec_allows_is_not_validated() {
        let with_faults = |effects: Vec<VolumeEffect>| {
            vec![
                step(vec![VolumeEffect::Declared], ClaimRead::NotFound),
                step(effects, ClaimRead::Free),
            ]
        };
        let reboots = |count: usize| vec![VolumeEffect::NodeRebooted; count];
        let mixed = |count: usize| -> Vec<VolumeEffect> {
            let cycle = [
                VolumeEffect::VmmKilled { alloc: 1 },
                VolumeEffect::ControlPlaneRestarted,
                VolumeEffect::StartReturned { alloc: 1, outcome: StartOutcome::HeldVolume },
                VolumeEffect::StartReturned { alloc: 1, outcome: StartOutcome::CommandFailed },
                VolumeEffect::StartReturned { alloc: 1, outcome: StartOutcome::Ok },
            ];
            cycle.iter().cloned().cycle().take(count).collect()
        };

        assert!(SpecRun::derive(with_faults(reboots(6))).is_ok(), "six faults are within TRACE_FB");
        let refused = SpecRun::derive(with_faults(reboots(7))).expect_err("seven are not");
        assert!(refused.0.contains("fault budget"), "the reason names the cause; got {refused}");

        // The cycle charges four of every five effects (the trailing `Ok` charges nothing): seven
        // effects charge six calls, eight charge seven.
        assert!(SpecRun::derive(with_faults(mixed(7))).is_ok(), "{:?}", mixed(7));
        assert!(SpecRun::derive(with_faults(mixed(8))).is_err(), "{:?}", mixed(8));
    }
}
