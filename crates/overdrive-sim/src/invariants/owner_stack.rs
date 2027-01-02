//! The production owner stack the convergence scenarios drive: the reconciler runtime over an
//! in-memory intent store and an in-memory view store, the action shim's `AppState`, a
//! `SimObservationStore` and a `SimDriver`, all on the world's one `SimClock`.
//!
//! No tempdir and no redb file: the intent store is `LocalIntentStore::open_in_memory`, the view
//! store is `SimViewStore`, and no scenario below asserts on redb semantics (feature-delta
//! § "In-memory stores for scenarios").

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::action_shim::ShimError;
use overdrive_control_plane::action_shim::issue_svid::IssueSvidDispatchError;
use overdrive_control_plane::ca_issuance::CaIssuanceError;
use overdrive_control_plane::identity_mgr::IdentityMgr;
use overdrive_control_plane::reconciler_runtime::{
    ConvergenceError, ReconcilerRuntime,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::{AppState, noop_heartbeat};
use overdrive_core::id::NodeId;
use overdrive_core::reconcilers::{HydrateError, ReconcilerName, TargetResource};
use overdrive_core::traits::clock::Clock as _;
use overdrive_core::traits::driver::{Driver, DriverError, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocStatusRow, ObservationStore, ObservationStoreError,
};
use overdrive_reconcilers::AnyReconciler;
use overdrive_store_local::LocalIntentStore;

use crate::FaultClass;
use crate::adapters::ca::SimCa;
use crate::adapters::clock::SimClock;
use crate::adapters::dataplane::SimDataplane;
use crate::adapters::driver::SimDriver;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::view_store::SimViewStore;
use crate::harness::{TickPacer, Trace, Violation};
use crate::invariants::serve_ports::VmComposition;

/// The node name of every single-node scenario world: the host a verdict names.
pub const HOST: &str = "host-0";

/// The owner tick period of the worlds that drive the production owner stack: one reconcile pass
/// per workload per tick.
pub const OWNER_TICK: Duration = Duration::from_millis(OWNER_TICK_MS);

/// [`OWNER_TICK`] in milliseconds.
pub const OWNER_TICK_MS: u64 = 100;

/// Most failures one queueing fault row arms.
pub const MAX_QUEUED_FAILURES: u32 = 2;

/// The reason a scripted stop failure carries.
pub const STOP_FAILURE_REASON: &str = "sim-stop-failure";

/// A property of a single-node scenario world that did not hold, on [`HOST`].
pub fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

/// The path `AppState` carries for an in-memory intent store: plain data, diagnostics only.
const IN_MEMORY_INTENT_PATH: &str = "<in-memory>";

/// Logical time a convergence tick may take before its deadline.
const TICK_DEADLINE: Duration = Duration::from_secs(120);

/// The single node's id.
pub fn host_node() -> Result<NodeId, String> {
    NodeId::new(HOST).map_err(|error| format!("node id {HOST}: {error:?}"))
}

/// A `LocalIntentStore` that touches no file.
pub fn in_memory_intent_store() -> Result<Arc<LocalIntentStore>, String> {
    LocalIntentStore::open_in_memory()
        .map(Arc::new)
        .map_err(|error| format!("open in-memory intent store: {error}"))
}

/// A reconciler runtime over a `SimViewStore` with `reconcilers` registered. `new` creates and
/// canonicalises its data directory and discards the result, so the process temp directory
/// (which exists) is passed; the runtime never writes it.
pub async fn in_memory_runtime(
    reconcilers: Vec<AnyReconciler>,
) -> Result<ReconcilerRuntime, String> {
    let mut runtime = ReconcilerRuntime::new(
        &std::env::temp_dir(),
        Arc::new(SimViewStore::new()),
        std::sync::Arc::new(crate::adapters::entropy::SimEntropy::new(0)),
    )
    .map_err(|error| format!("runtime: {error:?}"))?;
    runtime
        .register(noop_heartbeat())
        .await
        .map_err(|error| format!("register noop-heartbeat: {error:?}"))?;
    for reconciler in reconcilers {
        let name = reconciler.name().clone();
        runtime
            .register(reconciler)
            .await
            .map_err(|error| format!("register {name}: {error:?}"))?;
    }
    Ok(runtime)
}

/// The composed stack.
pub struct OwnerStack {
    /// The world's clock; every component below reads it.
    pub clock: Arc<SimClock>,
    pub sim_obs: Arc<SimObservationStore>,
    pub sim_driver: Arc<SimDriver>,
    pub vm: VmComposition,
    pub state: AppState,
}

impl OwnerStack {
    /// Build the stack on `clock`. `entropy_seed` seeds the entropy the CA mints serials from.
    pub async fn build(
        clock: Arc<SimClock>,
        entropy_seed: u64,
        reconcilers: Vec<AnyReconciler>,
    ) -> Result<Self, String> {
        Self::build_over(clock, entropy_seed, reconcilers, |inner| {
            inner as Arc<dyn ObservationStore>
        })
        .await
    }

    /// [`Self::build`] with the observation port the owners see wrapped by `observation`: an
    /// ordering decorator at the existing driven port. `sim_obs` stays the unwrapped store.
    pub async fn build_over(
        clock: Arc<SimClock>,
        entropy_seed: u64,
        reconcilers: Vec<AnyReconciler>,
        observation: impl FnOnce(Arc<SimObservationStore>) -> Arc<dyn ObservationStore>,
    ) -> Result<Self, String> {
        Self::build_with(
            clock,
            entropy_seed,
            reconcilers,
            observation,
            |inner| inner as Arc<dyn Driver>,
            |inner| inner as Arc<dyn IntentStore>,
        )
        .await
    }

    /// [`Self::build_over`] with the driver port and the intent port the owners see wrapped as
    /// well: `driver` receives the `SimDriver` (`sim_driver` stays the unwrapped one, the handle a
    /// world scripts) and `intent` the in-memory store. A decorator at a driven port only orders,
    /// counts or refuses; it authors no row.
    pub async fn build_with(
        clock: Arc<SimClock>,
        entropy_seed: u64,
        reconcilers: Vec<AnyReconciler>,
        observation: impl FnOnce(Arc<SimObservationStore>) -> Arc<dyn ObservationStore>,
        driver: impl FnOnce(Arc<SimDriver>) -> Arc<dyn Driver>,
        intent: impl FnOnce(Arc<LocalIntentStore>) -> Arc<dyn IntentStore>,
    ) -> Result<Self, String> {
        let runtime = in_memory_runtime(reconcilers).await?;
        let store = intent(in_memory_intent_store()?);
        let node = host_node()?;
        let sim_obs = Arc::new(SimObservationStore::single_peer(node.clone()));
        let obs = observation(Arc::clone(&sim_obs));
        let sim_driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
        let driver = driver(Arc::clone(&sim_driver));
        let allocator = overdrive_control_plane::test_default_allocator(Arc::clone(&store));
        let vm = VmComposition::boot(clock.clone()).await?;
        let state = AppState::new(
            store,
            PathBuf::from(IN_MEMORY_INTENT_PATH),
            obs,
            Arc::new(runtime),
            driver,
            clock.clone(),
            Arc::new(SimDataplane::new()),
            Arc::new(SimCa::new(Arc::new(SimEntropy::new(entropy_seed)))),
            Arc::new(IdentityMgr::new(None)),
            node,
            allocator,
            overdrive_control_plane::test_empty_listener_facts(),
            Ipv4Addr::LOCALHOST,
            Arc::clone(&vm.worker),
            Arc::clone(&vm.owner)
                as Arc<dyn overdrive_control_plane::guest_network::SharedGuestNetworkOwner>,
            Arc::clone(&vm.gate),
            Arc::clone(&vm.pool),
            false,
        );
        Ok(Self { clock, sim_obs, sim_driver, vm, state })
    }

    /// Run one convergence tick of `reconciler` against `target`, as the owner's tick `tick`. The
    /// typed [`ConvergenceError`] is returned unflattened, so a world can match the variant the
    /// fault it armed produces.
    pub async fn tick(
        &self,
        reconciler: &ReconcilerName,
        target: &TargetResource,
        tick: u64,
    ) -> Result<(), ConvergenceError> {
        let now = self.clock.now();
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &self.state,
            reconciler,
            target,
            now,
            tick,
            now + TICK_DEADLINE,
            self.vm.owner.as_ref(),
        )
        .await
    }
}

