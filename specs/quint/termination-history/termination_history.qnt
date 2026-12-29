// -*- mode: Bluespec; -*-
/**
 * Termination history (feature `restart-history-across-replacement`), PROPOSED design D1-D4, D8, D9
 * (ADR-0427 record appended in the row's own mutation, ADR-0428 count derived from ordinals, ADR-0430 newest-N
 * retention, ADR-0431 history retired by workload deletion). README.md states the abstraction and the execution model.
 *
 * One workload. The mint and the incarnation floor are restated at the abstraction of
 * specs/quint/random-allocation-identity (ordinal = max(floor, 1 + highest held in-scope ordinal), issue only when no
 * in-scope row exists or the current (highest) row is terminal); allocation ids and nonces are left out, their
 * uniqueness is that spec's invariant and an allocation here is its ordinal.
 *
 * Store: held rows (ordinal -> Pending | Running | Failed | Terminated, absent = no row), the retained termination
 * records (a set of ordinals, key = (workload, ordinal)). One atomic store mutation = one action that writes a row; the
 * record append and the eviction are in the SAME action (D1, D3). Ghosts (model-only, never projected): `ended` (the
 * allocations of the incarnation that have ended: the tally the count must equal), `alloc` (the allocations created
 * in the incarnation), `dupRec` (a record was created for an allocation that had already ended), `histGone` (the history was
 * retired by the current deletion).
 *
 * OFF names the rules switched off (hazards), one per decision:
 *   recordInSeparateStep D1: the record is a second store step after the terminal row (`pend` holds ordinals whose
 *                            record step has not run; a crash loses them)
 *   mintSkips            D2: the mint takes the next ordinal from a counter of every ordinal ever issued, so an issue
 *                            that never yields a row leaves a gap
 *   noEviction           D3: the write does not evict beyond the bound
 *   completeBeforeRetire D4: DeleteComplete does not wait for the history to be retired
 *   mintOverPending      D8: the mint ignores a non-terminal Pending current (the outstanding launch)
 *   lateWriteCreates     D9: a terminal write over an absent (retired) row recreates the row and appends a record
 */
module th_conf {
  type ConfStep =
    | init
    | Evaluate({ mode: str })
    | Launch({ ord: int, ok: bool })
    | DispatchReturnsErr({ ord: int })
    | EndLaunch({ ord: int })
    | LateSupersede({ ord: int })
    | EndBy({ ord: int, src: str })
    | Restamp({ ord: int })
    | Retire({ ord: int })
    | AppendRec({ ord: int })
    | Crash
    | Boot
    | DeleteBegin
    | RetireHistory
    | DeleteComplete
    | Redeclare
    | Idle
}

module termination_history {
  import th_conf.ConfStep from "./termination_history"

  const OFF: Set[str]
  const REC: bool
  const RET: int       // TERMINATION_RECORDS_PER_WORKLOAD (production 10); the logic does not depend on the constant
  const MAXORD: int    // at most this many ordinals ever (ordinals 1..MAXORD)
  const MAXC: int      // finite fault budget: control-plane crashes per run (environment assumption, README)

  val BUG1: bool = OFF.contains("recordInSeparateStep")
  val BUG2M: bool = OFF.contains("mintSkips")
  val BUG3: bool = OFF.contains("noEviction")
  val BUG4: bool = OFF.contains("completeBeforeRetire")
  val BUG8: bool = OFF.contains("mintOverPending")
  val BUG9: bool = OFF.contains("lateWriteCreates")

