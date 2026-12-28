# Seed-driven DST exploration: evolution record

Finalized 2026-12-28. Feature directory (delivery history, kept): `docs/feature/dst-seed-exploration/`.

## Summary

`cargo dst` now explores timelines. One root seed drives the schedule, the faults and the workload of each scenario. A sweep runs many seeds in one invocation from a printed sweep root, a failing seed is shrunk and written as a typed schedule file, and a promoted file becomes a regression scenario that every later sweep replays. Before this feature the harness ran 46 invariants once per invocation, and the design audit found their seeds ignored or constant in most.

What the feature delivered, in the order the delivery phases landed it:

- **Seeded timeline foundation.** Each scenario runs on an own seeded driver over a paused current-thread runtime, with a `SimClock` that starts at a fixed epoch, ChaCha8 seed streams derived by label (schedule, faults, workload, ids), and tokio's runtime RNG seeded from the schedule stream. `turmoil` is removed. The catalogue holds 19 timeline scenarios. 27 checks left it: 24 moved to their owning crates or were deleted, and 3 were folded into scenarios. Every scenario emits an ordered trace with a full and a semantic digest. A twin run checks that one seed gives one trace, and a sensitivity gate over 32 seeds checks that the seed changes the trace.
- **Typed schedule files, corpus and shrink.** `dst --replay <file>` reproduces a failure from its file. A failing schedule is shrunk by greedy row removal before it is written. Promoted files form the corpus that every sweep replays first.
- **Swarm faults, heal and liveness.** Each seed picks its fault classes, a bounded fault phase runs, everything heals, and liveness must hold within a bound. The sim observation gossip router gained loss, reorder and node-stall hooks, and the scan, view-store, gateway and volume scenarios gained fault classes with sim-only clearing hooks.
- **Workflow terminal persistence.** The one production change. The workflow engine publishes the `WorkflowTerminal` row only from a `Terminal` entry that is durable in the journal, and a failed journal append or reload is retried in place with capped backoff instead of reaching the workflow body. The redb journal adapter drops and lazily reopens its database after a retryable failure, an append retry is idempotent by journal length, and `start` claims the instance before it loads the journal. The DST oracle asserts that a reported terminal never changes across an engine restart.
- **Quint trace validation.** The `dst` binary validates the trace of every scenario whose owner already has a Quint spec (the volume launch path and the gateway application owner) against that spec, through generated `run` modules checked by `quint test`. Each covered scenario declares its spec binding and its effect-to-action mapping on its effect vocabulary, and compile-time derives check the declaration. No test spawns `quint`.
- **Cadence.** No DST step runs per push. A scheduled nightly job runs `--seeds 5000 --jobs "$(nproc)" --twin-every 16 --validate-every 1` and replays the corpus in full. The CI `dst` job stays dispatch-only and runs `--seeds 32 --validate-every 1`. Trace validation runs while the sweep runs, bounded by `--jobs`, in chunks of at most 20 runs.

34 steps in 6 phases. The feature is test tooling and has no operator-facing surface. It is driven through its production entry point, the `dst` binary behind `cargo dst`. DES integrity: `des-verify-integrity` reports "All 34 steps have complete DES traces" (2026-12-28).

## Business context

`cargo dst` was the project's deterministic simulation entry point, yet it ran each invariant once per invocation. The audit behind the design found that the seed was ignored or constant in most invariants, so a green run explored one timeline and a second run explored the same one. The platform bets on DST to find ordering, timing and crash defects before a real node does. A harness that does not vary the schedule cannot find them.

The design goal, from `wave-decisions.md`: Overdrive DST explores timelines. One root seed drives schedule, faults and workload. Many seeds run per invocation. A failing seed becomes a regression. The trace of every scenario whose owner already has a Quint spec is validated against it.

No outcome KPI table applies. The feature adds no operator behaviour, and the claims it makes are about the harness. Each is pinned by a test or a recorded run (see Gates).

