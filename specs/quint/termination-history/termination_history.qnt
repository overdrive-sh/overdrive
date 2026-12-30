// -*- mode: Bluespec; -*-
/**
 * Termination history (feature `restart-history-across-replacement`), PROPOSED design D1-D4, D6, D8-D11
 * (ADR-0427 record appended in the row's own mutation, ADR-0428 count derived from ordinals, ADR-0430 newest-N
 * retention, ADR-0431 history deleted by workload deletion's completion, ADR-0433 outstanding launch, ADR-0434 late write over a
 * retired row, ADR-0435 visibility is a function of the record set and the head's incarnation identity, ADR-0436 placement
 * refusals, ADR-0437 the incarnation identity). README.md states the abstraction and the execution model.
 *
 * One workload. The mint and the incarnation floor are restated at the abstraction of
 * specs/quint/random-allocation-identity (ordinal = max(floor, 1 + highest held in-scope ordinal), issue only when no
 * in-scope row exists or the current (highest) row is terminal); allocation ids and nonces are left out, their
 * uniqueness is that spec's invariant and an allocation here is its ordinal.
 *
 * Identity (D11): the head carries a counter `inc`, advanced by DeleteComplete and never reset. Every row is stamped with the
 * head's `inc` when its ordinal is issued (`seen`, the stamp each ordinal's row received); a termination record is {inc, ord}
 * (inc copied from its row); a refusal record is {inc, seq}; the tally is a cell per `inc`, never reset.
 *
 * Store: held rows (ordinal -> Pending | Running | Failed | Terminated, absent = no row), the retained termination
 * records, the placement-refusal family `rf` (records keyed by the refused placement's unique sequence id, and the writer node's
 * tally cell per incarnation). One atomic store mutation = one action that writes a row; the record append and the eviction are
 * in the SAME action (D1, D3). Ghosts (model-only, never projected): `ended`, `alloc`, `dupRec`, `hiIssued`, `pend`, `seen`,
 * `gh` (every record ever created, every refusal ever made, the true refusal tally of the incarnation).
 *
 * Second replica (D10, ADR-0435): `rp` is a peer's physical copy of the writer's families. The environment delivers
 * inserts, deletes and cells in any order and re-delivers older copies, of any incarnation (no fairness on it). What a reader
 * sees is a pure function of the records it holds and the head's incarnation identity (`visRecs`, `visRefs`, `cellCnt`); the
 * writer reads the same function.
 *
 * OFF names the rules switched off (hazards), one per decision:
 *   recordInSeparateStep       D1:  the record is a second store step after the terminal row (`pend` holds ordinals whose
 *                                   record step has not run; a crash loses them)
 *   mintSkips                  D2:  the mint takes the next ordinal from a counter of every ordinal issued, so an issue
 *                                   that never yields a row leaves a gap
 *   noEviction                 D3:  the write does not evict beyond the bound
 *   completionLeavesHistory    D4:  DeleteComplete does not delete the records, refusal records and cells
 *   refusalCountedAsTermination D6: a refusal appends a termination record and an ended allocation
 *   mintOverPending            D8:  the mint ignores a non-terminal Pending current (the outstanding launch)
 *   lateWriteCreates           D9:  a terminal write over an absent (retired) row recreates the row and appends a record
 *   visibleFromPhysical        D10: a replica reads the physical record set (no identity, no newest-N cut)
 *   visibleByOrdinal           D11: a replica selects records and refusals by ord >= first and cells by their first ordinal
 *                                   instead of the head's incarnation identity (the previous rule)
 */
module th_conf {
  // the writer's (or a replica's) copy of the tally of one incarnation: the writer node's count and the version (the sequence id
  // of its last write), merged last-write-wins by version per incarnation
  type Cell = { ver: int, count: int }
  type TermRec = { inc: int, ord: int }
  type RefRec = { inc: int, seq: int }
  // what the refusal with sequence id `seq` wrote: its incarnation and the cell count after it. `ord` and `first` are the inputs
  // of the previous rule (the visibleByOrdinal hazard reads them) and are 0 outside that hazard
  type Hist = { seq: int, inc: int, count: int, ord: int, first: int }
  // the writer's placement-refusal family: records (newest RETREF of an incarnation kept), the sequence counter (a refused
  // placement's unique id), and the writer node's tally cell of each incarnation
  type RF = { refs: Set[RefRec], seq: int, cells: int -> Cell }
  // a peer's physical copy of the writer's families
  type RP = { recs: Set[TermRec], refs: Set[RefRec], cells: int -> Cell }
  // ghosts: every termination record ever created, every refusal ever made (seq -> its record and cell value), the true tally
  type GH = { rec: Set[TermRec], hist: int -> Hist, rtally: int }

  type ConfStep =
    | init
    | Evaluate({ mode: str })
    | SetIntent({ intent: str })
    | Refuse
    | Launch({ ord: int, ok: bool })
    | DispatchReturnsErr({ ord: int })
    | EndLaunch({ ord: int })
    | LateSupersede({ ord: int })
    | EndBy({ ord: int, src: str })
    | Restamp({ ord: int })
    | Retire({ ord: int })
    | AppendRec({ ord: int })
    | GossipRec({ inc: int, ord: int })
    | GossipRecDel({ inc: int, ord: int })
    | GossipRef({ seq: int })
    | GossipCell({ seq: int })
    | Crash
    | Boot
    | DeleteBegin
    | DeleteComplete
    | Redeclare
    | Idle
}

module termination_history {
  import th_conf.ConfStep from "./termination_history"
  import th_conf.Cell from "./termination_history"
  import th_conf.TermRec from "./termination_history"
  import th_conf.RefRec from "./termination_history"
  import th_conf.Hist from "./termination_history"
  import th_conf.RF from "./termination_history"
  import th_conf.RP from "./termination_history"
  import th_conf.GH from "./termination_history"

