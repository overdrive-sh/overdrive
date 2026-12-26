// -*- mode: Bluespec; -*-
/**
 * Gateway Application owner, drain and supersession only (public-ingress-gateway DESIGN, remediation r1): ADR-0222
 * (the owner stages a new generation, promotes it when the gateway-local gate passes, moves the prior generation to Draining,
 * retires a Draining generation by itself when its admitted connections reach zero (eager), and never restores a superseded
 * generation).
 *
 * Route activation (R-65, Gate G-1 "Failed-candidate rule") does not depend on backend health or backend
 * authentication. `probe_result(tok, ok)` is the GATEWAY-LOCAL GATE verdict only (identity ensure_current usable, relay
 * and sentinel connect probes accepted, gate deadline, listener bind), delivered at most once per staged token (GA-1).
 * No Service property (reachability, backends, health, authentication) is an input, and the model has no Service or
 * backend variable. The action/run/check names (`probe_result`, `late_probe_after_supersession`) are kept as model names. `route_declare` models the owner's OBSERVATION of a Route change: a
 * Route committed in intent but not yet observed by the owner is unobservable, so promoting the candidate the owner
 * holds is equivalent to the Route committing just after the promotion; the discard of a result applies once
 * `route_declare` has happened. The owner records a failed candidate by its Route generation (`failed_rg`, 0 = none) and
 * does not re-stage that generation until the owner observes a Route change (`route_declare`) or the Route ends
 * (`route_withdraw`).
 *
 * Reduced scope: route/frontend/key whole-object coherence, bind gating (ADR-0230), last-usable key preservation
 * (ADR-0231), identity loss, cold-boot order and shutdown ordering are sequential rules of one task and are DISTILL
 * seeded-sim or unit obligations, not modelled here.
 *
 * Protocol: a Route declare creates a new Route generation `route_gen`. `stage` creates a candidate {gid, rg} from
 * the live Route (supersedes a pending candidate; the superseded token's probe result may still arrive). A
 * `probe_result` for the CURRENT staged token whose Route generation is still live promotes it: Current := candidate,
 * prior Current -> Draining. A result for a superseded or discarded token changes nothing. `route_withdraw` clears
 * the staged candidate and moves Current to Draining. Connections lease the Current generation; `retire` removes a
 * Draining generation only at zero leases.
 *
 * OFF names the rules switched off (hazards in hazard/):
 *   restageFailed      `stage` ignores `failed_rg` (R-65)
 *   retireWhileLeased  a Draining generation is retired while its lease count is non-zero (ADR-0222)
 *   restartKeepsLeases `restart_owner` leaves the admission leases in place (Q8)
 *
 * Model-only (the driver does not project them): `staged`, `inflight`, `leases`, `next_gid`, `route_on`, `route_gen`,
 * `failed_rg`, `conf_step`. Conformance projection:
 * current_generation, draining_generations <- GatewayStatusReads::application_status().
 *
 * ASSUMPTION GA-1: the gateway-local gate result (`probe_result`) is delivered at most once per staged token (discharged by the probe
 * owner's unit-level test). A lease is an RAII guard (released exactly once by construction).
 */
module gateway_application_conf {
  type ConfStep =
    | init
    | route_declare
    | route_withdraw
    | stage
    | probe_result({ tok: int, ok: bool })
    | retire({ gid: int })
    | open_connection
    | close_connection({ gid: int })
    | restart_owner
}

module gateway_application {
  import gateway_application_conf.ConfStep from "./gateway_application"
  const OFF: Set[str]
  const REC: bool

  val MAXR: int = 3     // Route generations
  val MAXG: int = 4     // application generation ids
  val MAXC: int = 2     // simultaneous admitted connections
  val BUG_RETIRE: bool = OFF.contains("retireWhileLeased")
  val BUG_RESTAGE: bool = OFF.contains("restageFailed")
  val BUG_RESTART: bool = OFF.contains("restartKeepsLeases")

  type Obj = { gid: int, rg: int }
  type S = {
    route_on: bool, route_gen: int, failed_rg: int,
    staged: Set[Obj], current: Set[Obj], draining: Set[Obj],
    inflight: Set[int],
    next_gid: int,
    leases: int -> int,
  }

  var st: S
  var conf_step: ConfStep

