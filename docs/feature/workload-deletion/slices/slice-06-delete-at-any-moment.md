# Slice 06 — Delete at any moment

**Story:** US-WD-6 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
A workload in any lifecycle state is deletable, and a `serve` restart at any point of a delete finishes it without the operator.

## IN scope
- Pending launches (including one waiting for a volume claim) and crash-backoff allocations are superseded and ended in Tier 1 (the GC branch skips Pending and Draining today; DD-5). Draining and waiting-for-capacity rows cannot be produced by the Sim; their evidence is the pure planner property over observed rows (a unit proxy; review M3, 2026-12-07).
- `workload restart`, `deploy` and `tunnel` on a Deleting id refused naming the state.
- E3 across a crash: no `--volumes` erase overlaps a live launch.
- A seeded `overdrive-sim` invariant that a delete converges from any interleaving of launch, restart request, crash and `serve` restart.

## OUT of scope
- New teardown owners (slices 03-05 own theirs); node loss and multi-node (#366).

## Learning hypothesis
Disproves: "each owner's teardown, built restart-safe in its own slice, composes safely when the delete interrupts a launch or a restart." If it fails, the Deleting carrier (deletion revision and head) lacks a gate and the Lifecycle Gate Ownership table is wrong.
Confirms: D11 holds for the composed system, not per component.

## Acceptance criteria
- A delete issued while describe shows Pending behind a volume claim ends with nothing Pending and the workload reported deleted.
- A `serve` restart after acceptance, after the allocation ended, and during volume erase each finishes without the verb repeated.
- `workload restart` on a Deleting id is refused.
- Seed printed on failure; fault stimulus, oracle and evidence tier recorded per `testing.md` § DISTILL composed-behaviour gate.

## Dependencies
Slices 01a, 01b, 03 (E3), 05. Fault-injection discipline: `testing.md` § "DISTILL — prove composed system behavior under deliberate failure".

## Effort and reference class
~1.5 days. Reference class: `workload_gc_absent_intent` and `volume_launch` invariants (`overdrive-sim/src/invariants`).

## Dogfood moment
Same day: kill `serve` at each stage of a delete of a real VM workload with a volume and watch it finish on boot.

## Pre-slice SPIKE
None.
