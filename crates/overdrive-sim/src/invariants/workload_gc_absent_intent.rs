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

use overdrive_core::TerminalCondition;
use overdrive_core::aggregate::{
    DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput, VmInput, WorkloadIntent,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_core::transition_reason::StoppedBy;
use rand::Rng as _;

use crate::RootSeed;
use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, run_world, settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{HOST, OwnerStack};
use crate::schedule::{Row, RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;

/// The owner tick period: one reconcile pass per workload per tick.
const OWNER_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the GC-only scenario's liveness check may consume (architecture.md § 7).
const GC_LIVENESS_TICKS: u64 = 3;
/// Heal ticks the resubmit scenario's liveness check may consume (architecture.md § 7).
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

row_enum! {
    /// One row of `workload-gc-orphan-converges`.
    pub(crate) enum GcOrphanRow {
        /// Put the workload's intent.
        Submit { workload: WorkloadId } = "submit",
        /// Delete the workload's intent.
        Orphan { workload: WorkloadId } = "orphan",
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
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A scenario's row enum: it applies each of its rows to the world by calling the world's shared
/// helpers.
pub(crate) trait GcRows: Row + Send + Sync + Sized + 'static {
    /// Heal ticks the scenario's liveness check may consume (architecture.md § 7).
    const LIVENESS_TICKS: u64;

    fn op(&self) -> &'static str;

    fn apply(
        &self,
        world: &mut GcWorld<Self>,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
}

impl GcRows for GcOrphanRow {
    const LIVENESS_TICKS: u64 = GC_LIVENESS_TICKS;

    fn op(&self) -> &'static str {
        Self::op(self)
    }

    async fn apply(&self, world: &mut GcWorld<Self>, trace: &mut Trace) -> Result<(), Violation> {
        match self {
            Self::Heal { .. } => Ok(()),
            Self::Submit { workload, .. } => world.submit(workload, trace).await,
            Self::Orphan { workload, .. } => world.orphan(workload, trace).await,
        }
    }
}

impl GcRows for GcResubmitRow {
    const LIVENESS_TICKS: u64 = RESUBMIT_LIVENESS_TICKS;

    fn op(&self) -> &'static str {
        Self::op(self)
    }

    async fn apply(&self, world: &mut GcWorld<Self>, trace: &mut Trace) -> Result<(), Violation> {
        match self {
            Self::Heal { .. } => Ok(()),
            Self::Submit { workload, .. } => world.submit(workload, trace).await,
            Self::Orphan { workload, .. } => world.orphan(workload, trace).await,
            Self::Resubmit { workload, .. } => world.resubmit(workload, trace).await,
        }
    }
}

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
    rows.push(GcResubmitRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the world knows about one workload's intent.
enum Intent {
    /// The intent is present and the workload has not been orphaned.
    Present,
    /// The intent was deleted; `held` are the allocations the workload held at that moment.
    Absent { held: BTreeSet<AllocationId> },
    /// The intent was put again after being deleted.
    Resubmitted { held: BTreeSet<AllocationId> },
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
    rows_of_scenario: PhantomData<fn(&R)>,
}

fn job_intent(workload: &WorkloadId) -> Result<WorkloadIntent, Violation> {
    Job::from_submit(JobSpecInput {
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
    })
    .map(WorkloadIntent::Job)
    .map_err(|error| violation(format!("valid job spec for {workload}: {error:?}")))
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

const fn stamped_by_gc(row: &AllocStatusRow) -> bool {
    matches!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }))
}

fn terminal_text(row: &AllocStatusRow) -> String {
    row.terminal.as_ref().map_or_else(|| "none".to_owned(), |terminal| format!("{terminal:?}"))
}

fn describe(row: &AllocStatusRow) -> String {
    format!("state={:?} terminal={}", row.state, terminal_text(row))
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
            rows_of_scenario: PhantomData,
        })
    }

    /// Reload the workloads' allocation rows from the observation port.
    async fn refresh(&mut self) -> Result<(), Violation> {
        let rows = self
            .stack
            .state
            .obs
            .alloc_status_rows()
            .await
            .map_err(|error| violation(format!("read alloc rows: {error:?}")))?;
        self.rows = rows
            .into_iter()
            .filter(|row| self.workloads.contains_key(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect();
        Ok(())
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
            self.stack.tick(&self.reconciler, &target, self.tick).await.map_err(violation)?;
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
            let Intent::Resubmitted { held } = intent else { continue };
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
        let archived = job_intent(workload)?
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

    async fn submit(&mut self, workload: &WorkloadId, trace: &mut Trace) -> Result<(), Violation> {
        declare_workload(&*self.stack.state.store, &job_intent(workload)?).await;
        self.workloads.insert(workload.clone(), Intent::Present);
        trace.scenario("submit", format!("workload={workload} intent=present"));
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
        let held = match self.workloads.remove(workload) {
            Some(Intent::Absent { held } | Intent::Resubmitted { held }) => held,
            Some(Intent::Present) | None => BTreeSet::new(),
        };
        trace.scenario(
            "resubmit",
            format!("workload={workload} intent=present prior={}", id_list(&held)),
        );
        self.workloads.insert(workload.clone(), Intent::Resubmitted { held });
        Ok(())
    }
}

impl<R: GcRows> TimelineWorld for GcWorld<R> {
    type Row = R;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = R::LIVENESS_TICKS;

    fn op(row: &R) -> &'static str {
        row.op()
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
                    if !rows.any(|row| row.state == AllocState::Running) {
                        return Err(violation(format!(
                            "workload `{workload}` never reached Running"
                        )));
                    }
                }
                Intent::Absent { .. } => {
                    let converged = rows.peek().is_some()
                        && rows.all(|row| {
                            matches!(row.state, AllocState::Terminated | AllocState::Failed)
                                && stamped_by_gc(row)
                        });
                    if !converged {
                        return Err(violation(format!(
                            "gc.converges / gc.terminal_claim: not every alloc of workload \
                             `{workload}` reached a terminal state stamped \
                             `Some(Stopped {{ by: SystemGc }})`; rows: {:?}",
                            self.rows_of(workload).collect::<Vec<_>>()
                        )));
                    }
                }
                Intent::Resubmitted { held } => {
                    let placed = rows.any(|row| {
                        !held.contains(&row.alloc_id) && row.state == AllocState::Running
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

    fn plan(seed: RootSeed) -> GcPlan<GcResubmitRow> {
        plan_gc_resubmit(seed)
    }

    async fn execute(plan: &GcPlan<GcResubmitRow>) -> Execution {
        let name = Invariant::WorkloadGcResubmitCreatesFresh.as_canonical();
        run_world(name, GcWorld::<GcResubmitRow>::build(plan), &plan.row).await
    }
}