/// Whether `error` is what an armed `alloc_status_rows` read fault produces: the reconciler's
/// hydration ended on a failed observation read (ADR-0086 D1).
pub const fn is_observation_read_failure(error: &ConvergenceError) -> bool {
    matches!(error, ConvergenceError::Hydrate(HydrateError::ObservationRead(_)))
}

/// Whether `error` is what an armed observation write fault produces at the action shim: the
/// observation store refused the shim's write as unreachable.
pub const fn is_observation_write_failure(error: &ConvergenceError) -> bool {
    matches!(
        error,
        ConvergenceError::Shim(ShimError::Observation(ObservationStoreError::Unreachable { .. }))
    )
}

/// Whether `error` is what an armed `issued_certificates` audit write fault produces at the
/// `IssueSvid` executor: the audit row (or the failure occurrence record) was refused as
/// unreachable, so nothing is held.
pub const fn is_audit_write_failure(error: &ConvergenceError) -> bool {
    matches!(
        error,
        ConvergenceError::Shim(ShimError::IssueSvid(
            IssueSvidDispatchError::Issuance {
                source: CaIssuanceError::Audit {
                    source: ObservationStoreError::Unreachable { .. }
                },
            } | IssueSvidDispatchError::IssuanceUnrecorded {
                record: ObservationStoreError::Unreachable { .. },
                ..
            }
        ))
    )
}

