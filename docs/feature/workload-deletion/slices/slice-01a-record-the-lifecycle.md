# Slice 01a — Record the lifecycle and guard its transitions

**Story:** US-WD-1a | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
A deployed workload has a recorded lifecycle that `workload describe` reports (`declared`), and deploy, stop and restart change it through guarded transactions, so overlapping verbs cannot corrupt it. No delete verb yet.

## IN scope
- The revision-history substrate (#397, split from #180 items 1–3): revision rows `workloads/<id>/revisions/<hash>`, a `current` head, a spec `generation`; history kept under a fixed retention bound (D10).
- Create, stop and restart each become one guarded (conditional) transaction against the head (DD-2); a lost race re-reads and decides again.
- `describe` (`GET /v1/allocs?job=<id>`) reports the lifecycle `declared`; a never-declared id still answers not found.
- Identical redeploy stays "unchanged"; a different spec for a declared id stays refused with today's conflict.

## OUT of scope
- The delete verb, route, stream, the deletion revision, Deleting and Deleted: slice 01b.
- Same-id reuse and incarnation scoping (slice 02); Services, volumes (slices 03 to 05); Pending launches (slice 06).
- The operator-tunable retention knob (#180).

## Learning hypothesis
Disproves: "conditional transactions on a head key make lifecycle changes safe against overlapping verbs, on the existing production verbs, without a second persistence mechanism." If it fails, the head carrier needs rework and slice 01b moves.
Confirms: slice 01b adds the delete on a lifecycle that already holds.

## Acceptance criteria
- A deploy records the lifecycle; describe reports `declared`; a never-declared id answers 404.
- Identical redeploy is unchanged; a different spec is refused as today; existing stop, restart and describe behavior is unchanged.
- Two overlapping lifecycle calls on one id never both commit.
- Driven through real `run_server` + `commands::deploy` + stop/restart + describe; no test-installed state.

## Dependencies
None unmet. DD-1, DD-2 (ADR-0381, ADR-0382).

## Effort and reference class
~1.5 days. Reference class: `workload restart` (ADR-0073), one existing verb gaining a guarded transaction.

## Dogfood moment
Same day: deploy a real VM Job, run two `job stop` calls at once, `describe`.

## Pre-slice SPIKE
None.