  pure val zeroLeases: int -> int = 1.to(MAXG).mapBy(i => 0)
  pure def totalLeases(m: int -> int): int = m.keys().fold(0, (a, k) => a + m.get(k))

  val s0: S = {
    route_on: false, route_gen: 0, failed_rg: 0, staged: Set(), current: Set(), draining: Set(), inflight: Set(),
    next_gid: 1, leases: zeroLeases,
  }

  // ADR-0222 (eager retirement): the owner retires a Draining generation by itself the moment its leases reach zero,
  // so no other step runs while a zero-lease Draining generation is pending; only `retire` may.
  val noPendingRetire: bool = st.draining.forall(o => st.leases.get(o.gid) > 0)
  // a demoted Current joins Draining only while it is leased; a zero-lease one is retired in the same action
  pure def demote(cur: Set[Obj], lv: int -> int): Set[Obj] = cur.filter(o => lv.get(o.gid) > 0)

  action init = all { st' = s0, conf_step' = variant("init", ()) }

  action go(n: S, c: ConfStep): bool = all {
    st' = n,
    conf_step' = if (REC) c else conf_step,
  }

  // PublicRouteSetHandle::apply (declare, or replace of the same Route): a new Route generation
  action route_declare: bool = all {
    noPendingRetire, st.route_gen < MAXR,
    go({ ...st, route_on: true, route_gen: st.route_gen + 1, failed_rg: 0 }, variant("route_declare", ())),
  }

  // withdrawal: the pending candidate is discarded (its token stays in flight), Current moves to Draining
  action route_withdraw: bool = all {
    noPendingRetire, st.route_on,
    go({ ...st, route_on: false, failed_rg: 0, staged: Set(), current: Set(),
         draining: st.draining.union(demote(st.current, st.leases)) },
       variant("route_withdraw", ())),
  }

  // the owner stages a candidate from the live Route (supersedes a pending one; its probe result may still arrive)
  val stageGuard: bool = and {
    noPendingRetire, st.route_on, st.next_gid <= MAXG,
    st.staged.union(st.current).forall(o => o.rg != st.route_gen),
    // R-65: a Route generation whose candidate failed the gateway-local gate is not staged again
    BUG_RESTAGE or st.failed_rg != st.route_gen,
  }
  action stage: bool = all {
    stageGuard,
    go({ ...st,
         staged: Set({ gid: st.next_gid, rg: st.route_gen }),
         inflight: st.inflight.union(Set(st.next_gid)),
         next_gid: st.next_gid + 1 },
       variant("stage", ())),
  }

  // gateway-local gate verdict (identity ensure_current, relay and sentinel connect probes, gate deadline, bind); no Service input
  action probe_result(tok: int, ok: bool): bool = {
    val matches = st.staged.exists(o => o.gid == tok)
    val cand = st.staged.filter(o => o.gid == tok)
    val promote = matches and ok and st.route_on and cand.forall(o => o.rg == st.route_gen)
    all {
      noPendingRetire, st.inflight.contains(tok),
      go(
        if (promote) {
          ...st,
          inflight: st.inflight.exclude(Set(tok)),
          staged: Set(),
          current: cand,
          draining: st.draining.union(demote(st.current, st.leases)),
        } else {
          ...st,
          inflight: st.inflight.exclude(Set(tok)),
          // a failed result removes only the staged candidate; a superseded token changes nothing
          staged: if (matches) Set() else st.staged,
          // R-65: a gate failure of the candidate for the live Route generation is recorded by that generation
          failed_rg: if (matches and not(ok) and st.route_on and cand.forall(o => o.rg == st.route_gen)) st.route_gen
                     else st.failed_rg,
        },
        variant("probe_result", { tok: tok, ok: ok })),
    }
  }

  // a Draining generation is retired only after its retained connections have closed
  action retire(gid: int): bool = all {
    st.draining.exists(o => o.gid == gid), BUG_RETIRE or st.leases.get(gid) == 0,
    go({ ...st, draining: st.draining.filter(o => o.gid != gid) }, variant("retire", { gid: gid })),
  }

