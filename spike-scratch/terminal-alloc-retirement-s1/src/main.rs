//! S-1 (V-9): cost of the retention guard's host read, candidate C (whole-node
//! `VmHostState::observe()` and its scopes-only narrowing) against candidate B (a per-id
//! scope presence probe). Production-shaped layout: `<cgroup_root>/overdrive.slice/
//! workloads.slice/alloc-<32 hex>.scope` (`CgroupPath::for_alloc`).
//!
//! Modes:
//!   s1 run  <cgroup_root> <work_dir> <out_dir> [iters]   timed comparison + strace stage
//!   s1 call <cgroup_root> <run_root> <index_dir> <label> <n>   one call between getppid markers
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Instant;

use overdrive_core::AllocationId;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::traits::vm_host_state::{ScopeFacts, VmHostState};
use overdrive_host::vm_host_state::RealVmHostState;

const N_LEVELS: [usize; 4] = [0, 200, 1000, 5000];
const MAX_K: usize = 6;

fn id(tag: u128, i: usize) -> AllocationId {
    AllocationId::from_str(&format!("alloc-{:032x}", (tag << 64) | i as u128)).expect("valid id")
}
fn bg_id(i: usize) -> AllocationId {
    id(0x01, i)
}
fn present_id(i: usize) -> AllocationId {
    id(0xA0, i)
}
fn absent_id(i: usize) -> AllocationId {
    id(0xB0, i)
}
fn cand_set(k: usize, present: bool) -> BTreeSet<AllocationId> {
    (0..k).map(|i| if present { present_id(i) } else { absent_id(i) }).collect()
}

fn scope_dir(root: &Path, a: &AllocationId) -> PathBuf {
    CgroupPath::for_alloc(a).resolve(root)
}

// ---- Candidate C narrowed: a faithful copy of RealVmHostState::observe_scopes (private). ----
async fn list_dir_tolerant(dir: &Path) -> std::io::Result<Vec<tokio::fs::DirEntry>> {
    let mut rd = match tokio::fs::read_dir(dir).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut v = Vec::new();
    while let Some(e) = rd.next_entry().await? {
        v.push(e);
    }
    Ok(v)
}
async fn observe_scopes_copy(root: &Path) -> std::io::Result<BTreeMap<AllocationId, ScopeFacts>> {
    let root = root.join("overdrive.slice/workloads.slice");
    let mut scopes = BTreeMap::new();
    for entry in list_dir_tolerant(&root).await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(s) = name.strip_suffix(".scope") else { continue };
        let Ok(a) = AllocationId::from_str(s) else { continue };
        let procs = entry.path().join("cgroup.procs");
        let pids = tokio::fs::read_to_string(&procs).await.map_or_else(
            |_| BTreeSet::new(),
            |c| c.lines().filter_map(|l| l.trim().parse::<u32>().ok()).collect(),
        );
        scopes.insert(a, ScopeFacts { pids });
    }
    Ok(scopes)
}

