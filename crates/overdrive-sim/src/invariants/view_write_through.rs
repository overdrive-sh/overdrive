//! Seeded timeline scenario for the view store's write-through ordering.
//!
//! A failed durable write leaves the loaded view of its target exactly as the last successful
//! write left it.
//!
//! The owner is the `ViewStore` port (`SimViewStore`, which models the contract the redb view
//! store honours); the runtime-level ordering has its own integration test. Rows are view writes
//! against 1..=3 targets, one or two arms of the fsync failure, and the `heal` row. Every row is
//! followed by a `bulk_load` read of every target.
//!
//! Safety, after every row and heal tick: each target's loaded view equals its last successful
//! write (nothing partial, nothing from a failed write). Liveness, from the `heal` row: the first
//! heal tick re-applies each target's last failed write, which then is the loaded view.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use overdrive_control_plane::view_store::ViewStoreExt as _;
use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::{Reconciler, TargetResource};
use overdrive_reconcilers::{WorkloadLifecycle, WorkloadLifecycleView};
use rand::{Rng as _, RngCore as _};

use crate::RootSeed;
use crate::adapters::view_store::SimViewStore;
use crate::harness::{Execution, TimelineScenario, TimelineWorld, Trace, Violation, run_world};
use crate::invariants::Invariant;
use crate::seed::StreamKind;

const HOST: &str = "host-0";
/// One heal-phase tick.
const HEAL_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume: the first re-applies, the rest is slack.
const LIVENESS_BOUND_TICKS: u64 = 5;
/// Offsets, in whole milliseconds, writes are placed within.
const WRITE_WINDOW_MS: u64 = 3_000;

type Counts = BTreeMap<String, u32>;

/// One row of the scenario's timeline.
#[derive(Debug, Clone)]
pub(crate) enum ViewRow {
    /// Write `counts` as the restart counts of `target`'s view.
    ViewWrite { at_ms: u64, target: String, counts: Counts },
    /// Arm the view store's fsync failure.
    FaultViewStoreFsyncFailure { at_ms: u64 },
    /// The fault phase ends.
    Heal { at_ms: u64 },
}

/// A planned run.
pub(crate) struct ViewPlan {
    runtime_rng_seed: u64,
    rows: Vec<ViewRow>,
}

/// The write-through ordering scenario.
pub(crate) struct WriteThroughOrdering;

