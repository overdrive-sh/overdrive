// -*- mode: Bluespec; -*-
/**
 * Terminal allocation retirement (feature `terminal-alloc-retirement`, GH #320). Decisions modelled (all ACCEPTED 2026-12-31,
 * docs/feature/terminal-alloc-retirement/feature-delta.md sections 2-4, 8, 9):
 *   D2 ADR-0417  retention: a row is retained iff non-terminal, current (greatest ordinal), count basis (greatest ordinal
 *                that is not an abandoned launch), or leased; every other terminal row is named
 *   D3 ADR-0416  WorkloadLifecycle names rows for retirement only when no lease is held (a scope stands only while its lease is held, A5); the retire
 *                executes inside the awaited dispatch
 *   D4 ADR-0415  atomic retire_allocations; write_probe_result for an allocation with no alloc row is a no-op
 *   D5 ADR-0434  write_alloc_lifecycle basis Supersede over an absent row is a no-op (the exit observer's read and write
 *                are two actions, so an Evaluate that retires can fall between them)
 *   D6 ADR-0418  every per-allocation View collection is pruned to the hydrated row set (WorkloadLifecycle before the
 *                tick's own issuance inserts; ServiceLifecycle at the end of reconcile, after every dedup read)
 *   D7 ADR-0419  teardown stage RetiringAllocations: under a Deleting head, once no row is non-terminal the plan retires
 *                every held row with no lease; CompleteWorkloadDeletion only when no row remains
 *   D12 (O3)     SVID-issue failure conservation: RetireAllocations is ONE atomic store mutation that removes the row families and folds the
 *                allocation's SVID-issue failure count into the per-workload tally; the visible tally is 0 once Deleted is written (the head transaction advances the incarnation)
 *   D8 ADR-0420  (no incarnation floor: ordinals derive from held rows only, a redeclared id issues ordinal 1). D8 has no rule of
 *                its own to weaken: its safety rests on D2 (the current row is retained) and D7 (a deleted workload holds no rows);
 *                OrdinalNeverRegresses is checked in Safety and defended by their hazards.
 * Not modelled: D1 (sequencing), D9 (wire ordinal), Job natural-exit retention (the model is a Service), the address
 * and volume teardown stages (they do not interact with the retained rows), the SVID-status row and the occurrence rows
 * (they ride with the alloc row: V-3 serialises every other writer with the retire). D10 is decided A: there is no scope guard,
 * the guest-network lease is the only guard. The SVID-status row is modelled only by its monotone failure count (D12).
 *
 * EXECUTION MODEL (README): one atomic step of the owner is ONE `Evaluate(reconciler, target)` = hydrate + reconcile +
 * persist View (fsync) + dispatch every action, awaited; the scheduler holds a target from admit through dispatch
 * completion, so the two reconcilers (modelled as EvaluateWL and EvaluateSL, separate Views, same rows) never overlap.
 * Everything else is its own action: CrashAfterPersist, Boot, LaunchOutcome, WorkloadExit, ObserverRead/ObserverWrite,
 * ProbeTick, ScopeRemoval, OperatorRestart, Delete, Redeclare. The lease is reclaimed INSIDE EvaluateWL.
 *
 * Ids are tokens 1..NI issued in increasing order (the production id is opaque and random; the token order is a model
 * artifact: "current" is always picked by ORDINAL, never by token). A row at ordinal k exists only once its Pending row
 * was written; an issue whose dispatch was lost (CrashAfterPersist) leaves a View key and no row (the orphan key).
 *
 * Projection for conformance (README table): phase, rs (state class, ordinal), probe, lease, scope, wl, sl. The scope bit is the
 * environment's (vm-reclamation); assumption A5 couples it to the lease: a lease is released only once its scope is absent, and
 * a scope is created only together with its lease, so a row whose scope stands is leased and the planner's only guard is the lease. Model-only
 * (ghosts, not projected): retired, gh, maxOrd, incStart, nextId, obs, down, conf_step. Model-only ACTIONS (no pinned driving
 * port; enabled only when REC is false, so the conformance main excludes them): ObserverRead, ObserverWrite, CrashAfterPersist.
 */
module tar_conf {
  type ConfStep =
    | init
    | EvaluateWL
    | EvaluateSL({ fire: bool })
    | CrashAfterPersist
    | Boot
    | LaunchOutcome({ id: int, ok: bool })
    | WorkloadExit({ id: int })
    | ObserverRead({ id: int })
    | ObserverWrite
    | ProbeTick({ id: int })
    | ScopeRemoval({ id: int })
    | OperatorRestart
    | SvidIssueFails({ id: int })
    | Delete
    | Redeclare
    | Idle
}

