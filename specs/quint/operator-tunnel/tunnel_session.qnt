// -*- mode: Bluespec; -*-
/**
 * One operator TCP tunnel session (feature operator-tcp-tunnel, DESIGN 2026-11-29): decisions DD-3 (ADR-0374: length-framed
 * DATA / HALF_CLOSE / END{cause} after the 101), DD-4 (ADR-0375: independent read and write pumps over a split GuestStream),
 * DD-6 (ADR-0377: dial an allocation, not an address; one dial attempt; the row is a hint) and DD-8 (ADR-0379: the
 * TunnelSupervisor owns every session; serve shutdown cancels sessions first and each ends with END(ServeShutdown) within the
 * END write deadline). Interface contracts: feature-delta C2 to C7.
 *
 * ABSTRACTION. One session. Two allocations (1, 2) and two guest addresses (1, 2) in the guest-flow owner's lease table; a
 * lease is none -> active -> retiring (keeps its address) -> released (address free), so the address of a retired allocation can
 * be re-leased to the other one (DD-6). Allocation 1 starts Active at address 1, with a Running observation row (the
 * handler's hint); a row lags its lease. The client sends NB stdin bytes then HALF_CLOSE; the guest writes RB reply bytes then
 * closes. Bytes are counters (a byte's identity and the frame codec are the pure codec's, proven by proptest). The guest's
 * receive window is GCAP bytes; the guest application stops reading at an environment step (the early-responder shape). The
 * wire client->server is unbounded; the server->client wire is unbounded until the client stalls (cliStall: it stops reading
 * for good), which is what the END write deadline exists for.
 *
 * Phases of the request: idle -> selected (row hint read) -> admitted (supervisor permit) -> est (the dial paired and the 101
 * was sent; the slot is held) -> ended; any refusal before the 101 is `refused`. The session's cause ends (term) are
 * "completed" | "reset" (GuestReset) | "alloc" (AllocationEnded) | "shutdown" (ServeShutdown); the first one the conductor
 * observes wins (C3 rule 4).
 *
 * DD-10 (ADR-0374 cause, ADR-0377 surface): the END cause for an allocation ending comes from the owner's lease fact (the
 * lease of the selected allocation is no longer Active; AllocationLeaseWatch), which the conductor selects on even with no
 * stream call pending and samples at its first observation of a terminal event: non-Active gives AllocationEnded whatever the
 * guest event was. DD-11 (ADR-0379): the stop path retires the lease first, then the guest closes or resets (caused by the
 * stop's SHUTDOWN), then the owner aborts any pending call. DD-12 (model only): the model's steps are production's atomic
 * steps: the client-DATA relay is one action, the supervisor's cancel also drops a dial in flight, and the conductor's end is
 * part of the step that makes a terminal event observable. Production runs the conductor to quiescence in the same runtime
 * turn as the event (observe the terminal event, drain the downstream pump so the queued DATA is flushed, write END, drop
 * both halves), so the model has no separate observe, flush and END steps: `commit` settles every state (`settle`): when the
 * client is reading and a terminal cause is observable the session is ended, END written, in the SAME step. A client that
 * stopped reading (cliStall) blocks the END write, so the end waits for the one 1 s deadline: `ConductorDeadline`, the one
 * action that observes the cause and expires the deadline with no END.
 *
 * OFF names the rules switched off (hazards, one per decision):
 *   eagerEnd  DD-3  END(Completed) is declared as soon as the server read the guest's EOF (one direction only) and END is sent
 *                   without flushing the queued DATA
 *   serial    DD-4  one task relays both directions with the guest write awaited inline (the leg-S shape): while it awaits the
 *                   write the server reads nothing from the guest and flushes nothing to the client
 *   byAddr    DD-6  the owner resolves the dial target by the row's address, not by the allocation's own lease
 *   noCancel  DD-8  shutdown closes admission and waits for sessions to end by themselves; it cancels none
 *   firstEvent DD-10 the END cause is taken from the first guest event the conductor observes, not from the owner's lease
 *                   fact; and the conductor does not wake on the lease fact with no guest event
 * REC: true only on the conformance main, where `conf_step` records the action that produced each state (D-UP-1, as the
 * other subsystems do), so `#[quint_test]` and `#[quint_run]` can read the action and its picks from the trace.
 *
 * ASSUMPTIONS (each mapped in README.md to the item that discharges it):
 *   A-HALFCLOSE  the vsock shutdown_write half-close reaches the guest as EOF, and a VMM exit resets the host vsock
 *   A-ABORT      an owner abort wakes a PENDING read and write on BOTH halves of a stream with ConnectionAborted, and
 *                releases the node slot and quota place at once; dropping the last half releases them otherwise. It wakes
 *                nothing when no call is pending (the lease fact, ObserveLeaseEnded, covers that case)
 *   A-LEASEWATCH the lease watch is a projection of the owner's lease phase with a change wake: it becomes ended when the
 *                lease leaves Active, it is monotone (an AllocationId is never re-leased), and it wakes with no call pending
 *   (A-BOUND is discharged by construction, not assumed: shutdown takes no bound and the stage completes only when no session
 *                is live, there is no expiry action; each session's end is bounded by ONE 1 s deadline from its terminal event
 *                covering the DATA flush and the END write, EndDeadline, and the cancel is observed at every await.)
 *   A-ADDR       an address can be re-leased after its allocation's lease was released (V4; the design does not rely on the
 *                re-lease being quick, DD-6 closes the hazard structurally)
 *   A-DIAL       one dial attempt per request; a late dial result after a cancel or a client drop is discarded and the
 *                dropped dial future releases its slot (ADR-0173), so the model takes the slot atomically with the pairing
 */
