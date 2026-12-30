// -*- mode: Bluespec; -*-
/**
 * Random allocation identity (feature `random-allocation-identity`, prerequisite slice of GH #320).
 * Decisions modelled (approved 2026-12-28): D1 ADR-0411 (an allocation id is opaque and never reused),
 * D2 ADR-0412 (a reconcile tick carries a fresh nonce the id is minted from), D3 ADR-0413 (the row carries an
 * ordinal; the current allocation is the highest ordinal), D4 ADR-0414 (the incarnation floor is an ordinal floor
 * and the mint respects it). README.md states the abstraction.
 *
 * One workload. The owner's unit of work is ONE `Evaluate` of the WorkloadLifecycle target: the runtime draws a fresh
 * TickNonce when it builds the TickContext (modelled as a `nondet` pool pick inside Evaluate, never an action
 * parameter), hydrates the held in-scope rows (ordinal, state) and the incarnation floor, `reconcile` decides, the
 * View is persisted (fsync) and THEN every action is dispatched (here: the one StartAllocation / RestartAllocation,
 * whose dispatch creates a `Pending` first row stamped with the action's ordinal and id). An Evaluate under Deleting with a Running row ends every Running row (StopAllocation, awaited in the
 * tick) and runs no address stage; an Evaluate under Deleting with
 * every row terminal advances the teardown by ONE stage and awaits that stage's synchronous effect in the same tick:
 * plan_teardown emits ReleaseServiceFrontend (listener facts and F), then ReleaseServiceVip, then, once no stage
 * remains, CompleteWorkloadDeletion (head Deleted, floor raised to 1 + the highest in-scope ordinal). The fixture is a
 * Service with one listener, F and a VIP, so TEARDOWN = 2 stages precede the completing Evaluate (README, execution model).
 * EXECUTION MODEL (README): the target is HELD from the scheduler's admit to the completion of the evaluation, dispatch
 * included (convergence_scheduler.rs active_targets). An issuing Evaluate leaves its dispatch parked after the Pending row,
 * so the target stays held while any row is Pending: no other Evaluate of it can run (`parked`), `Launch` is the completion
 * of that held evaluation, and only environment actions interleave (DeleteBegin raises the held lane's supersession signal,
 * Boot ends the held evaluation by a crash).
 * The crash points are two variants of an Evaluate that issues:
 *   c2  after the View write, before the first row: the View holds an entry for an id that never got a row
 *   c3  after the first row: the Pending row exists; `Boot` (close_lost_launches) ends it Terminated (LaunchLostWithControlPlane)
 * (A crash before the View write changes no state and is not modelled.)
 * Environment actions: Launch (Pending -> Running | Failed; -> Terminated when the head is Deleting: the launch is abandoned
 * by lane supersession), Exit (Running -> Terminated), DeleteBegin (head
 * Deleting), Redeclare (Deleted ->
 * Declared, floor carried), Boot (restart after a crash), Idle. No row is ever removed (no retirement in this feature).
 * Failed / Terminated are mnemonics: the conformance projection compares the coarse class Pending / Running / Ended.
 * The ordinal is u32 in the design; a workload with no ordinal left to issue (floor or greatest ordinal at u32::MAX) has its start withheld by the single start decision and issues nothing, while every other action of the evaluation (stop, finalisation, deletion) still runs; MAXORD abstracts nothing about it, and Evaluate over a workload below MAXORD is unaffected.
 *
 * Held rows are keyed by ORDINAL (ordinals are unique across all held rows of a workload). Ids and nonces are abstract
 * model-only tokens 1..NP and the minted id IS the nonce (the mint is injective). A token drawn leaves the pool.
 * Non-issuing evaluations also draw a nonce in production; it is discarded and unobservable, so it is not modelled.
 *
 * OFF names the rules switched off (hazards), one per decision that has machinery to weaken:
 *   nonceReused        D2: the nonce survives a crash, so the re-issue after a crash mints the same id again
 *   currentById        D3: the current allocation is picked by greatest id instead of greatest ordinal
 *   floorIgnoredByMint D4: the mint ignores the incarnation floor
 *
 * Projected for conformance (delta 3.7): phase, floor, rows (ordinal -> state), viewCount. Model-only: the id/nonce
 * tokens (`rowId`, `issued`), pool, kept, stages, down, dupIssue, dupOrd, mintOk, conf_step.
 */
module raid_conf {
  type ConfStep =
    | init
    | Evaluate({ crash: str })
    | Boot
    | Launch({ ord: int, ok: bool })
    | Exit({ ord: int })
    | DeleteBegin
    | Redeclare
    | Idle
}