The workflow terminal persistence change was not part of the original goal. It entered through a DST finding. The design asked whether a workflow's terminal outcome stays the same across a restart after a failed `Terminal` journal append. ADR-0065 and ADR-0066 did not promise it, and the engine could re-drive the body and decide a different status. The user chose to add the promise and change the engine. The premise is stated honestly in `wave-decisions.md`: no workflow is registered in a production deploy today (`WorkflowRegistry::new()` is empty), so the change becomes reachable on the appliance once a first-party workflow ships. It is an engine contract the user ruled on, not a defence of a state a production path produces now.

## Key decisions

D1 to D12 with 6b and 11b were approved by the user on 2026-12-01. Later rulings carry their own dates in the table. Design content, pinned interface contracts and the Lifecycle Gate Ownership section (one gate, terminal publication) are in `feature-delta.md`. The full ruling ledger is in `design/wave-decisions.md`.

| Decision | Record |
|---|---|
| D1, D2, D3: keep the per-scenario world and run it on an own seeded driver over a paused runtime. `turmoil` is removed and madsim is rejected (spike V-1). No real time, sockets or blocking I/O under a timeout. Real I/O is otherwise allowed where it cannot change a seeded outcome | [ADR-0390](../product/architecture/adr-0390-dst-scenarios-run-on-an-own-seeded-timeline-driver-over-a-paused-clock.md) |
| Tokio seeding: `Builder::rng_seed` from the schedule stream, with `tokio_unstable` set workspace-wide in `.cargo/config.toml` and no separate build (ruling 2026-12-09, superseding the earlier "sim builds only" wording) | [ADR-0391](../product/architecture/adr-0391-dst-seeds-the-tokio-runtime-rng-from-the-schedule-stream-and-the-workspace-builds-with-tokio-unstable.md) |
| D4: label-derived ChaCha8 seed streams, drawn at plan time and written into the schedule | [ADR-0392](../product/architecture/adr-0392-dst-randomness-comes-from-label-derived-seed-streams-one-per-scenario-and-purpose.md) |
| D5: the catalogue holds only scenarios with a schedule. Static checks move to their owning crates. Four checks with no real coverage were deleted outright (ruling 2026-12-09) | [ADR-0393](../product/architecture/adr-0393-the-dst-catalogue-holds-only-scenarios-with-a-schedule-and-static-checks-move-to-their-owning-crates.md) |
| D6, D6b: swarm-picked fault classes, bounded fault phase, heal, bounded liveness. Gossip loss, reorder and stall hooks. `transport-partition` left the vocabulary because no scenario property can observe it (2026-12-08) | [ADR-0394](../product/architecture/adr-0394-each-seed-swarm-picks-its-fault-classes-then-heals-everything-and-liveness-must-hold-within-a-bound.md), [ADR-0395](../product/architecture/adr-0395-the-sim-observation-gossip-router-gains-message-loss-reorder-and-node-stall-hooks.md) |
| D7: ordered trace, full and semantic digests, twin check, sensitivity gate | [ADR-0396](../product/architecture/adr-0396-every-scenario-emits-an-ordered-trace-whose-digest-is-twin-checked-and-sweep-checked-for-seed-sensitivity.md) |
| D8: `cargo dst` sweeps seeds from a printed sweep root in parallel. ADR-0006 is amended | [ADR-0397](../product/architecture/adr-0397-cargo-dst-sweeps-seeds-derived-from-a-printed-sweep-root-seed-in-parallel.md) |
| D11, D11b: a failing seed becomes a typed schedule file, shrunk by greedy step removal. A promoted file becomes a regression scenario | [ADR-0398](../product/architecture/adr-0398-a-failing-seed-becomes-a-typed-schedule-file-and-a-promoted-file-becomes-a-regression-scenario.md), [ADR-0399](../product/architecture/adr-0399-a-failing-schedule-is-shrunk-by-greedy-step-removal-before-it-is-written.md) |
| D9, D10 and Decision 13 (2026-12-27): no per-push DST run, a scheduled nightly explores and replays the corpus, and the CI `dst` job runs a bounded sweep on dispatch | [ADR-0400](../product/architecture/adr-0400-no-per-push-dst-run-a-scheduled-nightly-job-explores-and-replays-the-corpus-and-the-ci-dst-job-runs-a-bounded-sweep-on-dispatch.md) |
| Q1 to Q5 (2026-12-08): validate only scenarios whose owner already has a spec, through generated `run` modules, and have the `dst` binary run `quint test` itself while no test ever does. A missing `quint` refuses | [ADR-0401](../product/architecture/adr-0401-dst-traces-of-spec-covered-scenarios-are-validated-against-their-quint-spec-through-generated-runs.md), [ADR-0402](../product/architecture/adr-0402-the-dst-binary-runs-quint-itself-and-no-test-ever-does.md) |
| Q8 to Q10 and phase-05 Decision 5 (2026-12-26 and 2026-12-27): a scenario declares its spec binding and effect-to-action mapping on its effect vocabulary, and compile-time derives check it. The trace modules `vol_trace` and `app_trace` live in files of their own, because Quint imports are not transitive and no re-export form works (spike V-9) | [ADR-0422](../product/architecture/adr-0422-a-spec-covered-scenarios-spec-binding-and-effect-to-action-mapping-are-declared-on-its-effect-vocabulary-and-checked-at-compile-time.md) |
| OQ-6 (user ruling 2026-12-11): a reported workflow terminal never changes, and the row is published only from a durable `Terminal`. ADR-0065 is amended | [ADR-0403](../product/architecture/adr-0403-a-workflow-terminal-row-is-published-only-from-a-terminal-entry-that-is-durable-in-the-journal.md) |
| T1 and T2 (user rulings 2026-12-17): a failed `Terminal` append and every other engine journal append are retried in place with capped backoff (1 s start, x2, 60 s cap, equal jitter) and never given up. The body never sees an infrastructure persistence error. ADR-0065 is amended again | [ADR-0404](../product/architecture/adr-0404-a-failed-journal-append-or-read-is-retried-in-place-and-the-workflow-body-never-observes-an-infrastructure-persistence-error.md) |
| B1 (review finding, 2026-12-17): `start` claims the instance before it loads the journal | [ADR-0405](../product/architecture/adr-0405-start-takes-the-instance-claim-before-it-loads-the-journal.md) |
| Redb recovery (user ruling 2026-12-18, option a): the adapter drops its database after a retryable failure and reopens it lazily. A retried append is idempotent by the length of the reloaded journal. ADR-0066 is amended | [ADR-0406](../product/architecture/adr-0406-the-redb-journal-adapter-recovers-from-a-failed-storage-call-by-dropping-its-database-and-reopening-it-lazily.md), [ADR-0407](../product/architecture/adr-0407-a-retried-journal-append-is-idempotent-by-the-length-of-the-reloaded-journal.md) |
| R-API and R-READ (user approvals 2026-12-18): new public surface `WorkflowEngine::request_shutdown` and one engine-internal `Halted` variant on each of `WorkflowCtxError` and `WorkflowDriveError`. A failed journal reload on re-drive is retried in place. P7-OBS: the shutdown call is one observable stage, `workflow_engine` | feature-delta "Pinned interface surface", ADR-0403, ADR-0404 |
| Real I/O rulings (2026-12-18): "no real I/O" was never the approved rule. Gateway scenarios keep real loopback sockets under five pinned conditions (spike `findings-loopback.md`), and real files stay in the gateway certificate and volume launch paths | feature-delta rule 5 of "Timeline semantics" |
| Decision 12 (2026-12-27): validate chunks concurrently, at most `--jobs` `quint test` processes at once, with at most 20 runs per chunk (was 10), from `spike/findings-quint-chunk-throughput.md` | feature-delta "Cadence" |
| Decisions 15 to 17 (2026-12-27): nightly and CI cadence, and validation that runs while sweeping with no cost reserve. Their deadline clauses were then replaced by Decision 21 | feature-delta "Cadence", "Streaming validation" |
| Decision 19 (2026-12-28, option a): no spike of slow runs per chunk. The 80 to 180 s per volume chunk stays labelled derived | feature-delta "Cadence" |
| Decision 21 (2026-12-28): the nightly sizes exploration by seed count and `--budget` is deleted. N = 5000 is a starting value set in the workflow and kept well inside the 170-minute job timeout. Decisions 18 and 20 were open questions about the wall-clock budget that Decision 21 made moot, and were never adopted | feature-delta "Cadence" |

