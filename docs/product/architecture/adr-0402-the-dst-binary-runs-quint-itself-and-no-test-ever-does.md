# ADR-0402 — The `dst` binary runs Quint itself, refuses when it cannot, and no test ever does

## Status

**Accepted** (feature `dst-seed-exploration`, user ruling on where Quint is spawned, 2026-12-08). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Quint trace validation". Depends on ADR-0401. Amends the Quint conformance rule in `.claude/rules/testing.md`.

**Superseded in part by ADR-0422** (user approval 2026-12-26): the spec paths and the effect-to-action mapping no longer live only in the `dst` binary; the spawn, the chunk renderer and the verdict parser still do. The lint-scope bullet is extended by ADR-0422.

## Context

Trace validation needs a `quint test` process per chunk. `.claude/rules/testing.md` forbids spawning the `quint` CLI from test or conformance code, because conformance by hand-chosen inputs checks one definition against one input with no trace and no per-step comparison; `cargo xtask conformance-lint` enforces it. Trace validation is a different act: the trace is what the simulation did, the verdict is accept or reject, and nothing evaluates a definition against a chosen input. Where the spawn lives decides whether the conformance rule keeps its force.

## Decision

The `dst` binary (a runtime tool, not test code) spawns `quint test` over the generated runs of ADR-0401. The spawn, the spec paths, the effect-to-action mapping and the verdict parser live only in modules compiled into the `dst` binary target, never in the `overdrive-sim` library that tests link, so no nextest-run code can reach them. [superseded by ADR-0422 for the spec paths and the mapping: they are declared on the scenario's vocabulary in the library. The spawn, the chunk renderer and the verdict parser stay binary-only, so no nextest-run code can reach the spawn.]

- **When.** For every corpus entry whose scenario has a spec, for the sampled fresh traces of a sweep, for each `--seed` and `--replay` run, and per shrink candidate when the failure being shrunk is a rejection. Unit and nextest tests never spawn Quint.
- **Verdict.** A rejected trace is a DST failure of the scenario: seed, a shrunk schedule file, a `summary.json` entry naming the scenario and the spec and run, the generated module and Quint output retained beside the failure file, and exit status 1.
- **Missing or unfit Quint refuses; it never skips.** When the invocation includes a validated scenario and `quint` is absent, below the pinned minimum version, or cannot show it accepts a valid run and rejects an invalid one, the binary records a structured refusal and exits 1 before running any seed. An invocation with no validated scenario does not need Quint.
- **Lint scope.** `quint-cli-oracle` and `spec-without-quint-connect` do not fire on files compiled into the `dst` binary target; they still fire everywhere else.
- **Validation runs while the sweep runs, and every explored trace is judged.** Each derived trace is handed to validation as soon as its seed finishes, under one `--jobs` bound that covers seeds and `quint test` processes together. The binary has no deadline and no wall-clock budget: exploration is sized by `--seeds N` (ADR-0400, Decision 21), the queue always drains fully, and every selected trace is validated or carries a library not-validated reason before the invocation ends. The binary predicts no validation cost and keeps no time in reserve. A hung `quint test` runs to the job timeout; there is no per-process timeout. Contract: feature-delta § "Cadence".
- The validation rate is stated by `--validate-every N`, chunks are bounded, and the values passed by the nightly and the CI job are set after measuring the sweep. `--validate-every 0` turns validation off: no trace is validated, no startup probe runs and `quint` is not required. Tests that drive the binary pass it, which keeps the spawn out of every nextest-run test without a hardcoded scenario list (ruling 2026-12-09).

## Alternatives considered

- **Spawn Quint from a nextest test over recorded traces.** Rejected by ruling: a second spawn site in test code would erode the conformance rule.
- **Validate inside `xtask`.** Rejected: xtask must not depend on `overdrive-*` crates and the traces come from the sim.
- **A separate validator binary reading trace files.** Rejected: a second binary and a trace file format for the same yes/no verdict; shrink needs the verdict in-process.
- **A wall-clock budget for the sweep, with a time reserve or a shared deadline for validation.** Rejected: the cost of a chunk depends on the host, its CPU count and the Quint version, so a reserve estimated from per-binding constants is wrong somewhere (a measured run with a 120 s budget at `--jobs 4` overran by 63 s), and a shared deadline needs a "not validated: budget exhausted" outcome and a rule for work in flight. Sizing the sweep by seed count removes the dependence (ADR-0400, Decision 21).
- **Derive the validation rate from the run size.** Rejected: a hidden coupling; `--validate-every` states the rate.
- **Validate every fresh trace everywhere.** Rejected: validation time would crowd out exploration on a sweep with a fixed seed count; the rate is `--validate-every`, and the nightly and the CI job pass 1.
- **Skip validation when Quint is missing.** Rejected by ruling: a silent skip is a gate that passes by absence.
- **A version check alone as the startup probe.** Rejected: it does not detect a Quint whose exit status or output no longer distinguishes a failing run, which would turn every trace into an acceptance.

## Consequences

- The Quint toolchain at the pinned minimum version is a prerequisite of the CI job and the nightly job (DEVOPS).
- Validation time is part of an invocation's wall time: an invocation ends when its seeds are explored and every selected trace has its verdict. Nothing is left unvalidated for time; the report's `not_validated` counts only the library's reasons.
- A corpus entry that is a Quint rejection is protected on every `cargo dst` run and not by the default-lane corpus test.
- `.claude/rules/testing.md` § "Quint conformance" carries the narrow exception; the `conformance-lint` change lands in DELIVER.
