//! The five write-failure sites of the launch arms: an outstanding launch is ended by the next
//! evaluation, and the end a failing site intended is recorded as the allocation's durable stop
//! intent before the site's first destroying effect (restart-history-across-replacement D8 and D14,
//! ADR-0433 and ADR-0440; feature-delta section 3.4a "Executor", "Site-by-site order" and "The record
//! or the commit fails"; Gate G-2).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the launch's own allocation row, its guest-network lease,
//! its stop-intent key and the effect calls at the driven ports (the driver's stop calls, the
//! guest-network owner's teardown journal). Owner path: the shim's two launch arms through its pinned
//! driving port (`dispatch_with_guest_network_provisioner_for_test`), then the real `WorkloadLifecycle`
//! evaluation (`run_convergence_tick_with_guest_network_provisioner_for_test`) over the production
//! runtime, `GuestAddressPool`, `IdentityMgr`, `LocalIntentStore` and `SimObservationStore`. Faults
//! enter only at driven ports: the observation store's lifecycle write (`FaultObs`, one shot by row
//! state), the identity CA (`FailingCa`), the driver's `start` outcome, and the intent store's
//! stop-intent write (`RecordingIntentStore`, which also snapshots which effects had run at the
//! instant of each stop-intent write). Tier 1, in-process, `host_pure` (the file's placement).
//!
//! No test names `Action::EndLaunch`, `TransitionReason::LaunchDispositionLost` or the new stop-intent
//! port adapter: the ending evaluation is the production tick, whatever action it plans, and a row's
//! reason is compared by its variant name. So every test compiles at HEAD and stays valid after the
//! action lands.
//!
//! STATUS at HEAD. Every test that asserts the new behaviour is RED and carries
//! `#[should_panic(expected = ...)]` with its own assertion text: no site records the end it intends,
//! a `Pending` row left by a failed write is never ended (the run branch mints a successor over it),
//! and the effects run although the intent could not be recorded. The cases that hold at HEAD are
//! named GUARD.
//!
//! Not covered here, with the reason: a restart-arm site 3 whose predecessor cleanup fails in the
//! same dispatch (a second fault beside the write fault, not a site of its own); the process-death
//! case (boot's closer writes the intent's end), which is the boot closer's composed case in
//! `overdrive-control-plane/tests/integration/outstanding_launch`.

use std::sync::atomic::AtomicUsize;

use bytes::Bytes;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::traits::driver::ExitEvent;
use overdrive_core::traits::intent_store::{IntentStoreError, PutOutcome, TxnOp, TxnOutcome};
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, IntentState, StopDecider, StopIntentEnvelope,
};
use overdrive_core::transition_reason::{FailureReason, StopReason};

use super::*;

placement!(host_pure);

/// The assertion text: the failing site recorded no intent for its launch.
const NO_INTENT: &str = "no stop intent stands for the failed launch";
/// The assertion text: the outstanding launch was not ended by the next evaluation.
const NOT_ENDED: &str = "the outstanding launch was not ended by the next evaluation";

// ---------------------------------------------------------------------------
// Driven-port doubles.
// ---------------------------------------------------------------------------

/// What had run when a stop-intent key was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EffectsAtWrite {
    lease_held: bool,
    teardowns: usize,
    driver_stops: usize,
}

/// A delegating `IntentStore` that snapshots the effects at each write of a stop-intent key and can
/// refuse every such write (the store failing at the record or the commit).
struct RecordingIntentStore {
    inner: Arc<LocalIntentStore>,
    observe: Mutex<Option<Box<dyn Fn() -> EffectsAtWrite + Send + Sync>>>,
    writes: Mutex<Vec<EffectsAtWrite>>,
    refuse_writes: AtomicBool,
    refused: AtomicUsize,
}