Formal protocol model: applies to one part only. The workflow terminal publication change carries `specs/quint/workflow-terminal/` with four invariants, eight named runs and one hazard per decision, and verdicts under its `evidence/`. Two additions to existing specs were approved: the gateway `restart_owner` action with its run and hazard (Q8, 40 checks), and the two trace modules, which are typechecked only. Trace validation adds no spec of its own (Q1), and scenarios with no spec are tracked under #413.

Spikes that settled contract-shaping items before the design was accepted, all with findings under `spike/`: V-1 madsim (DOESN'T-WORK at acceptable cost), V-2 determinism of real runtime code on a paused runtime (WORKS, with one sim-adapter defect found and fixed), V-6 composed Quint traces (WORKS on guard-respecting planners), V-7 the `tokio_unstable` build (WORKS with corrections), V-8 the settle rule, V-9 the trace module import (the first shape DOESN'T-WORK, the wrapper shape WORKS), plus the loopback-socket, redb-poison and quint chunk-throughput findings.

## Work completed

Source: `deliver/roadmap.json` (34 steps, phases 01 to 06), the DES log and `git log --grep=dst-seed-exploration`. The Step-Id trailers map commits to steps. Many steps also carry review-fix and DES-log commits, which are not listed here. DESIGN landed in `bfc3b71f3` (2026-12-09 in git, with design revisions later), DISTILL in `16f5b3940`, and the roadmap in `b5b1adf27`. Delivery ran from 2026-12-17 to 2026-12-28.