module tunnel_session_conf {
  type ConfStep =
    | init
    | Lease({ a: int, addr: int })
    | Retire({ a: int })
    | OwnerAbort({ a: int })
    | Release({ a: int })
    | RowWrite({ a: int })
    | RowClear({ a: int })
    | QuotaSet({ full: bool })
    | Select({ a: int })
    | SelectRefused
    | Admit
    | AdmitClosed
    | Dial
    | Upgrade
    | DialRefused
    | DialFail
    | CliSend
    | CliHalfClose
    | SrvRelayClientData
    | SrvHalfCloseGuest
    | GuestWrite
    | GuestRead
    | GuestStopReading
    | GuestClose
    | GuestReset
    | GuestStopClose
    | GuestStopReset
    | SrvReadGuest
    | SrvFlush
    | SrvSendHalfClose
    | CliRecv
    | ConductorDeadline
    | CliCloseAfterEnd
    | ClientSeesEnd
    | ClientSeesLost
    | CliStall
    | ClientGone
    | BeginShutdown
    | StageDone
    | OwnerStop
    | Idle
}

module tunnel_session {
  import tunnel_session_conf.ConfStep from "./tunnel_session"
  const OFF: Set[str]
  const REC: bool

  val NB: int = 2      // client stdin bytes before EOF
  val RB: int = 1      // guest reply bytes before close
  val GCAP: int = 1    // guest receive window
  val ALLOCS: Set[int] = Set(1, 2)
  val ADDRS: Set[int] = Set(1)
  val EAGER: bool = OFF.contains("eagerEnd")
  val SERIAL: bool = OFF.contains("serial")
  val BYADDR: bool = OFF.contains("byAddr")
  val NOCANCEL: bool = OFF.contains("noCancel")
  val FIRSTEVENT: bool = OFF.contains("firstEvent")

  type St = {
    // guest-flow owner: lease table and the observation rows the handler reads (a hint that lags the lease)
    ls: int -> str, la: int -> int, rowRun: int -> bool, rowAddr: int -> int, quotaFull: bool,
    // the request
    ph: str, sel: int, selAddr: int, dAlloc: int, slot: int, adm: bool, aborted: bool, up: bool,
    // client -> guest
    cSent: int, cHC: bool, srvRecv: int, gGot: int, gRead: int, gReads: bool, gShut: bool,
    // guest -> client
    gProd: int, gEOF: bool, evReset: bool, sRead: int, sq: int, wireS: int, cGot: int, sHC: bool,
    // conductor and client outcome
    term: str, endSent: bool, linger: bool, cOut: str, cliStall: bool, gone: bool,
    // serve shutdown
    sd: str, cancelled: bool, stageDone: bool, ownerUp: bool,
    // ghosts
    ends: int, dataAfterHC: bool, obsEnded: bool,
  }

  var st: St
  var conf_step: ConfStep

