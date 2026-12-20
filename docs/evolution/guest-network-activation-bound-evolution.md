# Evolution — guest-network-activation-bound

**Finalized:** 2026-12-18. **Feature slug:** `guest-network-activation-bound`.
**Decision record:** [ADR-0380](../product/architecture/adr-0380-a-guest-network-activation-attempt-ends-on-readiness-vmm-exit-supersession-or-a-deadline.md) (accepted 2026-12-11), with the feature-delta decisions D1 to D5 approved 2026-12-11 and D6 approved 2026-12-17. ADR-0334 carries a pointer to it.
**Waves run:** DESIGN → DISTILL → DELIVER → FINALIZE.
**Feature history (kept in place):** `docs/feature/guest-network-activation-bound/`.
**Formal model (permanent):** `specs/quint/guest-flow-owner/`.

---

## 1. The problem

A VM workload's network is activated after the VMM boots and the Running row is written. `activate_guest_network` in the action shim called `GuestNetworkProvisioner::activate` in a loop, and on `ControlSessionPending` or `QuiescenceLatched` it did `tokio::task::yield_now()` and tried again. The loop had no bound.

That loop runs inside the allocation's convergence lane, at both launch sites: the start of an allocation and the successor path of a restart. Two guest-side or owner-side conditions made it spin forever:

- a guest that never opens its control session leaves `activate` answering `ControlSessionPending`;
- a quiescence that is never lifted leaves it answering `QuiescenceLatched`.

Either one held a worker and the lane. A stop of that allocation, and node shutdown, waited on the lane and stalled with it. The spin also never noticed the two facts that would have ended it sensibly: the VMM had already exited, or the launch had been superseded by a stop.

The VMM-exit fact was not reachable. The VM exit watcher drains the guest report and then parks at the Running-confirmed exit-event gate, which the shim releases only after activation succeeds. During the wait no `ExitEvent` had been sent, the exit observer had seen nothing, and `Driver::status()` answered `Running` for a dead VMM.

---

## 2. What shipped

The wait is event-driven and bounded. One attempt per call ends on the first of:

1. **supersession** of the launch (ADR-0334 `LaunchSupersession`): outcome `Withdrawn`;
2. **the VMM ending**: the launch fails with `VmmExited`;
3. **the deadline backstop**, `VM_BOOT_DEADLINE` (30 s), fixed at the attempt's start from the injected `Clock` and never recomputed: the launch fails with `DeadlineWhilePending` or `DeadlineWhileQuiesced`, naming the refusal that was current;
4. **readiness**: the owner's answer would no longer be a refusal, and the attempt calls `activate` again.

When several levels are true together they resolve by that precedence, in one `biased` select. Every arm is a level, so one that is already true resolves on the first poll with no scheduler turn and no park. There is no `yield_now` and no polling.

| Component | Disposition |
|---|---|
| `Driver::await_end_observed(&self, handle)`, a **required** trait method with no default. `VmDriver` raises the end level after the guest report drains, independent of the exit-event gate; resolving it neither takes nor emits an `ExitEvent` and leaves `status()` unchanged. The scripted `SimDriver` resolves it when its scripted exit is raised; the wrapper test drivers forward to it. | **NEW** (D1) |
| `GuestNetworkProvisioner::await_activation_ready(&self, plan)`. A pure, cancel-safe level read on the owner, resolving exactly when `activate` would answer neither `ControlSessionPending` nor `QuiescenceLatched`. It shares one `classify_activation` with `activate`, so the two cannot disagree on the answer order, and the registration precedes the read so no wake is lost. `activate` is unchanged. | **NEW** (C-1) |
| `VM_BOOT_DEADLINE` has one definition, in `overdrive_core::traits::vmm`; the worker imports it. The attempt's deadline is a separate instant of the same value. | **MOVED** (C-4) |
| `activate_guest_network` returns `Result<ActivationOutcome, ShimError>`. `ActivationOutcome` is a closed shim-local enum with three variants: `Activated`, `Withdrawn`, `FailStopped`. Both call sites match it exhaustively. | **CHANGED** (D3) |
| `GuestActivationFailure`, a closed shim-local enum with `DeadlineWhilePending`, `DeadlineWhileQuiesced` and `VmmExited`, each carrying the allocation id, reaching `ShimError` through one `#[from]` variant. The fail-closed path and the `WorkloadNetnsProvisionFailed` reason are unchanged; the failure's `Display` becomes the row's detail. It is not a `GuestNetworkError` variant and is never flattened to a string. | **NEW** (C-6) |
| The supersession input is a required `&dyn LaunchSupersession` parameter at both sites. | **CHANGED** (C-3) |

### Behaviour by end

