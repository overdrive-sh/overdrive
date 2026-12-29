# Feature delta: random allocation identity (prerequisite slice of GH #320)

Wave: DESIGN, propose mode. Status: **D1-D4 ACCEPTED 2026-12-28.** The user approved decisions D1 (ADR-0411), D2 (ADR-0412), D3 (ADR-0413) and D4 (ADR-0414) on 2026-12-28 (`.claude/rules/design.md`), and ruled the row schema greenfield (no envelope version, change in place), D5 (boot entropy probe) rejected. The contracts in sections 3.2-3.7 work out those decisions; the wire exposure of the ordinal (section 3.6) is pending a user ruling. Code anchors are at HEAD `b525ba4f1fd1da32befa7253c7ddef56903c0717`; line numbers drift, names are the stable anchor.

ADRs (one decision each): ADR-0411 (D1 id form), ADR-0412 (D2 randomness source), ADR-0413 (D3 ordinal and current allocation), ADR-0414 (D4 incarnation floor on the ordinal). Sibling feature: `docs/feature/terminal-alloc-retirement/feature-delta.md` (builds on this one).

Amended accepted ADRs: **0384** (incarnation floor), **0073** (current allocation), **0104** and **0108** (fresh identity and the issued-id ledger). Prose-only touch-ups: 0102, 0311, 0087, 0081 (they mention the suffix; no decision changes).

## 1. Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, `overdrive workload restart <id>`, a crash loop, VM platform reclamation, `overdrive workload delete` then redeploy of the same id. Every restart and every initial placement reaches `WorkloadLifecycle::reconcile`, which mints `alloc-<workload>-<N>` (`mint_alloc_id`, `crates/overdrive-reconcilers/src/workload_lifecycle.rs`) with `N` from `next_allocation_attempt` (max suffix over held rows and `restart_counts` keys, plus one). Callers: restart (`:~1317`), initial placement (`:~1395`). These are the only two constructors of `Action::StartAllocation` / `Action::RestartAllocation` outside tests (grep of `Action::(Start|Restart)Allocation {` in non-test source: `workload_lifecycle.rs:1406`, `:1645`). The shim never mints; it consumes `spec.alloc`.

What the suffix encodes today, and who reads it:

| Meaning | Reader (HEAD) |
|---|---|
| current allocation = highest suffix | `current_alloc` `workload_lifecycle.rs:1503`; callers `:899`, `:1784`, `streaming.rs:108,1113` |
| incarnation scope = suffix at or above the head floor | `AllocFloor::owns/raised_above` `overdrive-core/src/aggregate/lineage.rs:48-73`; `in_scope_alloc_rows` `:113`; floor raised in `action_shim/complete_workload_deletion.rs:76`; carried on redeclare `handlers.rs:1065-1084` |
| never-reused id (the counter survives because the highest row survives) | `next_allocation_attempt` reads `restart_counts` keys (the ADR-0104 issued-id ledger) |
| the workload an id belongs to | `extract_job_id_or_unknown` `worker/exit_observer.rs:495` (strips `alloc-` and the trailing `-N`) |

Why random ids now: removing rows (sibling feature) lets a counter derived from surviving rows regress and reuse an id. No ADR chose deterministic ids. Kubernetes (pod UID) and Nomad (alloc UUID) use server-minted unique ids and carry order separately. A side effect is grounded in the grammar: an id is up to `LABEL_MAX` = 253 bytes (`id.rs:90`) and is embedded in OS names with smaller limits (cgroup scope `core/src/cgroup.rs:64`, run-dir socket `/run/overdrive/vm/<id>/api` against the 108-byte `sun_path` ceiling noted at `host/src/vmm.rs:1014-1018`, rootfs clone `core/src/vm/config.rs:648`); a long workload name already overflows them (arithmetic from the constants). A fixed 38-byte id removes that class.

The feature is production-drivable: ids are visible on every `alloc` surface after `deploy` and `restart`.

## 2. Decisions (approved 2026-12-28)

| Id | Decision | ADR | Amends |
|---|---|---|---|
| D1 | An allocation id is `alloc-` + 32 lowercase hex characters of 128 random bits: opaque, fixed length, never reused. Nothing parses it | 0411 | 0073, 0104, 0384 (prose: "grammar coupling") |
| D2 | `TickContext` carries a `TickNonce` the runtime draws once per evaluation from an injected `Entropy`; `reconcile` mints from it; the View write-through before dispatch is unchanged | 0412 | 0104 D2, 0108 |
| D3 | `AllocStatusRow` carries `ordinal: AllocationOrdinal`, assigned by `WorkloadLifecycle` at issue (max in-scope held ordinal plus one, never below the incarnation floor); the current allocation is the highest ordinal; every consumer that picked "the newest" by id order, position or the `updated_at` counter selects by ordinal | 0413 | 0073 D-current, 0104 D3 |
| D4 | The incarnation floor is an ordinal floor: `owns(row)` is `row.ordinal >= floor`; the floor is hydrated into `WorkloadLifecycleState` so the mint respects it | 0414 | 0384 |

## 3. Interface contracts

### 3.1 `overdrive-core`: identity and ordinal