impl RecordingIntentStore {
    fn over(inner: Arc<LocalIntentStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            observe: Mutex::new(None),
            writes: Mutex::new(Vec::new()),
            refuse_writes: AtomicBool::new(false),
            refused: AtomicUsize::new(0),
        })
    }

    fn is_stopping_key(key: &[u8]) -> bool {
        std::str::from_utf8(key).is_ok_and(|k| k.contains("/stopping/"))
    }

    /// Record the effects at a stop-intent write; `true` when the write is refused.
    fn on_stopping_write(&self) -> bool {
        if self.refuse_writes.load(Ordering::SeqCst) {
            self.refused.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        if let Some(observe) = self.observe.lock().as_ref() {
            self.writes.lock().push(observe());
        }
        false
    }
}

#[async_trait]
impl IntentStore for RecordingIntentStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        if Self::is_stopping_key(key) && self.on_stopping_write() {
            return Err(IntentStoreError::Busy);
        }
        self.inner.put(key, value).await
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        if Self::is_stopping_key(key) && self.on_stopping_write() {
            return Err(IntentStoreError::Busy);
        }
        self.inner.put_if_absent(key, value).await
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.delete(key).await
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        let writes_stopping_key =
            ops.iter().any(|op| matches!(op, TxnOp::Put { key, .. } if Self::is_stopping_key(key)));
        if writes_stopping_key && self.on_stopping_write() {
            return Err(IntentStoreError::Busy);
        }
        self.inner.txn(ops).await
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<
        Box<
            dyn futures::Stream<
                    Item = overdrive_core::traits::intent_store::IntentSubscriptionEvent,
                > + Send
                + Unpin,
        >,
        IntentStoreError,
    > {
        self.inner.watch(prefix).await
    }

    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        self.inner.scan_prefix(prefix).await
    }

    async fn export_snapshot(
        &self,
    ) -> Result<overdrive_core::traits::intent_store::StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }

    async fn bootstrap_from(
        &self,
        snapshot: overdrive_core::traits::intent_store::StateSnapshot,
    ) -> Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}

/// A competing terminal write, as the exit observer makes one: the row it writes over the launch's
/// `Pending` row while a cleanup step runs.
struct CompetingWrite {
    /// Fire on the n-th `Driver::stop` call (1-based).
    on_stop_call: usize,
    obs: Arc<dyn ObservationStore>,
    row: AllocStatusRow,
}

/// A `Driver` over `SimDriver` that records, at every stop, whether the allocation's stop intent stood
/// `Committed`, and can write a competing terminal row during the n-th stop.
struct ProbingDriver {
    inner: Arc<SimDriver>,
    intents: Mutex<Option<Arc<dyn IntentStore>>>,
    /// For each stop call: did a `Committed` intent stand for the allocation at that instant?
    committed_at_stop: Mutex<Vec<bool>>,
    competing: Mutex<Option<CompetingWrite>>,
    stops: AtomicUsize,
}

impl ProbingDriver {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(SimDriver::new(DriverType::Vm)),
            intents: Mutex::new(None),
            committed_at_stop: Mutex::new(Vec::new()),
            competing: Mutex::new(None),
            stops: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl Driver for ProbingDriver {
    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        self.inner.start(spec, supersession).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        let call = self.stops.fetch_add(1, Ordering::SeqCst) + 1;
        let store = self.intents.lock().clone();
        let committed = match store {
            Some(store) => read_intent(store.as_ref(), &handle.alloc)
                .await
                .is_some_and(|fact| fact.state == IntentState::Committed),
            None => false,
        };
        self.committed_at_stop.lock().push(committed);
        let competing = {
            let mut guard = self.competing.lock();
            if guard.as_ref().is_some_and(|c| c.on_stop_call == call) { guard.take() } else { None }
        };
        if let Some(competing) = competing {
            competing
                .obs
                .write_alloc_lifecycle(competing.row, TransitionSource::Reconciler)
                .await
                .expect("the competing terminal row is written");
        }
        self.inner.stop(handle).await
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    fn take_exit_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<ExitEvent>> {
        self.inner.take_exit_receiver()
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.inner.on_alloc_running(spec);
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_terminal(alloc_id);
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_stable(alloc_id);
    }

    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        self.inner.live_allocations()
    }

    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        self.inner.try_begin_reclamation(alloc)
    }

    fn release_supervision(&self, alloc: &AllocationId) {
        self.inner.release_supervision(alloc);
    }
}

