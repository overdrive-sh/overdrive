# Wave decisions — dst-seed-exploration (DESIGN)

> DESIGN revised 2026-12-08 (after V-6 and V-7, rulings R1–R7, and review round 2) and 2026-12-09 (ruling on the `tokio_unstable` build: workspace-wide, no separate build). D1–D12 approved by the user 2026-12-01 (including 6b and 11b); later rulings are listed below with their dates. Interface contracts: [`feature-delta.md`](../feature-delta.md). Research: `docs/research/testing/formal-verification-and-dst-comprehensive-research.md`. ADR directory: `docs/product/architecture/`.

## Goal

Overdrive DST explores timelines: one root seed drives schedule, faults and workload; many seeds run per invocation; a failing seed becomes a regression; the trace of every scenario whose owner already has a Quint spec is validated against it.

## Decisions (one line each)

- **D1** Keep the per-scenario world; a composed multi-node world is separate (GH #401). — [ADR-0380](../../../product/architecture/adr-0380-dst-scenarios-run-on-an-own-seeded-timeline-driver-over-a-paused-clock-with-no-real-time-or-real-io.md)
- **D2** Own seeded timeline driver on a paused current-thread runtime; turmoil removed; madsim rejected (V-1). — ADR-0380
- **D3** No real time, sockets or blocking I/O under a timeout; `SimClock` starts at a fixed epoch. — ADR-0380
- **D4** Label-derived `ChaCha8` seed streams (schedule, faults, workload, ids), drawn at plan time and materialised. — [ADR-0382](../../../product/architecture/adr-0382-dst-randomness-comes-from-label-derived-seed-streams-one-per-scenario-and-purpose.md)
- **D5** The catalogue holds only timeline scenarios; 27 checks leave (24 moved or deleted, 3 folded into scenarios). — [ADR-0383](../../../product/architecture/adr-0383-the-dst-catalogue-holds-only-scenarios-with-a-schedule-and-static-checks-move-to-their-owning-crates.md)
- **D6** Swarm-picked fault classes, bounded fault phase, heal, bounded liveness. — [ADR-0384](../../../product/architecture/adr-0384-each-seed-swarm-picks-its-fault-classes-then-heals-everything-and-liveness-must-hold-within-a-bound.md)
- **D6b** Gossip router loss, reorder and stall hooks. — [ADR-0385](../../../product/architecture/adr-0385-the-sim-observation-gossip-router-gains-message-loss-reorder-and-node-stall-hooks.md)
- **D7** Ordered trace, full and semantic digests, twin check, sensitivity gate. — [ADR-0386](../../../product/architecture/adr-0386-every-scenario-emits-an-ordered-trace-whose-digest-is-twin-checked-and-sweep-checked-for-seed-sensitivity.md)
- **D8** `cargo dst` sweeps seeds from a printed sweep root; ADR-0006 amended. — [ADR-0387](../../../product/architecture/adr-0387-cargo-dst-sweeps-seeds-derived-from-a-printed-sweep-root-seed-in-parallel.md)
- **D9, D10** Pre-push is the per-push gate; the CI `dst` job runs it on dispatch (GH #402); a scheduled nightly runs a long sweep. — [ADR-0390](../../../product/architecture/adr-0390-pre-push-is-the-per-push-dst-gate-the-ci-dst-job-runs-it-on-dispatch-and-a-scheduled-nightly-job-runs-a-long-sweep.md)
- **D11** A failing seed becomes a self-contained typed schedule file; promoted files form the corpus. — [ADR-0388](../../../product/architecture/adr-0388-a-failing-seed-becomes-a-typed-schedule-file-and-a-promoted-file-becomes-a-regression-scenario.md)
- **D11b** Greedy row-removal shrink before writing. — [ADR-0389](../../../product/architecture/adr-0389-a-failing-schedule-is-shrunk-by-greedy-step-removal-before-it-is-written.md)
- **D12** Stale documentation is fixed in the slice that makes each claim true or false (inventory below).
- **tokio seeding** DST seeds tokio's runtime RNG with `Builder::rng_seed` from the schedule stream; the workspace builds with `tokio_unstable` through `.cargo/config.toml`, with no separate build (ruling 2026-12-09). — [ADR-0381](../../../product/architecture/adr-0381-dst-seeds-the-tokio-runtime-rng-from-the-schedule-stream-and-the-workspace-builds-with-tokio-unstable.md)
- **Q1–Q3, Q5** Spec-covered scenarios are validated by generated Quint runs. — [ADR-0391](../../../product/architecture/adr-0391-dst-traces-of-spec-covered-scenarios-are-validated-against-their-quint-spec-through-generated-runs.md)
- **Q4** The `dst` binary runs Quint itself; tests never do; missing Quint refuses. — [ADR-0392](../../../product/architecture/adr-0392-the-dst-binary-runs-quint-itself-and-no-test-ever-does.md)

## Rulings recorded

| Ruling | Date | Effect |
|---|---|---|
| D1–D12, 6b, 11b approved | 2026-12-01 | as above |
| O-1: vacuous static checks: delete where real coverage exists by name; propose (do not add) where none | before 2026-12-08 | ADR-0383 |
| O-2: `--twin-every N` (default 1; nightly 16) | same | ADR-0386, ADR-0387 |
| `tokio_unstable` and `Builder::rng_seed` for sim and DST builds; production unchanged. **Superseded 2026-12-09** (below): the "sim builds only" wording no longer holds | same | ADR-0381 |
| Keep all fault classes; add sim-only clearing hooks for `inject_alloc_status_rows_failure`, `SimVmm::inject_create_failure`, `SimVmHostState::inject_probe_fault`; `step_wall_clock_back` is a one-off jump, liveness must hold after it | same | ADR-0384 |
| The same ruling covers `SimVmHostState::clear_scripted_failures` (empties the kill-scope, discard-artifacts and observe queues), added for the `vm-host-fault` class: same kind of sim-only clearing counterpart | 2026-12-08 (review round 2) | feature-delta |
| Gossip hooks act on the deliveries pending at the call (`lose_pending`, `reorder_pending`); no armed budgets; `heal_all` repairs, unstalls and re-offers withheld deliveries | 2026-12-08 (review round 2) | ADR-0385 |
| `--seed S` also runs the twin check, so every failure kind has a `reproduce` command | 2026-12-08 (review round 2) | ADR-0387 |
| The cross-process determinism test is the existing `crates/overdrive-sim/tests/integration/dst_seeded_reproduction.rs`, rewritten to drive the `dst` binary (digests from stdout, non-spec scenarios only). The 2026-12-08 shape (drive `cargo xtask dst`, no `CARGO_TARGET_DIR` override, nextest slow-timeout override) is superseded 2026-12-09: it uses `CARGO_BIN_EXE_dst` again, with no override | 2026-12-08 (review rounds 2 and 3); revised 2026-12-09 | feature-delta obligation 1 |
| Issues created: #401 multi-node DST world, #402 no automated per-push CI gate | same | cited below |
| Quint trace validation is in scope | same | ADR-0391, ADR-0392 |
| Q1: validate only scenarios whose owner already has a spec; no new spec; gaps are #413 | 2026-12-08 | ADR-0391 |
| Q2: Route A only (generated `run` plus `quint test`) | 2026-12-08 | ADR-0391 |
| Q3: a trace step is the spec action performed plus state read through the owner's pinned accessor; each validated scenario carries an event-to-action mapping | 2026-12-08 | ADR-0391 |
| Q4 (b): the `dst` binary runs `quint test` itself, at most 10 runs per invocation, at sweep end and per shrink candidate; a rejection is an ordinary DST failure reporting the spec and run (no failing-step search); missing `quint` refuses; tests never spawn it; `testing.md` amended | 2026-12-08 | ADR-0392 |
| Q5: chunks of at most 10; per-push validates every spec-covered corpus entry plus a few fresh traces; nightly a sample; numbers after measuring | 2026-12-08 | ADR-0392 |
| R1: the volume single-writer attack stays; a schedule holding it (or any row with no spec action) is not Quint-validated, its DST invariants still run | 2026-12-08 | ADR-0391 |
| R2: the volume projection reads through the owner's accessors only if they report the state correctly. Confirmed from source (`VmDriver::live_allocations`, `status`, the exit watcher, `release_for_exit_emission`): they cannot report `alloc` in this world, so `alloc` is left out of the comparison (with `exhausted`, `booting`); `active` and the claim are compared | 2026-12-08 | ADR-0391 |
| R3: volume scenarios signal guest READY within every simulated second; the spec is unchanged | 2026-12-08 | ADR-0391 |
| R4: `cargo xtask dst` execs a special cargo line with a separate target directory; `dst` joins the metal `xtask` whitelist; the binary refuses to start without the cfg. **Superseded 2026-12-09** by the ruling below | 2026-12-08 | ADR-0381 |
| **tokio_unstable ruling:** keep `tokio_unstable` and `Builder::rng_seed` (seeded from the schedule stream) for DST, without a separate build. The cfg applies workspace-wide: `.cargo/config.toml` `[target.'cfg(unix)'] rustflags = ["--cfg", "tokio_unstable"]` (V-7: `target.<cfg>` rustflags join the `[target.<triple>]` mold rustflags; `build.rustflags` is silently ignored), declared in the root `[workspace.lints.rust]` `unexpected_cfgs` check-cfg. Supersedes the "sim builds only" wording (the 2026-12-01 to 12-08 rulings and R4). Removed: the special cargo line, `cargo xtask dst`, metal whitelist and `testing.md` grammar entries for it, the `target/dst-build` directory, the runtime refuse-to-start probe (replaced by a compile-time `#[cfg(not(tokio_unstable))] compile_error!` in the `dst` binary), the cross-process test's nextest slow-timeout override. `cargo dst` stays `run -p overdrive-sim --bin dst --`. Verified before the change: in tokio 1.52.1 the cfg alone changes no runtime behaviour for code that calls no unstable API, and no other crate in the lock graph keys behaviour on it (ADR-0381 Context) | 2026-12-09 | ADR-0381, feature-delta § "Build contract" |
| R5: `--validate-every N` (default 1) | 2026-12-08 | ADR-0387, ADR-0392 |
| R6: each scenario is extended to receive every fault class that can affect its property | 2026-12-08 | ADR-0384 |
| R7: Quint startup probe is the version check plus one accept canary and one reject canary | 2026-12-08 | ADR-0392 |
| OQ-5: `transport-partition` is removed from the closed fault-class vocabulary (no scenario property can observe it); the `SimTransport::partition`/`repair` hooks stay for their own tests. Decided under the standing instruction to take the correct option | 2026-12-08 | ADR-0384, feature-delta |
| V-6 corrections C1 to C9 and G1 to G6 folded into the mapping tables and planners | 2026-12-08 | ADR-0391, feature-delta |

## Formal protocol model

**Not applicable.** The feature changes test infrastructure (a simulation driver, a CLI, CI wiring) and adds no runtime concurrent, ordered or crash-sensitive protocol. It consumes existing Quint specs and adds none.

## Lifecycle Gate Ownership

**Not applicable.** The feature adds, removes and moves no lifecycle gate and changes no state a production owner publishes.

## Premise grounding

The state under defence is real: `cargo dst` runs 46 invariants once per invocation and the audit shows seeds are ignored or constant in most. The production entry point is the `dst` binary; no production source changes (production binaries are compiled with the `tokio_unstable` cfg, which changes no behaviour: ADR-0381) and no test-only state is defended.

## Scope limitations

| ID | Limitation | Pinned in | Issue |
|---|---|---|---|
| SL-1 | No composed multi-node DST world; scenarios are single-node | D1, ADR-0380 | GH #401 |
| SL-2 | No automated per-push CI gate: `ci.yml` is `workflow_dispatch` only, so pre-push is the only per-push gate | ADR-0390 | GH #402 |

The 32-seed sensitivity threshold, the 1-in-16 nightly twin sample, the swarm parameters and the approximate budgets are design values approved in D6 to D10, not capacity caps. Scenarios without a spec are listed with their tracking issues (#413) in feature-delta § "Quint trace validation".

## Validation items

| ID | Item | Class | Status | Notes |
|---|---|---|---|---|
| V-1 | madsim feasibility | Contract-shaping (D2) | **Done: DOESN'T-WORK at acceptable cost; own driver kept; closed** | `spike/findings-madsim.md`. The workspace fails to build under `--cfg madsim` in `overdrive-host`; real fd I/O, `block_on`, `spawn_blocking` and non-shimmed crates block it. |
| V-2 | Determinism of real runtime code on a paused `current_thread` runtime | Contract-shaping | **Done: WORKS for the paths reached, one adapter defect found** | `spike/findings-paused-runtime.md`. 100 seeds, twins and three processes: `WorkflowEngine` and `ReconcilerRuntime` with the interest router 0 mismatches on stable tokio; an unbiased `select!` control mismatched 100/100 on stable and 0/100 with `tokio_unstable` and `rng_seed`. Defect: `SimClock::new()` reads `SystemTime::now()` (D3). Consequences: ADR-0380, 0381, 0386. |
| V-3 | Per-seed wall time of the 19 scenarios and the whole-sweep cost | Bound | Open: measured in slice 1 and slice 5 (per-trace Quint cost is measured: V-6) | Sets the 45 s, 2 h, `--twin-every` and `--validate-every` values. |
| V-4 | `tokio` `test-util` compiles in a non-test `overdrive-sim` build and does not reach production binaries | Bound | Open: compile check in slice 1 | `overdrive-sim` is never a production dependency. |
| V-5 | Clearing hooks for persistent fault classes | Bound | Closed by ruling: the clearing hooks are added (three named, plus `clear_scripted_failures` under the same ruling); `step_wall_clock_back` needs none | feature-delta § "Fault vocabulary". |
| V-6 | Composed DST traces of the two spec families validate through Route A: real traces accepted, negative controls rejected at the mutated step, every event-to-action row enabled in the spec, per-chunk cost with chunks of 10 | **Contract-shaping** (falsification changes the mapping tables, the projection or Q4's shape) | **Done: WORKS on guard-respecting planners; DOESN'T-WORK for the existing volume schedule (39/100 and 40/100 accepted) and the existing gateway case (0/30) as written** | `spike/findings-quint-composed.md`. Corrections C1 to C9 and G1 to G6 are folded into the planners and the effect-to-action mapping reference in the findings (rulings R1 to R3). Chunks of 10 cost 4.3 to 6.1 s (volume) and 2.2 to 2.7 s (gateway), 0.22 to 0.61 s per trace; one trace alone 1.1 to 2.9 s. Negative controls rejected at the mutated step. Not shown by the spike (the first DELIVER runs observe them, they do not change a contract): live-holder polls, `VmmSpawnFail`, `LaunchUnavailable`, gateway restart with a retained connection, `Safety` rejecting a trace alone. |
| V-7 | The `cargo dst` alias can carry the cfg and a separate target directory; the metal runner's ordinary grammar accepts the invocation; the default tree's cache is unaffected | **Contract-shaping** (falsification changes the alias and CI shape: ADR-0381) | **Done: WORKS with corrections; the metal grammar refuses every direct form** | `spike/findings-tokio-unstable.md`. `--config build.rustflags` is silently ignored (target rustflags win); `target.'cfg(unix)'.rustflags` works and keeps mold. Its per-invocation use, the separate target dir and `cargo xtask dst` (R4) are superseded by the 2026-12-09 ruling: the same rustflags form is set once in `.cargo/config.toml`. Not measured: a linked, run `dst` (the real crate was only checked). |
| V-8 | Settle rule gives twin-identical gateway traces on stable tokio (the driver settles after every advance and row; unbiased `select!` sites `application.rs:512,1231,2125`, `adapters/gateway.rs:528,1602` do not race) | **Contract-shaping** (falsification changes the driver's timeline semantics, ADR-0380) | **Done: WORKS for the design's trace (status and owner effects); does not remove unbiased-`select!` poll-order randomness, which only `rng_seed` fixes** | `spike/findings-settle.md`. 100 seeds, twins on stable tokio: effects trace 0/100 mismatches with or without settle; strict trace (arm poll order) 85 to 94/100, which is why the digests exclude it. Control (unbiased `select!`, tick then event): 95/100 mismatches without a settle between, 0/100 with; `tokio_unstable` + `rng_seed` 0/100 either way. Primitive `sleep(Duration::from_nanos(1))` (rounds to about 1 ms). Covers ready tasks, wake chains and `spawn_blocking` (100/100); not OS threads (0/100). Consequences: feature-delta § "Timeline semantics" and § "Trace digests", ADR-0380, ADR-0381. |

**No contract-shaping item is open.**

## Architect choices taken under the user's standing instruction ("make the correct choice")

Listed so they can be overruled; none adds scope the feature did not already need.

1. **OQ-5: `transport-partition` removed** from the fault-class vocabulary; the class set is closed and grows by adding an entry, which is not a scope limitation (no issue).
2. **`clear_scripted_failures`** on `SimVmHostState` (empties the three FIFO queues), the clearing counterpart the `vm-host-fault` class needs; same kind as the three hooks the user ruled on.
3. **Settle rule** (feature-delta § "Timeline semantics" rule 2): the driver runs the runtime idle after every advance and row, using `tokio::time::sleep(Duration::from_nanos(1))` (rounds to about 1 ms of paused time) as the barrier. Chosen over a seeded runtime alone because it removes the unbiased-`select!` race instead of seeding it; `rng_seed` stays (every build has the cfg since 2026-12-09). Verification: V-8 (done).
4. **S7 hook renames** (the gossip hooks `lose_pending`, `reorder_pending`, `stall`, `unstall`, `heal_all`, acting on deliveries pending at the call rather than armed budgets, ruled 2026-12-08 review round 2).
5. **Gossip planner rules** (feature-delta § Planner 10, 11): loss and reorder rows are placed right after a write on the same link inside the delay window, with counts bounded by pending writes, and `gossip_delay_ms` drawn from a declared range, so the faults act on something.
6. **Cross-process test shape**: rewrite in place, `CARGO_BIN_EXE_dst`, non-spec scenarios only (revised 2026-12-09: no shared cfg build tree, no slow-timeout override).

## Open — needs user ruling

None. OQ-1 to OQ-4 are resolved by rulings R2, R5, R6 and R7, and OQ-5 by the 2026-12-08 ruling (all in the table above).

## Stale-documentation inventory (D12), by slice

Done in this wave: ADR-0006 amendment; `brief.md` § 7; `testing.md` Quint-exception text (the permission for the `dst` binary target to spawn `quint test`). Rules are not written ahead of code. No metal grammar change is needed: `cargo run -p overdrive-sim --bin dst` is already accepted and the `testing.md` row "`cargo dst ...` (alias) → `cargo run -p overdrive-sim --bin dst -- ...`" stays.

Each slice finds its stale wording with one search, run at the end of the slice and expected empty outside `docs/research`, `docs/feature/dst-seed-exploration` and ADR history:

```
rg -n "turmoil|StdRng|OVERDRIVE_DST_SEED|--nodes|SystemTime::now" CLAUDE.md .claude docs/product crates/overdrive-sim .cargo
```

Not found by that search, named here:

- **Slice 1, new build configuration (ADR-0381):** `.cargo/config.toml` gains `[target.'cfg(unix)'] rustflags = ["--cfg", "tokio_unstable"]` (with a comment naming ADR-0381 and the `RUSTFLAGS` caveat); the root `Cargo.toml` `[workspace.lints.rust]` gains the `unexpected_cfgs` check-cfg entry for `tokio_unstable`; the `dst` binary gets the `#[cfg(not(tokio_unstable))] compile_error!` guard. Confirm in the slice that `cargo xtask bpf-build` output is unchanged (its target, `bpfel-unknown-none`, is not unix).
- **Slice 1:** `testing.md:7` (turmoil); `crates/overdrive-sim/tests/harness_determinism.rs:6` (points at the xtask acceptance path); the `.cargo/config.toml` comment block (`:4`, which lists `dst` among runtime tools, stays true); the `Instant::now()` comments in `exit_event_observable_outcome.rs`, `svid_running_set.rs`, `workload_gc_absent_intent.rs`, `service_map_hydrator.rs:358`; `harness.rs` docs that call the three hosts or the real-time runtime current; the "seeded" doc on `svid_running_set`.
- **Slice 2:** `volume_launch.rs:25-27` ("seed alone", "NOT in `Invariant::ALL`").
- **Slice 4:** `nightly.yml` header (says it runs on schedule); `testing.md` job J (point at the ADR-0390 nightly job, drop the netem wording; edited by the architect or the user, not a crafter).

## Slicing

(1) real time out, seed streams, trace digests, determinism and sensitivity checks, sweep CLI, build contract (ADR-0381), static-check move; (2) typed schedules, corpus, shrink; (3) swarm faults, heal and liveness, new hooks; (4) cadence after measuring; (5) Quint trace validation (after slice 2; its cadence numbers fixed in slice 4). Each slice is driven through `cargo dst`.

## Handoff to DISTILL

- Acceptance obligations: feature-delta § "DISTILL obligations". Cross-component criteria drive the production composition (`Harness` over the real `WorkflowEngine`, `ReconcilerRuntime` and store crates with `Sim*` adapters at the ports).
- Contract tests for external integrations: none (no network service). `quint` is an external tool probed at startup.
- Paradigm: object-oriented. Enforcement: the twin check, sensitivity gate and the compile-time `tokio_unstable` guard; `dst-lint` does not scan `overdrive-sim`.
