# ADR-0399 — A failing schedule is shrunk by greedy step removal before it is written

## Status

**Accepted** (feature `dst-seed-exploration`, decision D11b; approved by the user 2026-12-01). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Failure file, corpus and shrink". Depends on ADR-0398.

## Context

A swarm-picked schedule that fails holds many rows and several fault classes; most are irrelevant to the violation. A reader promoting it to the corpus must understand it, and a corpus of unshrunk schedules replays slowly and obscures what each entry defends.

## Decision

Before a failure file is written, the driver repeatedly tries removing one row from the failing schedule and keeps the removal when the same invariant still fails on replay, until no single row can be removed. "Still fails" means the same invariant fails by any cause. When the original failure was a Quint trace rejection (ADR-0401), a candidate counts only if it is plannable (its replay yields a validatable trace) and Quint still rejects it; a candidate that falls outside the spec's guards is not a failure, so shrinking cannot turn a rejection into a false one. The written file carries the shrunk rows; the original seed stays in it for reference. The `heal` row is never removed, and its effect follows from the rows that remain (ADR-0394).

## Alternatives considered

- **Write the unshrunk schedule.** Rejected: promotes noise into the corpus.
- **Property-testing-style shrinking of row parameters.** Rejected as larger than the problem: row removal already reduces a schedule to the rows the failure needs, and parameters are small materialised values.
- **Delta debugging (ddmin).** Rejected for now: more replays for a modest gain on schedules of tens of rows.

## Consequences

- Shrink replays are bounded by rows × passes; each is one scenario on the paused clock, plus one Quint invocation when the failure being shrunk is a rejection. Shrinking runs only on failure, after the fresh-seed budget is spent.
- Because every fault parameter is a materialised explicit value, removing a row never changes what another row does.
