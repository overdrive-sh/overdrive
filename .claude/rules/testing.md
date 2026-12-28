# Testing Guidelines

Overdrive tests in four tiers. Each tier catches a class of bug the others
cannot. None of them substitutes for any other.

```
Tier 1  DST in-process            seeded timeline + Sim* traits (§21)
Tier 2  BPF unit tests            BPF_PROG_TEST_RUN            (§22)
Tier 3  Real-kernel integration   QEMU + kernel matrix         (§22)
Tier 4  Verifier + perf gates     verifier-regress, xdp-bench, PREVAIL (§22)
```

---

## Classify external execution before writing it

The fact that a command starts the assembled product does not make it an EDD
expectation. Classify the work by the question it answers and keep the
artifacts separate:

| Artifact | Question | Execution shape | Retention and rerun rule |
|---|---|---|---|
| **EDD verification expectation** | “What did this feature claim, and what did we actually observe when it was delivered?” | One point-in-time capture with one or a small number of deliberately contrasting feature cases. | Retained SHA-pinned evidence; **not** a CI regression test and not meant to be rerun. |
| **E2E / conformance test** | “Does the assembled system continue to satisfy this deterministic contract?” | The smallest repeatable production composition and fixture matrix that proves the contract. | Automated, deterministic, and rerun in the appropriate test lane. |
| **Stress / soak test** | “Does the system preserve a contract through a repeated cohort or fault/load matrix?” | Bounded repeated trials with a deterministic oracle, failure accounting, and cleanup. | Rerunnable test infrastructure; never an expectation capture. |
| **Benchmark** | “How fast, how much, or how variable is this system under a declared profile?” | Repeated samples on a controlled substrate, with warm/cold state, workload/concurrency profile, raw measurements, and statistical method. | Benchmark report/baseline under `benchmarks/`, run with `cargo xtask metal run --benchmark <family>`; distinct from correctness tests and never an expectation. |

**Tests never spawn the `overdrive` binary.** The only artifact that runs the
built CLI directly is a verification expectation whose purpose is to verify
the CLI's own output. Every test tier drives the production composition
in-process through its entry points and ports.

Launching hundreds or thousands of microVMs is never an EDD expectation. If
the purpose is to prove every run satisfies a contract, it is an E2E,
conformance, stress, or soak test. If the purpose is latency, throughput,
resource cost, or a distribution, it is a benchmark. Do not place either in
`verification/expectations/` to avoid the test or benchmark discipline.