| Phase | Outcome | Steps and primary commits |
|---|---|---|
| 01 Seeded timeline foundation | Conformance-lint exemption for the `dst` binary. Build contract, fixed-epoch `SimClock`, ChaCha8 entropy. Catalogue split to 19 scenarios. Trace digests, twin diff and sensitivity gate. Seed streams, paused driver and the one-seed walking skeleton. Timeline scenarios for the scan reconcilers and hydrators, workflow and view-store, gateway and volume, with the legacy run path removed. Sweep command surface with twin and sensitivity gates | 01-01 `135a8b885`, 01-02 `551c66e43`, 01-03 `a1842dfd7`, 01-04 `8be0cda23`, 01-05 `8aab72d98`, 01-06 `c8acc3778`, 01-07 `2f3701f84`, 01-08 `878555f9f`, 01-09 `ebc99e312` |
| 02 Typed schedules, corpus, shrink | Strict schedule reading (delivered by 01-08, closed as an approved skip with coverage tests in `adc4f484c`, logged in `998d81768`). `--replay`, failure files and corpus-first sweep. Shrink | 02-01 `998d81768`, 02-02 `4f7f23304`, 02-03 `9e5c92fec` |
| 03 Swarm faults, heal, liveness | Gossip hooks and the cluster swarm. Fault classes and clearing hooks for the scan scenarios, the view-store scenario and the gateway and volume scenarios | 03-01 `7a0e36ad1`, 03-02 `42e55f1b8`, 03-03 `02f71f21a`, 03-04 `063216000` |
| 04 Workflow terminal persistence | Journal error classes and redb drop-and-lazy-reopen. Retry of appends and reloads in place. Retry error event and its budget exclusion. Idempotent retry by length. Claim before load. Terminal row published only from a durable `Terminal`. `request_shutdown`, `Halted` and the `workflow_engine` stage. DST oracle with journal faults, engine restart and terminal stability | 04-01 `b70644390`, 04-02 `b1136d693`, 04-03 `ba362b38b`, 04-04 `9c2977f40`, 04-05 `991a9929a`, 04-06 `534d2804e`, 04-07 `33494875e`, 04-08 `1fb8a4f32` |
| 05 Quint trace validation | Spec trace recording and spec-aware planners. Validation wired into `dst` end to end (mapping, renderer, verdicts, probe, spawn). Trace modules and the gateway `restart_owner` action. Spec runtime types, the derive crate and compile-fail fixtures. Volume vocabulary and binding, gateway vocabulary and `GatewayRows`. The legacy mapping, `Spec` enum and `spec_trace.rs` deleted and the binary moved to `bin/dst`. `testing.md` wording and the stale-reference sweep | 05-01 `4f2fcac41`, 05-02 `c9cae833c`, 05-03 `6baa69a16`, 05-04 `d3c589015`, 05-05 `17053c878`, 05-06 `38ba546ab`, 05-07 `99ff5acda`, 05-08 `f09fbad8d` with `49bd64d0d` and `73c774c09` |
| 06 Cadence and stale documentation | Streaming validation with concurrent 20-run chunks, the CI `dst` job and the nightly cadence. The wall-clock budget deleted and the nightly sized by seed count | 06-01 `967e8621c` (with `9044873e7`), 06-02 `16aa6027d` |