fn plan_view(seed: RootSeed) -> ViewPlan {
    let invariant = Invariant::WriteThroughOrdering;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let runtime_rng_seed = schedule.next_u64();

    let targets: Vec<String> = (0..workload.gen_range(1..=3))
        .map(|_| format!("{:08x}", ids.next_u32()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut rows = Vec::new();
    for _ in 0..workload.gen_range(3..=10) {
        let target = &targets[workload.gen_range(0..targets.len())];
        let counts = (0..workload.gen_range(1..=3))
            .map(|index| (format!("alloc-{target}-{index}"), workload.gen_range(1..=50)))
            .collect();
        rows.push(ViewRow::ViewWrite {
            at_ms: schedule.gen_range(0..WRITE_WINDOW_MS),
            target: format!("workload/{target}"),
            counts,
        });
    }
    for _ in 0..workload.gen_range(1..=2) {
        rows.push(ViewRow::FaultViewStoreFsyncFailure {
            at_ms: schedule.gen_range(0..WRITE_WINDOW_MS),
        });
    }
    rows.push(ViewRow::Heal { at_ms: WRITE_WINDOW_MS + 500 });
    ViewPlan { runtime_rng_seed, rows }
}

struct ViewWorld {
    store: SimViewStore,
    armed: bool,
    targets: BTreeMap<String, TargetResource>,
    /// The last write that succeeded, per target.
    last_ok: BTreeMap<String, Counts>,
    /// The last write that failed since the target's last success, per target.
    last_failed: BTreeMap<String, Counts>,
    loaded: BTreeMap<String, Counts>,
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

fn render(counts: &Counts) -> String {
    let body: Vec<String> = counts.iter().map(|(alloc, n)| format!("{alloc}:{n}")).collect();
    format!("{{{}}}", body.join(","))
}

impl ViewWorld {
    fn target(&mut self, name: &str) -> Result<TargetResource, Violation> {
        if let Some(target) = self.targets.get(name) {
            return Ok(target.clone());
        }
        let target = TargetResource::new(name)
            .map_err(|error| violation(format!("target {name}: {error:?}")))?;
        self.targets.insert(name.to_owned(), target.clone());
        Ok(target)
    }

    async fn write(
        &mut self,
        name: &str,
        counts: &Counts,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        let target = self.target(name)?;
        let mut view = WorkloadLifecycleView::default();
        for (alloc, count) in counts {
            let alloc = AllocationId::new(alloc)
                .map_err(|error| violation(format!("alloc id {alloc}: {error:?}")))?;
            view.restart_counts.insert(alloc, *count);
        }
        let outcome =
            self.store.write_through(<WorkloadLifecycle as Reconciler>::NAME, &target, &view).await;
        if outcome.is_ok() {
            self.last_ok.insert(name.to_owned(), counts.clone());
            self.last_failed.remove(name);
        } else {
            self.last_failed.insert(name.to_owned(), counts.clone());
        }
        trace.scenario(
            "write",
            format!("target={name} {}", if outcome.is_ok() { "ok" } else { "err" }),
        );
        if outcome.is_ok() == self.armed {
            return Err(violation(format!(
                "write to {name} {} with the fsync failure {}",
                if outcome.is_ok() { "succeeded" } else { "failed" },
                if self.armed { "armed" } else { "cleared" }
            )));
        }
        Ok(())
    }

    async fn read(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let loaded = self
            .store
            .bulk_load::<WorkloadLifecycleView>(<WorkloadLifecycle as Reconciler>::NAME)
            .await
            .map_err(|error| violation(format!("bulk_load: {error}")))?;
        self.loaded = loaded
            .into_iter()
            .map(|(target, view)| {
                let counts =
                    view.restart_counts.iter().map(|(alloc, n)| (alloc.to_string(), *n)).collect();
                (target.to_string(), counts)
            })
            .collect();
        for name in self.targets.keys() {
            let counts = self.loaded.get(name).map_or_else(|| "absent".to_owned(), render);
            trace.scenario("loaded", format!("target={name} counts={counts}"));
        }
        Ok(())
    }
}

impl TimelineWorld for ViewWorld {
    type Row = ViewRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = HEAL_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    fn at_ms(row: &ViewRow) -> u64 {
        match row {
            ViewRow::ViewWrite { at_ms, .. }
            | ViewRow::FaultViewStoreFsyncFailure { at_ms }
            | ViewRow::Heal { at_ms } => *at_ms,
        }
    }

    fn op(row: &ViewRow) -> &'static str {
        match row {
            ViewRow::ViewWrite { .. } => "view-write",
            ViewRow::FaultViewStoreFsyncFailure { .. } => "fault-view-store-fsync-failure",
            ViewRow::Heal { .. } => "heal",
        }
    }

    async fn advance(&mut self, _delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        if self.armed || self.last_failed.is_empty() {
            return Ok(());
        }
        // The first tick after the fault clears re-applies each target's last failed write.
        for (name, counts) in std::mem::take(&mut self.last_failed) {
            self.write(&name, &counts, trace).await?;
        }
        self.read(trace).await
    }

    async fn apply(&mut self, row: &ViewRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            ViewRow::ViewWrite { target, counts, .. } => self.write(target, counts, trace).await?,
            ViewRow::FaultViewStoreFsyncFailure { .. } => {
                self.store.inject_fsync_failure();
                self.armed = true;
                trace.scenario("fault", "view store fsync armed");
            }
            ViewRow::Heal { .. } => {
                self.store.clear_fsync_failure();
                self.armed = false;
                trace.scenario("fault", "view store fsync cleared");
            }
        }
        self.read(trace).await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for name in self.targets.keys() {
            if self.loaded.get(name) != self.last_ok.get(name) {
                return Err(violation(format!(
                    "{name}: loaded view differs from the last successful write: loaded={:?} last_ok={:?}",
                    self.loaded.get(name),
                    self.last_ok.get(name)
                )));
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        if self.last_failed.is_empty() && !self.armed {
            Ok(())
        } else {
            Err(violation("a failed write was not re-applied after the fault cleared".to_owned()))
        }
    }

    async fn final_state(&mut self) -> String {
        self.loaded
            .iter()
            .map(|(name, counts)| format!("{name}={}", render(counts)))
            .collect::<Vec<_>>()
            .join(";")
    }
}

impl TimelineScenario for WriteThroughOrdering {
    type Plan = ViewPlan;

    fn runtime_rng_seed(plan: &ViewPlan) -> u64 {
        plan.runtime_rng_seed
    }

    fn plan(seed: RootSeed) -> ViewPlan {
        plan_view(seed)
    }

    fn execute(plan: &ViewPlan) -> impl Future<Output = Execution> {
        let world = ViewWorld {
            store: SimViewStore::new(),
            armed: false,
            targets: BTreeMap::new(),
            last_ok: BTreeMap::new(),
            last_failed: BTreeMap::new(),
            loaded: BTreeMap::new(),
        };
        run_world(Invariant::WriteThroughOrdering.as_canonical(), async { Ok(world) }, &plan.rows)
    }
}
