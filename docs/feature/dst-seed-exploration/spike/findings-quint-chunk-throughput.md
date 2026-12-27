# Spike: `quint test` chunk size and concurrency throughput

Probe: `spike-scratch/quint-chunk-throughput/` (`measure.sh` → `01-capture.sh`, `02-pack.py`, `03-measure.py`); raw results in `spike-scratch/quint-chunk-throughput/results/` (`sizes.csv`, `concurrency.csv`, `reclaim.csv`, `fits.json`, `environment.txt`).

## Setup

- Metal host, `substrate=native`, kernel `7.0.0-48-generic`, quint `0.32.0`, Xeon E5-2697A v4, 64 logical CPUs, 247 GiB RAM.
- Source `49239d83`; metal run `ef41b12fe404bf432684a2b1` (ordinary run: other worktrees could load the host).
- Chunks come from the `dst` binary's own renderer, unchanged: a recording `quint` shim on `PATH` captured every chunk a `--validate-every 1` sweep of the five spec-covered scenarios rendered (600 seeds each, 153 chunks; the canary went to the real `quint`). The runs were split into per-binding pools (byte-identical runs dropped) and re-packed into chunks of 1/10/20/30/40, then run with the real `quint test`. Wall time, exit status, passing/failed counts, `ru_maxrss` and CPU per process were recorded.
- Pools of distinct runs: gateway (`app_trace`) 463, none holding `CpCrash` then `Reclaim`; volume (`vol_trace`) 84, of which 8 hold `CpCrash` then `Reclaim`. Volume runs wrap, so the size-30 and size-40 chunks overlap.
- Every chunk passed (exit 0, passing = runs in the chunk, failed = 0).
- Derivation rate over 600 seeds: the volume scenarios derived 81, 163 and 64 traces (11–27 %); the gateway scenario derived 600 of 600.

## Push budget, measured with the `dst` binary

| Command | Seeds × 19 scenarios | Wall | Validated |
|---|---|---|---|
| `dst --budget 45s --validate-every 0` (run `9d453082cb3185f70dc59311`) | 2,301 | 46.0 s | — |
| `dst --budget 45s --validate-every 4` (run `987d5423d0c60e94fb0aadc5`) | 175 | 47.8 s | 111 (109 not validated: a schedule row the spec has no action for) |

At about 50 seeds/s the 175 seeds took about 3.5 s; the remaining time is serial validation of 12 chunks.

## Verdicts

| Question | Verdict |
|---|---|
| The fixed cost dominates a 10-run chunk, and larger chunks amortise it | WORKS: fixed cost is 57 % (volume) and 42 % (gateway) of a 10-run chunk; at 40 runs the wall per run falls 43 % (volume) and 25 % (gateway) |
| A run holding `CpCrash` then `Reclaim` dominates whatever the cap | YES: 37.0 s, 87.0 s, 46.3 s alone (3 of 3 sampled); inside a chunk of 10 the other 9 runs add 1.9–3.4 s |
| Parallel `quint test` scales on this host | WORKS: chunks of 10 reach 12.0× (gateway) and 12.7× (volume) at K = 16, 19.4× and 18.1× at K = 32; memory is per process (~190 MB gateway, ~290 MB volume) |

## 1. Wall per chunk, one process at a time

| binding | runs | wall s (3 chunks) | median s | per run s | CPU s per run | max RSS MB |
|---|---|---|---|---|---|---|
| gateway | 1 | 1.54, 1.56, 1.57 | 1.56 | 1.558 | 3.96 | 185 |
| gateway | 10 | 2.53, 2.38, 2.60 | 2.53 | 0.253 | 0.54 | 189 |
| gateway | 20 | 3.98, 3.92, 4.15 | 3.98 | 0.199 | 0.37 | 197 |
| gateway | 30 | 5.66, 5.30, 5.52 | 5.52 | 0.184 | 0.31 | 251 |
| gateway | 40 | 7.56, 7.97, 7.36 | 7.56 | 0.189 | 0.29 | 277 |
| volume | 1 | 4.00, 3.93, 3.93 | 3.93 | 3.934 | 8.17 | 274 |
| volume | 10 | 5.73, 5.71, 5.68 | 5.71 | 0.571 | 1.04 | 290 |
| volume | 20 | 8.05, 7.44, 7.68 | 7.68 | 0.384 | 0.64 | 308 |
| volume | 30 | 10.46, 11.73, 12.61 | 11.73 | 0.391 | 0.58 | 332 |
| volume | 40 | 14.15, 12.93, 13.12 | 13.12 | 0.328 | 0.47 | 298 |

