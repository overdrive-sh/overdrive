# ADR-0437: A workload head carries an incarnation identity that every history record carries

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D11 of `restart-history-across-replacement`). Its relation to `terminal-alloc-retirement` (which proposes removing the allocation floor) is a cross-feature decision for the user (feature delta, § Interaction). On approval ADR-0384 receives a dated note: it rejected "an incarnation id beside the floor" because nothing read one; the history families are the readers, and the floor itself is unchanged by this ADR.

## Context

An incarnation is the interval between a workload id's declaration and its deletion. ADR-0384 names it by the allocation floor in the head and scopes allocation rows by ordinal: a row belongs to the current incarnation iff its ordinal is at or above the floor. That works for rows because every row consumes an ordinal. The history families of this feature are not all ordinal-bound. A placement refusal consumes no ordinal (an issue that wrote no row reuses its ordinal), so the ordinal it would have taken can sit at or above the next incarnation's floor, and an incarnation that held refusals only never raises the floor at all. The model checker found the consequence on a replicated store: a refusal record or tally cell re-delivered by a peer after the workload was deleted and redeclared is visible in the new incarnation (`specs/quint/termination-history/evidence/traces/th-hazard-visible-by-ordinal.txt`).

Three further facts bear on the choice. A late or re-delivered record is a physical fact the reader cannot order against deletion unless the record names the incarnation it belongs to. `terminal-alloc-retirement` proposes removing the floor (its D11), after which every incarnation starts at ordinal 1 and no ordinal separates one incarnation's records from another's. And on the single-node store the history (observation store) and the head (intent store) are two files, so completion cannot change both at once; the head is the one fact whose change every reader sees atomically, and an identity read from it is what lets completion switch visibility in that one step (ADR-0431).

## Decision

**The workload head carries an incarnation identity. Every history record and tally cell carries the identity of the incarnation it was written in, and every read selects by it.**

1. `IncarnationId` is a validated newtype in `overdrive-core` over an unsigned integer; the first incarnation of a workload id is 1. The head's `incarnation` is the identity of the current incarnation while the workload is `Declared` or `Deleting`.
2. `CompleteWorkloadDeletion` advances it in the one intent transaction that moves the head to `Deleted`; the `Deleted` head holds the identity the next declaration takes. The head persists for the life of the id (it already carries `generation`, monotone for the life of the id), so the counter is never reset.
3. An allocation's identity is the head's identity when it was issued. The action that issues an allocation carries it, `AllocStatusRow` carries it, and every later writer forwards the row it holds. A termination record copies the row's; a placement-refusal cell takes the issuing action's.
4. Termination records are keyed `(workload, incarnation, ordinal)` and tally cells `(workload, incarnation, node)`, with the byte layout pinned in the feature delta § 3.1 (delimiter-terminated variable components, fixed-width big-endian integers). A cell of another incarnation is a different cell, never reset: every cell is monotone for its whole life.
5. Read accessors take the identity and return only that incarnation's records. No accessor is parameterised by an ordinal range, so a record of another incarnation cannot be returned, whatever its ordinal and whatever state a peer re-delivers.
6. The head changes in place: `WorkloadHeadV1` gains `incarnation` (greenfield single cut, user ruling 2026-12-28, `docs/feature/random-allocation-identity/feature-delta.md` § 3.1: no new envelope version, no `From<V1>`; the intent and observation redb files are discarded on upgrade, as that ruling already requires for the head).

## Alternatives considered

- **The allocation floor is the identity (ADR-0384, extended so the raise at completion also covers the highest refused ordinal).** Violates: cross-incarnation visibility is unrepresentable only while the raise covers every record kind (a kind added later, or an incarnation with refusals and no row, leaks); the floor is computed from surviving rows at completion, which retirement of allocation rows empties; the proposal to remove the floor makes the scope disappear; and a floor raise covers terminations only, so on the single-node store the refusal family is not switched at completion. Build cost: lowest.
- **Identity on the refusal family only; termination records scoped by ordinal.** Violates: two scoping mechanisms for one boundary, and the termination family still depends on ordinals being monotone across incarnations, which removal of the floor ends (a re-delivered record at an ordinal the new incarnation reuses is visible, and the new incarnation's own record at that key is dropped because an existing record is never replaced). Build cost: one field on one family.
- **An opaque random identity minted at declaration.** Violates: nothing the counter does not; its uniqueness is probabilistic where the counter's is exact, and it needs an entropy source and a nondeterministic input in the declaration handler. The counter's only assumption, that the `Deleted` head persists, already holds (`complete_workload_deletion` keeps the lineage head; `generation` depends on it). Build cost: an entropy port at declaration.
- **Each terminal writer reads the head's identity when it writes.** Violates: a writer that runs after completion stamps the new identity on the record of an allocation of the old one, which then shows in the new incarnation; the identity must be fixed when the allocation is issued. Build cost: an intent read in every terminal writer.
- **Scope by time (records older than the declaration).** Violates: depends on clocks across nodes and on crash timing; the reason ADR-0384 rejected it.
- **A new head envelope version with a conversion.** Violates nothing in the requirements; it contradicts the standing greenfield ruling, so the user would have to reverse it for the head.

## Consequences

Positive: cross-incarnation visibility is unrepresentable for every history family, present and future, on a single node and a replicated store; completion switches visibility at one head transaction even though the history is in another store; the visibility rule no longer depends on ordinals or the floor, so removal of the floor by `terminal-alloc-retirement` leaves it intact; a record key can never collide across incarnations, so "an existing record is never replaced" is safe; a tally cell has no reset.

Negative: the head gains a field in place (the head fixtures are regenerated; the redb files are discarded on upgrade); `AllocStatusRow` and the allocation-issuing actions gain a field; the identity is a second fact beside the floor until the floor is removed, if it is; a record stamped with an earlier identity that is written late is invisible and is reclaimed only by the next boot step or the next completion of the workload (ADR-0431).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (D11, § Interaction with terminal-alloc-retirement); ADR-0384, ADR-0414, ADR-0427, ADR-0431, ADR-0435, ADR-0436; `docs/feature/terminal-alloc-retirement/feature-delta.md` (D11, ADR-0420).
