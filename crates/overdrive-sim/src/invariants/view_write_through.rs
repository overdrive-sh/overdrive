//! Seeded timeline scenario for the view store's write-through ordering.
//!
//! A failed durable write leaves the loaded view of its target exactly as the last successful
//! write left it.
//!
//! The owner is the `ViewStore` port (`SimViewStore`, which models the contract the redb view
//! store honours); the runtime-level ordering has its own integration test. Rows are view writes
//! against 1..=3 targets, one or two arm windows of the fsync failure, and the `heal` row. A
//! window is closed by the next arm, which re-applies the writes that failed under it and then
//! opens the next window, or by `heal`; the planner places at least one write inside every
//! window. Every row is followed by a `bulk_load` read of every target.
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

use serde::{Deserialize, Serialize};

use crate::adapters::view_store::SimViewStore;
use crate::harness::{Execution, TimelineScenario, TimelineWorld, Trace, Violation, run_world};
use crate::invariants::Invariant;
use crate::schedule::{Row, RunDraws, TimelineFile};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

const HOST: &str = "host-0";
/// One heal-phase tick.
const HEAL_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume: the first re-applies, the rest is slack.
const LIVENESS_BOUND_TICKS: u64 = 5;
/// Offsets, in whole milliseconds, writes are placed within.
const WRITE_WINDOW_MS: u64 = 3_000;
/// No window opens before this offset.
const FIRST_ARM_MS: u64 = 100;
/// The latest the first of two windows opens, so the second still has room for a write.
const FIRST_ARM_LATEST_MS: u64 = 1_400;
/// The shortest the first of two windows lasts.
const MIN_WINDOW_MS: u64 = 500;

type Counts = BTreeMap<String, u32>;

/// One row of the scenario's timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum ViewRow {
    /// Write `counts` as the restart counts of `target`'s view.
    ViewWrite { at_ms: u64, target: String, counts: Counts },
    /// Arm the view store's fsync failure.
    FaultViewStoreFsyncFailure { at_ms: u64 },
    /// The fault phase ends.
    Heal { at_ms: u64 },
}

impl Row for ViewRow {
    fn at_ms(&self) -> u64 {
        match self {
            Self::ViewWrite { at_ms, .. }
            | Self::FaultViewStoreFsyncFailure { at_ms }
            | Self::Heal { at_ms } => *at_ms,
        }
    }
}

/// A planned run: the schedule file.
pub(crate) type ViewPlan = TimelineFile<RunDraws, ViewRow>;

/// The write-through ordering scenario.
pub(crate) struct WriteThroughOrdering;

/// The arm windows as `(opens, closes)` offsets. A write placed after `opens` and no later than
/// `closes` falls inside the window: the first of two closes where the second opens, the last at
/// the end of the write window.
fn armed_windows(schedule: &mut rand_chacha::ChaCha8Rng, count: usize) -> Vec<(u64, u64)> {
    let first = schedule.gen_range(FIRST_ARM_MS..FIRST_ARM_LATEST_MS);
    if count == 1 {
        return vec![(first, WRITE_WINDOW_MS)];
    }
    let second = schedule.gen_range(first + MIN_WINDOW_MS..WRITE_WINDOW_MS - FIRST_ARM_MS);
    vec![(first, second), (second, WRITE_WINDOW_MS)]
}

