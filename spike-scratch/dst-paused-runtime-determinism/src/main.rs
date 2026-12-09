//! Spike V-2: does the production runtime code DST scenarios reach produce a
//! bit-identical ordered trace on a paused current_thread tokio runtime, with
//! and without `tokio_unstable` + `rng_seed`?
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use overdrive_control_plane::journal::{
    JournalStore, LoadedEntry, ProbeError, Result as JResult, WorkflowId,
};
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::workflow_runtime::{WorkflowEngine, WorkflowRegistry};
use overdrive_control_plane::{
    InterestRouterBroker, build_interest_table, service_lifecycle, spawn_interest_router,
    workload_lifecycle,
};
use overdrive_core::id::{AllocationId, ContentHash, CorrelationKey, NodeId, WorkloadId};
use overdrive_core::testing::workflow::{ProvisionRecord, ProvisionRecordWithSleep};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationRow, ObservationStore,
    SubscriptionEvent, TransitionSource,
};
use overdrive_core::traits::transport::Transport;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::SimTransport;
use overdrive_sim::adapters::view_store::SimViewStore;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

fn digest(lines: &[String]) -> String {
    let mut h = Sha256::new();
    for l in lines {
        h.update(l.as_bytes());
        h.update(b"\n");
    }
    hex::encode(&h.finalize()[..8])
}

#[allow(unused_variables, unused_mut)]
fn mk_runtime(seed: u64) -> tokio::runtime::Runtime {
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_all().start_paused(true);
    #[cfg(tokio_unstable)]
    {
        b.rng_seed(tokio::runtime::RngSeed::from_bytes(&seed.to_le_bytes()));
    }
    b.build().expect("runtime")
}

// Recording journal decorator: global append order across instances.
struct RecJournal {
    inner: SimJournalStore,
    log: Arc<Mutex<Vec<String>>>,
}
#[async_trait]
impl JournalStore for RecJournal {
    async fn append(&self, id: &WorkflowId, e: &LoadedEntry) -> JResult<()> {
        // SimClock::new() seeds unix_now from the real SystemTime (clock.rs:69); the
        // SleepArmed deadline therefore carries a wall-clock leak. Scrub it so the
        // remaining trace isolates tokio-scheduler determinism (finding recorded separately).
        let mut line = format!("append {id} {e:?}");
        if let Some(i) = line.find("deadline_unix:") {
            line.truncate(i);
            line.push_str("deadline_unix: <scrubbed>");
        }
        self.log.lock().push(line);
        self.inner.append(id, e).await
    }
    async fn load_journal(&self, id: &WorkflowId) -> JResult<Vec<LoadedEntry>> {
        self.inner.load_journal(id).await
    }
    async fn probe(&self) -> Result<(), ProbeError> {
        self.inner.probe().await
    }
}

fn lcg(s: &mut u64) -> u64 {
    *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *s >> 33
}

