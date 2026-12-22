/**
 * Workload deletion protocol (feature `workload-deletion`; decisions DD-1 (ADR-0381), DD-2 (ADR-0382), DD-4 (ADR-0384),
 * DD-5 (ADR-0385), DD-6 (ADR-0386), DD-7 (ADR-0387); DD-3, DD-8 and DD-9 have no protocol rule in this model).
 * All decisions DD-1 to DD-7 modelled here were accepted by the user on 2026-12-06.
 *
 * ONE node, ONE workload id, `NA` allocation indices (each minted once, monotone), at most `NINC` incarnations (creates),
 * ONE volume. A workload spec is an int `sp`: bit 0 = declares a volume, bit 1 = Service kind (listeners, VIP, `F`, facts,
 * dataplane entry); 0 = Job without volume, 1 = Job with volume, 2 = Service, 3 = Service with volume.
 *
 * Owners and what they decide:
 *   intent head (DD-1, DD-2)  `ph` (none / Declared / Deleting / Deleted) with its byte-version `hv` (every head write bumps
 *                             it; a `Require(head == bytes read)` is `hv == hv read`) and the alloc floor `floor` (DD-4; the
 *                             head carries no incarnation id), the declaration (`body`, `/stop` = `stopF`) which lives until the completion
 *                             transaction (DD-1), the deletion request `dreq` (`--volumes`).
 *   operator handlers (DD-2)  submit (CR), stop (ST), restart (RS), delete (DEL): each is a READ of the head (the decision is
 *                             taken on the phase read) and a later COMMIT, so the read-then-commit gap is a real interleaving.
 *                             Commit with a changed head is a Conflict with no write; hazard `unguarded` drops the `Require`.
 *                             The delete handler's lane supersession is a separate step after its commit (`supDue`).
 *   workload-lifecycle (DD-5) places in phase Declared only (`WlPlace`, `Pending` row + launch lane), ends `Running` rows when
 *                             stopped or Deleting (`WlEnd`: one executor step, `Running -> Ended`, VMM killed, claim lingers until `Drain`), and in the Deleting branch plans each stage from OBSERVED state
 *                             every tick, nothing persists "done": EndingAllocations, PurgingService, ReleasingAddresses,
 *                             ErasingVolume, Completion. Each stage action is one atomic step (tick decision + executor effect;
 *                             a crash between them equals a crash before); the crash can fall between any two steps.
 *   launch lane               `Pending -> Running` (`LaunchEnsure` creates/activates the volume, `VmmSpawn` takes the kernel
 *                             claim and starts the VMM, `GuestReady` writes `Running`); the delete handler's supersession
 *                             abandons a launch that has not begun its effect (lane open, before ensure: row `Ended`); a launch past
 *                             ensure runs to its end (ADR-0334), then the Deleting branch ends it (`WlEnd`).
 *   service owners            `ServiceSync` (backend row), `HydratorProgram` / `HydratorPurge` (dataplane entry; both need
 *                             the listener facts and the VIP, which is why the purge precedes the release, G-4).
 *   address owners (DD-6)     VIP (durable allocator), `F` and listener facts (in-memory: lost by a control-plane crash,
 *                             rebuilt at boot: `F` from the body for every Service of a Declared or Deleting head, the facts only while the VIP is
 *                             still held). The submit handler
 *                             acquires them: VIP and `F` before the guarded create (released or reused by the re-decide on a
 *                             Conflict), the facts upsert after the commit. The model abstracts both into `CreateCommit`
 *                             (a Service create commits holding all three); the pre-commit window holds addresses only for
 *                             a create that is committed or released, which the deletion protocol never reads; a crash
 *                             between the commit and the upsert is the `Boot` repair. No acquisition is a separate step.
 *   volume pool (DD-7)        `vol` absent / active / inactive; kernel claim `claim` (0 free, a > 0 a VMM, RC the reclaimer);
 *                             `dirty` (model-only: a VMM wrote since the last full zero); reclaim is a multi-step call
 *                             `rph`: begin (activate if inactive), claim, zero, release, remove, one step each.
 *
 * Environment actions (finite budget `faults`, an explicit assumption): `CpCrash` (control plane dies: every in-flight
 * handler, lane and reclaim call is lost, the reclaimer's claim closes with its fd, in-memory facts and `F` are lost, spawned
 * VMMs keep running as strays), `LvKill` (a killed `lvremove` leaves the volume present and inactive), `TickRelVipFail` (a
 * failing allocator write). `Boot` is boot reclamation (A4): atomic, before any tick; kills strays, ends every non-terminal
 * row, rebuilds `F` and (while the VIP is held) facts. `Drain` (a dead VMM's in-flight I/O drains) and `GuestWrite` (a dead or live VMM writes
 * through its claim) are the kernel/guest and get no fairness.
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
    | WlPlace | WlPlaceWrite | LaunchEnsure({ a: int }) | VmmSpawn({ a: int }) | GuestReady({ a: int })
    | WlEnd({ a: int }) | LaunchDeadline({ a: int })
    | ServiceSync | HydratorProgram | HydratorPurge
    | TickRelFrontend | TickRelVip | TickRelVipFail
    | ReclaimBegin | ReclaimClaim | ReclaimHeld | ReclaimZero | ReclaimRelease | ReclaimRemove
    | TickComplete
    | GuestWrite | Drain | CpCrash | Boot | LvKill
}

module workload_deletion {
  import workload_deletion_conf.ConfStep from "./workload_deletion"
  const OFF: Set[str]   // rules off: "unguarded" (DD-2) "noFloor" (DD-4) "completeEarly" (DD-5) "latch" (DD-6) "reclaimNoGuard" (DD-7) "bodyAtDelete" (DD-1)
  const REC: bool       // true on the runs' main: conf_step records the action taken
  const OPS: Set[str]   // enabled operator / environment actions: "create" "stop" "restart" "delete" "crash" "lvKill" "relFail"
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
    place: int,           // placement dispatch of WorkloadLifecycle: 0 none, 1 in flight (row not yet written), 2 in flight and superseded
    due: int,             // a WorkloadLifecycle evaluation of the target is enqueued and not yet dispatched (the create's or restart's
                          // commit wakes the loop; boot's resync pass evaluates the target): 0 none, 1 pending, 2 pending and superseded
    supDue: bool,         // the delete handler committed and has not yet superseded the lane
    row: int -> int, lp: int -> int, alive: int -> bool,
    nxt: int,             // the next index to mint
    cbase: int,           // model-only ghost: the value of `nxt` at the most recent create commit
    vol: int, claim: int, dirty: bool, rph: int,
    vip: bool, fr: bool, facts: bool, backends: bool, prog: bool,
    down: bool, faults: int,
    leaked: bool,         // ghost: a volume was removed while not clean
    stray: bool,          // ghost: a stop/restart committed on a head that was not Declared
    redeploy: bool        // ghost: a Declared revision was appended while the head was Deleting
  }

  var st: S
  var conf_step: ConfStep   // model-only

  val cur: S = st

  action commit(n: S, t: ConfStep): bool = all {
    st' = n,
    conf_step' = if (REC) t else conf_step,
  }

  action init = all {
    st' = {
      // model index = production index + 1: production indices are 0-based, the driver projects alloc_floor + 1
      ph: H_NONE, hv: 0, creates: 0, floor: 1, body: false, stopF: false, spec: 0, dreq: false,
      hp: KS.mapBy(k => -1), hpArg: KS.mapBy(k => 0), place: 0, due: 0, supDue: false,
      row: AL.mapBy(a => R_UNM), lp: AL.mapBy(a => LP_NONE), alive: AL.mapBy(a => false),
      nxt: 1, cbase: 0, vol: V_ABSENT, claim: 0, dirty: false, rph: RP_IDLE,
      vip: false, fr: false, facts: false, backends: false, prog: false,
      down: false, faults: FB, leaked: false, stray: false, redeploy: false
    },
    conf_step' = variant("Init", ()),
  }

  // ---------------------------------------------------------------- helpers
  // DD-4: a row is visible to the head's incarnation iff its index is at or above the head's alloc floor
  def vis(s: S, a: int): bool = s.row.get(a) != R_UNM and a >= s.floor
  def live(s: S, a: int): bool = s.row.get(a) == R_PEND or s.row.get(a) == R_RUN
  def liveVis(s: S): bool = AL.exists(a => vis(s, a) and live(s, a))
  def anyLive(s: S): bool = AL.exists(a => live(s, a))
  def runVis(s: S): bool = AL.exists(a => vis(s, a) and s.row.get(a) == R_RUN)
  def volApplies(s: S): bool = s.dreq and hasVol(s.spec)
  def deadHolder(s: S): bool = s.claim > 0 and not(s.alive.get(s.claim))
  // DD-2: the Require on the head. A commit proceeds iff the head is byte-for-byte what the handler read.
  def guardOk(s: S, k: int): bool = OFF.contains("unguarded") or s.hv == s.hp.get(k)
  def conflict(s: S, k: int): bool = not(OFF.contains("unguarded")) and s.hv != s.hp.get(k)
  def hpSet(s: S, k: int, v: int, arg: int): S = { ...s, hp: s.hp.set(k, v), hpArg: s.hpArg.set(k, arg) }
  def hpClear(s: S, k: int): S = { ...s, hp: s.hp.set(k, -1) }

  // DD-5: the stages, each decided from observed state (the single decider of "what is left")
  def endSat(s: S): bool = not(liveVis(s))
  def purgeSat(s: S): bool = not(isSvc(s.spec)) or (not(s.backends) and not(s.prog))
  def addrSat(s: S): bool = not(s.facts) and not(s.fr) and not(s.vip)
  def volSat(s: S): bool = not(volApplies(s)) or s.vol == V_ABSENT
  // one evaluation per target: no other WorkloadLifecycle evaluation of the workload runs while a placement dispatch is in flight
  // (a superseded dispatch still holds the target until it returns: it only makes the launch end at once)
  // the evaluation a create / restart commit enqueues (or boot's resync pass) is the next WorkloadLifecycle step of the target: it
  // is admitted at once, hydrates the committed state and places, so no other WL step of the target runs before its dispatch
  def placing(s: S): bool = s.place != 0 or s.due != 0
  // the evaluation needs a placement: Declared, not stopped, no live row of the incarnation, an index left to mint
  def needsPlace(s: S): bool = s.ph == H_DECL and not(s.stopF) and not(liveVis(s)) and s.nxt <= NA
  // production's completion floor (`AllocFloor::raised_above`): never lower than the head's, one above the greatest row index of the
  // workload. An index reserved by a dropped dispatch has no row and is not counted.
  def rowTop(s: S): int = AL.fold(0, (m, a) => if (s.row.get(a) != R_UNM and a > m) a else m)
  def raisedFloor(s: S): int = if (rowTop(s) == 0) s.floor else if (s.floor > rowTop(s) + 1) s.floor else rowTop(s) + 1
  def relGate(s: S): bool = s.ph == H_DELETING and not(placing(s)) and not(s.down) and endSat(s) and purgeSat(s)

  def abandon(s: S, a: int): S =
    { ...s, row: s.row.set(a, R_END), lp: s.lp.set(a, LP_NONE), alive: s.alive.set(a, false) }
  // ADR-0334 / ADR-0355: supersession abandons a launch before any effect (lane open) at once; a launch at the guest-boot wait
  // (VMM spawned) abandons at once (row Ended, VMM killed, claim lingers until Drain); a launch mid-create (volume ensured)
  // finishes the create, and its boot wait then sees the raised signal and abandons the same way (LP_SUP, read by VmmSpawn)
  def supersedeAll(s: S): S =
    AL.fold(s, (acc, a) =>
      if (acc.row.get(a) != R_PEND) acc
      else if (acc.lp.get(a) == LP_LANE or acc.lp.get(a) == LP_BOOT) abandon(acc, a)
      else if (acc.lp.get(a) == LP_ENS) { ...acc, lp: acc.lp.set(a, LP_SUP) }
      else acc)

  // the handlers' supersede_workload_lane call (stop, restart and delete each make it after their commit): the lane abandons the
  // launches above and an in-flight placement dispatch (place 1 to 2) makes its row write land Ended
  def laneSupersede(s: S): S =
    { ...supersedeAll(s), place: if (s.place == 1) 2 else s.place, due: if (s.due == 1) 2 else s.due }

  // ---------------------------------------------------------------- operator handlers (DD-2)
  // submit: only a head none or Deleted admits a create; every other phase is decided at the read (409 / unchanged)
  action CreateRead(sp: int): bool = all {
    OPS.contains("create"), not(cur.down), cur.hp.get(K_CR) == -1, SPECS.contains(sp),
    cur.ph == H_NONE or cur.ph == H_DELETED, cur.creates < NINC,
    commit(hpSet(cur, K_CR, cur.hv, sp), variant("CreateRead", { sp: sp })),
  }
  action CreateCommit: bool = all {
    not(cur.down), cur.hp.get(K_CR) != -1, cur.creates < NINC, guardOk(cur, K_CR),
    commit({ ...hpClear(cur, K_CR), ph: H_DECL, hv: cur.hv + 1, creates: cur.creates + 1, cbase: cur.nxt, body: true,
             // the handler enqueues a WorkloadLifecycle evaluation right after the commit; a fresh head needs a placement
             due: if (cur.nxt <= NA) 1 else 0,
             stopF: false, spec: cur.hpArg.get(K_CR), dreq: false,
             // DD-6: the submit handler acquires the Service's VIP and F before the guarded create and upserts the listener
             // facts after it; the commit takes them as held (a Job holds none). Before a create the head is none or Deleted,
             // where the VIP, F and facts are all free: init for none, I_ADDRESSES_FREE_AT_COMPLETE for Deleted. So this
             // assignment overwrites nothing.
             vip: isSvc(cur.hpArg.get(K_CR)), fr: isSvc(cur.hpArg.get(K_CR)), facts: isSvc(cur.hpArg.get(K_CR)),
             redeploy: cur.redeploy or cur.ph == H_DELETING }, variant("CreateCommit", ())),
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
    // stop_workload calls supersede_workload_lane right after its commit; the signal is part of this step (the commit's
    // effect on the lane is never observed apart from it)
    commit({ ...laneSupersede(hpClear(cur, K_ST)), stopF: true, stray: cur.stray or cur.ph != H_DECL }, variant("StopCommit", ())),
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
    // restart_workload supersedes the lane after its commit exactly as stop does; the fresh placement under the new
    // generation is the next WlPlace
    // and enqueues the evaluation (after the supersession); it places when no live row of the incarnation remains
    val after = { ...laneSupersede(hpClear(cur, K_RS)), stopF: false }
    commit({ ...after, due: if (needsPlace(after)) 1 else 0, stray: cur.stray or cur.ph != H_DECL }, variant("RestartCommit", ())),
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
  // the handler's supersede_workload_lane call, after its commit: a launch in flight abandons at its next step boundary
  // (every launch step is one atomic step here, so the abandonment is the same step as the signal)
  action DeleteSupersede: bool = all {
    not(cur.down), cur.supDue,
    commit({ ...laneSupersede(cur), supDue: false }, variant("DeleteSupersede", ())),
  }

  // ---------------------------------------------------------------- placement and launch (phase Declared only)
  // DD-5: nothing is placed unless the head is Declared; the index is never below the floor (nxt >= floor, I_FRESH_INCARNATION)
  // the dispatch of StartAllocation begins: the evaluation holds the target until the dispatch ends
  action WlPlace: bool = all {
    // an enqueued evaluation (`due`) hydrated the committed state and dispatches whatever the head has become since; otherwise the
    // placement is decided from the observed state
    not(cur.down), cur.place == 0, cur.nxt <= NA, cur.due != 0 or needsPlace(cur),
    // the dispatch reserves its index in the View before it is dispatched (`restart_counts`, persisted first), so the index
    // is consumed even if a crash drops the dispatch before any row: the next mint skips it
    commit({ ...cur, place: if (cur.due == 2) 2 else 1, due: 0, nxt: cur.nxt + 1 }, variant("WlPlace", ())),
  }
  // inside that dispatch the Pending row is written. A delete that raised the lane signal meanwhile (place 2) abandons the launch
  // at its first boundary: the row is Pending and Ended at once, as in supersedeAll
  action WlPlaceWrite: bool = all {
    not(cur.down), cur.place != 0,
    // the row lands at the index the dispatch reserved
    commit({ ...cur, row: cur.row.set(cur.nxt - 1, if (cur.place == 2) R_END else R_PEND),
             lp: cur.lp.set(cur.nxt - 1, if (cur.place == 2) LP_NONE else LP_LANE), place: 0 },
           variant("WlPlaceWrite", ())),
  }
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

  // ---------------------------------------------------------------- ending allocations (DD-5, stage EndingAllocations)
  // StopAllocation for a Running row: when Declared and stopped, or Deleting. A Pending row emits nothing. One executor step
  // ends the allocation (feature-delta G-8; nothing writes Draining): the VMM is killed and the row becomes Ended; the kernel
  // claim lingers until Drain (spike B2b, A3).
  action WlEnd(a: int): bool = all {
    not(cur.down), not(placing(cur)), vis(cur, a), cur.row.get(a) == R_RUN,
    (cur.ph == H_DECL and cur.stopF) or cur.ph == H_DELETING,
    commit({ ...cur, row: cur.row.set(a, R_END), lp: cur.lp.set(a, LP_NONE), alive: cur.alive.set(a, false) },
      variant("WlEnd", { a: a })),
  }

  // ---------------------------------------------------------------- service owners (ServiceLifecycle, ServiceMapHydrator)
  action ServiceSync: bool = all {
    // ServiceLifecycle hydrates from the declaration: with no body it hydrates empty and syncs nothing (always true while
    // the head is Declared or Deleting under DD-1)
    not(cur.down), isSvc(cur.spec), cur.body, cur.ph == H_DECL or cur.ph == H_DELETING, cur.backends != runVis(cur),
    commit({ ...cur, backends: runVis(cur) }, variant("ServiceSync", ())),
  }
  action HydratorProgram: bool = all {
    not(cur.down), cur.backends, cur.facts, cur.vip, not(cur.prog),
    commit({ ...cur, prog: true }, variant("HydratorProgram", ())),
  }
  // the purge derives the service id from the listener fact and the VIP: it needs both (G-4)
  action HydratorPurge: bool = all {
    not(cur.down), cur.prog, not(cur.backends), cur.facts, cur.vip,
    commit({ ...cur, prog: false }, variant("HydratorPurge", ())),
  }

  // ---------------------------------------------------------------- address release (DD-6, stage ReleasingAddresses)
  // ReleaseServiceFrontend (DD-6): one action whose executor removes the workload's listener facts AND releases the frontend
  // address F, both idempotent in-memory removes, in one step. The planner emits it while either is held, so it also covers the
  // boot-rebuilt state (F held with no facts: a boot after the VIP release rebuilds F from the body but no facts).
  action TickRelFrontend: bool = all {
    relGate(cur), cur.facts or cur.fr,
    commit({ ...cur, facts: false, fr: false }, variant("TickRelFrontend", ())),
  }
  // the VIP is emitted while the allocator reports it held and neither a listener fact nor F is held: the planner emits the frontend
  // release first, and ReleaseServiceVip only on a tick that sees `fact_for` None for every listener (DD-6 release order,
  // so a released VIP never strands a fact). The VIP can be held while the facts are gone; facts held implies the VIP held.
  // Hazard "latch": it is emitted once (the act-once View marker),
  // i.e. not again after a release attempt. A marker variable is not needed: the marker is set exactly by a release attempt
  // that left the VIP held, which is a failed allocator write (`TickRelVipFail`, the only action that spends `faults` in the
  // hazard instance wd_bugLatch: OPS has only create, delete, relFail; FB = 1; NINC = 1, so no later create resets it). So
  // there the marker is set iff `faults != FB`. The equivalence holds only in that instance.
  def emitVip(s: S): bool = s.vip and not(s.facts) and not(s.fr) and (not(OFF.contains("latch")) or s.faults == FB)
  action TickRelVip: bool = all {
    relGate(cur), emitVip(cur),
    commit({ ...cur, vip: false }, variant("TickRelVip", ())),
  }
  // environment: the allocator write fails (typed error, the stage stays)
  action TickRelVipFail: bool = all {
    OPS.contains("relFail"), relGate(cur), emitVip(cur), cur.faults > 0,
    commit({ ...cur, faults: cur.faults - 1 }, variant("TickRelVipFail", ())),
  }

  // ---------------------------------------------------------------- volume erase (DD-7, stage ErasingVolume)
  // the one place a reclaim is emitted: the Deleting branch, request had volumes, a volume present, no in-scope live row.
  // Hazard "reclaimNoGuard": no live-allocation gate and no kernel claim.
  def reclaimGate(s: S): bool = and {
    s.ph == H_DELETING, not(placing(s)), not(s.down), volApplies(s), s.vol != V_ABSENT, endSat(s) or OFF.contains("reclaimNoGuard"),
  }
  // The planner tick that begins the reclaim also emits ReleaseServiceFrontend when that release is enabled on the same tick
  // (its gate open: purge landed, and facts or F held): the erase is gated only on the allocations ending (DD-7), not on
  // addrSat, so both actions leave in one tick and their executors run together. Modelled as one step that clears facts and F.
  action ReclaimBegin: bool = all {
    reclaimGate(cur), cur.rph == RP_IDLE,
    val relTogether = relGate(cur) and (cur.facts or cur.fr)
    commit({ ...cur, vol: V_ACTIVE, rph: RP_BEGUN, facts: if (relTogether) false else cur.facts, fr: if (relTogether) false else cur.fr },
           variant("ReclaimBegin", ())),
  }
  action ReclaimClaim: bool = all {
    not(cur.down), cur.rph == RP_BEGUN,
    if (OFF.contains("reclaimNoGuard")) commit({ ...cur, rph: RP_CLAIMED }, variant("ReclaimClaim", ()))
    else all { cur.claim == 0, commit({ ...cur, claim: RC, rph: RP_CLAIMED }, variant("ReclaimClaim", ())) },
  }
  // the claim is held by another opener: Err(Held), no zeroing, no removal; the planner retries
  action ReclaimHeld: bool = all {
    not(cur.down), cur.rph == RP_BEGUN, not(OFF.contains("reclaimNoGuard")), cur.claim != 0,
    commit({ ...cur, rph: RP_IDLE }, variant("ReclaimHeld", ())),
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
    commit({ ...cur, vol: V_ABSENT, leaked: cur.leaked or cur.dirty, dirty: false, rph: RP_IDLE },
      variant("ReclaimRemove", ())),
  }
  // environment: lvremove is killed and leaves the volume present and inactive
  action LvKill: bool = all {
    OPS.contains("lvKill"), not(cur.down), cur.rph == RP_RELEASED, cur.faults > 0,
    commit({ ...cur, vol: V_INACT, rph: RP_IDLE, faults: cur.faults - 1 }, variant("LvKill", ())),
  }

  // ---------------------------------------------------------------- completion (DD-5, DD-1, DD-4)
  // every applicable stage satisfied; one transaction removes the declaration and moves the head to Deleted with the floor
  // raised above every row of the incarnation. Hazard "completeEarly" drops the stage prerequisites.
  action TickComplete: bool = all {
    not(cur.down), not(placing(cur)), cur.ph == H_DELETING,
    OFF.contains("completeEarly") or and { endSat(cur), purgeSat(cur), addrSat(cur), volSat(cur) },
    commit({ ...cur, ph: H_DELETED, hv: cur.hv + 1, body: false, stopF: false,
             floor: if (OFF.contains("noFloor")) cur.floor else raisedFloor(cur), supDue: false }, variant("TickComplete", ())),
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
  // environment: the control plane dies. Handlers, lanes and the reclaim call are lost; the reclaimer's claim closes with its
  // fd; in-memory facts and F are lost; spawned VMMs keep running (strays) and rows stay as they were until Boot.
  action CpCrash: bool = all {
    OPS.contains("crash"), not(cur.down), cur.faults > 0,
    commit({ ...cur, down: true, lp: AL.mapBy(a => LP_NONE), hp: KS.mapBy(k => -1), place: 0, due: 0, supDue: false, rph: RP_IDLE,
             claim: if (cur.claim == RC) 0 else cur.claim, facts: false, fr: false, faults: cur.faults - 1 },
      variant("CpCrash", ())),
  }
  // boot reclamation (A4), before the first tick: strays killed (their claims linger), every non-terminal row ends
  // (LaunchLostWithControlPlane / reclaimed). F is rebuilt for every Service body of a Declared or Deleting head; the listener
  // facts only while the allocator still holds the VIP (a Service whose VIP is released is skipped), so after the VIP release a
  // crash and boot leaves F held with no facts (which is why the frontend release also covers F held with no facts)
  // The boot is followed by the resync pass, whose first evaluation of a Deleting workload emits ReleaseServiceFrontend at once when
  // it is enabled (purge landed, facts or F held after the rebuild): Boot runs that evaluation to quiescence for the frontend release.
  action Boot: bool = all {
    cur.down,
    val booted = { ...cur, down: false, alive: AL.mapBy(a => false),
             row: AL.mapBy(a => if (cur.row.get(a) == R_UNM) R_UNM else R_END),
             facts: cur.body and isSvc(cur.spec) and (cur.ph == H_DECL or cur.ph == H_DELETING) and cur.vip,
             fr: cur.body and isSvc(cur.spec) and (cur.ph == H_DECL or cur.ph == H_DELETING) }
    val rel = relGate(booted) and (booted.facts or booted.fr)
    // the boot's resync pass evaluates the target: a Declared workload with nothing live is placed at once
    commit({ ...booted, due: if (needsPlace(booted)) 1 else 0, facts: if (rel) false else booted.facts, fr: if (rel) false else booted.fr }, variant("Boot", ())),
  }

  // ---------------------------------------------------------------- composition
  action step = {
    nondet a = AL.oneOf()
    nondet sp = SPECS.oneOf()
    nondet v = Set(true, false).oneOf()
    any {
      CreateRead(sp), CreateCommit, CreateConflict, StopRead, StopCommit, StopConflict, RestartRead, RestartCommit,
      RestartConflict, DeleteRead(v), DeleteCommit, DeleteConflict, DeleteSupersede,
      WlPlace, WlPlaceWrite, LaunchEnsure(a), VmmSpawn(a), GuestReady(a), WlEnd(a), LaunchDeadline(a),
      ServiceSync, HydratorProgram, HydratorPurge, TickRelFrontend, TickRelVip, TickRelVipFail,
      ReclaimBegin, ReclaimClaim, ReclaimHeld, ReclaimZero, ReclaimRelease, ReclaimRemove,
      LvKill, TickComplete, GuestWrite, Drain, CpCrash, Boot,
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
  // DD-4: the floor never exceeds the next minted index, and every row visible to the head was minted at or after the most
  // recent create (`cbase`, model-only ghost)
  val I_FRESH_INCARNATION = and {
    st.floor <= st.nxt,
    st.ph != H_NONE implies AL.forall(a => vis(st, a) implies a >= st.cbase),
  }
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
  action fPlace = WlPlace
  action fPlaceWrite = WlPlaceWrite
  action fWlEnd = { nondet a = AL.oneOf() WlEnd(a) }
  action fDeadline = { nondet a = AL.oneOf() LaunchDeadline(a) }
  // the worker's create runs to its end (bounded by the VMM create deadline): a superseded launch mid-create finishes
  action fSpawn = { nondet a = AL.oneOf() VmmSpawn(a) }
  action fTickRelFrontend = TickRelFrontend
  action fTickRelVip = TickRelVip
  action fSync = ServiceSync
  action fProgram = HydratorProgram
  action fPurge = HydratorPurge
  action fBegin = ReclaimBegin
  action fClaim = ReclaimClaim
  action fHeld = ReclaimHeld
  action fZero = ReclaimZero
  action fRelease = ReclaimRelease
  action fRemove = ReclaimRemove
  action fComplete = TickComplete
  action fBoot = Boot
  // Weak fairness only on Overdrive's own actions: the delete handler's supersession, the launch deadline, the worker's create (`VmmSpawn`), the reconcile ticks and their executors
  // (ending, release, reclaim steps, completion), the worker, the service owners' syncs and boot reclamation. NOT fair: the
  // guest (`GuestReady`, `GuestWrite`), the kernel (`Drain`), operators (every handler read and commit) and every fault.
  temporal FairProgress = and {
    weakFair(fSupersede, (st, conf_step)), weakFair(fPlace, (st, conf_step)), weakFair(fPlaceWrite, (st, conf_step)), weakFair(fWlEnd, (st, conf_step)), weakFair(fDeadline, (st, conf_step)), weakFair(fSpawn, (st, conf_step)),
    weakFair(fTickRelFrontend, (st, conf_step)), weakFair(fTickRelVip, (st, conf_step)),
    weakFair(fSync, (st, conf_step)), weakFair(fProgram, (st, conf_step)), weakFair(fPurge, (st, conf_step)),
    weakFair(fBegin, (st, conf_step)), weakFair(fClaim, (st, conf_step)), weakFair(fHeld, (st, conf_step)),
    weakFair(fZero, (st, conf_step)), weakFair(fRelease, (st, conf_step)), weakFair(fRemove, (st, conf_step)),
    weakFair(fComplete, (st, conf_step)), weakFair(fBoot, (st, conf_step)),
  }
  // The one wait on a non-Overdrive actor: a dead VMM's claim lingers until the kernel drains it. The reclaim retries by pacing
  // with no wall bound (DD-7, by design), so the property is: an accepted delete completes, or from some point on the only
  // thing in the way is a dead holder's claim that never drains.
  val stuckDrain = deadHolder(st)
  temporal L_DELETE_COMPLETES = FairProgress.implies(
    always((st.ph == H_DELETING).implies(eventually(st.ph == H_DELETED or always(stuckDrain)))))

  // ---------------------------------------------------------------- named runs (one per critical scenario)
  // prefix: a Job-with-volume (spec 1) or Service-with-volume (spec 3) Running as allocation 1
  action volRunning(sp: int): bool =
    init.then(CreateRead(sp)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(LaunchEnsure(1)).then(VmmSpawn(1)).then(GuestReady(1))

  // a Job with no volume: delete ends the allocation, completion is last and raises the floor; the declaration stays
  // through Deleting
  run delete_volume_less_job = init.then(CreateRead(0)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(VmmSpawn(1)).then(GuestReady(1))
    .expect(st.ph == H_DECL and st.row.get(1) == R_RUN and st.claim == 0 and Safety)
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and st.body and not(st.dreq) and st.supDue and not(canPlace(st)) and Safety)
    .then(DeleteSupersede)
    .expect(not(canComplete(st)) and st.row.get(1) == R_RUN)
    .then(WlEnd(1))
    .expect(st.row.get(1) == R_END and st.body and st.ph == H_DELETING and canComplete(st) and Safety)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and not(st.body) and st.floor == 2 and st.nxt == 2 and not(liveVis(st))
            and AL.forall(a => not(vis(st, a))) and Safety)

  // a Service with a volume: the ordered stages (end, purge, release, erase), completion last, nothing leaked
  run delete_service_with_volume = volRunning(3).then(ServiceSync).then(HydratorProgram).then(GuestWrite)
    .expect(st.vip and st.fr and st.facts and st.backends and st.prog and st.dirty and Safety)
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede)
    .expect(st.ph == H_DELETING and st.dreq and st.body and not(canRelFrontend(st)) and not(canReclaim(st)) and Safety)
    .then(WlEnd(1))
    .expect(st.row.get(1) == R_END and st.claim == 1 and not(canRelFrontend(st)) and canReclaim(st) and not(canComplete(st)))
    .then(ServiceSync)
    .expect(not(st.backends) and st.prog and not(canRelFrontend(st)))
    .then(HydratorPurge)
    .expect(not(st.prog) and canRelFrontend(st) and Safety)
    .then(TickRelFrontend).then(TickRelVip)
    .expect(not(st.vip) and not(st.fr) and not(st.facts) and not(canComplete(st)) and st.vol == V_ACTIVE)
    .then(Drain)
    .then(ReclaimBegin).then(ReclaimClaim)
    .expect(st.claim == RC and st.rph == RP_CLAIMED and I_ZERO_ONLY_WITHOUT_LIVE_ALLOC and Safety)
    .then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and canComplete(st) and st.ph == H_DELETING)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and not(st.body) and not(st.leaked) and addrSat(st) and Safety)

  // a launch hydrated before the delete commit continues across the commit (it spawns a VMM and its guest writes); the
  // handler's supersession abandons a launch at its boot wait at once (ADR-0334/0355: row Ended, VMM killed); the dead VMM's
  // claim lingers; the erase waits for the drain and zeroes the writes
  run delete_during_launch_supersedes = init.then(CreateRead(1)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(LaunchEnsure(1))
    .then(DeleteRead(true)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and st.row.get(1) == R_PEND and not(canPlace(st)) and not(endSat(st)) and not(canReclaim(st))
            and Safety)
    .then(VmmSpawn(1)).then(GuestWrite)
    .expect(st.alive.get(1) and st.claim == 1 and st.dirty and st.row.get(1) == R_PEND and not(canReclaim(st)) and Safety)
    .then(DeleteSupersede)
    .expect(st.row.get(1) == R_END and not(st.alive.get(1)) and st.lp.get(1) == LP_NONE and st.claim == 1 and st.dirty
            and canReclaim(st) and deadHolder(st) and not(st.supDue) and Safety)
    .then(Drain)
    .then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and Safety)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and Safety)

  // a crash at each stage: with the delete committed and its supersession lost, strays surviving; mid release; mid erase at
  // each step. Boot reclamation precedes every tick; every stage is re-decided from observed state, nothing persists "done".
  run crash_at_each_stage_resumes = volRunning(3).then(ServiceSync).then(HydratorProgram).then(GuestWrite)
    .then(DeleteRead(true)).then(DeleteCommit)
    .then(CpCrash)
    .expect(st.down and st.supDue == false and st.alive.get(1) and st.row.get(1) == R_RUN and not(st.facts) and not(st.fr)
            and st.ph == H_DELETING and st.body and Safety)
    .then(Boot)
    .expect(not(st.down) and st.row.get(1) == R_END and not(st.alive.get(1)) and st.claim == 1 and st.facts and st.fr
            and st.backends and st.prog and Safety)
    .then(ServiceSync).then(HydratorPurge).then(TickRelFrontend)
    .then(CpCrash).then(Boot)
    .expect(not(st.facts) and not(st.fr) and st.vip and not(st.prog) and Safety)
    .then(CpCrash).then(Boot)
    .expect(not(st.facts) and not(st.fr) and st.vip and Safety)
    .then(TickRelVip).then(Drain)
    .then(ReclaimBegin).then(ReclaimClaim)
    .then(CpCrash)
    .expect(st.claim == 0 and st.rph == RP_IDLE and st.vol == V_ACTIVE and st.dirty and Safety)
    .then(Boot)
    .expect(not(st.fr) and not(st.facts) and not(st.vip) and Safety)
    .then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero)
    .then(CpCrash)
    .expect(st.claim == 0 and st.rph == RP_IDLE and st.vol == V_ACTIVE and not(st.dirty) and Safety)
    .then(Boot).then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease)
    .then(CpCrash).then(Boot)
    .expect(st.vol == V_ACTIVE and st.rph == RP_IDLE and not(canComplete(st)) and Safety)
    .then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and not(st.leaked) and addrSat(st) and Safety)

  // submit is refused while Deleting; a create after Deleted is a fresh incarnation: the floor hides every old row and the
  // new allocation is minted above it
  run redeploy_refused_then_fresh = init.then(CreateRead(0)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(VmmSpawn(1)).then(GuestReady(1))
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.ph == H_DELETING and not(canCreateRead(st, 0)) and not(canCreateRead(st, 1)) and not(st.redeploy) and Safety)
    .then(DeleteSupersede).then(WlEnd(1)).then(TickComplete)
    .expect(st.ph == H_DELETED and st.floor == 2 and canCreateRead(st, 0) and Safety)
    .then(CreateRead(0)).then(CreateCommit)
    .expect(st.ph == H_DECL and st.creates == 2 and st.floor == 2 and AL.forall(a => not(vis(st, a)))
            and not(st.stopF) and Safety)
    .then(WlPlace).then(WlPlaceWrite)
    .expect(st.row.get(2) == R_PEND and vis(st, 2) and not(vis(st, 1)) and st.nxt == 3 and st.cbase == 2
            and not(st.redeploy) and Safety)

  // the allocator write fails: the stage stays, the VIP is read from the allocator and retried until it reports free, then the
  // completion is allowed
  run release_failure_retried_until_free = init.then(CreateRead(2)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite)
    .then(VmmSpawn(1)).then(GuestReady(1)).then(ServiceSync).then(HydratorProgram)
    .then(DeleteRead(false)).then(DeleteCommit).then(DeleteSupersede).then(WlEnd(1))
    .then(ServiceSync).then(HydratorPurge).then(TickRelFrontend)
    .expect(st.vip and not(st.facts) and not(st.fr) and not(canComplete(st)) and Safety)
    .then(TickRelVipFail)
    .expect(st.vip and canRelVip(st) and not(canComplete(st)) and st.faults == FB - 1 and Safety)
    .then(TickRelVipFail)
    .expect(st.vip and canRelVip(st) and not(canComplete(st)) and Safety)
    .then(TickRelVip)
    .expect(not(st.vip) and canComplete(st) and st.ph == H_DELETING)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and addrSat(st) and not(st.prog) and not(st.backends) and Safety)

  // a stop that read the head Declared commits after the delete: the head `Require` conflicts it, nothing is written
  run stop_racing_delete_conflicts = init.then(CreateRead(0)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(VmmSpawn(1)).then(GuestReady(1))
    .then(StopRead)
    .expect(st.hp.get(K_ST) == st.hv and not(st.stopF) and Safety)
    .then(DeleteRead(false)).then(DeleteCommit)
    .expect(st.hv != st.hp.get(K_ST) and st.ph == H_DELETING and not(canStopCommit(st)) and Safety)
    .then(StopConflict)
    .expect(st.hp.get(K_ST) == -1 and not(st.stopF) and not(st.stray) and st.ph == H_DELETING and st.body and Safety)
    .then(DeleteSupersede).then(WlEnd(1)).then(TickComplete)
    .expect(st.ph == H_DELETED and not(st.stopF) and not(st.stray) and not(st.body) and Safety)

  // a killed lvremove leaves the volume present and inactive: presence still reports Present, the next reclaim activates it,
  // and the whole device is zeroed again from the start
  run present_inactive_volume_reclaimed = init.then(CreateRead(1)).then(CreateCommit).then(WlPlace).then(WlPlaceWrite).then(LaunchEnsure(1))
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede)
    .expect(st.row.get(1) == R_PEND and st.lp.get(1) == LP_SUP and st.vol == V_ACTIVE and not(canReclaim(st)) and Safety)
    .then(VmmSpawn(1))
    .expect(st.row.get(1) == R_END and not(st.alive.get(1)) and st.claim == 1 and canReclaim(st) and Safety)
    .then(Drain)
    .expect(st.row.get(1) == R_END and st.vol == V_ACTIVE and st.claim == 0 and canReclaim(st) and Safety)
    .then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(LvKill)
    .expect(st.vol == V_INACT and st.rph == RP_IDLE and not(volSat(st)) and canReclaim(st) and not(canComplete(st)) and Safety)
    .then(ReclaimBegin)
    .expect(st.vol == V_ACTIVE and st.rph == RP_BEGUN and Safety)
    .then(ReclaimClaim).then(ReclaimZero).then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and canComplete(st) and Safety)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and not(st.leaked) and Safety)

  // the VMM is gone and its row ended, but its claim lingers (in-flight I/O): the reclaim gets Held, zeroes nothing, removes
  // nothing and waits; after the drain it erases the volume including what the dead VMM wrote
  run volume_held_by_draining_vmm_waits = volRunning(1).then(GuestWrite)
    .then(DeleteRead(true)).then(DeleteCommit).then(DeleteSupersede).then(WlEnd(1))
    .expect(st.row.get(1) == R_END and st.claim == 1 and not(st.alive.get(1)) and deadHolder(st) and st.dirty
            and canReclaim(st) and Safety)
    .then(ReclaimBegin).then(ReclaimHeld)
    .expect(st.vol == V_ACTIVE and st.rph == RP_IDLE and st.claim == 1 and st.dirty and not(canComplete(st)) and Safety)
    .then(ReclaimBegin).then(ReclaimHeld)
    .then(Drain)
    .expect(st.claim == 0 and st.dirty and Safety)
    .then(ReclaimBegin).then(ReclaimClaim).then(ReclaimZero)
    .expect(not(st.dirty) and Safety)
    .then(ReclaimRelease).then(ReclaimRemove)
    .expect(st.vol == V_ABSENT and not(st.leaked) and Safety)
    .then(TickComplete)
    .expect(st.ph == H_DELETED and Safety)

  // run-readable enabled-ness (the planner's emission conditions)
  def canPlace(s: S): bool = s.ph == H_DECL and not(s.stopF) and not(liveVis(s))
  def canComplete(s: S): bool = s.ph == H_DELETING and endSat(s) and purgeSat(s) and addrSat(s) and volSat(s)
  def canRelFrontend(s: S): bool = relGate(s) and (s.facts or s.fr)
  def canRelVip(s: S): bool = relGate(s) and emitVip(s)
  def canReclaim(s: S): bool = reclaimGate(s) and s.rph == RP_IDLE
  def canCreateRead(s: S, sp: int): bool = (s.ph == H_NONE or s.ph == H_DELETED) and s.creates < NINC and SPECS.contains(sp)
  def canStopCommit(s: S): bool = s.hp.get(K_ST) != -1 and guardOk(s, K_ST)
}

// exhaustive safety: every operator and environment action, both spec kinds that exercise the stages
module wd_ok {
  import workload_deletion(OFF = Set(), REC = false,
    OPS = Set("create", "stop", "restart", "delete", "crash", "lvKill", "relFail"),
    SPECS = Set(0, 1, 2, 3), NA = 4, NINC = 2, FB = 3).* from "./workload_deletion"
}
// the named runs; the #[quint_test] pins
module wd_conf {
  import workload_deletion(OFF = Set(), REC = true,
    OPS = Set("create", "stop", "restart", "delete", "crash", "lvKill", "relFail"),
    SPECS = Set(0, 1, 2, 3), NA = 4, NINC = 2, FB = 7).* from "./workload_deletion"
}
// liveness: a delete is accepted and nothing else is done by an operator; faults finite
module wd_live {
  import workload_deletion(OFF = Set(), REC = false,
    OPS = Set("create", "delete", "crash", "lvKill", "relFail"), SPECS = Set(1, 2, 3), NA = 3, NINC = 1, FB = 3).* from "./workload_deletion"
}