- `AllocationId` keeps its label grammar (`validate_label`, `id.rs:107-123`); every existing literal id (`alloc-w-0`) stays valid, so fixtures compile unchanged. `AllocationId::attempt_index` (`id.rs:221`) is deleted (single cut). `AllocationId::mint(nonce: &TickNonce) -> AllocationId` is the only producer of the minted form; it never fails (38 bytes, grammar-valid).
- `TickNonce`, in `overdrive_core::reconcilers`: 16 opaque bytes; derives `Debug, Clone, PartialEq, Eq` (`TickContext` derives `Clone`; twin-invocation tests compare equal ticks). `TickNonce::draw(entropy: &dyn Entropy) -> TickNonce` fills 16 bytes once; every 16-byte value, all-zero included, is a valid nonce (no redraw). No `Default`, no zero constructor. `TickNonce::from_bytes([u8; 16]) -> TickNonce` exists only under `#[cfg(any(test, feature = "test-utils"))]` (the gate of `overdrive_core::testing`).
- `TickContext` (`core/src/reconcilers/mod.rs:227`) gains `pub nonce: TickNonce`. Every construction site supplies one; see section 3.2 for production sites and the test rule.
- **At most one id is minted per `reconcile` evaluation.** `WorkloadLifecycle` places at most one successor per workload target. The contract is pinned by a proptest over `(desired, actual, view, tick)`: the actions of one `reconcile` name at most one allocation id absent from `actual.allocations`.
- `AllocationOrdinal`: validated newtype over `NonZeroU32` in `overdrive_core::id`. `first() -> Self` (1); `next(self) -> Option<Self>` is one more, and `None` at `u32::MAX` (no clamp, no wrap, no reuse, no panic inside the type). **Exhaustion is refused where persisted ordinals enter, so `next` is guarded at its one issuing call site.** An ordinal read back from the observation store or the head floor is persisted data, so a valid-decoding row at or near `u32::MAX` is a reachable input even though no local issue path produces one: the observation store is node-local (`LocalObservationStore` over redb; no replicated observation store is a dependency of any crate), so the only producer is a corrupted or hand-edited file that still decodes. `WorkloadLifecycle::hydrate_actual` refuses with `HydrateError::OrdinalExhausted { workload_id }` when `max(floor, greatest in-scope ordinal)` equals `u32::MAX`. The evaluation ends with no View write and no dispatch (the existing hydrate-error contract), is logged, and is re-tried by the next resync pass; the workload keeps its existing allocations and never issues a successor. `reconcile`'s one call of `next` therefore sees a value below `u32::MAX`, and its `None` arm is `unwrap_or_else(|| unreachable!(..))` naming that guard. `AllocFloor::raised_above` already saturates (`saturating_add`, `lineage.rs:69-73`) and keeps doing so over ordinals: a workload whose greatest ordinal is `u32::MAX` completes its deletion with floor `u32::MAX`, and a redeclare of that id is refused by the same hydrate guard. `u32` is kept because ADR-0414 (approved) keeps the head's floor `u32`; widening both is a change to an approved decision and is not proposed. `Display` base-10; `FromStr` strict base-10 (no sign, no leading zero, no `+`); serde and rkyv round-trip identical to `Display`/`FromStr`; ordered numerically. `AllocFloor` is `AllocFloor(u32)` unchanged in layout (`ZERO` owns every ordinal).
- `AllocStatusRow` gains `ordinal: AllocationOrdinal`. `AllocStatusRowV1` changes in place (greenfield single cut, user ruling 2026-12-28): there is no `AllocStatusRowV2`, no `From<V1>` conversion and no suffix parsing; the envelope has one variant. `FIXTURE_V1` is regenerated for the new layout and the envelope's `discriminant_offset_from_end` is re-pinned. The supported upgrade is discarding the observation redb file (and the intent redb file, whose head meaning changes with D4).
- `ObservationStore` implementers: the new row field touches none of the 19 `ObservationStore for` impls (19 matches in 17 files at HEAD: 2 adapters and 17 forwarding wrappers or test stores). Only `LocalObservationStore` (rkyv codec) and `SimObservationStore` (stores whole rows) carry the row.
- `Action::StartAllocation` and `Action::RestartAllocation` (`core/src/reconcilers/mod.rs:483,514`) gain `ordinal: AllocationOrdinal`. `ObservationStore::write_alloc_lifecycle` is unchanged.

### 3.2 `overdrive-control-plane`: the runtime draws the nonce

