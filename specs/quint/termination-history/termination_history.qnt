// -*- mode: Bluespec; -*-
/**
 * Termination history (feature `restart-history-across-replacement`), ACCEPTED design D1-D4, D6, D8, D10, D11 and the redesigned
 * stop path D13-D17 (ADR-0427 record appended in the row's own mutation, ADR-0428 count derived from ordinals, ADR-0430 newest-N
 * retention, ADR-0431 the head transaction advances the incarnation, then the finished incarnation's history is reclaimed,
 * ADR-0433 outstanding launch ended before a successor and its re-emission paced, ADR-0435 visibility is a function of the
 * record set and the head's incarnation identity, ADR-0436 placement refusals as a tally cell, ADR-0437 the incarnation
 * identity; ADR-0439 one faithful exit writer, ADR-0440 the stop intent recorded in the intent store before any destroying
 * effect, ADR-0441 the end is the join of the observed exit and the standing intent, ADR-0442 a lost execution ends Failed with
 * the intent alongside, ADR-0443 a stop is completed level-driven and the terminal row follows observed destruction).
 * README.md states the abstraction and the execution model.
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
 *   visibleFromPhysical        D10/D11: a reader decides visibility from the physical record set (no incarnation identity,
 *                                   no newest-N cut)
 *   observerSkipsStopExit      D13: the observer consumes the exit of a destroyed ordinal with a standing intent and writes
 *                                   nothing (the exit is suppressed because a stop was requested)
 *   destroyBeforeIntent        D14: DestroyRunning is enabled without a standing intent (the destroy precedes the record)
 *   exitUnderIntentIsTheStop   D15: the join classes every exit under a standing intent as the intent, a crash included
 *   surfaceDecidesTheEnd       D16: the end is decided by the presence of a surface (the HEAD rule ADR-0442 replaces): EndBy reclaim does
 *                                   not read `gone`, and ReclaimLost is enabled only for an ordinal with no surface
 *   noOwedCompletion           D17: a standing intent is not owed its completion under workload intent Run
 *   withdrawIsBareClear        D20: the probe-kill withdrawal is a bare clear of the key (it also clears a Committed intent)
 *   joinTrustsGuestClaim       X-1 (ADR-0444): the join trusts the guest's claim of delivery without the host's stop mark
 *   clearBeforeRow             D19 (ADR-0445): the writer of the ended row clears the intent key before its row is durable
 *
 * One write per non-probe destroyer (P-2, ADR-0440, ADR-0446): only a probe kill ever stands Recorded ("probe"). Every other cause
 * is ONE operation, `commit(own end)`, which is the model's RecordIntent for "stop" and "failclosed" (the same step for "launch",
 * "platform"): over an absent key it inserts the destroyer's own class Committed (one durable write), over a standing Recorded
 * "probe" it supersedes it with its own class (R30), and over a standing committed value it changes nothing (first committed wins:
 * the action is not enabled and DestroyRunning acts on the standing intent). The model has no Recorded state for a non-probe cause
 * and no `Gone` outcome: a commit over an absent key inserts. A probe kill's arm is RecordIntent("probe"), then CommitIntent.
 *
 * Host stop mark (X-1, ADR-0444): the driver keeps, per execution, a monotone host-side stop mark recorded as the FIRST step of
 * Driver::stop (`shutdown == Attempted`, `terminate_sent`), sampled once when the host reads the guest's EXIT line (or, for a
 * no-report exit, at the VMM reap) and carried on the exit event. The model abstracts it to ONE per-ordinal fact, `reached`, set by
 * the destroying step of every destroyer (DestroyRunning, FailClosedStop, the reclamation kill EndBy, the launch site and EndLaunch
 * cleanup) and process-local (Crash clears it). The guest's claim is the observer's `kind`: "explained" is a claim of delivery with
 * a consistent exit, honest or forged (the environment may forge it for any exit, before the stop reached the execution included);
 * "crash" is any other exit. The join writes an explained end only when intent committed AND claim delivered AND `reached`.
 *
 * Intent classes: "stop" (the arm), "failclosed" (the launch helper), "platform" (host-surface reclamation), "launch" (the failing
 * launch site's end: recorded before its effects, carried alongside the end by EndLaunch, by the observer's join and by Boot's close
 * of the Pending row), and the probe kill's "probe" (Recorded, withdrawable, destroys nothing) and "probec" (the same intent
 * Committed, irrevocable). R30: a record or commit of any other class over a standing "probe" supersedes it with its own class
 * (RecordIntent, FailClosedStop, EndBy); the join treats a "probe" as no intent. R29: ServiceLifecycle's kill and withdrawal are
 * enabled only while the head is Declared with workload intent Run. Fairness (README, "Fairness"): weak fairness on every Overdrive
 * action, ReclaimLost included; one fair evaluation action `fOwed` for the owed stop and the owed re-emission of a probe kill, and
 * none on WithdrawIntent, SetIntent, DeleteBegin or a fresh kill.
 *
 * The stop path (D13-D17), at the owner's units of work (README, "Execution model"). The stopper records, destroys and writes NO
 * row; the exit observer is the one writer of the row of an exit; the end is the join of the observed exit and the standing
 * intent. `stopIntent` is the per-allocation intent key (insert-if-absent; superseded only from a Recorded "probe"; removed by the writer of the ended row, D19).
 * `gone` holds the ordinals whose execution no longer exists while the row is not terminal (destroyed, or vanished with the
 * observer's write exhausted). `ev` is the exit event in flight to the observer (model-only: one event per exit, lost at
 * process death). `claim` is the supervision slot held from the destroying step until the observer's release or its exhausted
 * write. `surf` (D16: the ordinals with any host surface) and `platLive` (ghost: "platform" recorded over a live execution) are
 * model-only. `endCause`, `alongside`, `exitKind`, `unrecDestroy` are ghosts (never projected, except as README says).
 */
module th_conf {
  // the writer node's tally cell of one incarnation: the count, the version (the refusal sequence id of its last write) and the
  // newest refusal's sequence id (abstracts last_refused_at: a monotone refusal sequence)
  type Cell = { ver: int, count: int, lastSeq: int }
  type TermRec = { inc: int, ord: int }
  // ghosts: the true refusal tally of the incarnation and the sequence id of its newest refusal (0 = none)
  type GH = { rtally: int, lastRef: int }

  type ConfStep =
    | init
    | Evaluate({ mode: str })
    | SetIntent({ intent: str })
    | Refuse
    | Launch({ ord: int, ok: bool })
    | DispatchReturnsErr({ ord: int, recorded: bool })
    | EndLaunch({ ord: int, ok: bool })
    | RecordIntent({ ord: int, cause: str, ok: bool })
    | CommitIntent({ ord: int, ok: bool })
    | WithdrawIntent({ ord: int })
    | DestroyRunning({ ord: int, ok: bool, clean: bool })
    | ObserverWrite({ ord: int, kind: str, ok: bool, clean: bool })
    | BackoffElapses
    | EndBy({ ord: int, src: str, confirmed: bool })
    | FailClosedStop({ ord: int, recorded: bool, clean: bool })
    | ReclaimLost({ ord: int })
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
  const MAXC: int      // finite fault budget: control-plane crashes and executor or observer failures per run (environment assumption, README)
  const MAXREF: int    // finite environment budget: refused placements per run (environment assumption, README)
  const MAXREC: int    // the stop intent is recorded (D14) only for ordinals up to this bound: the cause protocol is modelled over MAXREC
                       // ordinals, a later ordinal is destroyed and ended by the unrecorded rule (README, "Bounds")
  const MAXINC: int    // finite environment budget: the head's incarnation counter reaches at most MAXINC (MAXINC - 1 deletions per run)