/// Scenario A: WorkflowEngine (tokio::spawn + JoinSet), N concurrent instances
/// of two workflow kinds; SimClock ticked by a task that sleeps on paused tokio time.
async fn scenario_workflow(seed: u64) -> Vec<String> {
    let mut rng = seed.wrapping_add(1);
    let n = 4 + (lcg(&mut rng) % 6) as usize;
    let t0 = tokio::time::Instant::now();
    let pre: std::net::SocketAddr = "127.0.0.1:9101".parse().unwrap();
    let post: std::net::SocketAddr = "127.0.0.1:9102".parse().unwrap();
    let tgt: std::net::SocketAddr = "127.0.0.1:9100".parse().unwrap();
    let st = SimTransport::new();
    let _i1 = st.bind_inbox(pre).await.unwrap();
    let _i2 = st.bind_inbox(post).await.unwrap();
    let _i3 = st.bind_inbox(tgt).await.unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let journal: Arc<dyn JournalStore> =
        Arc::new(RecJournal { inner: SimJournalStore::new(), log: Arc::clone(&log) });
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").unwrap(), 0));
    let clock = Arc::new(SimClock::new());
    let mut reg = WorkflowRegistry::new();
    reg.register(ProvisionRecord::spec().name, move || ProvisionRecord::new(tgt));
    reg.register(ProvisionRecordWithSleep::spec().name, move || {
        ProvisionRecordWithSleep::new(pre, post, Duration::from_secs(5))
    });
    let engine = WorkflowEngine::new(
        journal,
        clock.clone() as Arc<dyn Clock>,
        Arc::new(st) as Arc<dyn Transport>,
        Arc::new(SimEntropy::new(seed)) as Arc<dyn Entropy>,
        reg,
        Arc::clone(&obs),
    );
    let mut sub = obs.subscribe_all_events().await.unwrap();
    for i in 0..n {
        let sleepy = lcg(&mut rng) % 2 == 0;
        let spec = if sleepy { ProvisionRecordWithSleep::spec() } else { ProvisionRecord::spec() };
        let id = format!("wf-probe-{i:02}");
        let corr = CorrelationKey::derive(&id, &ContentHash::of(id.as_bytes()), "start-workflow");
        let wid = WorkflowId::new(&id).unwrap();
        engine.start(&spec, &corr, &wid).await.unwrap();
    }
    let c2 = Arc::clone(&clock);
    let ticker = tokio::spawn(async move {
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(1)).await;
            c2.tick(Duration::from_secs(5));
        }
    });
    engine.join_all().await;
    let _ = ticker.await;
    let mut out: Vec<String> = log.lock().clone();
    loop {
        match tokio::time::timeout(Duration::from_millis(100), sub.next()).await {
            Ok(Some(SubscriptionEvent::Row(ObservationRow::WorkflowTerminal {
                correlation,
                status,
            }))) => out.push(format!("terminal {correlation} {status:?}")),
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    out.push(format!("paused-elapsed-ms {}", t0.elapsed().as_millis()));
    out
}

fn row(alloc: &str, wl: &str, n: u64) -> AllocStatusRow {
    let node = NodeId::new("local").unwrap();
    AllocStatusRow {
        alloc_id: AllocationId::new(alloc).unwrap(),
        workload_id: WorkloadId::new(wl).unwrap(),
        node_id: node.clone(),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter: n, writer: node },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(overdrive_core::UnixInstant::from_unix_duration(Duration::from_secs(
            1_700_000_000,
        ))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
    }
}

/// Scenario B: ReconcilerRuntime (real registry + production EvaluationBroker) fed by the
/// production `spawn_interest_router` (tokio::spawn + select!) off a SimObservationStore.
async fn scenario_reconciler(seed: u64) -> Vec<String> {
    let mut rng = seed.wrapping_add(7);
    let m = 6 + (lcg(&mut rng) % 8) as usize;
    let dir = tempfile::tempdir().unwrap();
    let mut rt = ReconcilerRuntime::new(dir.path(), Arc::new(SimViewStore::new())).unwrap();
    rt.register(workload_lifecycle()).await.unwrap();
    rt.register(service_lifecycle()).await.unwrap();
    let table = build_interest_table(rt.reconcilers_iter());
    let rt = Arc::new(rt);
    let clock = Arc::new(SimClock::new());
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").unwrap(), 0));
    let sub = obs.subscribe_all_events().await.unwrap();
    let stop = CancellationToken::new();
    let h = spawn_interest_router(
        Arc::clone(&obs),
        sub,
        table,
        InterestRouterBroker::from_runtime(Arc::clone(&rt), clock.clone() as Arc<dyn Clock>),
        stop.clone(),
    );
    let mut order: Vec<usize> = (0..m).collect();
    for i in (1..m).rev() {
        order.swap(i, (lcg(&mut rng) as usize) % (i + 1));
    }
    for (k, i) in order.iter().enumerate() {
        let r = row(&format!("alloc-w{i:02}-0"), &format!("w{i:02}"), k as u64 + 1);
        obs.write_alloc_lifecycle(r, TransitionSource::Reconciler).await.unwrap();
        if k % 3 == 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    stop.cancel();
    h.await.unwrap();
    let mut out = vec![format!("pending {:?}", rt.broker().pending_keys())];
    let now = clock.now();
    let drained = rt.broker().drain_pending(
        64,
        &Default::default(),
        now,
        overdrive_core::UnixInstant::from_clock(&*clock),
    );
    for (e, _) in drained {
        out.push(format!("drain {} {}", e.reconciler, e.target));
    }
    out
}

/// Scenario C (controls): primitives the runtime code leans on.
/// C1 unbiased select! over two always-ready branches; C2 spawn FIFO; C3 JoinSet completion order.
async fn scenario_controls(_seed: u64) -> Vec<Vec<String>> {
    let mut c1 = Vec::new();
    for _ in 0..256 {
        let pick = tokio::select! {
            () = std::future::ready(()) => 'a',
            () = std::future::ready(()) => 'b',
        };
        c1.push(pick.to_string());
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut hs = Vec::new();
    for i in 0..32 {
        let l = Arc::clone(&log);
        hs.push(tokio::spawn(async move {
            tokio::task::yield_now().await;
            l.lock().push(format!("t{i}"));
            tokio::task::yield_now().await;
            l.lock().push(format!("u{i}"));
        }));
    }
    for h in hs {
        h.await.unwrap();
    }
    let c2 = log.lock().clone();
    let mut js = tokio::task::JoinSet::new();
    for i in 0..32u64 {
        js.spawn(async move {
            tokio::time::sleep(Duration::from_millis(i % 4)).await;
            i
        });
    }
    let mut c3 = Vec::new();
    while let Some(r) = js.join_next().await {
        c3.push(r.unwrap().to_string());
    }
    vec![c1, c2, c3]
}

fn run_all(seed: u64) -> Vec<(String, String)> {
    let a = mk_runtime(seed).block_on(scenario_workflow(seed));
    let b = mk_runtime(seed).block_on(scenario_reconciler(seed));
    let c = mk_runtime(seed).block_on(scenario_controls(seed));
    vec![
        ("A-workflow-engine".into(), digest(&a)),
        ("B-reconciler-runtime+router".into(), digest(&b)),
        ("C1-select-unbiased".into(), digest(&c[0])),
        ("C2-spawn-fifo".into(), digest(&c[1])),
        ("C3-joinset-order".into(), digest(&c[2])),
    ]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(100);
    let mode = args.get(2).map(String::as_str).unwrap_or("twin");
    let unstable = cfg!(tokio_unstable);
    if mode == "trace" {
        let seed = n;
        for run in 0..2 {
            let a = mk_runtime(seed).block_on(scenario_workflow(seed));
            for l in a { println!("run{run} {l}"); }
        }
        return;
    }
    if mode == "dump" {
        for seed in 0..n {
            for (name, d) in run_all(seed) {
                println!("{name} seed={seed} {d}");
            }
        }
        return;
    }
    let mut diffs: std::collections::BTreeMap<String, u64> = Default::default();
    let mut distinct: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        Default::default();
    for seed in 0..n {
        let x = run_all(seed);
        let y = run_all(seed);
        for ((name, d1), (_, d2)) in x.iter().zip(y.iter()) {
            distinct.entry(name.clone()).or_default().insert(d1.clone());
            if d1 != d2 {
                *diffs.entry(name.clone()).or_default() += 1;
            }
        }
    }
    println!("tokio_unstable+rng_seed={unstable} seeds={n}");
    for (name, ds) in &distinct {
        println!(
            "{name}: twin-mismatches={}/{n} distinct-digests-across-seeds={}",
            diffs.get(name).copied().unwrap_or(0),
            ds.len()
        );
    }
}
