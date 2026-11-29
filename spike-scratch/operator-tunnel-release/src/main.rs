//! V4: can a released guest address be re-leased to a different allocation, and after how many
//! assignments? Drives the REAL pool text (extracted by run.sh) in production order.
#![allow(dead_code, unused_imports)]
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::Arc;

use ipnet::Ipv4Net;
use overdrive_core::guest_network::SharedGuestNetworkComponent;
use overdrive_core::guest_transport::{GuestCid, GuestFlowPorts, GuestTransportAssignment};
use overdrive_core::id::AllocationId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::GuestAttachmentLease;
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::vm::config::VsockPort;

// ---- stubs for the crate-local error names the extracted region mentions (error types only) ----
#[derive(Debug, thiserror::Error)]
pub enum GuestNetworkError {
    #[error("pool exhausted {held}/{capacity}")]
    PoolExhausted { held: u32, capacity: u32 },
    #[error("cap {held} {retiring} {cap}")]
    AdmissionCapReached { held: u32, retiring: u32, cap: u32 },
    #[error("retiring {alloc}")]
    LeaseRetiring { alloc: AllocationId },
}
pub type Result<T, E = GuestNetworkError> = std::result::Result<T, E>;
#[derive(Debug)]
pub struct CorruptLeftoverRow;
impl CorruptLeftoverRow {
    pub fn address_outside_prefix(_: AllocationId, _: Ipv4Addr) -> Self {
        Self
    }
    pub fn offset_already_held(_: AllocationId, _: Ipv4Addr, _: AllocationId) -> Self {
        Self
    }
}

include!("pool_extract.rs");

struct CounterEntropy(std::sync::atomic::AtomicU64);
impl Entropy for CounterEntropy {
    fn u64(&self) -> u64 {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
    fn fill(&self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let v = self.u64().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}

const PREFIX: Ipv4Net = overdrive_core::guest_transport::GUEST_NODE_PREFIX;
const GATEWAY: Ipv4Addr = overdrive_core::guest_transport::GUEST_NODE_GATEWAY;

fn alloc(n: u64) -> AllocationId {
    AllocationId::new(&format!("a{n}")).expect("alloc id")
}
fn ports() -> GuestFlowPorts {
    GuestFlowPorts::new(VsockPort::new(5000), VsockPort::new(5001)).expect("ports")
}
fn pool() -> GuestAddressPool {
    GuestAddressPool::new(PREFIX, GATEWAY, Arc::new(CounterEntropy(Default::default())))
}
fn lp() -> Vec<ListenPort> {
    vec![ListenPort::new(22).expect("port")]
}
fn addr(p: &GuestNetworkPlan) -> Ipv4Addr {
    p.assignment().workload_addr()
}

/// Production stop order (action_shim/mod.rs:3187-3191 -> teardown_guest_network:1427-1435):
/// retire, then (scope observed absent) release; the Terminated row is written AFTER.
fn stop(pool: &GuestAddressPool, a: &AllocationId) {
    assert!(pool.retire(a));
    pool.release(a);
}

fn main() {
    let cap = u64::from(overdrive_core::guest_network::MAX_GUEST_NETWORK_ATTACHMENTS);
    println!("prefix {PREFIX} gateway {GATEWAY} cap {cap}");

    // E1: single victim X, then pure churn (one Pending->stop at a time, nothing else held).
    let p = pool();
    let victim = alloc(0);
    let x = addr(&p.assign(victim.clone(), &lp(), ports()).unwrap());
    stop(&p, &victim);
    let mut n = 0u64;
    let reuse_at = loop {
        n += 1;
        let a = alloc(n);
        let got = addr(&p.assign(a.clone(), &lp(), ports()).unwrap());
        if n == 1 {
            println!("E1 victim addr {x}; first assign after release gets {got}");
        }
        if got == x {
            let resolved =
                p.snapshot().iter().find(|(_, pl)| addr(pl) == x).map(|(k, _)| k.to_string());
            println!(
                "E1 re-leased to {a} (victim was {victim}); by-address lookup of {x} resolves to {resolved:?}"
            );
            break n;
        }
        stop(&p, &a);
    };
    println!("E1 RESULT: {x} re-leased on assign #{reuse_at} after release (no other leases held)");

    // E2: adversarial minimum. cap-2 long-lived leases parked right after X's offset (cursor skips
    // them); churn one lease at a time. Cap counts Admitted+Retiring held.
    let p = pool();
    let victim = alloc(0);
    let x = addr(&p.assign(victim.clone(), &lp(), ports()).unwrap());
    let mut parked = 0u64;
    for i in 0..(cap - 2) {
        p.assign(alloc(1_000_000 + i), &lp(), ports()).unwrap();
        parked += 1;
    }
    stop(&p, &victim);
    let mut n = 0u64;
    let reuse_at = loop {
        n += 1;
        let a = alloc(n);
        let got = addr(&p.assign(a.clone(), &lp(), ports()).unwrap());
        if got == x {
            break n;
        }
        stop(&p, &a);
    };
    println!("E2 RESULT: parked={parked} long-lived leases; {x} re-leased on assign #{reuse_at} after release");
    println!(
        "E2 analytic floor: usable offsets 65533 - victim 1 - (cap-1) held = {}",
        65533 - 1 - (cap - 1)
    );

    // E3: same AllocationId re-assigned after release gets a new offset (next-fit moves on).
    let p = pool();
    let a = alloc(0);
    let x = addr(&p.assign(a.clone(), &lp(), ports()).unwrap());
    stop(&p, &a);
    let x2 = addr(&p.assign(a.clone(), &lp(), ports()).unwrap());
    println!("E3 same id re-assigned after release: {x} -> {x2}");

    // E4: pool op rate (is the pool the bottleneck of reuse? no: launches are).
    let p = pool();
    let t = std::time::Instant::now();
    for i in 0..65_533u64 {
        let a = alloc(i);
        p.assign(a.clone(), &lp(), ports()).unwrap();
        stop(&p, &a);
    }
    println!("E4 65533 assign+retire+release cycles in {:?}", t.elapsed());
}