module random_allocation_identity {
  import raid_conf.ConfStep from "./random_allocation_identity"

  const OFF: Set[str]
  const REC: bool

  val NP: int = 5          // nonce pool size: tokens 1..NP (each drawn at most once)
  val MAXORD: int = 4      // at most 4 allocations ever, ordinals 1..4
  val TEARDOWN: int = 2    // fixture (Service, one listener, F, VIP): ReleaseServiceFrontend, then ReleaseServiceVip
  val TOKS: Set[int] = 1.to(NP)
  val BUG2: bool = OFF.contains("nonceReused")
  val BUG3: bool = OFF.contains("currentById")
  val BUG4: bool = OFF.contains("floorIgnoredByMint")

  var phase: str                 // head: Declared | Deleting | Deleted
  var floor: int                 // the incarnation (ordinal) floor; 0 owns every ordinal
  var rows: int -> str           // held allocation rows by ordinal -> state (Pending | Running | Failed | Terminated)
  var viewCount: int             // number of persisted restart_counts keys (issued ids, rowed or not)
  var rowId: int -> int          // model-only: the id token of the row at each ordinal
  var pool: Set[int]             // model-only: tokens not yet drawn
  var kept: int                  // model-only, D2 hazard: a nonce that survived a crash (0: none)
  var stages: int                // model-only: teardown stages (address releases) the fixture still has to run under Deleting
  var down: bool                 // model-only: the process crashed and has not yet rebooted
  var issued: Set[int]           // model-only ghost: every id persisted by an issue decision
  var dupIssue: bool             // model-only ghost: an id was issued twice
  var dupOrd: bool               // model-only ghost: a first row was created at an ordinal that already has a row
  var mintOk: bool               // model-only ghost: every issued ordinal was >= the floor at issue
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Failed" or s == "Terminated"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  pure def inScopeOrds(rs: int -> str, fl: int): Set[int] = rs.keys().filter(k => k >= fl)
  pure def maxOrdOf(ids: Set[int]): int = ids.fold(0, (m, k) => max2(m, k))
  // the current allocation (an ordinal key): greatest ordinal (D3), or greatest id under the currentById hazard; -1 when none
  pure def pickCurrent(rid: int -> int, ids: Set[int], byId: bool): int =
    ids.fold(-1, (b, k) =>
      if (b < 0) k
      else if (byId) (if (rid.get(k) > rid.get(b)) k else b)
      else (if (k > b) k else b))
  pure def nonTerminal(rs: int -> str): int = rs.keys().filter(k => not(terminal(rs.get(k)))).size()
  // a launch is parked inside the issuing evaluation's dispatch (a Pending row): the target is still held by the scheduler
  pure def parked(rs: int -> str): bool = rs.keys().exists(k => rs.get(k) == "Pending")
  // plan_teardown's EndingAllocations stage: every Running row gets StopAllocation{Stopped{SystemGc}}, dispatched and awaited in the tick
  pure def endRunning(rs: int -> str): int -> str = rs.keys().mapBy(k => if (rs.get(k) == "Running") "Terminated" else rs.get(k))

  action init = all {
    phase' = "Declared", floor' = 0, rows' = Map(), stages' = 0, viewCount' = 0, rowId' = Map(), pool' = TOKS, kept' = 0,
    down' = false, issued' = Set(), dupIssue' = false, dupOrd' = false, mintOk' = true,
    conf_step' = variant("init", ()),
  }

