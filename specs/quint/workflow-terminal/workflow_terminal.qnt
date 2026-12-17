/**
 * Workflow terminal outcome and step-result persistence. One state machine, four decisions.
 *
 * D-WT (ADR-0403): the engine publishes the `WorkflowTerminal` observation row for an instance ONLY from a Terminal entry already
 *   durable in the instance's journal, so a reported terminal outcome never changes. A failed Terminal append is retried IN PLACE by
 *   the same task (it stays `Decided`, holding its claim, nothing published).
 * D-WS (ADR-0404): every journal append or read infrastructure failure is retried in place (the task stays `Driving` holding its
 *   claim, nothing observable changes); an infrastructure fault NEVER becomes a terminal status.
 * D-WR (ADR-0407): a failed Terminal append leaves no partial entry but MAY HAVE COMMITTED (`landed`); the retry reconciles first
 *   (the engine reloads and compares the journal's length with the entries it has written): a landed entry means success, no second
 *   entry. (The adapter dropping its database and lazily reopening it is ADR-0406: environment/adapter behaviour, unmodelled.)
 * D-B1 (ADR-0405): `start` takes the live-instance claim FIRST, then loads the journal under the claim.
 *
 * ONE workflow instance, ONE engine process at a time. See README.md for the abstraction and the assumptions.
 *
 * Abstraction: the body's outcome is the external environment input `ext` (the behaviour of the non-journaled external steps); it
 * does NOT depend on the disk.
 *
 *   StartLoad    a `start` loads the journal (snapshot `pend` = whether it holds a Terminal at that moment)
 *   StartClaim   the same `start` takes the claim. Design (STALE = false): re-reads the CURRENT journal under the claim; Terminal =>
 *                republish from it, no task; none => task Driving. Claim held: a no-op. Hazard (STALE = true): trusts the snapshot
 *   StartFresh   a start whose load and claim are adjacent: the interleaving partner of a StartLoad..StartClaim pair
 *   StepFailInfra  hazard only (INFRA): Driving, disk faulty: the step append fails and the task decides FailedInfra
 *   Decide       Driving, disk healthy: the step append succeeds; Decided(ext). Disabled while the disk is faulty: a Driving task
 *                with a faulty disk IS the parked state, holding its claim
 *   AppendOk     Decided(s), disk healthy: a Terminal entry for s becomes durable (no dedup); task Journaled. When `landed` the retry
 *                is idempotent: the entry is already journaled, nothing is appended (hazard NODEDUP: appended again)
 *   AppendFail   Decided(s), disk faulty: the append returns Err, the task STAYS Decided holding its claim. Nondeterministic: (a) not
 *                committed, nothing changes; (b) committed (`landed`): the Terminal is durable, nothing published
 *   Publish      Journaled: row := the status the task appended, claim released (Done)
 *   PublishFail  Journaled, obsFaulty: the row write fails, the task ends and releases its claim; the journal keeps the Terminal
 *   DiskFail / DiskHeal, ObsFail / ObsHeal, ExtSet, Crash   environment actions. A graceful engine shutdown is Crash
 *
 * Two instances of the one machine: the FINE one (COARSE = false) is exhaustively checked; the CONFORMANCE one (COARSE = true, main
 * wt_conf) steps at driving-port granularity (see README.md).
 *
 * Ghosts (MODEL-ONLY, never projected): `ever` every status ever published as a row; `tcount` the number of Terminal entries ever
 * appended. `landed` (task-local, model-only, never compared): the Decided task's last Terminal append failed after committing.
 * Hazards (hazard/ only): EARLY (ADR-0403), INFRA (ADR-0404), NODEDUP (ADR-0407), STALE (ADR-0405).
 */
module workflow_terminal {
  const EARLY: bool     // true only in a hazard: the row is published before the Terminal is appended
  const INFRA: bool     // true only in a hazard: a failed step append ends the drive and decides FailedInfra
  const STALE: bool     // true only in a hazard: StartClaim trusts the snapshot loaded before the claim
  const NODEDUP: bool   // true only in a hazard: the retry of a landed Terminal append appends again
  const REC: bool       // true on the runs' main: conf_step records the action taken
  const COARSE: bool    // true on the conformance main: step is the port-granularity coarse step
  const FB: int         // fault budget (Crash, DiskFail and ObsFail together)
  const EB: int         // external-behaviour budget (ExtSet)

