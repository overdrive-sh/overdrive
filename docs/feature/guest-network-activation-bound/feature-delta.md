# Feature delta — guest-network activation attempt is bounded and event-driven

Wave: DESIGN. Date: 2026-12-01. Decision record: [ADR-0380](../../product/architecture/adr-0380-a-guest-network-activation-attempt-ends-on-readiness-vmm-exit-supersession-or-a-deadline.md) (Accepted 2026-12-11).

**User approval:** decisions D1, D2, D3, D4 and D5 (section "Decisions") are approved as written there (2026-12-11); D6 is approved as written
there (2026-12-17). The amendment of D4 (decisions **1A** and **2A**, with the stderr tail ruled out of scope and the regression tests of
decision 4) was approved by the user on 2026-12-19; see D4, C-2 and C-6. It rests on
`docs/analysis/root-cause-analysis-activation-vmm-exit-drops-exit-facts.md`.
Model: `specs/quint/guest-flow-owner/` (`owner_flows.qnt`, instance `att`, conformance target `flows_att_a_conf`).

## DESIGN

### [REF] Defect and user rulings

`activate_guest_network` (`crates/overdrive-control-plane/src/action_shim/mod.rs:1469`) loops on `GuestNetworkProvisioner::activate`, and on
`ControlSessionPending` or `QuiescenceLatched` does `tokio::task::yield_now()` and retries (`:1501`), with no bound. It runs after the Running
row and the intercept install, inside the allocation's convergence lane (ADR-0102), at both call sites: `StartAllocation` (`:2510`) and the
`RestartAllocation` successor path (`:3128`). A guest that never opens its session, or a quiescence never lifted, holds the lane forever; stop
and node shutdown stall.

**User rulings** (2026-11-30 and 2026-12-01; binding):

- R-1. Variant **A**, event-driven. The wait ends on the first of: the session is live (then activate), the VMM exits, the launch is
  superseded (ADR-0334 `LaunchSupersession`), a deadline backstop.
- R-2. Named end causes, the model's abstract names: `Failed:Deadline:Pending`, `Failed:Deadline:Quiesced`, `Failed:VmExit`, `Withdrawn`
  (plus the existing `Failed:LeaseRetiring`). Each maps to a real typed error or projection (§ C-6).
- R-3. `Withdrawn` ends the attempt without a failure row and leaves the queued stop to proceed. It is reported through the typed outcome of
  C-5 (D3), distinct from a fail-stop end.

### [REF] Reuse analysis (contract shape per component)

| Component | Disposition | Contract shape | Universe | Assertion mechanism |
|---|---|---|---|---|
| `GuestNetworkProvisioner::activate` (`guest_network.rs:159`; host owner `:1065`) | Reused unchanged: non-awaiting, answered in this order (`overdrive-control-plane/src/guest_network.rs:1065-1104`): `Err` (CID absent, held by another allocation, or Retiring), then quiesced, then already Active, then no session (ACTPRIORITY1: quiesced before no session), then activate | bounded-change: the one CID's phase Provisioned to Active | that CID's `CidState.phase` | acceptance `ActivationWithSessionPendingReturnsPendingThenActivates` (existing) |
| `GuestNetworkProvisioner::await_activation_ready` | **New** (C-1) | pure read (no mutation, no claim) | none | seeded sim: state before equals state after |
| `Driver::await_end_observed` | **New** (C-2); amended 2026-12-19: returns `EndObservation` | pure read (no mutation, no claim); returns facts the driver's watcher already computed | none | as above; the returned facts equal the `ExitEvent`'s `kind` and `oom` for the same end |
| `LaunchSupersession` (`core/traits/driver.rs:306`) | Reused unchanged; new reader (C-3) | pure read | none | existing `SimLaunchSupersession` |
| `GuestNetworkExecGate::claim_release` (`core/guest_network.rs:224`) | Reused unchanged | bounded-change (claim count) | the gate's `active_claims` | existing |
| `activate_guest_network` | Reworked (C-5); returns `ActivationOutcome` instead of `bool` (D3) | bounded-change: calls `activate` only; its only effects are the owner's per-CID Active flag and (via the caller) a Failed row on failure | CID phase; alloc row | conformance replay of `flows_att_a_conf` (T-16) |
| `fail_closed_on_guest_network_activation` | Amended 2026-12-19: selects the row's reason from the cause (C-6); every other step unchanged | bounded-change: existing | existing | existing, plus T-17 and T-18 |
| exit-kind to crash-reason mapping (today private to `exit_observer::classify`) | Amended 2026-12-19: one crate-internal mapping, shared by the exit observer and the fail-closed path (C-6) | pure function | none | the exit observer's existing classification tests; T-17 and T-18 |
| `ShimError` | One new variant (C-6) | n/a | n/a | exhaustive match compile check |
| `VM_BOOT_DEADLINE` | Moved to one shared definition (C-4) | constant | none | compile (one definition) |

