// -*- mode: Bluespec; -*-
/**
 * Random allocation identity (feature `random-allocation-identity`, prerequisite slice of GH #320).
 * Decisions modelled (all PROPOSED, none accepted): D1 ADR-0411 (an allocation id is opaque and never reused),
 * D2 ADR-0412 (a reconcile tick carries a fresh nonce the id is minted from), D3 ADR-0413 (the row carries an
 * ordinal; the current allocation is the highest ordinal), D4 ADR-0414 (the incarnation floor is an ordinal floor
 * and the mint respects it). D5 (boot probe) has no protocol rule. README.md states the abstraction.
 *
 * One workload. The owner's unit of work is ONE `Evaluate` of the WorkloadLifecycle target: the runtime draws a fresh
 * TickNonce, hydrates the held in-scope rows (ordinal, state) and the incarnation floor, `reconcile` decides, the View
 * is persisted (fsync) and THEN every action is dispatched (here: the one StartAllocation / RestartAllocation, whose
 * dispatch creates a `Pending` first row stamped with the action's ordinal and id). The crash points are three
 * variants of an Evaluate that issues:
 *   c1  before the View write: nothing persisted, nothing dispatched, the nonce is lost
 *   c2  after the View write, before the first row: the View holds an entry for an id that never got a row
 *   c3  after the first row: the Pending row exists; `Boot` (close_lost_launches) ends it terminal
 * Environment actions: Launch (Pending -> Running | Failed), Exit (Running -> Terminated), DeleteBegin (head
 * Deleting), DeleteComplete (head Deleted, floor raised to 1 + the highest in-scope ordinal), Redeclare (Deleted ->
 * Declared, floor carried), Boot (restart after a crash), Idle. No row is ever removed (no retirement in this feature).
 *
 * Ids and nonces are abstract tokens 1..NP. The nonce of an Evaluate is the token `tok` (or `kept` under the D2
 * hazard) and the minted id IS that token (the mint is injective). A token drawn leaves the pool: a token is never
 * offered twice. Non-issuing evaluations also draw a nonce in production; it is discarded and unobservable, so it is
 * not modelled (it would only exhaust the finite pool).
 *
 * OFF names the rules switched off (hazards), one per decision:
 *   idFromOrdinal      D1: the id is derived from the ordinal (no nonce), so a crash gap re-offers an id
 *   nonceReused        D2: the nonce survives a crash, so the re-issue after a crash mints the same id again
 *   currentById        D3: the current allocation is picked by greatest id instead of greatest ordinal
 *   floorIgnoredByMint D4: the mint ignores the incarnation floor
 *
 * Ghost / model-only: `issued` (every id ever persisted to the View), `dupIssue`, `dupRow`, `mintOk`, `selOk`, the pool and
 * `kept`. Projected for conformance: rows (id, ordinal, state) = alloc_status_rows; floor = ordinal_floor; view =
 * restart_counts keys; the issued id and ordinal of an Evaluate = the action returned by reconcile (see README).
 */
module raid_conf {
  type ConfStep =
    | init
    | Evaluate({ crash: str, tok: int })
    | Boot
    | Launch({ id: int, ok: bool })
    | Exit({ id: int })
    | DeleteBegin
    | DeleteComplete
    | Redeclare
    | Idle
}

module random_allocation_identity {
  import raid_conf.ConfStep from "./random_allocation_identity"

  const OFF: Set[str]
  const REC: bool

  val NP: int = 5          // nonce pool size: tokens 1..NP (each drawn at most once)
  val MAXORD: int = 4      // at most 4 allocations ever, ordinals 1..4
  val TOKS: Set[int] = 1.to(NP)
  val BUG1: bool = OFF.contains("idFromOrdinal")
  val BUG2: bool = OFF.contains("nonceReused")
  val BUG3: bool = OFF.contains("currentById")
  val BUG4: bool = OFF.contains("floorIgnoredByMint")

