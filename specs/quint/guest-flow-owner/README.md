# Quint specification: guest-flow owner (netns-density-295)

Model-checked specification of the concurrent, ordered and crash-sensitive protocols of the vsock
attachment replacement, and the oracle DISTILL's `quint-connect` conformance drivers replay against
the production owners (`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint
specification", `.claude/rules/testing.md` § "Quint conformance").

Every module here is a state machine (state variables, `init`, `step`) with named runs for its critical
scenarios. Each run is listed in `checks.toml` (`backend = "evaluator"`). Every design decision has a
hazard instance in `hazard/` that removes or weakens its rule, with `expect = "violation"` (WITNESS-HAZARD-RULE, below).

Run: `cargo xtask lima run -- cargo xtask quint typecheck`, then
`cargo xtask lima run -- cargo xtask quint check --subsystem guest-flow-owner [--name <check>] [--ci]`.
Evidence of the last recorded run: `evidence/summary.md` (written only by `--record`, which re-runs only stale checks unless given `--full`; `cargo xtask quint
verify-evidence --subsystem guest-flow-owner` fails when it no longer matches the specs).

Decision ids are (INB-1, R2-END, R2-DRAIN,
CID-NOCLAIM, RESET-EXIT, QHOLD, NO-SURVIVE) and the ADRs they live in (ADR-0146, -0156,
-0157, -0160, -0165, -0166, -0169, -0173, -0177, -0180, -0182, -0183, -0184), and the DISTILL upstream-issue
contracts (`docs/feature/netns-density-295/distill/upstream-issues.md`, pinned in their owning delta sections):
D-UP-1 (the conformance step record), D-UP-3 (a leaked quiescence hold), D-UP-4 with PD-1 (a restore with a hold
another ledger issued: `ForeignHold`, nothing changes, fail-stop `ForeignQuiescenceHold`), D-UP-8 (the guest-held control session),
D-UP-9 (the VM driver's VMM-exit step), and the model abstractions
D-UP-19 (accept order remains abstract only for order-insensitive owner models; BFIFO1 records the beacon listener's
FIFO in `bq`; reclamation order remains abstract and `Reclaim` kills every orphan in one step) and D-UP-20 (the
beacon instance's enabled actions; `lease_live` on three abstract offsets; the
idle release of an attached slot only). D-UP-4's ledger is modelled only through its observable rule: `quiescence` has
one owner, and a hold another ledger issued enters it only as the component-free stimulus `ForeignRestore`. The
claim that such a hold, dropped unredeemed, counts as leaked at the ledger that issued it is **model-only**: that
ledger belongs to another owner, no variable or invariant here represents it, and no conformance driver can project
it. It is discharged outside the model by a sim/unit scenario: two ledgers; the owner refuses a hold the second ledger
issued (`ForeignHold`); the hold is dropped; the second ledger's `leaked()` rises by one and the owner's does not
(see § *Model-only claims*). Spike evidence: `docs/feature/netns-density-295/spike/` (`findings-v29` ..
`findings-v32`, `findings-ka5`, `findings-evmod`, `findings-evmod-followup`, `findings-v1..v4-guest-slot`).

The vsock data path is the in-kernel event-driven forwarder (EVMOD-ADOPT, ADR-0197): on each side one module (it unloads
only at zero module references, MODULE-REFCOUNT) forwards every guest flow by peeking its source, sending without
blocking and consuming only what the target accepted. Its approved interface contracts are EVMOD-END (end classification
in the forwarder's callback), EVMOD-PAIR (attach at pairing), EVMOD-CTL (the context, ADR-0199), EVMOD-REC (the end-record
completion channel, ADR-0202), EVMOD-STREAM-END (how a `GuestStream` resolves an end), EVMOD-STREAM-ABORT,
EVMOD-ATTACH-END, EVMOD-DGRAM (datagram mode, ADR-0201) and EVMOD-AB (release at the end record); the modules that encode
them are `fwd_pair`, and the `flow_quota`, `owner_flows` and `udp_slots` rules that depend on them.

**WITNESS-HAZARD-RULE.** Hazards are one per design decision (an ADR-level rule), not
one per clause: a rule's variants (a check and its run, two invariants of one rule, a second instance of the same
rule) are not separate hazards. A non-vacuity witness is kept only where no named run reaches its state; the others
are cut, because a named run on a conformance main already shows the behaviour is reachable. The witnesses kept are
`owner-flows-witness-phantom-connect`, `fwd-pair-witness-watch-half-close` and `fwd-pair-dgram-witness-vmm-exit`. An
invariant's teeth are the hazard of the decision it defends. The `OFF` switches are only the rules of the hazards
`checks.toml` lists: every `OFF` string in a module is the rule of one. A
property that TLC checks exhaustively on a main is not repeated as a bounded Apalache check on the same main; the
two bounded Apalache checks that remain, `owner-flows-two-safety-apalache` (`flows_two`: two concurrent host-opened
dials) and `udp-slots-safety-apalache` (`slots_ok`: two destinations), cover instances no exhaustive check covers.

## The conformance step record `conf_step` (D-UP-1)

`quint test` (which `#[quint_test]` runs) emits no `mbt::actionTaken` / `mbt::nondetPicks`, so every stateful
module records the action that produced each state in a state variable of its own, `conf_step`. Its value is a
variant whose tag is the action's exact name (the name a driver's `switch!` arm matches) and whose value is the
record of that action's parameters by parameter name, or the unit value for a parameterless action. The initial
state carries `init`, except where `init` delegates to a parameterised action, which it then records: `InitWith`
(`owner_flows`, `fwd_pair`), `InitWith` / `InitDown` (`quiescence`). A wrapper that only picks a parameter records the
action it takes (`HostReadReq` → `HostReadReqN`, `HostFlowEnds` → `HostFlowEndsMsg`, `GuestPairOrRefuse` →
`GuestPairOrRefuseOk`, `Restart` → `RestartWith`, `GuestAudit` → `GuestAuditIdle`,
`releaseAny` → `GuestReleaseSock`).

The variant type lives in a definitions-only module beside each spec (`<spec>_conf`, e.g. `owner_flows_conf`); the
spec imports only the type, and each action builds its value with the builtin `variant("<Action>", …)`, because a
constructor of the same name as an action cannot share the action's namespace. `conf_step` is model-only and
write-only: no guard, effect or property reads it.

`conf_step` changes only on a module's conformance main. Every module takes `const REC: bool`, and each action
assigns `conf_step' = if (REC) variant(…) else conf_step`, so every model-checking, liveness and hazard instance
(`REC = false`) keeps `conf_step` at its initial value and no TLC or Apalache check carries it in its state space.
Because `conf_step` is write-only, a recording and a non-recording instance of one configuration have the same
behaviours of every other variable, so a property checked on the second holds on the first. Only named runs
(`backend = "evaluator"`) are checked on a conformance main. (Measured: with `conf_step` recorded on `flows_ok`,
`owner-flows-safety-tlc` grew from 11.8 M to more than 22.9 M distinct states.)

