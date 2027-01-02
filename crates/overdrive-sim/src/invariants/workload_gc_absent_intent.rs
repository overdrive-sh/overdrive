//! Seeded timeline scenarios for the absent-intent workload GC arm and the resubmit-after-GC race
//! (#148 AC §1.3).
//!
//! Both drive the production `WorkloadLifecycle` reconciler through the action shim over the
//! `SimDriver` and `SimObservationStore` ports. The plan is 1..=3 workloads, each submitted at a
//! seed-drawn offset (an intent `put`) and, once it has had `RUNNING_BOUND_MS` to reach Running,
//! orphaned (an intent `delete`); `workload-gc-resubmit-creates-fresh` also resubmits a seed-drawn
//! subset of the orphaned workloads after the GC has had `GC_SETTLE_MS` to converge. Workload
//! ids come from the `ids` stream; every owner tick is the world's response to a driver advance.
//!
//! # Fault classes (ADR-0394, ADR-0395)
//!
//! `workload-gc-orphan-converges` declares `observation-read-failure` and `driver-stop-failure`;
//! `workload-gc-resubmit-creates-fresh` also declares `driver-start-rejection` and
//! `clock-wall-step-back`. Neither declares `driver-exit` (the GC stamps `Running` rows only), and
//! the orphan scenario declares no wall-clock step (the GC arm reads no wall clock).
//!
//! * a read failure makes the reconciler's `hydrate_actual` read of `alloc_status` fail; the
//!   runtime ends that evaluation with no dispatch (ADR-0086 D1: "a hydrate error ends that
//!   evaluation ... the next resync pass re-evaluates the target"), so the GC arm is delayed, not
//!   lost. The world reads the rows through the store's snapshot accessor, never through the
//!   faulted read;
//! * a stop failure fails `Driver::stop`; the action shim's `StopAllocation` arm returns the
//!   driver error before it writes the terminal row (ADR-0023 section 2), so the orphan stays
//!   unstopped and is stopped on the first tick after the `heal` row clears the failure
//!   (`script_stop_failure(None)`). An orphan whose stop had not landed when its intent came back
//!   is not garbage collected (intent present again): the oracle then requires the workload to
//!   run, not a fresh allocation;
//! * a start rejection rejects the next `Driver::start`; the lifecycle reconciler restarts after
//!   `RESTART_BACKOFF_DURATION`, so the resubmit scenario's bound adds that backoff and the
//!   largest wall-clock step back, which delays the restart deadline (`now_unix` is read by the
//!   restart deadline) by at most `MAX_BACK_S`;
//! * the wall-clock step back is one-off; `MAX_BACK_S` is the scenario's declared `max_back`, below
//!   the SVID near-expiry threshold and no larger than the one wall-clock duration the liveness
//!   bound depends on (the restart backoff, one second; a step back is a whole number of seconds,
//!   so one second is the smallest it can be). The trace records the wall-clock instant the owner
//!   stamped on an allocation when it reached Running (`started`), never the step itself.
//!
//! An owner tick error is an observed outcome when the fault of its kind is armed and the error is
//! the typed variant that fault produces (`Hydrate(ObservationRead)` under a read failure,
//! `Shim(Driver(Io))` carrying the scripted reason under a stop failure; a rejected start is a
//! `Failed` row, never a tick error); with none armed it is a violation.
//!
//! Safety, after every row and heal tick:
//!
//! * `gc.no_fresh_alloc` — a workload whose intent is absent acquires no allocation beyond the
//!   ones it held when its intent was deleted;
//! * `resubmit.preserves_prior_gc_terminal` — an allocation the GC stamped
//!   `Stopped { by: SystemGc }` keeps the stamp.
//!
//! Liveness, from the `heal` row: every orphaned workload's allocations are terminal and
//! stamped (`gc.converges`, `gc.terminal_claim`), every resubmitted workload runs a fresh
//! allocation (`resubmit.places_fresh`), every other workload runs. The bound is
//! `GC_LIVENESS_TICKS` / `RESUBMIT_LIVENESS_TICKS` owner ticks: architecture.md § 7 gives the GC
//! arm three ticks (stop, terminal write, quiescence) and a resubmit five (hydrate, schedule,
//! driver Running, broker settle).

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::time::Duration;

