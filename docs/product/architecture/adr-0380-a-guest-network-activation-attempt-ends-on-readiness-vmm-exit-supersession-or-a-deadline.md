# ADR-0380 — A guest-network activation attempt ends on the owner's readiness, the VMM's exit, supersession or a deadline

## Status

**Accepted** 2026-12-11. The variant (A, event-driven) and the named end causes are user-ruled (2026-11-30 and 2026-12-01). The mechanism
decisions D1 to D5 in the feature delta are approved by the user (2026-12-11), and D6 (2026-12-17).

**Amended** 2026-12-19 (user-approved): the VMM-end read carries the observed exit facts. See "Amendment 2026-12-19" below.

## Context

After a VM allocation's `Running` row and its mTLS intercept install, the action shim's `activate_guest_network` (`action_shim/mod.rs`) calls the
shared guest-network owner's `activate` until forwarding is `Activated` (ADR-0131, gate G-V3 of
`docs/feature/netns-density-295/feature-delta.md`). The owner answers `ControlSessionPending` or `QuiescenceLatched` without awaiting
(ACTPRIORITY1, approved 2026-10-26), and the shim answers each by yielding and retrying with no bound. Three inputs end the wait in reality and
none is read: the guest opens its session or quiescence ends (the wait's own purpose), the VMM exits, and the launch's lane is superseded
(ADR-0334). A guest that never opens its control session, or a quiescence that is never lifted, spins the action forever. The action holds the
allocation's convergence lane (ADR-0102), so `workload stop` and node shutdown stall behind it.

The defect is the unconditional `yield_now` retry in `activate_guest_network` (`action_shim/mod.rs:1501`). The model
`specs/quint/guest-flow-owner/` (instance `att`) checks the chosen design against the progress property `ActivationAttemptEnds`, the end-cause
property `AttemptEndCauses` and every safety invariant.

## Decision

**The shim's activation attempt parks, after a refusal, until the first of four inputs: the owner reports that activation can proceed, the
allocation's VMM end is observed, the launch is superseded, or a deadline armed once at the attempt's start expires. Each of the last three
ends the attempt with a named cause. Nothing spins.**

The VMM-end read is a required method on the `Driver` trait with no default: a default would silently never resolve, and during the wait
`status()` reports the workload as running for a VMM that has already ended, because the driver's exit gate stays closed until activation
succeeds. The wait for the EXEC claim stays outside this race: it is already bounded by the shared network's recovery deadline and ends the
node on expiry. The attempt reports a typed outcome (activated, withdrawn by supersession, or ended at fail-stop), so a restart successor that
is superseded still runs its predecessor's cleanup, while a fail-stop keeps its deliberate abandon-to-shutdown. A withdrawn attempt ends where the allocation really is Running, so
the caller publishes the Running transition's lifecycle occurrence to live subscribers before the stop proceeds; a fail-stop publishes
nothing. A VMM exit during the wait
fails the allocation closed as "the VMM exited"; the exit kind and out-of-memory facts are not carried onto that failure (superseded by
the amendment of 2026-12-19 below: they are carried).

Exact shapes (the owner-side wait, the end-observation read, the supersession read, the deadline, the failure projections, the conformance
mapping): `docs/feature/guest-network-activation-bound/feature-delta.md`.

## Alternatives considered

- **Today's loop (yield and retry, no bound).** Rejected: no input ends it, so a hung guest holds the lane forever.
- **B: a bounded poll (retry on every refusal; end on supersession or the deadline).** Rejected by the user's ruling (2026-11-30): it keeps a
  poll where the owner has events, it burns CPU for the whole of a hung guest's 30 s, and it cannot end early on a VMM exit (a dead VM is found
  only at the deadline). A ends on an event for every cause.
- **A without the deadline.** Rejected: a guest that never opens its session while the VMM stays up parks the attempt forever (hazard
  `att-a-without-deadline`).
- **A with the deadline only (no end-observation read).** Rejected: a VMM that exits during the wait would hold the lane for the full deadline;
  the model's `ParkedActivationEndsWhenTheVmmExits` run requires the exit to end the attempt.

- **The VMM-end read as a narrow capability passed to the shim** (beside the EXEC gate) instead of a `Driver` method. Rejected: it adds
  composition plumbing and loses per-handle semantics for no gain over a required trait method.
- **A default-provided `Driver` method.** Rejected, as in ADR-0334: a default silently never resolves.
- **Racing the EXEC-claim wait against the same inputs.** Rejected: that wait is already bounded and fail-stops the node on expiry; the race
  adds a mechanism for a wait that cannot hang.
- **Releasing the exit gate early on a VMM exit**, so the exit observer records the crash. Rejected: it breaks the order "EXEC after
  Active" and writes the activation beacon to a dead VM.