module terminal_alloc {
  import tar_conf.ConfStep from "./terminal_alloc"

  const OFF: Set[str]
  const REC: bool
  const NI: int          // allocation ids ever issued across the run (tokens 1..NI)
  const MAXORD: int      // ordinals 1..MAXORD within an incarnation
  val IDS: Set[int] = 1.to(NI)
  val FMAX: int = 1      // environment bound: failures recorded per allocation (0..FMAX), keeps the state space inside the validation budget

  // hazards: one weakened rule per decision
  val BUGPROBE: bool = OFF.contains("lateProbeCreatesRow")     // D4: a probe write for an absent row creates a probe row
  val BUGSUP: bool = OFF.contains("supersedeCreatesRow")       // D5: a Supersede write over an absent row creates the row
  val BUGHOLD: bool = OFF.contains("retireIgnoresHolder")      // D3: the planner ignores the lease
  val BUGBASIS: bool = OFF.contains("retireCountBasis")        // D2: the count basis is not retained
  val BUGPRUNE: bool = OFF.contains("pruneHydratedKey")        // D6: the SL prune drops the dedup key of a hydrated live allocation
  val BUGFAIL: bool = OFF.contains("retireDropsFailureCount")  // D12: RetireAllocations removes the row without folding its failure count into the tally
  val BUGCOMP: bool = OFF.contains("completeBeforeRetire")     // D7: no RetiringAllocations stage

  var phase: str                  // workload phase: Declared | Deleting | Deleted
  var rs: int -> str             // held alloc row by id: None | Pending | Running | Exited | Failed | Abandoned
  var ord: int -> int            // ordinal of the row last written for the id (0: no row was ever written)
  var lease: int -> bool         // guest-network lease held for the id
  var scope: int -> bool           // cgroup scope held for the id (run dirs and clones are discarded by vm-reclamation without a row)
  var probe: int -> bool         // a probe-result row is held for the id
  var wl: Set[int]               // WorkloadLifecycleView per-allocation keys (restart_counts, issued_generation, ...)
  var sl: int -> int             // ServiceLifecycleView keys per id: 0 none, 1 observed, 2 observed + stop-dedup marker
  var retired: int -> str        // ghost: terminal class frozen at retirement ("" never retired)
  var nextId: int                // ghost: next unissued id token
  var incStart: int              // ghost: first id of the current incarnation
  var maxOrd: int                // ghost: greatest ordinal of a row written in the current incarnation
  var obs: int                   // in-memory: the id the exit observer read and has not yet written (0 none)
  var down: bool                 // control plane crashed and has not rebooted
  var gh: Set[str]               // ghost flags: regress | bnd | vwh | dedup
  var fails: int -> int          // D12: issue_failures of the held SVID-status row (rides with the alloc row; 0 for an id with no row)
  var tally: int                 // D12: per-workload tally of failure counts folded from retired allocations
  var rec: int                   // ghost: every SVID-issue failure ever recorded in the incarnation
  var conf_step: ConfStep

  pure def terminal(s: str): bool = s == "Exited" or s == "Failed" or s == "Abandoned"
  pure def max2(a: int, b: int): int = if (a > b) a else b
  // greatest-ordinal id of a set (0 when empty); ordinals are unique among the ids of one incarnation
  pure def pickMax(om: int -> int, ids: Set[int]): int =
    ids.fold(0, (b, i) => if (b == 0 or om.get(i) > om.get(b)) i else b)

