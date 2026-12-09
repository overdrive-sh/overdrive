//! Spike: record real traces of the production shared-guest owner (`OwnerCore`) under a seeded
//! event schedule (the DST-style analogue: seed -> bit-identical trajectory), and emit, from the
//! trace, Quint modules that replay it against `specs/quint/shared-guest-owner/shared_guest.qnt`.
//!
//! Every action/param/state in a trace comes from `OwnerCore::handle` / `OwnerCore::observe` (the
//! pinned accessor the conformance driver reads). The generator keeps ONLY the schedule's own
//! knowledge of which clients it created (the environment's view), never the owner's state.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use overdrive_testing::placement::owner_core::{AttachId, Event, GuestView, OwnerCore};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};

const CLIENTS: [u32; 3] = [1, 2, 3];
const FAULTS: u32 = 2; // spec A-4: GuestLost budget (ENV=false: no OwnerCrash)

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Obs {
    guest: i64,
    gen: i64,
    inflight: i64,
    queue: Vec<i64>,
    owners: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Step {
    action: String,
    c: i64,
    b: bool,
    /// Projected owner state AFTER the step.
    obs: Obs,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Trace {
    seed: u64,
    source: String,
    mutation: Option<String>,
    init: Obs,
    steps: Vec<Step>,
}

fn id_number(id: AttachId) -> i64 {
    CLIENTS.iter().find(|n| AttachId::new(**n) == id).map(|n| i64::from(*n)).expect("model client")
}

fn observe(core: &OwnerCore) -> Obs {
    let o = core.observe();
    Obs {
        guest: match o.guest {
            GuestView::NoGuest => 0,
            GuestView::Booting => 1,
            GuestView::Ready => 2,
        },
        gen: i64::from(o.generation),
        inflight: o.in_flight.map_or(0, id_number),
        queue: o.queue.into_iter().map(id_number).collect(),
        owners: i64::from(!o.stopped),
    }
}

/// One seeded run of the production owner. The schedule only proposes events the spec's guards
/// enable (it is the environment/clients; it tracks which clients it has created and detached).
fn record(seed: u64, max_steps: usize) -> Trace {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut core = OwnerCore::new();
    let init = observe(&core);
    let mut used: BTreeSet<u32> = BTreeSet::new(); // clients that have attached (A-3: never reused)
    let mut detached: BTreeSet<u32> = BTreeSet::new(); // clients the schedule disconnected mid-exec
    let mut lost = 0u32;
    let mut steps = Vec::new();
    for _ in 0..max_steps {
        let o = observe(&core);
        if o.owners == 0 {
            break;
        }
        // (action, c, b, weight)
        let mut en: Vec<(&str, i64, bool, u32)> = Vec::new();
        for c in CLIENTS {
            if !used.contains(&c) {
                en.push(("Attached", i64::from(c), false, 3));
            }
            let queued = o.queue.contains(&i64::from(c));
            let running = o.inflight == i64::from(c) && !detached.contains(&c);
            if queued || running {
                en.push(("ClientGone", i64::from(c), false, 1));
            }
        }
        if o.guest == 1 {
            en.push(("BootFinished", 0, true, 4));
            en.push(("BootFinished", 0, false, 1));
        }
        if o.guest == 2 && o.inflight != 0 {
            en.push(("ExecFinished", 0, true, 4));
            en.push(("ExecFinished", 0, false, 2));
            en.push(("ExecBound", 0, false, 1));
        }
        if o.guest == 2 && lost < FAULTS {
            en.push(("GuestLost", 0, false, 1));
        }
        if o.queue.is_empty() && o.inflight == 0 && steps.len() >= 6 {
            en.push(("IdleElapsed", 0, false, 1));
        }
        if en.is_empty() {
            break;
        }
        let total: u32 = en.iter().map(|e| e.3).sum();
        let mut pick = rng.gen_range(0..total);
        let (action, c, b, _) = *en
            .iter()
            .find(|e| {
                if pick < e.3 {
                    true
                } else {
                    pick -= e.3;
                    false
                }
            })
            .expect("weights cover the range");
        let attach = AttachId::new(u32::try_from(c).unwrap_or(0));
        let event = match action {
            "Attached" => {
                used.insert(c as u32);
                Event::Attached(attach)
            }
            "ClientGone" => {
                if o.inflight == c {
                    detached.insert(c as u32);
                }
                Event::ClientGone(attach)
            }
            "BootFinished" => Event::BootFinished(b),
            "ExecFinished" => {
                let id = core.observe().in_flight.expect("enabled only with an exec in flight");
                Event::ExecFinished(id, i32::from(!b))
            }
            "GuestLost" => {
                lost += 1;
                Event::GuestLost
            }
            "ExecBound" => {
                let id = core.observe().in_flight.expect("enabled only with an exec in flight");
                Event::ExecBoundElapsed(id)
            }
            "IdleElapsed" => Event::IdleElapsed,
            other => unreachable!("{other}"),
        };
        let _effects = core.handle(event);
        steps.push(Step { action: action.to_owned(), c, b, obs: observe(&core) });
    }
    Trace { seed, source: "OwnerCore::handle/observe".into(), mutation: None, init, steps }
}

// ---------------------------------------------------------------------------------- Quint emit

fn call(s: &Step) -> String {
    match s.action.as_str() {
        "Attached" | "ClientGone" => format!("{}({})", s.action, s.c),
        "BootFinished" => format!("BootFinished({})", s.b),
        "ExecFinished" => format!("ExecFinished({})", s.b),
        other => other.to_owned(),
    }
}

fn q_list(v: &[i64]) -> String {
    format!("List({})", v.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}

fn obs_expr(o: &Obs) -> String {
    format!(
        "guest == {} and gen == {} and inflight == {} and queue == {} and owners == {}",
        o.guest,
        o.gen,
        o.inflight,
        q_list(&o.queue),
        o.owners
    )
}

fn obs_rec(o: &Obs) -> String {
    format!(
        "{{ guest: {}, gen: {}, inflight: {}, queue: {}, owners: {} }}",
        o.guest,
        o.gen,
        o.inflight,
        q_list(&o.queue),
        o.owners
    )
}

const INSTANCE: &str = "shared_guest(OFF = Set(), REC = true, ENV = false)";

/// Route A: a `run` per trace: `init` then each logged step as the spec action with its params;
/// after each step: the observed projection equals the spec state, and Safety holds.
/// `obs_check=false` drops the observed-state equality (invariants only).
fn route_a_run(name: &str, t: &Trace, upto: usize, obs_check: bool) -> String {
    let mut s = String::new();
    let chk = |o: &Obs| {
        if obs_check {
            format!("{} and Safety", obs_expr(o))
        } else {
            "Safety".to_owned()
        }
    };
    let _ = write!(s, "  run {name} = init.expect({})", chk(&t.init));
    for st in &t.steps[..upto] {
        let _ = write!(s, "\n    .then({}).expect({})", call(st), chk(&st.obs));
    }
    s.push('\n');
    s
}

fn route_a_module(module: &str, spec_import: &str, body: &str) -> String {
    format!(
        "// GENERATED by trace-gen from recorded OwnerCore traces. Do not edit.\n\
         module {module} {{\n  import {INSTANCE}.* from \"{spec_import}\"\n{body}}}\n"
    )
}

/// Route B: the trace as constants, the step relation constrained to the logged events.
fn route_b_module(module: &str, spec_import: &str, t: &Trace) -> String {
    let mut ev = Vec::new();
    let mut obs = vec![obs_rec(&t.init)];
    for s in &t.steps {
        ev.push(format!("{{ a: \"{}\", c: {}, b: {} }}", s.action, s.c, s.b));
        obs.push(obs_rec(&s.obs));
    }
    let ev_list = if ev.is_empty() {
        "List()".to_owned()
    } else {
        format!("List(\n    {})", ev.join(",\n    "))
    };
    format!(
        "// GENERATED by trace-gen from a recorded OwnerCore trace (seed {seed}). Do not edit.\n\
module {module} {{\n  import {INSTANCE}.* from \"{spec_import}\"\n\n\
  type Ev = {{ a: str, c: int, b: bool }}\n\
  type Obs = {{ guest: int, gen: int, inflight: int, queue: List[int], owners: int }}\n\
  pure val TR: List[Ev] = {ev_list}\n\
  pure val OBS: List[Obs] = List(\n    {obs_list})\n\
  pure val N: int = TR.length()\n\n\
  var pc: int\n\n\
  action tinit = all {{ init, pc' = 0 }}\n\n\
  action tstep = {{\n\
    val e = TR[pc]\n\
    all {{\n\
      pc < N,\n\
      any {{\n\
        all {{ e.a == \"Attached\", Attached(e.c) }},\n\
        all {{ e.a == \"ClientGone\", ClientGone(e.c) }},\n\
        all {{ e.a == \"BootFinished\", BootFinished(e.b) }},\n\
        all {{ e.a == \"ExecFinished\", ExecFinished(e.b) }},\n\
        all {{ e.a == \"GuestLost\", GuestLost }},\n\
        all {{ e.a == \"ExecBound\", ExecBound }},\n\
        all {{ e.a == \"IdleElapsed\", IdleElapsed }},\n\
      }},\n\
      pc' = pc + 1,\n\
    }}\n  }}\n\n\
  // the observed projection after `pc` logged steps equals the spec state\n\
  val ObsMatch: bool = and {{\n\
    guest == OBS[pc].guest, gen == OBS[pc].gen, inflight == OBS[pc].inflight,\n\
    queue == OBS[pc].queue, owners == OBS[pc].owners }}\n\
  val Inv: bool = and {{ Safety, ObsMatch }}\n\
  // violated <=> the whole logged trace was taken (and Inv held on the way)\n\
  val NotDone: bool = pc != N\n}}\n",
        seed = t.seed,
        obs_list = obs.join(",\n    "),
    )
}

/// The TLC config for a compiled Route B module (module name `m`): INIT/NEXT/INVARIANT names only.
/// Order matters: TLC reports the first violated invariant of a state, so ObsMatch/Safety precede NotDone.
fn route_b_cfg(m: &str) -> String {
    format!("INIT q_init\nNEXT q_step\nINVARIANT {m}_shared_guest_Safety\nINVARIANT ObsMatch\nINVARIANT NotDone\n")
}

// ---------------------------------------------------------------------------------- mutations

/// (i) one step relabelled to a spec-illegal action (its guard is false in the pre-state).
fn mutate_illegal(t: &Trace, k: usize) -> Trace {
    let pre = if k == 0 { &t.init } else { &t.steps[k - 1].obs };
    let (action, c, b) = if pre.guest != 1 {
        ("BootFinished", 0, true) // spec guard: guest == Booting
    } else {
        ("ExecBound", 0, false) // spec guard: an exec in flight on a Ready guest
    };
    let mut m = t.clone();
    m.steps[k].action = action.to_owned();
    m.steps[k].c = c;
    m.steps[k].b = b;
    m.mutation = Some(format!("illegal-transition@step{}: relabelled to {action}", k + 1));
    m
}

/// (ii) projected state at step k carries `owners = 2` (violates I_OWNER_UNIQUE: owners <= 1).
fn mutate_state(t: &Trace, k: usize) -> Trace {
    let mut m = t.clone();
    m.steps[k].obs.owners = 2;
    m.mutation = Some(format!("invariant-violating-state@step{}: owners=2 (I_OWNER_UNIQUE)", k + 1));
    m
}

// ---------------------------------------------------------------------------------- CLI

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(arg(&args, "--out").expect("--out DIR"));
    let spec_import = arg(&args, "--spec-import").expect("--spec-import REL");
    let first: u64 = arg(&args, "--first-seed").map_or(1, |v| v.parse().expect("seed"));
    let count: u64 = arg(&args, "--count").map_or(10, |v| v.parse().expect("count"));
    let steps: usize = arg(&args, "--steps").map_or(40, |v| v.parse().expect("steps"));
    for d in ["traces", "routeA", "routeB"] {
        fs::create_dir_all(out.join(d)).expect("mkdir");
    }
    let mut traces: BTreeMap<u64, Trace> = BTreeMap::new();
    for seed in first..first + count {
        let t = record(seed, steps);
        fs::write(
            out.join(format!("traces/trace_{seed}.json")),
            serde_json::to_string_pretty(&t).expect("json"),
        )
        .expect("write");
        traces.insert(seed, t);
    }
    // Route A: one batch module with a run per trace; and a single-trace module per trace.
    let mut body = String::new();
    for (seed, t) in &traces {
        body.push_str(&route_a_run(&format!("trace_{seed}"), t, t.steps.len(), true));
    }
    fs::write(
        out.join(format!("routeA/batch_{count}.qnt")),
        route_a_module(&format!("batch_{count}"), &spec_import, &body),
    )
    .expect("write");
    for (seed, t) in &traces {
        let m = format!("single_{seed}");
        let b = route_a_run(&format!("trace_{seed}"), t, t.steps.len(), true);
        fs::write(out.join(format!("routeA/{m}.qnt")), route_a_module(&m, &spec_import, &b))
            .expect("write");
        let m = format!("tb_{seed}");
        fs::write(out.join(format!("routeB/{m}.qnt")), route_b_module(&m, &spec_import, t))
            .expect("write");
        fs::write(out.join(format!("routeB/{m}.cfg")), route_b_cfg(&m)).expect("write");
    }
    // Negative controls, derived from the first real trace that has >= 6 steps.
    let base =
        traces.values().find(|t| t.steps.len() >= 6).expect("a trace with >= 6 steps").clone();
    let k = 4usize; // 0-based: step 5
    for (label, t) in [("neg_illegal", mutate_illegal(&base, k)), ("neg_state", mutate_state(&base, k))]
    {
        fs::write(
            out.join(format!("traces/{label}.json")),
            serde_json::to_string_pretty(&t).expect("json"),
        )
        .expect("write");
        // Route A: the full run plus one run per prefix (the first failing prefix names the step),
        // and an invariants-only variant of the full run.
        let mut body = route_a_run("full", &t, t.steps.len(), true);
        for p in 1..=t.steps.len() {
            body.push_str(&route_a_run(&format!("prefix_{p:02}"), &t, p, true));
        }
        body.push_str(&route_a_run("inv_only", &t, t.steps.len(), false));
        fs::write(out.join(format!("routeA/{label}.qnt")), route_a_module(label, &spec_import, &body))
            .expect("write");
        fs::write(out.join(format!("routeB/{label}.qnt")), route_b_module(label, &spec_import, &t))
            .expect("write");
        fs::write(out.join(format!("routeB/{label}.cfg")), route_b_cfg(label)).expect("write");
        println!("{label}: {}", t.mutation.as_deref().unwrap_or(""));
    }
    println!("base seed {} ({} steps)", base.seed, base.steps.len());
    for (seed, t) in &traces {
        println!("seed {seed}: {} steps", t.steps.len());
    }
}