**A test belongs with the behaviour it proves, not with the entry point it
starts.** Starting `serve` in-process does not make a test part of
`overdrive-cli`. Ask which production owners the asserted contract spans and
where it is observed; place the test by that answer (§ "Root-level system
conformance").

**`overdrive-cli` tests cover the CLI's own surface only:** argument parsing,
output rendering, and how the CLI maps control-plane answers to its errors.
They run the CLI code against values or a scripted control plane (the
`workload_delete_stream_end.rs` pattern), never against a started server. A
test that starts `serve` in-process is proving server or system behaviour: it
belongs in the owning crate's tests, or in `tests/conformance` when the
contract spans several owners, and it drives the server's public API, not CLI
command handlers. The CLI test files that still start the server are legacy
being moved out under [#428](https://github.com/overdrive-sh/overdrive/issues/428);
do not copy them.

**A mixed test is split, never moved whole.** A test that asserts a
cross-owner correctness contract and also measures a latency or throughput
distribution is two artifacts. The contract goes to `tests/conformance` with
the smallest deterministic case set that proves it. The measurement goes to
the benchmark family (`cargo xtask metal run --benchmark <family>`). Do not
resolve the mix by adding a lane (a `stress` feature, a new profile, a new
nextest group) to hold the slow combined test.

**Size a conformance contract by its distinct paths, not by a cohort.** Repeat
a case only to exercise a distinct path: sequential, concurrent, each profile.
Enough cases to cover each path is enough. If the claim needs a distribution
(a percentile, a rate, a drop fraction over many trials), it is a benchmark
claim and has no place in a test assertion.

**Symptoms during review:**

- a per-crate integration test asserting percentile, latency or throughput
  targets;
- a test that runs hundreds or thousands of trials in a normal test lane;
- a test whose docs call it a benchmark, or a benchmark-shaped assertion in a
  test file;
- a proposal to add a lane or feature to hold a slow test that mixes
  correctness and measurement;
- a test that lives in a crate only because it starts that crate's entry
  point;
- a test under `crates/overdrive-cli/tests` that starts the server, or an
  end-to-end behaviour test that calls CLI command handlers instead of the
  server's public API.

**Precedent:** `native_lifecycle_profiles_meet_stage_targets_without_dropping_trials`
in `overdrive-cli` ran 1,200 real VM launches and asserted P95/P99 stage
targets together with zero dropped trials. The correct shape is two artifacts:
a small fixed-case lifecycle conformance test, and a benchmark family for the
stage latencies.

Tier 4 names the repository's current gated verifier/performance checks; it
does not turn every future benchmark into a per-PR test gate. A new benchmark
needs its own approved methodology and baseline/promotion policy before it can
become a gate.

---

## Testing

**No `.feature` files anywhere.** All acceptance and integration tests are
written directly in Rust using `#[test]` / `#[tokio::test]` functions.
Gherkin-style scenarios may appear as GIVEN/WHEN/THEN blocks in
`docs/feature/{id}/distill/test-scenarios.md` for specification purposes
only — they are never parsed or executed. The crafter translates those
scenarios into Rust integration tests in
`crates/{crate}/tests/acceptance/*.rs` (or `tests/*.rs`). Do NOT
introduce cucumber-rs, pytest-bdd, conftest.py, or any `.feature` file
consumer.

## Root-level system conformance — `tests/conformance`

`tests/conformance` owns recurring contracts for the assembled system when no
single production crate is the natural test owner. Placement is determined by
ownership and observable boundary, not by perceived importance or test size.

Put a test in `tests/conformance` only when all of the following hold:

- the contract crosses two or more production owners or crates;
- the behavior is observed through the exported server handler, started
  in-process, and its public API;
- assigning the test to one crate's integration suite would make that crate
  pretend to own another component's lifecycle or outcome; and
- the test is a recurring regression/conformance contract, not point-in-time
  verification evidence.

Do not put these in `tests/conformance`:

- single-crate behavior or adapter equivalence — keep it in that crate's unit,
  acceptance, or integration suite;
- pure functions, state machines, and input-space properties — keep them in
  unit/proptest or seeded simulation lanes;
- kernel-program-level and hook-attachment proofs — keep them in Tier 2/Tier 3;
- anything that spawns the `overdrive` binary or drives the CLI (see
  § "Classify external execution before writing it");
- EDD expectations — retain those under `verification/expectations/`; or
- stress/capacity measurements and benchmarks — retain those in their declared
  benchmark lane. A conformance test runs a small, fixed, deterministic case
  set, not a statistical cohort (§ "Classify external execution before writing
  it").

The subtree's `CLAUDE.md` defines how conformance tests are composed and
driven. This project-level rule owns only placement and classification.

---

## DISTILL — prove composed system behavior under deliberate failure

DISTILL must specify the behavior of the composed production system, not
merely a collection of independently correct components. For each acceptance
criterion that crosses component or reconciler boundaries, include coverage
through the participating production owners, action dispatch, and state
consumers together. Isolated component tests supplement this evidence; they
do not establish that the composition preserves the contract.

This is a test-design requirement within the existing four tiers, **not a
new tier**. Use Tier 1 simulation for control-plane safety, liveness, and
convergence; retain Tier 3 evidence for actual VM, kernel, and wire effects.
Use the smallest production composition that includes every participant
needed for the behavior, not necessarily the entire deployed system.

Apply hypothesis-driven fault injection: establish a healthy baseline, state
the expected behavior under a specific fault, introduce that fault, and
compare observed behavior during failure and recovery with the contract.
Record the result and preserve discovered defects as automated regressions.
This follows Microsoft's
[Fault Injection Testing guidance](https://microsoft.github.io/code-with-engineering-playbook/automated-testing/fault-injection-testing/),
which includes augmenting existing integration/end-to-end scenarios with
fault injection during development. It does not require production chaos
experiments or a new testing framework.

- **Design to break the contract deliberately.** Alongside a healthy control,
  specify reachable failure and recovery sequences relevant to the criterion:
  rejected effects, failing probes, retries, same-identity restarts, competing
  writes, or reordered observations where the production path permits them.
  Ask which interaction could invalidate another owner's decision. Do not
  stop at checking that one component returned an error or emitted an action.
- **Drive causes, not fabricated consequences.** Submit validated inputs
  through existing production entry points or driving ports; inject faults
  through existing driven ports. Let production author the resulting
  observations, ownership decisions, and derived state. Do not seed the
  disputed terminal state, cache, or backend row merely to manufacture a
  failure that the real owner path cannot reach. Surface a missing testability
  boundary for approval instead of inventing a production API.
- **Assert the system contract across the sequence.** Check safety at relevant
  transitions and bounded eventual progress or convergence as applicable,
  including after retries and subsequent reconciliation ticks. A one-time
  correct write is not proof that the resulting state remains correct when
  another participant runs. Assert observable outcomes at the test boundary;
  internal diagnostics may explain a failure but do not replace that oracle.
- **Make ordering failures reproducible.** Use seeded `overdrive-sim` coverage
  for timing, ordering, concurrency, retry, or convergence behavior; print the
  seed and retain the triggering sequence. Exercise relevant schedule
  variations where supported. One fixed schedule is a regression witness,
  not proof that all interleavings are correct.
- **Make this a DISTILL completeness gate.** Record the contract/invariant,
  production owner path, fault stimulus, outcome oracle, and evidence tier in
  the scenario specification. Cross-boundary criteria covered only by
  isolated tests or happy paths are incomplete. Preserve per-test Contract
  Shape declarations and the existing separation between in-process tests
  and black-box verification expectations.
- **Bound the experiment.** Specify the fault target, duration or event bound,
  recovery observation bound, and restoration/cleanup obligations. Start in
  simulation or an isolated test environment; do not expand a test's affected
  resources or run fault injection against production without explicit
  authorization.

---

## Quint conformance — the DESIGN model is the DISTILL oracle

When a design carries a model-checked Quint specification
(`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint
specification"), DISTILL uses that specification as the oracle for the
protocol's owner. Conformance tests use the
[`quint-connect`](https://github.com/quint-co/quint-connect) crate
(`quint-connect.workspace = true` under `[dev-dependencies]`): Quint generates
traces from `specs/quint/<subsystem>/`, and a Rust driver replays each step
against the implementation and compares state after every step.

- **quint-connect trace replay is the only conformance mechanism.** The spec
  is checked against production only by replaying its traces through a
  quint-connect driver. Spawning the `quint` CLI or REPL from test or
  conformance code to evaluate spec definitions and compare the answers with
  the implementation is forbidden: it checks one definition against one
  hand-chosen input, with no trace, no per-step state comparison and no
  coverage of the protocol's interleavings. A definitions-only (stateless)
  module — pure definitions, no state variables, no `step` — may be imported
  by stateful specs, but it is never itself a conformance target. When the
  behaviour under conformance is real-kernel or production behaviour (a route
  landing, a steering table, a boot sequence), the spec models it as a state
  machine whose actions are the production-reachable configuration
  transitions, and the driver drives the production owner through those
  transitions and reads the resulting kernel or owner state at each step.
- **Trace validation by a runtime tool is not conformance.** A runtime tool
  that is not test code (a binary target such as `dst`, at
  `crates/overdrive-sim/bin/dst/`) may spawn `quint test`
  over runs it generates from the recorded trace of a seeded simulation of a
  production owner, to accept or reject that trace against the owner's spec.
  The exception covers the binary target's own modules only. It never covers a
  `#[test]`, any code nextest runs, a conformance driver, `tests/conformance`,
  or a library module those link; those still may not spawn `quint` or its
  REPL, and quint-connect remains the only conformance mechanism. The runs it
  validates are derived in the library from a spec binding declared on the
  scenario's vocabulary (`#[spec(...)]`, ADR-0422); the library carries action
  names and spec paths, and the spawn stays in the binary target.
- **The driver drives production, not a copy.** Each Quint action maps to a
  call on the production owner through its driving ports, with `Sim*` adapters
  at the driven ports. A driver that re-implements the protocol in test code
  checks the model against itself — reject it as testing theater.
- **Every action handler calls the owner.** Every action the `switch!` maps
  reaches a driving-port call on the production owner. A handler with an empty
  body, `Ok(())`, `todo!()`, or a body that only updates the driver's own maps
  is a rejection: the step advances the model and leaves the implementation
  untouched, so the per-step comparison passes vacuously, or fails for a reason
  unrelated to the implementation. A catch-all `_ => {}` arm is the same defect
  applied to every unmapped action. Let `switch!` fail on an unmapped action,
  or bail with the action name.
- **State projection reads only the owner's pinned accessors.** The driver's
  `State` is projected from the owner's public observation surface: the
  accessors, audit facts, or observation rows the design pins for each
  modelled variable (`.claude/rules/design.md` § "Pin the observable
  projection the conformance driver reads"). `State::from_driver` never reads a
  `Sim*` adapter's internals, never reads the driver's own bookkeeping (a map
  the driver maintains, a counter it increments, a constant it returns), and
  never reaches private fields. A projection built from the driver's own
  records compares the model with the model.

  One exception applies. A `Sim*` adapter may feed the projection when it is
  the authentic arbiter of a driven-port fact that the owner does not hold, and
  the design names it as such (for example the kernel's holder table behind a
  claim port). The read carries an inline justification marker
  (`// conformance-lint: sim-arbiter-ok <reason>`, see below), and a Tier-3
  test proves the real adapter reports the same fact. Without that pairing,
  the conformance test only shows that the owner agrees with the simulator.
- **A pending driver is proven RED; a gated-out driver names what it waits for.**
  Drivers compile under `integration-tests` like every other integration
  test. A driver whose owner API exists but whose activating DELIVER step has
  not landed stays compiled and is marked pending with
  `#[should_panic(expected = "<its semantic RED>")]`, per § "RED acceptance
  scaffolds and activation", so it is proven RED on every run.
  A driver written ahead of the owner's driving port or pinned accessor cannot
  compile, so it cannot be pending that way. Only then may the file be gated
  out with `#![cfg(any())]`, and the gate carries the marker
  `// conformance-lint: pending-owner-api <the missing port or accessor, and the step that adds it>`
  on the line above it. Any other always-false predicate (`#[cfg(any())]` on an
  item, `cfg(not(all()))`, `cfg(false)`), or a `#![cfg(any())]` without the
  marker, is rejected: it turns the file into an empty compilation unit, so
  `cargo check` stays green while the handlers do nothing. Remove the gate in
  the step that lands the port; a gated driver whose port already exists is a
  hollow driver, not a pending one.
- **One spec, one oracle.** Tests reference the spec in place
  (`specs/quint/<subsystem>/…`). Never copy or fork the spec into a crate; a
  divergence between the spec and the test oracle is the drift this lane exists
  to prevent. A behaviour change goes into the spec first (DESIGN), then the
  driver.
- **Both trace modes, in every driver.** Pin each named Quint run that
  encodes one of the design's critical scenarios with
  `#[quint_test(spec = …, main = …, test = "<run>")]`, and run randomized
  simulation traces with `#[quint_run]`, the seed printed on failure, under
  the same reproducibility rules as DST. A driver with only `#[quint_run]` is
  incomplete. A spec whose stateful module declares no named runs is a DESIGN
  gap: route it back to DESIGN (`.claude/rules/design.md` § "Concurrent
  protocols carry a model-checked Quint specification"), never write the
  driver around it.
- **A diverging randomized trace with no production defect is a spec-shape
  finding.** When a `#[quint_run]` trace diverges and the trace is one
  production cannot produce, route it to DESIGN as a mismatch between the
  spec's actions and the owner's units of work (`.claude/rules/design.md`
  § "What the specification contains", item "Actions are the production
  owner's units of work"). Do not patch the spec per seed, and do not add
  driver logic that runs production work outside the step the action names. After a second such round, stop patching and
  rewrite the actions around the owner's execution model.
- **Complementary to `overdrive-sim`, never a substitute.** Conformance shows
  the code follows the modelled protocol along generated traces. Seeded
  simulation still covers the real composition — action dispatch, ports,
  integration, faults and schedules the model abstracts away — and the
  § "DISTILL — prove composed system behavior" requirements still apply.
  Kernel behaviour the model assumes is still proven at Tier 3.
- **Placement and lane.** A conformance driver lives in the production
  owner's crate, as a `#[cfg(all(test, feature = "integration-tests"))]`
  module under that crate's `src/`. There it reaches the owner's real
  constructor and crate-private I/O seam, and it works for a binary-only
  crate. That placement counts as "with the owning crate's tests". It reads
  the owner's public read-only observation accessors pinned in the design.
  Only a conformance test that spans several owners through the exported
  server handler, or a real-kernel landing test, lives in `tests/conformance`
  (§ "Root-level system conformance"). Conformance tests follow § "Integration
  vs unit gating": they spawn the `quint` CLI, so they run under
  `integration-tests` through `cargo xtask lima run --` (the Lima template
  provisions the pinned Quint toolchain).
- **DISTILL completeness.** Every invariant in the spec has at least one
  conformance test path that exercises the modelled actions it constrains, and
  the scenario specification records which spec, run, and invariant each test
  replays.

### Per-driver checklist (DISTILL completeness critic)

For every conformance driver, the completeness critic records a yes for each
item, and cites the line that establishes it:

1. The driver sits in the owning crate's `src/` behind
   `#[cfg(all(test, feature = "integration-tests"))]`, or in
   `tests/conformance` when it spans several owners; its only gate is
   `integration-tests`. No always-false `cfg` appears in the file, except a
   `#![cfg(any())]` carrying the `pending-owner-api` marker while the owner's
   port does not exist yet. A driver whose port exists but which is not yet
   active is marked pending with `#[should_panic(expected = …)]` naming its
   semantic RED.
2. The driver struct holds the production owner, or the production
   composition that contains it, as a field. A driver whose fields are only
   `Sim*` adapters and maps has nothing to drive.
3. Every action in the spec's `step` relation is mapped. Each mapped handler
   calls an owner driving port named in the feature-delta. No handler is
   empty, `Ok(())`, `todo!()`, or bookkeeping-only. There is no silent `_`
   arm.
4. Each `State` field corresponds to a spec variable. `from_driver` reads that
   field through the accessor the design pins for it, and the critic names the
   accessor.
5. `from_driver` reads no `Sim*` adapter, except a marked arbiter read that
   cites its paired Tier-3 test. It reads no driver-maintained map, counter,
   or literal.
6. The spec is referenced in place. Every named run that encodes a critical
   scenario has a `#[quint_test]` naming it, each `#[quint_test]` names a run
   the spec declares, and `#[quint_run]` randomized traces are present.
7. The target spec module is a state machine (it has a `step` relation), not
   a definitions-only module, and nothing in the test evaluates the spec by
   another mechanism: no `quint` CLI or REPL is spawned.

`cargo xtask conformance-lint` checks items 1, 3, 5, 6 and 7 syntactically
over every Rust file under `crates/*/src/**`, `crates/*/bin/**`,
`crates/*/tests/**` and `tests/conformance/**` that mentions quint, and runs in
CI and in pre-push. Only the `dst` binary target's own files,
`crates/overdrive-sim/bin/dst/**`, are exempt, and only from
`quint-cli-oracle` and `spec-without-quint-connect`. Its rules are:

- `always-false-cfg`, `empty-action-handler`, `sim-in-projection` and
  `projection-without-owner-accessor` (items 1, 3 and 5) on every
  quint-connect driver (a `quint_connect` path, `#[quint_run]` or
  `#[quint_test]`);
- `no-quint-test`: a driver with no `#[quint_test]`;
- `unknown-quint-run`: a `#[quint_test]` whose `test` is declared neither by
  its spec nor by a file the spec imports (the spec path resolved against the
  owning crate's manifest directory, as quint-connect resolves it), or whose
  spec does not exist;
- `spec-without-quint-connect`: a file whose code (not its doc comments)
  holds a string literal naming a spec — a `specs/quint/` path or a `.qnt`
  file — without using quint-connect. The value of the `file` key of a
  `#[spec(...)]` attribute (the build-time spec binding of the `SpecEffect`
  derive) is not such a literal and does not fire it; any other literal in the
  attribute still does, and `quint-cli-oracle` has no such exemption;
- `quint-cli-oracle`: `Command::new` with the quint program (directly or
  through a `const`), or a package runner (`npx`, `deno`, …) given a `quint`
  argument.

It cannot judge whether a non-empty handler calls the right port, whether a
method named like an accessor is pinned by the design, or whether the pinned
runs cover every critical scenario. Those judgements belong to the critic.

**Symptoms during review:** `#[cfg(any())] mod pending_…` on a driver, or a
`#![cfg(any())]` with no `pending-owner-api` marker, or with one whose port
already exists; a header comment explaining that the body is "complete against
the pinned shapes" while the handlers are `{}`; an `observe_*` helper on the
driver that returns the driver's own map or a literal `0`; a `Sim*` adapter
field on the driver read inside `from_driver`; a driver struct with no field
for the production owner; `_ => {}` in `switch!`; a driver with `#[quint_run]`
and no `#[quint_test]`, or a header explaining that "the spec defines no Quint
`run` declarations, so there is no named run for `#[quint_test]`"; a test that
spawns `quint` or its REPL to evaluate a spec definition and compares the
answer with production; a conformance test whose spec is a definitions-only
module with no `step`.

---

## Integration vs unit gating

**Tests that touch real infrastructure MUST be gated behind an
`integration-tests` feature on their owning crate.** "Real
infrastructure" means anything outside the in-process pure-Rust
fixture envelope:

- Real filesystem I/O — opening real `redb` / `libSQL` / `sqlite`
  files, writing to `tempfile::TempDir`, mmap'ing on-disk artifacts.
- Real network — binding sockets, contacting localhost services,
  spawning a real Corrosion peer, real Raft transport.
- Real subprocesses — `Command::spawn`, `cargo run`, real Cloud
  Hypervisor, real `wasmtime` outside the in-process API.
- Real consensus / gossip — `RaftStore` with multiple peers, real
  CR-SQLite LWW with multiple sites.
- Heavy property-based suites — proptest invocations whose default
  case count drives the per-test wall-clock past the 60s nextest
  slow-test budget (e.g. 1024 cases × real redb roundtrip).

The default unit/proptest suite covers in-process logic exclusively
— `Sim*` traits, `LocalStore` against a tiny dataset, hand-picked
proptest cases, trybuild compile-fail. Anything heavier moves out of
the default lane.

### Workspace convention — every member declares the feature

**Every workspace member MUST declare `integration-tests = []` in its
`[features]` block, even crates that have no integration tests of
their own.** For crates without integration tests the declaration is a
deliberate no-op; for crates with them it gates the slow lane (see
*Mechanics* below).

Why: `cargo xtask mutants --features integration-tests` (the canonical
mutation invocation; CI passes it on every PR) propagates the bare
feature flag to per-mutant cargo invocations. cargo-mutants v27.0.0
scopes those invocations to `--package <owning-crate>`. Cargo's
feature resolution requires the scoped package to declare the feature
— a non-declaring package in the mutation surface produces
`error: the package 'X' does not contain this feature: integration-tests`
and marks every mutant under it unviable, collapsing the kill-rate
signal to zero. The convention makes the bare flag universally valid.

Enforcement is automated: `xtask::mutants::tests::every_workspace_
member_declares_integration_tests_feature` walks the workspace
`members` list and fails the PR if any member is missing the
declaration. A new crate added without it cannot land.

The narrative behind the convention — and the original failure mode
that motivated it — lives in PR #132's RCA (April 2026).

### Mechanics

Declaration shape, identical for every member:

```toml
[features]
# Workspace-wide convention. Every workspace member declares this
# feature so `cargo {check,test,mutants} --features integration-tests`
# resolves uniformly under per-package scoping. For crates with
# integration tests, this is the gate; for crates without, the
# declaration is a deliberate no-op. See § "Integration vs unit
# gating" above.
integration-tests = []
```

**Layout — integration tests live under `tests/integration/`.** All
integration-shaped tests for a crate go in
`crates/{crate}/tests/integration/<scenario>.rs`, wired through a
single `crates/{crate}/tests/integration.rs` entrypoint:

```
crates/<crate>/tests/
  integration.rs              # entrypoint, gates the whole binary
  integration/
    <scenario_a>.rs           # one file per scenario
    <scenario_b>.rs
```

`tests/integration.rs` carries the feature gate at the top of the
file; the per-scenario modules under `tests/integration/` inherit it
and do not repeat the cfg attribute. **Submodules must be declared
inside an inline `mod integration { … }` block** — Cargo treats each
`tests/*.rs` file as a crate root, so a bare `mod foo;` resolves to
`tests/foo.rs`, not `tests/integration/foo.rs`. The inline wrapper
shifts the lookup base into the subdirectory. This is the same trick
`tests/acceptance.rs` uses today.

```rust
// tests/integration.rs
#![cfg(feature = "integration-tests")]

mod integration {
    mod <scenario_a>;
    mod <scenario_b>;
}
```

```rust
// tests/integration/<scenario_a>.rs
// (no cfg attribute — the entrypoint gates the whole binary)
use proptest::prelude::*;
// ... test code ...
```

The default `cargo nextest run` does not compile the entrypoint, so
the per-scenario files are never reachable. CI runs a dedicated
`integration` job that enables the feature explicitly via
`--features <crate>/integration-tests`. Filter the slow lane with
`-E 'binary(integration)'` so the unit suite is not re-run.

**Why a dedicated subdirectory.** Plain `tests/<scenario>.rs` would
work mechanically, but two adjacent files at `tests/` top level —
one fast-and-default, one slow-and-gated — read the same to a
reviewer and invite accidental ungating. The
`tests/integration/<scenario>.rs` layout makes the lane visible at
file-system level, mirrors the `tests/acceptance/<scenario>.rs`
convention from ADR-0005, and gives the CI filter a single
`binary(integration)` selector that does not need updating per
scenario.

### What stays in the default lane

A test belongs in the default lane only if every one of these holds:

- Runs in well under 60 seconds wall-clock on a developer laptop.
- Performs no real I/O outside of in-memory sim traits.
- Does not depend on subprocess spawning, real network sockets, or
  real consensus / gossip.
- Default proptest case count completes within the wall-clock budget
  above (do NOT lower `PROPTEST_CASES` to dodge the budget — gate the
  test instead).

If a test outgrows the default lane (real infra creeps in, the
proptest grows, etc.), move it under `integration-tests` immediately.
Do not let a slow test sit in the default lane "until it gets fixed."

### What this is NOT

- Not a substitute for any of the four tiers above. Tier 1 (DST) is
  still pure-Rust under sim traits and stays in the default lane.
  Tier 2/3/4 still ship via `cargo xtask {bpf-unit,integration-test
  vm,verifier-regress,xdp-perf}` — those wrappers own their own
  scheduling.
- Not "integration test" in the colloquial Rust sense (`tests/*.rs`).
  Many `tests/*.rs` files are pure unit-shaped and stay in the
  default lane. The gate is about *real infra*, not about file
  location.

---

## Diagnostic history — append-only within a run

Tests, expectation runners, and diagnostic scripts MUST preserve the first
failure's evidence. Append each command result and observed state update to
a log, or write it to a uniquely named file. Retries, teardown, and EXIT
cleanup MUST NOT overwrite, truncate, or replace earlier observations.

- Identify the run, case/allocation, attempt, and phase (including cleanup
  retries). Record timestamps and elapsed time so ordering is recoverable.
- Retain command stdout/stderr and exit status, every sampled state, and
  query errors. Record attempt start and completion separately so an
  interrupted attempt remains visible without an invented completion.
- Preserve the original failure and outcome even when a cleanup retry
  succeeds. A latest-state convenience file may coexist with the history;
  it MUST NOT be the only retained evidence.
- Describe polling records as observations, not a complete history of
  internal state transitions: changes between polls may be missed.
- When changing retry or cleanup capture, use a focused regression that
  fails the first attempt, runs cleanup/retry, and proves the original
  records remain intact alongside the later result.

This governs evidence preservation within a run; retention across separate
runs follows the runner's existing policy.

## Running tests — foreground, always

> **The test runner is `cargo nextest run`. Not `cargo test`.**
>
> `cargo test` is **blocked** by a pre-tool hook
> (`.claude/hooks/block-cargo-test.ts`) outside the one legitimate case:
> `cargo test --doc ...` (nextest cannot execute doctests). Every other
> shape — `cargo test`, `cargo test -p foo`, `cargo test --workspace`,
> `cargo test -- <filter>` — is rejected at the tool-call boundary.
>
> **Rewrite your command before submitting it:**
>
> | ❌ don't | ✅ do |
> |---|---|
> | `cargo test` | `cargo nextest run` |
> | `cargo test -p CRATE` | `cargo nextest run -p CRATE` |
> | `cargo test -p CRATE --lib` | `cargo nextest run -p CRATE --lib` |
> | `cargo test -p CRATE --test acceptance` | `cargo nextest run -p CRATE --test acceptance` |
> | `cargo test --workspace --locked` | `cargo nextest run --workspace --locked` |
> | `cargo test -- <filter>` | `cargo nextest run -E 'test(<filter>)'` |
> | `cargo test -- --nocapture` | `cargo nextest run --no-capture` |
> | `cargo test --features X` | `cargo nextest run --features X` |
>
> The **only** allowed `cargo test` is `cargo test --doc ...` for rustdoc
> examples. Nothing else. If you think you need `cargo test` elsewhere,
> you are wrong — reach for `cargo nextest run` instead.

> **Every `cargo nextest run` must go through Lima.**
>
> `cargo nextest run` is **blocked** by a pre-tool hook
> (`.claude/hooks/block-bare-nextest.ts`) unless it is already
> wrapped in `cargo xtask lima run --`. **`--no-run` is itself
> blocked** (any form, even Lima-wrapped) — it compiles but runs
> nothing, so it cannot gate runtime behaviour.
>
> **Rewrite your command before submitting it:**
>
> | ❌ don't | ✅ do |
> |---|---|
> | `cargo nextest run` | `cargo xtask lima run -- cargo nextest run` |
> | `cargo nextest run -p CRATE` | `cargo xtask lima run -- cargo nextest run -p CRATE` |
> | `cargo nextest run -E 'test(X)'` | `cargo xtask lima run -- cargo nextest run -E 'test(X)'` |
> | `cargo nextest run --workspace` | `cargo xtask lima run -- cargo nextest run --workspace` |
> | `cargo nextest run ... --no-run` (compile-check) | `cargo xtask lima run -- cargo check --all-targets --features integration-tests` |
>
> **Only allowed nextest forms:** `cargo xtask lima run -- cargo
> nextest run ...` or `cargo xtask metal run -- cargo nextest run ...` — routed and actually executing. To
> *compile-check* the test surface without running, use `cargo check
> --all-targets` (Lima-routed on macOS), NOT `--no-run`: a `--no-run`
> "gate" is green even when every fixture refuses at boot (the
> built-in-ca-operator-composition 02-02 cold-boot regression).
>
> See § "Running tests — Lima VM" below for the rationale.

**Run test commands directly. Do not background them.**
`cargo nextest run`, `cargo test --doc`, `cargo dst`,
`cargo xtask bpf-unit`, `cargo xtask integration-test`, and every other
test invocation goes through the `Bash` tool with
`run_in_background: false` (the default). Wait for the command to finish;
read the full output in the tool result.

**Runner: `cargo-nextest`.** The project-wide runner is
[`cargo-nextest`](https://nexte.st). `cargo test` is reserved for
*doctests only* — nextest does not execute them. Every nextest
invocation in CI is paired with a `cargo test --doc` counterpart; in
lefthook, doctests run scoped per-crate at *pre-commit* time (tight
feedback for rustdoc examples), while the nextest suite runs at
pre-push. Profile config lives in `.config/nextest.toml`.

**Quiet output by default.** The `default` profile sets
`status-level = "fail"` and `final-status-level = "fail"` — clean runs
print a one-line summary, failing runs show the failures directly
rather than burying them under dozens of PASS lines. This removes the
usual reason to reach for `| tail -N`, which eats the non-zero exit
code (bash pipelines do not enable `pipefail` per tool call). When
`--no-fail-fast` multi-failure inspection still warrants piping (for
example `cargo nextest run ... --no-fail-fast 2>&1 | grep -E
'^(\s+(PASS|FAIL|SKIP)|Summary|test result)' | tail -30`), the
PostToolUse hook `.claude/hooks/flag-test-failure.ts` scans the
captured output for FAIL markers and nextest summaries reporting
N failed, so exit-code loss cannot silently mask a failure.

- **Do NOT** set `run_in_background: true` on a test command and then
  poll with `tail`, `cat`, `wait`, or sleep loops against the output
  file. Each poll burns a turn, the harness blocks long `sleep`s, and
  you lose the structured output view that the direct tool result
  gives you.
- **Do NOT** redirect test output to a temp file and `tail` it. The
  tool already captures stdout+stderr, and the `default` nextest
  profile only surfaces failures anyway. Piping to `| tail -N`
  in-command is acceptable when you specifically need the tail of a
  `--no-fail-fast` multi-failure inspection — skip it otherwise, since
  the pipe masks the exit code. The PostToolUse failure scanner is the
  backstop when piping is unavoidable, not a licence to pipe by
  default.
- **Prefer running only the affected tests.** Default to
  `cargo nextest run -p <crate>` for the crate you changed, or
  `cargo nextest run -p <crate> -E 'test(<filter>)'` for a specific
  test. A whole-workspace run is the exception — reserve it for the
  final pre-commit check or when a change crosses crate boundaries.
- **Doctests are a separate step.** `cargo test --doc -p <crate>` when
  you touch a rustdoc example; `cargo test --doc --workspace` before
  push. Never rely on nextest to catch a broken doctest.
- **Long-running suites are still foreground.** When a whole-workspace
  run is genuinely warranted, set a `timeout` up to 600000ms (10 min)
  and let it run. Minutes of waiting is cheaper than poll cycles that
  each re-read context.
- **The only exception** is a genuinely concurrent workflow — e.g. you
  need to run the test while also editing unrelated files. Even then,
  prefer to let the test finish first; backgrounding is rarely the
  right tradeoff for a test run.

### Mutation testing is the exception

`cargo mutants` and `cargo xtask mutants` — and only these — are
exempt from the foreground-only rule. A mutation run does a full
build + nextest rerun per mutant; even diff-scoped
(`--in-diff origin/main`) the wall clock exceeds the 10 min Bash tool
cap on this workspace. Running it foreground means it gets SIGKILLed
at the cap, which is both misleading (the run wasn't actually
failing) and destructive (`pkill -f "cargo mutants"` then leaves
mutated source on disk — see the Post-Mutation Safety step in
`nw-mutation-test`).

Rules for mutation specifically:

- **Invoke with `run_in_background: true`.** Capture stdout+stderr to
  a file; the command returns immediately with a shell ID.
- **Wait for exit, don't poll output.** Use the shell ID's completion
  signal. Do not `tail -f` the log file in a loop — each read burns a
  turn and the real signal is "the process exited," not "the log
  looks done."
- **No wall-clock kill.** If the run is taking longer than expected,
  that's information — either the diff scope is wrong, the
  `.cargo/mutants.toml` skip list is incomplete, or the test suite is
  slower than budgeted. Investigate; do not `pkill`.
- **No routine post-run cleanup.** When a mutation run completes
  normally — whether the gate passed, failed, or every mutant
  errored — cargo-mutants restores the working tree itself; the
  source files are unmodified relative to HEAD on exit. Do **not**
  add a routine `git checkout -- crates/` step after the run. The
  destructive-git-ops pre-tool hook blocks the command anyway.
  Interruption (pkill, SIGKILL at the Bash 30-min cap, user cancel)
  is the *only* case where the working tree may be left mutated; the
  recovery procedure for that exceptional case is documented in the
  `nw-mutation-test` skill. Don't preemptively recover from a
  failure mode that hasn't happened.

This exception is narrow. Nextest, `cargo test --doc`, `cargo xtask
dst`, `cargo xtask bpf-unit`, `cargo xtask integration-test vm`,
`cargo verifier-regress`, and `cargo xtask xdp-perf` all stay
foreground.

---

## DELIVER test cadence — the step's tests per step, the full suite per slice

**A DELIVER step runs only its own tests. The full suite runs once per slice,
before that slice's review round.** One run of a crate's full integration
suite on metal takes close to an hour. Running it in every step, and again in
the pre-commit hook, makes a slice of seven steps cost more than ten hours of
waiting, almost all of it re-proving code no step touched.

**Per step:**

1. Run the step's activated tests: confirm each RED before the change and
   GREEN after it.
2. Run `cargo fmt` on the touched crates, and clippy `-D warnings` on them
   with `--all-targets --features integration-tests,kvm-tests`, so their test
   files are linted too. Then run `placement-lint`, `conformance-lint` and
   `dst-lint`. When a wire type changed, also run the openapi check. Skipping
   the hook skips its formatting and linting too, so these are not optional.
3. Commit with the pre-commit hooks skipped, through `des-commit` with
   `LEFTHOOK=0`. Pass the step's owned paths as usual (`development.md`
   § "Committing a focused subset").

**Per slice, before the review round:**

1. Run the full suite of every crate the slice touched with
   `--features integration-tests,kvm-tests --no-fail-fast`. Run the
   activation-check lane as well, so a later-step pending test whose first
   failure moved is caught and retargeted.
2. Run workspace `cargo check` and `clippy -D warnings`
   (`--all-targets --features integration-tests,kvm-tests`), and the doctests
   of the touched crates.
3. Do not start the review round until this run is green. A failure here is
   fixed in the slice: route it to the owning agent, re-run the affected
   lane, then review.

What this trades: a regression introduced by one step surfaces at the end of
its slice rather than in the next step. That is the only cost. The slice
boundary still gates every review and the next slice, and pre-push still runs
the full suite before anything leaves the machine.

**Symptoms during review:**

- a step that runs a crate's whole suite;
- a step commit that waits on the pre-commit hook;
- a slice review round started without a green full-suite run for the slice;
- a slice whose full-suite failure was retargeted or skipped instead of fixed.

---

## RED acceptance scaffolds and activation

The acceptance designer owns every acceptance-test body, including fixtures,
driving-port calls, assertions, state-delta universes, and paired property
tests. A test whose body only calls `panic!("Not yet implemented ...")` is not
an authored acceptance test and must not be handed to DELIVER.

Future roadmap scenarios may stay pending so that DELIVER can execute one
RED → GREEN → COMMIT cycle at a time. A pending test must still be **proven
RED**: it runs in its lane on every run and fails for the reason it asserts.
In Rust, retain the complete executable body and mark it `#[should_panic]`
with an `expected` substring of the failure the body produces today:

```rust
#[test]
#[should_panic(expected = "service map hit did not rewrite the destination")]
fn service_map_hit_returns_xdp_tx_with_rewritten_headers() {
    let before = observe_service_map();
    drive_service_map_hit();
    let after = observe_service_map();
    assert_service_map_hit_delta(before, after);
}
```

**Prefer `#[should_panic]` over `#[ignore]` for pending tests.** An ignored
test never runs, so nothing shows it is RED, or that it still compiles into a
failure for the right reason. A `should_panic` test runs every time: while the
behaviour is missing it passes because the body fails as expected, and once
the behaviour exists the body stops panicking and the test fails, which flags
the pending marker for removal. The `expected` substring is the semantic RED:
it must name the assertion that fails, not a generic placeholder, so a body
that panics for an unrelated reason (a fixture error, a missing setup step)
does not count as RED.

The crafter removes only the pending marker, runs the pre-authored body, and
confirms the semantic RED before changing production code. The crafter must
not write, replace, weaken, or complete the acceptance-test body. A missing
body, fixture, oracle, or testability boundary routes back to the acceptance
designer; it is not implementation work. Do not commit an activated failing
test by itself: RED and GREEN belong to the same roadmap-step delivery cycle,
and the step commit lands only after the acceptance test is GREEN.

Use `#[ignore]` only when the test cannot run in its lane at all, because an
external resource it needs is genuinely missing. Every `#[ignore]` carries a
reason naming that resource.

Production scaffolds are permitted only when their exact API shape is already
authorized by the accepted design. Never introduce a method, type, variant,
trait, or parameter merely to make an acceptance body compile; surface the
design gap instead.

Pre-commit and pre-push hooks run after the step reaches GREEN.


---

## Tests that mutate process-global state (`serial_test`)

Some tests need to mutate state that is shared across the whole
process — most commonly environment variables (`$HOME`,
`$OVERDRIVE_CONFIG_DIR`, `$XDG_DATA_HOME`), the current working
directory, or a global `OnceLock` used by production code. Nextest
runs tests in parallel threads within a single binary by default,
so two tests touching the same env var race and corrupt each other's
fixtures. The fix is serialisation, not coarser locks.

**Use [`serial_test`](https://docs.rs/serial_test) with
`#[serial(env)]`** for every test that mutates a process-global
resource. Dev-dep only, declared once in
`[workspace.dependencies]` and pulled into the consuming crate via
`serial_test.workspace = true`.

```rust
use serial_test::serial;

#[tokio::test]
#[serial(env)]
async fn honours_home_env_var_fallback() {
    let _guard = EnvGuard::scoped(&[("HOME", Some(tmp.path())),
                                    ("OVERDRIVE_CONFIG_DIR", None)]);
    // ... test body — env is exclusive for the duration of this test
}
```

### Rules

- **`#[serial(env)]`, not bare `#[serial]`.** The `(env)` key groups
  env-mutating tests together; other `#[serial(...)]` groups (and
  all un-annotated tests) continue running in parallel. Bare
  `#[serial]` serialises against *every other* `#[serial]` test in
  the process, which is coarser than needed and slower.
- **Always wrap env mutations in an explicit `unsafe { }` block.**
  Rust 2024 + workspace-wide `unsafe_op_in_unsafe_fn = deny` makes
  this mandatory — `std::env::set_var` / `remove_var` / `set_current_dir`
  are `unsafe fn` and the compiler rejects bare calls. Add a
  `// SAFETY:` comment explaining *why* it is safe (typically:
  "`#[serial(env)]` guarantees exclusive access for the duration of
  this test").
- **Save and restore via RAII, never by hand.** Assertion failures
  panic mid-test; leaked env state corrupts subsequent tests in the
  same binary. Use an `EnvGuard`-shaped helper (saves prior values
  in `new()`, restores in `Drop`) rather than manual
  save-mutate-restore, so the restore runs even when the test
  panics. One such helper per crate that needs it; don't scatter
  ad-hoc save-restore dances across test files.
- **Workspace dev-dep.** Declare `serial_test = "3"` (or current
  stable major) under the `# --- Testing ---` block of
  `[workspace.dependencies]` in the root `Cargo.toml`. Consuming
  crates add `serial_test.workspace = true` under
  `[dev-dependencies]`. Never pin a version in a leaf crate per
  `development.md` — Dependencies.
- **Every test that *reads* the mutated resource is still fair
  game.** `#[serial(env)]` only locks out *other `#[serial(env)]`
  tests*. An un-annotated test that reads `$HOME` while an
  annotated test mutates it still races. If a variable is in play,
  every test that touches it gets the annotation — not just the
  writers.

### What NOT to use instead

- **Crate-local `std::sync::Mutex` guard.** Works mechanically, but
  every new env-mutating test must remember to take the lock AND
  remember to save/restore manually — a landmine that produces
  phantom nextest failures the first time a third test lands in the
  same binary without the guard. `serial_test` makes the correct
  pattern declarative; the mutex pattern makes it discretionary.
- **Separate test binary with `threads = 1` via a nextest profile
  override.** Overkill for a concurrency-of-2 constraint; splits
  the `tests/integration/<scenario>.rs` layout without buying
  anything a `#[serial(env)]` annotation doesn't, and costs CI
  minutes on extra binary spin-up.
- **Bare `#[serial]` (no group key).** Serialises against every
  other `#[serial]` test — too coarse; slows unrelated suites.
- **`std::env::set_var` without `unsafe { }`.** Fails to compile on
  Rust 2024. Don't try to silence with `#[allow(unsafe_op_in_unsafe_fn)]`
  — the workspace-wide `deny` is load-bearing for the rest of the
  codebase.

### When it's not the answer

`serial_test` fixes *process-shared* state. It does NOT fix:

- **Shared filesystem paths.** Two tests both writing to
  `/tmp/overdrive-cache` race regardless of env locks. Use
  `tempfile::TempDir` (per-test) instead.
- **Shared port numbers.** Two tests both binding `127.0.0.1:7001`
  race on the OS kernel, not on the process. Bind `127.0.0.1:0`
  and read the assigned port.
- **Shared global state the production code caches.** A `OnceLock`
  populated on first access stays populated for the whole process;
  no test-level lock can reset it. Either inject the state via a
  constructor parameter in production code, or accept that the
  test order matters and gate behind `integration-tests`.

---

## Node-global kernel state requires a catch-all nextest group

`serial_test` and an in-process lock cannot protect node-global kernel state:
nextest launches tests from different binaries in separate processes. This
includes shared nft tables and policy routes, root-cgroup or bpffs
attachments, and production netns/veth resources. A module-specific filter is
easy to leave stale when a new test is added, so it is not a sufficient
isolation boundary.

When any test in an integration binary mutates one of these resources, assign
the **entire package/binary pair** to the existing `host-kernel-shared` group
(`max-threads = 1`) in the nextest profile used by that lane. Narrower
module- or test-level assignments may remain as explanatory documentation, but
they MUST NOT be the only assignment. This deliberately serializes pure tests
in the same binary; the cost is preferable to allowing an unlisted fixture to
erase a sibling's live kernel state.

After changing a group filter, verify the effective profile rather than only
reading the TOML:

```bash
cargo xtask lima run -- cargo nextest show-config test-groups --profile default
cargo xtask lima run -- cargo nextest show-config test-groups --profile ci
```

The `ci` and `mutants` profiles inherit the repository's default overrides;
still inspect each profile that runs the affected binary. A green isolated
test does not discharge this rule: run the smallest multi-binary lane that
shares the kernel resources, because a first failure can leave state that makes
later failures misleading.

---

## Hand-built real-netns fixtures must be route-disjoint from production

A unique namespace or interface name is not enough: the host route selected for a hand-built veth/netns fixture can overlap a retained production route. If both use the same gateway/workload CIDR, the kernel can send the test packet into the production namespace and the failure looks like a missing listener or dead backend.

For every hand-built real-netns fixture:

- Request a named lease with
  `overdrive_testing::cidr_lease::TestCidrLease::acquire(owner)` rather than
  embedding a CIDR literal. The shared fixture allocator draws `/24`s from its
  documented `10.250.0.0/16` pool, which is disjoint from the production
  workload subnet (`WORKLOAD_SUBNET_BASE`, currently `10.99.0.0/16`). Its
  cross-process registry records owner/PID/process-start identity and checks
  live kernel routes before a claim is returned. A lease is released by
  `Drop`; a dead owner with live route residue remains quarantined until the
  route disappears.
- Keep the lease name stable and unique to the topology module. The lease
  handle supplies the host gateway, workload address, and prefix used by the
  topology. Each module therefore owns a distinct CIDR even when a prior
  interrupted run leaves a route behind; do not reuse production
  addresses merely because the test's namespace names differ.
- Keep host-loopback backend addresses and routes disjoint from production
  addresses as well. Record the allocator pool and stable lease name in the
  fixture's module documentation so a later production subnet change cannot
  silently collide.
- Before diagnosing a connection assertion, inspect the exact host routes and
  namespaces (`ip route`, `ip rule`, `ip netns list`). After a panic or
  cancellation, remove only the named fixture resources or restart the test
  VM; do not paper over a collision with connection retries.

---

## Leaked workload cgroups across runs (Lima / Linux integration tests)

Integration tests that exercise the VM workload lifecycle against real
`/sys/fs/cgroup` (anything under `tests/integration/job_lifecycle/`
running on Linux through `cargo xtask lima run --`) create
per-allocation scope directories under
`/sys/fs/cgroup/overdrive.slice/workloads.slice/alloc-<job>-<n>.scope`.

When a test crashes mid-run, gets cancelled by nextest's slow-test
killer, gets SIGKILL'd by the Bash tool's wall-clock cap, or is
interrupted by the user, the `AllocCleanup` `Drop` guard does NOT
run — the cgroup scope and any workload PIDs inside it stay
behind in the Lima VM until something explicitly removes them.

### Why this matters

The VM driver creates a fresh scope directory per allocation.
When a stale `alloc-<job>-0.scope` already exists from a prior run,
the next test in that file (Phase 1 `submit_to_running`,
`crash_recovery`, `stop_to_terminated`) hits `EEXIST` on the mkdir
and fails — typically as a fast assertion failure ("alloc must reach
Running before crash"), but sometimes as a 120 s timeout when the
already-running stale `/bin/sleep 3600` still owns the PID the test
expects to control.

The failure looks like a regression in the test under audit; it
isn't. It's leftover state from whatever ran (or crashed) before.

### Detection — the canonical one-liner

```bash
cargo xtask lima run -- bash -lc \
  'pgrep -af "/bin/sleep" | grep -v sudo; echo ---; \
   ls /sys/fs/cgroup/overdrive.slice/workloads.slice/ 2>/dev/null \
   | grep "^alloc-"'
```

Output `alloc-recovery-0.scope`, `alloc-stopper-0.scope`,
`alloc-payments-0.scope`, `alloc-exitobs-0.scope`, etc. is the
smoking gun. A live `/bin/sleep 3600` matching one of those
allocations is the same signal — the workload survived the parent
test process and is still consuming a slot in its stale scope.

### Cleanup — before re-running the affected suite

```bash
cargo xtask lima run -- bash -lc '
  cd /sys/fs/cgroup/overdrive.slice/workloads.slice 2>/dev/null && \
  for d in alloc-*.scope; do
    [ -d "$d" ] && (echo 1 > "$d/cgroup.kill" 2>/dev/null; \
                    rmdir "$d" 2>/dev/null);
  done
  pgrep -af "/bin/sleep 3600" | grep -v sudo | \
    awk "{print \$1}" | xargs -r kill -KILL
'
```

`echo 1 > <scope>/cgroup.kill` is the cgroup v2 mass-kill primitive
— it sends SIGKILL to every PID currently in the scope. The
subsequent `rmdir` reclaims the directory once the scope is empty.
The `pgrep | xargs kill` line catches any `/bin/sleep` that was
already reparented out of the cgroup before the kill landed.

### Prevention — what `AllocCleanup` already does, when it runs

`tests/integration/job_lifecycle/cleanup.rs::AllocCleanup` is a
`Drop` guard. As long as the test process exits via the normal
unwind path (panic OR clean return), the guard fires `cgroup.kill`
on every scope the test created. That handles the common case.

The guard does NOT fire when the test process itself dies
abnormally — SIGKILL from nextest's `slow-timeout` (default 60 s
test, 120 s leak), SIGKILL from the Bash tool's wall-clock cap,
SIGINT from the user. After any such event, expect leftover state.

### Don't paper over it

If a previously-passing integration test starts failing or timing
out, **run the detection one-liner before assuming the recent
changes broke the test**. The fix is to clean the VM, not to add
defensive `mkdir -p`-style retries to the VM driver (production must
NOT silently reuse a pre-existing scope — that would cross
allocation boundaries).

---

## Tier 1 — Deterministic Simulation Testing

### Nondeterminism must be injectable

Every source of nondeterminism in core logic is behind a trait. No exceptions:

| Trait | Real | Sim |
|---|---|---|
| `Clock` | `SystemClock` | `SimClock` (ticked by the timeline driver) |
| `Transport` | `TcpTransport` | `SimTransport` (in-process router) |
| `Entropy` | `OsEntropy` | `SimEntropy` (seeded ChaCha8) |
| `Dataplane` | `EbpfDataplane` | `SimDataplane` (HashMap) |
| `Driver` | `CloudHypervisorDriver` etc. | `SimDriver` |
| `IntentStore` | `LocalStore` / `RaftStore` | `LocalStore` |
| `ObservationStore` | `CorrosionStore` | `SimObservationStore` (in-memory LWW) |
| `Llm` | `RigLlm` | `SimLlm` (transcript replay) |

Rules:

- **Never call `Instant::now()`, `SystemTime::now()`, `Duration::from_secs` +
  `tokio::time::sleep`, `rand::random()`, `rand::thread_rng()`, or
  `std::thread::sleep` in core logic crates.** These are allowed only in
  wiring crates where the real implementations of the traits live.
- **Never spawn raw `TcpStream`, `TcpListener`, or `tokio::net::*` in core
  logic.** Go through `Transport`.
- **Never call the kernel or `aya-rs` directly from control-plane logic.**
  Go through `Dataplane`.
- A lint / grep CI gate enforces the above at the crate boundary. If the
  gate flags your code, the fix is a new method on the trait, not a
  bypass.

### Real I/O is allowed in DST when it cannot change a seeded outcome

DST requires that one seed always produces the same trajectory. It does not
require that a scenario avoid real I/O. A scenario may use real I/O (files,
a real `redb` store, a real kernel object) whenever that I/O cannot change
the outcome of a seeded run. "No real I/O" is not a DST rule. Do not write it
into a design or a review finding, and do not add a sim port or a production
abstraction to remove I/O that already meets the test below.

**The test.** For each real I/O a scenario performs, ask: can the order,
timing or result of this operation differ between two runs of the same seed,
in a way the scenario observes? If not, the I/O is allowed. If it can, the
I/O moves behind an injected port, or the scenario is restructured so the
difference cannot reach what it observes.

I/O fails the test in these cases:

- **Wall-clock or OS entropy** enters the scenario (`Instant::now()`,
  `SystemTime::now()`, `OsEntropy`). It differs every run.
- **A timeout or a timer races I/O whose completion the runtime cannot see.**
  On a paused clock the runtime advances to the next timer when it believes
  no task can make progress. A timeout wrapped around real blocking I/O then
  fires immediately: the verdict is wrong, not merely divergent.
- **Several real operations complete in an order the seed does not control,**
  and the scenario observes that order. Examples: concurrent completions on
  a multi-thread blocking pool, or a directory listing in filesystem order.
- **Run-specific values** reach a trace or an assertion: temporary directory
  names, process ids, ports chosen by the OS.

I/O passes the test when the runtime observes its completion and the result
is the same every run. Blocking-pool work (`spawn_blocking`, `tokio::fs`) is
the common case: an in-flight blocking task holds the paused clock, so it
completes before time moves. Keep such I/O deterministic by running one
blocking thread where completion order is observable, by keeping
run-specific values out of traces, and by sorting anything listed before it
is traced.

**Decide the doubtful cases by evidence, never by category.** Whether a
given mechanism (for example a loopback socket) can race the clock is a
property of the kernel and the runtime. Settle it by reading the code path in
`vendors/linux` and the runtime source, and by a twin-check spike (the same
seed run many times, mismatches counted). Do not settle it by asserting that
"real sockets" or "real files" are nondeterministic.

**Symptoms during review:**

- a design or finding that cites "no real I/O" as a DST rule;
- a new port, sim adapter or production abstraction whose only purpose is to
  remove I/O that cannot change a seeded outcome;
- a real-I/O scenario rejected without naming which of the failure cases
  above applies;
- the opposite error: a timeout around real blocking I/O on a paused clock,
  or a temporary path in a trace, accepted because "real I/O is allowed".

### What to write as DST

Every control-plane behaviour whose correctness depends on ordering, timing,
concurrency, or partition tolerance. If the behaviour is "single node,
single thread, no clock dependency," a plain `#[test]` is fine — DST is the
wrong tool.

Concrete must-haves:

- Leader election under partition, clean crash, clock skew.
- Scheduler placement under concurrent job submission.
- Certificate rotation across leader changes.
- Reconciler convergence after node rejoins.
- Corrosion gossip under peer event-loop stalls (the Fly contagion
  scenario is a *named* scenario, not a hypothetical).
- Investigation agent against seeded `SimLlm` transcripts — deviation in
  tool choice or parameter shape fails the test.

### Properties, not scenarios

Prefer invariants over scripted assertions. Three categories:

```rust
// Safety — nothing bad ever happens
assert_always!("single leader",
    cluster.nodes().filter(|n| n.is_leader()).count() <= 1);

assert_always!("intent never crosses into observation",
    corrosion.tables().all(|t| !t.contains_intent_class()));

// Liveness — good things eventually happen
assert_eventually!("job scheduled",
    submitted_jobs.iter().all(|j| j.has_allocation()));

// Convergence — reconcilers reach desired state
assert_eventually!("desired == actual",
    desired_state == actual_state);
```

Rules:

- Every built-in reconciler ships with ESR specifications (progress +
  stability) expressible as `assert_always!` / `assert_eventually!` pairs.
- A scripted scenario test without an invariant is a smell — ask what the
  scenario is actually defending.

### Seeding and reproducibility

- Every DST test takes a seed. On failure, the harness prints the seed.
- `cargo dst --seed <N>` reproduces bit-for-bit.
- Flaky DST is a bug in the sim layer, never a "just rerun it." Fix or
  file.

### Store composition

Four store modes. Use the narrowest that exercises the behaviour:

- `LocalStore` + `SimObservationStore` — single-node, most tests.
- `RaftStore` + `SimObservationStore` — consensus tests only.
- `LocalStore` + real `CorrosionStore` — cross-region gossip tests (these
  are slower; reserve for the behaviour that requires real CR-SQLite LWW
  semantics).
- `RaftStore` + real `CorrosionStore` — full-stack integration, sparing.

---

## Property-based testing (proptest)

Complements Tier 1. DST catches bugs from concurrency, timing, ordering,
and partition; proptest catches bugs from inputs the author didn't think
of. Neither substitutes for the other.

### Mandatory call sites

- **Newtype roundtrip.** Every newtype's `Display` / `FromStr` / serde
  must round-trip bit-equivalent for every valid input, and every invalid
  input must be rejected by `FromStr` with a structured `ParseError`. See
  `development.md` — Newtype completeness.
- **rkyv roundtrip.** Archive → access → deserialise → equal-to-original
  for every durable type crossing the IntentStore boundary.
- **Snapshot roundtrip.** `IntentStore::export_snapshot` →
  `bootstrap_from` → `export_snapshot` is bit-identical. The
  non-destructive single → HA migration story depends on this.
- **Hash determinism.** Any content hash under `development.md`'s
  "Hashing requires deterministic serialization" rule — N permutations of
  the same logical value must produce one hash.
- **Archive schema-evolution roundtrip.** Every rkyv versioned envelope
  (per `development.md` § "rkyv schema evolution"; ADR-0048) ships a
  per-version golden-bytes fixture in
  `crates/<crate>/tests/schema_evolution/<envelope>.rs`. For each
  historical variant `V_N`, the test:
  1. Constructs the canonical `V_N` payload from hand-pinned fields
     (the inputs that defined that historical shape — never derived
     state).
  2. rkyv-serialises it; the resulting bytes are hex-encoded and
     stored inline in the test source as
     `const FIXTURE_V_N: &str = "..."`.
  3. On every run, hex-decodes `FIXTURE_V_N`, rkyv-deserialises into
     the envelope, calls `into_latest()`, and asserts equality
     against a canonical `Latest` projection.

  The test FAILS when an envelope variant's archived layout changes
  without minting a new version — the structural defense against
  "additive `Option<T>` will be fine" mistakes. Adding `V_N+1` adds
  a new fixture and a new assertion in the same commit; prior
  `FIXTURE_V_N` literals are **never touched** (touching them
  collapses the schema-evolution signal). Layout per crate:

  ```
  crates/<crate>/tests/schema_evolution.rs       # entrypoint
  crates/<crate>/tests/schema_evolution/
      alloc_status_row.rs
      node_health_row.rs
      ...
  ```

  Default lane (no `integration-tests` feature) — pure-Rust in-memory,
  no I/O. Every rkyv envelope MUST have at least one historical-version
  golden fixture; adding a new variant without a corresponding fixture
  pinning the previous version's bytes is a review rejection.

Reach for it elsewhere whenever a pure function's argument space exceeds
a dozen hand-picked cases. If you find yourself enumerating `#[test]`
bodies — "case 1, case 2, case 3, …" — the function wants a proptest
instead.

**Not for** concurrency, partition, or timing — that is Tier 1. Not for
kernel attachment — that is Tier 3.

### Rules

- **Seed printed on failure.** Reproduce with
  `PROPTEST_CASES=1 PROPTEST_REPLAY=<seed> cargo nextest run -E 'test(<name>)'`
  (or `cargo test --doc <name>` if the failing case is a doctest).
- **Shrink before filing.** Never file a bug against a raw failure — let
  proptest minimise the counter-example first. Unshrunk reports hide the
  actual trigger.
- **Flaky proptest is a bug, not reality.** Same discipline as flaky DST:
  fix the generator or the code under test; never "just rerun it."
- **Generators live next to the types they produce.** `SpiffeId` owns its
  `Arbitrary` impl; tests import it. Don't scatter ad-hoc generators
  across crates.
- **CI runs the default case count per PR** (`PROPTEST_CASES=1024`).
  Per-release soaks run higher. Don't lower the default to dodge a slow
  generator — fix the generator.

---

## Compile-fail testing (trybuild)

Complements Tier 1 and proptest. DST perturbs schedules; proptest perturbs
inputs; [`trybuild`](https://docs.rs/trybuild) proves **compile-time
invariants** — that invalid code fails to compile with a predictable
diagnostic. Used sparingly: only when a type-system property is
load-bearing and the failure mode is "someone calls the wrong API with
the wrong type."

### Mandatory call sites

- **Intent vs observation non-substitutability.** `&dyn IntentStore` must
  NOT be usable where `&dyn ObservationStore` is expected, and vice
  versa. Without a compile-fail test, a future refactor could blur the
  two traits and nothing would catch it — the state-layer discipline
  would silently erode. Lives under
  `crates/overdrive-core/tests/compile_fail/`.
- **Typed write surface.** `ObservationStore::write` takes
  `ObservationRow`, not `&[u8]`. Passing an intent-class value (e.g. a
  `JobSpec`) must fail to compile, not at runtime.

Reach for it elsewhere only when the type system IS the invariant. If the
check could be a `#[test]` assertion, prefer the `#[test]`.

### Rules

- **Check in the `.stderr` file** next to each fixture. The failure
  output IS the assertion — flaky diagnostics are a bug in trybuild (pin
  the version) or in your test (simplify the fixture).
- **Pin trybuild exactly** (e.g. `trybuild = "=1.0.101"`). The stderr
  format is sensitive to both rustc and trybuild itself; a floating
  version breaks the check on every upstream release. Update the pin
  deliberately, regenerate the `.stderr` files, review the diff.
- **One invariant per fixture.** A file that fails for two reasons is a
  flaky test — which reason fired is non-deterministic.
- **Not for syntax errors or incidental type mismatches.** Reserve it for
  deliberate type-system properties the project depends on.

---

## Mutation testing (cargo-mutants)

Complements Tier 1 and proptest. DST perturbs **schedules**; proptest
perturbs **inputs**; [`cargo-mutants`](https://mutants.rs) perturbs
**code**. The question each answers is distinct:

- DST: does the logic hold under every interleaving?
- proptest: does the logic hold for every input?
- mutants: do the tests actually assert on the thing that matters?

A passing suite with weak assertions is indistinguishable from a strong
one until mutants finds the blind spots. `cargo-mutants` applies small,
targeted edits — flipping a boolean, swapping `<` for `<=`, replacing a
function body with `Default`, erasing a match arm — and reruns the test
suite per mutation. Outcomes:

- **Caught** — at least one test failed. The mutation was killed.
- **Missed** — every test passed despite the change. Either a test is
  missing, or the existing tests don't assert on the changed behaviour.
- **Timeout / unviable** — investigate; these are not freebies.

### Usage

Mutation testing goes through the `cargo xtask mutants` wrapper, not
`cargo mutants` directly. The wrapper materialises the diff file
cargo-mutants expects, pins `--test-tool=nextest` to match the project
runner, writes `target/xtask/mutants-summary.json`, and implements the
kill-rate gate. Invoking `cargo mutants` directly skips all of that.

**On macOS: every mutation invocation that includes `--features
integration-tests` MUST be prefixed with `cargo xtask lima run --`** —
same Lima requirement that governs `cargo nextest run --features
integration-tests` (see § "Running tests — Lima VM" below).
The integration-tests-gated test surface is
`#[cfg(target_os = "linux")]`; on macOS those tests compile (via
`cargo check`) but the runtime surface is unreachable, so a mutation run
that supposedly uses these tests has a degraded signal that catches
almost nothing — kill rate becomes meaningless. Every example in this
section that shows a `cargo xtask mutants ... --features
integration-tests` invocation runs on macOS as `cargo xtask lima run
-- cargo xtask mutants ... --features integration-tests`. Mutation
runs without `--features integration-tests` (rare; the
"deliberately measuring kill rate without acceptance tests"
escape-hatch example below) MAY run directly on macOS — Lima is only
required when integration tests are participating. CI runs on Linux
and does not need the prefix.

Two modes, mutually exclusive (clap rejects both-or-neither):

```bash
# Per-PR, diff-scoped. Gate: kill rate ≥ 80%. This is the default
# CI invocation. `--features integration-tests` is the canonical
# feature flag — every workspace member declares it (see § "Workspace
# convention" above), so the bare flag resolves uniformly under
# cargo-mutants v27's per-package scoping. The wrapper does not
# auto-add anything; pass it explicitly.
cargo xtask mutants --diff origin/main --features integration-tests

# Nightly / full-corpus. Gate: ≥ 60% absolute floor; drift ≤ -2pp vs.
# mutants-baseline/main/kill_rate.txt is a soft-warn.
cargo xtask mutants --workspace --features integration-tests

# Override the baseline path for --workspace (rare; default is usually
# correct):
cargo xtask mutants --workspace --features integration-tests \
  --baseline mutants-baseline/main/kill_rate.txt
```

**Scope narrowing.** The wrapper exposes cargo-mutants' own `--file`,
`--package`, and `--features` as pass-throughs. These compose with
`--diff` or `--workspace`:

```bash
# Single file in a single package — the canonical TDD-inner-loop
# invocation. The wrapper adds --test-workspace=false automatically
# when --package is set (only that crate's test suite is rerun per
# mutation — large wall-clock win).
cargo xtask mutants --diff origin/main --features integration-tests \
  --package overdrive-control-plane \
  --file crates/overdrive-control-plane/src/handlers.rs

# Whole package, no diff scoping:
cargo xtask mutants --workspace --features integration-tests \
  --package overdrive-core

# Extra features on top of integration-tests:
cargo xtask mutants --diff origin/main \
  --features integration-tests,unstable-foo,bar \
  --package overdrive-control-plane

# Drop integration-tests (rare; deliberately measuring kill rate
# without acceptance tests participating):
cargo xtask mutants --diff origin/main \
  --package overdrive-control-plane

# Opt out of the --test-workspace=false default when mutations in one
# crate can only be killed by tests in another:
cargo xtask mutants --diff origin/main --features integration-tests \
  --package overdrive-control-plane \
  --test-whole-workspace
```

**Per-step vs per-PR scoping.** Running the unscoped
`cargo xtask mutants --diff origin/main --package <crate>` after every
DELIVER step takes 15+ minutes and is the wrong default for the inner
loop — by the end of a multi-step feature you have re-mutated earlier
commits' code dozens of times. Two-tier discipline:

- **Per DELIVER step (inner loop).** Pass `--file` for every file you
  touched in *this* step. Mutates only the lines you just changed; PR-wide
  gate semantics are preserved (still `--diff origin/main`), and
  `--test-workspace=false` keeps the rerun scoped to the package's own
  tests.

  ```bash
  cargo xtask mutants --diff origin/main \
    --package overdrive-store-local \
    --file crates/overdrive-store-local/src/<file-from-this-step>.rs \
    --file crates/overdrive-store-local/src/<another-file>.rs
  ```

- **Once before opening the PR (final check).** Drop the `--file` flags
  and run the full per-package diff. This is the gate CI runs; it must
  pass before merge regardless of how many times the per-step scoped
  runs passed.

  ```bash
  cargo xtask mutants --diff origin/main --package overdrive-store-local
  ```

If a step did not touch any source the mutation gate covers (docs-only,
test-only, schema migration with no logic, generated code), skip the
mutation run for that step entirely — `--file` with no logic source has
nothing to mutate. The final per-PR run still catches anything missed.

**Empty filter intersection is a vacuous pass.** When `--file` (or
`--file` × `--diff`) names paths whose diff lines do not overlap a
mutable mutation operator, cargo-mutants logs `INFO No mutants to filter`
and exits 0 without producing `outcomes.json`. The wrapper treats this
as a vacuous pass — kill rate is undefined, the gate is satisfied, and
`target/xtask/mutants-summary.json` records `total_mutants=0` with
`status="pass"`. If you expected mutants and got zero, double-check
that the file actually changed against the diff base
(`git diff <base> -- <file>`) and that the change includes mutable
operator sites (return values, comparison operators, match arms — not
just whitespace, comments, or rustdoc).

**Why `--features integration-tests` is explicit, not auto-added.**
This repo's acceptance tests live behind `#[cfg(feature =
"integration-tests")]` per §"Integration vs unit gating". Without the
feature enabled, those tests don't compile — which means cargo-mutants
runs the mutation against a build where the tests that would catch it
are absent, and kill rate is silently understated. CI passes the flag
explicitly on every mutants invocation; the wrapper does not auto-add
it. The workspace convention (every member declares
`integration-tests = []`, even no-op crates — see §"Workspace
convention" above) is what makes the bare flag safe under cargo-mutants
v27's per-package scoping. An earlier auto-add scheme tried to emit
per-package qualified `<pkg>/integration-tests` features for crates
that declared them; that scheme broke when v27 scoped per-mutant
builds to `--package <owner>` and cargo refused cross-package
qualifiers — see PR #132's RCA (April 2026).

**Flag confusion to avoid.** `cargo-mutants` itself takes
`--in-diff <FILE>` — a *file path*, not a git ref. The xtask wrapper
takes `--diff <BASE_REF>` — a git ref — and handles the diff
materialisation. Passing `--in-diff` to `cargo xtask mutants` will
fail; passing `--diff` to bare `cargo mutants` will fail. Use the
wrapper with `--diff` and neither mistake comes up.

**Invocation shape.** Mutation is the explicit exception to the
foreground-only rule above (see "Mutation testing is the exception"
at the top of "Running tests"):

- Use `run_in_background: true`. A mutation run over a real diff
  regularly exceeds the 10 min Bash tool cap; foreground execution
  will SIGKILL mid-run.
- Let it finish. The wrapper exits 0 on pass, non-zero on gate
  failure. Do NOT `pkill -f "cargo mutants"` when it seems slow —
  that leaves mutated source on disk and skips
  `target/xtask/mutants-summary.json` generation.
- **No routine post-run `git checkout`.** cargo-mutants restores the
  working tree itself when the run completes (pass OR fail). Adding a
  defensive `git checkout -- crates/` after the run is wrong on two
  counts: it's redundant against the tool's own cleanup, and the
  destructive-git-ops pre-tool hook blocks the command. Only an
  *interrupted* run (pkill, wall-clock kill, user cancel) can leave
  mutated source on disk; if that happens, see the recovery
  procedure in the `nw-mutation-test` skill.

**Reading the output.** The summary file at
`target/xtask/mutants-summary.json` is the structured gate record —
it contains kill rate, caught/missed/timeout/unviable counts, and the
gate verdict. Parse that, not the human-readable stdout. CI reads
the same file for the `GITHUB_STEP_SUMMARY` annotation.

**Installation.** Both `cargo-mutants` and `cargo-nextest` must be on
PATH — the wrapper checks for both up front and bails with an
install hint if either is missing.

### Mandatory targets

Every merge into `main` must meet a **kill rate ≥ 80%** on the code below
(matching the `nw-mutation-test` skill threshold). Missed mutations are
reviewed per-PR, not aggregated across releases.

- **Reconciler logic.** Every `reconcile(desired, actual, db) →
  Vec<Action>` implementation. A missed mutation here means a behaviour
  the suite does not actually defend.
- **Policy verdict compilation.** Regorus input → BPF map bytes. A
  mutation that changes the compiled verdict must fail a test, or the
  "policy enforced" claim is unverified.
- **Newtype `FromStr` and validators.** Every accept/reject branch must
  have at least one test that flips on the mutation. Case-insensitivity,
  canonical form, and structured `ParseError` variants are all mutation
  targets.
- **Hash determinism paths.** The rkyv-archive / JCS canonicalisation
  code per `development.md` — mutations that change the hash output must
  fail a test, otherwise the content-addressed ID story is hollow.
- **Scheduler bin-pack.** Placement decisions and the constraint
  evaluator. Mutations that swap `>` for `>=` in capacity checks are the
  canonical bug shape this catches.
- **`IntentStore::export_snapshot` / `bootstrap_from`.** Single → HA
  migration correctness rides on this code; a missed mutation means the
  roundtrip proptest isn't actually closing the loop.
- **Workflow `run` bodies.** Replay-equivalence depends on each `await`
  point producing the right action. A missed mutation on a `ctx` call
  means the replay harness isn't pinning the trajectory.

### Rules

- **Scoped per PR.** `cargo xtask mutants --diff origin/main` runs
  only mutations that overlap the PR diff. Full-corpus runs are nightly;
  per-PR budget is tight.
- **Skip via the `#[mutants::skip]` attribute or an `exclude_re`
  entry — NOT a comment.** cargo-mutants has exactly three skip
  mechanisms (verified against v27.1.0 and the docs at
  <https://mutants.rs/attrs.html> + <https://mutants.rs/skip.html>):
  the `#[mutants::skip]` attribute (incl. `#[cfg_attr(test,
  mutants::skip)]` and the file-level `#![mutants::skip]`), path
  filtering (`exclude_globs`), and description-regex filtering
  (`exclude_re`). **There is NO comment-based skip — a bare
  `// mutants: skip` line suppresses nothing** (a function carrying
  only that comment, with no attribute and no `exclude_re` entry, is
  still mutated and counted as missed). For a genuinely untestable
  block (panic paths, trivial getters wrapping opaque state, or I/O /
  FFI shims reachable only from integration or Tier-2/3 tests) either
  mark it `#[mutants::skip]` **or** add an `exclude_re` entry to
  `.cargo/mutants.toml` — the latter is this repo's standard mechanism
  (see the existing entries there, which carry the per-exclusion
  justification). Every skip carries a justification (in the
  attribute's adjacent comment or the `exclude_re` block) explaining
  *why*; an unjustified skip is a review rejection. A `// mutants:
  skip` comment may remain as human-facing documentation *alongside*
  the real suppression, but it is never itself the mechanism.
- **Missed mutations are actionable, not aspirational.** A PR that
  introduces a missed mutation either adds a test or documents the
  reason inline. "We'll fix it later" is rejected.
- **Flaky tests break mutation testing.** A test that sometimes fails
  independent of the code under test marks every mutation as "caught" —
  worse than missing them. Fix flaky tests *before* adding them to the
  mutants run.
- **Regression gate on direction, not just level.** Baseline kill rate
  per crate is stored under `mutants-baseline/main/`. A drop > 2
  percentage points fails the PR even if absolute kill rate is still
  ≥ 80% — trend matters.
- **BPF-object-dependent crates work via env override.** cargo-mutants
  copies the source tree into a per-mutant scratch directory but does
  NOT copy `target/`. Crates whose `build.rs` depends on a path
  produced by `cargo xtask bpf-build`
  (`target/xtask/bpf-objects/overdrive_bpf.o`) would otherwise mark
  every mutant unviable. The wrapper sets `OVERDRIVE_BPF_OBJECT` to
  the absolute path of the original tree's BPF object on every
  cargo-mutants invocation; `crates/overdrive-dataplane/build.rs`
  reads the env var first and falls back to the workspace-relative
  path when unset. This affects mutation runs only — regular
  `cargo {check,test,build}` is unchanged. The env-var approach was
  chosen over `--copy-target` (multi-GB copy per mutant) and
  `--in-place` (SIGKILL-mid-run leaves mutated source on disk).
  Future BPF-object-dependent crates (e.g. when Tier 2 / Tier 3 add
  more userspace loaders) should consult the same env var.

### What it's NOT for

- **`unsafe` blocks and `aya-rs` eBPF programs.** Mutations can produce
  code the verifier rejects, masquerading as "caught." Tier 2 and Tier 3
  cover these — do not run mutants against `crates/overdrive-bpf`.
- **Async scheduling logic.** Mutations to `select!` arms or future
  polling interact poorly with timing; DST is the right tool.
- **Generated code.** `#[derive(...)]`, `build.rs` output, proc-macro
  expansions — exclude by path in `.cargo/mutants.toml`.
- **Performance assertions.** A mutation that removes an optimisation
  may still pass correctness tests. Performance regressions are Tier 4's
  job.
- **`cargo dst` / Tier 3 integration.** `cargo-mutants` reruns
  the unit suite per mutation under `--test-tool=nextest` (matches the
  project runner); DST and real-kernel tests are too slow for the
  per-mutation budget and are excluded from the mutants run. Doctests
  are also skipped by nextest and therefore by the mutants pass —
  doctest coverage is verified by the paired `cargo test --doc` step,
  not by mutation testing. This means mutation testing only covers
  code reachable from the unit-level suite — another reason unit-level
  invariants must be strong.

---

## Tier 2 — BPF Unit Tests

### Triptych shape

Each eBPF program ships three companions in `crates/overdrive-bpf/tests/`:

- `PKTGEN` — synthetic packet or syscall context.
- `SETUP` — populates the BPF maps the program reads.
- `CHECK` — drives `BPF_PROG_TEST_RUN` via `aya::Program::test_run()`,
  asserts on output / verdict / map mutations.

### Rules

- **Map state is cleared between sub-tests by default.** Persistent state
  across sub-tests is opt-in via `#[test_chain]` for cases that genuinely
  need staged setup (atomic-swap semantics, etc.). Default-persist was the
  Cilium choice; we chose default-isolate to match idiomatic Rust `#[test]`
  and avoid phantom failures.
- **Only applicable where `BPF_PROG_TEST_RUN` is the right mechanism** —
  XDP, TC. Sockops and BPF LSM move entirely to Tier 3 (the kernel does
  not expose `PROG_TEST_RUN` meaningfully for these).
- **Tier 2 does not prove hook attachment.** It proves program-level
  correctness against curated input. Attachment and invocation are
  Tier 3.

---

## Tier 3 — Real-Kernel Integration

### Kernel matrix

Overdrive ships its own immutable appliance OS and **pins the kernel it
boots** (ADR-0068); it is not an agent that must run on operator-supplied
kernels. The matrix is the one shipped kernel plus a single early-warning
canary, not a range. Every merge runs against:

- Linux 7.0 — **the pinned appliance kernel** (ADR-0068). It carries
  in-kernel TLS 1.3 TX+RX (≥6.0). `CONFIG_NET_HANDSHAKE` is an image
  kernel-configuration requirement, not a version guarantee: it is a hidden
  bool enabled only when `SUNRPC`, `NVME_TARGET_TCP` or `NVME_TCP` is
  (`net/Kconfig:94-97 @ v7.0`), so the image configuration must enable it. This is the merge-blocking Tier-3/Tier-4 signal. Its source is
  vendored at `vendors/linux` (tag `v7.0`); kernel-behaviour claims are read
  and cited there. Real-kernel evidence counts when it ran on a 7.0 kernel.
- `bpf-next` (soft-fail; nightly gate) — early warning for upstream
  verifier / BPF-subsystem changes before a future pin bump adopts them.

Adding a kernel is one line of YAML against `little-vm-helper`. **Dropping
a kernel requires an ADR** — ADR-0068 is the record for collapsing the
former `5.10 / 5.15 / 6.1 / 6.6 / current-LTS` matrix to the pinned-kernel +
bpf-next model. Advancing the pin is a deliberate, tested image change.

### Harness

- CI: `little-vm-helper` (OCI kernel images; same tooling Cilium, Tetragon,
  pwru use).
- Dev laptops: `virtme-ng` (~1s boot from a kernel tree).
- Entry point: `cargo xtask integration-test vm --cache-dir <CACHE_DIR>
  <KERNEL>...` — reuses aya's existing flow, do not fork.
- GitHub Actions runners work with `--qemu-disable-kvm`; self-hosted
  KVM-capable runners optional for latency budget.

### Running tests — Lima VM

All test execution goes through the Lima VM for reproducibility.
VmDriver, control-plane cgroup management, eBPF programs, and every
`#[cfg(target_os = "linux")]` test surface require a real Linux kernel
plus cgroup v2. Running tests directly on the host — even on Linux —
gives a degraded signal: the toolchain may differ, kernel version may
vary, and system state can leak between runs. The Lima VM is the
canonical inner-loop path for all platforms (macOS and Linux).

A pre-tool hook (`.claude/hooks/block-bare-nextest.ts`) enforces this
mechanically: bare `cargo nextest run` is blocked at the tool-call
boundary on all platforms. The hook allows only `cargo xtask lima run`
or `cargo xtask metal run`
(`-- cargo nextest run ...`, routed and actually executing); the
`--no-run` form is **also blocked** (it compiles but runs nothing — use
`cargo check --all-targets` to compile-check).

The same Lima discipline extends to compile-only commands on macOS:
`cargo check` is blocked by `.claude/hooks/block-bare-cargo-check.ts`
and `cargo clippy` by `.claude/hooks/block-bare-clippy.ts` unless
routed through `cargo xtask lima run --` or `cargo xtask metal run --`. The cargo-check hook is a
no-op on Linux — the host already matches the canonical compile
environment — but macOS host rustc resolves
`#[cfg(target_os = "linux")]` items differently and skips Linux-gated
`build.rs` steps, so a green check on the macOS host is not the same
signal as a green check inside Lima. See
`.claude/rules/development.md` § "Compile-checking" for the rationale
applied to `cargo check` specifically.

**Where the VM is defined.** `infra/lima/overdrive-dev.yaml` describes
the project's standard dev VM (the Ubuntu image and kernel it pins,
cgroup v2, KVM, full eBPF + BPF LSM toolchain, `cargo-nextest`,
`cargo-mutants`). The repo is virtiofs-mounted into the guest at the
same path; no rsync, no `git clone` inside the VM.

**An unusable VM is recreated, never waited on.** The VM is disposable.
It holds no state worth preserving: the repo lives on the host through
virtiofs, and the guest `CARGO_TARGET_DIR` (`~/.cargo-target-lima`) is
only a build cache. When the VM is unusable **for any reason**, delete
it and recreate it from the template immediately:

```bash
cargo xtask lima delete && cargo xtask lima up
# equivalent: limactl delete --force overdrive &&
#   limactl start --name overdrive --tty=false infra/lima/overdrive-dev.yaml
```

A recreate takes a few minutes. Waiting costs more and may never end:
a VM in a broken state does not repair itself.

- **Do not wait for it to recover.** Do not poll it, sleep and retry,
  reboot it and hope, run `fsck`, or ask the user whether it has been
  fixed. A read-only root filesystem is the common case. ext4 hit an
  error and remounted `/` read-only (`errors=remount-ro`). It stays
  read-only until the disk is recreated.
- **Treat these as unusable:** `Read-only file system` on a guest
  write; `emergency_ro` in the root mount options (`mount | grep " / "`);
  `limactl shell overdrive` hanging or failing; the instance `Broken`
  or refusing to start in `limactl list`; a guest disk too full to build;
  a toolchain that no longer resolves.
- **Leaked test state is not a broken VM.** Leaked cgroup scopes, XDP
  attachments, netns, or nft tables have their own documented cleanups
  (§ "Leaked workload cgroups across runs" above; `debugging.md`
  § "Leftover XDP attachments across runs"). Run those first. If they do
  not restore a working VM, recreate it.
- **All Conductor workspaces share the one `overdrive` instance.** An
  unusable VM is unusable for every workspace, so recreating it takes
  nothing away from them. Say in your report that you recreated it,
  because a run in progress in another workspace dies with it.
- **The first build after a recreate is cold.** The target cache is
  gone, so rebuild the BPF object (`cargo xtask bpf-build`) before
  anything that compiles `overdrive-dataplane`.

**Symptom during review:** an agent that reports "the Lima VM is
read-only / unavailable, waiting for it to come back" or stops to ask
the user to fix the VM, instead of recreating it.

**Default invocation:**

```bash
limactl shell overdrive bash -lc \
  'cargo nextest run --workspace --features integration-tests'
```

The path inherits from `pwd` on the host because the working tree is
mounted at the same absolute path in the guest. `--features
integration-tests` is mandatory; without it, the Linux-gated tests are
skipped and the run signal is meaningless.

**Cgroup writes need root or delegation.** Tests that exercise the
workload-cgroup path (`overdrive-worker::VmDriver`, the
JobLifecycle convergence loop) `mkdir`
`/sys/fs/cgroup/overdrive.slice/...`. The Lima default user is
unprivileged and lacks delegation for that subtree, so the production
path returns `EACCES` and Pending allocs never reach Running. The
canonical inner-loop shape is:

- **`cargo xtask lima run` (canonical, 1:1 with CI)** — the wrapper
  defaults to running the test process as root inside the VM, the same
  permission surface CI's LVH harness uses. It re-injects `PATH` and
  `CARGO_TARGET_DIR` so cargo and its target dir continue to resolve
  under the `lima` user's home (where rustup is installed):

  ```bash
  cargo xtask lima run -- cargo nextest run --workspace --features integration-tests
  ```

  Equivalent under the hood to:

  ```bash
  limactl shell overdrive bash -lc \
    'sudo -E env "PATH=$PATH" "CARGO_TARGET_DIR=$CARGO_TARGET_DIR" \
     cargo nextest run --workspace --features integration-tests'
  ```

  Pass `--no-sudo` (`cargo xtask lima run --no-sudo -- <cmd>`) to run
  as the unprivileged `lima` user — for non-test commands or when you
  specifically want to observe the EACCES surface without privileged
  delegation. `cargo xtask lima shell` still drops you in as the
  `lima` user; use `sudo -i` inside if you want an interactive root
  shell.

There is no in-binary escape hatch. ADR-0034 removed the
`--allow-no-cgroups` flag (was structurally broken — leaked workloads
in the StopAllocation path — and rendered redundant by the Lima
wrapper above). Tests that exercise the `state: Terminated` shape
against a real workload run via `cargo xtask lima run --`; tests that
want to assert on the control-plane convergence shape with no real
process at all use `SimDriver` per the standard DST convention.

Do not paper over `EACCES` failures by removing the cgroup writes — the
production code path IS the cgroup writes.

**The compile-check gate is necessary, not sufficient.** Every step's
quality gate includes a Lima-routed compile-check (`cargo xtask lima run
-- cargo check --workspace --all-targets --features integration-tests`)
to catch compile errors before shipping. That gate cannot detect
convergence-loop bugs, race conditions, missing match arms behind
`#[cfg(target_os = "linux")]`, permission shape issues, or any runtime
invariant. A green compile-check plus a green Lima *run* is the honest
signal; either alone is not. **`cargo nextest run --no-run` is NOT a
substitute and is blocked at the tool boundary** — it compiles the test
binaries but executes nothing, so a step that wires into `run_server` /
a composition root / a boot path passes a `--no-run` "gate" green even
when every fixture refuses to boot. A step touching a boot path MUST
actually *run* the fixtures under Lima; that is precisely the gap that
let the built-in-ca-operator-composition 02-02 cold-boot regression
land.

**Tier 3 / Tier 4 stays on `cargo xtask integration-test vm` and
`cargo xtask xdp-perf`.** The Lima VM is the macOS dev convenience for
running the per-step integration suite during the inner loop. The
kernel-matrix tier 3 harness still runs on CI via LVH; do not collapse
the two.

**Mutation testing falls under the same rule.** Any `cargo xtask
mutants` invocation that includes `--features integration-tests` runs
through `cargo xtask lima run --` on macOS — see § "Mutation testing
(cargo-mutants)" → "Usage" for the full rationale. Without the prefix
the mutation run uses a degraded test signal (the `#[cfg(target_os =
"linux")]` surface is unreachable) and the kill-rate gate becomes
meaningless. The check is mechanical: does this command pass
`--features integration-tests`? If yes, prefix with `cargo xtask lima
run --`.

### Running tests — native x86_64 bare-metal KVM host (`kvm-tests`)

The Cloud-Hypervisor microVM driver boots **real** microVMs through
hardware-backed `/dev/kvm`. Its authoritative Tier-3 boot surface is the
non-virtualized x86_64 metal host provisioned through
`infra/metal/provision.sh`: real VMX/SVM extensions, a usable `/dev/kvm`, and
**no virtualization layer or nesting**. `kvm-tests` is only the Cargo feature
name (on top of `integration-tests`); it does not authorize nesting. Lima and
other virtualized hosts are compile-only/non-signal. The default lane
(pure-Rust proptest, schema-evolution, `Sim*`-backed unit tests) still runs in
Lima as usual; real-guest scenarios run through `metal run`.

Every run fails closed before collecting evidence unless the substrate probes
pass, and the preflight records which substrate the run saw:

- **Every run:** `uname -m` is `x86_64`; CPU virtualization extensions are
  present; `/dev/kvm` is a character device that can be opened and passes the
  required KVM API/create-VM probe. A missing or failed probe aborts the run.
- **Exclusive runs** (EDD expectation captures, benchmarks, physical
  maintenance) require `systemd-detect-virt` to complete and
  report `none`, with no hypervisor flag, and are recorded `substrate=native`.
  Any virtualization signal refuses the run.
- **Ordinary runs** are also accepted on a virtualized host whose `/dev/kvm`
  passes the API and create-VM probe, and are recorded
  `substrate=virtualized`. An unrecognised or absent execution class is
  treated as exclusive.

**A nested result is iteration signal, never delivery evidence.** A run
recorded `substrate=virtualized` helps a developer iterate on a host without
bare metal; it never discharges an acceptance criterion, an expectation, a
benchmark, or a claim about timing, and it is never cited as proof a feature
works. Delivery evidence requires `substrate=native`; captures, benchmarks
and maintenance run `--exclusive`, which requires a native host. Provisioning
(`infra/metal/provision.sh`) refuses a virtualized host.

**The canonical runner is `cargo xtask metal run --`** — the metal sibling
of `cargo xtask lima run --`. An ordinary Metal run binds its canonical
checkout, transfers that source, and executes under a durable systemd owner
with the root permission surface KVM/cgroups need and cargo on `PATH`.
Independent worktrees take shared physical-maintenance admission and can run
ordinary verification concurrently; a run, sync, or pull for the same
checkout remains exclusive. The `block-bare-nextest` hook allows
`cargo xtask metal run` exactly as it allows `cargo xtask lima run`.

| ❌ don't | ✅ do |
|---|---|
| `ssh <box> '… cargo nextest run …'` | `cargo xtask metal run -- cargo nextest run …` |
| `cargo xtask lima run -- … --features kvm-tests` (virtualized Lima is non-signal) | `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests` |

Ordinary `metal run` accepts a closed command grammar
(`infra/metal/bootstrap.sh`, `validate_ordinary_command`). Anything else
refuses before START with a stable diagnostic and status 64.

| Element | Accepted |
|---|---|
| Prefix | Optional `env` (or `/usr/bin/env`) followed by `KEY=VALUE` words, then a literal `cargo`. Each key appears once. |
| Spike script | `[bash] spike-scratch/<dir>/<name>.sh [ARGS...]`: a repo-relative script inside `spike-scratch/`, with no `..` component, that exists in the checkout. Its arguments are passed through unchecked. |
| `env` keys | `OVERDRIVE_BPF_NATIVE` (value `1` only); `RUST_BACKTRACE`, `RUST_LOG`, `NEXTEST_PROFILE`, `QUINT_SEED`, `QUINT_VERBOSE`, and the `PROPTEST_` keys `CASES`, `DISABLE_FAILURE_PERSISTENCE`, `FORK`, `MAX_DEFAULT_SIZE_RANGE`, `MAX_FLAT_MAP_REGENS`, `MAX_GLOBAL_REJECTS`, `MAX_LOCAL_REJECTS`, `MAX_SHRINK_ITERS`, `MAX_SHRINK_TIME`, `RNG_ALGORITHM`, `RNG_SEED`, `TIMEOUT`, `VERBOSE` (free-form values must be valid UTF-8). Any other key refuses. |
| Cargo subcommand | `build`, `check`, `clippy`, `fmt`; `test` only with `--doc` before any `--`; `nextest run`; `xtask`; `run`. Cargo aliases and `+toolchain` forms are not subcommands and refuse. |
| `xtask` subcommand | `guest-kit-prepare`, `bpf-build`, `bpf-clippy`, `bpf-unit`, `kmod-build`, `dst-lint`, `cloexec-lint`, `conformance-lint`, `placement-lint`, `yaml-free-cli`, `quint`, `mutants` |
| `run` package and bin | `-p/--package` and `--bin` must name exactly `overdrive-sim`/`dst` or `overdrive-control-plane`/`openapi`. |
| Refused flags (before `--`) | `--config`, `--config-file`, `--tool-config-file`, `--user-config-file`, `--debugger`, `--tracer`: `execution_override_refused`. `--archive-file`, `--archive-format`, `--extract-to`, `--extract-overwrite`, `--persist-extract-tempdir`, `--cargo-metadata`, `--binaries-metadata`, `--workspace-remap`, `--target-dir-remap`, `--build-dir-remap`: `artifact_scope_mismatch`. A `--manifest-path` or `--target-dir` that resolves outside the bound checkout and the run's scratch directory: `artifact_scope_mismatch`. |
| `nextest run` extra check | `.config/nextest.toml` must still carry the Metal wrapper, `target-runner = "within-wrapper"` and `run-wrapper = "metal"`, and no `.cargo/config*` may set a `runner`; otherwise `execution_override_refused`. |

Status-64 runner diagnostics: `unsupported_ordinary_command`,
`execution_override_refused`, `artifact_scope_mismatch`, `invalid_mode`
(`--exclusive` without `--run`, or combined with another mode),
`checkout_identity_invalid`, `remote_subdir_invalid`, `invalid_run_id`,
`benchmark_family_invalid` (a `--benchmark` family outside
`^[a-z][a-z0-9-]{0,62}$`), `benchmark_spike_invalid` (a `--spike` name outside
`^[a-z0-9][a-z0-9-]{0,62}$`, or no `spike-scratch/<name>/Cargo.toml`).
`invalid_mode` also covers `--spike` without `--benchmark`, `--exclusive`
beside `--benchmark`, and a trailing command after `--benchmark`.

**The benchmark form** is `cargo xtask metal run --benchmark <family> [--spike
<name>]`. It takes no command: the runner builds the one closed command itself,
`cargo bench -p overdrive-bench-families --bench benchmarks -- run --family
<family> --results-root <checkout>/benchmarks/results`, or with `--spike`,
`cargo bench --manifest-path spike-scratch/<name>/Cargo.toml --bench benchmarks
-- run --family <family> --results-root <checkout>/spike-scratch/<name>/results`.
It always runs under exclusive admission (class `exclusive`). Pull its record
and report back with `cargo xtask metal pull <result dir>`.

An ordinary run does **not** accept `cargo xtask integration-test`,
`verifier-regress`, `xdp-perf`, `dev-setup`, `ci`, `lima`, `hooks`, `mcp`,
`kmod-load`, `cargo test` without `--doc`, a script path outside `spike-scratch/`, `bash -c`, or a shell
chain. Where an allowed equivalent exists, use it:

| Not accepted | Ordinary form |
|---|---|
| `cargo dst ...` (alias) | `cargo run -p overdrive-sim --bin dst -- ...` |
| `cargo openapi-gen` / `openapi-check` (aliases) | `cargo run -p overdrive-control-plane --bin openapi -- generate` / `check` |
| `cargo test` (non-doc) | `cargo nextest run ...` |
| `cargo xtask kmod-load` | `cargo xtask metal run --exclusive -- cargo xtask kmod-load` |

`cargo xtask integration-test vm`, `verifier-regress`, `xdp-perf`, `dev-setup`
and `ci` have no ordinary form; they are CI (LVH) or Lima commands, not Metal
ordinary commands. `cargo xtask metal run --exclusive -- COMMAND` retains
arbitrary privileged maintenance with exclusive physical-maintenance ownership;
`metal shell` and provisioning remain exclusive too.

**No test is ever run with `--exclusive`.** Exclusive mode is for physical
maintenance only (module load, provisioning). A test that cannot run beside a
concurrent ordinary run from another worktree is a defect in the runner's
placement, not a reason to serialise the host: the isolation belongs in the
namespaces the wrapper gives the test body, never in a lock. Benchmarks (the
benchmark form above) are exempt beside expectation captures: a benchmark is
not a test, and its numbers are only comparable on a host nothing else is
loading.

**Native-metal expectation captures run with `--exclusive`.** An EDD
expectation capture (`.claude/rules/verification.md`) drives the built product
on the host's own network and kernel state, and its entry point is a runner
script, which is not `cargo` and is outside the ordinary grammar. A capture is
not a test, so the rule above does not cover it:

```bash
cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh <ID>
```

Under `--exclusive` the command is not validated and no nextest wrapper
applies. The remote command is `cd <checkout> && sudo -n env "HOME=$HOME"
"PATH=$PATH" <run context> COMMAND...` run from a login shell (`--no-sudo`
drops the `sudo -n env`). The local process environment does not cross ssh:
only `OVERDRIVE_METAL_KERNEL` and `OVERDRIVE_METAL_ROOTFS` are forwarded, so
every other variable the capture needs goes in as `env KEY=VALUE` words in the
command, with paths that exist on the box.

A `native-launcher` test body runs on the host (see § "Test placement" for when
that is justified). When it boots `serve` in-process, `serve` owns node-global
state: it reclaims the VM cgroup scopes and run directories it does
not supervise and sweeps the shared nft table. The wrapper therefore runs such a
body in its own node view, so the appliance's one-serve-per-node behaviour is
exercised unchanged and no other run's state is visible to reclamation:

| Node-global state | Per-run isolation |
|---|---|
| nft tables, routes, rules, links, loopback and gateway listeners, DNS binds | private network namespace |
| vsock CIDs | the namespace is in vsock `local` mode, so a CID is unique per namespace (`vhost_vsock_get` / `vsock_net_check_mode`, `drivers/vhost/vsock.c`, `include/net/af_vsock.h` @ v7.0) |
| `overdrive.slice` (reclamation scope), workload scopes | cgroup namespace rooted at a per-run cgroup, with its own cgroup2 mount over `/sys/fs/cgroup` (`cgroup_do_get_tree`, `kernel/cgroup/cgroup.c` @ v7.0); the node's `overdrive.slice/workloads.slice` is pre-created with controllers delegated, as on a node that has run before |
| bpffs pins (`/sys/fs/bpf/overdrive`) | own bpffs mount; each bpffs mount is its own instance (`get_tree_nodev`, `kernel/bpf/inode.c` @ v7.0) |
| VM run directories (`/run/overdrive`), named netns (`/run/netns`) | private mount namespace with a tmpfs over each |
| `ovd_fwd` module state | held per open context, not in a node-wide registry |

The per-run cgroup lives under `/sys/fs/cgroup/overdrive-metal-runs/` and is
killed and removed when the wrapper's child exits; a run whose wrapper was
killed is reclaimed by the next wrapper. `/sys/class/net` still shows the host
network namespace (a fresh sysfs mount for the run's namespace is not part of
the isolation), so a test observes its own links through netlink, not sysfs.

BPF object ids are kernel-global: no namespace hides another run's loaded maps
or programs from `bpftool`. A test oracle that enumerates loaded objects by name
(`bpftool map show`) sees concurrent runs' objects; it selects its own through a
handle the run holds (a pinned path in the run's bpffs, or the map ids behind its
own `/proc/self/fd` entries).

On ordinary Metal runs, the checked-in Nextest wrapper
(`infra/metal/test-wrapper.sh`) is mandatory for every profile. It executes the
actual selected test ELF and preserves its libtest arguments, Nextest helper
executables, declared environment, attempt number, and result. Placement
decides the isolation each body gets:

- `host-pure` keeps the original runner chain, with no namespace.
- `native-launcher` bodies get the full node view in the table above: a
  network namespace in vsock `local` mode (loopback up), a private mount
  namespace with its own bpffs and tmpfs over `/run/overdrive` and
  `/run/netns`, and a cgroup namespace rooted at a per-run cgroup with its own
  cgroup2 mount.
- Guest placements run the test's host half in a network namespace in
  vsock `local` mode only (no mount or cgroup namespace); that half boots a
  fresh guest of the declared group for each attempt and runs the one selected
  test inside it.

A test no placement record places refuses before the test body.
`cargo xtask guest-kit-prepare` incrementally prepares the guest kit's
artifacts; a guest test whose artifact is absent fails naming its path, and
nothing builds it on demand.

#### Test placement

A test declares where it runs on itself, and the declaration is written into the
test binary. There is no placement table and no name-keyed lookup; the wrapper
reads the records of the binary it is asked to run.

| Declaration | Where it goes | Places |
|---|---|---|
| `#[overdrive_test(host_pure)]` | a test function | that test, on the original runner chain |
| `#[overdrive_test(native_launcher)]` | a test function | that test, in the full node view (network, mount and cgroup namespaces; own bpffs; per-run cgroup) |
| `#[overdrive_test(guest = "<group>"[, profile = "<profile>"])]` | a test function | that test, in a fresh guest of the group (and profile) |
| `#[overdrive_test(lane_operator = "<fixture>")]` | a test function | that test, as the in-guest cell of the first-level fixture `integration::in_guest_lane::<name>`, operator side |
| `#[overdrive_test(lane_owner = "<fixture>", host = <path::to::script>)]` | a test function | that test, as the in-guest cell of the fixture, owner side; `host` names the one host-side script (`OwnerHostScript`) that drives the cell, and the fixture calls the same function |
| `#[overdrive_test]` (no argument) | a test function inside a module that holds `shared_guest!(guest = "<group>"[, profile = "<profile>"])` | that test, in the one guest the tests of the module share |
| `placement!(host_pure)` | a module | every test of exactly that module; a child module does not inherit it |
| `overdrive_test_default!(host_pure)` | a host-only test binary, once | every test of the binary no narrower declaration places |

Precedence is test, then module, then binary default. A binary with a
`overdrive_test_default!` beside any record that is not host-pure (a guest,
native-launcher or lane record) is refused as `placement_conflict`; a module
declaration beside such a record is not a conflict.

The groups and profiles are a closed registry: 23 environments over eight
groups (`probe`, `core`, `unload`, `ulp`, `mtls-relay`, `cgroup-default`,
`stress`, `nested-boundary`), defined in
`crates/overdrive-testing/src/placement/groups.rs`. A group or profile outside it
does not compile. A guest placement boots one fresh guest for each test, or
shares one guest across the tests of a `shared_guest!` module.

Attribute order. `#[overdrive_test]` is the first attribute of the function
among those it reads: above `#[test]` / `#[tokio::test]` and `#[should_panic]`,
because an attribute above it is not visible to it. `#[quint_test]` and
`#[quint_run]` expand to the test attribute and are not read, so they stay above
`#[overdrive_test]`. `#[should_panic]` composes with a guest placement: the
host half reproduces the in-guest outcome for libtest. A body marked `#[ignore]`
that is selected with `--run-ignored` runs in its guest like any other.
Off a Metal run, or already inside a guest, a guest-placed body runs in place.

The declaration is written as a record into the `overdrive_test_placement`
section of the test binary. The wrapper reads that section from the selected
test ELF and resolves the running test's record. `placement-lint` runs the
wrapper's reader (`test-wrapper.sh --check-placement`) over the listing, so the
lint and a Metal run read the records with the same code.

`cargo xtask placement-lint` lists the workspace's tests with the
`integration-tests` feature and each member's own `kvm-tests` feature, reads the
records of every listed binary and reports, one line each, a test no record
places (`unplaced <binary-id> <test>`), a binary with a default beside a
non-host-pure record (`conflict <binary-id>`) and a lane test whose fixture is
not a listed test of its package (`missing-fixture <binary-id> <test>
<fixture>`). It also reports a Rust file under `crates/overdrive-cli/tests/`
that boots the server in-process (`cli-test-starts-server <path>`), and a file
on its GH #428 allowlist that no longer does
(`stale-cli-server-boot-allowlist <path>`). A listing that fails, or a binary
it cannot read, is an error. It runs in pre-push and in CI, so an unplaced test
is found before any Metal run.

Placement applies only to ordinary Metal runs. `--exclusive` runs set
`OVERDRIVE_METAL_EXECUTION_CLASS=exclusive` and the wrapper `exec`s the
original chain; a run with no Metal context (Lima, CI, a developer shell)
`exec`s it unchanged as well. Neither consults the records.

Every ordinary-run failure the wrapper reports is a diagnostic printed as
`OVERDRIVE_METAL_TEST_ERROR error=<name>` before the test body starts:

| Diagnostic | Status | Cause |
|---|---|---|
| `test_unclassified` | 78 | no record or declaration places this test |
| `placement_conflict` | 78 | the binary has a default beside a non-host-pure record |
| `placement_invalid` | 78 | a record of the binary is malformed, or names an unknown kind or group |
| `invalid_run_context` (`field=...`) | 78 | the Metal run context (class, run id, source root, scratch directory) does not validate |
| `namespace_setup_failed` (`step=...`, `errno=...`) | 70 | a namespace, mount or cgroup step failed; it never falls back to the host |

A guest test whose guest kit is not prepared, or whose guest fails to boot or
return, fails inside the test itself with a typed error naming the group, the
test and the stage; the wrapper does not report it.

Authoring rules:

- Add the declaration in the same commit that adds or renames the test.
- A body that mutates node-global kernel state (nft, routes or rules, links,
  BPF programs, maps or pins, cgroups, netns, vsock) or boots `serve` is never
  host-pure.
- **Default to a guest group.** A body that boots `serve`, mutates kernel
  state, or needs a module runs in the matching guest group. Use
  `cgroup-default` for `serve`-booting bodies, because every `cgroup-default`
  guest boots `serve`. Use a lane form for an in-guest fixture. The guest is the
  isolation boundary, and the guest kit exists to provide it.
- **Neither KVM nor `serve` is a reason to run on the host.** Guest groups run
  nested virtualization: `cgroup-default` guests boot `serve` and launch real
  workload VMs as nested Cloud Hypervisor guests.
- **A product test is never `native_launcher`.** `native_launcher` is only for
  tests of the Metal runner itself, such as the wrapper's own namespace
  fixtures, which have to run where the wrapper runs. A product test that
  seems to need the host is a gap in the guest kit: surface it, and do not
  place the test on the host.
- Only a body with no node-global effect is host-pure.

Prepare and load guest prerequisites as separate commands, preserving the
physical-host module-load boundary:

```bash
cargo xtask metal run -- env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build
cargo xtask metal run -- cargo xtask guest-kit-prepare
cargo xtask metal run --exclusive -- cargo xtask kmod-load
cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests
```

The target host (`user@host`) comes from `OVERDRIVE_METAL_TARGET` in the
process environment or a workspace-root `.env` (gitignored; see
`.env.example`) — never hardcoded. `--no-sync` runs against the already-bound
remote source after verifying its checkout marker; `--no-sudo` runs as the
login user. Source transfer is part of `run`, avoiding a separate
sync-then-ssh step. `cargo xtask metal sync` and `cargo xtask metal shell`
cover standalone sync and exclusive administration.

#### Run records, collection and diagnostics

`metal run` prints `OVERDRIVE_METAL_RUN_ID=<24 hex>` before anything runs, and
`OVERDRIVE_METAL_RUN_STARTED` once the command is under way. The durable
record lives under `/var/lib/overdrive-metal/runs/<run-id>/` on the box
(`phase.v1`, the combined log, `terminal.v1`) and is not pruned. The phase is
`waiting_for_lease` (queued for admission), `preparing` (source transfer and
preflight), or `running`. Losing the ssh route after START does not cancel the
command; `cargo xtask metal collect <run-id>` prints the retained log and
returns the command's own status. See `infra/metal/README.md` for detail.

Admission waits up to `OVERDRIVE_METAL_LEASE_TIMEOUT_SECONDS` (default `120`).
Every run needs `OVERDRIVE_METAL_KERNEL` and `OVERDRIVE_METAL_ROOTFS`, readable
guest kernel and rootfs paths on the box, in the environment or `.env`;
`metal run` refuses without them and native preflight checks both.

Runner diagnostics print as `OVERDRIVE_METAL_RUNNER_ERROR error=<name>`:

| Status | Diagnostics |
|---|---|
| 64 | the status-64 set above; `collect` also uses `invalid_run_id` |
| 66 | `run_not_found` (collect) |
| 70 | `supervisor_lost` (collect) |
| 74 | `run_artifact_io`, `cleanup_failed`, `cancel_failed` (cancel) |
| 75 | `maintenance_timeout`, `checkout_timeout`, `runner_preparation_failed` (including missing remote `rsync`), and `run_not_started` (collect's report for a run recorded as `lease_timeout`, `launch_aborted`, `controller_eof_before_start` or `command_launch_failed`) |
| 78 | `checkout_identity_conflict`, `source_mismatch`, `preflight_failed probe=<arch\|virtualization\|cpu\|kvm_device\|kvm_api\|cgroup_v2\|vmm\|guest_kernel\|guest_rootfs\|owner\|source>` |

`checkout_timeout` carries a `holder=<24-hex run id>` field naming the run that
holds the checkout lease, followed by a line giving the `cargo xtask metal
collect <id>` command for it; the field is omitted when the holder's owner
record is absent or unreadable at timeout.

`cargo xtask metal cancel <run-id>` stops that run: it stops only the run's own
transient unit (so the whole process tree ends and the finalizer releases the
checkout lease and admission) and takes neither lock, so it works while the run
blocks the checkout or the maintenance barrier. It prints
`OVERDRIVE_METAL_RUN_CANCELLED run_id=<id>` (0) for a running run and
`OVERDRIVE_METAL_RUN_FINISHED run_id=<id>` (0) for one already finished; a
cancelled run collects with the existing `supervisor_terminated` cause. An
unknown id is `run_not_found` (66), a malformed one `invalid_run_id` (64), and a
stop that leaves the unit live is `cancel_failed` (74).

Outputs a metal run writes into the remote tree (recorded evidence, generated
files) do not come back on their own. `cargo xtask metal pull <path>...`
rsyncs the named repo-relative paths from the box's tree into the same paths
in this checkout, under the tree lock. It never deletes local files, never
transfers `target/` except beneath `target/quint/`, and rejects absolute, `..`,
`.` and `.git` paths. `target/quint/` holds only the text logs and
counterexample traces of `cargo xtask quint check`; a failed check's traces come
back with `cargo xtask metal pull target/quint/<subsystem>/<run-id>`.

Provisioning the box itself (partitions, KVM, toolchain) is a one-time
`infra/metal/bootstrap.sh <user@host>` (with no mode flag); see
`infra/metal/README.md`.

### Assertion rules

Assert on observable kernel side effects. Never on program internal
reachability ("the program took branch X").

Three observable layers:

- **Kernel-side state**
  - BPF maps: `bpftool map dump`
  - TLS ULP: `ss -K`
  - LSM decisions: BPF ringbuf event stream (the *event*, not "the program
    returned `EPERM` early")
- **Userspace state**
  - Structured flow events from the Overdrive telemetry ringbuf
- **Wire capture**
  - `tcpdump` on veth interfaces
  - Expected ciphertext (kTLS), expected forwarding (XDP SERVICE_MAP)

Counter-example (do not do this):

```rust
// WRONG — asserts the program reached a branch, not that the kernel
// invoked the hook.
assert_eq!(ebpf_program.last_action.load(Ordering::Relaxed), ACTION_DENY);
```

Correct form:

```rust
// The hook fires and the userspace observer sees the deny event.
let event = ringbuf.recv_within(Duration::from_secs(1))?;
assert_eq!(event.verdict, Verdict::Deny);
assert_eq!(event.lsm_hook, LsmHook::FileOpen);
```

### Mandatory test cases per hook

Every new eBPF program lands with the coverage below or it does not merge:

| Hook | Minimum coverage |
|---|---|
| XDP | Atomic map swap under load; zero-drop invariant across the update |
| TC | Egress redirection path through `SIDECAR_MAP` |
| sockops | ULP install verified via `ss -K`; handshake failure on wrong SVID |
| sockops + kTLS | Wire capture shows TLS 1.3 records |
| BPF LSM | Positive *and* negative case per policy bit (denied + allowed) |
| End-to-end | IntentStore write → Corrosion propagation → kernel verdict |

---

## Tier 4 — Verifier and Performance Gates

### Verifier complexity (`cargo verifier-regress`)

- Full BPF corpus compiled with worst-case feature flags, loaded into every
  matrix kernel.
- Baseline on `main`. PR fails if:
  - Any program exceeds its baseline instruction count by >5%.
  - Any program approaches the per-program complexity ceiling by >10%.
- Verifier behaviour changes across kernel releases. The only guard is
  loading the corpus into every kernel in the matrix. Do not rely on a
  single-kernel verifier-pass signal.

**Signal source.** The gate reads aya's
`ProgramInfo::verified_instruction_count` after loading each program —
kernel ≥5.16 surfaces `bpf_prog_info.verified_insns` via
`BPF_OBJ_GET_INFO_BY_FD`. This is the same field veristat surfaces as
its `TOTAL_INSNS` column; both come from the kernel verifier's own
accounting. The gate bypasses libbpf-based tools (`veristat`,
`bpftool prog loadall`) because libbpf 1.0+ removed the legacy
`SEC("maps")` parser and aya 0.13.x still emits that section shape —
every libbpf-linked tool rejects aya ELFs with
`libbpf: elf: legacy map definitions in 'maps' section are not
supported by libbpf v1.0+`. Tracking
[aya issue #913](https://github.com/aya-rs/aya/issues/913) for the
upstream resolution; HashMap PR
[#1367](https://github.com/aya-rs/aya/pull/1367) and HashOfMaps PR
[#1446](https://github.com/aya-rs/aya/pull/1446) collectively close it
once they merge and ship in a tagged aya release. When that lands the
gate may pivot to `veristat` + its `peak_states` /
`max_states_per_insn` columns, which `bpf_prog_info` UAPI does not
expose — those are the only signal lost under the current path.

**Where the gate lives.**
`crates/overdrive-dataplane/bin/verifier_regress.rs` (the binary) +
`crates/overdrive-dataplane/src/verifier_budget.rs` (the pure decision
fn). Invoked via the `cargo verifier-regress` alias. NOT in xtask,
because xtask cannot depend on `overdrive-*` crates per
`.claude/rules/development.md` § "xtask is build / test / dev
orchestration, NOT a runtime entry point" — and the gate must load the
BPF object via aya, which needs `overdrive-dataplane`'s
`HashOfMapsHandle` for the `pinning = ByName` workaround.

### XDP performance (`xdp-bench`)

- `xdp-trafficgen` → SUT → sink, two veth pairs inside an LVH VM.
- Baseline per-runner-class pps and p99 latency under
  `perf-baseline/main/`.
- PR fails if relative delta exceeds:
  - 5% pps regression
  - 10% p99 latency regression
- **Never gate on absolute numbers** — runner hardware varies enough to
  make absolute gates flaky. Deltas only.

### Second-opinion static analysis (PREVAIL)

- Nightly, non-blocking.
- Fails the build when PREVAIL disagrees with the kernel verifier's
  accept/reject decision.
- This defends against verifier bugs, not just program bugs.

---

## Debugging real-kernel failures

Inner-loop kernel debugging (pwru, per-skb tracing, drop-reason
capture) and the reasoning discipline around it live in
`.claude/rules/debugging.md`. The four-tier test stack here is the
gate; debugging is what happens when a test fails and the gate
did not predict where to look.

---

## Fault injection catalogue

Every release exercises the fault classes below. The DST fault and its
real-kernel complement are written together — neither alone is sufficient.

| Class | DST (Tier 1) | Real kernel (Tier 3) |
|---|---|---|
| Network partition | `SimTransport.partition()` | `tc qdisc … netem loss 100%` on veth |
| Packet loss | `SimTransport` loss | `netem loss 5%` |
| Reordering | `SimTransport` reorder | `netem reorder 50% gap 3` |
| Latency | `SimTransport` delay | `netem delay 100ms 20ms` |
| Clock skew | `SimClock` offset | VM boot with offset `CLOCK_REALTIME` |
| Node crash | restart row in the scenario's world | `kill -9` the in-VM binary |
| Corrosion gossip stall | `SimObservationStore` stall | real Corrosion; pause peer event loop |
| Schema migration storm | `SimObservationStore` migration | additive migration against real Corrosion |
| Driver failure | `SimDriver` configured to fail | inject bad kernel image in CH |
| Policy eval timeout | inject `Llm`/`Regorus` hang | hang the real Regorus call |

The same catalogue drives the chaos engineering reconciler in production.
Tests and chaos share the fault definitions; a fault is specified once.

---

## CI topology

```
Per-PR (critical path ≈ 15 minutes):
  A1 cargo nextest run --workspace       unit + proptest, no BPF       (s)
  A2 cargo test --doc --workspace        rustdoc examples              (s)
  B  cargo run -p overdrive-sim --bin dst -- --seeds 32 --validate-every N
                                         Tier 1; corpus + 32 seeds; runs
                                         when ci.yml is dispatched, never
                                         as a push gate                (min)
  C  cargo xtask bpf-unit                Tier 2                        (min)
  D  cargo xtask integration-test vm     Tier 3, kernel matrix         (10 min)
  E  cargo verifier-regress              Tier 4 — aya ProgramInfo      (min)
     cargo xtask xdp-perf                Tier 4 — xdp-bench            (min)
  F  cargo xtask mutants --diff origin/main
                                         diff-scoped (nextest per      (min)
                                         mutation); kill rate ≥ 80%
  Q  cargo xtask quint typecheck         Quint specs                   (s)
     cargo xtask quint check --ci        model checks marked ci = true (min)

Nightly:
  G  Tier 3 + Tier 4 against bpf-next                                  soft-fail
  H  PREVAIL second-opinion analysis                                   soft-fail
  I  cargo xtask mutants --workspace     full corpus; trend tracking
  J  cargo run -p overdrive-sim --bin dst -- --seeds 5000 --twin-every 16 …
                                         scheduled long sweep + full corpus
                                         replay; uploads target/dst/

Per-release:
  K  Full Tier 3 matrix on aarch64 (self-hosted Graviton runner)
```

---

## Scope boundaries

Explicitly out of scope:

- **Real hardware NIC drivers.** We run against virtio-net and veth in
  QEMU — the same envelope Cilium, Tetragon, and upstream BPF CI use. Real
  hardware validation lives in a per-release lab, not per-PR.
- **Kernel selftests.** We do not re-run `tools/testing/selftests/bpf`.
  That is the kernel's job. We rely on each supported kernel having passed
  its own selftests.
- **Production chaos as a CI substitute.** The chaos reconciler validates
  emergent production behaviour. It does not replace pre-merge gating.

---

## Adding a new test — which tier?

```
Logic bug under concurrency, timing, ordering, or partition?
    → Tier 1 (DST)

Does the code follow a protocol the design model-checked in Quint?
    → quint-connect conformance against specs/quint/<subsystem>/
      (in addition to DST, never instead of it)

Pure function whose argument space exceeds a dozen hand-picked cases?
    → Property-based test (proptest)

Type-system property that must hold at compile time (non-substitutable
traits, banned parameter shapes)?
    → trybuild compile-fail test

Tests pass but not sure they actually assert on the behaviour?
    → cargo-mutants — close the kill-rate gap

Test mutates env vars / cwd / other process-global state?
    → `#[serial_test::serial(env)]` + RAII guard
      (see "Tests that mutate process-global state")

eBPF program-level correctness against curated input?
    → Tier 2 (BPF unit)

Does the program actually load, attach, and enforce on real kernels?
    → Tier 3 (integration)

Does a change bloat verifier complexity or regress XDP throughput?
    → Tier 4 (perf / verifier gates)
```

When in doubt, start with Tier 1 and promote upward. DST failures are the
cheapest to reproduce; real-kernel failures are the cheapest to trust.