  // ---------------------------------------------------------------------------------------- hydrated view of WorkloadLifecycle
  val HS: Set[int] = IDS.filter(i => rs.get(i) != "None")                  // held rows
  val CUR: int = pickMax(ord, HS)                                           // current_alloc
  val BASIS: int = pickMax(ord, HS.filter(i => rs.get(i) != "Abandoned"))   // last_ran_alloc (count basis; a Pending row counts)
  // REVISION R1 of ADR-0417 rule (c): the retained count basis is the SETTLED basis, the greatest-ordinal row that is
  // neither an abandoned launch nor Pending. A Pending successor is the production count basis (`last_ran_alloc`), but a control-plane
  // restart abandons it (`close_lost_launches`), and the basis then falls back to the predecessor, which must still be held.
  val SETTLED: int = pickMax(ord, HS.filter(i => rs.get(i) != "Abandoned" and rs.get(i) != "Pending"))
  val NONTERM: Set[int] = HS.filter(i => not(terminal(rs.get(i))))
  val NXT: int = if (CUR == 0) 1 else ord.get(CUR) + 1
  val ISSUES: bool = phase == "Declared" and (CUR == 0 or terminal(rs.get(CUR))) and NXT <= MAXORD and nextId <= NI
  val UNHELD: Set[int] = HS.filter(i => not(lease.get(i)))
  // D2 + D3 (Declared): terminal, not current, not count basis, no lease. D7 (Deleting, once no row is non-terminal): every unheld row.
  val NAMED: Set[int] =
    if (phase == "Declared")
      HS.filter(i => terminal(rs.get(i)) and i != CUR and (BUGBASIS or i != SETTLED) and (BUGHOLD or UNHELD.contains(i)))
    else if (phase == "Deleting" and NONTERM.size() == 0 and not(BUGCOMP))
      HS.filter(i => BUGHOLD or UNHELD.contains(i))
    else Set()
  // the lease reclaim (append_reclaim_actions): a finished row's lease is released once its scope is gone (V-8, V-12; A5)
  val RECL: Set[int] = HS.filter(i => terminal(rs.get(i)) and lease.get(i) and not(scope.get(i)))
  // EndingAllocations under Deleting: StopAllocation per Running row, awaited in the tick
  val STOPS: Set[int] = if (phase == "Deleting") HS.filter(i => rs.get(i) == "Running") else Set()
  val COMPLETES: bool = phase == "Deleting" and NONTERM.size() == 0 and (HS.size() == 0 or BUGCOMP)
  // D6: the View is pruned to the hydrated set BEFORE the tick's own issuance inserts the successor key
  val WLNEXT: Set[int] = wl.filter(i => HS.contains(i)).union(if (ISSUES) Set(nextId) else Set())

  def gcl(i: int): str = if (rs.get(i) != "None") rs.get(i) else retired.get(i)   // ghost "all rows ever issued" class
  def ranBy(i: int): bool = gcl(i) == "Running" or gcl(i) == "Exited"

  action init = all {
    phase' = "Declared",
    rs' = IDS.mapBy(i => "None"),
    ord' = IDS.mapBy(i => 0),
    lease' = IDS.mapBy(i => false),
    scope' = IDS.mapBy(i => false),
    probe' = IDS.mapBy(i => false),
    wl' = Set(),
    sl' = IDS.mapBy(i => 0),
    retired' = IDS.mapBy(i => ""),
        nextId' = 1,
    incStart' = 1,
    maxOrd' = 0,
    obs' = 0,
    down' = false,
    gh' = Set(),
    fails' = IDS.mapBy(i => 0),
    tally' = 0,
    rec' = 0,
    conf_step' = variant("init", ()),
  }

  // One Evaluate of the workload-lifecycle target: hydrate, plan, persist the View, dispatch everything, awaited.
  action EvaluateWL = {
    val newId = nextId
    val rs2 = IDS.mapBy(i =>
      if (NAMED.contains(i)) "None"
      else if (STOPS.contains(i)) "Exited"
      else if (ISSUES and i == newId) "Pending"
      else rs.get(i))
    val postHeld = IDS.filter(i => rs2.get(i) != "None")
    val retainedPlan = NONTERM.union(Set(CUR, SETTLED).filter(i => i != 0))
    val holderStood = HS.exists(i => lease.get(i))
    all {
      not(down),
      phase != "Deleted",
      phase' = if (COMPLETES) "Deleted" else phase,
      rs' = rs2,
      ord' = if (ISSUES) ord.put(newId, NXT) else ord,
      lease' = IDS.mapBy(i => if (RECL.contains(i)) false else if (ISSUES and i == newId) true else lease.get(i)),
      scope' = IDS.mapBy(i => if (ISSUES and i == newId) true else scope.get(i)),
      probe' = IDS.mapBy(i => if (NAMED.contains(i)) false else probe.get(i)),
      wl' = WLNEXT,
      sl' = sl,
      retired' = IDS.mapBy(i => if (NAMED.contains(i)) rs.get(i) else retired.get(i)),
            nextId' = if (ISSUES) nextId + 1 else nextId,
      incStart' = incStart,
      maxOrd' = if (ISSUES) NXT else maxOrd,
      obs' = obs,
      down' = down,
      fails' = IDS.mapBy(i => if (NAMED.contains(i)) 0 else fails.get(i)),
      tally' = if (COMPLETES) 0 else if (BUGFAIL) tally else tally + NAMED.fold(0, (a, i) => a + fails.get(i)),
      rec' = rec,
      gh' = gh
        .union(if (ISSUES and NXT <= maxOrd) Set("regress") else Set())
        .union(if (phase == "Declared" and not(holderStood) and not(postHeld.subseteq(retainedPlan.union(if (ISSUES) Set(newId) else Set())))) Set("bnd") else Set())
        .union(if (not(WLNEXT.subseteq(HS.union(if (ISSUES) Set(newId) else Set())))) Set("vwh") else Set()),
      conf_step' = if (REC) variant("EvaluateWL", ()) else conf_step,
    }
  }

