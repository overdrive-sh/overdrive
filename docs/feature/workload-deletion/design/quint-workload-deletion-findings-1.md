# Quint findings, round 1: workload deletion protocol

Subsystem `specs/quint/workload-deletion/` (new). Decisions modelled (all PROPOSED): DD-1, DD-2, DD-4, DD-5, DD-6, DD-7. DD-3, DD-8, DD-9 have no protocol rule. ADRs 0381 to 0388 did not exist yet; the decision statements are the feature delta's table and sections. Run on the metal host (native substrate, kernel 7.0.0-44); Lima was not used. `quint typecheck` and `quint test` were run locally on macOS only to iterate on syntax and run expectations; no verdict below comes from them.

## Verdicts

| Area | Checks | Result | Bound |
|---|---|---|---|
| Safety (`Safety` = `I_COMPLETE_LAST`, `I_ADDRESSES_FREE_AT_COMPLETE`, `I_NO_LEAK`, `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC`, `I_REDEPLOY_REFUSED`, `I_FRESH_INCARNATION`, `I_NO_STRAY_STOP`) | `wd-safety-tlc` | holds | TLC exhaustive on `wd_ok`: 4 specs (job, job+volume, service, service+volume), `NA = 4`, `NINC = 2`, fault budget 3, every operator and environment action. 64,875,281 states generated, 471,077 distinct, depth 65. 92 s recorded |
| Liveness `L_DELETE_COMPLETES` | `wd-live-delete-completes` | holds | TLC exhaustive on `wd_live`: specs 1 to 3, `NA = 3`, `NINC = 1`, fault budget 3, delete plus environment only. 19 s |
| Hazards (one per decision) | 5 | 5 expected violations, 0 unexpected | each TLC exhaustive on a small instance, 15 to 19 s |
| Named runs | 9 | 9 hold | `quint test` on `wd_conf` (`NA = 4`, `NINC = 2`, fault budget 7), 4 s each |

Total 16 checks, all `ci = true`, all matched `expect`. `cargo xtask quint verify-evidence --subsystem workload-deletion` passes (run on metal; evidence pulled back to `specs/quint/workload-deletion/evidence`).

No unexpected result against the design's rules: no counterexample to any proposed decision was found.

## Hazards: what each counterexample is

| Decision | Check | Counterexample (plain language) |
|---|---|---|
| DD-2 | `wd-hazard-unguarded`, `I_NO_STRAY_STOP` | Create; a stop handler reads the head Declared; the delete commits (head Deleting); the stop commits anyway with no `Require`: `/stop` is written on a withdrawn id (7 steps). The same unguarded transition also lets a submit read before a delete commit after it (`I_REDEPLOY_REFUSED`), not separately checked |
| DD-4 | `wd-hazard-no-floor`, `I_FRESH_INCARNATION` | Create, place allocation 1, delete, complete (floor stays 0), create again: the new incarnation (id 2) sees allocation 1 of incarnation 1 as its current allocation (12 steps) |
| DD-5 | `wd-hazard-complete-early`, `I_COMPLETE_LAST` | Create, place allocation 1 (Pending), delete, complete at once: the head is Deleted while a launch is in flight (8 steps) |
| DD-6 | `wd-hazard-latch`, `L_DELETE_COMPLETES` | A service is deleted; the single VIP release write fails; with the act-once marker set the release is never re-emitted; facts and `F` are released and the stage stays `ReleasingAddresses` for ever (lasso, stuttering) |
| DD-7 | `wd-hazard-reclaim-no-guard`, `I_NO_LEAK` | A launch spawns a VMM after the delete commit; the supersession kills it and its claim lingers; reclaim starts with no live-allocation gate and no claim, zeroes, the dead VMM's in-flight write lands, the claim drains, `lvremove` succeeds: the volume is removed dirty |

## Scenario to named run (for the `Formal protocol model` section)

All in `specs/quint/workload-deletion/workload_deletion.qnt`, module `wd_conf` (the `#[quint_test]` pins), each listed in `checks.toml` with `run`, `backend = "evaluator"`, `expect = "holds"`, `ci = true`.

| Critical scenario | Named run | What it asserts |
|---|---|---|
| delete a Job with no volume | `delete_volume_less_job` | body stays through Deleting; no placement; completion only after the allocation ends; floor raised above every row |
| delete a Service with a volume | `delete_service_with_volume` | stages in order: end, purge (backend row and dataplane entry), release (facts, `F`, VIP), erase; completion last; nothing leaked |
| delete while a launch is in flight | `delete_during_launch_supersedes` | the launch continues across the commit (ensure, VMM spawn, guest write); the supersession abandons it; the erase waits for the dead VMM's claim to drain and zeroes its writes |
| crash at each stage | `crash_at_each_stage_resumes` | control-plane crash with a stray VMM and the supersession lost; mid-purge; mid-release; after claim, after zero, after release; each boot resumes from observed state, nothing recorded as done |
| redeploy refused, then fresh incarnation | `redeploy_refused_then_fresh` | no submit while Deleting; after Deleted a create starts incarnation 2 with the floor hiding allocation 1 and a new allocation minted above it |
| allocator release failure | `release_failure_retried_until_free` | two failed VIP writes; the stage stays and completion is not enabled until the allocator reports free |
| stop racing delete | `stop_racing_delete_conflicts` | the stop read the head Declared, the delete commits, the stop's commit is a Conflict with no write; no stray `/stop` |
| present-inactive volume | `present_inactive_volume_reclaimed` | a killed `lvremove` leaves the volume present and inactive; presence still reports Present, completion blocked; the next reclaim activates it and zeroes it from the start |
| volume held by a draining VMM | `volume_held_by_draining_vmm_waits` | row ended, VMM gone, claim lingers: reclaim gets `Held`, zeroes and removes nothing, waits; after the drain it zeroes the dead VMM's writes and removes |

