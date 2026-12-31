# DESIGN review round 1 — terminal-alloc-retirement

Reviewed at `321e0becb` (2026-12-31). Four lenses, model sonnet, DESIGN mode.

## Adversarial (nw-solution-architect-reviewer)

- **B1 (BLOCKER).** restart-history-across-replacement requires retirement to remove the shim's intended-end index entry unless its ruling R24 replaces the index. If R24 keeps it, `retire_allocations` (ADR-0415, feature-delta §3.1) needs a fifth effect, possibly in another store, so its atomic one-mutation contract is falsifiable by an open decision. Pin the index behaviour for both R24 outcomes or sequence D4 behind R24.
- **M1.** §2a understates option R under D8: with the floor removed (`lineage.rs:111-118` filters by floor today) a recreated orphan row is in scope for a same-id redeploy and `start_rules` runs over it. D5 and D8 are not coupled in ADR-0420 or §2a.
- **M2.** `ObserverRead`/`ObserverWrite` and `CrashAfterPersist` have no pinned driving port: `handle_exit_event` is private (`exit_observer.rs:501`, read `:506`, write `:592`); `run_convergence_tick` has no persist-to-dispatch fault port. Pin ports or mark the actions model-only.
- **M3.** §4 "Changed assumptions" paraphrases the superseded teardown contract ("ADR-0381 family; confirm in DELIVER") instead of quoting it; ADR-0384's text does not say "deletes no observation row".
- **M4.** V-5 conflicts with scenario 8: with the intent withdrawn (`workload_lifecycle.rs:1076-1119`) `hydrate_service_lifecycle_actual` returns empty allocs (`service_lifecycle.rs:1011-1017`) while Running rows exist, so the D6 prune clears dedup markers of live allocations. Show unreachable or add the completeness guard ADR-0418 rejected.
- **M5.** "Occurrence-bearing facts survive" holds only once restart-history delivers (its D13–D19 still proposed; records keep newest 10, GH #429). No gate enforces the delivery order.
- Minor: m1 ADR-0415 joins two decisions (atomic retire; probe write no-op); m2 ADR-0417 embeds a test obligation; m3 D8 has no hazard of its own; m4 ADR-0420 does not address persisted Views of a deleted workload; m5 §3.8 census omits `alloc_lifecycle_occurrences`; m6 the probe-clause window rests on code reading; m7 row bound has no numeric ceiling for a never-releasing holder; m8 V-9/P-3 unmeasured.

## Subtractive

- **S-1.** Guard (f) and `host_artifacts` cover run dirs and clones, which `plan_reclamation` already discards with no row (`vm_reclamation.rs:182-192`, `action_shim/reclamation.rs:426-444`). Only a cgroup scope needs a row. Narrow to scopes.
- **S-2.** Store-side `RetirementRefused` and `RetireOnlyTerminal` defend a terminal→non-terminal transition no writer produces; the invariant has no hazard. Drop it or give it a hazard (or keep the store check as planner-bug defence and drop the invariant).
- **S-3.** `ArtifactSafety` is implied by `LeaseSafety` (spec says so); remove.
- **S-4.** P-3 (exclusive benchmark) has no user ruling and gates nothing; surface it as a user decision.
- Hypotheses: S-H1 probe clause alternative; S-H2 D5 window may close before any retirement can be named (artifacts clear only after VMM exit) — a trace of observer vs `stop_alloc` ordering would settle it.

## Security

- **X-1.** D8 relies on "a late writer cannot recreate a row", which holds only under D5 = K. Under R + D8 a stale terminal row of a deleted incarnation can fence, veto or count against a same-id redeploy (a Job can look already finished). Couple the rulings.
- X-H1: a holder that never releases pins deletion forever (failure-shape change vs today's leak); guest-triggerability unproven.

## Performance

- **P-1.** Retirement-candidate hydration calls whole-node `VmHostState::observe` (`vm_host_state.rs:117-138`, one `cgroup.procs` read per scope, up to 16,384 scopes per `MAX_GUEST_NETWORK_ATTACHMENTS`) per evaluation to learn about ≤ ~6 ids; today only vm-reclamation calls it, once per 30 s. Requests a comparison of whole-node observe vs per-id existence probe vs one shared observation per tick.
- **P-2.** §12 budget misstates the per-evaluation read set: hydration is a node-wide `alloc_status_rows()` scan and decode (`observation_backend.rs:841-874`), O(W·R_node) per resync pass; neither before nor after is budgeted. Quint serial sum is ~3.3 min, not ~2.5.
- P-H1: ordinary delete latency rises by ≥ 2 evaluations, possibly up to 60 s; unblocked path unmeasured.

## Resolution (architect, after round 1)

Every finding was checked against HEAD and the artifacts. Everything stays PROPOSED. Revised: `feature-delta.md` (rewritten), ADR-0415, ADR-0416, ADR-0417, ADR-0418, ADR-0419, ADR-0420, ADR-0434; new ADR-0448; `specs/quint/terminal-alloc-retirement/` (modeler, re-recorded, 19 of 19 checks met `expect`). Review round 2 is still owed on the revised artifacts.

Discrepancy surfaced for the user: restart-history's artifact at HEAD records D13 to D20 and R14 to R28 as accepted on 2026-12-31 under a standing ruling; the user position given to this design is that they are open. The design states its contract under each outcome of every ruling it touches (feature-delta 2a).

| Id | Disposition |
|---|---|
| B1 | **Fixed.** The index is process-local in the shim, so under R24 (a) it is never a fifth store effect and `retire_allocations` keeps its four-family atomic contract. The retire executor removes the named ids from the index after `Ok` under (a) and does nothing under (b), where restart-history records the intent in the intent store and deletes the index (feature-delta 3.3, 2a). Retirement names only terminal rows, so no live index entry is ever removed. |
| M1 | **Fixed, and corrected beyond the finding.** D5 and D8 are presented as coupled with a four-row table (2a). The floor does not protect against a recreated row (completion raises it from surviving rows; a row recreated afterwards is above it), so D8 is offered only with D5 = K; ADR-0420 states it. |
| M2 | **Fixed.** `ObserverRead`/`ObserverWrite` (private unit of work, no port can split it) and `CrashAfterPersist` (no persist-to-dispatch fault port) are model-only: kept in the safety, hazard and liveness mains, excluded from the conformance main; their two runs run on `tar_main`. Every remaining conformance action has a pinned driving port (8.). The D5 clause is conformance-tested at the store's `write_alloc_lifecycle`. The "retire request" projection row is removed (retirement is observed through `alloc_status_rows()`). |
| M3 | **Fixed.** Changed assumptions quotes ADR-0384 (Consequences and Decision), ADR-0414 (Decision, Consequences and the rejected alternative, re-tested), ADR-0104's status note and ADR-0385 verbatim. The draft's "ADR-0381 family" clause did not exist and is removed. ADR-0414's rejection of removing the floor rested on a missing row-removal operation and teardown stage, which D4 and D7 supply: premise re-tested. |
| M4 | **Fixed by showing unreachable, and by removing the scenario that assumed otherwise.** An empty `ServiceLifecycle` listing needs an absent intent; the body is deleted only in the completion transaction, which needs no `Running`, `Pending` or `Draining` row; the branch of `WorkloadLifecycle` for a withdrawn intent has no production producer (`hard-delete, multi-node drain, crash-recovery surgery`). Scenario 8 defended that state and is removed (premise ungrounded); the planner still appends retirement uniformly. V-5 now carries the trace. |
| M5 | **Fixed.** D1 depends on restart-history D1, D2, D4, D5 (accepted 2026-12-30; none in R14 to R28). The bound is stated: newest 10 records, exact count (GH #429). Enforcement (12.1): roadmap precondition, scenario 11 reading the record family (cannot compile or pass before it exists), and a rejected production-code gate with the reason. |
| m1 | **Fixed.** ADR-0415 keeps the retire operation; the probe-write clause is ADR-0448 (D11) with its own alternatives. |
| m2 | **Fixed.** The proptest sentence is removed from ADR-0417; the obligation stays in feature-delta 3.4. |
| m3 | **Fixed.** A hazard for D8: a second check on the existing hazard main `tar_bugCompleteBeforeRetire` against `OrdinalNeverRegresses`; it violates as expected (296 states, 15.6 s). |
| m4 | **Fixed.** ADR-0420 Consequences and G-3: the `WorkloadLifecycle` per-allocation maps are empty after the completion tick; `ServiceLifecycle` keys of retired ids are inert because ids never recur; the residue is feature-delta 11, item 3. |
| m5 | **Fixed.** The census (3.8) states that `alloc_lifecycle_occurrences` has no production reader (only tests and the sim invariant `terminal_contention`). |
| m6 | **Kept, stated honestly.** The probe-clause window rests on code reading; no wedged-prober measurement exists and none is requested. ADR-0448 and V-2 say "reachable by code, not observed, rate unmeasured". The mechanism costs one point read in an existing transaction. It is part of D11, which the user may reject. |
| m7 | **Fixed.** Numeric ceiling: pinned rows (leased) are at most `MAX_GUEST_NETWORK_ATTACHMENTS` = 16,384 node-wide, because a Retiring lease still counts toward the admission cap and a full pool refuses launches. In ADR-0417, 3.4, 12.2. |
| m8 | **Fixed.** V-9 (host read) is now the contract-shaping item with spike S-1 specified (10); P-3 is removed; the budgets in 12.2 are stated as unmeasured where they are. |
| S-1 | **Fixed (verified).** `plan_reclamation` discards a run dir or clone with or without a row (gated on the supervision claim); only a scope needs a row. Guard (f) and `host_artifacts` narrow to `scoped_allocations`; run dirs and clones are not guards. This also removes the 60 s worst case of the wake table. |
| S-2 | **Fixed by removal.** `RetirementRefused`, the store-side terminal check and the invariant `RetireOnlyTerminal` are dropped. The exposure (a planner defect removes a live row) and its gate (planner proptest: named subset of terminal rows) are stated; keeping the check is recorded as an alternative in ADR-0415 for the user. |
| S-3 | **Fixed by removal.** `ArtifactSafety` is deleted; the run `HostArtifactHolderStaysThenRetires` was a trace duplicate of the lease run under the model's coupling and is deleted. |
| S-4 | **Fixed.** P-3 is gone. The replacement spike S-1 is surfaced to the user as a decision with its run form (ordinary spike-scratch run, not exclusive) and the user decides whether it runs and whether exclusive admission is wanted. |
| S-H1 | **Evaluated, clause kept.** Alternatives (await the in-flight tick; sweep orphan probe rows later; stop the runner earlier; do nothing) are recorded in ADR-0448 with the requirement each violates; none is as correct as the conditional write. |
| S-H2 | **Traced; D5 premise corrected.** At HEAD a stop or delete emits no `ExitEvent` (`vm_driver.rs:2157`, `:2725`, `:2750`), so the delete path has no observer write; only a natural exit racing a delete reaches the window, and no guard orders it because the scope and lease are gone before the event is sent. The window widens to a store outage under restart-history R14/R27 as recorded. K stays the recommendation; R is correct only if those are not accepted (2a, ADR-0434, V-4). |
| X-1 | **Fixed.** Coupling table (2a); ADR-0420 states that D8 is offered only with D5 = K. |
| X-H1 | **Fixed (stated, bounded, not eliminated).** A holder that never releases pins deletion visibly instead of leaking silently; bound 16,384 pinned rows node-wide; guest-triggerability unproven, same trigger as the leak today; completing after a bound would orphan the lease (G-3, ADR-0419). |
| P-1 | **Fixed in design; one spike owed.** The guard needs only scope presence for at most about six ids. Options A (drop the guard, rely on the lease: V-12), B (new `VmHostState::scopes_present`, per-candidate lookups; pinned in 3.4a with its contract and six implementers) and C (`observe()` narrowed). B is recommended and not acceptable before S-1 (hypothesis, prediction, falsification in 10); not run. |
| P-2 | **Fixed.** 12.2 states the node-wide `alloc_status_rows()` scan and decode per evaluation (W x R_node per resync pass), before (unbounded R_node) and after (retained rows plus at most 16,384 pinned). Serial Quint time corrected from 2.5 to about 3.5 minutes (210 s after the revisions). |
| P-H1 | **Fixed (stated, unmeasured).** The 60 s case is gone with S-1 (run dirs and clones no longer guard); ordinary delete costs two more evaluations, each `Immediate`, no timer. |
