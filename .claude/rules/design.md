# Design Discipline

Repository-specific rules for DESIGN work. These bind architects, reviewers,
and orchestrators relaying architecture choices to the user.

## Surface material design decisions to the user before they become accepted

**A design document is a record of a proposal, not evidence that the user has
accepted it.** Before a material design decision is marked accepted, carried
into DISTILL, or used to authorize DELIVER, the architect or orchestrator MUST
surface it to the user in the conversation and obtain an explicit approval.
Buried ADR prose, a reviewer verdict, a roadmap, a prior issue, or silence
after an artifact was written is not approval.

This applies to every new or amended decision that changes any of these:

- the owner or meaning of a domain identity, state, lifecycle transition, or
  cleanup authority;
- a public or internal action/port contract, including the meaning of an
  existing field or parameter;
- driver-neutral versus driver-specific policy placement;
- persistence, retry, ordering, recovery, compatibility, or migration
  behavior;
- an explicitly rejected alternative whose exclusion constrains the
  implementation;
- a scope limitation: a cardinality cap, a hardcoded limit with no config
  surface, a restricted input channel, or an excluded protocol or workload kind.
  Each one goes to the user with a proposed tracking issue (CLAUDE.md
  § "Deferrals require GitHub issues"). A "smallest envelope" or "first slice"
  table is not approval of the limits it contains.

The user-facing decision request names the exact proposed contract, affected
owners and boundaries, material alternatives, and the consequence for the
next wave. Write each decision so it can be understood without the agent
report or artifact it came from; a decision ID, reviewer finding or component
name alone is not a decision request. For each decision, state:

- **Context:** what the component does and where it sits.
- **Problem:** what goes wrong today, or what the choice is about, in
  observable terms (what an operator or a request sees).
- **Options:** what each option changes and what it costs.
- **Recommendation:** which option you recommend and why.

Use numbered decisions so the user's approval or rejection is
unambiguous. An architect may write those decisions as **proposed** in an ADR
or feature artifact, but must not label them accepted, amend an accepted SSOT
as if ratified, or dispatch implementation from them until the user explicitly
approves them.

**Ask once per decision, not once per detail.** Approval of a decision covers
the details that work it out within its scope: its exact grammar, names,
signatures, module split, error text, record layout, and the fixes review
rounds make inside it. Do not re-present those details for a second approval,
and do not hold them as "proposed pending review" after the user has approved
the decision they belong to. Surface a detail only when it changes what the
user approved, adds scope, or is itself one of the material choices listed
above that the user has not yet ruled on. A design ready for DISTILL has no
decision list left for the user to re-confirm.

After approval, record the approval in the canonical design artifact with the
decision identifier and date, then proceed to independent design review and
downstream waves. If the user rejects or changes a proposal, revise the
proposal and surface the replacement; do not quietly preserve the rejected
branch as a compatibility exception.

**Reviewers enforce this boundary.** A technically coherent design whose
material decisions were not surfaced to the user is `CHANGES_REQUESTED`, not
accepted. The reviewer must name the missing user decision rather than
substituting its own judgment.

## Design the correct mechanism — never a fallback around a missing fact

**Choose the design that is correct, not the one that changes least.** A
DESIGN is judged by whether its contract makes the wrong state unreachable,
not by how few APIs it adds or how much existing code it reuses. If the
correct design needs a new method, type, error variant, port or wire field,
define it (CLAUDE.md § "Implement to the design" governs crafters, not the
architect) and surface it as a decision.

**A fallback is a design defect.** A fallback, retry-and-guess loop,
exclusion list, preference order, "treat any failure as X" rule, or other
heuristic that exists to compensate for a fact the design cannot observe, or
for a check and an action that are not atomic, means the mechanism is wrong.
Fix the cause instead:

- **Make the fact observable.** Read the typed outcome at the owner that
  produces it instead of inferring it from a downstream symptom (a process
  exit, a timeout, a missing row).
