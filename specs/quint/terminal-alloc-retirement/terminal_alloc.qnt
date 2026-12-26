// -*- mode: Bluespec; -*-
/**
 * Terminal allocation retirement (GH #320), PROPOSED design D6-D11 (ADR-0415..0420, feature-delta sections 3, 4, 7).
 * The design is not accepted; this spec states the proposal. Abstraction, execution model, projection and assumptions
 * are in README.md.
 *
 * ONE workload. Allocation ids are the model's mint sequence 0..MAXI-1; the ORDINAL of a held row is its rank by id
 * among the held rows (production issues highest-held + 1 and never retires the highest while the workload is
 * Declared, so ordinal order and mint order agree among held rows; ordinal 1 after a redeclare = "no old rows").
 *
 * Owners modelled
 *   ObservationStore `st`: per id the alloc_status row ("Absent" | "Live" | "Terminal"), the guest-network lease flag
 *                     (A2: held while the row is held), the probe-row flag; `nm` ids ever minted and `retired`
 *                     (ids removed by retire_allocations) are model-only.
 *   WorkloadLifecycle `wl`: head phase ("Declared" | "Deleting" | "Deleted"), withdrawn intent, and the View key set
 *                     `keys` (restart_counts and the sibling per-allocation maps).
 *   ServiceLifecycle  `sv`: the listing the next Evaluate sees (complete: Complete | Unread), the View's
 *                     terminal_announced set `ann`, and the model-only `emitted` (ids a FinalizeFailed was dispatched for).
 *   Ghost             `gh`: violation flags set by the step that observes them.
 *
 * Units of work (README "Execution model"):
 *   EvalWL(issue, dispatch)  one Evaluate of WorkloadLifecycle: hydrate held rows + leases, plan (retire planner or
 *                    teardown stage; View prune BEFORE the issuance), persist the View, dispatch every action at once
 *                    (RetireAllocations calls the store; the successor row is issued). dispatch = false is a control-plane
 *                    crash between the View persist and the dispatch: the View is written, the actions are lost.
 *   EvalSL(dispatch) one Evaluate of ServiceLifecycle: Complete listing -> emit FinalizeFailed once per terminal row
 *                    not in `ann`, prune `ann` to the held set; Unread -> nothing emitted, View unchanged.
 *   Environment      Terminate, Acquire, Release, LateProbe, UnsafeRetire (planner/store disagreement), FlipListing,
 *                    Withdraw, Delete, Redeclare. No fairness on any of them.
 *   A failed hydration is not an action: no tick runs, nothing changes.
 *
 * OFF names the rules switched off (hazards), one per decision:
 *   probeUpsert         D6   write_probe_result upserts: a late probe write recreates a probe row for a retired id
 *   ignoreLease         D7   the planner ignores the lease when it chooses what to retire
 *   windowTooLarge      D8   the planner keeps WIN+2 rows instead of WIN+1
 *   pruneUngated        D9   ServiceLifecycle prunes its View even when the listing is Unread
 *   completeBeforeRetire D10 teardown has no RetiringAllocations stage: CompleteWorkloadDeletion is emitted once the
 *                            earlier stages are done, rows or not (D11 rests on D10's hazard)
 *
 * WIN is the number of superseded rows kept beside the current one: production TERMINAL_ALLOC_RETENTION = 5 (window
 * 1 + 5 = 6); the model proves the window logic at WIN = 2 (window 3).
 */
module terminal_alloc_conf {
  type ConfStep =
    | init
    | EvalWL({ issue: bool, dispatch: bool })
    | EvalSL({ dispatch: bool })
    | Terminate({ i: int })
    | Acquire({ i: int })
    | Release({ i: int })
    | LateProbe({ i: int })
    | UnsafeRetire({ a: int, b: int })
    | FlipListing
    | Withdraw
    | Delete
    | Redeclare
    | Idle
}


module terminal_alloc {
  import terminal_alloc_conf.ConfStep from "./terminal_alloc"
  const OFF: Set[str]
  const REC: bool
  const WIN: int
  const SL: str

