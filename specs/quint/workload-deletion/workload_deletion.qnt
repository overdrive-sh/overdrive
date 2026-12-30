/**
 * Workload deletion protocol (feature `workload-deletion`; decisions DD-1 (ADR-0381), DD-2 (ADR-0382), DD-4 (ADR-0384),
 * DD-5 (ADR-0385), DD-6 (ADR-0386), DD-7 (ADR-0387); DD-3, DD-8 and DD-9 have no protocol rule in this model).
 * All decisions DD-1 to DD-7 modelled here were accepted by the user on 2026-12-06.
 *
 * ONE node, ONE workload id, `NA` allocation indices (an allocation's index is its row ordinal; ordinals are issued as
 * `max(floor, 1 + greatest in-scope ordinal)`, ADR-0413/0414; an allocation's id is opaque random and never reused, which is
 * outside this model, README), at most `NINC` incarnations (creates),
 * ONE volume. A workload spec is an int `sp`: bit 0 = declares a volume, bit 1 = Service kind (listeners, VIP, `F`, facts,
 * dataplane entry); 0 = Job without volume, 1 = Job with volume, 2 = Service, 3 = Service with volume.
 *
 * THE ACTIONS ARE THE PRODUCTION OWNERS' UNITS OF WORK (README.md, "Execution model"). In particular:
 *   - one reconciler evaluation of one target is ONE action (`EvaluateWorkload`, `EvaluateService`, `EvaluateHydrator`): it
 *     hydrates the current state, plans (a placement issues the ordinal `issueIdx`), persists the View and applies the planner's
 *     whole output; a dispatched action whose executor does not return at once (the placement dispatch, the volume reclaim
 *     call) leaves its evaluation IN FLIGHT, which holds the target until the executor returns (`place`, `rph`);
 *   - one action per executor completion (`WlPlaceWrite`, the reclaim call's steps, the launch lane's steps);
 *   - one action per environment event (crash, boot, kernel drain, guest write, the operator verbs' handler steps).
 *
 * Owners and what they decide:
 *   intent head (DD-1, DD-2)  `ph` (none / Declared / Deleting / Deleted) with its byte-version `hv` (every head write bumps
 *                             it; a `Require(head == bytes read)` is `hv == hv read`) and the alloc floor `floor` (DD-4; the
 *                             head carries no incarnation id), the declaration (`body`, `/stop` = `stopF`) which lives until the completion
 *                             transaction (DD-1), the deletion request `dreq` (`--volumes`).
 *   operator handlers (DD-2)  submit (CR), stop (ST), restart (RS), delete (DEL): each is a READ of the head (the decision is
 *                             taken on the phase read) and a later COMMIT, so the read-then-commit gap is a real interleaving.
 *                             Commit with a changed head is a Conflict with no write; hazard `unguarded` drops the `Require`.
 *                             A create, stop or restart commit is followed in the same step by the handler's lane supersession
 *                             and its WorkloadLifecycle enqueue (`due`); the delete handler's wake is the separate step
 *                             `DeleteSupersede` (`supDue`), so a crash can fall between the delete's commit and its wake.
 *                             An enqueued evaluation is admitted when the loop takes it (not before the next handler step or crash).
 *   broker order (`ORD`)      the entries of workload-lifecycle (`due`) and service-lifecycle (`sq`, `sOld`) on the shared target are admitted
 *                             oldest first. Submitters: handlers (workload entry), the router on every allocation-row write of any kind (service
 *                             entry, then workload entry), the evaluation's own re-submit after its dispatch (when it emitted), `ResyncPass`, boot.
 *                             `brow` and `stab` decide whether a Service's evaluation emits (the backend row, the `Stable` claim) and so re-submits.
 *                             `wd_ok` runs with `ORD = false` (any evaluation may run when the target is free: a superset, scheduling frozen).
 *   workload-lifecycle (DD-5) `EvaluateWorkload`: in phase Declared places (the reserved index; `StartAllocation` stays in flight, holding
 *                             the target, until the launch's terminal row is written) or,
 *                             when stopped, ends Running rows; in the Deleting branch plans each stage from OBSERVED state
 *                             every evaluation, nothing persists "done": EndingAllocations, PurgingService, ReleasingAddresses,
 *                             ErasingVolume, Completion.
 *   launch lane               `Pending -> Running` (`LaunchEnsure` creates/activates the volume, `VmmSpawn` takes the kernel
 *                             claim and starts the VMM, `GuestReady` writes `Running`); the lane supersession (delete, stop or
 *                             restart) abandons a launch that has not begun its effect or is at its boot wait.
 *   service owners            `EvaluateService` (ServiceLifecycle, backend row; its target is the workload's, so it never runs
 *                             beside a WorkloadLifecycle evaluation in flight, and it is admitted in the broker's order against the
 *                             workload's queued entry: `due`, `sq`, `sOld`), `EvaluateHydrator` (ServiceMapHydrator, its own
 *                             target: dataplane entry; needs the listener fact and the VIP, which is why the purge precedes the
 *                             release, G-4).
 *   address owners (DD-6)     VIP (durable allocator), `F` and listener facts (in-memory: lost by a control-plane crash,
 *                             rebuilt at boot: `F` from the body for every Service of a Declared or Deleting head, the facts only while the VIP is
 *                             still held). The submit handler acquires them (abstracted into `CreateCommit`, README M5).
 *   volume pool (DD-7)        `vol` absent / active / inactive; kernel claim `claim` (0 free, a > 0 a VMM, RC the reclaimer);
 *                             `dirty` (model-only: a VMM wrote since the last full zero); the reclaim is ONE dispatched call
 *                             (`rph` != RP_IDLE while it runs, its evaluation in flight): begun by the evaluation, then claim,
 *                             zero, release, remove, one executor step each.
 *
 * Draining (D15, ADR-0441): a row a stopper recorded the end of (`R_DRAIN`) and whose end write has not landed is non-terminal and not
 * Running: live for `endSat`, `liveVis`, `runVis`, and owed a StopAllocation in Declared (stopped or not) and Deleting; it leaves the backend
 * row (`bkVis` counts Running rows only). The environment action `StopRecordsEnd` produces it.
 *
 * Environment actions (finite budget `faults`, an explicit assumption): `CpCrash` (control plane dies: every in-flight
 * handler, lane, evaluation and reclaim call is lost, the reclaimer's claim closes with its fd, in-memory facts and `F` are lost,
 * spawned VMMs keep running as strays), `LvKill` (a killed `lvremove`), the failing allocator write (the `vipFail` outcome of an
 * evaluation that releases the VIP). `Boot` is boot reclamation (A4): atomic, before any evaluation; it queues the target's evaluations in the
 * order production does: a Running row's reclamation submits workload-lifecycle before service-lifecycle; otherwise the router's
 * List and the resync pass submit service-lifecycle first (README, "Admission order of evaluations that share a target"). `Drain` (a dead VMM's in-flight I/O drains) and `GuestWrite` (a dead or live VMM
 * writes through its claim) are the kernel/guest and get no fairness.
 *
 * Instances: wd_ok (exhaustive safety), wd_conf (named runs, REC = true), wd_live (liveness), hazards under hazard/.
 * Assumptions: see README.md.
 */
module workload_deletion_conf {
  type ConfStep =
    | Init
    | CreateRead({ sp: int }) | CreateCommit | CreateConflict
    | StopRead | StopCommit | StopConflict
    | RestartRead | RestartCommit | RestartConflict
    | DeleteRead({ vol: bool }) | DeleteCommit | DeleteConflict | DeleteSupersede
    | EvaluateWorkload({ vipFail: bool }) | EvaluateService | EvaluateHydrator | ResyncPass
    | StopRecordsEnd({ a: int })
    | WlPlaceWrite | LaunchEnsure({ a: int }) | VmmSpawn({ a: int }) | GuestReady({ a: int }) | LaunchDeadline({ a: int })
    | ReclaimClaim | ReclaimHeld | ReclaimZero | ReclaimRelease | ReclaimRemove
    | GuestWrite | Drain | CpCrash | Boot | LvKill
}

module workload_deletion {
  import workload_deletion_conf.ConfStep from "./workload_deletion"
  const OFF: Set[str]   // rules off: "unguarded" (DD-2) "noFloor" (DD-4) "completeEarly" (DD-5) "latch" (DD-6) "reclaimNoGuard" (DD-7) "bodyAtDelete" (DD-1)
  const REC: bool       // true on the runs' main: conf_step records the action taken
  const ORD: bool       // true: the broker's admission order of the shared target's entries is modelled (`due`, `sq`, `sOld`, `brow`, `stab`); false (wd_ok only): any evaluation may run whenever the target is free, a superset of the ordered behaviours with the scheduling variables frozen
  const OPS: Set[str]   // enabled operator / environment actions: "create" "stop" "restart" "delete" "crash" "lvKill" "relFail" "drain"
  const SPECS: Set[int] // the specs a submit may declare
  const NA: int         // allocation indices 1..NA
  const NINC: int       // at most NINC creates
  const FB: int         // environment fault budget (CpCrash, LvKill, TickRelVipFail together)

  val AL = 1.to(NA)
  val KS = 1.to(4)
  val K_CR = 1
  val K_ST = 2
  val K_RS = 3
  val K_DEL = 4

