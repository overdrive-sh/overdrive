# Feature delta: restart history across replacement

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1, D2 and D3 await user approval (`.claude/rules/design.md`). Code anchors are verified at HEAD `95dce6333`; line numbers drift, names are the stable anchor. Builds on `docs/feature/random-allocation-identity/feature-delta.md` (ACCEPTED, mid-DELIVER; none of its decisions is amended or re-opened) and is independent of `docs/feature/terminal-alloc-retirement/feature-delta.md` (PROPOSED): it works with or without retirement and is what keeps the history when retirement lands.

ADRs (one decision each): ADR-0427 (D1), ADR-0428 (D2), ADR-0429 (D3). Amends on approval (dated amendment in ADR-0078, which is implemented): **ADR-0078** D1 postconditions and D2 builder contract. ADR-0105, ADR-0411 and ADR-0413 are unchanged. D3 amends nothing; it adds a rule to the operator renderer that ADR-0078 D5 introduced.

## Wave: DESIGN / [REF] Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, the allocation reaches `Running`, it crashes (or is liveness-killed, platform-reclaimed, or restarted by `overdrive workload restart`), the exit observer or the stop path writes the terminal row, `WorkloadLifecycle::restart_outcome` (`overdrive-reconcilers/src/workload_lifecycle.rs`) emits `Action::RestartAllocation` through `restart_allocation_action` (the only constructor, with `Action::StartAllocation` in `fresh_outcome`), and the shim's `RestartAllocation` arm (`overdrive-control-plane/src/action_shim/mod.rs`, the arm that re-reads and fences the predecessor `prior_row`, requires it `Failed` or `Terminated`, then launches `spec.alloc`, a fresh id) writes the successor's rows.

Where the history is lost, read at HEAD, in the successor's three first-row creators in that arm:

| First-row creator on the restart arm | Call at HEAD | Prior passed |
|---|---|---|
| `record_pending_launch` (the `Pending` launch record) | `existing` read at the successor key | none (key is new) |
| `fail_closed_on_netns_provision` (provision failure) | `prior` argument | `None` |
| the successor `Running` / `Failed` row (`build_alloc_status_row`) | final argument | `None`, even when a `Pending` row was just written |

The restart arm holds the predecessor row before any effect and fences it terminal. DELIVER re-greps the callers of `build_alloc_status_row`; a first-row creator not in this table routes back to DESIGN.

`build_alloc_status_row` derives `last_terminated` and `restart_count` only from its `prior` argument (`CrashFacts::advance`, `overdrive-core/src/traits/observation_store.rs`), so the successor starts at `restart_count = 0`, `last_terminated = None`. The shim already holds the predecessor row in hand (`prior_row`, read before any effect), so no extra store read is needed. The defect is encoded as a contract in `action_shim/replacement_acceptance.rs`: the fixture predecessor carries `restart_count: 6` and the test asserts the fresh successor has `restart_count == 0` and `last_terminated.is_none()` (two sites). `overdrive workload describe` renders `Restarts` and the `last terminated:` block from those row fields (`overdrive-cli/src/render.rs`, `render_last_terminated_detail`, the Service table), so the operator sees `Restarts 0` after a crash and recovery. No reconciler reads either field (V-1), so they are pure observation.

No `Sim*`-only state is involved: the path is `serve` plus `deploy` with the real composition. The feature is production-drivable: crash a deployed workload, then `describe`.

Prior art. ADR-0078's research (`docs/research/orchestration/crash-observability-under-lww-comprehensive-research.md`, its Findings 1 and 3 and the combined-candidate paragraph) records Kubernetes' `restartCount` as a scalar and Nomad's `Restarts` beside a bounded event ring. That research does not address a count carried across a replacement that gets a new identifier, so there is no verified precedent for D1; it follows from ADR-0078's own ruling that a crash must stay observable.

## Wave: DESIGN / [REF] Decisions (proposed)

