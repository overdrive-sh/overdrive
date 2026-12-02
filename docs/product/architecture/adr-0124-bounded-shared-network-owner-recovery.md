# ADR-0124 — Reconcile failed shared-network owners for five seconds, then fail-stop

## Status

**Amended 2026-11-20 (GH #374, user ruling 2026-11-20).** The shared audit no
longer compares the guest-flow owner's flow table with the forwarder context's
`inventory()`. The `Forwarder` component is damaged only when its context
fails `Io`; recovery of that component is otherwise unchanged. The
post-repair check that a fresh context shows no live pair, watch or queued end
stays: it runs only after a real repair, where those counts are expected to be
zero. The other shared components' audits, the one-second period, the five-second
bound and the fail-stop are unchanged. Reasons: (1) no reachable divergence —
the owner's table and the module are both Overdrive's own, nothing else touches
the forwarder on the appliance, and no module bug, lost reply or crash scenario
was ever named that makes them diverge; (2) the comparison's only observed
effect was false node-wide recoveries, since a flow's end leaves the owner's
table and the kernel's counts at different instants (a queued end record, a
dropped dial watch), so the 1 s tick read a healthy window as damage, quiesced
every flow and, in one run, ended in fail-stop (RCA
`docs/analysis/root-cause-analysis-serve-forwarder-audit-fail-stop.md`); (3)
it was never modelled in `specs/quint/`. This supersedes the sentence below
that the audit period paces that comparison.

**Population-dependent validation of the bridge topology (2026-10-04) — no
longer applies: the 2026-10-11 amendment below removes the bridge.** E18's
recorded T1 population cannot be provisioned on the sole node-local bridge;
its measured call bounds, recovery-window fit, and double-loss exposure
restatement are unavailable. The accepted cadence, security outcomes, full
audit/restore condition, kill scope/order, and R18/R19 conclusions are preserved;
none is replaced or weakened. See the
[native E18 falsification record](../../feature/netns-density-295/deliver/native-e18-bridge-capacity-falsification.md)
and the feature delta's 2026-10-04 dependency register. The affected DESIGN and
roadmap validation is pending.

**Accepted — the current #295 contract is user-approved and independently
approved through D-295-DISTILL-8 at review iteration 9 on 2026-09-17;
D-295-DISTILL-11 component/task/S37 evidence is autonomously authorized and
pending the trusted-checkpoint review.** This
records RUN-295-B.

**Amended 2026-09-24**, and on 2026-09-30 by user decision 1 of that date, by
the accepted #295 correctness-recovery replacement DESIGN. This decision is operative in code committed at HEAD `db3af700` on the
#295 feature branch (`lib.rs:1406`, `:1412`, `:1449`, `:1458-1459`: quiescence,
the 250 ms retry, and the 20-attempt / 5 s fail-stop; not merged to `main`), and
that implementation does not realize it (#295 `recovery/proof-findings.md`
§3.3). The amendments below keep this decision's intent; their exact contracts
live in the #295 feature delta:

- D-295-R13: a recovery attempt is the failing owners' converge, one full
  audit, and then the TAP restore only if that audit is clean;