  var phase: str                 // head: Declared | Deleting | Deleted
  var floor: int                 // incarnation ordinal floor (random-allocation-identity D4); 0 owns every ordinal
  var rows: int -> str           // held allocation rows by ordinal
  var recs: Set[int]             // retained termination records, by ordinal
  var pend: Set[int]             // D1 hazard only: terminal rows whose record step has not run
  var down: bool                 // the process crashed and has not rebooted
  var crashes: int               // crashes so far (fault budget)
  var stuck: Set[int]            // D8 environment: Pending rows whose dispatch returned Err (the row stands, no launch follows)
  var endReq: Set[int]           // D8: EndLaunch actions emitted by an evaluation over a stuck Pending current, not yet executed
  var seen: Set[int]             // ghost: ordinals that ever held a row (a late writer read one of them); never reset
  var hiIssued: int              // highest ordinal ever issued, rowed or not (used only by the mintSkips hazard)
  var ended: Set[int]            // ghost: allocations of the incarnation that ended
  var alloc: Set[int]            // ghost: allocations created in the incarnation
  var dupRec: bool               // ghost: a record was created for an allocation that had already ended
  var histGone: bool             // ghost: the history was retired by the current deletion
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Failed" or s == "Terminated"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  // total row lookup: "Absent" for an ordinal with no row (keeps TLC from evaluating a Map lookup outside its domain)
  pure def rowOf(rs: int -> str, k: int): str = if (rs.keys().contains(k)) rs.get(k) else "Absent"
  pure def maxOrdOf(ids: Set[int]): int = ids.fold(0, (m, k) => max2(m, k))
  pure def inScopeOrds(rs: int -> str, fl: int): Set[int] = rs.keys().filter(k => k >= fl)
  pure def newerThan(s: Set[int], k: int): int = s.filter(j => j > k).size()
  // keep the newest `ret` ordinals (D3); the noEviction hazard keeps all
  pure def evict(s: Set[int], ret: int, noEv: bool): Set[int] =
    if (noEv) s else s.filter(k => newerThan(s, k) < ret)

  type EndRes = { recs: Set[int], pend: Set[int] }
  // The store effect of ending ONE allocation's row for the first time. Atomic (D1): the record is appended and the
  // lowest records beyond the bound are deleted in the same mutation; an existing record at the key is left unchanged.
  // recordInSeparateStep: the record step is deferred (`pend`).
  pure def endRec(rc: Set[int], pd: Set[int], ord: int, sep: bool, ret: int, noEv: bool): EndRes =
    if (sep) { recs: rc, pend: pd.union(Set(ord)) }
    else {
      recs: evict(rc.union(Set(ord)), ret, noEv),
      pend: pd
    }
  // The deferred record step of the D1 hazard (the same append, as its own mutation)
  pure def appendNow(rc: Set[int], pd: Set[int], ord: int, ret: int, noEv: bool): EndRes = {
    recs: evict(rc.union(Set(ord)), ret, noEv),
    pend: pd.exclude(Set(ord))
  }
  pure def endMany(rc: Set[int], pd: Set[int], ords: Set[int], sep: bool, ret: int, noEv: bool): EndRes =
    ords.fold({ recs: rc, pend: pd }, (acc, k) => endRec(acc.recs, acc.pend, k, sep, ret, noEv))

  action init = all {
    phase' = "Declared", floor' = 0, rows' = Map(), recs' = Set(), pend' = Set(), down' = false, crashes' = 0,
    stuck' = Set(), endReq' = Set(), seen' = Set(),
    hiIssued' = 0, ended' = Set(), alloc' = Set(), dupRec' = false, histGone' = false,
    conf_step' = variant("init", ()),
  }

  // ONE evaluation of WorkloadLifecycle: hydrate held in-scope rows and the floor, then either mint (persist the View,
  // dispatch the launch) or, over a stuck Pending current, mint nothing and emit EndLaunch (D8).
  // mode: none = Pending first row; direct = the first row is a terminal Failed row (driver rejection or fail-closed
  // with no Pending row); refuse = the action yields no row and nothing crashes (dispatch refusal); c2 = control-plane
  // crash after the View write and before the first row; pending = the current is a Pending row whose dispatch
  // returned Err (V-7: a Pending seen at hydration is never a launch still in flight): no ordinal, EndLaunch emitted.
  // Mints only when the head is Declared and no in-scope row exists or the current (highest) row is terminal (the
  // mintOverPending hazard also mints over a stuck Pending current); other non-issuing evaluations are not modelled.
  action Evaluate(mode: str): bool = {
    val ins = inScopeOrds(rows, floor)
    val top = maxOrdOf(ins)
    val curStuck = ins.size() > 0 and rowOf(rows, top) == "Pending" and stuck.contains(top)
    val isP = mode == "pending"
    val wants = ins.size() == 0 or terminal(rowOf(rows, top)) or (BUG8 and curStuck)
    val nxt = if (BUG2M) max2(floor, hiIssued + 1) else max2(floor, top + 1)
    val mkRow = mode == "none" or mode == "direct"
    val direct = mode == "direct"
    val er = endRec(recs, pend, nxt, BUG1, RET, BUG3)
    all {
      not(down),
      phase == "Declared",
      if (isP) curStuck else and { wants, nxt <= MAXORD, mode != "c2" or crashes < MAXC },
      floor' = floor, phase' = phase,
      hiIssued' = if (BUG2M and not(isP)) max2(hiIssued, nxt) else hiIssued,
      down' = (mode == "c2"),
      crashes' = if (mode == "c2") crashes + 1 else crashes,
      rows' = if (mkRow) rows.put(nxt, if (direct) "Failed" else "Pending") else rows,
      alloc' = if (mkRow) alloc.union(Set(nxt)) else alloc,
      seen' = if (mkRow) seen.union(Set(nxt)) else seen,
      ended' = if (direct) ended.union(Set(nxt)) else ended,
      recs' = if (direct) er.recs else recs,
      pend' = if (direct) er.pend else pend,
      dupRec' = dupRec or (direct and ended.contains(nxt)),
      stuck' = stuck,
      endReq' = if (isP) endReq.union(Set(top)) else endReq,
      histGone' = histGone,
      conf_step' = if (REC) variant("Evaluate", { mode: mode }) else conf_step,
    }
  }

