# Quint specification: the operator TCP tunnel session (operator-tcp-tunnel)

Model-checked specification of one tunnel session, per decisions DD-3 (ADR-0366, frames and the end cause), DD-4 (ADR-0367,
independent pumps over a split guest stream), DD-6 (ADR-0369, dial an allocation, not an address) and DD-8 (ADR-0371, the
supervisor owns sessions and serve shutdown cancels them first). Design: `docs/feature/operator-tcp-tunnel/feature-delta.md`
§ "Wave: DESIGN / Formal protocol model" and the pinned contracts C2 to C7.
`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint specification"; oracle for DISTILL
`quint-connect` drivers (`.claude/rules/testing.md` § "Quint conformance").

Run: `cargo xtask metal run -- cargo xtask quint typecheck`, then
`cargo xtask metal run -- cargo xtask quint check --subsystem operator-tunnel [--name <check>]`.
Evidence: `evidence/summary.md` (written only by `--record`; `cargo xtask quint verify-evidence --subsystem operator-tunnel`).
All 19 checks finish in about 100 s on the metal box (TLC, 4 workers).

## Abstraction

One module, `tunnel_session`, with `step`. Instances: `tunnel_ok` (the approved rules; every TLC check), `tunnel_conf`
(the same with `REC = true`: the state variable `conf_step` records the action and its picks, as the other subsystems do;
only the named runs use it), and four hazard instances in `hazard/tunnel_hazards.qnt`, one per decision.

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
  dial attempt, structurally: `Dial`, `DialRefused`, `DialFail` and `DialCancelled` all leave `admitted` for good. After
  shutdown begins a request is refused with `Unavailable` and never admitted (`AdmitClosed`; a refusal holds nothing, so the
  action is also enabled on an already refused request).
- **Data**: the client has `NB = 2` stdin bytes then EOF; the guest writes `RB = 1` reply byte then closes; the guest's
  receive window is `GCAP = 1`. Bytes are counters (their identity and the frame codec belong to the codec's proptest).
  Server pump 1 holds one client frame in hand (`pend`) while it writes to the guest; pump 2 reads the guest, queues
  (`sq`), flushes to the wire (`wireS`) and sends HALF_CLOSE. The guest stops reading at an environment step (the
  early-responder shape); the client can stall for good (`cliStall`), which is what the END write deadline exists for.
- **Conductor**: the first terminal event it observes sets `term` (`completed`, `reset` = GuestReset, `alloc` =
  AllocationEnded, `shutdown` = ServeShutdown); END carries it once and is last; the halves drop with END (slot and permit
  released). When several terminal events are ready together any of them may be the
  one observed (C3 rule 4); `EndOnceAndTruthful` still requires the observed cause to be a real terminal event. `EndDeadline` is the one 1 s deadline from the terminal event (DATA flush plus END): it may
  expire at any time after the terminal event and drops the connection with no END (a stalled client forces it). A vanished
  client (`ClientGone`) ends the session with no END, so Completed is never sent for it.
- **Serve shutdown**: `BeginShutdown` closes admission and cancels every session in one step (`TunnelSupervisor::shutdown`);
  the stage completes only when no session is live (`StageDone`; shutdown takes no bound, there is no expiry action); the owner
  stops only after it (`OwnerStop`). Each session's end is bounded by construction (the deadline above, the cancel observed
  at every await).
- **Environment faults**: guest reset, owner abort (Service stop or replacement, by `Retire`), client vanish (also mid-dial),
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

## Invariants and progress properties

Each is a conjunct of `Safety` (check `tunnel-safety`, holds, exhaustive TLC) unless it is temporal.

| Name | Decision | Meaning |
|---|---|---|
| `NoWrongInstance` | DD-6 | the allocation the dial connected to is the one the handler selected |
| `ByteConservation` | DD-3, DD-4 | each receiver's bytes are a prefix of its sender's; equal in both directions at END(Completed) |
| `NoDataAfterHalfClose` | DD-3 | no DATA after a direction's HALF_CLOSE (C3 rule 1) |
| `EndOnceAndTruthful` | DD-3 | at most one END; its cause is the first terminal event and that event really happened; the client's outcome is the END's cause, or `lost` with no END; a vanished client gets no END |
| `CompletedNeedsBoth` | DD-3 | END(Completed) only after both directions half-closed |
| `NoSlotLeak` | DD-3, DD-4, DD-8 | a held slot belongs to a live, non-aborted stream; ended and refused requests hold nothing and no permit; a flow is held exactly when `dAlloc != 0`; an admitted request holds the permit |
| `ShutdownDrains` | DD-8 | the stage completes only with no live session (no expiry) and admission closed; the owner stops only after it |
| `DecoupledProgress` (temporal, `tunnel-decoupled-progress`) | DD-4 | with fair pumps and a reading client: once the guest's reply is ready, the client gets it or a terminal event occurs, even while client-to-guest is blocked |
| `DrainProgress` (temporal, `tunnel-drain-progress`) | DD-8 | with fair conductor actions: once shutdown begins, the stage completes (every session ended); also the hazard's property |

`NoSlotLeak`, `NoDataAfterHalfClose`, `ByteConservation`, `EndOnceAndTruthful` and `ShutdownDrains` have no hazard of their own (the design has four hazards, one per decision); they are
structural in the actions and are checked as part of `Safety`.

## Named runs (critical scenario -> run, all on `tunnel_conf`, listed in `checks.toml`)

| Scenario | Run |
|---|---|
| happy path: bulk both ways, half-close both ways, END(Completed) | `bulk_both_ways_completes` |
| client half-closes first | `client_half_close_first` |
| guest half-closes first | `guest_half_close_first` |
| guest reset with DATA queued: flushed, then END(GuestReset) | `guest_reset_mid_transfer` |
| Service stop: owner abort releases the slot, END(AllocationEnded) | `service_stop_mid_transfer` |
| serve shutdown, client reading: END(ServeShutdown), stage done, owner stops | `serve_shutdown_mid_transfer` |
| serve shutdown, client stalled: the END write deadline, client sees a lost connection (C6) | `serve_shutdown_client_stalled` |
| allocation replaced and its address re-leased between select and dial: `NotServing`, nothing opened | `replaced_between_select_and_dial` |
| guest answers early and stops reading: the reply still reaches the client | `early_responder_no_reader` |
| shared quota full: typed refusal before the 101 | `capacity_refused_before_101` |
| client vanishes while the dial is in flight (boundary 5) | `client_vanishes_mid_dial` |
| shutdown while the dial is in flight: cancelled, no session; a request after shutdown began is refused with `Unavailable` (boundary 4) | `shutdown_cancels_dial_in_flight` |

The first nine are the design's list; the last three are the boundary and deadline scenarios of C6 and the Lifecycle Gate
Ownership section. Boundary 3 (an unrelated sibling instance) and 6 (feature unused) are not
modelled: the model has one session and no sibling, and an unused feature is the `init` state with no action taken.

## Assumptions (each mapped to the item that discharges it)

| Id | Assumption | Discharged by |
|---|---|---|
| A-HALFCLOSE | vsock `shutdown_write` reaches the guest as EOF; a VMM exit resets the host vsock | V1 (proven, half-close both ways over a real vsock on 7.0); `vendors/linux/drivers/vhost/vsock.c:721-768 @ v7.0`; paired Tier-3 scenarios `operator_tunnel_session.rs` and `operator_tunnel_teardown.rs` (C7) |
| A-ABORT | an owner abort wakes a pending read and write on BOTH halves with `ConnectionAborted` and releases the slot and quota place at once; otherwise the last half drop releases them | acceptance test on the split contract (C4) |
| A-BOUND | (no longer an assumption) every session's end is bounded: shutdown takes no bound and `StageDone` needs no live session; one 1 s deadline from the terminal event covers the flush and END, the cancel is observed at every await | discharged by construction (C3 rule 5, C5); the model has no `StageBound` action |
| A-NOAUTOEND | without a supervisor cancel, an upgraded session does not end by itself at `serve` shutdown (the `noCancel` hazard) | V3 (proven): `docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md` |
| A-ADDR | an address can be re-leased after its allocation's lease was released | V4 (proven reachable, defence-in-depth): `docs/feature/operator-tcp-tunnel/spike/findings-release.md`; DD-6 does not rely on it |
| A-DIAL | one dial attempt; a dial dropped by cancel or client drop releases its slot, so a late result is discarded | ADR-0173 cancellation, owner acceptance (design) |
| A-CLIENT | the CLI pumps its two directions independently | pinned in C1; CLI acceptance test with injected stdio (stdout held unread while stdin is written, and the reverse) |

## Conformance projection (C7), model variable by model variable

| Model variable | Pinned accessor | Status |
|---|---|---|
| `ls` (lease state) | `GuestAddressPool::lease_observation(&self) -> GuestLeaseObservation` (`Admitted` -> active, `Retiring` -> retiring, absent -> none; `none` and `released` are one image: a released lease is absent from the pool) | pinned (C7) |
| `la` (which allocation holds an address) | none: the pool never re-leases an address within its cursor's bound (V4), so the re-lease has no production image; `NoWrongInstance` is observed through `dAlloc` | model-only |
| `slot` | `HostSharedGuestNetworkOwner::flow_observation()` -> `GuestOwnerObservation`, per-CID `CidObservation.held_flows`; sum over the leased CIDs | pinned (C7) |
| `adm` (live permits) | `TunnelSupervisor::live_count()` | pinned (C5, C7) |
| `dAlloc` (the allocation the dial connected to) | the model allocation whose lease CID has `CidObservation.held_flows > 0` in `flow_observation()` (one session, no guest-opened flows, so `held_flows` counts only its Relay flow); 0 when none; no supervisor accessor | pinned (C7) |
| `cOut` (END cause, or lost) | what the driver's wire client received over the real upgrade connection (the decoded `END` cause, or lost when no `END`); the driver plays the operator client with the pub `tunnel::wire` codec | pinned (C7) |
| `ph` (refused / established / ended) | the wire client's observed status (non-101 = refused; 101 = established) and END | pinned (C7) |
| `cSent`, `cGot` | the payload bytes the driver's wire client sent and received as `DATA` frames | pinned (C7) |
| `gGot`, `gShut`, `evReset` (guest side) | the driver composes the real guest-flow owner over `SimGuestFlowIo`; the sim guest at that seam is the authentic arbiter (the owner holds none of these facts; user ruling 2026-11-29); inline `// conformance-lint: sim-arbiter-ok`; paired Tier-3 scenarios against a real guest over real vsock (`cgroup-default`): `crates/overdrive-cli/tests/integration/operator_tunnel_session.rs` and `operator_tunnel_teardown.rs` | arbiter-projected (C7) |
| `gRead`, `gProd`, `gEOF`, `gReads` | none | model-only (guest application internals) |
| `rowRun`, `rowAddr`, `quotaFull`, `sd`, `cancelled`, `ownerUp`, `cliStall`, `gone`, `stageDone` | none | model-only: rows, quota fill, client stall and vanish are driver INPUTS (sim store, sim client); `stageDone` is the return of `TunnelSupervisor::shutdown` plus the owner starting only after it (seeded-sim invariant) |
| `pend`, `srvRecv`, `sq`, `wireS`, `cHC`, `sHC`, `term`, `endSent`, `aborted`, `ends`, `dataAfterHC`, `sel`, `selAddr` | none | model-only (buffer fill, byte counters, abort ordering, ghosts); `term` and `endSent` are seen through `cOut` |

## Not modelled

The frame codec and its chunking invariance (proptest, C3); the deterministic selection rule among several Running rows
(the model takes any, a superset); the `HttpStatus` table of C2 (every pre-101 refusal is one `refused` phase); the
node-slot count and the 4,096 per-allocation quota beyond "full or not" (DD-5, owned by the guest-flow-owner spec); several
sessions at once (each session has its own supervisor permit and its own slot; the shared quota is the `quotaFull` input);
TLS and HTTP upgrade mechanics (V2, V3); the guest application's behaviour beyond "reads or stops reading, writes, closes".
