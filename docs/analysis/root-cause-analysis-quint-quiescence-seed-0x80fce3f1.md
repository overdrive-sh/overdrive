# RCA: `quint_quiescence` diverges on seed `0x80fce3f1`

Test: `quint_quiescence::quiescence_quiesce_conf_randomized`
(`crates/overdrive-control-plane/src/quint_quiescence.rs`), spec
`specs/quint/guest-flow-owner/quiescence.qnt`, main `quiesce_conf`.
Reproduced on metal (`QUINT_SEED=0x80fce3f1`, `QUINT_VERBOSE=1`); logs in
`.context/workload-deletion/quiesce-{2,3,4-mask-off}.log`.
No GitHub issue or ADR covers it (`gh issue list --state all --search quiescence`: #421, #310, #374, #307, none relevant).

## Symptom

Trace 60, step 18 (`RepFail(C1)`), `State invariant failed` (quint-connect state compare, not a spec invariant):

| | spec | implementation |
|---|---|---|
| cnt | 2 | 1 |
| rec C2 | held | idle |
| att C2 | 2 | 0 |

Steps 10-18 of the trace: `Damage(C2)`, `RecQuiesce(C2)`, `Damage(C1)`, `ForeignRestore`, `RecQuiesce(C1)`,
`RepFail(C2)` (round 2 = {C1 pending, C2 pending}), `RecRepair(C2)`, `RecRedo(C2)`, `RepFail(C1)`.
States matched through step 17; they diverge at the round barrier (step 18).

## Why (5 whys, evidence)

1. At the barrier the implementation restored C2's hold (C2 reported healthy); the spec says C2's post-repair audit
   failed and counts an attempt. [diff above]
2. The production post-repair audit for C2 (`run_shared_network_recovery_attempt`, `lib.rs` ~1633:
   `healthy = finding.is_none_or(|f| f.component > component)`) returned no finding although C1 (`FlowListeners`)
   is still damaged. The spec's `RecRedo(C2)` requires `findingBlocks("C2", "C1")`, i.e. a finding of C1.
3. `audit_shared` (`guest_network.rs` ~1463-1486) skips the `FlowListeners` check while
   `repairs_in_flight` contains `FlowListeners`. In round 2 C1's repair is in flight (parked at `bind_listener`;
   step 18's `RepFail(C1)` decides that very parked repair), so C1's damage is invisible to C2's audit.
4. The skip is a designed contract, not an accident: feature-delta decision 3 (REPAIRKEY1, commit 6934d2b5f):
   "`audit_shared` reads `snapshot()` to skip components under repair". An audit must not report a component whose
   task is being replaced as damaged.
5. Root cause: the spec's audit abstraction (`auditFinding` = first damaged component of all components) does not
   model the in-flight skip. The model is stricter than the designed production audit. It only bites when a
   later component's post-repair audit runs while an earlier damaged component is still mid-repair in the same
   round, which random traces reach rarely (hence a seed-specific failure). The same family of seeds earlier
   exposed a real defect (REPAIRKEY1); this one does not.

Falsification experiment: with the `FlowListeners` skip temporarily disabled in `audit_shared` (edited, run, reverted;
tree clean afterwards), seed `0x80fce3f1` PASSES (`quiesce-4-mask-off.log`). Prediction made before the run: pass.
This confirms the mask as the sole cause of this divergence.

## Classification: spec gap (not a driver defect, not a production defect)

- Driver: handlers call the production owner; the projection reads the owner's pinned observation accessors. The
  driver cannot make production report a finding it does not produce, and must not fake it.
- Production: safe. C2's own hold is restored only after C2 repaired and audited clean of everything the audit
  can see; C1 keeps its own hold, so `cnt > 0`, latch stays set and forwarding stays quiesced (impl cnt 1, latch true).
  Safety invariants hold. C1's failure is judged by C1's own attempt in the same barrier.
- Spec: `specs/quint/` is DESIGN-owned, not edited here.

## Proposed fix (owner: DESIGN / quint-modeler)

Model the audit's in-flight skip: `auditFinding` ignores a component `d` that has a repair in flight, i.e.
`rec.get(d) == "held" and resultPending(d)` (its repair task is running; once repaired, `rec == "repaired"` and the
claim is released, so it is visible again). `findingBlocks` / `startsFinding` then use that masked finding. Re-run
the checks, add the hazard/named run per the one-hazard-per-decision rule (e.g. extend
`PostRepairAuditFailureCountsAttempt`'s sibling with an earlier-component-mid-repair case expecting C2 restored while
C1 stays held), then re-record evidence. If DESIGN instead wants the stricter semantics (C2 must not restore while an
earlier component is damaged even mid-repair), the production owner of the change is the guest-network
owner/supervisor (`audit_shared` skip or the supervisor's `healthy` rule), with the cost that C2's attempt budget is
charged for C1's failure; that is a contract change needing user approval.

No code changed; no driver or production fix committed.
