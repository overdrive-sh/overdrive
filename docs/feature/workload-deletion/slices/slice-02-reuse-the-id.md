# Slice 02 — Reuse the id after a delete

**Story:** US-WD-2 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
A same-id deploy after a completed delete behaves as a first deploy, and the same deploy during Deleting is refused naming the state.

## IN scope
- Refusal of `deploy` for an id that is Deleting (D8), naming the state; nothing written.
- A same-id redeploy inherits nothing from the deleted incarnation (D15): fresh restart budget, no old allocations in describe, no inherited stop marker, no inherited crash facts after completion. The mechanism (the head's allocation floor) is DESIGN's.
- Delete deletes no observation rows; reclaiming their space stays with #320.
- The spec `generation` never regresses below one already issued (DD-3).

## OUT of scope
- Bounded growth or reclaim of terminal rows (#320, #337).
- VIP, `F`, dataplane (slices 04, 05) and volumes (slice 03) beyond what the id's reuse needs.

## Learning hypothesis
Disproves: "incarnation scoping makes a deleted workload's rows and Views inert without deleting rows or pulling #320's retirement design in." If it fails, readers need per-row retirement and the feature grows by a design that does not exist in this tree.
Confirms: slices 03-06 can rely on a clean id.

## Acceptance criteria
- After completion: describe shows one new allocation, restart count 0, no old allocations, no last-terminated record from the old incarnation.
- A workload whose restart budget was exhausted before the delete gets the full budget.
- An identical spec after a stopped-then-deleted workload is declared and Running, not "unchanged" and not pre-stopped.
- During Deleting: deploy refused, naming Deleting; no key written.
- The new incarnation's spec generation does not regress below one already issued.

## Dependencies
Slices 01a and 01b (the head, the deletion revision and Deleting).

## Effort and reference class
~1.5 days. Reference class: the `reopen_after_generation_bump` regression (`overdrive-store-local/tests/acceptance`), a restart-then-redeploy lock.

## Dogfood moment
Same day: exhaust a Job's restart budget on a real guest, delete, redeploy, `describe`.

## Pre-slice SPIKE
None.