  type Row = { ord: int, st: str }   // st: Pending | Running | Failed | Terminated

  var phase: str                 // head: Declared | Deleting | Deleted
  var floor: int                 // the incarnation (ordinal) floor; 0 owns every ordinal
  var rows: int -> Row           // held allocation rows by id (alloc_status_rows)
  var view: Set[int]             // View keys (restart_counts keys): entries for issued ids, rowed or not
  var pool: Set[int]             // tokens not yet drawn (model-only)
  var kept: int                  // D2 hazard only: a nonce that survived a crash (0: none)
  var down: bool                 // the process crashed and has not yet rebooted
  var issued: Set[int]           // ghost: every id persisted by an issue decision
  var dupIssue: bool             // ghost: an id was issued twice
  var dupRow: bool               // ghost: a first row was created for an id that already has a row
  var mintOk: bool               // ghost: every issued ordinal was >= the floor at issue
  var selOk: bool                // ghost: every Evaluate selected the highest in-scope ordinal as current
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Failed" or s == "Terminated"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  pure def inScopeIds(rs: int -> Row, fl: int): Set[int] = rs.keys().filter(k => rs.get(k).ord >= fl)
  pure def maxOrdOf(rs: int -> Row, ids: Set[int]): int =
    ids.fold(0, (m, k) => if (rs.get(k).ord > m) rs.get(k).ord else m)
  // the current allocation: greatest ordinal (D3), or greatest id under the currentById hazard; -1 when none
  pure def pickCurrent(rs: int -> Row, ids: Set[int], byId: bool): int =
    ids.fold(-1, (b, k) =>
      if (b < 0) k
      else if (byId) (if (k > b) k else b)
      else (if (rs.get(k).ord > rs.get(b).ord) k else b))

  action init = all {
    phase' = "Declared", floor' = 0, rows' = Map(), view' = Set(), pool' = TOKS, kept' = 0, down' = false,
    issued' = Set(), dupIssue' = false, dupRow' = false, mintOk' = true, selOk' = true,
    conf_step' = variant("init", ()),
  }

  // one evaluation of the target; `crash` is the point the process dies at when the evaluation issues
  // (none | c1 | c2 | c3); an evaluation that issues nothing cannot crash in a way that matters
  action Evaluate(crash: str, tok: int): bool = {
    val ins = inScopeIds(rows, floor)
    val cur = pickCurrent(rows, ins, BUG3)
    val top = maxOrdOf(rows, ins)
    val selNow = if (cur < 0) true else rows.get(cur).ord == top
    val wants = if (cur < 0) true else terminal(rows.get(cur).st)
    val act = phase == "Declared" and wants
    val nxt = if (BUG4) top + 1 else max2(floor, top + 1)
    val nonce = if (kept > 0) kept else tok
    val fresh = BUG1 or kept > 0 or pool.contains(tok)
    val id = if (BUG1) nxt else nonce
    all {
      not(down),
      phase' = phase, floor' = floor,
      conf_step' = if (REC) variant("Evaluate", { crash: crash, tok: tok }) else conf_step,
      selOk' = (selOk and selNow),
      if (act) all {
        nxt <= MAXORD,
        fresh,
        pool' = if (BUG1 or kept > 0) pool else pool.exclude(Set(tok)),
        kept' = (if (BUG2 and crash != "none") nonce else 0),
        down' = (crash != "none"),
        view' = if (crash == "c1") view else view.union(Set(id)),
        issued' = if (crash == "c1") issued else issued.union(Set(id)),
        dupIssue' = (dupIssue or (crash != "c1" and issued.contains(id))),
        mintOk' = (mintOk and nxt >= floor),
        rows' = if (crash == "c1" or crash == "c2") rows else rows.put(id, { ord: nxt, st: "Pending" }),
        dupRow' = (dupRow or (crash != "c1" and crash != "c2" and rows.keys().contains(id))),
      } else all {
        crash == "none",
        pool' = pool, kept' = kept, down' = down, view' = view, issued' = issued, dupIssue' = dupIssue,
        mintOk' = mintOk, rows' = rows, dupRow' = dupRow,
      },
    }
  }

