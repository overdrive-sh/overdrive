# RCA — a VMM exit during guest-network activation drops the guest's exit facts

**Verdict: REAL, by design of ADR-0380 D4. The exit facts are observable at their owner and the contract does not carry them.**

Investigated 2026-12-18 against branch `marcus-sa/nw-new-nested-virtualization-explore` (HEAD `7bd0d7f29`). File and line references were re-verified
against the working tree on that date; the vm_driver, action_shim and reconciler line numbers below are the current ones.

---

## 1. Summary

When a VM workload's VMM ends while its guest-network activation waits, the launch's `Failed` row carries
`TransitionReason::WorkloadNetnsProvisionFailed { stage: "guest_network_activate", detail }`. The detail reads
"guest network activation of `<alloc>` ended because its VMM ended; the launch failed and EXEC was not released". The row does not say how the guest
ended: no exit code, no signal, no out-of-memory facts, no stderr tail.

The same guest dying after activation completes is recorded by the exit observer as `WorkloadCrashedImmediately { exit_code, signal, .. }` or
`VmOutOfMemory { limit_bytes, oom_kill_count }`
(`crates/overdrive-control-plane/src/worker/exit_observer.rs:596-636`). An operator reading the row cannot tell an OOM kill from a PID 1 crash
during boot.

The facts are computed. They are then discarded because the only consumer of them (the `ExitEvent`) is never emitted on this path.

## 2. Causal chain

**WHY 1 — the Failed row has no exit facts.** The row is written by `fail_closed_on_guest_network_activation`
(`crates/overdrive-control-plane/src/action_shim/mod.rs:936-1010`), which builds `WorkloadNetnsProvisionFailed` with `detail: cause.to_string()` and
passes `None` for the remaining row fields. `cause` is a `GuestActivationFailure::VmmExited { alloc }`
(`action_shim/mod.rs:1522`), a variant that holds only the allocation id.

**WHY 2 — `VmmExited` carries nothing because the shim only learns that the VMM ended.** `activate_guest_network` (`action_shim/mod.rs:1537`) selects on
`driver.await_end_observed(handle)` (`:1580`) and maps its resolution to `vmm_exited(plan)` (`:1606-1608`). `await_end_observed` resolves to `()`
(`crates/overdrive-core/src/traits/driver.rs:804`); its contract (`:770-803`) defines a level, not a value.

**WHY 3 — the watcher computes the facts but never emits them.** `run_exit_watcher` (`crates/overdrive-worker/src/vm_driver.rs:2624-2723`):
1. drains the guest report (`:2640`) and raises the end level (`:2646`);
2. computes `kind = classify_vm_exit(..)` (`:2657`) and the cgroup OOM facts (`:2658-2672`);
3. parks on `gate_receiver.await` (`:2690`), the Running-confirmed exit gate.

The fail-closed path then calls `driver.stop`. `VmDriver::stop` moves the entry `Live -> EndingInFlight` (`:2154`) and drops the gate sender
(`:2173`). The gate resolves `Err`; `try_begin_ending` (`:2699`) finds the entry is no longer `Live` and returns `None`; the watcher returns at `:2702`
without sending an `ExitEvent`. `kind` and `oom` die with the task.

**WHY 4 — the gate must stay closed during activation.** The exit gate orders the `ExitEvent` after the Running row commits. The activation wait runs
between those two events, so the gate cannot release on the end level without changing that order.

**WHY 5 (root cause) — the design accepted the loss.** ADR-0380 rejected "releasing the exit gate early on a VMM exit" because it breaks the order
"EXEC after Active" and writes the activation beacon to a dead VM (`docs/product/architecture/adr-0380-*.md`, alternatives list). It then accepted, as a
negative consequence, "a VMM exit during the wait is recorded as a failure of the activation, without the exit kind or out-of-memory facts". Feature
delta D4 approved `Failed:VmExit` fails closed with `VmmExited` (`docs/feature/guest-network-activation-bound/feature-delta.md:385`, row at `:245`).
The two options considered were "release the gate" and "carry nothing". The third option was never weighed: carry the observed outcome on the end read
without touching the gate. The fact is observable at its owner, and the read contract (`Driver::await_end_observed`) was written without a way to
return it.

## 3. Rules violated

- `.claude/rules/development.md` § "A convergent record cannot answer 'did it happen'": a crash during boot is an occurrence an operator needs. The
  `Failed` row records that activation failed, not what happened to the guest.
- `.claude/rules/design.md` § "Design the correct mechanism" -> "Make the fact observable": read the typed outcome at the owner that produces it
  instead of inferring it from a downstream symptom. Here the shim infers "the VMM ended" from a level that discards the typed outcome.

## 4. What is not broken (verified)

**The restart budget is charged.**
- `WorkloadLifecycle` (`crates/overdrive-reconcilers/src/workload_lifecycle.rs`) reads `row.reason` only to classify stop dispositions
  (`is_operator_stopped`, `is_intentionally_stopped`, `is_liveness_killed`, `is_platform_reclaimed`, and `is_launch_abandoned` in
  `crates/overdrive-core/src/transition_reason.rs:1085`, which matches `Terminated` rows only). A `Failed` row with
  `WorkloadNetnsProvisionFailed` matches none of them.
- `is_restartable` (`:1818`) accepts `Failed` unless intentionally stopped.
- `restart_outcome` (`:1134`) inserts `restart_counts` as `attempts + 1` for the successor (`:1174`) and stamps `last_failure_seen_at` (`:1192`).
- `restart_decision` (`:55-59`) stops placing successors once `attempts >= RESTART_BACKOFF_CEILING` (5, `:40`), and the reconciler finalizes
  `BackoffExhausted` (`:1121`).

