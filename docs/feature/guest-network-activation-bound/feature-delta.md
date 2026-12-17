# Feature delta — guest-network activation attempt is bounded and event-driven

Wave: DESIGN. Date: 2026-12-01. Decision record: [ADR-0380](../../product/architecture/adr-0380-a-guest-network-activation-attempt-ends-on-readiness-vmm-exit-supersession-or-a-deadline.md) (Accepted 2026-12-11).

**User approval, 2026-12-11:** decisions D1, D2, D3, D4 and D5 (section "Decisions") are approved as written there.
Model: `specs/quint/guest-flow-owner/` (`owner_flows.qnt`, instance `att`, conformance target `flows_att_a`).

## DESIGN

### [REF] Defect and user rulings

`activate_guest_network` (`crates/overdrive-control-plane/src/action_shim/mod.rs`) loops on `GuestNetworkProvisioner::activate`, yielding on
`ControlSessionPending` and `QuiescenceLatched` with no bound. It runs after the Running row and the intercept install, inside the
allocation's convergence lane (ADR-0102), at both call sites: `StartAllocation` (activation after `start_alloc`) and the `RestartAllocation`
successor path. A guest that never opens its session, or a quiescence never lifted, holds the lane forever; stop and node shutdown stall.

**User rulings, recorded** (2026-11-30 and 2026-12-01; binding):

- R-1. Variant **A**, event-driven. The wait ends on the first of: the session is live (then activate), the VMM exits, the launch is
  superseded (ADR-0334 `LaunchSupersession`), a deadline backstop.
- R-2. Named end causes, the model's abstract names: `Failed:Deadline:Pending`, `Failed:Deadline:Quiesced`, `Failed:VmExit`, `Withdrawn`
  (plus the existing `Failed:LeaseRetiring`). Each maps to a real typed error or projection (§ Failure projections).
- R-3. `Withdrawn` ends the attempt without a failure row and leaves the queued stop to proceed. It is reported through the typed outcome
  of C-5 (D3), distinct from a fail-stop end; it is no longer folded into the `Ok(false)` boolean that R-3 first named.

### [REF] Reuse analysis (contract shape per component)

| Component | Disposition | Contract shape | Universe | Assertion mechanism |
|---|---|---|---|---|
| `GuestNetworkProvisioner::activate` (`guest_network.rs:136`, `HostSharedGuestNetworkOwner` `:1091`) | Reused unchanged: non-awaiting, ACTPRIORITY1 order (quiesced, then no session, then activate) | bounded-change: the one CID's phase Provisioned to Active | that CID's `CidState.phase` | acceptance `ActivationWithSessionPendingReturnsPendingThenActivates` (existing) |
| `GuestNetworkProvisioner::await_activation_ready` | **New** (C-1) | pure read (no mutation, no claim) | none | seeded sim: state before equals state after |
| `Driver::await_end_observed` | **New** (C-2) | pure read | none | as above |
| `LaunchSupersession` (`core/traits/driver.rs:306`) | Reused unchanged; new reader (C-3) | pure read | none | existing `SimLaunchSupersession` |
| `GuestNetworkExecGate::claim_release` (`core/guest_network.rs:224`) | Reused unchanged | bounded-change (claim count) | the gate's `active_claims` | existing |
| `activate_guest_network` | Reworked (C-5); returns `ActivationOutcome` instead of `bool` (D3) | bounded-change: calls `activate` only; its only effects are the owner's per-CID Active flag and (via the caller) a Failed row on failure | CID phase; alloc row | `AttemptEndCauses` replay |
| `fail_closed_on_guest_network_activation` | Reused unchanged | bounded-change: existing | existing | existing |
| `ShimError` | One new variant (C-6) | n/a | n/a | exhaustive match compile check |

"No existing alternative" for each new item: the owner has no notify of session or quiescence change (the only `Notify` near it is the EXEC
gate's, which signals gate state, not the CID's session or quiescence, `core/guest_network.rs:44`); `Driver::status()` is not an exit read (below);
the exit-event channel is gated and owned by the exit observer.

### C-1. The owner-side wait — one new method on `GuestNetworkProvisioner`