  // asynchronous launch outcome of a Pending row whose dispatch is in flight: Running, or Failed (driver rejection,
  // fail-closed); while the head is Deleting the launch is abandoned by lane supersession and the row ends Terminated
  action Launch(ord: int, ok: bool): bool = {
    val ns = if (phase == "Deleting") "Terminated" else if (ok) "Running" else "Failed"
    val ends = terminal(ns)
    val er = endRec(recs, pend, ord, BUG1, RET, BUG3)
    all {
      not(down),
      rows.keys().contains(ord),
      rowOf(rows, ord) == "Pending",
      not(stuck.contains(ord)),
      rows' = rows.put(ord, ns),
      ended' = if (ends) ended.union(Set(ord)) else ended,
      recs' = if (ends) er.recs else recs,
      pend' = if (ends) er.pend else pend,
      dupRec' = dupRec or (ends and ended.contains(ord)),
      phase' = phase, floor' = floor, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, histGone' = histGone,
      conf_step' = if (REC) variant("Launch", { ord: ord, ok: ok }) else conf_step,
    }
  }

  // D8 environment: after WriteFirstRow(Pending) the dispatch returns an error; the Pending row stands, nothing crashes
  action DispatchReturnsErr(ord: int): bool = all {
    not(down),
    rowOf(rows, ord) == "Pending",
    not(stuck.contains(ord)),
    stuck' = stuck.union(Set(ord)),
    phase' = phase, floor' = floor, rows' = rows, recs' = recs, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("DispatchReturnsErr", { ord: ord }) else conf_step,
  }

  // D8: the executor of the EndLaunch an evaluation emitted over a stuck Pending current: Failed row and its record in
  // one mutation (Overdrive's own action, weakly fair)
  action EndLaunch(ord: int): bool = {
    val er = endRec(recs, pend, ord, BUG1, RET, BUG3)
    all {
      not(down),
      endReq.contains(ord),
      rowOf(rows, ord) == "Pending",
      stuck.contains(ord),
      rows' = rows.put(ord, "Failed"),
      ended' = ended.union(Set(ord)),
      recs' = er.recs, pend' = er.pend,
      dupRec' = dupRec or ended.contains(ord),
      phase' = phase, floor' = floor, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, histGone' = histGone,
      conf_step' = if (REC) variant("EndLaunch", { ord: ord }) else conf_step,
    }
  }