// ---- Candidate B: per-id presence probe, two I/O styles. ----
async fn scopes_present_sync(
    root: &Path,
    allocs: &BTreeSet<AllocationId>,
) -> std::io::Result<BTreeSet<AllocationId>> {
    let mut out = BTreeSet::new();
    if allocs.is_empty() {
        return Ok(out);
    }
    for a in allocs {
        match std::fs::metadata(scope_dir(root, a)) {
            Ok(_) => {
                out.insert(a.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
async fn scopes_present_tokio(
    root: &Path,
    allocs: &BTreeSet<AllocationId>,
) -> std::io::Result<BTreeSet<AllocationId>> {
    let mut out = BTreeSet::new();
    if allocs.is_empty() {
        return Ok(out);
    }
    for a in allocs {
        match tokio::fs::metadata(scope_dir(root, a)).await {
            Ok(_) => {
                out.insert(a.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

#[derive(Clone)]
struct Cand {
    label: String,
    kind: Kind,
}
#[derive(Clone)]
enum Kind {
    CFull,
    COcc,
    CScopes,
    BSync(BTreeSet<AllocationId>, bool),
    BTokio(BTreeSet<AllocationId>, bool),
}

struct Ctx {
    root: PathBuf,
    plain: RealVmHostState, // empty run root + empty clone index
    occ: RealVmHostState,   // N run dirs + N clone symlinks
    n: usize,
}

/// Runs one call and checks its answer; returns a number to defeat dead-code elimination.
async fn run_cand(ctx: &Ctx, k: &Kind) -> usize {
    match k {
        Kind::CFull => {
            let o = ctx.plain.observe().await.expect("observe");
            assert_eq!(o.scopes.len(), ctx.n + MAX_K);
            o.scopes.len()
        }
        Kind::COcc => {
            let o = ctx.occ.observe().await.expect("observe");
            assert_eq!(o.scopes.len(), ctx.n + MAX_K);
            assert_eq!(o.run_dirs.len(), ctx.n);
            assert_eq!(o.clones.len(), ctx.n);
            o.scopes.len()
        }
        Kind::CScopes => {
            let s = observe_scopes_copy(&ctx.root).await.expect("scopes");
            assert_eq!(s.len(), ctx.n + MAX_K);
            s.len()
        }
        Kind::BSync(set, present) => {
            let r = scopes_present_sync(&ctx.root, set).await.expect("probe");
            assert_eq!(r.len(), if *present { set.len() } else { 0 });
            r.len()
        }
        Kind::BTokio(set, present) => {
            let r = scopes_present_tokio(&ctx.root, set).await.expect("probe");
            assert_eq!(r.len(), if *present { set.len() } else { 0 });
            r.len()
        }
    }
}

fn clock(c: libc::clockid_t) -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid pointer to a local timespec.
    unsafe { libc::clock_gettime(c, &raw mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

struct Emit {
    f: std::fs::File,
}
impl Emit {
    fn line(&mut self, s: &str) {
        println!("{s}");
        writeln!(self.f, "{s}").ok();
    }
}

fn pct(v: &mut [u64], p: f64) -> u64 {
    v.sort_unstable();
    let idx = (((v.len() as f64) * p).ceil() as usize).saturating_sub(1).min(v.len() - 1);
    v[idx]
}

fn kernel() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    match args.get(1).map(String::as_str) {
        Some("run") => run_mode(&rt, &args),
        Some("call") => call_mode(&rt, &args),
        _ => panic!("usage: s1 run|call ..."),
    }
}

fn build_kinds() -> Vec<Cand> {
    let mut v = vec![
        Cand { label: "C_full_observe".into(), kind: Kind::CFull },
        Cand { label: "C_full_observe_occupied".into(), kind: Kind::COcc },
        Cand { label: "C_scopes_only".into(), kind: Kind::CScopes },
    ];
    for k in [1, MAX_K] {
        for present in [false, true] {
            let tag = if present { "all" } else { "none" };
            v.push(Cand {
                label: format!("B_sync_k{k}_{tag}"),
                kind: Kind::BSync(cand_set(k, present), present),
            });
            v.push(Cand {
                label: format!("B_tokio_k{k}_{tag}"),
                kind: Kind::BTokio(cand_set(k, present), present),
            });
        }
    }
    v
}

fn run_mode(rt: &tokio::runtime::Runtime, args: &[String]) {
    let root = PathBuf::from(&args[2]);
    let work = PathBuf::from(&args[3]);
    let out_dir = PathBuf::from(&args[4]);
    let iters: usize = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(1000);
    std::fs::create_dir_all(&out_dir).unwrap();
    let mut e = Emit { f: std::fs::File::create(out_dir.join("summary.txt")).unwrap() };
    let mut csv = std::fs::File::create(out_dir.join("samples.csv")).unwrap();
    writeln!(csv, "n,label,iter,wall_ns,proc_cpu_ns,thread_cpu_ns").unwrap();

    e.line(&format!("uname -r = {}", kernel()));
    e.line(&format!("cgroup_root = {}  work = {}  iters = {iters}", root.display(), work.display()));
    e.line(&format!("cpus = {}", std::thread::available_parallelism().map_or(0, |n| n.get())));

    let slice = root.join("overdrive.slice/workloads.slice");
    std::fs::create_dir_all(&slice).expect("create production-layout slice");
    let run_plain = work.join("run-plain");
    let idx_plain = work.join("idx-plain");
    let run_occ = work.join("run-occ");
    let idx_occ = work.join("idx-occ");
    for d in [&run_plain, &idx_plain, &run_occ, &idx_occ] {
        std::fs::create_dir_all(d).unwrap();
    }
    // The 6 present candidates always exist; total node scopes = N + 6.
    for i in 0..MAX_K {
        std::fs::create_dir(scope_dir(&root, &present_id(i))).expect("mkdir candidate scope");
    }
    let mut built = 0usize;
    for &n in &N_LEVELS {
        while built < n {
            let a = bg_id(built);
            std::fs::create_dir(scope_dir(&root, &a)).expect("mkdir bg scope");
            std::fs::create_dir(run_occ.join(a.as_str())).unwrap();
            std::os::unix::fs::symlink(
                format!("/nonexistent/clone-{a}.img"),
                idx_occ.join(format!(".overdrive-vm-rootfs-{a}.img")),
            )
            .unwrap();
            built += 1;
        }
        let ctx = Ctx {
            root: root.clone(),
            plain: RealVmHostState::new(root.clone(), run_plain.clone(), idx_plain.clone()),
            occ: RealVmHostState::new(root.clone(), run_occ.clone(), idx_occ.clone()),
            n,
        };
        let cands = build_kinds();
        let m = cands.len();
        let mut wall: Vec<Vec<u64>> = vec![Vec::with_capacity(iters); m];
        let mut procc: Vec<Vec<u64>> = vec![Vec::with_capacity(iters); m];
        let mut thr: Vec<Vec<u64>> = vec![Vec::with_capacity(iters); m];
        e.line(&format!("\n=== N = {n} background scopes (node holds {} scopes) ===", n + MAX_K));
        rt.block_on(async {
            for _ in 0..30 {
                for c in &cands {
                    std::hint::black_box(run_cand(&ctx, &c.kind).await);
                }
            }
        });
        let t_level = Instant::now();
        rt.block_on(async {
            for it in 0..iters {
                for j in 0..m {
                    let ci = (j + it) % m; // rotate the start so no candidate is always first
                    let c = &cands[ci];
                    let p0 = clock(libc::CLOCK_PROCESS_CPUTIME_ID);
                    let t0 = clock(libc::CLOCK_THREAD_CPUTIME_ID);
                    let w0 = Instant::now();
                    let r = run_cand(&ctx, &c.kind).await;
                    let w = w0.elapsed().as_nanos() as u64;
                    let p1 = clock(libc::CLOCK_PROCESS_CPUTIME_ID);
                    let t1 = clock(libc::CLOCK_THREAD_CPUTIME_ID);
                    std::hint::black_box(r);
                    wall[ci].push(w);
                    procc[ci].push(p1 - p0);
                    thr[ci].push(t1 - t0);
                    writeln!(csv, "{n},{},{it},{w},{},{}", c.label, p1 - p0, t1 - t0).unwrap();
                }
            }
        });
        e.line(&format!("(level took {:.1} s)", t_level.elapsed().as_secs_f64()));
        e.line(&format!(
            "{:<26} {:>10} {:>10} {:>10} | {:>11} {:>11} | {:>10}",
            "candidate", "wall med", "wall p99", "wall mean", "procCPU med", "procCPU p99", "thrCPU med"
        ));
        for (ci, c) in cands.iter().enumerate() {
            let mean = wall[ci].iter().sum::<u64>() / wall[ci].len() as u64;
            let (wm, wp) = (pct(&mut wall[ci], 0.5), pct(&mut wall[ci], 0.99));
            let (pm, pp) = (pct(&mut procc[ci], 0.5), pct(&mut procc[ci], 0.99));
            let tm = pct(&mut thr[ci], 0.5);
            e.line(&format!(
                "{:<26} {:>8.1}us {:>8.1}us {:>8.1}us | {:>9.1}us {:>9.1}us | {:>8.1}us",
                c.label,
                wm as f64 / 1e3,
                wp as f64 / 1e3,
                mean as f64 / 1e3,
                pm as f64 / 1e3,
                pp as f64 / 1e3,
                tm as f64 / 1e3
            ));
        }
        let exe = std::env::current_exe().unwrap();
        if std::process::Command::new("strace").arg("-V").output().is_ok() {
            e.line("-- syscalls per call (strace -f, one call after warm-up, counted between markers) --");
            for label in [
                "C_full_observe",
                "C_scopes_only",
                "B_sync_k6_none",
                "B_sync_k6_all",
                "B_tokio_k6_none",
                "B_tokio_k6_all",
                "B_sync_k1_all",
            ] {
                let log = work.join(format!("strace-{n}-{label}.log"));
                let st = std::process::Command::new("strace")
                    .args(["-f", "-s", "0", "-o"])
                    .arg(&log)
                    .arg(&exe)
                    .arg("call")
                    .arg(&root)
                    .arg(&run_plain)
                    .arg(&idx_plain)
                    .arg(label)
                    .arg(n.to_string())
                    .output();
                match st {
                    Ok(o) if o.status.success() => e.line(&count_syscalls(&log, label)),
                    Ok(o) => e.line(&format!(
                        "strace {label}: exit {:?} {}",
                        o.status.code(),
                        String::from_utf8_lossy(&o.stderr)
                    )),
                    Err(err) => e.line(&format!("strace {label}: spawn failed {err}")),
                }
            }
        } else {
            e.line("-- strace not available on this host; syscall counts not measured --");
        }
    }
}

fn count_syscalls(log: &Path, label: &str) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let mut inside = false;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let rest = line.split_once(' ').map_or(line, |(_, r)| r);
        if rest.contains("resumed>") {
            continue;
        }
        let name = rest.split('(').next().unwrap_or("").to_string();
        if name == "getppid" {
            inside = !inside;
            continue;
        }
        if inside && !name.is_empty() && !name.starts_with("---") && !name.starts_with("+++") {
            *counts.entry(name).or_default() += 1;
        }
    }
    let total: usize = counts.values().sum();
    let mut s = String::new();
    let mut by: Vec<_> = counts.into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1));
    for (n, c) in by.iter().take(8) {
        write!(s, " {n}={c}").unwrap();
    }
    format!("  {label:<18} total={total:>6}  top:{s}")
}

fn call_mode(rt: &tokio::runtime::Runtime, args: &[String]) {
    let root = PathBuf::from(&args[2]);
    let plain =
        RealVmHostState::new(root.clone(), PathBuf::from(&args[3]), PathBuf::from(&args[4]));
    let label = args[5].as_str();
    let n: usize = args[6].parse().unwrap();
    let kind = match label {
        "C_full_observe" => Kind::CFull,
        "C_scopes_only" => Kind::CScopes,
        l => {
            let k: usize = l.split("_k").nth(1).unwrap().split('_').next().unwrap().parse().unwrap();
            let present = l.ends_with("all");
            if l.starts_with("B_sync") {
                Kind::BSync(cand_set(k, present), present)
            } else {
                Kind::BTokio(cand_set(k, present), present)
            }
        }
    };
    let ctx = Ctx { root, occ: plain.clone(), plain, n };
    let marker = || {
        // SAFETY: getppid has no arguments and no side effects; used only as a trace marker.
        unsafe { libc::syscall(libc::SYS_getppid) };
    };
    rt.block_on(async {
        for _ in 0..3 {
            run_cand(&ctx, &kind).await;
        }
        marker();
        run_cand(&ctx, &kind).await;
        marker();
    });
}
