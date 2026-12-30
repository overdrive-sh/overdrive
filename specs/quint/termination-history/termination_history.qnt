// -*- mode: Bluespec; -*-
/**
 * Termination history (feature `restart-history-across-replacement`), ACCEPTED design D1-D4, D6, D8, D10, D11
 * (ADR-0427 record appended in the row's own mutation, ADR-0428 count derived from ordinals, ADR-0430 newest-N
 * retention, ADR-0431 the head transaction advances the incarnation, then the finished incarnation's history is reclaimed,
 * ADR-0433 outstanding launch ended before a successor and its re-emission paced, ADR-0435 visibility is a function of the
 * record set and the head's incarnation identity, ADR-0436 placement refusals as a tally cell, ADR-0437 the incarnation
 * identity). README.md states the abstraction and the execution model.
 *
 * One workload. The mint and the incarnation floor are restated at the abstraction of
 * specs/quint/random-allocation-identity (ordinal = max(floor, 1 + highest held in-scope ordinal), issue only when no
 * in-scope row exists or the current (highest) row is terminal); allocation ids and nonces are left out, their
 * uniqueness is that spec's invariant and an allocation here is its ordinal.
 *
 * Identity (D11): the head carries a counter `inc`, advanced by DeleteComplete (the head transaction) and never reset. Every row
 * is stamped with the head's `inc` when its ordinal is issued (`seen`); a termination record is {inc, ord} (inc copied from its
 * row); the refusal tally is a cell {ver, count, lastSeq} per `inc`, never reset.
 *
 * Store: held rows (ordinal -> Pending | Running | Failed | Terminated, absent = no row), the physical termination records and
 * tally cells of the single node. One atomic store mutation = one action that writes a row; the record append and the eviction
 * are in the SAME action (D1, D3). Deletion's completion is TWO mutations on two stores (D4): DeleteComplete (the head
 * transaction: floor raised, `inc` advanced, no record or cell touched) and ReclaimHistory (deletes every record and cell below
 * the head's `inc`); a Crash may fall between them and Boot reclaims. Ghosts (model-only, never projected): `ended`, `alloc`,
 * `dupRec`, `hiIssued`, `pend`, `seen`, `gh` (the true refusal tally and the newest refusal of the incarnation). `held` is
 * model-only too: the View's cleanup retry memory for the one allocation slot (D8 pacing).
 *
 * OFF names the rules switched off (hazards), one per decision:
 *   recordInSeparateStep       D1:  the record is a second store step after the terminal row (`pend` holds ordinals whose
 *                                   record step has not run; a crash loses them)
 *   mintSkips                  D2:  the mint takes the next ordinal from a counter of every ordinal issued, so an issue
 *                                   that never yields a row leaves a gap
 *   noEviction                 D3:  the write does not evict beyond the bound
 *   deleteBeforeTransaction    D4:  the previous order: RetireFirst deletes the history while the head is Deleting, then the
 *                                   head transaction; a crash falls between
 *   refusalCountedAsTermination D6: a refusal appends a termination record and an ended allocation
 *   mintOverPending            D8:  the mint ignores a non-terminal Pending current (the outstanding launch)
 *   backoffNeverElapses        D8:  the pacing deadline never falls due (BackoffElapses is removed)
 *   visibleFromPhysical        D10: a reader decides visibility from the physical record set (no identity, no newest-N cut)
 *   visibleByOrdinal           D11: a reader selects records by ord >= first and cells by their first ordinal instead of the
 *                                   head's incarnation identity (the previous rule)
 */
module th_conf {
  // the writer node's tally cell of one incarnation: the count, the version (the refusal sequence id of its last write) and the
  // newest refusal's sequence id (abstracts last_refused_at: a monotone refusal sequence)
  type Cell = { ver: int, count: int, lastSeq: int }
  type TermRec = { inc: int, ord: int }
  // ghosts: the true refusal tally of the incarnation, the sequence id of its newest refusal (0 = none), and the first ordinal
  // each cell was written under (an input of the previous rule, read only by the visibleByOrdinal hazard)
  type GH = { rtally: int, lastRef: int, cfirst: int -> int }

  type ConfStep =
    | init
    | Evaluate({ mode: str })
    | SetIntent({ intent: str })
    | Refuse
    | Launch({ ord: int, ok: bool })
    | DispatchReturnsErr({ ord: int })
    | EndLaunch({ ord: int, ok: bool })
    | StopRunning({ ord: int, ok: bool })
    | BackoffElapses
    | EndBy({ ord: int, src: str })
    | Restamp({ ord: int })
    | AppendRec({ ord: int })
    | RetireFirst
    | Crash
    | Boot
    | DeleteBegin
    | DeleteComplete
    | ReclaimHistory
    | Redeclare
    | Idle
}

module termination_history {
  import th_conf.ConfStep from "./termination_history"
  import th_conf.Cell from "./termination_history"
  import th_conf.TermRec from "./termination_history"
  import th_conf.GH from "./termination_history"

  const OFF: Set[str]
  const REC: bool
  const RET: int       // TERMINATION_RECORDS_PER_WORKLOAD (production 10); the logic does not depend on the constant
  const MAXORD: int    // at most this many ordinals ever (ordinals 1..MAXORD)
  const MAXC: int      // finite fault budget: control-plane crashes and cleanup-executor failures per run (environment assumption, README)
  const MAXREF: int    // finite environment budget: refused placements per run (environment assumption, README)
  const MAXINC: int    // finite environment budget: the head's incarnation counter reaches at most MAXINC (MAXINC - 1 deletions per run)

  val BUG1: bool = OFF.contains("recordInSeparateStep")
  val BUG2M: bool = OFF.contains("mintSkips")
  val BUG3: bool = OFF.contains("noEviction")
  val BUG4: bool = OFF.contains("deleteBeforeTransaction")
  val BUG6: bool = OFF.contains("refusalCountedAsTermination")
  val BUG8: bool = OFF.contains("mintOverPending")
  val BUG12: bool = OFF.contains("backoffNeverElapses")
  val BUG10: bool = OFF.contains("visibleFromPhysical")
  val BUG11: bool = OFF.contains("visibleByOrdinal")