Other commits worth naming:

- Stale DST-harness claims fixed in `7a79b7753`: `docs/product/architecture/brief.md`, `c4-diagrams.md`, `docs/product/vision.md`, `docs/product/journeys/trust-the-sim.yaml`, `docs/product/journeys/author-a-durable-workflow.yaml` and `.claude/rules/testing.md`.
- A retained executed validation run, `8e995815b`, from `deliver/trace-validation-sweep.md`.
- Refactor pass `a6731503f` (folds the `Origin` helpers and drops the duplicated `quint` handle in `Validation`).
- Spike probe deletion `e5b2136e4` (see Finalization record).

### Gates

- Phase-06 full suite of `overdrive-sim` with `integration-tests`: 748 of 748 selected tests passed, with 1 skipped (metal run `ed7e4c5ccc76d977db21c882`). After the seed-count change: 747 passed, 1 skipped (metal run `3865a0d3bb5731b28948b615`).
- Phase-05 full suites of `overdrive-sim`, `overdrive-sim-macros`, `overdrive-gateway` and `xtask` with `integration-tests`: 1398 passed, 2 skipped (metal run `fc85ab1f5a8efedfd01285b7`).
- Workspace clippy `-D warnings` with `integration-tests,kvm-tests`: clean (metal run `03ded1c486b38a25fe3e2545`). Phase-05 clippy run `efacf1d7dbba3949279121ae`.
- `overdrive-sim` doctests: pass (metal run `498d7eae5adf6174a3f937ef`). Phase-05 touched-crate doctests: run `d2ea3fe4eca73a5cf5db3c41`.
- Executed validation sweep on native metal at `73c774c09`: `dst --seeds 16 --validate-every 1` exited 0, 304 scenario runs passed, quint 0.32.0 validated 40 traces and rejected none. The 40 not validated were volume traces whose schedule holds a row the spec has no action for, each reported with that reason (run `b8b87b8678356749d7faf868`, `deliver/trace-validation-sweep.md`).
- Streaming validation measurement (`deliver/streaming-validation-measurement.md`), one run per arm with `--budget 120s --jobs 4 --validate-every 1` on native metal. Before at `6a9b5d4d7` (run `75265013bd5a59fe0032c1c4`): 325 seeds, 817 traces validated, wall clock 211.368 s. After at `b55bff9e9` (run `cef26e0057a98d17f970a4be`): 223 seeds, 540 validated, 197.295 s, with 21 traces reported "budget exhausted". Both arms exited 0. The record claims no improvement: the arms drew different seeds, shared one box with no control for other load, and one run per arm gives no spread. It is kept as history because the budget it measured was deleted.
- Mutation testing is disabled by project policy, so no mutation gate ran.
- Five-lens reviews (adversarial, subtractive, bug hunter, security, performance, all on `sonnet`) ran after phase 05, after phase 06 and after the seed-count change. Records: `deliver/review-phase-05.md` and `deliver/review-phase-06.md` (the second also holds the seed-count review). No blockers remained. Findings applied are listed under Lessons.
- Refactor pass `a6731503f`. The final adversarial review found cosmetic items only.
- EDD verification: none. The feature is test tooling with no operator-facing surface, so no expectation applies.

