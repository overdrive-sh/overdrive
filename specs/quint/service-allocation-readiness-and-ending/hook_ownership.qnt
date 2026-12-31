// -*- mode: Bluespec; -*-
/**
 * Probe-supervisor ownership (service-allocation-readiness-and-ending): D1 (the exit observer fires on_alloc_terminal per consumed
 * ExitEvent, a stop's event included, before and regardless of the row write, ADR-0439), D3 (the shim registers supervision before
 * it releases the exit-event gate); D2 (the hook is row-independent and idempotent) and D4 (the shim finalize hook stays,
 * cleanup_restart_predecessor gains none; the stop arm calls no hook, ADR-0443) are contract and non-change decisions, covered by
 * the named runs. D13 and D16 below are the decisions of `restart-history-across-replacement` (ADR-0439, ADR-0442), not the D13 of
 * this feature's guest report.
 *
 * Two allocation ids: 1 (the first attempt) and 2 (the fresh-id successor, started only after id 1 has a terminal row,
 * the RestartAllocation precondition). Per id (record Alloc):
 *   started / regd / rel   StartAllocation ran / on_alloc_running ran (supervisor registered) / release_for_exit_emission
 *                          ran (the gate send)
 *   dead                   the guest died (by itself or because the stop destroyed it; the watcher knows; it may emit only after
 *                          the gate is released)
 *   ev                     ExitEvent: none | queued | consumed. One event per exit, a stop's included (ADR-0439)
 *   vmstop                 the shim StopAllocation effects ran (record, destroy: Driver::stop, mTLS stop, network teardown,
 *                          kill_scope). The arm writes no row and calls neither the hook nor the release (ADR-0443)
 *   stopped / fin          the lost-execution executor's hook (after its row write) / the FinalizeFailed hook ran (D4)
 *   sup                    the probe supervisor is present
 *   row                    a terminal row exists (the observer wrote it, or the reclamation executor / finalize arm did)
 *   late                   ghost: on_alloc_running registered a supervisor for an id whose end was already claimed
 *   claim                  the stopper's supervision claim (the VM supervision slot): taken by StopEffects (Driver::stop), released
 *                          by the observer after its row write for every outcome (ADR-0443), or by an observer failure
 *   obsf                   ghost: the observer's consumption of the stop's exit failed (ObserverFails)
 *   rlr                    D16 (ADR-0442): VmReclamation's executor wrote the row for an allocation whose execution is gone
 *
 * Actors: shim start (Start, Register, Release), the watcher (Die, Emit), the observer (Consume, whose order is hook, row write,
 * release), the stop arm (StopEffects), the environment (ObserverFails), the VmReclamation executor (ReclaimLostRow,
 * ReclaimLostHook: the executor's order, row write then hook), shim finalize (Finalize). The observation write outcome is the
 * parameter `wrote` of Consume (ok | exhausted/NoWrite).
 *
 * OFF names the rules switched off (hazards):
 *   hookGatedOnRowWrite    D1:  the observer fires the hook only when the row write succeeded
 *   gateBeforeRegistration D3:  the shim releases the gate first and registers afterwards (the pre-D3 order)
 *   observerDropsStopEvent D13: the observer consumes the exit event of a stop with no effect (no hook, no row, no release)
 *
 * ASSUMPTIONS (each discharged by the item after it):
 *   HO-1  Release (the gate send) is the last effect of release_for_exit_emission, so the watcher can emit an ExitEvent
 *         only after the gate is released (V5). Discharged by: V5, S-4.
 *   HO-2  A driver reports the exit of a stop as one ExitEvent; the observer consumes it with the full effect of any exit (hook,
 *         row, release). Discharged by: V1 (the VM driver emits the stop's event after the reap), the observer acceptance for a
 *         stop's event and the seeded SimDriver stop cases of § 3.4c.
 *   HO-3  The hook is infallible, synchronous, idempotent and a no-op for an unknown id (D2, V2). Discharged by: V2, S-7.
 *   HO-4  A registered supervisor implies a held VM slot until the hook runs, except after the observer's write exhausted its
 *         retries (slot released, row Running, supervisor registered, no host residue). That state is ended by the lost-execution
 *         rule (ADR-0442), whose executor calls the hook after its row write, so the registered supervisor is released. The
 *         stopper's slot is held from the stop until the observer's release (ADR-0443), so the vacant-slot state arises only after
 *         a process death or an exhausted write. Discharged by: V7, the D16 executor test and the exhausted-write case.
 *   HO-5  The weak upgrade of the observer's driver succeeds while the process runs; at shutdown the runner is gone with
 *         the driver. Discharged by: exit_observer.rs:262-265 (D1 Q2).
 *
 * D-UP-1 (conformance step record): `conf_step` records the action that produced each state, a variant of
 * `hook_ownership_conf::ConfStep` whose tag is the action name and whose value is the record of its parameters.
 * Model-only and write-only. Conformance projection: sup (per id) is `ProbeRunner::active_alloc_count()` /
 * `is_role_live`; row is `ObservationStore::alloc_status_row(alloc)`; started/regd/rel/dead/ev/stopped/fin/late/obsf are
 * model-only ghosts the driver drives through Driver::on_alloc_running, release_for_exit_emission, on_alloc_terminal and
 * the ExitEvent receiver; claim is the VM supervision slot of the driver under test (the driver's own accessor, as for sup).
 */