/// Whether `error` is what a scripted stop failure (`reason`) produces at the action shim: the
/// driver's stop failed with the scripted I/O error.
pub fn is_stop_failure(error: &ConvergenceError, reason: &str) -> bool {
    matches!(error, ConvergenceError::Shim(shim) if is_stop_failure_at_shim(shim, reason))
}

/// [`is_stop_failure`] for a failure the action shim returned directly.
pub fn is_stop_failure_at_shim(error: &ShimError, reason: &str) -> bool {
    matches!(error, ShimError::Driver(DriverError::Io(io)) if io.to_string() == reason)
}

/// The wall-clock instant, in whole milliseconds, an owner stamped on a row when the allocation
/// reached Running (`started_at`): a value the owner decided from the wall clock it read at that
/// moment, so a wall clock that lagged then shows in it. `none` before any Running observation.
pub fn started_at_text(row: &AllocStatusRow) -> String {
    row.started_at.map_or_else(
        || "none".to_owned(),
        |started| started.as_unix_duration().as_millis().to_string(),
    )
}

/// An observation-store fault a scenario row arms: the fault forms of the `observation-write-failure`
/// and `observation-read-failure` classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationFault {
    /// Queue failures for the next `write` calls.
    Write { count: u32 },
    /// Queue failures for the next allocation lifecycle writes.
    AllocLifecycleWrite { count: u32 },
    /// Queue failures for the next `alloc_status_rows` reads.
    AllocStatusRows { count: u32 },
    /// Every `alloc_status_rows` read fails until cleared.
    AllocStatusRowsRead,
}

impl ObservationFault {
    /// The fault a swarm draws for `class`, with `count` queued failures where its form queues
    /// them. Panics on a class that is neither of the two observation classes: the caller's
    /// match lists them.
    pub fn draw(class: FaultClass, count: u32, faults: &mut impl rand::Rng) -> Self {
        match class {
            FaultClass::ObservationWriteFailure if faults.gen_bool(0.5) => Self::Write { count },
            FaultClass::ObservationWriteFailure => Self::AllocLifecycleWrite { count },
            FaultClass::ObservationReadFailure if faults.gen_bool(0.5) => {
                Self::AllocStatusRows { count }
            }
            FaultClass::ObservationReadFailure => Self::AllocStatusRowsRead,
            other => unreachable!("{} is not an observation fault class", other.as_str()),
        }
    }
}