  var phase: str                 // head: Declared | Deleting | Deleted
  var inc: int                   // head: the incarnation identity counter (D11); advanced by DeleteComplete, never reset
  var floor: int                 // incarnation ordinal floor (random-allocation-identity D4); 0 owns every ordinal
  var intent: str                // head intent while Declared: Run | Stopped | Withdrawn (the operator's stop and withdraw)
  var rows: int -> str           // held allocation rows by ordinal
  var recs: Set[TermRec]         // retained termination records {inc, ord} (the PHYSICAL set on this single node)
  var cells: int -> Cell         // D6: the writer node's tally cell of each incarnation (the PHYSICAL set), keyed by `inc`
  var refSeq: int                // the last refusal sequence id (a monotone counter, never reset)
  var pend: Set[int]             // D1 hazard only: terminal rows whose record step has not run
  var down: bool                 // the process crashed and has not rebooted
  var crashes: int               // fault budget used: crashes and cleanup-executor failures
  var stuck: Set[int]            // D8 environment: Pending rows whose dispatch returned Err (the row stands, no launch follows)
  var cleanReq: Set[int]         // D8: cleanup actions (EndLaunch over a stuck Pending, StopAllocation over a Running row owed a stop) emitted, not yet executed
  var held: bool                 // D8 pacing, MODEL-ONLY: the View's cleanup retry memory of the allocation slot is held back (the allocation is owed a cleanup that failed)
  var booted: bool               // ghost: the last action was Boot (StaleReclaimedAfterBoot reads it)
  var seen: int -> int           // the incarnation stamp of the row each ordinal last held (D11); a late writer read one of them; never reset
  var hiIssued: int              // highest ordinal ever issued, rowed or not (used only by the mintSkips hazard)
  var ended: Set[int]            // ghost: allocations of the incarnation that ended: the tally the count must equal
  var alloc: Set[int]            // ghost: allocations created in the incarnation
  var dupRec: bool               // ghost: a record was created for an allocation that had already ended
  var gh: GH                     // ghosts of D6
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Failed" or s == "Terminated"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  // total row lookup: "Absent" for an ordinal with no row (keeps TLC from evaluating a Map lookup outside its domain)
  pure def rowOf(rs: int -> str, k: int): str = if (rs.keys().contains(k)) rs.get(k) else "Absent"
  pure def stampOf(sn: int -> int, k: int): int = if (sn.keys().contains(k)) sn.get(k) else 0
  pure def firstOf(fm: int -> int, k: int): int = if (fm.keys().contains(k)) fm.get(k) else 0
  pure def maxOrdOf(ids: Set[int]): int = ids.fold(0, (m, k) => max2(m, k))
  pure def inScopeOrds(rs: int -> str, fl: int): Set[int] = rs.keys().filter(k => k >= fl)
  pure def newerThan(s: Set[int], k: int): int = s.filter(j => j > k).size()
  pure def ordsOf(s: Set[TermRec]): Set[int] = s.map(r => r.ord)
  pure def ofInc(s: Set[TermRec], i: int): Set[TermRec] = s.filter(r => r.inc == i)
  // keep the newest `ret` records of incarnation `i` (D3); other incarnations' records are not touched; the noEviction hazard keeps all
  pure def evict(s: Set[TermRec], i: int, ret: int, noEv: bool): Set[TermRec] =
    if (noEv) s else { val o = ordsOf(ofInc(s, i)); s.filter(r => r.inc != i or newerThan(o, r.ord) < ret) }
  // D10/D11 (ADR-0435, ADR-0437): what a reader sees of the record family is a function of the records it holds and the head's
  // incarnation identity: the newest `n` records whose `inc` is the head's. Deleting a record is local reclamation, never an input.
  pure def visRecs(s: Set[TermRec], i: int, n: int): Set[TermRec] = {
    val o = ordsOf(ofInc(s, i))
    ofInc(s, i).filter(r => newerThan(o, r.ord) < n)
  }
  // the previous rule (hazard visibleByOrdinal): the newest `n` records at or above the incarnation's first ordinal, whatever their `inc`
  pure def visRecsByOrd(s: Set[TermRec], fl: int, n: int): Set[TermRec] = {
    val a = s.filter(r => r.ord >= fl)
    val o = ordsOf(a)
    a.filter(r => newerThan(o, r.ord) < n)
  }
  // a tally cell is counted by the incarnation it is keyed by; no cell is ever reset
  pure def noCell: Cell = { ver: 0, count: 0, lastSeq: 0 }
  pure def cellOf(cs: int -> Cell, i: int): Cell = if (cs.keys().contains(i)) cs.get(i) else noCell
  pure def cellCnt(cs: int -> Cell, i: int): int = cellOf(cs, i).count
  // D8 pacing: is the allocation slot owed a cleanup action? A stuck Pending current owes EndLaunch; a Running current owes
  // StopAllocation under a stop or withdraw intent (head Declared) or while the head is Deleting. Decided from rows alone.
  pure def owedRow(rs: int -> str, fl: int, stk: Set[int], ph: str, it: str): bool = {
    val ins = inScopeOrds(rs, fl)
    val tp = maxOrdOf(ins)
    val stuckPending = rowOf(rs, tp) == "Pending" and stk.contains(tp) and ph != "Deleted"
    val runningOwedStop = rowOf(rs, tp) == "Running" and (ph == "Deleting" or (ph == "Declared" and it != "Run"))
    ins.size() > 0 and (stuckPending or runningOwedStop)
  }

  type EndRes = { recs: Set[TermRec], pend: Set[int] }
  // The store effect of ending ONE allocation's row for the first time. Atomic (D1): the record {inc of the row, ord} is appended
  // and the oldest records of that incarnation beyond the bound are deleted in the same mutation; an existing record at the key is
  // left unchanged. recordInSeparateStep: the record step is deferred (`pend`).
  pure def endRec(rc: Set[TermRec], pd: Set[int], ord: int, i: int, sep: bool, ret: int, noEv: bool): EndRes =
    if (sep) { recs: rc, pend: pd.union(Set(ord)) }
    else {
      recs: evict(rc.union(Set({ inc: i, ord: ord })), i, ret, noEv),
      pend: pd
    }
  // The deferred record step of the D1 hazard (the same append, as its own mutation)
  pure def appendNow(rc: Set[TermRec], pd: Set[int], ord: int, i: int, ret: int, noEv: bool): EndRes = {
    recs: evict(rc.union(Set({ inc: i, ord: ord })), i, ret, noEv),
    pend: pd.exclude(Set(ord))
  }
  pure def endMany(rc: Set[TermRec], pd: Set[int], ords: Set[int], sn: int -> int, sep: bool, ret: int, noEv: bool): EndRes =
    ords.fold({ recs: rc, pend: pd }, (acc, k) => endRec(acc.recs, acc.pend, k, stampOf(sn, k), sep, ret, noEv))

  action init = all {
    phase' = "Declared", inc' = 1, floor' = 0, intent' = "Run", rows' = Map(), recs' = Set(),
    cells' = Map(), refSeq' = 0,
    pend' = Set(), down' = false, crashes' = 0,
    stuck' = Set(), cleanReq' = Set(), held' = false, booted' = false, seen' = Map(),
    hiIssued' = 0, ended' = Set(), alloc' = Set(), dupRec' = false,
    gh' = { rtally: 0, lastRef: 0, cfirst: Map() },
    conf_step' = variant("init", ()),
  }