module hook_ownership_conf {
  type ConfStep =
    | init
    | Start({ a: int })
    | Register({ a: int })
    | Release({ a: int })
    | Die({ a: int })
    | Emit({ a: int })
    | Consume({ a: int, wrote: bool })
    | StopEffects({ a: int })
    | ObserverFails({ a: int })
    | ReclaimLostRow({ a: int })
    | ReclaimLostHook({ a: int })
    | Finalize({ a: int })
    | Idle
}

module hook_ownership {
  import hook_ownership_conf.ConfStep from "./hook_ownership"
  const OFF: Set[str]
  const REC: bool

  val IDS: Set[int] = Set(1, 2)
  val BUG_GATED: bool = OFF.contains("hookGatedOnRowWrite")
  val BUG_ORDER: bool = OFF.contains("gateBeforeRegistration")
  val BUG_DROPS: bool = OFF.contains("observerDropsStopEvent")

  type Alloc = {
    started: bool, regd: bool, rel: bool, dead: bool, ev: str, vmstop: bool, stopped: bool, fin: bool,
    sup: bool, row: bool, late: bool, claim: bool, obsf: bool, rlr: bool,
  }

  var al: int -> Alloc
  var conf_step: ConfStep

  val blank: Alloc = {
    started: false, regd: false, rel: false, dead: false, ev: "none", vmstop: false, stopped: false, fin: false,
    sup: false, row: false, late: false, claim: false, obsf: false, rlr: false,
  }

  pure def ended(r: Alloc): bool = r.ev == "consumed" or r.stopped or r.fin

  action init = all {
    al' = IDS.mapBy(a => blank),
    conf_step' = variant("init", ()),
  }

  // StartAllocation / the restart successor: the VM is started, the gate is held. The successor is placed only after the
  // predecessor has a terminal row (RestartAllocation requires Failed | Terminated).
  action Start(a: int): bool = all {
    not(al.get(a).started),
    a == 1 or al.get(1).row,
    al' = al.set(a, { ...al.get(a), started: true }),
    conf_step' = if (REC) variant("Start", { a: a }) else conf_step,
  }

  // Driver::on_alloc_running: register the probe supervisor. D3: before the gate release. The pre-D3 hazard registers
  // after it.
  action Register(a: int): bool = {
    val r = al.get(a)
    all {
      r.started, not(r.regd),
      if (BUG_ORDER) r.rel else true,
      al' = al.set(a, { ...r, regd: true, sup: true, late: r.late or ended(r) }),
      conf_step' = if (REC) variant("Register", { a: a }) else conf_step,
    }
  }

  // Driver::release_for_exit_emission: the gate send. D3: after registration. The pre-D3 hazard releases first.
  def canRelease(a: int): bool = {
    val r = al.get(a)
    r.started and not(r.rel) and (if (BUG_ORDER) true else r.regd)
  }
  action Release(a: int): bool = {
    val r = al.get(a)
    all {
      canRelease(a),
      al' = al.set(a, { ...r, rel: true }),
      conf_step' = if (REC) variant("Release", { a: a }) else conf_step,
    }
  }

