# ADR-0431: Termination history belongs to an incarnation; deletion's completion advances the identity, then reclaims the finished incarnation's history

## Status

**Accepted 2026-12-30** (decision D4 of `restart-history-across-replacement`, option T5; user ruling 2: the head transaction advances the incarnation first, then records and cells below the head's incarnation are reclaimed; the boot step reclaims what a crash left, and the next completion of the same id also reclaims). It adds no teardown stage and changes the meaning of no existing deletion stage.

## Context

An incarnation is the interval between a workload's declaration and its deletion; the head's incarnation identity names it (ADR-0437). Termination records and the placement-refusal tally (ADR-0436) carry the identity of the incarnation that wrote them, so what a finished incarnation left behind is invisible to a redeclared one (ADR-0435) but occupies storage until it is reclaimed. At HEAD no observation row is ever deleted; terminal-alloc-retirement (proposed) states that at `Deleted` the workload holds no allocation row, occurrence or probe row.

`CompleteWorkloadDeletion` is the action that ends a deletion: one intent transaction, led by a requirement that the head is unchanged since it was read, moves the head to `Deleted` and removes the workload's intent. It runs only when no teardown stage remains, that is, after every allocation has ended.

The history lives in the observation store and the head in the intent store: two redb files, so no single transaction covers both. Whatever order the executor chooses, a crash or a store error between its two mutations is reachable on the single-node store (a control-plane restart is enough). The decision is which order leaves a reader's view correct in that gap.

## Decision

**The history of a workload is the history of its current incarnation. It resets when the workload is deleted and redeclared. Deletion's completion first advances the head's incarnation identity in the head transaction (the one mutation that changes what every reader sees), then reclaims the finished incarnation's records locally.**

1. The completion executor, on a head that is `Deleting` (any other phase is a repeated or stale action and answers `Ok`), runs the existing completion transaction, which now also sets the head's incarnation to the next identity. When the transaction committed, it calls `retire_workload_history(workload, below: <that identity>)`, which deletes every termination record and tally cell of the workload whose incarnation is below it, in one idempotent mutation that emits no event. A transaction that did not commit (the head moved) reclaims nothing. There is no history stage: nothing observes the physical presence of records, so a record a peer re-delivers cannot delay, repeat or block completion.
2. Visibility switches at the transaction and nowhere else. Until it commits, the history of a `Deleting` workload is complete and exact; from it on, every record and cell of the finished incarnation carries an earlier identity than any reader's head, on every node. No state exists in which a `Deleting` head reads a partly or wholly deleted history, and none in which a redeclared incarnation reads the old one.
3. Reclamation is local storage reclamation, never a correctness input (ADR-0435). Its step can fail or be cut short: a store error returns the typed error after the transaction, the head stays `Deleted`, and completion is not re-emitted (a `Deleted` head is not a managed target of `WorkloadLifecycle`). The records that remain are invisible and bounded by one incarnation's families. They are reclaimed by (a) the next completion of the same workload id (every identity below the new one), and (b) a boot step that runs before the node serves: for every workload head it calls `retire_workload_history(workload, below: head.incarnation)`, so a crash between the transaction and the reclaim, and a late record carrying a finished identity, are reclaimed at the next boot. That is converge-on-boot (`.claude/rules/reconcilers.md` Bar 1). Exposure, stated: from a failed reclaim until the next boot, one incarnation's history of a workload deleted during that interval stays on disk, at most the bound of ADR-0430 and ADR-0436 (about 205 KiB per workload). Nothing visible depends on it.
4. Allocations have ended before completion runs, a launch's `Create` write finishes inside its serialised evaluation before the teardown evaluation is admitted, so no write adds a record afterwards. A late write that did would carry the finished identity and be invisible; the boot step or the next completion reclaims it.
5. After redeclare the incarnation starts with no visible records and a count of zero. Deleting a workload discards its history; the history is not kept for audit beyond deletion.
6. Nothing is persisted for this decision beyond the head's identity: a control-plane restart mid-deletion re-emits completion from the head's phase, and a restart after the transaction runs the boot step.

## Alternatives considered

Ranked by requirement violations only; build cost decides nothing.

- **Delete the history, then run the head transaction (the earlier proposal).** Violates R2 (and the acceptance "exact until deletion completes"): a crash or a store error between the two mutations leaves a `Deleting` head over an empty history, so `describe` shows no terminations for a workload that had them, until the next evaluation re-emits completion; if the transaction keeps failing the state persists. Two mutations on two stores cannot close the gap, so it is removed by ordering, not by retry.
- **The chosen order, with the reclaim re-driven by `WorkloadLifecycle` making a `Deleted` head with stale history a managed target.** Violates nothing in R1 to R8; it bounds the stale storage by one resync period instead of one boot. Not chosen (user ruling 2, 2026-12-30): both orders hold every requirement, the stale storage is a fixed bound the identity already hides, and this option adds a per-pass history probe for every workload id that was ever deleted (a `Deleted` head is today excluded from `managed_targets` because nothing remains to converge). It is the option only if a time bound on physical absence is ever required.
- **A teardown stage `RetiringHistory` satisfied by the physical absence of records.** Violates: completion has no guarantee while a peer re-delivers records (the stage is satisfied, a re-delivered record unsatisfies it, retirement repeats), and between retirement and completion a replica that holds a retired record shows it. Build cost: a stage, a deletion-hydration probe per `Deleting` evaluation, a wire literal and its consumers.
- **A stage satisfied by a head fact set before the records are deleted.** Violates: bounded storage on the single-node store when the control plane crashes between the fact and the delete. Build cost: a phase payload and a stage.
- **A stage satisfied by a head fact set after the records are deleted.** Violates: R2 in the same way as the delete-first order, for the period between the delete and the fact. Build cost: a phase payload, a stage on the wire and the CLI, a second head write.
- **Keep records across redeploy (history scoped to the workload id).** Violates: an exact count for the incarnation and the explicit incarnation boundary.
- **Leave the records at deletion with no reclaim.** Violates: bounded storage (every deleted workload leaves records forever). The identity hides them on read (ADR-0435); the reclaim is what bounds the storage.
- **Retire a record together with its allocation row.** Violates: survival of retirement, the reason the family exists.
- **Delete by eviction when the next incarnation's records arrive.** Violates: bounded storage for workloads never redeclared.

## Consequences

Positive: a `Deleting` workload's history is exact until the head transaction; redeploy starts clean on every node at once; no new stage, wire literal, `DeletionFacts` field or deletion-hydration probe; completion's guarantee does not depend on delivery or on the reclaim.

Negative: the completion executor gains an observation-store call after its transaction and a typed error path that is not re-emitted; the completion transaction gains the identity advance; a boot step enumerates heads and reclaims; stale history of a finished incarnation can remain on disk, invisible, until the next boot or the next completion of the same id; the history of a deleted workload is not recoverable; on a replicated store a peer's old copy can re-deliver a record after completion; whether it is invisible and how it is reclaimed there is deferred to the replicated-store design (ADR-0435, GH #337).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0435, ADR-0436, ADR-0437, ADR-0384, ADR-0383; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
