//! V-8 probe: ordered semantic trace recorder + settle switch around the V-6 gateway rig.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use overdrive_core::id::BackendId;
use overdrive_core::public_ingress::{ServiceKey, SocketCookie};
use overdrive_core::SpiffeId;
use overdrive_core::traits::clock::Clock;
use overdrive_gateway::ports::{
    GatewayConnectCleanup, GatewayConnectCleanupSweep, GatewayConnectDataplane,
    GatewayConnectDataplaneError, GatewayConnectIntent, GatewaySelectionReceipt, PreparedUpstream,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::gateway::SimGatewayConnectDataplane;
use parking_lot::Mutex;

pub mod gwrig;

/// Minimal stand-ins for the V-6 quint trace model the copied rig still names.
#[derive(Clone, Debug)]
pub struct Step { pub label: String, pub actions: Vec<String>, pub expect: String }
#[derive(Clone, Debug)]
pub struct Trace { pub seed: u64, pub scenario: String, pub steps: Vec<Step>, pub na: usize, pub fb: usize }

/// When true, the rig awaits `tokio::time::sleep(1ns)` after every SimClock tick and every Route apply/withdraw.
pub static SETTLE: AtomicBool = AtomicBool::new(false);
/// When true, a settle also follows every other stimulus (hold/release), variant b2.
pub static SETTLE_ALL: AtomicBool = AtomicBool::new(false);
/// Control: when true, the rig ticks the SimClock *without* yielding between tick and the next stimulus in a way that
/// forces timer+event ready together (see `gwrig::control`).
pub static TRACE: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub static TRACEV: Mutex<Vec<String>> = Mutex::new(Vec::new());
pub static VBASE: Mutex<Option<tokio::time::Instant>> = Mutex::new(None);
pub fn tr(line: impl Into<String>) {
    let line = line.into();
    let vms = VBASE.lock().map_or(0, |b| tokio::time::Instant::now().saturating_duration_since(b).as_micros());
    TRACEV.lock().push(format!("+{vms}us {line}"));
    TRACE.lock().push(line);
}
/// (semantic lines, lines with tokio virtual-time stamps)
pub fn trace_take() -> (Vec<String>, Vec<String>) {
    *VBASE.lock() = None;
    SLEEP_ID.store(0, Ordering::Relaxed);
    (std::mem::take(&mut *TRACE.lock()), std::mem::take(&mut *TRACEV.lock()))
}

pub async fn settle() {
    if SETTLE.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_nanos(1)).await; }
}
pub async fn settle_all() {
    if SETTLE_ALL.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_nanos(1)).await; }
}

/// Clock decorator: logs sleep begin / end / drop on the injected clock, in global order.
pub struct TraceClock { inner: Arc<SimClock>, base: Instant }
impl TraceClock {
    pub fn new(inner: Arc<SimClock>) -> Self { let base = inner.now(); Self { inner, base } }
    fn el(&self) -> u128 { self.inner.now().saturating_duration_since(self.base).as_nanos() }
}
struct SleepGuard { done: bool, at: Arc<TraceClock>, id: u64 }
impl Drop for SleepGuard {
    fn drop(&mut self) { if !self.done { tr(format!("sleep.drop#{} at {}", self.id, self.at.el())); } }
}
static SLEEP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[async_trait]
impl Clock for TraceClock {
    fn now(&self) -> Instant { self.inner.now() }
    fn unix_now(&self) -> Duration { self.inner.unix_now() }
    async fn sleep(&self, duration: Duration) {
        // `self` is behind an Arc in every caller; rebuild one cheaply for the guard.
        let me = Arc::new(Self { inner: self.inner.clone(), base: self.base });
        let id = SLEEP_ID.fetch_add(1, Ordering::Relaxed);
        tr(format!("sleep.begin#{id} {}ns at {}", duration.as_nanos(), self.el()));
        let mut g = SleepGuard { done: false, at: me, id };
        self.inner.sleep(duration).await;
        g.done = true;
        tr(format!("sleep.end#{id} at {}", self.el()));
    }
}

/// Connect-dataplane decorator: logs the effects the gateway drives, in global order.
pub struct TracedConnect(pub Arc<SimGatewayConnectDataplane>);
impl GatewayConnectCleanup for TracedConnect {
    fn cleanup(&self, intent: &GatewayConnectIntent) -> Result<(), GatewayConnectDataplaneError> {
        let r = self.0.cleanup(intent);
        tr(format!("connect.cleanup ok={}", r.is_ok()));
        r
    }
    fn cleanup_all_gateway_intents(&self) -> Result<GatewayConnectCleanupSweep, GatewayConnectDataplaneError> {
        let r = self.0.cleanup_all_gateway_intents();
        tr(format!("connect.cleanup_all {:?}", r.as_ref().map(|s| (s.removed_intents, s.removed_receipts))));
        r
    }
    fn live_intent_count(&self) -> Result<u32, GatewayConnectDataplaneError> { self.0.live_intent_count() }
    fn live_receipts(&self) -> Result<std::collections::BTreeMap<SocketCookie, GatewaySelectionReceipt>, GatewayConnectDataplaneError> {
        self.0.live_receipts()
    }
}
#[async_trait]
impl GatewayConnectDataplane for TracedConnect {
    async fn probe(&self, deadline: Instant, clock: &dyn Clock) -> Result<(), GatewayConnectDataplaneError> {
        tr("connect.probe.begin");
        let r = self.0.probe(deadline, clock).await;
        tr(format!("connect.probe.end ok={}", r.is_ok()));
        r
    }
    fn open_upstream(&self, key: ServiceKey) -> Result<PreparedUpstream, GatewayConnectDataplaneError> {
        let r = self.0.open_upstream(key);
        tr(format!("connect.open_upstream ok={}", r.is_ok()));
        r
    }
    fn take_receipt(&self, intent: &GatewayConnectIntent) -> Result<GatewaySelectionReceipt, GatewayConnectDataplaneError> {
        let r = self.0.take_receipt(intent);
        tr(format!("connect.take_receipt {}", match &r { Ok(GatewaySelectionReceipt::Selected { .. }) => "selected", Ok(_) => "nobackend", Err(_) => "err" }));
        r
    }
    fn selected_backend_identity(&self, backend_id: BackendId) -> Result<SpiffeId, GatewayConnectDataplaneError> {
        let r = self.0.selected_backend_identity(backend_id);
        tr(format!("connect.backend_identity ok={}", r.is_ok()));
        r
    }
}
