#!/usr/bin/env python3
"""Time `quint test` over re-packed real dst chunks: per-size wall time, K-way concurrency (wall + peak memory),
and the CpCrash-then-Reclaim outlier. Writes CSVs under results/ and prints the tables."""
import csv, json, os, random, re, statistics, subprocess, sys, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
RES = os.path.join(HERE, "results")
WORK = os.path.join(HERE, "out/work")
SMOKE = len(sys.argv) > 1 and sys.argv[1] == "smoke"
SIZES = [1, 10] if SMOKE else [1, 10, 20, 30, 40]
SIZE_REPS = 1 if SMOKE else 3          # distinct chunks per size
KS = [1, 2] if SMOKE else [1, 2, 4, 8, 16, 32]
K_REPS = 1 if SMOKE else 3
TIMEOUT = 900
os.makedirs(RES, exist_ok=True)
pools = json.load(open(os.path.join(HERE, "out/pools.json")))
rng = random.Random(20261227)
for p in pools.values():
    rng.shuffle(p["norm"])
    rng.shuffle(p["reclaim"])


def meminfo_used_kb():
    d = {}
    for line in open("/proc/meminfo"):
        k, v = line.split(":", 1)
        d[k] = int(v.split()[0])
    return d["MemTotal"] - d["MemAvailable"]


class Sampler:
    def __init__(self):
        self.stop = False
        self.base = meminfo_used_kb()
        self.peak = self.base
        self.t = threading.Thread(target=self.loop, daemon=True)

    def loop(self):
        while not self.stop:
            self.peak = max(self.peak, meminfo_used_kb())
            time.sleep(0.02)

    def __enter__(self):
        self.t.start()
        return self

    def __exit__(self, *a):
        self.stop = True
        self.t.join()

    @property
    def peak_delta_mb(self):
        return (self.peak - self.base) / 1024.0


def write_chunk(binding, runs, name):
    d = os.path.join(WORK, binding)
    os.makedirs(d, exist_ok=True)
    path = os.path.join(d, name + ".qnt")
    imp = pools[binding]["import"]
    m = re.search(r'from "((?:\.\./)+)(specs/[^"]+)"', imp)
    rel = os.path.relpath(os.path.join(HERE, "../..", m.group(2)), d)
    imp = imp[: m.start()] + f'from "{rel}"'
    out = ["module dst_chunk {", "  " + imp]
    for i, r in enumerate(runs, 1):
        out.append(f"  run trace_{i} = {r}")
    out.append("}")
    open(path, "w").write("\n".join(out) + "\n")
    return path


def launch(path):
    log = open(path + ".out", "w")
    t0 = time.monotonic()
    p = subprocess.Popen(["quint", "test", "--main", "dst_chunk", "--match", "^trace_[0-9]+$", path],
                         stdout=log, stderr=subprocess.STDOUT)
    return {"pid": p.pid, "proc": p, "t0": t0, "path": path, "log": log}


def reap(h, results):
    timer = threading.Timer(TIMEOUT, lambda: h["proc"].kill())
    timer.start()
    _, status, ru = os.wait4(h["pid"], 0)
    timer.cancel()
    wall = time.monotonic() - h["t0"]
    h["log"].close()
    text = open(h["path"] + ".out").read()
    mp = re.search(r"(\d+) passing", text)
    mf = re.search(r"(\d+) failed", text)
    results.append({"path": os.path.basename(h["path"]), "wall": wall,
                    "exit": os.waitstatus_to_exitcode(status), "maxrss_mb": ru.ru_maxrss / 1024.0,
                    "cpu": ru.ru_utime + ru.ru_stime,
                    "passing": int(mp.group(1)) if mp else 0, "failed": int(mf.group(1)) if mf else 0})


def run_concurrent(paths):
    """Start every chunk at once; return (wall of the batch, per-process results, peak system memory delta MB)."""
    results = []
    with Sampler() as s:
        t0 = time.monotonic()
        hs = [launch(p) for p in paths]
        ths = [threading.Thread(target=reap, args=(h, results)) for h in hs]
        for t in ths:
            t.start()
        for t in ths:
            t.join()
        wall = time.monotonic() - t0
    return wall, results, s.peak_delta_mb


def window(pool, size, i):
    n = len(pool)
    return [pool[(i * size + j) % n] for j in range(size)]


def fit(xs, ys):
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs)
    slope = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sxx if sxx else 0.0
    return my - slope * mx, slope


def med(v):
    return statistics.median(v)


# ---------------------------------------------------------------- A. per-size
print("=== A. wall time of one `quint test` per chunk size (one process at a time, no other load)")
rows = []
fits = {}
for binding, p in pools.items():
    norm = p["norm"]
    print(f"--- binding {binding}: {len(norm)} distinct runs without CpCrash-then-Reclaim, {len(p['reclaim'])} with")
    xs, ys = [], []
    for size in SIZES:
        times = []
        for i in range(SIZE_REPS):
            path = write_chunk(binding, window(norm, size, i), f"size{size}-{i}")
            wall, res, peak = run_concurrent([path])
            r = res[0]
            times.append(r["wall"])
            xs.append(size); ys.append(r["wall"])
            rows.append([binding, size, i, f"{r['wall']:.3f}", r["exit"], r["passing"], r["failed"],
                         f"{r['maxrss_mb']:.0f}", f"{r['cpu']:.2f}"])
            print(f"  runs={size:2d} chunk={i} wall={r['wall']:.2f}s exit={r['exit']} passing={r['passing']} "
                  f"failed={r['failed']} maxrss={r['maxrss_mb']:.0f}MB cpu={r['cpu']:.2f}s")
        print(f"  runs={size:2d} median={med(times):.2f}s min={min(times):.2f} max={max(times):.2f}  "
              f"per-run={med(times)/size:.3f}s")
    a, b = fit(xs, ys)
    fits[binding] = (a, b)
    print(f"  FIT {binding}: wall = {a:.2f}s fixed + {b:.3f}s * runs  (n={len(xs)} chunks)")
