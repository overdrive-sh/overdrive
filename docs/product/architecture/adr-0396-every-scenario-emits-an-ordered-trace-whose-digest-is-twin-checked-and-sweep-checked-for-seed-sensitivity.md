# ADR-0396 — Every scenario emits an ordered trace whose digest is twin-checked and sweep-checked for seed sensitivity

## Status

**Accepted** (feature `dst-seed-exploration`, decision D7; approved by the user 2026-12-01, with the user's ruling on the twin-check rate). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Trace digests and the two sweep checks".

## Context

`InvariantResult` carries only a verdict. The existing determinism evidence (`harness_determinism.rs`: one seed twice, verdicts compared; a subprocess proptest) would pass for a harness whose trajectory drifted while every verdict stayed "pass". Conversely nothing detects a seed that changes nothing: a sweep of a thousand seeds could be a thousand identical runs.

Spike V-2 shows the trajectory worth digesting is the global order across instances: per-instance journals can be identical while the cross-instance append order differs.

## Decision

Every timeline scenario emits an ordered event trace into one scenario-global sink, and `InvariantResult` gains two digests over it:

- a **full digest** over every event, including the driver's row-boundary events and their logical times; the twin check compares it;
- a **semantic digest** over the scenario-emitted events only, without times or driver events, ending with a mandatory **final-state event** that renders the scenario's final world state with ordered collections only; the sensitivity gate counts it.

Two checks consume them:

1. **Same-seed twin check.** A seed is planned and run twice on independent runtimes and the full digests compared; a difference is a determinism failure of the harness, reported apart from invariant failures with the first diverging event printed. The rate is `--twin-every N` (default 1: every seed; the nightly passes 16).
2. **Seed sensitivity.** Per scenario the sweep counts distinct semantic digests across its fresh seeds; a timeline scenario with exactly one distinct semantic digest over 32 or more fresh seeds fails the sweep.

## Alternatives considered

- **Verdict-only twin check (status quo).** Rejected: cannot see trajectory drift.
- **Twin-run every seed everywhere.** Rejected for the nightly (halves its seeds); hence the rate flag.
- **Derive the rate from the size of the run.** Rejected: hidden coupling; `--twin-every` states the rate.
- **Count distinct full digests for sensitivity.** Rejected: row offsets alone differ per seed, so a scenario whose seed changes only timing would pass a gate that exists to catch exactly that.
- **Write both twin traces as artifact files.** Rejected: large files for a yes/no question; the first diverging event is the diagnosis.
- **No sensitivity gate.** Rejected: it is the only check that a seed does anything.

## Consequences

- A determinism failure from an unbiased `select!` or any residual real-time source is surfaced as a harness defect, not a flaky invariant.
- Changing what a scenario records changes every digest, which is why digests are never stored in the corpus.
- Every scenario must emit its final-state event: a scenario that emits nothing makes the twin check vacuous, since two empty traces always match.
- The twin check shares a process, so it cannot see process-scoped nondeterminism; a second-process comparison covers it (feature-delta, DISTILL obligation 1).