fn plan_view(seed: RootSeed) -> ViewPlan {
    let invariant = Invariant::WriteThroughOrdering;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let targets: Vec<String> = (0..workload.gen_range(1..=3))
        .map(|_| format!("{:08x}", ids.next_u32()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let window_count = workload.gen_range(1..=2);
    let windows = armed_windows(&mut schedule, window_count);
    let mut rows = Vec::new();
    let write = |at_ms: u64, workload: &mut rand_chacha::ChaCha8Rng| {
        let target = &targets[workload.gen_range(0..targets.len())];
        let counts = (0..workload.gen_range(1..=3))
            .map(|index| (format!("alloc-{target}-{index}"), workload.gen_range(1..=50)))
            .collect();
        ViewRow::ViewWrite { at_ms, target: format!("workload/{target}"), counts }
    };
    // The first writes are placed one inside each window, the rest anywhere.
    let total = workload.gen_range(3..=10);
    for (opens, closes) in &windows {
        let at_ms = opens + schedule.gen_range(1..=closes - opens);
        rows.push(write(at_ms, &mut workload));
    }
    for _ in windows.len()..total {
        rows.push(write(schedule.gen_range(0..WRITE_WINDOW_MS), &mut workload));
    }
    rows.extend(
        windows.iter().map(|(opens, _)| ViewRow::FaultViewStoreFsyncFailure { at_ms: *opens }),
    );
    rows.push(ViewRow::Heal { at_ms: WRITE_WINDOW_MS + 500 });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// A target's loaded view equals its last successful write: nothing partial, nothing from a
/// failed write. A target never written successfully loads as absent.
fn check_loaded_matches_last_ok(
    name: &str,
    loaded: Option<&Counts>,
    last_ok: Option<&Counts>,
) -> Result<(), String> {
    if loaded == last_ok {
        Ok(())
    } else {
        Err(format!(
            "{name}: loaded view differs from the last successful write: loaded={loaded:?} last_ok={last_ok:?}"
        ))
    }
}

/// A write re-applied once its window closed succeeded, so it is the loaded view.
fn check_reapplied_is_loaded(
    name: &str,
    loaded: Option<&Counts>,
    reapplied: &Counts,
) -> Result<(), String> {
    if loaded == Some(reapplied) {
        Ok(())
    } else {
        Err(format!(
            "{name}: the re-applied write is not the loaded view: loaded={loaded:?} reapplied={reapplied:?}"
        ))
    }
}

/// After `heal`, no window is open and no failed write is waiting to be re-applied.
fn check_windows_closed(armed: bool, unapplied: usize) -> Result<(), String> {
    if armed || unapplied > 0 {
        Err(format!(
            "a failed write was not re-applied after the fault cleared (armed={armed}, unapplied={unapplied})"
        ))
    } else {
        Ok(())
    }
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

    async fn load(&mut self) -> Result<(), Violation> {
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
        Ok(())
    }

    async fn read(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.load().await?;
        for name in self.targets.keys() {
            let counts = self.loaded.get(name).map_or_else(|| "absent".to_owned(), render);
            trace.scenario("loaded", format!("target={name} counts={counts}"));
        }
        Ok(())
    }

    /// Re-apply each target's last failed write, which then is the loaded view.
    async fn reapply_failed(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let failed = std::mem::take(&mut self.last_failed);
        for (name, counts) in &failed {
            self.write(name, counts, trace).await?;
        }
        self.load().await?;
        for (name, counts) in &failed {
            check_reapplied_is_loaded(name, self.loaded.get(name), counts).map_err(violation)?;
        }
        Ok(())
    }
}

impl TimelineWorld for ViewWorld {
    type Row = ViewRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = HEAL_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    fn op(row: &ViewRow) -> &'static str {
        match row {
            ViewRow::ViewWrite { .. } => "view-write",
            ViewRow::FaultViewStoreFsyncFailure { .. } => "fault-view-store-fsync-failure",
            ViewRow::Heal { .. } => "heal",
        }
    }

    fn fault_class(row: &ViewRow) -> Option<FaultClass> {
        match row {
            ViewRow::FaultViewStoreFsyncFailure { .. } => Some(FaultClass::ViewStoreFsyncFailure),
            ViewRow::ViewWrite { .. } | ViewRow::Heal { .. } => None,
        }
    }

    /// `view-store-fsync-failure` clears through `clear_fsync_failure`: later writes succeed, and
    /// the first heal tick re-applies the writes that failed.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::ViewStoreFsyncFailure) {
            self.store.clear_fsync_failure();
            self.armed = false;
        }
        Ok(())
    }

    async fn advance(&mut self, _delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        if self.armed || self.last_failed.is_empty() {
            return Ok(());
        }
        // The first tick after the fault clears re-applies each target's last failed write.
        self.reapply_failed(trace).await?;
        self.read(trace).await
    }

    async fn apply(&mut self, row: &ViewRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            ViewRow::ViewWrite { target, counts, .. } => self.write(target, counts, trace).await?,
            ViewRow::FaultViewStoreFsyncFailure { .. } => {
                if self.armed {
                    // The next window closes the open one: its failed writes are re-applied
                    // before the store fails again.
                    self.store.clear_fsync_failure();
                    self.armed = false;
                    self.reapply_failed(trace).await?;
                }
                self.store.inject_fsync_failure();
                self.armed = true;
            }
            // The fault phase ends; the driver already cleared the faults through `heal`.
            ViewRow::Heal { .. } => {}
        }
        self.read(trace).await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for name in self.targets.keys() {
            check_loaded_matches_last_ok(name, self.loaded.get(name), self.last_ok.get(name))
                .map_err(violation)?;
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        check_windows_closed(self.armed, self.last_failed.len()).map_err(violation)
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
        run_world(Invariant::WriteThroughOrdering.as_canonical(), async { Ok(world) }, &plan.row)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn counts(pairs: &[(&str, u32)]) -> Counts {
        pairs.iter().map(|(alloc, n)| ((*alloc).to_owned(), *n)).collect()
    }

    fn arb_counts() -> impl Strategy<Value = Counts> {
        prop::collection::btree_map("[a-z]{1,6}", 1u32..50, 0..4)
    }

    // ---- check_loaded_matches_last_ok ----

    #[test]
    fn loaded_matching_the_last_successful_write_is_accepted() {
        let last_ok = counts(&[("alloc-a-0", 3)]);
        assert_eq!(check_loaded_matches_last_ok("t", Some(&last_ok), Some(&last_ok)), Ok(()));
    }

    #[test]
    fn a_target_never_written_loads_as_absent() {
        assert_eq!(check_loaded_matches_last_ok("t", None, None), Ok(()));
    }

    #[test]
    fn loading_a_failed_write_is_rejected() {
        // The runtime advanced its map past the fsync failure: the loaded view is the failed
        // write, not the last successful one.
        let last_ok = counts(&[("alloc-a-0", 3)]);
        let failed = counts(&[("alloc-a-0", 4)]);
        let cause = check_loaded_matches_last_ok("t", Some(&failed), Some(&last_ok))
            .expect_err("a loaded view from a failed write must be rejected");
        assert!(cause.contains("differs from the last successful write"), "{cause}");
    }

    #[test]
    fn loading_a_view_that_matches_neither_write_is_rejected() {
        let last_ok = counts(&[("alloc-a-0", 3)]);
        let partial = counts(&[("alloc-a-0", 99), ("alloc-a-1", 1)]);
        assert!(check_loaded_matches_last_ok("t", Some(&partial), Some(&last_ok)).is_err());
    }

    #[test]
    fn a_view_with_no_successful_write_behind_it_is_rejected() {
        let phantom = counts(&[("alloc-a-0", 3)]);
        assert!(check_loaded_matches_last_ok("t", Some(&phantom), None).is_err());
    }

    #[test]
    fn a_lost_successful_write_is_rejected() {
        let last_ok = counts(&[("alloc-a-0", 3)]);
        assert!(check_loaded_matches_last_ok("t", None, Some(&last_ok)).is_err());
    }

    proptest! {
        #[test]
        fn loaded_is_accepted_exactly_when_it_equals_the_last_successful_write(
            loaded in proptest::option::of(arb_counts()),
            last_ok in proptest::option::of(arb_counts()),
        ) {
            let verdict = check_loaded_matches_last_ok("t", loaded.as_ref(), last_ok.as_ref());
            prop_assert_eq!(verdict.is_ok(), loaded == last_ok);
        }
    }

    // ---- check_reapplied_is_loaded ----

    #[test]
    fn a_reapplied_write_that_is_the_loaded_view_is_accepted() {
        let reapplied = counts(&[("alloc-a-0", 4)]);
        assert_eq!(check_reapplied_is_loaded("t", Some(&reapplied), &reapplied), Ok(()));
    }

    #[test]
    fn a_reapplied_write_that_did_not_land_is_rejected() {
        let reapplied = counts(&[("alloc-a-0", 4)]);
        let stale = counts(&[("alloc-a-0", 3)]);
        let cause = check_reapplied_is_loaded("t", Some(&stale), &reapplied)
            .expect_err("a stale loaded view after the re-apply must be rejected");
        assert!(cause.contains("re-applied write is not the loaded view"), "{cause}");
    }

    #[test]
    fn a_reapplied_write_loading_as_absent_is_rejected() {
        let reapplied = counts(&[("alloc-a-0", 4)]);
        assert!(check_reapplied_is_loaded("t", None, &reapplied).is_err());
    }

    proptest! {
        #[test]
        fn reapplied_is_accepted_exactly_when_it_is_the_loaded_view(
            loaded in proptest::option::of(arb_counts()),
            reapplied in arb_counts(),
        ) {
            let verdict = check_reapplied_is_loaded("t", loaded.as_ref(), &reapplied);
            prop_assert_eq!(verdict.is_ok(), loaded.as_ref() == Some(&reapplied));
        }
    }

    // ---- check_windows_closed ----

    #[test]
    fn closed_windows_with_nothing_left_to_reapply_are_accepted() {
        assert_eq!(check_windows_closed(false, 0), Ok(()));
    }

    #[test]
    fn a_window_still_armed_after_heal_is_rejected() {
        let cause = check_windows_closed(true, 0).expect_err("an unclosed window must be rejected");
        assert!(cause.contains("not re-applied after the fault cleared"), "{cause}");
    }

    #[test]
    fn a_failed_write_left_unapplied_after_heal_is_rejected() {
        assert!(check_windows_closed(false, 1).is_err());
    }

    proptest! {
        #[test]
        fn windows_are_closed_only_when_unarmed_and_nothing_is_unapplied(
            armed in any::<bool>(),
            unapplied in 0usize..10,
        ) {
            prop_assert_eq!(check_windows_closed(armed, unapplied).is_ok(), !armed && unapplied == 0);
        }
    }
}