Least-squares fit over 15 chunks per binding: gateway 1.11 s + 0.155 s × runs; volume 3.36 s + 0.253 s × runs (the volume size-30 chunks held longer runs; treat the fit as a trend). The evaluation is linear in runs per module over this range, not superlinear.

## 2. K concurrent chunks of 10

Speedup = sum of the same chunks' single-process walls ÷ batch wall; 3 reps.

| binding | K | batch wall s | speedup | efficiency | runs/s | Σ RSS MB |
|---|---|---|---|---|---|---|
| gateway | 1 | 2.60, 2.48, 2.55 | 0.99× | 99 % | 3.9 | 191 |
| gateway | 4 | 2.74, 2.74, 2.69 | 3.69× | 92 % | 14.7 | 763 |
| gateway | 8 | 2.83, 2.77, 2.79 | 7.09× | 89 % | 28.6 | 1,513 |
| gateway | 16 | 3.30, 3.34, 3.37 | 12.03× | 75 % | 48.0 | 2,790 |
| gateway | 32 | 4.22, 4.11, 4.13 | 19.39× | 61 % | 77.1 | 5,221 |
| volume | 1 | 5.67, 5.72, 5.84 | 0.97× | 97 % | 1.7 | 290 |
| volume | 4 | 6.51, 6.28, 6.40 | 3.56× | 89 % | 6.3 | 1,147 |
| volume | 8 | 6.89, 6.44, 6.45 | 6.95× | 87 % | 12.1 | 2,294 |
| volume | 16 | 7.18, 7.28, 7.11 | 12.74× | 80 % | 22.2 | 4,413 |
| volume | 32 | 9.24, 12.21, 10.04 | 18.14× | 57 % | 30.5 | 9,685 |

(K = 2 rows are in `concurrency.csv`.) Each process used about 1.4–2.5× its wall in CPU, so the knee is set by CPU count; a host with fewer CPUs was not measured.

## 3. Runs holding `CpCrash` then `Reclaim` (volume)

8 of 84 distinct volume runs (9.5 %).

| sample | steps | alone s | in a chunk of 10 s |
|---|---|---|---|
| 0 | 12 | 37.0 | 40.4 |
| 1 | 27 | 87.0 | 90.0 |
| 2 | 14 | 46.3 | 48.3 |

The other 5 were not timed. The cost grows with `NA` (`findings-trace-module-import.md`: 24.0 s at `NA = 4`, 40.5 s at 6, 91.9 s at 10).

## Implications (from the measured walls; extrapolations marked)

- **Chunk cap.** Most of the amortisation is reached at 20 runs per chunk (serial runs/s: gateway 3.95 → 5.03, volume 1.75 → 2.60); 30 and 40 add little. The cap does not change the `Reclaim` cost.
- **Parallel validation.** The push sweep's 12 chunks of 10 fit one concurrent batch: about 3 s (gateway) to 7 s (volume) against about 44 s serial — only when no chunk holds a `Reclaim` run; a batch ends with its slowest process. Efficiency stays at or above 75 % up to K = 16 on this host.
- **Push budget (arithmetic on the measured walls, `Reclaim`-free):** serial chunks of 10 validate about 178 gateway or 79 volume runs in 45 s; K = 16 concurrent chunks of 10 about 2,180 or 1,000.
- **`Reclaim` runs.** A trace holding `CpCrash` then `Reclaim` costs 37–87 s on its own, so it cannot be validated inside a 45 s push budget beside a sweep, whatever the cap or the concurrency.

## Not measured

Concurrent chunks larger than 10; validation overlapping the sweep; the 5 untimed `Reclaim` runs; rejected traces or `--retain` writes; hosts with fewer than 64 CPUs.
