# Feature delta: random allocation identity (prerequisite slice of GH #320)

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1-D5 await user approval (`.claude/rules/design.md`). Code anchors are at HEAD `b525ba4f1fd1da32befa7253c7ddef56903c0717`; line numbers drift, names are the stable anchor.

ADRs (one decision each): ADR-0411 (D1 id form), ADR-0412 (D2 randomness source), ADR-0413 (D3 ordinal and current allocation), ADR-0414 (D4 incarnation floor on the ordinal). D5 is a proposal inside ADR-0412 (boot probe). Sibling feature: `docs/feature/terminal-alloc-retirement/feature-delta.md` (builds on this one).

Amended accepted ADRs: **0384** (incarnation floor), **0073** (current allocation), **0104** and **0108** (fresh identity and the issued-id ledger). Prose-only touch-ups: 0102, 0311, 0087, 0081 (they mention the suffix; no decision changes).

## 1. Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, `overdrive workload restart <id>`, a crash loop, VM platform reclamation, `overdrive workload delete` then redeploy of the same id. Every restart and every initial placement reaches `WorkloadLifecycle::reconcile`, which mints `alloc-<workload>-<N>` (`mint_alloc_id`, `crates/overdrive-reconcilers/src/workload_lifecycle.rs:1463`) with `N` from `next_allocation_attempt` (`:1471`: max suffix over held rows and `restart_counts` keys, plus one). Callers: restart `:1314-1317`, initial placement `:1392-1395`. The shim never mints; it consumes `spec.alloc`.

What the suffix encodes today, and who reads it:

| Meaning | Reader (HEAD) |
|---|---|
| current allocation = highest suffix | `current_alloc` `workload_lifecycle.rs:1503`; callers `:899`, `:1784`, `streaming.rs:108,1113` |
| incarnation scope = suffix at or above the head floor | `AllocFloor::owns/raised_above` `overdrive-core/src/aggregate/lineage.rs:48-69`; `in_scope_alloc_rows` `:99-113`; floor raised in `action_shim/complete_workload_deletion.rs:76`; carried on redeclare `handlers.rs:1065-1084` |
| never-reused id (the counter survives because the highest row survives) | `next_allocation_attempt` reads `restart_counts` keys (the ADR-0104 issued-id ledger) |

Why random ids now: retiring rows (sibling feature) lets a counter derived from surviving rows regress and reuse an id. No ADR chose deterministic ids. Kubernetes (pod UID) and Nomad (alloc UUID) use server-minted unique ids and carry order separately. A side effect is grounded in the grammar: today an id is up to `LABEL_MAX` = 253 bytes (`id.rs:90`) and is embedded in OS names with smaller limits (cgroup scope `core/src/cgroup.rs:64`, run-dir socket `/run/overdrive/vm/<id>/api` against the 108-byte `sun_path` ceiling noted at `host/src/vmm.rs:1014-1018`, rootfs clone `core/src/vm/config.rs:648`); a long workload name already overflows them (arithmetic from the constants, not reproduced). A fixed 38-byte id removes that class.

The feature is production-drivable: ids are visible on every `alloc` surface after `deploy` and `restart`.

## 2. Decisions for approval

| Id | Decision | ADR | Amends |
|---|---|---|---|
| D1 | An allocation id is `alloc-` + 32 lowercase hex characters of 128 random bits: opaque, fixed length, never reused. Nothing parses it | 0411 | 0073, 0104, 0384 (prose: "grammar coupling") |
| D2 | `TickContext` carries a `TickNonce` the runtime draws once per evaluation from the injected `Entropy`; `reconcile` mints from it; the View write-through before dispatch is unchanged | 0412 | 0104 D2, 0108 |
| D3 | `AllocStatusRow` carries `ordinal: AllocationOrdinal`, assigned by `WorkloadLifecycle` at issue (max in-scope held ordinal plus one, never below the incarnation floor); the current allocation is the highest ordinal; every consumer that picked "the newest" by id order or position selects by ordinal | 0413 | 0073 D-current, 0104 D3 |
| D4 | The incarnation floor is an ordinal floor: `owns(row)` is `row.ordinal >= floor`; the floor is hydrated into `WorkloadLifecycleState` so the mint respects it | 0414 | 0384 |
| D5 | **Proposal, user adds:** a boot probe draws two nonces and refuses to start if equal or all-zero | 0412 | none |

## 3. Interface contracts

