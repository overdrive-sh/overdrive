# Feature delta: restart history across replacement

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 and D2 await user approval (`.claude/rules/design.md`). Code anchors are at HEAD `5d52082b1`; line numbers drift, names are the stable anchor. Builds on `docs/feature/random-allocation-identity/feature-delta.md` (ACCEPTED, mid-DELIVER; none of its decisions is amended or re-opened) and is independent of `docs/feature/terminal-alloc-retirement/feature-delta.md` (PROPOSED): it works with or without retirement and is what keeps the history when retirement lands.

ADRs (one decision each): ADR-0427 (D1), ADR-0428 (D2). Amends on approval (dated amendment in ADR-0078, which is implemented): **ADR-0078** D1 postconditions and D2 builder contract. ADR-0105, ADR-0411 and ADR-0413 are unchanged.

## Wave: DESIGN / [REF] Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, the allocation reaches `Running`, it crashes (or is liveness-killed, platform-reclaimed, or restarted by `overdrive workload restart`), the exit observer or the stop path writes the terminal row, `WorkloadLifecycle::restart_outcome` (`overdrive-reconcilers/src/workload_lifecycle.rs`) emits `Action::RestartAllocation` through `restart_allocation_action` (the only constructor, with `Action::StartAllocation` in `fresh_outcome`), and the shim's `RestartAllocation` arm (`overdrive-control-plane/src/action_shim/mod.rs`, the arm that re-reads and fences the predecessor `prior_row`, requires it `Failed` or `Terminated`, then launches `spec.alloc`, a fresh id) writes the successor's rows.

Where the history is lost, read at HEAD, in the successor's three first-row creators in that arm:

| First-row creator on the restart arm | Call at HEAD | Prior passed |
|---|---|---|
| `record_pending_launch` (the `Pending` launch record) | `existing` read at the successor key | none (key is new) |
| `fail_closed_on_netns_provision` (provision failure) | `prior` argument | `None` |
| the successor `Running` / `Failed` row (`build_alloc_status_row`) | final argument | `None`, even when a `Pending` row was just written |

`build_alloc_status_row` derives `last_terminated` and `restart_count` only from its `prior` argument (`CrashFacts::advance`, `overdrive-core/src/traits/observation_store.rs`), so the successor starts at `restart_count = 0`, `last_terminated = None`. The shim already holds the predecessor row in hand (`prior_row`, read before any effect), so no extra store read is needed. The defect is encoded as a contract in `action_shim/replacement_acceptance.rs`: the fixture predecessor carries `restart_count: 6` and the test asserts the fresh successor has `restart_count == 0` and `last_terminated.is_none()` (two sites). `overdrive workload describe` renders `Restarts` and the `last terminated:` block from those row fields (`overdrive-cli/src/render.rs`, `render_last_terminated_detail`, the Service table), so the operator sees `Restarts 0` after a crash and recovery. Nothing in a reconciler reads either field (grep of non-test source: only `handlers.rs`, `api.rs`, `render.rs` and the builder), so they are pure observation.

No `Sim*`-only state is involved: the path is `serve` plus `deploy` with the real composition. The feature is production-drivable: crash a deployed workload, then `describe`.

