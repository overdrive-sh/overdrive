# Findings — V-8: settle barrier and twin-identical gateway traces on stable tokio

**Verdict: WORKS for the design's trace (status + owner effects); does not remove unbiased-`select!` poll-order randomness, which only `rng_seed` fixes.** Metal, kernel 7.0.0-44, rustc 1.95.0, tokio 1.52.1 (repo pin), `current_thread` + `start_paused(true)`, no `tokio_unstable`. Probe: `spike-scratch/dst-settle/` (`cargo xtask metal run -- bash spike-scratch/dst-settle/run.sh`), run id `20646054ea405440607a7dee`.

## Result (100 seeds, twin runs in fresh runtimes)

```
                         effects trace (status+effects)   strict trace (+ SimClock sleep begin/drop order)
(a) no settle            0/100                            90/100
(b) tick+apply settle    0/100                            85/100
(b2) (b)+hold/release    0/100                            94/100
tokio_unstable + rng_seed(seed): strict 0/100 (settle on or off); cross-process 0 differing seeds
```
Strict-trace divergence is the poll order of `select!` arm futures (same lines, different order), never a different status/effect outcome.

Control (unbiased `select!` over `Notify` vs `SimClock::sleep`, the `application.rs:512` shape; tick then notify so both arms ready):
```
stable, no settle between:  95/100 twin mismatches, 16 distinct outcomes
stable, settle between:      0/100, 1 outcome (timer arm wins)
unstable + rng_seed:         0/100 either way (settle=0 still 16 outcomes across seeds)
```
Settle makes the *intended* schedule deterministic; `rng_seed` only makes the coin flip reproducible.

## Barrier semantics (`sleep(1ns)` on paused runtime, tokio 1.52.1)
Deadline rounds up ~1 ms (`runtime/time/source.rs:19`). The current-thread loop parks only with an empty queue (`runtime/scheduler/current_thread/mod.rs:788-806`, `:422`); the clock advances only inside the time driver's park when auto-advance is allowed and nothing woke it (`runtime/time/mod.rs:259-278`, `time/clock.rs:354`, `time/handle.rs:26`). In-flight `spawn_blocking` inhibits auto-advance (`runtime/blocking/schedule.rs:25,47`). Unbiased `select!` start branch: `thread_rng_n` (`macros/select.rs:803`, `macros/support.rs:9`, `runtime/context.rs:125`).

Probes: waits for ready tasks (100/100), wake chains (100/100), `spawn_blocking` (100/100); does NOT wait for OS threads (0/100); does not run ahead to a tokio timer 500 ms out (100/100).

## Implications
1. Adopt settle (`tokio::time::sleep(Duration::from_nanos(1))`) after any stimulus that readies a timer arm (a `SimClock::tick`) and before one that readies an event arm.
2. Settle does not replace `tokio_unstable` + `rng_seed` (ADR-0381). The DST trace digest covers owner status and effects only — never timer registration or arm poll order; default-lane tests built without the cfg are deterministic on that trace.
3. Barrier covers in-runtime work and `spawn_blocking`, not OS threads or external I/O.
4. A settle advances tokio virtual time ≥1 ms.

Caveats: 100 seeds, one scenario family; the V-6 rig already polled for quiescence, so the control is the only demonstration that settle is load-bearing. Spike evidence only; the regression guard is the D7 twin-check test.