  // head phase
  val H_NONE = 0
  val H_DECL = 1
  val H_DELETING = 2
  val H_DELETED = 3
  // allocation row state
  val R_UNM = 0
  val R_PEND = 1
  val R_RUN = 2
  val R_DRAIN = 3       // Draining (D15, ADR-0441): a stopper recorded the end it intends and destroyed the execution, the end write has not landed. Non-terminal, not Running
  val R_END = 4
  // launch lane phase (control-plane memory)
  val LP_NONE = 0
  val LP_LANE = 1       // lane open, before ensure
  val LP_ENS = 2        // volume ensured
  val LP_BOOT = 3       // VMM spawned, guest not ready
  val LP_SUP = 4        // volume ensured, create in flight, supersession signal raised: ends at the boot wait
  // volume
  val V_ABSENT = 0
  val V_ACTIVE = 1
  val V_INACT = 2       // present but inactive (a killed lvremove)
  // reclaim call phase
  val RP_IDLE = 0
  val RP_BEGUN = 1      // presence read, volume active
  val RP_CLAIMED = 2    // exclusive kernel claim held by the reclaimer
  val RP_ZEROED = 3     // every block zeroed, claim still held
  val RP_RELEASED = 4   // claim released, volume not yet removed
  val RC = -1           // the reclaimer as claim holder

  def isSvc(sp: int): bool = sp >= 2
  def hasVol(sp: int): bool = sp % 2 == 1

  type S = {
    ph: int, hv: int, creates: int, floor: int, body: bool, stopF: bool, spec: int, dreq: bool,
    // creates: model-only, bounds the number of creates by NINC
    hp: int -> int,       // a handler's pending commit: the head version it read, -1 when none
    hpArg: int -> int,    // the handler's request: submit's spec, delete's --volumes (1/0)
    place: int,           // the WorkloadLifecycle evaluation in flight in its StartAllocation dispatch before the Pending row is written (the ordinal `issueIdx` is carried by the action; nothing persists it, so a crash that drops the dispatch leaves no trace): 0 none, 1 in flight, 2 in flight and superseded. From the row write on, the evaluation stays in flight while the launch's row is Pending (`launching`, derived from `row`)
    due: int,             // the broker holds a pending (workload-lifecycle, workload/<id>) entry: 0 none, 1 queued (a handler's wake, or boot's resync pass)
    sq: bool,             // the broker holds a pending (service-lifecycle, workload/<id>) entry (the router, the resync pass or the workload evaluation's EnqueueEvaluation submitted it)
    sOld: bool,           // both entries are pending and the service entry was first submitted before the workload entry: the broker admits the older first (`drain_pending`). Implies sq and due == 1
    supDue: bool,         // the delete handler committed and has not yet superseded the lane
    row: int -> int, lp: int -> int, alive: int -> bool,
    cbase: int,           // model-only ghost: the lowest index an allocation of the most recent create's incarnation may hold (one above the greatest row index at that create commit)
    vol: int, claim: int, dirty: bool, rph: int,
    vip: bool, fr: bool, facts: bool, backends: bool, prog: bool,
    brow: bool,           // model-only: a service_backends row exists for the Service (possibly with no backend; written rows are never deleted), so an unchanged row is told from a missing one: ServiceLifecycle writes the row unless it equals the projection
    stab: int -> bool,    // model-only: the allocation's row carries the `Stable` claim (`stable_committed`), written once by ServiceLifecycle
    down: bool, faults: int,
    leaked: bool,         // ghost: a volume was removed while not clean
    stray: bool,          // ghost: a stop/restart committed on a head that was not Declared
    redeploy: bool        // ghost: a Declared revision was appended while the head was Deleting
  }

  var st: S
  var conf_step: ConfStep   // model-only

  val cur: S = st

  // `stab` is meaningful only while the allocation's row is Running (a Stable claim on an ended row is never read again)
  def normStab(s: S): S = { ...s, stab: AL.mapBy(a => s.stab.get(a) and s.row.get(a) == R_RUN) }

  action commit(n: S, t: ConfStep): bool = all {
    st' = normStab(routeRows(cur, n)),
    conf_step' = if (REC) t else conf_step,
  }

  // an evaluation's step: the row writes of its dispatch go through the router (`routeRows`), and the evaluation re-submits its own
  // entry AFTER its dispatch has returned (`run_convergence_tick` re-enqueues when it emitted a non-Noop action), so the re-submit
  // takes a slot younger than every entry the dispatch's own writes queued. `rqWl` / `rqSvc`: this evaluation's reconciler re-submits
  // now (an evaluation whose dispatch returns later, the placement and the reclaim call, re-submits at its return instead).
  action commitEval(n: S, t: ConfStep, rqWl: bool, rqSvc: bool): bool = all {
    st' = normStab(reSubmit(routeRows(cur, n), rqWl, rqSvc)),
    conf_step' = if (REC) t else conf_step,
  }

  // a step that does not go through the interest router (boot's own submissions are explicit)
  action commitRaw(n: S, t: ConfStep): bool = all {
    st' = normStab(n),
    conf_step' = if (REC) t else conf_step,
  }

