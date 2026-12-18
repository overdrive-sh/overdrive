//! P2: the production-shaped gateway scenarios (#42 generation lifecycle, #43 shutdown converges) with their REAL
//! loopback sockets (std TcpListener frontend claim, real client TcpStream::connect to the bound public listener
//! served by SimGatewayRelay), driven on three runtimes, twin per seed (two independent runtimes per seed):
//!   legacy        : today's harness runtime (`enable_all`, UNPAUSED clock)                       [baseline]
//!   paused        : paused-clock current_thread + enable_all, scenario text unchanged
//!   paused+settle : as `paused`, plus the harness settle (sleep(1ns)) after every SimClock::tick
//! The evaluators are a verbatim copy of crates/overdrive-sim/src/invariants/gateway_application.rs (crate:: paths
//! rewritten to overdrive_sim::, pub(crate) -> pub, one settle hook after clock.tick). crates/ is untouched.
//!
//! Hypothesis:        the scenario's verdict and its ordered-trace digest depend only on the seed on a paused clock with
//!                    real loopback sockets: 0 twin mismatches and 0 failing verdicts over 100 seeds x 2 evaluators.
//!                    The scenario's own waits are poll_until(5 ms virtual sleeps) on observable conditions, so I/O
//!                    delivered by the kernel before park is seen at the next poll regardless of settle placement.
//! Predicted outcome: paused and paused+settle: mismatches=0, fail=0. legacy: mismatches=0 (digest covers the semantic
//!                    trace only) but wall time orders of magnitude higher.
//! Falsification:     any twin mismatch, or any Fail verdict, on a paused variant.
//!
//! usage: p2 <variant: legacy|paused|settle> <N seeds> [first_seed]
use std::time::Instant;

use loopback_settle::gwrig_current::{
    evaluate_generation_lifecycle_is_safe, evaluate_shutdown_converges,
};
use overdrive_sim::harness::{InvariantResult, InvariantStatus};

fn runtime(variant: &str, seed: u64) -> tokio::runtime::Runtime {
    let mut b = tokio::runtime::Builder::new_current_thread();
    b.enable_all();
    if variant != "legacy" {
        b.start_paused(true);
    }
    #[cfg(tokio_unstable)]
    b.rng_seed(tokio::runtime::RngSeed::from_bytes(&seed.to_le_bytes()));
    let _ = seed;
    b.build().unwrap()
}

fn key(r: &InvariantResult) -> String {
    format!("{}|{}|tick={}|{}", r.name, r.status.as_str(), r.tick, r.cause.clone().unwrap_or_default())
}

fn pin_from_env() {
    if let Ok(c) = std::env::var("PIN_CPU") {
        let c: usize = c.parse().unwrap();
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(c, &mut set);
            assert_eq!(libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set), 0);
        }
        println!("pinned to cpu {c}");
    }
}

fn main() {
    pin_from_env();
    let a: Vec<String> = std::env::args().collect();
    let variant = a.get(1).map_or("paused", String::as_str);
    let n: u64 = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(100);
    let first: u64 = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(1);
    loopback_settle::SETTLE.store(variant == "settle", std::sync::atomic::Ordering::Relaxed);
    println!("build: cfg(tokio_unstable)={} variant={variant} seeds={first}..{}", cfg!(tokio_unstable), first + n - 1);
    let mut fail = 0u64;
    let mut mismatch = 0u64;
    let mut runs = 0u64;
    let mut sample = None;
    let mut fail_sample = None;
    let mut digests = std::collections::BTreeSet::new();
    let t0 = Instant::now();
    for seed in first..first + n {
        for which in 0..2u8 {
            let mut keys = vec![];
            for twin in 0..2u64 {
                let rt = runtime(variant, seed ^ (twin << 40));
                let r = rt.block_on(async {
                    if which == 0 {
                        evaluate_generation_lifecycle_is_safe(seed).await
                    } else {
                        evaluate_shutdown_converges(seed).await
                    }
                });
                runs += 1;
                if r.status != InvariantStatus::Pass {
                    fail += 1;
                    fail_sample.get_or_insert_with(|| format!("seed={seed} which={which}: {}", key(&r)));
                }
                if sample.is_none() {
                    sample = Some(key(&r));
                }
                keys.push(key(&r));
            }
            digests.insert(keys[0].clone());
            if keys[0] != keys[1] {
                mismatch += 1;
                println!("MISMATCH seed={seed} which={which}\n  twin0: {}\n  twin1: {}", keys[0], keys[1]);
            }
        }
    }
    println!(
        "RESULT variant={variant} seeds={n} evaluator_runs={runs} twin_mismatches={mismatch} failing_verdicts={fail} \
         distinct_outcomes={} wall={:.1}s",
        digests.len(),
        t0.elapsed().as_secs_f64()
    );
    println!("sample: {}", sample.unwrap_or_default());
    if let Some(f) = fail_sample {
        println!("first failure: {f}");
    }
}
