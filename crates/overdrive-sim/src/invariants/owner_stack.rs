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

use overdrive_control_plane::identity_mgr::IdentityMgr;
use overdrive_control_plane::reconciler_runtime::{
    ReconcilerRuntime, run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::{AppState, noop_heartbeat};
use overdrive_core::id::NodeId;
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::clock::Clock as _;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_reconcilers::AnyReconciler;
use overdrive_store_local::LocalIntentStore;

use crate::adapters::ca::SimCa;
use crate::adapters::clock::SimClock;
use crate::adapters::dataplane::SimDataplane;
use crate::adapters::driver::SimDriver;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::view_store::SimViewStore;
use crate::invariants::serve_ports::VmComposition;

/// The node name of every single-node scenario world: the host a verdict names.
pub const HOST: &str = "host-0";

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
    let mut runtime = ReconcilerRuntime::new(&std::env::temp_dir(), Arc::new(SimViewStore::new()))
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
        let runtime = in_memory_runtime(reconcilers).await?;
        let store = in_memory_intent_store()?;
        let node = host_node()?;
        let sim_obs = Arc::new(SimObservationStore::single_peer(node.clone()));
        let obs = observation(Arc::clone(&sim_obs));
        let sim_driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
        let driver: Arc<dyn Driver> = sim_driver.clone();
        let allocator = overdrive_control_plane::test_default_allocator(
            Arc::clone(&store) as Arc<dyn IntentStore>
        );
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

    /// Run one convergence tick of `reconciler` against `target`, as the owner's tick `tick`.
    pub async fn tick(
        &self,
        reconciler: &ReconcilerName,
        target: &TargetResource,
        tick: u64,
    ) -> Result<(), String> {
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
        .map_err(|error| format!("tick {tick} of {reconciler} on {target}: {error:?}"))
    }
}