  action init = all {
    st' = {
      // model index = allocation ordinal: the driver projects alloc_floor (one above the greatest ordinal the head scoped), clamped to at least 1, the model's first index
      ph: H_NONE, hv: 0, creates: 0, floor: 1, body: false, stopF: false, spec: 0, dreq: false,
      hp: KS.mapBy(k => -1), hpArg: KS.mapBy(k => 0), place: 0, due: 0, sq: false, sOld: false, supDue: false,
      row: AL.mapBy(a => R_UNM), lp: AL.mapBy(a => LP_NONE), alive: AL.mapBy(a => false),
      cbase: 0, vol: V_ABSENT, claim: 0, dirty: false, rph: RP_IDLE,
      vip: false, fr: false, facts: false, backends: false, prog: false, brow: false, stab: AL.mapBy(a => false),
      down: false, faults: FB, leaked: false, stray: false, redeploy: false
    },
    conf_step' = variant("Init", ()),
  }


  // ---------------------------------------------------------------- helpers
  // DD-4: a row is visible to the head's incarnation iff its index is at or above the head's alloc floor
  def vis(s: S, a: int): bool = s.row.get(a) != R_UNM and a >= s.floor
  def live(s: S, a: int): bool = s.row.get(a) == R_PEND or s.row.get(a) == R_RUN or s.row.get(a) == R_DRAIN
  def liveVis(s: S): bool = AL.exists(a => vis(s, a) and live(s, a))
  def anyLive(s: S): bool = AL.exists(a => live(s, a))
  // a row the stop arm owes a StopAllocation: Running, or Draining (ADR-0441 item 4: the recorded end is completed in every intent and phase)
  def runVis(s: S): bool = AL.exists(a => vis(s, a) and (s.row.get(a) == R_RUN or s.row.get(a) == R_DRAIN))
  def drainVis(s: S): bool = AL.exists(a => vis(s, a) and s.row.get(a) == R_DRAIN)
  // backend membership renders Running rows only: a Draining row leaves the backend row at the record (ADR-0441 item 2, R7)
  def bkVis(s: S): bool = AL.exists(a => vis(s, a) and s.row.get(a) == R_RUN)
  def volApplies(s: S): bool = s.dreq and hasVol(s.spec)
  def deadHolder(s: S): bool = s.claim > 0 and not(s.alive.get(s.claim))
  // DD-2: the Require on the head. A commit proceeds iff the head is byte-for-byte what the handler read.
  def guardOk(s: S, k: int): bool = OFF.contains("unguarded") or s.hv == s.hp.get(k)
  def conflict(s: S, k: int): bool = not(OFF.contains("unguarded")) and s.hv != s.hp.get(k)
  def hpSet(s: S, k: int, v: int, arg: int): S = { ...s, hp: s.hp.set(k, v), hpArg: s.hpArg.set(k, arg) }
  def hpClear(s: S, k: int): S = { ...s, hp: s.hp.set(k, -1) }

  // The broker's pending entries of the shared target `workload/<id>` (README, Execution model, "Admission order"). The broker keys an
  // entry by (reconciler, target); a submit at a pending key keeps its slot, a submit at a fresh key takes the next slot, and the
  // loop admits the oldest eligible key whose target is free (`eval_broker.rs:105-165`). So of the two reconcilers whose entries
  // this spec distinguishes, the one whose entry was first submitted goes first. `due` is the workload-lifecycle entry, `sq` the
  // service-lifecycle entry, `sOld` that the service entry is the older of two pending entries (svid-lifecycle's entry is a third
  // key on the same target; it changes nothing the spec models and is not modelled).
  def subWl(s: S): S = if (not(ORD) or s.due == 1) s else { ...s, due: 1, sOld: s.sq }
  def subSvc(s: S): S = if (not(ORD) or s.sq) s else { ...s, sq: true, sOld: false }
  def reSubmit(s: S, rqWl: bool, rqSvc: bool): S =
    if (rqSvc) subSvc(if (rqWl) subWl(s) else s) else (if (rqWl) subWl(s) else s)
  // The interest router submits one entry per interested reconciler for the target on every accepted allocation-row write
  // (`route_observation_row`, `lib.rs:5485-5523`): service-lifecycle, svid-lifecycle (not modelled) and workload-lifecycle,
  // in the interest table's order, which is the registered (name) order, so service-lifecycle precedes workload-lifecycle.
  // The router filters by kind only for a `ProbeResult`; an `AllocStatus` row routes to every interested reconciler whatever
  // the workload kind (`service_lifecycle.rs:517-519` declares the interest unconditionally), so a Job's row write queues
  // service-lifecycle's entry too (its evaluation of a Job is a no-op, see `EvaluateService`). A write is an allocation row
  // changing state or the row gaining the `Stable` claim (`stab`: the row's state stays Running). It runs after the write, so
  // an entry it creates is newer than any entry already pending; an entry already pending keeps its slot.
  def routeRows(c: S, n: S): S = if (n.row != c.row or n.stab != c.stab) subWl(subSvc(n)) else n
  // the workload-lifecycle evaluation the broker would admit next of the pair: its entry is queued and not younger than the service
  // entry. An evaluation always has its entry: the self re-enqueue and the resync pass (`ResyncPass`) are submissions.
  def wlNext(s: S): bool = not(ORD) or (s.due == 1 and (not(s.sq) or not(s.sOld)))
  def svcNext(s: S): bool = not(ORD) or (s.sq and (s.due == 0 or s.sOld))

  // DD-5: the stages, each decided from observed state (the single decider of "what is left")
  def endSat(s: S): bool = not(liveVis(s))
  def purgeSat(s: S): bool = not(isSvc(s.spec)) or (not(s.backends) and not(s.prog))
  def addrSat(s: S): bool = not(s.facts) and not(s.fr) and not(s.vip)
  def volSat(s: S): bool = not(volApplies(s)) or s.vol == V_ABSENT

  // The target `workload/<id>` is held by one evaluation at a time (WorkloadLifecycle, ServiceLifecycle and svid-lifecycle all use
  // it). A WorkloadLifecycle evaluation holds it while an executor it dispatched has not returned: the placement's StartAllocation
  // dispatch (`place`: the Pending row not yet written) and then the WHOLE LAUNCH, because `StartAllocation` awaits `driver.start`
  // and then writes the launch's terminal row inside the same dispatch, so the evaluation is in flight exactly while the launch's
  // row is Pending (`launching`): it ends at the terminal step of the launch (`GuestReady` writes Running; the supersession
  // abandon, `VmmSpawn` of a superseded launch and `LaunchDeadline` write the ended row), or with the reclaim call (`rph`).
  // A superseded dispatch or launch still holds the target until it returns: supersession only makes the launch end at once.
  // (A crash drops the evaluation and Boot ends every Pending row, so `launching` never holds the target of a later process.)
  def launching(s: S): bool = AL.exists(a => s.row.get(a) == R_PEND)
  def busy(s: S): bool = s.place != 0 or launching(s) or s.rph != RP_IDLE

  // production's completion floor (`AllocFloor::raised_above`): never lower than the head's, one above the greatest row index of the
  // workload. An index reserved by a dropped dispatch has no row and is not counted.
  def rowTop(s: S): int = AL.fold(0, (m, a) => if (s.row.get(a) != R_UNM and a > m) a else m)
  // production's `issued_ordinal` (`workload_lifecycle.rs`, ADR-0413/0414): `max(floor, 1 + greatest in-scope ordinal)`, and the floor
  // when no in-scope row is held. In scope = at or above the head's floor (`vis`). Nothing is reserved: an ordinal whose dispatch was
  // dropped before its first row (a crash) is issued again by the next evaluation. While a placement is in flight (`place != 0`) no
  // row and no floor can change (the evaluation holds the target, `busy`), so the value computed at the evaluation is the value at
  // `WlPlaceWrite`.
  def visTop(s: S): int = AL.fold(0, (m, a) => if (vis(s, a) and a > m) a else m)
  def issueIdx(s: S): int = if (s.floor > visTop(s) + 1) s.floor else visTop(s) + 1
  def raisedFloor(s: S): int = if (rowTop(s) == 0) s.floor else if (s.floor > rowTop(s) + 1) s.floor else rowTop(s) + 1

  def abandon(s: S, a: int): S =
    { ...s, row: s.row.set(a, R_END), lp: s.lp.set(a, LP_NONE), alive: s.alive.set(a, false) }
  // ADR-0334 / ADR-0355: supersession abandons a launch before any effect (lane open) at once; a launch at the guest-boot wait
  // (VMM spawned) abandons at once (row Ended, VMM killed, claim lingers until Drain); a launch mid-create (volume ensured)
  // finishes the create, and its boot wait then sees the raised signal and abandons the same way (LP_SUP, read by VmmSpawn)
  // A launch at LP_ENS whose volume claim is held (a dead holder lingering) is in the claim wait, which reads the signal before each
  // poll and in its sleep (`attach_volume`, vm_driver.rs:1420-1444): it abandons at once, no VMM created, the volume kept. With the
  // claim free it is at or past the last read before the create (point 4, `vm_driver.rs:1492-1527`) and the create runs to its end.
  def supersedeAll(s: S): S =
    AL.fold(s, (acc, a) =>
      if (acc.row.get(a) != R_PEND) acc
      else if (acc.lp.get(a) == LP_LANE or acc.lp.get(a) == LP_BOOT) abandon(acc, a)
      else if (acc.lp.get(a) == LP_ENS and acc.claim != 0) abandon(acc, a)
      else if (acc.lp.get(a) == LP_ENS) { ...acc, lp: acc.lp.set(a, LP_SUP) }
      else acc)

  // the handlers' supersede_workload_lane call (stop, restart and delete each make it after their commit): the lane abandons the
  // launches above and an in-flight placement dispatch (place 1 to 2) makes its row write land Ended
  def laneSupersede(s: S): S =
    { ...supersedeAll(s), place: if (s.place == 1) 2 else s.place }

  // ---------------------------------------------------------------- operator handlers (DD-2)
  // submit: only a head none or Deleted admits a create; every other phase is decided at the read (409 / unchanged)
  action CreateRead(sp: int): bool = all {
    OPS.contains("create"), not(cur.down), cur.hp.get(K_CR) == -1, SPECS.contains(sp),
    cur.ph == H_NONE or cur.ph == H_DELETED, cur.creates < NINC,
    commit(hpSet(cur, K_CR, cur.hv, sp), variant("CreateRead", { sp: sp })),
  }
  action CreateCommit: bool = all {
    not(cur.down), cur.hp.get(K_CR) != -1, cur.creates < NINC, guardOk(cur, K_CR),
    commit(subWl({ ...hpClear(cur, K_CR), ph: H_DECL, hv: cur.hv + 1, creates: cur.creates + 1, cbase: rowTop(cur) + 1, body: true,
             // the handler enqueues a WorkloadLifecycle evaluation right after the commit (`enqueue_workload_lifecycle_eval`)
             stopF: false, spec: cur.hpArg.get(K_CR), dreq: false,
             // DD-6: the submit handler acquires the Service's VIP and F before the guarded create and upserts the listener
             // facts after it; the commit takes them as held (a Job holds none). Before a create the head is none or Deleted,
             // where the VIP, F and facts are all free: init for none, I_ADDRESSES_FREE_AT_COMPLETE for Deleted. So this
             // assignment overwrites nothing.
             vip: isSvc(cur.hpArg.get(K_CR)), fr: isSvc(cur.hpArg.get(K_CR)), facts: isSvc(cur.hpArg.get(K_CR)),
             redeploy: cur.redeploy or cur.ph == H_DELETING }), variant("CreateCommit", ())),
  }
  action CreateConflict: bool = all {
    not(cur.down), cur.hp.get(K_CR) != -1, conflict(cur, K_CR),
    commit(hpClear(cur, K_CR), variant("CreateConflict", ())),
  }

  action StopRead: bool = all {
    OPS.contains("stop"), not(cur.down), cur.hp.get(K_ST) == -1, cur.ph == H_DECL, not(cur.stopF),
    commit(hpSet(cur, K_ST, cur.hv, 0), variant("StopRead", ())),
  }
  action StopCommit: bool = all {
    not(cur.down), cur.hp.get(K_ST) != -1, guardOk(cur, K_ST),
    // stop_workload calls supersede_workload_lane right after its commit and then enqueues the evaluation; both are part of this
    // step (a crash between them equals a crash after: the lane and the queue are in memory, boot's resync re-evaluates)
    commit(subWl({ ...laneSupersede(hpClear(cur, K_ST)), stopF: true, stray: cur.stray or cur.ph != H_DECL }), variant("StopCommit", ())),
  }
  action StopConflict: bool = all {
    not(cur.down), cur.hp.get(K_ST) != -1, conflict(cur, K_ST),
    commit(hpClear(cur, K_ST), variant("StopConflict", ())),
  }

  // `workload restart` of a stopped workload (the resume): clears `/stop`, increments `/generation` (not modelled)
  action RestartRead: bool = all {
    OPS.contains("restart"), not(cur.down), cur.hp.get(K_RS) == -1, cur.ph == H_DECL, cur.stopF,
    commit(hpSet(cur, K_RS, cur.hv, 0), variant("RestartRead", ())),
  }
  action RestartCommit: bool = all {
    not(cur.down), cur.hp.get(K_RS) != -1, guardOk(cur, K_RS),
    // restart_workload supersedes the lane after its commit exactly as stop does and enqueues the evaluation, which places when
    // no live row of the incarnation remains
    commit(subWl({ ...laneSupersede(hpClear(cur, K_RS)), stopF: false, stray: cur.stray or cur.ph != H_DECL }), variant("RestartCommit", ())),
  }
  action RestartConflict: bool = all {
    not(cur.down), cur.hp.get(K_RS) != -1, conflict(cur, K_RS),
    commit(hpClear(cur, K_RS), variant("RestartConflict", ())),
  }

  // delete: head Declared only (Deleting / Deleted answer AlreadyDeleting / AlreadyDeleted at the read; a declared volume
  // without --volumes is 409 volume_requires_flag, nothing written)
  action DeleteRead(vol: bool): bool = all {
    OPS.contains("delete"), not(cur.down), cur.hp.get(K_DEL) == -1, cur.ph == H_DECL,
    hasVol(cur.spec) implies vol,
    commit(hpSet(cur, K_DEL, cur.hv, if (vol) 1 else 0), variant("DeleteRead", { vol: vol })),
  }
  action DeleteCommit: bool = all {
    not(cur.down), cur.hp.get(K_DEL) != -1, guardOk(cur, K_DEL),
    commit({ ...hpClear(cur, K_DEL), ph: H_DELETING, hv: cur.hv + 1, dreq: cur.hpArg.get(K_DEL) == 1, supDue: true,
      // DD-1 (ADR-0389): the declaration stays through Deleting. Hazard "bodyAtDelete" removes it at this commit.
      body: cur.body and not(OFF.contains("bodyAtDelete")), stopF: cur.stopF and not(OFF.contains("bodyAtDelete")) },
      variant("DeleteCommit", ())),
  }
  action DeleteConflict: bool = all {
    not(cur.down), cur.hp.get(K_DEL) != -1, conflict(cur, K_DEL),
    commit(hpClear(cur, K_DEL), variant("DeleteConflict", ())),
  }
  // `wake_after_committed_delete`: supersede the open lane, then enqueue the teardown evaluation
  action DeleteSupersede: bool = all {
    not(cur.down), cur.supDue,
    commit(subWl({ ...laneSupersede(cur), supDue: false }), variant("DeleteSupersede", ())),
  }

  // ---------------------------------------------------------------- WorkloadLifecycle evaluation (DD-5)
  // The planner's output, each part decided from the state the evaluation hydrated (the state at the action's start).
  // Declared and stopped: StopAllocation for every Running row. Declared and not stopped: StartAllocation when no live row of the
  // incarnation exists (an index is left to mint). Deleting (`plan_teardown`): while an allocation is live only StopAllocation for
  // the Running rows; otherwise ReleaseServiceFrontend (the purge landed, facts or F held), ReleaseServiceVip (the purge landed,
  // the frontend half gone, the allocator holds it), ReclaimWorkloadVolume (the request had volumes, the pool reports the volume
  // present), and CompleteWorkloadDeletion alone when no stage remains. Pacing is time and is abstracted (A-PACE): every paced
  // action the planner plans is emitted. One evaluation emits at most one of ReleaseServiceFrontend and ReleaseServiceVip: the VIP
  // release is planned only when the hydrated state shows the frontend half gone (`workload_lifecycle.rs:2371-2395`).
  // Hazard "latch": the VIP release is emitted once (the act-once View marker), i.e. not again after a release attempt. The
  // marker is set exactly by a release attempt that left the VIP held, which is a failed allocator write (`vipFail`, the only
  // thing that spends `faults` in the hazard instance wd_bugLatch: OPS has only create, delete, relFail; FB = 1; NINC = 1, so no
  // later create resets it). So there the marker is set iff `faults != FB`. The equivalence holds only in that instance.
  def emitVip(s: S): bool = s.vip and not(s.facts) and not(s.fr) and (not(OFF.contains("latch")) or s.faults == FB)
  def stopEmit(s: S): bool = (s.ph == H_DECL and (s.stopF or drainVis(s))) or (s.ph == H_DELETING and not(endSat(s)))
  def placeEmit(s: S): bool = s.ph == H_DECL and not(s.stopF) and not(liveVis(s)) and issueIdx(s) <= NA
  def relFrEmit(s: S): bool = s.ph == H_DELETING and endSat(s) and purgeSat(s) and (s.facts or s.fr)
  def relVipEmit(s: S): bool = s.ph == H_DELETING and endSat(s) and purgeSat(s) and emitVip(s)
  // Hazard "reclaimNoGuard": no live-allocation gate and no kernel claim.
  def reclaimEmit(s: S): bool =
    s.ph == H_DELETING and volApplies(s) and s.vol != V_ABSENT and (endSat(s) or OFF.contains("reclaimNoGuard"))
  // Hazard "completeEarly": the completion is emitted without waiting for the stages.
  def completeEmit(s: S): bool =
    s.ph == H_DELETING and (OFF.contains("completeEarly") or and { endSat(s), purgeSat(s), addrSat(s), volSat(s) })
  def hasWork(s: S): bool =
    (stopEmit(s) and runVis(s)) or placeEmit(s) or relFrEmit(s) or relVipEmit(s) or reclaimEmit(s) or completeEmit(s)

  def endRunning(s: S): S =
    AL.fold(s, (acc, a) =>
      if (vis(acc, a) and (acc.row.get(a) == R_RUN or acc.row.get(a) == R_DRAIN))
        { ...acc, row: acc.row.set(a, R_END), lp: acc.lp.set(a, LP_NONE), alive: acc.alive.set(a, false) }
      else acc)

  // One evaluation: hydrate, plan (a placement issues `issueIdx`, carried by its StartAllocation action), persist the View (the View
  // holds no index the model reads: a crash that drops the dispatch before its row leaves nothing, and the next evaluation issues the
  // same ordinal again with a fresh id), then dispatch every action in turn. An executor that returns at once is finished by the time the
  // action ends (a crash between two of them equals a crash before the evaluation: the dropped suffix is re-planned from observed
  // state); the placement dispatch, the launch it starts and the reclaim call return later (`WlPlaceWrite`, the launch's terminal step,
  // the reclaim steps) and hold the target until they do. `vipFail`: the allocator write of ReleaseServiceVip fails (typed error; the other actions of the evaluation
  // are still dispatched, `dispatch_with_guest_network` isolates errors per action); the stage stays and the planner re-emits it.
  action EvaluateWorkload(vipFail: bool): bool = all {
    not(cur.down), not(busy(cur)), wlNext(cur),
    vipFail implies and { OPS.contains("relFail"), relVipEmit(cur), cur.faults > 0 },
    val s1 = if (stopEmit(cur)) endRunning(cur) else cur
    val s2 = if (relFrEmit(cur)) { ...s1, facts: false, fr: false } else s1
    val s3 = if (relVipEmit(cur)) (if (vipFail) { ...s2, faults: s2.faults - 1 } else { ...s2, vip: false }) else s2
    val s4 = if (reclaimEmit(cur)) { ...s3, vol: V_ACTIVE, rph: RP_BEGUN } else s3
    val s5 = if (completeEmit(cur))
      { ...s4, ph: H_DELETED, hv: s4.hv + 1, body: false, stopF: false,
        floor: if (OFF.contains("noFloor")) s4.floor else raisedFloor(s4), supDue: false }
    else s4
    val s6 = if (placeEmit(cur)) { ...s5, place: 1 } else s5
    // the entry is admitted (removed from the broker). The service entry a StopAllocation hands off (`EnqueueEvaluation`,
    // ADR-0101) and the one the router queues for the Ended rows are the same entry: `commitEval` queues it on any row change.
    // The evaluation that emitted a non-Noop action (`hasWork`) re-submits its own entry once its dispatch has returned
    // (`reconciler_runtime.rs:1641-1646`, `:1757-1763`): in this step when every executor returns at once, so the slot is younger
    // than the entries its own row writes queued; at the return of the placement (its launch's terminal step, where the entry
    // the Pending write queued is still pending, so the re-submit keeps its slot and changes nothing) and of the reclaim call
    // (`ReclaimHeld`, `ReclaimRemove`, `LvKill`) otherwise
    commitEval({ ...s6, due: 0, sOld: false }, variant("EvaluateWorkload", { vipFail: vipFail }),
      hasWork(cur) and not(placeEmit(cur) or reclaimEmit(cur)), false),
  }

  // The StartAllocation dispatch writes the launch's Pending row at the issued ordinal and then awaits `driver.start` (the evaluation
  // stays in flight: `launching`). A supersession that raised the lane signal meanwhile (place 2) abandons the launch at its first
  // observation point (`vm_driver.rs:1492`): the row is Pending and Ended at once, as in supersedeAll
  action WlPlaceWrite: bool = all {
    not(cur.down), cur.place != 0,
    commit({ ...cur, row: cur.row.set(issueIdx(cur), if (cur.place == 2) R_END else R_PEND),
             lp: cur.lp.set(issueIdx(cur), if (cur.place == 2) LP_NONE else LP_LANE), place: 0 },
           variant("WlPlaceWrite", ())),
  }

  // D15 (ADR-0441), environment: the stop arm recorded the end it intends (a Running row becomes Draining), destroyed the execution
  // and its end write has not landed (a store write error, charged to the fault budget). The VMM is dead; its kernel claim lingers
  // until Drain as for any dead holder. The planner's next StopAllocation, or boot, completes the row (`endRunning`). Enabled while
  // no evaluation is in flight: the arm's record and stop happen inside an evaluation, which has returned by now
  action StopRecordsEnd(a: int): bool = all {
    OPS.contains("drain"), not(cur.down), not(busy(cur)), cur.faults > 0,
    vis(cur, a), cur.row.get(a) == R_RUN,
    commit({ ...cur, row: cur.row.set(a, R_DRAIN), alive: cur.alive.set(a, false), lp: cur.lp.set(a, LP_NONE), faults: cur.faults - 1 },
      variant("StopRecordsEnd", { a: a })),
  }

  // ---------------------------------------------------------------- launch lane / worker (phase Declared only)
  action LaunchEnsure(a: int): bool = all {
    not(cur.down), cur.row.get(a) == R_PEND, cur.lp.get(a) == LP_LANE, hasVol(cur.spec),
    commit({ ...cur, vol: V_ACTIVE, dirty: if (cur.vol == V_ABSENT) false else cur.dirty, lp: cur.lp.set(a, LP_ENS) },
      variant("LaunchEnsure", { a: a })),
  }
  def spawnReady(s: S, a: int): bool = and {
    s.row.get(a) == R_PEND,
    if (hasVol(s.spec)) and { s.lp.get(a) == LP_ENS or s.lp.get(a) == LP_SUP, s.vol == V_ACTIVE, s.claim == 0 } else s.lp.get(a) == LP_LANE,
  }
  action VmmSpawn(a: int): bool = all {
    not(cur.down), spawnReady(cur, a),
    // a superseded launch's create runs to its end (the claim is taken), then the boot wait sees the signal: row Ended, VMM
    // killed, claim lingers; it never reaches GuestReady
    if (cur.lp.get(a) == LP_SUP)
      commit({ ...abandon(cur, a), claim: a }, variant("VmmSpawn", { a: a }))
    else
      commit({ ...cur, alive: cur.alive.set(a, true), lp: cur.lp.set(a, LP_BOOT), claim: if (hasVol(cur.spec)) a else cur.claim },
        variant("VmmSpawn", { a: a })),
  }
  action GuestReady(a: int): bool = all {
    not(cur.down), cur.row.get(a) == R_PEND, cur.lp.get(a) == LP_BOOT, cur.alive.get(a),
    commit({ ...cur, row: cur.row.set(a, R_RUN), lp: cur.lp.set(a, LP_NONE) }, variant("GuestReady", { a: a })),
  }

  // the guest-boot wait's own bound (VM_BOOT_DEADLINE): a non-superseded launch whose guest never readies fails: the row ends,
  // the VMM is killed and its claim lingers until Drain. The deadline is Overdrive's own timer (fair); the guest's
  // `GuestReady` is not, so this bound is what lets such a launch finish.
  action LaunchDeadline(a: int): bool = all {
    not(cur.down), cur.row.get(a) == R_PEND, cur.lp.get(a) == LP_BOOT,
    commit(abandon(cur, a), variant("LaunchDeadline", { a: a })),
  }

  // ---------------------------------------------------------------- service owners
  // ServiceLifecycle evaluation (target `workload/<id>`, so never beside a WorkloadLifecycle evaluation in flight). It hydrates from
  // the declaration: for a Job, or with no body, it hydrates empty and emits nothing (`service_spec_from_intent` is `None` for a Job,
  // `service_lifecycle.rs:764-783`, `:1011-1017`), a no-op that only consumes its entry. For a Service it emits (1) `FinalizeFailed`
  // with the `Stable` claim for a Running allocation that does not carry it yet, when the declaration opts out of startup probes
  // (assumption A-STABLE; `service_lifecycle.rs:608-621`), which rewrites the allocation row (state unchanged) and so goes through
  // the router (`write_alloc_lifecycle`, `action_shim/mod.rs:2086-2090`), and (2) the backend row, when the Service holds its VIP
  // (`service_dataplane_identities`, `:893-900`) and the observed row is missing or differs from the Running members
  // (`service_backend_row_actions`, `:1120-1176`). An evaluation that emitted either re-submits its own entry once its dispatch has
  // returned (`reconciler_runtime.rs:1641-1646`).
  def svcOwns(s: S): bool = isSvc(s.spec) and s.body and (s.ph == H_DECL or s.ph == H_DELETING)
  def svcDp(s: S): bool = svcOwns(s) and s.vip
  def stableEmit(s: S): bool = svcOwns(s) and AL.exists(a => vis(s, a) and s.row.get(a) == R_RUN and not(s.stab.get(a)))
  def backendEmit(s: S): bool = svcDp(s) and not(s.brow and s.backends == bkVis(s))
  def svcEmit(s: S): bool = stableEmit(s) or backendEmit(s)
  action EvaluateService: bool = all {
    not(cur.down), not(busy(cur)), svcNext(cur),
    commitEval({ ...cur, sq: false, sOld: false, brow: if (ORD) (cur.brow or svcDp(cur)) else cur.brow,
                 backends: if (svcDp(cur)) bkVis(cur) else cur.backends,
                 stab: if (ORD and stableEmit(cur)) AL.mapBy(a => cur.stab.get(a) or (vis(cur, a) and cur.row.get(a) == R_RUN)) else cur.stab },
      variant("EvaluateService", ()), false, svcEmit(cur)),
  }
  // ServiceMapHydrator evaluation (target `service/<id>`): converges the dataplane entry to the backend row: programs it, or purges it.
  // The purge derives the service id from the listener fact and the VIP: it needs both (G-4)
  action EvaluateHydrator: bool = all {
    not(cur.down), cur.facts, cur.vip, cur.backends != cur.prog,
    commit({ ...cur, prog: cur.backends }, variant("EvaluateHydrator", ())),
  }

  // ---------------------------------------------------------------- volume erase: the reclaim call (DD-7, stage ErasingVolume)
  // `ReclaimWorkloadVolume` is dispatched by `EvaluateWorkload` (it sets `rph` to RP_BEGUN, activating the volume if inactive); the
  // call then runs claim, zero, release, remove as the pool's steps and returns, and the evaluation holds the target until it does.
  action ReclaimClaim: bool = all {
    not(cur.down), cur.rph == RP_BEGUN,
    if (OFF.contains("reclaimNoGuard")) commit({ ...cur, rph: RP_CLAIMED }, variant("ReclaimClaim", ()))
    else all { cur.claim == 0, commit({ ...cur, claim: RC, rph: RP_CLAIMED }, variant("ReclaimClaim", ())) },
  }
  // the claim is held by another opener: Err(Held), no zeroing, no removal; the call returns and the planner retries
  action ReclaimHeld: bool = all {
    not(cur.down), cur.rph == RP_BEGUN, not(OFF.contains("reclaimNoGuard")), cur.claim != 0,
    commit(subWl({ ...cur, rph: RP_IDLE }), variant("ReclaimHeld", ())),
  }
  action ReclaimZero: bool = all {
    not(cur.down), cur.rph == RP_CLAIMED,
    commit({ ...cur, dirty: false, rph: RP_ZEROED }, variant("ReclaimZero", ())),
  }
  action ReclaimRelease: bool = all {
    not(cur.down), cur.rph == RP_ZEROED,
    commit({ ...cur, claim: if (cur.claim == RC) 0 else cur.claim, rph: RP_RELEASED }, variant("ReclaimRelease", ())),
  }
  // lvremove: the reclaimer holds the exclusive claim from ReclaimClaim to ReclaimRelease and nothing else can take it, so at
  // RP_RELEASED the claim is free and the device has no opener (a transient EBUSY from a concurrent probe is a retry of the same
  // call, i.e. the planner re-emitting, not a protocol state)
  action ReclaimRemove: bool = all {
    not(cur.down), cur.rph == RP_RELEASED,
    commit(subWl({ ...cur, vol: V_ABSENT, leaked: cur.leaked or cur.dirty, dirty: false, rph: RP_IDLE }),
      variant("ReclaimRemove", ())),
  }
  // environment: lvremove is killed and leaves the volume present and inactive; the call returns an error
  action LvKill: bool = all {
    OPS.contains("lvKill"), not(cur.down), cur.rph == RP_RELEASED, cur.faults > 0,
    commit(subWl({ ...cur, vol: V_INACT, rph: RP_IDLE, faults: cur.faults - 1 }), variant("LvKill", ())),
  }

  // ---------------------------------------------------------------- kernel, guest and environment
  // a VMM (live, or dead with its in-flight I/O draining) writes through its claim
  action GuestWrite: bool = all {
    cur.vol != V_ABSENT, cur.claim > 0, not(cur.dirty),
    commit({ ...cur, dirty: true }, variant("GuestWrite", ())),
  }
  action Drain: bool = all {
    deadHolder(cur),
    commit({ ...cur, claim: 0 }, variant("Drain", ())),
  }
  // environment: the control plane dies. Handlers, lanes, the evaluation in flight and the reclaim call are lost (the queued
  // evaluation too); the reclaimer's claim closes with its fd; in-memory facts and F are lost; spawned VMMs keep running (strays),
  // rows stay as they were until Boot; an ordinal whose dispatch had no row yet is issued again by the next evaluation
  action CpCrash: bool = all {
    OPS.contains("crash"), not(cur.down), cur.faults > 0,
    commit({ ...cur, down: true, lp: AL.mapBy(a => LP_NONE), hp: KS.mapBy(k => -1), place: 0, due: 0, sq: false, sOld: false, supDue: false, rph: RP_IDLE,
             claim: if (cur.claim == RC) 0 else cur.claim, facts: false, fr: false, faults: cur.faults - 1 },
      variant("CpCrash", ())),
  }
  // boot reclamation (A4), before the first evaluation: strays killed (their claims linger), every non-terminal row ends
  // (LaunchLostWithControlPlane / reclaimed). F is rebuilt for every Service body of a Declared or Deleting head; the listener
  // facts only while the allocator still holds the VIP (a Service whose VIP is released is skipped), so after the VIP release a
  // crash and boot leaves F held with no facts (which is why the one frontend release also covers F held with no facts). The boot's
  // resync pass then enqueues an evaluation of the workload (every reconciler's managed targets): the next step of a Declared or
  // Deleting workload is that evaluation.
  action Boot: bool = all {
    cur.down,
    commitRaw({ ...cur, down: false, alive: AL.mapBy(a => false),
             row: AL.mapBy(a => if (cur.row.get(a) == R_UNM) R_UNM else R_END),
             facts: cur.body and isSvc(cur.spec) and (cur.ph == H_DECL or cur.ph == H_DELETING) and cur.vip,
             fr: cur.body and isSvc(cur.spec) and (cur.ph == H_DECL or cur.ph == H_DELETING),
             due: if (ORD and (rowsAtBoot(cur) or cur.ph == H_DECL or cur.ph == H_DELETING)) 1 else 0,
             sq: ORD and bootSvc(cur), sOld: ORD and bootSvc(cur) and not(reclaimedAtBoot(cur)) }, variant("Boot", ())),
  }

  // boot's queue for the shared target. In `boot_server` the order is: boot reclamation (`vm_reclamation_boot::converge`,
  // `lib.rs:4816`), then the interest router's spawn (`lib.rs:5160`), whose task LISTs the allocation rows, then the scheduler
  // (built unstarted at `lib.rs:5114`, started by the entry point after `boot_server` returns), whose first resync pass
  // submits every reconciler's managed targets (`reconciler_runtime.rs:1510-1522`).
  //  1. Reclamation first, and only for a row that is still non-terminal at boot, i.e. a Running row whose VMM survives
  //     (`close_lost_launches` ends every Pending row first, submitting nothing, `vm_reclamation_boot.rs:85,240-256`; a
  //     terminal row's stranded artifacts are discarded with no row write and no submission, `vm_reclamation.rs:164-173`;
  //     `plan_reclamation` emits `ReclaimAllocation` for a non-terminal row, `:175-181`). For each such row the executor
  //     submits workload-lifecycle, then service-lifecycle, then svid-lifecycle, unconditionally
  //     (`action_shim/reclamation.rs:381-397`; the same order is asserted at `:603-693`). So the workload entry is the older.
  //  2. The router's List submits, per row of any workload (whatever its head), service-lifecycle, svid-lifecycle,
  //     workload-lifecycle in that order (`list_and_route` `lib.rs:5545`, `route_observation_row`, interest table in name
  //     order); the pass submits, in name order, service-lifecycle for a Service workload that has an allocation row or an
  //     assigned VIP (`service_lifecycle.rs:521-545`) and workload-lifecycle for a workload with a canonical intent or a row
  //     (`workload_lifecycle.rs:218`). An entry already pending keeps its slot, so these two add nothing to a workload that
  //     reclamation queued, and for a workload reclamation did not touch, the service entry is first submitted before the
  //     workload entry whichever of the two runs first (both walk the name order).
  def reclaimedAtBoot(s: S): bool = AL.exists(a => s.row.get(a) == R_RUN or s.row.get(a) == R_DRAIN)
  def rowsAtBoot(s: S): bool = AL.exists(a => s.row.get(a) != R_UNM)
  // service-lifecycle's entry at boot: the router's List submits it for every row of any workload kind; the pass for a Service whose
  // intent exists and that holds a row or its VIP
  def bootSvc(s: S): bool = rowsAtBoot(s) or (isSvc(s.spec) and s.body and s.vip and (s.ph == H_DECL or s.ph == H_DELETING))

  // the resync pass (`start_pass_if_due`, every 30 s on the injected clock: Overdrive's own timer): it submits, in name order,
  // service-lifecycle's entry for a Service whose intent exists and that holds an allocation row or its VIP
  // (`service_lifecycle.rs:521-545`) and workload-lifecycle's entry for every workload with an intent or a row
  // (`workload_lifecycle.rs:218`). It is the level backstop that runs a workload evaluation when the planner has work and nothing
  // is queued (a stage another owner completed, e.g. the purge). Enabled where the driver can run it: the target is free, nothing of
  // the workload is queued and the planner has work (a pass that queues nothing new is a stutter).
  def passSvc(s: S): bool = isSvc(s.spec) and s.body and (rowsAtBoot(s) or s.vip)
  action ResyncPass: bool = all {
    ORD, not(cur.down), not(busy(cur)), cur.due == 0, hasWork(cur),
    commit(subWl(if (passSvc(cur)) subSvc(cur) else cur), variant("ResyncPass", ())),
  }

  // ---------------------------------------------------------------- composition
  action step = {
    nondet a = AL.oneOf()
    nondet sp = SPECS.oneOf()
    nondet v = Set(true, false).oneOf()
    any {
      CreateRead(sp), CreateCommit, CreateConflict, StopRead, StopCommit, StopConflict, RestartRead, RestartCommit,
      RestartConflict, DeleteRead(v), DeleteCommit, DeleteConflict, DeleteSupersede,
      EvaluateWorkload(v), StopRecordsEnd(a), WlPlaceWrite, LaunchEnsure(a), VmmSpawn(a), GuestReady(a), LaunchDeadline(a),
      EvaluateService, EvaluateHydrator, ResyncPass,
      ReclaimClaim, ReclaimHeld, ReclaimZero, ReclaimRelease, ReclaimRemove,
      LvKill, GuestWrite, Drain, CpCrash, Boot,
    }
  }

  // ---------------------------------------------------------------- invariants (each named after its decision)
  // DD-5 / DD-1: nothing is removed before everything it guards: a Deleted head means no live allocation, no VMM, the erased
  // volume (when requested) and the declaration removed; while Deleting the declaration (body) is still there
  val I_COMPLETE_LAST = and {
    st.ph == H_DELETING implies st.body,
    st.ph == H_DELETED implies and {
      not(st.body), not(st.stopF), not(anyLive(st)), AL.forall(a => not(st.alive.get(a))),
      volSat(st), st.rph == RP_IDLE,
    },
  }
  // DD-6: a Deleted head holds no VIP, no F, no listener facts, no backend row and no dataplane entry
  val I_ADDRESSES_FREE_AT_COMPLETE = st.ph == H_DELETED implies and {
    not(st.vip), not(st.fr), not(st.facts), not(st.backends), not(st.prog),
  }
  // DD-7: a volume's extents are released only if every block of them was zeroed under the claim with no later write
  val I_NO_LEAK = not(st.leaked)
  // DD-7 / G-3: a reclaim in progress means no in-scope live row and no live VMM
  val I_ZERO_ONLY_WITHOUT_LIVE_ALLOC = st.rph != RP_IDLE implies and {
    not(liveVis(st)), AL.forall(a => not(st.alive.get(a))),
  }
  // DD-1 / G-2: no Declared revision is appended while the head is Deleting
  val I_REDEPLOY_REFUSED = not(st.redeploy)
  // DD-4: every row visible to the head (at or above its floor) was issued at or after the most recent create (`cbase`, model-only
  // ghost: one above the greatest row index at that create)
  val I_FRESH_INCARNATION = st.ph != H_NONE implies AL.forall(a => vis(st, a) implies a >= st.cbase)
  // DD-2 / G-1: a stop or restart never commits on a head that is not Declared, and `/stop` exists only with a declaration
  val I_NO_STRAY_STOP = and {
    not(st.stray),
    st.stopF implies (st.ph == H_DECL or st.ph == H_DELETING),
  }
  val Safety = and {
    I_COMPLETE_LAST, I_ADDRESSES_FREE_AT_COMPLETE, I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC,
    I_REDEPLOY_REFUSED, I_FRESH_INCARNATION, I_NO_STRAY_STOP,
  }


  // ---------------------------------------------------------------- liveness
  action fSupersede = DeleteSupersede
  action fEval = EvaluateWorkload(false)
  action fPlaceWrite = WlPlaceWrite
  action fDeadline = { nondet a = AL.oneOf() LaunchDeadline(a) }
  // the worker's create runs to its end (bounded by the VMM create deadline): a superseded launch mid-create finishes
  action fSpawn = { nondet a = AL.oneOf() VmmSpawn(a) }
  action fService = EvaluateService
  action fHydrator = EvaluateHydrator
  action fClaim = ReclaimClaim
  action fHeld = ReclaimHeld
  action fZero = ReclaimZero
  action fRelease = ReclaimRelease
  action fRemove = ReclaimRemove
  action fBoot = Boot
  action fResync = ResyncPass
  // Weak fairness only on Overdrive's own actions: the delete handler's supersession, the reconcile evaluations (the clean outcome:
  // pacing is a bounded wait on our own timer, the resync pass and the self re-enqueue re-run an evaluation that has work) and the
  // executors they dispatch (placement write, reclaim steps), the launch deadline, the worker's create (`VmmSpawn`), the service
  // owners' evaluations and boot reclamation. NOT fair: the guest (`GuestReady`, `GuestWrite`), the kernel (`Drain`), operators
  // (every handler read and commit) and every fault (a failing allocator write, `LvKill`, `CpCrash`).
  temporal FairProgress = and {
    weakFair(fSupersede, (st, conf_step)), weakFair(fEval, (st, conf_step)), weakFair(fPlaceWrite, (st, conf_step)),
    weakFair(fDeadline, (st, conf_step)), weakFair(fSpawn, (st, conf_step)),
    weakFair(fService, (st, conf_step)), weakFair(fHydrator, (st, conf_step)),
    weakFair(fClaim, (st, conf_step)), weakFair(fHeld, (st, conf_step)),
    weakFair(fZero, (st, conf_step)), weakFair(fRelease, (st, conf_step)), weakFair(fRemove, (st, conf_step)),
    weakFair(fBoot, (st, conf_step)), weakFair(fResync, (st, conf_step)),
  }
  // The one wait on a non-Overdrive actor: a dead VMM's claim lingers until the kernel drains it. The reclaim retries by pacing
  // with no wall bound (DD-7, by design), so the property is: an accepted delete completes, or from some point on the only
  // thing in the way is a dead holder's claim that never drains.
  val stuckDrain = deadHolder(st)
  temporal L_DELETE_COMPLETES = FairProgress.implies(
    always((st.ph == H_DELETING).implies(eventually(st.ph == H_DELETED or always(stuckDrain)))))

  // ---------------------------------------------------------------- named runs (one per critical scenario)
  // Every handler commit, and boot, enqueues the workload's evaluation; the loop admits it when the driver (or the runtime) takes it,
  // so a handler step or a crash may come between a commit and the evaluation it queued. The runs below take the evaluation next
  // where the scenario needs it, and the enabledness expectations name where an interleaving is open.
  // prefix: a Job-with-volume (spec 1) or Service-with-volume (spec 3) Running as allocation 1
  action volRunning(sp: int): bool =
    init.then(CreateRead(sp)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite).then(LaunchEnsure(1))
      .then(VmmSpawn(1)).then(GuestReady(1))

  // a Job with no volume: delete ends the allocation, completion is last and raises the floor; the declaration stays
  // through Deleting
  run delete_volume_less_job = init.then(CreateRead(0)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1))
    // the Pending write queued service-lifecycle's entry (the router queues it for every kind, a Job's included) and then the
    // workload's: the service entry is older, so its evaluation, a no-op for a Job, is admitted first
    .expect(st.ph == H_DECL and st.row.get(1) == R_RUN and st.claim == 0 and issueIdx(st) == 2 and st.due == 1 and st.sq and st.sOld
            and canServiceEval(st) and not(canEvaluate(st)) and Safety)
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and st.body and not(st.dreq) and st.supDue and not(canPlace(st)) and Safety)
    .then(DeleteSupersede)
    .expect(st.due == 1 and not(canComplete(st)) and st.row.get(1) == R_RUN and not(canEvaluate(st)))
    .then(EvaluateService)
    .expect(not(st.sq) and not(st.backends) and not(st.brow) and canEvaluate(st))
    .then(EvaluateWorkload(false))
    // the stop's row write queued the service entry and then the workload's: the Job's service evaluation goes first again
    .expect(st.row.get(1) == R_END and st.body and st.ph == H_DELETING and st.due == 1 and st.sq and st.sOld and canComplete(st)
            and not(canEvaluate(st)) and Safety)
    .then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.body) and st.floor == 2 and issueIdx(st) == 2 and not(liveVis(st))
            and AL.forall(a => not(vis(st, a))) and Safety)

  // a Service with a volume: the ordered stages (end, purge, release, erase), completion last, nothing leaked
  run delete_service_with_volume = volRunning(3)
    // the service entry (queued first by the Pending write) is admitted first: it commits `Stable` on the Running row (the state
    // stays Running; the row write is routed: service entry, then the workload's, already pending) and writes the backend row,
    // and re-submits its own entry, younger than the workload's
    .expect(st.sq and st.sOld and st.due == 1 and canServiceEval(st) and not(canEvaluate(st)))
    .then(EvaluateService)
    .expect(st.backends and st.brow and st.stab.get(1) and st.sq and not(st.sOld) and canEvaluate(st) and not(canServiceEval(st)))
    .then(EvaluateHydrator).then(GuestWrite)
    .expect(st.vip and st.fr and st.facts and st.backends and st.prog and st.dirty and Safety)
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede)
    .expect(st.ph == H_DELETING and st.dreq and st.body and not(canRelFrontend(st)) and not(canReclaim(st)) and Safety)
    .then(EvaluateWorkload(false))
    // the stop's row write kept the service entry's slot (pending), the workload's fresh entry is younger
    .expect(st.row.get(1) == R_END and st.claim == 1 and not(canRelFrontend(st)) and canReclaim(st) and not(canComplete(st))
            and st.sq and st.sOld and not(canEvaluate(st)))
    .then(Drain).then(EvaluateService)
    .expect(not(st.backends) and st.prog and not(canRelFrontend(st)) and st.sq and not(st.sOld) and canEvaluate(st))
    .then(EvaluateHydrator)
    .expect(not(st.prog) and canRelFrontend(st) and Safety)
    // one evaluation: the frontend release and the begun reclaim call leave together; the call holds the target
    .then(EvaluateWorkload(false))
    .expect(not(st.facts) and not(st.fr) and st.vip and st.rph == RP_BEGUN and st.vol == V_ACTIVE and busy(st) and Safety)
    .then(ReclaimClaim)
    .expect(st.claim == RC and st.rph == RP_CLAIMED and I_ZERO_ONLY_WITHOUT_LIVE_ALLOC and Safety)
    .then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    // the call returned: the evaluation re-submitted its entry, younger than the service entry that was pending meanwhile
    .expect(st.vol == V_ABSENT and not(st.leaked) and st.rph == RP_IDLE and st.vip and not(canComplete(st)) and st.sq and st.sOld
            and not(canEvaluate(st)) and Safety)
    .then(EvaluateService)
    .then(EvaluateWorkload(false))
    .expect(not(st.vip) and canComplete(st) and st.ph == H_DELETING)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.body) and not(st.leaked) and addrSat(st) and Safety)

  // a launch hydrated before the delete commit continues across the commit (it spawns a VMM and its guest writes); the
  // handler's supersession abandons a launch at its boot wait at once (ADR-0334/0355: row Ended, VMM killed); the dead VMM's
  // claim lingers; the erase waits for the drain and zeroes the writes
  run delete_during_launch_supersedes = init.then(CreateRead(1)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(LaunchEnsure(1))
    .then(DeleteRead(true)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and st.row.get(1) == R_PEND and not(canPlace(st)) and not(endSat(st)) and not(canReclaim(st))
            and Safety)
    .then(VmmSpawn(1)).then(GuestWrite)
    .expect(st.alive.get(1) and st.claim == 1 and st.dirty and st.row.get(1) == R_PEND and not(canReclaim(st)) and Safety)
    // the placing evaluation holds the target for the whole launch: no evaluation of the workload or its service is admitted
    // while the launch's row is Pending
    .expect(busy(st) and not(canEvaluate(st)) and not(canServiceEval(st)))
    .then(DeleteSupersede)
    .expect(st.row.get(1) == R_END and not(st.alive.get(1)) and st.lp.get(1) == LP_NONE and st.claim == 1 and st.dirty
            and canReclaim(st) and deadHolder(st) and not(st.supDue) and not(busy(st)) and canServiceEval(st) and not(canEvaluate(st))
            and Safety)
    // the Job's service entry (queued by the Pending write) is admitted first and is a no-op
    .then(EvaluateService)
    .expect(canEvaluate(st))
    .then(Drain)
    .then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and Safety)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and Safety)

  // a crash at each stage: with the delete committed and its supersession lost, strays surviving; mid release; mid erase at
  // each step. Boot reclamation precedes every evaluation and its resync evaluation re-decides every stage from observed state,
  // nothing persists "done".
  // the first half of the crash run, as its own action so the run's chain stays shallow: the Service with a volume Running, the
  // delete committed, a crash, the first boot (which reclaims the surviving VMM) and the evaluations it admits in production order
  action crashFirstBoot: bool = volRunning(3).then(EvaluateService).then(EvaluateHydrator).then(GuestWrite)
    .then(DeleteRead(true)).then(DeleteCommit)
    .then(CpCrash)
    .expect(st.down and st.supDue == false and st.alive.get(1) and st.row.get(1) == R_RUN and not(st.facts) and not(st.fr)
            and st.ph == H_DELETING and st.body and Safety)
    .then(Boot)
    // boot reclamation ended the Running row of the surviving VMM and submitted workload-lifecycle, then service-lifecycle
    // (`reclamation.rs:381-397`; the router's List and the pass add nothing to the pending entries): the workload entry is the
    // older, so it is admitted first. Nothing is admitted yet: a crash may come first
    .expect(not(st.down) and st.row.get(1) == R_END and not(st.alive.get(1)) and st.claim == 1 and st.facts and st.fr
            and st.backends and st.prog and st.due == 1 and st.sq and not(st.sOld) and canCrash(st)
            and canEvaluate(st) and not(canServiceEval(st)) and Safety)
    // the first evaluation of the boot is the workload's. The purge has not landed (the backend row and the entry stand), so
    // the planner emits only `ReclaimWorkloadVolume` (no frontend release, `workload_lifecycle.rs:2371`); the call holds the target
    .then(EvaluateWorkload(false))
    .expect(st.facts and st.fr and st.vip and st.backends and st.prog and st.rph == RP_BEGUN and st.vol == V_ACTIVE and st.claim == 1
            and busy(st) and not(canServiceEval(st)) and Safety)
    // the dead VMM's claim is still draining: the pool answers `Held` and the call returns; the workload's self re-enqueue
    // is younger than the service entry
    .then(ReclaimHeld)
    .expect(st.rph == RP_IDLE and st.sq and not(canEvaluate(st)) and canServiceEval(st) and Safety)
    // the call returned: the workload's re-submit is younger than the service entry. The service evaluation withdraws the backend
    // row (a write: it re-submits its own entry, younger than the workload's), so the workload evaluation is next
    .then(EvaluateService)
    .expect(not(st.backends) and st.sq and not(st.sOld) and canEvaluate(st))
    .then(EvaluateHydrator).then(Drain)
    .expect(not(st.facts == false) and not(st.prog) and not(st.backends) and st.claim == 0 and Safety)
    // the next workload evaluation: the purge landed, so the frontend is released and the reclaim call begins together
    .then(EvaluateWorkload(false))
    .expect(not(st.facts) and not(st.fr) and st.vip and not(st.prog) and st.rph == RP_BEGUN and Safety)

  run crash_at_each_stage_resumes = crashFirstBoot
    // a crash with the frontend released and the reclaim call begun: boot rebuilds F and the facts (the VIP is still held)
    .then(CpCrash).then(Boot)
    .expect(st.facts and st.fr and st.vip and st.rph == RP_IDLE and st.due == 1 and st.sq and st.sOld and Safety)
    // this boot reclaims nothing (no Running row remains), so the router's List and the resync pass queue service-lifecycle's
    // evaluation of the target ahead of the workload's (registered order) and it is admitted first; it has nothing to change here
    // (the backend row and the entry are already gone)
    .then(EvaluateService)
    .then(EvaluateWorkload(false)).then(ReclaimClaim)
    .then(CpCrash)
    .expect(st.claim == 0 and st.rph == RP_IDLE and st.vol == V_ACTIVE and st.dirty and Safety)
    .then(Boot).then(EvaluateService).then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero)
    .then(CpCrash)
    .expect(st.claim == 0 and st.rph == RP_IDLE and st.vol == V_ACTIVE and not(st.dirty) and Safety)
    .then(Boot).then(EvaluateService).then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease)
    .then(CpCrash).then(Boot)
    .expect(st.vol == V_ACTIVE and st.rph == RP_IDLE and not(canComplete(st)) and Safety)
    .then(EvaluateService).then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and st.vip and not(st.fr) and not(st.facts) and Safety)
    .then(EvaluateWorkload(false))
    .expect(not(st.vip) and canComplete(st) and Safety)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.leaked) and addrSat(st) and Safety)

  // submit is refused while Deleting; a create after Deleted is a fresh incarnation: the floor hides every old row and the
  // new allocation is minted above it
  run redeploy_refused_then_fresh = init.then(CreateRead(0)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1))
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and not(canCreateRead(st, 0)) and not(canCreateRead(st, 1)) and not(st.redeploy) and Safety)
    .then(DeleteSupersede)
    // each Job evaluation of the workload is preceded by service-lifecycle's no-op evaluation: the router queued its entry first
    .then(EvaluateService).then(EvaluateWorkload(false)).then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and st.floor == 2 and canCreateRead(st, 0) and Safety)
    .then(CreateRead(0)).then(CreateCommit)
    .expect(st.ph == H_DECL and st.creates == 2 and st.floor == 2 and AL.forall(a => not(vis(st, a)))
            and not(st.stopF) and Safety)
    // the create's evaluation is queued and not yet admitted: a handler step or a crash may still come first
    .expect(st.due == 1 and canEvaluate(st) and canDeleteRead(st) and canCrash(st))
    .then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .expect(st.row.get(2) == R_PEND and vis(st, 2) and not(vis(st, 1)) and issueIdx(st) == 3 and st.cbase == 2
            and not(st.redeploy) and Safety)

  // the allocator write fails: the stage stays, the VIP is read from the allocator and retried until it reports free, then the
  // completion is allowed
  run release_failure_retried_until_free = init.then(CreateRead(2)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1)).then(EvaluateService).then(EvaluateHydrator)
    .then(DeleteRead(false)).then(DeleteCommit).then(DeleteSupersede).then(EvaluateWorkload(false))
    .then(EvaluateService).then(EvaluateHydrator).then(EvaluateWorkload(false))
    .expect(st.vip and not(st.facts) and not(st.fr) and not(canComplete(st)) and Safety)
    // the service evaluation that withdrew the backend row re-submitted its entry, so the entry is older than the workload's
    // re-submit and its (unchanged) evaluation goes first
    .expect(st.sq and st.sOld and not(canEvaluate(st)) and canServiceEval(st))
    .then(EvaluateService)
    .then(EvaluateWorkload(true))
    .expect(st.vip and canRelVip(st) and not(canComplete(st)) and st.faults == FB - 1 and Safety)
    .then(EvaluateWorkload(true))
    .expect(st.vip and canRelVip(st) and not(canComplete(st)) and Safety)
    .then(EvaluateWorkload(false))
    .expect(not(st.vip) and canComplete(st) and st.ph == H_DELETING)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and addrSat(st) and not(st.prog) and not(st.backends) and Safety)

  // a stop that read the head Declared commits after the delete: the head `Require` conflicts it, nothing is written
  run stop_racing_delete_conflicts = init.then(CreateRead(0)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1))
    .then(StopRead)
    .expect(st.hp.get(K_ST) == st.hv and not(st.stopF) and Safety)
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.hv != st.hp.get(K_ST) and st.ph == H_DELETING and not(canStopCommit(st)) and Safety)
    .then(StopConflict)
    .expect(st.hp.get(K_ST) == -1 and not(st.stopF) and not(st.stray) and st.ph == H_DELETING and st.body and Safety)
    .then(DeleteSupersede)
    .then(EvaluateService).then(EvaluateWorkload(false)).then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.stopF) and not(st.stray) and not(st.body) and Safety)

  // a killed lvremove leaves the volume present and inactive: presence still reports Present, the next reclaim activates it,
  // and the whole device is zeroed again from the start
  run present_inactive_volume_reclaimed = init.then(CreateRead(1)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(LaunchEnsure(1))
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede)
    .expect(st.row.get(1) == R_PEND and st.lp.get(1) == LP_SUP and st.vol == V_ACTIVE and not(canReclaim(st)) and Safety)
    .then(VmmSpawn(1))
    .expect(st.row.get(1) == R_END and not(st.alive.get(1)) and st.claim == 1 and canReclaim(st) and Safety)
    .then(Drain)
    .expect(st.row.get(1) == R_END and st.vol == V_ACTIVE and st.claim == 0 and canReclaim(st) and Safety)
    .then(EvaluateService).then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(LvKill)
    .expect(st.vol == V_INACT and st.rph == RP_IDLE and not(volSat(st)) and canReclaim(st) and not(canComplete(st)) and Safety)
    .then(EvaluateWorkload(false))
    .expect(st.vol == V_ACTIVE and st.rph == RP_BEGUN and Safety)
    .then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and canComplete(st) and Safety)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.leaked) and Safety)

  // the VMM is gone and its row ended, but its claim lingers (in-flight I/O): the reclaim call gets Held, zeroes nothing, removes
  // nothing and returns; the planner re-emits it, and after the drain it erases the volume including what the dead VMM wrote
  run volume_held_by_draining_vmm_waits = volRunning(1).then(GuestWrite)
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede).then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.row.get(1) == R_END and st.claim == 1 and not(st.alive.get(1)) and deadHolder(st) and st.dirty
            and canReclaim(st) and Safety)
    // each Job evaluation of the workload is preceded by service-lifecycle's no-op evaluation (the stop's row write queued its
    // entry first); the held call's return re-submits the workload's entry alone
    .then(EvaluateService).then(EvaluateWorkload(false)).then(ReclaimHeld)
    .expect(st.vol == V_ACTIVE and st.rph == RP_IDLE and st.claim == 1 and st.dirty and not(canComplete(st)) and not(st.sq)
            and canEvaluate(st) and Safety)
    .then(EvaluateWorkload(false)).then(ReclaimHeld)
    .then(Drain)
    .expect(st.claim == 0 and st.dirty and Safety)
    .then(EvaluateWorkload(false)).then(ReclaimClaim).then(ReclaimZero)
    .expect(not(st.dirty) and Safety)
    .then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and Safety)
    .then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and Safety)

  // D15 (ADR-0441, R2): a stopper recorded its end, destroyed the execution and its end write did not land: the row is Draining, live
  // for EndingAllocations. The delete commits over it; the teardown's StopAllocation completes the recorded end (every Draining row is
  // owed it in Deleting); only then is EndingAllocations satisfied and the completion emitted, once
  run delete_with_draining_row_completes = init.then(CreateRead(0)).then(CreateCommit).then(EvaluateWorkload(false)).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1)).then(StopRecordsEnd(1))
    .expect(st.row.get(1) == R_DRAIN and not(st.alive.get(1)) and liveVis(st) and not(endSat(st)) and not(canPlace(st)) and Safety)
    .then(DeleteRead(false)).then(DeleteCommit).then(DeleteSupersede)
    .expect(st.ph == H_DELETING and st.row.get(1) == R_DRAIN and not(endSat(st)) and stopEmit(st) and not(canComplete(st)) and Safety)
    .then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.row.get(1) == R_END and endSat(st) and st.ph == H_DELETING and canComplete(st) and not(st.alive.get(1)) and Safety)
    .then(EvaluateService).then(EvaluateWorkload(false))
    .expect(st.ph == H_DELETED and not(st.body) and st.floor == 2 and not(liveVis(st)) and not(completeEmit(st)) and Safety)

  // run-readable enabled-ness (the planner's emission conditions)
  def canPlace(s: S): bool = s.ph == H_DECL and not(s.stopF) and not(liveVis(s))
  def canComplete(s: S): bool = s.ph == H_DELETING and endSat(s) and purgeSat(s) and addrSat(s) and volSat(s)
  def canRelFrontend(s: S): bool = relFrEmit(s)
  def canRelVip(s: S): bool = relVipEmit(s)
  def canReclaim(s: S): bool = reclaimEmit(s) and not(busy(s))
  def canCreateRead(s: S, sp: int): bool = (s.ph == H_NONE or s.ph == H_DELETED) and s.creates < NINC and SPECS.contains(sp)
  def canServiceEval(s: S): bool = not(s.down) and not(busy(s)) and svcNext(s)
  def canStopCommit(s: S): bool = s.hp.get(K_ST) != -1 and guardOk(s, K_ST)
  // the evaluation of the workload's target is admissible: the target is free and the loop has something queued or the planner has work
  def canEvaluate(s: S): bool = not(s.down) and not(busy(s)) and wlNext(s)
  def canDeleteRead(s: S): bool = not(s.down) and s.hp.get(K_DEL) == -1 and s.ph == H_DECL
  def canCrash(s: S): bool = not(s.down) and s.faults > 0
}

// exhaustive safety: every operator and environment action, both spec kinds that exercise the stages
module wd_ok {
  import workload_deletion(OFF = Set(), REC = false, ORD = false,
    OPS = Set("create", "stop", "restart", "delete", "crash", "lvKill", "relFail", "drain"),
    SPECS = Set(0, 1, 2, 3), NA = 4, NINC = 2, FB = 3).* from "./workload_deletion"
}
// the named runs; the #[quint_test] pins
module wd_conf {
  import workload_deletion(OFF = Set(), REC = true, ORD = true,
    OPS = Set("create", "stop", "restart", "delete", "crash", "lvKill", "relFail", "drain"),
    SPECS = Set(0, 1, 2, 3), NA = 4, NINC = 2, FB = 7).* from "./workload_deletion"
}
// liveness: a delete is accepted and nothing else is done by an operator; faults finite
module wd_live {
  import workload_deletion(OFF = Set(), REC = false, ORD = true,
    OPS = Set("create", "delete", "crash", "lvKill", "relFail", "drain"), SPECS = Set(1, 2, 3), NA = 3, NINC = 1, FB = 3).* from "./workload_deletion"
}
