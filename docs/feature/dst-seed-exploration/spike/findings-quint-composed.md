# Findings — V-6: composed DST traces validated against Quint specs (Route A)

**Verdict: WORKS on guard-respecting planners; DOESN'T-WORK for the existing volume schedule and the existing gateway case as written.** Native metal, Linux 7.0.0-44, quint 0.32.0, OpenJDK 21, HEAD `22d9a8f52`. Probe: `spike-scratch/dst-quint-composed-validation/` (`cargo xtask metal run -- bash spike-scratch/dst-quint-composed-validation/run.sh {vol|gw} 100`). The scenario rigs are crate-private; the probe copies them (`volrig.rs`, `gwrig.rs`) and records at the `VolumeBacking` port, a recording `Vmm`, a spawn wrapper, and `application_status()` diffs.

| Spec / input | Verdict | Accepted | Cost per chunk of 10 |
|---|---|---|---|
| `node_volume.qnt`, scripted `volume-no-drain-failure-charges-budget` | WORKS | 100/100 | 4.3–4.6 s |
| `node_volume.qnt`, guard-respecting planner | WORKS | 100/100 | 5.2–6.1 s |
| `node_volume.qnt`, existing schedule (single-writer, data-survives-restart) | DOESN'T-WORK | 39/100, 40/100 | 4.8–5.9 s |
| `gateway_application.qnt`, planner within spec bounds | WORKS | 100/100 (62 distinct sequences) | 2.2–2.7 s |
| `gateway_application.qnt`, existing `generation_lifecycle` case | DOESN'T-WORK | 0/30 | 3.1 s |

Predicted cost 1.5–3 s/trace was high: 0.25–0.6 s/trace inside a chunk; 1.1–2.9 s single-run. Rejected volume traces are exactly those placing `WlStart` over a Pending/Running allocation (spec guard). Gateway rejections: 4th `route_declare` exceeds `MAXR = 3`. Negative controls (repeated `GuestReady` / second `stage`; flipped `claimed` / altered gateway sets) rejected at the mutated step; `quint test` does not name the step — found by prefix re-runs.

## Corrections needed