use overdrive_control_plane::reconciler_runtime::ConvergenceError;
use overdrive_core::TerminalCondition;
use overdrive_core::aggregate::{
    DriverInput, IntentKey, ResourcesInput, Service, VmInput, WorkloadIntent,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_core::transition_reason::StoppedBy;
use overdrive_reconcilers::workload_lifecycle::RESTART_BACKOFF_DURATION;
use rand::Rng as _;

use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{
    HOST, MAX_QUEUED_FAILURES, OWNER_TICK, OWNER_TICK_MS, ObservationFault, ObservationFaults,
    OwnerStack, OwnerTicked, STOP_FAILURE_REASON, advance_owner_ticks, is_stop_failure,
    started_at_text, violation,
};
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// Heal ticks the GC-only scenario's liveness check may consume (architecture.md § 7).
const GC_LIVENESS_TICKS: u64 = 3;
/// Heal ticks the resubmit scenario's liveness check may consume with no fault row in the plan
/// (architecture.md § 7); a start rejection adds the restart backoff and a step back its `by_s`.
const RESUBMIT_LIVENESS_TICKS: u64 = 5;
/// Offsets, in whole milliseconds, workloads are submitted within.
const SUBMIT_WINDOW_MS: u64 = 400;
/// Logical time a submitted workload is given to reach Running before its intent is deleted.
const RUNNING_BOUND_MS: u64 = 1_000;
/// Extra logical time, drawn per workload, between the Running bound and the orphaning.
const ORPHAN_JITTER_MS: u64 = 300;
/// Logical time the GC is given to converge before a resubmit.
const GC_SETTLE_MS: u64 = 400;
/// Extra logical time, drawn per workload, between the GC settling and the resubmit.
const RESUBMIT_JITTER_MS: u64 = 300;
/// Workloads a plan holds.
const WORKLOADS: std::ops::RangeInclusive<usize> = 1..=3;
/// The reason a scripted start rejection carries.
const START_REJECTION_REASON: &str = "sim-start-rejection";
/// Most fault rows a plan holds per class.
const FAULT_ROWS_MAX: usize = 2;
/// The scenario's `max_back`, in whole seconds: the largest wall-clock step back a plan draws.
const MAX_BACK_S: u64 = 1;
/// The orphan scenario's declared classes.
const ORPHAN_CLASSES: [FaultClass; 2] =
    [FaultClass::ObservationReadFailure, FaultClass::DriverStopFailure];
/// The resubmit scenario's declared classes.
const RESUBMIT_CLASSES: [FaultClass; 4] = [
    FaultClass::ObservationReadFailure,
    FaultClass::ClockWallStepBack,
    FaultClass::DriverStopFailure,
    FaultClass::DriverStartRejection,
];

row_enum! {
    /// One row of `workload-gc-orphan-converges`.
    pub(crate) enum GcOrphanRow {
        /// Put the workload's intent.
        Submit { workload: WorkloadId } = "submit",
        /// Delete the workload's intent.
        Orphan { workload: WorkloadId } = "orphan",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// Every `alloc_status_rows` read fails until cleared.
        FaultObservationAllocStatusRowsReadFailure {} = "fault-observation-alloc-status-rows-read-failure",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `workload-gc-resubmit-creates-fresh`.
    pub(crate) enum GcResubmitRow {
        /// Put the workload's intent.
        Submit { workload: WorkloadId } = "submit",
        /// Delete the workload's intent.
        Orphan { workload: WorkloadId } = "orphan",
        /// Put the workload's intent again.
        Resubmit { workload: WorkloadId } = "resubmit",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// Every `alloc_status_rows` read fails until cleared.
        FaultObservationAllocStatusRowsReadFailure {} = "fault-observation-alloc-status-rows-read-failure",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The next `Driver::start` is rejected.
        FaultDriverStartRejection {} = "fault-driver-start-rejection",
        /// The wall clock steps back by `by_s` whole seconds.
        FaultWallClockStepBack { by_s: u64 } = "fault-wall-clock-step-back",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A fault row's effect on the world.
pub(crate) enum GcFault {
    /// Queue this many `alloc_status_rows` read failures.
    ReadFailures(u32),
    /// Fail every `alloc_status_rows` read.
    ReadFailing,
    /// Fail `Driver::stop`.
    StopFailing,
    /// Reject the next `Driver::start`.
    StartRejection,
    /// Step the wall clock back by whole seconds.
    WallStepBack(u64),
}

/// A scenario's row enum: it applies each of its rows to the world by calling the world's shared
/// helpers.
pub(crate) trait GcRows: crate::schedule::Row + Send + Sync + Sized + 'static {
    /// Heal ticks the scenario's liveness check may consume (architecture.md § 7).
    const LIVENESS_TICKS: u64;
    /// The classes the scenario declares.
    const CLASSES: &'static [FaultClass];

    fn op(&self) -> &'static str;

    /// The workload a resubmit row puts back.
    fn resubmit_of(&self) -> Option<&WorkloadId>;

    /// The fault the row injects, if it is a fault row.
    fn fault(&self) -> Option<GcFault>;

    /// The class of a fault row.
    fn class(&self) -> Option<FaultClass>;

    /// A fault row of `class` at `at_ms`, parameters drawn from `faults`.
    fn planned_fault(at_ms: u64, class: FaultClass, faults: &mut rand_chacha::ChaCha8Rng) -> Self;

    /// Apply the row to the world.
    fn apply(
        &self,
        world: &mut GcWorld<Self>,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
}

macro_rules! gc_row_impl {
    ($row:ident, $ticks:expr, $classes:expr, $resub:expr, $extra_planned:expr, { $($extra_fault:tt)* }) => {
        impl GcRows for $row {
            const LIVENESS_TICKS: u64 = $ticks;
            const CLASSES: &'static [FaultClass] = &$classes;

            fn op(&self) -> &'static str {
                Self::op(self)
            }

            fn resubmit_of(&self) -> Option<&WorkloadId> {
                let select: fn(&Self) -> Option<&WorkloadId> = $resub;
                select(self)
            }

            fn fault(&self) -> Option<GcFault> {
                match self {
                    Self::FaultObservationAllocStatusRowsFailure { count, .. } => {
                        Some(GcFault::ReadFailures(*count))
                    }
                    Self::FaultObservationAllocStatusRowsReadFailure { .. } => {
                        Some(GcFault::ReadFailing)
                    }
                    Self::FaultDriverStopFailure { .. } => Some(GcFault::StopFailing),
                    $($extra_fault)*
                    _ => None,
                }
            }

            fn class(&self) -> Option<FaultClass> {
                match self.fault()? {
                    GcFault::ReadFailures(_) | GcFault::ReadFailing => {
                        Some(FaultClass::ObservationReadFailure)
                    }
                    GcFault::StopFailing => Some(FaultClass::DriverStopFailure),
                    GcFault::StartRejection => Some(FaultClass::DriverStartRejection),
                    GcFault::WallStepBack(_) => Some(FaultClass::ClockWallStepBack),
                }
            }

            fn planned_fault(
                at_ms: u64,
                class: FaultClass,
                faults: &mut rand_chacha::ChaCha8Rng,
            ) -> Self {
                match class {
                    FaultClass::ObservationReadFailure => {
                        if faults.gen_bool(0.5) {
                            Self::FaultObservationAllocStatusRowsFailure {
                                at_ms,
                                count: faults.gen_range(1..=MAX_QUEUED_FAILURES),
                            }
                        } else {
                            Self::FaultObservationAllocStatusRowsReadFailure { at_ms }
                        }
                    }
                    FaultClass::DriverStopFailure => Self::FaultDriverStopFailure { at_ms },
                    class @ (FaultClass::DriverStartRejection | FaultClass::ClockWallStepBack) => {
                        let extra: fn(u64, FaultClass, &mut rand_chacha::ChaCha8Rng) -> Option<Self> =
                            $extra_planned;
                        extra(at_ms, class, faults).unwrap_or_else(|| {
                            unreachable!("the scenario does not declare {}", class.as_str())
                        })
                    }
                    undeclared @ (
                        FaultClass::GossipPartition
                        | FaultClass::GossipLoss
                        | FaultClass::GossipReorder
                        | FaultClass::GossipStall
                        | FaultClass::ObservationWriteFailure
                        | FaultClass::DriverExit
                        | FaultClass::VmmFault
                        | FaultClass::JournalFsyncFailure
                        | FaultClass::ViewStoreFsyncFailure
                        | FaultClass::DataplaneUpdateFailure
                        | FaultClass::VolumeBackingFault
                        | FaultClass::VmHostFault
                        | FaultClass::GatewayFault
                    ) => {
                        unreachable!("the scenario does not declare {}", undeclared.as_str())
                    }
                }
            }

            async fn apply(
                &self,
                world: &mut GcWorld<Self>,
                trace: &mut Trace,
            ) -> Result<(), Violation> {
                if let Some(fault) = self.fault() {
                    world.inject(&fault);
                    return Ok(());
                }
                if let Some(workload) = self.resubmit_of() {
                    return world.resubmit(workload, trace).await;
                }
                match self {
                    Self::Submit { workload, .. } => world.submit(workload).await,
                    Self::Orphan { workload, .. } => world.orphan(workload, trace).await,
                    _ => Ok(()),
                }
            }
        }
    };
}

gc_row_impl!(GcOrphanRow, GC_LIVENESS_TICKS, ORPHAN_CLASSES, |_row| None, |_, _, _| None, {});

gc_row_impl!(
    GcResubmitRow,
    RESUBMIT_LIVENESS_TICKS,
    RESUBMIT_CLASSES,
    |row| match row {
        GcResubmitRow::Resubmit { workload, .. } => Some(workload),
        _ => None,
    },
    |at_ms, class, faults| match class {
        FaultClass::DriverStartRejection => Some(GcResubmitRow::FaultDriverStartRejection { at_ms }),
        FaultClass::ClockWallStepBack => Some(GcResubmitRow::FaultWallClockStepBack {
            at_ms,
            by_s: faults.gen_range(1..=MAX_BACK_S),
        }),
        FaultClass::GossipPartition
        | FaultClass::GossipLoss
        | FaultClass::GossipReorder
        | FaultClass::GossipStall
        | FaultClass::ObservationWriteFailure
        | FaultClass::ObservationReadFailure
        | FaultClass::DriverStopFailure
        | FaultClass::DriverExit
        | FaultClass::VmmFault
        | FaultClass::JournalFsyncFailure
        | FaultClass::ViewStoreFsyncFailure
        | FaultClass::DataplaneUpdateFailure
        | FaultClass::VolumeBackingFault
        | FaultClass::VmHostFault
        | FaultClass::GatewayFault => None,
    },
    {
        Self::FaultDriverStartRejection { .. } => Some(GcFault::StartRejection),
        Self::FaultWallClockStepBack { by_s, .. } => Some(GcFault::WallStepBack(*by_s)),
    }
);

/// A planned run: the schedule file of scenario row type `R`.
pub(crate) type GcPlan<R> = TimelineFile<RunDraws, R>;

/// A fresh workload id from the `ids` stream, distinct from `taken`.
fn draw_workload_id(ids: &mut impl rand::RngCore, taken: &mut BTreeSet<String>) -> WorkloadId {
    loop {
        let text = format!("gc-{:08x}", ids.next_u32());
        if taken.insert(text.clone()) {
            return WorkloadId::new(&text)
                .unwrap_or_else(|_| unreachable!("{text} is a valid workload id"));
        }
    }
}

/// What the draws decided for one workload: the offsets of its rows.
struct Outline {
    id: WorkloadId,
    submit_at: u64,
    orphan_at: Option<u64>,
    resubmit_at: Option<u64>,
}

/// What the draws decided for a whole plan, before they become a scenario's rows.
struct Draft {
    draws: RunDraws,
    workloads: Vec<Outline>,
    heal_at: u64,
}

/// Draw one of the two GC scenarios' plans: a pure function of the seed (ADR-0392). Offsets and the
/// runtime seed come from `schedule`, the workload count, the orphan and resubmit choices and the
/// entropy seed from `workload`, the ids from `ids`.
fn draft(seed: RootSeed, invariant: Invariant, resubmits: bool) -> Draft {
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let count = workload.gen_range(WORKLOADS);

    let mut taken = BTreeSet::new();
    let mut workloads = Vec::new();
    let mut last_ms = 0;
    for index in 0..count {
        let id = draw_workload_id(&mut ids, &mut taken);
        let submit_at = schedule.gen_range(0..SUBMIT_WINDOW_MS);
        last_ms = last_ms.max(submit_at + RUNNING_BOUND_MS);
        let mut outline = Outline { id, submit_at, orphan_at: None, resubmit_at: None };
        // The first workload is always orphaned so the GC arm is always exercised.
        if index == 0 || workload.gen_bool(0.75) {
            let orphan_at = submit_at + RUNNING_BOUND_MS + schedule.gen_range(0..ORPHAN_JITTER_MS);
            last_ms = last_ms.max(orphan_at);
            outline.orphan_at = Some(orphan_at);
            if resubmits && (index == 0 || workload.gen_bool(0.75)) {
                let resubmit_at =
                    orphan_at + GC_SETTLE_MS + schedule.gen_range(0..RESUBMIT_JITTER_MS);
                last_ms = last_ms.max(resubmit_at);
                outline.resubmit_at = Some(resubmit_at);
            }
        }
        workloads.push(outline);
    }
    let heal_at = last_ms + u64::try_from(OWNER_TICK.as_millis()).unwrap_or(u64::MAX);
    Draft { draws, workloads, heal_at }
}

/// The scenario's fault rows: the swarm over its declared classes, offsets inside the fault phase
/// and parameters from the `faults` stream.
fn plan_faults<R: GcRows>(seed: RootSeed, invariant: Invariant, heal_at: u64) -> Vec<R> {
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    let mut rows = Vec::new();
    for chosen in draw_swarm(&mut faults, R::CLASSES, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            let at_ms = faults.gen_range(0..heal_at);
            rows.push(R::planned_fault(at_ms, chosen.class, &mut faults));
        }
    }
    rows
}

/// Plan `workload-gc-orphan-converges`.
fn plan_gc_orphan(seed: RootSeed) -> GcPlan<GcOrphanRow> {
    let invariant = Invariant::WorkloadGcOrphanConverges;
    let Draft { draws, workloads, heal_at } = draft(seed, invariant, false);
    let mut rows = Vec::new();
    for Outline { id, submit_at, orphan_at, .. } in workloads {
        rows.push(GcOrphanRow::Submit { at_ms: submit_at, workload: id.clone() });
        if let Some(at_ms) = orphan_at {
            rows.push(GcOrphanRow::Orphan { at_ms, workload: id });
        }
    }
    rows.extend(plan_faults::<GcOrphanRow>(seed, invariant, heal_at));
    rows.push(GcOrphanRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// Plan `workload-gc-resubmit-creates-fresh`.
fn plan_gc_resubmit(seed: RootSeed) -> GcPlan<GcResubmitRow> {
    let invariant = Invariant::WorkloadGcResubmitCreatesFresh;
    let Draft { draws, workloads, heal_at } = draft(seed, invariant, true);
    let mut rows = Vec::new();
    for Outline { id, submit_at, orphan_at, resubmit_at } in workloads {
        rows.push(GcResubmitRow::Submit { at_ms: submit_at, workload: id.clone() });
        if let Some(at_ms) = orphan_at {
            rows.push(GcResubmitRow::Orphan { at_ms, workload: id.clone() });
        }
        if let Some(at_ms) = resubmit_at {
            rows.push(GcResubmitRow::Resubmit { at_ms, workload: id });
        }
    }
    rows.extend(plan_faults::<GcResubmitRow>(seed, invariant, heal_at));
    rows.push(GcResubmitRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the world knows about one workload's intent.
enum Intent {
    /// The intent is present and the workload has not been orphaned.
    Present,
    /// The intent was deleted; `held` are the allocations the workload held at that moment.
    Absent { held: BTreeSet<AllocationId> },
    /// The intent was put again after being deleted. `collected` is whether every allocation the
    /// workload held had been stopped by then: only then is a fresh allocation owed.
    Resubmitted { held: BTreeSet<AllocationId>, collected: bool },
}

/// The world of both GC scenarios, driven by the scenario's row enum `R`.
pub(crate) struct GcWorld<R> {
    stack: OwnerStack,
    reconciler: ReconcilerName,
    pacer: TickPacer,
    tick: u64,
    workloads: BTreeMap<WorkloadId, Intent>,
    /// The workloads' allocation rows as of the last refresh.
    rows: BTreeMap<AllocationId, AllocStatusRow>,
    /// The last description of each allocation the trace recorded.
    reported: BTreeMap<AllocationId, String>,
    /// Allocations the GC stamped `Stopped { by: SystemGc }`, once observed.
    stamped: BTreeSet<AllocationId>,
    /// Fresh allocations the trace recorded for resubmitted workloads.
    fresh: BTreeSet<AllocationId>,
    /// Scripted read failures the owners have not yet consumed, and the sticky read failure.
    observations: ObservationFaults,
    stop_failing: bool,
    /// Workloads a tick hydrated and dispatched successfully while their intent was present.
    served: BTreeSet<WorkloadId>,
    rows_of_scenario: PhantomData<fn(&R)>,
}

/// The spec of a Service: the owner restarts a failed or rejected start under a fresh allocation,
/// where a Job whose start the driver refused is finalised `Failed` for good.
pub(crate) fn service_spec_input(workload: &WorkloadId) -> ServiceSpecInput {
    ServiceSpecInput {
        id: workload.to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/sbin/init".to_owned(),
            args: vec!["--quiet".to_owned()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
        startup_probes: Vec::new(),
        readiness_probes: Vec::new(),
        liveness_probes: Vec::new(),
    }
}

/// The Service intent of [`service_spec_input`].
pub(crate) fn service_intent(workload: &WorkloadId) -> Result<WorkloadIntent, Violation> {
    Service::from_submit(service_spec_input(workload))
        .map(WorkloadIntent::Service)
        .map_err(|error| violation(format!("valid service spec for {workload}: {error:?}")))
}

const fn stamped_by_gc(row: &AllocStatusRow) -> bool {
    matches!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }))
}

/// Whether the row is the outcome of a rejected `Driver::start`: the action shim writes the
/// allocation `Failed` with no terminal claim, carrying the refusal as its detail. For a workload
/// whose intent stands the lifecycle reconciler places a fresh allocation (a launch that never
/// ran carries no backoff), so a scenario accepts this row as an end state only for an orphan,
/// which has no intent left to restart.
fn start_rejected(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Failed && row.detail.as_deref() == Some(START_REJECTION_REASON)
}

fn terminal_text(row: &AllocStatusRow) -> String {
    row.terminal.as_ref().map_or_else(|| "none".to_owned(), |terminal| format!("{terminal:?}"))
}

fn describe(row: &AllocStatusRow) -> String {
    format!(
        "state={:?} terminal={} started={}",
        row.state,
        terminal_text(row),
        started_at_text(row)
    )
}

fn id_list(ids: &BTreeSet<AllocationId>) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")
}

impl<R: GcRows> GcWorld<R> {
    async fn build(plan: &GcPlan<R>) -> Result<Self, Violation> {
        let clock = std::sync::Arc::new(SimClock::new());
        let stack = OwnerStack::build(
            clock,
            plan.draws.entropy_seed,
            vec![overdrive_control_plane::workload_lifecycle()],
        )
        .await
        .map_err(violation)?;
        let reconciler = ReconcilerName::new("workload-lifecycle")
            .map_err(|error| violation(format!("reconciler name: {error:?}")))?;
        Ok(Self {
            stack,
            reconciler,
            pacer: TickPacer::new(OWNER_TICK),
            tick: 0,
            workloads: BTreeMap::new(),
            rows: BTreeMap::new(),
            reported: BTreeMap::new(),
            stamped: BTreeSet::new(),
            fresh: BTreeSet::new(),
            observations: ObservationFaults::default(),
            stop_failing: false,
            served: BTreeSet::new(),
            rows_of_scenario: PhantomData,
        })
    }

    /// Reload the workloads' allocation rows from the store's snapshot accessor: the world's own
    /// reads never pass through the faulted `alloc_status_rows` read the owners use.
    #[allow(clippy::unused_async)]
    async fn refresh(&mut self) -> Result<(), Violation> {
        self.rows = self
            .stack
            .sim_obs
            .alloc_status_snapshot()
            .into_values()
            .filter(|row| self.workloads.contains_key(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect();
        Ok(())
    }

    /// Apply a fault row to the owners' driven ports.
    fn inject(&mut self, fault: &GcFault) {
        match fault {
            GcFault::ReadFailures(count) => self.observations.arm(
                &self.stack.sim_obs,
                ObservationFault::AllocStatusRows { count: *count },
                "sim-gc",
            ),
            GcFault::ReadFailing => self.observations.arm(
                &self.stack.sim_obs,
                ObservationFault::AllocStatusRowsRead,
                "sim-gc",
            ),
            GcFault::StopFailing => {
                self.stack.sim_driver.script_stop_failure(Some(STOP_FAILURE_REASON));
                self.stop_failing = true;
            }
            GcFault::StartRejection => {
                self.stack.sim_driver.script_next_start_rejection(Some(START_REJECTION_REASON));
            }
            GcFault::WallStepBack(by_s) => {
                self.stack.clock.step_wall_clock_back(Duration::from_secs(*by_s));
            }
        }
    }

    /// Whether an owner tick error is the outcome of the armed fault of its kind: the failed
    /// observation read of the hydration (a queued failure first, as the store consumes them,
    /// then the sticky one) or the scripted stop failure at the shim. `None` when no armed fault
    /// explains it. A consumed queued read failure is counted off. A rejected start is never a
    /// tick error: the shim finalizes it as a `Failed` row.
    fn explain(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        self.observations.explain_read(error).or_else(|| {
            (self.stop_failing && is_stop_failure(error, STOP_FAILURE_REASON)).then_some("shim")
        })
    }

    fn rows_of<'a>(
        &'a self,
        workload: &'a WorkloadId,
    ) -> impl Iterator<Item = &'a AllocStatusRow> + 'a {
        self.rows.values().filter(move |row| &row.workload_id == workload)
    }

    fn held_by(&self, workload: &WorkloadId) -> BTreeSet<AllocationId> {
        self.rows_of(workload).map(|row| row.alloc_id.clone()).collect()
    }

    /// One owner tick: one reconcile pass per submitted workload, in id order, then the trace
    /// records what the owner wrote.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let targets: Vec<WorkloadId> = self.workloads.keys().cloned().collect();
        for workload in targets {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            match self.stack.tick(&self.reconciler, &target, self.tick).await {
                Ok(()) => {
                    // The hydration read `alloc_status_rows` and it succeeded: no queued read
                    // failure is left.
                    self.observations.read_succeeded();
                    if matches!(
                        self.workloads.get(&workload),
                        Some(Intent::Present | Intent::Resubmitted { .. })
                    ) {
                        self.served.insert(workload);
                    }
                }
                Err(error) => {
                    let kind = self
                        .explain(&error)
                        .ok_or_else(|| violation(format!("tick of {workload}: {error:?}")))?;
                    trace.scenario("tick-error", format!("workload={workload} kind={kind}"));
                }
            }
        }
        self.tick += 1;
        settle().await;
        self.refresh().await?;
        self.record(trace);
        Ok(())
    }

    /// Record the allocation transitions, the GC stops and the fresh placements since the last
    /// owner tick.
    fn record(&mut self, trace: &mut Trace) {
        for (alloc, row) in &self.rows {
            let line = describe(row);
            if self.reported.get(alloc) != Some(&line) {
                trace.scenario(
                    "alloc",
                    format!("workload={} alloc={alloc} {line}", row.workload_id),
                );
                self.reported.insert(alloc.clone(), line);
            }
            if stamped_by_gc(row) && self.stamped.insert(alloc.clone()) {
                trace.scenario("gc-stop", format!("alloc={alloc} by=system-gc"));
            }
        }
        for (workload, intent) in &self.workloads {
            let Intent::Resubmitted { held, .. } = intent else { continue };
            for row in self.rows.values().filter(|row| &row.workload_id == workload) {
                let is_fresh = !held.contains(&row.alloc_id) && row.state == AllocState::Running;
                if is_fresh && self.fresh.insert(row.alloc_id.clone()) {
                    trace.scenario(
                        "fresh",
                        format!(
                            "alloc={} original={} original-claim={}",
                            row.alloc_id,
                            id_list(held),
                            self.claims_of(held)
                        ),
                    );
                }
            }
        }
    }

    /// The terminal each original allocation's observed row carries.
    fn claims_of(&self, held: &BTreeSet<AllocationId>) -> String {
        held.iter()
            .map(|alloc| self.rows.get(alloc).map_or_else(|| "absent".to_owned(), terminal_text))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Put the workload's body back. The head the first submit declared is still
    /// there, so the id's lineage is intact; only the body was withdrawn.
    async fn put_intent(&self, workload: &WorkloadId) -> Result<(), Violation> {
        let archived = service_intent(workload)?
            .archive_for_store()
            .map_err(|error| violation(format!("archive intent of {workload}: {error:?}")))?;
        let key = IntentKey::for_workload(workload);
        self.stack
            .state
            .store
            .put(key.as_bytes(), archived.as_ref())
            .await
            .map_err(|error| violation(format!("put intent of {workload}: {error:?}")))?;
        Ok(())
    }

    async fn submit(&mut self, workload: &WorkloadId) -> Result<(), Violation> {
        declare_workload(&*self.stack.state.store, &service_intent(workload)?).await;
        self.workloads.insert(workload.clone(), Intent::Present);
        Ok(())
    }

    async fn orphan(&mut self, workload: &WorkloadId, trace: &mut Trace) -> Result<(), Violation> {
        self.refresh().await?;
        let held = self.held_by(workload);
        let key = IntentKey::for_workload(workload);
        self.stack
            .state
            .store
            .delete(key.as_bytes())
            .await
            .map_err(|error| violation(format!("delete intent of {workload}: {error:?}")))?;
        trace.scenario(
            "orphan",
            format!("workload={workload} intent=absent held={}", id_list(&held)),
        );
        self.workloads.insert(workload.clone(), Intent::Absent { held });
        Ok(())
    }

    async fn resubmit(
        &mut self,
        workload: &WorkloadId,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        self.put_intent(workload).await?;
        self.refresh().await?;
        let held = match self.workloads.remove(workload) {
            Some(Intent::Absent { held } | Intent::Resubmitted { held, .. }) => held,
            Some(Intent::Present) | None => BTreeSet::new(),
        };
        let collected = held.iter().all(|alloc| {
            self.rows
                .get(alloc)
                .is_none_or(|row| matches!(row.state, AllocState::Terminated | AllocState::Failed))
        });
        trace.scenario(
            "resubmit",
            format!("workload={workload} intent=present prior={}", id_list(&held)),
        );
        self.workloads.insert(workload.clone(), Intent::Resubmitted { held, collected });
        Ok(())
    }
}

impl<R: GcRows> OwnerTicked for GcWorld<R> {
    fn pacer(&mut self) -> &mut TickPacer {
        &mut self.pacer
    }

    fn clock(&self) -> &SimClock {
        &self.stack.clock
    }

    fn tick_owners(
        &mut self,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send {
        self.owner_tick(trace)
    }
}

impl<R: GcRows> TimelineWorld for GcWorld<R> {
    type Row = R;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = R::LIVENESS_TICKS;

    /// A rejected start is restarted after the restart backoff, and a step back delays that
    /// deadline by its `by_s`; a plan with neither keeps the scenario's fault-free bound.
    fn liveness_bound_ticks(rows: &[R]) -> u64 {
        let mut waited_ms = 0;
        let mut backoff_waited = false;
        for fault in rows.iter().filter_map(GcRows::fault) {
            match fault {
                GcFault::StartRejection if !backoff_waited => {
                    backoff_waited = true;
                    waited_ms += RESTART_BACKOFF_DURATION.as_secs() * 1_000;
                }
                GcFault::WallStepBack(by_s) => waited_ms += by_s * 1_000,
                GcFault::StartRejection
                | GcFault::ReadFailures(_)
                | GcFault::ReadFailing
                | GcFault::StopFailing => {}
            }
        }
        R::LIVENESS_TICKS + waited_ms / OWNER_TICK_MS
    }

    fn op(row: &R) -> &'static str {
        row.op()
    }

    fn fault_class(row: &R) -> Option<FaultClass> {
        row.class()
    }

    /// Each remaining class clears through its form: `script_alloc_status_rows_read_failure(false)`
    /// with `clear_alloc_status_rows_failures`, `script_stop_failure(None)` and
    /// `script_next_start_rejection(None)`; the wall-clock step back has none.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        for class in remaining {
            match class {
                FaultClass::ObservationReadFailure => {
                    self.observations.clear_reads(&self.stack.sim_obs);
                }
                FaultClass::DriverStopFailure => {
                    self.stack.sim_driver.script_stop_failure(None);
                    self.stop_failing = false;
                }
                FaultClass::DriverStartRejection => {
                    self.stack.sim_driver.script_next_start_rejection(None);
                }
                // A wall-clock step back has no clearing form.
                FaultClass::ClockWallStepBack => {}
                undeclared @ (FaultClass::GossipPartition
                | FaultClass::GossipLoss
                | FaultClass::GossipReorder
                | FaultClass::GossipStall
                | FaultClass::ObservationWriteFailure
                | FaultClass::DriverExit
                | FaultClass::VmmFault
                | FaultClass::JournalFsyncFailure
                | FaultClass::ViewStoreFsyncFailure
                | FaultClass::DataplaneUpdateFailure
                | FaultClass::VolumeBackingFault
                | FaultClass::VmHostFault
                | FaultClass::GatewayFault) => {
                    unreachable!("the scenario does not declare {}", undeclared.as_str())
                }
            }
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        advance_owner_ticks(self, delta, trace).await
    }

    async fn apply(&mut self, row: &R, trace: &mut Trace) -> Result<(), Violation> {
        row.apply(self, trace).await?;
        self.refresh().await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        self.refresh().await?;
        for (workload, intent) in &self.workloads {
            let Intent::Absent { held } = intent else { continue };
            if let Some(row) = self.rows_of(workload).find(|row| !held.contains(&row.alloc_id)) {
                return Err(violation(format!(
                    "gc.no_fresh_alloc violated: a fresh alloc `{}` was placed for workload \
                     `{workload}` while its intent was absent; allocs held when it was deleted: \
                     [{}]",
                    row.alloc_id,
                    id_list(held)
                )));
            }
        }
        for alloc in &self.stamped {
            let kept = self.rows.get(alloc).is_some_and(stamped_by_gc);
            if !kept {
                return Err(violation(format!(
                    "resubmit.preserves_prior_gc_terminal violated: alloc `{alloc}` lost its \
                     SystemGc terminal stamp; row: {:?}",
                    self.rows.get(alloc)
                )));
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        self.refresh().await?;
        for (workload, intent) in &self.workloads {
            let mut rows = self.rows_of(workload).peekable();
            match intent {
                Intent::Present => {
                    // A rejected start is a `Failed` row the owner restarts after its backoff: a
                    // present workload is live only once an allocation runs.
                    if !rows.any(|row| row.state == AllocState::Running) {
                        return Err(violation(format!(
                            "workload `{workload}` never reached Running"
                        )));
                    }
                }
                Intent::Absent { .. } => {
                    // A workload no tick hydrated and dispatched while its intent was present was
                    // never placed: nothing to collect.
                    let never_placed = rows.peek().is_none() && !self.served.contains(workload);
                    let converged = never_placed
                        || (rows.peek().is_some()
                            && rows.all(|row| {
                                matches!(row.state, AllocState::Terminated | AllocState::Failed)
                                    && (stamped_by_gc(row) || start_rejected(row))
                            }));
                    if !converged {
                        return Err(violation(format!(
                            "gc.converges / gc.terminal_claim: not every alloc of workload \
                             `{workload}` reached a terminal state stamped \
                             `Some(Stopped {{ by: SystemGc }})`; rows: {:?}",
                            self.rows_of(workload).collect::<Vec<_>>()
                        )));
                    }
                }
                Intent::Resubmitted { held, collected } => {
                    // A rejected start leaves a `Failed` row the owner restarts under a fresh
                    // allocation id after its backoff: only a Running allocation counts.
                    let placed = rows.any(|row| {
                        row.state == AllocState::Running
                            && (!collected || !held.contains(&row.alloc_id))
                    });
                    if !placed {
                        return Err(violation(format!(
                            "resubmit.places_fresh: no fresh alloc (outside [{}]) of workload \
                             `{workload}` reached Running; rows: {:?}",
                            id_list(held),
                            self.rows_of(workload).collect::<Vec<_>>()
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        if let Err(violation) = self.refresh().await {
            return format!("unreadable: {}", violation.cause);
        }
        self.workloads
            .keys()
            .map(|workload| {
                let rows: Vec<String> = self
                    .rows_of(workload)
                    .map(|row| format!("{}={}", row.alloc_id, describe(row)))
                    .collect();
                format!("{workload}=[{}]", rows.join(";"))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `workload-gc-orphan-converges` on the timeline driver.
pub(crate) struct WorkloadGcOrphanScenario;

impl TimelineScenario for WorkloadGcOrphanScenario {
    type Plan = GcPlan<GcOrphanRow>;
    type World = GcWorld<GcOrphanRow>;

    fn plan(seed: RootSeed) -> GcPlan<GcOrphanRow> {
        plan_gc_orphan(seed)
    }

    async fn execute(plan: &GcPlan<GcOrphanRow>) -> Execution {
        let name = Invariant::WorkloadGcOrphanConverges.as_canonical();
        run_world(name, GcWorld::<GcOrphanRow>::build(plan), &plan.row).await
    }
}

/// `workload-gc-resubmit-creates-fresh` on the timeline driver.
pub(crate) struct WorkloadGcResubmitScenario;

impl TimelineScenario for WorkloadGcResubmitScenario {
    type Plan = GcPlan<GcResubmitRow>;
    type World = GcWorld<GcResubmitRow>;

    fn plan(seed: RootSeed) -> GcPlan<GcResubmitRow> {
        plan_gc_resubmit(seed)
    }

    async fn execute(plan: &GcPlan<GcResubmitRow>) -> Execution {
        let name = Invariant::WorkloadGcResubmitCreatesFresh.as_canonical();
        run_world(name, GcWorld::<GcResubmitRow>::build(plan), &plan.row).await
    }
}
