//! An exit is recorded faithfully and joined with the standing stop intent, and an allocation whose
//! execution is gone is ended by what its scope holds (`docs/feature/restart-history-across-replacement`,
//! D13, D15, D16, D18; ADR-0439, ADR-0441, ADR-0442, ADR-0444; feature-delta sections 3.4c and 3.4f;
//! Gates G-5 and G-7), driven through the production composition.
//!
//! One `Node` is one lifetime of `run_server` (`workload_deletion::support`): the public HTTPS surface,
//! the injected clock and a `SimDriver` scripted only at the driven port (`inject_exit_after` for the
//! exit's kind). Faults enter at driven ports only: the observation store (`IssueFaultStore`: refuse one
//! allocation's terminal row write, order the accepted ones), the driver (`LedgerDriver` records the
//! hook and the release), the intent store (`AllocatorFaultStore`: the clear of a stop intent) and the
//! simulated host (`SimVmHostState`: the scope left standing). No row, key, record or head is seeded.
//!
//! A scenario that holds at HEAD is a GUARD. A scenario whose behaviour does not exist yet fails at
//! the assertion that names it and carries `#[should_panic(expected = ...)]` with that text; the
//! DELIVER step that makes the behaviour true removes the marker. Placement: guest group
//! `cgroup-default`, as every body that boots `run_server`.
//!
//! The simulated driver's scripting of an exit that a stop causes changes with the driver contract
//! (`SimDriver` emits exactly one event for a stop, D13). Every scenario scripts the exit through the
//! one helper [`script_exit_during_stop`], so the activating step changes one line.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, ExitEvent, ExitKind, LaunchSupersession, Resources,
};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};

use super::workload_deletion::support::{BootDoubles, Node};
use crate::integration::issue_fault_store::IssueFaultStore;
use tempfile::TempDir;

mod crash_during_stop;
mod lost_execution;
mod observer_join;
mod observer_write_failure;
mod write_order;

/// How long after the script the driver's exit fires: long enough for the stop to reach the driver
/// first (the convergence loop ticks every 100 ms of the injected clock).
pub const EXIT_AFTER: Duration = Duration::from_secs(2);

/// The ticks that carry the injected clock past [`EXIT_AFTER`] with room for the observer to write.
pub const TICKS_PAST_EXIT: usize = 60;

/// Script an exit of `alloc` that lands `EXIT_AFTER` from now, while a stop of the allocation is in
/// flight.
pub fn script_exit_during_stop(node: &Node, alloc: &AllocationId, kind: ExitKind) {
    node.driver.inject_exit_after(alloc, EXIT_AFTER, kind);
}

/// The allocation that is `Running` now.
pub async fn running_alloc(node: &Node, id: &str) -> AllocationId {
    node.alloc_rows(id)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Running)
        .expect("a running allocation")
        .alloc_id
}

/// The stored row of one allocation.
pub async fn row_of(node: &Node, id: &str, alloc: &AllocationId) -> AllocStatusRow {
    node.alloc_rows(id)
        .await
        .into_iter()
        .find(|row| &row.alloc_id == alloc)
        .expect("the allocation's row")
}

/// A `Driver` decorator over the node's driver that appends `hook:<alloc>` for every
/// `on_alloc_terminal` and `release:<alloc>` for every `release_supervision` to a shared ledger.
pub struct LedgerDriver {
    inner: Arc<dyn Driver>,
    ledger: Arc<Mutex<Vec<String>>>,
    park: Option<Arc<StopPark>>,
}

/// A gate the node's `Driver::stop` waits on before it reaches the inner driver: the stop has been
/// asked for (the arm committed its intent first) and has not yet run. While held, a scripted exit
/// lands over an execution whose host stop mark is `NotAttempted`.
pub struct StopPark {
    held: AtomicBool,
    reached: AtomicUsize,
}

impl StopPark {
    /// A gate that holds every stop until [`Self::release`].
    #[must_use]
    pub fn holding() -> Arc<Self> {
        Arc::new(Self { held: AtomicBool::new(true), reached: AtomicUsize::new(0) })
    }

    /// Let the parked and every later stop through.
    pub fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    /// How many stops reached the gate.
    #[must_use]
    pub fn reached(&self) -> usize {
        self.reached.load(Ordering::SeqCst)
    }

    async fn pass(&self) {
        self.reached.fetch_add(1, Ordering::SeqCst);
        while self.held.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

impl LedgerDriver {
    /// Wrap `inner`, recording into `ledger`.
    #[must_use]
    pub fn over(inner: Arc<dyn Driver>, ledger: Arc<Mutex<Vec<String>>>) -> Self {
        Self { inner, ledger, park: None }
    }

    /// As [`Self::over`], holding every `Driver::stop` at `park` before it reaches `inner`.
    #[must_use]
    pub fn over_parking_stops(
        inner: Arc<dyn Driver>,
        ledger: Arc<Mutex<Vec<String>>>,
        park: Arc<StopPark>,
    ) -> Self {
        Self { inner, ledger, park: Some(park) }
    }

    fn note(&self, entry: String) {
        self.ledger.lock().expect("ledger").push(entry);
    }
}

#[async_trait]
impl Driver for LedgerDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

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
        if let Some(park) = &self.park {
            park.pass().await;
        }
        self.inner.stop(handle).await
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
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
        self.note(format!("hook:{alloc_id}"));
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
        self.note(format!("release:{alloc}"));
        self.inner.release_supervision(alloc);
    }
}

/// A node over the scoped-fault observation store.
pub async fn boot_with_faults(dir: &TempDir) -> (Node, Arc<IssueFaultStore>) {
    let slot = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&slot);
    let doubles = BootDoubles {
        observation: Some(Box::new(move |inner| {
            let faults = IssueFaultStore::over(inner);
            *captured.lock().expect("fault slot") = Some(Arc::clone(&faults));
            faults
        })),
        ca_factory: None,
        driver_wrap: None,
    };
    let node = Node::boot_with(dir, doubles).await;
    let faults = slot.lock().expect("fault slot").take().expect("the boot built the decorator");
    (node, faults)
}

/// A node whose every `Driver::stop` waits at the returned gate before reaching the driver.
pub async fn boot_with_parked_stops(dir: &TempDir) -> (Node, Arc<StopPark>) {
    let park = StopPark::holding();
    let for_driver = Arc::clone(&park);
    let doubles = BootDoubles {
        observation: None,
        ca_factory: None,
        driver_wrap: Some(Box::new(move |inner| {
            Arc::new(LedgerDriver::over_parking_stops(
                inner,
                Arc::new(Mutex::new(Vec::new())),
                for_driver,
            ))
        })),
    };
    (Node::boot_with(dir, doubles).await, park)
}
