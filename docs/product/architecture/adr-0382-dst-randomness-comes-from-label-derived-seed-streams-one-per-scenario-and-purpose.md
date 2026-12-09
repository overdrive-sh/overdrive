# ADR-0382 — DST randomness comes from label-derived seed streams, one per scenario and purpose

## Status

**Accepted** (feature `dst-seed-exploration`, decision D4; approved by the user 2026-12-01). Interface contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Seed streams and run-time draws".

## Context

Today a seed is one `u64` handed to whatever each evaluator chose: it drives a schedule in five scenarios, parameterises data in four, is passed to a `SimEntropy` that nothing draws from in seven workflow scenarios, is discarded in one (`PeerState::new(_seed)`; the `single_peer` seed field is dead), and is replaced by a literal `0` in four more plus eleven `single_peer(.., 0)` call sites. The three hosts get `seed + index`, so adjacent seeds share host streams. Nothing separates the draws that shape the schedule from those that shape faults or workload, so adding a draw in one place shifts every later draw in the scenario and silently changes what a stored seed means.

## Decision

Each scenario owns four independent streams derived from the per-seed root by label: `schedule`, `faults`, `workload`, `ids`. A stream is `ChaCha8Rng` seeded with SHA-256 over the root seed, the invariant's canonical name and the stream kind, each label length-prefixed. The sweep derives seed *i* from the sweep root with the same label scheme (name `dst-sweep`, kind the decimal index). A draw on one stream never moves another; two scenarios never share a stream.

Streams are used only at plan time. Every value a run needs beyond the schedule's rows is drawn once at plan time and materialised in the schedule (ADR-0388), so a run, a replay and a shrink candidate consume the schedule and never a stream.

The seed parameter is removed from `SimObservationStore::single_peer`, the observation `PeerState` and the cluster builder; the router takes no randomness. Hard-coded `0` seeds are replaced by plan-time draws. Workflow `SimEntropy` instances are built from a materialised seed drawn from the `workload` stream.

## Alternatives considered

- **One RNG per scenario, seeded from the root.** Rejected: draw-order coupling between schedule, faults and workload makes a stored seed fragile under any later edit to a scenario and prevents shrinking one dimension while holding another fixed.
- **`seed + index` offsets.** Rejected: adjacent roots produce overlapping streams, and the offset says nothing about purpose.
- **Keep `StdRng`.** Rejected: its algorithm may change between `rand` releases, so a stored seed would silently change meaning; `ChaCha8Rng` is a named, stable algorithm.
- **Draw from streams during the run.** Rejected: a replay of a shrunk schedule would draw different values, and a corpus entry would depend on stream derivation.

## Consequences

- A corpus entry (ADR-0388) is self-contained: it survives a change of stream derivation; a bare seed is meaningful only for the git SHA that produced it.
- `sha2` and `rand_chacha` enter `overdrive-sim` as workspace dependencies if absent.
- `SimEntropy` is built over `ChaCha8Rng`; draws seen by tests outside the harness change once, at the cut.
