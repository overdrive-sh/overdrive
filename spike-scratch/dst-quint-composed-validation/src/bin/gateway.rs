//! usage: gateway <count> [first_seed]
use probe::gwrig::*;
use probe::*;

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let count: u64 = args[1].parse().unwrap();
    let first: u64 = args.get(2).map_or(1, |s| s.parse().unwrap());
    let dir = out_dir("gateway");
    let mut traces = Vec::new();
    let mut restarts: Vec<bool> = Vec::new();
    let t0 = std::time::Instant::now();
    for seed in first..first + count {
        let existing = args.get(3).is_some_and(|a| a == "existing");
        let fut = async { if existing { record_existing(seed).await } else { record(seed).await } };
        match tokio::time::timeout(std::time::Duration::from_secs(60), fut).await {
            Ok(Ok(r)) => { restarts.extend(r.restart_same_gen); traces.push(r.trace) }
            Ok(Err(e)) => println!("seed {seed}: RIG ERROR {e}  (ops {:?})", plan(seed)),
            Err(_) => println!("seed {seed}: RIG TIMEOUT (ops {:?})", plan(seed)),
        }
    }
    println!("restarts with a live Route: {} ; same application generation after restart: {}", restarts.len(), restarts.iter().filter(|b| **b).count());
    println!("recorded {} traces in {:.1}s", traces.len(), t0.elapsed().as_secs_f64());
    let mut cov = std::collections::BTreeMap::<String, usize>::new();
    let mut distinct = std::collections::BTreeSet::new();
    for t in &traces {
        let mut sig = String::new();
        for s in &t.steps {
            for a in &s.actions {
                *cov.entry(a.split('(').next().unwrap().to_owned()).or_default() += 1;
                sig.push_str(a);
                sig.push(';');
            }
        }
        distinct.insert(sig);
    }
    println!("steps/trace avg {:.1}; distinct action sequences {}; action coverage {:?}",
        traces.iter().map(|t| t.steps.len()).sum::<usize>() as f64 / traces.len().max(1) as f64, distinct.len(), cov);
    for t in traces.iter().take(std::env::var("SAMPLES").ok().and_then(|s| s.parse().ok()).unwrap_or(1)) {
        println!("--- sample seed {}", t.seed);
        for (i, s) in t.steps.iter().enumerate() {
            println!("  {:>2} {:<16} {:?}\n      expect {}", i + 1, s.label, s.actions, s.expect);
        }
    }
    // step 1 ("composed") is the observation after init; fold it into the prelude as an expect
    let usable: Vec<Trace> = traces.into_iter().map(|mut t| { t.steps.remove(0); t }).collect();
    let prelude = "init.expect(st.current.map(o => o.gid) == Set() and st.draining.map(o => o.gid) == Set() and Safety)";
    let label = if args.get(3).is_some_and(|a| a == "existing") { "gateway-existing" } else { "gateway" };
    let (acc, _r, _e, _rej) = validate(label, &dir, "g", &gw_import, prelude, &usable, 0);
    if std::env::var("NEG").is_ok() && acc > 0 && label == "gateway" {
        let cand = usable.iter().filter(|t| t.steps.iter().any(|s| s.actions.iter().any(|a| a == "stage"))).max_by_key(|t| t.steps.len());
        if let Some(t) = cand {
            let j = t.steps.iter().position(|s| s.actions.iter().any(|a| a == "stage")).unwrap();
            let mut ill = t.clone();
            ill.steps[j].actions.push("stage".into()); // a second stage for the same Route generation: guard fails
            ill.seed = 9001;
            let mut st = t.clone();
            st.steps[j].expect = st.steps[j].expect.replace("st.current.map(o => o.gid) == Set()", "st.current.map(o => o.gid) == Set(1)").replace("st.draining.map(o => o.gid) == Set()", "st.draining.map(o => o.gid) == Set(1)");
            if st.steps[j].expect == t.steps[j].expect { st.steps[j].expect = st.steps[j].expect.replace("Set(1)", "Set(2)"); }
            st.seed = 9002;
            println!("NEG: base seed {} mutated step index {} ({})", t.seed, j + 1, t.steps[j].label);
            let r1 = validate("NEG-illegal-action", &dir, "gn_i", &gw_import, prelude, &[ill], 0);
            let r2 = validate("NEG-wrong-state", &dir, "gn_s", &gw_import, prelude, &[st], 0);
            println!("NEG results: illegal rejected={} wrong-state rejected={}", r1.1, r2.1);
        }
    }
}