| Id | Decision | ADR | Amends |
|---|---|---|---|
| D1 | A replacement allocation's first row carries the crash history of the allocation it replaces: when the replaced allocation ran, a snapshot of it and a continued count; when it never ran, its own inherited history unchanged. Later rows forward it. The same-key recovery rule is removed; the `StartAllocation` arm forwards | 0427 | 0078 D1, D2 |
| D2 | A restart is counted once, on the first row of the replacement of an allocation that ran (its `started_at` present); every cause counts; a fresh placement and a new incarnation start at zero | 0428 | 0078 D1 postcondition |
| D3 | Workload- and driver-authored text is neutralised of terminal control characters and newline forgery where the CLI renders it; stored rows and the API stay verbatim | 0429 | none (adds) |

Options evaluated for D1: inherit at the first row (chosen); derive at read time and delete the fields; a workload-level history record; and, inside the chosen option, three rules for a replaced allocation that never ran (forward its inherited history, chosen; always snapshot it; snapshot it only when no ran crash is held, a live option for the user). Options for D2: count at replacement of an allocation that ran (chosen); count every replacement created; count at `Running` only; exclude operator restart and reclamation. Options for D3: neutralise at render time (chosen); sanitise at the capture seam; do nothing. Reasoning is in the ADRs.

D3 is an independent proposal. It addresses an exposure that exists today on the current terminal row's text; D1 adds three sinks to the same exposure but does not need D3 to ship. Cost of D3: one function in the CLI crate and one render acceptance. The alternative is to leave the exposure.

Consequence of D1 and D2 the user rules on: a failed first launch followed by a successful retry shows `Restarts 0` and no `last terminated:` block, where ADR-0078's same-key rule showed `Restarts 1` and the rejection. The option that keeps the rejection visible (snapshot a never-ran allocation only when no ran crash is held) is in ADR-0427.

## Wave: DESIGN / [REF] Interface contracts

### 3.1 `overdrive-core`: `CrashFacts`

`CrashFacts` (`traits/observation_store.rs`) keeps its two fields and becomes two pure constructors in place of `advance`:

- `CrashFacts::forward(prior: Option<&AllocStatusRow>) -> CrashFacts`. `None` gives `last_terminated: None, restart_count: 0`. `Some(p)` returns `p`'s two fields verbatim. No snapshot, no increment: it is the rule for every row after an allocation's first.
- `CrashFacts::replace(predecessor: &AllocStatusRow) -> CrashFacts`. `#[must_use]`, pure.
  - Precondition: `predecessor` is the terminal row the new allocation replaces. The builder's only producer of a prior with a different `alloc_id` is the fenced `RestartAllocation` arm, which requires the predecessor `Failed` or `Terminated` before any call. Behaviour for a non-terminal `predecessor` is not specified and is outside the test universe.
  - Postcondition, `predecessor.started_at.is_some()` (it ran): `last_terminated == Some(<verbatim snapshot of predecessor>)` (the same private snapshot constructor, same field set, `terminated_at` = the predecessor's `updated_at`; the predecessor's own `last_terminated` is not nested, depth stays 1); `restart_count == predecessor.restart_count + 1`, saturating at `u32::MAX` (a guarantee, not a tested universe).
  - Postcondition, `predecessor.started_at.is_none()` (it never ran): the result equals `forward(Some(predecessor))`. The predecessor's inherited `last_terminated` and count pass through; nothing is snapshotted and nothing is counted.
  - Invariant: the two fields change together or not at all. Both advance on the replacement of an allocation that ran and neither advances otherwise. `last_terminated` never describes the row that carries it (ADR-0078 D1): it describes the last ran allocation that was replaced.
- `advance` and its `terminal -> non-terminal` snapshot/increment, and the operator-stop and reclamation paragraphs of its rustdoc, are deleted (single cut; no allocation key is superseded from terminal, since ids are never reused, ADR-0411, and every id is minted above every existing row and every key the View reserves: `next_allocation_attempt`). The `is_terminal` predicate stays.

