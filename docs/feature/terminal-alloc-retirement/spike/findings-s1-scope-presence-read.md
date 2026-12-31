# Spike S-1 (V-9): cost of the scope-presence read behind the retention guard

**Verdict: WORKS (hypothesis holds).** The whole-node `VmHostState::observe()` read (candidate C) is linear in node scope count; a per-id presence probe (candidate B) is proportional to k and flat in N. The gap is material. Gate: **PROMOTE D10 option B.**

## Setup

- Kernel `7.0.0-48-generic`, x86_64, native metal (`systemd-detect-virt: none`), 64 CPUs. Ordinary metal run `29c2c582879379efae275e13` at `db2311c03`.
- Probe: `spike-scratch/terminal-alloc-retirement-s1/` (`src/main.rs`, `run.sh`), calling the real `RealVmHostState` with `cgroup_root` set to a disposable `/sys/fs/cgroup/ovd-spike-s1-<pid>`. Beneath it the production layout `overdrive.slice/workloads.slice/alloc-<32hex>.scope`. Deviation: the parent directory, because other runs on the shared box may reclaim the real `overdrive.slice`. All 5,009 cgroups were removed on exit.
- Load: N empty scopes plus 6 always-present candidate scopes. Empty scopes are the cheapest `cgroup.procs` read, so C numbers are a floor. 1,000 interleaved iterations per candidate after warm-up, start order rotated; every call asserted its answer.
- Raw evidence: `spike-scratch/terminal-alloc-retirement-s1/evidence/run-20261231T164650Z/` (`env.txt`, `summary.txt`, `samples.csv`, 44,000 samples).

## Results (wall-time median, µs)

| N (node scopes) | C `observe()` med / p99 | C scopes-only med | C observe with N run dirs + N clones | B sync k=6 none / all | B tokio k=6 none / all |
|---|---|---|---|---|---|
| 0 (6) | 304 / 388 | 244 | 300 | 22.3 / 26.4 | 120 / 123 |
| 200 (206) | 9,568 / 9,725 | 9,436 | 15,067 | 41.5 / 47.8 | 171 / 178 |
| 1000 (1,006) | 46,228 / 52,165 | 45,832 | 73,019 | 42.5 / 51.9 | 173 / 180 |
| 5000 (5,006) | 229,330 / 236,877 | 228,127 | 365,151 | 40.8 / 57.4 | 170 / 178 |

- B at k=1: sync 8–21 µs, tokio 24–41 µs, flat in N.
- Process CPU per call: C 9.9 / 47.6 / 236.5 ms at N=200/1000/5000; B sync k=6 55–65 µs; B tokio k=6 ~193 µs.
- Syscalls (`strace -f`): C 2,367 / 11,117 / 60,704 at N=200/1000/5000 (~4 per scope: `openat`, `read`, `statx`, `close`); B 6 `statx` at k=6.

| Claim | Predicted | Actual | Result |
|---|---|---|---|
| C at N=1000 | ≥ 1 ms | 46.2 ms | holds |
| C at N=5000 | ≥ 5 ms | 229 ms | holds |
| C linear in N | linear | ~46 µs per scope | holds |
| B flat in N | flat | flat from N=200; N=0 lower; all-present sync drifts ~20% 200→5000 | holds |
| B k=6 < 50 µs | < 50 µs | sync 22–57 µs; tokio 120–180 µs | partly missed (sync by 4–15% at N≥1000 present; tokio 3.4×) |
| Falsification: C at N=1000 < 200 µs | | 46,228 µs | not falsified |
| Falsification: B k=6 within 3× of C at N=200 | | C is 49–230× B | not falsified |

## Edge cases

- Narrowing C to scopes only does not help: scopes-only is 99% of C with empty run dirs/clones, and ~63% with N of each. Still 46 ms at N=1000.
- B's I/O style matters ~4×: `tokio::fs::metadata` ~28 µs per id (a blocking-pool hop each); `std::fs::metadata` ~7 µs per id. Both stay within the 1 ms budget.
- Not isolated: B cheaper at N=0 than N=200; a hit costs more than a miss for sync B at N=5000.
- Tails tight: p99 within ~1.2× median (C) and ~1.5× (B).
- Not measured: concurrent evaluations, scopes with live processes, overlap with `vm-reclamation`'s reads, the 16,384 node cap (linear extrapolation ~750 ms for C). Occupied-variant run dirs and clone links were on tmpfs.

## Design implication

V-9 holds. C costs 46 ms wall and 47 ms CPU per candidate evaluation at N=1000 — 46× over the "≤ 1 ms at N=1000" budget, and 9.6× over at N=200. B stays under 0.2 ms for six candidates at every N in either I/O style. The comparison covers B and C only; if option A (drop the scope guard) is ruled, V-9 is moot.
