# ADR-0390 — DST scenarios run on an own seeded timeline driver over a paused-clock current-thread runtime, real I/O is allowed where it cannot change a seeded outcome, and turmoil is removed

## Status

**Accepted** (feature `dst-seed-exploration`, decisions D1, D2 and D3; approved by the user 2026-12-01; D3 stated as the real-I/O rule below by user ruling 2026-12-18). Interface contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Timeline driver and scenario semantics". Related: ADR-0004 (one `overdrive-sim` crate; its turmoil rationale no longer applies), ADR-0391, ADR-0392; `.claude/rules/testing.md` § "Real I/O is allowed in DST when it cannot change a seeded outcome".

## Context

`cargo dst` is called a deterministic *simulation*, but no scheduler decides the order or timing of events. `Harness::run` builds three "hosts" that are adapter bundles with no per-host runtime and no node-to-node transport, runs on a `new_current_thread` runtime with real time, and evaluates each invariant once through `block_on`. The order of events is whatever the evaluator body wrote down. turmoil is only a workspace dependency (`Cargo.toml:166`) and comments.

Overdrive is single-node today; a composed multi-node world has nothing to compose (D1, tracked as GH #401). Each scenario therefore keeps its own world; what changes is that the order and timing of its events, its faults and its workload come from seeded streams (ADR-0392).

The Sim adapters already park on logical deadlines (`SimClock::sleep` waits for a `tick`). The control-plane runtime (`WorkflowEngine`, `ReconcilerRuntime`) spawns on tokio directly (`spawn`, `JoinSet`, `select!`, `tokio::time`), so the scheduler under it is tokio's.

DST needs one seed to give one trajectory. It does not need a scenario to avoid real I/O. A real file, a loopback socket or a real redb store is allowed whenever it cannot change a seeded outcome. What breaks a seed is a source the seed does not control. The audit found these in the swept scenarios: tokio sleeps and timeouts in the workflow and gateway scenarios; `Instant::now()` in tick builders; a process-id-derived slot in the gateway scenarios' loopback addresses; `std::thread`, `spawn_blocking` and real `tokio::fs` in `volume_launch`; tempdir redb stores; and `SimClock::new()`, which reads real `SystemTime::now()` so every journaled absolute deadline differs per run (spike V-2). On a paused runtime a `tokio::time::timeout` around real blocking I/O fires the instant every task is idle, a wrong verdict rather than a detectable divergence.

## Decision

Overdrive owns a seeded **timeline driver** at the adapter boundary. A scenario is a world plus a typed schedule of rows; the driver executes it on a tokio `current_thread` runtime with `start_paused(true)` and decides, per row, when it fires on the paused clock: clock ticks, gossip delivery, injected exits, fault injection, heal. One runtime serves one seed; scenarios of that seed run one after another, each in a fresh world.

**Real I/O is allowed in a scenario where it cannot change a seeded outcome.** For each real I/O a scenario performs, the test is: can the order, timing or result of this operation differ between two runs of the same seed, in a way the scenario observes? If not, it is allowed. It is not allowed in these cases:

- **Wall-clock or OS entropy** enters the scenario (`Instant::now()`, `SystemTime::now()`, `OsEntropy`).
- **A timer or timeout races I/O whose completion the runtime cannot see.** This includes any `tokio::time::timeout` around real blocking I/O on the paused clock, and any tokio deadline of 1 ms or less racing real I/O.
- **Several real operations complete in an order the seed does not control** and the scenario observes that order (an OS thread outside the runtime, concurrent completions on a multi-thread blocking pool, a directory listing in filesystem order).
- **Run-specific values** reach a trace or an assertion (temporary directory names, process ids, OS-chosen ports).

Consequences for the scenarios:

- Every scenario reads time only through the injected `Clock`. Tick builders take their instant from `SimClock`, never `Instant::now()`.
- `SimClock::new()` starts its wall clock at a fixed constant epoch, identical in every process, and reads no real time. Its monotonic `Instant` anchor is still taken from the real clock; it is an opaque base that logical elapsed time is added to, and no trace event renders it.
- Real `tokio::time` sleeps and timeouts in scenarios become `SimClock` parking and ticks driven by the timeline. No timeout wraps real blocking I/O.
- The gateway scenarios keep real loopback sockets, and the volume and gateway launch paths keep their real files. The conditions under which they cannot change a seeded outcome are pinned in the feature-delta (§ "Timeline semantics" rule 5, § "Gateway scenarios", § "Volume scenarios"), from spike `docs/feature/dst-seed-exploration/spike/findings-loopback.md` and the volume path's own reading.
- A scenario uses an in-memory store where that is cheaper and deterministic by construction, and a real redb store when its property depends on redb semantics (feature-delta § "In-memory stores for scenarios").

turmoil is removed: the workspace dependency and every comment that names it as the harness. The multi-node composed world is out of scope (GH #401).

## Alternatives considered

- **Adopt turmoil as the scheduler.** Rejected. It drives its own simulated hosts and network; the scenarios run production runtime code that spawns on tokio and reads tokio time, and nothing consumes turmoil's host model.
- **madsim.** Rejected on evidence (spike `docs/feature/dst-seed-exploration/spike/findings-madsim.md`, kernel 7.0.0-38, madsim 0.2.34 / madsim-tokio 0.2.30). The workspace does not build under `--cfg madsim`: `overdrive-host` fails on `tokio::net::unix::pipe` (the VMM stderr pipe read by a real fd reactor) and `tokio::time::timeout_at`; madsim has no fd reactor, so real fd-based I/O can only be replaced. `Runtime::block_on` is unimplemented under madsim; `spawn_blocking` (every redb call) is forbidden; axum, hyper and `tokio-rustls` stay on real tokio. Getting there reshapes production code, which `development.md` § "Production code is not shaped by simulation" forbids, and it still leaves fault hooks, seed streams, typed schedules, digests and the corpus to build. The control compile (same copy, real tokio) passed, so every error is attributable to madsim.
- **Keep the current harness and only vary seeds.** Rejected: with one fixed evaluator body per invariant a seed varies only data values.
- **Leave real time in and rely on the twin check to catch divergence.** Rejected: the instant-timeout hazard produces a wrong verdict, not a detectable divergence.
- **Forbid all real I/O in scenarios and add ports to remove the gateway sockets and files.** Rejected on evidence: spike `findings-loopback.md` shows loopback delivery completes before the syscall returns and the paused clock cannot advance past an in-runtime peer under the pinned conditions; a port added only to remove such I/O would be production shaped by simulation.
- **Run real-I/O scenarios on an unpaused runtime beside the paused ones.** Rejected: two clock models in one sweep make the seed-to-trace relation unfalsifiable for the scenarios that most need it.
- **Composed multi-node world now.** Rejected: no multi-node runtime exists.

## Consequences

- Determinism of production runtime code on paused tokio is established by evidence (spike V-2: 100 seeds, each built twice in fresh paused `current_thread` runtimes plus three processes; the real `WorkflowEngine` and the real `ReconcilerRuntime` with its interest router produced identical global traces on stable tokio) and is enforced by the twin check (ADR-0396), not assumed. Sites that reach an unbiased `select!` racing an event against a `SimClock` timer (the gateway scenarios) are kept deterministic by the driver's settle rule: after every clock advance and every row the driver runs the runtime until no task can progress, so the two branches are never ready at one poll (feature-delta § "Timeline semantics"; spike V-8: 95/100 twin mismatches without the settle between a tick and an event, 0/100 with it). The settle is a `sleep(Duration::from_nanos(1))` on the paused clock (about 1 ms of virtual time); it covers in-runtime tasks and `spawn_blocking`, not OS threads or external I/O. Trace digests record owner status and effects only, never timer registration or arm poll order, so they are twin-identical even on an unseeded runtime. The settle does not replace the runtime seed (`Builder::rng_seed` under the workspace-wide `tokio_unstable`, ADR-0391): the seed fixes the poll order of any unbiased `select!` the settle does not cover.
- The real-I/O rule is a property the twin check and the sweep check keep honest: a scenario whose real I/O changes an outcome shows as a twin mismatch.
- Disk errors (EIO, ENOSPC) on the real-file paths are not explorable by seed; a disk-fault class would be a separate proposal.
- `tokio` gains `test-util` in `overdrive-sim` outside `#[cfg(test)]`; `overdrive-sim` is never a production dependency.
- `turmoil` leaves the workspace; ADR-0004 keeps its one-crate decision.
- Scenarios whose property does not depend on redb semantics use `LocalIntentStore::open_in_memory()` for cost: the nightly sweep multiplies per-seed redb creates and fsyncs by thousands of seeds. Redb behaviour stays covered by the store crates' own tests.
- Documentation that claims a scenario is seeded or turmoil-hosted is corrected in the slice that makes it true (wave-decisions D12).