// ---------------------------------------------------------------------------
// Reading the oracle.
// ---------------------------------------------------------------------------

/// The standing stop intent of `alloc`, decoded through its envelope; `None` when no key stands.
async fn read_intent(
    store: &dyn IntentStore,
    alloc: &AllocationId,
) -> Option<overdrive_core::traits::stop_intent::StopIntentFact> {
    let key = IntentKey::for_workload_stopping(&workload_id(), alloc);
    let bytes = store.get(key.as_bytes()).await.expect("the intent store is readable")?;
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(&bytes);
    Some(
        rkyv::from_bytes::<StopIntentEnvelope, rkyv::rancor::Error>(&aligned)
            .expect("the stored intent decodes through its envelope")
            .into_latest()
            .expect("the envelope projects to its latest payload"),
    )
}

/// The variant name of a row's reason, without its payload.
fn reason_name(row: &AllocStatusRow) -> String {
    let debug = format!("{:?}", row.reason);
    let inner = debug.strip_prefix("Some(").and_then(|s| s.strip_suffix(')')).unwrap_or(&debug);
    inner.split([' ', '{', '(']).next().unwrap_or(inner).to_owned()
}

// ---------------------------------------------------------------------------
// The sites.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    Start,
    Restart,
}

/// The write-failure site, named by the delta's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::enum_variant_names,
    reason = "each variant names the write that fails at its site; the shared postfix is the domain word"
)]
enum Site {
    /// 1 (start) and 5 (restart): the `Running` write after `driver.start` succeeded.
    RunningWrite,
    /// 2 (start) and 5 (restart): the `Failed` write after a driver error.
    FailedWrite,
    /// 3: the `end_launch_identity_failed` write.
    IdentityWrite,
    /// 4: the `end_launch(.., LaunchSuperseded, ..)` write.
    SupersededWrite,
}

/// What the next evaluation must write, per the inclusion-rule table.
struct Expected {
    state: AllocState,
    reason: &'static str,
}

fn expected_end(site: Site, record_failed: bool) -> Expected {
    if record_failed {
        // The site's cause has no source but the intent store: the launch ends `LaunchDispositionLost`.
        return Expected { state: AllocState::Failed, reason: "LaunchDispositionLost" };
    }
    match site {
        Site::RunningWrite => {
            Expected { state: AllocState::Failed, reason: "LaunchDispositionLost" }
        }
        Site::FailedWrite => Expected { state: AllocState::Failed, reason: "DriverInternalError" },
        Site::IdentityWrite => {
            Expected { state: AllocState::Failed, reason: "MtlsInterceptInstallFailed" }
        }
        Site::SupersededWrite => {
            Expected { state: AllocState::Terminated, reason: "LaunchSuperseded" }
        }
    }
}

/// Does `end` carry the cause `site` intended, with the launch-ended decider class of every failing
/// launch site (feature-delta section 3.4d, destroyers table; R37)?
fn intends(site: Site, end: &IntendedEnd) -> bool {
    match (site, end) {
        (
            Site::RunningWrite,
            IntendedEnd::Failed { reason, detail, decider: FailureDecider::LaunchEnded },
        ) => matches!(reason, FailureReason::LaunchDispositionLost) && detail.is_none(),
        (
            Site::FailedWrite,
            IntendedEnd::Failed { reason, decider: FailureDecider::LaunchEnded, .. },
        ) => {
            matches!(reason, FailureReason::DriverInternalError { .. })
        }
        (
            Site::IdentityWrite,
            IntendedEnd::Failed { reason, decider: FailureDecider::LaunchEnded, .. },
        ) => matches!(
            reason,
            FailureReason::MtlsInterceptInstallFailed { stage, .. } if stage == "identity_issue"
        ),
        (
            Site::SupersededWrite,
            IntendedEnd::Stopped { reason, terminal, decider: StopDecider::LaunchEnded },
        ) => matches!(reason, StopReason::LaunchSuperseded) && terminal.is_none(),
        _ => false,
    }
}