Prior art, from memory and not re-verified for this design (ADR-0078's research is the evidenced source): Kubernetes' `restartCount` is per container within one pod and a replacement pod starts at zero, and Nomad keeps `Restarts` per allocation. Neither precedent carries a count across a replacement that gets a new identifier, so there is no verified precedent for D1; it follows from ADR-0078's own ruling that a crash must stay observable.

## Wave: DESIGN / [REF] Decisions (proposed)

| Id | Decision | ADR | Amends |
|---|---|---|---|
| D1 | A replacement allocation's first row carries the crash history of the allocation it replaces (snapshot of the terminal predecessor, continued count); later rows forward it; the same-key recovery rule is removed | 0427 | 0078 D1, D2 |
| D2 | A restart is counted once, on the first row of the replacement of an allocation that ran (its `started_at` present); every cause counts; a fresh placement and a new incarnation start at zero | 0428 | 0078 D1 postcondition |

Options evaluated for D1: inherit at the first row (chosen); derive at read time from ordinal-ordered rows and delete the fields (capped by retirement's window of six, loses crashes older than the window); a workload-level history record (survives retirement, but new row family, writer race, store surface and teardown stage). Options for D2: count at replacement of an allocation that ran (chosen); count every replacement created; count at `Running` only; exclude operator restart and reclamation. Reasoning is in the ADRs.

## Wave: DESIGN / [REF] Interface contracts

### 3.1 `overdrive-core`: `CrashFacts`

`CrashFacts` (`traits/observation_store.rs`) keeps its two fields and becomes two pure constructors in place of `advance`:

- `CrashFacts::forward(prior: Option<&AllocStatusRow>) -> CrashFacts`. `None` gives `last_terminated: None, restart_count: 0`. `Some(p)` returns `p`'s two fields verbatim. No snapshot, no increment: it is the rule for every row after an allocation's first.
- `CrashFacts::replace(predecessor: &AllocStatusRow) -> CrashFacts`. `#[must_use]`, pure, total.
  - Precondition: `predecessor` is the terminal row the new allocation replaces. A non-terminal `predecessor` is not a replacement: the function returns `forward(Some(predecessor))` and increments nothing (defined, not a panic; the shim fences terminal before any call).
  - Postcondition for a terminal `predecessor`: `last_terminated == Some(<verbatim snapshot of predecessor>)` (the same private snapshot constructor, same field set, `terminated_at` = the predecessor's `updated_at`; the predecessor's own `last_terminated` is not nested, depth stays 1); `restart_count == predecessor.restart_count + 1` when `predecessor.started_at.is_some()`, else `predecessor.restart_count`; saturating at `u32::MAX`.
  - Invariant: `last_terminated` never describes the row that carries it (ADR-0078 D1), still true: it describes the predecessor.
- `advance` and its `terminal -> non-terminal` snapshot/increment, and the operator-stop and reclamation paragraphs of its rustdoc, are deleted (single cut; no allocation key is superseded from terminal since ids are never reused, ADR-0411). The `is_terminal` predicate stays. DELIVER repeats the grep for any writer of a non-terminal row over a terminal one at one key; a hit routes back to DESIGN.

The row layout, `LastTerminated`, `AllocStatusRow` fields, envelope and every `ObservationStore` implementer are unchanged. No wire, OpenAPI or CLI change: `describe` already renders the two fields.

### 3.2 `overdrive-control-plane`: the row builder takes a predecessor, not a bare prior

`build_alloc_status_row` (`pub(crate)`, `action_shim/mod.rs`) replaces its final argument `prior: Option<&AllocStatusRow>` with a required crate-private value of a three-case type, `RowPredecessor<'a>`:

- `Fresh`: no row exists and no allocation is replaced. Facts are `forward(None)`.
- `SameAllocation(&AllocStatusRow)`: the row this write supersedes at this allocation's own key. Facts are `forward(Some(row))`.
- `ReplacedAllocation(&AllocStatusRow)`: the terminal row of the allocation this one replaces, used only for the first row of a replacement. Facts are `replace(row)`.

The builder derives the two fields from this value and takes no `CrashFacts` from callers (ADR-0078 D2's rule stands). The `alloc.restart.observed` event fires when the facts' count is above the replaced row's count, as today, now at the first row of the successor. The `ordinal` argument stays a separate required argument and is the action's ordinal for a `ReplacedAllocation` row; the builder never takes the ordinal from the predecessor (section 3.4 of the random-allocation-identity delta). A call site that today writes `prior.map_or(ordinal, |row| row.ordinal)` applies it to `SameAllocation` only; passing the predecessor as a bare prior would stamp its ordinal on the successor, which is why the case is explicit.

Writers that change on the `RestartAllocation` arm; every other writer keeps its rule with `Some(row)` becoming `SameAllocation(row)` and `None` becoming `Fresh`:

| Writer | Predecessor argument |
|---|---|
| `record_pending_launch` (first row; the function also keeps its duplicate-dispatch fence on `existing`) | `ReplacedAllocation(prior_row)` when no row exists at the successor key |
| `fail_closed_on_netns_provision` called from this arm | `ReplacedAllocation(prior_row)` |
| the successor `Running` / `Failed` row | `SameAllocation(pending_row)` when the `Pending` row was written; otherwise (no guest transport, simulated fixtures) `ReplacedAllocation(prior_row)` |
| `ended_launch_row`, identity-failure and superseded-launch endings, boot `close_lost_launches` | `SameAllocation(pending)`: unchanged forwarding |
| `StartAllocation` arm | `SameAllocation(prior_row)` or `Fresh`: unchanged; a fresh placement has no predecessor (D2) |

Exit observer, `FinalizeFailed`, `StopAllocation`, reclamation, and the mTLS and guest-activation fail-closed writers supersede a row of their own key: `SameAllocation`, unchanged.

Crash points and re-issue: the facts are a pure function of the predecessor row the shim holds and are written in the first row. A crash before the first row writes nothing; the next evaluation re-issues from the same terminal current row and recomputes the same values. A crash after the first row leaves that row current, and nothing replaces it until it ends terminal. A replacement is created only from a terminal current row, and the successor's first row is written once, so one predecessor yields one increment on any path that leaves a row.

### 3.3 Reuse analysis and contract shapes

| Component | Existing alternative | Verdict | Contract shape, universe, assertion |
|---|---|---|---|
| `CrashFacts::replace` / `forward` | `advance` (same module) | extend: two constructors replace one; `from_superseded` reused | pure-function; no universe; proptest over predecessor rows (terminal and not, ran and not, count at saturation) and mutation target |
| `build_alloc_status_row` | itself | extend: argument type | bounded-change: one row; shim acceptance asserts the first row's two fields and that every later row forwards them |
| `RestartAllocation` arm first-row writers | itself | extend: pass the held predecessor | bounded-change: the successor's key only; the predecessor row is byte-unchanged (existing assertion in `replacement_acceptance.rs`) |
| `describe` renderers, wire body, API | `render_last_terminated_detail`, `LastTerminatedBody` | reuse unchanged | none added |
| restart budget | `WorkloadLifecycleView.restart_counts` | not touched; the row count is a separate observation (ADR-0078 D3) | single authority stays in `WorkloadLifecycle` (ADR-0087) |
| a workload-level history record | none | not created (ADR-0427) | |

### 3.4 Observable behaviour (acceptance criteria, behavioural)

- After a crash and the replacement reaching `Running`, `describe` for the workload shows `Restarts` one higher than the crashed allocation's, and a `last terminated:` block with the crash's reason, exit code and stderr tail.
- Three consecutive crashes give `Restarts 3` on the running allocation, with `last terminated:` naming the third crash.
- A replacement of an allocation whose launch was rejected, a provision failure, or a launch abandoned at boot does not raise `Restarts`; `last terminated:` names the rejection.
- Operator `workload restart` and platform reclamation raise `Restarts` by one each.
- After `workload delete` and redeploy, or a fresh placement, `Restarts` is 0 with no `last terminated:` block.
- The value survives retirement of every predecessor row.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

Not applicable: no gate is added, removed or moved. The change adds two row facts written inside the existing first-row write of a restart; `Pending`, `Running`, terminal and every transition owner keep their meaning, and the shim's predecessor fence (`Failed` or `Terminated`, `allocation_attempt_transition` Ready) is unchanged.

## Wave: DESIGN / [REF] Formal protocol model

Not applicable, with evidence: no ordering, owner or crash point is added. The two facts are a pure function of one immutable terminal row already read before any effect, written in the first row of the successor, which is the one write the accepted `random-allocation-identity` spec already models (crash points c2 before and c3 after the first row). A re-issue after c2 recomputes from the same predecessor and no row exists to double-count; after c3 the first row is durable and current. Safety of the count is covered by a proptest on `replace`/`forward` and the shim acceptance with a crash between first row and launch outcome. If the user wants the count modelled, the proposal is: add a per-row count variable, one invariant (the current row's count equals the number of ran-and-replaced allocations in its chain) and one hazard (first row built without its predecessor) to `specs/quint/random-allocation-identity/`; cost one invariant, one hazard check, about 10 s in CI; it prevents a regression that the shim acceptance already pins. Not proposed as default (`design.md` § "No unrequested scope"). No Quint dispatch is needed.

## Wave: DESIGN / [REF] Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | the restart arm holds the predecessor row before any effect and fences it terminal | contract-shaping (D1) | **Held**: `find_prior_alloc_row(obs, &alloc_id)`, `Failed` or `Terminated` check, then successor work |
| V-2 | the first-row creators of a restart successor are exactly the three in the premise table | contract-shaping (D1) | **Held** by reading the arm; DELIVER re-greps `build_alloc_status_row` callers |
| V-3 | no reconciler or other consumer reads `restart_count` or `last_terminated` | not contract-shaping | **Held**: grep of non-test source finds only the builder, `handlers.rs`, `api.rs`, `render.rs` |
| V-4 | every terminal writer forwards `started_at`, so "ran" is readable from the predecessor (D2) | contract-shaping (D2) | **Held** for the exit observer (`prior.started_at`), the stop arm (`prior_started_at`) and reclamation (`prior_row.started_at`); `FinalizeFailed` forwards `prior_row`'s via the same builder arguments (not individually re-read). A terminal writer found that drops it routes back to DESIGN |
| V-5 | nothing writes a non-terminal row over a terminal row at one key (the removed rule is unreachable) | not contract-shaping | Held by the identity decisions; DELIVER grep |

No contract-shaping item is open. No kernel behaviour is claimed; no `vendors/linux` citation applies.

## Wave: DESIGN / [REF] Budgets

Hot path: none. The shim already holds the predecessor row; the added work is one clone of one `LastTerminated` (bounded strings: `stderr_tail` is bounded at the observation seam) per restart, at an issue, never per evaluation or per request. Validation: no new lane, no Quint check, no xtask command.

## Wave: DESIGN / [REF] Open questions and scope limitations (surfaced, none filed)

- **Depth one.** The detail of crash N-1 is lost when crash N is snapshotted (inherited from ADR-0078 D1, unchanged). The platform plan for fuller history (an append-only crash table, ADR-0078 Alt-C) was not searched for an issue number here (no `gh` access in this design pass); the user decides whether it needs one.
- **History ends at a fresh placement and a new incarnation** (D2). This is the definition of the counter, not a cap, so no tracking issue is proposed; the user rules on the semantics.
- **Inherited single-writer precondition** (ADR-0078 D3): a concurrent second emitter of the row could lose an increment permanently. Inheritance adds no new writer; the standing constraint is unchanged.
- **Tests that encode the zero reset** flip in DISTILL: `action_shim/replacement_acceptance.rs` (the two `restart_count == 0` / `last_terminated.is_none()` assertions) and the same-key `advance` proptests, which are deleted with the rule.

## Wave: DESIGN / [REF] Handoff to DISTILL

Pinned: sections 3.1 to 3.4. DISTILL authors: the `replace`/`forward` proptest (ran or not, terminal or not, saturation, no nesting); a shim acceptance per writer in the table of 3.2 (first row carries the facts, later rows forward, ordinal is the action's, predecessor row unchanged, crash between first row and launch outcome, no transport case); a `serve` plus `deploy` scenario through the production entry points (crash, describe shows the count and block; repeat; operator restart; delete and redeploy resets); and the flipped `replacement_acceptance` assertions. The ADR-0078 amendment (dated note on D1 and D2) is written on approval.