  // one evaluation of the target; `crash` is the point the process dies at when the evaluation issues
  // (none | c2 | c3); an evaluation that issues nothing cannot crash in a way that matters. The nonce is drawn by the
  // runtime (a nondet pool pick), never supplied by the caller.
  action Evaluate(crash: str): bool = {
    nondet tok = pool.oneOf()
    val ins = inScopeOrds(rows, floor)
    val cur = pickCurrent(rowId, ins, BUG3)
    val top = maxOrdOf(ins)
    val wants = if (cur < 0) true else terminal(rows.get(cur))
    val act = phase == "Declared" and wants
    val nxt = if (BUG4) top + 1 else max2(floor, top + 1)
    val id = if (kept > 0) kept else tok
    // under Deleting with every row terminal, each evaluation runs one teardown stage (plan_teardown emits the one
    // address release the observed facts call for; the shim arm is synchronous and awaited in the tick); the evaluation
    // that finds no stage left plans CompleteWorkloadDeletion, dispatched inside the tick (complete_workload_deletion::dispatch)
    val tearing = phase == "Deleting" and rows.keys().forall(k => terminal(rows.get(k)))
    val completes = tearing and stages == 0
    all {
      not(down),
      // one evaluation per target at a time: the scheduler holds the target from admit to the completion of the dispatch,
      // so no Evaluate runs while the issuing evaluation's launch is parked (the Pending row)
      not(parked(rows)),
      phase' = if (completes) "Deleted" else phase,
      stages' = if (tearing and stages > 0) stages - 1 else stages,
      floor' = if (completes and ins.size() > 0) max2(floor, top + 1) else floor,
      conf_step' = if (REC) variant("Evaluate", { crash: crash }) else conf_step,
      if (act) all {
        nxt <= MAXORD,
        pool' = if (kept > 0) pool else pool.exclude(Set(tok)),
        kept' = (if (BUG2 and crash != "none") id else 0),
        down' = (crash != "none"),
        viewCount' = if (issued.contains(id)) viewCount else viewCount + 1,
        issued' = issued.union(Set(id)),
        dupIssue' = (dupIssue or issued.contains(id)),
        mintOk' = (mintOk and nxt >= floor),
        rows' = if (crash == "c2") rows else rows.put(nxt, "Pending"),
        rowId' = if (crash == "c2") rowId else rowId.put(nxt, id),
        dupOrd' = (dupOrd or (crash != "c2" and rows.keys().contains(nxt))),
      } else all {
        crash == "none",
        pool' = pool, kept' = kept, down' = down, viewCount' = viewCount, issued' = issued, dupIssue' = dupIssue,
        mintOk' = mintOk, rowId' = rowId, dupOrd' = dupOrd,
        // Deleting with a Running row: the allocation stage ends every Running row in this tick (no address stage runs, `stages` unchanged);
        // every other non-issuing Evaluate (Declared with a Running or no-restart current, Deleting with all rows terminal, Deleted) leaves rows as they are
        rows' = if (phase == "Deleting") endRunning(rows) else rows,
      },
    }
  }

  // restart after a crash: close_lost_launches ends every Pending row terminal (production: Terminated, LaunchLostWithControlPlane)
  action Boot = all {
    down,
    down' = false,
    rows' = rows.keys().mapBy(k => if (rows.get(k) == "Pending") "Terminated" else rows.get(k)),
    phase' = phase, floor' = floor, stages' = stages, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept,
    issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("Boot", ()) else conf_step,
  }

  // the completion of the held issuing evaluation: releases its parked launch (the only Pending row is that launch's)
  action Launch(ord: int, ok: bool): bool = all {
    not(down),
    rows.keys().contains(ord),
    rows.get(ord) == "Pending",
    // while the head is Deleting the launch is abandoned before Running (lane supersession, LaunchSuperseded): Terminated whatever ok.
    // Not guarded off under Deleting: an Evaluate completes the deletion only once every row is terminal, so the Pending row must be able to end.
    rows' = rows.put(ord, if (phase == "Deleting") "Terminated" else if (ok) "Running" else "Failed"),
    phase' = phase, floor' = floor, stages' = stages, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept, down' = down,
    issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("Launch", { ord: ord, ok: ok }) else conf_step,
  }

  action Exit(ord: int): bool = all {
    not(down),
    rows.keys().contains(ord),
    rows.get(ord) == "Running",
    rows' = rows.put(ord, "Terminated"),
    phase' = phase, floor' = floor, stages' = stages, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept, down' = down,
    issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("Exit", { ord: ord }) else conf_step,
  }

