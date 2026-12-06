# Slice 01 — Delete a volume-less Job (walking skeleton)

**Story:** US-WD-1 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
Ana deletes a running or stopped Job through real `serve` and the new verb and watches it go: Deleting, then reported deleted, with nothing of it left on the node.

## IN scope
- `overdrive workload delete <id>` and `DELETE /v1/workloads/:id` (R1): waits and streams progress by default, `--detach` returns once accepted.
- The revision-history substrate (#397 (split from #180 items 1–3)): revision rows `workloads/<id>/revisions/<hash>`, a `current` pointer, a spec `generation`; delete appends a deletion revision and repoints `current`; history kept under a fixed retention bound (D10).
- A Deleting state visible to `workload describe` from acceptance until completion (D7), then describe reports the workload as deleted instead of 404; the workload stays a managed target until done (OQ1).
- Allocations of a Running, stopped or crash-looping Job end; completion last; non-revision live keys removed structurally (D10).
- A bounded deletion audit record, separate from state rows, actor `unattributed` (D16).
- Never-declared id refused with a named error; repeat delete accepted and idempotent; other workloads untouched.
- Inputs are volume-less workloads only; the volume refusal and `--volumes` arrive in slice 03.

## OUT of scope
- Services (VIP, `F`, dataplane, DNS): slices 04, 05. Volumes and `--volumes`: slice 03. Same-id reuse and incarnation scoping: slice 02. Pending launches and restart mid-delete: slice 06.
- The operator-tunable retention knob (#180), the audit design beyond this record (#265), authorization (#81).

## Learning hypothesis
Disproves: "a deletion revision plus `current` pointer can carry an observable, restart-safe Deleting lifecycle on the existing reconciler primitives without a second persistence mechanism." If it fails, the revision carrier needs rework and every later slice moves.
Confirms: slices 02-06 add owner-side teardown on one proven lifecycle.

## Acceptance criteria
- Delete of a Running Job ends with describe reporting it deleted and no VMM, cgroup scope or run directory left.
- describe reports Deleting throughout; never deleted while an allocation is ending.
- The deletion revision and audit record exist; no non-revision live key remains (asserted through the intent store port).
- `web` (another Service) keeps Running with its VIP and name.
- Driven through real `run_server` + `commands::deploy` + the verb; no test-installed state.

## Dependencies
None unmet. OQ1, OQ6, OQ9, OQ10 are DESIGN's. The GC branch (`workload_lifecycle.rs:~797-830`) already stops Running rows.

## Effort and reference class
~3 days (top of the carpaccio bound: the revision substrate plus verb, route, reconciler enqueue and audit). DESIGN may split the substrate into its own slice ahead of the verb. Reference class: `workload restart` (ADR-0073), one verb, one route, one intent-store txn, one reconciler enqueue.

## Dogfood moment
Same day: `deploy` a real VM Job on Lima/metal, delete it, `describe`. Production data: a real Cloud Hypervisor guest, not a stub driver.

## Pre-slice SPIKE
None; the hazard is design (OQ1), settled in DESIGN.
