# fix-workload-delete-revision-eviction — evolution record

**Finalized:** 2027-01-02. **Scope:** bugfix. **Closes:** [#397](https://github.com/overdrive-sh/overdrive/issues/397).

## Summary

Workload lineage storage (ADR-0381) bounds revision rows per workload id at
`WORKLOAD_REVISION_RETENTION = 12`. A delete appended its `DeletionRequested`
revision and moved the head without evicting, so a workload already at the
bound held 13 rows for as long as its delete stayed `Deleting`. Completion
trimmed the extra row later, which is why the existing bound test, counting only
after completion, never saw it.

Root cause: eviction was opt-in per append path. Create and completion called
`revision_retention::evicted_revisions`; delete did not.

RCA: `docs/feature/fix-workload-delete-revision-eviction/deliver/rca.md`.

## Decisions

- **2027-01-01 — the stronger fix (user ruling).** Rather than adding the missing
  call to delete, one crate-private builder, `revision_append_ops`, returns the
  revision `Put` together with its eviction `Delete`s. Create and delete both use
  it. On delete the prefix scan runs inside the guarded retry loop after the head
  read, covered by `Require(head)`.
- **2027-01-02 — remove completion-time eviction (user ruling, review round).**
  Once both appends evict, the row count never exceeds the bound, so completion's
  eviction could never remove a row, and the protect sets could never match an
  eviction candidate: the rows the head and a `DeletionRequested` row name always
  carry the newest generations, and eviction takes the oldest. Completion's
  eviction, the `protect` and `appended` parameters, and a completion test that
  reached the old path only by writing 14 rows into the store were removed. The
  retention rule in `docs/feature/workload-deletion/feature-delta.md` now says
  create and delete evict and completion evicts nothing.

## Work completed

| Commit | Change |
|---|---|
| `3df39c43e` | Regression and lineage tests: pending delete keeps the bound; head generation monotone (proptest); revision key is the content hash of its stored bytes; eviction on every append path |
| `bb0a9771f` | Fix: `revision_append_ops` shared by create and delete |
| `277b89778`, `abe65d043` | Removal of completion-time eviction and the protect sets; its seeded test deleted |
| `4532037a9` | Feature-delta wording for the retention rule |
| `83b41907e` | Test tightening from review: contract-shape tag, reproducible proptest seed, fewer cycles, redundant check and superseded bounded-cycles test removed |

DES integrity: both steps have complete traces (`des-verify-integrity`).

## Evidence

- Before the fix, `a_pending_delete_keeps_the_revision_bound` failed with 13 rows
  retained against 12, and the every-append-path test failed keeping generation 2.
  Both pass after the fix.
- Full `overdrive-control-plane` suite on native metal after the fix: 2050 of
  2051 passed. The one failure,
  `outstanding_launch::with_no_intent_boots_closer_ends_the_pending_row_as_lost_with_the_control_plane`
  (restart-history-across-replacement, unrelated to revisions), passed on re-run.
  Workspace clippy `-D warnings` and the crate's doctests were clean.
- After the removal and the test tightening: the workload-deletion and
  completion tests passed (83 of 83) with crate clippy clean.

## Finalization rulings

- **EDD expectation:** none. Revision rows are not exposed through any operator
  surface, so the property is covered by tests only.
- **Website docs:** no change. `website/content/docs/how-to/delete-a-workload.mdx`
  already states at most 12 revisions per id; it is now also true while a delete
  is pending.
- **Blog post:** none. A small bugfix gives readers nothing new to learn.
- **Issues:** #397 closed with the lineage storage summary; `observed_generation`,
  the operator retention setting and rollout readers remain with #180; the head's
  incarnation id comes with restart-history-across-replacement (D11).

## Lessons

- A bound enforced by each caller remembering a helper call drifts the moment a
  new append path is added. Putting the eviction in the one builder every append
  uses removed the cause, and it also exposed the completion-time eviction as
  dead.
- A test that counts rows only after completion cannot see a state that exists
  only while a delete is pending. Sample the state the contract covers.

## Issues encountered

- SSH resets to the metal box and GitHub during the run; retried.

## Metal cleanup

Done 2027-01-02. No evidence needed pulling. This worktree's remote checkout on the metal box (`overdrive-worktrees/0af15a34…`, 59 GB including its `target/` build output) was removed in exclusive run `68fb229464333740e85649b4`, with no process of it running. The session files (`.nwave/des/deliver-session.json`, `deliver/.develop-progress.json`) were removed.