  // a writer ends an allocation: src in exit (exit observer; needs Running), stop (StopAllocation: operator stop or
  // restart), probe (probe kill through StopAllocation), reclaim (ReclaimAllocation). On a row that is already terminal
  // the write is terminal-to-terminal: it appends nothing (the loser of a race between two enabled writers).
  action EndBy(ord: int, src: str): bool = {
    val st0 = rowOf(rows, ord)
    val er = endRec(recs, pend, ord, BUG1, RET, BUG3)
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(st0) or src != "exit" or st0 == "Running",
      rows' = if (terminal(st0)) rows else rows.put(ord, "Terminated"),
      ended' = if (terminal(st0)) ended else ended.union(Set(ord)),
      recs' = if (terminal(st0)) recs else er.recs,
      pend' = if (terminal(st0)) pend else er.pend,
      dupRec' = dupRec or (not(terminal(st0)) and ended.contains(ord)),
      phase' = phase, floor' = floor, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, histGone' = histGone,
      conf_step' = if (REC) variant("EndBy", { ord: ord, src: src }) else conf_step,
    }
  }

  // D9: a writer that read ordinal `ord`'s terminal row writes after Retire removed that row. Under Supersede (the rule)
  // the write finds no prior row and writes nothing: no row, no record. The lateWriteCreates hazard recreates the row
  // and appends a record.
  action LateSupersede(ord: int): bool = all {
    not(down),
    seen.contains(ord),
    not(rows.keys().contains(ord)),
    rows' = if (BUG9) rows.put(ord, "Terminated") else rows,
    recs' = if (BUG9) evict(recs.union(Set(ord)), RET, BUG3) else recs,
    phase' = phase, floor' = floor, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("LateSupersede", { ord: ord }) else conf_step,
  }

  // the reconciler's terminal-claim re-stamp (FinalizeFailed and the other terminal-to-terminal writers)
  action Restamp(ord: int): bool = all {
    not(down),
    rows.keys().contains(ord),
    terminal(rowOf(rows, ord)),
    rows' = rows.put(ord, "Terminated"),
    phase' = phase, floor' = floor, recs' = recs, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("Restamp", { ord: ord }) else conf_step,
  }

  // terminal-alloc-retirement: the row of a terminal allocation is deleted. Never the current (highest in-scope) row
  // while the workload is Declared; the teardown stage retires every row of a Deleting workload.
  action Retire(ord: int): bool = {
    val top = maxOrdOf(inScopeOrds(rows, floor))
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(rowOf(rows, ord)),
      not(phase == "Declared" and ord == top),
      rows' = rows.keys().exclude(Set(ord)).mapBy(k => rowOf(rows, k)),
      phase' = phase, floor' = floor, recs' = recs, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
      ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
      stuck' = stuck, endReq' = endReq, seen' = seen,
      conf_step' = if (REC) variant("Retire", { ord: ord }) else conf_step,
    }
  }

  // D1 hazard only: the separate record step
  action AppendRec(ord: int): bool = {
    val er = appendNow(recs, pend, ord, RET, BUG3)
    all {
      not(down),
      pend.contains(ord),
      recs' = er.recs, pend' = er.pend, dupRec' = dupRec,
      rows' = rows, phase' = phase, floor' = floor, down' = down, crashes' = crashes, hiIssued' = hiIssued,
      ended' = ended, alloc' = alloc, histGone' = histGone,
      stuck' = stuck, endReq' = endReq, seen' = seen,
      conf_step' = if (REC) variant("AppendRec", { ord: ord }) else conf_step,
    }
  }

  // control-plane crash at any point between two store mutations (finite budget)
  action Crash = all {
    not(down),
    crashes < MAXC,
    down' = true, crashes' = crashes + 1,
    phase' = phase, floor' = floor, rows' = rows, recs' = recs, pend' = pend, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("Crash", ()) else conf_step,
  }

  // restart: close_lost_launches ends every Pending row Terminated (each end is one store mutation with its record);
  // anything a hazard left in `pend` is lost with the process. It ends Pending rows only: a non-terminal row of a
  // vanished VM is ended by ReclaimAllocation (EndBy(.., "reclaim")).
  action Boot = {
    val pendingRows = rows.keys().filter(k => rowOf(rows, k) == "Pending")
    val er = endMany(recs, Set(), pendingRows, BUG1, RET, BUG3)
    all {
      down,
      down' = false,
      rows' = rows.keys().mapBy(k => if (rowOf(rows, k) == "Pending") "Terminated" else rowOf(rows, k)),
      ended' = ended.union(pendingRows),
      recs' = er.recs, pend' = er.pend, dupRec' = dupRec or pendingRows.exists(k => ended.contains(k)),
      phase' = phase, floor' = floor, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc, histGone' = histGone,
      stuck' = stuck, endReq' = endReq, seen' = seen,
      conf_step' = if (REC) variant("Boot", ()) else conf_step,
    }
  }

  action DeleteBegin = all {
    not(down),
    phase == "Declared",
    phase' = "Deleting",
    floor' = floor, rows' = rows, recs' = recs, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }

  // D4: the teardown stage runs only after every allocation has ended (EndingAllocations is satisfied) and deletes every
  // record of the workload in one mutation
  action RetireHistory = all {
    not(down),
    phase == "Deleting",
    rows.keys().forall(k => terminal(rowOf(rows, k))),
    recs.size() > 0,
    recs' = Set(), histGone' = true,
    phase' = phase, floor' = floor, rows' = rows, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("RetireHistory", ()) else conf_step,
  }

  // completion: every row ended and (D4) no record remains; the floor is raised to 1 + the highest in-scope held ordinal
  action DeleteComplete = {
    val ins = inScopeOrds(rows, floor)
    all {
      not(down),
      phase == "Deleting",
      rows.keys().forall(k => terminal(rowOf(rows, k))),
      recs.size() == 0 or BUG4,
      phase' = "Deleted",
      floor' = if (ins.size() == 0) floor else max2(floor, maxOrdOf(ins) + 1),
      ended' = Set(), alloc' = Set(), dupRec' = false, stuck' = Set(), endReq' = Set(),
      rows' = rows, recs' = recs, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
      histGone' = histGone, seen' = seen,
      conf_step' = if (REC) variant("DeleteComplete", ()) else conf_step,
    }
  }

  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared", histGone' = false,
    floor' = floor, rows' = rows, recs' = recs, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, floor' = floor, rows' = rows, recs' = recs, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec, histGone' = histGone,
    stuck' = stuck, endReq' = endReq, seen' = seen,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  action step = any {
    all { nondet mode = Set("none", "direct", "refuse", "c2", "pending").oneOf(); Evaluate(mode) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); Launch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); DispatchReturnsErr(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); EndLaunch(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet src = Set("exit", "stop", "probe", "reclaim").oneOf(); EndBy(ord, src) },
    all { nondet ord = 1.to(MAXORD).oneOf(); LateSupersede(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); Restamp(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); Retire(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); AppendRec(ord) },
    Crash, Boot, DeleteBegin, RetireHistory, DeleteComplete, Redeclare, Idle,
  }

  // ---- Overdrive's own actions, the only ones given fairness (liveness) --------------------------------------------
  // teardown EndingAllocations: StopAllocation (or lane supersession of a parked launch) of every non-terminal row
  action fTeardown = {
    nondet o = rows.keys().filter(k => not(terminal(rowOf(rows, k)))).oneOf()
    all { phase == "Deleting", EndBy(o, "stop") }
  }
  action fRetireHistory = RetireHistory
  action fComplete = DeleteComplete
  action fBoot = Boot   // our process restart after a crash
  // D8: our reconcile tick over a stuck Pending current, and the executor of the EndLaunch it emits
  action fEvalPending = Evaluate("pending")
  action fEndLaunch = {
    nondet o = endReq.filter(k => rowOf(rows, k) == "Pending").oneOf()
    EndLaunch(o)
  }

  // ------------------------------------------------------------------ derived count (D2) and invariants
  val first: int = max2(floor, 1)
  val ins: Set[int] = inScopeOrds(rows, floor)
  val top: int = maxOrdOf(ins)
  // D2 (ADR-0428): from the floor and the newest retained record: 0 with no record or when the newest record is below
  // the incarnation's first ordinal (an earlier incarnation), else newest - first + 1
  val newest: int = maxOrdOf(recs)
  val termCnt: int = if (recs.size() == 0 or newest < first) 0 else newest - first + 1
  // restarts: terminations minus one when no allocation follows the newest ended one (the latest in-scope row is that
  // one); defined only while Declared
  val restartCnt: int = if (termCnt == 0) 0 else if (top > newest) termCnt else termCnt - 1
  // ghost truth
  val tally: int = ended.size()
  val laterAlloc: Set[int] = ended.filter(k => alloc.exists(j => j > k))
  // the history of the current incarnation is observable: before the deletion retires it
  val histLive: bool = phase == "Declared" or (phase == "Deleting" and not(histGone))
  // D8: the current allocation is a Pending row whose dispatch returned Err
  val curStuckPending: bool = ins.size() > 0 and rowOf(rows, top) == "Pending" and stuck.contains(top)

  // D2 (ADR-0428): the derived count equals the ghost tally of ended allocations of the incarnation, while Declared and
  // while Deleting until RetireHistory (the allocation rows may already be retired then)
  val ExactCount: bool = not(histLive) or termCnt == tally
  val ExactRestarts: bool = phase != "Declared" or restartCnt == laterAlloc.size()
  // D1 (ADR-0427): every ended allocation has a record or is older than the retained window (counted by ExactCount)
  val NoHiddenTermination: bool = not(histLive) or ended.forall(k => recs.contains(k) or newerThan(recs, k) >= RET)
  // D3 (ADR-0430): the retained records are the newest min(RET, tally) ended allocations
  val WindowIsNewest: bool = not(histLive) or recs == ended.filter(k => newerThan(ended, k) < RET)
  // D3: at most RET records are retained
  val Bounded: bool = recs.size() <= RET
  // D1: an allocation yields at most one record, whatever the writers and re-stamps
  val OneRecordPerAllocation: bool = not(dupRec)
  // D1: a terminal in-scope row exists only with its record (or beyond the window), and a record only for an ended allocation
  val RecordIffEnded: bool =
    not(histLive) or and {
      ins.forall(k => not(terminal(rowOf(rows, k))) or recs.contains(k) or newerThan(recs, k) >= RET),
      recs.forall(k => ended.contains(k)),
    }
  // D2's dependencies on the mint of random-allocation-identity, checked against the faithful mint:
  // the allocations of an incarnation are the ordinals first..highest, no gap
  val DenseOrdinals: bool = alloc.size() == 0 or alloc == first.to(maxOrdOf(alloc))
  // and every allocation below the highest has ended (D8 closes the Pending-current path to this)
  val LowerAllocationsEnded: bool = alloc.forall(k => k == maxOrdOf(alloc) or ended.contains(k))
  // D4 (ADR-0431) and D9 (ADR-0434): a Deleted workload holds no record; a Declared one holds records only of its own
  // incarnation (a late terminal write over a retired row creates neither row nor record)
  val IncarnationScoped: bool =
    and {
      phase != "Deleted" or recs.size() == 0,
      phase != "Declared" or recs.forall(k => ended.contains(k)),
    }

  val Safety: bool = and {
    ExactCount, ExactRestarts, NoHiddenTermination, WindowIsNewest, Bounded, OneRecordPerAllocation,
    RecordIffEnded, DenseOrdinals, LowerAllocationsEnded, IncarnationScoped,
  }

  temporal FairDelete = and {
    weakFair(fTeardown, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fRetireHistory, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fComplete, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fBoot, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
  }
  temporal FairPending = and {
    weakFair(fTeardown, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fBoot, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fEvalPending, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
    weakFair(fEndLaunch, (phase, floor, rows, recs, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, histGone, conf_step)),
  }
  // D4 liveness: a deletion eventually completes, with fairness only on Overdrive's own actions
  temporal L_DELETE_COMPLETES = FairDelete.implies(always((phase == "Deleting").implies(eventually(phase == "Deleted"))))
  // D8 liveness: a Pending current whose dispatch returned Err is eventually ended (our tick, its EndLaunch, boot and
  // teardown fair; the environment, including the dispatch error and the crash, gets no fairness)
  temporal L_PENDING_ENDED = FairPending.implies(always(curStuckPending.implies(eventually(not(curStuckPending)))))

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // D3: a crash loop beyond the window keeps the newest RET records and the exact count
  run CrashLoopBeyondWindowKeepsCount = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true)).then(EndBy(2, "exit"))
    .expect(recs == Set(1, 2) and termCnt == 2)
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .then(Evaluate("none")).then(Launch(4, true)).then(EndBy(4, "exit"))
    .expect(recs == Set(3, 4) and termCnt == 4 and restartCnt == 3 and tally == 4 and Safety)

  // D1/D2: a launch rejected with no Pending row is one termination; the retry that runs shows one restart
  run FailedLaunchThenRetryCounted = init
    .then(Evaluate("direct"))
    .expect(rowOf(rows, 1) == "Failed" and recs == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recs == Set(1) and termCnt == 1 and restartCnt == 1 and tally == 1 and Safety)

  // D1: a Pending launch abandoned by a control-plane crash is closed at boot and recorded
  run BootAbandonedLaunchRecorded = init
    .then(Evaluate("none")).then(Crash).then(Boot)
    .expect(rowOf(rows, 1) == "Terminated" and recs == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recs == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)

  // D1: operator `workload restart` ends the allocation through StopAllocation; the successor is a later ordinal
  run OperatorRestartRecorded = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "stop"))
    .expect(recs == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 2) == "Pending" and recs == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)

  // D1: platform reclamation (ReclaimAllocation) is a termination
  run PlatformReclamationRecorded = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "reclaim"))
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recs == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)

  // D1: a liveness-probe kill (through StopAllocation) is a termination
  run ProbeKillRecorded = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "probe"))
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recs == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)

  // D1: a terminal-to-terminal re-stamp appends no record and does not change the count
  run RestampAddsNoRecord = init
    .then(Evaluate("none")).then(Launch(1, false))
    .expect(recs == Set(1) and not(dupRec) and termCnt == 1)
    .then(Restamp(1))
    .expect(recs == Set(1) and not(dupRec) and termCnt == 1 and restartCnt == 0 and Safety)

  // D1: two writers race to end one allocation (both enabled while the row is Running); exactly one record
  run RaceExitVsStopOneRecord = init
    .then(Evaluate("none")).then(Launch(1, true))
    .then(EndBy(1, "stop")).then(EndBy(1, "exit"))
    .expect(recs == Set(1) and not(dupRec) and termCnt == 1 and tally == 1 and Safety)

  // D1/D2: a crash after the View write and before the first row leaves no row, no record and no count; the retry
  // takes the same ordinal
  run CrashBeforeFirstRowNoPhantom = init
    .then(Evaluate("c2"))
    .expect(down and not(rows.keys().contains(1)) and recs == Set() and termCnt == 0)
    .then(Boot)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 1) == "Pending" and termCnt == 0 and DenseOrdinals and Safety)
    .then(Launch(1, false))
    .expect(recs == Set(1) and termCnt == 1 and Safety)

  // D4: deletion retires the history before it completes; the redeclared workload starts at zero above the floor
  run DeleteRedeployResetsHistory = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, false))
    .expect(recs == Set(1, 2) and termCnt == 2)
    .then(DeleteBegin)
    .then(RetireHistory)
    .expect(recs == Set() and phase == "Deleting")
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set() and floor == 3)
    .then(Redeclare)
    .expect(phase == "Declared" and termCnt == 0 and recs == Set() and Safety)
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .expect(rowOf(rows, 3) == "Terminated" and recs == Set(3) and termCnt == 1 and tally == 1 and Safety)

  // D2: the count is read from the retained records, so it survives retirement of every allocation row while Deleting,
  // until RetireHistory discards the history
  run CountSurvivesRowRetirementWhileDeleting = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true)).then(EndBy(2, "exit"))
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .expect(recs == Set(2, 3) and termCnt == 3 and tally == 3)
    .then(DeleteBegin)
    .then(Retire(1)).then(Retire(2)).then(Retire(3))
    .expect(rows.keys().size() == 0 and phase == "Deleting" and termCnt == 3 and tally == 3 and ExactCount and Safety)
    .then(RetireHistory)
    .expect(recs == Set() and termCnt == 0 and Safety)

  // D9: a writer that read a terminal row writes after the row was retired; it writes nothing, so a Deleted workload
  // keeps no record
  run LateWriteAfterRetirementIsNoOp = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true))
    .then(DeleteBegin).then(EndBy(2, "stop"))
    .then(RetireHistory)
    .then(Retire(1)).then(Retire(2))
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set() and rows.keys().size() == 0)
    .then(LateSupersede(1))
    .expect(rows.keys().size() == 0 and recs == Set() and IncarnationScoped and Safety)

  // D8: the dispatch returns Err with the Pending row standing; the next evaluation mints nothing and ends the launch
  // (Failed with its record) before the successor is minted
  run DispatchErrAfterPendingEndedBeforeSuccessor = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1))
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 1) == "Pending" and not(rows.keys().contains(2)) and recs == Set() and Safety)
    .then(EndLaunch(1))
    .expect(rowOf(rows, 1) == "Failed" and recs == Set(1) and termCnt == 1 and restartCnt == 0 and Safety)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 2) == "Pending" and LowerAllocationsEnded and DenseOrdinals and termCnt == 1 and restartCnt == 1 and Safety)
}

// main instance: the proposed rules. RET = 2 so the window is exceeded (3 ended allocations) within MAXORD = 6.
module th_main { import termination_history(OFF = Set(), REC = false, RET = 2, MAXORD = 6, MAXC = 2).* from "./termination_history" }
// liveness instance: a smaller bound keeps the temporal check tractable
module th_live { import termination_history(OFF = Set(), REC = false, RET = 2, MAXORD = 3, MAXC = 1).* from "./termination_history" }
// conformance main: records conf_step; the named runs execute here
module th_conf_main { import termination_history(OFF = Set(), REC = true, RET = 2, MAXORD = 5, MAXC = 2).* from "./termination_history" }
