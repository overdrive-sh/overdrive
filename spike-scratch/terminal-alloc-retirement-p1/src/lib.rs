//! Probe support: a timestamped timeline fed by tracing events and test marks, and an
//! intent-store decorator that can hold one commit at the driven port (the shape of
//! `route_reference::GatedIntentStore`, which is private to the conformance crate).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::Layer;

#[derive(Clone)]
pub struct Timeline {
    t0: Instant,
    lines: Arc<Mutex<Vec<(u128, String)>>>,
}

#[derive(Default)]
struct Fields(BTreeMap<String, String>);
impl Visit for Fields {
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.0.insert(f.name().to_owned(), format!("{v:?}").trim_matches('"').to_owned());
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name().to_owned(), v.to_owned());
    }
}

impl<S: Subscriber> Layer<S> for Timeline {
    fn on_event(&self, event: &Event<'_>, _c: Context<'_, S>) {
        let name = event.metadata().name();
        // Keep only the events that bear on leases, reclamation, probes, observers, deletion.
        let keep = ["guest_network.lease", "reclam", "workload.delete", "probe", "exit_observer",
            "alloc.", "vm."].iter().any(|p| name.contains(p));
        if !keep {
            return;
        }
        let mut f = Fields::default();
        event.record(&mut f);
        let fields = f.0.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        self.push(format!("EVENT {name} {fields}"));
    }
}

impl Timeline {
    pub fn install() -> Self {
        let t = Self { t0: Instant::now(), lines: Arc::default() };
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(t.clone()))
            .expect("install the timeline once per process");
        t
    }
    pub fn push(&self, line: String) {
        let ms = self.t0.elapsed().as_millis();
        self.lines.lock().unwrap().push((ms, line));
    }
    pub fn mark(&self, line: impl Into<String>) {
        self.push(format!("MARK  {}", line.into()));
    }
    pub fn contains(&self, needle: &str) -> bool {
        self.lines.lock().unwrap().iter().any(|(_, l)| l.starts_with("EVENT ") && l.contains(needle))
    }
    pub fn first_ms(&self, needle: &str) -> Option<u128> {
        self.lines.lock().unwrap().iter().find(|(_, l)| l.starts_with("EVENT ") && l.contains(needle)).map(|(t, _)| *t)
    }
    pub fn dump(&self) {
        println!("---- TIMELINE (ms since process start of probe) ----");
        for (ms, l) in self.lines.lock().unwrap().iter() {
            println!("{ms:>8} ms  {l}");
        }
        println!("---- END TIMELINE ----");
    }
}

const WAITING: u8 = 0;
const RUN: u8 = 1;

pub struct GatedIntentStore {
    inner: Arc<dyn IntentStore>,
    arm: AtomicUsize,
    fragment: Mutex<Vec<u8>>,
    parked: Mutex<VecDeque<Arc<AtomicU8>>>,
    failing: AtomicBool,
    failed: AtomicUsize,
}

impl GatedIntentStore {
    pub fn over(inner: Arc<dyn IntentStore>) -> Self {
        Self {
            inner,
            arm: AtomicUsize::new(0),
            fragment: Mutex::new(Vec::new()),
            parked: Mutex::new(VecDeque::new()),
            failing: AtomicBool::new(false),
            failed: AtomicUsize::new(0),
        }
    }
    pub fn hold_next_commits_putting(&self, key_fragment: &str, count: usize) {
        *self.fragment.lock().unwrap() = key_fragment.as_bytes().to_vec();
        self.arm.store(count, Ordering::SeqCst);
    }
    /// Refuse (Err(Busy)) every txn that puts a key containing `key_fragment`, until `stop_failing`.
    /// Unlike a parked commit this does not stall the evaluation that dispatched it.
    pub fn fail_commits_putting(&self, key_fragment: &str) {
        *self.fragment.lock().unwrap() = key_fragment.as_bytes().to_vec();
        self.failing.store(true, Ordering::SeqCst);
    }
    pub fn stop_failing(&self) {
        self.failing.store(false, Ordering::SeqCst);
    }
    pub fn failed_count(&self) -> usize {
        self.failed.load(Ordering::SeqCst)
    }
    fn puts_fragment(&self, ops: &[TxnOp]) -> bool {
        let fragment = self.fragment.lock().unwrap().clone();
        !fragment.is_empty()
            && ops.iter().any(|op| matches!(op, TxnOp::Put { key, .. }
                if key.windows(fragment.len()).any(|w| w == fragment.as_slice())))
    }
    pub fn has_held_commit(&self) -> bool {
        !self.parked.lock().unwrap().is_empty()
    }
    pub fn release_held_commit(&self) {
        if let Some(g) = self.parked.lock().unwrap().pop_front() {
            g.store(RUN, Ordering::SeqCst);
        }
    }
    fn holds(&self, ops: &[TxnOp]) -> bool {
        let fragment = self.fragment.lock().unwrap().clone();
        if fragment.is_empty() {
            return false;
        }
        let puts_it = ops.iter().any(|op| {
            matches!(op, TxnOp::Put { key, .. }
                if key.windows(fragment.len()).any(|w| w == fragment.as_slice()))
        });
        puts_it
            && self.arm.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |l| l.checked_sub(1)).is_ok()
    }
}

#[async_trait]
impl IntentStore for GatedIntentStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }
    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.put(key, value).await
    }
    async fn put_if_absent(&self, key: &[u8], value: &[u8]) -> Result<PutOutcome, IntentStoreError> {
        self.inner.put_if_absent(key, value).await
    }
    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.delete(key).await
    }
    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        if self.failing.load(Ordering::SeqCst) && self.puts_fragment(&ops) {
            self.failed.fetch_add(1, Ordering::SeqCst);
            return Err(IntentStoreError::Busy);
        }
        if self.holds(&ops) {
            let gate = Arc::new(AtomicU8::new(WAITING));
            self.parked.lock().unwrap().push_back(Arc::clone(&gate));
            while gate.load(Ordering::SeqCst) == WAITING {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        self.inner.txn(ops).await
    }
    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
    {
        self.inner.watch(prefix).await
    }
    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        self.inner.scan_prefix(prefix).await
    }
    async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }
    async fn bootstrap_from(&self, snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}