Chosen: **a new required method on the existing trait**, not a reuse of an existing notify, and not a new trait. Reason: the state that
decides (`CidState.session`, `state.admission`, `phase`) lives under the owner's one state lock; only the owner can wait on a change of it
without polling. The EXEC gate's notify is the wrong source (gate state is a different fact). A separate read-only trait would add a
composition parameter for no gain (the shim already holds the provisioner for `activate`).

```
async fn await_activation_ready(&self, plan: &GuestNetworkPlan);
```

Contract (pinned in the trait's rustdoc):

- **Precondition:** none. Total over every allocation, including unknown or Retiring ones.
- **Postcondition:** resolves at the first instant a call to `activate(plan)` would answer anything other than `ControlSessionPending` or
  `QuiescenceLatched`: the CID's control session is live **and** admission is not quiesced (to be answered `Activated` next), or the CID is
  already Active, Retiring, absent or held by another allocation (`activate` returns `Activated` or an `Err`). The predicate is `activate`'s
  own refusal test, in `activate`'s own priority order (quiesced first), so the two cannot drift.
- **Level, not edge:** resolves immediately if the predicate already holds. Resolves iff the predicate holds at some instant after the call.
  A change between the wait's resolution and the next `activate` is possible; `activate` is the authority and the shim re-parks on a refusal.
- **Cancel-safe.** Takes no EXEC claim, mutates nothing, creates no session or CID entry, and does not end on its own: bounding it is the
  caller's duty (C-5). It never returns an error (the answer's failure modes are `activate`'s).
- **Edge cases:** repeated calls and concurrent waiters on one CID each resolve; a launch replacement (`provision` of the same CID under a new
  launch) is a state change the predicate reads; no lost wake between the predicate read and the registration (the registration precedes the
  read; a DISTILL scenario pins it).
- `activate`'s signature, its non-awaiting contract, `ForwardingActivation` and ACTPRIORITY1 are **unchanged**.

Implementers that must take a position: `HostSharedGuestNetworkOwner`, `SimSharedGuestNetworkOwner`
(`overdrive-sim/src/adapters/guest_network.rs`), `TestSharedOwner` and the test-local provisioners. A test double answers from its scripted
`activate` answer (resolve when the script would no longer refuse). Test-double shape is DISTILL's.

### C-2. The VMM-exit input — one new method on `Driver`

**Finding that drives the shape (read in source).** The VM exit watcher (`run_exit_watcher`, `overdrive-worker/src/vm_driver.rs:2586`)
drains the guest report, which resolves when the VMM ends, and **then parks at the Running-confirmed gate** (`gate_receiver.await`, `:2646`)
until `release_for_exit_emission`. The shim calls `release_for_exit_emission` only after activation succeeds (`action_shim/mod.rs:2535`).
During the activation wait therefore: the `ExitEvent` has not been sent (gated), the exit observer has seen nothing, and the supervision entry
is still `Live`, so `Driver::status()` still answers `Running` (`vm_driver.rs:2262`) for a dead VMM. The existing observation surfaces all
miss the exit. The read must come from the driver, at the point the watcher already knows, before the gate.

```
async fn await_end_observed(&self, handle: &AllocationHandle);
```

Contract (rustdoc on the trait method; **required, no default**, as ADR-0334 required for `start`):

- **Postcondition:** resolves when the driver no longer holds a running workload for `handle`: (a) the driver's exit watcher observed the end
  (for `VmDriver`: the guest report drained, or the VMM ended; a guest reset ends the VMM by `--guest-reset-action exit-vmm`, so it counts), or
  (b) the allocation is not supervised (stopped, ended, reclaimed: the cases `status()` answers `NotFound`). Level: immediately if already true.
- **Independent of the exit-event gate.** Resolving neither requires nor causes `release_for_exit_emission`; it does not take, consume, emit
  or reorder an `ExitEvent`; `status()` is unchanged. The level is raised by the watcher **before it parks at the gate**, so a VMM that ends
  during the wait is visible while the gate is still closed. The gate-ordering invariants (no `ExitEvent` before the Running row, EXEC after
  intercept-live and after `Active`) are untouched.
- **Cancel-safe, pure read.** Never errors. For a driver with no separable end observation (a scripted `SimDriver` allocation), the double
  resolves when its scripted exit is raised.
- This is **not** `status()` polling (it reports Running for a dead VMM, above) and **not** a read of the exit-event channel (gated, single
  consumer owned by the exit observer, `take_exit_receiver`).

Fallout: every `impl Driver` takes a position: 33 real `Driver` implementers in the tree (1 production, `VmDriver`; 8 in `overdrive-sim`,
including `SimDriver`; 24 in `overdrive-control-plane` `cfg(test)` and quint modules and tests), almost all test doubles. The `quint_connect::Driver`
conformance drivers are a different trait and are not counted. `PacedDriver` and `StartFaultDriver` wrap `SimDriver` and **forward** the method to it.
**Decision D1 (approved 2026-12-11):** a required `Driver` method with no default, because a default would silently never resolve (ADR-0334's
reasoning), and because during the wait `status()` reports `Running` for a dead VMM (`vm_driver.rs:~2262`: the entry stays `Live` until the
exit gate releases).

### C-3. The supersession input

`LaunchSupersession` (`is_superseded`, `superseded`) is already in scope at both call sites: `broker.lane_supersession(&workload_id)` at the
start arm (`action_shim/mod.rs:2175`) and `broker.lane_supersession(&prior_row.workload_id)` at the restart arm (`:2772`). The activation
helper takes it as a required `&dyn LaunchSupersession` parameter at both sites (no default, no optional).

**This extends ADR-0334.** ADR-0334 pins the observation points inside `Driver::start` only (its step boundaries, claim poll and boot wait),
and the model's ACT-A2 records that `activate_guest_network` does not read it today. The extension: the activation wait is a third place a
launch observes the signal. Observation points: at each step boundary after a refusal, and inside the park (via `superseded()`), exactly the
model's `AttemptNext` and `AttemptWake`. ADR-0334's other rules carry: a superseded outcome is clean, an effect already running is not
interrupted (`activate` is a short lock-only call under the EXEC claim and is **never** raced against the signal), and a superseded
restart successor still runs the exact-old predecessor cleanup (ADR-0106). ADR-0334 carries a dated one-line pointer to ADR-0380 for the
extended observation points (2026-12-11).

### C-4. The deadline

Value: **`VM_BOOT_DEADLINE` (30 s)**, the one item, read by the shim, not copied. Today the constant is private to `overdrive-worker`
(`vm_driver.rs:67`); the control plane depends on `overdrive-worker`, but the contract is "one definition of this value read by both the VM
driver and the shim"; its home is the crafter's choice. **No second constant or alias** (an alias is a second name that can diverge).
Justification of reuse (R-ruled): the wait that follows READY is the same class of bounded guest wait as the boot wait, a hung guest ends in
the same time, and the exposure this adds to a stop is bounded by supersession, not by the deadline.

Source and measurement: the injected `Clock` (`dispatch`'s `clock: &dyn Clock`, in scope at both sites), a sleep, never `Instant::now`.
**One timer armed once at the attempt's start**, not re-armed per iteration or per wake (the model's `dlExp` fires once while the attempt
runs); measured from the attempt's start, not from the last refusal. It is Overdrive's own timer, so liveness may assume its fairness (ACT-A4).
Hardcoded with no config surface: **Decision D5** (approved 2026-12-11; a scope limitation per `.claude/rules/design.md`, tracked by
GitHub issue [#416](https://github.com/overdrive-sh/overdrive/issues/416)).

### C-5. The attempt's behaviour (observable contract)

One attempt per `activate_guest_network` call. Observable behaviour, in order:

1. Arm the deadline (C-4). Wait for the EXEC claim (`claim_release`); `None` (fail-stop) ends the attempt as today: outcome `FailStopped`,
   event `guest_network.activation_withheld` with `reason = "fail_stop"`. The claim wait is bounded by the supervisor's own recovery deadline
   (`SHARED_NETWORK_RECOVERY_DEADLINE`, 5 s, `control-plane/lib.rs:~1172`; on expiry the node fail-stops and `claim_release` returns `None`) and
   is **not** raced against the inputs below. `BootClosed` is unreachable by dispatch, because `open_after_boot` runs before the router
   (`lib.rs:~5083-5088`). **Decision D2 (approved 2026-12-11).**
2. Call `activate(plan)` under the claim; drop the claim; this call is the attempt's only effect and is never cancelled.
3. `Activated` ends the attempt with outcome `Activated`. An `Err` ends it as today (`ShimError::GuestNetwork`, including `Failed:LeaseRetiring`).
4. On `ControlSessionPending` or `QuiescenceLatched`, remember which (it names the deadline cause). At this step boundary evaluate, in this
   precedence, and end on the first that holds: **supersession raised** then `Withdrawn` (outcome `Withdrawn`, event `guest_network.activation_withheld`
   with `reason = "superseded"`); **end observed** then `Failed:VmExit`; **deadline expired** then `Failed:Deadline:Pending` or
   `Failed:Deadline:Quiesced`.
5. Otherwise park until the first of: supersession, end observed, deadline, `await_activation_ready`. On wake apply the same precedence
   (supersession first, then end observed, then deadline); if only readiness fired, return to step 1. There is **no `yield_now` and no poll**.

The precedence is the model's (`AttemptNext`, `AttemptWake`: supersession, exit, deadline). The first `activate` is made with no prior check,
as in the model (`AttemptBegin` then `AttemptTry`).

**Typed outcome (interface contract, D3, approved 2026-12-11).** `activate_guest_network` returns
`Result<ActivationOutcome, ShimError>` instead of `Result<bool, ShimError>`. `ActivationOutcome` is a closed enum local to the action shim
with exactly three variants: `Activated` (forwarding is Active; the caller continues), `Withdrawn` (the launch was superseded; no failure,
no row), and `FailStopped` (the EXEC claim was refused at fail-stop; the node is ending). It has a label-owning `as_str()` giving the
`reason` field of `guest_network.activation_withheld` for the two withheld variants (`"superseded"`, `"fail_stop"`). The caller matches it
exhaustively, with no wildcard arm.

Caller behaviour, per site:

- **`StartAllocation` site:** `Activated` continues; `Withdrawn` and `FailStopped` both return `Ok(())` as `Ok(false)` does today (no
  predecessor exists; the queued stop or the node shutdown proceeds).
- **`RestartAllocation` site:** `Activated` continues; `Withdrawn` runs `finish_restart(Ok(()), ...)`, so the exact-old predecessor cleanup runs
  (ADR-0334: a superseded launch never skips its predecessor's cleanup); `FailStopped` returns `Ok(())` without `finish_restart`, keeping
  today's deliberate abandon-to-shutdown (`cleanup = "abandoned_to_shutdown"`, `lib.rs:~1773, 1799, 2025, 2083`). Today's
  `Ok(false) => return Ok(())` (`action_shim/mod.rs:~3128-3135`) skips `finish_restart` for both; that is the defect fixed here.

### C-6. Failure projections

| Model cause | Projection |
|---|---|
| `Failed:LeaseRetiring` | unchanged: `ShimError::GuestNetwork`, then `fail_closed_on_guest_network_activation`: `TransitionReason::WorkloadNetnsProvisionFailed { stage: "guest_network_activate", detail }` (G-V2/G-V3) |
| `Failed:Deadline:Pending` | **new** `ShimError::GuestActivation(GuestActivationFailure::DeadlineWhilePending)`, then the same fail-closed path and reason |
| `Failed:Deadline:Quiesced` | **new** `GuestActivationFailure::DeadlineWhileQuiesced`, same path |
| `Failed:VmExit` | **new** `GuestActivationFailure::VmmExited`, same path (**D4**: the exit kind and OOM facts computed in `run_exit_watcher` are not carried; the stderr tail is not lost, it is always `None` at this point, `vm_driver.rs:~2677`) |
| `Withdrawn` | no error, no row write: outcome `ActivationOutcome::Withdrawn` (C-5); the Running row stays, the queued stop tears the allocation down |

`GuestActivationFailure` is a closed enum local to the action shim with a label-owning `as_str()` (rust.md "Label enums own their string"),
carrying the allocation id; `ShimError` gains exactly one `#[from]` variant for it. It is **not** a new `GuestNetworkError` variant: that
enum is the owner's and the pool's closed vocabulary (C6c), and a shim-side time or VM-state cause is not an owner failure. It is not flattened
to `internal(String)`. `Display` names the cause and its consequence; it becomes the existing row's `detail`. No new `TransitionReason`.
The fail-closed path already stops the driver, retires the lease, stops the mTLS intercept and tears the network down; it is unchanged.

### C-7. Conformance mapping (for `flows_att_a_conf`)

The driver lives in the owning crate (`overdrive-control-plane`, `src/action_shim/`, `#[cfg(all(test, feature = "integration-tests"))]`),
holds the production shim function and the production owner (`HostSharedGuestNetworkOwner` over `Sim*` driven ports) as fields, and replays
`flows_att_a` (`REC = true` main to be created by the modeler: § Spec changes). Action to driving port:

| Model action | Driving port the handler calls |
|---|---|
| `Provision`, `Teardown`, `Release`, `Activate*` (owner's answer) | not stimuli: `provision` is the owner port; `Activate*` are the owner's answers to the shim's own call, produced by the shim, never injected |
| `AttemptBegin` | spawn the production `activate_guest_network` with the owner, the EXEC gate wiring, a `SimLaunchSupersession`, a `Driver` double and `SimClock` |
| `AttemptNext`, `AttemptWake`, `AttemptStutter` | no stimulus: the handler polls the attempt future to its next park or end (the shim's own steps); the next state is compared |
| `Quiesce`, `Restore` | `GuestNetworkOwner::quiesce`, `restore` (existing; `quint_quiescence.rs`) |
| `GuestOpenSession`, `WorkloadOpenSession`, `HostAcceptSession`, `HostReadOpen`, `HostClaimSession`, `HostSessionLoss`, `HostDeadSessionLoss`, `GuestSessionLossObserved` | the existing owner-flows mappings (`guest_network/quint_owner_flows.rs`) |
| `Supersede` | raise the `SimLaunchSupersession` handed to the shim |
| `DeadlineFires` | advance `SimClock` by the deadline (the timer is the shim's own, armed on that clock) |
| VMM exit (`vmUp` false) | the `Driver` double's scripted exit (its `await_end_observed` resolves) |

State projection (every accessor pinned; none reads driver bookkeeping):

| Model variable | Accessor |
|---|---|
| `alloc` | the owner's pinned CID projection (QPROJ-2/3, existing owner conformance accessor) |
| `sessLive` (`sess`, `gSess`) | the owner's session projection (QPROJ-5, existing) |
| `quiesced` | the owner's admission/latch projection (`quint_quiescence.rs` `latch`, existing) |
| `att` end values (`Activated`, `Failed:*`, `Withdrawn`) | the attempt future's resolved value: `Ok(ActivationOutcome::Activated)`, `Err(ShimError::GuestNetwork)`, `Err(ShimError::GuestActivation(..))`, `Ok(ActivationOutcome::Withdrawn)` |
| `att` while running (`ready`, `refused*`, `parked*`) | projected as one `running` value: **spec change S-2** |
| `sup` | `LaunchSupersession::is_superseded()` on the signal the shim holds (the port's own accessor) |
| `vmUp` | the `Driver` double's end level, read through `await_end_observed` polled once (resolved = down) |
| `dlExp` | model-only (a timer ghost); its consequence is the end cause |

**No `Sim*` internal is read.** `sup` and `vmUp` read the port accessors the shim itself reads, not the double's records; no arbiter exception is invoked.

### [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Per-CID `Active` flag | owner's `activate` | flows may be paired; dials to declared ports may be attempted | live control session, no quiescence | READY, Running, intercept-live |
| Guest command release (EXEC) | VM driver under the EXEC claim | the workload starts only after forwarding is Active | `Active` (this feature adds only its time bound) | Running row, Service `Stable` |
| Running row | action shim | the VMM booted and READY was received | `driver.start` result | activation, EXEC |
| Exit-event gate | VM driver watcher | no `ExitEvent` before the Running row (and, by order, before activation) | `release_for_exit_emission` | `await_end_observed` (must not be gated by it) |
| Convergence lane | convergence owner (ADR-0102) | one open evaluation per target | lane tick; supersession (ADR-0334) | — |

#### Gate G-1 — activation attempt bound

- **Existing evidence:** ADR-0131; G-V2 and G-V3 of `docs/feature/netns-density-295/feature-delta.md`; ACTPRIORITY1 (approved 2026-10-26);
  ADR-0334. Production path: `StartAllocation` / `RestartAllocation` arm, `mtls_lifecycle.start_alloc` success, then
  `activate_guest_network`, then `on_alloc_running` and `release_for_exit_emission`.
- **Owner:** `activate_guest_network` (the shim) decides when the attempt ends; the owner's `activate` decides whether forwarding is Active.
- **Promise:** every attempt ends in bounded time with `Activated`, a named failure, or `Withdrawn`; the allocation lane is held at most that long.
- **Affected state:** the activation attempt only (and, for a failure, the allocation's row through the existing fail-closed path).
- **Failure projection:** § C-6. Unavailable owner state: a refusal then a park. Timeout: `Deadline:*`. Malformed: n/a (typed enums). Duplicate
  waiters: each resolves. Cancelled: `Withdrawn` is the only cancellation and only at a step boundary or park. Disconnected guest session:
  the owner's session returns to pending; the attempt re-parks.
- **Explicitly unaffected:** READY (reached before the attempt), the Running row (already durable; a failure writes a later `Failed` row,
  `Withdrawn` writes nothing), intercept-live, other allocations' EXEC, `activate`'s non-awaiting contract, ACTPRIORITY1, the exit-event
  gate's order.
- **Ordering:** `start_alloc` Ok, then the attempt, then `on_alloc_running`, then `release_for_exit_emission`. One deadline budget, armed
  once; it is not multiplied by iterations and is not added to the boot wait's own budget (a separate timer of the same value).
- **Counterexample:** moving the bound into `Driver::start` or READY would make READY depend on the host owner (G-V3's counterexample) and
  would end the boot wait on a fact (session live) that is not a boot fact.
- **Evidence lane:** Quint `flows_att_a` conformance; seeded sim for the composed shim and owner; Tier 3 (`workload stop` issued during the
  wait returns after the attempt ends) via `serve` + `deploy`.

### [REF] Formal protocol model

Specification: `specs/quint/guest-flow-owner/` instance `att`. Critical scenario to named run (all on `flows_att_a`):
happy path `ActivationSucceedsWhenTheSessionIsAlreadyLive`; guest never opens `ActivationEndsWhenTheGuestNeverOpensItsSession`; quiescence
never lifted `ActivationEndsWhenQuiescenceIsNeverLifted`; session opens in time `ActivationActivatesWhenTheSessionOpensWithinTheBound`;
supersession `ActivationIsWithdrawnWhenTheLaunchIsSuperseded`; VMM exit `ParkedActivationEndsWhenTheVmmExits`. Hazards:
`owner-flows-hazard-att-today-spins` (the defect), `owner-flows-hazard-att-a-without-deadline`. Assumptions ACT-A1..A4 are discharged:
ACT-A1 by ADR-0102 (implemented); ACT-A2 by C-3; **ACT-A3 by C-2** (it was "not in the design today"); ACT-A4 by C-4. Kernel behaviour: **none
claimed** (no `vendors/linux` citation is needed; every input is user-space state of the owner, the driver or the clock).

### Boundary scenarios and DISTILL test obligations

Each row: contract, production owner path, fault stimulus, outcome oracle, tier. Seeded `overdrive-sim` with the seed printed on failure
unless stated.

| # | Scenario (boundary scenario #) | Stimulus | Oracle |
|---|---|---|---|
| T-1 | gate available (1): session already live | none | `Activated`; CID Active; EXEC released afterwards |
| T-2 | session opens within the bound (1) | guest opens its session while parked | attempt resumes without yield, activates, `Activated` |
| T-3 | guest never opens its session (2) | none; advance `SimClock` to the deadline | `Err(GuestActivation::DeadlineWhilePending)`, Failed row `WorkloadNetnsProvisionFailed` stage `guest_network_activate`, lane released |
| T-4 | quiescence never lifted (2) | quiesce; advance to the deadline | `DeadlineWhileQuiesced` |
| T-5 | quiescence lifted in time (1) | `restore` while parked | activates |
| T-6 | VMM exits while parked (2) | raise the double's exit | `VmmExited` projection **before** any `ExitEvent`; the exit-event gate stays closed; no `release_for_exit_emission` call |
| T-7 | superseded while parked (2, 4) | raise the signal | `Withdrawn`, no row written, queued stop tears down; the restart site runs `finish_restart(Ok(()), ..)` (predecessor cleanup) (D3) |
| T-7b | fail-stop at the restart site (D3) | the EXEC claim is refused at fail-stop | `FailStopped`; `finish_restart` not run; `cleanup = "abandoned_to_shutdown"` unchanged |
| T-8 | unrelated state (3) | other allocation's EXEC and Active; a Service `Stable` | unchanged by this attempt's end |
| T-9 | late success cannot resurrect (4) | session opens after `Withdrawn` or after a failure end | CID not Active, no EXEC, no new row overwrites the terminal row |
| T-10 | precedence | supersession and exit and deadline raised together | `Withdrawn`; then exit before deadline |
| T-11 | session loss and reconnect (5) | session lost between the wake and the next `activate` | attempt re-parks (no spin: the count of owner calls equals the count of state changes); deadline not re-armed |
| T-12 | no lost wake | state change between the owner's predicate read and its waiter registration | wait resolves |
| T-13 | feature disabled (6) | node composes no guest network (`guest_network` None or no plan) | the pre-feature path is unchanged; no timer armed, no wait method called |
| T-14 | exit read independent of the gate | VMM ends before `release_for_exit_emission` | `await_end_observed` resolves; `status()` still `Running`; `ExitEvent` still arrives only after the release |
| T-15 | no spin | hung guest, VMM up | zero owner calls between the first refusal and the deadline except those caused by state changes; stop issued mid-wait returns at supersession, not at the deadline (Tier 3 through `serve` + `deploy`, `cargo xtask metal run`) |
| T-16 | Quint conformance | `flows_att_a_conf`: every `#[quint_test]` named run above plus `#[quint_run]` | per C-7 |
| T-17 | typed error taxonomy | each of three causes | `matches!` on `ShimError::GuestActivation(..)` variant, never `Display` |

### Changed assumptions

- ADR-0334: its observation points ("inside `Driver::start`") gain the shim's activation wait (C-3).
- G-V3 failure projection "`QuiescenceLatched` / `ControlSessionPending` retry within the existing budget" gains the budget it never had: the
  deadline (C-4). ACTPRIORITY1 is not changed.
- ACT-A3 was "not in the design today": it is now C-2.

### Decisions (approved by the user, 2026-12-11)

**D1 — the VMM-end read is a new required `Driver` method.** Approved. `Driver::await_end_observed` has no default. Reason: the shim must
learn that the VMM ended while the exit event is gated behind the activation it is waiting on, and `status()` answers `Running` for a dead VMM
during the wait (`vm_driver.rs:~2262`). Rejected: (b) a narrow capability passed to the shim beside the EXEC gate (new composition plumbing and
no per-handle semantics); (c) a default-provided method (a default silently never resolves, ADR-0334). Fallout: 33 `Driver` implementers (C-2);
`PacedDriver` and `StartFaultDriver` forward to `SimDriver`.

**D2 — the EXEC-claim wait stays outside the race.** Approved. `claim_release` is bounded by `SHARED_NETWORK_RECOVERY_DEADLINE` (5 s,
`control-plane/lib.rs:~1172`; expiry fail-stops and `claim_release` returns `None`), and `BootClosed` is unreachable by dispatch (`open_after_boot`
runs before the router, `lib.rs:~5083-5088`). Rejected: racing it against supersession and end-observed (one more `select` arm and model phase
for a wait that is already bounded). Spec follow-up S-5 is therefore not needed.

**D3 — a withdrawn outcome is distinct from a fail-stop outcome.** Approved. The typed outcome is `ActivationOutcome` (C-5). At the restart
site `Withdrawn` runs `finish_restart(Ok(()), ..)`, and `FailStopped` keeps today's abandon-to-shutdown. Rejected: running `finish_restart`
for every `Ok(false)` (it would also change the deliberate fail-stop behaviour) and keeping the boolean (it cannot tell the two apart).

**D4 — `Failed:VmExit` fails closed with `VmmExited`.** Approved. The exit kind and OOM facts computed in `run_exit_watcher` are not carried;
the stderr tail is not lost (it is always `None` there, `vm_driver.rs:~2677`). Rejected: releasing the exit gate early so the exit observer
authors the crash row (it breaks EXEC-after-Active ordering and writes the beacon to a dead VM).

**D5 — the 30 s deadline has no config surface (a scope limitation).** Approved. Tracked by GitHub issue [#416](https://github.com/overdrive-sh/overdrive/issues/416).

### Spec changes needed (`quint-modeler`; the spec was not edited; S-1 to S-4 are pending)

- S-1. Create the conformance main `flows_att_a_conf` (`REC = true`, `CFG = "att"`, `OFF = Set("attA")`) and list it in the README's
  conformance table; name its `Config::nondet` path. `flows_att_a` is `REC = false` today.
- S-2. Collapse the attempt's in-flight phases for projection: either mark `ready`, `refusedP`, `refusedQ`, `parkedP`, `parkedQ` as one
  `running` value in the projection, or state in the README that the driver compares only `none`, `running` and the ends (C-7).
- S-3. README: ACT-A3 and ACT-A2 discharged by this delta (C-2, C-3); add assumption ACT-A5, "`claim_release` resolves or fail-stops in
  bounded time" (D2: bounded by `SHARED_NETWORK_RECOVERY_DEADLINE`), and ACT-A6, "the owner's wait resolves at `activate`'s own refusal predicate" (C-1).
- S-4. Optional, no check changes: `activatable` is stated for a Provisioned CID; the contract also resolves for Active, Retiring, absent
  (unreachable in the model because `Teardown` is disabled during an attempt, a superset in production).

### [REF] External integrations

None. No contract tests are required.

### [REF] Architecture enforcement (Rust)

- A trybuild or compile-time check is not needed: both new methods are required trait methods, so a missing implementation is a compile error.
- `dst-lint` already scans `overdrive-control-plane` for `Instant::now`, `tokio::time::sleep` and `yield_now`-style workarounds in core paths
  (the deadline is read through the injected `Clock`); a grep-level review check that `activate_guest_network` contains no `yield_now`.
- Earned Trust: the new reads are pure observations over in-process state, not adapters of an external dependency; no new `probe()`. The
  behaviour they rely on (the watcher raising the end level before the gate) is covered by T-14, a behavioural check, and by the `flows_att_a_conf`
  replay.

### [REF] C4 — component view of the activation wait

```mermaid
C4Component
  title Activation attempt — components (L3)
  Container_Boundary(cp, "overdrive-control-plane") {
    Component(shim, "activate_guest_network", "action shim", "Runs one attempt per launch")
    Component(owner, "HostSharedGuestNetworkOwner", "guest-network owner", "Answers activate, wakes waiters on session or quiescence change")
    Component(gate, "GuestNetworkExecGate", "EXEC gate", "Serializes activation with quiescence")
    Component(lane, "LaunchSupersession", "lane signal", "Raised by stop, restart or shutdown")
  }
  Container_Boundary(w, "overdrive-worker") {
    Component(drv, "VmDriver", "Driver", "Raises the end level before the exit-event gate")
  }
  Component(clk, "Clock", "injected port", "Times the deadline")
  Rel(shim, gate, "claims release from")
  Rel(shim, owner, "calls activate and awaits readiness on")
  Rel(shim, drv, "awaits end observed from")
  Rel(shim, lane, "reads supersession from")
  Rel(shim, clk, "arms its deadline on")
```