  // One Evaluate of the service-lifecycle target. `fire`: a startup or liveness probe failed this tick, so a stop is
  // emitted for every live (Running) allocation that has no dedup marker. The View is pruned to the hydrated set at the
  // end of reconcile, after the dedup reads.
  action EvaluateSL(fire: bool): bool = {
    val stops = if (fire) HS.filter(i => rs.get(i) == "Running" and sl.get(i) < 2) else Set()
    val sl2 = IDS.mapBy(i =>
      if (not(HS.contains(i))) 0
      else if (stops.contains(i)) 2
      else if (BUGPRUNE) 1
      else max2(1, sl.get(i)))
    all {
      not(down),
      phase != "Deleted",
      phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl,
      sl' = sl2,
      retired' = retired, fails' = fails, tally' = tally, rec' = rec,
      nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down,
      gh' = gh
        .union(if (IDS.exists(i => sl2.get(i) > 0 and not(HS.contains(i)))) Set("vwh") else Set())
        .union(if (HS.exists(i => sl.get(i) == 2 and (rs.get(i) == "Running" or rs.get(i) == "Pending") and sl2.get(i) < 2)) Set("dedup") else Set()),
      conf_step' = if (REC) variant("EvaluateSL", { fire: fire }) else conf_step,
    }
  }

  // An Evaluate of workload-lifecycle that persisted its View (prune + the successor key) and crashed before dispatching
  // anything: an issued id keeps its key and never gets a row.
  action CrashAfterPersist = all {
    not(down),
    not(REC),   // model-only: no driving port pins this action, so the conformance main excludes it
    phase != "Deleted",
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe,
    wl' = WLNEXT,
    sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = if (ISSUES) nextId + 1 else nextId,
    incStart' = incStart, maxOrd' = maxOrd, obs' = obs,
    down' = true,
    gh' = gh,
    conf_step' = if (REC) variant("CrashAfterPersist", ()) else conf_step,
  }

  // control-plane restart: close_lost_launches ends every Pending row terminal (never ran); in-memory state resets
  action Boot = all {
    phase' = phase,
    rs' = IDS.mapBy(i => if (rs.get(i) == "Pending") "Abandoned" else rs.get(i)),
    ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,     nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd,
    obs' = 0,
    down' = false,
    gh' = gh,
    conf_step' = if (REC) variant("Boot", ()) else conf_step,
  }

  // the completion of the issuing evaluation's parked launch (Pending -> Running | Failed); abandoned under a Deleting phase
  action LaunchOutcome(i: int, ok: bool): bool = all {
    not(down),
    rs.get(i) == "Pending",
    rs' = rs.put(i, if (phase == "Deleting") "Abandoned" else if (ok) "Running" else "Failed"),
    phase' = phase, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("LaunchOutcome", { id: i, ok: ok }) else conf_step,
  }

  // a Running workload exits (the exit observer writes the terminal row)
  action WorkloadExit(i: int): bool = all {
    not(down),
    rs.get(i) == "Running",
    rs' = rs.put(i, "Exited"),
    phase' = phase, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("WorkloadExit", { id: i }) else conf_step,
  }

  // the exit observer reads the terminal Service row it is about to apply a late exit over (read half)
  action ObserverRead(i: int): bool = all {
    not(down),
    not(REC),   // model-only: no driving port pins this action, so the conformance main excludes it
    obs == 0,
    rs.get(i) == "Exited",
    obs' = i,
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, down' = down, gh' = gh,
    conf_step' = if (REC) variant("ObserverRead", { id: i }) else conf_step,
  }