## Consequences

- Positive: a stop, a restart or node shutdown during the wait returns at supersession (not at the deadline); a hung guest ends at the
  deadline with a typed cause; a dead VMM ends the attempt at once; no CPU burn.
- Positive: `activate`'s non-awaiting contract and ACTPRIORITY1 are unchanged.
- Negative: two new required trait methods (one on `GuestNetworkProvisioner`, one on `Driver`); every implementer, test doubles included, takes
  a position (the list is in the feature delta, C-2). ADR-0334 rejected a default-provided method for the same reason.
- Negative: ADR-0334's supersession observation points, pinned inside `Driver::start`, gain a second place (the shim's activation wait).
- ~~Negative: a VMM exit during the wait is recorded as a failure of the activation, without the exit kind or out-of-memory facts the exit
  observer would have recorded.~~ Superseded by the amendment of 2026-12-19 below.
- Positive: a superseded restart successor's predecessor cleanup is no longer skipped on a live node.
- Positive: live subscribers see the Running event of an allocation that was stopped during the wait, so the stop's Terminated event never
  arrives from a state they did not see.
- Bound: the deadline is the VM boot deadline, 30 s, one definition shared by the driver and the shim, with no config surface; a scope
  limitation tracked by GitHub issue
  [#416](https://github.com/overdrive-sh/overdrive/issues/416).

## Amendment 2026-12-19 — the VMM-end read carries the observed exit facts

**Status of the amendment:** approved by the user on 2026-12-19 (decisions 1A and 2A, recorded in the feature delta, D4). It amends the clause
of the decision that says the exit kind and out-of-memory facts are not carried; every other clause stands. It is one decision with the
original (what a VMM end during the wait means for the attempt and its failure), so it is an amendment, not a new ADR.

**Context.** The decision shipped as written. A defect found afterwards
(`docs/analysis/root-cause-analysis-activation-vmm-exit-drops-exit-facts.md`): the VM exit watcher computes the guest's exit kind and the
cgroup out-of-memory facts, then discards them, because the only consumer of them (the `ExitEvent`) is never emitted on the fail-closed
path. An operator reading the `Failed` row cannot tell an out-of-memory kill from a PID 1 crash during boot, though the same death after
activation records `WorkloadCrashedImmediately` or `VmOutOfMemory`. The original decision weighed two options (release the exit gate early;
carry nothing). A third was never weighed.

**Decision (amended).** The VMM-end read resolves to what the driver's owner observed about the end: the guest's exit kind and the
out-of-memory facts, or an explicit "ended, facts not observed". "It ended" and "how it ended" are one fact from one owner, read once. The
shim carries them on the `VmmExited` failure, and the fail-closed path records the same reason class a crash after activation records (the one
mapping the exit observer uses, shared), with the activation stage still visible on the row. The exit gate, the `ExitEvent` ordering after
the Running row, and EXEC after Active are unchanged.

**Alternatives (amended).**
- **Carry nothing** (the original choice). Rejected: the facts exist at their owner, the loss breaks the rule that an occurrence an
  operator needs must be recorded (`development.md` § "A convergent record cannot answer 'did it happen'"), and the contract can carry
  them without touching the gate.
- **Release the exit gate early**, so the exit observer records the crash. Rejected as before: it breaks EXEC after Active and writes the
  activation beacon to a dead VM.
- **A separate read the fail-closed path calls after the end is observed.** Rejected: two reads of one owner's state, with a window where
  the end is observed and the facts are not yet readable (or are gone after `stop`); an atomic read has no such window.

**Consequences (amended).**
- Positive: a `Failed` row for an end during activation names how the guest ended, the same way a crash after activation does; the restart
  budget is charged as before.
- Negative: `Driver::await_end_observed` changes its return type, so every `Driver` implementer, test doubles included, changes (list in the
  feature delta, C-2). The change is mechanical.
- Negative: the transition reason has no field for the activation stage, so the stage is visible on the row's `detail`, not in the typed
  reason.
- Out of scope: the stderr tail (always `None` on every VM crash path, not only this one).

Exact shapes: `docs/feature/guest-network-activation-bound/feature-delta.md` (C-2, C-6, D4).

## Links

- [Feature delta](../../feature/guest-network-activation-bound/feature-delta.md)
- Formal model: `specs/quint/guest-flow-owner/` (`flows_att_a_conf`, hazard `att-a-without-deadline`)
- [ADR-0334](adr-0334-a-superseding-stop-or-restart-interrupts-an-in-flight-launchs-waits.md), ADR-0102, ADR-0131,
  `docs/feature/netns-density-295/feature-delta.md` gates G-V2 and G-V3