with open(os.path.join(RES, "sizes.csv"), "w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["binding", "runs", "chunk", "wall_s", "exit", "passing", "failed", "maxrss_mb", "cpu_s"])
    w.writerows(rows)

# ---------------------------------------------------------------- B. concurrency
print("\n=== B. K concurrent chunks of 10 runs (every chunk its own `quint test` process, all started together)")
crow = []
for binding, p in pools.items():
    norm = p["norm"]
    kmax = max(KS)
    paths = [write_chunk(binding, window(norm, 10, 100 + i), f"conc-{i}") for i in range(kmax)]
    singles = []
    for path in paths:  # serial baseline: each chunk alone
        _, res, _ = run_concurrent([path])
        singles.append(res[0]["wall"])
    print(f"--- binding {binding}: each of the {kmax} chunks alone: "
          + " ".join(f"{s:.2f}" for s in singles) + f"  (median {med(singles):.2f}s)")
    for k in KS:
        serial = sum(singles[:k])
        for rep in range(K_REPS):
            wall, res, peak = run_concurrent(paths[:k])
            bad = sum(1 for r in res if r["exit"] != 0 or r["failed"] != 0 or r["passing"] != 10)
            crow.append([binding, k, rep, f"{wall:.3f}", f"{serial:.3f}", f"{serial / wall:.2f}",
                         f"{max(r['wall'] for r in res):.3f}", f"{statistics.mean(r['wall'] for r in res):.3f}",
                         f"{max(r['maxrss_mb'] for r in res):.0f}", f"{sum(r['maxrss_mb'] for r in res):.0f}",
                         f"{peak:.0f}", bad])
            print(f"  K={k:2d} rep={rep} batch_wall={wall:.2f}s serial_sum={serial:.2f}s speedup={serial / wall:.2f}x "
                  f"slowest_proc={max(r['wall'] for r in res):.2f}s mean_proc={statistics.mean(r['wall'] for r in res):.2f}s "
                  f"maxrss/proc={max(r['maxrss_mb'] for r in res):.0f}MB sum_rss={sum(r['maxrss_mb'] for r in res):.0f}MB "
                  f"sys_peak_delta={peak:.0f}MB abnormal={bad}")
    with open(os.path.join(RES, "singles-" + binding + ".txt"), "w") as f:
        f.write(" ".join(f"{s:.3f}" for s in singles) + "\n")
with open(os.path.join(RES, "concurrency.csv"), "w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["binding", "K", "rep", "batch_wall_s", "serial_sum_s", "speedup", "slowest_proc_s", "mean_proc_s",
                "max_rss_mb", "sum_rss_mb", "sys_peak_delta_mb", "abnormal"])
    w.writerows(crow)

# ---------------------------------------------------------------- C. CpCrash then Reclaim
print("\n=== C. runs holding CpCrash then Reclaim")
rrow = []
for binding, p in pools.items():
    rec, norm = p["reclaim"], p["norm"]
    if not rec:
        print(f"--- binding {binding}: no run holds CpCrash then Reclaim")
        continue
    n = 1 if SMOKE else 3
    for i in range(min(n, len(rec))):
        path = write_chunk(binding, [rec[i]], f"reclaim-alone-{i}")
        _, res, _ = run_concurrent([path]); r = res[0]
        rrow.append([binding, "reclaim-alone", i, f"{r['wall']:.3f}", r["exit"], r["passing"], r["failed"], f"{r['maxrss_mb']:.0f}"])
        print(f"  {binding} one Reclaim run alone #{i}: wall={r['wall']:.2f}s exit={r['exit']} passing={r['passing']} "
              f"failed={r['failed']} maxrss={r['maxrss_mb']:.0f}MB steps={rec[i].count('.then(')}")
    for i in range(min(n, len(rec))):
        path = write_chunk(binding, [rec[i]] + window(norm, 9, 200 + i), f"reclaim-in-10-{i}")
        _, res, _ = run_concurrent([path]); r = res[0]
        rrow.append([binding, "reclaim-in-10", i, f"{r['wall']:.3f}", r["exit"], r["passing"], r["failed"], f"{r['maxrss_mb']:.0f}"])
        print(f"  {binding} chunk of 10 = 1 Reclaim run + 9 others #{i}: wall={r['wall']:.2f}s exit={r['exit']} "
              f"passing={r['passing']} failed={r['failed']} maxrss={r['maxrss_mb']:.0f}MB")
with open(os.path.join(RES, "reclaim.csv"), "w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["binding", "case", "i", "wall_s", "exit", "passing", "failed", "maxrss_mb"])
    w.writerows(rrow)

summary = {b: {"fixed_s": a, "per_run_s": s} for b, (a, s) in fits.items()}
json.dump(summary, open(os.path.join(RES, "fits.json"), "w"), indent=1)
print("\nfits:", json.dumps(summary))