  action init = all {
    st' = {
      ls: Map(1 -> "active", 2 -> "none"), la: Map(1 -> 1, 2 -> 0),
      rowRun: Map(1 -> true, 2 -> false), rowAddr: Map(1 -> 1, 2 -> 0), quotaFull: false,
      ph: "idle", sel: 0, selAddr: 0, dAlloc: 0, slot: 0, adm: false, aborted: false, up: false,
      cSent: 0, cHC: false, srvRecv: 0, gGot: 0, gRead: 0, gReads: true, gShut: false,
      gProd: 0, gEOF: false, evReset: false, sRead: 0, sq: 0, wireS: 0, cGot: 0, sHC: false,
      term: "none", endSent: false, linger: false, cOut: "", cliStall: false, gone: false,
      sd: "run", cancelled: false, stageDone: false, ownerUp: true,
      ends: 0, dataAfterHC: false, obsEnded: false,
    },
    conf_step' = variant("init", ()),
  }

  // the terminal cause the conductor observes now, "" when none. Priority is production's biased select: the cancel first, then
  // the owner's lease fact (DD-10, a non-Active lease gives AllocationEnded whatever the guest event was), then a guest reset,
  // then both directions half-closed. The lease fact is dropped by the firstEvent hazard.
  def completedReady(s: St): bool =
    if (EAGER) (s.gEOF and s.sRead == s.gProd)
    else (s.gEOF and s.gShut and not(s.aborted) and pumpFree(s))
  def obsCause(s: St): str =
    if (not(live(s)) or s.term != "none") ""
    else if (s.cancelled) "shutdown"
    else if (not(FIRSTEVENT) and leaseEnded(s)) "alloc"
    else if (s.evReset) "reset"
    else if (s.aborted and leaseEnded(s)) "alloc"
    else if (completedReady(s)) "completed"
    else ""
  // DD-12: production's one runtime turn. With the client reading, a terminal event observed is followed in the same turn by
  // the drain of the downstream pump (the queued DATA, and for a completed session the rest of the guest's reply and its
  // HALF_CLOSE) and the END write that drops both halves (slot, quota place and permit released). The eagerEnd hazard
  // declares Completed on the guest's EOF alone and writes END with no flush.
  def settle(s: St): St = {
    val c = obsCause(s)
    if (s.cliStall or c == "") s
    else {
      val completed = c == "completed"
      val keep = EAGER and completed
      val more = if (completed and not(EAGER)) s.gProd - s.sRead else 0
      val flushed = if (keep) 0 else s.sq + more
      { ...s, term: c, obsEnded: leaseEnded(s), endSent: true, ends: s.ends + 1, ph: "ended", linger: true, dAlloc: 0, slot: 0,
        sRead: s.sRead + (if (keep) 0 else more), sq: if (keep) s.sq else 0, wireS: s.wireS + flushed,
        sHC: s.sHC or (completed and not(EAGER)), dataAfterHC: s.dataAfterHC or (flushed > 0 and s.sHC) }
    }
  }
  action commit(n: St, c: ConfStep): bool = all { st' = settle(n), conf_step' = if (REC) c else conf_step }

  def held(s: St, addr: int): Set[int] =
    ALLOCS.filter(a => s.la.get(a) == addr and (s.ls.get(a) == "active" or s.ls.get(a) == "retiring"))
  // the allocation the owner connects the dial to: by the allocation's own lease (DD-6), or by the row's address (hazard)
  def dialTarget(s: St): Set[int] =
    if (BYADDR) ALLOCS.filter(a => s.la.get(a) == s.selAddr and s.ls.get(a) == "active")
    else ALLOCS.filter(a => a == s.sel and s.ls.get(a) == "active")
  // the allocation's lease is no longer Active (DD-10: AllocationLeaseWatch::is_ended on the selected allocation)
  def leaseEnded(s: St): bool = if (s.sel == 0) false else s.ls.get(s.sel) != "active"
  // the serial relay's task is busy while it awaits the guest write: it took a client frame the full window cannot accept
  def pumpFree(s: St): bool = not(SERIAL) or not(s.srvRecv < s.cSent and s.gGot - s.gRead >= GCAP)
  // the conductor runs only on the upgraded connection (C5): between the 101 and `hyper::upgrade::on` resolving the session task
  // waits on the upgrade future and the cancel, so no pump, no observation and no END exist before `up`
  def live(s: St): bool = s.ph == "est" and s.up and not(s.endSent)
  // the lease table and the quota only matter to a request until its dial resolves; after that only an abort (Retire,
  // OwnerStop) reaches the stream, so the table's other moves are frozen then (a sound reduction of the state space)
  def preDial(s: St): bool = s.ph == "idle" or s.ph == "selected" or s.ph == "admitted"

  // ------------------------------------------------------------ owner and observation environment
  action Lease(a: int, addr: int): bool = {
    val s = st
    all { preDial(s), s.ls.get(a) == "none", addr != 0, held(s, addr).size() == 0,
          commit({ ...s, ls: s.ls.set(a, "active"), la: s.la.set(a, addr) }, variant("Lease", { a: a, addr: addr })) }
  }
  // a Service stop or replacement, step 1 (C6, DD-11): the lease retires first; new dials answer NotServing and every lease
  // watch for the allocation ends
  action Retire(a: int): bool = {
    val s = st
    all { s.ls.get(a) == "active", s.ph != "ended", s.ph != "refused",
          commit({ ...s, ls: s.ls.set(a, "retiring") }, variant("Retire", { a: a })) }
  }
  // step 3 (C6): teardown after the guest events the stop caused: the owner aborts the allocation's stream, releasing the slot
  // and quota place at once; only a lease already retired is aborted (DD-11)
  action OwnerAbort(a: int): bool = {
    val s = st
    all { s.ls.get(a) == "retiring", s.ph == "est", s.dAlloc == a, s.slot == 1,
          commit({ ...s, aborted: true, slot: 0, dAlloc: 0 }, variant("OwnerAbort", { a: a })) }
  }
  action Release(a: int): bool = {
    val s = st
    all { preDial(s), s.ls.get(a) == "retiring", commit({ ...s, ls: s.ls.set(a, "released") }, variant("Release", { a: a })) }
  }
  action RowWrite(a: int): bool = {
    val s = st
    all { s.ph == "idle", s.ls.get(a) == "active",
          commit({ ...s, rowRun: s.rowRun.set(a, true), rowAddr: s.rowAddr.set(a, s.la.get(a)) }, variant("RowWrite", { a: a })) }
  }
  action RowClear(a: int): bool = {
    val s = st
    all { s.ph == "idle", s.ls.get(a) != "active", s.rowRun.get(a),
          commit({ ...s, rowRun: s.rowRun.set(a, false) }, variant("RowClear", { a: a })) }
  }
  // mesh clients fill or free the shared per-allocation relay quota (DD-5)
  action QuotaSet(full: bool): bool = {
    val s = st
    all { preDial(s), s.quotaFull != full, commit({ ...s, quotaFull: full }, variant("QuotaSet", { full: full })) }
  }

  // ------------------------------------------------------------ the request: select, admit, dial, 101
  action Select(a: int): bool = {
    val s = st
    all { s.ph == "idle", s.rowRun.get(a),
          commit({ ...s, ph: "selected", sel: a, selAddr: s.rowAddr.get(a) }, variant("Select", { a: a })) }
  }
  action SelectRefused = {
    val s = st
    all { s.ph == "idle", ALLOCS.forall(a => not(s.rowRun.get(a))), commit({ ...s, ph: "refused" }, variant("SelectRefused", ())) }
  }
  action Admit = {
    val s = st
    all { s.ph == "selected", s.sd == "run", commit({ ...s, ph: "admitted", adm: true }, variant("Admit", ())) }
  }
  // a request arriving after shutdown began is refused (Unavailable) and never admitted; a refusal holds nothing, so a request
  // arriving after the session's own refusal is the same state
  action AdmitClosed = {
    val s = st
    all { or { s.ph == "selected", s.ph == "refused" }, s.sd != "run", commit({ ...s, ph: "refused" }, variant("AdmitClosed", ())) }
  }
  action Dial = {
    val s = st
    val t = dialTarget(s).fold(0, (x, y) => y)
    // ONE atomic owner step: resolve the allocation, require Active with the declared port and entry.alloc == alloc, then take
    // the quota place and node slot (dial_allocation); the declared port is not modelled (every port is declared)
    all { s.ph == "admitted", not(s.cancelled), not(s.quotaFull), dialTarget(s).size() == 1,
          commit({ ...s, ph: "est", dAlloc: t, slot: 1 }, variant("Dial", ())) }
  }
  // hyper::upgrade::on resolves: the session task now owns the upgraded connection and runs the conductor (C5)
  action Upgrade = {
    val s = st
    all { s.ph == "est", not(s.up), not(s.endSent), not(s.gone), commit({ ...s, up: true }, variant("Upgrade", ())) }
  }
  // NotServing / NoSession / Capacity: no 101, the permit is released
  action DialRefused = {
    val s = st
    all { s.ph == "admitted", or { s.quotaFull, dialTarget(s).size() == 0 },
          commit({ ...s, ph: "refused", adm: false }, variant("DialRefused", ())) }
  }
  // Refused / TimedOut / Unreachable: the one dial attempt failed; the handler never retries
  action DialFail = {
    val s = st
    all { s.ph == "admitted", not(s.cancelled), not(s.quotaFull), dialTarget(s).size() == 1,
          commit({ ...s, ph: "refused", adm: false }, variant("DialFail", ())) }
  }
  // ------------------------------------------------------------ client -> guest (pump 1 on the server)
  action CliSend = {
    val s = st
    all { s.ph == "est", s.up, not(s.endSent), not(s.gone), not(s.cHC), s.cSent < NB,
          commit({ ...s, cSent: s.cSent + 1 }, variant("CliSend", ())) }
  }
  action CliHalfClose = {
    val s = st
    all { s.ph == "est", s.up, not(s.endSent), not(s.gone), not(s.cHC), s.cSent == NB,
          commit({ ...s, cHC: true }, variant("CliHalfClose", ())) }
  }
  // DD-12: one atomic production step: read one client DATA frame and write it to the guest write half to completion. It
  // completes only when the guest's window has room and the stream is alive; a write abandoned by a cancel or a terminal event
  // is a write that never completed, so no in-between state exists
  action SrvRelayClientData = {
    val s = st
    all { live(s), s.term == "none", s.srvRecv < s.cSent, not(s.aborted), not(s.evReset), s.gGot - s.gRead < GCAP,
          commit({ ...s, srvRecv: s.srvRecv + 1, gGot: s.gGot + 1, dataAfterHC: s.dataAfterHC or s.gShut }, variant("SrvRelayClientData", ())) }
  }
  // the client's HALF_CLOSE, read after every DATA before it, is answered with shutdown_write on the guest write half
  action SrvHalfCloseGuest = {
    val s = st
    all { live(s), s.term == "none", s.cHC, s.srvRecv == s.cSent, not(s.gShut), not(s.aborted), not(s.evReset),
          commit({ ...s, gShut: true }, variant("SrvHalfCloseGuest", ())) }
  }

  // ------------------------------------------------------------ the guest
  action GuestWrite = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), not(s.gEOF), s.gProd < RB, commit({ ...s, gProd: s.gProd + 1 }, variant("GuestWrite", ())) }
  }
  action GuestClose = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), not(leaseEnded(s)), s.gProd == RB, not(s.gEOF),
          commit({ ...s, gEOF: true }, variant("GuestClose", ())) }
  }
  // the guest's reaction to the stop's SHUTDOWN (DD-11): it half-closes, enabled only after the lease retire; no stream call
  // need be pending, the owner has not aborted yet
  action GuestStopClose = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), leaseEnded(s), not(s.gEOF),
          commit({ ...s, gEOF: true }, variant("GuestStopClose", ())) }
  }
  action GuestRead = {
    val s = st
    all { s.gReads, s.gRead < s.gGot, commit({ ...s, gRead: s.gRead + 1 }, variant("GuestRead", ())) }
  }
  // the guest application stops reading for good (it answers early and never reads again)
  action GuestStopReading = {
    val s = st
    all { s.gReads, commit({ ...s, gReads: false }, variant("GuestStopReading", ())) }
  }
  // the guest aborts the connection or its VMM exits: the host vsock is reset
  action GuestReset = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), not(leaseEnded(s)), commit({ ...s, evReset: true }, variant("GuestReset", ())) }
  }
  // the VMM exit that follows the stop's SHUTDOWN resets the host vsock: enabled only after the lease retire (DD-11)
  action GuestStopReset = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), leaseEnded(s), commit({ ...s, evReset: true }, variant("GuestStopReset", ())) }
  }

  // ------------------------------------------------------------ guest -> client (pump 2 on the server)
  action SrvReadGuest = {
    val s = st
    all { live(s), s.term == "none", not(s.aborted), not(s.evReset), s.sRead < s.gProd, pumpFree(s),
          commit({ ...s, sRead: s.sRead + 1, sq: s.sq + 1 }, variant("SrvReadGuest", ())) }
  }
  // the queued DATA is written to the client; it is flushed even after a terminal event (C3 rule 5)
  action SrvFlush = {
    val s = st
    all { live(s), not(s.cliStall), s.sq > 0, pumpFree(s),
          commit({ ...s, sq: s.sq - 1, wireS: s.wireS + 1, dataAfterHC: s.dataAfterHC or s.sHC }, variant("SrvFlush", ())) }
  }
  // guest EOF (Ok(0) with end() == Some(HalfClose)) after all of its data was flushed: HALF_CLOSE to the client
  action SrvSendHalfClose = {
    val s = st
    all { live(s), s.term == "none", not(s.cliStall), not(s.aborted), not(s.evReset), s.gEOF, s.sRead == s.gProd, s.sq == 0,
          not(s.sHC), pumpFree(s), commit({ ...s, sHC: true }, variant("SrvSendHalfClose", ())) }
  }
  action CliRecv = {
    val s = st
    all { not(s.gone), not(s.cliStall), s.cGot < s.wireS, commit({ ...s, cGot: s.cGot + 1 }, variant("CliRecv", ())) }
  }

  // ------------------------------------------------------------ the conductor: the first terminal event wins, END once
  // With the client reading the conductor's whole turn is the `settle` in `commit` (DD-12; DD-10: the lease is sampled at the
  // observation, `obsEnded` ghosts the sample). A client that stopped reading blocks the flush and the END write: the one 1 s
  // deadline from the terminal event expires (a stalled client is the case that forces it) and the connection drops with no END.
  // C3 rule 5: the one 1 s deadline also bounds the lingering close: it expires with the permit still held (a client that never
  // closes), and the connection drops
  action ConductorDeadline = {
    val s = st
    val c = obsCause(s)
    any {
      all { c != "",
            commit({ ...s, term: c, obsEnded: leaseEnded(s), ph: "ended", adm: false, dAlloc: 0, slot: 0 }, variant("ConductorDeadline", ())) },
      all { s.linger, commit({ ...s, linger: false, adm: false }, variant("ConductorDeadline", ())) },
    }
  }
  // C1 / C3 rule 5: the client read END and closed its connection (the process ends): the lingering read hits EOF and the
  // session releases its permit. Enabled only once the client has seen END
  action CliCloseAfterEnd = {
    val s = st
    all { s.linger, s.cOut != "", s.cOut != "lost", commit({ ...s, linger: false, adm: false }, variant("CliCloseAfterEnd", ())) }
  }
  action ClientSeesEnd = {
    val s = st
    all { s.endSent, s.cOut == "", not(s.gone), s.cGot == s.wireS, commit({ ...s, cOut: s.term }, variant("ClientSeesEnd", ())) }
  }
  action ClientSeesLost = {
    val s = st
    all { s.ph == "ended", not(s.endSent), not(s.gone), s.cOut == "", commit({ ...s, cOut: "lost" }, variant("ClientSeesLost", ())) }
  }

  // ------------------------------------------------------------ client faults
  action CliStall = {
    val s = st
    all { not(s.cliStall), commit({ ...s, cliStall: true }, variant("CliStall", ())) }
  }
  // the client vanishes: a dial in flight is dropped, an established session loses its connection (no END can be sent)
  action ClientGone = {
    val s = st
    // while lingering (END written, not yet seen) a vanished client's EOF or reset ends the linger and releases the permit
    all { or { s.ph == "admitted", s.ph == "est", s.linger }, not(s.gone), s.cOut == "",
          commit({ ...s, gone: true, ph: "ended", linger: false, adm: false, dAlloc: 0, slot: 0 }, variant("ClientGone", ())) }
  }

  // ------------------------------------------------------------ serve shutdown: TunnelSupervisor::shutdown, then owner stop
  action BeginShutdown = {
    val s = st
    // DD-12: the supervisor's one cancel step also drops a dial in flight (the future is dropped, the permit released)
    val drop = not(NOCANCEL) and s.ph == "admitted"
    // C5: a cancel between the 101 and the upgrade resolving drops both guest halves and the permit (slot and quota place
    // released) and sends no END, with no deadline wait: there is no upgraded connection to write it to
    val dropEst = not(NOCANCEL) and s.ph == "est" and not(s.up) and not(s.endSent)
    all { s.sd == "run",
          commit({ ...s, sd: "begun", cancelled: not(NOCANCEL),
                   ph: if (drop) "refused" else if (dropEst) "ended" else s.ph,
                   adm: if (drop or dropEst) false else s.adm,
                   slot: if (dropEst) 0 else s.slot, dAlloc: if (dropEst) 0 else s.dAlloc },
                 variant("BeginShutdown", ())) }
  }
  action StageDone = {
    val s = st
    all { s.sd == "begun", not(s.stageDone), not(s.adm), commit({ ...s, stageDone: true }, variant("StageDone", ())) }
  }
  // the guest-flow owner stops after the tunnels stage; it aborts every stream it still holds
  action OwnerStop = {
    val s = st
    val hit = s.ph == "est" and s.slot == 1
    all { s.stageDone, s.ownerUp,
          commit({ ...s, ownerUp: false, aborted: s.aborted or hit, slot: if (hit) 0 else s.slot, dAlloc: if (hit) 0 else s.dAlloc }, variant("OwnerStop", ())) }
  }
  action Idle = all { st' = st, conf_step' = if (REC) variant("Idle", ()) else conf_step }

  action step = {
    nondet a = ALLOCS.oneOf()
    nondet addr = ADDRS.oneOf()
    nondet full = Set(true, false).oneOf()
    any {
      Lease(a, addr), Retire(a), OwnerAbort(a), Release(a), RowWrite(a), RowClear(a), QuotaSet(full),
      Select(a), SelectRefused, Admit, AdmitClosed, Dial, Upgrade, DialRefused, DialFail,
      CliSend, CliHalfClose, SrvRelayClientData, SrvHalfCloseGuest,
      GuestWrite, GuestClose, GuestRead, GuestStopReading, GuestReset, GuestStopClose, GuestStopReset,
      SrvReadGuest, SrvFlush, SrvSendHalfClose, CliRecv,
      ConductorDeadline, CliCloseAfterEnd, ClientSeesEnd, ClientSeesLost, CliStall, ClientGone,
      BeginShutdown, StageDone, OwnerStop, Idle,
    }
  }

  // ------------------------------------------------------------ invariants (named after the decision they defend)
  // DD-6: a session never reads or writes through a lease of an allocation other than the one selected
  val NoWrongInstance: bool = st.dAlloc != 0 implies st.dAlloc == st.sel
  // DD-3 / DD-4: each receiver's bytes are a prefix of its sender's (counters never overtake), and equal at END(Completed)
  val ByteConservation: bool = and {
    st.gGot <= st.srvRecv, st.srvRecv <= st.cSent, st.cSent <= NB,
    st.cGot <= st.wireS, st.wireS <= st.sRead, st.sRead <= st.gProd, st.gProd <= RB,
    (st.endSent and st.term == "completed") implies
      (st.gGot == NB and st.cSent == NB and st.wireS == RB and st.sRead == RB and st.sq == 0),
    (st.cOut == "completed") implies (st.cGot == RB),
  }
  // DD-3 (C3 rule 1): no DATA is sent in a direction after that direction's HALF_CLOSE
  val NoDataAfterHalfClose: bool = not(st.dataAfterHC)
  // DD-3 (C3 rule 4): END at most once, last, and its cause is the first terminal event, which really happened
  val EndOnceAndTruthful: bool = and {
    st.ends <= 1,
    (st.endSent and st.term == "reset") implies st.evReset,
    // DD-10: AllocationEnded iff the lease was non-Active at the first terminal observation (cancel excepted); GuestReset and
    // Completed only with the lease Active then. An Active lease at observation that later retires keeps its guest cause.
    (st.endSent and st.term == "alloc") implies leaseEnded(st),
    (st.endSent and st.term != "shutdown") implies ((st.term == "alloc") == st.obsEnded),
    (st.endSent and st.term == "shutdown") implies st.cancelled,
    (st.cOut != "" and st.cOut != "lost") implies (st.endSent and st.cOut == st.term),
    st.cOut == "lost" implies not(st.endSent),
    // a vanished client ends the session (while lingering, its END went unseen) and holds nothing
    st.gone implies (st.ph == "ended" and st.cOut == "" and not(st.linger) and not(st.adm)),
    // C3 rule 5: the permit stays held through the lingering close; only a session that wrote END and is not yet released lingers
    st.linger implies (st.endSent and st.adm and st.ph == "ended" and not(st.gone)),
  }
  // DD-3 (C3 rules 4, 6): END(Completed) only when both directions have half-closed
  val CompletedNeedsBoth: bool = (st.endSent and st.term == "completed") implies (st.gShut and st.sHC)
  // DD-3 / DD-4 (EVMOD-AB): a session that ended holds no slot; an owner abort releases it; only a live stream holds one
  val NoSlotLeak: bool = and {
    st.slot == 1 implies (st.ph == "est" and not(st.aborted)),
    (st.ph == "ended" or st.ph == "refused") implies (st.slot == 0 and (not(st.adm) or st.linger)),
    st.ph == "admitted" implies st.adm,
    // C7: the dialled allocation is the one whose flow is held (flow_observation().held_flows); none once the slot is released
    (st.slot == 1) == (st.dAlloc != 0),
  }
  // DD-8: after shutdown begins admission is closed, and the stage finishes only with no live session
  val ShutdownDrains: bool = and {
    st.stageDone implies (st.sd == "begun" and not(st.adm)),
    not(st.ownerUp) implies (st.stageDone and not(st.adm)),
  }
  val Safety: bool = and {
    NoWrongInstance, ByteConservation, NoDataAfterHalfClose, EndOnceAndTruthful, CompletedNeedsBoth, NoSlotLeak, ShutdownDrains,
  }

  // ------------------------------------------------------------ progress (TLC)
  // Fairness only on Overdrive's own actions (design.md): the server's guest read, its write to the client's connection, hyper's
  // upgrade resolving in our process. CliRecv (the operator's client read), CliStall, ClientGone, the guest and the owner's
  // lease moves carry no fairness: the client may never read.
  action fSrvReadGuest = SrvReadGuest
  action fSrvFlush = SrvFlush
  action fUpgrade = Upgrade
  action fConductorDeadline = ConductorDeadline
  action fStageDone = StageDone
  temporal FairOwn = and {
    weakFair(fSrvReadGuest, (st, conf_step)), weakFair(fSrvFlush, (st, conf_step)), weakFair(fUpgrade, (st, conf_step)),
  }
  // A-CLIENTCONN (stated conditional, not fairness): the operator's connection keeps accepting the server's writes, i.e. the
  // client never stalls for good. Without it the server's write blocks and the one END write deadline (ConductorDeadline)
  // is what ends the session, with no reply promise to the client.
  temporal ClientConnAccepts = always(not(st.cliStall))
  // DD-4: under A-CLIENTCONN and fair Overdrive pumps, once the guest's reply is ready the server hands it to the client's
  // connection (wireS == RB: the server's write, an Overdrive action; not the client's read) or the session ends, even while
  // client->guest is blocked on a guest that no longer reads
  temporal DecoupledProgress = and { FairOwn, ClientConnAccepts }.implies(
    always(and { st.ph == "est", st.gProd == RB, st.term == "none" }.implies(
      eventually(or { st.wireS == RB, st.term != "none", st.ph != "est" }))))
  temporal FairDrain = and {
    weakFair(fConductorDeadline, (st, conf_step)), weakFair(fStageDone, (st, conf_step)),
  }
  // DD-8: once shutdown begins every live session ends and the stage completes
  temporal DrainProgress = FairDrain.implies(always((st.sd == "begun").implies(eventually(st.stageDone))))

  // ------------------------------------------------------------ named runs (one per critical scenario)
  // select the live allocation 1, admit, dial: the 101 is sent and the slot is held
  action establish = init.then(Select(1)).then(Admit).then(Dial).then(Upgrade)

  // happy path: 2 bytes up and 1 byte down, the client half-closes, the guest closes: in that one step (DD-12) the conductor
  // sends the guest's HALF_CLOSE, observes both directions closed and writes END(Completed)
  run bulk_both_ways_completes = establish
    .expect(st.ph == "est" and st.slot == 1 and st.dAlloc == 1 and st.adm)
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.gGot == 2 and st.cGot == 1 and Safety)
    .then(CliHalfClose).then(SrvHalfCloseGuest)
    .expect(st.gShut and not(st.sHC) and st.term == "none" and st.ph == "est" and Safety)
    .then(GuestClose)
    .expect(st.sHC and st.term == "completed" and st.endSent and st.ph == "ended" and st.slot == 0 and st.adm and st.linger and Safety)
    .then(ClientSeesEnd)
    .expect(st.cOut == "completed" and st.ph == "ended" and st.slot == 0 and st.adm and st.linger and Safety)
    .then(CliCloseAfterEnd)
    .expect(st.ph == "ended" and st.slot == 0 and not(st.adm) and not(st.linger) and Safety)

  // the client half-closes first; the guest keeps replying; END(Completed) only after the guest also closed
  run client_half_close_first = establish
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(CliHalfClose).then(SrvHalfCloseGuest)
    .expect(st.gShut and not(st.sHC) and st.term == "none" and st.ph == "est" and Safety)
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.term == "none" and st.ph == "est" and Safety)
    .then(GuestClose).then(ClientSeesEnd)
    .expect(st.cOut == "completed" and st.cGot == RB and Safety)

  // the guest replies and closes first; the session stays open until the client half-closes too, then ends in the same step
  run guest_half_close_first = establish
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv).then(GuestClose).then(SrvSendHalfClose)
    .expect(st.sHC and not(st.gShut) and st.term == "none" and st.ph == "est" and st.cGot == RB and Safety)
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(CliSend).then(SrvRelayClientData).then(GuestRead)
    .then(CliHalfClose)
    .expect(st.term == "none" and st.ph == "est" and Safety)
    .then(SrvHalfCloseGuest)
    .expect(st.term == "completed" and st.endSent and st.ph == "ended" and Safety)
    .then(ClientSeesEnd)
    .expect(st.cOut == "completed" and Safety)

  // the guest resets with data already queued: in the one step the queued DATA is flushed, then END(GuestReset)
  run guest_reset_mid_transfer = establish
    .then(CliSend).then(SrvRelayClientData)
    .then(GuestWrite).then(SrvReadGuest)
    .expect(st.sq == 1 and st.term == "none" and Safety)
    .then(GuestReset)
    .expect(st.term == "reset" and st.sq == 0 and st.wireS == 1 and st.endSent and st.ph == "ended" and Safety)
    .then(CliRecv).then(ClientSeesEnd).then(CliCloseAfterEnd)
    .expect(st.cOut == "reset" and st.cGot == 1 and st.slot == 0 and not(st.adm) and not(st.linger) and Safety)

  // a Service stop (C6, DD-10, DD-11) mid-transfer: the lease retires first, and the conductor, woken by the owner's lease fact,
  // ends the session AllocationEnded in the same step with no guest event at all (DD-12); the stop's later guest events and the
  // owner abort find the session gone. A shutdown begun afterwards changes nothing
  run service_stop_mid_transfer = establish
    .then(CliSend).then(SrvRelayClientData)
    .expect(st.ls.get(1) == "active" and st.slot == 1 and st.dAlloc == 1 and st.adm and Safety)
    .then(Retire(1))
    .expect(st.ls.get(1) == "retiring" and st.term == "alloc" and st.obsEnded and st.endSent and st.ph == "ended" and st.slot == 0 and st.dAlloc == 0 and st.adm and st.linger and Safety)
    .then(ClientSeesEnd).then(CliCloseAfterEnd)
    .expect(st.cOut == "alloc" and st.ph == "ended" and not(st.adm) and Safety)
    .then(BeginShutdown).then(StageDone)
    .expect(st.stageDone and st.cOut == "alloc" and Safety)

  // a Service stop with an idle session (DD-10, DD-11): no stream call is pending and the guest has not reacted, yet the session
  // ends AllocationEnded on the lease fact alone, never Completed
  run service_stop_idle_session = establish
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.term == "none" and not(st.aborted) and st.slot == 1 and st.ph == "est" and Safety)
    .then(Retire(1))
    .expect(st.term == "alloc" and st.obsEnded and st.endSent and st.ph == "ended" and st.slot == 0 and st.adm and st.linger and Safety)
    .then(ClientSeesEnd).then(CliCloseAfterEnd)
    .expect(st.cOut == "alloc" and st.cGot == RB and st.ph == "ended" and not(st.adm) and Safety)

  // serve shutdown with the client reading: the supervisor cancels and in the same step the session flushes and ends
  // END(ServeShutdown); then the stage completes and the owner stops
  run serve_shutdown_mid_transfer = establish
    .then(CliSend).then(SrvRelayClientData).then(GuestWrite).then(SrvReadGuest)
    .then(BeginShutdown)
    .expect(st.sd == "begun" and st.cancelled and st.term == "shutdown" and st.sq == 0 and st.endSent and st.ph == "ended" and st.slot == 0 and st.adm and st.linger and not(st.stageDone) and Safety)
    .then(CliRecv).then(ClientSeesEnd)
    .expect(st.cOut == "shutdown" and st.cGot == RB and st.ph == "ended" and st.slot == 0 and st.adm and st.linger and Safety)
    .then(CliCloseAfterEnd)
    .expect(not(st.adm) and not(st.linger) and Safety)
    .then(StageDone).then(OwnerStop)
    .expect(st.stageDone and not(st.ownerUp) and not(st.adm) and Safety)

  // serve shutdown with a client that stopped reading: the END write cannot complete, the session waits for the 1 s deadline
  // (ConductorDeadline) and the connection drops with no END; the client sees a lost connection
  run serve_shutdown_client_stalled = establish
    .then(GuestWrite).then(SrvReadGuest).then(CliStall).then(BeginShutdown)
    .expect(st.cancelled and st.ph == "est" and st.term == "none" and st.slot == 1 and st.adm and not(st.endSent) and Safety)
    .then(ConductorDeadline).then(ClientSeesLost)
    .expect(st.cOut == "lost" and st.term == "shutdown" and not(st.endSent) and not(st.gone) and st.ph == "ended" and st.slot == 0 and not(st.adm) and Safety)
    .then(StageDone).then(OwnerStop)
    .expect(st.stageDone and not(st.ownerUp) and Safety)

  // the row is stale: allocation 1 was replaced and its address re-leased to allocation 2 between the select and the dial
  run replaced_between_select_and_dial = init.then(Select(1))
    .then(Retire(1)).then(Release(1)).then(Lease(2, 1))
    .expect(st.rowRun.get(1) and st.rowAddr.get(1) == 1 and st.la.get(2) == 1 and st.sel == 1)
    .then(Admit)
    .expect(st.adm and st.ph == "admitted")
    .then(DialRefused)
    .expect(st.ph == "refused" and st.dAlloc == 0 and st.slot == 0 and not(st.adm) and Safety)

  // the guest answers early and never reads again while the client keeps sending: the reply still reaches the client
  run early_responder_no_reader = establish
    .then(GuestStopReading).then(GuestWrite)
    .then(CliSend).then(SrvRelayClientData)
    .then(CliSend)
    .expect(st.srvRecv == 1 and st.cSent == 2 and st.gGot == 1 and st.gRead == 0)
    .then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.cGot == RB and st.srvRecv == 1 and Safety)

  // the shared relay quota is full: a typed refusal before the 101, no slot, the permit released
  run capacity_refused_before_101 = init.then(Select(1)).then(QuotaSet(true)).then(Admit).then(DialRefused)
    .expect(st.ph == "refused" and st.dAlloc == 0 and st.slot == 0 and not(st.adm) and Safety)

  // the client vanishes while the dial is in flight: the dial is dropped, nothing is held, no session can result
  run client_vanishes_mid_dial = init.then(Select(1)).then(Admit).then(ClientGone)
    .expect(st.ph == "ended" and st.slot == 0 and not(st.adm) and st.gone and Safety)

  // shutdown while the dial is in flight (DD-12): the one cancel step drops the dial and no session results; a request arriving
  // after shutdown began is refused (Unavailable) and never admitted; the stage then completes
  run shutdown_cancels_dial_in_flight = init.then(Select(1)).then(Admit).then(BeginShutdown)
    .expect(st.cancelled and st.ph == "refused" and st.dAlloc == 0 and st.slot == 0 and not(st.adm) and Safety)
    .then(AdmitClosed)
    .expect(st.ph == "refused" and not(st.adm) and Safety)
    .then(StageDone)
    .expect(st.stageDone and not(st.adm) and Safety)
}

// Main instance: the approved rules. All invariants and progress properties hold.
module tunnel_ok { import tunnel_session(OFF = Set(), REC = false).* from "./tunnel_session" }
// Conformance main: `tunnel_ok` recording `conf_step`; only the named runs are checked on it.
module tunnel_conf { import tunnel_session(OFF = Set(), REC = true).* from "./tunnel_session" }
