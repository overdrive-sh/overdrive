# Workload deletion protocol

Feature `workload-deletion`. Decisions, as recorded in `docs/feature/workload-deletion/feature-delta.md` (the decision table) and the ADRs: DD-1 (ADR-0381 lineage and head; ADR-0389 the declaration stays through Deleting and is removed in the completion transaction), DD-2 (ADR-0382, guarded transitions), DD-4 (ADR-0384, incarnation = alloc floor), DD-5 (ADR-0385, `WorkloadLifecycle` drives the staged teardown), DD-6 (ADR-0386, address release decided from allocator state), DD-7 (ADR-0387, volume erase). DD-3 (ADR-0383, two counters), DD-8 (ADR-0388, the deletion revisions as the audit record) and DD-9 (wire and CLI surface) have no protocol rule and are not modelled; revision kinds and the completion time on the head's Deleted phase are not modelled either.

## Abstraction

`workload_deletion.qnt`, module `workload_deletion`, is the state machine (`init`, `step`). One node, one workload id, `NA` allocation indices (minted once, monotone), at most `NINC` creates (incarnations), one volume. A spec is an int: bit 0 = declares a volume, bit 1 = Service kind; `SPECS` is the set a submit may declare (0 Job, 1 Job with volume, 2 Service, 3 Service with volume).