## First-pass results kept (my own modelling errors, fixed)

1. First `--ci` run (metal run `3e99a062c2cd01822bde5926`, log `target/quint/workload-deletion/190006-1796585670.125/` on the box): three hazards (`complete-early`, `latch`, `reclaim-no-guard`) reported `holds` instead of `violation`. Cause: their instances enabled `delete` but not `create`, so the model never left `init`. The same omission was in `wd_live`. Fixed by adding `create` to the operator set of those instances; the rerun produced the expected violations. Until fixed, `wd-live-delete-completes` would have held vacuously.
2. Five named-run expectations were wrong when first evaluated locally (a reclaim being enabled as soon as allocations end, not after the purge, which is what the design's stage table says; a missing guest write; a fault budget too small for six crashes). Fixed in the expectations, not in the rules.

## Underspecified points (decision ids)

- **F-1 (DD-6 / DD-5, stage `PurgingService`): the boot rebuild of listener facts and `F` for a Deleting head is not pinned.** The delta says `F` is "rebuilt from the body, which still exists", and the hydrator needs the listener fact and the VIP to derive the service id for the purge. The model assumes the rebuild covers a Deleting head (M3). I checked the alternative with a temporary variant (control-plane crash between the delete commit and the purge, boot does not rebuild for Deleting): `L_DELETE_COMPLETES` is violated, the dataplane entry is never purged and the delete never completes. The variant is removed from the spec; the result is not recorded in `evidence/`. The design needs to say which component rebuilds facts and `F` at boot and for which head phases.
- **F-2 (DD-6, G-4): who acquires the VIP, `F` and listener facts, and when, is not pinned.** The model acquires them in one atomic step guarded by head Declared (M5). If the acquirer hydrates before the delete commit and acts after the release (a read-then-act gap like the handlers'), an address is held after the release and completion proceeds because `CompleteWorkloadDeletion` re-checks only the head. The design should either name the acquirer and give it a head-phase guard, or state why that interleaving is unreachable.
- **F-3 (DD-7): no validation item names "a crash closes the reclaimer's claim".** The model clears the reclaimer's claim at `CpCrash` (M1). Source: `exit_files(tsk)`, `kernel/exit.c:971 @ v7.0` closes the fds at process exit. No item in the assumption table covers it; the Tier-3 `reclaim` test killed mid-zero would.
- **DD-5: `CompleteWorkloadDeletion` re-checks only the head, not the stages.** Correct under the model because nothing re-acquires in Deleting once F-2 is closed, but the design relies on that implicitly. State it.
- **DD-7: a second reclaim call while the first still runs.** The planner re-emits `ReclaimWorkloadVolume` each paced tick while the volume is present, and the erase has no wall bound, so a second call can overlap. The model treats it as equivalent to none (M6: it gets `Held` on the claim). The delta does not say the executor serialises calls per workload.
- **DD-7: `ErasingVolume` applies when "`request.volumes` and the declared spec has a volume" (table) versus "and a volume is present" (hand-off text).** Modelled as the table's conjunction, satisfied when presence is Absent. Both agree on every reachable state, but state one.

## Assumptions without a discharging item

- M3 (facts and `F` rebuilt at boot for a Deleting head): none (F-1).
- M5 (acquisition of VIP, `F`, facts is one step guarded by head Declared): none (F-2).
- M1 (a crash releases the reclaimer's claim): source cited, no validation item (F-3).
- M2 (a dead VMM's I/O drains eventually): spike B2b, no Overdrive deadline; stated as the `always(stuckDrain)` disjunct of `L_DELETE_COMPLETES`, not as fairness. The delete stalls visibly at `ErasingVolume` if the kernel never drains.
- M7 (finite fault budget, including the allocator write failure): an environment assumption stated in the README; a persistent allocator failure or crash loop stalls the stage and nothing can progress.

Feature-delta assumptions A1 to A6 map to the validation items listed in the README; each has one.

## Not covered, and limits

- No hazard for DD-1 (none requested). `I_REDEPLOY_REFUSED`, `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC` and `I_ADDRESSES_FREE_AT_COMPLETE` have no check of their own that shows teeth: they are expected to break in the DD-2, DD-7 and DD-5 hazards respectively, but only the invariant named in each hazard's check is checked. Adding a per-invariant check is a proposal for the user, not done.
- Restart's effect on rows, stop and restart lane supersession, the restart budget, launch failures, pacing, the stale-action correlation hash, multiple workloads and the HTTP surface are not modelled (README § Abstraction).
- Conformance projection: `vol` active versus inactive is not observable through `VolumeFacts::presence`; the run `present_inactive_volume_reclaimed` reaches the inactive state and its reclaim is a Tier-3 observation. `dirty`, `leaked`, `stray`, `redeploy`, `rinc` and the other ghosts are model-only (README § Projection).

## Files

- `specs/quint/workload-deletion/workload_deletion.qnt` (state machine, invariants, liveness, named runs, instances `wd_ok`, `wd_conf`, `wd_live`)
- `specs/quint/workload-deletion/hazard/deletion_hazards.qnt`
- `specs/quint/workload-deletion/checks.toml`, `README.md`, `evidence/` (written by `--record`)
- `.env` was copied from a sibling workspace (it is git-ignored) for the metal runs.
