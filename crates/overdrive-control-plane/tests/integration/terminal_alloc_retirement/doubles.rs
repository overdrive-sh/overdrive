//! Driven-port doubles and the small rigs the retirement scenarios boot over.
//!
//! Faults enter only at ports the production composition already has: the observation store (a
//! decorator, `IssueFaultStore`), the workload-identity CA (`CaFactory`) and the node's OS
//! (`SimVmHostState`, reached through `Node::host`). Nothing here reaches into a reconciler, a View
//! or the action shim.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use overdrive_core::id::NodeId;
use overdrive_core::traits::ca::{
    Ca, CaError, CaFactory, IntermediateHandle, RootCaHandle, SvidMaterial, SvidRequest,
    TrustBundle,
};
use overdrive_core::traits::entropy::Entropy;
use overdrive_sim::adapters::ca::SimCa;
use tempfile::TempDir;

use super::super::workload_deletion::support::{BootDoubles, Node};
use crate::integration::issue_fault_store::IssueFaultStore;

/// A CA whose leaf signing fails while the switch is set; everything else is a real `SimCa`. It
/// counts the issuances it refused: the ground truth, at the driven port, of how many failed
/// issuances the node must have recorded.
struct ToggleCa {
    delegate: SimCa,
    switch: SigningSwitch,
}

impl Ca for ToggleCa {
    fn root(&self) -> Result<RootCaHandle, CaError> {
        self.delegate.root()
    }

    fn issue_intermediate(&self, node: &NodeId) -> Result<IntermediateHandle, CaError> {
        self.delegate.issue_intermediate(node)
    }

    fn issue_svid(&self, req: &SvidRequest) -> Result<SvidMaterial, CaError> {
        if self.switch.failing.load(Ordering::SeqCst) {
            self.switch.refused.fetch_add(1, Ordering::SeqCst);
            return Err(CaError::signing_failed("injected signing failure"));
        }
        self.delegate.issue_svid(req)
    }

    fn trust_bundle(&self) -> Result<TrustBundle, CaError> {
        self.delegate.trust_bundle()
    }
}

struct ToggleCaFactory {
    switch: SigningSwitch,
}

impl CaFactory for ToggleCaFactory {
    fn build(&self, entropy: Arc<dyn Entropy>) -> Arc<dyn Ca> {
        Arc::new(ToggleCa { delegate: SimCa::new(entropy), switch: self.switch.clone() })
    }
}

/// The CA port's fault: while on, every workload identity issuance fails at signing (a launch
/// fails closed, so a workload under the fault crash-loops and records each failed issuance).
#[derive(Clone, Default)]
pub struct SigningSwitch {
    failing: Arc<AtomicBool>,
    refused: Arc<AtomicU64>,
}

impl SigningSwitch {
    /// Issuance fails from now on.
    pub fn fail(&self) {
        self.failing.store(true, Ordering::SeqCst);
    }

    /// Issuance succeeds again.
    pub fn recover(&self) {
        self.failing.store(false, Ordering::SeqCst);
    }

    /// Issuances the CA refused so far: what the node must have recorded, wherever it holds it.
    pub fn refused_issuances(&self) -> u64 {
        self.refused.load(Ordering::SeqCst)
    }
}

/// A node over the scoped-fault observation store.
pub async fn boot_with_faults(dir: &TempDir) -> (Node, Arc<IssueFaultStore>) {
    let slot = Arc::new(std::sync::Mutex::new(None));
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

/// A node whose CA port can be made to fail workload identity issuance.
pub async fn boot_with_signing_switch(dir: &TempDir) -> (Node, SigningSwitch) {
    let switch = SigningSwitch::default();
    let doubles = BootDoubles {
        observation: None,
        ca_factory: Some(Arc::new(ToggleCaFactory { switch: switch.clone() })),
        driver_wrap: None,
    };
    (Node::boot_with(dir, doubles).await, switch)
}
