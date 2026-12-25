//! The North-Star held-SVID convergence invariant (workload-identity-manager capstone; ADR-0067
//! D9, O1 / K1) on the seeded timeline.
//!
//! The riskiest Slice-01 assumption — "identity warrants its own convergence target" — is proven
//! converged by driving the REAL convergence loop (the pure `SvidLifecycle` reconciler and the
//! `issue_svid` / `drop_svid` action-shim executors over `SimCa`, `SimObservationStore` and
//! `IdentityMgr`) through allocations churning Running to Terminated:
//!
//! * **K1/O1** — eventually every Running alloc holds a valid SVID (the executor minted and held
//!   it, an `issued_certificates` audit row exists, the held `spiffe_id` is the pure-derived
//!   `SpiffeId::for_workload` identity);
//! * **K2/O2** — no Terminated alloc holds an SVID (the `drop_svid` executor removed the held
//!   leaf key — leak resistance on stop).
//!
//! The plan is 2..=5 allocations over 1..=3 workloads: each reaches `running` at a seed-drawn
//! offset and may later reach `terminated`. Ids come from the `ids` stream; the serial a `SimCa`
//! mints follows the `entropy_seed`. Every owner tick is the world's response to a driver
//! advance, one `svid-lifecycle` pass per workload that has written a row.
//!
//! Safety, after every row and owner tick: an alloc holds an SVID only if it has been Running,
//! with its workload's identity and an `issued_certificates` audit row (audit-before-hold,
//! ADR-0063 D6). Liveness, from the `heal` row, is `assert_eventually!`, not `assert_always!`:
//! the held set equals the running set (the bounded convergence window is fail-CLOSED, ADR-0067
//! D9). Each Running alloc converges in one `svid-lifecycle` tick (`running ∧ ¬held → IssueSvid`)
//! and each Terminated alloc in one (`¬running ∧ held → DropSvid`); `LIVENESS_BOUND_TICKS` keeps
//! headroom for a multi-tick shape while a regression that drops convergence still fails.
//!
//! # Fault classes (ADR-0394, ADR-0395)
//!
//! The scenario declares `observation-write-failure`, `observation-read-failure` and
//! `clock-wall-step-back` (the `driver-*` classes need a driver the world does not hold).
//!
//! * A write failure fails the next `write` or `write_alloc_lifecycle` of the observation store.
//!   The `IssueSvid` executor writes the `issued_certificates` audit row before it holds the SVID
//!   (audit-before-hold, ADR-0063 D6): a failed audit write fails the issue and nothing is held,
//!   which the tick reports as a shim error and the reconciler retries after
//!   `backoff_for_attempt` (the `IssueRetry` memory of `SvidLifecycle`). The world's own
//!   `alloc-state` row writes are the workload's stimulus: a failed one is retried at the next
//!   owner tick, in order, until it lands.
//! * A read failure fails the reconciler's `alloc_status_rows` hydration; the runtime ends that
//!   evaluation with no dispatch and the next tick re-evaluates (ADR-0086 D1). The world reads
//!   rows, the held set and the audit rows through accessors outside the faulted read.
//! * The wall-clock step back is one-off, by at most `MAX_BACK_S` whole seconds: the declared
//!   `max_back`, below the SVID near-expiry threshold (`NEAR_EXPIRY_THRESHOLD_SECS`, half the
//!   workload SVID TTL) and no larger than the issue backoff (`RETRY_BACKOFF_MS`, one second; a
//!   step back is a whole number of seconds, so one second is the smallest it can be). The
//!   logical clock drives liveness. The wall clock the owners read lags by the step, so the
//!   backoff deadline (`last_failure_seen_at + backoff`) is reached up to `MAX_BACK_S` later; the
//!   bound adds it. The trace records the validity end an issue decided from the wall clock it
//!   read (`not_after_ms`), never the step itself.
//!
//! The owner contract (`SvidLifecycle`, ADR-0067 D9) promises that every Running alloc
//! eventually holds a valid SVID and no Terminated one does, whatever delayed an issue; the
//! `heal` row clears every remaining fault and the bound covers the retry. An owner tick error is
//! an observed outcome only while a fault of its kind is armed.
//!
//! # Teeth
//!
//! [`drive_churn_with_executor_defect`] injects a deliberately-broken executor into the same
//! world — one that drops the hold the real `IssueSvid` just made, or re-holds what the real
//! `DropSvid` just dropped — and the liveness check must fail: a scenario without teeth is a
//! smell (`.claude/rules/testing.md` § Tier 1).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::reconciler_runtime::ConvergenceError;
use overdrive_core::CertSerial;
use overdrive_core::SpiffeId;
use overdrive_core::ca::issued_certificate_row::IssuedFor;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::ca::SvidMaterial;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStoreError, TransitionSource,
};
use rand::{Rng as _, RngCore as _};

