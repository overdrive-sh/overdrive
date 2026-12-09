# Findings — V-2: are DST traces deterministic on a paused current-thread runtime?

**Verdict: WORKS** for the code reached, with one sim-adapter defect found.

- Kernel `7.0.0-38-generic` (metal, native), rustc 1.95.0, tokio 1.54.1 in the probe (repo pins 1.52.1; `select!` mechanism identical).
- Probe: `spike-scratch/dst-paused-runtime-determinism/` (run `cargo xtask metal run -- bash spike-scratch/dst-paused-runtime-determinism/run.sh`), final run id `eccabb73e1f43983daad87ed`.

## Result (100 seeds, each built twice in fresh `current_thread` + `start_paused(true)` runtimes, plus 3 separate processes)

```
stable (no tokio_unstable, no rng_seed), N=100:
A-workflow-engine            twin-mismatches=0/100   distinct-across-seeds=78
B-reconciler+router          twin-mismatches=0/100   distinct=99
C1-select-unbiased           twin-mismatches=100/100 distinct=100
C2-spawn-fifo                0/100
C3-joinset-order             0/100
cross-process (3 procs): differing lines = 100, all C1; A, B, C2, C3 identical

tokio_unstable + rng_seed = seed:
all five 0/100 twin mismatches; cross-process differing lines = 0
```

A = real `WorkflowEngine` (spawn, JoinSet, ClaimSet; global journal append order recorded). B = real `ReconcilerRuntime` + production `spawn_interest_router` with workload-lifecycle and service-lifecycle. C1 = control: unbiased `select!` over two ready branches — proves the harness detects divergence.

## `select!` randomness source (tokio 1.54.1)

Unbiased `select!` picks its start branch via `thread_rng_n` (`src/macros/select.rs:808`) → per-thread `FastRand` (`src/runtime/context.rs:131`), re-seeded on every `block_on` from the runtime's `seed_generator` (`src/runtime/context/runtime.rs:49-53`), default `RngSeedGenerator::new(RngSeed::new())` (`src/runtime/builder.rs:353`) → OS-entropy `RandomState` (`src/loom/std/mod.rs:40-44`). Only `Builder::rng_seed` (`builder.rs:1462`, inside `cfg_unstable!` `:1318`) fixes it.

## Defect found (sim adapter, not tokio)

`SimClock::new()` reads real `SystemTime::now()` (`crates/overdrive-sim/src/adapters/clock.rs:69-71`); `unix_now()` derives from it (`:154-157`). Any journaled absolute deadline differs every run (first run: A mismatched 99/100 on `SleepArmed { deadline_unix }`). Fix in the adapter: fixed or seed-drawn epoch. Add to the D3 stamp-out list.

## Reach / limits

The reached sites (`spawn_interest_router` `lib.rs:5626`, convergence loop `lib.rs:5366`) are already `biased;`; `WorkflowEngine` has no `select!`. Unbiased `select!` sites exist at `lib.rs:5700` (`spawn_workflow_emit_drain`), `gateway_identity_lifecycle.rs:118`, `vm_reclamation_boot.rs:3116`, `action_shim/replacement_acceptance.rs:519,527`, `overdrive-worker/src/mtls_intercept_worker.rs:1502,3145` — each races work vs cancellation/timer. The gateway scenarios (#42, #43) reach further unbiased sites, each racing an event against a `SimClock` timer: `crates/overdrive-gateway/src/application.rs:512,1231,2125` and `crates/overdrive-sim/src/adapters/gateway.rs:528,1602`. Those are not left to the runtime seed: the driver's settle rule (below) keeps their two branches from being ready at the same poll. Not reached: the convergence loop needs an `AppState` with no public sim constructor. 100 seeds, small instance counts: evidence, not proof.

## Settle barrier (design rule; V-8 verified it, `findings-settle.md`)

After every clock advance and after every row `apply`, the driver **settles**: it runs the runtime until no task can make progress. Mechanism: `tokio::time::sleep(Duration::from_nanos(1)).await` (deadline rounds up to 1 ms) in the driver's `block_on` future, on the `start_paused` `current_thread` runtime. Read from tokio 1.52.1 (the repo pin):

- The sleep's timer is registered in the time wheel when the driver future first polls it, with a deadline 1 ms ahead of the paused clock. It fires only when the clock moves.
- The paused clock moves by auto-advance only inside `park_thread_timeout` (`src/runtime/time/mod.rs:259-274`: `park_timeout(0)`, then `clock.advance(duration)` if the driver was not woken, gated on `clock.can_auto_advance()`).
- The scheduler reaches the time driver's blocking park (`Context::park`, `src/runtime/scheduler/current_thread/mod.rs:380-408`) only from `block_on` when `core.next_task` returned `None` (`:796-800`) and `has_pending_work` is false (`:803`, `:390`): local queue empty (`:423` `core.tasks`), inject queue empty (`next_task` consults both, `:324-333`), no deferred wakers (`defer`, `yield_now`), and the `woken` flag clear.
- Every other trip through the driver is `park_yield` (`:411-420`, called at `:804` and at the `event_interval` boundary `:838`): it passes `limit = Some(0)`, so `park_internal` clamps the advance to zero (`src/runtime/time/mod.rs:235-240` with `:263-274`) and the 1 ms timer does not fire.

So the settle sleep resolves exactly when the runtime has no runnable task, no deferred wake and no pending wake: an idle barrier. Preconditions, all already ADR-0380 rules: the world registers no tokio timer (its time is `SimClock`; any other tokio timer would be an earlier or equal wheel entry and would fire at the settle), and spawns no `spawn_blocking` task (an in-flight blocking task calls `inhibit_auto_advance`, `src/runtime/blocking/schedule.rs:25`, which makes `can_auto_advance` false at `src/time/clock.rs:354-356`, so the park would wait in real time and the barrier would be a real-time wait). Each settle moves the tokio clock 1 ms; nothing in a world reads it, and the number of settles is a function of the schedule, so it is deterministic.

What this closes: a `SimClock` timer branch and a driver-fed event branch of one `select!` cannot be ready at the same poll, because the tick that fires the timer and the row that delivers the event are separated by a settle, and the settle runs every task the first one woke. What it does not close: two branches fed by tasks inside the same settle round (for example work against cancellation both produced internally). Those still depend on poll order; the twin check (D7) and V-8 catch a scenario that reaches one, and `tokio_unstable` plus `rng_seed` keeps the `dst` binary's twin runs equal for it.

## Design implication

1. Stable tokio + paused `current_thread` is enough for the paths reached; no production `biased;` change implied.
2. The unbiased `select!` sites listed above are kept apart by the settle rule. A scenario that still reaches an unbiased `select!` with two ready branches inside one settle round needs `--cfg tokio_unstable` + `rng_seed` from the schedule stream for `overdrive-sim` builds, or is outside the determinism guarantee (the D7 twin check catches it either way).
3. D3: add `SimClock`'s real `SystemTime` read.
4. D7: digest the ordered global trace (cross-instance order), not per-instance journals.

Spike evidence only; the regression guard is the D7 twin-check test.