  val NONE = "none"
  val COMPLETED = "Completed"
  val FAILED = "Failed"
  val FAILED_INFRA = "FailedInfra"
  val NOPEND = "NoPend"
  val PENDNONE = "PendNone"
  val PENDTERM = "PendTerm"

  type ConfStep = | Init | CStartSettle | CStartLive | CStartSettleTermFault | CStartSettleTermFaultLanded | CHealSettle | CObsHealSettle
                  | CDiskFail | CObsFail | CCrash | CExtSet

  type S = {
    journal: str,         // NONE | the first Terminal status in the instance's journal (durable)
    diskFaulty: bool,     // the journal store's append fails
    obsFaulty: bool,      // the observation store's row write fails
    task: str,            // NoTask | Driving | Decided | Published (hazard only) | Journaled | Done
    decided: str,         // the status the task decided (meaningful in Decided, Published, Journaled)
    row: str,             // NONE | the status of the process-local observation row
    ext: str,             // ENVIRONMENT: Completed | Failed, the external steps' behaviour the next drive's body will produce
    pend: str,            // NoPend | PendNone | PendTerm: the snapshot an in-flight start loaded (fine instance only)
    landed: bool,         // MODEL-ONLY: the Decided task's last Terminal append failed AFTER committing (never projected)
    ever: Set[str],       // GHOST: statuses ever published as a row (survives Crash)
    tcount: int,          // GHOST: number of Terminal entries ever appended
    faults: int,
    eb: int
  }

  var st: S
  var conf_step: ConfStep   // model-only: the action taken, for the conformance driver; never compared

  val cur: S = st

  action commit(n: S, t: ConfStep): bool = all {
    st' = n,
    conf_step' = if (REC) t else conf_step,
  }
  // fine-only actions: the conformance driver never replays them, so conf_step is unchanged
  action fine(n: S): bool = all {
    st' = n,
    conf_step' = conf_step,
  }