  // write half: a Supersede write over the row it read. D5: over an absent row it changes nothing.
  action ObserverWrite = all {
    not(down),
    not(REC),   // model-only: no driving port pins this action, so the conformance main excludes it
    obs != 0,
    rs' = if (rs.get(obs) == "None" and BUGSUP) rs.put(obs, "Exited") else rs,
    obs' = 0,
    phase' = phase, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, down' = down, gh' = gh,
    conf_step' = if (REC) variant("ObserverWrite", ()) else conf_step,
  }

  // a probe tick already in flight (started while the allocation ran) writes its probe row. D4: no alloc row, no write.
  action ProbeTick(i: int): bool = all {
    not(down),
    ranBy(i),
    probe' = probe.put(i, if (rs.get(i) != "None" or BUGPROBE) true else probe.get(i)),
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("ProbeTick", { id: i }) else conf_step,
  }

  // vm-reclamation removes the cgroup scope of a terminal allocation (a separate reconciler, outside the Evaluate). The lease is
  // released only after this action (A5): the coupling lives in RECL.
  action ScopeRemoval(i: int): bool = all {
    not(down),
    rs.get(i) != "None",
    terminal(rs.get(i)),
    scope.get(i),
    scope' = scope.put(i, false),
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("ScopeRemoval", { id: i }) else conf_step,
  }

  // `overdrive workload restart`: generation replacement ends a Running current; the next Evaluate issues the successor
  action OperatorRestart = all {
    not(down),
    phase == "Declared",
    CUR != 0,
    rs.get(CUR) == "Running",
    rs' = rs.put(CUR, "Exited"),
    phase' = phase, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("OperatorRestart", ()) else conf_step,
  }

  // D12 environment/CA fault: an SVID issue for a Running allocation fails and its monotone `issue_failures` is bumped. In production this is
  // part of the awaited dispatch of the workload target (V-3); it is a separate action here because it touches only the SVID-status row.
  action SvidIssueFails(i: int): bool = all {
    not(down),
    rs.get(i) == "Running",
    fails.get(i) < FMAX,
    fails' = fails.put(i, fails.get(i) + 1),
    rec' = rec + 1,
    tally' = tally,
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("SvidIssueFails", { id: i }) else conf_step,
  }

  action Delete = all {
    not(down),
    phase == "Declared",
    phase' = "Deleting",
    rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("Delete", ()) else conf_step,
  }