use serde::{Deserialize, Serialize};

use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm,
    paused_runtime, run_world, settle,
};
use crate::invariants::Invariant;
use crate::invariants::exit_event_observable_outcome::job_intent;
use crate::invariants::owner_stack::{
    HOST, OwnerStack, host_node, is_audit_write_failure, is_observation_read_failure,
};
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// The owner tick period: one `svid-lifecycle` pass per workload per tick.
const OWNER_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume with no fault row in the plan (see the module
/// docs): eight owner ticks of convergence. A write-failure row adds the issue backoff and a
/// step-back row its `by_s` (see [`SvidWorld::liveness_bound_ticks`]).
const LIVENESS_BOUND_TICKS: u64 = 8;
/// [`OWNER_TICK`] in milliseconds.
const OWNER_TICK_MS: u64 = 100;
/// The issue retry backoff the reconciler waits after a failed issue, in milliseconds.
const RETRY_BACKOFF_MS: u64 = 1_000;
/// The scenario's `max_back`, in whole seconds: the largest wall-clock step back a plan draws.
const MAX_BACK_S: u64 = 1;
/// The fault classes the scenario declares.
const DECLARED: [FaultClass; 3] = [
    FaultClass::ObservationWriteFailure,
    FaultClass::ObservationReadFailure,
    FaultClass::ClockWallStepBack,
];
/// Most fault rows a plan holds per class.
const FAULT_ROWS_MAX: usize = 2;
/// Most failures one queueing fault row arms.
const MAX_QUEUED_FAILURES: u32 = 2;
/// Offsets, in whole milliseconds, allocations reach Running within.
const RUNNING_WINDOW_MS: u64 = 600;
/// The logical time between an allocation reaching Running and reaching Terminated.
const RUNNING_SPAN_MS: std::ops::RangeInclusive<u64> = 100..=600;
/// Allocations a plan holds.
const ALLOCATIONS: std::ops::RangeInclusive<usize> = 2..=5;
/// Workloads a plan spreads its allocations over.
const WORKLOADS: std::ops::RangeInclusive<usize> = 1..=3;

/// Which executor-defect to inject after the production executor runs, to prove the invariant has
/// teeth (ADR-0067 D9). `None` is the healthy path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutorDefect {
    /// A broken `IssueSvid` executor that mints the SVID but FAILS to hold it — the held leaf key
    /// never enters the held map, so a Running alloc reads `¬held` forever. Modelled by dropping
    /// the hold the real executor just made. Violates K1/O1.
    DropsTheHold,
    /// A broken `DropSvid` executor that FAILS to drop on stop — the held leaf key for a
    /// Terminated alloc stays reachable in the held map. Modelled by re-holding the entry the
    /// real executor just dropped. Violates K2/O2.
    FailsToDropOnStop,
}

/// The state an `alloc-state` row writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Written {
    Running,
    Terminated,
}

impl Written {
    const fn state(self) -> AllocState {
        match self {
            Self::Running => AllocState::Running,
            Self::Terminated => AllocState::Terminated,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Terminated => "terminated",
        }
    }
}