Volume:
- C1 planner must respect `WlStart`'s guard (no launch over Pending/Running alloc or orphan VMM after `CpCrash`; `budgetMayRestart`). The "second launch while the first runs" attack in `volume-single-writer` can never be a validated trace → needs a ruling.
- C2 held-failure launch maps to `DeviceSlow` (one fault-budget unit) → two `LaunchPoll` → `LaunchHeldFail`; a Held read with dead holder maps to no step; `Drain` precedes `LaunchCheck`.
- C3 one `ensure` call = `LaunchEnsureCreate` + `LaunchEnsureActivate`; create alone only on the parked path.
- C4 environment actions (`VmmSigkill`, `Drain`, `NodeReboot`, `CpCrash`) mapped from the step that invoked them (hooks don't log). `NodeReboot` covers VMM exits + pool reboot + restart. `Drain` with claim Free or VMM alive records no step.
- C5 `alloc` cannot be projected from the `start` outcome alone (Running→Failed after kill, Pending→Terminated after restart); the probe used its own bookkeeping. Accessor must be pinned (untested candidates: `Driver::take_exit_receiver` — needs shim's `release_for_exit_emission`; `Driver::live_allocations`).
- C6 spec has no boot-failure action: 7/60 early traces ended `StartRejected BootDeadlineExceeded` in a long `Pass`; scenarios must play READY within each simulated second, or the spec gains an action.
- C7 state compared at step ends only (a step carries ≤7 actions).
- C8 `exhausted` guarded via `WlStart` enablement (reasoned, not observed); `booting` unobservable at step ends.
- C9 instance params: `NA = max(6, launches in chunk)`, `FB = faults in chunk` (incl. `DeviceSlow`).

Gateway:
- G1 ≤3 `route_declare`, ≤4 stages. G2 restart is a state-only step (19 restarts, generation unchanged; retained connection open untested). G3 a generation appearing directly as Current maps to `stage` + `probe_result(g,true)`. G4 `stage`/`retire` inferred from status diffs. G5 retained request hard-coded `/v1/retained` — planner must target the current Route's path (scenario change). G6 no fault makes a gate fail, so `probe_result(tok,false)` is unexercised.

Not shown: `Safety` rejecting a trace alone; live-holder polls, `VmmSpawnFail`, `LaunchUnavailable`, `Reclaim`, stop/restart actions, `exhausted`, C5 candidates; gateway restart with retained connection, gate failure.

Gate: promote Route A on guard-respecting planners, chunks of 10, after rulings on C1, C5, C6. Metal cleanup: remove `target/spike-v6`, `spike-scratch/dst-quint-composed-validation/out/`, `_apalache-out/`.

## Reference: effect to action mapping

The `dst` binary owns this mapping; the library's `SpecTrace` (feature-delta § "Quint trace validation") carries only the effects in the left column. DELIVER confirms every row against the spec's guards; a row that needs an action the spec lacks, or a guard it cannot satisfy, returns to DESIGN. State is compared at the end of each scenario step.

### `node_volume.qnt`

| Effect | Spec action |
|---|---|
| scenario start; `Declared` | `Init`, `Declare` |
| `LaunchBegun{a}` | `WlStart(a)` |
| `EnsureCreated{a}` with `EnsureActivated{a}` (one `ensure` call) | `LaunchEnsureCreate(a)` then `LaunchEnsureActivate(a)`; `EnsureCreated` alone only on the parked path (`pause_ensure_after_create`) until `resume_ensure` (C3) |
| `ClaimObserved{a, Free}` | `LaunchCheck(a)` |
| `ClaimObserved{a, HeldLive}` and the launch keeps waiting | `LaunchPoll(a)` |
| `ClaimObserved{a, HeldDead}` before the launch bound | no step |
| `VmmCreateAccepted{a}` | `VmmSpawn(a)` |
| `VmmCreateRefused{a}` | `VmmSpawnFail(a)` |
| `GuestReady{a}` | `GuestReady(a)` |
| a held claim whose holder is dead outlasts the launch bound and `StartReturned{a, HeldVolume}` | `DeviceSlow` (one fault-budget unit), two `LaunchPoll(a)`, `LaunchHeldFail(a)` (C2) |
| `StartReturned{a, VolumeUnavailable}` | `LaunchUnavailable(a)` |
| `StartReturned{a, CommandFailed}` | `LaunchCmdFail(a)` |
| `VmmKilled{a}` | `VmmSigkill(a)` |
| `ClaimDrained` (precedes the `LaunchCheck` it enables within a step) | `Drain` |
| `ControlPlaneRestarted` (alone, or the restart half of a crash between create and attach) | `CpCrash` |
| `OrphanReclaimed{a}` | `Reclaim(a)` (guard: the VMM is alive and orphaned, so it follows a `CpCrash` that left it running) |
| `NodeRebooted` | `NodeReboot` |

Instance: the conformance main's parameters; `NA = max(6, launches in the chunk)`; `FB` = the number of `VmmSigkill`, `DeviceSlow`, `LaunchCmdFail`, `CpCrash` and `NodeReboot` actions (the five that draw on the spec's `faults`) in the chunk's largest trace (C9).

### `gateway_application.qnt`

| Effect or status diff | Spec action |
|---|---|
| scenario start | `init` |
| `RouteDeclared` | `route_declare` |
| `RouteWithdrawn` | `route_withdraw` |
| a generation first appears in `application_status()` | `stage` |
| `ProbeReleased{tok}` | `probe_result(tok, true)` |
| `ProbeFailed{tok}` | `probe_result(tok, false)` |
| a generation appears directly as Current in one status read | `stage`, then `probe_result(g, true)` (G3) |
| a draining generation disappears from `application_status()` | `retire(gid)` |
| `ConnectionOpened` | `open_connection` |
| `ConnectionClosed{gid}` | `close_connection(gid)` |
| `GatewayRestarted` | state-only step (G2: 19 restarts left the generation unchanged; a restart while a connection is retained is not shown by the spike, and the first DELIVER run confirms it) |

The planner keeps within `MAXR = 3`, `MAXG = 4`, `MAXC = 2` and addresses each retained request to the current Route's path (G1, G5).