  val BUG1: bool = OFF.contains("recordInSeparateStep")
  val BUG2M: bool = OFF.contains("mintSkips")
  val BUG3: bool = OFF.contains("noEviction")
  val BUG4: bool = OFF.contains("deleteBeforeTransaction")
  val BUG6: bool = OFF.contains("refusalCountedAsTermination")
  val BUG8: bool = OFF.contains("mintOverPending")
  val BUG10: bool = OFF.contains("visibleFromPhysical")
  val BUG13: bool = OFF.contains("observerSkipsStopExit")
  val BUG14: bool = OFF.contains("destroyBeforeIntent")
  val BUG15: bool = OFF.contains("exitUnderIntentIsTheStop")
  val BUG16: bool = OFF.contains("surfaceDecidesTheEnd")
  val BUG17: bool = OFF.contains("noOwedCompletion")
  val BUG20: bool = OFF.contains("withdrawIsBareClear")
  val BUG21: bool = OFF.contains("joinTrustsGuestClaim")
  val BUG22: bool = OFF.contains("clearBeforeRow")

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
  var crashes: int               // fault budget used: crashes and executor or observer failures
  var stuck: Set[int]            // D8 environment: Pending rows whose dispatch returned Err (the row stands, no launch follows)
  var cleanReq: Set[int]         // D8: cleanup actions (EndLaunch over a stuck Pending, StopAllocation over a Running row owed a stop) emitted, not yet executed
  var held: bool                 // D8 pacing, MODEL-ONLY: the View's cleanup retry memory of the allocation slot is held back (the allocation is owed a cleanup that is not yet in place)
  var gone: Set[int]             // D16, MODEL-ONLY: Running rows whose execution no longer exists (destroyed, or vanished)
  var stopIntent: int -> str     // D14: the standing stop intent's class per ordinal (stop | failclosed | platform); absent = none stands; insert-if-absent, never cleared
  var alongside: int -> str      // D15/D16 ghost: the intent a terminal row carries beside its end (model-only)
  var exitKind: int -> str       // ghost: the kind (explained | crash) of an exit the observer consumed with its write landed (or, in the D13 hazard, consumed and skipped)
  var endCause: int -> str       // D15 ghost: the class of the terminal record written by the observer, reclamation or the lost end (exit | stop | failclosed | platform | crash | lost)
  var claim: Set[int]            // D17, MODEL-ONLY: the supervision slot held from the destroying step until the observer's release (or its exhausted write)
  var surf: Set[int]             // D16 (ADR-0442), MODEL-ONLY: the ordinals with any host surface (scope, run directory or clone); an execution that lives has one (V-10)
  var platLive: Set[int]         // D16 ghost, MODEL-ONLY: ordinals at which a "platform" intent was recorded over a live execution (not gone)
  var reached: Set[int]          // X-1 (ADR-0444), MODEL-ONLY: ordinals whose execution the host's stop has reached (the driver's per-execution stop mark, `shutdown == Attempted`, set as the FIRST step of Driver::stop); process-local (cleared by Crash), spent when the row ends
  var launderedEnd: Set[int]     // X-1 ghost: ordinals the observer ended as the intent's explained end although the host's stop had not reached the execution (only the joinTrustsGuestClaim hazard populates it)
  var destroyedUnder: Set[int]   // D16, D19 ghost: ordinals destroyed (DestroyRunning, FailClosedStop) while a committed intent stood; spent when the row ends
  var bareEnd: Set[int]          // D19 ghost: ordinals ended with no intent alongside although a committed intent destroyed the execution (only the clearBeforeRow hazard populates it)
  var ev: Set[int]               // D13, MODEL-ONLY: the exit event of a destroyed ordinal in flight to the observer (one per exit; lost at process death)
  var unrecDestroy: Set[int]     // ghost: ordinals the arm destroyed with no standing intent (only the destroyBeforeIntent hazard reaches it)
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
  pure def maxOrdOf(ids: Set[int]): int = ids.fold(0, (m, k) => max2(m, k))
  pure def inScopeOrds(rs: int -> str, fl: int): Set[int] = rs.keys().filter(k => k >= fl)
  pure def strOf(m: int -> str, k: int, d: str): str = if (m.keys().contains(k)) m.get(k) else d
  // D15 (ADR-0441): the state a join writes. A failure-class end is Failed: the fail-closed intent, a crash during a stop, a lost
  // execution, and a natural crash with no intent; every other end (stop, platform, a clean or explained natural exit) is Terminated
  pure def stateOf(c: str, kind: str): str =
    if (c == "failclosed" or c == "crash" or c == "lost" or c == "launch" or (c == "exit" and kind == "crash")) "Failed" else "Terminated"
  // D19, D20 (ADR-0445, ADR-0446): the intent's value carries its commit state. "probe" is a Recorded probe-kill intent (withdrawable,
  // destroys nothing), "probec" the same intent Committed; every other class is irrevocable (its record is the existing
  // RecordIntent / DestroyRunning pair). `cls` is the class the join and the record carry; `committed` is a standing intent that may
  // gate a destroying effect and is owed its completion.
  pure def cls(v: str): str = if (v == "probec") "probe" else v
  pure def committed(si: int -> str, k: int): bool = strOf(si, k, "none") != "none" and strOf(si, k, "none") != "probe"
  pure def owedKeys(si: int -> str): Set[int] = si.keys().filter(o => si.get(o) != "probe")
  pure def dropKey(m: int -> str, k: int): int -> str = m.keys().exclude(Set(k)).mapBy(j => m.get(j))
  pure def isIntentClass(c: str): bool = c == "stop" or c == "failclosed" or c == "platform" or c == "launch" or c == "probe"
  pure def carries(c: str, a: str): bool =
    if (isIntentClass(c)) a == c else if (c == "exit") a == "none" else (a == "none" or isIntentClass(a))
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
  // a tally cell is counted by the incarnation it is keyed by; no cell is ever reset
  pure def noCell: Cell = { ver: 0, count: 0, lastSeq: 0 }
  pure def cellOf(cs: int -> Cell, i: int): Cell = if (cs.keys().contains(i)) cs.get(i) else noCell
  pure def cellCnt(cs: int -> Cell, i: int): int = cellOf(cs, i).count
  // D8 pacing, D17: is the allocation slot owed a cleanup action? A stuck Pending current owes EndLaunch; a Running current owes
  // StopAllocation under a stop or withdraw intent (head Declared) or while the head is Deleting, and (D17, ADR-0443) whenever a
  // stop intent stands for it, in every workload intent and phase. Decided from rows and standing intents alone. The
  // noOwedCompletion hazard (`hz`) withholds the standing-intent case under workload intent Run.
  pure def owedRow(rs: int -> str, fl: int, stk: Set[int], ph: str, it: str, si: Set[int], hz: bool): bool = {
    val ins = inScopeOrds(rs, fl)
    val tp = maxOrdOf(ins)
    val stuckPending = rowOf(rs, tp) == "Pending" and stk.contains(tp) and ph != "Deleted"
    val standing = si.contains(tp) and not(hz and ph == "Declared" and it == "Run")
    val runningOwedStop = rowOf(rs, tp) == "Running" and (standing or ph == "Deleting" or (ph == "Declared" and it != "Run"))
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

  // guards the runs also read (a run asserts that an action is not enabled with these, because `.fail()` is usable only as a run's
  // last step): ReclaimLost's enabling condition and WithdrawIntent's
  def reclaimable(o: int): bool =
    not(down) and gone.contains(o) and BUG16.implies(not(surf.contains(o))) and rowOf(rows, o) == "Running" and not(claim.contains(o))
  // R29, D20 (ADR-0446): WithdrawIntent is an evaluation of ServiceLifecycle over a head that is Declared with workload intent Run
  // (`workload_runs`): the intent is Recorded, no arm of the target is between its record and its commit (the broker admits one
  // evaluation of a target at a time and awaits its dispatch, so `cleanReq` holds no entry for the ordinal). No `claim` and no
  // `gone` guard: the production executor reads neither (it reads the row and the key), and CommittedIntentOutlivesDestruction
  // proves a Recorded probe intent and a held slot never coexist. The withdrawIsBareClear hazard also accepts a Committed intent.
  def withdrawable(o: int): bool = {
    val v = strOf(stopIntent, o, "none")
    not(down) and rowOf(rows, o) == "Running" and (v == "probe" or (BUG20 and v == "probec"))
      and phase == "Declared" and intent == "Run" and not(cleanReq.contains(o))
  }
  // R29: ServiceLifecycle's kill over the Running current: head Declared with workload intent Run, the execution exists, and no
  // intent stands or its own Recorded ("probe") intent does. Not paced in the model (G-4's pacing is "any time later").
  def killEnabled: bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    ins0.size() > 0 and rowOf(rows, top0) == "Running" and top0 <= MAXREC and phase == "Declared" and intent == "Run"
      and (strOf(stopIntent, top0, "none") == "none" or strOf(stopIntent, top0, "none") == "probe") and not(gone.contains(top0))
      and not(held) and not(cleanReq.contains(top0))
  }
  def owedNow: bool = owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)

  action init = all {
    phase' = "Declared", inc' = 1, floor' = 0, intent' = "Run", rows' = Map(), recs' = Set(),
    cells' = Map(), refSeq' = 0,
    pend' = Set(), down' = false, crashes' = 0,
    stuck' = Set(), cleanReq' = Set(), held' = false, booted' = false, seen' = Map(),
    gone' = Set(), stopIntent' = Map(), alongside' = Map(), exitKind' = Map(), endCause' = Map(), claim' = Set(),
    ev' = Set(), unrecDestroy' = Set(), surf' = Set(), platLive' = Set(), reached' = Set(), launderedEnd' = Set(), destroyedUnder' = Set(), bareEnd' = Set(),
    hiIssued' = 0, ended' = Set(), alloc' = Set(), dupRec' = false,
    gh' = { rtally: 0, lastRef: 0 },
    conf_step' = variant("init", ()),
  }


  // ONE evaluation of WorkloadLifecycle (or, for `kill`, of the decider of a probe kill or replacement): hydrate held in-scope
  // rows, standing intents, the floor and the head intent, then either mint (persist the View, dispatch the launch) or, over an
  // allocation owed a cleanup (D8, D17), mint nothing and emit the cleanup action unless its backoff is running (`held`).
  // mode: none = Pending first row; direct = the first row is a terminal Failed row (driver rejection or fail-closed with no
  // Pending row); c2 = control-plane crash after the View write and before the first row; pending = the current is a Pending row
  // whose dispatch returned Err (V-7): no ordinal, EndLaunch emitted, in every phase and intent; stop = the current is a Running
  // row owed a stop (head Declared with a stop or withdraw intent, or Deleting, or a stop intent stands: D17): no ordinal,
  // StopAllocation emitted; kill = a Running current under workload intent Run with no intent standing: the decider emits
  // StopAllocation (it will record its intent). A held-back evaluation emits and mints nothing (it is not a separate action: the
  // action is simply not enabled while `held`). A placement the guest-network pool refuses is the separate action `Refuse`
  // (D6). Mints only when the head is Declared, the intent is Run, and no in-scope row exists or the current (highest) row is
  // terminal (the mintOverPending hazard also mints over a stuck Pending current); other non-issuing evaluations are not modelled.
  action Evaluate(mode: str): bool = {
    val ins0 = inScopeOrds(rows, floor)
    val top0 = maxOrdOf(ins0)
    val curStuck = ins0.size() > 0 and rowOf(rows, top0) == "Pending" and stuck.contains(top0)
    // D17 (ADR-0443): a Running current with a standing stop intent is owed its completion in every workload intent and phase
    // (the noOwedCompletion hazard withholds it under workload intent Run)
    val standing = committed(stopIntent, top0) and not(BUG17 and phase == "Declared" and intent == "Run")
    val curRunOwed = ins0.size() > 0 and rowOf(rows, top0) == "Running" and (standing or phase == "Deleting" or (phase == "Declared" and intent != "Run"))
    // a probe kill or replacement stop under workload intent Run (R29: head Declared), decided before any intent is committed: the
    // decider's own emission of StopAllocation over a Running current whose execution still exists. ServiceLifecycle re-emits its
    // kill over its own Recorded ("probe") intent (ADR-0446); WorkloadLifecycle owes the completion of a committed or irrevocable
    // intent only (owedKeys). `killEnabled` is the whole guard (it includes `held` and `cleanReq`)
    val isP = mode == "pending"
    val isS = mode == "stop"
    val isK = mode == "kill"
    val isC = isP or isS or isK
    val wants = ins0.size() == 0 or terminal(rowOf(rows, top0)) or (BUG8 and curStuck)
    val nxt = if (BUG2M) max2(floor, hiIssued + 1) else max2(floor, top0 + 1)
    val mkRow = mode == "none" or mode == "direct"
    val direct = mode == "direct"
    val er = endRec(recs, pend, nxt, inc, BUG1, RET, BUG3)

    all {
      not(down),
      if (isP) (curStuck and phase != "Deleted" and not(held) and not(cleanReq.contains(top0)))
      else if (isS) (curRunOwed and not(held) and not(cleanReq.contains(top0)))
      else if (isK) killEnabled
      else (phase == "Declared" and intent == "Run" and wants and nxt <= MAXORD and (mode != "c2" or crashes < MAXC)),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = if (mkRow) rows.put(nxt, if (direct) "Failed" else "Pending") else rows,
      recs' = if (direct) er.recs else recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = if (direct) er.pend else pend,
      down' = (mode == "c2"),
      crashes' = if (mode == "c2") crashes + 1 else crashes,
      stuck' = stuck,
      cleanReq' = if (isC) cleanReq.union(Set(top0)) else cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = if (mkRow) seen.put(nxt, inc) else seen,
      hiIssued' = if (BUG2M and not(isC)) max2(hiIssued, nxt) else hiIssued,
      ended' = if (direct) ended.union(Set(nxt)) else ended,
      alloc' = if (mkRow) alloc.union(Set(nxt)) else alloc,
      dupRec' = (dupRec or (direct and ended.contains(nxt))),
      gh' = gh,
      conf_step' = if (REC) variant("Evaluate", { mode: mode }) else conf_step,
    }
  }


  // the operator's stop and withdraw, and the redeploy of a stopped workload: the head intent (environment). The View entry of an
  // allocation no longer owed a cleanup is dropped by the next evaluation before it is read; the model drops it here
  action SetIntent(i: str): bool = 
    all {
      not(down),
      phase == "Declared",
      intent != i,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = i,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = (held and owedRow(rows, floor, stuck, phase, i, owedKeys(stopIntent), BUG17)),
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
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
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = if (BUG6) er.recs else recs,
      cells' = cells.put(inc, { ver: sq, count: cnt, lastSeq: sq }),
      refSeq' = sq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = if (BUG6) ended.union(Set(nxt)) else ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = { rtally: gh.rtally + 1, lastRef: sq },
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
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows.put(ord, ns),
      recs' = if (ends) er.recs else recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = if (ends) er.pend else pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = if (ns == "Running") surf.union(Set(ord)) else surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = if (ends) ended.union(Set(ord)) else ended,
      alloc' = alloc,
      dupRec' = (dupRec or (ends and ended.contains(ord))),
      gh' = gh,
      conf_step' = if (REC) variant("Launch", { ord: ord, ok: ok }) else conf_step,
    }
  }


  // D8 environment, R24 (ADR-0433, ADR-0440, ADR-0446): after WriteFirstRow(Pending) the dispatch returns an error at one of the
  // five write-failure sites; the Pending row stands, nothing crashes. The units of work of the failing site are: record the intent,
  // commit it, the effects, the failed end write, the return; they are ONE event, because nothing observes the states between them
  // (no observer event exists for a launch whose effects have not run, WorkloadLifecycle plans nothing over a launch whose dispatch
  // has not returned, and a process death inside the event reaches the state DispatchReturnsErr(ord, true) then Crash reaches).
  // `recorded = true`: the site recorded and committed its end before its first effect: the "launch" intent stands over the
  // still-Pending row (the model's one launch class stands for the five per-cause ends). `recorded = false`: the site's record or
  // commit failed (an intent-store error, charged to the fault budget): it ran no effect and wrote no row, so no intent stands.
  // The ordering "no effect precedes the commit" is a sequencing inside one atomic unit, asserted by the per-site executor tests.
  action DispatchReturnsErr(ord: int, recorded: bool): bool =
    all {
      not(down),
      rowOf(rows, ord) == "Pending",
      not(stuck.contains(ord)),
      recorded.implies(not(stopIntent.keys().contains(ord))),
      recorded or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = if (recorded) crashes else crashes + 1,
      stuck' = stuck.union(Set(ord)),
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = if (recorded) stopIntent.put(ord, "launch") else stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = if (recorded) reached.union(Set(ord)) else reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("DispatchReturnsErr", { ord: ord, recorded: recorded }) else conf_step,
    }


  // D8: the executor of the EndLaunch an evaluation emitted over a stuck Pending current (Overdrive's own action). It is the
  // only teardown or stop path for a stuck Pending. Success: Failed row and its record in one mutation, the allocation is no
  // longer owed (the View entry is dropped). Failure (environment, bounded by the fault budget): the row is unchanged, the
  // allocation is owed again and its backoff is running (`held`); an allocation no longer owed (the intent changed while the
  // action was in flight) holds no entry: the next evaluation drops it before reading it. The end carries the stop intent: the
  // action records the class "launch" (insert-if-absent) before its cleanup, and the end sets `alongside` to the standing intent.
  // ok = false models the record landed and the cleanup failed (a failed record is the existing no-change failure, not modelled
  // apart): the intent stands over the still-Pending row and a later Boot or EndLaunch ends it with the intent alongside.
  action EndLaunch(ord: int, ok: bool): bool = {
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)
    val hasI = stopIntent.keys().contains(ord)
    val ic = if (hasI) cls(strOf(stopIntent, ord, "launch")) else "launch"

    all {
      not(down),
      cleanReq.contains(ord),
      rowOf(rows, ord) == "Pending",
      stuck.contains(ord),
      ok or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = if (ok) rows.put(ord, "Failed") else rows,
      recs' = if (ok) er.recs else recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = if (ok) er.pend else pend,
      down' = down,
      crashes' = if (ok) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = cleanReq.exclude(Set(ord)),
      held' = (not(ok) and owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)),
      gone' = gone,
      stopIntent' = if (ok) dropKey(stopIntent, ord) else if (hasI) stopIntent else stopIntent.put(ord, "launch"),
      alongside' = if (ok) alongside.put(ord, ic) else alongside,
      exitKind' = exitKind,
      endCause' = if (ok) endCause.put(ord, ic) else endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = if (ok) reached.exclude(Set(ord)) else reached.union(Set(ord)),
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = if (ok) ended.union(Set(ord)) else ended,
      alloc' = alloc,
      dupRec' = (dupRec or (ok and ended.contains(ord))),
      gh' = gh,
      conf_step' = if (REC) variant("EndLaunch", { ord: ord, ok: ok }) else conf_step,
    }
  }


  // D14 (ADR-0440): the destroyer's record, its first step: one insert-if-absent of the stop intent into the intent store, over
  // the Running row the evaluation emitted StopAllocation for (cause "stop": the arm), or before the fail-closed helper's
  // destruction (cause "failclosed": the helper; a failing helper record is FailClosedStop(ord, false), which destroys anyway).
  // Success: the intent stands and nothing is destroyed yet. Failure (arm only, environment, bounded by the fault budget): the
  // arm returns before any destroying effect, the action is consumed, the row stays Running, `held` runs the backoff.
  // P-2: for "stop" and "failclosed" this action IS the destroyer's one durable write, `commit(own end)`: insert-if-absent as
  // Committed over an absent key, supersession over a Recorded "probe" (R30), no change over a standing committed intent.
  // Cause "probe" (D20, ADR-0446): ServiceLifecycle's probe kill records a withdrawable intent (state Recorded); it is committed by
  // CommitIntent before the first destroying effect. There is no workload-intent guard (R29): the record is the arm of an emission
  // already made, which executes whatever the workload intent has become since. The other classes have no Recorded state (P-2): their commit and the
  // destroying effects are this action and DestroyRunning (a standing Committed intent with nothing destroyed is "owed its completion").
  action RecordIntent(ord: int, cause: str, ok: bool): bool = 
    all {
      not(down),
      ord <= MAXREC,
      rowOf(rows, ord) == "Running",
      // R30: over a standing Recorded ("probe") intent a record of another class supersedes it with its own class (the model folds
      // the destroyer's record and commit into one action for every class but "probe"); over any other standing value a record
      // changes nothing (first committed wins), so the action is not enabled
      not(stopIntent.keys().contains(ord)) or (strOf(stopIntent, ord, "none") == "probe" and cause != "probe"),
      cause == "stop" or cause == "failclosed" or cause == "probe",
      if (cause == "failclosed") (not(cleanReq.contains(ord)) and not(gone.contains(ord)) and ok) else cleanReq.contains(ord),
      ok or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = if (ok) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = if (ok) cleanReq else cleanReq.exclude(Set(ord)),
      held' = if (ok) held else owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17),
      gone' = gone,
      stopIntent' = if (ok) stopIntent.put(ord, cause) else stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("RecordIntent", { ord: ord, cause: cause, ok: ok }) else conf_step,
    }


  // D20 (ADR-0446): the arm commits a Recorded probe intent before its first destroying effect (one conditional write of the intent
  // store). Success: the intent is Committed ("probec"), irrevocable, and owed its completion. Failure (an intent-store error,
  // environment, charged): the arm returns before any destroying effect and the action is consumed, as a failed RecordIntent. A
  // commit that meets a withdrawn key is not a separate outcome: its guard is false and the arm's next attempt records afresh.
  action CommitIntent(ord: int, ok: bool): bool =
    all {
      not(down),
      rowOf(rows, ord) == "Running",
      strOf(stopIntent, ord, "none") == "probe",
      cleanReq.contains(ord),
      ok or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = if (ok) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = if (ok) cleanReq else cleanReq.exclude(Set(ord)),
      held' = if (ok) held else owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17),
      gone' = gone,
      stopIntent' = if (ok) stopIntent.put(ord, "probec") else stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("CommitIntent", { ord: ord, ok: ok }) else conf_step,
    }


  // D20 (ADR-0446): ServiceLifecycle withdraws its Recorded probe intent when the verdict lapses (Action::WithdrawStopIntent): a
  // conditional delete of the key while it is Recorded. Enabled whenever the guard holds (the lapse of the verdict is the
  // environment's): the intent is Recorded, nothing is destroyed or being destroyed (no `gone`, no `claim`). The allocation is then
  // owed nothing by a withdrawn intent. The withdrawIsBareClear hazard ignores the commit state (and so the slot the destroying
  // effects hold): it clears a Committed intent as well.
  action WithdrawIntent(ord: int): bool = {
    val siN = dropKey(stopIntent, ord)

    all {
      withdrawable(ord),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = (held and owedRow(rows, floor, stuck, phase, intent, owedKeys(siN), BUG17)),
      gone' = gone,
      stopIntent' = siN,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("WithdrawIntent", { ord: ord }) else conf_step,
    }
  }


  // D17 (ADR-0443): the arm's destroying effects (lease retirement, Driver::stop, mTLS and network teardown, kill_scope), each
  // under a standing intent. The arm writes NO row and calls neither the hook nor the release. Success: the execution is destroyed
  // (`gone`), the supervision slot is held (`claim`) from Driver::stop and the driver reports the exit as one event (`ev`); a
  // re-drive over an already-destroyed execution adds neither. The row stays Running and the allocation stays owed, so its
  // re-emission is paced (`held`). Failure (the effects or kill_scope returned an error; environment, budget): nothing is
  // reported destroyed, the slot stays held from Driver::stop, the action is consumed and `held` runs the backoff.
  // destroyBeforeIntent (D14 hazard): enabled with no standing intent.
  action DestroyRunning(ord: int, ok: bool, clean: bool): bool = {
    val wasGone = gone.contains(ord)

    all {
      not(down),
      cleanReq.contains(ord),
      rowOf(rows, ord) == "Running",
      committed(stopIntent, ord) or ord > MAXREC or BUG14,
      // `clean = false` (the best-effort cleanup left a surface) is meaningful only for a successful first destruction
      ok or clean,
      clean or not(wasGone),
      (ok and clean) or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = if (ok and clean) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = cleanReq.exclude(Set(ord)),
      held' = owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17),
      gone' = if (ok) gone.union(Set(ord)) else gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = if (wasGone) claim else claim.union(Set(ord)),
      surf' = if (ok and clean and not(wasGone)) surf.exclude(Set(ord)) else surf,
      platLive' = platLive,
      reached' = if (wasGone) reached else reached.union(Set(ord)),
      launderedEnd' = launderedEnd,
      destroyedUnder' = if (ok and not(wasGone) and committed(stopIntent, ord)) destroyedUnder.union(Set(ord)) else destroyedUnder,
      bareEnd' = bareEnd,
      ev' = if (ok and not(wasGone)) ev.union(Set(ord)) else ev,
      unrecDestroy' = if (ok and not(committed(stopIntent, ord)) and ord <= MAXREC) unrecDestroy.union(Set(ord)) else unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("DestroyRunning", { ord: ord, ok: ok, clean: clean }) else conf_step,
    }
  }


  // D13, D15 (ADR-0439, ADR-0441): the exit observer's step, the one writer of the terminal row of an exit. It consumes the
  // exit event of a destroyed ordinal (`ev`: the stop's exit, reported once the execution is reaped) or the natural exit of a
  // live execution (Running, or a stuck Pending), reads the standing intent, and ends the row by the join (a terminal row is the
  // first-exit-wins no-op); the end appends its record by the existing rule and releases the slot and the cleanup request.
  // `kind` is the observed facts (README, "The guest's report"): "explained" is an exit that ADR-0444's table explains (the guest
  // reported a stop signal delivered and the exit is not a death by a signal the stop did not send: clean, the stop's own signal
  // or a voluntary nonzero exit; or a VMM-only report with a clear OOM read), "crash" is any other, including an exit before the
  // stop reached the workload. R27 (retention): ok = false is a failed write attempt (environment, budget): no row; the observer
  // RETAINS the event (`ev`) and keeps the claim (`claim`), the hook has fired, the execution is gone (`gone`, for a Running row),
  // and a retry is this same action with ok = true. Only a process death drops the retained event and the claim (Crash); then the
  // row stays Running and ReclaimLost ends it (D16). A store that fails for every writer for as long as it fails holds the row
  // Running; the failed attempts of a run are bounded by MAXC. The join sees a standing intent only when it is committed: a
  // Recorded probe intent ("probe") is treated as none and is removed with the end. The writer of the ended row clears the intent
  // key (D19); `clean = false` also models the failed clear (an orphan over an ended ordinal), swept at boot. It never drops an
  // exit except in the observerSkipsStopExit hazard.
  action ObserverWrite(ord: int, kind: str, ok: bool, clean: bool): bool = {
    val st0 = rowOf(rows, ord)
    val hasI = committed(stopIntent, ord)
    val ic = cls(strOf(stopIntent, ord, "none"))
    val destroyed = ev.contains(ord)
    // D15 (ADR-0441): the join of the observed exit and the standing intent. No intent: the exit as observed (class "exit").
    // An intent with an explained exit: the intent's class. An intent with a crash: the crash (the intent alongside).
    // X-1 (ADR-0444): the guest's claim of delivery (`kind = "explained"`) is EFFECTIVE only when the host's stop had reached the
    // execution (`reached`, the stop mark sampled when the host read the EXIT line); otherwise it is contradicted and the exit is
    // the exit's own (a crash). The joinTrustsGuestClaim hazard (BUG21) drops the host fact.
    val claimEffective = kind == "explained" and (BUG21 or reached.contains(ord))
    val cz = if (not(hasI)) "exit" else if (not(claimEffective) and not(BUG15)) "crash" else ic
    // D13 hazard: the exit of a destroyed ordinal under a standing intent is consumed with no effect
    val skip = BUG13 and hasI and destroyed
    val ends = not(terminal(st0)) and ok and not(skip)
    val rowsN = if (ends) rows.put(ord, stateOf(cz, kind)) else rows
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)

    all {
      not(down),
      kind == "explained" or kind == "crash",
      destroyed or (not(gone.contains(ord)) and (st0 == "Running" or (st0 == "Pending" and stuck.contains(ord)))),
      not(terminal(st0)) or ok,
      // `clean = false` (the exit's best-effort cleanup left a surface) is meaningful only while a surface exists
      clean or surf.contains(ord),
      (ok and clean) or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rowsN,
      recs' = if (ends) er.recs else recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = if (ends) er.pend else pend,
      down' = down,
      crashes' = if (ok and clean) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = if (ends) cleanReq.exclude(Set(ord)) else cleanReq,
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)),
      gone' = if (ends) gone.exclude(Set(ord)) else if (not(ok) and st0 == "Running") gone.union(Set(ord)) else gone,
      // D19 (ADR-0445): the writer of the ended row clears the key AFTER its row is durable (row first, clear second). The
      // clearBeforeRow hazard (BUG22) clears first: a row write that then fails (ok = false) has already lost the intent
      stopIntent' = if (ends and clean) dropKey(stopIntent, ord) else if (BUG22 and not(ok) and hasI) dropKey(stopIntent, ord) else stopIntent,
      alongside' = if (ends and hasI) alongside.put(ord, ic) else alongside,
      exitKind' = if (ok and not(terminal(st0))) exitKind.put(ord, kind) else exitKind,
      endCause' = if (ends) endCause.put(ord, cz) else endCause,
      claim' = if (ok) claim.exclude(Set(ord)) else claim.union(Set(ord)),
      surf' = if (clean) surf.exclude(Set(ord)) else surf,
      platLive' = platLive,
      reached' = if (ok) reached.exclude(Set(ord)) else reached,
      launderedEnd' = if (ends and hasI and cz != "crash" and not(reached.contains(ord))) launderedEnd.union(Set(ord)) else launderedEnd,
      destroyedUnder' = if (ends) destroyedUnder.exclude(Set(ord)) else destroyedUnder,
      bareEnd' = if (ends and destroyedUnder.contains(ord) and not(hasI)) bareEnd.union(Set(ord)) else bareEnd,
      ev' = if (ok) ev.exclude(Set(ord)) else ev.union(Set(ord)),
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = if (ends) ended.union(Set(ord)) else ended,
      alloc' = alloc,
      dupRec' = (dupRec or (ends and ended.contains(ord))),
      gh' = gh,
      conf_step' = if (REC) variant("ObserverWrite", { ord: ord, kind: kind, ok: ok, clean: clean }) else conf_step,
    }
  }


  // D14: the fail-closed launch helper's destruction. It records its intent first (insert-if-absent: a standing intent stands)
  // and destroys even when the record fails (fail closed outranks, `recorded = false`: an intent-store write failure,
  // environment, charged). No cleanup request is emitted (no reconciler owes the helper's destruction) and it writes no row: the
  // driver reports the exit to the observer (`ev`). The supervision slot is held only when the destruction is recorded.
  action FailClosedStop(ord: int, recorded: bool, clean: bool): bool = {
    // R30: a standing Recorded ("probe") intent is no committed intent: the helper's record supersedes it with "failclosed"; with its
    // record failing it destroys with no committed intent (the stated exposure of § 3.4d) and the stale "probe" is removed with the end
    val hasI = committed(stopIntent, ord)
    val rec2 = hasI or recorded

    all {
      not(down),
      ord <= MAXREC,
      rowOf(rows, ord) == "Running",
      not(gone.contains(ord)),
      not(cleanReq.contains(ord)),
      not(claim.contains(ord)),
      recorded or not(hasI),
      clean or surf.contains(ord),
      (recorded and clean) or crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = if (recorded and clean) crashes else crashes + 1,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone.union(Set(ord)),
      stopIntent' = if (recorded and not(hasI)) stopIntent.put(ord, "failclosed") else stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = if (rec2) claim.union(Set(ord)) else claim,
      surf' = if (clean) surf.exclude(Set(ord)) else surf,
      platLive' = platLive,
      reached' = reached.union(Set(ord)),
      launderedEnd' = launderedEnd,
      destroyedUnder' = if (rec2) destroyedUnder.union(Set(ord)) else destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev.union(Set(ord)),
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("FailClosedStop", { ord: ord, recorded: recorded, clean: clean }) else conf_step,
    }
  }


  // D16 (ADR-0442): VmReclamation's tick over a Running row whose execution no longer exists (no host surface, the supervision
  // slot free), through ReclaimAllocation and its executor. Its guards are the slot (`not(claim)`: the executor takes the slot
  // atomically) and the re-read of a non-terminal Running row over a vanished execution; it reads no emitted-but-unexecuted
  // action. The arm over a destroyed execution takes no slot (Driver::stop answers NotFound over an absent entry, and
  // DestroyRunning over a `gone` ordinal adds no `claim`), so a re-emitted stop and ReclaimLost do not exclude each other; the
  // arm's action over a row this step ended is the terminal-row no-op, so the step consumes the request (`cleanReq`). It ends
  // the row Failed with cause "lost" (`ExecutionLost`) and the standing intent alongside, and appends the record by the EndBy rule.
  action ReclaimLost(ord: int): bool = {
    // D20: a Recorded ("probe") intent is no destruction: only a committed or irrevocable intent is carried alongside
    val hasI = committed(stopIntent, ord)
    // D16 (ADR-0442): the scope read decides the class. An earlier unconfirmed reclaim killed and recorded "platform": the scope is
    // now empty and the end is the platform's (Terminated). Otherwise the execution was never ended by the platform: lost (Failed).
    val plat = strOf(stopIntent, ord, "none") == "platform"
    val cz = if (plat) "platform" else "lost"
    val rowsN = rows.put(ord, stateOf(cz, "explained"))
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)

    all {
      // `gone`, Running, no held claim; surfaceDecidesTheEnd hazard (the HEAD rule): the executor ends by the presence of a surface,
      // so only a surfaceless ordinal
      reclaimable(ord),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rowsN,
      recs' = er.recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = er.pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq.exclude(Set(ord)),
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)),
      gone' = gone.exclude(Set(ord)),
      stopIntent' = dropKey(stopIntent, ord),
      alongside' = if (hasI) alongside.put(ord, cls(strOf(stopIntent, ord, "none"))) else alongside,
      exitKind' = exitKind,
      endCause' = endCause.put(ord, cz),
      claim' = claim,
      surf' = surf.exclude(Set(ord)),
      platLive' = platLive,
      reached' = reached.exclude(Set(ord)),
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder.exclude(Set(ord)),
      bareEnd' = if (destroyedUnder.contains(ord) and not(hasI)) bareEnd.union(Set(ord)) else bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended.union(Set(ord)),
      alloc' = alloc,
      dupRec' = (dupRec or ended.contains(ord)),
      gh' = gh,
      conf_step' = if (REC) variant("ReclaimLost", { ord: ord }) else conf_step,
    }
  }


  // D8 pacing: the backoff deadline falls due (Overdrive's own timer, fair): the next evaluation over the still-owed allocation
  // emits again.
  action BackoffElapses = all {
      held,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = false,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("BackoffElapses", ()) else conf_step,
  }


  // D14, D16 (ADR-0440, ADR-0442): the host-surface case of ReclaimAllocation over a Running row whose scope holds a live task (an
  // occupied scope: `surf`, not `gone`; the executor takes the supervision slot, so it never preempts a stop in process:
  // `not(claim)`). `confirmed = false` is the steady-state busy kill (kill_scope answered ResourceBusy): it records the intent,
  // the execution is removed (`gone`), no row is written and the surface stays; the next ReclaimLost ends it. confirmed: it records PlatformReclaimed as the stop intent when none stands,
  // kills the scope and, once kill_scope returned Ok, writes the end, which is the standing intent's class (the confirmed kill is an
  // explained exit) with the intent alongside. The record is by the existing EndBy rule. (The stop and probe stoppers write no row;
  // a natural exit is ObserverWrite.)
  action EndBy(ord: int, src: str, confirmed: bool): bool = {
    val hasI = committed(stopIntent, ord)
    // the committed intent that stands, else PlatformReclaimed recorded and committed first (ADR-0440, ADR-0446; one executor step):
    // the confirmed kill is an explained exit. Over a Recorded ("probe") intent the executor supersedes it with "platform" (R30) and
    // ends with that class
    val ic = if (hasI) cls(strOf(stopIntent, ord, "none")) else "platform"
    val recordsHere = not(hasI)
    val siE = if (hasI) stopIntent else stopIntent.put(ord, "platform")
    val rowsN = if (confirmed) rows.put(ord, stateOf(ic, "explained")) else rows
    val er = endRec(recs, pend, ord, stampOf(seen, ord), BUG1, RET, BUG3)

    all {
      not(down),
      src == "reclaim",
      rowOf(rows, ord) == "Running",
      // D16 (ADR-0442): an occupied scope, a live orphan: the execution exists (not `gone`) and its surface is there. The
      // surfaceDecidesTheEnd hazard (HEAD rule) decides by the surface alone, so a destroyed execution with a leftover surface is
      // "reclaimed" as a platform kill.
      surf.contains(ord),
      BUG16 or not(gone.contains(ord)),
      not(claim.contains(ord)),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rowsN,
      recs' = if (confirmed) er.recs else recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = if (confirmed) er.pend else pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = if (confirmed) cleanReq.exclude(Set(ord)) else cleanReq,
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)),
      gone' = if (confirmed) gone.exclude(Set(ord)) else gone.union(Set(ord)),
      stopIntent' = if (confirmed) dropKey(stopIntent, ord) else siE,
      alongside' = if (confirmed) alongside.put(ord, ic) else alongside,
      exitKind' = exitKind,
      endCause' = if (confirmed) endCause.put(ord, ic) else endCause,
      claim' = claim,
      surf' = if (confirmed) surf.exclude(Set(ord)) else surf,
      platLive' = if (recordsHere and not(gone.contains(ord))) platLive.union(Set(ord)) else platLive,
      reached' = if (confirmed) reached.exclude(Set(ord)) else reached.union(Set(ord)),
      launderedEnd' = launderedEnd,
      destroyedUnder' = if (confirmed) destroyedUnder.exclude(Set(ord)) else destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = if (confirmed) ended.union(Set(ord)) else ended,
      alloc' = alloc,
      dupRec' = (dupRec or (confirmed and ended.contains(ord))),
      gh' = gh,
      conf_step' = if (REC) variant("EndBy", { ord: ord, src: src, confirmed: confirmed }) else conf_step,
    }
  }


  // the reconciler's terminal-claim re-stamp (FinalizeFailed and the other terminal-to-terminal writers)
  action Restamp(ord: int): bool = 
    all {
      not(down),
      rows.keys().contains(ord),
      terminal(rowOf(rows, ord)),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows.put(ord, "Terminated"),
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("Restamp", { ord: ord }) else conf_step,
    }


  // D1 hazard only: the separate record step
  action AppendRec(ord: int): bool = {
    val er = appendNow(recs, pend, ord, stampOf(seen, ord), RET, BUG3)

    all {
      not(down),
      pend.contains(ord),
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = er.recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = er.pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("AppendRec", { ord: ord }) else conf_step,
    }
  }


  // D4 hazard only (deleteBeforeTransaction, the previous order): the executor deletes the whole history while the head is still
  // Deleting; the head transaction follows (DeleteComplete), and a crash can fall between the two
  action RetireFirst = all {
      not(down),
      phase == "Deleting",
      recs.size() > 0 or cells.keys().size() > 0,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = Set(),
      cells' = Map(),
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("RetireFirst", ()) else conf_step,
  }


  // control-plane crash at any point between two store mutations (finite budget). An emitted cleanup action that had not run is
  // lost; the View entry written before its dispatch survives, so an allocation still owed a cleanup is held back. The slot
  // (`claim`) and the exit event in flight (`ev`) are process-local and clear; the rows, the standing intents and `gone` persist
  action Crash = all {
      not(down),
      crashes < MAXC,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = true,
      crashes' = crashes + 1,
      stuck' = stuck,
      cleanReq' = Set(),
      held' = ((held or cleanReq.size() > 0) and owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)),
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = Set(),
      surf' = surf,
      platLive' = platLive,
      reached' = Set(),
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = Set(),
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("Crash", ()) else conf_step,
  }


  // restart: the boot step reclaims every termination record and tally cell below the head's incarnation (ReclaimHistory) before
  // anything else runs, then close_lost_launches ends every Pending row Terminated (each end is one store mutation with its
  // record); anything a hazard left in `pend` is lost with the process. It ends Pending rows only: a Running row whose execution
  // no longer exists is ended by the reclamation drive (ReclaimLost, EndBy reclaim).
  action Boot: bool = {
    val pendingRows = rows.keys().filter(k => rowOf(rows, k) == "Pending")
    val recsB = recs.filter(r => r.inc >= inc)
    val er = endMany(recsB, Set(), pendingRows, seen, BUG1, RET, BUG3)
    val rowsN = rows.keys().mapBy(k => if (rowOf(rows, k) == "Pending") "Terminated" else rowOf(rows, k))
    // the close of a Pending row carries the standing intent (a launch intent a failed EndLaunch left) alongside, as its end's class
    val closedI = pendingRows.filter(k => stopIntent.keys().contains(k))
    // D19 (ADR-0445): the sweep: the entry of every ended ordinal (a row the close just ended, or an orphan a failed clear left) is
    // removed before the reclamation drive; the intent of a non-terminal row stands
    val siSwept = stopIntent.keys().filter(k => not(terminal(rowOf(rowsN, k)))).mapBy(k => stopIntent.get(k))

    all {
      down,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rowsN,
      recs' = er.recs,
      cells' = cells.keys().filter(k => k >= inc).mapBy(k => cellOf(cells, k)),
      refSeq' = refSeq,
      pend' = er.pend,
      down' = false,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = (held and owedRow(rowsN, floor, stuck, phase, intent, owedKeys(siSwept), BUG17)),
      gone' = gone,
      stopIntent' = siSwept,
      alongside' = closedI.fold(alongside, (m, k) => m.put(k, cls(strOf(stopIntent, k, "none")))),
      exitKind' = exitKind,
      endCause' = closedI.fold(endCause, (m, k) => m.put(k, cls(strOf(stopIntent, k, "none")))),
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached.filter(k => not(pendingRows.contains(k))),
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = true,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended.union(pendingRows),
      alloc' = alloc,
      dupRec' = (dupRec or pendingRows.exists(k => ended.contains(k))),
      gh' = gh,
      conf_step' = if (REC) variant("Boot", ()) else conf_step,
    }
  }


  // the operator deletes the workload; MAXINC bounds the deletions of a run (an environment budget: the head's incarnation counter
  // advances at every completion, so the state space is finite only with a bound)
  action DeleteBegin = all {
      not(down),
      phase == "Declared",
      inc < MAXINC,
      phase' = "Deleting",
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }


  // physical history the head's incarnation has outlived: a termination record or tally cell whose `inc` is below the head's
  val staleHeld: bool = recs.exists(r => r.inc < inc) or cells.keys().exists(k => k < inc)

  // completion, the head transaction (D4, D11): enabled once every row has ended (EndingAllocations); it has no precondition on the
  // presence of records or cells. It raises the floor to 1 + the highest in-scope held ordinal (as before), advances the head's
  // incarnation identity and marks the head Deleted. It touches no record or cell: the finished incarnation's history is invisible
  // from this transaction on (every reader selects by the head's identity) and is reclaimed by ReclaimHistory, in a second store
  // mutation. The stop intents of the workload are removed with it (the structural sibling removal, ADR-0440).
  action DeleteComplete: bool = {
    val ins0 = inScopeOrds(rows, floor)

    all {
      not(down),
      phase == "Deleting",
      rows.keys().forall(k => terminal(rowOf(rows, k))),
      phase' = "Deleted",
      inc' = inc + 1,
      floor' = if (ins0.size() == 0) floor else max2(floor, maxOrdOf(ins0) + 1),
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = Set(),
      cleanReq' = Set(),
      held' = false,
      gone' = gone,
      stopIntent' = Map(),
      alongside' = Map(),
      exitKind' = Map(),
      endCause' = Map(),
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = Set(),
      launderedEnd' = Set(),
      destroyedUnder' = Set(),
      bareEnd' = Set(),
      ev' = Set(),
      unrecDestroy' = Set(),
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = Set(),
      alloc' = Set(),
      dupRec' = false,
      gh' = { rtally: 0, lastRef: 0 },
      conf_step' = if (REC) variant("DeleteComplete", ()) else conf_step,
    }
  }


  // completion, the reclaim (D4, ADR-0431): one idempotent store mutation that deletes exactly the records and cells below the
  // head's incarnation, nothing at or above it. Enabled while the process is up and such history exists. The executor runs it
  // right after the head transaction; when it fails, or a Crash falls between, Boot runs it
  action ReclaimHistory = all {
      not(down),
      staleHeld,
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs.filter(r => r.inc >= inc),
      cells' = cells.keys().filter(k => k >= inc).mapBy(k => cellOf(cells, k)),
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("ReclaimHistory", ()) else conf_step,
  }


  // a redeclared workload runs (the new deploy's intent)
  action Redeclare = all {
      not(down),
      phase == "Deleted",
      phase' = "Declared",
      inc' = inc,
      floor' = floor,
      intent' = "Run",
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
      phase' = phase,
      inc' = inc,
      floor' = floor,
      intent' = intent,
      rows' = rows,
      recs' = recs,
      cells' = cells,
      refSeq' = refSeq,
      pend' = pend,
      down' = down,
      crashes' = crashes,
      stuck' = stuck,
      cleanReq' = cleanReq,
      held' = held,
      gone' = gone,
      stopIntent' = stopIntent,
      alongside' = alongside,
      exitKind' = exitKind,
      endCause' = endCause,
      claim' = claim,
      surf' = surf,
      platLive' = platLive,
      reached' = reached,
      launderedEnd' = launderedEnd,
      destroyedUnder' = destroyedUnder,
      bareEnd' = bareEnd,
      ev' = ev,
      unrecDestroy' = unrecDestroy,
      booted' = false,
      seen' = seen,
      hiIssued' = hiIssued,
      ended' = ended,
      alloc' = alloc,
      dupRec' = dupRec,
      gh' = gh,
      conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  // The step relation: every action production can take at HEAD (RetireFirst is the D4 hazard's only).
  action step = any {
    all { nondet mode = Set("none", "direct", "c2", "pending", "stop", "kill").oneOf(); Evaluate(mode) },
    all { nondet i = Set("Run", "Stopped", "Withdrawn").oneOf(); SetIntent(i) },
    Refuse,
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); Launch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet recorded = Set(true, false).oneOf(); DispatchReturnsErr(ord, recorded) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); EndLaunch(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet cause = Set("stop", "failclosed", "probe").oneOf(); nondet ok = Set(true, false).oneOf(); RecordIntent(ord, cause, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); CommitIntent(ord, ok) },
    all { nondet ord = 1.to(MAXORD).oneOf(); WithdrawIntent(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet ok = Set(true, false).oneOf(); nondet clean = Set(true, false).oneOf(); DestroyRunning(ord, ok, clean) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet kind = Set("explained", "crash").oneOf(); nondet ok = Set(true, false).oneOf(); nondet clean = Set(true, false).oneOf(); ObserverWrite(ord, kind, ok, clean) },
    BackoffElapses,
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet confirmed = Set(true, false).oneOf(); EndBy(ord, "reclaim", confirmed) },
    all { nondet ord = 1.to(MAXORD).oneOf(); nondet recorded = Set(true, false).oneOf(); nondet clean = Set(true, false).oneOf(); FailClosedStop(ord, recorded, clean) },
    all { nondet ord = 1.to(MAXORD).oneOf(); ReclaimLost(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); Restamp(ord) },
    all { nondet ord = 1.to(MAXORD).oneOf(); AppendRec(ord) },
    all { BUG4, RetireFirst },
    Crash, Boot, DeleteBegin, DeleteComplete, ReclaimHistory, Redeclare, Idle,
  }

  // ---- Overdrive's own actions, the only ones given fairness (liveness) --------------------------------------------
  // teardown of a launch in flight: the delete handler's lane supersession of a Pending row whose dispatch did not return an
  // error (inside its evaluation). A Running row is ended by StopAllocation through our tick (fOwed), its executor
  // (fRecordIntent, fDestroy) and the observer (fObserver), paced; a stuck Pending is ended by EndLaunch alone, in every phase and
  // intent.
  action fTeardown = {
    nondet o = rows.keys().filter(k => rowOf(rows, k) == "Pending" and not(stuck.contains(k))).oneOf()
    all { phase == "Deleting", Launch(o, true) }
  }
  action fComplete = DeleteComplete
  action fBoot = Boot   // our process restart after a crash, which runs the reclaim
  // D8: our reconcile ticks over an allocation owed a cleanup, the executors of the actions they emit (the success outcome; a
  // failure is the environment's, bounded by the fault budget), and the pacing deadline (our own timer)
  action fEvalPending = Evaluate("pending")
  // R29, R30 (item 17): ONE fair evaluation action for what WorkloadLifecycle and ServiceLifecycle owe at one resync pass. Either
  // the owed completion of a stop (Evaluate("stop"): a stop owed by desired state, or a committed or irrevocable intent standing, in
  // every workload intent and phase) or ServiceLifecycle's re-emission of its kill over its own standing Recorded ("probe") intent
  // (enabled only under head Declared and workload intent Run). The disjunction is enabled continuously whatever the operator does
  // to the workload intent, so toggling it forever cannot starve it. No fairness on WithdrawIntent (the lapse of the verdict is the
  // environment's), SetIntent, DeleteBegin or a fresh kill over no standing intent (its trigger is the probe verdict).
  action fOwed = any {
    Evaluate("stop"),
    all { strOf(stopIntent, maxOrdOf(inScopeOrds(rows, floor)), "none") == "probe", Evaluate("kill") },
  }
  action fEndLaunch = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Pending").oneOf()
    EndLaunch(o, true)
  }
  // D14: the arm's record (its first step) and D17 its destroying effects, success outcomes
  action fRecordIntent = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Running" and (strOf(stopIntent, k, "none") == "none" or strOf(stopIntent, k, "none") == "probe") and k <= MAXREC).oneOf()
    RecordIntent(o, "stop", true)
  }
  // D20: the arm's commit of a Recorded probe intent (success outcome); the lapse of the verdict (WithdrawIntent) is the environment's
  action fCommitIntent = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Running" and strOf(stopIntent, k, "none") == "probe").oneOf()
    CommitIntent(o, true)
  }
  action fDestroy = {
    nondet o = cleanReq.filter(k => rowOf(rows, k) == "Running" and (committed(stopIntent, k) or k > MAXREC or BUG14)).oneOf()
    DestroyRunning(o, true, true)
  }
  // D13: the exit observer's write of the exit event of a destroyed execution (the driver reports an exit it observed)
  action fObserver = {
    nondet o = ev.oneOf()
    ObserverWrite(o, "explained", true, true)
  }
  // D16: VmReclamation's resync pass and boot drive (Overdrive's own tick) over a Running row whose execution no longer exists
  action fReclaimLost = {
    nondet o = gone.oneOf()
    ReclaimLost(o)
  }
  action fBackoff = BackoffElapses

  // ------------------------------------------------------------------ derived count (D2) and invariants
  val first: int = max2(floor, 1)
  val ins: Set[int] = inScopeOrds(rows, floor)
  val top: int = maxOrdOf(ins)
  // D10/D11 (ADR-0435, ADR-0437): the visible records are the newest RET records of the head's incarnation, selected from the
  // physical set by the head's identity (a record or cell of a finished incarnation that is not yet reclaimed is invisible).
  // The visibleFromPhysical hazard replaces the reader with the physical set.
  val wvisR: Set[TermRec] = if (BUG10) recs else visRecs(recs, inc, RET)
  val wvis: Set[int] = ordsOf(wvisR)
  // the ordinals of the head's incarnation that the writer holds
  val recOrds: Set[int] = ordsOf(ofInc(recs, inc))
  // the incarnations whose tally cell the reader counts: the head's (visibleFromPhysical: every cell)
  val visCells: Set[int] = if (BUG10) cells.keys() else Set(inc)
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
  // D14, D17, D20: a standing stop intent (committed or Recorded) whose allocation has not ended
  val standingOpen: bool = stopIntent.keys().exists(o => not(terminal(rowOf(rows, o))))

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
  val HeldOnlyWhileOwed: bool = not(held) or owedRow(rows, floor, stuck, phase, intent, owedKeys(stopIntent), BUG17)

  // D15, D19 (ADR-0441, ADR-0445): an end that stood under a committed intent carries that intent alongside (the row's
  // `stop_intent`, the record's copy), whichever writer ended it: the observer, the platform's reclamation or the lost-execution
  // end. The writer of the ended row removes the intent key, so the invariant reads what survives the end: an end whose cause is an
  // intent class (stop, failclosed, platform, launch, probe) carries exactly that class alongside; an end observed as it was (exit)
  // carries none; a crash or lost end carries none, or the intent that was committed at the end.
  val EndCarriesStandingIntent: bool =
    endCause.keys().forall(o => carries(endCause.get(o), strOf(alongside, o, "none")))
  // D15: a crash observed during a stop is never recorded as the stop: an exit the observer consumed under a committed intent
  // (an intent stands alongside the end) whose kind was a crash has the cause "crash"
  val CrashStaysVisible: bool =
    exitKind.keys().forall(o => not(alongside.keys().contains(o)) or exitKind.get(o) != "crash" or strOf(endCause, o, "none") == "crash")
  // D13 (ADR-0439): an exit the observer consumed (its write landed) is never recorded as a lost execution
  val ExitRecordedAsObserved: bool = exitKind.keys().forall(o => strOf(endCause, o, "none") != "lost")
  // D14 (ADR-0440): the destroy follows the record: the arm never destroys an execution with no committed intent (an unrecorded
  // fail-closed destruction and a natural exit whose write was exhausted are not the arm's destruction; an ordinal beyond MAXREC
  // is outside the modelled cause protocol)
  val IntentBeforeDestruction: bool = unrecDestroy.size() == 0
  // D16 (ADR-0442): a "platform" intent is recorded only over a live execution (an occupied scope). A natural exit or a stop whose
  // end was never written is never recorded as a platform kill, whatever surface it left. Read over what survives the end (D19):
  // the standing intent or the intent carried alongside
  val PlatformIntentNamesLiveExecution: bool =
    stopIntent.keys().union(alongside.keys()).forall(o =>
      (strOf(stopIntent, o, "none") != "platform" and strOf(alongside, o, "none") != "platform") or platLive.contains(o))
  // D20 (ADR-0446): an execution whose destroying effects began (the slot is held) and that is not yet reported destroyed has a
  // committed or irrevocable intent: a Recorded intent is never over a started destruction, so its withdrawal never leaves a
  // held slot over a Running row with no intent
  val CommittedIntentOutlivesDestruction: bool =
    claim.exclude(gone).forall(o => rowOf(rows, o) != "Running" or committed(stopIntent, o))
  // X-1 (ADR-0444, ADR-0441): a crash is never recorded as the stop's explained end unless the host's stop reached the execution:
  // the guest's claim of delivery is contradicted by the host's stop mark when the stop never reached it, so no end the observer
  // wrote under an intent class has an unreached ordinal behind it (a crash before the stop reached the guest stays a crash)
  val CrashNeverLaunderedAsStop: bool = launderedEnd.size() == 0
  // D16, D19 (ADR-0442, ADR-0445): an intent that destroyed an execution stands until the row of its end is durable (row first,
  // clear second), so whichever writer ends the allocation (the observer, reclamation, the lost-execution rule) finds it and
  // carries it alongside: no end of an execution a committed intent destroyed is written with no intent standing (`bareEnd`)
  val EndCarriesDestroyingIntent: bool = bareEnd.size() == 0
  // D19 (ADR-0445): immediately after Boot no ended ordinal has a standing intent (the sweep)
  val OrphanIntentSweptAtBoot: bool =
    not(booted) or stopIntent.keys().forall(o => not(terminal(rowOf(rows, o))))

  val Safety: bool = and {
    EndCarriesStandingIntent, CrashStaysVisible, ExitRecordedAsObserved, IntentBeforeDestruction,
    PlatformIntentNamesLiveExecution, CommittedIntentOutlivesDestruction, OrphanIntentSweptAtBoot,
    CrashNeverLaunderedAsStop, EndCarriesDestroyingIntent,
    ExactCount, ExactRestarts, NoHiddenTermination, WindowIsNewest, Bounded, OneRecordPerAllocation,
    RecordIffEnded, DenseOrdinals, LowerAllocationsEnded, IncarnationScoped,
    ExactRefusals, LastRefusalIsNewest, RefusalsOutsideTerminations,
    StaleReclaimedAfterBoot, HeldOnlyWhileOwed,
  }

  val allVars = (phase, inc, floor, intent, rows, recs, cells, refSeq, pend, down, crashes, stuck, cleanReq, held, booted, seen, hiIssued, ended, alloc, dupRec, gh, gone, stopIntent, alongside, exitKind, endCause, claim, ev, unrecDestroy, surf, platLive, reached, launderedEnd, destroyedUnder, bareEnd, conf_step)

  // D8, D4: a deletion eventually completes (the head transaction), with fairness only on Overdrive's own actions: the teardown
  // of launches in flight, our tick over a stuck Pending or a Running row owed a stop, the executors of the actions it emits, the
  // observer's write of an exit it observed, the reclamation tick, the pacing timer, the head transaction and boot. Executor and
  // observer failures and crashes are the environment's (finite budget).
  temporal FairDelete = and {
    weakFair(fTeardown, allVars), weakFair(fComplete, allVars), weakFair(fBoot, allVars),
    weakFair(fEvalPending, allVars), weakFair(fEndLaunch, allVars),
    weakFair(fOwed, allVars), weakFair(fRecordIntent, allVars), weakFair(fDestroy, allVars), weakFair(fObserver, allVars),
    weakFair(fBackoff, allVars), weakFair(fReclaimLost, allVars),
  }
  // D8: our reconcile tick over a stuck Pending current, the executor of its EndLaunch, the pacing timer and boot; nothing else.
  // The teardown is NOT fair here: a stuck Pending is ended by EndLaunch alone, in every phase and intent.
  temporal FairPending = and {
    weakFair(fBoot, allVars), weakFair(fEvalPending, allVars), weakFair(fEndLaunch, allVars), weakFair(fBackoff, allVars),
  }
  // D16, D17 (ADR-0442, ADR-0443): fairness on Overdrive's own actions only: the reclamation tick, our reconcile tick that
  // re-plans an owed stop and the arm's executor steps it emits, the observer's write of an exit the driver reported, the
  // pacing timer and boot. The destruction itself, the failed writes and the crashes are the environment's (finite budget MAXC).
  // The reclamation pass is a periodic level trigger (every 30 s). Its guard (`gone`, Running, no `claim`, up) is stable: only a
  // Crash (budget MAXC) interrupts it and Boot restores it, and a re-emitted stop does not disable it (ReclaimLost reads no
  // `cleanReq`), so the pass is weakly fair. A launch intent over a stuck Pending is completed by our tick and its executor.
  temporal FairStop = and {
    weakFair(fReclaimLost, allVars), weakFair(fBoot, allVars), weakFair(fOwed, allVars), weakFair(fRecordIntent, allVars),
    weakFair(fDestroy, allVars), weakFair(fObserver, allVars), weakFair(fBackoff, allVars),
    weakFair(fEvalPending, allVars), weakFair(fEndLaunch, allVars), weakFair(fCommitIntent, allVars),
  }
  temporal L_LOST_ENDED = FairStop.implies(always((gone.size() > 0).implies(eventually(gone.size() == 0))))
  // R29, R30 (item 17): per ordinal, a standing committed or irrevocable intent (any class but a Recorded "probe") leads to the
  // ordinal's end; a standing Recorded "probe" leads to the ordinal's end or to the intent no longer standing (withdrawn, or
  // superseded or committed by an arm)
  temporal L_STOP_COMPLETES = FairStop.implies(1.to(MAXORD).forall(o => always(and {
    committed(stopIntent, o).implies(eventually(terminal(rowOf(rows, o)))),
    (strOf(stopIntent, o, "none") == "probe").implies(eventually(terminal(rowOf(rows, o)) or strOf(stopIntent, o, "none") != "probe")),
  })))
  temporal L_DELETE_COMPLETES = FairDelete.implies(always((phase == "Deleting").implies(eventually(phase == "Deleted"))))
  temporal L_PENDING_ENDED = FairPending.implies(always(curStuckPending.implies(eventually(not(curStuckPending)))))

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // D3: a crash loop beyond the window keeps the newest RET records and the exact count (natural exits, no intent standing)
  run CrashLoopBeyondWindowKeepsCount = init
    .then(Evaluate("none")).then(Launch(1, true)).then(ObserverWrite(1, "crash", true, true))
    .then(Evaluate("none")).then(Launch(2, true)).then(ObserverWrite(2, "crash", true, true))
    .expect(recOrds == Set(1, 2) and termCnt == 2 and rowOf(rows, 1) == "Failed")
    .then(Evaluate("none")).then(Launch(3, true)).then(ObserverWrite(3, "crash", true, true))
    .then(Evaluate("none")).then(Launch(4, true)).then(ObserverWrite(4, "crash", true, true))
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

  // D1, D13-D15: the three stoppers (an operator stop, a probe kill, platform reclamation) each end one allocation with exactly
  // one record, written by the observer (the first two: the join of the exit and the recorded intent) or by the reclamation
  // executor (the third, which records PlatformReclaimed first); the successor is a later ordinal
  run NonExitSourcesRecorded = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, true))
    .expect(rowOf(rows, 1) == "Running" and gone == Set(1) and ev == Set(1) and claim == Set(1) and recOrds == Set())
    .then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and termCnt == 1 and restartCnt == 0 and endCause.get(1) == "stop"
            and alongside.get(1) == "stop" and gone == Set() and claim == Set() and ev == Set() and Safety)
    .then(SetIntent("Run")).then(Evaluate("none")).then(Launch(2, true))
    .expect(rowOf(rows, 2) == "Running" and recOrds == Set(1) and termCnt == 1 and restartCnt == 1 and Safety)
    .then(EndBy(2, "reclaim", true))
    .expect(recOrds == Set(1, 2) and termCnt == 2 and tally == 2 and not(dupRec) and endCause.get(2) == "platform" and Safety)
    .then(Evaluate("none")).then(Launch(3, true)).then(Evaluate("kill"))
    .then(RecordIntent(3, "stop", true)).then(DestroyRunning(3, true, true)).then(ObserverWrite(3, "explained", true, true))
    .expect(recOrds == Set(2, 3) and termCnt == 3 and tally == 3 and restartCnt == 2 and endCause.get(3) == "stop" and not(dupRec) and Safety)

  // D1: a terminal-to-terminal re-stamp appends no record and does not change the count
  run RestampAddsNoRecord = init
    .then(Evaluate("none")).then(Launch(1, false))
    .expect(recOrds == Set(1) and not(dupRec) and termCnt == 1)
    .then(Restamp(1))
    .expect(recOrds == Set(1) and not(dupRec) and termCnt == 1 and restartCnt == 0 and Safety)

  // D1, D15: a natural exit lands between the record and the kill: the observer writes the exit as observed (a crash, its own
  // end), the intent alongside, one record; the stop's effects then find a terminal row and are not enabled
  run RaceExitVsStopOneRecord = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true))
    .then(ObserverWrite(1, "crash", true, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and not(dupRec) and termCnt == 1 and tally == 1 and endCause.get(1) == "crash"
            and alongside.get(1) == "stop" and cleanReq == Set() and Safety)
    .then(DestroyRunning(1, true, true))
    .fail()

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
    .then(Evaluate("none")).then(Launch(1, true)).then(ObserverWrite(1, "explained", true, true))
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
    .then(Evaluate("none")).then(Launch(3, true)).then(ObserverWrite(3, "explained", true, true))
    .expect(rowOf(rows, 3) == "Terminated" and recOrds == Set(3) and termCnt == 1 and tally == 1 and Safety)

  // D4, D11: a crash falls between the head transaction and the reclaim. The finished incarnation's records and cell stay on
  // disk, invisible; boot reclaims them before anything else runs; the redeclared workload shows counts 0 and holds no record or
  // cell below its identity.
  run CrashBetweenCompletionTransactionAndReclaim = init
    .then(Evaluate("none")).then(Launch(1, true)).then(ObserverWrite(1, "explained", true, true))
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
    .then(Evaluate("none")).then(DispatchReturnsErr(1, true))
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
    .then(Evaluate("none")).then(DispatchReturnsErr(1, true))
    .then(SetIntent("Stopped"))
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 1) == "Pending" and intent == "Stopped" and not(rows.keys().contains(2)) and recOrds == Set() and Safety)
    .then(EndLaunch(1, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and not(curStuckPending) and Safety)
    .then(SetIntent("Run"))
    .then(Evaluate("none")).then(DispatchReturnsErr(2, true))
    .then(DeleteBegin)
    .then(Evaluate("pending"))
    .expect(rowOf(rows, 2) == "Pending" and phase == "Deleting" and curStuckPending and Safety)
    .then(EndLaunch(2, true))
    .expect(rowOf(rows, 2) == "Failed" and recOrds == Set(1, 2) and not(curStuckPending) and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set({ inc: 1, ord: 1 }, { inc: 1, ord: 2 }) and floor == 3 and inc == 2 and Safety)
    .then(ReclaimHistory)
    .expect(phase == "Deleted" and recs == Set() and not(staleHeld) and Safety)

  // D8: the exit observer ends a stuck Pending row first (the dispatch returned Err and the row stands): the row is terminal with
  // one record, the EndLaunch an evaluation emitted is no longer enabled, and nothing is owed. The failing site's committed
  // "launch" intent stands over the row, so the join ends it with the intent's class (Failed, "launch") and the writer of the
  // ended row clears the key
  run ExitVsEndLaunchOneRecord = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1, true))
    .then(Evaluate("pending"))
    .expect(cleanReq == Set(1) and rowOf(rows, 1) == "Pending" and Safety)
    .then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Failed" and endCause.get(1) == "launch" and alongside.get(1) == "launch" and stopIntent == Map()
            and recOrds == Set(1) and cleanReq == Set() and not(held) and Safety)
    .then(EndLaunch(1, true))
    .fail()

  // D6: a refused placement is counted on its own cell and its newest cause is shown (the cell's newest sequence), writes no row
  // and consumes no ordinal, and the count of terminations and restarts do not move; the finished incarnation's cell is invisible
  // from the head transaction on and reclaimed after it
  run RefusalRecordedNotCounted = init
    .then(Refuse)
    .expect(refCnt == 1 and lastRefShown == 1 and rows.keys().size() == 0 and alloc == Set() and recs == Set()
            and termCnt == 0 and restartCnt == 0 and Safety)
    .then(Refuse)
    .expect(refCnt == 2 and lastRefShown == 2 and gh.rtally == 2 and gh.lastRef == 2 and rows.keys().size() == 0 and termCnt == 0 and Safety)
    .then(Evaluate("none")).then(Launch(1, true)).then(ObserverWrite(1, "explained", true, true))
    .then(Evaluate("none")).then(Launch(2, true))
    .expect(alloc == Set(1, 2) and DenseOrdinals and termCnt == 1 and restartCnt == 1 and refCnt == 2 and lastRefShown == 2 and Safety)
    .then(ObserverWrite(2, "explained", true, true))
    .then(DeleteBegin)
    .expect(refCnt == 2 and lastRefShown == 2 and phase == "Deleting" and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and refCnt == 0 and cells.keys() == Set(1) and staleHeld and Safety)
    .then(ReclaimHistory)
    .expect(not(staleHeld) and cells == Map() and recs == Set() and Safety)
    .then(Redeclare)
    .expect(refCnt == 0 and lastRefShown == 0 and termCnt == 0 and Safety)

  // D8 pacing (ADR-0433), D17: a persistent cleanup failure is paced. The cleanup of a stuck Pending launch fails twice with the
  // deadline falling due between, then succeeds; the successor exists only after the row ended. The same for a Running row owed a
  // stop under a stop intent: the arm's destroying effects fail twice, then succeed; the row ends when the observer writes the
  // stop's exit. While the retry memory is held, no evaluation emits and none mints.
  run PersistentCleanupFailurePaced = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1, true))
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
    .then(RecordIntent(2, "stop", true))
    .then(DestroyRunning(2, false, true))
    .expect(rowOf(rows, 2) == "Running" and held and cleanReq == Set() and gone == Set() and recOrds == Set(1) and HeldOnlyWhileOwed and Safety)
    .then(BackoffElapses)
    .then(Evaluate("stop")).then(DestroyRunning(2, false, true))
    .expect(rowOf(rows, 2) == "Running" and held and recOrds == Set(1) and Safety)
    .then(BackoffElapses)
    .then(Evaluate("stop")).then(DestroyRunning(2, true, true))
    .expect(rowOf(rows, 2) == "Running" and gone == Set(2) and ev == Set(2) and held and recOrds == Set(1) and Safety)
    .then(ObserverWrite(2, "explained", true, true))
    .expect(rowOf(rows, 2) == "Terminated" and recOrds == Set(1, 2) and termCnt == 2 and not(held) and cleanReq == Set() and Safety)
    .then(SetIntent("Run"))
    .then(Evaluate("none"))
    .expect(rowOf(rows, 3) == "Pending" and LowerAllocationsEnded and DenseOrdinals and termCnt == 2 and restartCnt == 2 and Safety)

  // D16 (ADR-0442): the fail-closed helper destroys the execution and its record fails (it destroys anyway): no intent stands, no
  // slot is held, the row stays Running (the helper writes no row). VmReclamation's tick ends it, once, as lost; the observer's
  // later write of the same exit finds a terminal row and leaves the record set unchanged
  run LostExecutionEndedOnce = init
    .then(Evaluate("none")).then(Launch(1, true)).then(FailClosedStop(1, false, true))
    .expect(gone == Set(1) and rowOf(rows, 1) == "Running" and cleanReq == Set() and claim == Set() and ev == Set(1) and recOrds == Set()
            and stopIntent == Map() and IntentBeforeDestruction and Safety)
    .then(ReclaimLost(1))
    .expect(gone == Set() and rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and tally == 1 and not(dupRec)
            and endCause.get(1) == "lost" and Safety)
    .then(ObserverWrite(1, "explained", true, true))
    .expect(recOrds == Set(1) and termCnt == 1 and tally == 1 and not(dupRec) and rowOf(rows, 1) == "Failed" and endCause.get(1) == "lost"
            and ev == Set() and Safety)
    .then(DestroyRunning(1, true, true))
    .fail()

  // D14, D17 (ADR-0440, ADR-0443): a stop intent that stands under workload intent Run (a replacement or a probe kill: no operator
  // stop) is owed its completion. The arm records its intent, its destroying effects fail and the process dies; the slot is
  // process-local and clears and the intent stands. After boot the next evaluation owes the destruction again (D17, in every
  // workload intent: `th-hazard-no-owed-completion`); the arm re-drives it, the driver reports the exit and the observer ends the
  // row with the stopper's class and the intent alongside, and the writer of the ended row clears the key
  run StoppedAllocationEndsWithStoppersCauseAfterRestart = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .expect(cleanReq == Set(1) and intent == "Run" and stopIntent == Map())
    .then(RecordIntent(1, "stop", true))
    .expect(stopIntent.get(1) == "stop" and rowOf(rows, 1) == "Running" and gone == Set() and intent == "Run")
    .then(DestroyRunning(1, false, true))
    .expect(gone == Set() and claim == Set(1) and rowOf(rows, 1) == "Running" and held and recOrds == Set())
    .then(Crash)
    .expect(down and claim == Set() and gone == Set() and stopIntent.get(1) == "stop" and Safety)
    .then(Boot)
    .expect(not(down) and held and cleanReq == Set() and rowOf(rows, 1) == "Running" and intent == "Run")
    .then(BackoffElapses).then(Evaluate("stop"))
    .expect(cleanReq == Set(1) and rowOf(rows, 1) == "Running" and intent == "Run")
    .then(DestroyRunning(1, true, true))
    .then(ObserverWrite(1, "explained", true, true))
    .expect(gone == Set() and claim == Set() and rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and termCnt == 1 and tally == 1
            and endCause.get(1) == "stop" and alongside.get(1) == "stop" and stopIntent == Map() and EndCarriesStandingIntent
            and not(standingOpen) and not(dupRec) and Safety)

  // D14 (ADR-0440 item 6): the arm's record fails; nothing is destroyed and the arm's destroying effects are not enabled: the row
  // stays Running, nothing is gone, the action is consumed and re-emitted after the backoff, and the next attempt records,
  // destroys and the observer ends the row
  run IntentWriteFailsBeforeArmDestroys = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", false))
    .expect(rowOf(rows, 1) == "Running" and stopIntent == Map() and gone == Set() and cleanReq == Set() and held and recOrds == Set()
            and IntentBeforeDestruction and Safety)
    .then(BackoffElapses).then(Evaluate("stop")).then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, true))
    .then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and stopIntent == Map() and gone == Set() and recOrds == Set(1) and endCause.get(1) == "stop"
            and alongside.get(1) == "stop" and Safety)

  // D15 (ADR-0441): a workload that crashes while it is being stopped is recorded as the crash, not as the stop: the observer
  // joins the crash with the standing intent, the end is Failed with the cause "crash" and the intent alongside
  run CrashDuringStopStaysVisible = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, true))
    .then(ObserverWrite(1, "crash", true, true))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and endCause.get(1) == "crash" and exitKind.get(1) == "crash"
            and alongside.get(1) == "stop" and CrashStaysVisible and EndCarriesStandingIntent and Safety)

  // D8, D14, R24 (ADR-0433, ADR-0440): the failing launch site records and commits its end before its effects (the "launch" intent
  // stands over the still-Pending row after the dispatch returned); the process dies; boot closes the Pending row and the end
  // carries the intent alongside (one record); the closer removes the key
  run LaunchEndedAfterCrashCarriesIntent = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1, true))
    .expect(stopIntent.get(1) == "launch" and rowOf(rows, 1) == "Pending" and Safety)
    .then(Crash).then(Boot)
    .expect(rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and termCnt == 1 and tally == 1 and not(dupRec)
            and stopIntent == Map() and endCause.get(1) == "launch" and alongside.get(1) == "launch" and EndCarriesStandingIntent and Safety)

  // R24 (ADR-0433, ADR-0446): the failing launch site's record or commit failed: it ran no effect and wrote no row, so no intent
  // stands and nothing was destroyed (the site's one event is charged to the fault budget); the next evaluation emits EndLaunch,
  // which records the "launch" intent itself and ends the row with it alongside
  run LaunchSiteRecordFailsNothingDestroyedEndedByEndLaunch = init
    .then(Evaluate("none")).then(DispatchReturnsErr(1, false))
    .expect(rowOf(rows, 1) == "Pending" and stopIntent == Map() and crashes == 1 and gone == Set() and Safety)
    .then(Evaluate("pending"))
    .expect(cleanReq == Set(1))
    .then(EndLaunch(1, true))
    .expect(rowOf(rows, 1) == "Failed" and endCause.get(1) == "launch" and alongside.get(1) == "launch" and recOrds == Set(1) and termCnt == 1
            and stopIntent == Map() and Safety)

  // D16, R27 (ADR-0442): a natural exit whose observer write fails retains the event and keeps the claim (no reclamation meanwhile);
  // the observer dies with its retained event and its cleanup left a surface: after boot the scope read finds no live task, so
  // the end is lost, never a platform kill, with no intent alongside (none stood)
  run NaturalExitObserverDiesLeftoverSurfaceEndsLost = init
    .then(Evaluate("none")).then(Launch(1, true))
    .then(ObserverWrite(1, "explained", false, false))
    .expect(rowOf(rows, 1) == "Running" and claim == Set(1) and ev == Set(1) and gone == Set(1) and surf == Set(1) and not(reclaimable(1)) and Safety)
    .then(Crash).then(Boot)
    .expect(claim == Set() and ev == Set() and gone == Set(1) and reclaimable(1))
    .then(ReclaimLost(1))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and endCause.get(1) == "lost" and not(alongside.keys().contains(1))
            and gone == Set() and surf == Set() and platLive == Set() and Safety)

  // D16: the stop destroyed the execution and its cleanup left a surface, then the process died before the exit was written: after
  // boot the scope holds no live task, so the end is lost with the standing "stop" intent alongside
  run StopThenCrashLeftoverSurfaceEndsLostWithIntent = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, false))
    .expect(gone == Set(1) and surf == Set(1) and rowOf(rows, 1) == "Running" and Safety)
    .then(Crash).then(Boot)
    .then(ReclaimLost(1))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and endCause.get(1) == "lost" and alongside.get(1) == "stop"
            and surf == Set() and EndCarriesStandingIntent and Safety)

  // D16, D17: a re-emitted stop over an execution that no longer exists destroys nothing (a no-op); the reclamation ends the row once,
  // as lost, with the intent alongside; a later arm action over the ended row is not enabled
  run RetriedStopOverGoneExecutionEndsOnceLost = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, true))
    .then(Crash).then(Boot)
    .expect(rowOf(rows, 1) == "Running" and gone == Set(1) and claim == Set() and ev == Set() and surf == Set() and Safety)
    .then(BackoffElapses).then(Evaluate("stop"))
    .then(DestroyRunning(1, true, true))
    .expect(gone == Set(1) and claim == Set() and ev == Set() and cleanReq == Set() and rowOf(rows, 1) == "Running" and Safety)
    .then(ReclaimLost(1))
    .expect(rowOf(rows, 1) == "Failed" and recOrds == Set(1) and termCnt == 1 and tally == 1 and not(dupRec)
            and endCause.get(1) == "lost" and alongside.get(1) == "stop" and Safety)
    .then(DestroyRunning(1, true, true))
    .fail()

  // D16: a platform kill of a live orphan met a busy scope (the steady-state busy kill): the intent is recorded, no row is written,
  // the surface stays; once the scope is empty the next reclamation ends it as the platform's end with the platform intent alongside
  run PlatformKillBusyThenEmptyEndsPlatform = init
    .then(Evaluate("none")).then(Launch(1, true))
    .then(EndBy(1, "reclaim", false))
    .expect(rowOf(rows, 1) == "Running" and stopIntent.get(1) == "platform" and platLive == Set(1) and gone == Set(1) and surf == Set(1)
            and recOrds == Set() and PlatformIntentNamesLiveExecution and Safety)
    .then(ReclaimLost(1))
    .expect(rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and termCnt == 1 and endCause.get(1) == "platform" and alongside.get(1) == "platform"
            and surf == Set() and gone == Set() and not(dupRec) and EndCarriesStandingIntent and Safety)

  // D14, D16 (ADR-0440, ADR-0442): platform reclamation of a live (occupied-scope) allocation records its intent first. Over a standing
  // "stop" intent the end is the standing class; over none, PlatformReclaimed is recorded and is the end's class
  run PlatformReclaimRecordsIntentFirst = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true))
    .then(EndBy(1, "reclaim", true))
    .expect(rowOf(rows, 1) == "Terminated" and stopIntent == Map() and endCause.get(1) == "stop" and alongside.get(1) == "stop"
            and recOrds == Set(1) and Safety)
    .then(SetIntent("Run")).then(Evaluate("none")).then(Launch(2, true))
    .then(EndBy(2, "reclaim", true))
    .expect(rowOf(rows, 2) == "Terminated" and stopIntent == Map() and endCause.get(2) == "platform" and alongside.get(2) == "platform"
            and recOrds == Set(1, 2) and termCnt == 2 and EndCarriesStandingIntent and Safety)

  // R27 (ADR-0439): the observer's write fails; it retains the event and keeps the claim, the row stays Running, nothing is
  // reclaimed meanwhile (ReclaimLost is not enabled over a held claim); the retry writes the end from the retained facts
  run ObserverWriteFailsThenRetriedKeepsFacts = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true)).then(DestroyRunning(1, true, true))
    .then(ObserverWrite(1, "crash", false, true))
    .expect(claim == Set(1) and ev == Set(1) and rowOf(rows, 1) == "Running" and recOrds == Set() and not(reclaimable(1)) and Safety)
    .then(ObserverWrite(1, "crash", true, true))
    .expect(rowOf(rows, 1) == "Failed" and endCause.get(1) == "crash" and alongside.get(1) == "stop" and exitKind.get(1) == "crash"
            and recOrds == Set(1) and termCnt == 1 and claim == Set() and ev == Set() and stopIntent == Map() and Safety)

  // D19 (ADR-0445): the observer's clear of the intent key failed (an orphan over an ended ordinal); the process dies; boot's sweep
  // removes the key before the reclamation drive: one record, the intent alongside, no standing intent
  run StopIntentOrphanSweptAtBoot = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true)).then(CommitIntent(1, true)).then(DestroyRunning(1, true, false))
    .then(ObserverWrite(1, "explained", true, false))
    .expect(rowOf(rows, 1) == "Terminated" and recOrds == Set(1) and stopIntent.get(1) == "probec" and alongside.get(1) == "probe" and Safety)
    .then(Crash).then(Boot)
    .expect(stopIntent == Map() and recOrds == Set(1) and termCnt == 1 and alongside.get(1) == "probe" and endCause.get(1) == "probe"
            and OrphanIntentSweptAtBoot and Safety)

  // D20, R29 (ADR-0446): ServiceLifecycle's Recorded probe intent is withdrawn when the verdict lapses. The arm of the emission is in
  // flight (its cleanReq entry stands), so no withdrawal is enabled; its commit fails (Recorded stands, the entry is consumed, one
  // fault charged); the next evaluation then withdraws: nothing was destroyed, no record, no count, and with no intent standing
  // there is nothing for the arm to destroy
  run ProbeKillWithdrawnWhenVerdictLapses = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true))
    .expect(stopIntent.get(1) == "probe" and cleanReq == Set(1) and not(withdrawable(1)) and Safety)
    .then(CommitIntent(1, false))
    .expect(stopIntent.get(1) == "probe" and cleanReq == Set() and crashes == 1 and withdrawable(1) and Safety)
    .then(WithdrawIntent(1))
    .expect(stopIntent == Map() and rowOf(rows, 1) == "Running" and gone == Set() and recOrds == Set() and termCnt == 0 and Safety)
    .then(DestroyRunning(1, true, true))
    .fail()

  // D20: a Committed probe intent is not withdrawn (its destruction is owed even though the verdict lapses): after a partial
  // destruction (the slot is held, nothing reported destroyed) the state is "probec" and no withdrawal is enabled (with the
  // withdrawIsBareClear hazard the same trace violates CommittedIntentOutlivesDestruction); WorkloadLifecycle's owed stop
  // re-drives, and the observer ends the allocation with the probe class and the intent alongside
  run CommittedProbeKillIsNotWithdrawn = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true)).then(CommitIntent(1, true))
    .expect(stopIntent.get(1) == "probec" and not(withdrawable(1)) and Safety)
    .then(DestroyRunning(1, false, true))
    .expect(stopIntent.get(1) == "probec" and claim == Set(1) and gone == Set() and rowOf(rows, 1) == "Running" and cleanReq == Set()
            and not(withdrawable(1)) and Safety)
    .then(BackoffElapses).then(Evaluate("stop"))
    .then(DestroyRunning(1, true, true))
    .then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and endCause.get(1) == "probe" and alongside.get(1) == "probe" and stopIntent == Map()
            and recOrds == Set(1) and termCnt == 1 and Safety)

  // D20, D17: a Recorded probe intent survives a process death and is re-decided by ServiceLifecycle: WorkloadLifecycle owes a
  // Recorded intent nothing (its evaluation emits no cleanup), ServiceLifecycle's own kill re-emits; the re-emitted kill commits,
  // destroys and the observer ends the allocation. A second allocation's Recorded intent, re-decided after a restart (no arm is in
  // flight), is withdrawn
  run RecordedProbeIntentSurvivesCrashAndIsRedecided = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true))
    .then(Crash).then(Boot)
    .expect(stopIntent.get(1) == "probe" and cleanReq == Set() and not(held) and not(owedNow) and rowOf(rows, 1) == "Running" and Safety)
    .then(Evaluate("kill"))
    .expect(cleanReq == Set(1))
    .then(CommitIntent(1, true)).then(DestroyRunning(1, true, true)).then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and endCause.get(1) == "probe" and alongside.get(1) == "probe" and stopIntent == Map()
            and recOrds == Set(1) and Safety)
    .then(Evaluate("none")).then(Launch(2, true)).then(Evaluate("kill"))
    .then(RecordIntent(2, "probe", true))
    .then(Crash).then(Boot)
    .expect(stopIntent.get(2) == "probe" and cleanReq == Set() and withdrawable(2))
    .then(WithdrawIntent(2))
    .expect(stopIntent == Map() and rowOf(rows, 2) == "Running" and gone == Set() and recOrds == Set(1) and Safety)

  // R29, R30 (item 17): the operator stops the workload while a Recorded probe intent stands (its commit failed): ServiceLifecycle's
  // kill and withdrawal are disabled (the head runs no more), WorkloadLifecycle's owed stop supersedes the Recorded intent with its
  // own class, and the observer ends the allocation with that class and the intent alongside; one record
  run OperatorStopSupersedesRecordedProbeIntent = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true)).then(CommitIntent(1, false))
    .then(SetIntent("Stopped"))
    .expect(stopIntent.get(1) == "probe" and not(killEnabled) and not(withdrawable(1)) and Safety)
    .then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true))
    .expect(stopIntent.get(1) == "stop" and Safety)
    .then(DestroyRunning(1, true, true)).then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and endCause.get(1) == "stop" and alongside.get(1) == "stop" and stopIntent == Map()
            and recOrds == Set(1) and termCnt == 1 and not(dupRec) and Safety)

  // R29, R30, D17 (item 17): the workload is deleted while a Recorded probe intent stands: no kill and no withdrawal is enabled once the
  // head is Deleting, the teardown's stop supersedes the Recorded intent, the observer ends the allocation, and the deletion
  // completes (the head transaction, then the reclaim), with one record before the reclaim
  run DeletingWorkloadCompletesOverRecordedProbeIntent = init
    .then(Evaluate("none")).then(Launch(1, true)).then(Evaluate("kill"))
    .then(RecordIntent(1, "probe", true)).then(CommitIntent(1, false))
    .then(DeleteBegin)
    .expect(phase == "Deleting" and stopIntent.get(1) == "probe" and not(killEnabled) and not(withdrawable(1)) and Safety)
    .then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true))
    .then(DestroyRunning(1, true, true)).then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Terminated" and endCause.get(1) == "stop" and alongside.get(1) == "stop" and recOrds == Set(1) and Safety)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and recs == Set({ inc: 1, ord: 1 }) and stopIntent == Map() and Safety)
    .then(ReclaimHistory)
    .expect(phase == "Deleted" and recs == Set() and not(staleHeld) and Safety)

  // X-1 (ADR-0444, ADR-0441): the intent is committed and the host's stop has not reached the execution (the process could die, or
  // the arm could be between its commit and `Driver::stop`); the workload crashes on its own and its guest claims delivery. The
  // host fact contradicts the claim: the observer ends the row `Failed` as the crash, with the intent alongside, never as the
  // stop's `Terminated`; one record; the arm's destroying effects are then not enabled
  run HostGateContradictsForgedDeliveryClaim = init
    .then(Evaluate("none")).then(Launch(1, true)).then(SetIntent("Stopped")).then(Evaluate("stop"))
    .then(RecordIntent(1, "stop", true))
    .expect(stopIntent.get(1) == "stop" and reached == Set() and rowOf(rows, 1) == "Running" and gone == Set() and Safety)
    .then(ObserverWrite(1, "explained", true, true))
    .expect(rowOf(rows, 1) == "Failed" and endCause.get(1) == "crash" and alongside.get(1) == "stop" and recOrds == Set(1) and termCnt == 1
            and not(dupRec) and launderedEnd == Set() and CrashNeverLaunderedAsStop and EndCarriesStandingIntent and Safety)
    .then(DestroyRunning(1, true, true))
    .fail()
}

// main instance: the accepted rules at the smallest bound that covers every scenario within the validation ceiling (README,
// "Bounds"): RET = 1 so the window is exceeded by two ended allocations, MAXORD = 2 (the cause protocol is modelled over every
// ordinal: MAXREC = MAXORD, an allocation and its successor), one fault (a crash, an executor failure or an exhausted observer
// write), two refused placements, two deletions (MAXINC = 3). With MAXORD = 3 the main exceeds 1,000,000 distinct states
module th_main {
  import termination_history(OFF = Set(), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 2, MAXREC = 2, MAXINC = 3).* from "./termination_history"
}
// liveness instance: a smaller bound keeps the temporal checks tractable
module th_live {
  import termination_history(OFF = Set(), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 1, MAXREC = 2, MAXINC = 2).* from "./termination_history"
}
// conformance main: records conf_step; the named runs execute here (MAXC = 4: the pacing run fails a cleanup four times)
module th_conf_main {
  import termination_history(OFF = Set(), REC = true, RET = 2, MAXORD = 5, MAXC = 4, MAXREF = 2, MAXREC = 5, MAXINC = 3).* from "./termination_history"
}
