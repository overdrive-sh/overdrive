# Slice 01b — Delete a volume-less Job (walking skeleton)

**Story:** US-WD-1b | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
Ana deletes a running or stopped Job through real `serve` and the new verb and watches it go: Deleting, then reported deleted, with nothing of it left on the node.

## IN scope
- `overdrive workload delete <id>` and `DELETE /v1/workloads/:id` (R1): waits and streams progress by default, `--detach` returns once accepted.
- Delete appends a deletion revision and moves the head to Deleting, on the head and revision rows from slice 01a.
- A Deleting state visible to `workload describe` from acceptance until completion (D7), then describe reports the workload as deleted instead of 404; the workload stays a managed target until done.
- Allocations of a Running, stopped or crash-looping Job end; completion last; at completion the non-revision live keys are removed structurally (D10).
- A bounded deletion audit record, separate from state rows, actor `unattributed` (D16); no operator read surface until #265.
- Never-declared id refused with a named error; repeat delete accepted and idempotent; other workloads untouched.
- Inputs are volume-less workloads only; the volume refusal and `--volumes` arrive in slice 03.

## OUT of scope
- The head, revision rows and guarded transitions: slice 01a.
- Services (VIP, `F`, dataplane, DNS): slices 04, 05. Volumes and `--volumes`: slice 03. Same-id reuse and incarnation scoping: slice 02. Pending launches and restart mid-delete: slice 06.
- The operator-tunable retention knob (#180), the audit design beyond this record (#265), authorization (#81).

## Learning hypothesis
Disproves: "a deletion revision plus the head can carry an observable, restart-safe Deleting lifecycle on the existing reconciler primitives without a second persistence mechanism." If it fails, the carrier needs rework and every later slice moves.
Confirms: slices 02-06 add owner-side teardown on one proven lifecycle.

## Acceptance criteria
- Delete of a Running Job ends with describe reporting it deleted and no VMM, cgroup scope or run directory left.
- describe reports Deleting throughout; never deleted while an allocation is ending.
- The deletion revision and audit record exist; at completion no non-revision live key remains (asserted through the intent store port).
- `web` (another Service) keeps Running with its VIP and name.
- Driven through real `run_server` + `commands::deploy` + the verb; no test-installed state.

## Dependencies
Slice 01a. The GC branch (`workload_lifecycle.rs:~797-830`) already stops Running rows.

## Effort and reference class
~1.5 days. Reference class: `workload restart` (ADR-0073), one verb, one route, one intent-store transaction, one reconciler enqueue.

## Dogfood moment
Same day: `deploy` a real VM Job on Lima/metal, delete it, `describe`. Production data: a real Cloud Hypervisor guest, not a stub driver.

## Pre-slice SPIKE
None; the mechanism is settled in DESIGN (DD-1, DD-5).