  // ONE evaluation of WorkloadLifecycle: hydrate held in-scope rows, the floor and the head intent, then either mint (persist the
  // View, dispatch the launch) or, over an allocation owed a cleanup (D8), mint nothing and emit the cleanup action unless its
  // backoff is running (`held`). mode: none = Pending first row; direct = the first row is a terminal Failed row (driver
  // rejection or fail-closed with no Pending row); c2 = control-plane crash after the View write and before the first row;
  // pending = the current is a Pending row whose dispatch returned Err (V-7: a Pending seen at hydration is never a launch still
  // in flight): no ordinal, EndLaunch emitted, in every phase and intent; stop = the current is a Running row owed a stop (head
  // Declared with a stop or withdraw intent, or Deleting): no ordinal, StopAllocation emitted. A held-back evaluation emits and
  // mints nothing (it is not a separate action: the action is simply not enabled while `held`). A placement the guest-network
  // pool refuses is the separate action `Refuse` (D6). Mints only when the head is Declared, the intent is Run, and no in-scope
  // row exists or the current (highest) row is terminal (the mintOverPending hazard also mints over a stuck Pending current);
  // other non-issuing evaluations are not modelled.
  action Evaluate(mode: str): bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    val curStuck = ins0.size() > 0 and rowOf(rows, top0) == "Pending" and stuck.contains(top0)
    val curRunOwed = ins0.size() > 0 and rowOf(rows, top0) == "Running" and (phase == "Deleting" or (phase == "Declared" and intent != "Run"))
    val isP = mode == "pending"
    val isS = mode == "stop"
    val isC = isP or isS
    val wants = ins0.size() == 0 or terminal(rowOf(rows, top0)) or (BUG8 and curStuck)
    val nxt = if (BUG2M) max2(floor, hiIssued + 1) else max2(floor, top0 + 1)
    val mkRow = mode == "none" or mode == "direct"
    val direct = mode == "direct"
    val er = endRec(recs, pend, nxt, inc, BUG1, RET, BUG3)
    all {
      not(down),
      if (isP) (curStuck and phase != "Deleted" and not(held) and not(cleanReq.contains(top0)))
      else if (isS) (curRunOwed and not(held) and not(cleanReq.contains(top0)))
      else (phase == "Declared" and intent == "Run" and wants and nxt <= MAXORD and (mode != "c2" or crashes < MAXC)),
      floor' = floor, phase' = phase, inc' = inc, intent' = intent,
      hiIssued' = if (BUG2M and not(isC)) max2(hiIssued, nxt) else hiIssued,
      down' = (mode == "c2"),
      crashes' = if (mode == "c2") crashes + 1 else crashes,
      rows' = if (mkRow) rows.put(nxt, if (direct) "Failed" else "Pending") else rows,
      alloc' = if (mkRow) alloc.union(Set(nxt)) else alloc,
      seen' = if (mkRow) seen.put(nxt, inc) else seen,
      ended' = if (direct) ended.union(Set(nxt)) else ended,
      recs' = if (direct) er.recs else recs,
      pend' = if (direct) er.pend else pend,
      dupRec' = (dupRec or (direct and ended.contains(nxt))),
      stuck' = stuck,
      cleanReq' = if (isC) cleanReq.union(Set(top0)) else cleanReq,
      held' = held, booted' = false,
      cells' = cells, refSeq' = refSeq, gh' = gh,
      conf_step' = if (REC) variant("Evaluate", { mode: mode }) else conf_step,
    }
  }

  // the operator's stop and withdraw, and the redeploy of a stopped workload: the head intent (environment). The View entry of an
  // allocation no longer owed a cleanup is dropped by the next evaluation before it is read; the model drops it here
  action SetIntent(i: str): bool = all {
    not(down),
    phase == "Declared",
    intent != i,
    intent' = i,
    held' = (held and owedRow(rows, floor, stuck, phase, i)),
    phase' = phase, inc' = inc, floor' = floor, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("SetIntent", { intent: i }) else conf_step,
  }

  // D6 (ADR-0436): one evaluation issues a placement the guest-network pool refuses. It writes NO allocation row, occurrence,
  // termination record or ordinal (the next issue reuses the ordinal), charges nothing, and in one mutation writes the writer
  // node's tally cell of the issuing incarnation: created at count 1, else count + 1, never reset, with the version and the
  // newest refusal's sequence id `lastSeq` (= the refused placement's fresh id). The refusalCountedAsTermination hazard also
  // appends a termination record and an ended allocation.
  action Refuse: bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    val nxt = max2(floor, top0 + 1)
    val sq = refSeq + 1
    val cnt = cellCnt(cells, inc) + 1
    val er = endRec(recs, pend, nxt, inc, false, RET, BUG3)
    all {
      not(down),
      phase == "Declared",
      intent == "Run",
      ins0.size() == 0 or terminal(rowOf(rows, top0)),
      nxt <= MAXORD,
      refSeq < MAXREF,
      cells' = cells.put(inc, { ver: sq, count: cnt, lastSeq: sq }),
      refSeq' = sq,
      gh' = { rtally: gh.rtally + 1, lastRef: sq, cfirst: if (BUG11) gh.cfirst.put(inc, first) else gh.cfirst },
      recs' = if (BUG6) er.recs else recs,
      ended' = if (BUG6) ended.union(Set(nxt)) else ended,
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, pend' = pend, down' = down, crashes' = crashes,
      hiIssued' = hiIssued, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen,
      conf_step' = if (REC) variant("Refuse", ()) else conf_step,
    }
  }

  // asynchronous launch outcome of a Pending row whose dispatch is in flight: Running, or Failed (driver rejection,
  // fail-closed); while the head is Deleting the launch is abandoned by lane supersession and the row ends Terminated
  action Launch(ord: int, ok: bool): bool = {
    val ns = if (phase == "Deleting") "Terminated" else if (ok) "Running" else "Failed"
    val ends = terminal(ns)
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    all {
      not(down),
      rows.keys().contains(ord),
      rowOf(rows, ord) == "Pending",
      not(stuck.contains(ord)),
      rows' = rows.put(ord, ns),
      ended' = if (ends) ended.union(Set(ord)) else ended,
      recs' = if (ends) er.recs else recs,
      pend' = if (ends) er.pend else pend,
      dupRec' = (dupRec or (ends and ended.contains(ord))),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, cells' = cells, refSeq' = refSeq, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("Launch", { ord: ord, ok: ok }) else conf_step,
    }
  }

  // D8 environment: after WriteFirstRow(Pending) the dispatch returns an error (any of the five write-failure sites of the
  // design is this one event: the row stays Pending, the dispatch has returned); the Pending row stands, nothing crashes
  action DispatchReturnsErr(ord: int): bool = all {
    not(down),
    rowOf(rows, ord) == "Pending",
    not(stuck.contains(ord)),
    stuck' = stuck.union(Set(ord)),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("DispatchReturnsErr", { ord: ord }) else conf_step,
  }

  // D8: the executor of the EndLaunch an evaluation emitted over a stuck Pending current (Overdrive's own action). It is the
  // only teardown or stop path for a stuck Pending. Success: Failed row and its record in one mutation, the allocation is no
  // longer owed (the View entry is dropped). Failure (environment, bounded by the fault budget): the row is unchanged, the
  // allocation is owed again and its backoff is running (`held`); an allocation no longer owed (the intent changed while the
  // action was in flight) holds no entry: the next evaluation drops it before reading it.
  action EndLaunch(ord: int, ok: bool): bool = {
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    all {
      not(down),
      cleanReq.contains(ord),
      rowOf(rows, ord) == "Pending",
      stuck.contains(ord),
      ok or crashes < MAXC,
      rows' = if (ok) rows.put(ord, "Failed") else rows,
      ended' = if (ok) ended.union(Set(ord)) else ended,
      recs' = if (ok) er.recs else recs,
      pend' = if (ok) er.pend else pend,
      dupRec' = (dupRec or (ok and ended.contains(ord))),
      crashes' = if (ok) crashes else crashes + 1,
      cleanReq' = cleanReq.exclude(Set(ord)),
      held' = (not(ok) and owedRow(rows, floor, stuck, phase, intent)),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, cells' = cells, refSeq' = refSeq, down' = down, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, booted' = false, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("EndLaunch", { ord: ord, ok: ok }) else conf_step,
    }
  }

  // D8 pacing: the executor of the StopAllocation an evaluation emitted over a Running current owed a stop (same outcome rule as
  // EndLaunch: success ends the row and its record in one mutation, failure leaves the row and sets `held`)
  action StopRunning(ord: int, ok: bool): bool = {
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    all {
      not(down),
      cleanReq.contains(ord),
      rowOf(rows, ord) == "Running",
      ok or crashes < MAXC,
      rows' = if (ok) rows.put(ord, "Terminated") else rows,
      ended' = if (ok) ended.union(Set(ord)) else ended,
      recs' = if (ok) er.recs else recs,
      pend' = if (ok) er.pend else pend,
      dupRec' = (dupRec or (ok and ended.contains(ord))),
      crashes' = if (ok) crashes else crashes + 1,
      cleanReq' = cleanReq.exclude(Set(ord)),
      held' = (not(ok) and owedRow(rows, floor, stuck, phase, intent)),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, cells' = cells, refSeq' = refSeq, down' = down, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, booted' = false, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("StopRunning", { ord: ord, ok: ok }) else conf_step,
    }
  }

  // D8 pacing: the backoff deadline falls due (Overdrive's own timer, fair): the next evaluation over the still-owed allocation
  // emits again. Never enabled under the backoffNeverElapses hazard.
  action BackoffElapses = all {
    held,
    not(BUG12),
    held' = false,
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("BackoffElapses", ()) else conf_step,
  }

  // a writer ends an allocation: src in exit (exit observer; needs Running), stop (StopAllocation: operator restart),
  // probe (probe kill through StopAllocation), reclaim (ReclaimAllocation). On a row that is already terminal
  // the write is terminal-to-terminal: it appends nothing (the loser of a race between two enabled writers).
  action EndBy(ord: int, src: str): bool = {
    val st0 = rowOf(rows, ord)
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    val rowsN = if (terminal(st0)) rows else rows.put(ord, "Terminated")
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(st0) or src != "exit" or st0 == "Running",
      rows' = rowsN,
      ended' = if (terminal(st0)) ended else ended.union(Set(ord)),
      recs' = if (terminal(st0)) recs else er.recs,
      pend' = if (terminal(st0)) pend else er.pend,
      dupRec' = (dupRec or (not(terminal(st0)) and ended.contains(ord))),
      cleanReq' = if (terminal(st0)) cleanReq else cleanReq.exclude(Set(ord)),
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent)),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, cells' = cells, refSeq' = refSeq, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, booted' = false, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("EndBy", { ord: ord, src: src }) else conf_step,
    }
  }

  // the reconciler's terminal-claim re-stamp (FinalizeFailed and the other terminal-to-terminal writers)
  action Restamp(ord: int): bool = all {
    not(down),
    rows.keys().contains(ord),
    terminal(rowOf(rows, ord)),
    rows' = rows.put(ord, "Terminated"),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("Restamp", { ord: ord }) else conf_step,
  }

  // D1 hazard only: the separate record step
  action AppendRec(ord: int): bool = {
    val er = appendNow(recs, pend, ord, stampOf(seen, ord), RET, BUG3)
    all {
      not(down),
      pend.contains(ord),
      recs' = er.recs, pend' = er.pend, dupRec' = dupRec,
      rows' = rows, phase' = phase, inc' = inc, floor' = floor, intent' = intent, cells' = cells, refSeq' = refSeq, down' = down, crashes' = crashes,
      hiIssued' = hiIssued, ended' = ended, alloc' = alloc,
      stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("AppendRec", { ord: ord }) else conf_step,
    }
  }

  // D4 hazard only (deleteBeforeTransaction, the previous order): the executor deletes the whole history while the head is still
  // Deleting; the head transaction follows (DeleteComplete), and a crash can fall between the two
  action RetireFirst = all {
    not(down),
    phase == "Deleting",
    recs.size() > 0 or cells.keys().size() > 0,
    recs' = Set(), cells' = Map(),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("RetireFirst", ()) else conf_step,
  }

  // control-plane crash at any point between two store mutations (finite budget). An emitted cleanup action that had not run is
  // lost; the View entry written before its dispatch survives, so an allocation still owed a cleanup is held back
  action Crash = all {
    not(down),
    crashes < MAXC,
    down' = true, crashes' = crashes + 1,
    cleanReq' = Set(),
    held' = ((held or cleanReq.size() > 0) and owedRow(rows, floor, stuck, phase, intent)),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("Crash", ()) else conf_step,
  }

  // restart: the boot step reclaims every termination record and tally cell below the head's incarnation (ReclaimHistory) before
  // anything else runs, then close_lost_launches ends every Pending row Terminated (each end is one store mutation with its
  // record); anything a hazard left in `pend` is lost with the process. It ends Pending rows only: a non-terminal row of a
  // vanished VM is ended by ReclaimAllocation (EndBy(.., "reclaim")).
  action Boot = {
    val pendingRows = rows.keys().filter(k => rowOf(rows, k) == "Pending")
    val recsB = recs.filter(r => r.inc >= inc)
    val er = endMany(recsB, Set(), pendingRows, seen, BUG1, RET, BUG3)
    val rowsN = rows.keys().mapBy(k => if (rowOf(rows, k) == "Pending") "Terminated" else rowOf(rows, k))
    all {
      down,
      down' = false,
      rows' = rowsN,
      cells' = cells.keys().filter(k => k >= inc).mapBy(k => cellOf(cells, k)),
      ended' = ended.union(pendingRows),
      recs' = er.recs, pend' = er.pend,
      dupRec' = (dupRec or pendingRows.exists(k => ended.contains(k))),
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent)),
      booted' = true,
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, refSeq' = refSeq, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc, stuck' = stuck, cleanReq' = cleanReq, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("Boot", ()) else conf_step,
    }
  }

  // the operator deletes the workload; MAXINC bounds the deletions of a run (an environment budget: the head's incarnation counter
  // advances at every completion, so the state space is finite only with a bound)
  action DeleteBegin = all {
    not(down),
    phase == "Declared",
    inc < MAXINC,
    phase' = "Deleting", inc' = inc,
    floor' = floor, intent' = intent, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }

  // physical history the head's incarnation has outlived: a termination record or tally cell whose `inc` is below the head's
  val staleHeld: bool = recs.exists(r => r.inc < inc) or cells.keys().exists(k => k < inc)

  // completion, the head transaction (D4, D11): enabled once every row has ended (EndingAllocations); it has no precondition on the
  // presence of records or cells. It raises the floor to 1 + the highest in-scope held ordinal (as before), advances the head's
  // incarnation identity and marks the head Deleted. It touches no record or cell: the finished incarnation's history is invisible
  // from this transaction on (every reader selects by the head's identity) and is reclaimed by ReclaimHistory, in a second store
  // mutation.
  action DeleteComplete = {
    val ins0 = inScopeOrds(rows, floor)
    all {
      not(down),
      phase == "Deleting",
      rows.keys().forall(k => terminal(rowOf(rows, k))),
      phase' = "Deleted",
      inc' = inc + 1,
      floor' = if (ins0.size() == 0) floor else max2(floor, maxOrdOf(ins0) + 1),
      ended' = Set(), alloc' = Set(), dupRec' = false, stuck' = Set(), cleanReq' = Set(), held' = false,
      gh' = { rtally: 0, lastRef: 0, cfirst: gh.cfirst },
      recs' = recs, cells' = cells, refSeq' = refSeq,
      intent' = intent, rows' = rows, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued, booted' = false, seen' = seen,
      conf_step' = if (REC) variant("DeleteComplete", ()) else conf_step,
    }
  }

  // completion, the reclaim (D4, ADR-0431): one idempotent store mutation that deletes exactly the records and cells below the
  // head's incarnation, nothing at or above it. Enabled while the process is up and such history exists. The executor runs it
  // right after the head transaction; when it fails, or a Crash falls between, Boot runs it
  action ReclaimHistory = all {
    not(down),
    staleHeld,
    recs' = recs.filter(r => r.inc >= inc),
    cells' = cells.keys().filter(k => k >= inc).mapBy(k => cellOf(cells, k)),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("ReclaimHistory", ()) else conf_step,
  }

  // a redeclared workload runs (the new deploy's intent)
  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared", inc' = inc, intent' = "Run",
    floor' = floor, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, cells' = cells, refSeq' = refSeq, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, cleanReq' = cleanReq, held' = held, booted' = false, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  // The step relation: every action production can take at HEAD (RetireFirst is the D4 hazard's only).
  action step = any {
    all { nondet mode = Set("none", "direct", "c2", "pending", "stop").oneOf(); Evaluate(mode) },
    all { nondet i = Set("Run", "Stopped", "Withdrawn").oneOf(); SetIntent(i) },
    Refuse,
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); Launch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); DispatchReturnsErr(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); EndLaunch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); StopRunning(ord, ok) },
    BackoffElapses,
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet src = Set("exit", "stop", "probe", "reclaim").oneOf(); EndBy(ord, src) },
    all { nondet ord = 1.to(MAXORD).oneOf(); Restamp(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); AppendRec(ord) },
    all { BUG4, RetireFirst },
    Crash, Boot, DeleteBegin, DeleteComplete, ReclaimHistory, Redeclare, Idle,
  }

  // ---- Overdrive's own actions, the only ones given fairness (liveness) --------------------------------------------
  // teardown of a launch in flight: the delete handler's lane supersession of a Pending row whose dispatch did not return an
  // error (inside its evaluation). A Running row is ended by StopAllocation through our tick (fEvalStop) and its executor
  // (fStopRunning), paced; a stuck Pending is ended by EndLaunch alone, in every phase and intent.
  action fTeardown = {
    nondet o = rows.keys().filter(k => rowOf(rows, k) == "Pending" and not(stuck.contains(k))).oneOf()
    all { phase == "Deleting", EndBy(o, "stop") }
  }
  action fComplete = DeleteComplete
  action fReclaim = ReclaimHistory
  action fBoot = Boot   // our process restart after a crash, which runs the reclaim
  // D8: our reconcile ticks over an allocation owed a cleanup, the executors of the actions they emit (the success outcome; a
  // failure is the environment's, bounded by the fault budget), and the pacing deadline (our own timer)
  action fEvalPending = Evaluate("pending")
  action fEvalStop = Evaluate("stop")
  action fEndLaunch = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Pending").oneOf()
    EndLaunch(o, true)
  }
  action fStopRunning = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Running").oneOf()
    StopRunning(o, true)
  }
  action fBackoff = BackoffElapses

  // ------------------------------------------------------------------ derived count (D2) and invariants
  val first: int = max2(floor, 1)
  val ins: Set[int] = inScopeOrds(rows, floor)
  val top: int = maxOrdOf(ins)
  // D10/D11 (ADR-0435, ADR-0437): the visible records are the newest RET records of the head's incarnation, selected from the
  // physical set by the head's identity (a record or cell of a finished incarnation that is not yet reclaimed is invisible).
  // The hazards replace the reader: visibleFromPhysical reads the physical set, visibleByOrdinal selects by ordinal.
  val wvisR: Set[TermRec] = if (BUG11) visRecsByOrd(recs, first, RET) else if (BUG10) recs else visRecs(recs, inc, RET)
  val wvis: Set[int] = ordsOf(wvisR)
  // the ordinals of the head's incarnation that the writer holds
  val recOrds: Set[int] = ordsOf(ofInc(recs, inc))
  // the incarnations whose tally cell the reader counts: the head's (visibleByOrdinal: every cell written under the same first
  // ordinal; visibleFromPhysical: every cell)
  val visCells: Set[int] =
    if (BUG11) cells.keys().filter(k => firstOf(gh.cfirst, k) == first) else if (BUG10) cells.keys() else Set(inc)
  // D2 (ADR-0428): from the floor and the newest visible record: 0 with no visible record, else newest - first + 1
  val newest: int = maxOrdOf(wvis)
  val termCnt: int = if (wvis.size() == 0) 0 else newest - first + 1
  // restarts: the latest in-scope row's ordinal minus first (V-1: the allocations are first..latest); 0 with no in-scope row;
  // read from the row, no record; defined only while Declared
  val restartCnt: int = if (ins.size() == 0) 0 else top - first
  // D6: the refusal count the reader shows, and the cause (the newest refusal's sequence) the head's incarnation's cell holds
  val refCnt: int = visCells.fold(0, (a, k) => a + cellCnt(cells, k))
  val lastRefShown: int = cellOf(cells, inc).lastSeq
  // ghost truth
  val tally: int = ended.size()
  val laterAlloc: Set[int] = ended.filter(k => alloc.exists(j => j > k))
  // the history of the current incarnation is observable: while the head is Declared or Deleting
  val histLive: bool = phase != "Deleted"
  // D8: the current allocation is a Pending row whose dispatch returned Err
  val curStuckPending: bool = ins.size() > 0 and rowOf(rows, top) == "Pending" and stuck.contains(top)

  // D2 (ADR-0428): the derived count equals the ghost tally of ended allocations of the incarnation, while Declared and
  // while Deleting (no action deletes while Deleting; the reclaim runs only after the head transaction)
  val ExactCount: bool = not(histLive) or termCnt == tally
  val ExactRestarts: bool = phase != "Declared" or restartCnt == laterAlloc.size()
  // D1 (ADR-0427): every ended allocation has a record or is older than the retained window (counted by ExactCount)
  val NoHiddenTermination: bool = not(histLive) or ended.forall(k => recOrds.contains(k) or newerThan(recOrds, k) >= RET)
  // D3 (ADR-0430): the retained records are the newest min(RET, tally) ended allocations
  val WindowIsNewest: bool = not(histLive) or recOrds == ended.filter(k => newerThan(ended, k) < RET)
  // D3: at most RET records are retained per incarnation (a finished incarnation's records may outlive it until reclaimed)
  val Bounded: bool = 1.to(MAXINC).forall(i => ofInc(recs, i).size() <= RET)
  // D1: an allocation yields at most one record, whatever the writers and re-stamps
  val OneRecordPerAllocation: bool = not(dupRec)
  // D1: a terminal in-scope row exists only with its record (or beyond the window), and a record only for an ended allocation
  val RecordIffEnded: bool =
    not(histLive) or and {
      ins.forall(k => not(terminal(rowOf(rows, k))) or recOrds.contains(k) or newerThan(recOrds, k) >= RET),
      recOrds.forall(k => ended.contains(k)),
    }
  // D2's dependencies on the mint of random-allocation-identity, checked against the faithful mint:
  // the allocations of an incarnation are the ordinals first..highest, no gap
  val DenseOrdinals: bool = alloc.size() == 0 or alloc == first.to(maxOrdOf(alloc))
  // and every allocation below the highest has ended (D8 closes the Pending-current path to this, and holds while `held`)
  val LowerAllocationsEnded: bool = alloc.forall(k => k == maxOrdOf(alloc) or ended.contains(k))
  // D4 (ADR-0431), D10, D11: every record and cell has an `inc` at or below the head's and none above; a Deleted head shows no
  // record or cell of its own identity; what a reader sees is the head's incarnation only (a finished incarnation's physical
  // history, until reclaimed, is invisible)
  val IncarnationScoped: bool =
    and {
      recs.forall(r => r.inc <= inc),
      cells.keys().forall(k => k <= inc),
      phase != "Deleted" or (ofInc(recs, inc).size() == 0 and not(cells.keys().contains(inc))),
      wvisR.forall(r => r.inc == inc),
      visCells.forall(k => k == inc),
    }
  // D6 (ADR-0436): the refusal count (the tally cell of the head's incarnation) equals the ghost tally of refused placements of
  // the incarnation, while Declared and while Deleting
  val ExactRefusals: bool = not(histLive) or refCnt == gh.rtally
  // D6: the cause shown (the cell's newest refusal) is the newest refusal of the incarnation
  val LastRefusalIsNewest: bool = not(histLive) or lastRefShown == gh.lastRef
  // D6: a refusal is outside the terminations: no termination record, ended allocation or ordinal comes from one
  // (an ended allocation is a created allocation; a record exists only for an ended allocation; the ordinals stay dense)
  val RefusalsOutsideTerminations: bool =
    and {
      ended.forall(k => alloc.contains(k)),
      not(histLive) or recOrds.forall(k => ended.contains(k)),
      DenseOrdinals,
    }
  // D4 (ADR-0431): immediately after Boot no record or cell is below the head's identity
  val StaleReclaimedAfterBoot: bool = not(booted) or not(staleHeld)
  // D8 pacing (ADR-0433): the cleanup retry memory is held back only while the allocation is still owed a cleanup
  val HeldOnlyWhileOwed: bool = not(held) or owedRow(rows, floor, stuck, phase, intent)

  val Safety: bool = and {
    ExactCount, ExactRestarts, NoHiddenTermination, WindowIsNewest, Bounded, OneRecordPerAllocation,
    RecordIffEnded, DenseOrdinals, LowerAllocationsEnded, IncarnationScoped,
    ExactRefusals, LastRefusalIsNewest, RefusalsOutsideTerminations,
    StaleReclaimedAfterBoot, HeldOnlyWhileOwed,
  }

  val allVars = (phase, inc, floor, intent, rows, recs, cells, refSeq, pend, down, crashes, stuck, cleanReq, held, booted, seen, hiIssued, ended, alloc, dupRec, gh, conf_step)

  // D8, D4: a deletion eventually completes (the head transaction), with fairness only on Overdrive's own actions: the teardown
  // of launches in flight, our tick over a stuck Pending or a Running row owed a stop and the executors of the actions it emits,
  // the pacing timer, the head transaction and boot. Executor failures and crashes are the environment's (finite budget).
  temporal FairDelete = and {
    weakFair(fTeardown, allVars), weakFair(fComplete, allVars), weakFair(fBoot, allVars),
    weakFair(fEvalPending, allVars), weakFair(fEndLaunch, allVars),
    weakFair(fEvalStop, allVars), weakFair(fStopRunning, allVars), weakFair(fBackoff, allVars),
  }
  // D8: our reconcile tick over a stuck Pending current, the executor of its EndLaunch, the pacing timer and boot; nothing else.
  // The teardown is NOT fair here: a stuck Pending is ended by EndLaunch alone, in every phase and intent.
  temporal FairPending = and {
    weakFair(fBoot, allVars), weakFair(fEvalPending, allVars), weakFair(fEndLaunch, allVars), weakFair(fBackoff, allVars),
  }
  // D4: the reclaim and boot (the process restart that runs it); nothing else
  temporal FairReclaim = and { weakFair(fReclaim, allVars), weakFair(fBoot, allVars) }
  temporal L_DELETE_COMPLETES = FairDelete.implies(always((phase == "Deleting").implies(eventually(phase == "Deleted"))))
  temporal L_PENDING_ENDED = FairPending.implies(always(curStuckPending.implies(eventually(not(curStuckPending)))))
  // D4: stale history (a finished incarnation's records and cells) is eventually absent, under a finite crash budget
  temporal L_STALE_RECLAIMED = FairReclaim.implies(always(staleHeld.implies(eventually(not(staleHeld)))))

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // D3: a crash loop beyond the window keeps the newest RET records and the exact count
  run CrashLoopBeyondWindowKeepsCount = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true)).then(EndBy(2, "exit"))
    .expect(recOrds == Set(1, 2) and termCnt == 2)
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .then(Evaluate("none")).then(Launch(4, true)).then(EndBy(4, "exit"))
    .expect(recOrds == Set(3, 4) and termCnt == 4 and restartCnt == 3 and tally == 4 and Safety)

  // D1/D2: a launch rejected with no Pending row is one termination; the retry that runs shows one restart
  run FailedLaunchThenRetryCounted = init
    .then(Evaluate("direct"))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recOrds == Set(1) and termCnt == 1 and restartCnt == 1 and tally == 1 and Safety)

  // D1: a Pending launch abandoned by a control-plane crash is closed at boot and recorded
  run BootAbandonedLaunchRecorded = init
    .then(Evaluate("none")).then(Crash).then(Boot)
    .expect(rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(recOrds == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)

  // D1: the three non-exit sources (operator restart through StopAllocation, platform reclamation through ReclaimAllocation,
  // a probe kill through StopAllocation) each end one allocation with exactly one record; the successor is a later ordinal
  run NonExitSourcesRecorded = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "stop"))
    .expect(recOrds == Set(1) and termCnt == 1 and restartCnt == 0)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(rowOf(rows, 2) == "Running" and recOrds == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)
    .then(EndBy(2, "reclaim"))
    .expect(recOrds == Set(1, 2) and termCnt == 2 and tally == 2 and not(dupRec))
    .then(Evaluate("none")).then(Launch(3, true))
    .expect(recOrds == Set(1, 2) and termCnt == 2 and restartCnt == 2 and Safety)
    .then(EndBy(3, "probe"))
    .expect(recOrds == Set(2, 3) and termCnt == 3 and tally == 3 and restartCnt == 2 and not(dupRec) and Safety)

  // D1: a terminal-to-terminal re-stamp appends no record and does not change the count
  run RestampAddsNoRecord = init
    .then(Evaluate("none")).then(Launch(1, false))
    .expect(recOrds == Set(1) and not(dupRec) and termCnt == 1)
    .then(Restamp(1))
    .expect(recOrds == Set(1) and not(dupRec) and termCnt == 1 and restartCnt == 0 and Safety)

  // D1: two writers race to end one allocation (both enabled while the row is Running); exactly one record
  run RaceExitVsStopOneRecord = init
    .then(Evaluate("none")).then(Launch(1, true))
    .then(EndBy(1, "stop")).then(EndBy(1, "exit"))
    .expect(recOrds == Set(1) and not(dupRec) and termCnt == 1 and tally == 1 and Safety)

  // D1/D2: a crash after the View write and before the first row leaves no row, no record and no count; the retry takes the
  // same ordinal
  run CrashBeforeFirstRowNoPhantom = init
    .then(Evaluate("c2"))
    .expect(down and not(rows.keys().contains(1)) and recOrds == Set() and termCnt == 0)
    .then(Boot)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 1) == "Pending" and termCnt == 0 and DenseOrdinals and Safety)
    .then(Launch(1, false))
    .expect(recOrds == Set(1) and termCnt == 1 and Safety)

  // D4, D11: completion is two mutations. The head transaction advances the identity and raises the floor and touches no record:
  // the finished incarnation's records are still on disk and invisible (the count is 0 for the new identity); the reclaim then
  // deletes them. The redeclared workload starts at zero above the floor.
  run DeleteRedeployResetsHistory = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, false))
    .expect(recOrds == Set(1, 2) and termCnt == 2)
    .then(DeleteBegin)
    .expect(recOrds == Set(1, 2) and phase == "Deleting" and inc == 1 and termCnt == 2 and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set({ inc: 1, ord: 1 }, { inc: 1, ord: 2 }) and staleHeld and floor == 3 and inc == 2
            and termCnt == 0 and Safety)
    .then(ReclaimHistory)
    .expect(phase == "Deleted" and recs == Set() and cells == Map() and not(staleHeld) and Safety)
    .then(Redeclare)
    .expect(phase == "Declared" and termCnt == 0 and recs == Set() and Safety)
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .expect(rowOf(rows, 3) == "Terminated" and recOrds == Set(3) and termCnt == 1 and tally == 1 and Safety)

  // D4, D11: a crash falls between the head transaction and the reclaim. The finished incarnation's records and cell stay on
  // disk, invisible; boot reclaims them before anything else runs; the redeclared workload shows counts 0 and holds no record or
  // cell below its identity.
  run CrashBetweenCompletionTransactionAndReclaim = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Refuse)
    .expect(termCnt == 1 and refCnt == 1)
    .then(DeleteBegin).then(DeleteComplete)
    .expect(phase == "Deleted" and inc == 2 and recs == Set({ inc: 1, ord: 1 }) and cells.keys() == Set(1)
            and termCnt == 0 and refCnt == 0 and staleHeld and Safety)
    .then(Crash)
    .expect(down and staleHeld and Safety)
    .then(Boot)
    .expect(not(down) and recs == Set() and cells == Map() and not(staleHeld) and StaleReclaimedAfterBoot and Safety)
    .then(Redeclare)
    .expect(phase == "Declared" and inc == 2 and termCnt == 0 and refCnt == 0 and lastRefShown == 0 and recs == Set() and Safety)

  // D8: the dispatch returns Err with the Pending row standing; the next evaluation mints nothing and ends the launch
  // (Failed with its record) before the successor is minted
  run DispatchErrAfterPendingEndedBeforeSuccessor = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1))
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 1) == "Pending" and not(rows.keys().contains(2)) and recOrds == Set() and cleanReq == Set(1) and Safety)
    .then(EndLaunch(1, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and restartCnt == 0 and not(held) and Safety)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 2) == "Pending" and LowerAllocationsEnded and DenseOrdinals and termCnt == 1 and restartCnt == 1 and Safety)

  // D8: a stuck Pending is ended by EndLaunch whatever the head intent and phase: while the intent is Stopped (no successor is
  // minted, and the tick still ends it), then, in the same incarnation, while the workload is Deleting (the teardown does not
  // end it; EndLaunch does, then the deletion completes: the head transaction, then the reclaim of the history)
  run StuckPendingEndedWhileStoppedAndDeleting = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1))
    .then(SetIntent("Stopped"))
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 1) == "Pending" and intent == "Stopped" and not(rows.keys().contains(2)) and recOrds == Set() and Safety)
    .then(EndLaunch(1, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and not(curStuckPending) and Safety)
    .then(SetIntent("Run"))
    .then(Evaluate("none")).then(DispatchReturnsErr(2))
    .then(DeleteBegin)
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 2) == "Pending" and phase == "Deleting" and curStuckPending and Safety)
    .then(EndLaunch(2, true))
    .expect(rowOf(rows, 2) == "Failed" and recOrds == Set(1, 2) and not(curStuckPending) and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set({ inc: 1, ord: 1 }, { inc: 1, ord: 2 }) and floor == 3 and inc == 2 and Safety)
    .then(ReclaimHistory)
    .expect(phase == "Deleted" and recs == Set() and not(staleHeld) and Safety)

  // D6: a refused placement is counted on its own cell and its newest cause is shown (the cell's newest sequence), writes no row
  // and consumes no ordinal, and the count of terminations and restarts do not move; the finished incarnation's cell is invisible
  // from the head transaction on and reclaimed after it
  run RefusalRecordedNotCounted = init
    .then(Refuse)
    .expect(refCnt == 1 and lastRefShown == 1 and rows.keys().size() == 0 and alloc == Set() and recs == Set()
            and termCnt == 0 and restartCnt == 0 and Safety)
    .then(Refuse)
    .expect(refCnt == 2 and lastRefShown == 2 and gh.rtally == 2 and gh.lastRef == 2 and rows.keys().size() == 0 and termCnt == 0 and Safety)
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(alloc == Set(1, 2) and DenseOrdinals and termCnt == 1 and restartCnt == 1 and refCnt == 2 and lastRefShown == 2 and Safety)
    .then(EndBy(2, "stop"))
    .then(DeleteBegin)
    .expect(refCnt == 2 and lastRefShown == 2 and phase == "Deleting" and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and refCnt == 0 and cells.keys() == Set(1) and staleHeld and Safety)
    .then(ReclaimHistory)
    .expect(not(staleHeld) and cells == Map() and recs == Set() and Safety)
    .then(Redeclare)
    .expect(refCnt == 0 and lastRefShown == 0 and termCnt == 0 and Safety)

  // D8 pacing (ADR-0433): a persistent cleanup failure is paced. The cleanup of a stuck Pending launch fails twice with the
  // deadline falling due between, then succeeds; the successor exists only after the row ended. The same for a Running row owed a
  // stop under a stop intent. While the retry memory is held, no evaluation emits and none mints.
  run PersistentCleanupFailurePaced = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1))
    .then(Evaluate("pending"))
    .expect(cleanReq == Set(1) and not(held) and rowOf(rows, 1) == "Pending")
    .then(EndLaunch(1, false))
    .expect(rowOf(rows, 1) == "Pending" and held and cleanReq == Set() and not(rows.keys().contains(2)) and recOrds == Set()
            and HeldOnlyWhileOwed and LowerAllocationsEnded and Safety)
    .then(BackoffElapses)
    .expect(not(held) and rowOf(rows, 1) == "Pending")
    .then(Evaluate("pending")).then(EndLaunch(1, false))
    .expect(rowOf(rows, 1) == "Pending" and held and not(rows.keys().contains(2)) and recOrds == Set() and Safety)
    .then(BackoffElapses)
    .then(Evaluate("pending")).then(EndLaunch(1, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and not(held) and cleanReq == Set() and not(rows.keys().contains(2)) and Safety)
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(rowOf(rows, 2) == "Running" and termCnt == 1 and restartCnt == 1 and DenseOrdinals and LowerAllocationsEnded and Safety)
    .then(SetIntent("Stopped"))
    .then(Evaluate("stop"))
    .expect(cleanReq == Set(2) and not(held) and rowOf(rows, 2) == "Running")
    .then(StopRunning(2, false))
    .expect(rowOf(rows, 2) == "Running" and held and cleanReq == Set() and recOrds == Set(1) and HeldOnlyWhileOwed and Safety)
    .then(BackoffElapses)
    .then(Evaluate("stop")).then(StopRunning(2, false))
    .expect(rowOf(rows, 2) == "Running" and held and recOrds == Set(1) and Safety)
    .then(BackoffElapses)
    .then(Evaluate("stop")).then(StopRunning(2, true))
    .expect(rowOf(rows, 2) == "Terminated" and recOrds == Set(1, 2) and termCnt == 2 and not(held) and cleanReq == Set() and Safety)
    .then(SetIntent("Run"))
    .then(Evaluate("none"))
    .expect(rowOf(rows, 3) == "Pending" and LowerAllocationsEnded and DenseOrdinals and termCnt == 2 and restartCnt == 2 and Safety)
}

// main instance: the accepted rules at the smallest bound that covers every scenario (README, "Bounds"): RET = 1 so the window is
// exceeded by two ended allocations, a third ordinal follows a redeploy (MAXORD = 3), one fault (a crash or a cleanup failure),
// two refused placements, two deletions (MAXINC = 3)
module th_main {
  import termination_history(OFF = Set(), REC = false, RET = 1, MAXORD = 3, MAXC = 1, MAXREF = 2, MAXINC = 3).* from "./termination_history"
}
// liveness instance: a smaller bound keeps the temporal checks tractable
module th_live {
  import termination_history(OFF = Set(), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 1, MAXINC = 2).* from "./termination_history"
}
// conformance main: records conf_step; the named runs execute here (MAXC = 4: the pacing run fails a cleanup four times)
module th_conf_main {
  import termination_history(OFF = Set(), REC = true, RET = 2, MAXORD = 5, MAXC = 4, MAXREF = 2, MAXINC = 3).* from "./termination_history"
}