  // the guest dies: by itself (before or after the gate release) or because the stop destroyed it (after StopEffects); the
  // watcher cannot emit before the gate
  def canDie(a: int): bool = {
    val r = al.get(a)
    r.started and not(r.dead)
  }
  action Die(a: int): bool = {
    val r = al.get(a)
    all {
      canDie(a),
      al' = al.set(a, { ...r, dead: true }),
      conf_step' = if (REC) variant("Die", { a: a }) else conf_step,
    }
  }

  // the watcher emits the ExitEvent: only after the gate is released (HO-1), for a natural death and for a stop's (HO-2)
  def canEmit(a: int): bool = {
    val r = al.get(a)
    r.dead and r.rel and r.ev == "none"
  }
  action Emit(a: int): bool = {
    val r = al.get(a)
    all {
      canEmit(a),
      al' = al.set(a, { ...r, ev: "queued" }),
      conf_step' = if (REC) variant("Emit", { a: a }) else conf_step,
    }
  }

  // the exit observer consumes the event, whoever caused the exit. D1: its order is the hook first, whatever the write outcome
  // (`wrote`: the row write succeeded; false = retries exhausted or NoWrite), then the row write, then release_supervision (the
  // slot, for every outcome: ADR-0443). D13 hazard: the event of a stop is consumed with no effect.
  action Consume(a: int, wrote: bool): bool = {
    val r = al.get(a)
    val drop = BUG_DROPS and r.vmstop
    all {
      r.ev == "queued",
      al' = al.set(a, { ...r, ev: "consumed",
                        row: if (drop) r.row else r.row or wrote,
                        claim: if (drop) r.claim else false,
                        sup: if (drop) r.sup else if (BUG_GATED) (if (wrote) false else r.sup) else false }),
      conf_step' = if (REC) variant("Consume", { a: a, wrote: wrote }) else conf_step,
    }
  }

  // shim StopAllocation (operator or liveness stop; ADR-0440, ADR-0443): record the intent, destroy the execution (Driver::stop,
  // mTLS stop, network teardown, kill_scope), in the arm's order. It writes NO row and calls neither the hook nor the release:
  // the guest's death is reported as the stop's ExitEvent (Die, Emit) and the observer's Consume ends the row, fires the hook and
  // releases the slot. The slot is taken from Driver::stop.
  // The arm reads the row first: over a terminal row it runs the idempotent cleanup only (ADR-0443 item 1), so a stop is enabled
  // only while no terminal row exists
  def canStop(a: int): bool = {
    val r = al.get(a)
    r.rel and not(r.dead) and not(r.vmstop) and not(r.row)
  }
  action StopEffects(a: int): bool = {
    val r = al.get(a)
    all {
      canStop(a),
      al' = al.set(a, { ...r, vmstop: true, claim: true }),
      conf_step' = if (REC) variant("StopEffects", { a: a }) else conf_step,
    }
  }
  // environment: the observer's consumption of the stop's event fails before it reaches the hook and the row (its write
  // exhausted its retries, HO-4): the slot is released, no row is written, the supervisor stays registered. The exit event is
  // spent: nothing else ends the row but the lost-execution rule
  action ObserverFails(a: int): bool = {
    val r = al.get(a)
    all {
      r.vmstop, r.claim, not(r.row), r.ev == "none",
      al' = al.set(a, { ...r, dead: true, ev: "consumed", claim: false, obsf: true }),
      conf_step' = if (REC) variant("ObserverFails", { a: a }) else conf_step,
    }
  }

  // D16 (ADR-0442): VmReclamation's executor over a row whose execution is gone: the VM slot is not live (the guest was
  // stopped and no stopper or observer holds the slot), the row is not terminal. Its order is: effects (idempotent over the absent
  // surfaces), the row write (Failed, ExecutionLost, the standing intent alongside), then on_alloc_terminal, so a registered
  // supervisor is released
  def canReclaimLost(a: int): bool = {
    val r = al.get(a)
    r.vmstop and not(r.row) and not(r.claim) and not(r.rlr)
  }
  action ReclaimLostRow(a: int): bool = {
    val r = al.get(a)
    all {
      canReclaimLost(a),
      al' = al.set(a, { ...r, row: true, rlr: true }),
      conf_step' = if (REC) variant("ReclaimLostRow", { a: a }) else conf_step,
    }
  }
  action ReclaimLostHook(a: int): bool = {
    val r = al.get(a)
    all {
      r.rlr, not(r.stopped),
      al' = al.set(a, { ...r, stopped: true, sup: false }),
      conf_step' = if (REC) variant("ReclaimLostHook", { a: a }) else conf_step,
    }
  }

  // shim FinalizeFailed: the hook and the terminal row; the VM may still be alive (no driver.stop)
  action Finalize(a: int): bool = {
    val r = al.get(a)
    all {
      r.rel, not(r.fin),
      al' = al.set(a, { ...r, fin: true, sup: false, row: true }),
      conf_step' = if (REC) variant("Finalize", { a: a }) else conf_step,
    }
  }

  action Idle = all { al' = al, conf_step' = if (REC) variant("Idle", ()) else conf_step }

  action step = {
    nondet a = IDS.oneOf()
    nondet wrote = Set(true, false).oneOf()
    any {
      Start(a), Register(a), Release(a), Die(a), Emit(a), Consume(a, wrote), StopEffects(a), ObserverFails(a),
      ReclaimLostRow(a), ReclaimLostHook(a), Finalize(a), Idle,
    }
  }

  // ------------------------------------------------------------------ invariants
  // D3 NoRegisterAfterEnd: a supervisor is never registered for an id after its end was claimed (the ExitEvent consumed,
  // or the shim stop / finalize hook ran)
  val NoRegisterAfterEnd: bool = IDS.forall(a => not(al.get(a).late))
  // D13 ClaimHeldUntilRow (ADR-0439, ADR-0443): the stopper's slot is held from Driver::stop until the observer's consumption of
  // the stop's event writes the row (or finds it written) and releases it: a held slot implies a stop whose event is not yet
  // consumed, and a consumed event never leaves the slot held
  val ClaimHeldUntilRow: bool =
    IDS.forall(a => not(al.get(a).claim) or (al.get(a).vmstop and al.get(a).ev != "consumed"))
  val Safety: bool = NoRegisterAfterEnd and ClaimHeldUntilRow

  // D1 EndedImpliesEventuallyUnsupervised (progress under fairness): an id whose guest ended and whose event is out
  // (or consumed) is eventually unsupervised, whatever the write outcome: by the observer's hook, or, when the observer's
  // consumption failed (ObserverFails, HO-4), by the lost-execution executor (D16). Fairness: the shim, the watcher, the
  // observer and VmReclamation's executor take their enabled steps (all Overdrive's own); the failure is the environment's.
  temporal EndedImpliesEventuallyUnsupervised =
    and {
      IDS.forall(a => weakFair(Register(a), (al, conf_step))),
      IDS.forall(a => weakFair(Release(a), (al, conf_step))),
      IDS.forall(a => weakFair(Emit(a), (al, conf_step))),
      IDS.forall(a => Set(true, false).forall(w => weakFair(Consume(a, w), (al, conf_step)))),
      IDS.forall(a => weakFair(ReclaimLostRow(a), (al, conf_step))),
      IDS.forall(a => weakFair(ReclaimLostHook(a), (al, conf_step))),
    }.implies(IDS.forall(a => always((al.get(a).ev != "none").implies(eventually(not(al.get(a).sup))))))

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // #334: a crash with no restart. The supervisor is gone as soon as the observer handled the event, with the row
  // written and no successor ever started.
  run crash_without_restart = init
    .then(Start(1)).then(Register(1)).then(Release(1)).expect(al.get(1).sup and Safety)
    .then(Die(1)).then(Emit(1)).expect(al.get(1).sup)
    .then(Consume(1, true))
    .expect(not(al.get(1).sup) and al.get(1).row and not(al.get(2).started) and Safety)

  // #318: a crash, then the fresh-id restart. The predecessor is unsupervised, the successor is supervised and untouched
  // by the predecessor's hook; the shim made no hook call for the successor (cleanup_restart_predecessor gains none).
  run crash_then_fresh_id_restart = init
    .then(Start(1)).then(Register(1)).then(Release(1))
    .then(Die(1)).then(Emit(1)).then(Consume(1, true))
    .then(Start(2)).then(Register(2)).then(Release(2))
    .expect(not(al.get(1).sup) and al.get(2).sup and Safety)
    .then(Die(2)).then(Emit(2)).then(Consume(2, true))
    .expect(not(al.get(1).sup) and not(al.get(2).sup) and Safety)

  // D1 outcome independence: the observation write is exhausted (and the NoWrite case is the same input): the
  // supervisor is gone all the same, and no row was written
  run write_exhaustion_still_stops_probes = init
    .then(Start(1)).then(Register(1)).then(Release(1)).then(Die(1)).then(Emit(1))
    .then(Consume(1, false))
    .expect(not(al.get(1).sup) and not(al.get(1).row) and al.get(1).ev == "consumed" and Safety)

  // D4, D13 (ADR-0439, ADR-0443): an operator or liveness stop (shim StopAllocation) records its intent and destroys the execution,
  // writes no row and calls no hook; its exit is reported as one ExitEvent and the observer consumes it like any exit: hook, row
  // write, then the release of the slot. The slot is held from the stop until that release (ClaimHeldUntilRow), so reclamation
  // cannot end the row under the stopper. The supervisor is released after the row.
  run operator_or_liveness_stop_is_consumed_like_any_exit = init
    .then(Start(1)).then(Register(1)).then(Release(1))
    .then(StopEffects(1))
    .expect(al.get(1).sup and not(al.get(1).row) and al.get(1).claim and not(canReclaimLost(1)) and Safety)
    .then(Die(1)).then(Emit(1))
    .expect(al.get(1).ev == "queued" and al.get(1).sup and al.get(1).claim and not(canReclaimLost(1)) and Safety)
    .then(Consume(1, true))
    .expect(not(al.get(1).sup) and al.get(1).row and al.get(1).ev == "consumed" and not(al.get(1).claim) and Safety)

  // D16 (ADR-0442): the stop destroyed the execution and the observer's consumption failed before the hook and the row: the slot
  // is released, no row was written, the supervisor stays registered (HO-4). VmReclamation's executor then writes the row and calls
  // the hook, releasing the supervisor. NoRegisterAfterEnd covers a Register after it.
  run lost_execution_end_releases_the_supervisor = init
    .then(Start(1)).then(Register(1)).then(Release(1))
    .then(StopEffects(1))
    .expect(al.get(1).sup and al.get(1).vmstop and not(al.get(1).row) and al.get(1).claim and not(canReclaimLost(1)) and Safety)
    .then(ObserverFails(1))
    .expect(al.get(1).sup and not(al.get(1).claim) and not(al.get(1).row) and canReclaimLost(1) and Safety)
    .then(ReclaimLostRow(1))
    .expect(al.get(1).row and al.get(1).sup and not(al.get(1).stopped) and Safety)
    .then(ReclaimLostHook(1))
    .expect(not(al.get(1).sup) and al.get(1).row and al.get(1).stopped and Safety)

  // D4: FinalizeFailed on a VM that may still be alive stops the probes by the shim hook; no ExitEvent exists to do it
  run finalize_on_live_vm_stops_probes = init
    .then(Start(1)).then(Register(1)).then(Release(1))
    .then(Finalize(1))
    .expect(not(al.get(1).sup) and al.get(1).row and not(al.get(1).dead) and al.get(1).ev == "none" and Safety)

  // D2: double fire (the observer, then FinalizeFailed on the same id) and the hook on an id that never ran
  run double_fire_is_idempotent = init
    .then(Start(1)).then(Register(1)).then(Release(1)).then(Die(1)).then(Emit(1)).then(Consume(1, true))
    .expect(not(al.get(1).sup))
    .then(Finalize(1)).expect(not(al.get(1).sup) and al.get(1).row and Safety)
}

// Main instance: the design. All invariants hold.
module hooks_ok { import hook_ownership(OFF = Set(), REC = false).* from "./hook_ownership" }
// Conformance main: records conf_step; only the named runs are checked on it.
module hooks_conf { import hook_ownership(OFF = Set(), REC = true).* from "./hook_ownership" }
