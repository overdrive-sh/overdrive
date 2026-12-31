# DESIGN review round 3 — terminal-alloc-retirement

Reviewed at `b58cc7727` (2026-12-31), after the user approved D1–D12. Four lenses, sonnet, DESIGN mode. No BLOCKER, no MAJOR.

## Adversarial (approved with minors)

- M-1. `SvidIssueFails` driving port ambiguous: pin `run_convergence_tick("svid-lifecycle", workload target)` with `Ca` scripted to fail, not the store method; record the single-Running-row equivalence as a README assumption.
- M-2. §6 contract-shape table still mentions the removed R24 in-memory index removal.
- M-3. §3.1 says "the status row's `issue_failures`" — name the `workload_svid_issue_status` row.
- M-4. `SvidFailuresConserved` / atomic clear in the model vs the stated interim (head `Deleting`, cell cleared): state the abstraction or weaken the invariant text; crash-between claim rests on executor code.
- M-5. §12.2 overstates: no fsync when no cell exists; the head read already exists (`complete_workload_deletion.rs:67`).
- M-6. Cell delete "on any node's row" contradicts the per-node single-writer rule; scope it until #337.

## Subtractive

- S-1. Key the D12 cell `(workload, incarnation, node)` as restart-history D4/D6/D11 do (incarnation-keyed visibility, accepted 2026-12-30, already a D1 precondition), read by the head's incarnation, reclaimed by restart-history's reclaim. Removes `delete_retired_svid_issue_failures` (~20 implementers), the executor change, the ordering argument and the "describe reads 0 while Deleting" exposure. Verify the retire path can learn the incarnation.
- S-2. The "stale completion never clears a Declared head" clause restates existing executor behaviour (`complete_workload_deletion.rs:67-73`; `handlers.rs:1321`); remove it, its scenario-12 clause, gate cell and §12.2 count.
- S-3. V-9, §10 S-1 narrative and the §2b "what S-1 means" paragraph serve rejected alternatives; keep one evidence line in ADR-0416.
- S-H1/H2: `scope` model variable may be replaceable by a lease-release environment action; `SvidIssueFails` sits in mains that do not need it.

## Security

No findings. X-H1 (bug-hunter lens): a retire running after the executor's clear would orphan a cell on a `Deleted` workload.

## Performance

- P-1. Stated serial Quint time ~328 s vs recorded 341.1 s; the 1,000,000-state ceiling cannot be checked because no state counts are recorded.
- P-H1. `tar-safety` peaks at 2,241 MiB, above the stated 2 GiB heap, and `checks.toml` declares no `heap_mb`.
- P-H2. Cell key layout must be prefix-ranged by workload. P-H3 backlog retire size moot under greenfield.

## Resolution (2026-12-31)

Every finding was checked against HEAD and restart-history's artifacts. Nothing the user approved (D1 to D12) changed in outcome; D12's mechanism for "gone with the workload" changed from an executor delete to incarnation visibility plus restart-history's existing reclaim (see S-1).

- **S-1, adopted.** The retire path learns the incarnation from the allocation row it removes: restart-history D11 (ADR-0437, accepted 2026-12-30, already inside the D1 gate) stamps `incarnation` on every row, and `retire_allocations` already reads that row in its transaction. The cell is now `(workload, incarnation, node)`, read by the head's incarnation (the handler already decodes the head, `handlers.rs:1927-1929`), reclaimed by `retire_workload_history`. Removed: `delete_retired_svid_issue_failures` (about 20 implementers), the executor step and its ordering argument, the "describe reads 0 while Deleting" exposure. One cost, stated: the reclaim is a clause this feature pins on restart-history's `retire_workload_history` (a method that feature delivers; restart-history's artifacts were not edited; DELIVER adds the family in the step that adds the table).
- **S-2, adopted.** The "stale completion never clears a Declared head" clause, its scenario-12 clause, gate-table clause and §6 cell are removed; the executor behaviour it described is existing (`complete_workload_deletion.rs:67-73`) and the executor no longer touches the cell.
- **S-3, adopted.** V-9, the §10 S-1 narrative and the "what S-1 means" paragraph are removed; ADR-0416 keeps the evidence line.
- **S-H1/H2, rejected.** Replacing `scope` by a lease-release environment action or dropping `SvidIssueFails` from mains that do not need it would remodel working, model-checked actions to save seconds inside an already-recorded 145 s budget; no correctness or reachable-failure gain. Raised by the reviewer as a hint, not a defect.
- **M-1, adopted.** `SvidIssueFails` is pinned to `run_convergence_tick("svid-lifecycle", <workload target>)` with `Ca` scripted to fail; the one-Running-row equivalence is a README assumption.
- **M-2, adopted.** The §6 R24 index removal is deleted from the `RetireAllocations` executor row.
- **M-3, adopted.** §3.1 names the `workload_svid_issue_status` row.
- **M-4, resolved by S-1.** With the incarnation key the completion's head transaction is the single atomic point at which the visible total is `0`, so the model's one atomic completion step is that transaction; no interim state exists. README states the abstraction. Only two comments in `terminal_alloc.qnt` changed; the model logic did not, and the evidence was re-recorded.
- **M-5, adopted.** §12.2 no longer claims a completion fsync or head read for D12: the completion executor gains nothing.
- **M-6, resolved by S-1.** No cell delete exists; each node still writes only its own cell, and the single-node limit is tied to GH #337 in §3.1b.
- **X-H1 (retire after deletion completes?), no.** `RetireAllocations` runs only inside an awaited evaluation of `workload/<id>`; `CompleteWorkloadDeletion` is emitted only once no row is held; a `Deleted` target is never evaluated again; a late writer cannot recreate a row (D5, D11). Even a hypothetical late retire would write a cell of the finished incarnation, invisible and reclaimed. Written into §3.1b "Interleaving with deletion".
- **P-1, adopted.** Serial time is stated as measured (343.9 s on the re-record, previously 341.1 s); the 1,000,000-state ceiling is dropped because no state count is recorded, and the time ceilings are the budget.
- **P-H1, adopted.** `checks.toml` declares `heap_mb = 4096` and `workers = 4` for `tar-safety` (peak 2,232 MiB on the re-record).
- **P-H2, adopted.** The cell key layout is pinned prefix-ranged: `workload_id ‖ 0x00 ‖ incarnation (u64 BE) ‖ node_id ‖ 0x00`.
- **P-H3, no action.** Moot under the greenfield single cut (no pre-retirement backlog exists).

Quint: re-recorded on metal, 20 of 20 checks met `expect`, `verify-evidence` passes; `tar-safety` 145.0 s, liveness 26.0 s, hazards 17.7 to 19.2 s, runs 3.9 to 4.4 s.