/// What a world has armed on the observation store, so it can tell the tick error an armed fault
/// explains from one nothing explains.
#[derive(Debug, Default)]
pub struct ObservationFaults {
    write_armed: bool,
    queued_reads: u32,
    read_failing: bool,
}

impl ObservationFaults {
    /// Arm `fault` on `store`: the refused calls fail as unreachable from `peer`.
    pub fn arm(&mut self, store: &SimObservationStore, fault: ObservationFault, peer: &str) {
        let unavailable = || ObservationStoreError::Unreachable { peer: peer.to_owned() };
        match fault {
            ObservationFault::Write { count } => {
                (0..count).for_each(|_| store.inject_write_failure(unavailable()));
                self.write_armed = true;
            }
            ObservationFault::AllocLifecycleWrite { count } => {
                (0..count).for_each(|_| store.inject_alloc_lifecycle_write_failure(unavailable()));
                self.write_armed = true;
            }
            ObservationFault::AllocStatusRows { count } => {
                (0..count).for_each(|_| store.inject_alloc_status_rows_failure(unavailable()));
                self.queued_reads += count;
            }
            ObservationFault::AllocStatusRowsRead => {
                store.script_alloc_status_rows_read_failure(true);
                self.read_failing = true;
            }
        }
    }

    /// Clear the write failures: `clear_write_failures`.
    pub fn clear_writes(&mut self, store: &SimObservationStore) {
        store.clear_write_failures();
        self.write_armed = false;
    }

    /// Clear the read failures: `clear_alloc_status_rows_failures` and
    /// `script_alloc_status_rows_read_failure(false)`.
    pub fn clear_reads(&mut self, store: &SimObservationStore) {
        store.clear_alloc_status_rows_failures();
        store.script_alloc_status_rows_read_failure(false);
        self.queued_reads = 0;
        self.read_failing = false;
    }

    /// Clear the faults of the observation classes among `remaining`.
    pub fn clear(&mut self, store: &SimObservationStore, remaining: &[FaultClass]) {
        if remaining.contains(&FaultClass::ObservationWriteFailure) {
            self.clear_writes(store);
        }
        if remaining.contains(&FaultClass::ObservationReadFailure) {
            self.clear_reads(store);
        }
    }

    /// A tick whose hydration read `alloc_status_rows` and succeeded: no queued read failure is
    /// left, whoever else (the observer's prior-row reads) consumed them.
    pub const fn read_succeeded(&mut self) {
        self.queued_reads = 0;
    }

    /// Whether a write fault is armed.
    pub const fn write_armed(&self) -> bool {
        self.write_armed
    }

    /// Whether `error` is the outcome of an armed read fault: the failed observation read of the
    /// hydration (a queued failure first, as the store consumes them, then the sticky one). A
    /// consumed queued failure is counted off.
    pub const fn explain_read(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        if !is_observation_read_failure(error) {
            return None;
        }
        if self.queued_reads > 0 {
            self.queued_reads -= 1;
            return Some("hydrate");
        }
        if self.read_failing { Some("hydrate") } else { None }
    }
}

/// A world the owner ticks drive: each clock step of an advance runs the world's own clock, and
/// each step that completes an owner tick period runs one owner tick.
pub trait OwnerTicked: Send {
    /// The world's pacer.
    fn pacer(&mut self) -> &mut TickPacer;
    /// The world's clock.
    fn clock(&self) -> &SimClock;
    /// Bookkeeping for one clock step the world just took.
    fn stepped(&mut self, _step: Duration) {}
    /// One owner tick.
    fn tick_owners(
        &mut self,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
}

/// Advance an [`OwnerTicked`] world by `delta`: tick its clock step by step, trace each step and
/// run the owner ticks that fall on them.
pub async fn advance_owner_ticks<W: OwnerTicked>(
    world: &mut W,
    delta: Duration,
    trace: &mut Trace,
) -> Result<(), Violation> {
    for (step, owner_tick) in world.pacer().steps(delta) {
        world.clock().tick(step);
        trace.advance(step);
        world.stepped(step);
        if owner_tick {
            world.tick_owners(trace).await?;
        }
    }
    Ok(())
}
