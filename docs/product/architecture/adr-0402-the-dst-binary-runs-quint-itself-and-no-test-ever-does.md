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
- **Validation runs while the sweep runs, under the sweep's one deadline.** Each derived trace is handed to validation as soon as its seed finishes. `--budget` is one deadline for sweep and validation together: once it passes, no seed and no chunk starts, work in flight finishes, and a trace still queued is reported as not validated with the reason "budget exhausted". The binary predicts no validation cost and keeps no time in reserve. Without a budget the queue drains fully. Corpus entries and a replayed file are validated whatever the deadline. Contract: feature-delta § "Cadence".
- The validation rate is stated by `--validate-every N`, chunks are bounded, and the values passed by the nightly and the CI job are set after measuring the sweep. `--validate-every 0` turns validation off: no trace is validated, no startup probe runs and `quint` is not required. Tests that drive the binary pass it, which keeps the spawn out of every nextest-run test without a hardcoded scenario list (ruling 2026-12-09).

## Alternatives considered

- **Spawn Quint from a nextest test over recorded traces.** Rejected by ruling: a second spawn site in test code would erode the conformance rule.
- **Validate inside `xtask`.** Rejected: xtask must not depend on `overdrive-*` crates and the traces come from the sim.
- **A separate validator binary reading trace files.** Rejected: a second binary and a trace file format for the same yes/no verdict; shrink needs the verdict in-process.
- **Derive the validation rate from `--budget`.** Rejected: a hidden coupling; the flag states the rate.
- **Keep a time reserve for validation, estimated from per-binding constants.** Rejected: the cost of a chunk depends on the host, its CPU count and the Quint version, so a constant is wrong somewhere; a measured run at `--jobs 4 --budget 120s` overran by 63 s. A deadline shared by sweep and validation needs no prediction.
- **Validate every fresh trace everywhere.** Rejected: validation time would crowd out exploration inside the `--budget` wall time.
- **Skip validation when Quint is missing.** Rejected by ruling: a silent skip is a gate that passes by absence.
- **A version check alone as the startup probe.** Rejected: it does not detect a Quint whose exit status or output no longer distinguishes a failing run, which would turn every trace into an acceptance.

## Consequences

- The Quint toolchain at the pinned minimum version is a prerequisite of the CI job and the nightly job (DEVOPS).
- Validation time is part of the `--budget` wall time. A budgeted run ends later than its budget by at most the longest unit in flight at the deadline (a seed or one chunk), and traces still queued at the deadline are not validated; the report counts them.
- A corpus entry that is a Quint rejection is protected on every `cargo dst` run and not by the default-lane corpus test.
- `.claude/rules/testing.md` § "Quint conformance" carries the narrow exception; the `conformance-lint` change lands in DELIVER.
