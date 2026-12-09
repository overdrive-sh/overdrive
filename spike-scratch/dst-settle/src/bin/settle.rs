//! usage: settle <mode> <N> <settle 0|1|2> [seed]
//!   modes: twin | dump | trace | control
//! settle 0 = none (a), 1 = after every SimClock tick and every Route apply/withdraw (b), 2 = (b) + every hold/release (b2)
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use settle::*;
use sha2::{Digest, Sha256};

fn digest(lines: &[String]) -> String {
    let mut h = Sha256::new();
    for l in lines { h.update(l.as_bytes()); h.update(b"\n"); }
    hex::encode(&h.finalize()[..8])
}

#[allow(unused_variables, unused_mut)]
fn runtime(seed: u64) -> tokio::runtime::Runtime {
    // stable build: no tokio_unstable, no rng_seed. The `unstable` build (RUSTFLAGS=--cfg tokio_unstable) seeds select!.
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_all().start_paused(true);
    #[cfg(tokio_unstable)]
    b.rng_seed(tokio::runtime::RngSeed::from_bytes(&seed.to_le_bytes()));
    b.build().expect("runtime")
}

struct Out { sem: Vec<String>, vt: Vec<String>, err: Option<String> }

fn run_gateway(seed: u64) -> Out {
    trace_take();
    let rt = runtime(seed);
    let res = rt.block_on(async {
        *VBASE.lock() = Some(tokio::time::Instant::now());
        gwrig::record(seed).await
    });
    drop(rt);
    let (sem, vt) = trace_take();
    Out { sem, vt, err: res.err() }
}