  val MAXI: int = 5
  val ATT: Set[int] = 0.to(MAXI - 1)
  // SL selects the action families a check explores (cone of influence): "store" drops the Service families,
  // "views" drops the lease, probe and teardown families, "full" keeps every family.
  val ST: bool = SL != "views"
  val VW: bool = SL != "store"
  val BUG_UPSERT: bool = OFF.contains("probeUpsert")
  val BUG_LEASE: bool = OFF.contains("ignoreLease")
  val BUG_WIN: bool = OFF.contains("windowTooLarge")
  val BUG_PRUNE: bool = OFF.contains("pruneUngated")
  val BUG_COMPLETE: bool = OFF.contains("completeBeforeRetire")

  type Store = { row: int -> str, lease: int -> bool, probe: int -> bool, nm: int, retired: Set[int] }
  type Wl = { head: str, withdrawn: bool, keys: Set[int] }
  type Sv = { complete: bool, ann: Set[int], emitted: Set[int] }
  type Gh = { removedLive: bool, curBad: bool, bndBad: bool, dup: bool, vwhBad: bool }

  var st: Store
  var wl: Wl
  var sv: Sv
  var gh: Gh
  var conf_step: ConfStep

  pure def maxOf(s: Set[int]): int = s.fold(-1, (m, x) => if (x > m) x else m)
  pure def heldOf(s: Store): Set[int] = 0.to(MAXI - 1).filter(a => s.row.get(a) != "Absent")
  // rank 0 = the highest ordinal (the current allocation)
  pure def rankIn(h: Set[int], i: int): int = h.filter(j => j > i).size()

  val held: Set[int] = heldOf(st)

  // ---------------------------------------------------------------- store (D6): retire_allocations(ids)
  // Atomic: any named held row that is not terminal refuses the whole call and nothing changes; an id with no row is
  // skipped; a retired id loses its row, its probe row and (not modelled separately) its occurrences.
  pure def retireIn(s: Store, ids: Set[int]): { st: Store, refused: bool } = {
    val named = ids.filter(i => s.row.get(i) != "Absent")
    val bad = named.filter(i => s.row.get(i) != "Terminal")
    if (bad.size() > 0) { st: s, refused: true }
    else {
      st: { ...s,
            row: 0.to(MAXI - 1).mapBy(a => if (named.contains(a)) "Absent" else s.row.get(a)),
            probe: 0.to(MAXI - 1).mapBy(a => if (named.contains(a)) false else s.probe.get(a)),
            retired: s.retired.union(named) },
      refused: false,
    }
  }