  // a new incarnation: no floor, ordinals derive from held rows only and restart at 1 (D8)
  action Redeclare = all {
    not(down),
    phase == "Deleted",
    phase' = "Declared",
    incStart' = nextId,
    maxOrd' = 0,
    rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = 0,
    nextId' = nextId, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    phase' = phase, rs' = rs, ord' = ord, lease' = lease, scope' = scope, probe' = probe, wl' = wl, sl' = sl, retired' = retired, fails' = fails, tally' = tally, rec' = rec,
    nextId' = nextId, incStart' = incStart, maxOrd' = maxOrd, obs' = obs, down' = down, gh' = gh,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  // each nondet is scoped to its own disjunct, so a disjunct is enumerated once per value of the parameters it uses
  action step = any {
    EvaluateWL,
    { nondet fire = Set(true, false).oneOf()
      EvaluateSL(fire) },
    CrashAfterPersist,
    Boot,
    { nondet i = IDS.oneOf()
      nondet ok = Set(true, false).oneOf()
      LaunchOutcome(i, ok) },
    { nondet i = IDS.oneOf()
      WorkloadExit(i) },
    { nondet i = IDS.oneOf()
      ObserverRead(i) },
    ObserverWrite,
    { nondet i = IDS.oneOf()
      ProbeTick(i) },
    { nondet i = IDS.oneOf()
      ScopeRemoval(i) },
    OperatorRestart,
    { nondet i = IDS.oneOf()
      SvidIssueFails(i) },
    Delete,
    Redeclare,
    Idle,
  }

  // ------------------------------------------------------------------ ghost "all rows ever issued" of this incarnation
  val GS: Set[int] = IDS.filter(i => i >= incStart and gcl(i) != "")
  val CURG: int = pickMax(ord, GS)
  val BASISG: int = pickMax(ord, GS.filter(i => gcl(i) != "Abandoned"))
  val ISSUEG: bool = phase == "Declared" and (CURG == 0 or terminal(gcl(CURG)))
  val NXTG: int = if (CURG == 0) 1 else ord.get(CURG) + 1

  // ------------------------------------------------------------------ invariants (named after the decision they defend)
  // D3: a lease never outlives its row: no row is retired while leased (a scope never outlives its lease, A5, so a row whose scope stands is covered)
  val LeaseSafety: bool = IDS.forall(i => lease.get(i) implies rs.get(i) != "None")
  // D2: the start/restart decision computed over the held rows equals the one over all rows ever issued in the incarnation
  val DecisionPreserved: bool = phase == "Declared" implies and {
    ISSUEG == (phase == "Declared" and (CUR == 0 or terminal(rs.get(CUR)))),
    ISSUEG implies NXTG == NXT,
    BASISG == 0 or BASIS == BASISG,
  }
  // D2/D3: while the phase is Declared the greatest-ordinal row of the incarnation is never retired
  val CurrentAlwaysHeld: bool = phase == "Declared" implies (CURG == 0 or rs.get(CURG) != "None")
  // D8: ordinals ascend within an incarnation and a redeclared workload sees no row of an earlier incarnation
  val OrdinalNeverRegresses: bool = not(gh.contains("regress")) and HS.forall(i => i >= incStart)
  // D4, D5: a retired allocation never has an alloc row or a probe row again
  val NoResurrection: bool = IDS.forall(i => retired.get(i) != "" implies (rs.get(i) == "None" and not(probe.get(i))))
  // D6: after an Evaluate completes, every per-allocation View key is a hydrated row or the successor issued in it
  val ViewWithinHeld: bool = not(gh.contains("vwh"))
  // D6: a dedup marker is never dropped while its allocation is hydrated and live (flag `dedup`, set by the SL transition that drops it): no stop is re-emitted
  val DedupHeldWhileHydrated: bool = not(gh.contains("dedup"))
  // D7 (+ D12 tally invisible at Deleted):a Deleted workload holds no allocation row, no probe row and a zero tally
  val DeletedHoldsNoRows: bool = phase == "Deleted" implies and {
    IDS.forall(i => rs.get(i) == "None" and not(probe.get(i))),
    tally == 0,
  }
  // D12: while the head is not Deleted, the failure counts of held rows plus the tally equal every failure ever recorded in the incarnation
  val SvidFailuresConserved: bool = phase != "Deleted" implies IDS.fold(0, (a, i) => a + fails.get(i)) + tally == rec
  // D2/D3: after an Evaluate completes with no lease standing, the held rows are within the plan-time retained set
  val BoundedRows: bool = not(gh.contains("bnd"))

  val Safety: bool = and {
    LeaseSafety, DecisionPreserved, CurrentAlwaysHeld, OrdinalNeverRegresses,
    NoResurrection, ViewWithinHeld, DedupHeldWhileHydrated, DeletedHoldsNoRows, BoundedRows,
    SvidFailuresConserved,
  }

  // ------------------------------------------------------------------ progress
  // rowsBoundedEventually: a held terminal row that is not retained and holds no lease is eventually retired.
  // Fairness only on Overdrive's own Evaluate (resync pass, which carries the lease reclaim). The scope removal,
  // launch outcome, exit, probe, observer, crash/boot, delete and redeclare are not fair; "no environment fault stands" is
  // the antecedent `eventually(always(up))`. A leased row is not a debt: the lease is released
  // by the reclaim inside a fair Evaluate once vm-reclamation (the environment) has removed the scope, and the row is named after it.
  val up: bool = not(down)
  val noDebt: bool =
    if (phase == "Declared")
      HS.forall(i => not(terminal(rs.get(i)) and i != CUR and i != SETTLED and not(lease.get(i))))
    else if (phase == "Deleting")
      NONTERM.size() > 0 or HS.forall(i => lease.get(i))
    else true
  action fEvalWL = EvaluateWL
  temporal FairEval = and {
    weakFair(fEvalWL, (phase, rs, ord, lease, scope, probe, wl, sl, retired, nextId, incStart, maxOrd, obs, down, gh, fails, tally, rec, conf_step)),
    eventually(always(up)),
  }
  temporal rowsBoundedEventually = FairEval.implies(always(eventually(noDebt)))

  // ------------------------------------------------------------------ named runs (critical scenarios, feature-delta section 5)
  // 1: a crash loop; every superseded terminal row is retired once its holders release and its successor has settled;
  // View keys follow one Evaluate later
  run CrashLoopRetiresSuperseded = init
    .then(EvaluateWL)
    .expect(rs.get(1) == "Pending" and ord.get(1) == 1 and wl == Set(1) and lease.get(1) and scope.get(1))
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(EvaluateWL)
    .expect(rs.get(2) == "Pending" and ord.get(2) == 2 and rs.get(1) == "Exited" and lease.get(1) and scope.get(1))
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .expect(rs.get(1) == "Exited" and not(lease.get(1)) and not(scope.get(1)))
    .then(LaunchOutcome(2, false))
    .then(EvaluateWL)
    .expect(rs.get(1) == "None" and retired.get(1) == "Exited" and rs.get(3) == "Pending" and ord.get(3) == 3 and HS == Set(2, 3) and wl == Set(1, 2, 3))
    .then(ScopeRemoval(2))
    .then(EvaluateWL)
    .expect(rs.get(2) == "Failed" and not(lease.get(2)) and wl == Set(2, 3))
    .then(LaunchOutcome(3, false))
    .then(EvaluateWL)
    .expect(HS == Set(3) and retired.get(2) == "Failed" and wl == Set(2, 3) and Safety)
    .then(EvaluateWL)
    .expect(wl == Set(3) and Safety)

  // 4: a probe tick already in flight writes after the terminal row and after retirement: dropped
  run LateProbeWriteDropped = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(ProbeTick(1))
    .expect(probe.get(1))
    .then(WorkloadExit(1))
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .then(LaunchOutcome(2, true))
    .then(EvaluateWL)
    .expect(rs.get(1) == "None" and not(probe.get(1)) and retired.get(1) == "Exited")
    .then(ProbeTick(1))
    .expect(rs.get(1) == "None" and not(probe.get(1)) and NoResurrection and Safety)

  // 4: the exit observer reads a terminal Service row, an Evaluate retires it, the observer's write lands over nothing
  run LateObserverWriteDropped = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(ScopeRemoval(1))
    .then(ObserverRead(1))
    .expect(obs == 1)
    .then(EvaluateWL)
    .then(LaunchOutcome(2, true))
    .then(EvaluateWL)
    .expect(rs.get(1) == "None" and retired.get(1) == "Exited")
    .then(ObserverWrite)
    .expect(rs.get(1) == "None" and obs == 0 and NoResurrection and Safety)

  // 3: a leased row (its scope already removed) stays through the Evaluate that reclaims the lease, then retires
  run LeaseHolderStaysThenRetires = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(EvaluateWL)
    .expect(rs.get(2) == "Pending" and rs.get(1) == "Exited" and lease.get(1) and scope.get(1))
    .then(ScopeRemoval(1))
    .expect(lease.get(1) and not(scope.get(1)))
    .then(LaunchOutcome(2, true))
    .then(EvaluateWL)
    .expect(rs.get(1) == "Exited" and not(lease.get(1)) and LeaseSafety)
    .then(EvaluateWL)
    .expect(rs.get(1) == "None" and retired.get(1) == "Exited" and HS == Set(2) and Safety)

  // 5: a crash after the View persist and before the first row leaves an orphan key; the next Evaluate prunes it
  run CrashAfterPersistOrphanKeyPruned = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, false))
    .then(ScopeRemoval(1))
    .then(CrashAfterPersist)
    .expect(down and wl == Set(1, 2) and rs.get(2) == "None" and nextId == 3)
    .then(Boot)
    .then(EvaluateWL)
    .expect(wl == Set(1, 3) and rs.get(3) == "Pending" and ord.get(3) == 2 and not(wl.contains(2)) and OrdinalNeverRegresses and Safety)
    .then(EvaluateWL)
    .expect(wl == Set(1, 3) and rs.get(1) == "Failed" and Safety)

  // 5 and 4: a retire lands between ServiceLifecycle evaluations, a crash intervenes; the live allocation's stop is not re-emitted
  run ServiceViewPrunedAfterRetire = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(EvaluateSL(false))
    .expect(sl.get(1) == 1)
    .then(WorkloadExit(1))
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .then(LaunchOutcome(2, true))
    .then(EvaluateSL(true))
    .expect(sl.get(1) == 1 and sl.get(2) == 2)
    .then(EvaluateWL)
    .expect(rs.get(1) == "None")
    .then(Boot)
    .then(EvaluateSL(true))
    .expect(sl.get(1) == 0 and sl.get(2) == 2 and DedupHeldWhileHydrated and ViewWithinHeld and Safety)

  // 9: delete retires every row before the phase is Deleted
  run DeleteRetiresBeforeDeleted = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(ScopeRemoval(1))
    .then(Delete)
    .then(EvaluateWL)
    .expect(phase == "Deleting" and rs.get(1) == "Exited" and not(lease.get(1)))
    .then(EvaluateWL)
    .expect(phase == "Deleting" and HS.size() == 0 and retired.get(1) == "Exited")
    .then(EvaluateWL)
    .expect(phase == "Deleted" and wl == Set() and DeletedHoldsNoRows and Safety)

  // 9: a leased terminal row (its scope standing) delays completion until its holders release
  run DeleteWaitsForLease = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(Delete)
    .then(EvaluateWL)
    .then(EvaluateWL)
    .expect(phase == "Deleting" and rs.get(1) == "Exited" and lease.get(1) and scope.get(1))
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .expect(phase == "Deleting" and rs.get(1) == "Exited" and not(lease.get(1)))
    .then(EvaluateWL)
    .expect(phase == "Deleting" and HS.size() == 0)
    .then(EvaluateWL)
    .expect(phase == "Deleted" and DeletedHoldsNoRows and Safety)

  // 9, 10 (D8): a same-id redeploy starts at ordinal 1 with no rows
  run RedeployStartsAtOrdinalOne = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(EvaluateWL)
    .then(LaunchOutcome(2, true))
    .then(WorkloadExit(2))
    .expect(ord.get(2) == 2)
    .then(ScopeRemoval(1))
    .then(ScopeRemoval(2))
    .then(Delete)
    .then(EvaluateWL)
    .then(EvaluateWL)
    .then(EvaluateWL)
    .expect(phase == "Deleted" and HS.size() == 0 and DeletedHoldsNoRows)
    .then(Redeclare)
    .expect(phase == "Declared" and incStart == 3 and HS.size() == 0 and maxOrd == 0)
    .then(EvaluateWL)
    .expect(rs.get(3) == "Pending" and ord.get(3) == 1 and OrdinalNeverRegresses and CurrentAlwaysHeld and Safety)

  // D12: an allocation fails SVID issuance, is superseded, ends, its lease is reclaimed, a later Evaluate retires it: the tally holds its count
  run RetireFoldsFailureCount = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(SvidIssueFails(1))
    .expect(fails.get(1) == 1 and rec == 1 and tally == 0 and SvidFailuresConserved)
    .then(OperatorRestart)
    .then(EvaluateWL)
    .expect(rs.get(2) == "Pending" and rs.get(1) == "Exited" and fails.get(1) == 1)
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .expect(not(lease.get(1)) and rs.get(1) == "Exited" and tally == 0)
    .then(LaunchOutcome(2, true))
    .then(SvidIssueFails(2))
    .then(EvaluateWL)
    .expect(rs.get(1) == "None" and retired.get(1) == "Exited" and fails.get(1) == 0 and tally == 1 and fails.get(2) == 1 and rec == 2 and SvidFailuresConserved)
    .then(Boot)
    .expect(tally == 1 and fails.get(2) == 1 and SvidFailuresConserved and Safety)

  // 2: the count basis (greatest ordinal that is not an abandoned launch) stays while an abandoned launch is current
  run CountBasisRetained = init
    .then(EvaluateWL)
    .then(LaunchOutcome(1, true))
    .then(WorkloadExit(1))
    .then(ScopeRemoval(1))
    .then(EvaluateWL)
    .expect(rs.get(2) == "Pending" and not(lease.get(1)) and not(scope.get(1)))
    .then(EvaluateWL)
    .expect(rs.get(1) == "Exited" and rs.get(2) == "Pending")
    .then(Boot)
    .expect(rs.get(2) == "Abandoned" and CUR == 2 and BASIS == 1)
    .then(EvaluateWL)
    .expect(rs.get(1) == "Exited" and rs.get(2) == "Abandoned" and rs.get(3) == "Pending" and DecisionPreserved and Safety)
    .then(Boot)
    .expect(CUR == 3 and BASIS == 1 and rs.get(3) == "Abandoned")
    .then(EvaluateWL)
    .expect(rs.get(1) == "Exited" and BASIS == 1 and DecisionPreserved and Safety)
}

// main instance: the proposed rules
module tar_main { import terminal_alloc(OFF = Set(), REC = false, NI = 3, MAXORD = 3).* from "./terminal_alloc" }
// liveness instance: two ids and two ordinals (a superseded row, its settled successor, lease reclaim, deletion); the
// larger instance's fairness graph exceeds the validation ceiling
module tar_live { import terminal_alloc(OFF = Set(), REC = false, NI = 2, MAXORD = 2).* from "./terminal_alloc" }
// conformance main: records conf_step; only the named runs are checked on it
module tar_conf_main { import terminal_alloc(OFF = Set(), REC = true, NI = 3, MAXORD = 3).* from "./terminal_alloc" }