fn successor_action(predecessor: &str, successor: &str) -> Action {
    Action::RestartAllocation {
        alloc_id: alloc(predecessor),
        spec: spec(successor),
        kind: WorkloadKind::Service,
        ordinal: "2".parse().expect("a valid ordinal"),
    }
}

/// One built case: the rig, the launch it dispatches and the doubles it watches.
struct Case {
    rig: Rig,
    probe: Arc<ProbingDriver>,
    intents: Arc<RecordingIntentStore>,
    arm: Arm,
    site: Site,
    /// The allocation whose launch fails.
    launch: &'static str,
    /// The restart arm's predecessor.
    predecessor: &'static str,
}

impl Case {
    async fn build(arm: Arm, site: Site) -> Self {
        let probe = ProbingDriver::new();
        let scripted = Arc::new(match site {
            Site::FailedWrite => ScriptedStartDriver::other_error(),
            Site::SupersededWrite | Site::RunningWrite | Site::IdentityWrite => {
                ScriptedStartDriver::new()
            }
        });
        let driver: Arc<dyn Driver> = match site {
            Site::RunningWrite | Site::IdentityWrite => Arc::clone(&probe) as Arc<dyn Driver>,
            Site::FailedWrite | Site::SupersededWrite => Arc::clone(&scripted) as Arc<dyn Driver>,
        };
        let recorder: Mutex<Option<Arc<RecordingIntentStore>>> = Mutex::new(None);
        let rig = Rig::build_over(driver, |store| {
            let recording = RecordingIntentStore::over(store);
            *recorder.lock() = Some(Arc::clone(&recording));
            recording as Arc<dyn IntentStore>
        })
        .await;
        let intents = recorder.lock().take().expect("the recorder was built");
        scripted.attach_obs(Arc::clone(&rig.obs) as Arc<dyn ObservationStore>);
        *probe.intents.lock() = Some(Arc::clone(&rig.state.store) as Arc<dyn IntentStore>);
        let pool = Arc::clone(&rig.pool);
        let owner = Arc::clone(&rig.owner);
        let probe_for_observer = Arc::clone(&probe);
        let launch = if arm == Arm::Start {
            "alloc-prelaunch-service-0"
        } else {
            "alloc-prelaunch-service-1"
        };
        *intents.observe.lock() = Some(Box::new(move || {
            EffectsAtWrite {
            lease_held: pool.snapshot().contains_key(&alloc(launch)),
            teardowns: owner
                .journal()
                .iter()
                .filter(|entry| {
                    matches!(&entry.call, TestOwnerCall::Teardown { alloc: a, .. } if *a == alloc(launch))
                })
                .count(),
            driver_stops: probe_for_observer.stops.load(Ordering::SeqCst)
                + scripted.stops.lock().len(),
        }
        }));
        rig.put_service().await;
        if arm == Arm::Restart {
            rig.seed_crashed_predecessor("alloc-prelaunch-service-0", true).await;
        }
        if site == Site::IdentityWrite {
            rig.ca.arm(true);
        }
        Self { rig, probe, intents, arm, site, launch, predecessor: "alloc-prelaunch-service-0" }
    }

    /// Arm the one-shot lifecycle write failure of the site.
    fn arm_write_failure(&self) {
        let failing_state = match self.site {
            Site::RunningWrite => AllocState::Running,
            Site::FailedWrite | Site::IdentityWrite => AllocState::Failed,
            Site::SupersededWrite => AllocState::Terminated,
        };
        *self.rig.obs.fail_next_write_of.lock() = Some(failing_state);
    }

    async fn dispatch_launch(&self) -> Result<(), ShimError> {
        match self.arm {
            Arm::Start => self.rig.dispatch(start_action(self.launch, WorkloadKind::Service)).await,
            Arm::Restart => {
                self.rig.dispatch(successor_action(self.predecessor, self.launch)).await
            }
        }
    }