  action init = all {
    st' = { journal: NONE, diskFaulty: false, obsFaulty: false, task: "NoTask", decided: NONE, row: NONE, ext: COMPLETED,
            pend: NOPEND, landed: false, ever: Set(), tcount: 0, faults: FB, eb: EB },
    conf_step' = Init,
  }

  // the live-instance claim is held by every task phase except NoTask and Done
  pure def held(s: S): bool = s.task != "NoTask" and s.task != "Done"

  // republish from the journal: the row write fails while obsFaulty and nothing changes
  pure def republish(s: S): S =
    if (s.obsFaulty) s else { ...s, row: s.journal, ever: s.ever.union(Set(s.journal)) }

  // the Terminal append: the store has no dedup, so a second append lands as a second entry; the journal projection is the FIRST one
  pure def appendTerm(s: S): S =
    { ...s, journal: if (s.journal == NONE) s.decided else s.journal, tcount: s.tcount + 1 }

  // the Terminal append failed after committing: durable (the first entry), the task stays as it is; idempotent once landed
  pure def landOf(s: S): S = if (s.landed) s else { ...appendTerm(s), landed: true }

  // the retry of a Terminal append reconciles first: a landed entry is the identical entry at that step, so it is success and nothing
  // is appended (hazard NODEDUP: appended again)
  pure def retryTerm(s: S): S =
    if (s.landed and not(NODEDUP)) { ...s, landed: false } else { ...appendTerm(s), landed: false }

  pure def decideOf(s: S): S = { ...s, task: "Decided", decided: s.ext }

  // ---------------------------------------------------------------- fine actions
  action StartLoad = all {
    cur.pend == NOPEND,
    fine({ ...cur, pend: if (cur.journal != NONE) PENDTERM else PENDNONE }),
  }
  action StartClaim = all {
    cur.pend != NOPEND,
    val c = { ...cur, pend: NOPEND }
    any {
      all { held(cur), fine(c) },                                        // claim held: duplicate start, no-op
      // design: re-read the current journal under the claim
      all { not(held(cur)), not(STALE), cur.journal != NONE, fine(republish(c)) },
      all { not(held(cur)), not(STALE), cur.journal == NONE, fine({ ...c, task: "Driving" }) },
      // hazard: trust the snapshot loaded before the claim
      all { not(held(cur)), STALE, cur.pend == PENDTERM, fine(republish(c)) },
      all { not(held(cur)), STALE, cur.pend == PENDNONE, fine({ ...c, task: "Driving" }) },
    },
  }
  action StartFresh = all {
    not(held(cur)),
    any {
      all { cur.journal != NONE, fine(republish(cur)) },
      all { cur.journal == NONE, fine({ ...cur, task: "Driving" }) },
    },
  }
  action StepFailInfra = all {
    INFRA, cur.task == "Driving", cur.diskFaulty,
    fine({ ...cur, task: "Decided", decided: FAILED_INFRA }),
  }
  action Decide = all {
    cur.task == "Driving", not(cur.diskFaulty),
    fine(decideOf(cur)),
  }
  action AppendOk = all {
    not(cur.diskFaulty), cur.task == "Decided" or cur.task == "Published",
    fine({ ...retryTerm(cur), task: if (cur.task == "Decided") "Journaled" else "Done" }),
  }
  action AppendFail = all {
    cur.diskFaulty, cur.task == "Decided" or cur.task == "Published",
    any {
      // (a) not committed. design: the task stays Decided holding its claim. hazard: the row is out, the task ends, claim released
      fine({ ...cur, task: if (cur.task == "Decided") "Decided" else "NoTask" }),
      // (b) committed (design only): the Terminal is durable, the task stays Decided holding its claim
      all { cur.task == "Decided", fine(landOf(cur)) },
    },
  }
  action Publish = all {
    cur.task == "Journaled", not(cur.obsFaulty),
    fine({ ...cur, row: cur.decided, ever: cur.ever.union(Set(cur.decided)), task: "Done" }),
  }
  action PublishFail = all {
    cur.task == "Journaled", cur.obsFaulty,
    fine({ ...cur, task: "NoTask" }),
  }
  action PublishEarly = all {
    EARLY, cur.task == "Decided",
    fine({ ...cur, row: cur.decided, ever: cur.ever.union(Set(cur.decided)), task: "Published", landed: false }),
  }
  action DiskFail = all { cur.faults > 0, not(cur.diskFaulty), commit({ ...cur, diskFaulty: true, faults: cur.faults - 1 }, CDiskFail) }
  action DiskHeal = all { cur.diskFaulty, fine({ ...cur, diskFaulty: false }) }
  action ObsFail = all { cur.faults > 0, not(cur.obsFaulty), commit({ ...cur, obsFaulty: true, faults: cur.faults - 1 }, CObsFail) }
  action ObsHeal = all { cur.obsFaulty, fine({ ...cur, obsFaulty: false }) }
  // the external steps' behaviour changes between drives (a transient failure clears, a retry budget is spent): finite, unfair
  action ExtSet(s: str): bool = all { cur.eb > 0, s != cur.ext, commit({ ...cur, ext: s, eb: cur.eb - 1 }, CExtSet) }
  action ExtAny = {
    nondet s = oneOf(Set(COMPLETED, FAILED))
    ExtSet(s)
  }
  // the process restarts (or the engine shuts down gracefully): no task, in-flight starts die, a fresh observation store (empty,
  // healthy); the journal store and its disk state survive
  action Crash = all {
    cur.faults > 0,
    commit({ ...cur, task: "NoTask", pend: NOPEND, row: NONE, obsFaulty: false, landed: false, faults: cur.faults - 1 }, CCrash),
  }

  action fineStep = any {
    StartLoad, StartClaim, StartFresh, StepFailInfra, Decide, AppendOk, AppendFail, Publish, PublishFail, PublishEarly,
    DiskFail, DiskHeal, ObsFail, ObsHeal, ExtAny, Crash
  }

  // ---------------------------------------------------------------- coarse (port-granularity) actions
  // settle runs the task's enabled fine progress to quiescence: Decide (disk healthy; with a faulty disk the Driving task is parked,
  // or in the INFRA hazard decides FailedInfra); then AppendOk (disk healthy) or park in Decided; then Publish (obs healthy) or
  // PublishFail (task ends, NoTask). The progress steps are mutually exclusive and deterministic, so the run is a function.
  pure def settle(s: S): S = {
    val a = if (INFRA and s.task == "Driving" and s.diskFaulty) { ...s, task: "Decided", decided: FAILED_INFRA } else s
    val b = if (a.task == "Driving" and not(a.diskFaulty)) decideOf(a) else a
    val c = if (b.task == "Decided" and not(b.diskFaulty)) { ...retryTerm(b), task: "Journaled" } else b
    if (c.task == "Journaled")
      (if (c.obsFaulty) { ...c, task: "NoTask" }
       else { ...c, row: c.decided, ever: c.ever.union(Set(c.decided)), task: "Done" })
    else c
  }

  // a `start` with the claim free: StartLoad;StartClaim atomically, then the task to quiescence. With a Terminal in the journal it is
  // the republish and no task is created
  action StartSettle = all {
    not(held(cur)),
    any {
      all { cur.journal != NONE, commit(republish(cur), CStartSettle) },
      all { cur.journal == NONE, commit(settle({ ...cur, task: "Driving" }), CStartSettle) },
    },
  }
  // a `start` while the claim is held (a task parked in Driving or Decided): the duplicate-start no-op
  action StartLive = all { held(cur), commit(cur, CStartLive) }
  // a `start` with the claim free, journal empty, disk healthy: the body decides and the disk fails before the Terminal append (the
  // fine composition StartFresh; Decide; DiskFail). The task stays Decided holding its claim
  action StartSettleTermFault = all {
    not(held(cur)), cur.journal == NONE, not(cur.diskFaulty), cur.faults > 0,
    commit({ ...cur, task: "Decided", decided: cur.ext, diskFaulty: true, faults: cur.faults - 1 }, CStartSettleTermFault),
  }
  // as StartSettleTermFault, but the Terminal append failed AFTER committing: the Terminal is durable, the task stays Decided holding
  // its claim, the disk faulty. The retry (HealSettle) is idempotent
  action StartSettleTermFaultLanded = all {
    not(held(cur)), cur.journal == NONE, not(cur.diskFaulty), cur.faults > 0,
    commit({ ...landOf({ ...cur, decided: cur.ext }), task: "Decided", diskFaulty: true, faults: cur.faults - 1 }, CStartSettleTermFaultLanded),
  }
  // DiskHeal then the parked appends retry to quiescence (just DiskHeal when no task is parked)
  action HealSettle = all { cur.diskFaulty, commit(settle({ ...cur, diskFaulty: false }), CHealSettle) }
  // ObsHeal; no task is ever left at the Journaled phase at quiescence, so nothing to settle
  action ObsHealSettle = all { cur.obsFaulty, commit({ ...cur, obsFaulty: false }, CObsHealSettle) }

  action coarseStep = any { StartSettle, StartLive, StartSettleTermFault, StartSettleTermFaultLanded, HealSettle, ObsHealSettle, DiskFail, ObsFail, ExtAny, Crash }

  action step = if (COARSE) coarseStep else fineStep

  // ---------------------------------------------------------------- invariants
  // D-WT (ADR-0403): a reported terminal outcome never changes
  val I_PUBLISHED_TERMINAL_NEVER_CHANGES = st.ever.size() <= 1
  // D-WT (ADR-0403): a row exists only for a Terminal already durable in the journal
  val I_ROW_IMPLIES_DURABLE_TERMINAL = st.row != NONE implies st.journal == st.row
  // D-B1 (ADR-0405): at most one Terminal entry is ever appended for the instance
  val I_ONE_TERMINAL_ENTRY = st.tcount <= 1
  // D-WS (ADR-0404): an infrastructure fault never becomes a terminal status
  val I_NO_INFRA_TERMINAL = st.journal != FAILED_INFRA
  val Safety = and {
    I_PUBLISHED_TERMINAL_NEVER_CHANGES, I_ROW_IMPLIES_DURABLE_TERMINAL, I_ONE_TERMINAL_ENTRY, I_NO_INFRA_TERMINAL,
  }

  // ---------------------------------------------------------------- progress
  // Fairness only on Overdrive's own actions: a start is (re-)issued (the lifecycle reconciler's resync pass, WA8), the task's steps,
  // and AppendOk, which IS the engine's retry loop re-attempting a parked append (WA6). DiskHeal, ObsHeal, Crash, DiskFail, ObsFail
  // and ExtSet are environment actions: no fairness (design.md "Fairness only on Overdrive's own actions"); their budgets are finite.
  temporal FairProgress = and {
    weakFair(StartLoad, (st, conf_step)), weakFair(StartClaim, (st, conf_step)), 
    weakFair(Decide, (st, conf_step)), weakFair(AppendOk, (st, conf_step)), weakFair(Publish, (st, conf_step)),
  }
  // WA7: disk and observation-store recovery is environment behaviour; liveness is CONDITIONAL on the environment healing and staying
  // healed (a persistently failing disk is a failed node, ADR-0403). No fairness is placed on DiskHeal or ObsHeal.
  temporal EnvironmentHealsAndStaysHealed = eventually(always(not(st.diskFaulty) and not(st.obsFaulty)))
  temporal EventuallyPublished = and { FairProgress, EnvironmentHealsAndStaysHealed }
    .implies(eventually(always(st.journal != NONE and st.row == st.journal)))

  // ---------------------------------------------------------------- named runs (DISTILL's #[quint_test] pins; main wt_conf)
  action happy = init.then(StartSettle)

  run happy_path_publishes_after_durable_terminal = happy
    .expect(st.row == COMPLETED and st.journal == COMPLETED and st.ever == Set(COMPLETED) and st.task == "Done" and st.tcount == 1 and Safety)

  // the body decided and the Terminal append failed: nothing published; after a restart the next drive's outcome is the one reported
  run failed_terminal_append_then_restart_keeps_the_terminal =
    init.then(ExtSet(FAILED)).then(StartSettleTermFault)
    .expect(st.task == "Decided" and held(st) and st.row == NONE and st.journal == NONE and st.ever == Set() and Safety)
    .then(Crash)
    .expect(st.row == NONE and st.journal == NONE and st.task == "NoTask" and st.ever == Set() and Safety)
    .then(HealSettle)
    .then(ExtSet(COMPLETED))
    .then(StartSettle)
    .expect(st.row == COMPLETED and st.journal == COMPLETED and st.ever == Set(COMPLETED) and st.tcount == 1 and Safety)

  run failed_terminal_append_retried_after_heal_publishes_the_same_status =
    init.then(ExtSet(FAILED)).then(StartSettleTermFault)
    .expect(st.task == "Decided" and held(st) and st.row == NONE and st.journal == NONE)
    .then(HealSettle)
    .expect(st.row == FAILED and st.journal == FAILED and st.ever == Set(FAILED) and st.task == "Done" and st.tcount == 1 and Safety)

  // the Terminal append failed after committing: the retry finds the identical entry and succeeds, no second entry
  run failed_terminal_append_that_committed_is_idempotent_on_retry =
    init.then(ExtSet(FAILED)).then(StartSettleTermFaultLanded)
    .expect(st.task == "Decided" and held(st) and st.journal == FAILED and st.row == NONE and st.tcount == 1 and st.ever == Set() and Safety)
    .then(HealSettle)
    .expect(st.row == FAILED and st.journal == FAILED and st.task == "Done" and st.tcount == 1 and st.ever == Set(FAILED) and Safety)

  run step_append_failure_parks_the_body_and_retries_in_place =
    init.then(DiskFail).then(StartSettle)
    .expect(st.task == "Driving" and st.journal == NONE and st.row == NONE and held(st) and st.ever == Set() and st.tcount == 0 and Safety)
    .then(HealSettle)
    .expect(st.row == COMPLETED and st.journal == COMPLETED and st.task == "Done" and st.ever == Set(COMPLETED) and Safety)

  run duplicate_start_while_the_claim_is_held_is_a_noop =
    init.then(DiskFail).then(StartSettle)
    .then(StartLive)
    .expect(st.task == "Driving" and st.journal == NONE and st.row == NONE and st.diskFaulty and st.tcount == 0
            and st.ever == Set() and st.faults == FB - 1 and Safety)
    .then(HealSettle)
    .expect(st.task == "Done" and st.row == COMPLETED and st.tcount == 1 and Safety)

  run crash_between_append_and_row_write_republishes_from_journal =
    init.then(ObsFail).then(StartSettle)
    .expect(st.journal == COMPLETED and st.row == NONE and st.task == "NoTask" and st.ever == Set() and Safety)
    .then(ObsHealSettle)
    .then(StartSettle)
    .expect(st.row == COMPLETED and st.journal == COMPLETED and st.task == "NoTask" and st.ever == Set(COMPLETED) and st.tcount == 1 and Safety)

  run terminal_in_journal_is_never_redriven = happy.then(Crash).then(ExtSet(FAILED)).then(DiskFail).then(StartSettle)
    .expect(st.task == "NoTask" and st.journal == COMPLETED and st.row == COMPLETED and st.ever == Set(COMPLETED) and st.tcount == 1 and Safety)
}

module wt_ok {
  import workflow_terminal(EARLY = false, INFRA = false, STALE = false, NODEDUP = false, REC = false, COARSE = false, FB = 2, EB = 2).* from "./workflow_terminal"
}
module wt_conf {
  import workflow_terminal(EARLY = false, INFRA = false, STALE = false, NODEDUP = false, REC = true, COARSE = true, FB = 2, EB = 2).* from "./workflow_terminal"
}