  const OFF: Set[str]
  const REC: bool
  const RET: int       // TERMINATION_RECORDS_PER_WORKLOAD (production 10); the logic does not depend on the constant
  const RETREF: int    // PLACEMENT_REFUSALS_PER_WORKLOAD (production 10); small as RET
  const MAXORD: int    // at most this many ordinals ever (ordinals 1..MAXORD)
  const MAXC: int      // finite fault budget: control-plane crashes per run (environment assumption, README)
  const MAXREF: int    // finite environment budget: refused placements per run (environment assumption, README)
  const MAXINC: int    // finite environment budget: the head's incarnation counter reaches at most MAXINC (MAXINC - 1 deletions per run)
  const RETIRE: bool   // terminal-alloc-retirement actions (Retire, LateSupersede) are in the step relation (D9)
  const GOSSIP: bool   // the second replica's delivery actions are in the step relation (D10)
  const TRACK: bool    // the replica's ghosts (every record and refusal ever made) are maintained; a main with GOSSIP needs it, and so do the replica runs

  val BUG1: bool = OFF.contains("recordInSeparateStep")
  val BUG2M: bool = OFF.contains("mintSkips")
  val BUG3: bool = OFF.contains("noEviction")
  val BUG4: bool = OFF.contains("completionLeavesHistory")
  val BUG6: bool = OFF.contains("refusalCountedAsTermination")
  val BUG8: bool = OFF.contains("mintOverPending")
  val BUG9: bool = OFF.contains("lateWriteCreates")
  val BUG10: bool = OFF.contains("visibleFromPhysical")
  val BUG11: bool = OFF.contains("visibleByOrdinal")

