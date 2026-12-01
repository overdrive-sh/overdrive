# Quint specification: the operator TCP tunnel session (operator-tcp-tunnel)

Model-checked specification of one tunnel session, per decisions DD-3 (ADR-0374, frames and the end cause), DD-4 (ADR-0375,
independent pumps over a split guest stream), DD-6 (ADR-0377, dial an allocation, not an address), DD-8 (ADR-0379, the
supervisor owns sessions and serve shutdown cancels them first), DD-10 (the end cause comes from the owner's lease fact,
`AllocationLeaseWatch`), DD-11 (the stop path retires the lease before `driver.stop`) and DD-12 (the model's steps are
production's atomic steps). Design: `docs/feature/operator-tcp-tunnel/feature-delta.md`
§ "Wave: DESIGN / Formal protocol model" and the pinned contracts C2 to C7.
`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint specification"; oracle for DISTILL
`quint-connect` drivers (`.claude/rules/testing.md` § "Quint conformance").

Run: `cargo xtask metal run -- cargo xtask quint typecheck`, then
`cargo xtask metal run -- cargo xtask quint check --subsystem operator-tunnel [--name <check>]`.
Evidence: `evidence/summary.md` (written only by `--record`; `cargo xtask quint verify-evidence --subsystem operator-tunnel`).
All 21 checks finish in about 35 s on the metal box (TLC, 4 workers).

## Abstraction

One module, `tunnel_session`, with `step`. Instances: `tunnel_ok` (the approved rules; every TLC check), `tunnel_conf`
(the same with `REC = true`: the state variable `conf_step` records the action and its picks, as the other subsystems do;
only the named runs use it), and five hazard instances in `hazard/tunnel_hazards.qnt`, one per decision (DD-3, DD-4, DD-6, DD-8, DD-10).

- **Lease table** (guest-flow owner): two allocations, one address. A lease goes none, active, retiring (keeps its address),
  released (address free), so a released allocation's address can be leased to the other allocation. Allocation 1 starts
  active with a Running observation row; a row is a hint that lags the lease (`rowRun`, `rowAddr`). The handler's selection
  rule is pure (proptest); the model lets the selection take ANY row marked Running, a stronger environment than the
  deterministic rule. Pinning with `--alloc` is the same choice.
- **Request**: `idle -> selected -> admitted -> est -> ended`, or `refused` (every refusal before the 101: no running row,
  admission closed, owner `NotServing`, `Capacity`, a failed dial, a dial cancelled by the supervisor). `Admit` (the
  supervisor's `admit() -> SessionPermit`) is allocation-free: it runs after the selection and before the dial, and the session
  is counted by `live_count()` from admit until its permit drops (after the terminal flush or deadline with both halves gone,
  or on any pre-101 refusal, dial failure or client drop). `Dial` is ONE atomic owner step (`dial_allocation`): resolve the
  allocation, require it Active (`entry.alloc == alloc`; the declared port is not modelled, every port is declared), take the
  quota place and node slot, pair. `dAlloc` is the allocation the dial connected to, projected from which CID's
  `flow_observation().held_flows` holds the flow (0 when no flow is held, so it is cleared with the slot); it is what gives
  `NoWrongInstance` teeth. `est` means the dial paired and the 101 was sent, with the node slot and the permit held. One
  dial attempt, structurally: `Dial`, `DialRefused`, `DialFail` and the supervisor's cancel (`BeginShutdown`) all leave `admitted` for good. After
  shutdown begins a request is refused with `Unavailable` and never admitted (`AdmitClosed`; a refusal holds nothing, so the
  action is also enabled on an already refused request).
- **Data**: the client has `NB = 2` stdin bytes then EOF; the guest writes `RB = 1` reply byte then closes; the guest's
  receive window is `GCAP = 1`. Bytes are counters (their identity and the frame codec belong to the codec's proptest).
  Server pump 1 is one atomic step, `SrvRelayClientData` (DD-12): read one client DATA frame and write it to the guest write
  half to completion; it is enabled only while the guest window has room and the stream is alive, and a write abandoned by a
  cancel or terminal event never completed, so there is no in-between state; pump 2 reads the guest, queues
  (`sq`), flushes to the wire (`wireS`) and sends HALF_CLOSE. The guest stops reading at an environment step (the
  early-responder shape); the client can stall for good (`cliStall`), which is what the END write deadline exists for.
- **Lease fact and stop order** (DD-10, DD-11): the allocation's lease being non-Active (`ls != active` for the selected
  allocation) is the `AllocationLeaseWatch` fact; it is monotone (an allocation id is never re-leased). A Service stop is
  ordered: `Retire` (lease Active to Retiring) first, then the guest events the stop's SHUTDOWN causes (`GuestStopClose`,
  `GuestStopReset`, enabled only after the retire), then `OwnerAbort` (only a retired lease; it releases the slot and
  quota place). Spontaneous guest events (`GuestClose`, `GuestReset`: a clean close, a crash) are enabled only while the
  lease is Active.
- **Conductor** (DD-12, one atomic runtime turn): production observes a terminal event, drains the downstream pump (the
  queued DATA is flushed, and for a completed session the rest of the guest's reply and its HALF_CLOSE), writes END and drops
  both halves in ONE runtime turn, so the model has no separate observe, flush and END steps. `commit` applies `settle` to
  every state: when the client is reading (`not cliStall`) and a terminal cause is observable (`obsCause`), the session ends in
  the SAME step as the event that made it observable (`GuestClose`, `GuestReset`, `BeginShutdown`, `Retire`,
  `SrvHalfCloseGuest`, `CliHalfClose`, ...): `term` set, queued DATA flushed, END written once, both guest halves dropped (slot and quota place released) and the
  session enters the lingering close (below), still holding the permit (`linger`, `adm` true). `obsCause` follows production's biased select (cancel, then the owner's lease fact (DD-10), then a guest reset,
  then both directions half-closed), so when several terminal events are ready together the choice is deterministic, not
  nondeterministic as before. A client that stopped reading blocks the END write: nothing settles and the session waits for the
  one 1 s deadline, `ConductorDeadline` (observe the cause, expire the deadline, no END). `ObserveTerm`, `ObserveLeaseEnded`,
  `SendEnd` and `EndDeadline` are removed. The first terminal event the conductor observes sets `term` (`completed`, `reset` = GuestReset, `alloc` =
  AllocationEnded, `shutdown` = ServeShutdown); END carries it once and is last; the halves drop with END (slot released; the permit is held through the linger). The conductor wakes on the lease fact with no stream call pending (`Retire` itself ends an idle or half-closed
  session with no guest event). The settle samples the lease at the observation (ghost `obsEnded`): a non-Active
  lease gives `alloc` whatever the guest event was; an Active lease gives the guest's own cause. `EndOnceAndTruthful` requires
  the observed cause to be a real terminal event. `ConductorDeadline` is the one 1 s deadline from the terminal event (DATA
  flush plus END). It has two enabled cases: a stalled client (cliStall) blocks the flush or the END write, and the
  connection drops with no END; or the session is lingering (below) and the deadline expires with the client still open,
  which releases the permit.
- **Lingering close (C3 rule 5, DELIVER correction)**: after writing END the server shuts down its write side, reads and
  discards the operator's input until EOF or the one deadline, then closes; the permit is released only after that. In the
  model `settle` sets `linger` (END written, slot already 0, `adm` still true). `linger` ends by `CliCloseAfterEnd` (the
  client read END, enabled when `cOut` is an END cause; C1: the CLI closes on END and exits), by `ConductorDeadline`
  (linger case), or by `ClientGone` (a vanished client that never saw END: EOF or reset ends the read). Each sets
  `linger` and `adm` false. `StageDone` needs `not adm`, so serve shutdown never completes while a session still holds
  its connection. A vanished client before the END (`ClientGone` on `admitted` or `est`) still ends the session with no
  END, so Completed is never sent for it.
- **Serve shutdown**: `BeginShutdown` closes admission and cancels every session in one step (`TunnelSupervisor::shutdown`),
  dropping a dial in flight in the same step (DD-12; no separate cancelled-dial action);
  the stage completes only when no session is live (`StageDone`; shutdown takes no bound, there is no expiry action); the owner
  stops only after it (`OwnerStop`). Each session's end is bounded by construction (the deadline above, the cancel observed
  at every await).
- **Coverage cost of DD-12 (stated)**: with a reading client the conductor wins every race against the stop's later guest events,
  so `GuestStopClose`, `GuestStopReset` and `OwnerAbort` are reachable in the main model only with a stalled client (and in the
  `firstEvent` hazard, where the conductor does not wake on the lease fact). The window in which a guest reset and the lease
  retire are both ready before the conductor is polled is not explored; the DD-10 rule (a non-Active lease gives AllocationEnded
  whatever the guest event was) is exercised by the hazard and by the eager-wake step itself, and the race is the seeded
  `overdrive-sim` invariant's.
- **Environment faults**: guest reset, Service stop or replacement (`Retire`, the guest's stop-caused events, `OwnerAbort`), client vanish (also mid-dial),
  client stall, shared-quota fill, guest stops reading, lease churn between select and dial.
- **Reduction** (sound, and the reason the checks take a minute and not hours): the lease table, observation rows and quota
  only move before the dial resolves (`preDial`); afterwards only `Retire` and `OwnerStop` reach the stream. Rows only move
  before the selection.

## Hazards (`hazard/tunnel_hazards.qnt`, `expect = "violation"`; one per decision)

| Instance | Decision | Rule removed | Checked | Counterexample (trace in `evidence/traces/`) |
|---|---|---|---|---|
| `tunnel_bugEagerEnd` | DD-3 | END(Completed) is declared as soon as the server read the guest's EOF (one direction), and END skips the flush | `CompletedNeedsBoth` | the guest closes, the server reads EOF with one reply byte still queued, declares Completed and sends END while the client never half-closed; the guest got 0 of the client's bytes |
| `tunnel_bugSerialRelay` | DD-4 | one task relays both directions and awaits the guest write inline | `DecoupledProgress` (temporal) | the guest answers and stops reading; the server holds client byte 2 awaiting a write that cannot complete (window full); it never reads the reply, so the client never gets it (a fair infinite behaviour, no fault needed) |
| `tunnel_bugDialByAddr` | DD-6 | the owner resolves the target by the row's address | `NoWrongInstance` | the row names allocation 1 at address 1; allocation 1 retires and releases, allocation 2 is leased address 1; the dial connects to allocation 2 and the session is established on the wrong VM |
| `tunnel_bugNoCancel` | DD-8 | shutdown closes admission and waits, cancelling nothing | `DrainProgress` (temporal) | shutdown begins with an admitted session and nothing cancels it; the session stays live forever, so the stage never completes (A-NOAUTOEND, V3) |
| `tunnel_bugFirstEventCause` | DD-10 | the END cause is taken from the first guest event, not the lease fact, and the conductor does not wake on the lease fact alone | `EndOnceAndTruthful` | the lease retires (a Service stop), the guest's stop-caused reset arrives, and the conductor reports `GuestReset` although the lease was non-Active at the observation (the idle variant never ends at all) |

## Invariants and progress properties

Each is a conjunct of `Safety` (check `tunnel-safety`, holds, exhaustive TLC) unless it is temporal.

| Name | Decision | Meaning |
|---|---|---|
| `NoWrongInstance` | DD-6 | the allocation the dial connected to is the one the handler selected |
| `ByteConservation` | DD-3, DD-4 | each receiver's bytes are a prefix of its sender's; equal in both directions at END(Completed) |
| `NoDataAfterHalfClose` | DD-3 | no DATA after a direction's HALF_CLOSE (C3 rule 1) |
| `EndOnceAndTruthful` | DD-3, DD-10 | at most one END; its cause is the first terminal event and that event really happened; `AllocationEnded` iff the lease was non-Active at the first terminal observation (cancel excepted), so `GuestReset` and `Completed` only with the lease Active then; the client's outcome is the END's cause, or `lost` with no END; a vanished client gets no END before the END write, and after one holds nothing; a lingering session has written END, holds the permit and nothing else |
| `CompletedNeedsBoth` | DD-3 | END(Completed) only after both directions half-closed |
| `NoSlotLeak` | DD-3, DD-4, DD-8 | a held slot belongs to a live, non-aborted stream; ended and refused requests hold no slot, and no permit except while lingering after END; a flow is held exactly when `dAlloc != 0`; an admitted request holds the permit |
| `ShutdownDrains` | DD-8 | the stage completes only with no live session (permit released after the linger; no expiry) and admission closed; the owner stops only after it |
| `DecoupledProgress` (temporal, `tunnel-decoupled-progress`) | DD-4 | conditional on the stated assumption A-CLIENTCONN (`ClientConnAccepts`: the operator's connection never stalls for good) and fair Overdrive actions only (`SrvReadGuest`, `SrvFlush`, `Upgrade`): once the guest's reply is ready, the server hands it to the client's connection (`wireS == RB`, the server's write, not the client's read) or the session ends, even while client-to-guest is blocked. `CliRecv` carries no fairness |
| `DrainProgress` (temporal, `tunnel-drain-progress`) | DD-8 | with fair Overdrive actions (`ConductorDeadline`, `StageDone`; no client or guest fairness): once shutdown begins, the stage completes (every session ended); also the hazard's property |

`NoSlotLeak`, `NoDataAfterHalfClose`, `ByteConservation` and `ShutdownDrains` have no hazard of their own (the design has five hazards, one per decision); they are
structural in the actions and are checked as part of `Safety`.

## Named runs (critical scenario -> run, all on `tunnel_conf`, listed in `checks.toml`)

| Scenario | Run |
|---|---|
| happy path: bulk both ways, half-close both ways; the guest's close step ends END(Completed) | `bulk_both_ways_completes` |
| client half-closes first | `client_half_close_first` |
| guest half-closes first | `guest_half_close_first` |
| guest reset with DATA queued: the reset step flushes it and writes END(GuestReset) | `guest_reset_mid_transfer` |
| Service stop mid-transfer: the lease retire ends the session in the same step, END(AllocationEnded) with queued state released | `service_stop_mid_transfer` |
| Service stop with an idle session: no call pending, no guest event; END(AllocationEnded) on the lease fact alone | `service_stop_idle_session` |
| serve shutdown, client reading: the cancel step flushes and ends END(ServeShutdown) in one step, then stage done, owner stops | `serve_shutdown_mid_transfer` |
| serve shutdown, client stalled: the cancel leaves the session open, `ConductorDeadline` drops it with no END, client sees a lost connection (C6) | `serve_shutdown_client_stalled` |
| allocation replaced and its address re-leased between select and dial: `NotServing`, nothing opened | `replaced_between_select_and_dial` |
| guest answers early and stops reading: the reply still reaches the client | `early_responder_no_reader` |
| shared quota full: typed refusal before the 101 | `capacity_refused_before_101` |
| client vanishes while the dial is in flight (boundary 5) | `client_vanishes_mid_dial` |
| shutdown while the dial is in flight: cancelled, no session; a request after shutdown began is refused with `Unavailable` (boundary 4) | `shutdown_cancels_dial_in_flight` |

The first ten are the design's list (13 runs in all); the last three are the boundary and deadline scenarios of C6 and the Lifecycle Gate
Ownership section. Boundary 3 (an unrelated sibling instance) and 6 (feature unused) are not
modelled: the model has one session and no sibling, and an unused feature is the `init` state with no action taken.

## Assumptions (each mapped to the item that discharges it)

| Id | Assumption | Discharged by |
|---|---|---|
| A-HALFCLOSE | vsock `shutdown_write` reaches the guest as EOF; a VMM exit resets the host vsock | V1 (proven, half-close both ways over a real vsock on 7.0); `vendors/linux/drivers/vhost/vsock.c:721-768 @ v7.0`; paired Tier-3 scenarios `operator_tunnel_session.rs` and `operator_tunnel_teardown.rs` (C7) |
| A-ABORT | an owner abort wakes a PENDING read and write on BOTH halves with `ConnectionAborted` and releases the slot and quota place at once; it wakes nothing when no call is pending; otherwise the last half drop releases them | acceptance test on the split contract (C4) |
| A-LEASEWATCH | the lease watch is a projection of the owner's lease phase with a change wake: it ends when the lease leaves Active, is monotone, and wakes with no stream call pending (the owner-fact wake, DD-10) | the `watch_lease` acceptance test the design names (C4): retire flips the watch with no call pending; already-retired and unbound read ended; monotone |
| A-STOPORDER | every stop arm retires the lease before `driver.stop` (so a stop-caused guest event never precedes the retire) | the action-shim acceptance test with a recording driver and the seeded stop-order invariant (DD-11, G-2, C6) |
| A-BOUND | (no longer an assumption) every session's end is bounded: shutdown takes no bound and `StageDone` needs no live session; one 1 s deadline from the terminal event covers the flush and END, the cancel is observed at every await | discharged by construction (C3 rule 5, C5); the model has no `StageBound` action |
| A-NOAUTOEND | without a supervisor cancel, an upgraded session does not end by itself at `serve` shutdown (the `noCancel` hazard) | V3 (proven): `docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md` |
| A-ADDR | an address can be re-leased after its allocation's lease was released | V4 (proven reachable, defence-in-depth): `docs/feature/operator-tcp-tunnel/spike/findings-release.md`; DD-6 does not rely on it |
| A-DIAL | one dial attempt; a dial dropped by cancel or client drop releases its slot, so a late result is discarded | ADR-0173 cancellation, owner acceptance (design) |
| A-CLIENTCONN | (conditional premise of `DecoupledProgress`, not fairness) the operator's connection accepts the server's writes. A client that stops reading for good is `CliStall`; production bounds it by the one 1 s END write deadline from the terminal event (`TUNNEL_END_WRITE_DEADLINE`, `crates/overdrive-control-plane/src/tunnel/session.rs:42,200-217`), modelled as the fair Overdrive action `ConductorDeadline`. `CliStall` is a single, unbounded-in-time fault (a boolean, not a budget); no fairness on any client action | the deadline is covered by the tunnel session acceptance tests with a stalled client (`serve_shutdown_client_stalled` run; `tunnel_scripted.rs`) |
| A-CLIENT | the CLI pumps its two directions independently | pinned in C1; CLI acceptance test with injected stdio (stdout held unread while stdin is written, and the reverse) |

## Conformance projection (C7), model variable by model variable

| Model variable | Pinned accessor | Status |
|---|---|---|
| `ls` (lease state; also the allocation-ended fact, DD-10: `ls != active` for the dialled allocation, read through the same accessor; the driver does not read `AllocationLeaseWatch`, it observes its effect as `cOut`) | `GuestAddressPool::lease_observation(&self) -> GuestLeaseObservation` (`Admitted` -> active, `Retiring` -> retiring, absent -> none; `none` and `released` are one image: a released lease is absent from the pool) | pinned (C7) |
| `la` (which allocation holds an address) | none: the pool never re-leases an address within its cursor's bound (V4), so the re-lease has no production image; `NoWrongInstance` is observed through `dAlloc` | model-only |
| `slot` | `HostSharedGuestNetworkOwner::flow_observation()` -> `GuestOwnerObservation`, per-CID `CidObservation.held_flows`; sum over the leased CIDs | pinned (C7) |
| `adm` (live permits) | `TunnelSupervisor::live_count()` | pinned (C5, C7) |
| `dAlloc` (the allocation the dial connected to) | the model allocation whose lease CID has `CidObservation.held_flows > 0` in `flow_observation()` (one session, no guest-opened flows, so `held_flows` counts only its Relay flow); 0 when none; no supervisor accessor | pinned (C7) |
| `cOut` (END cause, or lost) | what the driver's wire client received over the real upgrade connection (the decoded `END` cause, or lost when no `END`); the driver plays the operator client with the pub `tunnel::wire` codec | pinned (C7) |
| `ph` (refused / established / ended) | the wire client's observed status (non-101 = refused; 101 = established) and END | pinned (C7) |
| `cSent`, `cGot` | the payload bytes the driver's wire client sent and received as `DATA` frames | pinned (C7) |
| `gGot`, `gShut`, `evReset` (guest side) | the driver composes the real guest-flow owner over `SimGuestFlowIo`; the sim guest at that seam is the authentic arbiter (the owner holds none of these facts; user ruling 2026-11-29); inline `// conformance-lint: sim-arbiter-ok`; paired Tier-3 scenarios against a real guest over real vsock (`cgroup-default`): `crates/overdrive-cli/tests/integration/operator_tunnel_session.rs` and `operator_tunnel_teardown.rs` | arbiter-projected (C7) |
| `gRead`, `gProd`, `gEOF`, `gReads` | none | model-only (guest application internals) |
| `rowRun`, `rowAddr`, `quotaFull`, `sd`, `cancelled`, `ownerUp`, `cliStall`, `gone`, `stageDone` | none | model-only: rows, quota fill, client stall and vanish are driver INPUTS (sim store, sim client); `linger` is model-only (read through `adm`: `live_count()` stays 1 until the linger ends); `stageDone` is the return of `TunnelSupervisor::shutdown` plus the owner starting only after it (seeded-sim invariant) |
| `obsEnded` (lease sample at the first terminal observation) | none | model-only ghost; its effect is `cOut` |

Action mapping change (DD-12): the driver maps no `ObserveTerm`, `ObserveLeaseEnded`, `SendEnd` or `EndDeadline`. The conductor's end is part of the trigger action's runtime turn (the driver's runtime run after the trigger already ended the session), and the action `ConductorDeadline` is the clock advance past `TUNNEL_END_WRITE_DEADLINE` while the stalled client blocks the END write, or while the session lingers with the client still open (permit released, `live_count` drops). `CliCloseAfterEnd` is the driver closing its wire client's connection after it decoded END (permit released once the owner's linger read sees EOF). `ClientGone` while lingering is the same close without having read END.
| `srvRecv`, `sq`, `wireS`, `cHC`, `sHC`, `term`, `endSent`, `aborted`, `ends`, `dataAfterHC`, `sel`, `selAddr` | none | model-only (buffer fill, byte counters, abort ordering, ghosts); `term` and `endSent` are seen through `cOut` |

## Not modelled

The frame codec and its chunking invariance (proptest, C3); the deterministic selection rule among several Running rows
(the model takes any, a superset); the `HttpStatus` table of C2 (every pre-101 refusal is one `refused` phase); the
node-slot count and the 4,096 per-allocation quota beyond "full or not" (DD-5, owned by the guest-flow-owner spec); several
sessions at once (each session has its own supervisor permit and its own slot; the shared quota is the `quotaFull` input);
TLS and HTTP upgrade mechanics (V2, V3); the guest application's behaviour beyond "reads or stops reading, writes, closes".