- `ReconcilerRuntime::new(data_dir, view_store, entropy: Arc<dyn Entropy>)`: `entropy` is a **required** constructor parameter, never defaulted, no builder override (`development.md` § "Port-trait dependencies"). Production passes the boot's one `entropy` (`BootAdapters.entropy`, destructured at `lib.rs:~4243`, in scope at the runtime's construction `lib.rs:~4343`), the same `Arc` the composition root gives the certificate authority (`ca_factory.build(Arc::clone(&entropy))`, `lib.rs:~4521`) and the other consumers (`:~4495`, `:~4629`). One `Entropy` per boot is the composition root's stated shape (it lets a simulated composition replace the one instance); a runtime-only instance would add a second seed knob to every simulated composition. Every constructor call site changes (27 matches of `ReconcilerRuntime::new(` in 16 files at HEAD: the composition root in `lib.rs`, in-crate conformance and fixture modules, and tests).
- The draw: `run_convergence_tick_inner` builds the `TickContext` (`reconciler_runtime.rs:~1596`) with `nonce: TickNonce::draw(&*self.entropy)`, synchronously, before the first `.await` of the evaluation. The evaluation future first runs when `next_completion` polls it (`convergence_scheduler.rs:329`, a loop over `in_flight` in `TargetResource` order), so the draw order across concurrent evaluations is a function of the scheduler's state and the seeded clock, not of wall-clock timing.
- Every evaluation draws, whichever reconciler runs; no trait constant says "mints" (rejected in ADR-0412).
- **Non-minting construction sites.** The nonce reaches only `reconcile`; the shim reads `tick.tick`, `tick.now` and `tick.now_unix` and never mints (V-2). Sites outside `run_convergence_tick_inner`: the workflow-emit drain (`lib.rs:~5746`, production; it forwards a workflow's emitted `Action` to `action_shim::dispatch_with_workflow_intent`, which takes a `&TickContext`) receives the boot's `Arc<dyn Entropy>` as one added parameter of `spawn_workflow_emit_drain` (`lib.rs:5714`, one production call site `:5225`) and draws one nonce per forwarded action; there is no zero or default constructor to reach for. The nonce is not read on this path (the shim never mints, V-2); it exists because `TickContext` has no nonce-less form. The cost is one 16-byte fill per workflow-emitted action, which is rare. The alternatives (a shim-side narrower tick type, the entropy held on `AppState`) lose on surface, see ADR-0412. Test sites (`vm_reclamation_boot.rs:~514,~687`, which call `WorkloadLifecycle::reconcile` and therefore mint, and the other `TickContext { .. }` literals in `src/` and `tests/`) draw from a seeded `SimEntropy` or use `TickNonce::from_bytes`. A site that mints with a hand-picked nonce asserts its literal id.
- Crash and replay: the View is fsynced by `persist_view` (`reconciler_runtime.rs:~1661`) before dispatch (`~1728`). A crash before the fsync dispatches nothing and discards the nonce. A crash after the fsync and before the first row leaves View entries for an id with no row; the next evaluation recomputes from the held rows, issues again with a fresh nonce, and the orphan entries are garbage until a later feature prunes them (today's growth, not worsened). `validate_reconcile_output` can also skip dispatch after the View write (`~1685`); its outcome is the same as a crash at that point.
- **What is guaranteed before a launch effect.** The shim writes the allocation's `Pending` row (`record_pending_launch`) before the VMM exists and before identity issuance when the spec carries a guest transport, which production `StartAllocation` always sets (`AllocationSpec.transport`). With `transport: None` (simulated fixtures only) `record_pending_launch` writes no row (`address` is `None`) and the first row is the Running or Failed row of the arm. The claim is therefore: in the production composition a `Pending` row precedes every launch effect; with no guest transport the first row is the arm's own write. Both stamp the ordinal (section 3.4). A crash after a first row makes that row current; `close_lost_launches` ends a `Pending` row terminal at boot (`vm_reclamation_boot.rs:240`).

### 3.3 `overdrive-reconcilers`: `WorkloadLifecycle`

- `WorkloadLifecycleState` gains `ordinal_floor: AllocFloor`, hydrated by `hydrate_actual` from the workload head it already reads (`read_head`, `workload_lifecycle.rs:593`). Without it a redeclared id would mint ordinal 1 below the floor and its rows would be out of scope. This replaces the property that the persisted View ledger kept the mint above the floor.
- Ordinal rule (pinned as behaviour): `next = max(floor, 1 + max ordinal over in-scope held rows)`; the first allocation of an empty in-scope set is `max(floor, 1)`. After a redeclare ordinals continue from the floor, not from 1. `hydrate_actual` refuses a workload whose floor or greatest in-scope ordinal is `u32::MAX` (section 3.1), so the sum never overflows in `reconcile`.
- `current_alloc` keeps its role and its `&[&AllocStatusRow] -> Option<&AllocStatusRow>` shape; it selects the greatest `ordinal` (the numeric-versus-lexical caveat disappears). `last_ran_alloc` is unchanged on top of it. **Ties are unreachable, so no tie-break is specified.** `max_by_key` returns the last maximum, so a tie would silently pick by iteration order; the argument that none exists: (1) only `workload_lifecycle.rs:1406` and `:1645` construct `Start`/`RestartAllocation` and each takes `next` above every held in-scope ordinal; (2) `convergence_scheduler.rs` admits at most one evaluation per `TargetResource` (`active_targets` `:106,:210`, `drain_pending` excludes active targets `:199`; `overdrive-core/src/eval_broker.rs:144-147`) and releases the target only when the evaluation completes (`:272`), so the dispatch that creates the row finishes before the next evaluation hydrates; (3) one evaluation issues at most one allocation; (4) rows an evaluation did not write carry the ordinal of their creating action (section 3.4) and no writer changes it; (5) a lost issue wrote no row. `OrdinalsUniqueInIncarnation` (Quint) and a proptest over the ordinal rule defend it.
- The View is unchanged in shape. `restart_counts` keys no longer reserve an id (ids are unique by construction); they remain the per-allocation restart budget input. `next_allocation_attempt` and `mint_alloc_id` are deleted.

### 3.4 Row writers: first-row stamping and forwarding

`build_alloc_status_row` (`action_shim/mod.rs:567`) takes `workload_id`, `node_id`, `started_at`, `workload_addr` and the other forwarded fields as explicit required parameters; it derives only `last_terminated` and `restart_count` from the superseded row (`CrashFacts::advance`). It does not copy fields from `prior`, so `ordinal` does not forward by itself. The rule:

> An allocation's `ordinal` never changes across its rows. The writer of the first row of an allocation stamps the ordinal of the action that created it; every other writer takes it from the row it supersedes.

Following the file's own discipline (`updated_at`, `workload_addr`, `prior` are required parameters), `ordinal` is a required parameter of the builder, so every writer decides it explicitly and the compiler enumerates them. Writers at HEAD:

| Writer | Site | Ordinal source |
|---|---|---|
| `record_pending_launch` (the `StartAllocation` arm and the `RestartAllocation` arm) | `action_shim/mod.rs:214`, called `:2319`, `:2896` | action's ordinal (first row) |
| `fail_closed_on_netns_provision` | `:789` | action's ordinal when `prior` is `None`; the prior row's when `prior` is `Some` |
| `StartAllocation` Running / Failed row | `:2554` | the prior row's when `prior_row` is `Some`; otherwise the action's |
| `RestartAllocation` successor row (`prior` argument `None`) | `:3180` | action's ordinal (the `Pending` row, when written, carries the same value) |
| `ended_launch_row` (and `abandoned_launch_row`, used by `close_lost_launches`) | `:264`, `vm_reclamation_boot.rs:240` | the `pending` row's |
| mTLS-install and guest-activation fail-closed | `:911`, `:982` | `running_row`'s |
| `FinalizeFailed` | `:2085` | `prior_row`'s |
| `StopAllocation` | `:3531` | `prior_row`'s |
| exit observer | `worker/exit_observer.rs:558` | `prior`'s |
| `execute_reclaim_allocation` | `action_shim/reclamation.rs:356` | `prior_row`'s |
| test fixtures (`liveness_gate_fixture.rs:470`, `guest_network/owner_acceptance/tunnel_route.rs:190`, `quint_stream_conformance/mod.rs:151`) | | a literal |

The first-row creators are the rows whose `prior` is absent or not the allocation's own: `:242`, `:817`, `:2554`, `:3180`. Every other site supersedes a row it holds, so a row that exists to be superseded always carries the ordinal. `fail_closed_on_netns_provision`'s caller passes the action's ordinal alongside `prior`. A creator found later that is not in this table routes back to DESIGN.

### 3.5 Consumers: the new rule for each

| Site (HEAD) | Rule |
|---|---|
| `current_alloc` callers `workload_lifecycle.rs:899,1784`, `streaming.rs:108,1113` | unchanged call; selection is by ordinal |
| `start_rules` `find(Running)` / `find(is_natural_exit)` over `allocations.values()` (`:~1786-1800`) | iterate rows by ordinal descending; the highest-ordinal match decides (today: lexically first) |
| `streaming.rs:~683-685` (`workload_terminal_from_snapshot`) and `~738-740` (`best_effort_attempt_count`) `max_by_key(\|r\| r.updated_at.counter)` | pick the in-scope row with the greatest `ordinal` (`current_alloc` over `in_scope_alloc_rows`). The `updated_at` counter is a per-key stamp and does not order allocations; the rule corrects the existing selection |
| `reclaimable_allocations` (`:427-452`), `vm_reclamation::plan_reclamation` (`:156-164`) emission order | stays id order (`BTreeMap`/`BTreeSet`); deterministic per seed because ids come from seeded entropy; no semantics. Tests that pin "allocation-id order" use their literal ids and do not change |
| `restart_budget_from_rows` (`handlers.rs:2315`) `find_map` | scan rows by ordinal descending; the newest row carrying the exhausting terminal claim decides |
| `GET /v1/allocs` `alloc_status` (`handlers.rs:1883`, rows built `:2135`) | rows sorted by the key `(workload_id, ordinal)`, ascending (a `BTreeMap<AllocationId, _>` iteration is random order once ids are random; an ordinal is unique only within one workload's incarnations, so ordinal alone ties across workloads and the tie would fall back to random ids); the wire shape is section 3.6 |
| CLI `render.rs:1217-1242` Attempt column `i + 1`; `:1370` `response.rows.last()`; `:1306-1316` Service table | "last" is the row with the greatest `ordinal` among the rows of the workload the command names (the rows of one workload are contiguous in the `(workload_id, ordinal)` order, so for a response filtered to one workload it is the last row; over an unfiltered list the selection is per workload, never `rows.last()` of the whole list); the id column widens (38 bytes) with no truncation; the Attempt column follows section 3.6 |
| `tunnel/select.rs:48` tie-break `candidate.alloc_id > best.alloc_id` | tie-break by greater `ordinal` |
| `reconciler_runtime.rs:607` `attempt_index_for_alloc` (`restart_counts[alloc] + 1`) | unchanged: a restart-budget display, not the ordinal |
| `AllocFloor::owns/raised_above`, `in_scope_alloc_rows` (readers `handlers.rs:2046,2568`, `streaming.rs:571,683,738,1112`, `workload_lifecycle.rs:896`, `service_lifecycle.rs:952`, `vm_reclamation.rs:368`, `svid_lifecycle.rs:655`) | `owns(&AllocStatusRow)` replaces `owns(&AllocationId)`; `raised_above` takes rows and returns one above the greatest ordinal; `in_scope_alloc_rows` keeps its signature; readers unchanged |
| `complete_workload_deletion.rs:76` `raised_above` | max in-scope ordinal plus one over the rows it reads |
| exit observer `build_escalation_event` / `extract_job_id_or_unknown` (`exit_observer.rs:450,495`) | **the workload of an allocation is read from its row.** `extract_job_id_or_unknown` is deleted. The degraded path already makes a fresh row read, `read_prior_state` (`exit_observer.rs:437`, called on both `RetryOutcome::Failed` arms `:392,:403`); it returns the prior row's `workload_id` beside the wire state, and `build_escalation_event` takes the workload from it (private functions; the crafter decides their shape). Nothing is threaded through the retry loop. Only when that one read returns no row or an error does the event carry the existing `unknown-job` sentinel with `from = Pending` (today's absorbed default), which the streaming filters (`streaming.rs:269,477,1212`, `event.workload_id != workload_id`) drop, so a watcher of the real workload does not see the escalation. That exposure needs the exit write to fail and the immediately following row read to fail or find no row; it is bounded to one escalation event, broadcast with the sentinel workload, per such exit. No new surface is added (the driver does not know the workload: `AllocationSpec` has no workload id and 125 sites construct it). The remaining path has a test obligation (section 11) |
| ADR-0104 VM fresh id, ADR-0073 generation restart | both use the same mint; fresh id each time; no VM-specific attempt function exists at HEAD |
| `SvidLifecycle`, `ServiceLifecycle`, `BackendDiscoveryBridge` | key by id, never parse or order by it: no change. `CorrelationKey` embeds the id (`svid_lifecycle.rs:273`): shorter than before |
| guest-network leases `BTreeMap<AllocationId, PoolLease>` (`guest_network.rs:488`) | opaque key; the `find` at `:757` compares offsets. `:724,:813` are not read here; DELIVER confirms no id-order dependence |
| volumes ADR-0311 | keyed by `WorkloadId` (`volume_backing.rs:174,199`); prose only |
| OS names | `alloc-<32hex>.scope` is 44 bytes; run-dir socket path about 60 bytes against 107; rootfs clone name about 63 bytes (arithmetic from the constants) |
| tests/fixtures that parse or order by an id suffix | `AllocationId::attempt_index` callers and these parsers change: `sim/tests/integration/netns_density_node_admission.rs:653`, `sim/tests/integration/service_backend_projection.rs:736`, `control-plane/src/quint_restart_generation.rs:241-244,1497`, `reconciler_runtime/quint_restart_authority.rs:372-386`, `quint_stream_conformance/stream_snapshot.rs:501,722-728`, `quint_workload_deletion.rs:1807,2745`, `tests/acceptance/runtime_convergence_loop.rs:121`, `tests/integration/restart_generation_invariant.rs:540`, `tests/integration/workload_deletion/{support.rs:2105,reuse_the_id.rs:28}`, `core/tests/acceptance/workload_lineage_contract.rs:249-285,533`, `invariants/{view_write_through,svid_running_set,exit_event_observable_outcome}.rs`, `core/src/testing/observation_store.rs:160`, plus the tests naming `mint_alloc_id` / `raised_above` / `AllocFloor` |

### 3.6 Wire exposure of the ordinal — pending a user ruling

Server-side ordering by ordinal is contract now (the `GET /v1/allocs` row above). Whether the wire row carries the field is not decided:

- **Shape A:** `ordinal` is added to the API row (`api.rs:532,1371`, `openapi.yaml:824,1559`), the endpoint documents "ascending ordinal", and the CLI Attempt column shows `row.ordinal`.
- **Shape B:** the wire row is unchanged; the server sorts by `(workload_id, ordinal)`, and the CLI Attempt column stays `i + 1` over the sorted rows. `i + 1` equals the ordinal only while no row is ever removed. It stops being stable the moment the sibling feature (`terminal-alloc-retirement`) removes rows: a surviving row's position then changes as older rows go, so the same allocation would show different "attempt" numbers over time. The sibling feature must then revisit the Attempt column (under Shape A it needs no change).

No wire, OpenAPI or CLI-column change is part of the accepted contract until the user rules.

### 3.7 Quint conformance: the driving ports, fault seams and projection

The conformance driver lives in the owning crate (`overdrive-control-plane`, a `#[cfg(all(test, feature = "integration-tests"))]` module of `src/`), follows `quint_restart_generation.rs` and `reconciler_runtime/quint_restart_authority.rs`, and composes the production `serve`-shaped runtime. It holds the production composition (the runtime, `AppState`, stores) as fields.

**The runtime draws the nonce.** The driver constructs `ReconcilerRuntime::new(.., Arc<SimEntropy>)`; no action takes a nonce and the driver never hands one in. Model nonces and ids are abstract; the driver compares states that carry no id (below).

| Spec action | Production driving port the handler calls |
|---|---|
| `Evaluate(crash)` | `run_convergence_tick` (`reconciler_runtime.rs:1458`) for reconciler `workload-lifecycle` and target `workload/<id>`: hydrate, `reconcile`, `persist_view`, dispatch. `crash = none` runs it to completion |
| `Boot` | the driver rebuilds the runtime over the same `ViewStore`, `ObservationStore`, intent store and the same `SimEntropy` (the `restart_control_plane` precedent, `quint_restart_authority.rs:356`), then `vm_reclamation_boot::converge(&AppState)` (`vm_reclamation_boot.rs:80`), whose `close_lost_launches` (`:240`) ends every `Pending` row of the node |
| `Launch(ord, ok)` | releases the launch park (below) of the allocation whose row has ordinal `ord`, with `SimDriver::start` armed to succeed or to return a typed start failure; the same dispatch then continues through identity issuance and `Driver::start`, and the shim's `StartAllocation` / `RestartAllocation` arm writes the Running or Failed row |
| `Exit(ord)` | `SimDriver::inject_exit_after(alloc, Duration::ZERO, kind)`; the production exit observer (`exit_observer::spawn_with_runtime`) writes the terminal row |
| `DeleteBegin` | `handlers::delete_workload` (`handlers.rs:1543`) |
| `DeleteComplete` | convergence ticks of the deletion owner until `complete_workload_deletion` (`action_shim/complete_workload_deletion.rs`) has raised the floor and the head is `Deleted` |
| `Redeclare` | `handlers::submit_workload` (`handlers.rs:315`) of the same id (carries the floor, `:1065-1084`) |

**The launch park: one shape for every issuing `Evaluate`.** In production the `StartAllocation` arm runs `Pending` row, identity issuance, `Driver::start`, then the Running or Failed row inside one dispatch, with no yield the model could address. The model splits that into `Evaluate` (issue and first row) and `Launch` (outcome), so the driver cuts the dispatch at one point: every `Evaluate` that issues leaves its dispatch **parked after the `Pending` row write and before identity issuance**, the existing `LaunchPending` park of `quint_restart_generation.rs` (the delegating `ObservationStore` double `HoldObs` parks on `next_issuance_ordinal`, the first observation call of identity issuance, which follows the `Pending` write). The park is the only place the dispatch waits:

- `Evaluate(none)` runs the tick to the park and returns; the allocation is `Pending`.
- `Launch(ord, ok)` releases that park; the dispatch finishes and the row becomes Running or Failed.
- `Evaluate(c3)` runs the tick to the same park, then the driver drops the runtime (below).

The tick runs on a task spawned on the composition's runtime (`serve.rt.spawn`, the `Tick = JoinHandle<..>` of `quint_restart_generation.rs`), not on the driver's task, so a parked dispatch blocks neither the driver nor later driver-issued ticks: the driver calls `run_convergence_tick` directly, as that precedent does, and a later `Evaluate` that issues nothing (the current row is `Pending`) is hydrated over the already-written `Pending` row and has no launch arm, so it meets no park. A one-shot hold is armed per issuing `Evaluate` and consumed by it. Actions enabled while a park is outstanding are those the model enables with a `Pending` row; none advances the allocation past `Pending` except `Launch`.

**Fault seams for the crash points.** Both are existing driven-port doubles; no production API is added.

| Crash point | Seam |
|---|---|
| c2: after `persist_view`, before the first row | the same double's earlier one-shot hold on the first point read (`alloc_status_row`, the first observation call of the shim's launch arm, which follows `persist_view` and precedes the `Pending` write) instead of the launch park; the driver then drops the runtime (the `CpCrash` precedent) |
| c3: after the first row, before any launch outcome | the launch park above, on the same park `Evaluate(none)` leaves; the driver then drops the runtime |

An `Evaluate(c2)` arms only the earlier hold; `Evaluate(none)` and `Evaluate(c3)` arm only the launch park. Dropping the runtime discards the nonce and the parked dispatch; the persisted View and the observation store survive. After either crash only `Boot` is enabled.

**Assumption: the model's issue predicate equals production's under the fixture's conditions.** The model issues a successor iff the head is `Declared` and the current row is terminal (or none exists). Production's decision also gates on the restart budget and backoff, an operator stop, a Job's natural exit, and placement (`NoCapacity`), and issues nothing in those states where the model issues. The conformance comparison is exact only where the two predicates coincide, so the driver's fixture holds these conditions before every issuing `Evaluate`: a **Service-kind** workload (a Job's natural exit is terminal, not restarted); the restart budget not exhausted (the budget exceeds the model's `MAXORD - 1` restarts); the `SimClock` advanced past the backoff of the current row's failure; `Exit(ord)` injected as a crash exit that does not suppress restart; no operator stop; placement succeeds (capacity available). Under them production issues exactly when the current row is terminal. Safety properties are per-issue (ids distinct, ordinals unique, current is highest, mint at or above the floor), so they also hold for the subset of issues production makes when a condition is not met; the budget, backoff, stop, Job and capacity gates are covered by the restart-authority and workload-lifecycle suites, not by this model. Discharged by: the conformance driver's precondition on its fixture (a DISTILL-owned fixture shape; the driver asserts the preconditions before each `Evaluate` and fails if one does not hold, rather than letting the comparison diverge for an unrelated reason).

**Projection (the driver's `State` reads only these; model variable to accessor).**

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state) | `ObservationStore::alloc_status_rows()` filtered to the workload: `AllocStatusRow.ordinal`, `.state` |
| `phase` | the workload head's `phase` (`Declared`, `Deleting`, `Deleted`) read through `handlers::read_head` (`handlers.rs:742`, `HeadRead.head.phase`) |
| `floor` | the workload head's `alloc_floor` through the same `handlers::read_head`: `HeadRead.head.alloc_floor` is an `AllocFloor`, whose existing `Display` (`lineage.rs:76-80`) prints the inner `u32` in base-10 and whose `FromStr` parses it back; the driver compares that text with the model's integer. No new accessor |
| `view` | the **persisted** View: `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")` on the `Arc<dyn ViewStore>` the runtime was built over, keys of `restart_counts`, read after `persist_view`; never `reconcile`'s return value |
| the issued ordinal of an `Evaluate` | `ordinal` of the `Start`/`RestartAllocation` the dispatched actions carry, read through the rows once the dispatch has written them (a lost issue has no row and no ordinal observation) |

Model-only (not projected): `pool`, `kept`, `down`, the ghost variables, `conf_step`. The model's held rows are keyed by ordinal, not by id: a model id is an abstract token that no production value corresponds to, and a token-to-id map would be driver bookkeeping. Ordinals are unique across all held rows of a workload (an earlier incarnation's are below the floor, a later one's at or above it), so the key is sound. Id uniqueness (`UniqueIds`) is an additional assertion the driver makes on observed values: the `alloc_id`s of the actions an `Evaluate` returns and of the held rows are pairwise distinct across the whole run.

## 4. Lifecycle Gate Ownership

Not applicable: no gate is added, removed or moved. Identity production changes; every state meaning (`Pending`, `Running`, `Stable`, terminal) and every transition owner is unchanged. Evidence: ADR-0073/0087 state owners are untouched and the shim's first-row fences (`action_shim/mod.rs:214-257`) are unchanged.

## 5. Contract shape classification (effect isolation)

| Component | Shape | Universe | Assertion |
|---|---|---|---|
| `TickNonce::draw` | bounded-change (one `Entropy::fill`) | the injected port | `SimEntropy` call recording |
| `AllocationId::mint`, ordinal rule, `current_alloc`, consumer selections | pure-function | none | proptest over rows and nonces; mutation target |
| `reconcile` (twin invocation with equal `tick`) | pure-function | none | existing twin test `reconciler_is_pure_with_workload_lifecycle.rs:116` extended to equal nonces |
| first-row ordinal stamping and forwarding | bounded-change | one row | shim acceptance: the first row's `ordinal` equals the action's; every successor row's equals its prior's |

## 6. Reuse analysis

Reused: `Entropy` port (`core/src/traits/entropy.rs:8`, `OsEntropy`, `SimEntropy`), the `LaunchToken` draw precedent (`core/src/guest_transport/mod.rs:391`), the View write-through-before-dispatch ordering, `current_alloc`, `in_scope_alloc_rows`, the `HoldObs` fault seam, ADR-0048 envelopes. New only where nothing exists: `TickNonce` (a pure reconcile cannot obtain entropy: `TickContext` and `HydrationContext` carry none), `AllocationOrdinal` (no ordering fact exists on a row: `AllocStatusRow` has `workload_id` and a per-key `updated_at` only, `observation_store.rs:919`).

## 7. Formal protocol model

Subsystem `specs/quint/random-allocation-identity/`. This feature changes a crash-sensitive ordered protocol (issue, persist, dispatch, first row, current selection, incarnation reset). Abstraction, execution model and named runs are in the spec `README.md`; the owner's unit of work is one `Evaluate` (draw, hydrate, reconcile, persist View, dispatch every action). Environment actions: crash at each of two points (c2: after the View write and before the first row; c3: after the first row), launch outcome, exit, delete, redeclare, boot. Held rows are keyed by ordinal and the compared state is id-free (section 3.7).

Invariants: `UniqueIds`, `OrdinalsUniqueInIncarnation`, `CurrentIsHighestOrdinal`, `MintAboveFloor`; the main model is checked as the conjunction `Safety` in one exhaustive check. Hazards, one per decision that has machinery to weaken: D2 `bugNonceReusedAcrossCrash` (`UniqueIds`; D1's never-reused promise holds only through D2's draw, so D1 has no hazard of its own), D3 `bugCurrentByIdOrder` (`CurrentIsHighestOrdinal`), D4 `bugFloorIgnoredByMint` (`MintAboveFloor`).

| Scenario | Named run |
|---|---|
| crash loop, ordinals ascend while ids are out of order | `CrashLoopOrdinalsAscend` |
| crash after the View write and before the first row; re-issue, one live allocation | `CrashAfterViewWriteBeforeRowReissues` |
| crash after the first row; the row stays current | `CrashAfterFirstRowKeepsCurrent` |
| delete then redeclare; first new ordinal is at or above the floor | `RedeclareContinuesAboveFloor` |

Points the model pins (contract): an issue happens only when the current row is terminal (`workload restart` of a Running allocation ends it first through `StopAllocation`, ADR-0104 D2, and places the successor after); nothing issues once the head is `Deleting` (the teardown plan replaces the run branch); completion raises the floor to `max(floor, 1 + highest ordinal of the rows it reads)`, so a workload that issued nothing leaves it unchanged; the ordinal bound of the model abstracts nothing about exhaustion (section 3.1: a workload at `u32::MAX` is refused at hydration and issues nothing). The model's issue predicate is a superset of production's: the restart budget and backoff, an operator stop, a Job's natural exit and placement failure all issue nothing in production where the model issues. The model checks identity and order per issue, not the budget; the fixture conditions under which the two predicates coincide, and the item that discharges them, are in section 3.7 ("Assumption: the model's issue predicate"). Evidence for this revision is recorded by the spec update that follows it.

## 8. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | `TickContext` has no entropy and `reconcile` cannot draw one | contract-shaping (D2) | **Held**: `core/src/reconcilers/mod.rs:227` fields `now,now_unix,tick,deadline`; `HydrationContext` `hydration.rs:70` has no entropy |
| V-2 | the shim does not mint ids | contract-shaping | **Held**: `action_shim/mod.rs:2791,2809` consume `spec.alloc` |
| V-3 | every first-row creator is reachable from an action that can carry `ordinal`, and every other writer supersedes a row | contract-shaping (D3) | **Held**, by reading every `build_alloc_status_row` call outside tests. First-row creators: `record_pending_launch :214` (calls `:2319`, `:2896`), `fail_closed_on_netns_provision :789` (`prior` absent), the `StartAllocation` final row `:2554`, the `RestartAllocation` successor row `:3180`. Writers that supersede the row they receive: `ended_launch_row :264`, the mTLS-install fail-closed row `:911` and the guest-activation fail-closed row `:982` (both built from `running_row`, the row the start wrote, `action_shim/mod.rs:880-1006`), `FinalizeFailed :2085`, `StopAllocation :3531`, exit observer `:558`, `reclamation.rs:356`. Section 3.4 lists each with its ordinal source |
| V-4 | no production path orders allocations by id, and none parses an id, other than the sites in 3.5 | not contract-shaping | grep census at HEAD over **sorters and parsers**: patterns `attempt_index`, `rsplit_once('-')`, `rsplit('-')`, `rfind('-')`, `split('-')`, `strip_prefix("alloc-")`, `trim_start_matches("alloc-")`, `starts_with("alloc-`, `sort_by_key(.*alloc`, `max_by_key(.*alloc`, `BTreeMap<AllocationId` iterated as an order, `updated_at.counter` used to pick "newest". Production parsers found: `AllocationId::attempt_index` (`id.rs:221`; callers `lineage.rs:62,70`, `workload_lifecycle.rs:1477,1506`) and `extract_job_id_or_unknown` (`exit_observer.rs:495`); the rest are tests (listed in 3.5). DELIVER repeats the grep |
| V-5 | per-target evaluations are serialised, so one nonce is live per target | contract-shaping (D2) | **Held**: `ConvergenceScheduler.active_targets` and `in_flight` are keyed by `TargetResource` (`convergence_scheduler.rs:106-109`); `admit_ready` drains with `active_targets` as the blocked set (`:197-200`) and `drain_pending` skips any key whose target is blocked and marks each admitted target unavailable within the pass (`overdrive-core/src/eval_broker.rs:144-147,160`); `admit` claims the target (`:210`, `debug_assert` `:211-214`) and `record_completion` releases it only after the evaluation, dispatch included, completes (`:272`). The block is by target alone, across reconcilers. The production entry is the scheduler (`convergence_scheduler.rs:230`); the other callers of `run_convergence_tick` are test and property fixtures |

No kernel behaviour is claimed; no `vendors/linux` citation applies. No contract-shaping item is open.

## 9. Check status

The Quint subsystem is re-modelled for this revision (spec changes: crash point c1, the D1 hazard and `NoSecondLiveSuccessor` removed, ordinal-keyed id-free state, one exhaustive `Safety` check). Check results and counterexample traces are recorded under `specs/quint/random-allocation-identity/evidence/` by `cargo xtask quint check --record`. No counterexample against a main invariant is open.

## 10. Open risks and decisions

- No approved decision awaits approval. The wire exposure of the ordinal (section 3.6) awaits a user ruling.
- **Ordinal and `restart_counts` are different notions** of "attempt"; the streaming events keep the restart-based number.
- **Observation-store and intent-store compatibility:** the `AllocStatusRow` layout and the head floor meaning change: discard the `observation` and intent redb files on upgrade (greenfield single cut). Dev and CI fixtures that persist old files are regenerated.
- **DST seeds and goldens.** Every minted id changes (`alloc-<w>-<n>` becomes `alloc-<32hex>`). A seed still reproduces bit-for-bit. Because the runtime shares the boot's one `Entropy` with the CA and the other consumers, a simulated composition's stream advances by 16 bytes at every evaluation, so entropy-derived values drawn after the first evaluation (CA material, launch tokens) differ from earlier runs of the same seed. Regenerated: goldens that print ids (`crates/overdrive-sim/tests/acceptance/fixtures/hydration_trajectory/workload_lifecycle_trajectory.txt`, 12 id occurrences) and any DST or Quint conformance expectation that pins an id or an entropy-derived value; DELIVER finds the rest by running the DST corpus and the conformance lane. A composition that gives the runtime its own `SimEntropy` instance is unaffected except for ids.
- **Hot-path budget.** The added work per reconciler evaluation is one 16-byte `Entropy::fill` and a 16-byte value copy into `TickContext`: no heap allocation, no lock, no `.await`, and no syscall other than the port's own fill. The evaluation's existing cost includes a View write-through fsync. The fill is unmeasured; a measurement is not requested. The only other added work is one 32-character hex encode per issued allocation, at an issue, not per evaluation.
- **Validation budget.** The model-check count falls from 13 to 8: one exhaustive TLC check of `Safety` on `raid_main`, three hazard checks (D2, D3, D4), four named evaluator runs. All stay `ci = true`; the subsystem wall time stays at or below the previous 88 s (one exhaustive check replaces five). Conformance: four `#[quint_test]` pins and one `#[quint_run]`. No new test lane, feature or xtask command.

## 11. Handoff to DISTILL

Pinned: sections 3 and 7. DISTILL authors the conformance driver (`quint-connect`; actions, seams and projection in section 3.7; the runtime draws the nonce from the injected `SimEntropy`), the ordinal and mint proptests, the twin-invocation extension, the regenerated `FIXTURE_V1` of `AllocStatusRow` and the re-pinned discriminant offset, the first-row and forwarding acceptance for every writer in section 3.4, the exit-observer escalation tests (a failing exit write over a readable row: the degraded `LifecycleEvent` carries the row's `workload_id`; a failing exit write and a failing or empty row read, through a delegating `ObservationStore` double on the existing driven port: the event carries `unknown-job` with `from = Pending`, and a streaming subscriber to a real workload does not receive it), the ordinal-exhaustion test (a hydrated row or head floor at `u32::MAX` makes `WorkloadLifecycle::hydrate_actual` return `HydrateError::OrdinalExhausted`: no View write, no dispatch), the sort-key test for `GET /v1/allocs` (two workloads whose rows share ordinals list grouped by workload, then ordinal), and an end-to-end scenario: `serve`, `deploy`, crash loop, `workload restart`, `workload delete`, redeploy, asserting ids are opaque, ordinals ascend, current is the highest, redeploy continues above the floor. The wire assertions follow the user's ruling on section 3.6.