No existing alternative for each new item: the owner has no notify of session or quiescence change (the only `Notify` near it is the EXEC
gate's, which signals gate state, `core/guest_network.rs:43`); `Driver::status()` is not an exit read (C-2); the exit-event channel is gated
and owned by the exit observer.

### C-1. The owner-side wait — one new method on `GuestNetworkProvisioner`

A new required method on the existing trait. The state that decides (`CidState.session`, `state.admission`, `phase`) lives under the owner's one
state lock; only the owner can wait on a change of it without polling. The EXEC gate's notify signals a different fact. A separate read-only
trait would add a composition parameter for no gain (the shim already holds the provisioner for `activate`).

```
async fn await_activation_ready(&self, plan: &GuestNetworkPlan);
```

Contract (pinned in the trait's rustdoc):

- **Precondition:** none. Total over every allocation, including unknown or Retiring ones.
- **Postcondition:** resolves iff `activate(plan)` would answer neither `ControlSessionPending` nor `QuiescenceLatched`, evaluated in the order
  `activate` decides (`overdrive-control-plane/src/guest_network.rs:1065-1104`):

  | `activate`'s case, in order | `activate` answers | The wait |
  |---|---|---|
  | CID absent, held by another allocation, or Retiring | `Err` | resolves |
  | admission quiesced | `QuiescenceLatched` | does not resolve |
  | CID already Active (and not quiesced) | `Activated` | resolves |
  | no live control session | `ControlSessionPending` | does not resolve |
  | otherwise (live session, not quiesced) | `Activated` (the activating call) | resolves |
- **Level, not edge:** resolves on its first poll, with no scheduler turn, if the postcondition already holds. Resolves iff it holds
  at some instant after the call. A change between the wait's resolution and the next `activate` is possible; `activate` is the authority and the
  shim re-parks on a refusal. A divergence between the wait and `activate` is a tight loop in the shim, which has no yield; the equivalence above
  is the contract.
- **Cancel-safe.** Takes no EXEC claim, mutates nothing, creates no session or CID entry, and does not end on its own: bounding it is the
  caller's duty (C-5). It never returns an error.
- **Edge cases:** repeated calls each resolve; a launch replacement (`provision` of the same CID under a new launch) is a state change the wait
  observes; no lost wake between the owner's read of its state and the waiter's registration (the registration precedes the read). Two
  concurrent waiters on one CID are not reachable: one attempt runs per allocation inside its convergence lane (ADR-0102), and a restart
  successor starts only after its predecessor's attempt ended.
- `activate`'s signature, its non-awaiting contract, `ForwardingActivation` and ACTPRIORITY1 are **unchanged**.

**Implementers.** Every `impl GuestNetworkProvisioner` takes a position: the production `HostSharedGuestNetworkOwner` and 13 others (listed
below). The list comes from:

```
rg -U -n -o '#\[async_trait[^\]]*\]\s*(pub )?impl\s+(\w+::)*GuestNetworkProvisioner\s+for\s+\w+' crates --glob '*.rs'
```

(`HostSharedGuestNetworkOwner` carries another attribute between `#[async_trait]` and the `impl` (`guest_network.rs:991-993`), so the command does not match it; it is added by hand and the command lists the other 13.)

- `overdrive-sim/src/adapters/guest_network.rs`: `SimSharedGuestNetworkOwner`
- `overdrive-sim/tests/`: `integration/netns_density_node_admission.rs` `LeaseLedger`; `integration/netns_density_reclaim.rs` `RecordingOwner`;
  `acceptance/netns_density_activation_order.rs` `ActivationOwner`; `acceptance/netns_density_retiring_cleanup.rs` `JournalOwner`
- `overdrive-control-plane/src/`: `guest_network/quint_cid_lease.rs` `HeldProvisioner`; `shared_network_test_ports.rs` `TestSharedOwner`;
  `vm_reclamation_boot.rs` `RecordingProvisioner`; `quint_node_volume.rs` `PassThroughProvisioner`
- `overdrive-control-plane/tests/`: `integration/mtls_install_fail_closed.rs` `JournalOwner`; `integration/shared_element_cleanup_failure.rs`
  `RecordingGuestNetwork`; `acceptance/netns_density_guest_network.rs` `ActivationFaultOwner`; `acceptance/capacity_wait_composition.rs` `Ledger`

A test double's `await_activation_ready` peeks at its scripted `activate` answer without consuming it, and resolves exactly when that answer is
neither `ControlSessionPending` nor `QuiescenceLatched`.

### C-2. The VMM-exit input — one new method on `Driver`

**Why the existing surfaces miss the exit.** The VM exit watcher (`run_exit_watcher`, `overdrive-worker/src/vm_driver.rs:2624`) drains the
guest report, which resolves when the VMM ends (`:2640`), and then parks at the Running-confirmed gate (`gate_receiver.await`, `:2690`) until
`release_for_exit_emission`. The shim calls `release_for_exit_emission` only after activation succeeds (`action_shim/mod.rs:2542`, `:3161`).
During the activation wait therefore the `ExitEvent` has not been sent, the exit observer has seen nothing, and the supervision entry is still
`Live`, so `Driver::status()` answers `Running` for a dead VMM (`vm_driver.rs:2279-2289`). The watcher classifies the exit and reads the
cgroup out-of-memory facts before it parks (`:2657-2670`); the fail-closed `Driver::stop` then drops the gate sender, the watcher finds its
entry no longer `Live` (`:2699`) and returns without an `ExitEvent`, so those facts are discarded. The end read carries them (amendment of
2026-12-19, decision 1A).

**Interface contract (amended 2026-12-19).** Two new types in `overdrive-core`, module `overdrive_core::traits::driver`, beside `ExitEvent`;
both derive `Debug, Clone, PartialEq, Eq`. They reuse `ExitKind` and `OomFacts` (the types `ExitEvent` already carries) and invent no parallel
exit or out-of-memory type. `ExitEvent` itself is unchanged.

```
pub struct ObservedExit { pub kind: ExitKind, pub oom: Option<OomFacts> }
pub enum EndObservation { Exited(ObservedExit), NotObserved }

async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation;
```

Contract (rustdoc on the trait method; **required, no default**, as ADR-0334 required for `start`):

- **Postcondition (when):** resolves when the driver no longer holds a running workload for `handle`: (a) the driver's exit watcher observed the end
  (for `VmDriver`: the guest report drained, or the VMM ended; a guest reset ends the VMM by `--guest-reset-action exit-vmm`, so it counts), or
  (b) the allocation is not supervised (stopped, ended, reclaimed: the cases `status()` answers `NotFound`). Level: resolves on its first poll,
  with no scheduler turn, if already true.
- **Postcondition (what).** `Exited(facts)` when the driver's own watcher observed and classified the end: `facts.kind` and `facts.oom` are
  exactly the `kind` and `oom` that watcher puts on the `ExitEvent` for that same end (same classification, same single out-of-memory read;
  `oom` is `None` for "not observed to be out of memory", including a failed read, as `ExitEvent::oom` documents). `NotObserved` when the
  end is known but no classification exists: the allocation is not supervised (never started, stopped, released, reclaimed), a `Starting`
  claim ended by a failed start, or a driver or double with no scripted or watched exit facts. "Ended" and "how it ended" are one atomic
  read: for an `Exited` end the level and the facts are published in one write, so a reader never sees the end without its facts. For
  `VmDriver` the publication follows the classification and the out-of-memory read and precedes the Running-confirmed gate wait; it neither
  waits on the gate nor on the activation attempt. `ExitEvent::intentional_stop` and `stderr_tail` are not part of the value (the tail is out
  of scope, decision 3).
- **Level semantics.** While the allocation stays supervised after its end, every await returns the same value. After supervision leaves
  (`stop`, `release_supervision`) the driver retains nothing (as for `status()`), so a later await returns `NotObserved`. A caller that needs
  the facts keeps the value its resolving await returned; it never re-reads. An end the driver itself causes through `stop` may resolve as
  either value; the shim never reads that case, because supersession takes precedence over the end (C-5 step 4).
- **Non-VM drivers and doubles.** A driver with no exit watcher (no such driver is in the tree today; any future one) returns `NotObserved`
  once the allocation is not supervised. `SimDriver` returns `Exited` with the `kind` it was scripted to exit with and the `oom` its
  `ExitEvent` for that scripted exit carries, when the scripted exit is raised, and `NotObserved` when `stop` or `release_supervision`
  drops the level first. A wrapper double forwards the value unchanged. A scripted double that models an end exposes the facts it scripts
  (`RecordingVmDriver`: the test supplies the `EndObservation` it resolves with).
- **Independent of the exit-event gate.** Resolving neither requires nor causes `release_for_exit_emission`; it does not take, consume, emit
  or reorder an `ExitEvent`; `status()` is unchanged. The gate-ordering invariants (no `ExitEvent` before the Running row, EXEC after
  intercept-live and after `Active`) are untouched.
- **Raised independent of the gate.** For `VmDriver`, the end (level and facts together) is published after `drain_guest_report` resolves and
  the exit is classified, independent of the exit-event gate. Where the publication sits relative to the beacon-writer teardown is the
  crafter's; it must not wait on the gate or on the activation attempt.
- **Cancel-safe, pure read.** Never errors. For a driver with no separable end observation (a scripted `SimDriver` allocation), the double
  resolves when its scripted exit is raised.
- It is not `status()` polling and not a read of the exit-event channel (gated, single consumer owned by the exit observer,
  `take_exit_receiver`).

**Implementers.** Every `impl Driver` takes a position, and after the 2026-12-19 amendment each changes its return type. 36 in the tree (a count of
`async fn await_end_observed` definitions; the earlier count of 34 missed `quint_workload_deletion.rs` and `action_shim/quint_activation_attempt.rs`,
both added below): 1 production (`VmDriver`), 8 in `overdrive-sim` (including `SimDriver`), 27 in `overdrive-control-plane` (test doubles,
`cfg(test)` modules, quint-module doubles and tests). The list comes from:

```
rg -U -n -o '#\[async_trait[^\]]*\]\s*(pub )?impl\s+(\w+::)*(Driver|DriverPort)\s+for\s+\w+' crates --glob '*.rs'
```

The `async_trait` prefix excludes `quint_connect::Driver` (a synchronous, different trait). The list:

- `overdrive-worker/src/vm_driver.rs`: `VmDriver`
- `overdrive-sim/src/adapters/driver.rs`: `SimDriver`
- `overdrive-sim/tests/`: `vm_lifecycle_latency_283_spike.rs` `DelayedDriver`; `acceptance/netns_density_activation_order.rs` `RecordingDriver`;
  `acceptance/service_kind_vm_terminal_invariant.rs` `ProbedVmDriver`; `integration/convergence_admission_stop.rs` `ParkedStopDriver`;
  `integration/service_backend_projection.rs` `ProbedDriver`; `driver_neutral_allocation_replacement.rs` `RecordingDriver`, `OwnerPathDriver`
- `overdrive-control-plane/src/`: `quint_restart_generation.rs` `OutcomeDriver`; `vm_reclamation_boot.rs` `StartRecordingDriver`;
  `action_shim/mod.rs` `RecordingDriver`; `action_shim/guest_activation_acceptance.rs` `RecordingVmDriver`;
  `action_shim/prelaunch_outcome_acceptance.rs` `ScriptedStartDriver`; `action_shim/replacement_acceptance.rs` `RecordingDriver`;
  `reconciler_runtime/probe_count_fixture.rs` `ProbeRunnerDriver`; `worker/quint_hook_ownership.rs` `PacedDriver`;
  `reconciler_runtime/quint_evaluation_wake.rs` `StartFaultDriver`; `quint_workload_deletion.rs` (the driver wrapper at `:516`);
  `action_shim/quint_activation_attempt.rs` (the activation conformance driver's `Driver` double, `:171`)
- `overdrive-control-plane/tests/acceptance/`: `launch_lane_supersession.rs` `RecordingDriver`; `workload_lifecycle_backoff.rs` `AlwaysFailDriver`;
  `netns_density_guest_network.rs` `TraceDriver`; `hooked_driver.rs` `HookedDriver`; `action_shim_crash_observability.rs` `ScriptedDriver`,
  `TerminalFenceDriver`; `vm_reclamation_claim_lifecycle.rs` `ClaimTrackingDriver`; `action_shim_restart_uses_spec_from_action.rs`
  `RecordingDriver`; `lifecycle_broadcast.rs` `AlwaysOkDriver`, `BarrieredOwnerDriver`, `FailingDriver`
- `overdrive-control-plane/tests/integration/`: `restart_generation_invariant.rs` `TraceDriver`; `mtls_install_fail_closed.rs` `JournalDriver`,
  `HoldingReleaseDriver`, `RestartAbortDriver`; `workload_deletion/support.rs` `RecordingDriver`

`PacedDriver` and `StartFaultDriver` wrap `SimDriver` and forward the method to it (as `OutcomeDriver` does for its other methods); every wrapper
returns the inner value unchanged. The doubles that return at once for "no separable end" return `NotObserved`. Direct callers of the read in
tests (`overdrive-worker/tests/acceptance/vm_driver_end_observed.rs`, `overdrive-cli/tests/integration/guest_end_observed_real_vmm.rs`) take
the value. **D1.**

### C-3. The supersession input

`LaunchSupersession` (`is_superseded`, `superseded`) is already in scope at both call sites: `broker.lane_supersession(&workload_id)` at the
start arm (`action_shim/mod.rs:2180`) and `broker.lane_supersession(&prior_row.workload_id)` at the restart arm (`:2779`). The activation
helper takes it as a required `&dyn LaunchSupersession` parameter at both sites (no default, no optional).

This extends ADR-0334. ADR-0334 pins the observation points inside `Driver::start` only; the activation wait is a third place a launch
observes the signal, at the step boundary after a refusal and inside the park (the single select of C-5). ADR-0334's other rules carry: a
superseded outcome is clean, an effect already running is not interrupted (`activate` is a short lock-only call under the EXEC claim and is
**never** raced against the signal), and a superseded restart successor still runs the exact-old predecessor cleanup (ADR-0106).

### C-4. The deadline

Value: **`VM_BOOT_DEADLINE` (30 s)**. Its one definition becomes `pub const VM_BOOT_DEADLINE: Duration` in `overdrive-core`, module
`overdrive_core::traits::vmm` beside `VMM_REAP_BOUND` (`overdrive-core/src/traits/vmm.rs:237`). `overdrive-worker/src/vm_driver.rs` (private
`const` today, `:67`) deletes its definition and imports that one; the shim imports the same item. No second constant and no alias.
Justification of reuse: the wait that follows READY is the same class of bounded guest wait as the boot wait, a hung guest ends in the same time,
and the exposure this adds to a stop is bounded by supersession, not by the deadline.

Source and measurement: the injected `Clock` (`dispatch`'s `clock: &dyn Clock`, in scope at both sites), never `Instant::now`. The attempt
reads `clock.now()` once at its start and fixes `deadline_at = attempt_start + VM_BOOT_DEADLINE`. That instant is measured from the attempt's
start, not from the last refusal, and is never recomputed; the park's `clock.sleep(deadline_at - now)` is only a wake source for that same
instant. It is Overdrive's own deadline, so liveness may assume its fairness (ACT-A4). Hardcoded with no config surface: **D5** (a scope
limitation per `.claude/rules/design.md`, tracked by GitHub issue [#416](https://github.com/overdrive-sh/overdrive/issues/416)).

### C-5. The attempt's behaviour (observable contract)

One attempt per `activate_guest_network` call. Observable behaviour, in order:

1. Read `attempt_start` and fix `deadline_at` (C-4). Wait for the EXEC claim (`claim_release`); `None` (fail-stop) ends the attempt with
   outcome `FailStopped` and the event `guest_network.activation_withheld` with `reason = "fail_stop"`. The claim wait is bounded by the
   supervisor's own recovery deadline (`SHARED_NETWORK_RECOVERY_DEADLINE`, 5 s, `control-plane/lib.rs:1260`; on expiry the node fail-stops and
   `claim_release` returns `None`) and is **not** raced against the inputs below. `BootClosed` is unreachable by dispatch, because
   `open_after_boot` runs (`lib.rs:5192`) before the router is assembled. **D2.**
2. Call `activate(plan)` under the claim; drop the claim. This call is the attempt's only effect and is never cancelled. The first `activate` is
   made with no prior check, as in the model.
3. `Activated` ends the attempt with outcome `Activated`. An `Err` ends it as `ShimError::GuestNetwork` (including `Failed:LeaseRetiring`).
4. On `ControlSessionPending` or `QuiescenceLatched`, remember which (it names the deadline cause), then evaluate **one `biased` select** whose
   arms are polled in this fixed precedence, and take the first that is ready:
   1. **supersession**: `supersession.superseded()` (a level; ready on its first poll if `is_superseded()`) then `Withdrawn`, with the event
      `guest_network.activation_withheld` `reason = "superseded"`;
   2. **end observed**: `driver.await_end_observed(handle)` (a level) then `Failed:VmExit`, carrying the `EndObservation` the read resolved
      with (C-6);
   3. **deadline**: an arm that reads `clock.now()` and is ready at once if `now >= deadline_at`, and otherwise parks on
      `clock.sleep(deadline_at - now)`; ready means `Failed:Deadline:Pending` or `Failed:Deadline:Quiesced`;
   4. **readiness**: `await_activation_ready(plan)` (a level) then return to step 1.
5. Every arm is a level, so a level that is already true resolves on the select's first poll, with no scheduler turn and no park: an
   already-true readiness is taken immediately when no earlier arm holds, and several simultaneously true levels resolve by the precedence
   above (supersession, then end observed, then deadline, then readiness). The deadline is decided by the clock reading, never by the
   readiness of the sleep future. The owner's answer to `activate` and the select's first poll run in one step, with no scheduler turn between them: the model's
   `ActivatePending` and `ActivateQuiesced` end the attempt by that precedence (supersession, then VMM end, then deadline) or park it, and
   `AttemptWake` handles the parked wake. The step boundary and the wake are the same select.
   There is **no `yield_now` and no poll**. Under `SimClock` the sleep parks until the harness advances time, at which point `now()`
   satisfies the level; production uses the same arms with the system clock, so nothing in the shape serves the sim (`development.md`
   § "Production code is not shaped by simulation").

**Typed outcome (interface contract, D3).** `activate_guest_network` returns `Result<ActivationOutcome, ShimError>` instead of
`Result<bool, ShimError>`. `ActivationOutcome` is a closed enum local to the action shim with exactly three variants: `Activated` (forwarding is
Active; the caller continues), `Withdrawn` (the launch was superseded; no failure, no row), and `FailStopped` (the EXEC claim was refused at
fail-stop; the node is ending). The two `reason` values of the withheld event are emitted by the helper at its two decision points. The caller
matches the outcome exhaustively, with no wildcard arm.

`Withdrawn` skips `on_alloc_running` and `release_for_exit_emission` (both run only after `Activated`). The exit-event gate therefore stays
closed, and the queued stop's `VmDriver::stop` dropping the stashed `gate_sender` (`vm_driver.rs:2156`) lets the exit watcher proceed
(`Err(RecvError)` on its `gate_receiver.await`), so the watcher is not stranded.

Caller behaviour, per site:

- **`StartAllocation` site:** `Activated` continues; `Withdrawn` publishes the Running transition's lifecycle occurrence (D6) and returns
  `Ok(())`; `FailStopped` returns `Ok(())` as `Ok(false)` does today (`:2513`). No predecessor exists; the queued stop or the node shutdown
  proceeds.
- **`RestartAllocation` site:** `Activated` continues; `Withdrawn` publishes the successor's Running occurrence (D6), before
  `finish_restart(Ok(()), ...)` runs, so the exact-old predecessor cleanup runs (ADR-0334: a superseded launch never skips its predecessor's cleanup);
  `FailStopped` returns `Ok(())` without `finish_restart`, keeping the deliberate abandon-to-shutdown (`cleanup = "abandoned_to_shutdown"`).
  Today's `Ok(false) => return Ok(())` (`:3132`) skips `finish_restart` for both; that is the defect fixed here.
- **The Running occurrence.** At both sites the Running row's lifecycle occurrence (`write_alloc_lifecycle`'s returned occurrence) is durable
  before activation and is broadcast by `emit_lifecycle_occurrence` only after activation succeeds (`:2550`, `:3162`). `Withdrawn` is an end
  where the allocation really is Running, so the broadcast mirrors the durable row, and the stop that follows reports Running to Terminated
  to live subscribers. `FailStopped` ends the node and publishes nothing. An `Err` end is unchanged: the fail-closed path writes and publishes
  its own Failed transition.

### C-6. Failure projections

| Model cause | Projection |
|---|---|
| `Failed:LeaseRetiring` | unchanged: `ShimError::GuestNetwork`, then `fail_closed_on_guest_network_activation`: `TransitionReason::WorkloadNetnsProvisionFailed { stage: "guest_network_activate", detail }` (G-V2/G-V3) |
| `Failed:Deadline:Pending` | **new** `ShimError::GuestActivation(GuestActivationFailure::DeadlineWhilePending)`, then the same fail-closed path and reason |
| `Failed:Deadline:Quiesced` | **new** `GuestActivationFailure::DeadlineWhileQuiesced`, same path |
| `Failed:VmExit` | **new** `GuestActivationFailure::VmmExited { alloc, end }`, same fail-closed path, with the reason selected from `end` (**D4**, amended 2026-12-19; table below). The stderr tail is out of scope: it is `None` on every VM crash path (`vm_driver.rs:2721`), decision 3 |
| `Withdrawn` | no error, no row write: outcome `ActivationOutcome::Withdrawn` (C-5); the Running row stays, its lifecycle occurrence is published at the call site (D6), and the queued stop tears the allocation down |
| `FailStopped` | no error, no row write, no occurrence published: outcome `ActivationOutcome::FailStopped` (C-5); the node is ending |

`GuestActivationFailure` is a closed enum local to the action shim with exactly three variants, each a struct variant:
`DeadlineWhilePending { alloc: AllocationId }`, `DeadlineWhileQuiesced { alloc: AllocationId }` and, amended 2026-12-19,
`VmmExited { alloc: AllocationId, end: EndObservation }` (the value `await_end_observed` resolved with, C-2). It derives `thiserror::Error`;
its `Display` names the cause and its consequence and becomes the row's `detail`. `VmmExited`'s `Display` keeps the phrase "ended because its
VMM ended" and adds the exit facts when `end` is `Exited` (exit code, signal, out-of-memory kill count and limit) or states that they were
not observed. `ShimError` gains exactly one `#[from]` variant for it.

**The reason `fail_closed_on_guest_network_activation` writes (amended 2026-12-19, decision 2A).** The row is `Failed`; its `detail` is the
cause's `Display` in every branch (this is where the activation stage stays visible). The typed `reason` is selected from the cause:

| Cause | `reason` |
|---|---|
| `VmmExited` with `Exited` and `kind = Crashed` and `oom` present with `oom_kill_count > 0` | `VmOutOfMemory { limit_bytes, oom_kill_count }` |
| `VmmExited` with `Exited` and `kind = Crashed`, otherwise | `WorkloadCrashedImmediately { exit_code, signal, stderr_tail: None }`, `signal` converted as the exit observer converts it |
| `VmmExited` with `Exited` and `kind = CleanExit`, or with `NotObserved` | `WorkloadNetnsProvisionFailed { stage: "guest_network_activate", detail }` as today. A launch that ended before EXEC was released ran no workload, so a clean exit is not a "crash" and is not a `Stopped`; the facts are in `detail` |
| every other cause (`DeadlineWhile*`, `Failed:LeaseRetiring`) | `WorkloadNetnsProvisionFailed { stage: "guest_network_activate", detail }`, unchanged |
| any cause, when mTLS or network teardown also failed | unchanged (`DriverStartFailure` `Unclassified` reason, `detail` naming the primary refusal and each cleanup failure). The cause's `Display` is inside that `detail`, so the exit facts are not lost; the teardown failure dominates the reason class |

`VmOutOfMemory` and `WorkloadCrashedImmediately` have no field for the activation stage, and adding one would change an rkyv-persisted
envelope, so the stage is not in the typed reason: it is in the row's `detail`, and `TransitionReason::human_readable` for these two
reasons does not mention activation. No new `TransitionReason` variant and no field change. The crash classification is **one mapping**: the
`Crashed` arms of `exit_observer::classify` (`exit_observer.rs:613-635`) and the fail-closed path call one crate-internal pure function in
`overdrive-control-plane` mapping `(ExitKind, Option<OomFacts>)` to the crash reason (`None` for `CleanExit`); `classify`'s
`intentional_stop` and `CleanExit` arms stay in `classify`. The function's name and module are the crafter's. No `ExitEvent` is emitted on this
path, so exactly one row (the fail-closed `Failed` row) records the end: no second crash row follows. It is **not** a new `GuestNetworkError` variant: that enum is the owner's and the pool's closed vocabulary (C6c), and a shim-side time or
VM-state cause is not an owner failure. It is not flattened to `internal(String)`. No new `TransitionReason`. The fail-closed path already
stops the driver, retires the lease, stops the mTLS intercept and tears the network down; it is unchanged.

### C-7. Conformance mapping (for `flows_att_a_conf`)

The driver lives in the owning crate (`overdrive-control-plane`, `src/action_shim/`, `#[cfg(all(test, feature = "integration-tests"))]`),
holds the production shim function and the production owner (`HostSharedGuestNetworkOwner` over `Sim*` driven ports) as fields, and replays
`flows_att_a_conf`. Every `#[quint_test]` names one of these ten runs, all declared on `flows_att_a_conf`; `#[quint_run]` randomized traces run
beside them:

| Run | Critical scenario |
|---|---|
| `ActivationSucceedsWhenTheSessionIsAlreadyLive` | happy path: gate available |
| `ActivationActivatesWhenTheSessionOpensWithinTheBound` | session opens within the bound |
| `ActivationActivatesWhenQuiescenceLiftsWithinTheBound` | quiescence lifted in time |
| `ParkedActivationEndsWhenTheVmmExits` | VMM exit while parked |
| `ActivationIsWithdrawnWhenTheLaunchIsSuperseded` | supersession observed at the step boundary |
| `ParkedActivationIsWithdrawnWhenTheLaunchIsSuperseded` | supersession observed while parked |
| `ActivationEndsWhenTheGuestNeverOpensItsSession` | deadline, pending |
| `ActivationEndsWhenQuiescenceIsNeverLifted` | deadline, quiesced |
| `ActivationReparksWhenTheSessionIsLostBeforeActivate` | session loss between wake and activate; the attempt re-parks |
| `LateReadinessAfterTheAttemptEndsIsIgnored` | late success after an end cannot resurrect; the run ends the attempt at the deadline, and a withdrawn end is excluded by the same `AttemptEndCauses` safety property |

Action to driving port:

| Model action | Driving port the handler calls |
|---|---|
| `Provision` | `GuestNetworkProvisioner::provision` on the production owner |
| `VmStart` | the `Driver` double's `start` (the VMM becomes up: its end level is unresolved) |
| `VmStop` | the `Driver` double's scripted VMM end (its `await_end_observed` resolves), plus the existing owner-flows `VmStop` mapping for the owner-side session effect (`guest_network/quint_owner_flows.rs`) |
| `Teardown` | `GuestNetworkProvisioner::teardown` on the production owner (the model enables it only while no attempt is in progress, so the handler never calls it during an attempt) |
| `Release` | the pool's `release` (`guest_network.rs:689`) for the allocation |
| `AttemptTry` (`Activate`, `ActivatePending`, `ActivateQuiesced`, `ActivateRetiring`) | not stimuli: the owner's answers to the shim's own `activate` call, produced by the shim and never injected; the handler polls the attempt future once (the owner's answer and the select's first poll are one step) and compares the next state, which is an ended attempt or a parked one |
| `AttemptBegin` | spawn the production `activate_guest_network` with the owner, the EXEC gate wiring, a `SimLaunchSupersession`, a `Driver` double and `SimClock` |
| `AttemptWake` | no stimulus: the handler polls the parked attempt future to its next park or end (the shim's own step); the next state is compared |
| `Quiesce`, `Restore` | `GuestNetworkOwner::quiesce`, `restore` (existing; `quint_quiescence.rs`) |
| `GuestOpenSession`, `WorkloadOpenSession`, `HostAcceptSession`, `HostReadOpen`, `HostClaimSession`, `HostSessionLoss`, `HostDeadSessionLoss`, `GuestSessionLossObserved` | the existing owner-flows mappings (`guest_network/quint_owner_flows.rs`) |
| `Supersede` | raise the `SimLaunchSupersession` handed to the shim |
| `DeadlineFires` | advance `SimClock` by the deadline (the shim's deadline is read from that clock) |

No spec action in `lifeStep` or `attStep` is left to a silent `_` arm: an unmapped action fails the driver naming the action.

State projection (every accessor pinned; none reads driver bookkeeping). `sup` and `vmUp` are **model-only inputs**: the driver itself applies
the `Supersede` and VMM-exit stimuli, and does not project them back (a projection of a stimulus the driver injected compares the model with
itself). Only `attView`, `alloc`, `sessLive` and `quiesced` are compared, each through the owner's or the shim's pinned accessor:

| Model variable | Accessor |
|---|---|
| `alloc` | the owner's pinned CID projection (QPROJ-2/3, existing owner conformance accessor) |
| `sessLive` (`sess`, `gSess`) | the owner's session projection (QPROJ-5, existing) |
| `quiesced` | the owner's admission/latch projection (`quint_quiescence.rs` `latch`, existing) |
| `attView` (`none`, `running`, and the end values `Activated`, `Failed:*`, `Withdrawn`) | the attempt future's state: pending future is `running`; resolved value is `Ok(ActivationOutcome::Activated)`, `Err(ShimError::GuestNetwork)`, `Err(ShimError::GuestActivation(..))`, `Ok(ActivationOutcome::Withdrawn)` |
| `sup`, `vmUp`, `dlExp` | model-only: not projected (`sup` and `vmUp` are applied by the driver as stimuli; `dlExp` is a timer ghost); their consequence is the attempt's end cause, compared through `attView` |

No `Sim*` internal and no driver bookkeeping is read by the projection, and no arbiter exception is invoked.

### [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Per-CID `Active` flag | owner's `activate` | flows may be paired; dials to declared ports may be attempted | live control session, no quiescence | READY, Running, intercept-live |
| Guest command release (EXEC) | VM driver under the EXEC claim | the workload starts only after forwarding is Active | `Active` (this feature adds only its time bound) | Running row, Service `Stable` |
| Running row | action shim | the VMM booted and READY was received | `driver.start` result | activation, EXEC |
| Exit-event gate | VM driver watcher | no `ExitEvent` before the Running row (and, by order, before activation) | `release_for_exit_emission` | `await_end_observed` (must not be gated by it) |
| Convergence lane | convergence owner (ADR-0102) | one open evaluation per target | lane tick; supersession (ADR-0334) | — |

**Amendment 2026-12-19: no gate moves.** The end read now carries the facts, and the fail-closed row's reason class changes. No gate is added,
removed or moved, and no state meaning changes. Evidence: (1) the exit-event gate still opens only through `release_for_exit_emission`, called
only after `Activated`; the end read is published before the gate wait and is not gated by it (C-2); (2) the `ExitEvent` is still never emitted on
this path (`try_begin_ending` finds the entry no longer `Live`, `vm_driver.rs:2699`), so the exit observer writes nothing and the fail-closed
`Failed` row stays the single writer; (3) the owner of the Running row, EXEC after `Active` and G-1's ordering and deadline are untouched;
(4) the `Failed` row is written by the same component at the same point, and the reason classes it now uses (`WorkloadCrashedImmediately`,
`VmOutOfMemory`) keep their meaning (a guest that ended abnormally); `WorkloadLifecycle` reads `reason` only for stop dispositions, none of
which matches a `Failed` row (RCA section 4), so the restart budget is charged exactly as before (T-19).

#### Gate G-1 — activation attempt bound

- **Existing evidence:** ADR-0131; G-V2 and G-V3 of `docs/feature/netns-density-295/feature-delta.md`; ACTPRIORITY1 (approved 2026-10-26);
  ADR-0334. Production path: `StartAllocation` / `RestartAllocation` arm, `mtls_lifecycle.start_alloc` success, then
  `activate_guest_network`, then `on_alloc_running` and `release_for_exit_emission`.
- **Owner:** `activate_guest_network` (the shim) decides when the attempt ends; the owner's `activate` decides whether forwarding is Active.
- **Promise:** every attempt ends in bounded time with `Activated`, a named failure, or `Withdrawn`; the allocation lane is held at most that long.
- **Affected state:** the activation attempt only (and, for a failure, the allocation's row through the existing fail-closed path).
- **Failure projection:** § C-6. Unavailable owner state: a refusal then a park. Timeout: `Deadline:*`. Malformed: n/a (typed enums). Duplicate
  waiters: not reachable (one attempt per allocation lane, C-1). Cancelled: `Withdrawn` is the only cancellation and only at the select. Disconnected guest session: the owner's
  session returns to pending; the attempt re-parks.
- **Explicitly unaffected:** READY (reached before the attempt), the Running row (already durable; a failure writes a later `Failed` row,
  `Withdrawn` writes nothing), intercept-live, other allocations' EXEC, `activate`'s non-awaiting contract, ACTPRIORITY1, the exit-event
  gate's order.
- **Ordering:** `start_alloc` Ok, then the attempt, then `on_alloc_running`, then `release_for_exit_emission`. One deadline instant, fixed at
  the attempt's start; it is not multiplied by iterations and is not added to the boot wait's own budget (a separate instant of the same value).
- **Counterexample:** moving the bound into `Driver::start` or READY would make READY depend on the host owner (G-V3's counterexample) and
  would end the boot wait on a fact (session live) that is not a boot fact.
- **Evidence lane:** Quint `flows_att_a_conf` conformance; seeded sim for the composed shim and owner; a real-VMM guest-group test for the exit
  read; Tier 3 (`workload stop` issued during the wait returns after the attempt ends) via `serve` + `deploy`.

### [REF] Formal protocol model

Specification: `specs/quint/guest-flow-owner/` instance `att`. The ten named runs on `flows_att_a_conf` are the table in C-7; they are the
runs DISTILL pins with `#[quint_test]`. Hazard: `owner-flows-hazard-att-a-without-deadline` (without the deadline a hung guest parks the attempt
forever). Assumptions ACT-A1..A6 are discharged: ACT-A1 by ADR-0102 (implemented); ACT-A2 by C-3; **ACT-A3 by C-2**; ACT-A4 by C-4; ACT-A5 by
D2; ACT-A6 by C-1 (its postcondition) and the seeded no-lost-wake invariant (Boundary scenarios). **Amendment 2026-12-19: the model is unchanged, with evidence.** No modelled variable changes. The model's `Failed:VmExit` is one value of
`attView` produced when `vmUp` is false (`owner_flows.qnt:436`, `:553`); it abstracts the VMM's end as an event and carries no exit kind or
out-of-memory fact, and the conformance projection compares only `attView`'s variant (C-7), which stays `Err(ShimError::GuestActivation(..))`
whatever `end` the failure carries. The new payload is data the model never reads, and the end read's timing relative to the gate is
unchanged (ACT-A3 still discharged by C-2). The `Driver` double in `action_shim/quint_activation_attempt.rs` resolves its end as
`NotObserved` and the `VmStop` handler is unchanged. `flows_att_a_conf` and its ten named runs need no edit and no re-check; they only need
to keep compiling and passing against the changed return type. No `quint-modeler` dispatch was needed. Kernel behaviour: **none claimed** (no `vendors/linux` citation is needed; every input is user-space state of the owner, the
driver or the clock).

### Boundary scenarios and DISTILL test obligations

Each row names a distinct path. Seeded `overdrive-sim` with the seed printed on failure unless stated. The conformance replay (T-16) covers every
scenario the model sees; the other rows cover what the model abstracts.

| # | Scenario (boundary scenario #) | Stimulus | Oracle |
|---|---|---|---|
| T-3 | the three failure causes project typed (2) | session never opens; quiescence never lifted; VMM exit; advance `SimClock` to the deadline where relevant | `matches!` on `ShimError::GuestActivation(..)` variant, never `Display`; Failed row `WorkloadNetnsProvisionFailed` stage `guest_network_activate` (for a VMM exit the reason is selected by C-6, T-17 and T-18); lane released; the helper's only calls are `activate` and the two waits, so no `stop` and no `release_for_exit_emission` precede the failure write (the same holds on the `Activated` and `Withdrawn` paths: the helper itself calls neither; the caller's `release_for_exit_emission` follows `Activated` only) |
| T-7 | withdrawn at each call site (2, 4) | raise the supersession signal while parked | start site: no row written, `on_alloc_running` and `release_for_exit_emission` are not called (the exit-event gate stays closed; `VmDriver::stop` dropping `gate_sender` lets the watcher proceed, C-5), the Running occurrence is published to live subscribers, the queued stop tears down; restart site (same two calls skipped): the successor's Running occurrence is published before `finish_restart(Ok(()), ..)` runs (predecessor cleanup) (D3, D6) |
| T-7b | fail-stop at the restart site (D3) | the EXEC claim is refused at fail-stop | `FailStopped`; `finish_restart` not run; `cleanup = "abandoned_to_shutdown"` unchanged; no Running occurrence published at either site (D6) |
| T-8 | unrelated state (3) | other allocation's EXEC and Active; a Service `Stable` | unchanged by this attempt's end |
| T-10 | precedence ties (a deterministic unit test of the select's precedence, in `overdrive-control-plane` `src/action_shim/`, no seed) | supersession, VMM end and deadline true together; VMM end and deadline true together; readiness and deadline true together; a VMM that already ended at the step boundary after a refusal | `Withdrawn`; `VmmExited`; the deadline cause; `VmmExited` at the step boundary; each resolves on the first poll with no scheduler turn |
| T-11 | session loss and reconnect (5) | session lost between the wake and the next `activate` | attempt re-parks; the count of owner calls equals the count of state changes (no spin); the deadline instant is unchanged |
| T-14 | the exit read is independent of the gate (real VMM) | a `VmDriver` test boots a real VMM, parks `await_end_observed`, kills the VMM | with the real VMM killed while activation is parked, `await_end_observed` resolves while the exit gate is still closed and no `ExitEvent` has been emitted. Placement: `#[overdrive_test(guest = "cgroup-default")]` (`.claude/rules/testing.md` § "Test placement"); never `native_launcher` |
| T-14b | the real VMM's end carries its facts (amends T-14, 2026-12-19) | the T-14 test, in `crates/overdrive-cli/tests/integration/guest_end_observed_real_vmm.rs`, `#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]`; the VMM is killed | the resolved value is `EndObservation::Exited` with a `Crashed` kind (the kill's signal) while the gate is still closed and no `ExitEvent` was emitted |
| T-15 | a stop during a hung guest (Tier 3) | hung guest, VMM up; `workload stop` issued mid-wait through `serve` + `deploy` (`cargo xtask metal run`) | the stop returns at supersession, not at the deadline |
| T-17 | a VMM ending during activation records its exit kind (decision 4, 2026-12-19) | through the production `activate_guest_network` and fail-closed path with the `RecordingVmDriver` double, parked on a refusal, the double resolves its end as `Exited { Crashed { exit_code: Some(n), signal: None } }`; further cases: `Crashed` with a signal, `CleanExit`, `NotObserved` | the written `Failed` row's `reason` matches C-6 for each case (`WorkloadCrashedImmediately { exit_code, signal, stderr_tail: None }`; for `CleanExit` and `NotObserved` `WorkloadNetnsProvisionFailed`); `ShimError::GuestActivation(VmmExited { end, .. })` by `matches!`; the row's `detail` names the activation; no `ExitEvent` is emitted and no second row is written |
| T-18 | an out-of-memory kill during activation | the double resolves its end as `Exited` with `kind = Crashed` and `oom = Some(OomFacts { oom_kill_count > 0 })`; a control with `oom_kill_count = 0` | `reason` is `VmOutOfMemory { limit_bytes, oom_kill_count }` for the first and `WorkloadCrashedImmediately` for the control |
| T-19 | the restart budget still ends for this reason, through the reconciler loop (seeded `overdrive-sim`) | a guest whose VMM ends during every activation attempt, driven through `WorkloadLifecycle` and the action shim, not by a seeded row | successors are placed up to `RESTART_BACKOFF_CEILING`, then the reconciler finalizes `BackoffExhausted`; asserted on the observed rows and the terminal condition, for both the crash reason and `VmOutOfMemory` |
| T-16 | Quint conformance | `flows_att_a_conf`: the ten `#[quint_test]` runs of C-7 plus `#[quint_run]` | per C-7 |

Seeded `overdrive-sim` invariants that carry T-11 and the no-lost-wake property (catalogue home `crates/overdrive-sim/src/invariants/`,
evaluated over the composed shim and owner): `assert_eventually!("every activation attempt ends", ..)` (the progress property: each attempt ends
in `Activated`, a named failure or `Withdrawn` once the deadline's time has passed);
`assert_always!("owner activate calls do not exceed the count of owner state changes plus one", ..)` (no spin);
`assert_always!("no lost wake", ..)`: an attempt whose owner readiness (the postcondition of C-1, read through the owner's pinned projections)
became true before `deadline_at`, while no higher-precedence end (supersession, VMM end) held, never ends with a Deadline cause. It is checkable
from outside the owner with no test seam; C-1's "registration precedes the read" is what it defends.

### Changed assumptions

- ADR-0334: its observation points ("inside `Driver::start`") gain the shim's activation wait (C-3). ADR-0334 carries a one-line pointer to ADR-0380.
- 2026-12-19 (D4 amended): the original D4 accepted "the exit kind and OOM facts computed in `run_exit_watcher` are not carried" by
  `VmmExited`. Superseded: the end read and `VmmExited` carry them, and the fail-closed row records the crash reason class (C-2, C-6). The
  signature of `Driver::await_end_observed` in the original C-2 (`-> ()`) is replaced by `-> EndObservation`.
- G-V3 failure projection "`QuiescenceLatched` / `ControlSessionPending` retry within the existing budget" gains the budget it never had: the
  deadline (C-4). ACTPRIORITY1 is not changed.

### Decisions

**D1 — the VMM-end read is a new required `Driver` method.** Approved 2026-12-11. `Driver::await_end_observed` has no default (C-2).
**D2 — the EXEC-claim wait stays outside the race.** Approved 2026-12-11 (C-5 step 1).
**D3 — a withdrawn outcome is distinct from a fail-stop outcome.** Approved 2026-12-11. The typed outcome is `ActivationOutcome` (C-5); at the
restart site `Withdrawn` runs `finish_restart(Ok(()), ..)`, and `FailStopped` keeps today's abandon-to-shutdown.
**D4 — `Failed:VmExit` fails closed with `VmmExited`, carrying the guest's observed exit facts.** Approved 2026-12-11 (C-6); amended and
re-approved by the user on 2026-12-19:
- **1A.** `Driver::await_end_observed` resolves to the observed exit facts the driver's owner computed (`EndObservation`, C-2), instead of `()`.
  One atomic read; every `Driver` implementer changes. The exit gate, the `ExitEvent` ordering after the Running row and EXEC after Active
  are unchanged.
- **2A.** `GuestActivationFailure::VmmExited` carries them, and `fail_closed_on_guest_network_activation` writes the `Failed` row with the same
  reason class a crash after activation records (`WorkloadCrashedImmediately` or `VmOutOfMemory`), through one shared mapping, with the
  activation stage in the row's `detail` (C-6).
- **3.** The stderr tail is out of scope (it is `None` on every VM crash path).
- **4.** Regression tests T-14b, T-17, T-18, T-19.
*Previous contract (2026-12-11):* the exit kind and out-of-memory facts were not carried; the row recorded `WorkloadNetnsProvisionFailed` only.
**D5 — the 30 s deadline has no config surface (a scope limitation).** Approved 2026-12-11; tracked by [#416](https://github.com/overdrive-sh/overdrive/issues/416).

**D6 — `Withdrawn` publishes the Running transition's lifecycle occurrence.** Approved 2026-12-17 (option (a), at both sites; C-5, C-6).
*Context:* at both launch sites the shim writes the Running row (durable, with its lifecycle occurrence) and broadcasts that occurrence to live
subscribers (streaming `deploy`, the lifecycle bus) only after activation succeeds. *Problem:* when the attempt is withdrawn by a stop, the row is
Running but no subscriber is told; the stop's Terminated event then arrives from a Running state no live subscriber saw. The durable occurrence is
unaffected (it is written with the row). *Options:* (a) publish the Running occurrence on `Withdrawn`, then let the stop proceed (the broadcast
mirrors the durable row; no row or state meaning changes); (b) keep today's behaviour of publishing nothing (live subscribers miss the Running
event of an allocation that really was Running). *Recommendation:* (a), at both sites; `FailStopped` publishes nothing, since the node is ending.

### [REF] External integrations

None. No contract tests are required.

### [REF] Architecture enforcement (Rust)

- No trybuild check is needed: both new methods are required trait methods, so a missing implementation is a compile error.
- `dst-lint` already scans `overdrive-control-plane` for `Instant::now`, `tokio::time::sleep` and `yield_now`-style workarounds in core paths
  (the deadline is read through the injected `Clock`); a grep-level review check that `activate_guest_network` contains no `yield_now`.
- Earned Trust: the new reads are pure observations over in-process state, not adapters of an external dependency; no new `probe()`. The
  behaviour they rely on (the watcher raising the end level before the gate) is covered by T-14 (a behavioural check against a real VMM) and by
  the `flows_att_a_conf` replay.
- Premise check (`development.md` § "Ground the premise"): production dispatch always supplies the EXEC gate and the shared owner
  (`action_shim/mod.rs:1286-1291`) and `provision_and_inject_netns` fails without the owner, so every start reaches activation with a plan. The shim's
  `guest_network_exec == None` arm (returns a "not wired" error) is produced only by test compositions; no scenario defends it.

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
  Rel(shim, clk, "reads the deadline from")
```