row_enum! {
    /// One row of the scenario's timeline.
    pub(crate) enum SvidRow {
        /// The allocation's `alloc_status` row reaches `state`.
        AllocState { alloc: AllocationId, workload: WorkloadId, state: Written } = "alloc-state",
        /// Queue `count` failures for the next `write` calls.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// Queue `count` failures for the next allocation lifecycle writes.
        FaultObservationAllocLifecycleWriteFailure { count: u32 } = "fault-observation-alloc-lifecycle-write-failure",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// Every `alloc_status_rows` read fails until cleared.
        FaultObservationAllocStatusRowsReadFailure {} = "fault-observation-alloc-status-rows-read-failure",
        /// The wall clock steps back by `by_s` whole seconds.
        FaultWallClockStepBack { by_s: u64 } = "fault-wall-clock-step-back",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run: the schedule file. A seeded run injects no executor defect.
pub(crate) type SvidPlan = TimelineFile<RunDraws, SvidRow>;

/// Plan the scenario: a pure function of the seed (ADR-0392). Offsets and the runtime seed come
/// from `schedule`; counts, spans and the entropy seed from `workload`; ids from `ids`.
fn plan_svid(seed: RootSeed) -> SvidPlan {
    let invariant = Invariant::SvidRunningSetHoldsValidSvid;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let allocations = workload.gen_range(ALLOCATIONS);
    let workload_count = workload.gen_range(WORKLOADS).min(allocations);

    let mut taken = BTreeSet::new();
    let mut fresh = |ids: &mut rand_chacha::ChaCha8Rng, prefix: &str| loop {
        let text = format!("{prefix}-{:08x}", ids.next_u32());
        if taken.insert(text.clone()) {
            break text;
        }
    };
    let workloads: Vec<WorkloadId> = (0..workload_count)
        .map(|_| {
            let text = fresh(&mut ids, "wl");
            WorkloadId::new(&text).unwrap_or_else(|_| unreachable!("{text} is a valid workload id"))
        })
        .collect();

    let mut rows = Vec::new();
    let mut last_ms = 0;
    for index in 0..allocations {
        let owner = workloads[index % workloads.len()].clone();
        // The allocation id production mints: `alloc-<workload>-<attempt>`, the attempt being
        // this workload's running count of allocations.
        let text = format!("alloc-{owner}-{}", index / workloads.len());
        let alloc = AllocationId::new(&text)
            .unwrap_or_else(|_| unreachable!("{text} is a valid allocation id"));
        let running_at = schedule.gen_range(0..RUNNING_WINDOW_MS);
        last_ms = last_ms.max(running_at);
        rows.push(SvidRow::AllocState {
            at_ms: running_at,
            alloc: alloc.clone(),
            workload: owner.clone(),
            state: Written::Running,
        });
        if workload.gen_bool(0.6) {
            let terminated_at = running_at + workload.gen_range(RUNNING_SPAN_MS);
            last_ms = last_ms.max(terminated_at);
            rows.push(SvidRow::AllocState {
                at_ms: terminated_at,
                alloc,
                workload: owner,
                state: Written::Terminated,
            });
        }
    }
    let heal_at = last_ms + u64::try_from(OWNER_TICK.as_millis()).unwrap_or(u64::MAX);
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            let at_ms = faults.gen_range(0..heal_at);
            let count = faults.gen_range(1..=MAX_QUEUED_FAILURES);
            rows.push(match chosen.class {
                FaultClass::ObservationWriteFailure if faults.gen_bool(0.5) => {
                    SvidRow::FaultObservationWriteFailure { at_ms, count }
                }
                FaultClass::ObservationWriteFailure => {
                    SvidRow::FaultObservationAllocLifecycleWriteFailure { at_ms, count }
                }
                FaultClass::ObservationReadFailure if faults.gen_bool(0.5) => {
                    SvidRow::FaultObservationAllocStatusRowsFailure { at_ms, count }
                }
                FaultClass::ObservationReadFailure => {
                    SvidRow::FaultObservationAllocStatusRowsReadFailure { at_ms }
                }
                FaultClass::ClockWallStepBack => SvidRow::FaultWallClockStepBack {
                    at_ms,
                    by_s: faults.gen_range(1..=MAX_BACK_S),
                },
                other => unreachable!("the scenario does not declare {}", other.as_str()),
            });
        }
    }
    rows.push(SvidRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

/// A placeholder `SvidMaterial` for the `FailsToDropOnStop` defect — the invariant reads only the
/// held map's projection (presence and identity), so the cert and key bytes are placeholders.
fn defect_svid(workload: &WorkloadId) -> SvidMaterial {
    use overdrive_core::traits::ca::{CaCertDer, CaCertPem, CaKeyPem};
    use overdrive_core::wall_clock::UnixInstant;

    SvidMaterial::new(
        CaCertPem::new("-----BEGIN CERTIFICATE-----\nLEAKED\n-----END CERTIFICATE-----\n".into()),
        CaCertDer::new(vec![0xDE, 0xAD]),
        CertSerial::new("0badc0de").unwrap_or_else(|_| unreachable!("serial is valid hex")),
        SpiffeId::for_workload(workload),
        CaKeyPem::new("-----BEGIN PRIVATE KEY-----\nLEAKED\n-----END PRIVATE KEY-----\n".into()),
        UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
    )
}

fn join(ids: impl Iterator<Item = String>) -> String {
    ids.collect::<Vec<_>>().join(",")
}

struct SvidWorld {
    stack: OwnerStack,
    reconciler: ReconcilerName,
    pacer: TickPacer,
    tick: u64,
    defect: Option<ExecutorDefect>,
    /// The workload each written alloc belongs to.
    workload_of: BTreeMap<AllocationId, WorkloadId>,
    /// Allocs whose latest written state is Running.
    running: BTreeSet<AllocationId>,
    /// Allocs that have ever been written Running.
    ever_running: BTreeSet<AllocationId>,
    /// Monotonic LWW counter for the rows the driver writes.
    writes: u64,
    /// The held set and the audit serials the trace last recorded.
    reported_held: BTreeSet<AllocationId>,
    reported_audit: BTreeMap<AllocationId, String>,
    /// Row writes the store refused, in order, retried at each owner tick until they land.
    unwritten: std::collections::VecDeque<(AllocationId, WorkloadId, Written)>,
    /// A write failure is armed (queued, not yet cleared).
    write_fault_armed: bool,
    /// Scripted read failures the owners have not yet consumed, and the sticky read failure.
    queued_read_failures: u32,
    read_failing: bool,
}

impl SvidWorld {
    async fn build(plan: &SvidPlan, defect: Option<ExecutorDefect>) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let stack = OwnerStack::build(
            clock,
            plan.draws.entropy_seed,
            vec![overdrive_control_plane::svid_lifecycle()],
        )
        .await
        .map_err(violation)?;
        let reconciler = ReconcilerName::new(
            <overdrive_reconcilers::svid_lifecycle::SvidLifecycle as overdrive_core::reconcilers::Reconciler>::NAME,
        )
        .map_err(|error| violation(format!("reconciler name: {error:?}")))?;
        Ok(Self {
            stack,
            reconciler,
            pacer: TickPacer::new(OWNER_TICK),
            tick: 0,
            defect,
            workload_of: BTreeMap::new(),
            running: BTreeSet::new(),
            ever_running: BTreeSet::new(),
            writes: 0,
            reported_held: BTreeSet::new(),
            reported_audit: BTreeMap::new(),
            unwritten: std::collections::VecDeque::new(),
            write_fault_armed: false,
            queued_read_failures: 0,
            read_failing: false,
        })
    }

    fn held(&self) -> BTreeSet<AllocationId> {
        self.stack.state.identity.held_snapshot().into_keys().collect()
    }

    /// The serial of the latest audit row per allocation.
    async fn audit_serials(&self) -> Result<BTreeMap<AllocationId, String>, Violation> {
        let rows = self
            .stack
            .state
            .obs
            .issued_certificate_rows()
            .await
            .map_err(|error| violation(format!("read audit rows: {error:?}")))?;
        Ok(rows
            .into_iter()
            .filter_map(|row| match row.issued_for {
                IssuedFor::Allocation(alloc) => Some((alloc, row.serial.to_string())),
                IssuedFor::Gateway => None,
            })
            .collect())
    }

    /// Model a broken executor as a mutation on the observable held set — the teeth mechanism.
    /// It breaks the same surface (`IdentityMgr::held_snapshot`) the invariant asserts on, so a
    /// genuine broken executor would surface identically.
    fn apply_defect(&self, held_before: &BTreeSet<AllocationId>) {
        let identity = &self.stack.state.identity;
        match self.defect {
            None => {}
            Some(ExecutorDefect::DropsTheHold) => {
                for alloc in &self.running {
                    identity.drop_svid(alloc);
                }
            }
            Some(ExecutorDefect::FailsToDropOnStop) => {
                let held_now = self.held();
                for alloc in held_before.difference(&held_now) {
                    if let Some(workload) = self.workload_of.get(alloc) {
                        identity.hold(alloc.clone(), defect_svid(workload));
                    }
                }
            }
        }
    }

    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        self.flush_unwritten(trace).await?;
        let held_before = self.held();
        let workloads: BTreeSet<WorkloadId> = self.workload_of.values().cloned().collect();
        for workload in workloads {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            match self.stack.tick(&self.reconciler, &target, self.tick).await {
                // The hydration read `alloc_status_rows` and it succeeded: no queued read failure
                // is left.
                Ok(()) => self.queued_read_failures = 0,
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
        self.apply_defect(&held_before);
        self.record(trace).await
    }

    /// Record the SVIDs the executors issued, the holds they dropped and the audit rows written
    /// since the last owner tick.
    async fn record(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let held = self.stack.state.identity.held_snapshot();
        let audit = self.audit_serials().await?;
        for (alloc, serial) in &audit {
            if self.reported_audit.get(alloc) != Some(serial) {
                trace.scenario("audit", format!("alloc={alloc} serial={serial}"));
                self.reported_audit.insert(alloc.clone(), serial.clone());
            }
        }
        let now: BTreeSet<AllocationId> = held.keys().cloned().collect();
        for alloc in now.difference(&self.reported_held) {
            let spiffe = &held[alloc].spiffe_id;
            let serial = audit.get(alloc).map_or("none", String::as_str);
            // The validity end the executor decided from the wall clock it read at issue.
            let not_after = held[alloc].not_after.as_unix_duration().as_millis();
            trace.scenario(
                "issue-svid",
                format!("alloc={alloc} spiffe={spiffe} serial={serial} not_after_ms={not_after}"),
            );
        }
        for alloc in self.reported_held.difference(&now) {
            trace.scenario("drop-svid", format!("alloc={alloc}"));
        }
        if now != self.reported_held {
            trace.scenario("held", format!("set=[{}]", join(now.iter().map(ToString::to_string))));
            self.reported_held = now;
        }
        Ok(())
    }

    /// Whether an owner tick error is the outcome of the armed fault of its kind: the failed
    /// observation read of the hydration (a queued failure first, as the store consumes them,
    /// then the sticky one) or the refused `issued_certificates` audit write of the `IssueSvid`
    /// executor. A consumed queued read failure is counted off.
    const fn explain(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        if is_observation_read_failure(error) {
            if self.queued_read_failures > 0 {
                self.queued_read_failures -= 1;
                return Some("hydrate");
            }
            if self.read_failing {
                return Some("hydrate");
            }
        }
        if is_audit_write_failure(error) && self.write_fault_armed {
            return Some("shim");
        }
        None
    }

    /// Write the rows the store refused, in order, until one is refused again.
    async fn flush_unwritten(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        while let Some((alloc, workload, state)) = self.unwritten.front().cloned() {
            match self.write_alloc_state(&alloc, &workload, state).await {
                Ok(()) => {
                    self.unwritten.pop_front();
                    self.record_written(&alloc, &workload, state);
                }
                Err(error) if self.write_fault_armed => {
                    trace.scenario(
                        "alloc-state-refused",
                        format!("alloc={alloc} state={} error={error:?}", state.as_str()),
                    );
                    return Ok(());
                }
                Err(error) => {
                    return Err(violation(format!(
                        "write alloc_status row for {alloc} with no write fault armed: {error:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn record_written(&mut self, alloc: &AllocationId, workload: &WorkloadId, state: Written) {
        self.workload_of.insert(alloc.clone(), workload.clone());
        match state {
            Written::Running => {
                self.running.insert(alloc.clone());
                self.ever_running.insert(alloc.clone());
            }
            Written::Terminated => {
                self.running.remove(alloc);
            }
        }
    }

    async fn write_alloc_state(
        &mut self,
        alloc: &AllocationId,
        workload: &WorkloadId,
        state: Written,
    ) -> Result<(), ObservationStoreError> {
        self.writes += 1;
        let node = host_node().map_err(|peer| ObservationStoreError::Unreachable { peer })?;
        let row = AllocStatusRow {
            alloc_id: alloc.clone(),
            workload_id: workload.clone(),
            node_id: node.clone(),
            state: state.state(),
            // LWW timestamp — the counter advances per write so a later state wins.
            updated_at: LogicalTimestamp { counter: self.writes, writer: node },
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: overdrive_core::aggregate::WorkloadKind::Job,
            listeners: Vec::new(),
            started_at: None,
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        };
        self.stack.state.obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await?;
        Ok(())
    }
}

impl TimelineWorld for SvidWorld {
    type Row = SvidRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    /// A failed issue is retried after the issue backoff, and a step back delays the backoff
    /// deadline by its `by_s`. A plan with neither keeps the fault-free bound.
    fn liveness_bound_ticks(rows: &[SvidRow]) -> u64 {
        let failed_issue = rows.iter().any(|row| {
            matches!(
                row,
                SvidRow::FaultObservationWriteFailure { .. }
                    | SvidRow::FaultObservationAllocLifecycleWriteFailure { .. }
            )
        });
        let backoff_ms = if failed_issue { RETRY_BACKOFF_MS } else { 0 };
        let stepped_back_ms: u64 = rows
            .iter()
            .map(|row| match row {
                SvidRow::FaultWallClockStepBack { by_s, .. } => by_s * 1_000,
                _ => 0,
            })
            .sum();
        LIVENESS_BOUND_TICKS + (backoff_ms + stepped_back_ms) / OWNER_TICK_MS
    }

    fn op(row: &SvidRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &SvidRow) -> Option<FaultClass> {
        match row {
            SvidRow::FaultObservationWriteFailure { .. }
            | SvidRow::FaultObservationAllocLifecycleWriteFailure { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            SvidRow::FaultObservationAllocStatusRowsFailure { .. }
            | SvidRow::FaultObservationAllocStatusRowsReadFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            SvidRow::FaultWallClockStepBack { .. } => Some(FaultClass::ClockWallStepBack),
            SvidRow::AllocState { .. } | SvidRow::Heal { .. } => None,
        }
    }

    /// Write failures clear through `clear_write_failures`, read failures through
    /// `clear_alloc_status_rows_failures` and `script_alloc_status_rows_read_failure(false)`; the
    /// wall-clock step back has no clearing form.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::ObservationWriteFailure) {
            self.stack.sim_obs.clear_write_failures();
            self.write_fault_armed = false;
        }
        if remaining.contains(&FaultClass::ObservationReadFailure) {
            self.stack.sim_obs.clear_alloc_status_rows_failures();
            self.stack.sim_obs.script_alloc_status_rows_read_failure(false);
            self.queued_read_failures = 0;
            self.read_failing = false;
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, owner_tick) in self.pacer.steps(delta) {
            self.stack.clock.tick(step);
            trace.advance(step);
            if owner_tick {
                self.owner_tick(trace).await?;
            }
        }
        Ok(())
    }

    async fn apply(&mut self, row: &SvidRow, trace: &mut Trace) -> Result<(), Violation> {
        let unavailable = || ObservationStoreError::Unreachable { peer: "sim-svid".to_owned() };
        match row {
            SvidRow::AllocState { alloc, workload, state, .. } => {
                if !self.workload_of.values().any(|owner| owner == workload) {
                    // The workload is declared (body, kind, revision, head) before its first
                    // row, as a submit does: a workload with no head has no incarnation to
                    // hold an SVID for.
                    declare_workload(&*self.stack.state.store, &job_intent(workload)?).await;
                }
                self.unwritten.push_back((alloc.clone(), workload.clone(), *state));
                self.flush_unwritten(trace).await
            }
            SvidRow::FaultObservationWriteFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_write_failure(unavailable());
                }
                self.write_fault_armed = true;
                Ok(())
            }
            SvidRow::FaultObservationAllocLifecycleWriteFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_alloc_lifecycle_write_failure(unavailable());
                }
                self.write_fault_armed = true;
                Ok(())
            }
            SvidRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_alloc_status_rows_failure(unavailable());
                }
                self.queued_read_failures += count;
                Ok(())
            }
            SvidRow::FaultObservationAllocStatusRowsReadFailure { .. } => {
                self.stack.sim_obs.script_alloc_status_rows_read_failure(true);
                self.read_failing = true;
                Ok(())
            }
            SvidRow::FaultWallClockStepBack { by_s, .. } => {
                self.stack.clock.step_wall_clock_back(Duration::from_secs(*by_s));
                Ok(())
            }
            SvidRow::Heal { .. } => Ok(()),
        }
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        let audit = self.audit_serials().await?;
        for (alloc, facts) in self.stack.state.identity.held_snapshot() {
            if !self.ever_running.contains(&alloc) {
                return Err(violation(format!("alloc `{alloc}` holds an SVID but never ran")));
            }
            let Some(workload) = self.workload_of.get(&alloc) else {
                return Err(violation(format!("alloc `{alloc}` holds an SVID with no workload")));
            };
            let expected = SpiffeId::for_workload(workload);
            if facts.spiffe_id != expected {
                return Err(violation(format!(
                    "held identity mismatch for `{alloc}`: held {:?}, expected {expected:?}",
                    facts.spiffe_id
                )));
            }
            if !audit.contains_key(&alloc) {
                return Err(violation(format!(
                    "alloc `{alloc}` holds an SVID with no issued_certificates audit row: the \
                     issue executor must write the audit row before holding"
                )));
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        let held = self.stack.state.identity.held_snapshot();
        let audit = self.audit_serials().await?;
        let held_ids = || join(held.keys().map(ToString::to_string));
        // K1/O1 — every Running alloc holds a valid SVID, with an audit row.
        for alloc in &self.running {
            let Some(facts) = held.get(alloc) else {
                return Err(violation(format!(
                    "running ∧ ¬held: Running alloc `{alloc}` holds NO SVID — the issue executor \
                     did not mint+hold (held set: [{}])",
                    held_ids()
                )));
            };
            let expected = self
                .workload_of
                .get(alloc)
                .map(SpiffeId::for_workload)
                .ok_or_else(|| violation(format!("Running alloc `{alloc}` has no workload")))?;
            if facts.spiffe_id != expected {
                return Err(violation(format!(
                    "held identity mismatch for `{alloc}`: held {:?}, expected {expected:?}",
                    facts.spiffe_id
                )));
            }
            if !audit.contains_key(alloc) {
                return Err(violation(format!(
                    "no audit row for Running alloc `{alloc}` (identity {expected}): the issue \
                     executor must write an issued_certificates row before holding"
                )));
            }
        }
        // K2/O2 — no Terminated alloc holds an SVID.
        for alloc in held.keys() {
            if !self.running.contains(alloc) {
                return Err(violation(format!(
                    "¬running ∧ held: alloc `{alloc}` is held but NOT in the running set \
                     [{}] — the drop executor did not remove the held leaf key (leak resistance \
                     on stop, O2/K2)",
                    join(self.running.iter().map(ToString::to_string))
                )));
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        let held = self.stack.state.identity.held_snapshot();
        let audit = match self.audit_serials().await {
            Ok(audit) => audit,
            Err(violation) => return format!("unreadable: {}", violation.cause),
        };
        let held_text = join(held.iter().map(|(alloc, facts)| {
            format!(
                "{alloc}:{}#{}",
                facts.spiffe_id,
                audit.get(alloc).map_or("none", String::as_str)
            )
        }));
        format!(
            "held=[{held_text}] running=[{}]",
            join(self.running.iter().map(ToString::to_string))
        )
    }
}

/// `svid-running-set-holds-valid-svid` on the timeline driver.
pub(crate) struct SvidRunningSetScenario;

impl TimelineScenario for SvidRunningSetScenario {
    type Plan = SvidPlan;

    fn plan(seed: RootSeed) -> SvidPlan {
        plan_svid(seed)
    }

    async fn execute(plan: &SvidPlan) -> Execution {
        let name = Invariant::SvidRunningSetHoldsValidSvid.as_canonical();
        run_world(name, SvidWorld::build(plan, None), &plan.row).await
    }
}

/// The fixed three-alloc churn — one point of the scenario's draw space: attempts 0 and 1 reach
/// Running; attempt 0 stops; attempt 2 reaches Running and attempt 1 stops.
fn canonical_churn() -> SvidPlan {
    let workload = WorkloadId::new("workload-identity-capstone")
        .unwrap_or_else(|_| unreachable!("a literal valid workload id"));
    let row = |at_ms: u64, alloc: &str, state: Written| SvidRow::AllocState {
        at_ms,
        alloc: AllocationId::new(alloc)
            .unwrap_or_else(|_| unreachable!("{alloc} is a valid allocation id")),
        workload: workload.clone(),
        state,
    };
    TimelineFile::planned(
        Invariant::SvidRunningSetHoldsValidSvid,
        RootSeed::new(0),
        RunDraws { entropy_seed: 0, ids_seed: 0, runtime_rng_seed: 0 },
        vec![
            row(0, "alloc-workload-identity-capstone-0", Written::Running),
            row(0, "alloc-workload-identity-capstone-1", Written::Running),
            row(500, "alloc-workload-identity-capstone-0", Written::Terminated),
            row(1_000, "alloc-workload-identity-capstone-2", Written::Running),
            row(1_000, "alloc-workload-identity-capstone-1", Written::Terminated),
            SvidRow::Heal { at_ms: 1_100 },
        ],
    )
}

/// Drive the fixed churn through the REAL convergence loop on its own paused runtime, optionally
/// injecting `defect` after each production-executor tick to prove teeth.
///
/// # Errors
///
/// Returns `Err(cause)` naming the violated sub-relation (`running ∧ ¬held`, `¬running ∧ held`,
/// `held identity mismatch`, or `no audit row`) for triage. With `defect = None` the relation
/// converges (the North-Star); with a defect it is violated.
pub fn drive_churn_with_executor_defect(defect: Option<ExecutorDefect>) -> Result<(), String> {
    let plan = canonical_churn();
    let runtime = paused_runtime(plan.draws.runtime_rng_seed).map_err(|e| e.to_string())?;
    let name = Invariant::SvidRunningSetHoldsValidSvid.as_canonical();
    let world = SvidWorld::build(&plan, defect);
    let result = runtime.block_on(run_world(name, world, &plan.row)).result;
    result.cause.map_or(Ok(()), Err)
}