  // restart after a crash: close_lost_launches ends every Pending row terminal
  action Boot = all {
    down,
    down' = false,
    rows' = rows.keys().mapBy(k => if (rows.get(k).st == "Pending") { ord: rows.get(k).ord, st: "Failed" } else rows.get(k)),
    phase' = phase, floor' = floor, view' = view, pool' = pool, kept' = kept, issued' = issued, dupIssue' = dupIssue,
    dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("Boot", ()) else conf_step,
  }

  action Launch(id: int, ok: bool): bool = all {
    not(down),
    rows.keys().contains(id),
    rows.get(id).st == "Pending",
    rows' = rows.put(id, { ord: rows.get(id).ord, st: if (ok) "Running" else "Failed" }),
    phase' = phase, floor' = floor, view' = view, pool' = pool, kept' = kept, down' = down, issued' = issued,
    dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("Launch", { id: id, ok: ok }) else conf_step,
  }

  action Exit(id: int): bool = all {
    not(down),
    rows.keys().contains(id),
    rows.get(id).st == "Running",
    rows' = rows.put(id, { ord: rows.get(id).ord, st: "Terminated" }),
    phase' = phase, floor' = floor, view' = view, pool' = pool, kept' = kept, down' = down, issued' = issued,
    dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("Exit", { id: id }) else conf_step,
  }

  action DeleteBegin = all {
    not(down),
    phase == "Declared",
    phase' = "Deleting",
    floor' = floor, rows' = rows, view' = view, pool' = pool, kept' = kept, down' = down, issued' = issued,
    dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }

