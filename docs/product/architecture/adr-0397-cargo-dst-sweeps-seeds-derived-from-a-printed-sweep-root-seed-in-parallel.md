# ADR-0397 — `cargo dst` sweeps seeds derived from a printed sweep root seed, in parallel

## Status

**Accepted** (feature `dst-seed-exploration`, decision D8; approved by the user 2026-12-01, with the user's rulings adding `--twin-every` and `--validate-every`). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "`cargo dst` command surface". **Amends ADR-0006.**

## Context

`cargo dst` runs one seed once. ADR-0006 also documents two things the binary never implemented (`OVERDRIVE_DST_SEED`, `--nodes`) and two that drifted: the artifact path (ADR says `target/xtask/`, code writes `target/dst/`) and the invocation (ADR says `cargo test --features dst --test dst`, code is the `dst` binary behind the `cargo dst` alias). Exploration needs many seeds per invocation, each reproducible alone.

## Decision

`cargo dst` runs either one seed or a sweep of many; the flag surface and exit statuses are in the feature-delta § "`cargo dst` command surface". The command is the `dst` binary of `overdrive-sim` behind the `cargo dst` alias (ADR-0391 sets the tokio cfg workspace-wide). A single-seed run also runs the twin check, so every failure reproduces from its seed. A sweep prints its **sweep root seed** first (from OS entropy; the one place real entropy enters the stack, as in ADR-0006) and derives seed *i* from it with the stream label scheme (ADR-0392). Each seed runs on its own `current_thread` runtime, seeds in parallel. `OVERDRIVE_DST_SEED` and `--nodes` are dropped.

## Alternatives considered

- **Keep `OVERDRIVE_DST_SEED`.** Rejected: never implemented, and two ways to set a seed give CI a second place for a stale value to hide.
- **Sweep inside one runtime, seeds interleaved.** Rejected: one seed's task order would depend on another's.
- **A separate sweep binary, or the sweep logic in an xtask subcommand.** Rejected: runtime tools belong in their owning crate (`development.md` § "xtask is build / test / dev orchestration"); the `dst` binary stays in `overdrive-sim` and no xtask subcommand fronts it.
- **One exit code per failure kind.** Rejected: callers branch on pass or fail; the kind is a field in the summary.

## Consequences

- Reproducing a sweep is by its failing seeds; no flag sets the sweep root.
- `trust-the-sim.yaml` loses `--nodes` (wave-decisions D12).
