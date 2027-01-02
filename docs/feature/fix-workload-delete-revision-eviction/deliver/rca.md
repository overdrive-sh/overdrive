# Workload delete appends a revision without evicting — RCA and approved fix

## Defect

Workload lineage storage (ADR-0381, `docs/feature/workload-deletion/feature-delta.md`)
bounds revision rows per workload id at `WORKLOAD_REVISION_RETENTION = 12`
(`crates/overdrive-core/src/aggregate/lineage.rs:28`). The design requires
eviction of the lowest generations beyond the bound "in the same transaction as
any append (create, delete and completion alike); it never removes the row the
head names or the Declared revision a `DeletionRequested` row names"
(`feature-delta.md:788`; delete row of the head-transition table `:799`).

`decide_and_commit_delete` (`crates/overdrive-control-plane/src/handlers.rs:1432`,
`Declared` arm `:1447-1480`) commits `Require(head)`, `Require(route_set)`,
`Put(revision)`, `Put(head)` (`:1458-1477`) and computes no eviction. A workload
holding 12 revision rows therefore holds 13 while its delete is `Deleting`;
completion (`complete_workload_deletion.rs:109-114`, `:145-170`, appended = 0)
trims it later. The existing test
`revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles`
(`tests/integration/workload_deletion/delete_a_workload.rs`) counts rows only
after completion, so it never sees the overshoot.

## Root cause

Eviction is opt-in per append path. The shared helper
`revision_retention::evicted_revisions(store, id, appended, protect)`
(`revision_retention.rs:42-63`) exists, create calls it through
`evicted_by_append` (`handlers.rs:1102-1113`, txn Deletes at `:654`) and
completion calls it directly, but nothing forces an append path to call it —
the delete path forgot.

## Approved fix (user ruling 2027-01-01: "the stronger fix")

Make appending a revision without its eviction unwritable, rather than adding
the missing call:

- One crate-private function builds the ops for appending a revision: the
  revision `Put` together with the eviction `TxnOp::Delete`s computed by
  `revision_retention::evicted_revisions` with `appended = 1`. Create and delete
  both use it; no append path builds a revision `Put` by hand.
- Protected rows match completion's: the head's named revision and, on delete,
  the `Declared` revision the delete withdraws (`read.head.revision`).
- The eviction ops commit in the same `txn` as the revision and head puts. The
  pre-txn scan sits inside the guarded retry loop after the head read and is
  covered by `Require(head)`, as on create (every append moves the head).
- Completion appends no revision and keeps calling the helper directly with
  `appended = 0`.
- The "no new public API" constraint from the original brief is withdrawn by
  the user; the change is crate-private anyway.

## Tests (user-requested in the brief)

1. Regression (RED at HEAD with 13 rows): with 12 retained revisions, a delete
   left `Deleting` (completion not run, e.g. `hold_allocation_stops()`) leaves
   exactly 12 revision rows; the oldest generation is the one evicted; the
   delete's own `DeletionRequested` revision and the protected rows remain.
   Integration lane, `#[overdrive_test(guest = "cgroup-default")]`, in
   `delete_a_workload.rs`.
2. Proptest: the head generation is strictly monotone over an arbitrary
   sequence of declare, identical redeploy, delete and complete, including
   redeclare after delete.
3. A revision row's key equals the content hash of its stored archived bytes
   (generation included), on create and on delete.
4. Eviction on every append path removes the oldest generations and never a
   protected row.

No existing test covers 2–4 (the fixed-sequence test and
`reuse_the_id.rs:55` cover monotonicity only for fixed sequences). Placement per
`.claude/rules/testing.md`: pure tests `host_pure`; tests that boot `serve` or use
the real store go in the owning crate's integration lane with a guest placement.
Everything runs on metal (`cargo xtask metal run -- ...`), foreground, never piped
through `tail`/`head`.

## Risk

Low. Behaviour changes only when a workload holds 12 rows at append time; one
prefix scan per delete (cold path). The delete's two-hop reads need only the
`Declared` and `DeletionRequested` rows, both protected.

## After delivery

Close GitHub issue 397 per the original brief
(`.context/attachments/b5kF90/lineage-delete-eviction-bugfix.md` § "Close the issue").