- **Make the claim atomic.** Let the operation that takes the resource report
  whether it got it (`.claude/rules/rust.md` § "Check-and-act must be
  atomic"), rather than guessing beforehand and repairing afterwards.
- **Give shared state one owner, or named holders.** A state that several
  actors can enter or leave needs an explicit holder set, not a convention
  about who acts first.

If the fact genuinely cannot be observed or the step cannot be made atomic,
say why, state the resulting exposure and its bound, and add the validation
item that measures it — never present the heuristic as the design.

**Symptoms during review:** "falls back to", "as a best effort", "treat every
X as a possible Y", a set of "already-failed" candidates consulted on retry, a
weaker behaviour chosen because the correct one "would need new API", or an
accepted exposure that a different contract would remove.

## Rank options by correctness — never reject a more correct option on build cost

**The recommended option is the most correct option evaluated.** Every option
in a decision request lists each requirement it violates: an occurrence it
hides, a history a retention window caps, evidence a fault erases, a state it
leaves unobservable, a merge it gets wrong. The recommendation is an option
with no violations. If no evaluated option has zero, the design says so and
stops for the user; it does not recommend the option with the fewest.

**Build cost is not a reason to lose.** An option that is more correct may not
be rejected because it needs a new type, row family, envelope, accessor,
action, stage, port or more code. It may lose only on correctness, on a
reachable failure it fails to prevent, or on a measured runtime cost that
breaks a stated budget. Build cost is stated so the user can see it; it never
decides the ranking. This is the option-level form of § "Design the correct
mechanism" and the counterweight to § "Correct, and no more than correct":
that rule removes mechanism defending nothing reachable, it never licenses
choosing a weaker contract.

**A review finding is never closed by hiding an occurrence.** A fix that makes
a finding go away by filtering out a case (counting only some causes, skipping
a state, dropping the event that triggered the finding) has narrowed the
contract. Close it by making the case correct, or surface the trade-off to the
user.

**Re-test an inherited deferral.** When an accepted ADR deferred a more correct
alternative ("a follow-up, not the immediate fix", "rejected on cost and
sequencing"), a design touching the same behaviour re-checks whether the
premise of that deferral still holds. A deferral whose premise a later
decision broke is a design finding; a deferred follow-up with no tracking
issue is a finding too.

**Dispatches state requirements, never options.** An orchestrator dispatching
an architect states what must hold, under which faults, and what must survive.
It never names a recommended option, ranks options, or hands over a
pre-narrowed option set (including one copied from an issue). The architect
derives the options.

**Symptoms during review:** an alternative rejected because it "introduces a
new row type / accessor / stage", "closes the gap with zero new primitives",
"is the cheapest", or is "a follow-up, not the immediate fix"; a
recommendation whose stated consequence hides a failure, a restart or an
occurrence; a predicate added during a review fix that excludes a case from a
count or a record; a dispatch prompt that says "recommended" before the design
exists; a design that cites a prior ADR's rejection without checking that its
premise still holds.

**Precedent:** a design for restart history recommended inheriting two row
fields over an append-only crash table, rejecting the table on build cost, and
then closed a review finding by counting only replacements of allocations that
had run, so a failed launch followed by a successful retry showed no restart
at all. The orchestrator had marked the inheritance option recommended in the
dispatch, and the table's earlier deferral rested on a premise (two fields
close the gap) that a later identity decision had already broken.

## Choose kernel or userspace by evidence, never by default

For packet and socket steering, admission, policy enforcement, forwarding and
data relay, evaluate both an in-kernel mechanism (`sk_lookup`, sockops and
`sk_msg`, cgroup socket hooks, tc and XDP, socket maps, kTLS, `splice`) and a
userspace one, and choose the right tool for the job. Neither side is the
default. A kernel mechanism can remove whole classes of userspace state, races
and repair paths (a socket-map entry that disappears when its socket closes
needs no revoke, retry or audit). It also costs new kernel-facing code, verifier
budget and exposure to kernel defects. Userspace code costs copies and state of
its own.

Move work into the kernel only for a gain the design names and the evidence
shows: a measured performance gain, or a correctness property userspace cannot
provide. "It runs in the kernel" is not a gain. If the measurement shows no
advantage, keep the simpler mechanism. Account for where the work is headed
too: a choice that a planned follow-up (for example HTTP/2 framing) must undo
needs a stronger reason.

The ADR records both alternatives, the evidence for each, and why the losing one
lost. This applies to kernel-adjacent dataplane design, not to control-plane
logic.

## Benchmark competing approaches with a spike before choosing one

When a design weighs two or more mechanisms against each other on cost
(userspace versus in-kernel, one library versus another, copy versus zero-copy),
the comparison is a contract-shaping validation item (§ "Run contract-shaping
validation before the design is accepted"). Spike every serious candidate on
the same host and load, measure the property the choice turns on (CPU per
request, throughput, latency, memory), and put the numbers in the decision
request to the user before the choice is approved.

A spike that only proves the chosen mechanism works is not this comparison.
Feasibility evidence answers "can it work", not "is it better". Never approve a
mechanism first and measure it afterwards.

**Precedent** (public ingress gateway, #54): the hyper data path was replaced
by rustls handshakes, kTLS and spliced bodies before anything was compared. The
spike that followed found splicing no cheaper than a userspace copy, so the
kernel path delivered no measured gain. It still added a custom HTTP/1.1 framer,
a kTLS splice relay and a workaround for a kernel splice defect, and HTTP/2
(#341) needs userspace framing anyway.

**Symptoms during review:** a decision justified by "moves work into the
kernel" or "zero-copy" with no measured gain; a spike that validates only the
chosen option; "no performance claim" in the consequences of a design whose
reason for existing was performance; an ADR alternative table with no numbers
for the alternative that lost.

## Ground every kernel claim in the Linux source Overdrive runs

Overdrive runs **Linux 7.0**. Its source is vendored as a submodule at
`vendors/linux`, checked out at the `v7.0` tag. Every claim about kernel
behaviour that a design rests on — networking, sockets, vsock, vhost, BPF
helpers and program types, netfilter, routing, cgroups, process exit,
ordering and locking — is read in that source and cited as
`path:line @ v7.0`. This binds three roles:

- **The architect** reads the source before choosing a kernel-adjacent
  mechanism. A design built on a remembered or assumed kernel behaviour is a
  hypothesis; read the code path, then design.
- **The researcher** cites the vendored source, not a web fetch of another
  version and not prior knowledge.
- **The reviewer** verifies each cited kernel claim against
  `vendors/linux` and rejects a design whose kernel claims are uncited, cite
  another kernel version, or do not match the source.

Source reading establishes what the code does; it does not replace a spike
for behaviour that depends on timing, load or hardware (see § "Run
contract-shaping validation before the design is accepted").

**Symptoms during review:** "the kernel guarantees …" with no `path:line`;
a citation to a different kernel version; a mechanism justified by a
behaviour no one read in the source.

## Correct, and no more than correct

A design is judged on two counts: it must be correct, and it must not carry
mechanism that correctness does not require. Every mechanism names the
failure it prevents, and that failure must be one Overdrive can actually
reach: on its appliance OS, with its vendored Cloud Hypervisor, on its
kernel, through its production entry points (CLAUDE.md § "Overdrive runs on
its own appliance OS", `development.md` § "Ground the premise"). A mechanism
whose failure cannot occur, or that duplicates a guarantee the kernel or
another component already gives, is removed.

Simplifying is not cutting. Before removing a mechanism, trace why it was
added (the ADR context, the spike finding, the review round, the model
counterexample) and confirm the reason is unreal on Overdrive. Removing
something whose reason is real only defers the complexity until it is added
back, which is the circle this rule exists to prevent.

**The DESIGN review round checks both counts.** Alongside correctness, the
subtractive lens (§ "Every DESIGN review round runs four reviewers") asks of
every mechanism: which reachable failure does it prevent, and is there a
simpler mechanism that is still correct? A mechanism that defends an
unreachable failure, duplicates an existing guarantee, or has a simpler
correct alternative the design never evaluated is a review finding, with the
same weight as a correctness defect, and the adversarial reviewer blocks on it
while it is open.

**Symptoms during review:** a defence against a binary, image or kernel
Overdrive never runs; a recovery path for a state that boot reclamation or
the kernel already removes; a timer, poll or retry where the kernel offers an
event; a protocol step whose only justification is a state no production path
produces.

**Symptoms during review:** a userspace listener, proxy, firewall-set
bookkeeping or revoke/retry protocol with no kernel alternative evaluated, or a
kernel mechanism with no userspace alternative evaluated, in the ADR.

## No unrequested scope — agents propose, the user adds

**An agent may not add scope on its own initiative.** A new mechanism,
protocol step, state, test lane, kernel config or build variant, tool, xtask
subcommand, validation item, model check or hazard family, or public API that
no user ruling and no accepted design requires is not the agent's to add. It
goes into the agent's `open` / blockers as a **proposal**, stating:

- **(a) the reachable production failure it prevents**, naming the production
  path that produces it (`development.md` § "Ground the premise");
- **(b) its cost**: runtime cost (hot-path latency, throughput, memory) and
  validation cost (CI minutes, model-check count, wall time and memory, lanes,
  toolchain);
- **(c) the cheaper alternatives** and why each loses.

Only the user adds it. This binds architects, modelers, acceptance designers,
crafters, reviewers and orchestrators alike; it complements § "Correct, and no
more than correct", which removes mechanism, by stopping mechanism from
re-entering through the side door.

- **Fix by removal first.** When a review finding can be closed by removing or
  narrowing something, that is the preferred fix. Every fix states the simplest
  correct alternative that was evaluated.
- **"Small decision" means a choice within existing scope.** Anything that adds
  surface is never a small decision and never passes on reviewer agreement
  alone.
- **Every review round includes a subtractive review** (a simplifier)
  alongside the adversarial one, with equal weight — at DESIGN per § "Every
  DESIGN review round runs four reviewers", at DELIVER per `development.md`
  § "Every code review round runs five reviewers". It flags mechanism, tests,
  checks and text that defend an unreachable failure, duplicate a guarantee, or
  exceed what the contract requires. A gate that only hunts for gaps ratchets
  complexity: each round can add and none removes.
- **Cost budgets.** A design states the hot-path performance budget of what it
  adds and the validation budget (model-check count and time, lanes). Growth
  beyond either needs user approval.

**Symptoms during review:** a mechanism or test introduced inside an agent's
fix with no user ruling behind it; a debug, sanitizer or instrumented build
variant (e.g. KASAN) required by a test; a hazard or check added per clause
"for completeness"; a fault or test seam, flag, enum variant or config surface
whose only producer is a test; a finding closed by adding a component when
removing one would also close it; validation cost growing round over round
with no budget line.

**Precedent:** a sanitizer-kernel stress lane and several test-only production
branches entered a feature's design inside reviewer-driven fixes, none
requested by the user, and validation cost grew until model checking exhausted
host memory and disk.

## One ADR records one decision — never use an ADR as a design bucket

An Architecture Decision Record captures **one independently decidable and
reversible architectural choice**. “System Architecture,” “Domain Model,”
“Application Architecture,” a whole subsystem, or an entire feature is an
organizational category — not one decision. If two parts could be accepted,
rejected, superseded, or reversed independently, they require separate ADRs.

An ADR contains only its decision-specific context and forces; one decision
and its scope; viable alternatives and why they lost; consequences and
trade-offs; status; and links to the authoritative architecture, interface,
diagram, and verification artifacts.

An ADR does **not** contain Rust signatures, enum variants, constructors,
accessors, trait methods, wire structs, error catalogs, file-by-file
implementation instructions, executable test obligations, scenario matrices,
fixture mechanics, mutation targets, runner commands, C4 source or
walkthroughs, roadmap steps, delivery sequencing, review history, validation
output, or a comprehensive feature specification.

Route design content to its owner:

| Content | Authoritative home |
|---|---|
| One architectural choice, alternatives, consequences | One ADR |
| Exact interface contract (API/port) pinned by DESIGN | `docs/feature/{feature-id}/feature-delta.md` under the relevant DESIGN `[REF]` component, driving-port, or driven-port section |
| Current high-level architecture and decision links | `docs/product/architecture/brief.md` |
| C4 diagrams and detailed relationships | `docs/product/architecture/c4-diagrams.md` |
| Executable acceptance scenarios and test obligations | DISTILL artifacts |
| Implementation order, files and quality gates | DELIVER roadmap/artifacts |

Moving Rust signatures out of an ADR does not permit leaving them unspecified:
DESIGN pins the exact **interface contracts** in `feature-delta.md` — public
and cross-crate API and port signatures, wire and persisted formats,
ownership, and invariants — and the ADR links to that contract. Never
duplicate the same normative signature in both places. Internal structure
(private functions, module-private types and visibility, internal state
threading) is not part of the contract: the crafter decides it, per
CLAUDE.md § "Implement to the design".

Before creating or extending an ADR, state its decision in one sentence and
ask whether any clause could be adopted or superseded independently. If so,
split those clauses into separate ADRs and move API references, C4 detail, and
tests to their owning artifacts. Reviewers block an ADR that joins independent
decisions, embeds interface or test specifications, uses an architecture layer
as its decision statement, or becomes large by acting as a feature bucket.

## Do not manufacture amendment history before implementation

An accepted ADR whose decision has not yet been implemented has no operative
historical contract to amend or supersede. When DESIGN review, DISTILL, or
another pre-implementation activity corrects or completes that decision,
incorporate the approved correction directly into the ADR's current Context,
Decision, Alternatives, and Consequences in present tense. Do not add
"amended," revision-history, remediation-history, or supersession prose that
makes an unimplemented proposal read like a sequence of shipped behaviours.

Material corrections still require explicit user approval and independent
design review. Preserve the ADR's acceptance and review provenance, but record
the resulting contract as the one current decision rather than narrating every
pre-implementation draft that led to it. Git history already retains those
drafts.

Amendment or supersession history becomes appropriate only after the prior
decision is operative: its implementation has landed, an external consumer can
depend on it, persisted or wire state exists under it, or production behaviour
otherwise makes the old contract historically relevant. At that point, retain
the old contract and state the amendment or supersession explicitly so readers
can understand compatibility, migration, and operational consequences.

## Preserve the meaning and ownership of existing states

A locally useful readiness check does not automatically own an upstream
lifecycle transition. Before proposing that a handshake, connection,
preflight, acknowledgement, capability, or dependency gate any existing
state, trace the accepted state model first.

Do not infer ownership from names. `READY`, `Running`, `Stable`, healthy,
available, connected, and converged may describe different promises owned by
different components. A mechanism being "ready" is not evidence that it may
gate a state named `Running` or `Ready`.

The order of authority is:

1. accepted ADRs and the architecture brief define the intended contract;
2. current production entry points establish what is implemented now;
3. spike evidence establishes what is technically possible;
4. a proposed design describes what may change.

Never collapse these evidence classes. If accepted design and production
ordering differ, surface the mismatch before recommending a new gate.

## Lifecycle Gate Ownership is a blocking DESIGN artifact

Every DESIGN that adds, removes, or moves a gate must contain a
`Lifecycle Gate Ownership` section. If the feature changes no gate, record
`Not applicable` with one sentence of evidence. A reviewer rejects the design
when this section is absent, incomplete, or contradicted by an ADR or a real
production caller path.

Start with the existing state-ownership matrix:

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| `{existing signal/state}` | `{owner}` | `{meaning from accepted design}` | `{current gates}` | `{unrelated states}` |

Then declare every proposed gate separately:

### Gate G-N — `{gate name}`

- **Existing evidence:** accepted ADR/brief references and the complete current
  production entry point → caller/owner → state-write path.
- **Owner:** the one component allowed to decide the gate.
- **Promise:** the exact condition established when the gate passes.
- **Affected state:** the one state or result this gate may change.
- **Failure projection:** the typed result/state produced by unavailable,
  timeout, malformed, duplicate, cancelled, and disconnected outcomes as
  applicable.
- **Explicitly unaffected:** lifecycle and health states this gate may not
  delay, advance, revoke, or reinterpret.
- **Ordering:** what must happen before and after the gate, including the one
  timeout budget it consumes. Do not multiply an existing deadline silently.
- **Counterexample:** at least one plausible case that demonstrates why the
  gate must not be moved to a broader or earlier state.
- **Evidence lane:** pure/unit, integration, seeded simulation, and/or
  real-kernel/native-metal proof required for the claimed effect.

## Gate placement rules

- Place a gate at the narrowest owner of the promise it establishes. Adapter
  availability normally becomes an adapter result; it does not become driver
  startup failure merely because failing earlier is convenient.
- Preserve existing state meanings. Moving a gate across a state boundary is
  a semantic change even when no enum or wire field changes.
- A proposal that changes state meaning or ordering requires an explicit ADR
  amendment, a `Changed Assumptions` entry quoting the superseded contract,
  and user approval before the new meaning is used.
- Keep failure in its owning domain. Driver lifecycle failures, startup-probe
  failures, readiness ineligibility, and liveness policy are not
  interchangeable error channels.
- Do not solve a first-use race by gating an unrelated earlier state. Specify a
  bounded wait or unavailable outcome at the consuming port unless the
  accepted state contract explicitly makes dependency readiness a prerequisite.
- Reconnect must not silently strengthen a state promise. State whether loss
  revokes the owned state, yields a bounded result, or is ignored, and why.

## Required boundary scenarios

The DESIGN handoff must contain executable obligations for both the affected
state and the states declared unaffected. At minimum, cover:

1. gate available — the owned state/result advances;
2. gate unavailable or timed out — the typed failure lands in the owning
   domain;
3. unrelated state — it still advances or remains unchanged as declared;
4. late success — it cannot resurrect or overwrite a newer terminal state;
5. disconnect/reconnect — ordering, cancellation, and replay behavior are
   explicit;
6. feature disabled — the pre-feature path is unchanged and the new mechanism
   is not activated.

For correctness that depends on ordering, timing, cancellation, retry, or
convergence, the handoff names a seeded `overdrive-sim` invariant. For effects
simulation cannot observe, it names the real production entry point and the
Tier-3 real-kernel or native-metal evidence. A test-only state or hand-wired
adapter is not evidence that the production gate is correct.

## Concurrent protocols carry a model-checked Quint specification

A design that adds or changes a **concurrent, ordered, or crash-sensitive
protocol** — sessions, leases, claims, admission latches, slot or ID
allocation, multi-step boot or teardown ordering, state shared by more than one
owner — carries a [Quint](https://quint-lang.org/) specification of that
protocol, model-checked before independent DESIGN review. Prose review finds
interleaving defects only when a reviewer happens to imagine the interleaving;
a model checker enumerates them.

Every DESIGN contains a `Formal protocol model` section. If the design changes
no such protocol, record `Not applicable` with one sentence of evidence, the
same way as `Lifecycle Gate Ownership`.

### What the specification contains

- **Location.** `specs/quint/<subsystem>/` at the repository root: the specs,
  a `checks.toml` listing every check, `hazard/` variants, `evidence/`, and a
  `README.md` stating the abstraction. The directory is permanent. It is not a
  spike (never `spike-scratch/`) and is not archived at FINALIZE, because
  DISTILL conformance tests reference it (`.claude/rules/testing.md`
  § "Quint conformance").
- **The design's own rules, at the design's abstraction.** Model the owners,
  states, messages and orderings the design pins, not an idealised protocol.
  Where the design is too vague to model, the gap is a design finding: name the
  decision and pin it, do not guess in the spec.
- **Invariants and progress properties** for every safety or liveness promise
  the design makes, each named after the decision it defends.
- **A named `run` for each critical scenario.** Every module that declares a
  `step` relation carries a named `run` for each critical scenario the design
  names: the happy path, each fault-and-recovery sequence the design claims to
  survive, and each boundary the `Lifecycle Gate Ownership` section requires.
  Each run is listed in `checks.toml` as a `[[check]]` with `run = "<name>"`
  and `backend = "evaluator"` (executed by `quint test`; `expect = "holds"`
  when every `expect` along the run must hold). The `Formal protocol model`
  section lists, for each critical scenario, the named run that encodes it;
  these are the runs DISTILL's conformance drivers pin with `#[quint_test]`.
- **Every conformance target is a state machine.** Every spec module a
  conformance driver targets declares a `step` relation. A definitions-only
  module (pure definitions, no state, no `step`) may be imported by stateful
  specs, but it is never itself a conformance target. Behaviour the design
  needs checked against real-kernel or production state is modelled as
  actions over the production-reachable configuration transitions, not as a
  standalone pure function to be evaluated.
- **A hazard variant per design decision.** Remove or weaken the decision's
  rule and show the checker finds a counterexample (`expect = "violation"` in
  `checks.toml`). An invariant that never fails proves nothing; this is how the
  spec proves each decision is load-bearing and each invariant has teeth. The
  unit is the ADR-level decision, not a clause or sub-clause of it: one hazard
  per decision.
- **Witnesses only for states no named run reaches.** A witness (a
  non-vacuity check expecting a violation) is added only for a state that no
  named `run` reaches, because a named run already proves reachability. A
  rejected alternative is recorded in the ADR, never as a model check. A bounded
  check is not added beside an exhaustive check of the same invariant on the
  same main.

  **Symptoms during review:** several hazards for one decision, one per clause;
  a witness for a state a named run already reaches; a `*-alt-*` check that
  models a rejected alternative; an Apalache-bounded copy of an invariant TLC
  checks exhaustively on the same main; validation cost growing with the number
  of clauses rather than the number of decisions.
- **Explicit assumptions.** Kernel, VMM, network and environment behaviour is
  an assumption in the model, never a modelled fact. Each assumption maps to
  the validation item, proven spike fact, or Tier-3 scenario that discharges
  it. An assumption with no discharging item is a design finding.
- **Actions are the production owner's units of work.** Before writing a
  single action, state the runtime's execution model as an assumption in the
  spec's `README.md`: what one atomic step of the owner is (for a reconciler,
  one evaluation of one target that hydrates, plans and applies the whole
  planner output at once), what completes asynchronously afterwards (an
  executor's effect, a dispatched action's result), and what the environment
  does (crash, restart, workload exit). Then model exactly those as actions:
  one `Evaluate(target)` applying everything the planner emits for that tick,
  one action per executor completion, one per environment event. Do not split
  one production step into several actions, or merge several into one, to make
  an invariant easier to state. A spec whose actions do not match the owner's
  units of work produces randomized traces production cannot follow, and the
  conformance driver has to fake the missing interleavings.

  **Symptoms during review:** a randomized conformance run that fails seed
  after seed while each round finds no production defect; spec fixes landed
  one seed at a time ("this action also releases X", "advance the counter on
  crash too"); a driver handler that performs part of a production step, or
  runs extra production work inside a "settle" to catch up with the model; an
  execution model that lives only in the driver's comments.

  **Precedent:** the workload-deletion spec modelled placement, frontend
  release and index reservation as separate fine-grained actions. Seven
  alignment rounds each fixed the seeds then failing and found zero production
  defects, because production reserves an index at every commit and boot and
  runs a target's whole planner output in one evaluation. The fix was to
  rewrite the actions around the evaluation as the unit of work.
- **Environment faults** the design claims to survive (crash at each step,
  foreign mutation of shared kernel state, restart) are modelled as actions.
- **Fairness only on Overdrive's own actions.** A liveness property may rely
  on `weakFair` / `strongFair` only for actions Overdrive's own code performs:
  host-side accepts and reads, our timers and deadlines, our observation of a
  process or VMM exit, our reconcile ticks, delivery of our own stop or
  supersession signal. Guests, workloads, remote peers, the network and
  operators get no fairness: any of them may never act. Every wait on them is
  bounded by an Overdrive deadline or event, and that bound is modelled as a
  fair Overdrive action. Model every participant that waits — a caller that
  retries a modelled step is part of the protocol, not outside it. A finite
  fault budget (`faults < MAX`) is an environment assumption too: state it and
  justify it, or model persistent failure.

  **Why:** fairness on an environment action assumes the environment
  cooperates, which hides exactly the hangs a model exists to find. The
  guest-network activation wait spun forever on a guest that never opened its
  control session; the model missed it because the guest's open was fair and
  the retrying caller was outside the model.

  **Symptoms during review:** `weakFair(Guest…)`, `weakFair(Client…)` or any
  fairness term on an action the workload, peer or operator performs; a
  liveness property whose conclusion only an environment action can make
  true; a wait in the code with no deadline action in the model; a retry loop
  around a modelled step that the model does not contain.

### Pin the observable projection the conformance driver reads

DISTILL replays the spec against production through a `quint-connect` driver
(`.claude/rules/testing.md` § "Quint conformance"), and that driver compares
its `State` with the spec's state after every step. The comparison is only as
honest as the place `State` is read from. **For every variable the spec
models, the design pins the production owner's observable accessor that
yields it**, and names that accessor in the feature-delta interface contract
beside the owner's other public surface: the owner, the accessor's signature,
and the model variable it projects. The driving ports that the spec's actions
map onto are pinned the same way.

An unpinned projection is a design gap, with the same severity as an
assumption that has no discharging validation item. "State is projected from
the owner's observable surface" with no accessor named leaves the driver
author to choose between inventing API, which CLAUDE.md § "Implement to the
design" forbids, and reading whatever is within reach: a `Sim*` adapter's
internals, the driver's own bookkeeping, or a hardcoded value. Either way the
comparison no longer tests the owner. A driver that reads its own
bookkeeping compares the model with itself.

Ghost variables that exist only to state an invariant need the same decision.
Either the owner exposes the fact as an audit or observation accessor, or the
spec marks the variable model-only and the driver does not project it. The
design must not leave it implicit.

A `Sim*` adapter may serve as the source of a projected variable only when it
is the authentic arbiter of a driven-port fact. An example is the host kernel's
holder table for a claimed identifier, which the owner does not hold. The
design names that adapter as the source and pairs it with a Tier-3 scenario
that proves the real adapter reports the same fact.

**Symptoms during review:** a `Formal protocol model` section or feature-delta
that says "projected from the observable surface" without naming an accessor;
a modelled variable with no row in the interface contract; a DISTILL handoff
note that the projection is "a testability boundary DELIVER must expose"; a
conformance `State` field fed from a `Sim*` adapter that the design does not
name as an arbiter.

### Running it

The architect does not write or run the model in its own context. It
dispatches the `quint-modeler` agent (`.claude/agents/quint-modeler.md`) with
the subsystem directory and the decision ids to model, the same way it
dispatches its reviewer, and acts on the returned verdicts, counterexamples and
underspecified points. Model-checking output stays in the modeler's context.

`cargo xtask quint typecheck` and `cargo xtask quint check [--subsystem <dir>]
[--ci] [--jobs N] [--timeout SECS]` run the specs and `checks.toml` inside Lima
(`cargo xtask lima run --`), as one foreground command. Each check states its
expected outcome; a tool error or timeout always fails. The command owns
timeouts (per check `timeout_secs`, overridable by `--timeout`), cleanup of
every Quint and JVM process it starts, and parallelism: each check starts only
when its memory/CPU reservation (TLC heap and workers, or Apalache heap plus
one CPU) fits the budget, so the default run is safe and `--jobs 1` is never
needed; a check that needs more declares `heap_mb` / `workers` in
`checks.toml`. Authors never script their own runners, watchdogs, sleeps or
kills around it. Mark checks that
finish in under two minutes `ci = true`; CI runs them on every change.
Both `typecheck` and `check` fail, naming the spec file, module and run, when
a module that declares a `step` relation declares no named `run`, when a named
`run` is not listed in its subsystem's `checks.toml`, or when a listed run is
declared neither by its spec nor by a file the spec imports.

Evidence is written only by the command: `--record` (one whole subsystem)
is incremental. Each recorded check carries an input key, a sha256 over the
Quint and Java versions, the check's `checks.toml` entry (without `ci`), and
its spec with the transitive closure of the specs it imports. `--record`
re-runs only the checks whose key changed, or that have no usable recorded
result (no key, a missing trace or log file, an outcome that missed `expect`),
and merges their results with the unchanged recorded ones. A change of Quint or
Java version re-runs every check. A check removed from `checks.toml` is
dropped, and a new one runs. `--record --full` re-runs every check. If the
Apalache version differs from the one that produced the carried-over results,
the command aborts without writing and tells you to use `--full`. The result
replaces `evidence/` with the summary (tool versions, spec hashes, every
verdict) and the counterexample traces. `cargo xtask quint verify-evidence`
is the authority: it recomputes every check's input key and fails when a
recorded key is stale, an outcome misses `expect`, or a trace is missing
(evidence recorded without keys is verified by comparing the global input
hashes). Git history keeps earlier runs. When the run was on the metal box, bring the
recorded evidence back with `cargo xtask metal pull
specs/quint/<subsystem>/evidence`. A check that missed its `expect` leaves its
logs and counterexample trace under `target/quint/<subsystem>/<run-id>/` on the
box; bring them back without recording using `cargo xtask metal pull
target/quint/<subsystem>/<run-id>`. The subsystem directory holds only specs,
`hazard/` specs, `checks.toml`, `README.md` and the recorded `evidence/` —
never runner scripts, copies of earlier specs, or per-round directories.

### How results feed the design

- A counterexample against the design's rules is a design defect. Fix the
  design (with user approval per § "Surface material design decisions"), then
  re-run every check.
- A counterexample that only an environment fault reaches is either a
  documented, bounded exposure in the design or a design defect; it is never
  silently dropped.
- The spec states the design's current decisions. When the design changes,
  the spec changes in the same revision.
- **A spec edit keeps its live conformance drivers honest in the same
  commit.** The spec is also the oracle that DISTILL's drivers replay in
  place (`.claude/rules/testing.md` § "Quint conformance"). If an edit
  removes or renames a variable, record field or named `run` that a driver
  projects or pins, update that driver in the same commit, so the
  conformance lane stays green:
  - **The owner already behaves as the new spec says.** Update the driver's
    projection and its `#[quint_test]` names to match.
  - **The owner is still on the old behaviour** (the decision is accepted
    but not delivered). Do three things:
    - Drop the removed fields from the driver's `State`.
    - Delete each `#[quint_test]` whose run is gone, and pin each new run.
    - Mark every test that now diverges pending with
      `#[should_panic(expected = "<its semantic RED>")]`. Take the
      `expected` text from a real run. The DELIVER step that implements the
      decision removes these markers.

  The drivers' work belongs to the acceptance designer, so dispatch it
  alongside the spec edit. `cargo xtask quint typecheck` and `check` fail
  when a driver pins a run that the spec no longer declares. A removed
  variable or field shows up only when the drivers are run.

  **Symptoms during review:** a spec commit that deletes or renames a run,
  variable or field and leaves the drivers that read it untouched; a driver
  whose trace decode fails with a missing field.

### What the specification does not replace

- **Real-kernel evidence.** The model assumes kernel behaviour; Tier-3 and
  native-metal validation prove it.
- **Seeded `overdrive-sim` invariants.** The model covers the abstract
  protocol exhaustively to a bound; simulation runs the real production
  composition. Both are required (§ "Required boundary scenarios").
- **Lifecycle Gate Ownership** and the other DESIGN artifacts above.

## Run contract-shaping validation before the design is accepted

**A validation item whose falsification would change a contract that DISTILL
pins — a wire or persisted format, a port or `Vmm`/driver signature, the
shape of a handle, a state meaning — is run as a spike during DESIGN, before
independent review and before the user is asked to accept the design.** It is
never carried as an Open row into DISTILL. A design that rests on an unproven
assumption about the shape of its own contract is a hypothesis, not a design,
and every DISTILL test written against it is provisional.

- **Classify every validation item when you write it.** If its falsification
  changes a contract shape, or would return a decision to DESIGN, it is
  *contract-shaping* and is run before approval. If a falsification changes
  only a bound, a tuning value, or the internals of one DELIVER step, it may
  stay Open and block only that step.
- **"Blocks DISTILL of X" is not a valid status.** Any row that would say it
  is a contract-shaping item that has not run: run it. DISTILL starts with
  no open contract-shaping items. Not "only for the scenarios that depend on
  them" — a falsification can reshape shared fixtures and the harness too.
- **Spike results feed the design before review.** A falsified item is a
  design defect: remediate it (with user approval per § "Surface material
  design decisions"), update the Quint model if it encodes the fact, then
  review. A held item is recorded as a proven fact with its findings file and
  kernel version.
- **Run them early and in parallel.** Dispatch the probes as soon as the
  assumption is named, alongside modeling and review rounds, so they never
  sit on the critical path at the end. Twelve review rounds are not a
  substitute for one real-kernel run.

**Symptoms during review:** a validation table with `Open` rows whose
"blocks" column names DISTILL or a contract; an approval request that lists
open validation items as "preconditions" of the next wave; a "what blocks
DISTILL" paragraph that is non-empty.

## Orchestrator and reviewer enforcement

Architect recommendations are hypotheses until checked against the lifecycle
matrix. Before relaying a recommendation, the orchestrator must independently
verify its cited accepted contract and production state-write path. Do not
forward a recommendation merely because its local race or failure argument is
sound. Before relaying, test the recommendation against the stated
requirements: do not forward one whose own stated consequence violates a
requirement (§ "Rank options by correctness").

The DESIGN reviewer blocks approval when any of the following is true:

- a gate has no named owner, affected state, or failure projection;
- the proposal uses two readiness-like words as if they were the same state;
- an adapter or probe capability gates driver/allocation lifecycle without an
  accepted contract saying it owns that boundary;
- the design changes state meaning without an ADR amendment and explicit user
  approval;
- unaffected-state counterexamples or executable obligations are missing;
- the cited failure cannot be traced through the real production entry point;
- spike feasibility is presented as proof that a particular architecture or
  state transition is required;
- the design changes a concurrent, ordered, or crash-sensitive protocol and
  the `Formal protocol model` section is absent, has unrun checks, lacks a
  hazard variant per rule, carries an unresolved counterexample, or leaves an
  assumption with no discharging validation item;
- the `Formal protocol model` section names no `run` for a critical scenario,
  or a spec module with a `step` relation declares no named `run`;
- a spec module the design names as a conformance target is definitions-only
  (it has no `step` relation);
- a spec-modelled variable has no pinned owner accessor in the feature-delta
  interface contract, or the action-to-driving-port mapping is unpinned
  (§ "Pin the observable projection the conformance driver reads"), or a
  `Sim*` adapter feeds a projected variable without being named as the
  arbiter and paired with a real-adapter Tier-3 scenario;
- a contract-shaping validation item (§ "Run contract-shaping validation
  before the design is accepted") is still Open;
- a kernel-behaviour claim is not cited against `vendors/linux` at `v7.0`, or
  the citation does not match the source (§ "Ground every kernel claim in the
  Linux source Overdrive runs");
- a mechanism defends a failure Overdrive cannot reach, duplicates an existing
  guarantee, or has a simpler correct alternative the design did not evaluate
  (§ "Correct, and no more than correct");
- the recommended option is not the most correct option evaluated, an option
  was rejected on build cost alone, a review fix closed a finding by hiding an
  occurrence, or an inherited deferral of a more correct alternative was cited
  without re-testing its premise (§ "Rank options by correctness").

This is enforced first as a DESIGN artifact and blocking review contract, then
as executable state-boundary scenarios in DISTILL/DELIVER. Do not claim that
prose alone makes the invariant structurally enforced in production.

## Every DESIGN review round runs four reviewers

**Independent design review dispatches four reviewers in parallel, each with
one lens, on the same artifacts** — the ADR(s), the feature-delta's DESIGN
sections and interface contracts, `design/wave-decisions.md`, the Quint
specification and the spike findings — before the user is asked to accept the
design. Each reviewer reads the same artifacts and has to refute them from its
own angle; one reviewer covering every concern drifts toward its strongest lens
and skims the others. Dispatch every reviewer with an explicit `model: sonnet`,
and name DESIGN mode in the dispatch prompt: the subtractive, security and
performance reviewers also run in code rounds (`development.md` § "Every code
review round runs five reviewers") and read the mode from the prompt.

| Reviewer | Agent | Question it answers | Looks for at DESIGN |
|---|---|---|---|
| **Adversarial** | `nw-solution-architect-reviewer` | Is this design correct, complete, and surfaced to the user? | The blocking list in § "Orchestrator and reviewer enforcement": gate ownership, state meaning, the `Formal protocol model` section and its checks, hazards and counterexamples, pinned projections, open contract-shaping items, kernel citations, material decisions not surfaced |
| **Subtractive** (simplifier) | `subtractive-reviewer` | Which mechanism here defends nothing Overdrive can reach? | A mechanism, protocol step, state, variant, port, validation item, Quint check or test lane with no reachable failure, duplicating a guarantee, or with a simpler correct alternative unevaluated (§ "Correct, and no more than correct"); scope with no user ruling; several hazards per decision, a witness a named run already reaches, a bounded copy of an exhaustive check; validation cost with no budget line |
| **Security** | `security-reviewer` | Which attacker reaches what through this design? | STRIDE per trust boundary the design introduces or changes, within the appliance threat model; authentication and authorization on new surfaces and which CA backs them; identity material placement; input validation pinned in the contract; exhaustion of shared capacity by one untrusted actor, with a bound; cleanup ownership on every exit; secrets in rows, logs and errors; what a failing component leaves exposed; external input with no named boundary |
| **Performance** | `performance-reviewer` | What does this design cost on a path that matters, and is that measured? | A hot-path and a validation budget for everything added; kernel-versus-userspace and competing-mechanism choices backed by same-host, same-load spike numbers for every serious candidate, the losing one included; complexity at a cardinality from a named production producer; per-unit cost on per-packet, per-evaluation, per-request and lifecycle paths; a missing measurement filed as a spike request |

There is no bug hunter at DESIGN. There is no code to trace, and the
ordering, interleaving and crash defects a design can carry are what the
model checker enumerates (§ "Concurrent protocols carry a model-checked Quint
specification") and what the adversarial reviewer verifies through the
`Lifecycle Gate Ownership` and `Formal protocol model` sections. A bug hunter
at DESIGN would re-derive by imagination what the checker enumerates. The
code round adds that lens once there is code.

Findings cite the artifact and its section, decision id or row rather than a
code line, and each carries a reasoning chain from the cited clause to its
consequence. Findings route to the architect, who revises the design; a
finding whose fix is a user decision — a scope addition, a scope limitation
needing an issue, a benchmark that takes exclusive host admission — routes to
the orchestrator, who surfaces it (§ "Surface material design decisions to
the user before they become accepted"). The subtractive lens's finding is the
last bullet of the adversarial reviewer's blocking list: the architect
reviewer blocks on an open one rather than re-deriving it. Each reviewer also
lists the sections and boundaries it checked and found clean, with one line on
how; a clean area without evidence is a skipped area. Review history stays in
the review artifact, never in the ADR (§ "Do not manufacture amendment history
before implementation").

**Symptoms during review:** a design round without the subtractive or the
security lens; a design reviewer dispatched without an explicit model or
without the mode named; a security review that defends against an actor the
appliance OS rules out; a performance finding that demands a timing assertion
in a test; a subtractive finding with no trace to why the mechanism was added;
a "clean" lens that names no section it checked; a design round that dispatches
a bug hunter over prose.