  // GatewayAdmission::acquire_connection: the connection retains the whole Current object
  action open_connection: bool = all {
    noPendingRetire, st.current.size() == 1, totalLeases(st.leases) < MAXC,
    go({ ...st, leases: st.current.fold(st.leases, (m, o) => m.set(o.gid, m.get(o.gid) + 1)) },
       variant("open_connection", ())),
  }

  action close_connection(gid: int): bool = all {
    noPendingRetire, st.leases.get(gid) > 0,
    go({ ...st, leases: st.leases.set(gid, st.leases.get(gid) - 1) }, variant("close_connection", { gid: gid })),
  }

  // owner restart (ruling Q8): one environment event, the old owner's GatewayHandle::shutdown and the successor's composition.
  // The shutdown ends every admitted connection and retires every generation; the Route stays in intent (`route_on`,
  // `route_gen` unchanged), the successor stages afresh and the gid numbering continues (`next_gid` unchanged). The
  // successor's first evaluate clears any failed-candidate record. No crash restart is modelled.
  action restart_owner: bool = all {
    noPendingRetire,
    go({ ...st, failed_rg: 0, staged: Set(), current: Set(), draining: Set(), inflight: Set(),
         leases: if (BUG_RESTART) st.leases else zeroLeases },
       variant("restart_owner", ())),
  }

  // stutter (QC-2, ruling 7): exhaustive main only; the conformance main (REC = true) never takes it. `stage` and
  // `retire` stay explicit steps: they are owner-autonomous (the owner performs them itself; the driver yields until the
  // owner is idle and asserts the step's postcondition through `application_status()`).
  action idle: bool = all { not(REC), noPendingRetire, st' = st, conf_step' = conf_step }

  action step = {
    nondet t = 1.to(MAXG).oneOf()
    nondet ok = Set(true, false).oneOf()
    any {
      route_declare, route_withdraw, stage, probe_result(t, ok), retire(t), open_connection,
      close_connection(t), restart_owner, idle,
    }
  }

  // ------------------------------------------------------------------ invariants
  val allObjs: Set[Obj] = st.current.union(st.draining)
  // ADR-0222: a connection's retained object stays in Current or Draining until its count is zero
  val DrainRetainsUntilLeasesZero: bool =
    st.leases.keys().forall(gid => st.leases.get(gid) > 0 implies allObjs.exists(o => o.gid == gid))
  // ADR-0222: a result for a superseded or discarded token never produced a Current object newer than its input:
  // at most one Current exists, Current is never also Draining, and a pending candidate is newer than Current
  val SupersededResultNeverRestores: bool = and {
    st.current.size() <= 1,
    st.current.forall(c => st.draining.forall(d => d.gid != c.gid)),
    st.current.forall(c => st.staged.forall(g => g.gid > c.gid)),
  }
  // R-65: while a Route generation is recorded failed, it is the live generation and neither staged nor Current
  val FailedCandidateNotRestaged: bool =
    st.failed_rg != 0 implies and {
      st.failed_rg == st.route_gen,
      st.staged.union(st.current).forall(o => o.rg != st.failed_rg),
    }
  val Safety: bool = and { DrainRetainsUntilLeasesZero, SupersededResultNeverRestores, FailedCandidateNotRestaged }

  // ------------------------------------------------------------------ named runs
  // supersede, drain, retire: the displaced generation serves its connection until it closes, then retires
  run replace_valid = init
    .then(route_declare).then(stage).then(probe_result(1, true))
    .then(open_connection)
    .then(route_declare).then(stage)
    .expect(st.current.forall(o => o.rg == 1) and st.staged.forall(o => o.rg == 2))
    .then(probe_result(2, true))
    .expect(st.current.forall(o => o.gid == 2 and o.rg == 2) and st.draining.exists(o => o.gid == 1) and Safety)
    .then(close_connection(1)).then(retire(1))
    .expect(st.draining.size() == 0 and st.current.size() == 1 and Safety)

  // withdraw: Current drains and is retired only after the connection closes; a late probe result for the
  // discarded staged token does not restore anything
  run route_withdraw_drain = init
    .then(route_declare).then(stage).then(probe_result(1, true))
    .then(open_connection)
    .then(route_declare).then(stage).expect(st.staged.size() == 1 and st.inflight == Set(2))
    .then(route_withdraw)
    .expect(st.current.size() == 0 and st.staged.size() == 0 and st.draining.exists(o => o.gid == 1))
    .then(probe_result(2, true))
    .expect(st.current.size() == 0 and st.staged.size() == 0 and Safety)
    .then(close_connection(1)).then(retire(1))
    .expect(st.draining.size() == 0 and st.current.size() == 0 and Safety)