## Lessons learned and issues encountered

Process deviations, recorded as they happened:

- **Production code was edited before RED was recorded.** Several crafters edited production code before logging RED. It was flagged during the 05-x steps and again at 06-01. The DES log is complete for every step but those entries do not show the order the contract intends.
- **The orchestrator logged phase entries itself for three steps.** For 03-02, 05-03 and 05-08 the executing agent had no shell, so the orchestrator wrote the DES entries. The 05-03 and 05-08 case was raised at `des-verify-integrity` (review finding D8 in `review-phase-05.md`). Several steps also carry identical or batched timestamps (05-03 RED and GREEN share 18:43:02Z, and several GREEN and COMMIT pairs share one second).
- **06-01's pending tests and their activation landed in one commit.** No baseline exists to diff the activation against (finding F11 in `review-phase-06.md`). The adversarial read found no weakened assertion.
- **Several REDs are logged as skipped.** 01-03, 01-06, 03-02, 05-08 and one 06-01 refactor carry `NOT_APPLICABLE` with a reason (a pre-authored test already proven RED by its `should_panic` marker, or a refactor or rule-text step with no test to fail). 02-01 carries an approved skip because the contract was already delivered by 01-08 and the audit found no production gap.
- **Four steps were blocked once and re-run.** 04-02's first GREEN was blocked because 14 other pending `should_panic` tests (04-04 and 04-06) moved their first failure and needed a re-pin by the acceptance designer. 05-05 and 05-06 failed GREEN on pre-authored test code (an unsatisfiable `t_` canary assertion, spec-path literals flagged by conformance-lint, and clippy findings such as `unnecessary_wraps`). 05-07 was blocked because `dst_replay.rs` still read the `SpecTrace` carrier it deletes. Each was fixed by the acceptance designer and re-run to GREEN.

Cadence history, which changed three times:

- A per-push DST run with a time budget was designed, then dropped (Decision 13). The user pushes between every commit, so a blocking pre-push DST step would gate every commit. The deciding precedent was that Antithesis documents nightly runs as the common customer pattern and FoundationDB farms nightly-scale simulation out with seed replay of any failure. Neither blocks a push on simulation. `lefthook.yml` is unchanged.
- The wall-clock budget forced a cost reserve for validation. At `--jobs 4 --budget 120s` a run overran by 63 s, because the reserve priced validation from per-binding constants that depend on the host, its CPU count and the Quint version. A validation deadline then left workers idle in the tail.
- Decision 21 deleted `--budget`. A count explores the same amount on any host, so nights are comparable, and a too-large N fails loudly at the job timeout. The reserve, the deadline, the "budget exhausted" reason, `Limit` and the mandatory-versus-fresh distinction went with it. One consequence worth stating: the nightly's wall time is derived, not measured. The estimate at N = 5000 is 54 to 83 minutes on a 4-vCPU hosted runner and 108 to 167 minutes on a 2-vCPU runner, against a 170-minute job timeout. N = 5000 is a starting value to be set from the first scheduled run's report. A volume chunk of 20 holds about two `CpCrash`-then-`Reclaim` runs on average (37 to 87 s each), so one chunk can take 80 to 180 s or more. That figure is derived from the spike and was not measured on chunks of 20 (Decision 19).

Technical lessons:

- **Test narration and decision labels leaked into code.** Both reviews flagged decision numbers (`Q8`, `Q10`, `Decision 12`) and step ids in code, test comments, `nightly.yml` and a measurement heading. They were replaced with the behaviour or the ADR name (S-5 in phase 05, S-8 in phase 06).
- **A fix round needed a fix round.** The phase-05 fix round found three contract-level errors in its own corrections (FR-1 to FR-3). The derive anchored its repository root at `env!("CARGO_MANIFEST_DIR")`, which bakes an absolute path into the proc-macro artifact and can read another workspace's specs under a shared target directory. The root is now the nearest ancestor holding `specs/quint` of the file that contains the derive. `Stateless` returns `NotValidated` rather than panicking when a binding names an explicit stateless derivation. The create-failure mapping keys on the VMM double's own observation for that launch, so a held-claim refusal stays a charged failure.
- **A shipped test could not fail.** The seed-count review (A-1) found that no test proved the sweep hands each corpus entry's trace to validation, because every caller passed `Validation::off()` and the real corpus is empty. The new test fails (`left: 1, right: 5`, run `6b1402132dc3c114a570c9cc`) when the `offer_file` call is removed.
- **Review found real defects in the harness itself.** Examples: `Composition::restart` hung when its wait for the closed application timed out (B-1), `conclude` labelled any unjudged slot "budget exhausted" (F6), the validation reserve counted traces that spawn nothing (about 5x over-reserved for volume), and the deadline test depended on real seeds and timing (F4, made deterministic).
- **The first measurement had no retained source.** The streaming-validation "before" arm was not run at `6a9b5d4d7` and `summary.json` was not pulled (F1). Both arms were re-run on metal and the record now claims only what it observed. The measurement then showed fewer seeds and fewer validated traces in the after arm, which the record states and does not explain away.
- **`output.log` shows a hang only partly.** A hung `quint test` runs to the job timeout because no per-process timeout exists (B-H1, left as a proposal and not built). The claim that `output.log` shows where it stuck holds only for the seed phase, because Quint verdict lines print after the drain (X-1). The delta and Decision 21 say so.
- **Two reasoned no-obligation rulings.** No test exercises a chunk worker panic, because no production path makes one panic (F5), and the chunk module file leaking on a panic between write and remove has no panic source (B-H2).
- **`turmoil` text survived in two ADRs.** ADR-0004 is amended by ADR-0390 and its turmoil text is marked as the original rationale (finding F10).

## Issues and limitations

The feature resolves no open issue, so none is closed. It relies on these open limitations:

