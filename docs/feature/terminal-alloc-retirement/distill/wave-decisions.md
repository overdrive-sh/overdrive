# DISTILL wave decisions: terminal allocation retirement (GH #320)

Reconciliation: read `docs/feature/terminal-alloc-retirement/feature-delta.md` (DESIGN, accepted D1 to D12) and `docs/feature/restart-history-across-replacement/feature-delta.md`. There is no DISCUSS or DEVOPS wave-decisions file for this feature (the DESIGN document carries the scoping and the approvals), so the reconciliation found zero contradictions: **Reconciliation passed, 0 contradictions.** Language: Rust (`Cargo.toml`); no `.feature` files (repository rule). Infrastructure policy: the repository's `.claude/rules/testing.md` is the policy (Tier 1 DST/in-process, store contract, Tier 3 native metal); no `docs/architecture/atdd-infrastructure-policy.md` is created.

## State of the tree when this wave ends

HEAD has none of the new API: no `retire_allocations`, `WriteBasis`, `Action::RetireAllocations`, `RetiringAllocations`, `retired_svid_issue_failures`, `IncarnationId`, termination records or `retire_workload_history`. `restart-history-across-replacement` is design-only. The wave adds no production code and **no production scaffold** (orchestrator ruling: a `todo!()` scaffold is permitted only for an exact shape the design pins, and the gated bodies also need restart-history's unbuilt API). Test support was added in test files only (listed in `test-scenarios.md`).

Every body that depends only on HEAD shapes is compiled and run. Bodies that need API absent at HEAD are complete files in a `pending_owner_api/` directory no module declares (the Quint driver: `#![cfg(any())]` with the `pending-owner-api` marker), split so that each file depends on the least API: the write-basis file needs only `WriteBasis` and HEAD's row shape, the retirement file only `retire_allocations` and HEAD's row shape, and only the failure-total file needs restart-history (`IncarnationId`).

## Decisions

1. **Compile-now behaviour tests through the operator surface, RED by `#[should_panic(expected)]`.** 34 tests run on native metal at HEAD (run `9fe62f05e7eee356e5c67827`: 34 of 34 pass; a RED test passes because its body fails with the stated message). Each RED names the missing behaviour in its expected substring. Each test's activating step is in the table below.
2. **View-prune tests TAR-03, 04 are RED through a retirement precondition** (every key names a held row at HEAD, so the prune is unobservable until rows are retired). The prune itself has independent REDs now: TAR-18 (planner, stale keys in, `stale per-allocation View key`) and TAR-47 (an orphan key from a lost launch dispatch, driver-port fault at the decorated store).
3. **Job natural-exit retention (rule (d)) is a planner-level property (TAR-15)**: a Job's crash-then-clean-exit never reached ordinal 2 in the `Node` harness within 600 ticks and the design's model does not cover rule (d). Noted so DELIVER does not retry the composed form.
4. **Test support** (all in test files): `Node::boot_with(dir, BootDoubles)` (decorated observation store, CA factory) and `Node::host` (the node's `SimVmHostState`, so a test can leave a scope standing, G1) in `workload_deletion/support.rs`; `IssueFaultStore::{fail_next_pending_row_write, park_next_lifecycle_write_where}` in `tests/common/issue_fault_store.rs`; `terminal_alloc_retirement/doubles.rs`. The one accessor the retire fault needs (`retire_allocations` on the decorator) cannot be named before the trait method exists; its exact text is in the header of `pending_owner_api/composed_failure.rs`.
5. **A CA outage is the natural SVID-failure stimulus.** A launch fails closed while the `Ca` port refuses issuance, so the workload crash-loops and every refusal is recorded on a held row; TAR-28's oracle is the count of refusals the `Ca` double itself made (ground truth at the driven port), not a count the test wrote.
6. **Step-reuse ratio (Mandate-12 criterion 4): not applicable.** No Gherkin and no step decorators exist in this repository (`testing.md`: no `.feature` files). Mandate-12's intent (no business logic in test bodies, one definition per fixture, typed parameters) is met by the shared helpers in `terminal_alloc_retirement/mod.rs`, `doubles.rs`, the generators of `terminal_alloc_retirement_decisions.rs` (reused by the gated planner file), `store_support.rs`, and the single shared `Node`.
7. **AT-completeness (15-item taxonomy), self-assessment: ACCEPTABLE_WITH_DOCUMENTED_GAPS.** C1 (error paths): TAR-07, 12, 26, 27, 46, 47. C2 (state machine): the Quint model and TAR-11. C3 (late writers and ordering): TAR-12, 24, 25, 27, 46, runs. C5/C6 (mode flags, error contract): no new flag; the error taxonomy adds no variant. C7 (environment and concurrency): G1 closed, G2 narrowed, G3 closed as test support, F-1 closed below. `SPECIFICATION_AMBIGUITY` blockers: none.
8. **Idle is the schedule's stutter, not padding.** `Idle(n)` is `n` injected ticks with no operator action; the model's `EvaluateWL` and `EvaluateSL` are picked by the runtime, not scheduled by the test, so time passing is how the loop evaluates. Recorded in `seeded_world.rs`.
9. **Retention oracles are exact on this harness.** No lease stands and the settled count basis is the current allocation, so after settling a Service holds exactly one row (TAR-01, 02, 03, 04, 11); the leased cases (TAR-48, 49) run with a standing scope and pin their own counts.
10. **Atomicity of the retire mutation: reasoned no-obligation** for adapter-internal rollback (ruling in `test-scenarios.md`); the composed consequence is TAR-26.
11. **TAR-40 ruling:** the teardown-stage predicate lives in the `#[cfg(test)]` module of `crates/overdrive-reconcilers/src/workload_lifecycle.rs`, beside `stage_satisfied` and `plan_teardown`, written by the DELIVER step that adds `RetiringAllocations` (`Deletion` has private fields).
12. **LWW harness (TAR-43) deferral, stated:** `overdrive_core::testing::observation_store` is `crates/overdrive-core/src` test support; this wave may not edit it. It is a roadmap item of this feature, not a cut: the step that adds `retire_allocations` folds TAR-19 to TAR-25 and TAR-20b to TAR-23 into the harness in the same commit, so every implementer inherits them. Until then the cases run against both adapters from the store-local binary.

## F-1 (closed): a test-oracle defect, not a design defect

TAR-17b resolved `Pending` rows by position in the vector it was given; the retained set is a filtered subset, so the same row resolved differently in the two sets and the actions differed. The oracle now resolves each `Pending` row by its ordinal in both sets, applies the same function to all rows and to the retained rows, and TAR-17b passes as a guard. It also asserts every `RestartAllocation` names the greatest-ordinal (retained) row, and the oracle's Job natural-exit class now matches `is_natural_exit` (an `Exited` or a `Failed` row).

## Traceability: decision, gate, invariant, run to scenario

| Decision / gate | Invariant (spec) | Named run | Scenarios |
|---|---|---|---|
| D2 ADR-0417 retention | `DecisionPreserved`, `CurrentAlwaysHeld`, `BoundedRows` | `CountBasisRetained`, `CrashLoopRetiresSuperseded` | TAR-01, 15, 16, 17, 17b, 06 |
| D3 ADR-0416 lease guard, owner | `LeaseSafety` | `LeaseHolderStaysThenRetires` | TAR-15, 26, 48 |
| D4 ADR-0415 atomic retire | `NoResurrection` | (store) | TAR-02, 19, 20 |
| D11 ADR-0448 probe follows row | `NoResurrection` | `LateProbeWriteDropped` | TAR-12, 13, 14, 46 |
| D5 ADR-0434 write basis | `NoResurrection` | `LateObserverWriteDropped` (model-only) | TAR-24, 25, 27 |
| D6 ADR-0418 View prune | `ViewWithinHeld`, `DedupHeldWhileHydrated` | `ServiceViewPrunedAfterRetire`, `CrashAfterPersistOrphanKeyPruned` (model-only) | TAR-03, 04, 18, 47 |
| D7 ADR-0419 stage | `DeletedHoldsNoRows` | `DeleteRetiresBeforeDeleted`, `DeleteWaitsForLease` | TAR-08, 10, 40, 49, 52, 55 |
| D8 ADR-0420 floor removed | `OrdinalNeverRegresses` | `RedeployStartsAtOrdinalOne` | TAR-05, 09 |
| D9 ADR-0447 ordinal on the wire | (none) | (none) | TAR-50, 51, 53 |
| D12 ADR-0449 failure total | `SvidFailuresConserved` | `RetireFoldsFailureCount` | TAR-20b, 21, 22, 23, 28, 42, 51, 54 |
| D1 delivery order | (none) | (none) | TAR-29 |
| D10 no scope guard | (none, no hazard) | (none) | no scenario (the design says none defends it) |
| G-1, G-2, G-3, G-4 | as above | as above | see the coverage tables in `test-scenarios.md` |

## DELIVER slicing: which marker or file each step activates

Order is constrained by D1 (`restart-history` termination-record and incarnation slices first) and restart-history ruling 5 (`WriteBasis` before the first retirement). "Remove the marker" means the step deletes only the `#[should_panic]` line and runs the body RED-then-GREEN within its delivery cycle; "activate" means move the file up one directory, add the `mod` line, run it RED, make it GREEN.

- **Slice A, independent of restart-history:**
  - D11 conditional probe write: remove the two `should_panic` of `probe_write_follows_row.rs` (TAR-12).
  - D5 `WriteBasis` on every caller and all 20 implementers: activate `pending_owner_api/write_basis_store.rs` (TAR-24); add `WriteBasis::Create` to the two `write_alloc_lifecycle` calls of `probe_write_follows_row.rs` and to `IssueFaultStore::write_alloc_lifecycle` (its `basis` parameter is forwarded; the decorator cannot compile without it). After this slice TAR-27's second half (the answer `Ok(None)`) becomes reachable once retirement exists.
- **Gate before Slice B:** restart-history's incarnation and termination-record slices have landed (D1).
- **Slice B, retirement proper:** `retire_allocations` with the D12 fold and `retired_svid_issue_failures`, `Action::RetireAllocations` and its executor arm, the planner rule, the D6 prunes, and the LWW harness fold (TAR-43).
  - Activate: `pending_owner_api/retirement_store.rs` (TAR-19, 20, 25), `retirement_failure_total.rs` (TAR-20b, 21, 22; TAR-23 in the step that adds the third family to `retire_workload_history`), the planner file `terminal_alloc_retirement_planner.rs` (TAR-15, 16), `composed_failure.rs` (TAR-26, after adding the decorator's `fail_retire_allocations` flag and override in the same commit; TAR-29 once the restart-history accessor exists).
  - Remove the marker: TAR-01, 02, 03, 04, 07, 18 (decisions file), 27, 46, 47, 48, and the `BoundedRows` and `ViewWithinHeld` halves of TAR-11 (its marker stays until Slice C lands `DeletedHoldsNoRows`).
  - The Quint driver is activated for the runs that need only retirement (`CrashLoopRetiresSuperseded`, `LateProbeWriteDropped`, `LeaseHolderStaysThenRetires`, `ServiceViewPrunedAfterRetire`, `CountBasisRetained`, `RetireFoldsFailureCount`); a run whose action is still missing is marked `#[should_panic(expected = ...)]` from a real run, never left gated.
- **Slice C, deletion and ordinals:** `TeardownStage::RetiringAllocations` (with its unit test, TAR-40), floor removal (D8). Remove the marker: TAR-08, 09, 10, 49, 52 (the stage in the generated schema), the TAR-11 marker. The runs `DeleteRetiresBeforeDeleted`, `DeleteWaitsForLease`, `RedeployStartsAtOrdinalOne`.
- **Slice D, operator surface (needs restart-history's termination slice for TAR-29):** the wire fields and the `describe` renderer. Remove the marker: TAR-28, 50, 51, 53, 54, 55. Also scenario 11 (TAR-29), the `RetiredSvidIssueFailuresRow` golden-bytes fixture (TAR-42), the EDD capture `O10`.
- Guards stay green in every slice: TAR-05, 06, 13, 14, 17, the guard cases of the CLI render file, and the three guard invariants inside TAR-11.
- **Activation drift, named:** when D8 removes `ordinal_floor` from `WorkloadLifecycleState`, the decisions file's `state()` drops one field; when restart-history adds `incarnation`, it gains one. `store_support::row` is regenerated when restart-history reshapes the tail of `AllocStatusRow` (struct-update syntax in the failure-total file keeps the rest untouched).

## Existing tests the design removes or changes (delete in the step that lands D7/D8; never retain)

`workload_deletion/reuse_the_id.rs`: `redeploying_identical_bytes_after_completion_is_a_fresh_declare` (asserts the raised floor), `a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor`, `deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation` (asserts the opposite of D7). Every test or fixture that names `alloc_floor`, `AllocFloor` or `ordinal_floor` (about 30 files under `crates/*/tests`, among them `workload_lifecycle_ordinal_rule.rs`, `workload_lifecycle_ordinal_exhaustion.rs`, `head_transitions.rs`, `declared_workload.rs`, the `workload_head` schema-evolution fixtures) is regenerated or deleted by the D8 step; the three head fixtures regenerate with restart-history's `incarnation` field.

## Gate results (native metal, kernel 7.0.0-48)

- `cargo check --workspace --all-targets --features integration-tests,kvm-tests`: exit 0 (run `810c056c1ae82031ddbf493b`).
- `cargo nextest run -p overdrive-control-plane -p overdrive-store-local -p overdrive-reconcilers -p overdrive-cli --features integration-tests -E 'test(terminal_alloc_retirement) or test(probe_write_follows_row)'`: `34 tests run: 34 passed, 2445 skipped` (run `9fe62f05e7eee356e5c67827`). Every RED test passes because its body fails with the substring it names; a `should_panic` that did not panic, or panicked for another reason, would fail here.
- `cargo xtask placement-lint` (run `ff5182cae2299419a4531a98`), `conformance-lint` (`c5c7b37fc3e06caf44b4bb5f`), `dst-lint` (`b0e463df12407b160b18d304`): exit 0, no findings.
- `cargo clippy -p overdrive-store-local -p overdrive-control-plane -p overdrive-reconcilers -p overdrive-cli --all-targets --features integration-tests,kvm-tests -- -D warnings`: exit 0 (run `ceb3685a913a0144647eb31c`). `cargo fmt` applied to the four crates; the unrelated module reorder rustfmt makes in `overdrive-control-plane/tests/integration.rs` (HEAD is not rustfmt-clean there) was reverted by hand, so the diff of that file is the one `mod` line.
- The failure output of a guest-placed test is truncated by the runner before its panic message (the guest console fills the retained log). RED reasons were therefore established by `should_panic(expected)` hypotheses, with the run passing only when the body fails with the named substring; diagnosing a wrong guess used three temporary probe tests, deleted.

## Proposals (not added; need the user)

Each names the reachable failure it covers, its cost and the cheaper alternative (`design.md` "No unrequested scope"):

1. Register the seeded properties as `overdrive-sim` catalogue invariants (new public `Invariant` variants and corpus entries). Covers: the same properties in the `dst` binary. Cost: public simulation API beyond the feature-delta. Cheaper: TAR-11, already in.
2. A failing `StorageBackend` wrapper for redb tests to prove the retire transaction's rollback (test support in `overdrive-store-local` tests only). Covers: a storage error mid-transaction. Cost: one test type, redb adapter only. Cheaper: the reasoned no-obligation above plus TAR-26.
3. A persist-to-dispatch whole-process crash hook for the `Node` harness (G2). Cheaper: TAR-47 and the model-only run; accept them.
