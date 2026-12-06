# Quint findings, round 2: workload deletion protocol

Subsystem `specs/quint/workload-deletion/`. Metal host only (native substrate); `--record` then `verify-evidence`, evidence pulled back to `specs/quint/workload-deletion/evidence`. Decision-to-ADR mapping (present tense): DD-1 = ADR-0381 (lineage and head) + ADR-0389 (declaration removed in the completion transaction), DD-2 = 0382, DD-4 = 0384, DD-5 = 0385, DD-6 = 0386, DD-7 = 0387; DD-3 (0383), DD-8 (0388) and DD-9 have no protocol rule.

## Changes this round

- New hazard `bodyAtDelete` (DD-1, ADR-0389): `DeleteCommit` removes the declaration (body and `/stop`) instead of leaving it to `TickComplete`; `ServiceSync` (`ServiceLifecycle`'s hydration) needs the body (a no-op in the unweakened model, where the body exists whenever the head is Declared or Deleting). Instance `wd_bugBodyAtDelete` (Service, `create` and `delete`, `NA = 2`, no faults); check `wd-hazard-body-at-delete`, `temporal = "L_DELETE_COMPLETES"`, `expect = "violation"`, `ci = true`.
- README, `checks.toml`, spec and hazard headers: decision-to-ADR mapping in present tense; removed "PROPOSED", "ADRs not yet written" and the round-1 finding references (F-1, F-2, F-3). M1, M3, M5 are now mapped to the feature delta's A7, A8 and "Acquirers" pins.
- No other check added.

## Prediction stated before running

`wd-hazard-body-at-delete` violates `L_DELETE_COMPLETES`: with the body gone, `ServiceLifecycle` hydrates empty and never purges the backend row, so `purgeSat` stays false, the stage `PurgingService` never ends and no later stage or completion is enabled (a stuttering lasso). `I_COMPLETE_LAST` (while Deleting the body exists) is also false at the delete commit by construction, but the check targets the liveness property, which shows the operational consequence rather than the invariant's own definition. Falsification: the check holding.

## Verdicts (17 of 17 match `expect`; `verify-evidence` passes)

| Area | Checks | Result | Bound |
|---|---|---|---|
| Safety (`Safety`: all seven invariants) | `wd-safety-tlc` | holds | TLC exhaustive on `wd_ok`, unchanged bound (4 spec kinds, `NA = 4`, `NINC = 2`, fault budget 3); 91.8 s |
| Liveness `L_DELETE_COMPLETES` | `wd-live-delete-completes` | holds | TLC exhaustive on `wd_live`; 18.7 s |
| Hazards | 6 (DD-2, DD-4, DD-5, DD-6, DD-7, DD-1) | 6 expected violations, 0 unexpected | TLC small instances, 16 to 20 s |
| Named runs | 9 | 9 hold | `quint test` on `wd_conf`, about 4 s each |

All `ci = true`. The pre-existing 16 checks were re-run in full because the spec changed (the `ServiceSync` guard and `DeleteCommit` body term); none changed verdict.

## New hazard counterexample, mapped to the decision

DD-1 (ADR-0381, ADR-0389), `wd-hazard-body-at-delete`, `L_DELETE_COMPLETES`, 14 states then stutter. A Service is created and acquires its addresses; allocation 1 becomes Running; `ServiceLifecycle` syncs the backend row; the delete commits and, under the hazard, removes the body with the head's move to Deleting; the allocation ends; the hydrator programs the dataplane entry; from here `ServiceLifecycle` hydrates empty and never syncs (the backend row stays), the purge needs the backend row gone, so no stage after `PurgingService` is enabled and the delete never reaches Deleted. Without a crash this already strands; a crash would additionally lose facts and `F`, since the boot rebuild also needs the body (`Boot` rebuilds from `body`). This is the strand the ADR-0389 decision prevents. Trace: `evidence/traces/wd-hazard-body-at-delete.txt`.

## Design changes: model impact

1. DD-1 hazard: added (above).
2. `DeletionCompleted` revision removed, completion time on the head's Deleted phase: no spec change needed. Revision kinds, the audit record and completion time are not modelled (DD-8, ADR-0388 has no protocol rule); the model's `TickComplete` already writes the Deleted head, removes the declaration and raises the floor in one step, which is the completion transaction ADR-0389 describes.
3. Node with no volume pool and a declared volume with `--volumes` must never complete: **not modelled.** The model has no pool-absent environment action; `vol` is always observable (`V_ABSENT` / `V_ACTIVE` / `V_INACT`) and `volSat` is true only for `V_ABSENT`, so a `PoolUnavailable` presence (distinct from `Absent`) does not exist in the state space. Recorded as a note in the README ("Not modelled"); no scope added. The feature-delta text (a stage that stays unsatisfied, never vacuously complete) has no model check; it is a conformance and Tier-1 concern at the `NoVolumePool` unit.

## Underspecified points

None new. Round 1's F-1 (boot rebuild covers a Deleting head), F-2 (acquirer and guard) and F-3 (crash closes the reclaimer's claim) are pinned in the feature delta ("Pins the model required", A7, A8); the README maps M1, M3, M5 to them.

## Assumptions without a discharging item

M2 (dead VMM I/O drains: spike B2b, stated as a disjunct, no deadline) and M7 (finite fault budget, environment assumption) as in round 1; M1, M3, M5 now have items.

## Not covered

Round 1's note stands: `I_REDEPLOY_REFUSED`, `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC`, `I_ADDRESSES_FREE_AT_COMPLETE` have no per-invariant hazard check; per-decision hazards only (proposal for the user, not done). Pool-absent case: above.

Note on evidence handling: `verify-evidence` and any `metal run` re-sync the local tree to the box and overwrite box-side evidence, so the order that works is record, `metal pull`, then verify.