  // handlers::delete_workload commits the Deleting head and raises the held lane's supersession signal; it interleaves with a
  // held target (a parked launch), which is why Launch under Deleting ends Terminated
  action DeleteBegin = all {
    not(down),
    phase == "Declared",
    phase' = "Deleting",
    stages' = TEARDOWN,
    floor' = floor, rows' = rows, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept, down' = down,
    issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("DeleteBegin", ()) else conf_step,
  }

  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared",
    stages' = stages,
    floor' = floor, rows' = rows, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept, down' = down,
    issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, floor' = floor, stages' = stages, rows' = rows, viewCount' = viewCount, rowId' = rowId, pool' = pool, kept' = kept,
    down' = down, issued' = issued, dupIssue' = dupIssue, dupOrd' = dupOrd, mintOk' = mintOk,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  action step = {
    nondet ord = 1.to(MAXORD).oneOf()
    nondet crash = Set("none", "c2", "c3").oneOf()
    nondet ok = Set(true, false).oneOf()
    any { Evaluate(crash), Boot, Launch(ord, ok), Exit(ord), DeleteBegin, Redeclare, Idle }
  }

  // ------------------------------------------------------------------ invariants (each named after its decision)
  val inScope: Set[int] = inScopeOrds(rows, floor)
  val curOrd: int = pickCurrent(rowId, inScope, BUG3)

  // D1 (ADR-0411) through D2: no id is issued twice across the run (every issue lands in `issued`; a row exists only from an issue, so a repeated row id implies a repeated issue)
  val UniqueIds: bool = not(dupIssue)
  // D3 (ADR-0413), the model's only collision detector for the ordinal-keyed rows.put (a collision would silently
  // overwrite a row); its witness is the D4 hazard floorIgnoredByMint, see README: no first row is created at an ordinal a held row already has (ordinals unique across held rows)
  val OrdinalsUniqueInIncarnation: bool = not(dupOrd)
  // D3 (ADR-0413): the selected current allocation is the in-scope row with the highest ordinal
  // (checked on every reachable state, which includes the pre-state of every Evaluate)
  val CurrentIsHighestOrdinal: bool = inScope.size() == 0 or curOrd == maxOrdOf(inScope)
  // D4 (ADR-0414): every issued ordinal is at or above the incarnation floor
  val MintAboveFloor: bool = mintOk

  val Safety: bool = and { UniqueIds, OrdinalsUniqueInIncarnation, CurrentIsHighestOrdinal, MintAboveFloor }

  // ------------------------------------------------------------------ named runs (critical scenarios)
  // initial placement, failure, restart twice: ordinals ascend 1, 2, 3 and the current is always the highest
  run CrashLoopOrdinalsAscend = init
    .then(Evaluate("none"))
    .expect(rows.get(1) == "Pending" and curOrd == 1 and viewCount == 1)
    .then(Launch(1, false))
    .then(Evaluate("none"))
    .expect(rows.get(2) == "Pending" and curOrd == 2 and nonTerminal(rows) == 1 and viewCount == 2)
    .then(Launch(2, false))
    .then(Evaluate("none"))
    .expect(rows.get(3) == "Pending" and curOrd == 3 and nonTerminal(rows) == 1 and viewCount == 3 and Safety)

  // c2: the View holds an entry for an id that never got a row; the re-issue uses a fresh id and the same ordinal
  run CrashAfterViewWriteBeforeRowReissues = init
    .then(Evaluate("none"))
    .then(Launch(1, false))
    .then(Evaluate("c2"))
    .expect(down and viewCount == 2 and not(rows.keys().contains(2)) and nonTerminal(rows) == 0)
    .then(Boot)
    .then(Evaluate("none"))
    .expect(rows.get(2) == "Pending" and nonTerminal(rows) == 1 and curOrd == 2 and viewCount == 3 and Safety)

  // c3: the first row exists and is current; the boot ends it terminal; the next issue continues above it
  run CrashAfterFirstRowKeepsCurrent = init
    .then(Evaluate("none"))
    .then(Launch(1, true))
    .then(Exit(1))
    .then(Evaluate("c3"))
    .expect(down and rows.get(2) == "Pending" and curOrd == 2)
    .then(Boot)
    .expect(rows.get(2) == "Terminated" and curOrd == 2 and nonTerminal(rows) == 0)
    .then(Evaluate("none"))
    .expect(rows.get(3) == "Pending" and curOrd == 3 and nonTerminal(rows) == 1 and Safety)

  // delete, redeclare: the floor is carried; the first new ordinal is at or above it and the new row is in scope
  run RedeclareContinuesAboveFloor = init
    .then(Evaluate("none"))
    .then(Launch(1, false))
    .then(Evaluate("none"))
    .then(Launch(2, true))
    .then(Exit(2))
    .then(DeleteBegin)
    .then(Evaluate("none"))
    .expect(phase == "Deleting" and stages == 1 and floor == 0)
    .then(Evaluate("none"))
    .expect(phase == "Deleting" and stages == 0 and floor == 0)
    .then(Evaluate("none"))
    .expect(phase == "Deleted" and floor == 3 and inScope.size() == 0)
    .then(Redeclare)
    .expect(phase == "Declared" and floor == 3 and inScope.size() == 0)
    .then(Evaluate("none"))
    .expect(rows.get(3) == "Pending" and 3 >= floor and inScope == Set(3) and curOrd == 3 and Safety)
}

// main instance: the approved rules
module raid_main { import random_allocation_identity(OFF = Set(), REC = false).* from "./random_allocation_identity" }
// conformance main: records conf_step; only the named runs are checked on it
module raid_conf_main { import random_allocation_identity(OFF = Set(), REC = true).* from "./random_allocation_identity" }