### 3.1 `overdrive-core`: identity and ordinal

- `AllocationId` keeps its label grammar (`validate_label`, `id.rs:107-123`); every existing literal id (`alloc-w-0`) stays valid, so fixtures compile unchanged. `AllocationId::attempt_index` (`id.rs:221`) is deleted (single cut). `AllocationId::mint(nonce: &TickNonce) -> AllocationId` is the only producer of the minted form; it never fails (38 bytes, grammar-valid).
- `TickNonce`, in `overdrive_core::reconcilers`: 16 opaque bytes; `TickNonce::draw(entropy: &dyn Entropy) -> TickNonce` fills 16 bytes and redraws while all-zero (precedent `LaunchToken::generate`, `core/src/guest_transport/mod.rs:391`). No `Default`. Not constructible from a caller-chosen value outside `#[cfg(test)]`/`testing`.
- `TickContext` (`core/src/reconcilers/mod.rs:227`) gains `pub nonce: TickNonce`. Construction sites that must supply one: `reconciler_runtime.rs:1596` (production: draws), `lib.rs:5746`, `vm_reclamation_boot.rs:514,687`, and tests.
- **At most one id is minted per `reconcile` evaluation.** `WorkloadLifecycle` places at most one successor per workload target. The contract is pinned by a proptest over `(desired, actual, view, tick)`: the actions of one `reconcile` name at most one allocation id absent from `actual.allocations`.
- `AllocationOrdinal`: validated newtype over `NonZeroU32` in `overdrive_core::id`. `first() -> Self` (1); `checked_next(self) -> Option<Self>` (`None` on `u32::MAX`: no allocation is issued, no clamp, no reuse); `Display` base-10; `FromStr` strict base-10 (no sign, no leading zero, no `+`); serde and rkyv round-trip identical to `Display`/`FromStr`; ordered numerically. `AllocFloor` is `AllocFloor(u32)` unchanged in layout (`ZERO` owns every ordinal).
- `AllocStatusRow` gains `ordinal: AllocationOrdinal` through `AllocStatusRowV2` appended to `AllocStatusRowEnvelope` (ADR-0048; today only V1 exists, `observation_store.rs:906`). `FooRow` re-aliases to V2. `From<V1> for V2` sets `ordinal` to the legacy numeric suffix plus one when the id ends in `-<digits>` and to 1 otherwise; it exists for envelope completeness. The supported upgrade is discarding the observation redb file (greenfield single cut). `FIXTURE_V1` is retained untouched and a `FIXTURE_V2` is added.
- Every later row of an allocation forwards `ordinal` from the prior row (`build_alloc_status_row` already forwards the prior row's fields); only the first row of an id is stamped from the action.
- `Action::StartAllocation` and `Action::RestartAllocation` (`core/src/reconcilers/mod.rs:483,514`) gain `ordinal: AllocationOrdinal`. The shim stamps it on the first row it creates for `spec.alloc` (`record_pending_launch`, the `StartAllocation` and `RestartAllocation` arms, `fail_closed_on_netns_provision`). `ObservationStore::write_alloc_lifecycle` is unchanged.
- `ObservationStore` implementers: the new row field touches none of the 19 `ObservationStore for` impls (19 matches in 17 files at HEAD: 2 adapters and 17 forwarding wrappers or test stores). Only `LocalObservationStore` (rkyv codec) and `SimObservationStore` (stores whole rows) carry the row.

### 3.2 `overdrive-reconcilers`: `WorkloadLifecycle`

- `WorkloadLifecycleState` gains `ordinal_floor: AllocFloor`, hydrated by `hydrate_actual` from the workload head it already reads (`read_head`, via `in_scope_alloc_rows`). Without it a redeclared id would mint ordinal 1 below the floor and its rows would be out of scope. This replaces the property that the persisted View ledger kept the mint above the floor.
- Ordinal rule (pinned as behaviour): `next = max(floor, 1 + max ordinal over in-scope held rows)`, first allocation of an empty in-scope set is `max(floor, 1)`. `None` from `checked_next` emits nothing.
- `current_alloc` keeps its role and its `&[&AllocStatusRow] -> Option<&AllocStatusRow>` shape; it selects the greatest `ordinal` (the numeric-versus-lexical caveat at `:1483-1500` disappears). `last_ran_alloc` (`:1518`) is unchanged on top of it. Rows have unique ordinals within an incarnation by construction (D3 proof sketch in ADR-0413); a defensive total order on ties is not added.
- The View is unchanged in shape. `restart_counts` keys no longer reserve an id (ids are unique by construction); they remain the per-allocation restart budget input. `next_allocation_attempt` and `mint_alloc_id` are deleted.
- Crash and replay: the View is fsynced before dispatch (`reconciler_runtime.rs:1652-1667`). A crash before the fsync dispatches nothing and discards the nonce. A crash after the fsync and before the first row leaves View entries for an id with no row; the next evaluation recomputes from the held rows, issues again with a fresh nonce, and the orphan entries are garbage until the sibling feature prunes them (today's growth, not worsened). A crash after the first row (`Pending`, written before any launch effect; `action_shim/mod.rs:214-257`) makes that row current; `close_lost_launches` ends it terminal at boot (`vm_reclamation_boot.rs:251`).

### 3.3 Consumers: the new rule for each

| Site (HEAD) | Rule |
|---|---|
| `current_alloc` callers `workload_lifecycle.rs:899,1784`, `streaming.rs:108,1113` | unchanged call; selection is by ordinal |
| `start_rules` `find(Running)` / `find(is_natural_exit)` over `allocations.values()` (`:~1786-1800`) | iterate rows by ordinal descending; the highest-ordinal match decides (today: lexically first) |
| `reclaimable_allocations` (`:427-452`), `vm_reclamation::plan_reclamation` (`:156-164`) emission order | stays id order (`BTreeMap`/`BTreeSet`); deterministic per seed because ids come from seeded entropy; no semantics. Tests that pin "allocation-id order" use their literal ids and do not change |
| `restart_budget_from_rows` (`handlers.rs:2315`) `find_map` | scan rows by ordinal descending; the newest row carrying the exhausting terminal claim decides |
| `GET /v1/allocs` `alloc_status` (`handlers.rs:1883`, rows built `:2135`) | rows sorted by ordinal ascending; the wire row carries `ordinal` (`api.rs:532,1371`, `openapi.yaml:824,1559`); the contract "ascending ordinal" is documented on the endpoint |
| CLI `render.rs:1217-1242` Attempt column `i + 1`; `:1367` `rows.last()`; `:1306-1316` Service table | the column shows `row.ordinal`; "last" is the highest ordinal; the id column widens (38 bytes) with no truncation |
| `tunnel/select.rs:48` tie-break `candidate.alloc_id > best.alloc_id` | tie-break by greater `ordinal` |
| `reconciler_runtime.rs:607` `attempt_index_for_alloc` (`restart_counts[alloc] + 1`) | unchanged: a restart-budget display, not the ordinal; it is renamed away from "attempt" only if DELIVER finds the two notions confusable (internal) |
| `AllocFloor::owns/raised_above`, `in_scope_alloc_rows` (readers `handlers.rs:2046,2568`, `streaming.rs:571,683,738,1112`, `workload_lifecycle.rs:896`, `service_lifecycle.rs:952`, `vm_reclamation.rs:368`, `svid_lifecycle.rs:655`) | `owns(&AllocStatusRow)` replaces `owns(&AllocationId)`; `in_scope_alloc_rows` already receives rows and keeps its signature; readers unchanged |
| `complete_workload_deletion.rs:76` `raised_above` | max in-scope ordinal plus one over the rows it reads |
| ADR-0104 VM fresh id, ADR-0073 generation restart | both use the same mint; fresh id each time; no VM-specific attempt function exists at HEAD (`next_vm_attempt` is a name in ADR-0104 only) |
| `SvidLifecycle`, `ServiceLifecycle`, `BackendDiscoveryBridge` | key by id, never parse or order by it: no change. `CorrelationKey` embeds the id (`svid_lifecycle.rs:273`): shorter than before |
| guest-network leases `BTreeMap<AllocationId, PoolLease>` (`guest_network.rs:488`) | opaque key; the `find` at `:757` compares offsets. `:724,:813` were not read in this design; DELIVER confirms no id-order dependence (internal, not contract-shaping) |
| volumes ADR-0311 | keyed by `WorkloadId` (`volume_backing.rs:174,199`); prose only |
| OS names | `alloc-<32hex>.scope` is 44 bytes; run-dir socket path about 60 bytes against 107; rootfs clone name about 63 bytes (arithmetic from the constants) |
| tests/fixtures | ids stay valid labels; code that calls `mint_alloc_id`, `attempt_index`, `AllocFloor::owns(&id)`, parses a suffix, or sorts by suffix changes: `quint_restart_generation.rs:241-244,1497`, `quint_restart_authority.rs:372-386`, `quint_stream_conformance/stream_snapshot.rs:501,722-728`, `quint_workload_deletion.rs:1807,2745`, `invariants/{view_write_through,svid_running_set,exit_event_observable_outcome}.rs`, `core/src/testing/observation_store.rs:160`, plus the `tests/` files naming `mint_alloc_id`/`raised_above`/`AllocFloor` (census lists 9 under `*/tests/`) |

## 4. Lifecycle Gate Ownership

Not applicable: no gate is added, removed or moved. Identity production changes; every state meaning (`Pending`, `Running`, `Stable`, terminal) and every transition owner is unchanged. Evidence: ADR-0073/0087 state owners are untouched and the shim's first-row fences (`action_shim/mod.rs:214-257`) are unchanged.

## 5. Contract shape classification (effect isolation)

| Component | Shape | Universe | Assertion |
|---|---|---|---|
| `TickNonce::draw` | bounded-change (one `Entropy::fill`) | the injected port | `SimEntropy` call recording |
| `AllocationId::mint`, ordinal rule, `current_alloc`, consumer selections | pure-function | none | proptest over rows and nonces; mutation target |
| `reconcile` (twin invocation with equal `tick`) | pure-function | none | existing twin test `reconciler_is_pure_with_workload_lifecycle.rs:116` extended to equal nonces |
| first-row ordinal stamping | bounded-change | one row | shim acceptance: row `ordinal` equals the action's |

## 6. Reuse analysis

Reused: `Entropy` port (`core/src/traits/entropy.rs:8`, `OsEntropy`, `SimEntropy`), `LaunchToken` redraw precedent, the View write-through-before-dispatch ordering, `current_alloc`, `in_scope_alloc_rows`, ADR-0048 envelopes. New only where nothing exists: `TickNonce` (a pure reconcile cannot obtain entropy: `TickContext` and `HydrationContext` carry none), `AllocationOrdinal` (no ordering fact exists on a row: `AllocStatusRow` has `workload_id` and a per-key `updated_at` only, `observation_store.rs:919`).

## 7. Formal protocol model

Subsystem `specs/quint/random-allocation-identity/`. This feature changes a crash-sensitive ordered protocol (issue, persist, dispatch, first row, current selection, incarnation reset). Abstraction and named runs are in the spec `README.md`; the owner's unit of work is one `Evaluate` (hydrate, reconcile, persist View, dispatch every action). Environment actions: crash at each of three points (before the View write, after it before the first row, after the first row), launch outcome, exit, withdraw/delete/redeclare. Invariants: `UniqueIds`, `OrdinalsUniqueInIncarnation`, `CurrentIsHighestOrdinal`, `MintAboveFloor`, `NoSecondLiveSuccessor`. Hazards, one per decision: D1 `bugIdFromOrdinal`, D2 `bugNonceReusedAcrossCrash`, D3 `bugCurrentByIdOrder`, D4 `bugFloorIgnoredByMint`. Check results are in section 9.

## 8. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | `TickContext` has no entropy and `reconcile` cannot draw one | contract-shaping (D2) | **Held**: `core/src/reconcilers/mod.rs:227` fields `now,now_unix,tick,deadline`; `HydrationContext` `hydration.rs:70` has no entropy |
| V-2 | the shim does not mint ids | contract-shaping | **Held**: `action_shim/mod.rs:2791,2809` consume `spec.alloc` |
| V-3 | every first-row creator is reachable from an action that can carry `ordinal` | contract-shaping (D3) | **Held** by code read: creators are `record_pending_launch :214-257`, the `StartAllocation` arm `:2196+`, `fail_closed_on_netns_provision :837`, the `RestartAllocation` successor `:3200`; `:930,:1001` (mTLS and guest-activation fail-closed) were not traced and are updates of a row the start created (DELIVER confirms; a creator found there routes back to DESIGN) |
| V-4 | no production path orders allocations by id other than the sites in 3.3 | not contract-shaping | grep census at HEAD; DELIVER greps again |
| V-5 | per-target evaluations are serialised, so one nonce is live per target | contract-shaping (D2) | modelled as an assumption (`Evaluate` is one atomic step per target); discharged by the runtime's single-evaluation-per-target admission, to be named by DELIVER with its path (not read in this design) |

No kernel behaviour is claimed; no `vendors/linux` citation applies. V-3's two untraced sites and V-5 are the residue: V-5 is the only one whose falsification would change a contract (two live nonces per target would permit two successors). It is surfaced as a risk in section 10 rather than carried to DISTILL as an open row.

## 9. Check status

`cargo xtask quint typecheck` passed. `quint check --subsystem specs/quint/random-allocation-identity --record` ran **13 of 13 checks and every outcome met its `expect`**: 9 `holds` (5 TLC invariant checks on the main, 4 named evaluator runs) and 4 `violation` (one hazard per decision). All 13 are `ci = true`; whole subsystem 1 min 28 s on native metal (slowest main check 87 s). Tools: quint 0.32.0, apalache 0.56.1 (installed, unused), openjdk 21.0.12.1, kernel 7.0.0-48. `quint verify-evidence` reported "evidence matches the specs; every outcome met `expect`" for this subsystem. Evidence: `specs/quint/random-allocation-identity/evidence/` (`summary.json` lists 13 checks, run `1549843-1798241922.626`, recorded on a dirty tree). No counterexample against a main invariant.

| Decision | Hazard | Invariant violated (counterexample found) |
|---|---|---|
| D1 | `bugIdFromOrdinal` | `UniqueIds` (a crash gap re-offers an id derived from the ordinal) |
| D2 | `bugNonceReusedAcrossCrash` | `UniqueIds` (a nonce surviving the crash re-mints a row's id) |
| D3 | `bugCurrentByIdOrder` | `CurrentIsHighestOrdinal` (ids drawn out of order pick the ordinal-1 row) |
| D4 | `bugFloorIgnoredByMint` | `MintAboveFloor` (redeclare issues below the floor) |

| Scenario | Named run |
|---|---|
| crash loop, ordinals ascend while ids are out of order | `CrashLoopOrdinalsAscend` |
| crash after the View write and before the first row; re-issue, one live allocation | `CrashAfterViewWriteBeforeRowReissues` |
| crash after the first row; the row stays current | `CrashAfterFirstRowKeepsCurrent` |
| delete then redeclare; first new ordinal is at or above the floor | `RedeclareContinuesAboveFloor` |

Points the model pinned (now contract): an issue happens only when the current row is terminal: `workload restart` of a Running allocation ends it first through `StopAllocation` (ADR-0104 D2) and places the successor after, so "at most one live successor" holds; nothing issues once the head is `Deleting` (the teardown plan replaces the run branch); completion raises the floor to `max(floor, 1 + highest ordinal of the rows it reads)`, so a workload that issued nothing leaves it unchanged; the model abstracts `checked_next` exhaustion by its bound. Tooling note: a concurrent run from the same checkout pushed an older local copy of the spec back to the metal box once and `--record` evidence had to be pulled in the same shell call as the record; the committed evidence was verified locally after the final pull.

## 10. Open risks and decisions

- D1-D4 await approval; D5 is the user's to add.
- **Ordinal and `restart_counts` are different notions** of "attempt"; the wire gains `ordinal`, the streaming events keep the restart-based number.
- **V-5** (per-target serialisation) is assumed, not re-read.
- **Observation-store compatibility:** `AllocStatusRowV2` plus head floor meaning change: discard `observation` and intent redb files on upgrade (greenfield single cut). Dev and CI fixtures that persist old files must be regenerated.
- Cost budget: runtime, one 16-byte `Entropy::fill` per reconciler evaluation (unmeasured; negligible beside hydration reads and redb write-through; a lazily drawn nonce is rejected in ADR-0412 because it makes `reconcile` impure). Validation, 4 hazards, 5 invariants, one named run per critical scenario, evaluator and TLC only.

## 11. Handoff to DISTILL

Pinned: sections 3 and 7. DISTILL authors the conformance driver (`quint-connect`; accessors: `ObservationStore::alloc_status_rows` for rows and ordinals, `reconcile` returns for actions and View, `TickContext.nonce` supplied by the driver from `SimEntropy`), the ordinal and mint proptests, the twin-invocation extension, `FIXTURE_V2`, and an end-to-end scenario: `serve`, `deploy`, crash loop, `workload restart`, `workload delete`, redeploy, asserting ids are opaque, ordinals ascend, current is the highest, redeploy continues above the floor.