  var phase: str                 // head: Declared | Deleting | Deleted
  var inc: int                   // head: the incarnation identity counter (D11); advanced by DeleteComplete, never reset
  var floor: int                 // incarnation ordinal floor (random-allocation-identity D4); 0 owns every ordinal
  var intent: str                // head intent while Declared: Run | Stopped | Withdrawn (the operator's stop and withdraw)
  var rows: int -> str           // held allocation rows by ordinal
  var recs: Set[TermRec]             // retained termination records {inc, ord} (the PHYSICAL set on this single node)
  var rf: RF                     // D6: the placement-refusal family
  var pend: Set[int]             // D1 hazard only: terminal rows whose record step has not run
  var down: bool                 // the process crashed and has not rebooted
  var crashes: int               // crashes so far (fault budget)
  var stuck: Set[int]            // D8 environment: Pending rows whose dispatch returned Err (the row stands, no launch follows)
  var endReq: Set[int]           // D8: EndLaunch actions emitted by an evaluation over a stuck Pending current, not yet executed
  var seen: int -> int           // the incarnation stamp of the row each ordinal last held (D11); a late writer read one of them; never reset
  var hiIssued: int              // highest ordinal ever issued, rowed or not (used only by the mintSkips hazard)
  var ended: Set[int]            // ghost: allocations of the incarnation that ended: the tally the count must equal
  var alloc: Set[int]            // ghost: allocations created in the incarnation
  var dupRec: bool               // ghost: a record was created for an allocation that had already ended
  var rp: RP                     // D10: a peer's physical copy of the record family (delivery is the environment's)
  var gh: GH                     // ghosts of D6 and D10
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Failed" or s == "Terminated"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  // total row lookup: "Absent" for an ordinal with no row (keeps TLC from evaluating a Map lookup outside its domain)
  pure def rowOf(rs: int -> str, k: int): str = if (rs.keys().contains(k)) rs.get(k) else "Absent"
  pure def histOf(h: int -> Hist, k: int): Hist = if (h.keys().contains(k)) h.get(k) else { seq: 0, inc: 0, count: 0, ord: 0, first: 0 }
  pure def stampOf(sn: int -> int, k: int): int = if (sn.keys().contains(k)) sn.get(k) else 0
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
  // refusal records ordered by their unique, monotone sequence id (the order of (refused_at, alloc_id))
  pure def newerRef(s: Set[RefRec], r: RefRec): int = s.filter(x => x.seq > r.seq).size()
  pure def refsOfInc(s: Set[RefRec], i: int): Set[RefRec] = s.filter(x => x.inc == i)
  pure def evictRefs(s: Set[RefRec], i: int, n: int): Set[RefRec] = {
    val a = refsOfInc(s, i)
    s.filter(x => x.inc != i or newerRef(a, x) < n)
  }
  pure def visRefs(s: Set[RefRec], i: int, n: int): Set[RefRec] = {
    val a = refsOfInc(s, i)
    a.filter(x => newerRef(a, x) < n)
  }
  // the previous rule (hazard visibleByOrdinal): the refusal's ordinal (a ghost input of the hazard) at or above `first`
  pure def visRefsByOrd(s: Set[RefRec], h: int -> Hist, fl: int, n: int): Set[RefRec] = {
    val a = s.filter(x => histOf(h, x.seq).ord >= fl)
    a.filter(x => newerRef(a, x) < n)
  }
  // a tally cell is counted by the incarnation it is keyed by; no cell is ever reset
  pure def noCell: Cell = { ver: 0, count: 0 }
  pure def cellOf(cs: int -> Cell, i: int): Cell = if (cs.keys().contains(i)) cs.get(i) else noCell
  pure def cellCnt(cs: int -> Cell, i: int): int = cellOf(cs, i).count
  // the ghost of every record ever created, maintained only when TRACK (it is a function of the history and costs states otherwise)
  pure def withRec(g: GH, s: Set[TermRec], track: bool): GH = if (track) { ...g, rec: g.rec.union(s) } else g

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
    rf' = { refs: Set(), seq: 0, cells: Map() },
    pend' = Set(), down' = false, crashes' = 0,
    stuck' = Set(), endReq' = Set(), seen' = Map(),
    hiIssued' = 0, ended' = Set(), alloc' = Set(), dupRec' = false,
    rp' = { recs: Set(), refs: Set(), cells: Map() },
    gh' = { rec: Set(), hist: Map(), rtally: 0 },
    conf_step' = variant("init", ()),
  }

  // ONE evaluation of WorkloadLifecycle: hydrate held in-scope rows, the floor and the head intent, then either mint (persist the
  // View, dispatch the launch) or, over a stuck Pending current, mint nothing and emit EndLaunch (D8, in every phase and intent).
  // mode: none = Pending first row; direct = the first row is a terminal Failed row (driver rejection or fail-closed
  // with no Pending row); c2 = control-plane crash after the View write and before the first row; pending = the current is a
  // Pending row whose dispatch returned Err (V-7: a Pending seen at hydration is never a launch still in flight): no ordinal,
  // EndLaunch emitted. A placement the guest-network pool refuses is the separate action `Refuse` (D6).
  // Mints only when the head is Declared, the intent is Run, and no in-scope row exists or the current (highest) row is terminal
  // (the mintOverPending hazard also mints over a stuck Pending current); other non-issuing evaluations are not modelled.
  action Evaluate(mode: str): bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    val curStuck = ins0.size() > 0 and rowOf(rows, top0) == "Pending" and stuck.contains(top0)
    val isP = mode == "pending"
    val wants = ins0.size() == 0 or terminal(rowOf(rows, top0)) or (BUG8 and curStuck)
    val nxt = if (BUG2M) max2(floor, hiIssued + 1) else max2(floor, top0 + 1)
    val mkRow = mode == "none" or mode == "direct"
    val direct = mode == "direct"
    val er = endRec(recs, pend, nxt, inc, BUG1, RET, BUG3)
    all {
      not(down),
      if (isP) (curStuck and phase != "Deleted")
      else (phase == "Declared" and intent == "Run" and wants and nxt <= MAXORD and (mode != "c2" or crashes < MAXC)),
      floor' = floor, phase' = phase, inc' = inc, intent' = intent,
      hiIssued' = if (BUG2M and not(isP)) max2(hiIssued, nxt) else hiIssued,
      down' = (mode == "c2"),
      crashes' = if (mode == "c2") crashes + 1 else crashes,
      rows' = if (mkRow) rows.put(nxt, if (direct) "Failed" else "Pending") else rows,
      alloc' = if (mkRow) alloc.union(Set(nxt)) else alloc,
      seen' = if (mkRow) seen.put(nxt, inc) else seen,
      ended' = if (direct) ended.union(Set(nxt)) else ended,
      recs' = if (direct) er.recs else recs,
      pend' = if (direct) er.pend else pend,
      gh' = if (direct) withRec(gh, er.recs, TRACK) else gh,
      dupRec' = (dupRec or (direct and ended.contains(nxt))),
      stuck' = stuck,
      endReq' = if (isP) endReq.union(Set(top0)) else endReq, rf' = rf, rp' = rp,
      conf_step' = if (REC) variant("Evaluate", { mode: mode }) else conf_step,
    }
  }

  // the operator's stop and withdraw, and the redeploy of a stopped workload: the head intent (environment)
  action SetIntent(i: str): bool = all {
    not(down),
    phase == "Declared",
    intent != i,
    intent' = i,
    phase' = phase, inc' = inc, floor' = floor, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("SetIntent", { intent: i }) else conf_step,
  }

  // D6 (ADR-0436): one evaluation issues a placement the guest-network pool refuses. It writes NO allocation row, occurrence,
  // termination record or ordinal (the next issue reuses the ordinal), charges nothing, and in one mutation inserts the refusal
  // record {inc, seq} (seq = the refused placement's fresh id), bumps the writer's tally cell of the issuing incarnation (created at
  // 1, only incremented, never reset) and reclaims that incarnation's refusal records beyond RETREF, oldest by seq. The
  // refusalCountedAsTermination hazard also appends a termination record and an ended allocation.
  action Refuse: bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    val nxt = max2(floor, top0 + 1)
    val sq = rf.seq + 1
    val cnt = cellCnt(rf.cells, inc) + 1
    val er = endRec(recs, pend, nxt, inc, false, RET, BUG3)
    all {
      not(down),
      phase == "Declared",
      intent == "Run",
      ins0.size() == 0 or terminal(rowOf(rows, top0)),
      nxt <= MAXORD,
      rf.seq < MAXREF,
      rf' = { refs: evictRefs(rf.refs.union(Set({ inc: inc, seq: sq })), inc, RETREF), seq: sq,
              cells: rf.cells.put(inc, { ver: sq, count: cnt }) },
      gh' = { rec: if (BUG6 and TRACK) gh.rec.union(er.recs) else gh.rec,
              hist: if (TRACK) gh.hist.put(sq, { seq: sq, inc: inc, count: cnt, ord: if (BUG11) nxt else 0, first: if (BUG11) first else 0 })
                    else gh.hist,
              rtally: gh.rtally + 1 },
      recs' = if (BUG6) er.recs else recs,
      ended' = if (BUG6) ended.union(Set(nxt)) else ended,
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, pend' = pend, down' = down, crashes' = crashes,
      hiIssued' = hiIssued, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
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
      gh' = if (ends) withRec(gh, er.recs, TRACK) else gh,
      dupRec' = (dupRec or (ends and ended.contains(ord))),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("Launch", { ord: ord, ok: ok }) else conf_step,
    }
  }

  // D8 environment: after WriteFirstRow(Pending) the dispatch returns an error; the Pending row stands, nothing crashes
  action DispatchReturnsErr(ord: int): bool = all {
    not(down),
    rowOf(rows, ord) == "Pending",
    not(stuck.contains(ord)),
    stuck' = stuck.union(Set(ord)),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("DispatchReturnsErr", { ord: ord }) else conf_step,
  }

  // D8: the executor of the EndLaunch an evaluation emitted over a stuck Pending current: Failed row and its record in
  // one mutation (Overdrive's own action, weakly fair). It is the only teardown or stop path for a stuck Pending.
  action EndLaunch(ord: int): bool = {
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    all {
      not(down),
      endReq.contains(ord),
      rowOf(rows, ord) == "Pending",
      stuck.contains(ord),
      rows' = rows.put(ord, "Failed"),
      ended' = ended.union(Set(ord)),
      recs' = er.recs, pend' = er.pend,
      gh' = withRec(gh, er.recs, TRACK),
      dupRec' = (dupRec or ended.contains(ord)),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("EndLaunch", { ord: ord }) else conf_step,
    }
  }

  // a writer ends an allocation: src in exit (exit observer; needs Running), stop (StopAllocation: operator stop or
  // restart), probe (probe kill through StopAllocation), reclaim (ReclaimAllocation). On a row that is already terminal
  // the write is terminal-to-terminal: it appends nothing (the loser of a race between two enabled writers).
  action EndBy(ord: int, src: str): bool = {
    val st0 = rowOf(rows, ord)
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(st0) or src != "exit" or st0 == "Running",
      rows' = if (terminal(st0)) rows else rows.put(ord, "Terminated"),
      ended' = if (terminal(st0)) ended else ended.union(Set(ord)),
      recs' = if (terminal(st0)) recs else er.recs,
      pend' = if (terminal(st0)) pend else er.pend,
      gh' = if (terminal(st0)) gh else withRec(gh, er.recs, TRACK),
      dupRec' = (dupRec or (not(terminal(st0)) and ended.contains(ord))),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, down' = down, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("EndBy", { ord: ord, src: src }) else conf_step,
    }
  }

  // D9: a writer that read ordinal `ord`'s terminal row writes after Retire removed that row. Under Supersede (the rule)
  // the write finds no prior row and writes nothing: no row, no record. The lateWriteCreates hazard recreates the row
  // and appends a record. Only in the step relation of a RETIRE main (terminal-alloc-retirement's retire_allocations).
  action LateSupersede(ord: int): bool = {
    val si = stampOf(seen, ord)
    val ins0 = evict(recs.union(Set({ inc: si, ord: ord })), si, RET, BUG3)
    all {
      not(down),
      seen.keys().contains(ord),
      not(rows.keys().contains(ord)),
      rows' = if (BUG9) rows.put(ord, "Terminated") else rows,
      recs' = if (BUG9) ins0 else recs,
      gh' = if (BUG9) withRec(gh, ins0, TRACK) else gh,
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
      ended' = ended, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("LateSupersede", { ord: ord }) else conf_step,
    }
  }

  // the reconciler's terminal-claim re-stamp (FinalizeFailed and the other terminal-to-terminal writers)
  action Restamp(ord: int): bool = all {
    not(down),
    rows.keys().contains(ord),
    terminal(rowOf(rows, ord)),
    rows' = rows.put(ord, "Terminated"),
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, recs' = recs, rf' = rf, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("Restamp", { ord: ord }) else conf_step,
  }

  // terminal-alloc-retirement: the row of a terminal allocation is deleted. Never the current (highest in-scope) row
  // while the workload is Declared; the teardown stage retires every row of a Deleting workload. Only in the step relation
  // of a RETIRE main.
  action Retire(ord: int): bool = {
    val top0 = maxOrdOf(inScopeOrds(rows, floor))
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(rowOf(rows, ord)),
      not(phase == "Declared" and ord == top0),
      rows' = rows.keys().exclude(Set(ord)).mapBy(k => rowOf(rows, k)),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, recs' = recs, rf' = rf, pend' = pend, down' = down, crashes' = crashes,
      hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
      conf_step' = if (REC) variant("Retire", { ord: ord }) else conf_step,
    }
  }

  // D1 hazard only: the separate record step
  action AppendRec(ord: int): bool = {
    val er = appendNow(recs, pend, ord, stampOf(seen, ord), RET, BUG3)
    all {
      not(down),
      pend.contains(ord),
      recs' = er.recs, pend' = er.pend, dupRec' = dupRec, gh' = withRec(gh, er.recs, TRACK),
      rows' = rows, phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, down' = down, crashes' = crashes,
      hiIssued' = hiIssued, ended' = ended, alloc' = alloc,
      stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("AppendRec", { ord: ord }) else conf_step,
    }
  }

  // ---- D10: the second replica. The environment (gossip) controls delivery: any order, repeated, older copies included, of any
  // incarnation. No fairness on any of it. The replica keeps whatever it is given; deleting is local to each node and a delete
  // reaches it only if the store replicates it (an optional, reorderable event here).
  action GossipRec(i: int, ord: int): bool = all {
    gh.rec.contains({ inc: i, ord: ord }),
    not(rp.recs.contains({ inc: i, ord: ord })),
    rp' = { ...rp, recs: rp.recs.union(Set({ inc: i, ord: ord })) },
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("GossipRec", { inc: i, ord: ord }) else conf_step,
  }
  // a replicated delete of a record the writer reclaimed (eviction or deletion) reaches the replica
  action GossipRecDel(i: int, ord: int): bool = all {
    gh.rec.contains({ inc: i, ord: ord }),
    not(recs.contains({ inc: i, ord: ord })),
    rp.recs.contains({ inc: i, ord: ord }),
    rp' = { ...rp, recs: rp.recs.exclude(Set({ inc: i, ord: ord })) },
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, gh' = gh,
    conf_step' = if (REC) variant("GossipRecDel", { inc: i, ord: ord }) else conf_step,
  }
  // delivery of (a copy of) the refusal record the refusal with sequence id `seq` wrote
  action GossipRef(seq: int): bool = {
    val h = histOf(gh.hist, seq)
    val r = { inc: h.inc, seq: h.seq }
    all {
      gh.hist.keys().contains(seq),
      not(rp.refs.contains(r)),
      rp' = { ...rp, refs: rp.refs.union(Set(r)) },
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
      crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, endReq' = endReq, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("GossipRef", { seq: seq }) else conf_step,
    }
  }
  // delivery of (a copy of) the tally cell value the refusal with sequence id `seq` wrote: a last-write-wins merge by version,
  // per incarnation
  action GossipCell(seq: int): bool = {
    val h = histOf(gh.hist, seq)
    all {
      gh.hist.keys().contains(seq),
      h.seq > cellOf(rp.cells, h.inc).ver,
      rp' = { ...rp, cells: rp.cells.put(h.inc, { ver: h.seq, count: h.count }) },
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
      crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
      stuck' = stuck, endReq' = endReq, seen' = seen, gh' = gh,
      conf_step' = if (REC) variant("GossipCell", { seq: seq }) else conf_step,
    }
  }

  // control-plane crash at any point between two store mutations (finite budget)
  action Crash = all {
    not(down),
    crashes < MAXC,
    down' = true, crashes' = crashes + 1,
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("Crash", ()) else conf_step,
  }

  // restart: close_lost_launches ends every Pending row Terminated (each end is one store mutation with its record);
  // anything a hazard left in `pend` is lost with the process. It ends Pending rows only: a non-terminal row of a
  // vanished VM is ended by ReclaimAllocation (EndBy(.., "reclaim")).
  action Boot = {
    val pendingRows = rows.keys().filter(k => rowOf(rows, k) == "Pending")
    val er = endMany(recs, Set(), pendingRows, seen, BUG1, RET, BUG3)
    all {
      down,
      down' = false,
      rows' = rows.keys().mapBy(k => if (rowOf(rows, k) == "Pending") "Terminated" else rowOf(rows, k)),
      ended' = ended.union(pendingRows),
      recs' = er.recs, pend' = er.pend, gh' = withRec(gh, er.recs, TRACK),
      dupRec' = (dupRec or pendingRows.exists(k => ended.contains(k))),
      phase' = phase, inc' = inc, floor' = floor, intent' = intent, rf' = rf, crashes' = crashes, hiIssued' = hiIssued, alloc' = alloc, stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp,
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
    floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down, crashes' = crashes,
    hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }

  // the writer holds history: any termination record, refusal record or tally cell (the physical state of the single-node store)
  val histHeld: bool = recs.size() > 0 or rf.refs.size() > 0 or rf.cells.keys().size() > 0

  // completion (D4, D11): one action. Enabled once every row has ended (EndingAllocations); it has no precondition on the presence
  // of records or cells. It deletes every termination record, refusal record and tally cell of the writer, raises the floor to
  // 1 + the highest in-scope held ordinal (as before), advances the head's incarnation identity and marks the head Deleted. (The
  // executor deletes the history before the head transaction; a crash between the two leaves a Deleting head with an empty history
  // that the next evaluation completes: an executor-test obligation, not an action.) The completionLeavesHistory hazard leaves them.
  action DeleteComplete = {
    val ins0 = inScopeOrds(rows, floor)
    all {
      not(down),
      phase == "Deleting",
      rows.keys().forall(k => terminal(rowOf(rows, k))),
      phase' = "Deleted",
      inc' = inc + 1,
      floor' = if (ins0.size() == 0) floor else max2(floor, maxOrdOf(ins0) + 1),
      recs' = if (BUG4) recs else Set(),
      rf' = if (BUG4) rf else { refs: Set(), seq: rf.seq, cells: Map() },
      ended' = Set(), alloc' = Set(), dupRec' = false, stuck' = Set(), endReq' = Set(),
      gh' = { ...gh, rtally: 0 },
      intent' = intent, rows' = rows, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued, seen' = seen, rp' = rp,
      conf_step' = if (REC) variant("DeleteComplete", ()) else conf_step,
    }
  }

  // a redeclared workload runs (the new deploy's intent)
  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared", inc' = inc, intent' = "Run",
    floor' = floor, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down, crashes' = crashes, hiIssued' = hiIssued,
    ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, inc' = inc, floor' = floor, intent' = intent, rows' = rows, recs' = recs, rf' = rf, pend' = pend, down' = down,
    crashes' = crashes, hiIssued' = hiIssued, ended' = ended, alloc' = alloc, dupRec' = dupRec,
    stuck' = stuck, endReq' = endReq, seen' = seen, rp' = rp, gh' = gh,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  // The step relation of the writer: every action production can take at HEAD. The retirement actions (RETIRE) are the
  // second driver's; the replica's delivery (GOSSIP) is the environment of the visibility function (D10), never a production action.
  action step = any {
    all { nondet mode = Set("none", "direct", "c2", "pending").oneOf(); Evaluate(mode) },
    all { nondet i = Set("Run", "Stopped", "Withdrawn").oneOf(); SetIntent(i) },
    Refuse,
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); Launch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); DispatchReturnsErr(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); EndLaunch(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet src = Set("exit", "stop", "probe", "reclaim").oneOf(); EndBy(ord, src) },
    all { nondet ord = 1.to(MAXORD).oneOf(); Restamp(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); AppendRec(ord) },
    Crash, Boot, DeleteBegin, DeleteComplete, Redeclare, Idle,
    all { RETIRE, nondet ord = 1.to(MAXORD).oneOf(); LateSupersede(ord) },
    all { RETIRE, nondet ord = 1.to(MAXORD).oneOf(); Retire(ord) },
    all { GOSSIP, nondet i = 1.to(MAXINC).oneOf(); nondet ord = 1.to(MAXORD).oneOf(); GossipRec(i, ord) },
    all { GOSSIP, nondet i = 1.to(MAXINC).oneOf(); nondet ord = 1.to(MAXORD).oneOf(); GossipRecDel(i, ord) },
    all { GOSSIP, nondet sq = 1.to(MAXREF).oneOf(); GossipRef(sq) },
    all { GOSSIP, nondet sq = 1.to(MAXREF).oneOf(); GossipCell(sq) },
  }

  // ---- Overdrive's own actions, the only ones given fairness (liveness) --------------------------------------------
  // teardown EndingAllocations: StopAllocation of every Running row, and the delete handler's lane supersession of a launch in
  // flight (a Pending row whose dispatch did not return an error). A stuck Pending is NOT in this set: EndLaunch is its only
  // teardown or stop path (D8), in every phase and intent.
  action fTeardown = {
    nondet o = rows.keys().filter(k => rowOf(rows, k) == "Running" or (rowOf(rows, k) == "Pending" and not(stuck.contains(k)))).oneOf()
    all { phase == "Deleting", EndBy(o, "stop") }
  }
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
  // D10/D11 (ADR-0435, ADR-0437): the visible records are the newest RET records of the head's incarnation; on this single node
  // the physical set is the writer's own, and the writer reads through the same function a replica does.
  val wvisR: Set[TermRec] = visRecs(recs, inc, RET)
  val wvis: Set[int] = ordsOf(wvisR)
  // the ordinals of the head's incarnation that the writer holds (a record's inc is the head's on this store)
  val recOrds: Set[int] = ordsOf(ofInc(recs, inc))
  // D2 (ADR-0428): from the floor and the newest visible record: 0 with no visible record, else newest - first + 1
  val newest: int = maxOrdOf(wvis)
  val termCnt: int = if (wvis.size() == 0) 0 else newest - first + 1
  // restarts: the latest in-scope row's ordinal minus first (V-1: the allocations are first..latest); 0 with no in-scope row;
  // read from the row, no record; defined only while Declared
  val restartCnt: int = if (ins.size() == 0) 0 else top - first
  // ghost truth
  val tally: int = ended.size()
  val laterAlloc: Set[int] = ended.filter(k => alloc.exists(j => j > k))
  // the history of the current incarnation is observable: while the head is Declared or Deleting (D4 deletes it at completion)
  val histLive: bool = phase != "Deleted"
  // D8: the current allocation is a Pending row whose dispatch returned Err
  val curStuckPending: bool = ins.size() > 0 and rowOf(rows, top) == "Pending" and stuck.contains(top)
  // D6: what the writer reads of the refusal family: the head's incarnation
  val wvisRefs: Set[RefRec] = visRefs(rf.refs, inc, RETREF)
  val refCnt: int = cellCnt(rf.cells, inc)

  // D2 (ADR-0428): the derived count equals the ghost tally of ended allocations of the incarnation, while Declared and
  // while Deleting (the allocation rows may already be retired then)
  val ExactCount: bool = not(histLive) or termCnt == tally
  val ExactRestarts: bool = phase != "Declared" or restartCnt == laterAlloc.size()
  // D1 (ADR-0427): every ended allocation has a record or is older than the retained window (counted by ExactCount)
  val NoHiddenTermination: bool = not(histLive) or ended.forall(k => recOrds.contains(k) or newerThan(recOrds, k) >= RET)
  // D3 (ADR-0430): the retained records are the newest min(RET, tally) ended allocations
  val WindowIsNewest: bool = not(histLive) or recOrds == ended.filter(k => newerThan(ended, k) < RET)
  // D3: at most RET records are retained
  val Bounded: bool = recs.size() <= RET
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
  // and every allocation below the highest has ended (D8 closes the Pending-current path to this)
  val LowerAllocationsEnded: bool = alloc.forall(k => k == maxOrdOf(alloc) or ended.contains(k))
  // D4 (ADR-0431) and D9 (ADR-0434): a Deleted workload holds no record, refusal record or tally cell (completion deleted them);
  // a Declared one holds records only of its own incarnation (a late terminal write over a retired row creates neither row nor record)
  val IncarnationScoped: bool =
    and {
      phase != "Deleted" or not(histHeld),
      phase != "Declared" or recs.forall(r => r.inc == inc and ended.contains(r.ord)),
    }
  // D6 (ADR-0436): the refusal count (the tally cell of the head's incarnation) equals the ghost tally of refused placements of
  // the incarnation, while Declared and while Deleting
  val ExactRefusals: bool = not(histLive) or refCnt == gh.rtally
  // D6: a refusal is outside the terminations: no termination record, ended allocation or ordinal comes from one
  // (an ended allocation is a created allocation; a record exists only for an ended allocation; the ordinals stay dense)
  val RefusalsOutsideTerminations: bool =
    and {
      ended.forall(k => alloc.contains(k)),
      not(histLive) or recOrds.forall(k => ended.contains(k)),
      DenseOrdinals,
    }
  // D6: at most RETREF refusal records are retained
  val RefusalsBounded: bool = rf.refs.size() <= RETREF

  // ---- D10/D11: the replica reads through the same function (by the head's identity) and agrees with the writer once delivery
  // quiesces; it never shows another incarnation's history
  val rvisR: Set[TermRec] = if (BUG11) visRecsByOrd(rp.recs, first, RET) else if (BUG10) rp.recs else visRecs(rp.recs, inc, RET)
  val rvis: Set[int] = ordsOf(rvisR)
  val rnew: int = maxOrdOf(rvis)
  val rTermCnt: int = if (rvis.size() == 0 or rnew < first) 0 else rnew - first + 1
  val rvisRefs: Set[RefRec] =
    if (BUG11) visRefsByOrd(rp.refs, gh.hist, first, RETREF) else if (BUG10) rp.refs else visRefs(rp.refs, inc, RETREF)
  // the incarnations whose tally cell the replica counts: the head's (the previous rule counts a cell whose first ordinal matches)
  val rCounted: Set[int] =
    if (BUG11) rp.cells.keys().filter(k => histOf(gh.hist, cellOf(rp.cells, k).ver).first == first) else Set(inc)
  val rRefCnt: int = rCounted.fold(0, (a, k) => a + cellCnt(rp.cells, k))
  // quiesced: the replica holds every record, refusal record and cell the writer holds. No exclusion: a Deleting workload still
  // holds its history, and a Deleted one holds none.
  val repSettled: bool = recs.subseteq(rp.recs)
  val refSettled: bool =
    rf.refs.subseteq(rp.refs) and rf.cells.keys().forall(k => cellOf(rp.cells, k).ver >= cellOf(rf.cells, k).ver)
  // D10: the visible set and the count computed on the replica equal the writer's
  val ReplicaVisibleEqualsWriter: bool = not(repSettled) or rvisR == wvisR
  val ReplicaCountEqualsWriter: bool = not(repSettled) or rTermCnt == termCnt
  // D10: a record the writer reclaimed (evicted or deleted) that a replica still holds or is re-delivered is never visible
  val ReplicaNeverShowsReclaimed: bool = not(repSettled) or rvisR.forall(r => recs.contains(r))
  // D10 for the refusal family (ADR-0436 clause 4 reads both families through ADR-0435's rule): the visible records and the
  // count a replica computes equal the writer's once the replica holds the writer's refusal records and its cells
  val ReplicaRefusalsConverge: bool = not(refSettled) or and { rvisRefs == wvisRefs, rRefCnt == refCnt }
  // D11 (ADR-0437): no record, refusal record or cell of another incarnation is visible, whether or not a row existed in its own
  val ReplicaNeverShowsOtherIncarnation: bool =
    and {
      rvisR.forall(r => r.inc == inc),
      rvisRefs.forall(r => r.inc == inc),
      rCounted.forall(k => k == inc),
    }

  val Safety: bool = and {
    ExactCount, ExactRestarts, NoHiddenTermination, WindowIsNewest, Bounded, OneRecordPerAllocation,
    RecordIffEnded, DenseOrdinals, LowerAllocationsEnded, IncarnationScoped,
    ExactRefusals, RefusalsOutsideTerminations, RefusalsBounded,
    ReplicaVisibleEqualsWriter, ReplicaCountEqualsWriter, ReplicaNeverShowsReclaimed,
    ReplicaRefusalsConverge, ReplicaNeverShowsOtherIncarnation,
  }

  temporal FairDelete = and {
    weakFair(fTeardown, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fComplete, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fBoot, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fEvalPending, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fEndLaunch, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
  }
  // D8: our reconcile tick over a stuck Pending current, the executor of its EndLaunch, and boot; nothing else. The teardown is
  // NOT fair here: a stuck Pending is ended by EndLaunch alone, in every phase and intent.
  temporal FairPending = and {
    weakFair(fBoot, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fEvalPending, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
    weakFair(fEndLaunch, (phase, inc, floor, intent, rows, recs, rf, pend, down, crashes, stuck, endReq, seen, hiIssued, ended, alloc, dupRec, rp, gh, conf_step)),
  }
  // D4 liveness: a deletion eventually completes, with fairness only on Overdrive's own actions. No fairness on gossip: a
  // re-delivery to the replica cannot stop completion, because nothing the writer does observes the physical presence of a record.
  temporal L_DELETE_COMPLETES = FairDelete.implies(always((phase == "Deleting").implies(eventually(phase == "Deleted"))))
  // D8 liveness: a Pending current whose dispatch returned Err is eventually ended in every phase and intent (our tick, its
  // EndLaunch and boot fair; the dispatch error, the intent and the crash get no fairness)
  temporal L_PENDING_ENDED = FairPending.implies(always(curStuckPending.implies(eventually(not(curStuckPending)))))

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

  // D4, D11: completion deletes the history and advances the incarnation; the redeclared workload starts at zero above the floor
  run DeleteRedeployResetsHistory = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, false))
    .expect(recOrds == Set(1, 2) and termCnt == 2)
    .then(DeleteBegin)
    .expect(recOrds == Set(1, 2) and phase == "Deleting" and inc == 1 and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set() and not(histHeld) and floor == 3 and inc == 2 and Safety)
    .then(Redeclare)
    .expect(phase == "Declared" and termCnt == 0 and recs == Set() and Safety)
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .expect(rowOf(rows, 3) == "Terminated" and recOrds == Set(3) and termCnt == 1 and tally == 1 and Safety)

  // D2: the count is read from the retained records, so it survives retirement of every allocation row while Deleting, until
  // completion deletes the history. Retirement actions: a RETIRE main.
  run CountSurvivesRowRetirementWhileDeleting = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true)).then(EndBy(2, "exit"))
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .expect(recOrds == Set(2, 3) and termCnt == 3 and tally == 3)
    .then(DeleteBegin)
    .then(Retire(1)).then(Retire(2)).then(Retire(3))
    .expect(rows.keys().size() == 0 and phase == "Deleting" and termCnt == 3 and tally == 3 and ExactCount and Safety)
    .then(DeleteComplete)
    .expect(recs == Set() and termCnt == 0 and phase == "Deleted" and floor == 0 and inc == 2 and Safety)

  // D9: a writer that read a terminal row writes after the row was retired; it writes nothing, so a Deleted workload
  // keeps no record. Retirement actions: a RETIRE main.
  run LateWriteAfterRetirementIsNoOp = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true))
    .then(DeleteBegin).then(EndBy(2, "stop"))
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
    .expect(rowOf(rows, 1) == "Pending" and not(rows.keys().contains(2)) and recOrds == Set() and Safety)
    .then(EndLaunch(1))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and restartCnt == 0 and Safety)
    .then(Evaluate("none"))
    .expect(rowOf(rows, 2) == "Pending" and LowerAllocationsEnded and DenseOrdinals and termCnt == 1 and restartCnt == 1 and Safety)

  // D8: a stuck Pending is ended by EndLaunch whatever the head intent and phase: while the intent is Stopped (no successor is
  // minted, and the tick still ends it), then, in the same incarnation, while the workload is Deleting (the teardown does not
  // end it; EndLaunch does, then the deletion completes and deletes the history)
  run StuckPendingEndedWhileStoppedAndDeleting = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1))
    .then(SetIntent("Stopped"))
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 1) == "Pending" and intent == "Stopped" and not(rows.keys().contains(2)) and recOrds == Set() and Safety)
    .then(EndLaunch(1))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and not(curStuckPending) and Safety)
    .then(SetIntent("Run"))
    .then(Evaluate("none")).then(DispatchReturnsErr(2))
    .then(DeleteBegin)
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 2) == "Pending" and phase == "Deleting" and curStuckPending and Safety)
    .then(EndLaunch(2))
    .expect(rowOf(rows, 2) == "Failed" and recOrds == Set(1, 2) and not(curStuckPending) and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set() and floor == 3 and inc == 2 and Safety)

  // D6: a refused placement is recorded and counted on its own line, writes no row and consumes no ordinal, and the count of
  // terminations and restarts do not move; refusals beyond the window keep the exact count; completion deletes them
  run RefusalRecordedNotCounted = init
    .then(Refuse)
    .expect(rf.refs.size() == 1 and refCnt == 1 and rows.keys().size() == 0 and alloc == Set() and recs == Set()
            and termCnt == 0 and restartCnt == 0 and Safety)
    .then(Refuse)
    .expect(rf.refs.size() == RETREF and refCnt == 2 and gh.rtally == 2 and rows.keys().size() == 0 and termCnt == 0 and Safety)
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(alloc == Set(1, 2) and DenseOrdinals and termCnt == 1 and restartCnt == 1 and refCnt == 2 and Safety)
    .then(EndBy(2, "stop"))
    .then(DeleteBegin)
    .expect(refCnt == 2 and rf.refs.size() == 1 and phase == "Deleting" and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and not(histHeld) and refCnt == 0 and recs == Set() and Safety)
    .then(Redeclare)
    .expect(refCnt == 0 and wvisRefs == Set() and termCnt == 0 and Safety)

  // D10, D4, D11: a record the writer evicted, a record of a deleted incarnation and the tally cell of a deleted incarnation are
  // re-delivered to a replica after the fact; none is ever visible, in the Deleting window or after completion, and the counts agree
  run RedeliveryAfterEvictionAndRedeployInvisible = init
    .then(Evaluate("none")).then(Launch(1, true)).then(EndBy(1, "exit"))
    .then(Evaluate("none")).then(Launch(2, true)).then(EndBy(2, "exit"))
    .then(Evaluate("none")).then(Launch(3, true)).then(EndBy(3, "exit"))
    .then(Refuse)
    .expect(recOrds == Set(2, 3) and gh.rec == Set({ inc: 1, ord: 1 }, { inc: 1, ord: 2 }, { inc: 1, ord: 3 }) and refCnt == 1)
    .then(GossipRec(1, 2)).then(GossipRec(1, 3)).then(GossipRef(1)).then(GossipCell(1))
    .expect(repSettled and refSettled and rvis == Set(2, 3) and rTermCnt == 3 and termCnt == 3 and rRefCnt == 1 and rvisRefs == wvisRefs)
    .then(GossipRec(1, 1))
    .expect(repSettled and rp.recs.size() == 3 and rvis == Set(2, 3) and rvisR == wvisR and rTermCnt == termCnt
            and ReplicaVisibleEqualsWriter and ReplicaNeverShowsReclaimed and Safety)
    .then(DeleteBegin)
    .expect(repSettled and refSettled and rvis == Set(2, 3) and rRefCnt == 1 and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and inc == 2 and floor == 4 and recs == Set() and rp.recs.size() == 3 and repSettled and refSettled
            and rvis == Set() and wvis == Set() and rvisRefs == Set() and rRefCnt == 0 and rTermCnt == 0 and Safety)
    .then(GossipRecDel(1, 2)).then(GossipRecDel(1, 3))
    .expect(rp.recs == Set({ inc: 1, ord: 1 }) and rvis == Set() and Safety)
    .then(Redeclare)
    .then(Evaluate("none")).then(Launch(4, true)).then(EndBy(4, "exit"))
    .then(GossipRec(2, 4)).then(GossipRec(1, 2)).then(GossipRec(1, 3))
    .expect(recOrds == Set(4) and rvis == Set(4) and rvisR == wvisR and rTermCnt == 1 and termCnt == 1 and repSettled
            and rRefCnt == 0 and Safety)

  // D11, D10 (finding F-1 closed): an incarnation that held refusals and no row is deleted and the workload redeclared; a replica
  // that is then delivered the old refusal record and the old tally cell shows none of it ("Refused placements" is 0), and a refusal
  // of the new incarnation is the only one it counts
  run RefusalOnlyIncarnationRedeliveredInvisible = init
    .then(Refuse)
    .expect(rows.keys().size() == 0 and refCnt == 1 and inc == 1)
    .then(DeleteBegin).then(DeleteComplete).then(Redeclare)
    .expect(inc == 2 and floor == 0 and first == 1 and rf.refs == Set() and rf.cells == Map() and refCnt == 0 and Safety)
    .then(GossipRef(1)).then(GossipCell(1))
    .expect(rp.refs == Set({ inc: 1, seq: 1 }) and rp.cells.keys().contains(1) and refSettled
            and rvisRefs == Set() and rRefCnt == 0 and refCnt == 0 and ReplicaRefusalsConverge and ReplicaNeverShowsOtherIncarnation and Safety)
    .then(Refuse)
    .expect(inc == 2 and refCnt == 1 and wvisRefs == Set({ inc: 2, seq: 2 }) and gh.rtally == 1)
    .then(GossipRef(2)).then(GossipCell(2))
    .expect(refSettled and rvisRefs == wvisRefs and rRefCnt == 1 and rvisRefs == Set({ inc: 2, seq: 2 })
            and ReplicaRefusalsConverge and ReplicaNeverShowsOtherIncarnation and Safety)
}