  action init = all {
    st' = { row: ATT.mapBy(a => "Absent"), lease: ATT.mapBy(a => false), probe: ATT.mapBy(a => false),
            nm: 0, retired: Set() },
    wl' = { head: "Declared", withdrawn: false, keys: Set() },
    sv' = { complete: true, ann: Set(), emitted: Set() },
    gh' = { removedLive: false, curBad: false, bndBad: false, dup: false, vwhBad: false },
    conf_step' = variant("init", ()),
  }

  // ---------------------------------------------------------------- WorkloadLifecycle: one Evaluate
  action EvalWL(issue: bool, dispatch: bool): bool = {
    val h = held
    val hi = maxOf(h)
    val pw = if (BUG_WIN) WIN + 1 else WIN
    // D7/D8: terminal, lease-free rows beyond the window; an ineligible old row does not block newer rows
    val eligible = h.filter(i => rankIn(h, i) > pw and st.row.get(i) == "Terminal"
                                 and (BUG_LEASE or not(st.lease.get(i))))
    val deleting = wl.head == "Deleting"
    // teardown stages EndingAllocations (a non-terminal row) and ReleasingAddresses (a lease) come before D10's stage
    val earlier = h.exists(i => st.row.get(i) == "Live") or h.exists(i => st.lease.get(i))
    val retireAll = deleting and not(earlier) and not(BUG_COMPLETE)
    val plan = if (retireAll) h else eligible
    val completeNow = deleting and not(earlier) and (BUG_COMPLETE or h.size() == 0)
    val sr = retireIn(st, if (dispatch) plan else Set())
    val n = st.nm
    val st1 = sr.st
    val st2 =
      if (issue) { ...st1,
                   row: st1.row.set(n, "Live"), lease: st1.lease.set(n, false), probe: st1.probe.set(n, false),
                   nm: st1.nm + 1 }
      else st1
    // D9: prune to the hydrated set BEFORE the issuance, then record failure memory, then the successor's key
    val keys1 = wl.keys.filter(i => h.contains(i))
    val keys2 = keys1.union(h.filter(i => st.row.get(i) == "Terminal"))
    val keys3 = if (issue) keys2.union(Set(n)) else keys2
    all {
      wl.head != "Deleted",
      not(issue) or (dispatch and wl.head == "Declared" and not(wl.withdrawn) and n < MAXI),
      st' = st2,
      wl' = { ...wl, keys: keys3, head: if (dispatch and completeNow) "Deleted" else wl.head },
      sv' = sv,
      gh' = { ...gh,
              removedLive: gh.removedLive or ATT.exists(i => st.row.get(i) == "Live" and st1.row.get(i) == "Absent"),
              curBad: gh.curBad or (wl.head == "Declared" and h.size() > 0
                                    and st.row.get(hi) != "Absent" and st1.row.get(hi) == "Absent"),
              // D8: after planning, no eligible row beyond the model's window (WIN) is left unnamed
              bndBad: gh.bndBad or h.exists(i => rankIn(h, i) > WIN and st.row.get(i) == "Terminal"
                                                  and not(st.lease.get(i)) and not(plan.contains(i))),
              vwhBad: gh.vwhBad or not(keys3.subseteq(if (issue) h.union(Set(n)) else h)) },
      conf_step' = if (REC) variant("EvalWL", { issue: issue, dispatch: dispatch }) else conf_step,
    }
  }
  action Iss = EvalWL(true, true)
  action Plain = EvalWL(false, true)
  action WlCrash = EvalWL(false, false)

  // ---------------------------------------------------------------- ServiceLifecycle: one Evaluate
  action EvalSL(dispatch: bool): bool = {
    val h = held
    val unread = not(sv.complete)
    val newT = h.filter(i => st.row.get(i) == "Terminal" and not(sv.ann.contains(i)))
    val emit = if (unread) Set() else newT
    val keep = if (BUG_PRUNE and unread) Set() else h
    val ann2 = if (unread and not(BUG_PRUNE)) sv.ann else sv.ann.union(newT).filter(i => keep.contains(i))
    all {
      sv' = { ...sv, ann: ann2, emitted: if (dispatch) sv.emitted.union(emit) else sv.emitted },
      gh' = { ...gh,
              dup: gh.dup or (dispatch and emit.exists(i => sv.emitted.contains(i))),
              vwhBad: gh.vwhBad or (not(unread) and not(ann2.subseteq(h))) },
      st' = st, wl' = wl,
      conf_step' = if (REC) variant("EvalSL", { dispatch: dispatch }) else conf_step,
    }
  }
  action SlOk = EvalSL(true)
  action SlCrash = EvalSL(false)

  // ---------------------------------------------------------------- environment
  // an allocation exits (A3: a terminal row never returns to non-terminal)
  action Terminate(i: int): bool = all {
    st.row.get(i) == "Live",
    st' = { ...st, row: st.row.set(i, "Terminal") },
    wl' = wl, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Terminate", { i: i }) else conf_step,
  }

  action Acquire(i: int): bool = all {
    st.row.get(i) == "Live", not(st.lease.get(i)),
    st' = { ...st, lease: st.lease.set(i, true) },
    wl' = wl, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Acquire", { i: i }) else conf_step,
  }

  // ReclaimAllocationNetwork: reads the finished row, releases the lease
  action Release(i: int): bool = all {
    st.lease.get(i), st.row.get(i) == "Terminal",
    st' = { ...st, lease: st.lease.set(i, false) },
    wl' = wl, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Release", { i: i }) else conf_step,
  }

  // A1: a probe task writes after the terminal row; update-only (D6): dropped when no row is held for the id
  action LateProbe(i: int): bool = all {
    i < st.nm,
    st' = if (BUG_UPSERT or st.row.get(i) != "Absent") { ...st, probe: st.probe.set(i, true) } else st,
    wl' = wl, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("LateProbe", { i: i }) else conf_step,
  }

  // a request that violates the store precondition (planner/store disagreement): it names a live row and a terminal
  // one; the store must refuse the whole call and change nothing
  action UnsafeRetire(a: int, b: int): bool = {
    val sr = retireIn(st, Set(a, b))
    all {
      st.row.get(a) == "Live", st.row.get(b) == "Terminal",
      st' = sr.st,
      wl' = wl, sv' = sv,
      gh' = { ...gh, removedLive: gh.removedLive or ATT.exists(i => st.row.get(i) == "Live" and sr.st.row.get(i) == "Absent") },
      conf_step' = if (REC) variant("UnsafeRetire", { a: a, b: b }) else conf_step,
    }
  }

  // the listing the next ServiceLifecycle Evaluate sees flips between Complete (true) and Unread (false)
  action FlipListing = all {
    sv' = { ...sv, complete: not(sv.complete) },
    st' = st, wl' = wl, gh' = gh,
    conf_step' = if (REC) variant("FlipListing", ()) else conf_step,
  }

  action Withdraw = all {
    wl.head == "Declared", not(wl.withdrawn),
    wl' = { ...wl, withdrawn: true },
    st' = st, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Withdraw", ()) else conf_step,
  }

  // workload delete: the head enters Deleting and the intent is gone
  action Delete = all {
    wl.head == "Declared",
    wl' = { ...wl, head: "Deleting", withdrawn: true },
    st' = st, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Delete", ()) else conf_step,
  }

  // a same-id redeclare after Deleted
  action Redeclare = all {
    wl.head == "Deleted",
    wl' = { ...wl, head: "Declared", withdrawn: false },
    st' = st, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Redeclare", ()) else conf_step,
  }

  action Idle = all {
    st' = st, wl' = wl, sv' = sv, gh' = gh,
    conf_step' = if (REC) variant("Idle", ()) else conf_step,
  }

  action StepTerminate = { nondet i = ATT.oneOf() Terminate(i) }
  action StepAcquire = all { ST, nondet i = ATT.oneOf(); Acquire(i) }
  action StepRelease = all { ST, nondet i = ATT.oneOf(); Release(i) }
  action StepLateProbe = all { ST, nondet i = ATT.oneOf(); LateProbe(i) }
  action StepUnsafeRetire = all { ST, nondet a = ATT.oneOf(); nondet b = ATT.oneOf(); UnsafeRetire(a, b) }

  action step = any {
    Iss, Plain, WlCrash, StepTerminate,
    StepAcquire, StepRelease, StepLateProbe, StepUnsafeRetire,
    all { ST, Withdraw }, all { ST, Delete }, all { ST, Redeclare },
    all { VW, SlOk }, all { VW, SlCrash }, all { VW, FlipListing },
    Idle,
  }

  // ---------------------------------------------------------------- invariants (named after the decision they defend)
  // D6/D7: the store never removes a non-terminal row (it refuses the call)
  val RetireOnlyTerminal: bool = not(gh.removedLive)
  // D7: no row is removed while leased: a lease never outlives its row (A2)
  val LeaseSafety: bool = ATT.forall(i => st.lease.get(i) implies st.row.get(i) != "Absent")
  // D7/D8: the highest-ordinal row is never removed while the workload is Declared
  val CurrentAlwaysHeld: bool = not(gh.curBad)
  // D8: after each plan no terminal lease-free row beyond the window of WIN+1 is left unnamed
  val Bounded: bool = not(gh.bndBad)
  // D6: a retired id never has a row or a probe row again
  val NoResurrection: bool = st.retired.forall(i => st.row.get(i) == "Absent" and not(st.probe.get(i)))
  // D9: FinalizeFailed is emitted at most once per terminal allocation id
  val NoReEmit: bool = not(gh.dup)
  // D9: after an Evaluate the View keys are within the hydrated set (plus ids issued in that Evaluate)
  val ViewWithinHeld: bool = not(gh.vwhBad)
  // D10: a Deleted workload holds no allocation row and no probe row
  val DeletedHoldsNoRows: bool = wl.head == "Deleted" implies ATT.forall(i => st.row.get(i) == "Absent" and not(st.probe.get(i)))
  val Safety: bool = and { RetireOnlyTerminal, LeaseSafety, CurrentAlwaysHeld, Bounded, NoResurrection, NoReEmit,
                           ViewWithinHeld, DeletedHoldsNoRows }

  // ---------------------------------------------------------------- progress (D8): rows bounded once the resync pass runs
  // Fairness only on Overdrive's own action: the resync pass's Evaluate of the WorkloadLifecycle target (a plain,
  // dispatching Evaluate). Not fair: issuance, exits, leases, probe writes, crashes, delete, listing flips.
  val noDebt: bool = held.forall(i => not(rankIn(held, i) > WIN and st.row.get(i) == "Terminal" and not(st.lease.get(i))))
  action fResync = Plain
  temporal FairResync = weakFair(fResync, (st, wl, sv, gh, conf_step))
  temporal rowsBoundedEventually = FairResync.implies(always(eventually(noDebt)))

  // ---------------------------------------------------------------- named runs (window = current + WIN = 2 superseded, so 3 rows kept)
  // D8: a crash loop past the window retires the oldest terminal row each time; the View keys follow one Evaluate later
  run RetireOldestBeyondWindow = init
    .then(Iss).then(Terminate(0)).then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2))
    .then(Iss).then(Terminate(3))
    .expect(held == Set(0, 1, 2, 3))
    .then(Plain).expect(held == Set(1, 2, 3) and st.retired == Set(0) and Safety)
    .then(Iss).then(Terminate(4)).then(Plain)
    .expect(held == Set(2, 3, 4) and st.retired == Set(0, 1) and wl.keys == Set(1, 2, 3, 4) and Safety)
    .then(Plain).expect(wl.keys == Set(2, 3, 4) and Bounded and CurrentAlwaysHeld and Safety)

  // D6: a late probe write for a retired id leaves no row; one for a held id is accepted
  run LateProbeWriteDropped = init
    .then(Iss).then(Terminate(0)).then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2))
    .then(Iss).then(Terminate(3))
    .then(LateProbe(0)).expect(st.probe.get(0))
    .then(Plain).expect(st.row.get(0) == "Absent" and not(st.probe.get(0)) and st.retired == Set(0))
    .then(LateProbe(0)).expect(not(st.probe.get(0)) and st.row.get(0) == "Absent" and NoResurrection)
    .then(LateProbe(1)).expect(st.probe.get(1) and Safety)

  // D7: a leased old row stays, a newer eligible row still retires, the leased row retires once released
  run LeaseHolderStaysThenRetires = init
    .then(Iss).then(Acquire(0)).then(Terminate(0))
    .then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2)).then(Iss).then(Terminate(3))
    .then(Iss).then(Terminate(4))
    .then(Plain)
    .expect(held == Set(0, 2, 3, 4) and st.lease.get(0) and st.retired == Set(1) and LeaseSafety and Safety)
    .then(Release(0)).then(Plain)
    .expect(held == Set(2, 3, 4) and st.retired == Set(0, 1) and LeaseSafety and Safety)

  // D9: a retire, then a crash before the next View write, then the prune: no FinalizeFailed twice; a plan lost to a
  // crash is recomputed
  run CrashBetweenRetireAndPrune = init
    .then(Iss).then(Terminate(0)).then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2))
    .then(Iss).then(Terminate(3))
    .then(SlOk).expect(sv.ann == Set(0, 1, 2, 3) and sv.emitted == Set(0, 1, 2, 3))
    .then(WlCrash).expect(held == Set(0, 1, 2, 3))
    .then(Plain).expect(held == Set(1, 2, 3))
    .then(SlCrash).expect(sv.ann == Set(1, 2, 3) and not(gh.dup))
    .then(Iss).then(Terminate(4)).then(SlOk)
    .expect(sv.ann == Set(1, 2, 3, 4) and sv.emitted == Set(0, 1, 2, 3, 4) and NoReEmit and Safety)

  // D9: an Unread listing emits nothing and prunes nothing; the next Complete listing emits no duplicate
  run UnreadListingPrunesNothing = init
    .then(Iss).then(Terminate(0)).then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2))
    .then(Iss).then(Terminate(3))
    .then(SlOk).expect(sv.ann == Set(0, 1, 2, 3))
    .then(FlipListing).then(Plain).then(SlOk)
    .expect(held == Set(1, 2, 3) and sv.ann == Set(0, 1, 2, 3) and sv.emitted == Set(0, 1, 2, 3) and not(gh.dup) and Safety)
    .then(FlipListing).then(SlOk)
    .expect(sv.ann == Set(1, 2, 3) and sv.emitted == Set(0, 1, 2, 3) and NoReEmit and ViewWithinHeld and Safety)

  // D6: the store refuses a retire naming a live row beside a terminal one, and changes nothing
  run StoreRefusesNonTerminal = init
    .then(Iss).then(Iss).then(Terminate(1))
    .then(UnsafeRetire(0, 1))
    .expect(held == Set(0, 1) and st.row.get(0) == "Live" and st.row.get(1) == "Terminal"
            and st.retired == Set() and RetireOnlyTerminal and Safety)

  // D7: a withdrawn workload (no intent) is retired beyond its window by a resync Evaluate; the current row stays
  run OrphanRetiredAtResync = init
    .then(Iss).then(Terminate(0)).then(Iss).then(Terminate(1)).then(Iss).then(Terminate(2))
    .then(Iss).then(Terminate(3))
    .then(Withdraw).then(Plain)
    .expect(held == Set(1, 2, 3) and wl.withdrawn and wl.head == "Declared" and CurrentAlwaysHeld and Safety)

  // D10: teardown waits for the earlier stages, retires every row, and only then completes the deletion
  run DeleteRetiresBeforeDeleted = init
    .then(Iss).then(Acquire(0)).then(Terminate(0)).then(Iss)
    .then(Delete).then(Plain)
    .expect(wl.head == "Deleting" and held == Set(0, 1))
    .then(Terminate(1)).then(Plain)
    .expect(wl.head == "Deleting" and held == Set(0, 1))
    .then(Release(0)).then(Plain)
    .expect(wl.head == "Deleting" and held == Set() and st.retired == Set(0, 1))
    .then(Plain)
    .expect(wl.head == "Deleted" and wl.keys == Set() and DeletedHoldsNoRows and Safety)

  // D10/D11: after Deleted a redeclare starts with no old rows, so the first issue is ordinal 1 (rank 1 among held)
  run RedeclareStartsEmpty = init
    .then(Iss).then(Terminate(0)).then(Delete).then(Plain).then(Plain)
    .expect(wl.head == "Deleted" and held == Set() and DeletedHoldsNoRows)
    .then(Redeclare).then(Iss)
    .expect(wl.head == "Declared" and held == Set(1) and held.filter(j => j <= 1).size() == 1
            and st.retired == Set(0) and Safety)
}

// Main instances: the proposed rules, window WIN = 2. Every invariant holds. The store instance explores the store,
// planner, lease, probe and teardown families, the views instance the Service and Workload View families; each invariant
// reads only variables its instance's families write.
module terminal_retire_store { import terminal_alloc(OFF = Set(), REC = false, WIN = 2, SL = "store").* from "./terminal_alloc" }
module terminal_retire_views { import terminal_alloc(OFF = Set(), REC = false, WIN = 2, SL = "views").* from "./terminal_alloc" }
// Conformance main: every family, records conf_step; only the named runs are checked on it.
module terminal_retire_conf { import terminal_alloc(OFF = Set(), REC = true, WIN = 2, SL = "full").* from "./terminal_alloc" }
