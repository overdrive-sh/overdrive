# ADR-0444: The guest reports how the workload ended and which stop signal reached it

## Status

**Accepted 2026-12-31** (decision D18 of `restart-history-across-replacement`; the user's ruling R18 of 2026-12-31). The wire format, the host types and the OOM observation are pinned in the feature delta (§ 3.4c, Gate G-5, V-13, V-17). It supplies the facts ADR-0441's join reads and ADR-0439's one-event-per-exit contract carries.

## Context

The guest agent supervises the workload. On the host's `SHUTDOWN` it sends SIGTERM to the workload's process group and, after a grace period, SIGKILL; it reaps the direct child and reports the exit. It holds the typed wait status (exited with a code, or killed by a signal) and knows whether it delivered the stop's SIGTERM and whether it escalated. It reports only one integer: the code, or `128 + signal`. The host cannot tell an exit of 137 from death by SIGKILL, the stop's SIGTERM from a workload that exits 143 itself, a stop that reached the workload from one that did not, or the agent's escalation from the guest kernel's OOM killer (a SIGKILL of the victim, `mm/oom_kill.c:959 @ v7.0`; the agent reads no `memory.events`).

When the guest sends no report (the VMM was killed), the host reads the VMM scope's `memory.events` for the OOM count, maps every error and a one-second timeout to "no OOM", and on a stop does so concurrently with the removal of that scope, so the read can lose the race and answer "no OOM" for a VMM the host's cgroup killed.

## Decision

**The guest reports, with its exit, how the direct child ended (the exit code, or the terminating signal, from the typed wait status) and which stop signal it had delivered before it reaped the child (none, SIGTERM in response to a host `SHUTDOWN`, or SIGTERM followed by the grace-deadline SIGKILL). The host publishes, with each VM exit, a typed OOM observation that separates not read, a zero count, a positive count and an unreadable scope, and it publishes before it removes the scope.**

1. The report is a single cut of the guest-to-host `EXIT` message: the guest kit and the host are one build of one appliance image (ADR-0068), so no old guest meets a new host.
1a. The report is a claim by guest code. The stop word is a claim that the stop signal was delivered; it explains nothing by itself. The host independently records, per execution and before its own `SHUTDOWN` write or terminate signal, that its stop was attempted, and the join reads a delivery claim only over that host fact (ADR-0441, feature delta § 3.4c). The host fact is host-side contract, not part of the wire.
1b. The wire accepts a bounded domain: the exit code `0..=255` (the kernel keeps eight bits of an exit status, `kernel/exit.c:1085`, `:1129 @ v7.0`) and a signal `1..=64` (`_NSIG` is 64, `arch/x86/include/asm/signal.h:11 @ v7.0`). A line outside the domain, or otherwise malformed, is not an exit report: the host rejects it (`guest.report.rejected`) and reads the exit as having no report, from the VMM's own end. A malformed report never reaches the join as a claim.
2. A SIGTERM the agent sends for any reason other than a host `SHUTDOWN` (group cleanup after the child ended, an unparseable control line, control EOF) is not a delivered stop.
3. A guest-reported exit carries the OOM observation "not read": the host's scope read is not the cause of a guest exit. A VMM-only exit carries the observation of the scope read, in one of the four outcomes; a failed read is its own outcome and is never read as a zero count.
4. `VmDriver::stop` awaits the watcher's publication of the exit facts before it removes the scope, so the read precedes the removal on every path.
5. A guest-reported signal death is carried as a signal, not as `128 + signal` in an exit code.

## Alternatives considered

The requirement is that the join of an exit and a stop intent separates the stop's own exit from a crash by observed facts (R1), and that no failed observation reads as a clean one.

- **Keep `EXIT <i32>` and classify by status numbers.** Violates R1 in both directions: a nonzero exit in a SIGTERM handler and a real crash that exits 143 or 137 are misclassified deterministically, and a guest OOM kill reads as the stop.
- **Report an OOM fact from the guest in addition.** Needs a guest memory cgroup that the agent does not create and a guest kernel option this design does not verify; it separates only the case where the OOM killer and the agent's escalation act within one 10 ms supervision poll, in which the escalation was independently sufficient.
- **Have the host track the stop and infer delivery.** Violates the observed-fact rule: the host knows it attempted `SHUTDOWN`, not that the workload received the signal before it exited. The host's record is used only to gate the guest's claim, never to replace it.
- **Trust the guest's claim with no host check.** Violates R1: guest code can forge a delivered stop and launder a crash into the stop's own exit.
- **Accept any integer in the report.** Violates the typed-domain rule: a value no kernel exit status or signal can take would become an exit kind the rest of the system would have to handle; the wire rejects it.
- **Keep the host's "no OOM" mapping and read after cleanup.** Violates R1: a host OOM kill of the VMM reads as the stop when the read races the scope's removal or fails.

The chosen option has the information limits every option has (an exit or SIGTERM from something other than the stop in the instant after delivery; a same-poll SIGKILL tie; a wrapper process that reports its child's death as its own exit). Build cost, stated and not weighed: a typed wire message and its round trip, one new host type for the report and one for the OOM observation, a watcher publication order, and the change of every exit constructor in the tests.

## Consequences

Positive: the join reads facts, not numbers; an unreadable OOM scope is a crash with a typed cause instead of a clean explanation; a signal death is rendered as a signal.

Negative: the driver records a small process-local host fact in each execution's entry as the first step of `stop`; a crash row for a guest-reported signal death changes its wording; every `ExitEvent` constructor and the guest-report fixtures change; `stop` waits for the watcher's publication, bounded by the watcher's own bounds.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c, Gate G-5, V-13, V-17); ADR-0068, ADR-0103, ADR-0439, ADR-0441; `crates/overdrive-init/src/main.rs`; `crates/overdrive-core/src/vm/beacon.rs`; `vendors/linux/mm/oom_kill.c:950-959`, `vendors/linux/kernel/cgroup/cgroup.c:6198`, `vendors/linux/kernel/exit.c:1085,1129`, `vendors/linux/arch/x86/include/asm/signal.h:11` (@ v7.0).