    /// The failing dispatch and its preconditions: the dispatch failed, the launch's row is
    /// `Pending`, its lease is held by the launch or was released by the site, and no other row was
    /// added.
    async fn fail_the_site(&self) {
        self.arm_write_failure();
        let result = self.dispatch_launch().await;
        assert!(
            result.is_err(),
            "precondition: the site's write failed and was returned: {result:?}"
        );
        let row = self.rig.row(self.launch).await.expect("precondition: the launch wrote its row");
        assert_eq!(
            row.state,
            AllocState::Pending,
            "precondition: a failed end write leaves the launch's row Pending: {row:?}"
        );
    }

    fn other_rows_than_the_launch(rows: &[AllocStatusRow], keep: &[&str]) -> Vec<String> {
        rows.iter()
            .map(|row| row.alloc_id.as_str().to_owned())
            .filter(|id| id != keep[0] && !keep.contains(&id.as_str()))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// The scenarios.
// ---------------------------------------------------------------------------

/// One test per (arm, site) of a scenario, each carrying the scenario's RED text, so a site's failure
/// names its own case.
macro_rules! per_site_tests {
    ($name:ident, $helper:ident, $red:literal) => {
        mod $name {
            use super::*;

            placement!(host_pure);

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn start_arm_running_write() {
                $helper(Arm::Start, Site::RunningWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn start_arm_failed_write() {
                $helper(Arm::Start, Site::FailedWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn start_arm_identity_write() {
                $helper(Arm::Start, Site::IdentityWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn start_arm_superseded_write() {
                $helper(Arm::Start, Site::SupersededWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn restart_arm_running_write() {
                $helper(Arm::Restart, Site::RunningWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn restart_arm_failed_write() {
                $helper(Arm::Restart, Site::FailedWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn restart_arm_identity_write() {
                $helper(Arm::Restart, Site::IdentityWrite).await;
            }

            #[tokio::test]
            #[should_panic(expected = $red)]
            async fn restart_arm_superseded_write() {
                $helper(Arm::Restart, Site::SupersededWrite).await;
            }
        }
    };
}

/// Given a launch whose end write fails at a site of the start arm or the restart arm
/// When the dispatch returns its error
/// Then the allocation's stop intent stands `Committed` carrying the end the site intended (site 1:
/// `Failed` / `LaunchDispositionLost`; site 2: the driver error's reason; site 3: the identity-issue
/// reason; site 4: `LaunchSuperseded` with no terminal claim), and the row is still `Pending`.
async fn intended_end_is_committed(arm: Arm, site: Site) {
    let case = Case::build(arm, site).await;
    case.fail_the_site().await;

    let intent = read_intent(case.rig.state.store.as_ref(), &alloc(case.launch))
        .await
        .unwrap_or_else(|| panic!("{NO_INTENT}: {arm:?} arm, site {site:?}"));
    assert_eq!(intent.state, IntentState::Committed, "{arm:?} {site:?}: a destroyer commits");
    assert!(
        intends(site, &intent.end),
        "{arm:?} arm, site {site:?}: the intent carries the end the site intended, got {:?}",
        intent.end
    );
}

per_site_tests!(
    a_failed_end_write_leaves_the_intended_end_as_a_committed_stop_intent_at_every_site,
    intended_end_is_committed,
    "no stop intent stands for the failed launch"
);

/// Given the intent was recorded before any effect
/// When the site runs
/// Then at the instant the stop-intent key is written the launch still holds its lease, no network
/// teardown has been journaled and the driver has not been asked to stop (the record and the commit
/// are the site's first steps).
async fn commit_precedes_effects(arm: Arm, site: Site) {
    let case = Case::build(arm, site).await;
    case.fail_the_site().await;

    let writes = case.intents.writes.lock().clone();
    assert!(
        !writes.is_empty(),
        "the stop intent was not written before the site's first destroying effect: \
         {arm:?} arm, site {site:?} wrote no stop-intent key"
    );
    let first = writes[0];
    assert_eq!(
        first,
        EffectsAtWrite { lease_held: true, teardowns: 0, driver_stops: 0 },
        "{arm:?} arm, site {site:?}: the first stop-intent write came after an effect"
    );
}

per_site_tests!(
    the_intended_end_is_committed_before_the_sites_first_effect,
    commit_precedes_effects,
    "the stop intent was not written before the site's first destroying effect"
);

/// Given a launch whose end write failed at a site, in either arm
/// When the next evaluation runs
/// Then the `Pending` row ends with the cause of the inclusion-rule table, the evaluation's cleanup
/// errors on no resource the site had already released, no successor row exists yet, the launch's
/// lease is released and its stop intent is cleared.
async fn next_evaluation_ends_launch(arm: Arm, site: Site) {
    let case = Case::build(arm, site).await;
    case.fail_the_site().await;

    let tick = case.rig.tick(1).await;

    let row = case.rig.row(case.launch).await.expect("the launch's row");
    let want = expected_end(site, false);
    assert!(
        row.state == want.state && reason_name(&row) == want.reason,
        "{NOT_ENDED}: {arm:?} arm, site {site:?}: wanted {:?} / {}, got {:?} / {} ({tick:?})",
        want.state,
        want.reason,
        row.state,
        reason_name(&row)
    );
    assert!(
        tick.is_ok(),
        "{arm:?} arm, site {site:?}: the cleanup errored on a resource the site had already \
         released: {tick:?}"
    );
    let rows = case.rig.rows().await;
    let keep = [case.launch, case.predecessor];
    assert_eq!(
        Case::other_rows_than_the_launch(&rows, &keep),
        Vec::<String>::new(),
        "{arm:?} arm, site {site:?}: a successor exists before the launch ended"
    );
    assert!(
        !case.rig.has_lease(case.launch),
        "{arm:?} arm, site {site:?}: the launch's lease is released"
    );
    assert!(
        read_intent(case.rig.state.store.as_ref(), &alloc(case.launch)).await.is_none(),
        "{arm:?} arm, site {site:?}: the writer of the ended row clears the stop intent"
    );
}

per_site_tests!(
    the_next_evaluation_ends_the_outstanding_launch_before_any_successor_at_every_site,
    next_evaluation_ends_launch,
    "the outstanding launch was not ended by the next evaluation"
);

/// Given the stop-intent write fails (the record, or the commit) at a site
/// When the site runs
/// Then it destroys nothing: the driver is not asked to stop, no network teardown is journaled, the
/// lease is still held, no row is written, and the site returns the store error. After the store
/// recovers the next evaluation ends the launch `Failed` / `LaunchDispositionLost` whatever the site
/// meant (the stated exposure: a launch whose site record failed ends `LaunchDispositionLost`).
async fn unrecordable_intent_destroys_nothing(arm: Arm, site: Site) {
    let case = Case::build(arm, site).await;
    case.intents.refuse_writes.store(true, Ordering::SeqCst);
    case.arm_write_failure();

    let result = case.dispatch_launch().await;

    assert!(result.is_err(), "the site returns an error: {result:?}");
    let journal_teardowns = case
        .rig
        .owner
        .journal()
        .iter()
        .filter(|entry| {
            matches!(&entry.call, TestOwnerCall::Teardown { alloc: a, .. } if *a == alloc(case.launch))
        })
        .count();
    let driver_stops = case.probe.stops.load(Ordering::SeqCst);
    assert!(
        journal_teardowns == 0 && driver_stops == 0 && case.rig.has_lease(case.launch),
        "an effect ran although the stop intent could not be recorded: {arm:?} arm, site \
         {site:?} (teardowns {journal_teardowns}, driver stops {driver_stops}, lease held {})",
        case.rig.has_lease(case.launch)
    );
    assert_eq!(
        case.rig.row(case.launch).await.map(|row| row.state),
        Some(AllocState::Pending),
        "no row is written over the Pending launch"
    );

    case.intents.refuse_writes.store(false, Ordering::SeqCst);
    let tick = case.rig.tick(1).await;
    let row = case.rig.row(case.launch).await.expect("the launch's row");
    let want = expected_end(site, true);
    assert!(
        row.state == want.state && reason_name(&row) == want.reason,
        "{NOT_ENDED}: {arm:?} arm, site {site:?}: wanted {:?} / {}, got {:?} / {} ({tick:?})",
        want.state,
        want.reason,
        row.state,
        reason_name(&row)
    );
}

per_site_tests!(
    a_site_whose_intent_cannot_be_recorded_destroys_nothing_and_the_launch_ends_charged,
    unrecordable_intent_destroys_nothing,
    "an effect ran although the stop intent could not be recorded"
);

/// Given an exit observer that writes a terminal row over the launch's `Pending` row while the
/// evaluation's cleanup stops the started VM (site 1)
/// When the evaluation reaches its write
/// Then the competing row stands (its own reason, not `LaunchDispositionLost`), exactly one terminal
/// occurrence exists for the allocation, and the evaluation returns `Ok`.
#[tokio::test]
#[should_panic(expected = "the competing terminal row did not stand")]
async fn a_competing_terminal_write_during_the_cleanup_stands_and_is_not_restamped() {
    let case = Case::build(Arm::Start, Site::RunningWrite).await;
    case.fail_the_site().await;
    // The exit observer's row over the launch's `Pending` row: the stored row, ended as a crash.
    let mut competing = case.rig.row(case.launch).await.expect("the launch's Pending row");
    competing.state = AllocState::Failed;
    competing.updated_at.counter += 100;
    competing.reason = Some(TransitionReason::WorkloadCrashedImmediately {
        exit_code: Some(17),
        signal: None,
        stderr_tail: None,
    });
    // The site's own stop is call 1; the evaluation's cleanup is call 2.
    *case.probe.competing.lock() = Some(CompetingWrite {
        on_stop_call: 2,
        obs: Arc::clone(&case.rig.obs) as Arc<dyn ObservationStore>,
        row: competing,
    });

    let tick = case.rig.tick(1).await;

    let row = case.rig.row(case.launch).await.expect("the launch's row");
    assert!(
        row.state == AllocState::Failed
            && matches!(row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "the competing terminal row did not stand: got {:?} / {} ({tick:?})",
        row.state,
        reason_name(&row)
    );
    let terminal_occurrences = case
        .rig
        .state
        .obs
        .alloc_lifecycle_occurrences(&alloc(case.launch))
        .await
        .expect("occurrences readable")
        .iter()
        .filter(|occurrence| occurrence.to.is_terminal())
        .count();
    assert_eq!(terminal_occurrences, 1, "exactly one terminal occurrence, the competing writer's");
    assert!(tick.is_ok(), "a competing terminal write is a no-op for the evaluation: {tick:?}");
}

/// A `Pending` row whose end the next evaluation cannot write keeps its stop intent for the next
/// paced evaluation: the cause survives an error between attempts. (GUARD for the part that holds at
/// HEAD: with no intent written at HEAD the assertion is on the absence of a lost row, asserted in
/// the RED scenarios above; this one pins that a Running or Failed-and-ended launch leaves no intent
/// behind.)
/// Given a launch that ended normally (the `Running` write succeeds)
/// Then no stop-intent key stands for it. GUARD: holds at HEAD.
#[tokio::test]
async fn a_launch_that_ended_normally_leaves_no_stop_intent() {
    let case = Case::build(Arm::Start, Site::RunningWrite).await;

    case.rig
        .dispatch(start_action(case.launch, WorkloadKind::Service))
        .await
        .expect("the start dispatches");

    assert_eq!(case.rig.row(case.launch).await.map(|row| row.state), Some(AllocState::Running));
    assert!(
        read_intent(case.rig.state.store.as_ref(), &alloc(case.launch)).await.is_none(),
        "a launch whose writes all succeeded records no stop intent"
    );
    assert!(
        case.intents.writes.lock().is_empty(),
        "the success path of the Running write pays no stop-intent write"
    );
}