A guest that crash-loops through activation therefore ends after five restarts. On the deadline path (a hung guest) each attempt takes 30 s, about
six attempts or three minutes in total.

**Per-allocation `restart_count` reads 0 on every path, including ordinary crashes.** `CrashFacts::advance`
(`crates/overdrive-core/src/traits/observation_store.rs:1183`) advances `restart_count` only on a `terminal -> Running` transition of one allocation id,
and each restart is a new allocation id. This is pre-existing and out of scope here.

**Also pre-existing and out of scope:** the backoff basis `last_failure_seen_at` is stamped at restart issuance (`restart_outcome`, `:1192`), not at
the failure, and the backoff policy is a constant 1 s.

## 5. Corrections to the investigation's earlier references

| Earlier reference | Current |
|---|---|
| `run_exit_watcher` ~2586-2681 | `vm_driver.rs:2624-2723` |
| `stderr_tail` hard-coded `None` at ~2677 | `vm_driver.rs:2721` (the `ExitEvent` literal). `feature-delta.md:245` cites `:2676`, now stale |
| `try_begin_ending` ~2699, return ~2702 | confirmed, `:2699` and `:2702` |
| stop: `Live -> EndingInFlight` / gate drop ~2154/2156/2173 | `:2154` and `:2173` (`:2156` is `drop(live)`) |
| `fail_closed_on_guest_network_activation` ~936-1006 | `action_shim/mod.rs:936-1010` |
| "crash after activation is recorded with `LastTerminated`" | Not accurate for the comparison. `LastTerminated` is populated only on the row that supersedes a terminal row of the **same** allocation id (`observation_store.rs:1030`, `:1183`), and restarts mint new ids. A crash after activation is recorded in the `Failed` row's own `reason` (`WorkloadCrashedImmediately` or `VmOutOfMemory`). The fix should match that, not `LastTerminated` |
| `WorkloadLifecycle` "never reads `row.reason`" | It reads `reason` only for the stop-disposition predicates listed in section 4; none matches this row |

## 6. The stderr tail is not specific to activation

`run_exit_watcher` always sends `stderr_tail: None` (`vm_driver.rs:2721`), and the exit observer only copies that value into
`WorkloadCrashedImmediately` (`exit_observer.rs:510-513`). A normal VM crash after activation therefore has no stderr tail either. Whether the tail
is in scope for this fix is a design choice; closing the exit kind and OOM gap does not close it.

## 7. Evidence

- Scoped run `e8d9aefba90e7cf4ef93f4ca`: `cargo nextest run -p overdrive-core --test acceptance -E 'test(/workload_lifecycle_restart/)'`, 19 passed.
  It covers the restart ceiling and `BackoffExhausted` behaviour. It was recorded during the investigation and not re-run for this document.
- No existing test drives `WorkloadNetnsProvisionFailed { stage: "guest_network_activate" }` through the reconciler loop. The activation tests stop at
  the `Failed` row. The budget claim in section 4 therefore rests on source reading plus the restart-ceiling tests, which use other failure reasons.
- `crates/overdrive-control-plane/src/action_shim/guest_activation_acceptance/bound.rs:316`
  (`a_vmm_that_ends_while_the_activation_waits_fails_the_launch_at_once`) pins today's behaviour: the row's detail contains "because its VMM ended".

## 8. Fix direction (needs a design decision and user approval)

ADR-0380 is accepted and its mechanism is implemented, so a change is a dated amendment to the ADR and to feature-delta D4, approved by the user
(`.claude/rules/design.md` § "Surface material design decisions"). The shape to put to the user:

- Make the end read carry the observed exit outcome. Two options: `Driver::await_end_observed` resolves to the facts the watcher computed, or a
  separate read that the fail-closed path calls after the end is observed. Either carries the facts at the owner without touching the exit gate.
- Carry them in `GuestActivationFailure::VmmExited`.
- Have `fail_closed_on_guest_network_activation` record the same reason class a normal crash records (`WorkloadCrashedImmediately` or
  `VmOutOfMemory`), keeping the activation stage visible in the detail.
- Leave the exit gate, the `ExitEvent` ordering and EXEC-after-Active unchanged.
- Decide whether the stderr tail is in scope (section 6).
- Update the Quint spec under `specs/quint/guest-flow-owner/` only if a modelled variable changes. Keep the `flows_att_a_conf` conformance driver green.

## 9. Regression tests to add (red first, authored by the acceptance designer)

All through the production activation path:

1. A VMM ending during activation yields a `Failed` row carrying the guest's exit kind.
2. An OOM kill during activation is recorded as `VmOutOfMemory`.
3. The restart budget still ends in `BackoffExhausted` for this reason, through the reconciler loop. This pins behaviour that is currently unpinned.

Precedents: `guest_activation_acceptance/bound.rs:316` (the `RecordingVmDriver` double) for 1 and 2, and for the real VMM
`crates/overdrive-cli/tests/integration/guest_end_observed_real_vmm.rs:233`
(`#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]`).

## 10. Documentation that states this as a limitation and changes with the fix

- `website/content/docs/concepts/guest-networking.mdx:348` (the "carries no exit code, signal or out-of-memory fact" bullet; the error text is at `:312`)
- `website/content/blog/a-hung-guest-cannot-hold-a-stop.mdx:99-102`
- `docs/evolution/guest-network-activation-bound-evolution.md:50` and `:133` (`:133` also records that no issue exists for this)
- `docs/product/architecture/adr-0380-*.md` (decision paragraph and the negative consequence)
- `docs/feature/guest-network-activation-bound/feature-delta.md:245` and `:385`

The three working-tree docs are currently uncommitted edits on this branch.