// ---- control: an unbiased select! racing an event against a SimClock timer, same shape as application.rs:512 ----
async fn control_once(settle_between: bool) -> Vec<String> {
    use overdrive_core::traits::clock::Clock;
    use overdrive_sim::adapters::clock::SimClock;
    let clock = Arc::new(SimClock::new());
    let notify = Arc::new(tokio::sync::Notify::new());
    let log = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let mut tasks = Vec::new();
    for i in 0..4 {
        let (c, n, l) = (clock.clone(), notify.clone(), log.clone());
        // each task: arm a 1s SimClock timer and an event; whichever select! picks wins
        tasks.push(tokio::spawn(async move {
            let timer = c.sleep(Duration::from_secs(1));
            tokio::pin!(timer);
            let n2 = n.clone();
            let ev = async move { n2.notified().await };
            tokio::select! {
                () = ev => l.lock().push(format!("task{i}: event")),
                () = &mut timer => l.lock().push(format!("task{i}: timer")),
            }
        }));
    }
    // let every task park on both arms
    tokio::time::sleep(Duration::from_millis(10)).await;
    // stimulus 1: tick the clock (timer arms become ready); stimulus 2: deliver the event
    clock.tick(Duration::from_secs(1));
    if settle_between { tokio::time::sleep(Duration::from_nanos(1)).await; }
    notify.notify_waiters();
    for t in tasks { let _ = t.await; }
    let v = log.lock().clone();
    v
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mode = a[1].as_str();
    let n: u64 = a.get(2).map_or(100, |s| s.parse().unwrap());
    let st: u8 = a.get(3).map_or(0, |s| s.parse().unwrap());
    SETTLE.store(st >= 1, Ordering::Relaxed);
    SETTLE_ALL.store(st >= 2, Ordering::Relaxed);
    // watchdog: a hung run must not hang the driver
    std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(1800)); eprintln!("WATCHDOG"); std::process::exit(3) });
    match mode {
        "trace" => {
            let seed = a.get(4).map_or(1, |s| s.parse().unwrap());
            let o = run_gateway(seed);
            for l in &o.sem { println!("{l}"); }
            println!("err={:?} digest={} vdigest={}", o.err, digest(&o.sem), digest(&o.vt));
        }
        "dump" => {
            for seed in 1..=n {
                let o = run_gateway(seed);
                println!("{seed} {} {} err={}", digest(&o.sem), digest(&o.vt), o.err.is_some());
            }
        }
        "twin" => {
            let (mut sem_mis, mut vt_mis, mut errs, mut lens, mut body_mis, mut eff_mis, mut effbody_mis) = (0, 0, 0, 0usize, 0, 0, 0);
            let mut distinct = std::collections::BTreeSet::new();
            let mut mismatched = Vec::new();
            for seed in 1..=n {
                let x = run_gateway(seed);
                let y = run_gateway(seed);
                if x.err.is_some() || y.err.is_some() { errs += 1; println!("seed {seed}: rig error x={:?} y={:?}", x.err, y.err); }
                lens += x.sem.len();
                let (dx, dy) = (digest(&x.sem), digest(&y.sem));
                if dx != dy {
                    sem_mis += 1; mismatched.push(seed);
                    if sem_mis <= 4 {
                        let i = x.sem.iter().zip(&y.sem).position(|(p, q)| p != q).unwrap_or(x.sem.len().min(y.sem.len()));
                        println!("seed {seed}: first divergence at line {i} (of {}):", x.sem.len());
                        for k in i.saturating_sub(3)..i { println!("      common: {}", x.sem[k]); }
                        println!("  x: {:?}\n  y: {:?}", x.sem.get(i), y.sem.get(i));
                    }
                }
                if digest(&x.vt) != digest(&y.vt) { vt_mis += 1; }
                let body = |v: &Vec<String>| v.iter().take_while(|l| !l.starts_with("legs written")).cloned().collect::<Vec<_>>();
                if digest(&body(&x.sem)) != digest(&body(&y.sem)) { body_mis += 1; }
                // status transitions + effects only: drop the clock-sleep bookkeeping lines
                let eff = |v: &Vec<String>| v.iter().filter(|l| !l.starts_with("sleep.")).cloned().collect::<Vec<_>>();
                if digest(&eff(&x.sem)) != digest(&eff(&y.sem)) { eff_mis += 1; }
                if digest(&body(&eff(&x.sem))) != digest(&body(&eff(&y.sem))) { effbody_mis += 1; }
                distinct.insert(dx);
            }
            println!("RESULT gateway settle={st} N={n}: semantic twin-mismatches={sem_mis}/{n}  scenario-body-only (before teardown) twin-mismatches={body_mis}/{n}  status+effects-only (no sleep.* lines) twin-mismatches={eff_mis}/{n} (body only {effbody_mis}/{n})  with-virtual-time twin-mismatches={vt_mis}/{n}  rig-errors={errs}  distinct-semantic-digests={}  avg-trace-lines={}", distinct.len(), lens as u64 / n);
            if !mismatched.is_empty() { println!("mismatching seeds (first 10 of {}): {:?}", mismatched.len(), &mismatched[..mismatched.len().min(10)]); }
        }
        "barrier" => {
            // Does `sleep(1ns)` on a paused current_thread runtime wait for other work? 100 fresh runtimes per probe.
            use std::sync::atomic::AtomicUsize;
            let probes: [(&str, fn() -> bool); 5] = [
                ("ready tasks (50 tasks x 5 yield_now)", || runtime(0).block_on(async {
                    let done = Arc::new(AtomicUsize::new(0));
                    for _ in 0..50 { let d = done.clone(); tokio::spawn(async move { for _ in 0..5 { tokio::task::yield_now().await; } d.fetch_add(1, Ordering::SeqCst); }); }
                    tokio::time::sleep(Duration::from_nanos(1)).await;
                    done.load(Ordering::SeqCst) == 50 })),
                ("wake chain (depth 20 via mpsc)", || runtime(0).block_on(async {
                    let done = Arc::new(AtomicUsize::new(0));
                    let (tx0, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
                    let mut first = Some(tx0);
                    for _ in 0..20 {
                        let (tx, rx_next) = tokio::sync::mpsc::unbounded_channel::<()>();
                        let (mut r, d) = (std::mem::replace(&mut rx, rx_next), done.clone());
                        tokio::spawn(async move { r.recv().await; d.fetch_add(1, Ordering::SeqCst); let _ = tx.send(()); });
                    }
                    first.take().unwrap().send(()).unwrap();
                    tokio::time::sleep(Duration::from_nanos(1)).await;
                    done.load(Ordering::SeqCst) == 20 })),
                ("spawn_blocking (30 ms real)", || runtime(0).block_on(async {
                    let done = Arc::new(AtomicUsize::new(0)); let d = done.clone();
                    tokio::spawn(async move { tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(30))).await.unwrap(); d.fetch_add(1, Ordering::SeqCst); });
                    tokio::task::yield_now().await;
                    tokio::time::sleep(Duration::from_nanos(1)).await;
                    done.load(Ordering::SeqCst) == 1 })),
                ("OS thread completing a oneshot after 30 ms real", || runtime(0).block_on(async {
                    let done = Arc::new(AtomicUsize::new(0)); let d = done.clone();
                    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                    std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(30)); let _ = tx.send(()); });
                    tokio::spawn(async move { let _ = rx.await; d.fetch_add(1, Ordering::SeqCst); });
                    tokio::time::sleep(Duration::from_nanos(1)).await;
                    done.load(Ordering::SeqCst) == 1 })),
                ("task due on a tokio timer 500 ms later", || runtime(0).block_on(async {
                    let done = Arc::new(AtomicUsize::new(0)); let d = done.clone();
                    tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(500)).await; d.fetch_add(1, Ordering::SeqCst); });
                    tokio::time::sleep(Duration::from_nanos(1)).await;
                    done.load(Ordering::SeqCst) == 0 })), // expected: NOT run (settle must not skip ahead to later timers)
            ];
            for (name, f) in probes {
                let ok = (0..n).filter(|_| f()).count();
                println!("barrier probe [{name}]: expected outcome in {ok}/{n} runs");
            }
        }
        "control" => {
            let mut mis = 0; let mut distinct = std::collections::BTreeSet::new();
            for i in 0..n {
                let x = runtime(i).block_on(control_once(st >= 1));
                let y = runtime(i).block_on(control_once(st >= 1));
                if x != y { mis += 1; }
                distinct.insert(x.join("|"));
            }
            println!("RESULT control settle={st} N={n}: twin-mismatches={mis}/{n} distinct-outcomes={}", distinct.len());
            for d in distinct.iter().take(3) { println!("  outcome: {d}"); }
        }
        _ => panic!("mode"),
    }
}
