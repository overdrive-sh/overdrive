# ADR-0398 — A failing seed becomes a self-contained typed schedule file, and a promoted file becomes a regression scenario

## Status

**Accepted** (feature `dst-seed-exploration`, decision D11; approved by the user 2026-12-01). File format and corpus layout: `docs/feature/dst-seed-exploration/feature-delta.md` § "Schedule file" and § "Failure file, corpus and shrink". Companion: ADR-0399.

## Context

A failing seed is a fragile regression: it means "the schedule this git SHA's stream derivation produced". Edit a scenario, a stream label or a draw and the seed names a different run; the bug it once found is silently no longer exercised. `volume_launch` already models the alternative: its schedule is a typed `Step` list.

## Decision

Each scenario's schedule is a typed list of rows plus the run-time draws the plan made (entropy seed, id seed, runtime RNG seed, gossip delay), and a failing run is saved as that, not as a seed. A failing run writes `target/dst/failures/<invariant>-<seed>.toml`: the invariant, the seed, the git SHA, the draws and the rows, after shrinking (ADR-0399). The file is self-contained: replaying it consumes no stream and no draw outside the file, so an unshrunk file replays to the digest of the run that wrote it.

A person promotes the file into `crates/overdrive-sim/dst-corpus/<invariant>/` in the commit that fixes the bug. Entries are replayed by `cargo dst --replay FILE`, by every sweep before its fresh seeds, and by a default-lane nextest test that walks the corpus. The row types are closed per scenario: a step-enum change that an existing entry no longer parses is a corpus parse failure, never a silent skip, and the change that edits the enum rewrites the affected corpus files in the same commit. The format carries no version field; the enum is the schema.

## Alternatives considered

- **Corpus of seeds.** Rejected: a seed is meaningful for one SHA only.
- **Corpus of whole traces.** Rejected: a trace records what happened; replay needs what to do.
- **Automatic promotion of every failure.** Rejected: an unfixed failure committed to the corpus turns the default lane red; promotion says "this is now a fixed regression".
- **Skip entries that no longer parse.** Rejected: a regression that stops running without notice is the failure the corpus exists to prevent.
- **A schema version field with migration code.** Rejected: the corpus is small and in-tree; rewriting its files with the enum change is cheaper than migration machinery.

## Consequences

- A replayed entry is deterministic by construction and does not depend on stream derivation.
- Changing a step enum costs time proportional to the corpus, which is intended.
- Entries carry the SHA for the human reading history; replay does not use it.
- The nextest corpus test checks each entry's own checks only; a corpus entry that was a Quint trace rejection (ADR-0401) is enforced by `cargo dst` runs, which spawn Quint, and not by the nextest test, which never does (ADR-0402).
