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
 * OFF names the rules switched off (hazards, one per decision):
 *   eagerEnd  DD-3  END(Completed) is declared as soon as the server read the guest's EOF (one direction only) and END is sent
 *                   without flushing the queued DATA
 *   serial    DD-4  one task relays both directions with the guest write awaited inline (the leg-S shape): while it awaits the
 *                   write the server reads nothing from the guest and flushes nothing to the client
 *   byAddr    DD-6  the owner resolves the dial target by the row's address, not by the allocation's own lease
 *   noCancel  DD-8  shutdown closes admission and waits for sessions to end by themselves; it cancels none
 * REC: true only on the conformance main, where `conf_step` records the action that produced each state (D-UP-1, as the
 * other subsystems do), so `#[quint_test]` and `#[quint_run]` can read the action and its picks from the trace.
 *
 * ASSUMPTIONS (each mapped in README.md to the item that discharges it):
 *   A-HALFCLOSE  the vsock shutdown_write half-close reaches the guest as EOF, and a VMM exit resets the host vsock
 *   A-ABORT      an owner abort wakes a pending read and write on BOTH halves of a stream with ConnectionAborted, and
 *                releases the node slot and quota place at once; dropping the last half releases them otherwise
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
    | Release({ a: int })
    | RowWrite({ a: int })
    | RowClear({ a: int })
    | QuotaSet({ full: bool })
    | Select({ a: int })
    | SelectRefused
    | Admit
    | AdmitClosed
    | Dial
    | DialRefused
    | DialFail
    | DialCancelled
    | CliSend
    | CliHalfClose
    | SrvReadClient
    | SrvWriteGuest
    | SrvHalfCloseGuest
    | GuestWrite
    | GuestRead
    | GuestStopReading
    | GuestClose
    | GuestReset
    | SrvReadGuest
    | SrvFlush
    | SrvSendHalfClose
    | CliRecv
    | ObserveTerm({ cause: str })
    | SendEnd
    | EndDeadline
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

  type St = {
    // guest-flow owner: lease table and the observation rows the handler reads (a hint that lags the lease)
    ls: int -> str, la: int -> int, rowRun: int -> bool, rowAddr: int -> int, quotaFull: bool,
    // the request
    ph: str, sel: int, selAddr: int, dAlloc: int, slot: int, adm: bool, aborted: bool,
    // client -> guest
    cSent: int, cHC: bool, srvRecv: int, pend: int, gGot: int, gRead: int, gReads: bool, gShut: bool,
    // guest -> client
    gProd: int, gEOF: bool, evReset: bool, sRead: int, sq: int, wireS: int, cGot: int, sHC: bool,
    // conductor and client outcome
    term: str, endSent: bool, cOut: str, cliStall: bool, gone: bool,
    // serve shutdown
    sd: str, cancelled: bool, stageDone: bool, ownerUp: bool,
    // ghosts
    ends: int, dataAfterHC: bool,
  }

  var st: St
  var conf_step: ConfStep

  action init = all {
    st' = {
      ls: Map(1 -> "active", 2 -> "none"), la: Map(1 -> 1, 2 -> 0),
      rowRun: Map(1 -> true, 2 -> false), rowAddr: Map(1 -> 1, 2 -> 0), quotaFull: false,
      ph: "idle", sel: 0, selAddr: 0, dAlloc: 0, slot: 0, adm: false, aborted: false,
      cSent: 0, cHC: false, srvRecv: 0, pend: 0, gGot: 0, gRead: 0, gReads: true, gShut: false,
      gProd: 0, gEOF: false, evReset: false, sRead: 0, sq: 0, wireS: 0, cGot: 0, sHC: false,
      term: "none", endSent: false, cOut: "", cliStall: false, gone: false,
      sd: "run", cancelled: false, stageDone: false, ownerUp: true,
      ends: 0, dataAfterHC: false,
    },
    conf_step' = variant("init", ()),
  }

  action commit(n: St, c: ConfStep): bool = all { st' = n, conf_step' = if (REC) c else conf_step }

  def held(s: St, addr: int): Set[int] =
    ALLOCS.filter(a => s.la.get(a) == addr and (s.ls.get(a) == "active" or s.ls.get(a) == "retiring"))
  // the allocation the owner connects the dial to: by the allocation's own lease (DD-6), or by the row's address (hazard)
  def dialTarget(s: St): Set[int] =
    if (BYADDR) ALLOCS.filter(a => s.la.get(a) == s.selAddr and s.ls.get(a) == "active")
    else ALLOCS.filter(a => a == s.sel and s.ls.get(a) == "active")
  // the serial relay's task is busy while it awaits the guest write
  def pumpFree(s: St): bool = not(SERIAL) or s.pend == 0
  def live(s: St): bool = s.ph == "est" and not(s.endSent)
  // the lease table and the quota only matter to a request until its dial resolves; after that only an abort (Retire,
  // OwnerStop) reaches the stream, so the table's other moves are frozen then (a sound reduction of the state space)
  def preDial(s: St): bool = s.ph == "idle" or s.ph == "selected" or s.ph == "admitted"

  // ------------------------------------------------------------ owner and observation environment
  action Lease(a: int, addr: int): bool = {
    val s = st
    all { preDial(s), s.ls.get(a) == "none", addr != 0, held(s, addr).size() == 0,
          commit({ ...s, ls: s.ls.set(a, "active"), la: s.la.set(a, addr) }, variant("Lease", { a: a, addr: addr })) }
  }
  // a Service stop or replacement: the lease retires and the owner aborts the allocation's streams, releasing the slot
  action Retire(a: int): bool = {
    val s = st
    val hit = s.ph == "est" and s.dAlloc == a and s.slot == 1
    all { s.ls.get(a) == "active", s.ph != "ended", s.ph != "refused",
          commit({ ...s, ls: s.ls.set(a, "retiring"),
                   aborted: s.aborted or hit, slot: if (hit) 0 else s.slot, dAlloc: if (hit) 0 else s.dAlloc }, variant("Retire", { a: a })) }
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
  // supervisor cancelled the session while its dial was in flight: the dial future is dropped, no session results
  action DialCancelled = {
    val s = st
    all { s.ph == "admitted", s.cancelled, commit({ ...s, ph: "refused", adm: false }, variant("DialCancelled", ())) }
  }

  // ------------------------------------------------------------ client -> guest (pump 1 on the server)
  action CliSend = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.gone), not(s.cHC), s.cSent < NB,
          commit({ ...s, cSent: s.cSent + 1 }, variant("CliSend", ())) }
  }
  action CliHalfClose = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.gone), not(s.cHC), s.cSent == NB,
          commit({ ...s, cHC: true }, variant("CliHalfClose", ())) }
  }
  action SrvReadClient = {
    val s = st
    all { live(s), s.term == "none", s.pend == 0, s.srvRecv < s.cSent,
          commit({ ...s, pend: 1, srvRecv: s.srvRecv + 1 }, variant("SrvReadClient", ())) }
  }
  // the write to the guest: completes only when the guest's window has room and the stream is alive
  action SrvWriteGuest = {
    val s = st
    all { live(s), s.term == "none", s.pend == 1, not(s.aborted), not(s.evReset), s.gGot - s.gRead < GCAP,
          commit({ ...s, pend: 0, gGot: s.gGot + 1, dataAfterHC: s.dataAfterHC or s.gShut }, variant("SrvWriteGuest", ())) }
  }
  // the client's HALF_CLOSE, read after every DATA before it, is answered with shutdown_write on the guest write half
  action SrvHalfCloseGuest = {
    val s = st
    all { live(s), s.term == "none", s.pend == 0, s.cHC, s.srvRecv == s.cSent, not(s.gShut), not(s.aborted), not(s.evReset),
          commit({ ...s, gShut: true }, variant("SrvHalfCloseGuest", ())) }
  }

  // ------------------------------------------------------------ the guest
  action GuestWrite = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), s.gProd < RB, commit({ ...s, gProd: s.gProd + 1 }, variant("GuestWrite", ())) }
  }
  action GuestClose = {
    val s = st
    all { s.ph == "est", not(s.endSent), not(s.evReset), s.gProd == RB, not(s.gEOF), commit({ ...s, gEOF: true }, variant("GuestClose", ())) }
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
    all { s.ph == "est", not(s.endSent), not(s.evReset), commit({ ...s, evReset: true }, variant("GuestReset", ())) }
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
    all { s.ph == "est", not(s.endSent), not(s.cliStall), s.sq > 0, pumpFree(s),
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
  action ObserveTerm(cause: str): bool = {
    val s = st
    val ok =
      if (cause == "completed") (if (EAGER) (s.gEOF and s.sRead == s.gProd) else (s.gShut and s.sHC))
      else if (cause == "reset") s.evReset
      else if (cause == "alloc") s.aborted
      else if (cause == "shutdown") s.cancelled
      else false
    all { live(s), s.term == "none", ok,
          commit({ ...s, term: cause, pend: 0,
                 }, variant("ObserveTerm", { cause: cause })) }
  }
  // END is the last frame; the halves drop with it (slot and quota place released); sent only after the queued DATA, unless
  // the client is not reading and the write deadline expires first (EndDeadline)
  action SendEnd = {
    val s = st
    all { s.ph == "est", s.term != "none", not(s.endSent), not(s.cliStall), or { s.sq == 0, EAGER },
          commit({ ...s, endSent: true, ends: s.ends + 1, ph: "ended", adm: false, dAlloc: 0, slot: 0 }, variant("SendEnd", ())) }
  }
  // the one 1 s deadline from the terminal event (flush of the queued DATA plus the END write) may expire at any time after it
  // (a stalled client is the case that forces it); on expiry the connection drops with no END
  action EndDeadline = {
    val s = st
    all { s.ph == "est", s.term != "none", not(s.endSent),
          commit({ ...s, ph: "ended", adm: false, dAlloc: 0, slot: 0 }, variant("EndDeadline", ())) }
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
    all { or { s.ph == "admitted", s.ph == "est" }, not(s.endSent), not(s.gone),
          commit({ ...s, gone: true, ph: "ended", adm: false, dAlloc: 0, slot: 0 }, variant("ClientGone", ())) }
  }

  // ------------------------------------------------------------ serve shutdown: TunnelSupervisor::shutdown, then owner stop
  action BeginShutdown = {
    val s = st
    all { s.sd == "run", commit({ ...s, sd: "begun", cancelled: not(NOCANCEL) }, variant("BeginShutdown", ())) }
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
    nondet cause = Set("completed", "reset", "alloc", "shutdown").oneOf()
    any {
      Lease(a, addr), Retire(a), Release(a), RowWrite(a), RowClear(a), QuotaSet(full),
      Select(a), SelectRefused, Admit, AdmitClosed, Dial, DialRefused, DialFail, DialCancelled,
      CliSend, CliHalfClose, SrvReadClient, SrvWriteGuest, SrvHalfCloseGuest,
      GuestWrite, GuestClose, GuestRead, GuestStopReading, GuestReset,
      SrvReadGuest, SrvFlush, SrvSendHalfClose, CliRecv,
      ObserveTerm(cause), SendEnd, EndDeadline, ClientSeesEnd, ClientSeesLost, CliStall, ClientGone,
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
    (st.endSent and st.term == "alloc") implies st.aborted,
    (st.endSent and st.term == "shutdown") implies st.cancelled,
    (st.cOut != "" and st.cOut != "lost") implies (st.endSent and st.cOut == st.term),
    st.cOut == "lost" implies not(st.endSent),
    // a vanished client ends the session with no END; Completed is never sent for it
    st.gone implies (not(st.endSent) and st.ph == "ended" and st.cOut == ""),
  }
  // DD-3 (C3 rules 4, 6): END(Completed) only when both directions have half-closed
  val CompletedNeedsBoth: bool = (st.endSent and st.term == "completed") implies (st.gShut and st.sHC)
  // DD-3 / DD-4 (EVMOD-AB): a session that ended holds no slot; an owner abort releases it; only a live stream holds one
  val NoSlotLeak: bool = and {
    st.slot == 1 implies (st.ph == "est" and not(st.aborted)),
    (st.ph == "ended" or st.ph == "refused") implies (st.slot == 0 and not(st.adm)),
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
  action fSrvReadGuest = SrvReadGuest
  action fSrvFlush = SrvFlush
  action fCliRecv = CliRecv
  action fObserveTerm = { nondet cause = Set("completed", "reset", "alloc", "shutdown").oneOf() ObserveTerm(cause) }
  action fSendEnd = SendEnd
  action fEndDeadline = EndDeadline
  action fDialCancelled = DialCancelled
  action fStageDone = StageDone
  temporal FairG2c = and {
    weakFair(fSrvReadGuest, (st, conf_step)), weakFair(fSrvFlush, (st, conf_step)),
    weakFair(fCliRecv, (st, conf_step)), weakFair(fObserveTerm, (st, conf_step)),
  }
  // DD-4: when the guest has its reply ready and the client keeps reading, the reply reaches the client (or the session
  // ends) even while the client->guest direction is blocked on a guest that no longer reads
  temporal DecoupledProgress = and { FairG2c, always(not(st.cliStall)) }.implies(
    always(and { st.ph == "est", st.gProd == RB, st.term == "none" }.implies(
      eventually(or { st.cGot == RB, st.term != "none", st.ph != "est" }))))
  temporal FairDrain = and {
    weakFair(fObserveTerm, (st, conf_step)), weakFair(fSendEnd, (st, conf_step)), weakFair(fEndDeadline, (st, conf_step)),
    weakFair(fSrvFlush, (st, conf_step)), weakFair(fDialCancelled, (st, conf_step)), weakFair(fStageDone, (st, conf_step)),
  }
  // DD-8: once shutdown begins every live session ends and the stage completes
  temporal DrainProgress = FairDrain.implies(always((st.sd == "begun").implies(eventually(st.stageDone))))

  // ------------------------------------------------------------ named runs (one per critical scenario)
  // select the live allocation 1, admit, dial: the 101 is sent and the slot is held
  action establish = init.then(Select(1)).then(Admit).then(Dial)

  // happy path: 2 bytes up and 1 byte down, the client half-closes, the guest closes, END(Completed) after both directions
  run bulk_both_ways_completes = establish
    .expect(st.ph == "est" and st.slot == 1 and st.dAlloc == 1 and st.adm)
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.gGot == 2 and st.cGot == 1 and Safety)
    .then(CliHalfClose).then(SrvHalfCloseGuest).then(GuestClose).then(SrvSendHalfClose)
    .expect(st.gShut and st.sHC and st.term == "none" and Safety)
    .then(ObserveTerm("completed")).then(SendEnd).then(ClientSeesEnd)
    .expect(st.cOut == "completed" and st.ph == "ended" and st.slot == 0 and not(st.adm) and Safety)

  // the client half-closes first; the guest keeps replying; END(Completed) only after the guest also closed
  run client_half_close_first = establish
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(CliHalfClose).then(SrvHalfCloseGuest)
    .expect(st.gShut and not(st.sHC) and st.term == "none" and st.ph == "est" and Safety)
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv).then(GuestClose).then(SrvSendHalfClose)
    .then(ObserveTerm("completed")).then(SendEnd).then(ClientSeesEnd)
    .expect(st.cOut == "completed" and st.cGot == RB and Safety)

  // the guest replies and closes first; the session stays open until the client half-closes too
  run guest_half_close_first = establish
    .then(GuestWrite).then(SrvReadGuest).then(SrvFlush).then(CliRecv).then(GuestClose).then(SrvSendHalfClose)
    .expect(st.sHC and not(st.gShut) and st.term == "none" and st.ph == "est" and st.cGot == RB and Safety)
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestRead)
    .then(CliHalfClose).then(SrvHalfCloseGuest)
    .then(ObserveTerm("completed")).then(SendEnd).then(ClientSeesEnd)
    .expect(st.cOut == "completed" and Safety)

  // the guest resets with data already queued: the queued DATA is flushed, then END(GuestReset)
  run guest_reset_mid_transfer = establish
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest)
    .then(GuestWrite).then(SrvReadGuest).then(GuestReset).then(ObserveTerm("reset"))
    .expect(st.term == "reset" and st.sq == 1 and not(st.endSent) and Safety)
    .then(SrvFlush).then(SendEnd).then(CliRecv).then(ClientSeesEnd)
    .expect(st.cOut == "reset" and st.cGot == 1 and st.slot == 0 and not(st.adm) and Safety)

  // a Service stop: the owner aborts the stream and releases the slot at once; END(AllocationEnded) follows. A shutdown begun
  // meanwhile leaves the abort observable: any ready terminal event may be the one observed (C3 rule 4)
  run service_stop_mid_transfer = establish
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest)
    .then(Retire(1))
    .expect(st.aborted and st.slot == 0 and st.adm and st.ph == "est" and Safety)
    .then(BeginShutdown)
    .expect(st.cancelled and st.aborted and st.ph == "est" and Safety)
    .then(ObserveTerm("alloc")).then(SendEnd).then(ClientSeesEnd)
    .expect(st.cOut == "alloc" and st.ph == "ended" and not(st.adm) and Safety)

  // serve shutdown with the client reading: the supervisor cancels, END(ServeShutdown), stage done, then the owner stops
  run serve_shutdown_mid_transfer = establish
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest).then(GuestWrite).then(SrvReadGuest)
    .then(BeginShutdown)
    .expect(st.sd == "begun" and st.cancelled and st.adm and not(st.stageDone) and Safety)
    .then(ObserveTerm("shutdown")).then(SrvFlush).then(SendEnd).then(CliRecv).then(ClientSeesEnd)
    .expect(st.cOut == "shutdown" and st.cGot == RB and st.ph == "ended" and st.slot == 0 and not(st.adm) and Safety)
    .then(StageDone).then(OwnerStop)
    .expect(st.stageDone and not(st.ownerUp) and not(st.adm) and Safety)

  // serve shutdown with a client that stopped reading: the END write deadline ends the session; the client sees a lost connection
  run serve_shutdown_client_stalled = establish
    .then(GuestWrite).then(SrvReadGuest).then(CliStall).then(BeginShutdown)
    .then(ObserveTerm("shutdown")).then(EndDeadline).then(ClientSeesLost)
    .expect(st.cOut == "lost" and not(st.endSent) and not(st.gone) and st.ph == "ended" and st.slot == 0 and not(st.adm) and Safety)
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
    .then(CliSend).then(SrvReadClient).then(SrvWriteGuest)
    .then(CliSend).then(SrvReadClient)
    .expect(st.pend == 1 and st.gGot == 1 and st.gRead == 0)
    .then(SrvReadGuest).then(SrvFlush).then(CliRecv)
    .expect(st.cGot == RB and st.pend == 1 and Safety)

  // the shared relay quota is full: a typed refusal before the 101, no slot, the permit released
  run capacity_refused_before_101 = init.then(Select(1)).then(QuotaSet(true)).then(Admit).then(DialRefused)
    .expect(st.ph == "refused" and st.dAlloc == 0 and st.slot == 0 and not(st.adm) and Safety)

  // the client vanishes while the dial is in flight: the dial is dropped, nothing is held, no session can result
  run client_vanishes_mid_dial = init.then(Select(1)).then(Admit).then(ClientGone)
    .expect(st.ph == "ended" and st.slot == 0 and not(st.adm) and st.gone and Safety)

  // shutdown while the dial is in flight: the dial is cancelled and no session results; a request arriving after shutdown began
  // is refused (Unavailable) and never admitted; the stage then completes
  run shutdown_cancels_dial_in_flight = init.then(Select(1)).then(Admit).then(BeginShutdown)
    .expect(st.cancelled and st.adm and st.ph == "admitted")
    .then(DialCancelled)
    .expect(st.ph == "refused" and st.dAlloc == 0 and st.slot == 0 and not(st.adm) and Safety)
    .then(AdmitClosed)
    .expect(st.ph == "refused" and not(st.adm) and Safety)
    .then(StageDone)
    .expect(st.stageDone and not(st.adm) and Safety)
}

// Main instance: the approved rules. All invariants and progress properties hold.
module tunnel_ok { import tunnel_session(OFF = Set(), REC = false).* from "./tunnel_session" }
// Conformance main: `tunnel_ok` recording `conf_step`; only the named runs are checked on it.
module tunnel_conf { import tunnel_session(OFF = Set(), REC = true).* from "./tunnel_session" }