| Item | State |
|---|---|
| [#401](https://github.com/overdrive-sh/overdrive/issues/401) DST: composed multi-node simulation world | Open. Scenarios are single-node (SL-1, pinned in D1 and ADR-0390) |
| [#402](https://github.com/overdrive-sh/overdrive/issues/402) No automated per-push CI gate: `ci.yml` runs on manual dispatch only | Open (SL-2). **Needs a body refresh**: it still describes a DST step under a wall budget in pre-push and a CI job pointed at the same command, which was never built. The shipped shape is the nightly job plus the dispatch-only CI job (ADR-0400) |
| [#413](https://github.com/overdrive-sh/overdrive/issues/413) Quint specs for DST timeline scenarios that have none | Open. Scenarios without a spec run their DST invariants and are not trace-validated |
| [#420](https://github.com/overdrive-sh/overdrive/issues/420) DST: seeded network faults on the gateway path | Open. Gateway scenarios keep real loopback sockets, so partition, loss, delay and reset are not seed-explorable there |
| [#426](https://github.com/overdrive-sh/overdrive/issues/426) Gateway application owner keeps handling Route, key and identity inputs between `close_for_shutdown` and `cancel_all` | Open. Created during this feature (2026-12-27) with user approval. The gateway `restart_owner` window it describes is why the planner refuses rows inside that window |

Properties of the mechanism, not limitations, so they carry no issue: the 32-seed sensitivity threshold, the 1-in-16 nightly twin sample and the planner narrowing to restarts within the spec's bounds (review finding D12).

Known residuals, none of them tracked as a deferral:

- Disk errors (EIO, ENOSPC) are not seed-explorable on the gateway certificate and volume launch paths, because real files stay there. A disk-fault class would be a separate proposal.
- The nightly's wall time at N = 5000 is derived, not measured.
- Not shown by the loopback spike: the ksoftirqd deferral path was not provoked, RPS was not checked, and one kernel (7.0.0-48) was used.

## Documentation

Website documentation and a blog post were committed in `f5b423bfa`:

- `website/content/docs/how-to/run-the-dst-harness.mdx`
- `website/content/docs/concepts/deterministic-simulation-testing.mdx`
- `website/content/docs/concepts/quint-modeling.mdx`
- New post: `website/content/blog/exploring-control-plane-timelines-from-a-seed.mdx`
- Correction to `website/content/blog/deterministic-simulation-testing-at-overdrive.mdx`: it had said every pull request runs `cargo dst`.

Validation: website `bun run typecheck`, `lint`, `build`, `test:blog` and `assert:one-index` all passed (58 pages, 23 blog posts).

Review: an independent documentation reviewer approved on the third round (2026-12-28). The first round required sourcing the Antithesis and FoundationDB claims to their public pages and correcting the earlier post. The second caught a seed-count error in that correction. The review output was conversational, so no review artifact is committed.

## Finalization record

- **EDD verification:** none, for the reason under Gates.
- **Documentation (committed in `f5b423bfa`):** the pages and post listed above.
- **Validation:** website checks as listed above.
- **Reviewer verdict:** approved on the third round, 2026-12-28.
- **Review artifact:** none for the documentation. Code review records are `deliver/review-phase-05.md` and `deliver/review-phase-06.md`.
- **Closed issues:** none. The feature resolves no open issue.
- **DES integrity:** `des-verify-integrity` reports "All 34 steps have complete DES traces" (2026-12-28).
- **Spike probes:** the ten probe directories this feature held under `spike-scratch/` (`dst-*` and `quint-chunk-throughput`) were deleted in `e5b2136e4`, because the implementation they validated has landed. Their findings stay in `docs/feature/dst-seed-exploration/spike/`.
- **Metal cleanup (2026-12-28):** five stale remote checkouts on the test machine whose head was this feature were removed: `22dca077…` (21 GB), `7367f341…` (3.0 GB), `7f6cc661…` (23 GB), `8ad24b65…` (6.2 GB, the streaming-validation measurement's before arm) and `d3dd1f81…` (38 GB). The workspace checkout `22720dee…` (321 GB) was removed at finalization, after this record was committed. No evidence the record needs was left on the box.

## Migrated and permanent artifacts

Phase B is a no-op. Every lasting artifact of this feature already lives in a permanent location, and nothing was copied during finalization.

- ADRs: `docs/product/architecture/adr-0390-*.md` through `adr-0407-*.md` (18 ADRs) and `adr-0422-*.md`. Amended by this feature: ADR-0004 (by ADR-0390), ADR-0006 (by ADR-0397), ADR-0065 and ADR-0066 (by ADR-0403, ADR-0404 and ADR-0406).
- Architecture: `docs/product/architecture/brief.md`, `c4-diagrams.md` and `docs/product/vision.md` (stale DST-harness claims fixed in `7a79b7753`).
- Rules: `.claude/rules/testing.md` (CI topology job J, now `--seeds 5000 --twin-every 16 …`, and the exception that lets a runtime tool such as the `dst` binary spawn `quint` over a recorded trace while tests and conformance drivers still may not).
- Quint: `specs/quint/workflow-terminal/` (new spec with its evidence), the trace modules `specs/quint/node-local-volume/vol_trace.qnt` and `specs/quint/public-ingress-gateway/app_trace.qnt`, and the gateway `restart_owner` action.
- Journeys: `docs/product/journeys/trust-the-sim.yaml` and `docs/product/journeys/author-a-durable-workflow.yaml`, edited in `7a79b7753`.
- Research: `docs/research/testing/formal-verification-and-dst-comprehensive-research.md`.
- Workflows: `.github/workflows/nightly.yml` (the `dst` job, `timeout-minutes: 170`) and `.github/workflows/ci.yml` (dispatch-only `dst` job).
- Website: the pages and post under Documentation.
- Verification: none.

Retained only in delivery history (`docs/feature/dst-seed-exploration/`, not copied): `feature-delta.md` (interface contracts, Lifecycle Gate Ownership, the DISTILL obligations and the scenario list), `design/wave-decisions.md` (the full ruling ledger), `distill/` (`red-classification.md`, `test-scenarios.md`, `upstream-issues.md`), `spike/` (nine findings files), and `deliver/` (`roadmap.json`, the DES execution log, `review-phase-05.md`, `review-phase-06.md`, `trace-validation-sweep.md` and `streaming-validation-measurement.md`).