  // completion: every row ended; the floor is raised to one above the highest in-scope ordinal
  action DeleteComplete = {
    val ins = inScopeIds(rows, floor)
    all {
      not(down),
      phase == "Deleting",
      rows.keys().forall(k => terminal(rows.get(k).st)),
      phase' = "Deleted",
      floor' = if (ins.size() == 0) floor else max2(floor, maxOrdOf(rows, ins) + 1),
      rows' = rows, view' = view, pool' = pool, kept' = kept, down' = down, issued' = issued,
      dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
      conf_step' = if (REC) variant("DeleteComplete", ()) else conf_step,
    }
  }

  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared",
    floor' = floor, rows' = rows, view' = view, pool' = pool, kept' = kept, down' = down, issued' = issued,
    dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, floor' = floor, rows' = rows, view' = view, pool' = pool, kept' = kept, down' = down,
    issued' = issued, dupIssue' = dupIssue, dupRow' = dupRow, mintOk' = mintOk, selOk' = selOk,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  action step = {
    nondet tok = TOKS.oneOf()
    nondet crash = Set("none", "c1", "c2", "c3").oneOf()
    nondet ok = Set(true, false).oneOf()
    any { Evaluate(crash, tok), Boot, Launch(tok, ok), Exit(tok), DeleteBegin, DeleteComplete, Redeclare, Idle }
  }

  // ------------------------------------------------------------------ invariants (each named after its decision)
  val liveCount: int = rows.keys().filter(k => not(terminal(rows.get(k).st))).size()
  val inScope: Set[int] = inScopeIds(rows, floor)
  val curId: int = pickCurrent(rows, inScope, BUG3)

  // D1 (ADR-0411): no id is issued twice across the run and no two rows share an id
  val UniqueIds: bool = and { not(dupIssue), not(dupRow) }
  // D3 (ADR-0413): within an incarnation (in-scope rows) no two rows share an ordinal
  val OrdinalsUniqueInIncarnation: bool =
    inScope.forall(a => inScope.forall(b => a == b or rows.get(a).ord != rows.get(b).ord))
  // D3 (ADR-0413): the selected current allocation is the in-scope row with the highest ordinal
  val CurrentIsHighestOrdinal: bool = and {
    selOk,
    inScope.size() == 0 or rows.get(curId).ord == maxOrdOf(rows, inScope),
  }
  // D4 (ADR-0414): every issued ordinal is at or above the incarnation floor
  val MintAboveFloor: bool = mintOk
  // D2 (ADR-0412): a crash never yields two live allocations from one issue (one live row at most, ever)
  val NoSecondLiveSuccessor: bool = liveCount <= 1

  val Safety: bool = and { UniqueIds, OrdinalsUniqueInIncarnation, CurrentIsHighestOrdinal, MintAboveFloor,
                           NoSecondLiveSuccessor }

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // initial placement, failure, restart twice; tokens are drawn out of order (3 then 2) so id order differs from ordinal order
  run CrashLoopOrdinalsAscend = init
    .then(Evaluate("none", 1))
    .expect(rows.get(1).ord == 1 and rows.get(1).st == "Pending" and curId == 1)
    .then(Launch(1, false))
    .then(Evaluate("none", 3))
    .expect(rows.get(3).ord == 2 and curId == 3 and liveCount == 1)
    .then(Launch(3, false))
    .then(Evaluate("none", 2))
    .expect(rows.get(2).ord == 3 and curId == 2 and liveCount == 1 and view == Set(1, 2, 3) and Safety)

  // c2: the View holds an entry for id 2 that never got a row; the re-issue uses a fresh id and the same ordinal
  run CrashAfterViewWriteBeforeRowReissues = init
    .then(Evaluate("none", 1))
    .then(Launch(1, false))
    .then(Evaluate("c2", 2))
    .expect(down and view.contains(2) and not(rows.keys().contains(2)) and issued.contains(2) and liveCount == 0)
    .then(Boot)
    .then(Evaluate("none", 3))
    .expect(rows.get(3).ord == 2 and not(rows.keys().contains(2)) and liveCount == 1 and curId == 3
            and view == Set(1, 2, 3) and Safety)

  // c3: the first row exists and is current; the boot ends it terminal; the next issue continues above it
  run CrashAfterFirstRowKeepsCurrent = init
    .then(Evaluate("none", 1))
    .then(Launch(1, true))
    .then(Exit(1))
    .then(Evaluate("c3", 2))
    .expect(down and rows.get(2).ord == 2 and rows.get(2).st == "Pending" and curId == 2)
    .then(Boot)
    .expect(rows.get(2).st == "Failed" and curId == 2 and liveCount == 0)
    .then(Evaluate("none", 3))
    .expect(rows.get(3).ord == 3 and curId == 3 and liveCount == 1 and Safety)

  // delete, redeclare: the floor is carried; the first new ordinal is at or above it and the new row is in scope
  run RedeclareContinuesAboveFloor = init
    .then(Evaluate("none", 1))
    .then(Launch(1, false))
    .then(Evaluate("none", 2))
    .then(Launch(2, true))
    .then(Exit(2))
    .then(DeleteBegin)
    .then(DeleteComplete)
    .expect(phase == "Deleted" and floor == 3 and inScope.size() == 0)
    .then(Redeclare)
    .expect(phase == "Declared" and floor == 3 and inScope.size() == 0)
    .then(Evaluate("none", 3))
    .expect(rows.get(3).ord == 3 and rows.get(3).ord >= floor and inScope == Set(3) and curId == 3 and Safety)
}

// main instance: the approved rules
module raid_main { import random_allocation_identity(OFF = Set(), REC = false).* from "./random_allocation_identity" }
// conformance main: records conf_step; only the named runs are checked on it
module raid_conf_main { import random_allocation_identity(OFF = Set(), REC = true).* from "./random_allocation_identity" }