- D-295-R14: a complete component matrix with per-TAP quiescence outcomes,
  per-allocation damage attributed separately, and bounded owner calls; the
  per-allocation damage set includes a changed TAP debug message mask
  (D-295-R22, ADR-0130's read-back set);
- D-295-R15: audit and repair of the program, the policy route, the guard
  table, and the members;
- ADR-0138: required composition ports;
- ADR-0140 (withdrawn 2026-10-03 under its native condition): the TPROXY-before-mark
  reorder is withdrawn; the existing mark → TPROXY → accept order is retained.
  The listener-loss sentence of the Decision holds for outbound guest TCP on
  native evidence (E14(c)/(d) ordinary; the named-Service E14(e) `TIME_WAIT`
  door, resolved fail-closed in killed mode with the TAP up), so leg-F/leg-C loss
  does not become a TAP-quiescing kernel-path component and no killed-`serve`
  residue exposure is surfaced to the user;
- ADR-0131: the action shim waits on the release claim before raising a TAP;
  it gains no recovery, reopen, or fail-stop authority.

Three parts of the Decision below are rewritten to user rulings:

- **Kill scope (D-295-R14, user rulings 2 and 8 of 2026-09-24).** As accepted
  on 2026-09-17 the Decision read: *"Kernel-path mismatch also quiesces managed
  TAPs; failure to confirm quiescence kills the affected VMM cgroups and takes
  the fail-stop path."* It now kills only the VMs whose TAPs could not be
  confirmed down or whose own network parts are damaged, and continues repair
  for the rest. The whole workloads slice is killed, and the process
  fail-stops, only when the failing set cannot be determined or a per-VM kill
  cannot be written within its bound.
- **SIGTERM (D-295-R17, user ruling of 2026-09-23).** The CLI selects the
  fail-stop request ahead of SIGTERM as well as SIGINT, and a normal SIGTERM
  exits status 0.
- **Kill loop before the deadline fail-stop (user decision 1 of 2026-09-30).**
  As accepted, and operative on the #295 branch, the Decision read: *"At five
  seconds the internal supervisor sends one typed fail-stop request to the
  CLI-owned serve handle."* A per-VM kill loop in progress at that point now
  runs to its end first, so the request can follow the five-second deadline
  by the rest of that loop. Stopping a VM whose TAP could not be confirmed
  down outranks the exact moment of the request.

**Amended 2026-10-11 (GH #295, user rulings INB-1, R2-END, R2-DRAIN and
QHOLD).** Under the vsock attachment design (ADR-0145) VMs have no TAP,
bridge, TCX link, endpoint map or bridge guard, so the clauses of this ADR
that act on them no longer apply. Each superseded clause and its
replacement:

- **TAP quiescence** — the Decision's "Kernel-path mismatch also quiesces
  managed TAPs" and the containment it provides. Replaced by forwarding
  quiescence, which refuses flow admission and aborts every live flow with a
  reset (ADR-0160).
- **TAP restore** — D-295-R13's "then the TAP restore only if that audit is
  clean" and the Decision's "Admission reopens only after all invariants
  pass and quiesced TAPs are restored". Replaced by restoring a counted,
  move-only quiescence hold: a recovery restores only its own hold, after its
  repair and a clean audit, and forwarding reopens only when the last hold is
  restored; aborted flows are not reinstated (ADR-0169, ADR-0160).
- **Per-TAP outcomes** — D-295-R14's per-TAP quiescence outcomes, the
  per-allocation damage set (TAP deleted, owner, persistence, debug message
  mask (D-295-R22), host-side MAC, TCX link or classifier, link pin,
  endpoint entry, bridge-guard member) and the common-cause consequence
  paragraph about a flushed managed-TAP set or endpoint map. Replaced by the
  shared components of the guest-flow owner (forwarder bookkeeping, flow and
  control listeners, leg-F, leg-C, firewall rules and sets, DNS); no VM has
  per-allocation network parts to audit.
- **Kill scope keyed on TAPs** — the Decision's kills of VMs whose TAPs could
  not be confirmed down or whose own network parts are damaged, the
  whole-slice kill when the TAP set cannot be determined, the 2026-09-24
  "Kill scope" rewrite, the 2026-09-30 kill loop before the fail-stop, and
  the alternatives and consequences that argue them. Replaced by flow abort
  (ADR-0160): a VM with no forwarded flows emits nothing, so recovery kills
  no VM; a failed recovery ends in this ADR's fail-stop.
- **Bridge-era audit set** — "bridge/TAP membership, TCX program/link/ifindex,
  endpoint maps, bpffs pins" and the "same production path" paragraph for
  `SharedGuestNetworkOwner`'s bridge/TAP/TCX/map/pin/guard ownership.
  Replaced by the guest-flow owner's audit of the components above; the
  one-second audit period, the 250 ms retry and the five-second bound stay.
- **Bridge double-loss exposure** — the Consequences' TCX-entrypoint and
  bridge-guard double loss. No longer reachable.
- **E18 bridge validation** — the PENDING status paragraph above. No longer
  applies.
- **Boot** — "only the supervisor capability may open it after VMM and
  stale-attachment reclamation prove zero managed TAPs". Replaced by boot
  reclamation of every VM the new process does not supervise, and by a failed
  boot write of the shared mTLS table refusing boot (ADR-0184).

A recovery quiesces node forwarding by taking a counted, move-only
quiescence hold and reopens it only by restoring that hold (ADR-0169). A
hold dropped without a restore cannot reopen forwarding: it increments the
guest-flow owner's leaked-hold count and forwarding stays quiesced. **The
supervisor treats a leaked-hold count above zero as an exhausted recovery**:
it takes this ADR's typed fail-stop path at once, without waiting for the
five-second bound. The external restart then converges on boot, including
the shared mTLS table write, whose failure refuses boot (ADR-0184). The
one-second audit period no longer paces any comparison of the guest-flow
owner's flow table with the forwarder context's inventory; the `Forwarder`
component's damage signal is the context's `Io` failure alone (amended
2026-11-20, GH #374, see Status). The EXEC gate,
the supervisor and `ServerHandle`
ownership, the DNS task owner, exact-port listener recovery, the fail-stop
request and the CLI's bounded shutdown are unchanged.

## Context

**Current validation — 2026-10-03 (RECORDED):** the ADR-0140-dependent
listener-loss rationale and the Decision's pure-listener non-quiescence are
recorded on native evidence. Native E14(c)/(d) fail closed under the current
mark-before-TPROXY order, so the R19 reorder is withdrawn under its accepted
native condition; the named-Service E14(e) guest `TIME_WAIT` door is resolved
fail-closed (`reopened=false`, wildcard `accepts=0`) in killed mode with the
guest TAP up. A pure listener failure therefore does not quiesce TAPs, justified
by native evidence rather than by a reorder, and the single-loss confidentiality
outcome is preserved. This preserves the DNS classification, EXEC closure,
exact-port repair, Clock bounds, full audit/restore condition, and every
per-TAP/per-VM kill rule, and selects no new quiescence behavior. The complete
dependency map is the #295 feature delta's *Native falsification register*; the
recorded replacement and its provenance are
[R19 replacement DESIGN](../../../.context/r19-replacement-design.md).

The shared bridge, leg-F/leg-C listeners, DNS loop, TCX links/maps/pins, and nft
guard/routing state affect every local microVM. Startup probes do not detect a
later task exit or kernel-state loss. Keeping new guest command release open
after such a failure would turn a node-global dependency into an undetected
partial service.

The repository assumes an appliance process supervisor, but contains no shipped
service-unit restart policy or restart proof. #295 can fail-stop `overdrive
serve`; it cannot claim that an external supervisor restarted it.

Bounded recovery followed by escalation is the Erlang/OTP supervisor and systemd
`StartLimitBurst` shape; Cilium's controllers instead retry without bound. Both
families exist in mature systems. Periodic audit-and-repair of owned rules and
set members is what Calico Felix does, but Felix's refresh intervals (90 to 180
seconds) exist for drift correction. The one-second audit here is a security
detection bound on how long a lost classifier or guard can go unnoticed, which
is why it is one to two orders of magnitude tighter. When no system confirms
enforcement, mature dataplanes keep enforcing the last state (Cilium) or scope
remediation to the affected workloads (Istio's repair controller); none kills
every workload on a node locally. (Research:
`docs/research/networking/netns-density-295-replacement-design-prior-art-comprehensive-research.md`,
Findings 8.1, 8.2 and 8.3.)

## Decision

Listener/DNS task completion is observed immediately. A one-second audit checks
bridge/TAP membership, TCX program/link/ifindex, endpoint maps, bpffs pins, and
normalized nft rules/sets. Detection atomically closes new EXEC release and
emits component/cause degraded health. Kernel-path mismatch also quiesces
managed TAPs. Quiescence reports, for each managed TAP, whether it was read back
administratively down. The VMM cgroup of each allocation whose TAP could not be
confirmed down is killed, and bounded repair continues for the rest. An
allocation whose own network parts are damaged (its TAP deleted; its owner,
persistence, or debug message mask changed; its host-side MAC a reserved
address under ADR-0130's invariant (ADR-0144), or missing from the read-back;
its TCX ingress or egress link or classifier detached; or its link pin,
endpoint entry, or bridge-guard member gone) is handled the same way: only its
VM is killed, and the node is not fail-stopped for it. A host-side MAC that
changed to an unreserved address is not damage. A killed VM's parts are no
longer audited or restored, so recovery can reopen for the rest. The kills
that answer one report form one loop, which runs to its end before any further
owner call and any fail-stop. Every kill write is bounded, and a write that
misses its bound has failed. When the platform cannot determine which TAPs are
down (the quiescence call fails as a whole or misses its bound), or a per-VM
kill cannot be written within its bound, the whole workloads slice is killed
and the fail-stop path is taken. Whole-node fail-stop otherwise remains only
for node-level components that fail bounded repair.

A consequence of the per-allocation classification, stated so it is not
mistaken for a repair path: a single common-cause loss that manifests as
per-allocation damage across every allocation — a flushed managed-TAP nft set
or a flushed endpoint map that removes every entry while the set or map identity
itself survives the node-level check — is classified per allocation. Every
affected VM is then killed, EXEC is left Open, and no node-level repair is
attempted, because the node-level identity check passed. This is the accepted
behaviour of the user-approved per-allocation kill scope, not a defect in it;
the ruling is not reopened.

EXEC closure and VM release share one lock-based gate. `VmDriver` obtains a
release claim before taking the deferred EXEC values and holds it through writer
acknowledgement. Detection changes Open to Recovering under that lock; later
release attempts wait, then proceed only after recovery or refuse on FailStop.
Already-written commands are never paused or frozen, and the public `Driver`
trait is unchanged.

The dependency graph is control-plane → worker → core, so
the paired gate/supervisor capabilities and request/recovery vocabulary live in
dependency-neutral `overdrive-core`. One wiring constructor over the injected
clock creates both opaque capabilities: `VmDriver` receives only release-claim
authority, while the control-plane supervisor and `ServerHandle` retain only
recovery/reopen/fail-stop authority over the same private state. This closes the
cross-crate contract without changing the accepted runtime gate behavior or
`Driver` trait.
Exact types and signatures remain single-sourced in the #295 feature delta.

`ServerHandle` retains exactly one private supervisor owner containing the
capacity-one receiver, sole supervisor join, paired EXEC supervisor capability,
and intentional-shutdown token. Its public wait delegates. Every abnormal
return/error/panic/cancellation/channel-close class writes FailStop before the
typed request returns; intentional shutdown is signalled and joined separately.
The same supervisor owns the private DNS task owner, so DNS task loss and
recovered replacement cannot create a second observer or recovery authority.

The DNS task owner has explicit Running, Exited, Replacing, ShuttingDown, and
Stopped states. Recovery publishes a replacement only after the prior task is
terminal and the replacement responder has passed exact bind/probe/read-back.
Cooperative stop/join is primary; bounded abort-and-await is only the recorded
backstop. A live join handle is never overwritten, dropped, or detached, and
intentional shutdown prevents subsequent replacement publication.

New wiring starts BootClosed, not Open. Only the supervisor capability may
open it after VMM and
stale-attachment reclamation prove zero managed TAPs and fresh listener/owned-
rule recovery completes full read-back. A failed precondition, replacement,
rollback, or audit leaves it closed and refuses startup. Runtime still uses
Open/Recovering/FailStop with exact prior-port rebind and no target rewrite.

The preceding startup scratch proof is produced by the actual private host-
owner algorithm.

The owner retries the exact failed component every 250 milliseconds through the
same production convergence and read-back path for at most five seconds.
Admission reopens only after all invariants pass and quiesced TAPs are restored.
Existing enforced handles remain owned during this bounded interval; new
connects or DNS queries fail while their socket owner is absent.

For bridge/TAP/TCX/map/pin/bridge-guard ownership, “the same production path”
means the same `SharedGuestNetworkOwner` object used at boot and inherited by
allocation provision/teardown. Its audit is non-repairing; convergence and TAP
quiescence are separate awaited effects.

The shared-owner plan, ports, facts, scratch observations, and orchestration
error live in `overdrive-control-plane::guest_network`; the private host owner
composes `overdrive-netlink` and `overdrive-dataplane::guest_tcx`. Dataplane
owns aya attach projection and raw aya source errors, netlink owns its existing
source error, and core contains neither. The control-plane supervisor and sim
therefore consume one source-bearing result without a duplicate error family.

The shared-network audit result carries both the first failed closed component
and its exact existing guest-network source. The host owner derives that pair
from real read-back. Listener return/error/panic/cancel/channel-close outcomes
are classified by the worker's private real Tokio task owner.

Leg-F and leg-C recovery may bind only the exact previously recorded address and
port. It never selects a new ephemeral port or rewrites nft targets. Exact-port
bind/read-back failure retries within the same five-second window and then
fail-stops. A pure listener failure does not quiesce TAPs or existing commands.

At five seconds, once any kill loop in progress has run to its end, the
internal supervisor sends one typed fail-stop request to the CLI-owned serve
handle. The CLI selects that request ahead of SIGINT and
SIGTERM, bounds the entire graceful shutdown attempt to ten more seconds, and
exits status 1 on completion, shutdown error, or hard timeout. Timeout uses
immediate process exit so an unbounded owner teardown cannot extend the bound.
Normal SIGINT and SIGTERM keep status 0. Exact public request/method/error
shapes live only in the feature delta.

The `ServerHandle` itself retains the sole supervisor join handle, request
receiver, and supervisor half of the paired EXEC wiring. Its wait observes
supervisor normal return, typed task
error, panic, cancellation, and request-channel closure as distinct typed
fail-stop causes and closes EXEC before returning any of them. An explicit
fail-stop sender parks until normal owner shutdown, so join observation cannot
mask its request. Intentional SIGINT or SIGTERM shutdown cancels the supervisor
only after the CLI has left this wait. No second supervisor task or hierarchy is added.
The public request carries recovery elapsed time as `std::time::Duration`
measured monotonically from detection, never as a raw millisecond integer.
The existing EXEC-gate state also owns the latest recovery snapshot under the
same lock: first detection records component/start time/zero completed
attempts; each complete converge-plus-full-read-back attempt advances the count
and records the first invariant still failing in a fixed audit order. Partial
repair never reopens admission. An abnormal supervisor exit copies that
snapshot into the request before changing the gate to FailStop. If recovery
never began, it deterministically reports component `Supervisor`, zero
attempts, and `std::time::Duration::ZERO`. No second synchronization or
recovery-state owner is added; the dependency-neutral capability is the single
cross-crate projection of this state.

Fail-stop records an abandoned ownership inventory; graceful drain records
completion or hard-timeout abandonment. The next boot records recovered residue
counts and empty complements after reclamation/sweep. External restart is an
explicit deployment precondition, not a #295 mechanism. Production readiness
must prove a real supervisor starts a new process and that boot probes and
reclamation complete before admission reopens.

The runtime never constructs its successor process or handler. No public gate
accessor exists; EXEC closure is observable only through the gate's behaviour
and the structured unhealthy event. The evidence obligations for this decision
(seeded, in-process, conformance, and native-metal lanes, including S-ND295-33
and S-ND295-37) live in the #295 feature delta, not in this record.

## Alternatives considered

### Immediate fail-stop

Rejected. It is simpler but discards a bounded opportunity to repair a transient
shared task or kernel-object loss through already-required idempotent
convergence.

### Remain degraded until operator restart

Rejected. It has no automatic recovery bound and leaves an appliance node
indefinitely unable to release new workloads.

### Kill every workload VMM whenever any TAP cannot be confirmed down

Rejected by the user ruling of 2026-09-24 (D-295-R14). When the platform knows
which TAPs failed to go down, only those VMs can still emit frames, so killing
the rest destroys healthy workloads for no isolation gain. The whole-slice kill
remains the fallback when the failing set cannot be determined.

### Treat one VM's damaged network parts as a node-level failure

Rejected by the user ruling of 2026-09-24 (D-295-R14). A deleted TAP, a detached
TCX link, or a missing link pin, endpoint entry, or guard member belongs to one
VM. Node-level convergence does not rebuild per-VM parts, so the failure would
persist to the deadline and fail-stop every workload on the node for one VM's
loss. Killing that VM removes its only frame source, and its lifecycle replaces
it.

### Let the recovery deadline cut a kill loop short

Rejected by user decision 1 of 2026-09-30. A fail-stop that interrupted the
loop would leave a VM whose TAP could not be confirmed down, or whose parts are
damaged, running through the drain and the CLI's ten-second bound. That VM is
the one that can still emit frames. Leaving a kill write unbounded instead
would let one hung `cgroup.kill`, serialized by the kernel on the global cgroup
lock, stall recovery and the fail-stop indefinitely; a missed bound is
therefore a failed kill.

## Consequences

Positive: every shared owner has a detection signal, fail-closed admission
response, bounded repair window, and terminal outcome. Negative: the control
plane gains a one-second audit and shared-owner supervisor, and recovery still
depends on an external process supervisor after fail-stop. No HA, new daemon, or
durable recovery state is introduced. The control-plane/CLI boundary gains one
typed shutdown request and wait method so the current CLI handle owner can apply
the hard outer bound and non-zero exit. The confidentiality guarantee covers
healthy state and any single owned-component loss. Arbitrary near-simultaneous
external deletion of both a TAP's TCX entrypoint and the independent bridge
guard can restore ordinary forwarding for at most the one-second audit interval
before managed TAP quiescence; this bounded double-loss exposure is an accepted
RUN-295-B downside, not described as fail-closed. A TAP that quiescence cannot
confirm down stays exposed until its VM's kill write lands, which the kill
loop reaches within its measured time; the feature delta restates the bound
with the placeholder-population measurements. A kill loop in progress at the
deadline can delay the fail-stop request past five seconds by the rest of that
loop.