- **Withdrawn.** No failure row is written. The Running row stays and its lifecycle occurrence is published to live subscribers at both sites (D6), so the stop's Terminated event no longer arrives from a Running state no subscriber saw. At the restart site the successor's occurrence is published before `finish_restart(Ok(()), ..)` runs, so the exact-old predecessor cleanup still runs. Before this change a superseded restart skipped that cleanup. The queued stop then tears the allocation down; `VmDriver::stop` drops the stashed gate sender, which lets the exit watcher proceed.
- **Fail-stopped** (the EXEC claim was refused at fail-stop, which is the node ending). Nothing is written or published, and the restart site keeps its abandon-to-shutdown (`cleanup = "abandoned_to_shutdown"`). The claim wait is bounded by the supervisor's own recovery deadline and is not raced against the other inputs (D2).
- **VMM end.** The launch fails closed with `VmmExited` (D4). The exit kind and OOM facts are carried into this failure (resolved by the 2026-12-19 amendment to ADR-0380; see Open findings).

---

## 3. Decisions

| ID | Decision | Record |
|---|---|---|
| R-1 | Event-driven wait (variant A): ends on supersession, VMM exit, a deadline backstop, or readiness. | ADR-0380 |
| R-2, R-3 | Named end causes map to typed errors; `Withdrawn` ends the attempt with no failure row and lets the queued stop proceed. | ADR-0380; feature-delta C-5, C-6 |
| D1 | The VMM-end read is a new required `Driver` method. | feature-delta C-2 |
| D2 | The EXEC-claim wait stays outside the race. | feature-delta C-5 |
| D3 | A withdrawn outcome is distinct from a fail-stop outcome. | feature-delta C-5 |
| D4 | A VMM end during the wait fails closed with `VmmExited`. | feature-delta C-6 |
| D5 | The 30 s deadline has no config surface. A scope limitation, tracked by #416. | feature-delta C-4 |
| D6 | `Withdrawn` publishes the Running transition's lifecycle occurrence, at both sites. | feature-delta C-5 |

Rejected or constrained along the way: bounding the wait inside `Driver::start` or at READY (it would make READY depend on the host owner, and end the boot wait on a fact that is not a boot fact); polling the driver's `status()` for the exit (it answers `Running` for a dead VMM while the gate is closed); a separate read-only trait for the owner wait (it would add a composition parameter for no gain, since the shim already holds the provisioner).

---

## 4. Delivery

Two slices, seven steps.

| Step | Commit |
|---|---|
| Shared deadline and driver end-observed read | `2d918538b`, review fixes `b6e8e0c2e`, `e25436f2b` |
| Owner activation-readiness wait | `59cb38f5d` |
| Deadline-bounded activation with a readiness wait | `97e9b4077` |
| A VMM exit ends the activation attempt | `d9da2212b`, `86152e2ff` (failure names its cause and stops the VM), `ceafe091f` (one select owns the step boundary and the wake) |
| Supersession withdraws the attempt at both sites | `9060b9625`, `b3830dae8`, `c293de07b` (shutdown and stop proofs), `89456bf66` |
| Typed outcomes and precedence ties | `92138f396` |
| Quint conformance replay of the attempt model | `881646877`, `12b985ae7`, `40e15e2ed` |

Design and distill commits: `b921f5ca5` through `71f1bb92f` (DESIGN, two review rounds, the approved decisions), `c059ea9d3` and `0dca004fa` (DISTILL). The execution log, with every step traced RED, GREEN and COMMIT, is `docs/feature/guest-network-activation-bound/deliver/execution-log.json`.

Things the execution log records beyond the happy path:

- The deadline-bounded step failed its first RED run, then was blocked on GREEN: four activated acceptance tests and the sim invariant advanced the clock before the shim read the attempt's start, because the test's park returned before the Running-row write finished. The tests are not editable by the crafter, so the fix went to the acceptance designer, and the step was re-run to GREEN.
- The conformance replay step was blocked on GREEN: the replay diverged from the spec (the attempt view was `running` where the model said `Withdrawn`, seed `0x1742b837`, and the late-readiness run ended in a failure). The cause was the model, not production. Production answers the owner's refusal and takes the select's first poll in one poll, while the model had them as two steps. A DESIGN ruling folded the refusal and the first poll into one model step, the folded attempt actions were dropped from the driver, and the step went GREEN (see § 5).
- The readiness wait had no pre-authored test of its own and is covered through the deadline step onward. The typed-outcome and conformance steps each began with a pending state that was only a compile gate, since the behaviour had landed in earlier steps.

---

## 5. The Quint model

`specs/quint/guest-flow-owner/` (`owner_flows.qnt`, instance `att`) models the attempt. The conformance main is `flows_att_a_conf`, with ten named runs, each replayed by a `#[quint_test]` in the shim's conformance driver beside `#[quint_run]` randomized traces:

- the session is already live; the session opens within the bound; quiescence lifts within the bound;
- the guest never opens its session; quiescence is never lifted (both end at the deadline);
- the VMM exits while parked;
- supersession observed at the step boundary; supersession observed while parked;
- the session is lost between the wake and `activate`, and the attempt re-parks;
- late readiness after the attempt ends is ignored.

The hazard `owner-flows-hazard-att-a-without-deadline` shows that without the deadline a hung guest parks the attempt forever. Liveness assumes fairness only on Overdrive's own actions (the deadline timer, the end observation, supersession delivery); the guest's open of its session is never assumed.

**Fold during delivery.** The first model had the owner's refusal and the select's first poll as separate steps. The conformance replay showed production does both in one poll, with no scheduler turn between them. The spec was corrected so the refusal and first poll are one step, and the feature-delta's conformance mapping was updated to match. The replay is what found it; prose review had not. The model's recorded evidence (302 of 302 checks matched their expectation) is `specs/quint/guest-flow-owner/evidence/summary.md`.

---

## 6. Verification

- **Acceptance tests:** `crates/overdrive-control-plane/src/action_shim/guest_activation_acceptance/bound.rs` (the bound, the three failure causes, withdrawal at both sites, fail-stop, unrelated state, session loss and re-park) and `.../typed.rs` (the typed outcomes and the precedence ties, each resolving on the first poll). The worker's `vm_driver_end_observed.rs` pins the end read against the closed exit gate.
- **Seeded sim invariants** (`crates/overdrive-sim/src/invariants/guest_activation_bound.rs`): every activation attempt ends; owner `activate` calls do not exceed the count of owner state changes plus one (no spin); no lost wake.
- **Real VMM, under guest placement:** `guest_end_observed_real_vmm.rs` kills a real VMM while activation is parked and shows the end read resolves with the exit gate still closed and no `ExitEvent` emitted. `guest_activation_bound.rs` runs the hung-guest stop test (the stop returns at supersession, not at the 30 s deadline) and the node-shutdown test. The shutdown bound in the existing restart test was restored to strict.
- **Conformance replay:** the ten runs and the randomized traces, through the production shim and the production owner over `Sim*` driven ports; every action handler calls the owner or the shim, and the projection reads only the owner's pinned accessors.
- **Post-merge gate:** passed, with no failures caused by this feature.
- **Mutation testing:** disabled for this project (CLAUDE.md § "Mutation Testing Strategy"); no mutation gate ran.
- **EDD expectation:** none was declared. The operator-visible claim (a stop is not held by a hung guest) is covered by the guest-placed tests above, which are rerunnable, not by a one-time capture.

---

## 7. Scope limitation and follow-ups

| Item | Tracking |
|---|---|
| **The 30 s deadline is fixed, with no configuration surface** (D5). It shares `VM_BOOT_DEADLINE` with the boot wait. | #416 (open) |
| **The wake is node-wide.** Every session change wakes every parked activation, and each re-reads `activate`. Narrowing it to a per-CID wake is a pure optimisation. | #421 (open) |

### Open findings that remain

- **Resolved (ADR-0380 "Amendment 2026-12-19"; commits 5bb64fb41, 18b03cf71, a9ec3996c, 417d06afc): an activation-stage VMM exit dropped the exit kind and the OOM facts.** The driver now classifies the exit and reads the cgroup OOM count (bounded at 1 s) before it signals the end, and the end read carries them. The Failed row records `VmOutOfMemory`, `VmGuestExitUnreported` or `VmGuestExitedBeforeCommand`, with the activation stage in the detail. A Job finalises Failed with no exit code, and a Service with a Startup probe that is OOM-killed ends ServiceFailed EarlyExit. The stderr tail of a VM crash stays out of scope and is tracked by #422.
- **The per-allocation restart count reads 0 on every path.** `CrashFacts::advance` advances `restart_count` only when one allocation id goes from terminal back to Running, and every restart mints a new allocation id. Ordinary crashes are affected too, so this is pre-existing and not introduced here. The restart budget itself is charged and ends in `BackoffExhausted`. Tracked by #335.
- **The restart backoff is measured from issuance.** A restart's delay runs from when the restart is issued, not from the failure it follows. This is pre-existing behaviour, not introduced here.

---

## 8. Evidence pointers

- Decision record: ADR-0380; the ADR-0334 pointer to it.
- Design: `docs/feature/guest-network-activation-bound/feature-delta.md` (interface contracts C-1 to C-7, Lifecycle Gate Ownership, boundary scenarios, decisions D1 to D6).
- Scenarios: `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`.
- Plan and trace: `docs/feature/guest-network-activation-bound/deliver/roadmap.json`, `deliver/execution-log.json`.
- Model and its evidence: `specs/quint/guest-flow-owner/` (`owner_flows.qnt`, `checks.toml`, `hazard/owner_flows_activation_hazards.qnt`, `evidence/`).