// main instance: the proposed rules at the smallest bound that covers every scenario (README, "Bounds"): RET = 1 so the window is
// exceeded by two ended allocations, a third ordinal follows a redeploy (MAXORD = 3), one crash, two refused placements against a
// window of one, two deletions (MAXINC = 3)
module th_main {
  import termination_history(OFF = Set(), REC = false, RET = 1, RETREF = 1, MAXORD = 3, MAXC = 1, MAXREF = 2, MAXINC = 3,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "./termination_history"
}
// the replica's main (D10, D11): the writer's protocol plus the replica's delivery of records, refusal records and cells of every
// incarnation, with one refused placement per run (so a refusal-only incarnation and its re-delivery are reachable); no crash (a
// crash changes nothing a reader sees)
module th_gossip {
  import termination_history(OFF = Set(), REC = false, RET = 1, RETREF = 1, MAXORD = 3, MAXC = 0, MAXREF = 1, MAXINC = 3,
    RETIRE = false, GOSSIP = true, TRACK = true).* from "./termination_history"
}
// retirement main (terminal-alloc-retirement's actions: Retire, LateSupersede; D9)
module th_ret_main {
  import termination_history(OFF = Set(), REC = false, RET = 1, RETREF = 1, MAXORD = 3, MAXC = 1, MAXREF = 1, MAXINC = 3,
    RETIRE = true, GOSSIP = false, TRACK = false).* from "./termination_history"
}
// liveness instance: a smaller bound keeps the temporal check tractable
module th_live {
  import termination_history(OFF = Set(), REC = false, RET = 1, RETREF = 1, MAXORD = 2, MAXC = 1, MAXREF = 1, MAXINC = 2,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "./termination_history"
}
// conformance main of the writer's own actions: records conf_step; the named runs execute here
module th_conf_main {
  import termination_history(OFF = Set(), REC = true, RET = 2, RETREF = 1, MAXORD = 5, MAXC = 2, MAXREF = 2, MAXINC = 3,
    RETIRE = false, GOSSIP = false, TRACK = true).* from "./termination_history"
}
// conformance main of the retirement actions (the second driver)
module th_ret_conf_main {
  import termination_history(OFF = Set(), REC = true, RET = 2, RETREF = 1, MAXORD = 5, MAXC = 2, MAXREF = 2, MAXINC = 3,
    RETIRE = true, GOSSIP = false, TRACK = false).* from "./termination_history"
}