  // R-65: a gate failure records the Route generation; the owner does not re-stage it until the Route changes
  run failed_candidate_not_restaged = init
    .then(route_declare).then(stage).then(probe_result(1, false))
    .expect(st.failed_rg == 1 and st.staged.size() == 0 and st.current.size() == 0 and Safety)
    .expect(not(stageGuard))
    .then(route_declare)
    .expect(st.failed_rg == 0 and stageGuard)
    .then(stage)
    .expect(st.staged.forall(o => o.gid == 2 and o.rg == 2) and Safety)

  // a probe result for a superseded staged token is discarded: the newer candidate stays staged, nothing is promoted
  run late_probe_after_supersession = init
    .then(route_declare).then(stage)
    .then(route_declare).then(stage)
    .expect(st.staged.forall(o => o.gid == 2) and st.inflight == Set(1, 2))
    .then(probe_result(1, true))
    .expect(st.current.size() == 0 and st.staged.forall(o => o.gid == 2) and st.inflight == Set(2) and Safety)
    .then(probe_result(2, true))
    .expect(st.current.forall(o => o.gid == 2 and o.rg == 2) and st.staged.size() == 0 and Safety)

  // owner restart (ruling Q8): a leased Current is withdrawn to a leased Draining, a second candidate fails the gate; the
  // restart ends every connection, empties every generation and clears the failed record, keeps the Route (route_on,
  // route_gen) and the gid numbering (next_gid); the successor stages the live Route afresh as gid 3
  run restart_owner_ends_connections_and_restages = init
    .then(route_declare).then(stage).then(probe_result(1, true))
    .then(open_connection)
    .then(route_withdraw)
    .expect(st.current.size() == 0 and st.draining.exists(o => o.gid == 1) and st.leases.get(1) == 1 and Safety)
    .then(route_declare).then(stage).then(probe_result(2, false))
    .expect(st.failed_rg == 2 and st.staged.size() == 0 and st.inflight.size() == 0 and st.next_gid == 3 and Safety)
    .then(restart_owner)
    .expect(st.current.size() == 0 and st.draining.size() == 0 and st.staged.size() == 0 and st.inflight.size() == 0
            and totalLeases(st.leases) == 0 and st.failed_rg == 0
            and st.route_on and st.route_gen == 2 and st.next_gid == 3 and Safety)
    .then(stage)
    .expect(st.staged.forall(o => o.gid == 3 and o.rg == 2) and st.inflight == Set(3) and Safety)
}

// Main instance: the approved rules. TLC checks Safety exhaustively.
module app_ok { import gateway_application(OFF = Set(), REC = false).* from "./gateway_application" }
// Conformance main: records `conf_step`; only the named runs are checked on it.
module app_conf { import gateway_application(OFF = Set(), REC = true).* from "./gateway_application" }

// Trace validation (dst-seed-exploration, ADR-0422, Q10): the instance the generated chunks import. It adds no invariant and
// no check beyond typecheck. A Quint import is not transitive, so the instance is imported here (not exported) and every spec
// action a recorded effect maps to is wrapped as `t_<Name>`; the generated run calls only the wrappers, `start_trace` and
// `app_projects` (spike/findings-trace-module-import.md). The bounds MAXR, MAXG and MAXC stay in gateway_application.
module app_trace {
  import gateway_application(OFF = Set(), REC = true).* from "./gateway_application"

  action start_trace = init
  action t_route_declare: bool = route_declare
  action t_route_withdraw: bool = route_withdraw
  action t_stage: bool = stage
  action t_probe_result(tok: int, ok: bool): bool = probe_result(tok, ok)
  action t_retire(gid: int): bool = retire(gid)
  action t_open_connection: bool = open_connection
  action t_close_connection(gid: int): bool = close_connection(gid)
  action t_restart_owner: bool = restart_owner

  def app_projects(current: Set[int], draining: Set[int]): bool =
    st.current.map(o => o.gid) == current and st.draining.map(o => o.gid) == draining and Safety
}
