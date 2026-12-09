//! usage: volume <mode: existing-sw|existing-ds|guarded|nodrain> <count> [first_seed]
use probe::volrig::*;
use probe::*;

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args[1].clone();
    let count: u64 = args[2].parse().unwrap();
    let first: u64 = args.get(3).map_or(1, |s| s.parse().unwrap());
    let dir = out_dir(&format!("volume-{mode}"));
    let mut traces = Vec::new();
    let mut unmapped_total = 0;
    let mut nonterm_seeds = std::collections::BTreeSet::new();
    let t0 = std::time::Instant::now();
    for seed in first..first + count {
        let r = match mode.as_str() {
            "existing-sw" => record_existing(seed, 0x0001, "volume-single-writer").await,
            "existing-ds" => record_existing(seed, 0x0002, "volume-data-survives-restart").await,
            "guarded" => record_guarded(seed, "volume-guarded", true).await,
            "guarded-noready" => record_guarded(seed, "volume-guarded", false).await,
            "nodrain" => record_no_drain(seed).await,
            _ => panic!("mode"),
        };
        match r {
            Ok(rec) => {
                if !rec.unmapped.is_empty() {
                    unmapped_total += 1;
                    println!("seed {seed}: UNMAPPED {:?}", rec.unmapped);
                }
                if rec.wl_over_nonterminal > 0 { nonterm_seeds.insert(rec.trace.seed); }
                traces.push(rec.trace);
            }
            Err(e) => println!("seed {seed}: RIG ERROR {e}"),
        }
    }
    println!("recorded {} traces in {:.1}s ({} with unmapped observations)", traces.len(), t0.elapsed().as_secs_f64(), unmapped_total);
    let mut cov = std::collections::BTreeMap::<String, usize>::new();
    let mut steps = 0;
    for t in &traces {
        steps += t.steps.len();
        for s in &t.steps {
            for a in &s.actions {
                *cov.entry(a.split('(').next().unwrap().to_owned()).or_default() += 1;
            }
        }
    }
    println!("steps/trace avg {:.1}; action coverage {:?}", steps as f64 / traces.len().max(1) as f64, cov);
    // dump the first three traces for the record
    for t in traces.iter().take(std::env::var("SAMPLES").ok().and_then(|s| s.parse().ok()).unwrap_or(1)) {
        println!("--- sample seed {}", t.seed);
        for (i, s) in t.steps.iter().enumerate() {
            println!("  {:>2} {:<28} {:?}\n      expect {}", i + 1, s.label, s.actions, s.expect);
        }
    }
    let usable: Vec<_> = traces.iter().filter(|t| !t.steps.is_empty()).cloned().collect();
    let (acc, _rej, _err, rejected) = validate(&mode, &dir, &format!("v_{}", mode.replace('-', "_")), &vol_import_fn, VOL_PRELUDE, &usable, 6);
    let rej_set: std::collections::BTreeSet<u64> = rejected.iter().copied().collect();
    println!("[{mode}] traces whose planner placed a WlStart over a PENDING/RUNNING allocation: {} ; rejected: {} ; rejected AND violating: {} ; violating but accepted: {}",
        nonterm_seeds.len(), rej_set.len(), rej_set.intersection(&nonterm_seeds).count(), nonterm_seeds.difference(&rej_set).count());
    // negative controls on the first accepted-looking trace with >= 5 steps (only meaningful if accepted)
    if std::env::var("NEG").is_ok() && acc > 0 {
        neg_controls(&dir, &usable);
    }
}

fn vol_import_fn(na: usize, fb: usize) -> String {
    vol_import(na, fb)
}

fn neg_controls(dir: &std::path::Path, traces: &[Trace]) {
    // choose a trace that the real run accepts: re-validate individually is costly; pick the longest with launch + ready.
    let cand = traces.iter().filter(|t| t.steps.iter().any(|s| s.actions.iter().any(|a| a.starts_with("GuestReady")))).max_by_key(|t| t.steps.len());
    let Some(t) = cand else { println!("NEG: no candidate"); return };
    println!("NEG: base trace seed {} ({} steps)", t.seed, t.steps.len());
    // (i) illegal action: at the first step that has GuestReady(a), replace that action with VmmSigkill(a) is legal; use GuestReady(a) twice instead.
    let j = t.steps.iter().position(|s| s.actions.iter().any(|a| a.starts_with("GuestReady"))).unwrap();
    let mut ill = t.clone();
    let ga = ill.steps[j].actions.iter().find(|a| a.starts_with("GuestReady")).unwrap().clone();
    ill.steps[j].actions.push(ga); // GuestReady twice: second not enabled (phase already LP_NONE)
    ill.seed = 9001;
    // (ii) wrong projected state: flip `claimed` at step j
    let mut st = t.clone();
    st.steps[j].expect = st.steps[j].expect.replace("(st.claim != 0) == true", "(st.claim != 0) == false").replace("(st.claim != 0) == false and st.as", "(st.claim != 0) == true and st.as");
    if st.steps[j].expect == t.steps[j].expect { st.steps[j].expect = st.steps[j].expect.replace("st.active == true", "st.active == false"); }
    st.seed = 9002;
    let (acc_i, rej_i, _, _) = validate("NEG-illegal-action", dir, "neg_i", &vol_import_fn, VOL_PRELUDE, &[ill], 6);
    let (acc_s, rej_s, _, _) = validate("NEG-wrong-state", dir, "neg_s", &vol_import_fn, VOL_PRELUDE, &[st], 6);
    println!("NEG results: illegal accepted={acc_i} rejected={rej_i}; wrong-state accepted={acc_s} rejected={rej_s}; mutated step index {}", j + 1);
}