| Owner | Modelled as |
|---|---|
| intent head (DD-1, DD-2, DD-4) | `ph` (none / Declared / Deleting / Deleted), `hv` (byte version: every head write bumps it; `Require(head == bytes read)` is `hv == hv read`), `floor`, the declaration `body` and `/stop` (`stopF`), the deletion request `dreq` (`--volumes`). Restart's `/generation` is not modelled (DD-3) |
| operator handlers (DD-2) | submit, stop, restart, delete, each a **read** (decision taken on the phase read; refusals and `Unchanged` write nothing and are not actions) and a later **commit** or **Conflict**: the read-then-commit gap is a real interleaving (`hp`, the version a pending handler read). The delete handler's `supersede_workload_lane` is a separate step after its commit (`supDue`), so WL ticks and launch steps interleave between them; stop and restart make the same call after their commit (`handlers.rs` `stop_workload`, `restart_workload`), modelled inside `StopCommit` / `RestartCommit` through the shared `laneSupersede` (no separate step: the commit and the signal are one step, a coarser interleaving than delete's) |
| workload-lifecycle (DD-5) | places only while Declared and unstopped (`WlPlace`: the `StartAllocation` dispatch begins, state variable `place`, and **reserves the next index** (`nxt` advances: the View's `restart_counts` entry is persisted before the dispatch, so a crash that drops the dispatch before its row still consumes the index and the next mint skips it, `next_allocation_attempt`); `WlPlaceWrite`: inside that dispatch the Pending row is written at the reserved index, never below the floor; the create's and restart's commit enqueue a WorkloadLifecycle evaluation (`handlers.rs`), which is admitted at once and is the target's next WL step: the commit sets `due` (when a placement is needed: Declared, unstopped, no live row of the incarnation) and while `due` or `place` is set no other WL step of the target runs (`WlEnd`, the release stages, `ReclaimBegin`, `TickComplete`); `WlPlace` consumes `due` and dispatches even if the head has become Deleting or stopped meanwhile (the evaluation hydrated the committed state), a supersession while `due` makes the dispatch land Ended like one in flight; a crash drops `due`, and `Boot`'s resync pass sets it again for a Declared unstopped workload with nothing live; while the dispatch is in flight (superseded or not: the evaluation holds the target until it returns) no other WorkloadLifecycle evaluation of the workload runs, so `WlEnd`, the release stages, `ReclaimBegin` and `TickComplete` are disabled; a delete's, stop's or restart's supersession of the in-flight dispatch makes the row write land Ended; a crash drops the dispatch), ends Running rows in one step when stopped or Deleting (`WlEnd`: `Running` to `Ended`, the VMM is killed, its claim lingers until `Drain`; nothing writes Draining, G-8), and in the Deleting branch runs each stage action from observed state (`TickRelFrontend` (`ReleaseServiceFrontend`: one executor removes the listener facts and releases `F` together, whichever is held), `TickRelVip` (requires the listener facts and `F` gone, so the VIP can be held while the facts are gone, and facts held implies the VIP held), the reclaim steps, `TickComplete`; the tick that begins the reclaim (`ReclaimBegin`) also releases the frontend when that release is enabled on the same tick, as production's planner emits both together, so it clears the facts and `F` in the same step; the erase is not gated on `addrSat`), one atomic step each: tick decision and executor effect; a crash between them equals a crash before. Stage predicates `endSat`, `purgeSat`, `addrSat`, `volSat`; nothing records "done" |
| launch lane / worker | `LaunchEnsure` (create-if-absent and activate the volume), `VmmSpawn` (takes the kernel claim), `GuestReady` (`Running`); the lane supersession (delete, stop or restart) abandons a launch before ensure and a launch at its guest-boot wait at once (row `Ended`, VMM killed, claim lingers until `Drain`); a launch mid-create finishes the create (`VmmSpawn`) and its boot wait then sees the raised signal and ends the same way, never reaching `GuestReady` (ADR-0334, ADR-0355). `LaunchDeadline` is the boot wait's `VM_BOOT_DEADLINE` for a non-superseded launch whose guest never readies: it ends its row, kills the VMM and leaves its claim until `Drain` |
| service owners | `ServiceSync` (backend row), `HydratorProgram` / `HydratorPurge` (dataplane entry; both need the listener fact and the VIP, which is why the purge precedes the release, G-4) |
| address owners (DD-6) | VIP durable; `F` and listener facts in memory (lost by a control-plane crash; at boot `F` is rebuilt for every Service body of a Declared or Deleting head and the facts only while the VIP is held, assumption M3) |
| volume pool (DD-7) | `vol` absent / active / inactive; `claim` (0 free, `a` a VMM, `RC` the reclaimer); `dirty` (model-only: a VMM wrote since the last full zero); reclaim is a multi-step call `rph`: begin (activate if inactive), claim, zero, release, remove. A held claim returns `Held` and the call ends; the planner re-emits from scratch |
| environment (finite budget `FB`) | `CpCrash` (handlers, lanes and the reclaim call lost, the reclaimer's claim closes, facts and `F` lost, spawned VMMs stay as strays), `LvKill` (a killed `lvremove` leaves the volume present and inactive), `TickRelVipFail` (a failing allocator write). `Boot` is boot reclamation (A4): atomic, before any tick. `Drain` (a dead VMM's in-flight I/O finishes) and `GuestWrite` are the kernel and guest: no fairness |

Not modelled: a node with no volume pool (`PoolUnavailable`: a declared volume with `--volumes` keeps the stage unsatisfied and the workload Deleting; the model's volume pool is always composed, so `vol` is never unobservable), revision kinds and the completion time on the head, restart's effect on rows (owned by `specs/quint/restart-generation/` and `node-local-volume/`), the restart budget, launch failures other than the deadline (the delete path needs `Pending -> Running`, abandonment before ensure, and the deadline), the Conflict rollback of a failed create (see M5), pacing (time is abstracted), multiple workloads, observation rows other than allocation rows, the HTTP surface and the CLI.

## Instances

| Instance | Use |
|---|---|
| `wd_ok` | exhaustive safety (TLC): all four specs, `NA = 4`, `NINC = 2`, `FB = 3`, every operator and environment action |
| `wd_conf` | the nine named runs (`REC = true`: `conf_step` records the action for the conformance driver), `FB = 7` |
| `wd_live` | liveness: `NINC = 1`, `NA = 3`, specs 1 to 3, `FB = 3`; only delete and the environment |
| `hazard/deletion_hazards.qnt` | one weakened rule per decision (DD-1, DD-2, DD-4, DD-5, DD-6, DD-7), in small instances |

## Decision, invariant, hazard

| Decision | Rule modelled | Invariants (`Safety` is the conjunction) | Hazard (`OFF`) and check |
|---|---|---|---|
| DD-2 (ADR-0382) | every lifecycle transition commits only if the head is what the handler read | `I_NO_STRAY_STOP` (a stop or restart never commits on a head that is not Declared; `/stop` exists only with a declaration) | `unguarded`: no `Require`; `wd-hazard-unguarded`: stop read while Declared, delete commits, stop commits |
| DD-4 (ADR-0384) | incarnation = alloc floor; completion raises it above every row; mint index never below it | `I_FRESH_INCARNATION` (every row visible to the head's incarnation was minted by it; floor never exceeds the next index) | `noFloor`: completion leaves the floor; `wd-hazard-no-floor`: a create after Deleted sees the old row |
| DD-5 (ADR-0385) | staged teardown decided from observed state; completion last | `I_COMPLETE_LAST` (Deleted means no live row, no VMM, volume erased when requested, declaration gone; while Deleting the body exists) | `completeEarly`: completion without the stages; `wd-hazard-complete-early` |
| DD-6 (ADR-0386) | the VIP release is retried from allocator state until free | `I_ADDRESSES_FREE_AT_COMPLETE`; liveness `L_DELETE_COMPLETES` | `latch`: the release is emitted once (the act-once View marker); `wd-hazard-latch` (liveness: the delete never completes after one failed write) |
| DD-7 (ADR-0387) | erase only without a live in-scope row, under the exclusive claim, zero the whole device, release, remove | `I_NO_LEAK` (extents released only if clean), `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC` | `reclaimNoGuard`: no live-allocation gate and no claim; `wd-hazard-reclaim-no-guard`: a dead VMM's write lands after the zero and the volume is removed dirty |
| DD-1 (ADR-0381, ADR-0389) | the declaration (body, `/stop`) persists until the completion transaction; the head Deleting refuses submit | `I_COMPLETE_LAST` (while Deleting the body exists), `I_REDEPLOY_REFUSED`, `L_DELETE_COMPLETES` | `bodyAtDelete`: the delete commit removes the declaration; `wd-hazard-body-at-delete` (liveness: `ServiceLifecycle` hydrates empty, the backend row and the dataplane entry are never purged, the stage `PurgingService` never ends) |

Liveness (`wd-live-delete-completes`, `L_DELETE_COMPLETES`): an accepted delete eventually reaches Deleted, **or from some point on the only thing in the way is a dead VMM's claim that never drains**. Weak fairness only on Overdrive's own actions: the delete handler's supersession, the placement dispatch and its row write, the launch deadline, the stage executors and reclaim steps, completion, the service owners' syncs, boot reclamation. Not fair: guest (`GuestReady`, `GuestWrite`), kernel (`Drain`), operators (every handler read and commit), every fault. The disjunct states the one wait on a non-Overdrive actor: the reclaim retries with pacing and has no wall bound by design (DD-7), so a claim the kernel never releases stalls Deleting visibly at `ErasingVolume`. A finite fault budget `FB` (CpCrash, LvKill, failing allocator write together) is an environment assumption: a persistent allocator failure or a crash loop leaves the delete stalled at its stage and nothing in the protocol can progress; persistent failure is not modelled.

## Scenario to named run

All on `wd_conf` (the `#[quint_test]` pins), all in `checks.toml` with `run = "<name>"`: `delete_volume_less_job`, `delete_service_with_volume`, `delete_during_launch_supersedes`, `crash_at_each_stage_resumes`, `redeploy_refused_then_fresh`, `release_failure_retried_until_free`, `stop_racing_delete_conflicts`, `present_inactive_volume_reclaimed`, `volume_held_by_draining_vmm_waits`. The crash run crashes with a stray VMM and the supersession lost, mid-purge, mid-release, and after each of the claim, zero and release reclaim steps.

## Conformance projection

The driver projects each spec variable from a production owner's observable accessor (`// projection:` comment beside the field in type `S`); model-only variables are not projected.

| Variable | Projected from | Notes |
|---|---|---|
| `ph`, `floor`, `body`, `stopF`, `spec`, `dreq` | `IntentStore::get` on `IntentKey::for_workload_head`, the declared revision, the body and `/stop` keys | `floor` and every allocation index are 1-based in the model: model index = production index + 1 (production indices are 0-based; the driver projects `alloc_floor + 1`) |
| `row` | `ObservationStore::alloc_status_rows` | |
| `vol` | `VolumeFacts::presence` | active vs inactive is not observable (both `Present`) |
| `claim` | `VolumeBacking::claim_state` | `SimVolumeBacking` is the named arbiter, paired Tier-3 S-VOL-T3-04 |
| `vip` | `ServiceVipView::assigned_vip(spec digest)` | |
| `fr` | `FrontendAddrView::frontend_of(<id>.svc name)` | |
| `facts` | `ListenerFacts::fact_for(service id)` | |
| `backends` | `ObservationStore::service_backends_rows(service id)` | true iff a row exists with at least one backend |
| `prog` | `ProgrammedServiceView::programmed_fingerprint(frontend)` is `Some` | `SimDataplane` is the named arbiter, paired Tier-3 `programmed_service_view_equivalence.rs` |
| `alive` | model-only | a VMM process running; its counterpart `VmHostState::observe` is read by Tier-1 oracles, not by the projection |
| `dirty`, `leaked`, `stray`, `redeploy`, `cbase`, `creates`, `lp`, `hp`, `hpArg`, `supDue`, `down`, `faults` | model-only | ghosts, in-flight handler and lane state, environment budget |
| `hv` | model-only | a version counter; the head bytes are the observable |
| `nxt` | model-only | next index to mint: it counts reserved indices, including one reserved by a dropped dispatch that has no row; the floor and rows are projected |
| `place`, `due` | model-only | the placement dispatch in flight and the enqueued evaluation: in-flight call state of the reconciler loop |
| `rph` | model-only | the reclaim call's phase: in-flight call state, not an owner accessor |
| `conf_step` | model-only | |

## Assumptions

Feature-delta assumptions:

| Assumption | In the model | Discharged by |
|---|---|---|
| A1 a second exclusive open of the dm node gets `EBUSY` | `ReclaimClaim` needs `claim == 0`; `VmmSpawn` needs `claim == 0` | `block/fops.c:656-659,682-683` and `block/bdev.c:563-573,608-610 @ v7.0`; spike B2b |
| A2 `lvremove` is refused while any opener holds the device | the reclaimer holds the exclusive claim from `ReclaimClaim` to `ReclaimRelease` and nothing else can take it (`st.rph == RP_RELEASED implies st.claim == 0`, model-checked on `wd_ok`), so `lvremove` only sees the reclaimer's own closed fd; a transient busy from a concurrent probe is a retry of the same call, i.e. the planner's pacing, not a protocol state | `dm.c:371-372`, `dm-ioctl.c:998-1010 @ v7.0`; Tier-3 `reclaim` test |
| A3 `BLKZEROOUT` success means the range reads zero | `ReclaimZero` clears `dirty` in one step | `ioctl.c:224-251`, `blk-lib.c:285-324 @ v7.0`; Tier-3 read-back (K5) |
| A4 boot reclamation completes before the first tick | `Boot` is atomic and the only way out of `down` | `lib.rs` boot order; Tier-1 sim `boot_serve` ordering test |
| A5 one lane per target serialises dispatch and next hydration | each tick is one atomic decision and effect, except placement: `WlPlace` (dispatch begun) and `WlPlaceWrite` (row written) are separate steps and `place` serialises the target's other WorkloadLifecycle evaluations against the in-flight dispatch | ADR-0334/0102, `reconciler_runtime.rs:175-196,1585` |
| A6 redb write transactions are serial | `Require` and the writes are one atomic action | `redb_backend.rs` |

Modelling assumptions of this spec:

| Id | Assumption | Discharged by |
|---|---|---|
| M1 | a control-plane crash closes the reclaimer's fd, so its claim is released (`CpCrash` clears `claim == RC`) | `exit_files(tsk)`, `kernel/exit.c:971 @ v7.0` runs at process exit; Tier-3 `reclaim` test killed mid-zero |
| M2 | a dead VMM's in-flight I/O drains eventually (`Drain`), with no Overdrive deadline: the reclaim waits by pacing | spike B2b (2.4 s); stated as the `always(stuckDrain)` disjunct of `L_DELETE_COMPLETES`, not as fairness |
| M3 | at boot `F` is rebuilt for every Service body of a Declared **or Deleting** head, and the listener facts only while the VIP is held (the allocator no longer holding it skips the Service); after the VIP release a crash and boot leaves `F` held with no facts, which is why the one frontend release also fires with `F` held and no facts | the feature delta pins the boot rebuild (`listener_facts.rs:278-284` facts only while the VIP is held, `dns_responder/boot_rebuild.rs:122-154` `F` for every Service body) for a Declared or Deleting head (`Boot` in the model); Tier-1 sim `boot_serve` test |
| M4 | the VIP, the backend rows and the dataplane entry survive a control-plane crash; facts and `F` do not | `PersistentServiceVipAllocator` durable, `FrontendAddrAllocator` / `ListenerFactStore` in memory (feature delta, reuse table); bpffs-pinned maps |
| M5 | the submit handler (the only acquirer) allocates `F` and the VIP before the guarded create transaction and upserts the listener facts after the commit; the model abstracts the pre-commit allocation, the post-commit upsert and the Conflict rollback into `CreateCommit` (a Service create commits holding VIP, `F` and facts); the window and the rollback are not read by the deletion protocol. A crash between commit and upsert is repaired by `Boot` (M3). The rollback rule (release this call's VIP only when the re-read head is absent or Deleted or names a different spec digest, never when a re-read Declared or Deleting head names the same digest; release `F` only when the re-read head is absent or Deleted) is outside this abstraction; its obligation is a seeded-sim test in the feature delta (two identical submits, a delete, a conflict then a refusal) | the feature delta pins the submit handler as the acquirer and its ordering (`CreateCommit` in the model); Tier-1 sim `boot_serve` test for the crash repair; the seeded-sim rollback test |
| M6 | a second concurrent reclaim call on the same volume is equivalent to none: it gets `Held` on the kernel claim (K1) | A1 |
| M7 | the allocator write failure budget `FB` is finite: a persistent failure stalls the stage visibly | environment assumption (this file); the persistent case is the existing exposure of DD-6 |
| M8 | the delete handler's supersession abandons a launch before ensure in the same step as the signal (every launch step is one atomic step; `ensure` and the VMM create are never interrupted, a launch past ensure continues) | ADR-0334 and `specs/quint/node-local-volume/` (SD-1 to SD-5) |

## Results

Per-check verdicts, times and memory are in `evidence/summary.md`, which `cargo xtask quint verify-evidence` keeps current.

Completion's floor is production's `AllocFloor::raised_above` over the workload's rows (`complete_workload_deletion.rs`): one above the greatest row index, never lower than the head's floor, and an index reserved without a row is not counted. A reserved index at or above the floor can never be rowed later: the dropped dispatch died with the process, the View only reserves (`restart_counts`), and the next mint is above every reserved key. `I_FRESH_INCARNATION` holds with this floor (checked on `wd_ok`).