| Module | Conformance main (`REC = true`) | Configuration | `Config::nondet` path |
|---|---|---|---|
| `owner_flows` (host and guest owners) | `flows_conf` | `core2` (the core with two host-opened flows: every core run replays on it) | `flows_conf::owner_flows::conf_step` |
| `owner_flows` (shim's activation attempt) | `flows_att_a_conf` | `att` with `OFF = Set("attA")` (no flows, no dials) | `flows_att_a_conf::owner_flows::conf_step` |
| `owner_flows` (VM driver, beacon) | `flows_beacon_conf` | `beacon` (D-UP-20: its own enabled actions) | `flows_beacon_conf::owner_flows::conf_step` |
| `fwd_pair` | `pair_conf` | `conf` (every mode — stream, watch, datagram —, 4 units and 3 datagrams each way, faults unbounded) | `pair_conf::fwd_pair::conf_step` |
| `flow_quota` | `quota_conf` | as `quota_ok` | `quota_conf::flow_quota::conf_step` |
| `cid_lease` | `lease_conf_ok` | `conf_ok` (the five offsets of the /29 test pool; `Crash` not enabled in the #325 window, item 9) | `lease_conf_ok::cid_lease::conf_step` |
| `cid_lease` (D-18) | `lease_conf_three` | `ok` (`lease_ok`'s three offsets; carries only `PoolExhaustedRestartCleansThePredecessorThenPlaces`, unreachable on the five offsets) | `lease_conf_three::cid_lease::conf_step` |
| `cid_lease` (pending GH #325) | `lease_conf_325` | `conf_325` (as `conf_ok`, the #325 window kept; carries only `RedeployLeasedAtServeCrashIsPlacedAgain`) | `lease_conf_325::cid_lease::conf_step` |
| `quiescence` | `quiesce_conf` | `conf` (the crash of `ok` and the unbounded repair failures of `live`) | `quiesce_conf::quiescence::conf_step` |
| `udp_slots` | `slots_conf` | `conf` (as `ok`, MAXFID above a driver's step bound) | `slots_conf::udp_slots::conf_step` |

`owner_flows` has two conformance mains because its two kinds of driver replay disjoint step relations (D-UP-20:
the beacon instance enables only the VM driver's actions); each driver still names one main and one path. A
driver names its main in `#[quint_test(main = …)]`, `#[quint_run(main = …)]` and `Config::nondet`; a driver
pointed at a non-recording main fails loudly at its first step (every step decodes as the initial value;
`docs/feature/netns-density-295/spike/findings-qt1-conf-step.md`). The ITF name is
`<main>::<module>::conf_step`, one element of the `Config::nondet` path (Quint qualifies a variable with the main
module and the module that declares it).

## Modules

| Module (file) | Protocol | Decisions defended |
|---|---|---|
| `owner_flows.qnt` | control sessions, flow admission, launch attribution (session, flows, beacon), host-opened dial | ATTR-TOKEN, ATTR-LIVE-CLAIM, INB-1, U-1, U-5, H-1 (attach after the request), EVMOD-PAIR, DG-5-E, DG-5-F, D-UP-8, D-UP-9 |
| `fwd_pair.qnt` | one guest flow end to end, forwarded on each side by the in-kernel forwarder: forwarding, backpressure, end classification, pair end, the control context and its end record, the watched dial, datagram mode | EVMOD-ADOPT, EVMOD-END, EVMOD-PAIR, EVMOD-CTL, EVMOD-DGRAM, R2-END, END-IDEMPOTENT, CLEAN-FULL-END, ADR-0183, D20, RESET-EXIT (the host half) |
| `fwd_safe.qnt` | the forwarder's pair (or watch) lifecycle at its real lock and RCU boundaries: callback dispatch, `sk_user_data` load and use, the end's restore / clear / id-and-record / free, the RCU grace period and `cancel_work_sync`, control calls by id, the context's release, the orphan sweep's unlocked stores; the wakeups that make backpressure resume. Not a conformance target (module-internal C, ADR-0204) | EVMOD-SAFE (ADR-0204), EVMOD-REC (ADR-0202), EVMOD-END (ADR-0180, the sweep row), WATCH-ABORT, § Forwarding (Trigger, Run) |
| `flow_quota.qnt` | the per-allocation flow quota counts half-closed flows; a place is released at the end record, read in queue order | ADR-0147, ADR-0183, EVMOD-AB |
| `cid_lease.qnt` | CID = base + lease offset; lease released after VMM exit; boot reclamation before assign; guest reset ends the VMM | CID-NOCLAIM, RESET-EXIT, NO-SURVIVE |
| `quiescence.qnt` | counted, move-only quiescence hold; leaked holds; foreign holds; per-component recoveries; boot step 8 refuses boot | QHOLD, ADR-0124, ADR-0184, D-UP-3, D-UP-4 (PD-1) |
| `udp_slots.qnt` | guest UDP slot pool and datagram associations | D25, SLOT-ABORT, U-2, EVMOD-DGRAM (the slot socket's queue discarded at an end) |

The parts of each module an instance does not use stay constant. Instances (`const CFG`): `owner_flows`
`core` / `core2` / `sess` / `att` (the shim's activation attempt, ACT-1: sessions, quiescence, VM start / exit, supersession and the wait; no flows or dials) / `beacon` (`core2` has `flows_two`, the
non-recording instance of the bounded Safety check, and `flows_conf`, the conformance main); `fwd_pair` `ok` (stream: one unit each way) / `watch` (a dial: one unit each way) / `live`
(stream, one unit each way: the liveness instance) / `wlive` (a dial, 1 unit gh, none hg: the watch liveness
instance of T-5 and T-6) / `stall` (stream, 4 units gh, none hg, no fault) / `dgram` (one
datagram each way) / `dlive` (1 datagram gh, none hg, no send-buffer toggles: the liveness instance of EV-DGRAM
D1) / `mid` (stream mode with 2 units and datagram mode with 2 datagrams, gh only, one fault: the multi-unit and
multi-datagram instance, `MidSafety`) / `dhaz` (datagram mode, 3 datagrams gh, one fault: only the hazard of the datagram
invariants instantiates it) / `conf`; `cid_lease` `ok` / `live` (three abstract offsets; D-UP-20) / `conf_ok`
(the five offsets of the /29 test pool: `lease_conf_ok`, and its non-recording `lease_five` for the safety check) /
`conf_325` (as `conf_ok` with the #325 window kept: `lease_conf_325`, pending GH #325); `lease_conf_three` records
`conf_step` on `ok` (D-18);
`quiescence` `ok` / `live` / `conf`; `udp_slots` `ok` / `live` / `conf`; `fwd_safe` `pair` / `watch` (safety, two
faults or control calls) / `plive` / `wlive` (liveness, one) / `runs` (the named runs, unbounded). `const REC` selects the conformance mains
(above). `OFF` names the rules switched off; the design instances switch none off.

Coverage note (`fwd_pair`): every model-checking instance carries at most ONE environment fault or owner abort per
trace (`TcpRst`, `HolderDrop`, `VmmExit`, `UdpErr`, `Abort`, `CtxRelease`, `CloseUnattached`, `DgHalfClose`: `FMAX` = 1; the first unbounded instance
had more than 9.7 M distinct states after 15 min). Two faults meeting in one trace — a reset racing an owner's
abort — are therefore checked only along the named runs on `pair_conf`, each of which checks `Safety` (or
`DgramSafety`) at every step. The `ok`, `watch` and `dgram` instances carry one unit (one datagram) per direction The
multi-unit and multi-datagram behaviour is checked exhaustively on `pair_mid` (`fwd-pair-mid-safety-tlc`: 2 units and
2 datagrams in one direction with one fault, so a reset, an exit or a send block can arrive while the second unit or
datagram is queued or mid-adoption), and along the named runs on `pair_conf` (4 units, 3 datagrams each way) and, for a
short send, on `pair_stall`. `MidSafety` is `Safety` in a stream or watch trace and `DgramSafety` in a datagram trace
(the stream invariants count units in the vsock queue, which holds frame items in datagram mode). The datagram
invariants have teeth on `pair_dhaz` (3 datagrams): a datagram consumed with only part of its frame accepted corrupts the
frame of the datagram that follows it, so two datagrams cannot violate `DatagramsOnceInOrder`. The liveness instance carries one unit each way: TLC's liveness mode is two
orders of magnitude slower per state on this module than its safety mode.

### What the model contains nothing of

Absent from every module: host-local delivery steering of the guest prefix,
intake listeners / the intake port block / listen-state mirroring, prefix landing and boot, the shared
table's boot-continues path, the kernel CID claim (claim port, survivors, fd handoff), `HalfClose` /
`HalfCloseAck` control messages, a drain deadline / recheck / `DrainTimeout`, quiescence holder names,
`StillQuiesced { holders }`, `QuiescenceHolderBusy`, VM survival across a `serve` restart.

Absent from every module (the data path is the in-kernel forwarder, not a BPF sockmap redirect): the `sk_skb`
verdicts, sockhash routes and install at establishment, the `SO_RCVLOWAT` re-arm, the guest TCP parking cells, the
drain cells (`goal`, `armed`, `fired`, `sent`), the two `fexit` counters and the `fentry` backstop, recursion-miss and
lost-counter reads, `RedirectRefused`, the flow-event ring, `FlowCell` / `CellEpoch` and epochs, the raw-tracepoint
classifier, the valve (never approved), and — on approval of EVMOD-DGRAM — SEQPACKET from the guest, the framing and
reassembly cells and CELL-RECREATE, the empty-datagram notice and owner-sent empties, and the guest-`lo`
unframe program.

### Not modelled, with the reason

- The forwarder module's internals: `FWD_CHUNK` (a run moves one unit here), `FWD_RUN_BUDGET` and requeue, the
  per-CPU workqueue (EVMOD-WQ), the scratch pool, the inventory counters, the ABI version
  (EVMOD-LIFE; no permanence flag exists, MODULE-REFCOUNT), the kTLS refusal (EVMOD-KTLS) and the attach-time typed refusals of EVMOD-CTL: a refused attach is
  modelled by its far-end effect only (the owner closes the flow with linger, as for an abort). Tier-3 (the module
  suite, the probe's gold test) and the seeded sim.
- The module's build, load and guest packaging (EVMOD-BUILD, ADR-0203; EVMOD-LOAD, ADR-0205; EVMOD-GUEST-KIT,
  ADR-0206) and the appliance image kernel, which has no module unloading (`CONFIG_MODULE_UNLOAD` off, ADR-0068 § 7):
  boot-time facts with no interleaving; the module's unload, its references and the lifetime of its text are not
  modelled at all (`fwd_safe` checks the pair's state, not the override's text);
  a missing or mismatched module is a refused start (G-V1, G-V7), checked by the probe tests, not a protocol state.
- The ADR-0149 length check and oversize datagrams (`dgram_oversize`): a datagram's size is 0..2 units here.
- GW-LOCAL (the gateway as the one host-local prefix address): a boot-converged route, no protocol.
- Time: deadlines are nondeterministic failure actions, and the order of simultaneously due deadlines is
  not modelled. There is no deadline in the drain (R2-DRAIN).
- Byte counts: a unit stands for any number of bytes; a window or credit of 1 unit stands for the socket's buffer.

## `owner_flows`: control sessions, admission, attribution, the dial

State: `alloc` (CID table state), `gen` / `vmGen` / `vmUp` (lease and launch), `quiesced`, `claim` and `sess`
(the control-session `ClaimSet` and connections), `flows` (guest-opened flows), `hf` / `gf` / `dl` and the
control-message sets (host-opened flows and the dialer's results), `drvLive` / `bclaim` / `bcn` / `bq` (the VM
driver's beacon), `gSess` (D-UP-8: the control connection the guest owner holds as its session; guest-side state),
`conf_step`, ghosts (`badPaired`,
`crossMsg`, `heldByOther`, `resurrected`, `phantom`, `readyCross`, `bHeldByOther`, `abortDiscarded`).

D-UP-8: `gSess` is set when the guest opens its session (`GuestOpenSession`, enabled only while `gSess` = none),
cleared when the guest observes the loss (`GuestSessionLossObserved`, enabled also when the session it holds was closed
by the host with no flow of it) and at `VmStop` (the guest owner dies with the VM). The racing second first-connect of
L-3 (R5-18) is not the guest owner's: it is `WorkloadOpenSession`, a connection to the control port opened by a workload
in the guest while the guest owner's own first connect is still unresolved on the host, on a connection slot never
used; it does not touch `gSess`. QPROJ-5 `session` ⇔ `gSess` ≠ none.
D-UP-9: `VmStop` is the VM driver's one per-CID step for a launch's VMM exit (a guest reset included): it ends the
launch's liveness (`drvLive`), closes its beacon sessions and releases the beacon claim, as `driver.stop` does.
D-UP-19: accept order remains abstract for order-insensitive owner models. BFIFO1 is the bounded beacon exception:
`bq` records the one listener's FIFO; `GuestOpenBeacon` appends, `HostAcceptBeacon` accepts and removes only the head,
and launch/VMM transitions preserve queued stale children. The conformance driver releases one real accept and the
existing post-state projection proves the returned identity; it owns no shadow queue. D-UP-20: on `flows_beacon` only
`Provision` (a new assignment, once the previous launch ended), `VmStart`,
`VmStop`, `DriverStop` and the beacon actions are enabled.

RELEASEPROJ1 makes QPROJ-2 pool lease presence and launch authoritative for
`alloc` and its compared generation. No pool lease projects `Absent`; a
Retiring lease projects `Retiring`; an Admitted lease requires the matching
QPROJ-3 CID/allocation/launch row in `Provisioned` or `Active`. QPROJ-3 may
retain a `Retiring` row after release only as the exact accepted-unread cleanup
tombstone: no session authority or serving flow/dial/datagram/pair/watch state,
zero held flows, and `control_tasks` exactly equal to `unread` with the old
launch identity. That row continues to project its connection as `reading`
but is not a lease; same-CID replacement retains the old task identity so its
late read closes stale without claiming or clearing the new launch.

Actions: `Provision`, `VmStart`, `VmStop` (a VMM exit also resets every requested host dial of the stopped launch: the dial
returns `Unreachable { ECONNRESET }`), `Activate`, `ActivatePending`, `ActivateQuiesced`, `ActivateRetiring` (the refused activations;
for a Provisioned CID quiescence has priority, then a missing session),
`Teardown`, `Release`, `Quiesce`, `Restore`;
`GuestOpenSession`, `WorkloadOpenSession`, `HostAcceptSession`, `HostReadOpen`, `HostClaimSession`, `HostSessionLoss`, `HostDeadSessionLoss`;
`GuestOpenFlow`, `HostAcceptFlow` (admitted: release accept only; Quiesced: release the complete buffered request in
the same action, require the real `Refused { Quiesced }`, close with zero admitted state/place; a refusal onto a
session whose guest is gone is a session loss, processed in the same dispatch: CONFALIGN-2a), `HostReadReq`,
`HostStartConnect`, `HostConnectDone` (attach (V_h, D), then `Paired`:
EVMOD-PAIR),
`HostConnectDiscard`, `HostFlowEnds`; the dial `DialOpen`, `DialNotServing`, `DialQuiesced`,
`DialNoSession`, `DialUnreachable`, `GuestAcceptV`, `GuestPairOrRefuse`, `GuestConnectTimesOut`, `HostRecvPaired`,
`HostRecvRefused`, `HostRecvTimedOut`, `HostDialDeadline`, `DialCancel`, `GuestNeverReplies`, `HostAbortAccept`,
`HostRecvAbort` (a payload-free pre-Paired peer abort fixes `Unreachable:ECONNRESET`),
`GuestRecvAbort`, `GuestSeesHostClose`, `GuestAcceptedError`, `GuestSessionLossObserved`,
`GuestQueueReset`; the beacon `GuestOpenBeacon`, `HostAcceptBeacon`, `HostReadReady`, `DriverStop`.

Under EVMOD-PAIR the host attaches a TcpConnect pair once D's connect completed, in the step that sends `Paired`, and
the guest attaches a TcpAccept pair (V_g, C) once C's connect completed, in the step that sends `Paired`
(`GuestPairOrRefuseOk`, `gf` `attached`); before that the guest owner holds V_g itself and watches it (DG-5-E: `acc`,
accepted and unattached). There is no install, arm or parking step. A dial's V_h is watched, never forwarded; the
dialer's end class is the watch's end record (`fwd_pair`).

Invariants: `OneLiveSession` (L-3), `NoAttachBeforeRead` (H-1: no flow is connected or attached before its request
was read in full — an attached socket's bytes are payload), `NoAdmitWhenClosed` (U-1),
`CurrentGeneration` (ATTR-TOKEN, ATTR-LIVE-CLAIM), `NoCrossLaunchMsg` (ATTR-TOKEN),
`NoCrossLaunchSessionHeld` (ATTR-LIVE-CLAIM), `ClosedIsTerminal` (U-5), `GuestFlowsDoNotOutliveSession`
(DG-5-F), `TypedRefusalChangesNothing` (INB-1; `NotServing`, `Quiesced`, `NoSession`, `Unreachable`), `DialDeadlineAfterGuestReply` and `NoPairedAfterDialEnded`
(INB-1, `GUEST_DIAL_PAIRING_DEADLINE` > `GUEST_INBOUND_CONNECT_TIMEOUT`), `BeaconCurrentLaunch`,
`BeaconNoCrossLaunchReady`, `BeaconNoCrossLaunchHeld` (ATTR-TOKEN / ATTR-LIVE-CLAIM for the beacon),
`BeaconQueueExact` (the FIFO contains exactly the distinct pending beacon IDs),
`GuestSessionOfCurrentLaunch` (D-UP-8: the session the guest holds belongs to the running launch).
Temporal, under the fairness policy below: `SessionConnectionsResolve` (D18a, ATTR-LIVE-CLAIM; every control connection that reaches the host is resolved, and a dead session's loss is processed; checked on instance `sess`: two control connections and two launches, no guest-opened flows and no dial slots, because the property mentions sessions only and the full `core` instance exceeded 900 s in TLC liveness checking; the instance takes its steps from `sessStep`), `BeaconConnectionsResolve` (ADR-0157; the same for beacon connections) and `ActivationAttemptEnds` (ACT-1, below).

**Fairness policy (user ruling 2026-11-30).** A liveness property may assume weak fairness only of actions Overdrive controls: the host's accept / read / loss-processing steps, the shim's own steps, Overdrive's timers and deadlines, the delivery of its own supersession signal. The guest's actions, the VMM's exit, quiescence's start and end, a workload's or an operator's act have no fairness and may never happen. Three properties held only under guest fairness and are retired: `SessionBecomesLive` and `ReadyReleased` (a guest that never connects never gets a session or a READY released) and `GuestHalfEnds` (the guest's teardown of V_g on the host's close is assumption K-A4 plus guest software). The first two are replaced by the host-resolution properties above; their teeth are `owner-flows-hazard-dead-loss-unprocessed` and `owner-flows-hazard-beacon-read-stalls`; the beacon claim hazard (ADR-0157, D-UP-9) now fails `BeaconCurrentLaunch`. The same ruling retired `udp_slots`' `ReleasedSlotBecomesFree` (it needed the guest owner's audit tick and release report), removed `OrphanExit` fairness from `cid_lease`'s `EventuallyPlaced`, and removed the far reader's reads from `fwd_safe`'s fairness (`EveryUnitDelivered` and `StalledPairResumes` are restated on the forwarder's side; `SocketEndYieldsRecord` excepts an end that waits behind a unit a full target holds). `fwd_pair` drops the same fairness (2026-12-01): the far reader, the dialer holder's end read, the writers and the guest owner's handling of `Abort { flow }` (`canGuestAbort`) are out of `sysEnabled`. `EveryUnitDelivered` and `CleanHalfCloseCompletes` are restated to the forwarder's hand-off to the TCP target (`dstEnd == "clean"` for the FIN), with the stall at a full target (`heldAtFullTarget`) as the exception; `EveryEndResolves` and `EndedHalfFlowResolves` except the guest side while `Abort { flow }` is written and unhandled (`guestAbortSent`); `GuestPairEndsAfterOwnerAbort` becomes the safety invariant `OwnerAbortWritesGuestAbort`; `StalledSenderIsBlocked` becomes the safety invariant `StalledSenderBounded`. The hazards keep their properties (`fwd-pair-hazard-shutdown-on-callback-delivery` still violates `EveryUnitDelivered`: the stranded unit is in the vsock with an empty target). Findings: the first checks of `EveryEndResolves` and `EndedHalfFlowResolves` without the exception FAILED: a host half refused `HalfEnded` leaves the guest half unattached with `Abort { flow }` written, and only the guest owner's handling of it ends the guest half. The host never waits for that handling (`dial.rs` `run_dial` returns after `sender.send(ControlMessage::Abort { flow })`, `crates/overdrive-control-plane/src/guest_network/dial.rs:379`, under the 3 s `GUEST_DIAL_PAIRING_DEADLINE`, `:291`), and the guest owner bounds its own unattached flows with `accepted.deadline` / `datagrams.deadline` (`crates/overdrive-init/src/guest_flow/owner.rs:209-210`, set at `:508`, `:802`) and the VM's end. No unbounded wait on the Overdrive side was found; the guest owner's deadline is the guest's timer, so it has no fairness here and `CloseUnattached` stays a fault action under `FMAX`.

### ACT-1: the shim's activation attempt (instance `att`)

`activate_guest_network` (`action_shim/mod.rs`) calls the owner's `activate` after the allocation's Running row. Each loop iteration is one owner call (`Activate`, `ActivatePending`, `ActivateQuiesced`, `ActivateRetiring`, enabled only while `att == "ready"`). `Activated` or the `LeaseRetiring` error ends the attempt; `ControlSessionPending` / `QuiescenceLatched` is retried. The model adds the attempt's state (`att`), the lane's supersession signal (`sup`: ADR-0334 `LaunchSupersession`, a level raised by a stop or restart commit or node shutdown) and the deadline timer (`dlExp`). While an attempt runs it holds the allocation's convergence lane (ADR-0102), so `Teardown` is disabled: a stop, or node shutdown, waits behind it (the stall the defect causes).

After a refusal the shim parks (`attA`, ADR-0380: event-driven) until the owner reports that activation can proceed (`activatable`), the VMM exited, the lane was superseded, or the deadline (the VM boot deadline, measured from the attempt's start) passed. `attNoDeadline` removes the deadline backstop (the hazard). The rejected alternatives live in the ADR only.

`ActivationAttemptEnds`: every attempt ends in `Activated`, a failure with a named cause (`Failed:LeaseRetiring`, `Failed:VmExit`, `Failed:Deadline:Pending`, `Failed:Deadline:Quiesced`) or `Withdrawn`, with fairness only on the shim's steps and the deadline timer. `AttemptEndCauses` (in `Safety`): an attempt ends only for its stated cause.

Critical scenarios, named runs on `flows_att_a_conf` only (`flows_att_a` carries the safety and liveness checks): `ActivationSucceedsWhenTheSessionIsAlreadyLive` (happy path), `ActivationActivatesWhenTheSessionOpensWithinTheBound`, `ActivationActivatesWhenQuiescenceLiftsWithinTheBound` (quiescence latched, lifted before the deadline), `ActivationReparksWhenTheSessionIsLostBeforeActivate` (the session goes live, the shim wakes, the session is lost before `activate` succeeds, the shim re-parks without spinning and the attempt ends at the deadline), `ActivationEndsWhenTheGuestNeverOpensItsSession` (deadline while pending), `ActivationEndsWhenQuiescenceIsNeverLifted` (deadline while quiesced), `ParkedActivationEndsWhenTheVmmExits`, `ActivationIsWithdrawnWhenTheLaunchIsSuperseded` and `ParkedActivationIsWithdrawnWhenTheLaunchIsSuperseded` (two supersession observation points: before parking, while parked; the stop's teardown then runs), `LateReadinessAfterTheAttemptEndsIsIgnored` (the attempt ended at the deadline, the session becomes live afterwards: no wake, no activation, the end value stays). The shim's driver pins these ten runs.

Projection (S-2): the in-flight phases (`ready`, `parkedP`, `parkedQ`) are the shim's internal steps of one future; the spec defines `attView` (`running` while `attInProgress`, else `att`) and the driver compares `att` only through it. The driver compares only `attView`, `alloc`, `sessLive` and `quiesced`. `sup` and `vmUp` are model-only inputs: the driver itself applies the `Supersede` and VMM-exit stimuli and does not project them back, because a variable the driver injected would compare the model with itself. Its values map onto the shim's outcome as: `none` (not begun), `running` (the future pending), `Activated` = `Ok(ActivationOutcome::Activated)`, `Withdrawn` = `Ok(ActivationOutcome::Withdrawn)`, `Failed:LeaseRetiring` = `Err(ShimError::GuestNetwork)`, `Failed:Deadline:Pending` / `Failed:Deadline:Quiesced` / `Failed:VmExit` = `Err(ShimError::GuestActivation(DeadlineWhilePending | DeadlineWhileQuiesced | VmmExited))`. `ActivationOutcome::FailStopped` has no model value: it is the end of the EXEC-claim wait (`claim_release` returning `None`), which the model keeps outside the protocol (D2, ACT-A5); the driver never reaches it. `dlExp` is model-only. `activatable` is stated for a Provisioned CID only; the delta's contract also resolves for Active, Retiring and absent CIDs (unreachable in the model because `Teardown` is disabled while an attempt runs; a superset in production).

Hazard (one decision, ADR-0380, one hazard): `owner-flows-hazard-att-a-without-deadline` (violated: a hung guest with the VMM up parks the shim forever). The VMM-exit and supersession wakes are not given hazards of their own: they are parts of the one decision, and `AttemptEndCauses` (Safety) plus the named runs pin them.

## `fwd_pair`: the in-kernel forwarder (EVMOD)

One guest flow end to end. Two sides, `g` and `h`, each with one forwarder context (`ctx`: open / released / gone;
`gen`: the number of the host owner's current context, 1 after the `Forwarder` recovery; `oldCtx`: the state of the
context it replaced) and at most one pair or watch (`pr`: `{ph, rec, out, cause, errno, byRel, closed, nrec, cgen}`, `cgen`
the context it was attached in; `ph` `refused` when the attach returned `HalfEnded`; `errno` the `SocketError` errno
of a TCP reset; `byRel`: ended with no record — by its context's release, by the owner's close of a flow it never
attached, or by a refused attach). Two directions, `gh` (written at
the guest's far end, read at the host's) and `hg`. Per direction (`dir`): the writer (`wr`, `wfin`), the queues `q0`
(the source TCP socket's receive queue, window `W` = 1), `q1` (the vsock: units sent and not consumed by the peer
forwarder, credit `C` = 1; in datagram mode frame items, credit `CD` = 3), `q2` (the target TCP socket toward the
reader, `W` = 1), the forwarder memory `h0` / `h1` (hazard only), the ends `srcEnd` / `srcShut` (at the source side's
pair) and `dstEnd` / `dstShut` (at the target side's pair), the reader (`got`, `eof`, `rst`, `shutRd`) and the ghosts
`loss` (the stream was cut before its writer's FIN) and `lost`. Per side's vsock half (`vs`): `ps` (peer_shutdown),
`sent` (the flags this side sent), `err` (the device release's sk_err), `cls` (the class the callback recorded), and
`sshut` (`ownShut`: this side's `sk_shutdown & SEND_SHUTDOWN`, read by the callback under the socket lock and set in
the step that sends the SHUTDOWN, CLEAN-FULL-END), `st` (`vsSt`: `est`, or `closing` once a packet left
`peer_shutdown == SHUTDOWN_MASK` with the receive queue empty — an RST, or a 0x3 with nothing queued), and
the ghosts `misc` (a transition classified otherwise than the table gives with the socket's true send state),
`tcls` (the class of the transition by the EVMOD-END table), `ucls` (the class the forwarder acted on),
`att` (an end was present when the callbacks were installed), `clsAt` / `ncls` (where, and how many times, the end of
the incoming direction was classified) and `snap` (the state a non-atomic attach read; hazard only).
`ctl`: per direction, the SHUTDOWN / RST packets in flight. `tcpErr`: a TCP half's pending reset error (`0`,
`ECONNRESET`, `EPIPE`); `terr`: a UDP half's error. `attRes` (`none` / `ok` / `halfEnded`) and `attEnded` (the
owner's `forwarder_attach_ended` count): the attach result each owner received. `strmAbort` (the dial's stream was
ended by the host owner), `hres` (the outcome the `GuestStream` reported: `HalfClose`, `GuestAbort`, `OwnerAbort`) and
`guestAbortSent` (an `Abort { flow }` written and not yet taken; model-only). `ep`: the far end of each
side (the guest application, the far peer, the dialer). `dg`: the datagram-mode state. `gh`: ghosts and the fault
budget. Modes (`mode`): `stream` (a TcpConnect: both pairs), `watch` (a dial: the guest's TcpAccept pair and the host's
watched V_h, read and written by the dialer directly) and `dgram` (a datagram association: UDP halves, frames).

A forwarder run moves one unit: it peeks the source, sends if the target has room, and consumes only what the target
accepted (one atomic step). A packet's processing (`VCtl`) is the receiving side's `sk_state_change`: it classifies
the transition (S newly set without R → clean; S with R → abort; R newly set while this side still sends → abort; R
newly set after this side shut its send → none; after the pair's end → none) and, for a clean end, the target is shut
only once the vsock queue is empty (`HopEnd1`). A TCP source's FIN is end-of-stream after its queue (`HopEnd0`), and a
TCP reset is one action, `TcpRst(s, after_fin)` (T-1): it sets the half's `tcpErr` (`EPIPE` when the half is in
`CLOSE_WAIT` — it received its peer's FIN and the forwarder has not sent its own — else `ECONNRESET`; `tcp_reset`,
`net/ipv4/tcp_input.c:4918-4930 @ v7.0`) and runs its `sk_error_report` in the same step, which aborts a live pair
`SocketError { side, errno }` — also after a FIN read as end-of-stream; a pair whose directions both ended is
complete and ignores it. A vsock end-of-stream whose class was recorded neither at attach nor by a callback aborts
the pair and counts `unclassified_eof` (`UnclassifiedEof`; never enabled under the design's rules). Owners: `Attach`
(host first, guest on `Paired`, never after the host's attach was refused; the callbacks are installed and the half's
state read in one step — the locked section of the delta's "Attach order" — and an end present then is classified
there, once, with this side's send open: {S} only clean, any R abort; the attach-time run forwards what is queued.
EVMOD-ATTACH-END, T-3 / T-4: attach accepts a TCP half in `ESTABLISHED` or `CLOSE_WAIT` and a vsock half in
`ESTABLISHED` with any peer bits; it refuses an ended half — `tcpErr` set, the vsock's `err` (the sweep) or `st =
closing` — with `HalfEnded`: no pair, no record; in the same step the owner ends the flow by its pre-`Paired` close,
the TCP half with `SO_LINGER{1,0}` and the vsock half ({S, R}), the host also writing `Abort { flow }` while the
session is live, and `attEnded` rises by one), `GuestAbort` (the guest owner takes `Abort { flow }`: it aborts the
flow's pair, or closes the flow it has not attached, in every mode), `CloseUnattached` (the guest owner
closes a flow it has not attached — a pending intake child that reset, the pairing deadline, session loss — with
`SO_LINGER{1,0}` on the TCP half, D20, and {S, R} on V_g; no record), `Abort` (Detached; for a non-watch pair on
side h the owner queues the record and closes its owned descriptors in the same step (`closed`, vsock {S,R}); on side
g only the abort applies (the guest owner's close is a separate dispatch after the record is read,
`hold_close_until_end`, CONFALIGN-3), as in `GuestAbort`'s live branch; in watch mode the
pre-handoff `strmHeld = false` branch cancels the pending dial and closes owner-held V_h, while the held-stream
branch is WATCH-ABORT / EVMOD-STREAM-ABORT: record queued, callbacks restored, module reference dropped, V_h
untouched, `strmAbort` set so every later stream call returns `ConnectionAborted`; both write `Abort { flow }`
while the session is live), `CtxRelease` (the owner's death, or the close of
the old context in the recovery: attached pairs and watches abort with no record, a watched V_h is shut
`SHUT_RDWR`; a flow not yet attached is closed
by the owner's descriptors with `SO_LINGER{1,0}`, D20), `Reopen` (the host's `Forwarder` recovery opens a new context
after the old one was closed; at most once per trace; a record queued in the old context is never read), `TakeEnd`
(first records the existing end as read; for a holder-free host
watch with an alive dialer, that same dispatch idempotently closes owner-held
V_h and records the existing pending-dial guest Abort only when cleanup was
newly required while the VM is live; held streams and dead endpoints keep the
no-close result),
`OwnerClose` (the vsock close's {S, R}; in datagram mode the guest owner holds no V_g after `attach_slot`: the kernel pair owns it and shuts it {S, R} when the slot pair ends (completion, abort, peer abort, release), so `OwnerClose(g)` only discards the slot queue and sets `closed`; CONFALIGN-5). Environment:
`Write`, `Fin`, `Read`, `HolderEnd(k)` (the holder's end observation on V_h, F11 corrected: `eof` (a read of 0) or
`err` (a read error), in the kernel's precedence (F11): a V_h that left `ESTABLISHED` (`st == "closing"`) reads `eof`
while `SOCK_DONE` is set (`done`) and `err` (`ENOTCONN`) once a local shutdown cleared it; else a V_h whose own receive
side is shut (the release's `SHUT_RDWR`) reads `eof` at once, queued bytes or `sk_err` or not; else, with the queue empty,
`err` (`ECONNRESET`) after the orphan sweep and `eof` after a guest SHUTDOWN — and before the sweep's
`sk_error_report` (`FwdErr`) has run, because `VmmExit` and `FwdErr` are two steps), `ReadEof` (for the dialer: the
`GuestStream`'s reported end, `hres` — enabled only while `strmHeld`; `OwnerAbort` at once when the owner ended the stream (its abort or its
context's release); else a watch record only after the owner read it, `HalfClose` or `GuestAbort`; a queued or absent record waits;
EVMOD-STREAM-END), `ShutRd`, `TcpRst`, `HolderDrop` (T-6: with `strmHeld`, drop the actual stream, abort a live
watch and close V_h, clearing `strmHeld` and `strmAbort`; before handoff, cancel a still-live pending dial and close
owner-held V_h without a stream-drop ghost; with neither holder nor live watch the action is disabled), `VmmExit`,
`TrailingRst`, `SendDg`, `DRead`, `UdpBlock` / `UdpUnblock` (the target UDP socket's send would block), `UdpErr`,
`DgHalfClose` (a peer outside the design ends a datagram vsock's direction with a 0x2: the stimulus for EV-DGRAM D1,
F12), and (hazard only) `DropRecord`, `AttachRead` / `AttachHook` (checkThenHook), `WatchRecord`
(a `conf_step` variant no step produces). The orphan sweep's two steps (T-9) are `VmmExit` (the state
becomes readable: `swp` holds while the watch is live with `vs(h).err`) and `FwdErr(h)` (its `sk_error_report`). The watch's callbacks (`VCtl`, `FwdErr` on V_h) queue the
record and then call the original callback in one step (EVMOD-STREAM-END, EV-END change 3; ghost `woken`). In datagram mode a clean end
of the incoming direction completes the pair once the vsock queue is empty, and a head frame left incomplete when the
peer ended its direction aborts the pair `FrameInvalid` at the next run (`Hop1`, EV-DGRAM D1).

`UdpBlock(d)` and `UdpUnblock(d)` describe the send state of the
association-owned target UDP socket at `dstOf(d)`, not an independent far
reader after that local socket is gone. They therefore share
`ownsUdpSocket(cur, dstOf(d))` with the association ownership meaning used by
`UdpErr`: pre-attach and live sockets remain eligible; ended, refused, gone,
closed or released ownership does not. The guest's resident slot after an
association ends is disconnected and is eligible again only after a later
association owns it.

`SendDg(d, sz)` likewise requires `ownsUdpSocket(cur, srcOf(d))`: it is a
source application/destination datagram queued on that association's owned
source UDP socket, not a freestanding external send that remains queued after
the local socket disappeared. `srcOf`, rather than the block actions'
`dstOf`, is load-bearing. Sizes (empty included), per-direction send bounds,
source-side liveness and queue-full drop accounting remain unchanged.

Watch mode represents the existing dial-future → `GuestStream` ownership cut
directly with `strmHeld`. `InitWith("watch")` starts false. A successful guest
`Attach("g")` sets it only when the host watch was live and the real dial
future returned a stream; a refused attach or late `Paired` after host
cancellation leaves it false. Dialer `Write`/`Fin`/`Read`, `HolderEnd` and
`ReadEof` require it. `GuestAbort("g")` instead follows the actual guest pair:
it aborts a live pair even without a host stream and discards the message for
watch-mode unattached, ended or refused state, always clearing the message.
When `Attach("g")` refuses an ended guest half while the host watch is live,
the same action carries the dial's existing `Refused(ECONNREFUSED)` cleanup:
the watch ends with one queued `Detached` record, owner-held V_h closes, the
dial holds no stream, and no reciprocal guest `Abort` is sent.
Recovery marks an already-ended watch as owner-aborted only while its stream
is still held. With no held stream, it preserves the watch's terminal record
and, while the dialer endpoint remains alive, idempotently closes owner-held
V_h; it adds the existing pending-dial guest Abort only when that close was
still pending and the VM is live. A completed holder drop leaves the endpoint
dead and therefore preserves its already-reported `hres`. No new action or
phase represents the handoff.

Invariants (`Safety`): `DeliveredIsInOrderPrefix`, `UnitsConserved`, `ConsumeOnlyAfterAccept`, `QueuesWithinBounds`,
`NoEarlyShutdown` (ADR-0183), `AbortNeverCleanEof` and `NoEofOnPeerLoss` (R2-END), `ClassFixedAtTransition`
(EVMOD-END), `OneEndRecordPerPair` and `ReleasedContextHoldsNoPair` (EVMOD-CTL; a live pair belongs to its owner's
current, open context), `NoForwardAfterEnd`, `NoPairOfReleasedContextForwards` and `OneContextPerOwner` (the
recovery's order: no pair of a replaced context forwards; never two open contexts), `AttachTimeEndClassifiedOnce`
(EVMOD-PAIR, U-EV-2: an end present when the callbacks were installed is classified exactly once, at attach; no end
is classified twice), `NoUnclassifiedEof` (the `unclassified_eof` alarm never fires), `ResetNeverEndsClean` (a pair
whose TCP half was reset while the pair was open never completes, whatever its `recvmsg` returned) and
`NoHolderReadAfterWatchAbort` (U-EV-3: the holder of a watch its owner aborted reads no further byte),
`HolderOutcomeFromWatch` (EVMOD-STREAM-END, F11, T-5: the `GuestStream`'s reported end is `OwnerAbort` iff the owner ended
the watch, else the class of the watch's owner-read record, whatever the holder's read returned — judged when the stream reports
it, ghost `gh.hresCls`, because a later owner end of the recovery leaves the reported end as it was, U-R1),
`RecoveryEndsHeldStream` (EVMOD-CTL recovery step 1, U-R1: after the `Forwarder` recovery's close no `strmHeld`
stream is left un-ended by its owner), `WatchRecordBeforeWake` (EVMOD-STREAM-END, EV-END
change 3: a holder woken by a watch's end finds the record queued), `TcpResetEndsPair`
(T-1: no pair is live once its TCP half's reset was reported), `ResetErrnoMatchesState` (T-1: `EPIPE` iff the reset
half was in `CLOSE_WAIT`), `AbortOnlyAfterFault` (T-3, T-8: a pair or flow ends aborted only after a fault or abort
action), `RefusedAttachLeavesNoPair` and `EndedHalfNeverEndsClean` (T-4: a `HalfEnded` attach creates no pair and no
record, and no far end of the flow reads end-of-stream after it), `WatchAbortLeavesHolderSocket` (T-5:
holder-owned V_h is unchanged and `strmAbort` implies `strmHeld`),
`NoLiveWatchAfterDrop` (T-6), `OwnShutBeforeShutdownSent` (T-8) and `CtxGoneIffVmDown` (`ctx(g) = gone`
exactly when the VM is down, so the init conformance driver treats `ctx(g) = gone` as determined by the `VmmExit`
stimulus it applied and never projects it; its non-vacuity witness is `fwd-pair-dgram-witness-vmm-exit` on `pair_dgram`: no named run
exits the VMM in datagram mode); `ClassFixedAtTransition` also requires that no
transition is classified otherwise than with the socket's true send state (CLEAN-FULL-END). Datagram mode
(`DgramSafety`): `DatagramsOnceInOrder` (empties included), `FrameNeverSplitAcrossDatagrams`, `DropsOnlyAtSourceQueue`
(a datagram is dropped only at a UDP receive queue — the source socket's when it is full or discarded at a slot
release, or the far receiver's when it is full, as for any UDP socket — never in the forwarder or the vsock), with
`QueuesWithinBounds`, `OneEndRecordPerPair`, `ReleasedContextHoldsNoPair`, `NoForwardAfterEnd`,
`NoPairOfReleasedContextForwards`, `OneContextPerOwner`, `AttachTimeEndClassifiedOnce`, `AbortOnlyAfterFault`,
`RefusedAttachLeavesNoPair`, `OwnShutBeforeShutdownSent`, `CtxGoneIffVmDown`, `IncompleteFrameAtEndAborts`
(EV-DGRAM D1: a live pair whose vsock peer ended its direction with the head frame incomplete is aborted
`FrameInvalid` by its next run, or by `FwdErr` when an error is pending; it is the rule's state form, and its teeth
in time are `EveryEndResolves` on `dlive`). Temporal (instance
`live`; `StalledSenderBounded` on `stall`; `EveryEndResolves` also on `dlive`, where a datagram pair whose peer
ended its direction is due to end), with fairness only of the forwarder's and the owners' own steps (below):
`EveryUnitDelivered` (a unit written is handed to its TCP target by the forwarder, unless the flow is cut or stalled or
the unit waits at the vsock behind a full target, which drains only when the far reader reads: `heldAtFullTarget`),
`EveryEndResolves` (every pair ends after both clean ends or at an abort and its owner reads the record, unless a reader
stalls, a unit waits behind a full target, or, for the guest side, the host's `Abort { flow }` is written and the guest
owner has yet to handle it), `CleanHalfCloseCompletes` (a writer's FIN is forwarded to its target as a FIN: `dstEnd`),
`EndedHalfFlowResolves` (T-4, on `live`: a refused flow is closed at the host owner and the guest owner is told),
and, on the watch liveness instance `wlive` (1 unit `gh`, none `hg`), `GuestPairEndsAfterHolderDrop` (T-6). Two
properties are safety invariants: `StalledSenderBounded` (a writer ahead of its stopped reader by more than the pipeline
holds, `2W + C`, is blocked: the bounded-buffer form of the retired `StalledSenderIsBlocked`, whose `fairWrite` premise
made the writer fair) and `OwnerAbortWritesGuestAbort` (T-5, on `wlive`: the owner's abort of a held stream writes
`Abort { flow }` in its own step while the session is live; replaces `GuestPairEndsAfterOwnerAbort`, which needed the
guest owner's handling of that message).

Fairness is stated as the state formula `eventually(always(not(sysEnabled)))`, where `sysEnabled` is the disjunction
of the guard predicates the system actions are built on (`canAttach`, `canHop0S`, …). It covers the owners' attach and
record reads and every forwarder run and callback; it does NOT cover the far reader's reads, the dialer holder's end
read, the writers, a reader's choice to stop, or the guest owner's handling of `Abort { flow }` (user ruling 2026-11-30,
`.claude/rules/design.md` § "Fairness only on Overdrive's own actions"). The guest forwarder's callbacks stay in the
fairness: they run whenever the guest kernel runs, and the VM's end (`VmmExit`, an environment fault) bounds them.
The guest owner's attach and record read are also still counted as the owner's own steps (open point in the findings). Every action of these
instances can occur only finitely often, so every behaviour ends in stuttering, and weak fairness of each system
action is then equivalent to that formula; stated through `weakFair`, TLC's liveness mode evaluated the enabledness of
every action in every state at about 1,000 states a minute.

Host-side projection pins (D-3 to D-5), as modelled: the host owner reads an end record and
closes the flow's descriptors in one dispatch, so `TakeEnd(h)` carries `OwnerClose`'s effect outside watch mode and
`OwnerClose` is the guest's own dispatch only (D-4); a `CtxRelease(h)` that finds the host pair or watch live is the
host owner's death and is final — no `Reopen(h)` follows it (ghost `gh.hostDead`, run `HostOwnerDeathIsFinal`) —
while one that finds none live is the `Forwarder` recovery's close, after its step 1 closed the descriptors of a host
flow whose record is queued and unread (the record stays queued in the released context and is never read) (D-5).
The final-death run factors `Reopen`'s exact guard as `canReopen` and asserts
it false in the terminal state, avoiding quint-connect's empty terminal state
for `.fail()` without changing the action or the run's state sequence.
D-3 needs no model change: `strmAbort` is set only by the owner's abort of the stream; the dial-entry lifetime rule
is the projection.

## `fwd_safe`: the forwarder's late-callback rules at their lock and RCU boundaries

`fwd_pair` runs every callback, forwarder run and owner call as one atomic step, which is sound for delivery,
classification and records but cannot show a late callback, a freed pair or a lost wakeup. `fwd_safe` splits the
actors at the points where another actor can enter, for one pair (or one watch) and one forwarded direction:

- a callback invocation is four steps: the kernel reaches the call site (`Write` = vsock enqueue + `sk_data_ready`
  under `lock_sock`, `PeerFin` = a 0x2 + `sk_state_change` under `lock_sock`, `TcpRx` = TCP input calling the
  target's `sk_data_ready` override, `SwReport` = the sweep's `sk_error_report`); `Dispatch`
  (the callback pointer read); `Load` (`rcu_read_lock` + `smp_load_acquire(sk_user_data)`, rule 1); `Use` (the pair
  found: note the direction, queue the work; a watch queues its record first) or `Fallback` (NULL: call the
  socket's current callback, rule 2);
- the write-space trigger: `sk_write_space` is never overridden. `Read` (the far reader frees target space
  while `SOCK_NOSPACE` is set) starts a wake through the socket's own `sk_write_space` (`ws` = `called`);
  `WsEnter` takes the wait-queue head's lock `wqlk(t)` and enters the forwarder's wait-queue entry (`wqe`) if it is
  on the queue (`ws` = `entry`); `WsLeave` runs it (a touch of the pair, `queue_work`) and drops the
  lock. The end removes the entry (`wt`, `remove_wait_queue` under `lock_sock(t)`) before `t`'s restore and clear
  and before the free work is queued; `wt` waits while a wake holds `wqlk(t)`. Only `t`'s entry is modelled
  (the source's write-space wake belongs to the other direction, which runs the same code);
- the orphan sweep runs with no socket lock inside one hold of `vsock_table_lock` (`drivers/vhost/vsock.c:746-750`,
  `net/vmw_vsock/af_vsock.c:458`, `:471 @ v7.0`): its two visible stores `SwState` (`peer_shutdown`) and `SwErr`
  (`sk_err`) in either order (no barrier), then `SwReport` (`sk_error_report`), then `SwUnlock`, interleaving with the
  forwarder's run; EVMOD-SWEEP: a run that reads an end (end-of-stream or an error) with no recorded class waits in
  `WEnd` → `WRecheck` for `vsock_table_lock` and acts on the class recorded by then (`SocketError` from the sweep's
  override);
- the work item (`WStart` clears PENDING before the function, `WMove` / `WBlock` / `WDrained` / `WEnd`, `WRet`); the
  end in the pair's own work item restores then clears per half (`rs`, `us`, then `wt` the write-space entry's
  removal, `rt`, `ut`: separate steps), removes the
  id and queues the record in one section (`idrec`), queues the free with `queue_rcu_work` (`free`);
- the free: `RcuGp` (every reader inside at queue time has left), `FreeCancel` (`cancel_work_sync`: disable, drop
  PENDING), `FreeFlush` (wait for the running item), `FreeDone` (kfree);
- control calls by id under the record-queue lock: `CtlAbort` (`OVD_FWD_ABORT`, and `OVD_FWD_ABORT_ALL`, which acts
  on each id as `ABORT` does), `CtlState` (`PAIR_STATE`), the context's release `CtxRel`, the owner's `TakeEnd`;
  alternative (d) (the `ctlQueueOutsideRcu` hazard) as `CtlLookup` / `CtlUnlock` / `CtlQueue`. Attach is not
  modelled: it holds `lock_sock`, `sk_callback_lock` and `vsock_table_lock`, which exclude every callback of the half
  (F9).

Not modelled: the module's unload and the lifetime of its text — the module
references, `delete_module`, `module_exit`'s drain, a ULP's saved copy of an override, the classes of the callers that
reach an override and rule 5's removal under `lock_sock(s)`. The appliance image has `CONFIG_MODULE_UNLOAD` off
(ADR-0068 § 7), so the unload is a dev-host concern checked by the module suite (EVMOD-LIFE, ADR-0198), not a protocol
state. The rules modelled are rules 1-4 of EVMOD-SAFE and the write-space entry's removal.

Invariants (`Safety`): `NoTouchAfterFree` (no override, run, control call or `queue_work` touches freed state),
`NoOverrideCallsItself`, `OneEndRecord`, `RecordAtIdRemoval` (no lost record: the id leaves only with
its record, none at release), `OneFree`, `FreeAfterWorkCompletes`, `FreeAfterReaders`, `NoIdNamesFreedState`,
`CleanEndOnlyAfterPeerFin`, `NoUnclassifiedEnd` (the `unclassified_eof` alarm never fires, including for a run that
reads the half inside the orphan sweep's stores: EVMOD-SWEEP's `vsock_table_lock` re-check, F-S1).
Temporal, under weak fairness of every system step (not of the far reader's reads, the vsock peer's writes, the
sweep's start, the control calls' start or the release; user ruling 2026-11-30), stated as `eventually(always(not(sysEnabled)))`:
`EveryUnitDelivered` (a unit queued at the source is handed to the target unless the target was found full),
`StalledPairResumes` (once the reader reads from a full target the write-space wake runs the pair and it hands the unit on),
`EndProducesRecord`, `SocketEndYieldsRecord` (the peer's 0x2 or the sweep eventually yields the record, unless the end waits
behind a unit a full target holds),
`RequestedAbortEnds`, `EndedStateFreed`. Each rule's hazard is in § Hazards; the wakeup hazards drop
the write-space wait-queue entry, `sk_data_ready` or `sk_error_report` and show the deadlock (the pair stalls, or
the end never yields its record, for ever).

## `flow_quota`: the per-allocation quota counts half-closed flows

The dial's `Capacity` outcome is modelled here (the allocation quota), not in `owner_flows`, which does not check capacity.

Three allocations, quota 1, two node flow places (node capacity below the sum of the quotas: the model assumes no
relation). A place is free / active / half (one direction half-closed, the pair still forwarding) / ended (the pair's
end record queued, not yet read). State: `slot` (`{own, st, fwd}`), ghosts `g` (`refusedUnder`, `clash`, `refused`,
`otherAdmitted`). Actions: `Admit`, `Refuse` (the typed capacity outcome, no state change), `HalfClose`, `Complete`
(absent for a reader that never reads), `Abort`, `ReadEnd` (the host owner reads the end record and releases the place:
EVMOD-AB). Invariants: `QuotaBound`, `QuotaRefusalOnlyAtOwnQuota`, `DrainingFlowHoldsItsSlot` (a pair that still
forwards — a half-closed one included — holds its place until its end record is read; ADR-0147, EVMOD-AB).
Property: a half-closed flow holds its quota place exactly like an open flow; a guest withholding reads holds at
most its own quota. M-1: the end records are queued in the order the pairs ended (`endq`) and `ReadEnd(s)` reads the
record of place `s` only at the head of the queue, as production `take_end` does. The disabled out-of-order witness
factors that exact guard as `canReadEnd` and asserts it false, avoiding quint-connect's empty terminal state for
`.fail()` without changing the action, state sequence or refusal outcome. No node-capacity assumption. If the user keeps SLOT-RELEASE instead of EVMOD-AB, the release
waits for the vsock peer's release and a hazard `release-at-host-end` is added (feature delta, change list).

## `cid_lease`: CID lease, reclamation, guest reset

Offsets, workloads, the kernel's vhost-vsock holder table `dev` (free / an allocation's VMM / an orphan of the
previous process), `lease`, `cursor`, `al` (placement), `att` (the reconciler's restart count of the workload's current
allocation, `WorkloadLifecycleView::restart_counts`, persisted), `up` / `reclaimed` / `bootLeft` (serve process), `conf_step`.
Each workload's `al` carries its placement lease (`off`) and at most one predecessor lease (`pred`, state `pst`:
`held` / `retiring` / `none`). Actions:
`Assign`, `AssignRefused`, `Launch`, `Stop`, `VmmCrash`, `GuestReset`, `Finalize`, `Release`, `Redeploy`, `Crash`,
`Restart`, `Reclaim(s)` (D-UP-19:
one `vm_reclamation_boot::converge` call kills every orphan in one step; the order it kills them in is not
modelled, since no invariant depends on it; enabled whenever boot runs, never waiting on an orphan; `s` is the set of
orphans whose kill leaves the scope busy, decision 14, below), `OrphanExit` (an orphan that exits by itself, which also covers one
killed before a later crash, and a stuck orphan's exit), `StopUnreaped`, `Reap`, `RemoveScope`, `LateRelease` (decisions 12, 14, 16 and N-1, below). Invariants: `CidUnique` (ADR-0156; every placement and predecessor lease),
`NoLaunchClash` (CID-NOCLAIM), `LeaseOutlivesVmm`
(release-last, ADR-0133), `AssignAfterReclaim` (NO-SURVIVE), `GuestResetEndsVmm` (RESET-EXIT),
`StoppedWorkloadNotPlaced` (the T-5 ruling: a stopped workload is not placed again until it is redeployed, across a
serve crash included, because the stop intent is persisted), `ExhaustsOnlyAtCeiling` (RESTART-SSOT: a workload is
finalised failed only once its restart count reached the ceiling), `ExhaustsOnlyOnACrashClassFailure` (RESTART-SSOT:
an exhausted workload's last ending, ghost `g.lastEnd`, is a crash-class failure, never a reclamation or a
`Redeploy`), `FailedHoldsNoLease` (DR6-CLOSE, item 7.5: a `failed` workload holds no lease) and `NoUntrackedLease`
(DR6-CLOSE: every leased offset is its holder's placement lease `off` or predecessor lease `pred`; an untracked lease
is a leaked CID), all in `Safety`. Temporal: `EventuallyPlaced`. `wait` / `done` are the
node's persisted placement intent as the placement owner reads it (T-5, DR2-CLOSE): the
conformance composition runs `WorkloadLifecycle` through the production convergence tick and the real `submit` /
`stop` / `restart` handlers, so `Assign` is a tick that places a `wait` workload, `Launch` / `Release` are the held
provisioner `provision` / `teardown` boundaries of one dispatch, `Stop` is the stop handler then a tick, `Redeploy` is
the restart handler, and `wait` / `done` / `retry` come from the reconciler's `hydrate_desired` and
`restart_status_for_alloc` (QPROJ-2W). `Crash` keeps a workload stopped and not yet released `done`.

An unreaped VMM's lease (decision 12, RB-1 item 11; ADR-0348, the ADR-0156 amendment). A VMM killed and not reaped when
`VMM_REAP_BOUND` elapsed (`VmTermination::KilledNotReaped`) keeps its cgroup scope, its vhost-vsock device and so its CID,
so the shim releases a lease only once the allocation's scope is absent. `StopUnreaped(a)` is the stop of a running
allocation with that outcome: the stop completes (the workload is `done`) while the device stays held by `a` and the lease
stays held, recorded in the model-level map `late` (offset to the workload; a workload can accumulate several, so it is
not a per-workload field). `Reap(o)` is the process's reap, which frees its device and does not remove the scope.

The queued late-holder reclaim. Every tick of a workload appends `ReclaimAllocationNetwork` for each of its Failed / Terminated
allocations that still holds a lease, after the tick's own action(s) (`reclaimable_allocations` / `append_reclaim_actions`,
`workload_lifecycle.rs:424-488`). The action-shim dispatches a tick's actions in order (`action_shim/mod.rs:1081-1117`), so the
tick's own action runs to completion first, parking at its own boundaries: the provision (`Assign`, until `Launch`), the placement
lease's teardown (`Stop`, `AssignRefused`, `Finalize`; returned by `Release`) and a predecessor's teardown (returned by `Release`).
Only then does the queued reclaim run, and `reclaim_guest_network` (`action_shim/mod.rs:1431-1466`) reads the scope at that time
(`teardown_guest_network`, `action_shim/mod.rs:1399-1429`): absent releases the lease, present keeps it Retiring. The model has one
shared definition, `afterReclaim(a, x2, m)`: it clears every `late` entry of workload `a` whose scope is absent (`freedBy`) from
the lease, `late` and `recorded` maps, in the step whose post-state record `x2` of `a` is not `parked` (`leased`, `retiring`, or a
predecessor teardown `pst` retiring). The steps that free are `StopUnreaped` (its own action has no boundary), `Finalize` without a
lease, `Launch` when the start leaves no teardown to pass, and `Release` when it returns the last held teardown; every other tick
step parks first. The late holders of `a` cannot change between the tick and that step, so no queue state is kept. `Redeploy`,
`LateRelease` and `RemoveScope` are not ticks of the workload; the hazard-only `AssignPick` / `AssignTake` queue nothing.
Skip rules (`workload_lifecycle.rs:424-456`): the reclaim skips an allocation named by the tick's own Start / Restart / Stop /
FinalizeFailed, one already reclaimed in the tick, and the pending-restart owner (`:401-420`). Every `late` entry is a Terminated
row of the workload holding a lease (a stopped-unreaped VMM, or a boot reservation, whose Pending row `close_lost_launches` ended
Terminated before boot reclamation returned, `vm_reclamation_boot.rs:85`, `:240-254`); the tick's own actions never name such a
row, and as the pending-restart owner its holder is released by the restart dispatch's own predecessor cleanup, modelled at
`Launch`. So no skip rule applies where `afterReclaim` frees. Hazard `releaseBeforeOwnBoundary`: the reclaim runs at the tick,
before the tick's own boundary, so `Stop` frees a late holder whose scope is already absent; the named run
`StopTickWithAnAbsentScopeLateHolderReleasesItOnlyWhenTheOwnTeardownReturns` pins the release to the returned teardown and is
violated. The model has no time: the retry backoff (`reclaim_emitted_at`, `workload_lifecycle.rs:459-488`) is assumption
Q-BACKOFF, below.

The scope (decisions 16 and N-1; ADR-0349, ADR-0351). `scope` (per offset) is present from a kill that did not reap
(`StopUnreaped`, or a boot kill that left a busy scope) and is removed only by `RemoveScope`, one step of the node-wide
`VmReclamation` pass: `plan_reclamation` (`vm_reclamation.rs:153-193`) emits `DiscardStrandedArtifacts` for every unsupervised
allocation with an observed scope, the executor kills each scope (`action_shim/reclamation.rs:407-436`) and `kill_scope`
(`overdrive-host/src/vm_host_state.rs:223-247`) removes it only after `populated 0`, else the scope stays and the call returns
`ResourceBusy`. The step removes every scope whose device is free (`dev == 0`) and keeps every populated one; it carries no offset. `LateRelease(o)` and the release at an ordinary stop read the
scope's absence (`canLateRelease`: `late(o) != 0` and the scope absent; `canRelease` keeps its device guard beside the scope
guard, equivalent for an ordinary stop because `scope` is false there). K-C7, restated: a workload scope is removed only
after `cgroup.events` reports `populated 0` for it, so the scope's absence implies the device is released; the running
kernel removes a scope under a live stuck task when `rmdir` is issued without that wait (spike `findings-cgroup-events.md`)
and the model never does. K-C8 is new: a VMM holds its device only while its process is a member of its scope, because it
is born inside it (ADR-0352, `clone3` with `CLONE_INTO_CGROUP`); no model action distinguishes that from the write form, so
it is an assumption. Hazard `removeScopeWhilePopulated` (one hazard for decisions 16 and N-1): the pass loses its `populated 0` wait,
it removes every scope, under the stuck task, and `LateRelease` frees the lease while the VMM still holds the device;
`LeaseOutlivesVmm` is violated.

Boot reserves a stuck VM's offset (decision 14; ADR-0350). `Reclaim(s)` is no longer blocked by an unreaped orphan: it kills
every orphan, and for each orphan in `s` (the kill left the scope busy: a stuck exit, or a launch parked in guest boot; the
orphans stuck before the crash, ghost `g.unreapedOrphans`, are always in `s`) it keeps the device (-2) and the scope and puts
the offset in the existing `late` map as a Retiring lease for the allocation `recorded` for that offset, before the first
`assign`. `Assign` already skips it (the lease), `LateRelease` already frees it once the scope is absent (after `OrphanExit`
and `RemoveScope`), and `CidUnique` and `NoUntrackedLease` already range over `late`; there is no `reserved` set and no
release action. `AssignAfterReclaim` excludes a `late` lease on an orphan's offset (the reservation is the one lease allowed
there). Hazard `assignBeforeReclaim` is the one for this decision. On the `five` instance no orphan is stuck (decision 15).

The record precedes the VMM (decision N-2; ADR-0353). `recorded` (offset to allocation; the `workload_addr` of the allocation's
`Pending` row): `Assign` writes it (the row write is merged into the assign step: a crash between the lease and the record
creates no VMM, so nothing observable differs), `Launch(a)` is enabled only when `a`'s offset is recorded, `Crash` keeps it
for every offset a VMM still holds, and `Reclaim` fills `late` from it. It is cleared where the lease it describes is
released (the VMM is gone and the row terminal: a state reduction, not a rule). Hazard `launchBeforeRecord`: the record is not
written before the VMM exists (`Assign` writes none and `Launch` does not require one), so a crash during guest boot leaves
an orphan `Reclaim` cannot reserve, its offset is assignable and `NoLaunchClash` is violated.

A serve crash drops `late` with the pool and turns every held device into an orphan; `scope` and `recorded` outlive it
while a VMM holds the device (a scope whose VMM was already reaped is removed by boot reclamation; the model clears it at
`Crash`). `CidUnique` and `NoUntrackedLease` range over `late` as well; `LeaseOutlivesVmm` is unchanged and is the invariant
with teeth. `FailedHoldsNoLease` excludes a `late` lease: it belongs to an earlier allocation of the workload. Progress
(on `lease_live`): `LateLeaseEventuallyReleased`, a held lease whose device is free is eventually released (weak fairness on
`RemoveScope` and `LateRelease`). Hazard `releaseUnreapedAtStop`: the stop frees the lease with the stop, as for a reaped VMM;
`LeaseOutlivesVmm` is violated (and a later launch on that CID would clash). Scope of `lease_five`: it is `conf_ok` without
`StopUnreaped` and without a stuck orphan (CFG `five`, decision 15), because with them the five-offset exhaustive check did
not finish in 3600 s; the unreaped stop and the boot reservation are exhaustive on `lease_ok` / `lease_live` (three offsets)
and, on five offsets, covered by the named runs and the randomized conformance traces of `lease_conf_ok`. The new hazards run
on three offsets only. The busy set `s` is chosen inside its own branch of `step` (`reclaimAny`), not beside the other
actions' parameters: bound outside, TLC enumerated every action once per subset and the checks took 14 times longer.

### `cid_lease` (`lease_conf_ok`), `quiescence` (`quiesce_conf`)

| Scenario | Run |
|---|---|
| next-fit assign, the VMM opens its own device | `AssignThenVmmOpensItsOwnDevice` |
| release while the VMM runs is refused; stop exits the VMM, release is last | `ReleaseWhileTheVmmRunsIsRefused`, `StopExitsTheVmmThenReleaseIsLast` |
| next-fit continues from the cursor | `NextFitContinuesFromTheCursor` |
| guest reset ends the VMM, its lease stays Admitted; the restart leases the successor, then retires and releases the predecessor (RESET-EXIT, item 7) | `GuestResetEndsTheVmmAndPlacementRetries` |
| VMM crash frees its CID's device; the same restart sequence (item 7) | `VmmCrashFreesItsCidAndPlacementRetries` |
| serve crash: the orphan is reclaimed before any assign (NO-SURVIVE) | `ServeCrashOrphanIsReclaimedBeforeAnyAssign`, `ReclamationReleasesTheOrphanDeviceThenAssignProceeds` |
| orphan exits by itself before reclamation; unlaunched lease leaves nothing | `OrphanExitsByItselfBeforeReclamation`, `ServeCrashWithUnlaunchedLeaseLeavesNothingToReclaim` |
| two orphans: one boot reclamation (one converge call) kills both before any assign (D-UP-19) | `ReclamationKillsEveryOrphanBeforeAssign` |
| serve crashes after a stop and before the release: the workload stays stopped across the restart, and is placed again only after a redeploy (T-5 ruling) | `StoppedWorkloadStaysStoppedAcrossServeCrash`, `StoppedWorkloadIsPlacedAgainOnlyAfterRedeploy` |
| RESTART-SSOT: the fifth crash-class failure (`att` = 4) is placed again; the sixth exhausts the budget and the workload is not placed again until a `Redeploy`, which places it with its count (hazard `retryOffByOne`) | `FifthCrashAtCeilingBoundaryIsPlacedAgain`, `FailureAtCeilingExhaustsTheBudget`, `RedeployPlacesAnExhaustedWorkloadAgainWithItsCount` |
| RESTART-SSOT: a reclaimed workload at and past the ceiling is placed again and keeps its count (hazard `reclaimNotExempt`) | `ServeCrashPlacesAWorkloadAtTheCeilingAgain`, `ReclaimedWorkloadPastTheCeilingIsPlacedAgain` |
| a successor leased but not launched at a serve crash is placed again with the same count | `ServeCrashBeforeLaunchPlacesTheSuccessorAgainWithItsCount` |
| serve crash while FinalizeFailed's teardown is held: the restarted process finalises it (item 7) | `ServeCrashDuringFinalizeFinalizesAfterRestart` |
| a stop of a workload whose VMM crashed reclaims its lease (item 7) | `StopOfAnEndedWorkloadReclaimsItsLease` |
| decisions 12, 16, N-1: the stop of a killed-not-reaped VMM completes and holds its lease; a redeploy waits; removing the scope is disabled until the reap (`populated 0`); after the reap, the removal and the release, a wrap-around assign takes the offset without a clash (hazards `releaseUnreapedAtStop`, `removeScopeWhilePopulated`) | `ScopeIsRemovedOnlyAfterItIsEmpty` |
| decisions 16, N-1: one `RemoveScope` step is the node-wide pass: it removes every empty scope and keeps a populated one (hazard `removeScopeWhilePopulated`) | `RemoveScopeRemovesEveryEmptyScopeAndKeepsThePopulatedOne` |
| queued reclaim: a late holder is freed when the tick's dispatch passes its own boundary, at the step of `StopUnreaped`, `Launch` or `Release` (hazard `releaseBeforeOwnBoundary`) | `StopUnreapedTickReleasesTheWorkloadsAbsentScopeLateHolder`, `StopTickQueuedReclaimReleasesTheLateHolderWhenTheOwnTeardownReturns`, `StopTickWithAnAbsentScopeLateHolderReleasesItOnlyWhenTheOwnTeardownReturns` |
| decision 12 (`lease_ok`, and replayed on the recording main `lease_conf_three`; three offsets): next-fit skips an unreaped VMM's held lease where the cursor wraps onto it | `NextFitSkipsAnUnreapedLease` |
| decisions 14, N-2: a serve crash during guest boot; the recorded address survives; boot reclaims, the orphan's scope stays busy and its offset is reserved from the record; assign skips it; the orphan exits, the scope is removed and the reservation is released (hazards `launchBeforeRecord`, `assignBeforeReclaim`) | `ServeCrashDuringGuestBootReservesFromTheRecordedAddress` |
| **pending GH #325** (`lease_conf_325`): a generation replacement leased at a crash is not lost (hazard `crashLosesPlacedGeneration`) | `RedeployLeasedAtServeCrashIsPlacedAgain` |
| `lease_ok`, and replayed on the recording main `lease_conf_three` (D-18; `ok`'s three offsets, since the five-offset pool never exhausts here): a pool refusal of a restart's successor cleans the predecessor, then the workload is placed with its count (item 7; hazard `refusalKeepsPredecessor`) | `PoolExhaustedRestartCleansThePredecessorThenPlaces` |
| model only, not a `#[quint_test]` (holds on `lease_conf_ok`, violated on `lease_conf_325`): the #325-window guard refuses a `serve` crash while a `Redeploy`'s placement is leased and not launched (item 9) | `CrashIsNotEnabledInThe325Window` |
| model only, not a `#[quint_test]` (holds on `lease_conf_325`, violated on `lease_conf_ok`): the positive twin, `Crash` is enabled in that window without the guard (item 9) | `CrashIsEnabledInThe325WindowWithoutTheGuard` |
| one recovery quiesces, repairs, restores (QHOLD) | `SingleRecoveryQuiescesRepairsRestores` |
| two recoveries overlap: reopen only at count zero | `TwoOverlappingRecoveriesKeepForwardingQuiescedUntilTheLastRestore`, `NoFlowOpensWhileCountedHoldRemains`, `TwoOverlappingRecoveriesReopenOnlyAtZero` |
| a leaked hold (`LeakHold`, during a live recovery) keeps forwarding quiesced past the recovery's restore, then the supervisor fail-stops serve; the restart converges (D-UP-3) | `DroppedHoldKeepsForwardingQuiescedThenFailStops` |
| a restore with a hold another ledger issued (`ForeignRestore`, during a live recovery) returns `ForeignHold` and changes nothing — count, latch, leaked count, the recovery's own hold; the supervisor fail-stops serve (`ForeignQuiescenceHold`); the restart converges (D-UP-4, PD-1; R5-32's foreign-hold step) | `ForeignHoldRestoreChangesNothingThenFailStops` |
| repair failure / failed post-repair audit count as attempts (UP-7) | `RepairFailureCountsAttemptThenRepairs`, `PostRepairAuditFailureCountsAttempt` |
| the shared audit skips a component whose repair is in flight (decision 3) | `LaterComponentAuditRestoresWhileEarlierComponentIsMidRepair` |
| spent budget fail-stops, restart converges (ADR-0124) | `SpentBudgetFailStopsAndRestartConverges` |
| crash during a recovery | `CrashDuringRecoveryThenRestartRecovers` |
| failed boot write of the shared table refuses boot, retry succeeds (ADR-0184) | `FailedBootTableWriteRefusesBootThenRetrySucceeds` |

### `fwd_safe` (`safe_runs`; not a conformance main)

| Scenario | Run |
|---|---|
| happy path with backpressure: `sk_data_ready` kicks the run; a full target stops it (`EAGAIN`, `SOCK_NOSPACE`); the reader's read wakes `sk_write_space`, which wakes the wait queue and runs the forwarder's entry; the pair resumes | `TargetStallResumesOnWriteSpace` |
| the reader's wakeup lands while the stopped run is still running: PENDING was cleared before the run, one more run follows | `WakeupDuringRunIsNotLost` |
| a clean end: classified in `sk_state_change`, FIN forwarded, restore / clear / id + record / free work, grace period, cancel, free; one record read | `CleanEndProducesOneRecordAndFrees` |
| a TCP input callback enters the target's override as the end restores and clears: it reads NULL and calls the restored original (rule 2) | `LateCallbackAfterEndCallsOriginal` |
| a callback holds the pair when the free is queued: the grace period waits for it; its `queue_work` is cancelled by the free (rule 3) | `CallbackHoldingPairDelaysFree` |
| `PAIR_STATE` after the id left the table: `ENOENT`, the pair untouched (rule 4) | `ControlCallAfterIdRemovalIsEnoent` |
| `ABORT` racing the pair's own clean end: cancelled by the free; one record | `AbortRacingEndIsCancelledByFree` |
| the orphan sweep's `sk_error_report` aborts the pair `SocketError` | `SweepReportedEndAbortsSocketError` |
| EVMOD-SWEEP (F-S1): a run reads the source between the sweep's `peer_shutdown` and `sk_err` stores; it waits for `vsock_table_lock` until the sweep's `sk_error_report` returned, then aborts `SocketError`; no alarm | `SweepStoresBeforeErrReadRechecksUnderTableLock` |
| EVMOD-SWEEP, weak ordering: the sweep's `sk_err` store is visible first; the run reads `-ECONNRESET` with no class recorded and waits for the lock the same way | `SweepErrVisibleFirstRechecksUnderTableLock` |
| the context's release ends a pair with no record | `ReleaseEndsPairWithoutRecord` |
| a watch's own end (record, then the original), then the owner's `ABORT` is `ENOENT`; one record | `WatchOverrideEndThenOwnerAbortIsEnoent` |
| the owner's `ABORT` of a watch races the sweep's callback inside the override: the abort owns the end; one record; the grace period waits for the override | `WatchOwnerAbortRacingSweepOneRecord` |
| the write-space closure: a waker (`sock_wfree`, no lock, no RCU section) holds `wqlk(t)` inside the entry's function as the end reaches the entry's removal; the removal waits; the pair ends and the free runs | `WfreeWakeFinishesBeforeRemoveWait` |

### `udp_slots` (`slots_conf`)

`DatagramAssociationClaimsPairsAndRoutes`, `TwoSocketsClaimDistinctSlots`,
`RefusedDiscardsParkedFramesAndOnlyNewDatagramReassociates`,
`HostAbortOfLiveAssociationEndsItAndKeepsSlotOwned`, `DatagramQueuedBeforeAnEndIsDiscardedWithTheQueue` (EVMOD-DGRAM),
`LatePairedForReleasedSlotIsAnsweredWithAbort`, `LostReleaseReportIsFoundByAudit`,
`SocketCloseReleasesEverySlotItOwns`, `IdleSlotReleaseEndsAssociation`,
`AuditTickReleasesOrphansAndIdleSlotsInOneStep`, `PairingDeadlineAbortsAndLatePairedIsDiscarded`,
`RecycledSlotNeverDeliversPreviousOwnersFrames`.

## Assumptions (kernel, VMM, network, environment) and what discharges them

Nothing below is a modelled fact. Each is an input the model takes as given.

| Id | Assumption | Discharged by |
|---|---|---|
| K-A1 | peer-CID attribution is authentic: vhost stamps the device CID, a forged `src_cid` is dropped | proven: V-10 (`findings-v10.md`, holds) |
| K-A2' | at VMM death, accepted host connections fail at their next I/O; a connection still in a host accept queue stays queued and is accepted later, under the next lease, with its buffered first record | proven: V-22 (`findings-v22.md`, P-37) |
| K-A3 | a flow socket attached before its request is read has the request bytes forwarded to the target as payload (why H-1 exists) | the forwarder's semantics (an attach-time run forwards the queued bytes): P-67 (`findings-evmod.md`) |
| K-A4 | the host's close of a host-opened V_h (aborted or session-lost dial) reaches the guest and tears down V_g, accepted or still in the accept queue | proven: V-24 (`findings-v24.md`, P-38) |
| K-A5S | the end of a guest-opened control connection on the host (closed at accept or read, or lost) reaches the guest owner, which observes it (`GuestSessionLossObserved`, D-UP-8). Source: releasing an established vsock stream sends the peer a SHUTDOWN, or an RST after the peer's SHUTDOWN (`virtio_transport_release` → `virtio_transport_close`, `net/vmw_vsock/virtio_transport_common.c:1312-1319, 1280-1296` @ v7.0), whichever side connected | proven: K-A5 spike (`docs/feature/netns-density-295/spike/findings-ka5.md`, WORKS: 4,750 trials on 7.0.0-29 host and guest, every host close, linger-0 close, process kill, listener close with a queued child and refused connect ended the guest's connection with no guest timer; 0 hangs, 0 false ends). The guest observes an established end as EOF / `EPOLLRDHUP`, never `ECONNRESET` (a connect-time outcome only); a reset close is indistinguishable from a graceful one |
| K-C1 | a duplicate CID is refused at device creation, the first holder unaffected; a CID is free right after the last reference closes | proven: P-16, V-30 Q2d (`findings-v30-guest-reset.md`). Unreachable in the design (lease uniqueness); reached only by hazards |
| K-C4 | the VMM is the only holder of its vhost-vsock fd; no Overdrive process keeps a copy past VMM exit, so the device is released and host flows reset at VMM exit | proven: V-30 Q2c, Q2d |
| ACT-A1 | while the shim's activation attempt runs, no stop or teardown of the allocation is dispatched: the attempt holds the allocation's convergence lane (ADR-0102 one open lane per target, a superseded or newer evaluation waits for the lane's tick) | ADR-0102 (implemented); Tier 3: a `workload stop` issued during the wait returns after the attempt ends |
| ACT-A2 | a stop or restart commit, or node shutdown, raises the lane's supersession signal, a level, once; the shim's read at its step boundary sees it (`LaunchSupersession::is_superseded`) | discharged by `docs/feature/guest-network-activation-bound/feature-delta.md` C-3 (the shim reads `LaunchSupersession::is_superseded`, ADR-0334); T-7, T-10 with `SimLaunchSupersession` |
| ACT-A3 | the VM driver observes the VMM's exit and the shim can read it (`vmUp`, D-UP-9) as a signal for the attempt (ADR-0380) | discharged by the feature-delta C-2 (the new `Driver` end-observation method the shim reads); T-3, T-14 |
| ACT-A5 | the EXEC-claim wait (`claim_release`) resolves, or fail-stops with `None`, within `SHARED_NETWORK_RECOVERY_DEADLINE` (5 s); it is outside the modelled race (D2) and its fail-stop end is `ActivationOutcome::FailStopped` | feature-delta D2, C-5; T-7b; `SHARED_NETWORK_RECOVERY_DEADLINE`, `control-plane/lib.rs:1260` |
| ACT-A6 | the owner's wait resolves exactly when `activate` would answer neither `ControlSessionPending` nor `QuiescenceLatched` (`activatable` is that condition for a Provisioned CID), with no lost wake | feature-delta C-1 (its postcondition and "registration precedes the read"); T-11; the seeded no-lost-wake invariant (Boundary scenarios) |
| ACT-A4 | the deadline is an Overdrive timer (the VM boot deadline, 30 s, `VM_BOOT_DEADLINE` in `overdrive_core::traits::vmm`, feature-delta C-4) that fires in bounded time | `SimClock` in the seeded sim; the production timer is the injected `Clock` |
| K-C5 | Boot reclamation kills every VMM the new process does not supervise before any `assign`, and a reclaimed VMM's device is released before its cgroup can be removed. Source: an exiting task drops its files (kernel/exit.c:971 @ v7.0) and runs its task work (kernel/exit.c:976 @ v7.0), where the final fput of a user task is deferred (fs/file_table.c:528-530 @ v7.0) and reaches vhost_vsock_dev_release; cgroup_rmdir waits in cgroup_drain_dying until every task has passed cgroup_task_dead (kernel/cgroup/cgroup.c:6309 @ v7.0). OPEN: the Tier-3 serve-restart reclamation scenario V-RECLAIM; not contract-shaping | OPEN validation item V-RECLAIM (Tier-3 serve-restart reclamation scenario of NO-SURVIVE; not contract-shaping) |
| K-C7 | a workload scope is removed only after `cgroup.events` reports `populated 0` for it; the scope's absence therefore implies the VMM's vhost-vsock device is released (the shim releases a lease only when the scope is absent; a killed-not-reaped VMM keeps both). The running kernel removes a scope under a live stuck task when `rmdir` is issued without that wait (spike `findings-cgroup-events.md`); the model never does. Source: `cgroup_rmdir` succeeds only when no task is left (`cgroup_rmdir` -> `cgroup_drain_dying`, kernel/cgroup/cgroup.c:6254-6272, :6309-6311 @ v7.0); a task leaves its cgroup only after it dropped its files (kernel/exit.c:971, :976 @ v7.0; fs/file_table.c:528-530 @ v7.0, the K-C5 chain), the last close of the device file reaching `vhost_vsock_dev_release` (drivers/vhost/vsock.c:753-760 @ v7.0); a launch whose CID is still hashed fails -EADDRINUSE (`vhost_vsock_set_cid`, drivers/vhost/vsock.c:804-813 @ v7.0) | discharged by the source above and the spike; real-kernel check: Tier-3 S-VOL-T3-12 (no lease released while the held-flush VMM is unreaped; released after the drain) |
| Q-BACKOFF | a tick's queued reclaim is emitted for an allocation only once `RESTART_BACKOFF_DURATION` has elapsed since the previous reclaim for it (`workload_lifecycle.rs:459-488`); the model has no time and frees at every tick | discharged by the conformance driver: it advances the injected clock past `RESTART_BACKOFF_DURATION` before every tick of a workload |
| K-C8 | a VMM holds its vhost-vsock device only while its process is a member of its scope: the VMM is created inside its scope with `clone3` and `CLONE_INTO_CGROUP`, so it is a member from its first instruction (ADR-0352) | discharged by the Tier-3 test of feature-delta § "A VMM is born inside its scope" (a VMM holding its device is listed in its scope's `cgroup.procs`) |
| K-C6 | a guest reset (PID-1 crash, triple fault) ends the VMM in the pinned fork | validation item of ADR-0182: fork build with the change, PID-1 crash under `panic=1` and triple fault; not contract-shaping, blocks DELIVER of the fork step (V-30 Q3 is a reading, not a result) |
| K-B1 | closing T_g / Q_g is observed by the host as the association's end, even when accepted after the guest closed | P-22; P-37 |
| K-B2 | the guest `sock_release` report may be lost; the level-triggered audit finds the slot | R5-14 (Tier-3) |
| K-B4 | draining a slot socket with `recvmsg(MSG_DONTWAIT \| MSG_TRUNC)` until `EAGAIN` leaves its receive queue empty: a UDP socket has no other queue a datagram can come back from | proven: P-72 § 7 (V-EV-DGRAM, `findings-ev-dgram.md`) |
| F1 | a peek returns no vsock credit and no TCP window; only a dequeue advances `fwd_cnt` and sends the credit update (`net/vmw_vsock/virtio_transport_common.c:806-809`, `:536`, `:583`, `:654-655` @ v7.0), and a credit update or an ACK that frees space wakes the writer (`:1440-1441`; `include/net/tcp.h:770-776` @ v7.0) | proven: P-67, P-68 (`findings-evmod.md`, `findings-evmod-followup.md`: the stalled-flow bounds) |
| F2 | the forwarder's `sk_state_change` runs per received SHUTDOWN / RST with the flags already in `peer_shutdown`, before end-of-stream is readable (`virtio_transport_common.c:1443-1464`, `:1244-1253`, `:1661`, `:1705` @ v7.0; `af_vsock.c:2326-2328`) | proven: P-69 (V-EV-END, `findings-ev-end.md`) |
| F3 (restated) | a TCP reset is reported by the half's `sk_error_report` (`tcp_done_with_error`, `net/ipv4/tcp_input.c:4890-4902` @ v7.0) with `sk_err` `EPIPE` in `TCP_CLOSE_WAIT`, else `ECONNRESET` (`tcp_reset`, `tcp_input.c:4918-4930`), and the next `recvmsg` / `sendmsg` returns it only while the forwarder still reads that half (after a FIN it does not: P-69 hazard 16), so the model's `TcpRst` reports it in its own step (T-1); a FIN is end-of-stream after every queued byte (`tcp_input.c:4953-4954`, `tcp.c:2794-2795`) | proven: P-69 (V-EV-END), P-68 (rst / kill shapes) |
| F4 | a vsock `SHUT_WR` never overtakes accepted bytes (`virtio_transport_common.c:1084-1097` @ v7.0) | proven: T3 (P-56) |
| F5 | `tcp_abort` sends a reset (`net/ipv4/tcp.c:5087-5141` @ v7.0) | proven: P-68 (23 of 23 close, kill and RST shapes ended with no live pair) |
| F6 | the release of a forwarder context (the last close of `/dev/ovd_fwd`, or its process's exit) aborts every pair and watch of the context before it returns, with no record; every other id produces exactly one end record, never dropped | proven: P-70 (V-EV-CTL, `findings-ev-ctl.md`) |
| F7 | the VMM's exit sets `sk_err` (`ECONNRESET`) on every host vsock to the guest, reported through `sk_error_report` (`drivers/vhost/vsock.c:746-750` @ v7.0) | proven: V-30 Q2c (K-C4) |
| F8 (restated) | a UDP socket's full receive queue drops (`net/ipv4/udp.c:1721-1731` @ v7.0); a frame of at most 59,008 B fits the vsock buffer because datagram-mode attach refuses a vsock half whose `buffer_size` is below `MAX_GUEST_DATAGRAM_FRAME` (`BufferTooSmall`; default 256 KiB, `net/vmw_vsock/af_vsock.c:199`) | proven: P-72 D3 (V-EV-DGRAM, `findings-ev-dgram.md`) |
| F9 | attach reads the half's state and installs its callbacks in one section, and every transition that changes that state runs under a lock the section holds: vsock receive processing under `lock_sock` (`net/vmw_vsock/virtio_transport_common.c:1661`, `:1705` @ v7.0), TCP input backlogged while the socket is owned and processed at `release_sock` (`net/ipv4/tcp_ipv4.c:2318-2321`), the device release's orphan sweep under `vsock_table_lock` (`net/vmw_vsock/af_vsock.c:453-471`, `drivers/vhost/vsock.c:721-750`); so a transition is in the attach-time state or seen by a callback, never neither (the model's atomic `Attach`) | discharged: the source reading and P-71 (`h_noseed`, `findings-ev-pair.md`); the widened-window race stress is a check of the module suite (DELIVER). Ended halves (TCP `CLOSE` with `sk_err`, vsock `CLOSING`, the orphan sweep's `sk_err`) are refused, not accepted (EVMOD-ATTACH-END; F14) |
| F10 | a TCP reset received after a FIN leaves `recvmsg` returning end-of-stream (`SOCK_DONE` is tested before `sk_err`, `net/ipv4/tcp.c:2794`, `:2797` @ v7.0; `SOCK_DONE` is set only by `tcp_fin`, `net/ipv4/tcp_input.c:4954`) and is reported by `sk_error_report` (`tcp_done_with_error`, `tcp_input.c:4890-4900`) | proven: P-69 (V-EV-END (c), the FIN-then-reset shape) |
| F11 (corrected) | `recvmsg` on a vsock stream decides in this order: a socket that left `ESTABLISHED` returns 0 if `SOCK_DONE` is set and `-ENOTCONN` if not (`net/vmw_vsock/af_vsock.c:2522-2531` @ v7.0; `vsock_shutdown` clears `SOCK_DONE` on every local shutdown, `:1220`; `virtio_transport_do_close` sets it and `CLOSING`, `virtio_transport_common.c:1244-1256`, reached by an RST or a SHUTDOWN completing `SHUTDOWN_MASK` with an empty queue, `:1443-1452`, `:1463-1465`); then its own `RCV_SHUTDOWN` returns 0 at once, before queued bytes or `sk_err` (`af_vsock.c:2545-2548`); then the queued bytes, then `sk_err` (`:2439-2440`), then 0 after a peer SHUTDOWN (`:2326-2328`). The orphan sweep stores `SOCK_DONE`, `SS_UNCONNECTED` (numerically `TCP_ESTABLISHED`) and `sk_err` (`drivers/vhost/vsock.c:746-750`), so a sweep alone leaves the queued bytes read and then `-ECONNRESET`. The model's `HolderEnd` choices (`holderReadable`) follow this, with `done` tracking `SOCK_DONE` | the source reading at v7.0; P-70 § 3.5 (`findings-ev-ctl.md`) observed `ENOTCONN` after the forwarder's `SHUT_RDWR` (10 / 400, 4 / 400, 1,916 / 4,096), a result the order above reaches only when the guest's own SHUTDOWN or RST preceded the local shutdown; the sweep-path order: P-69 (640 of 640 records present at the holder's observation) |
| F12 | the datagram source forwarder sends nothing on a vsock it shut (EPIPE); the only datagram-mode 0x2 is a peer outside the design (`DgHalfClose`; no Overdrive owner half-closes a datagram vsock, U-EV-5), by which EV-DGRAM D1 is checked | P-72 § 8 (`findings-ev-dgram.md`: an independent peer left a frame incomplete at its end and the pair hung; with the rule it aborted at once) |
| F13 | the forwarder's abort of a watch sends nothing on the vsock and changes no socket state of V_h (WATCH-ABORT) | the module code; the spike's `ABORT` (P-70 § 3.8, `findings-ev-ctl.md`) and the module suite's case "`ABORT` of a watch sends nothing on the vsock and changes no socket state" (DELIVER) |
| F14 | a vsock `CLOSING` is set only on a connected socket, when a packet leaves `peer_shutdown == SHUTDOWN_MASK` with the receive queue empty — a 0x3 (`virtio_transport_common.c:1448-1452`) or an RST (`:1463-1464`), both through `virtio_transport_do_close`, which sets `TCP_CLOSING` only when `vsock_stream_has_data` is 0 (`:1249-1252`); with bytes queued the socket stays `ESTABLISHED`, for an RST too — and the orphan sweep writes the state (`sk_state = SS_UNCONNECTED`, `drivers/vhost/vsock.c:748` @ v7.0) and then `sk_err = ECONNRESET` (`:749`), then runs `sk_error_report` (`:750`), all under `vsock_table_lock` (`net/vmw_vsock/af_vsock.c:458-471` @ v7.0), which the attach section holds, so an attach sees both writes or neither; the order inside the sweep is immaterial to attach (U-EV3-6) | discharged: the source reading and P-70 § 3.6 / P-71 (`eg-rst`, `eg-drst`: the refusals measured, `findings-ev-ctl.md`, `findings-ev-pair.md`) |
| S1 | RCU: a grace period started after a reader entered ends after it left; `queue_rcu_work` (`kernel/workqueue.c:2649-2664` @ v7.0) | the source reading; V-EV-SAFE |
| S2 | `smp_store_release` / `smp_load_acquire` order the restore before the clear for an override that reads NULL; `rcu_assign_pointer(p, NULL)` is a plain `WRITE_ONCE` (`include/linux/rcupdate.h:575-576` @ v7.0) | the source reading; V-EV-SAFE |
| S3 | workqueue: PENDING cleared before the function runs (`kernel/workqueue.c:3254`, `:3288`), non-reentrant (`:1212-1214`), `cancel_work_sync` disables, drops a pending run and waits for a running one; a `queue_work` on a disabled item is dropped (`:4444-4466`, `:2415`) | the source reading; V-EV-SAFE |
| S4 | the vsock receive path runs the callbacks under `lock_sock` (`virtio_transport_common.c:1661`, `:1705`); the orphan sweep stores `SOCK_DONE`, `peer_shutdown`, `sk_state`, `sk_err` in that order without the socket lock and then calls `sk_error_report` (`drivers/vhost/vsock.c:725-750`); a `recvmsg` that reads `peer_shutdown & SEND_SHUTDOWN` before `sk_err` returns 0 (`af_vsock.c:2326-2328`, `:2439-2442`) | the source reading; V-EV-SAFE; FINDING F-S1 |
| S5 | a TCP target wakes `sk_write_space` after an `EAGAIN` send once space frees (`net/core/stream.c:175-181`), and the socket's own `sk_write_space` wakes its wait queue with `EPOLLOUT` (`net/core/stream.c:34-51`, `net/core/sock.c:3617-3660` @ v7.0) | the source reading; V-EV-SAFE's full-target resume cases (TCP, vsock and UDP targets, DELIVER). P-67 measured the earlier `sk_write_space` override and is not evidence for the wait-queue entry |
| S6 | the wait-queue function runs only with the head's lock held and interrupts disabled, and `remove_wait_queue` takes that lock (`kernel/sched/wait.c:69-76`, `:104-108`, `:118-127` @ v7.0); `sock_wfree` calls `sk_write_space` with no socket lock, outside any RCU section and with bottom halves enabled for every socket without `SOCK_USE_WRITE_QUEUE` (`net/core/sock.c:2675-2693` @ v7.0; only TCP sets it, `net/ipv4/tcp.c:477`) | the source reading; V-EV-SAFE's full-target resume cases |
| Q-1 | A task exit of a runtime component is detected by the 1 s audit; a repair that returns `Err` is a failed attempt | OPEN validation item: DST invariant under UP-7 (ADR-0124) |

## Model-only claims and what discharges them

| Claim | Module | Why the model does not check it | Discharged by |
|---|---|---|---|
| a foreign hold (issued by another `QuiescenceLedger`) that the owner refused with `ForeignHold` and that is then dropped unredeemed counts as leaked at its issuing ledger (D-UP-4, PD-1) | `quiescence` | the issuing ledger is another owner's; the model has one owner, the hold enters only as the stimulus `ForeignRestore`, and nothing here represents the second ledger's leaked count | a sim/unit scenario (DISTILL): two ledgers; the owner's `restore` of a hold issued by the second ledger returns `ForeignHold`; the hold is dropped; the second ledger's `leaked()` rises by one and the owner's `leaked()` is unchanged |

## Conformance granularity: `fwd_pair`

For `fwd_pair` the driving ports are the owners' dispatch (`dispatch_next` in the guest, the host owner's event step)
and the `FlowForwarder` calls (`attach`, `abort`, `abort_all` through the context's release, `take_end`); the
forwarder's runs and callbacks (`Hop0`, `Hop1`, `HopEnd0`, `HopEnd1`, `VCtl`, `FwdErr`) and the environment actions are
the Sim adapters' scripted facts. The projection reads `FlowForwarder::pair_state` (per direction `source_end`,
`target_shut`, `moved`) and `FlowForwarder::take_end` (the end records), and the flow phases through
`flow_observation()` (host) and `guest_observation()` (guest). `SimFlowForwarder` is the named arbiter of the
forwarder's kernel facts — the queues, the per-direction state, the classification, the end records — and of the far
readers' delivered units (`// conformance-lint: sim-arbiter-ok`), paired with the Tier-3 runs V-EV-END and V-EV-CTL
and the module suite. Model-only, never projected: `loss`, `lost`, `tcls`, `ucls`, `fwdAfterEnd`, `trail`, `faults`,
`sdrop` / `rdrop` / `fdrop`, `conf_step`, `att`, `clsAt`, `ncls`, `snap`, `fwdOld`, `rstOpen`
and `holderReadAfterAbort` (QPROJ-8, U-EV-8), and `vs(s).misc`, `guestAbortSent`, `gh.hobs`,
`gh.woken`, `gh.vhTouched` and `gh.dropped` (the holder's observation and drop are the driver's own
calls on the `GuestStream`; the stream's reported end is `hres`). `vs(s).sshut` is not model-only: QPROJ-8 classes
it as an arbiter read (`SimFlowForwarder`'s per-half own-shutdown flag, Tier-3 pair P-71 `h_lateshut`), as it does
`vs(s).st` and `vs(s).err`. QPROJ-8 classes the
variables (U-EV-8): `gen` and a pair's `cgen` are owner observations
(`flow_observation().forwarder_generation` and the `generation` of the flow's `Paired` phase, both
`ForwarderGeneration`); `oldCtx` is read from `SimFlowForwarder`'s context table (named arbiter, Tier-3 pair P-70);
`unclassified` is an owner observation (`inventory().unclassified_eof`). The owner actions map to the
host owner's `Forwarder` recovery (`Abort` as `abort_all`, `CtxRelease` as the drop of the old
`KernelFlowForwarder`, `Reopen` as `KernelFlowForwarder::open()` and `probe()`) and the guest owner's close of a flow
it has not attached (`CloseUnattached`); `AttachRead` / `AttachHook` and `UnclassifiedEof` are reached only by
hazards (the latter is the `unclassified_eof` counter of `inventory()`). `HolderEnd`
is the driver's own `read` on its `GuestStream`'s V_h in the Sim adapter (the scripted end fact, Eof or Err), `ReadEof`
on the dialer the stream's resolved result; `DgHalfClose` is a scripted vsock fact of the Sim adapter (no owner path
produces it); `WatchRecord` is a `conf_step` variant no step produces (the drivers map it to a hazard-only error).

The variables of T-1 to T-9 are classed as QPROJ-8 pins them: `tcpErr(s)` is the
`SimFlowForwarder` TCP half's `sk_err` (named arbiter; the projected outcome is the record
`ForwardEnd { outcome: Aborted { cause: SocketError { side, errno } } }`, here `pr(s).cause` / `pr(s).errno`);
`tcpSt(t, s)` is a derived definition over `tcpErr`, the far writer's FIN and this side's own FIN, not projected (its
inputs are: `tcpErr`, `dir(d).wfin`, `dir(d).dstShut`); `vsSt(s)` / `vsErr(s)` are `vs(s).st` / `vs(s).err` (`SimFlowForwarder`'s per-half state and
`sk_err`, arbiter); `attRes(s)` is the attach / watch result the owner's dispatch received and `attEnded(s)` the
owner's `forwarder_attach_ended` (host `flow_observation()`, guest `guest_observation()`); `strmHeld` is the host
driver's actual `self.stream.is_some()` move-only holder fact, projected even after owner death; `strmAbort` is the dial's
entry leaving `flow_observation().cids[cid].dials` in the aborting owner step; `hres` is what the driver, as the
holder, observes from the `GuestStream`; `guestAbortSent` is model-only (its delivery is `owner_flows`'
`toGuestAbort`); `liveWatch` is the derived `live(t, h)` in mode watch, not projected (its input `pr(h).ph` is,
cross-checked against `inventory().live_watches`); `vh` is `vs(h)` with the vsock queues `dir(gh).q1` /
`dir(hg).q1` (the Sim vsock socket, arbiter; the ghost `vhTouched` is model-only); `frq(d)` is the derived
`headPartial(t, d)`, not projected (its input `dir(d).q1` is the Sim vsock queue, arbiter); `ownShut(s)` is
`vs(s).sshut` (arbiter); `swp(h)` is `vs(h).err` while the watch is live (the sweep's first step taken, its
`sk_error_report` — `FwdErr(h)` — not yet run). Model-only: `dropped`, `vhTouched`. Actions: `TcpRst(s, after_fin)` (the Sim far peer's reset after or before its FIN;
`SimFlowForwarder` runs the half's `sk_error_report` in the same step; `after_fin` equals the far writer's FIN in the
state, so a trace names it explicitly), `Attach(s)` with an ended half (the same dispatch; `HalfEnded { side, errno
}`), `Abort(h)` on a watch (pending-dial cancellation or held-stream abort, selected by `strmHeld`, plus its
`Abort { flow }` write), `GuestAbort(g)` (the guest owner's dispatch follows the actual guest pair phase and always
clears the message), `HolderDrop` (the driver cancels a live pending dial or drops its actual `GuestStream`). The
reset and its report are one step (`TcpRst`, T-1).

## Pinned design points

Each point below is a rule the design pins and the model encodes.

1. INB-1: a dial to an `Active`, not quiesced allocation whose control session is not live is the typed result
   `NoSession` (immediate, no state change; `DialNoSession`, `TypedRefusalChangesNothing`). The load-bearing
   rule that a dial never opens without a live session is covered by the `dialNoAdmission` hazard.
   The order of decision follows only facts the owner observes: Active (else `NotServing`) →
   not quiesced (else `Quiesced`) → the control session live as the owner observes it (else `NoSession`,
   whatever `vmUp`) → the vsock connect, whose failure is `Unreachable`. The owner does not observe `vmUp`:
   `DialUnreachable` requires the session live to the owner (`sessLive`, which counts a `dead` session whose
   loss is unprocessed) and the VM gone; `DialNoSession` requires only `not(sessLive)`.
2. QHOLD (D-UP-3): a dropped hold increments the owner's leaked-hold count; the stimulus is the component-free
   `LeakHold`; the recovery supervisor (ADR-0124) fail-stops serve at its audit tick when the count is above zero,
   before that tick starts a new component recovery and whatever an already-started recovery does (`FailStop`;
   `LeakedHoldEndsInFailStop`; hazard `leakIgnored`). A failed repair is only
   `RepFail` (counted, the hold kept); no `Err` propagates out of a recovery with its hold.
3. ADR-0147: no isolation claim beyond the quota; the model assumes no relation between node capacity and the
   sum of quotas.
4. H-1: a VMM exit while a dial awaits its pairing reply: the device-release orphan sweep resets the host dial
   vsock (`drivers/vhost/vsock.c:745-750` @ v7.0, `sk_err = ECONNRESET`); `VmStop` ends every requested host dial of the
   stopped launch with `Unreachable { ECONNRESET }`, no message. `PairingDeadline` remains for a running VM whose guest
   never replies.
5. L-9: a dial in flight that the owner ends reports the admission variant of its cause: quiescence `Quiesced`,
   allocation teardown or retire `NotServing`, observed control-session loss `NoSession`. A vsock connect or I/O error
   (VM or device gone) is `Unreachable { errno }`. No owner-initiated end is `Unreachable { ECONNABORTED }`.
6. M-4: `owner_flows` models neither capacity nor the quota; no Quint module models the
   `GuestStreamDial` capacity refusal (the dial's `Capacity` outcome); it is discharged by the seeded-sim scenario
   R5-53 against the production owner (`docs/feature/netns-density-295/feature-delta.md`). `flow_quota`
   (`AdmissionStopsAtTheAllocationQuota` and the quota invariants) models the admission quota only. Dial cancellation is `DialCancel`
   (`DroppedDialFutureEndsLikeThePairingDeadline`).
7. U-EV-1: attach accepts a TCP half that received its FIN before attach (`TCP_CLOSE_WAIT`) and a vsock half whose
   peer already ended its direction; the attach-time run carries an early end out (`EarlyFinBeforeAttachCarriedOut`).
8. U-EV-2: an end that reached a vsock half before attach is classified at attach, once, from the accumulated flags
   ({S} clean, R present abort), with this side's send open (F9).
9. U-EV-3: a watch ended by its owner leaves V_h untouched (WATCH-ABORT); end-of-stream with no record is an abort.
10. U-EV-4: the host owner is never replaced in-process; the `Forwarder` recovery is abort-all → close old → open
    new, modelled in `fwd_pair`; `owner_flows` needs no owner-death action.
11. U-EV-5: a clean class completes a datagram pair, but no owner path produces a datagram-mode 0x2; the model keeps
    the rule and reaches it through `DgHalfClose`, a scripted fact of the Sim adapter.
12. U-EV-6: a UDP target send returns `-EAGAIN` only when that socket's own send buffer is full; a far receiver that
    stops reading drops at its own receive queue. The model has both (`UdpBlock`, `dq2` full) and
    `DropsOnlyAtSourceQueue` reads "only at a UDP receive queue — the source's or the far receiver's — never inside the
    forwarder or the vsock". The run `StalledUdpTargetDropsAtSource` is the blocked-send case.
13. U-EV-7 / U-EV-8: `AbortCause::Unclassified` (record cause 5) is the model's label; § Conformance granularity
    classes the variables.
14. U-EV-9 (EVMOD-DGRAM D1): the callback's class decides first. An abort-class end (0x3, RST) aborts `PeerAbort`
    whatever is queued; every production end of a datagram vsock is of this class. A clean-class end (0x2, no
    production producer) sends every whole frame and then completes, or aborts `FrameInvalid` when a frame is left
    incomplete (ADR-0201). The model encodes both (`ClassFixedAtTransition`; `DgHalfClose`). The conformance run
    `TruncatedFrameAtPeerEndAbortsFrameInvalid` needs the Sim adapter to script the 0x2.
15. WATCH-ABORT (ADR-0211): the owner's abort of a watch does not shut V_h; the owner's shut of a live
    pair's V_h leaves it `ESTABLISHED` and the holder reads 0 (`ReleasedWatchWithNoRecordReadsAsAbort`); the `Err`
    (`ENOTCONN`) branch of F11 needs `SOCK_DONE` cleared after V_h left `ESTABLISHED` and is reached by the holder's own
    shutdown after the guest's 0x3 (`HolderShutdownAfterGuestResetReadsNotConnected`).
16. U-EV-11: after the orphan sweep `sk_state` holds `SS_UNCONNECTED`, which equals `TCP_ESTABLISHED`
    (`drivers/vhost/vsock.c:748`, `include/uapi/linux/net.h:50`, `include/net/tcp_states.h:13` @ v7.0), so the holder
    reads the queued bytes and then `-ECONNRESET` (`net/vmw_vsock/af_vsock.c:2326-2328`, `:2439-2440`), not 0. The
    error is readable before `sk_error_report`, and the stream waits until the owner reads the in-flight record (T-9).
17. T-4 (`GuestCloseBeforeHostAttachAborts`): the run encodes the in-flight branch (the guest's 0x3 still in transit at
    the host's attach: accepted, then aborted by the callback). The queued-data branch has no production producer on
    V_h — the host attaches before `Paired` (EVMOD-PAIR), reads the guest's request first (`NoAttachBeforeRead`), and
    the guest sends nothing more on V_g before its own attach — and is reached on the guest side by
    `HostHalfCloseThenAbortBeforeGuestAttachIsAbort`. A guest close processed before the host's attach with nothing
    queued leaves V_h `CLOSING` and is refused (`GuestCloseWithEmptyQueueBeforeHostAttachIsRefusedAndFlowAborts`).
18. T-1 (`ResetErrnoMatchesState`): `EPIPE` iff the half is in `CLOSE_WAIT`; a half in `LAST_ACK` gets `ECONNRESET`
    (`net/ipv4/tcp_input.c:4918-4930 @ v7.0`); the pair aborts either way and the owners treat both as a reset.
19. T-4, datagram mode: a connected UDP half with a pending `sk_err` (an ICMP error) is not refused at attach: the
    attach-time run of the UDP → vsock direction reads the error first (`__skb_recv_udp`,
    `net/ipv4/udp.c:1986-1988 @ v7.0`) and the pair aborts `SocketError`, which the host owner reports as
    `DestinationUnreachable` (D26-PINS) (`UdpErr` → `FwdErr`). A refusal in datagram mode is reached only through V_g
    `CLOSING` (the host's abort before the guest attaches). `UdpErr(s)` requires the side's association-owned UDP
    socket: its context is open, its phase is `unattached` or `live`, and its descriptors are not closed. This is
    symmetric for H and the guest association. The guest slot S remains resident after an association ends, but it is
    disconnected and no longer the connected association's `SO_ERROR` producer; a later association owns it again.
20. T-4, the dial's watch: the watch is installed when V_h connects, before the request is written, so `fwd_pair` has
    no refused-watch state. In `owner_flows` a refused dial watch maps by its cause: the orphan sweep (`ECONNRESET`,
    the VMM exited) is the `VmStop` path (`VmExitDuringDialReturnsUnreachableReset`, no message); any other
    `HalfEnded` end of V_h before the request is `HostAbortAccept(h)` (`Unreachable { errno }`, `Abort { flow }` while
    the session is live).
21. T-5 (`OwnerAbortWritesGuestAbort`): `fwd_pair`'s only session-down state is the VM's end (`VmmExit`), after which
    the guest side is gone; a lost session aborts every flow on both sides, which `owner_flows` checks
    (`SessionLossAbortsDialOnBothSides`, `GuestFlowsDoNotOutliveSession`).
22. F-S1 (EVMOD-SWEEP, ADR-0180; `fwd_safe`): the orphan sweep stores `peer_shutdown = SHUTDOWN_MASK` before
    `sk_err = ECONNRESET` with no socket lock and no barrier (`drivers/vhost/vsock.c:747`, `:749` @ v7.0), so a
    forwarder run already queued can read `V_h` inside the stores and see an end with no class recorded. The run takes
    `vsock_table_lock`, which the sweep holds across its stores and its `sk_error_report`, re-reads the recorded class
    and acts on it (`SocketError { ECONNRESET }`). Modelled as `WEnd` (the unlocked read; an unclassified end parks the
    run in `wrun = "lock"`) and `WRecheck` (enabled only when the sweep does not hold the lock); the sweep's two
    visible stores may land in either order. `NoUnclassifiedEnd` is part of `Safety`; the hazard is
    `fwd-safe-hazard-no-sweep-recheck`, and the runs are `SweepStoresBeforeErrReadRechecksUnderTableLock` and
    `SweepErrVisibleFirstRechecksUnderTableLock`. `fwd_pair`'s `VmmExit` sets the host half's `sk_err` with the state in
    one step, so it has no window. `fwd_pair` names the invariant `NoUnclassifiedEof`; in `fwd_safe` it is
    `NoUnclassifiedEnd`.
23. U-R1 (EVMOD-CTL recovery step 1 with a held dial; D-3, D-5): a held `GuestStream` whose watch already ended
    (`guest_end: Some(_)`) is ended by the recovery as an owner abort — its `dials` entry leaves, `Abort { flow }` is
    written while the session is live — while what the stream already returned and its `end()` class stay as they
    were. Modelled in `recoveryClose` (the `CtxRelease(h)` that found no live watch): `strmAbort` set,
    `guestAbortSent` while the VM is up, `hres` unchanged; `HolderOutcomeFromWatch` is judged at the moment the stream
    reports its end (ghost `gh.hresCls`); invariant `RecoveryEndsHeldStream`; run
    `RecoveryEndsHeldStreamWhoseWatchEnded` on `pair_conf`.
24. T-5 ruling: the composition drives `WorkloadLifecycle`; `wait` / `done` / `retry` come from QPROJ-2W. `Crash`
    keeps a stopped, unreleased workload `done` (`StoppedWorkloadNotPlaced`, hazard `crashForgetsStop`), and the
    conformance configuration bounds each workload's failures at 4. The D-4 / D-5 pins are modelled as stated in
    § `fwd_pair`. M-1 is modelled in § `flow_quota`.

## Modelling choices for `fwd_pair`

- Instances: besides `pair_ok`, `pair_dgram` and `pair_conf`, `fwd_pair` has `pair_watch` (the dial), `pair_live`
  (liveness), `pair_wlive` (the watch's liveness), `pair_dlive` (the datagram liveness) and `pair_stall`
  (`StalledSenderBounded`), because the stream instance with every fault exceeds TLC's budget and TLC's liveness mode
  is far slower per state (§ *Modules*, coverage note). Windows and credits are one unit; the datagram credit is three
  items, the largest frame.
- Hazard files: every `fwd_pair` hazard wrapper imports one instance when the imported model's compiled size would
  exhaust the Apalache server's fixed 2,048 MiB heap. The wrappers keep each model instantiation unchanged and move
  only the second import to an append-only numeric wrapper (`<name>_10.qnt`, …); `checks.toml` then repoints that
  check's `spec` only. A compile-server `java.lang.OutOfMemoryError` is reported as a startup tool error, before TLC
  checks the invariant. The first split's consume and moved-EOF checks were each falsified at jobs 1 without recording:
  both found their unchanged expected violation in 43 seconds under the same 2,048 MiB heap, with no OOM.
- `fwd-pair-hazard-release-keeps-pairs` violates `ReleasedContextHoldsNoPair` and `NoForwardAfterEnd`, not
  `NoEofOnPeerLoss`: a pair that keeps forwarding after its owner's death still delivers every byte and ends as
  before; no far end is shown an EOF it should not see.
- `fwd-pair-hazard-check-then-hook` (state read, a transition, callbacks installed) violates
  `AttachTimeEndClassifiedOnce` and `NoUnclassifiedEof` on the design's alarm (the unclassified end-of-stream aborts).
- `ClassFixedAtTransition` also requires that no transition is classified otherwise than with the socket's true send
  state; `IncompleteFrameAtEndAborts` is the datagram rule's state form, and its teeth in time are `EveryEndResolves` on
  `pair_dlive`.
- `NoHolderReadAfterWatchAbort` has its teeth in `holderTrustsRead` (a stream that passes reads to V_h after the
  owner's abort: `fwd-pair-hazard-holder-trusts-read`).
- `owner_flows` has no owner-death action: the host owner is never replaced in-process, and the `Forwarder` recovery
  (abort-all, close the old context, open a new one) is modelled in `fwd_pair`.
- `udp_slots` has no generation cells: "the slot queue not discarded at an end" is the hazard `keepFramesOnEnd`
  (U-2 off), and the run `DatagramQueuedBeforeAnEndIsDiscardedWithTheQueue` states the rule.
- `fwd-pair-watch-safety-tlc` is `ci = false` and `fwd-pair-safety-tlc` carries `timeout_secs = 2400`: both exceed the
  two-minute `ci` bound.

## Hazards

One hazard per design decision (WITNESS-HAZARD-RULE): each row removes one design rule (or kernel assumption) and shows
the checker finds a counterexample. A rule's variants — the same hazard as a named run, a second invariant of the same
rule, a second instance — are not separate rows. Two hazards are `run` checks: `cid-lease-hazard-crash-loses-placed-generation-run` and
`cid-lease-hazard-refusal-keeps-predecessor-run` are the teeth of the named runs of `lease_conf_325` (pending GH #325)
and `lease_conf_three` (D-18), which carry one run each and no invariant that sees the rule.

| Check | Instance | Rule removed | Property / run that fails |
|---|---|---|---|
| `owner-flows-hazard-split-claim` | `flows_bugSplitClaim` | L-3 off: session check and claim are two steps | `OneLiveSession` |
| `owner-flows-hazard-attach-before-read` | `flows_bugAttachEarly` | H-1 off: connect and attach before the request is read | `NoAttachBeforeRead` |
| `owner-flows-hazard-no-abort-on-loss` | `flows_bugNoAbortOnLoss` | DG-5-F off: session loss does not abort the CID's flows | `NoAdmitWhenClosed` |
| `owner-flows-hazard-late-paired-resurrects` | `flows_bugLatePairedResurrects` | U-5 off: the host acts on a Paired for a flow it already closed | `ClosedIsTerminal` |
| `owner-flows-hazard-peer-cid-only-message` | `flows_bugPeerCidOnly` | ATTR-TOKEN off: attribution by peer CID alone (the peer-CID-only rule), under K-A2′ (V-22, P-37) | `NoCrossLaunchMsg` |
| `owner-flows-hazard-no-claim-recheck-held` | `flows_bugNoClaimRecheck` | ATTR-LIVE-CLAIM off (comparison with the lease token): the CID state is checked at accept only, and the claim step compares with the lease token, Retiring included | `NoCrossLaunchSessionHeld` |
| `owner-flows-hazard-beacon-no-live-recheck` | `flows_bugBeaconNoLiveRecheck` | ATTR-LIVE-CLAIM off for the beacon: READY compared with the lease's token, without the live check | `BeaconCurrentLaunch` |
| `owner-flows-hazard-beacon-peer-cid-only` | `flows_bugBeaconPeerCidOnly` | ATTR-TOKEN off for the beacon: READY attributed by peer CID alone | `BeaconNoCrossLaunchReady` |
| `owner-flows-hazard-dial-no-admission` | `flows_bugDialNoAdmission` | INB-1: the owner opens a dial without the Active ∧ live session ∧ not-quiesced check | `NoAdmitWhenClosed` |
| `owner-flows-hazard-owner-deadline-shorter` | `flows_bugOwnerDeadlineShorter` | INB-1: GUEST_DIAL_PAIRING_DEADLINE not above GUEST_INBOUND_CONNECT_TIMEOUT: the owner may abandon a dial the guest can still answer | `DialDeadlineAfterGuestReply` |
| `owner-flows-hazard-refusal-registers` | `flows_bugRefusalRegisters` | INB-1 off: a typed admission refusal registers (and closes) the dial slot instead of changing nothing | `TypedRefusalChangesNothing` |
| `owner-flows-hazard-activate-no-guard` | `flows_bugActivateNoGuard` | G-V3 off: activate marks the CID Active without a live control session or while quiesced | `ActivateOnlyWithLiveSession` |
| `fwd-pair-hazard-consume-on-short-send` | `pair_bugConsumeOnShortSend` | EVMOD-ADOPT (consume only what the target accepted) off: a short send consumes the whole peek (on the instance with more units than the pipeline holds: a short send needs a full target) | `UnitsConserved` |
| `fwd-pair-hazard-eof-as-fin-peer-loss` | `pair_bugEofAsFin` | R2-END off: every vsock end is forwarded as a FIN | `NoEofOnPeerLoss` |
| `fwd-pair-hazard-release-keeps-pairs` | `pair_bugReleaseKeepsPairs` | EVMOD-CTL off: the context's release leaves its pairs forwarding | `ReleasedContextHoldsNoPair` |
| `fwd-pair-hazard-lossy-end-record` | `pair_bugLossyEndRecord` | EVMOD-REC off: an end record may be dropped | `OneEndRecordPerPair` |
| `fwd-pair-hazard-consume-partial-frame` | `pair_dhazConsumePartialFrame` | EVMOD-DGRAM off: a datagram is consumed when only part of its frame was accepted; the next datagram's items then join the cut frame (three datagrams in one direction) | `DatagramsOnceInOrder` |
| `fwd-pair-hazard-shutdown-on-callback-delivery` | `pair_liveShutdownOnCallback` | ADR-0183 off, on the liveness instance: the target is shut in the callback, so the units queued behind the early FIN are stranded | `EveryUnitDelivered` |
| `fwd-pair-hazard-check-then-hook` | `pair_bugCheckThenHook` | EVMOD-PAIR off: attach reads the half's state and installs its callbacks in a later step (the transition between them is recorded by neither; the unclassified_eof alarm then aborts the pair) | `AttachTimeEndClassifiedOnce` |
| `fwd-pair-hazard-holder-trusts-read` | `pair_bugHolderTrustsRead` | EVMOD-STREAM-END off: the GuestStream reports the holder's read result (0 → clean), not the watch's | `HolderOutcomeFromWatch` |
| `fwd-pair-hazard-ended-attach-graceful-close` | `pair_bugEndedAttachGracefulClose` | EVMOD-ATTACH-END off: on HalfEnded the owner closes the surviving TCP half without SO_LINGER{1,0} (a FIN, not a reset) | `EndedHalfNeverEndsClean` |
| `fwd-pair-hazard-watch-abort-shuts-vh` | `pair_bugWatchAbortShutsVh` | WATCH-ABORT off (the rejected EVMOD-WATCH-SHUT): the owner's abort of a watch shuts V_h | `WatchAbortLeavesHolderSocket` |
| `fwd-pair-hazard-drop-without-abort` | `pair_bugDropWithoutAbort` | EVMOD-STREAM-ABORT (T-6) off: the holder's drop only closes V_h; the forwarder's reference keeps the socket open (P-70 § 4.4) | `NoLiveWatchAfterDrop` |
| `cid-lease-hazard-release-before-vmm-outlives` | `lease_bugReleaseBeforeVmm` | release-last off: the lease is released while the VMM still holds the device | `LeaseOutlivesVmm` |
| `cid-lease-hazard-assign-before-reclaim` | `lease_bugAssignBeforeReclaim` | NO-SURVIVE off: assign runs before boot reclamation killed the previous process's VMMs | `NoLaunchClash` |
| `cid-lease-hazard-reset-reboots` | `lease_bugResetReboots` | RESET-EXIT off: a guest reset reboots the guest inside the same VMM | `GuestResetEndsVmm` |
| `cid-lease-hazard-release-unreaped-at-stop` | `lease_bugReleaseUnreapedAtStop` | decision 12 off: the stop of an unreaped VMM frees its lease with the stop while the VMM still holds the CID's device | `LeaseOutlivesVmm` |
| `cid-lease-hazard-remove-scope-while-populated` | `lease_bugRemoveScopeWhilePopulated` | decisions 16 and N-1 off: the node-wide pass loses its `populated 0` wait, so it removes every scope, under a stuck task, and its absence releases the lease while the VMM holds the device | `LeaseOutlivesVmm` |
| `cid-lease-hazard-release-before-own-boundary` | `lease_bugReleaseBeforeOwnBoundary` | queued reclaim off: the reclaim runs at the tick, before the tick's own action passed its boundary | `run StopTickWithAnAbsentScopeLateHolderReleasesItOnlyWhenTheOwnTeardownReturns` |
| `cid-lease-hazard-launch-before-record` | `lease_bugLaunchBeforeRecord` | decision N-2 off: the VMM exists before its address is recorded; a crash during guest boot leaves an orphan boot reclamation cannot reserve | `NoLaunchClash` |
| `cid-lease-hazard-crash-forgets-stop` | `lease_bugCrashForgetsStop` | T-5 ruling off: a serve crash forgets the stop intent, so a stopped workload is placed again after the restart | `StoppedWorkloadNotPlaced` |
| `cid-lease-hazard-retry-off-by-one` | `lease_bugRetryOffByOne` | RESTART-SSOT off (retryOffByOne): the full pre-fix `restart_status_for_alloc` as the restart decision — restart iff attempts + 1 < CEILING, with no exemptions | `ExhaustsOnlyAtCeiling` |
| `cid-lease-hazard-reclaim-not-exempt` | `lease_bugReclaimNotExempt` | RESTART-SSOT off (reclaimNotExempt): only the platform-reclaim exemption removed | `ExhaustsOnlyOnACrashClassFailure` |
| `cid-lease-hazard-crash-loses-placed-generation-run` | `lease_conf_bugCrashLosesPlacedGeneration` | pending GH #325 off (crashLosesPlacedGeneration): its named run is the teeth for `lease_conf_325` | `run RedeployLeasedAtServeCrashIsPlacedAgain` |
| `cid-lease-hazard-assign-split` | `lease_bugAssignSplit` | ADR-0156 off: the next-fit assign walk is not one step under the pool lock (choose, then take later without a recheck) | `CidUnique` |
| `cid-lease-hazard-refusal-keeps-predecessor-run` | `lease_bugRefusalKeepsPredecessor` | item 7.4 off (refusalKeepsPredecessor): a pool refusal leaves the predecessor held until the next launch. Its run is a `lease_ok` run (three offsets): the teeth for `lease_conf_three` | `run PoolExhaustedRestartCleansThePredecessorThenPlaces` |
| `cid-lease-hazard-terminal-before-release` | `lease_bugTerminalBeforeRelease` | item 7.5 off (terminalBeforeRelease): FinalizeFailed writes the terminal before it releases the lease | `FailedHoldsNoLease` |
| `cid-lease-hazard-tick-during-predecessor-teardown` | `lease_bugTickDuringPredecessorTeardown` | item 7.3 step boundary off (tickDuringPredecessorTeardown): a tick runs while the workload's dispatch is held at a predecessor teardown; Assign from `ended` then overwrites the retiring predecessor lease | `NoUntrackedLease` |
| `quiescence-hazard-bool-latch` | `quiesce_bugBoolLatch` | QHOLD: a boolean latch — the first recovery's restore reopens while the second is still repairing | `NoReopenBeforeRepair` |
| `quiescence-hazard-leak-ignored` | `quiesce_live_bugLeakIgnored` | ADR-0124 (D-UP-3): the supervisor does not consult the leaked-hold count — a leaked hold keeps forwarding quiesced for good | `LeakedHoldEndsInFailStop` |
| `quiescence-hazard-boot-continues` | `quiesce_bugBootContinues` | ADR-0184: boot continues with serve running after a failed write of the shared table | `ServeRunsOnlyWithTable` |
| `quiescence-hazard-quiesce-skips-flows` | `quiesce_bugQuiesceSkipsFlows` | QHOLD: the first hold latches admission but does not abort the open flows | `QuiescedHoldsNoFlow` |
| `quiescence-hazard-drop-decrements-leaked` | `quiesce_bugDropDecrements` | QHOLD (D-UP-3): a dropped hold releases the count (the guard's Drop decrements, besides counting the leak) | `LeakedHoldKeepsForwardingQuiesced` |
| `quiescence-hazard-foreign-decrements` | `quiesce_bugForeignDecrements` | D-UP-4 (PD-1): a restore with a hold another ledger issued is redeemed as the owner's own (decrements the count; admission reopens at zero) | `ForeignRestoreChangesNothing` |
| `quiescence-hazard-foreign-ignored` | `quiesce_live_bugForeignIgnored` | D-UP-4 (PD-1): the supervisor does not fail-stop on ForeignHold — serve keeps running with a composition defect | `ForeignHoldEndsInFailStop` |
| `udp-slots-hazard-claim-split` | `slots_bugClaimSplit` | slot claim is two steps (check, then take) | `SlotHeldOnce` |
| `udp-slots-hazard-keep-frames` | `slots_bugKeepFrames` | P-35: release returns the slot with datagrams still in its socket's queue | `ReleasedSlotCarriesNoData` |
| `udp-slots-hazard-late-paired-by-slot-route` | `slots_bugLatePairedBySlot` | a late Paired is matched by slot, not by flow id | `RouteCurrent` |
| `udp-slots-hazard-ignore-late-paired` | `slots_bugIgnoreLatePaired` | SLOT-ABORT off: a late Paired is dropped silently | `LatePairedAborted` |
| `udp-slots-hazard-keep-frames-on-end` | `slots_bugKeepFramesOnEnd` | U-2 / EVMOD-DGRAM off: Refused / Abort / the pairing deadline leaves the datagrams in the slot socket's queue (it is not discarded at an end of association) | `NoReassociationWithoutNewDatagram` |
| `flow-quota-hazard-count-active-only-bound` | `quota_bugCountActiveOnly` | ADR-0147 off: the quota counts active flows only — a half-closed or ended flow keeps its place but not its count, so one withholding guest holds more than its own quota | `QuotaBound` |
| `flow-quota-hazard-node-wide-quota` | `quota_bugNodeWideQuota` | the quota is per allocation: with one quota for the node, a withholding guest exhausts the node | `QuotaRefusalOnlyAtOwnQuota` |
| `cid-lease-hazard-reclaim-never-completes` | `lease_bugReclaimNeverCompletes` | NO-SURVIVE off (liveness): boot reclamation kills the orphans but never records that it completed, so a waiting workload is never placed | `EventuallyPlaced` |
| `owner-flows-hazard-beacon-driver-stop-keeps-claim` | `flows_bugDriverStopKeepsClaim` | ADR-0157, D-UP-9 off: the launch-end step (driver.stop, or the VM driver's handling of the VMM exit) closes the beacon session but does not release the CID's beacon claim: a claim outlives its launch | `BeaconCurrentLaunch` |
| `owner-flows-hazard-att-a-without-deadline` | `flows_att_a_no_deadline` | ACT-1 (ADR-0380) without its deadline backstop | `ActivationAttemptEnds` |
| `owner-flows-hazard-dead-loss-unprocessed` | `flows_sess_bugDeadLossUnprocessed` | the owner never processes the loss of a session whose VM is gone | `SessionConnectionsResolve` |
| `owner-flows-hazard-beacon-read-stalls` | `flows_beacon_bugReadStalls` | the driver never reads the READY of an accepted beacon connection | `BeaconConnectionsResolve` |
| `fwd-safe-hazard-no-sweep-recheck` | `safe_bugNoSweepRecheck` | EVMOD-SWEEP off (F-S1): a run acts on an end it read with no recorded class without the vsock_table_lock re-check | `NoUnclassifiedEnd` |
| `fwd-safe-hazard-remove-wait-after-free-queued` | `safe_bugRemoveWaitAfterFreeQueued` | the write-space entry removed by the free work after its cancel_work_sync, i.e. after the free work was queued (violates NoTouchAfterFree) | `NoTouchAfterFree` |
| `fwd-safe-hazard-rcu-assign-null` | `safe_bugRcuAssignNull` | rule 2 off (alternative (a)): rcu_assign_pointer(…, NULL) + rcu_dereference | `NoOverrideCallsItself` |
| `fwd-safe-hazard-no-grace-period` | `safe_bugNoGracePeriod` | rule 3 off: no grace period before the free | `NoTouchAfterFree` |
| `fwd-safe-hazard-ctl-queue-outside-rcu` | `safe_bugCtlQueueOutsideRcu` | rule 4 off (alternative (d)): the id looked up under RCU, the work queued after rcu_read_unlock | `NoTouchAfterFree` |
| `fwd-safe-hazard-watch-end-no-id-check` | `safe_bugWatchEndNoIdCheck` | rule 4 off (watch): the override queues the record without checking the id under the lock | `OneEndRecord` |
| `fwd-safe-hazard-no-write-space` | `safe_liveNoWriteSpace` | § Forwarding, Trigger off: the target's write-space wait-queue entry is not added | `StalledPairResumes` |
| `fwd-safe-hazard-no-data-ready` | `safe_liveNoDataReady` | § Forwarding, Trigger off: the source's sk_data_ready is not overridden | `EveryUnitDelivered` |
| `fwd-safe-hazard-no-error-report` | `safe_liveNoErrorReport` | § Forwarding, Trigger off: the source's sk_error_report is not overridden | `SocketEndYieldsRecord` |
| `fwd-safe-hazard-late-clear-pending` | `safe_liveLateClearPending` | the workqueue's clear-before-run replaced by a flag cleared at return (a lost wakeup) | `StalledPairResumes` |
| `fwd-safe-hazard-ctl-abort-no-queue` | `safe_liveCtlAbortNoQueue` | rule 4 / EVMOD-REC off: OVD_FWD_ABORT does not queue the work item | `RequestedAbortEnds` |
| `fwd-safe-hazard-end-split-no-requeue` | `safe_liveEndSplitNoRequeue` | § Order of a pair's end off: the end stops after the unhook and does not requeue for its record and free | `EndProducesRecord` |

Properties with no hazard of their own: `StalledSenderBounded` (the pipeline's capacity is the model's kernel-buffer assumption, `QueuesWithinBounds`; nothing Overdrive does lifts it), `OwnerAbortWritesGuestAbort` and `CleanHalfCloseCompletes`.
The ordering invariants over several units or datagrams (`DeliveredIsInOrderPrefix`, `DatagramsOnceInOrder`,
`FrameNeverSplitAcrossDatagrams`) are vacuous on the one-unit and one-datagram instances; they are checked exhaustively
on the middle-sized instance `pair_mid` (2 units and 2 datagrams in one direction, one fault) and along the named runs
on `pair_conf`. `DatagramsOnceInOrder` has the hazard `fwd-pair-hazard-consume-partial-frame`
(`pair_dhazConsumePartialFrame`, EVMOD-DGRAM off), violated on the three-datagram hazard instance
`pair_dhaz`; on `pair_mid` it holds.