The row layout, `LastTerminated`, `AllocStatusRow` fields, envelope and every `ObservationStore` implementer are unchanged. No wire, OpenAPI or CLI-argument change: `describe` already renders the two fields.

### 3.2 `overdrive-control-plane`: the row builder's derivation rule

`build_alloc_status_row` (`pub(crate)`, `action_shim/mod.rs`) derives the two fields from its `prior` argument by this rule, and takes no `CrashFacts` from callers (ADR-0078 D2's rule stands):

- `prior` is `None`: `forward(None)`.
- `prior` carries the row's own `alloc_id`: `forward(prior)`, whatever its state. No row of one key is ever re-snapshotted or recounted.
- `prior` carries a different `alloc_id`: it is the replaced predecessor and the facts are `replace(prior)`.

The derivation is by the id comparison, so a caller cannot declare the wrong case; the argument type, the call-site spelling and the module split are the crafter's (internal structure). Every other field of the row is byte-identical to today's output for the same arguments. The `ordinal` and `updated_at` arguments stay separate required arguments and are never taken from a predecessor: the stamp base is the same-key row in hand, if any; the ordinal is the action's for a first row. `fail_closed_on_netns_provision` takes its stamp base and its ordinal from `prior` only when `prior.alloc_id` equals its `alloc_id`; today's `prior.map_or(ordinal, |row| row.ordinal)` would otherwise stamp the predecessor's ordinal on the successor.

Relation to `random-allocation-identity` section 3.4: that section describes the two fields as derived from the superseded row, which is the same-key case. Under D1 the `prior` of a first row may be a predecessor with a different id. Its rule for `ordinal`, `updated_at` and the other forwarded fields is unchanged, and that accepted feature is not amended.

The `alloc.restart.observed` event fires when the derived count exceeds the passed `prior`'s count, which is now on the successor's first row (a `Pending` row, not a recovered one). It fires at row construction, so it fires at most once per counted row written; a first-row write that fails or returns `Ok(None)` and is then re-issued builds the row again and can fire it again. It is a log event, not the count. Its message states that a replaced allocation had run and names the successor and the replaced allocation; the event name is unchanged.

Prior passed by write on the `RestartAllocation` arm, for every row of the successor key:

| Write | `prior` passed | Facts |
|---|---|---|
| `Pending` launch record (the successor key is new: ids are minted above every row) | predecessor `prior_row` | `replace` |
| provision-failure row | predecessor `prior_row` | `replace` |
| final `Running` / `Failed` row after a `Pending` write | the `Pending` row | `forward` |
| final row, no `Pending` row because there is no guest transport | predecessor `prior_row` | `replace` |

Stamp base and ordinal are as at HEAD: a first row has no stamp base (tick only) and takes the action's ordinal; the final row after a `Pending` write takes the `Pending` row's `updated_at` and its ordinal (equal to the action's). A same-key state that no writer produces (a terminal `existing` at the successor key, a duplicate dispatch) forwards, and a non-terminal duplicate writes no row (`Ok(None)`), as at HEAD.

`ended_launch_row`, the identity-failure and superseded-launch endings, and boot `close_lost_launches` (`abandoned_launch_row`) pass the `Pending` row: `forward`. They set `started_at` to `None`, so the launch they end never counts as ran. The exit observer, `FinalizeFailed`, `StopAllocation`, reclamation, and the mTLS-install and guest-activation fail-closed writers supersede a row of their own key: `forward`, unchanged; the last two forward `running_row.started_at`.

`StartAllocation` arm: unchanged arguments; `forward` (a fresh placement has no predecessor, D2).

Crash points and re-issue: the facts are a pure function of the predecessor row the shim holds and are written in the first row. A crash before the first row writes nothing; the next evaluation re-issues from the same terminal current row and recomputes the same values. A crash after the first row leaves that row current, and nothing replaces it until it ends terminal. A replacement is created only from a terminal current row, and the successor's first row is written once, so one predecessor yields one increment on any path that leaves a row.

Documentation: correct every rustdoc and comment that names `advance` or the same-key rule, including the `alloc.restart.observed` message and the `Restarts` column description in `render.rs`.

### 3.3 Reuse analysis and contract shapes

| Component | Existing alternative | Verdict | Contract shape, universe, assertion |
|---|---|---|---|
| `CrashFacts::replace` / `forward` | `advance` (same module) | extend: two constructors replace one; `from_superseded` reused | pure-function; universe: terminal predecessors, ran or not, carrying inherited facts or not; proptest asserts the two fields change together and the snapshot is verbatim and depth 1 |
| `build_alloc_status_row` | itself | extend: derivation rule | bounded-change: one row; shim acceptance asserts the first row's two fields, that later rows forward them, and that every other field is as before |
| `RestartAllocation` arm first-row writers | itself | extend: pass the held predecessor | bounded-change: the successor's key only; the predecessor row is byte-unchanged (existing assertion in `replacement_acceptance.rs`) |
| control-character neutraliser (D3) | none | new, CLI crate | pure-function over any string (return-only, no effect); universe: arbitrary strings including every C0, DEL and C1 character, CRLF and lone CR, LF; proptest asserts no ESC or control character other than tab in the output (and no LF for the single-line form), non-control input unchanged; render acceptance asserts it is applied at each sink |
| `describe` renderers, wire body, API | `render_last_terminated_detail`, `LastTerminatedBody` | reuse; D3 applies the neutraliser at their interpolations | none added to wire |
| restart budget | `WorkloadLifecycleView.restart_counts` | not touched; the row count is a separate observation (ADR-0078 D3) | single authority stays in `WorkloadLifecycle` (ADR-0087) |
| a workload-level history record | none | not created (ADR-0427) | |

### 3.4 Observable behaviour (acceptance criteria, behavioural)

- After a crash and the replacement reaching `Running`, `describe` for the workload shows `Restarts` one higher than the crashed allocation's, and a `last terminated:` block with the crash's reason, exit code and stderr tail.
- Three consecutive crashes give `Restarts 3` on the running allocation, with `last terminated:` naming the third crash.
- A replacement of an allocation that never reached `Running` (driver-rejected start, provision failure, a launch abandoned at boot, a `Pending` launch reclaimed) neither raises `Restarts` nor changes `last terminated:`: both stay as the replaced allocation carried them. After a crash, a rejected replacement and a third allocation, `Restarts` is still one and `last terminated:` still names the crash. A failed first launch followed by a successful retry shows `Restarts 0` and no `last terminated:` block.
- A successor that reached `Running` and then failed closed (mTLS install, guest activation) counts when it is replaced. This includes a guest that exits before its command is released (`VmGuestExitedBeforeCommand`): its `Running` row is written with `started_at` before mTLS install and guest-network activation, and `fail_closed_on_guest_network_activation` carries `running_row.started_at` into the failed row, so "ran" holds for it.
- Operator `workload restart` and platform reclamation of an allocation that ran raise `Restarts` by one each.
- After `workload delete` and redeploy, or a fresh placement, `Restarts` is 0 with no `last terminated:` block.
- The value, and the last ran crash's detail, survive retirement of every predecessor row.
- D3, if approved: no control character other than tab, and no guest-authored line beginning at a platform field's indent, reaches the operator's terminal from row or event text in `workload describe`, the Job failure summary or the Service deploy failure block.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

Not applicable: no gate is added, removed or moved. The change adds two row facts written inside the existing first-row write of a restart; `Pending`, `Running`, terminal and every transition owner keep their meaning, and the shim's predecessor fence (`Failed` or `Terminated`, `allocation_attempt_transition` Ready) is unchanged.

## Wave: DESIGN / [REF] Formal protocol model

Not applicable, with evidence: no ordering, owner or crash point is added. The two facts are a pure function of one immutable terminal row already read before any effect, written in the first row of the successor, which is the one write the accepted `random-allocation-identity` spec already models (crash points c2 before and c3 after the first row). A re-issue after c2 recomputes from the same predecessor and no row exists to double-count; after c3 the first row is durable and current. Safety of the count is covered by a proptest on `replace`/`forward` and the shim acceptance. If the user wants the count modelled, the proposal is: add a per-row count variable, one invariant (the current row's count equals the number of ran-and-replaced allocations in its chain) and one hazard (first row built without its predecessor) to `specs/quint/random-allocation-identity/`; cost one invariant, one hazard check, about 10 s in CI; it prevents a regression that the shim acceptance already pins. Not proposed as default (`design.md` § "No unrequested scope"). No Quint dispatch is needed.

## Wave: DESIGN / [REF] Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | no reconciler or other consumer branches on `restart_count` or `last_terminated` | not contract-shaping | **Held**: non-test readers are the builder, `handlers.rs`, `api.rs`, `render.rs`, and the `describe` helper of `overdrive-sim/src/invariants/exit_event_observable_outcome.rs`, which renders both fields into its trace text only; `overdrive-reconcilers` reads only the View's own `restart_counts`. DISTILL checks whether a trace golden (`hydration_trajectory_golden.rs`) carries the rendered values |
| V-2 | every terminal writer forwards `started_at`, so "ran" is readable from the predecessor (D2) | contract-shaping (D2) | **Held**, read at HEAD: exit observer (`prior.started_at`), `StopAllocation` (`prior_started_at`), reclamation (`prior_row.started_at`), `FinalizeFailed` (`prior_started_at`), mTLS-install and guest-activation fail-closed (`running_row.started_at`; the `Running` row sets `started_at` before either runs). `ended_launch_row` / `abandoned_launch_row` and `fail_closed_on_netns_provision` set `None` by design (the launch never ran). A terminal writer found that drops it routes back to DESIGN |
| V-3 | no writer puts a non-terminal row over a terminal row at one key, so the removed rule has no producer | contract-shaping (a hit changes the `StartAllocation` arm contract) | **Held**. The reconciler mints ids above every row and every key the View reserves (`next_allocation_attempt`); the writers of an existing key (exit observer, stop, reclamation, `FinalizeFailed`, the fail-closed writers, the launch endings) each write a terminal or the same state over their own key. DELIVER repeats the grep; a hit routes back to DESIGN |

No contract-shaping item is open. No kernel behaviour is claimed; no `vendors/linux` citation applies.

## Wave: DESIGN / [REF] Budgets

Hot path: none. The shim already holds the predecessor row. Per restart the added CPU is one snapshot construction (a clone of one `LastTerminated`) in `replace`, then one clone of the forwarded block in each later builder call of the successor (its `Running` or ending row, and the exit observer, `FinalizeFailed`, stop or reclamation row that ends it): about two to three clones per restart, never per evaluation or per request.

Per-row added bytes. Each of the successor's rows (about three per restart: `Pending`, `Running` or ending, terminal) is written to the observation store and gossiped with the block inside it. A snapshot of a ran allocation holds `reason`, `detail`, `terminal` and `stderr_tail`. For a crash the exit observer writes `detail: None` and `terminal: None`, and denormalises `stderr_tail` into `WorkloadCrashedImmediately` as well as the field, so the guest bytes appear twice. The guest-controlled raw bytes are bounded at the capture seam (`BoundedCapture`, `overdrive-core/src/traits/vmm.rs`): at most `VMM_CONSOLE_TAIL_MAX_BYTES` (8 KiB) and `STDERR_TAIL_LINES` (5) lines; the exit observer's `keep_last_n_lines` bounds lines only. The lossy UTF-8 decode turns each invalid byte into U+FFFD (3 bytes), so 8 KiB raw expands to at most about 24 KiB, and with the two copies a worst-case snapshot is about 48 KiB; a typical one is well under 1 KiB. A successor row carries the inherited snapshot (about 48 KiB worst); the terminal row of a successor that crashes itself carries its own stderr (about 48 KiB worst, two copies) plus the inherited snapshot, a ceiling of about 96 KiB per terminal row, and about 144 KiB gossiped per restart in the worst case (three rows). `detail` strings authored by the host (errno text, driver and mTLS errors) have no cap in tree (grep finds none outside the workflow module); they appear in a snapshot only for allocations that ran and then failed closed, and no cap is added here. Restart frequency is bounded by the reconciler's backoff and restart ceiling.

Validation: no new lane, no Quint check, no xtask command.

## Wave: DESIGN / [REF] Open questions and scope limitations (surfaced, none filed)

- **Depth one: pending user ruling.** The detail of crash N-1 is lost when crash N is snapshotted (inherited from ADR-0078 D1; pinned in ADR-0078 D1, `LastTerminated` rustdoc and ADR-0427 consequences). It is a limitation of what the operator can see, not a property of the mechanism. No issue tracks lifting it. ADR-0078 Alt-C (an append-only crash table) is the platform's recorded direction for fuller history; whether an issue exists for it was not searched here (no `gh` access in this pass). The orchestrator puts the limitation to the user with a proposed issue; no issue number is recorded until the user approves.
- **History ends at a fresh placement and a new incarnation** (D2). This is the definition of the counter, not a cap, so no tracking issue is proposed; the user rules on the semantics.
- **Tests that encode the old rule** flip or are deleted in DISTILL: `action_shim/replacement_acceptance.rs` (the two `restart_count == 0` / `last_terminated.is_none()` assertions) and the same-key `advance` tests (`overdrive-core/tests/acceptance/crash_facts_advance.rs`, and the same-key cases in `crash_observability_two_cycles.rs`, `action_shim_crash_observability.rs`, `crash_recovery.rs`).

## Wave: DESIGN / [REF] Handoff to DISTILL

Pinned: sections 3.1 to 3.4 and, if approved, ADR-0429. DISTILL authors exactly these, one per distinct path:

1. A `serve` plus `deploy` case through the production entry points: crash a deployed workload; `describe` shows the raised `Restarts` and the `last terminated:` block (reason, exit code, stderr tail).
2. One shim acceptance on the restart arm for the changed first-row writers, with one case per distinct writer path (the `Pending` launch record, the provision-failure row, the final row with no `Pending` row) asserting the first row carries the facts, later rows forward them, the ordinal is the action's, every other field is as before, and the predecessor row is byte-unchanged. It includes the chain case: A ran and crashed, B (its replacement) ends without running, C replaces B; C carries A's snapshot and count 1.
3. The `replace`/`forward` proptest over terminal predecessors (ran or not, with or without inherited facts, snapshot verbatim, depth 1, the two fields change together).
4. If D3 is approved: the neutraliser proptest, and one render acceptance in which control characters, a CRLF line and a forged field line (`\n    restarts: 0`) in `detail`, `reason` and `stderr_tail` do not reach the output of `workload_describe`, the Job failure summary or the Service deploy failure block (`format_service_failed_block`, reached from the `ServiceSubmitEvent::Failed` arm of `commands/deploy.rs`).
5. The flipped assertions named in the open-questions list.

Proposals, not obligations (each would be added only on the user's ruling, `design.md` § "No unrequested scope"): a crash between the first row and the launch outcome (prevents a double count on re-issue; the pure-function argument and the existing c2/c3 model already cover it; cost one shim case); operator-restart, reclamation and delete-and-redeploy variants as separate cases (each is a different cause of the same path as case 1). The ADR-0078 amendment (dated note on D1 and D2) is written on approval.
