# DISTILL review round 1: test findings for the acceptance designer

The design findings (H2, M1, M2, M3, L2, L5, S-3, item 10) are resolved in the feature-delta as R40 to R47. Apply their handoff notes (items 4, 12 and 13, and the notes for the acceptance designer).

## Acceptance-lens findings (F) and architect-review findings (H/M/L)
- **F-1 (high): undeclared pending files.** The `pending_owner_api/` directories are never compiled. Required:
  - Give every pending test a body that compiles and runs `#[should_panic(expected)]` RED, behind inert scaffolds where § 3.7 pins the shape. This applies in particular to the pure cases: `classify_end`, `explains`, the wire line, `from_ended_row`.
  - The only exceptions are tests that need an in-place layout or an exhaustive-match change DELIVER owns. For those, record a metal compile-check with a temporary patch, listing exactly which errors remain, all of them missing owner API.
- **F-3 (high): composed gate tests fail at "alloc_status carries no terminations block" before their behaviour.** Covers RH-46, 47 and 278, plus describe_history and completion. Reorder so the assertions that hold or fail at HEAD come first, with distinct texts (head phase, `retire_calls()`, reclaim ordering). Otherwise do the synthetic-block scratch run, as for RH-290..292, and record it. In RH-290 test 1, read the baseline non-fatally.
- **F-4/H1 (high): the quint driver reads `serve.state.stop_intent_view`, which is unpinned.** Use `AppState.stop_intents` through the `StopIntentView` port. Read the newest refusal's identity from a pinned accessor, not from the driver's own `refusals` list; if no accessor exists, report it. Drop the stale BLOCKER comments. Re-run the compile check with the gate lifted and list the remaining errors, all of which must be missing owner API.
- **F-5: `OwnerStack::build_with` is dead at HEAD.** Move it to its activation step, or record its use. Keep the axum dependency (accepted, needed to drive the production delete handler).
- **F-6: dormant sim scripts.** Record in test-scenarios.md that the dormant scripts (`script_scope_liveness_failure`, `scripted_reports`/`scripted_oom` storage) are dormant until their owner API lands. Also remove the unused getters `scripted_exit_report`/`scripted_oom_observation` (S-9).
- **F-7: `#[ignore]` fixture-generator tests.** Remove the three in `placement_refusal_tally.rs`, `stop_intent.rs` and `termination_record.rs`.
- **F-8/H3: authored tests missing.** Author these, or give a reasoned no-obligation ruling if a failure is unreachable (report the ruling; do not invent):
  - G-5 events `exit.stop_claim_contradicted` and `guest.report.rejected`, asserted via event capture.
  - G-6 fail-closed helper cases: a record or commit fails (destroyed anyway, exit as observed, no intent), and a committed `Failed`/`FailClosed` intent ends beside the exit.
  - An undecodable standing key at hydration, at the observer and at the reclamation executor.
  - The arm's post-record re-read clearing a key recorded over an ended row.
  - The events `stop_intent.undecodable`, `stop_intent.clear_failed` and `stop_intent.sweep.boot_failed`.
  - AC 663's fail-closed case.
  - A new fault op is acceptable test support (class C) if it faults a real driven port.
- **F-9/L4: vacuous guards.** Relabel the guards that are vacuous against inert scaffolds (RH-15, 74, 08, 11, 13, 23, and the standing-over-no-intent port case) as VACUOUS-AT-HEAD, and exclude them from the GUARD count. Relabel RH-80 as a tautology until the schedule moves.
- **F-11: counts and Draining inventory.** Reconcile the counts between test-scenarios.md and the feature-delta summary. Add the Draining sites to the inventory: `teardown_trajectory` `live()`, which should use `!is_terminal()` if that is the right partition (S-11), and the new tests using Draining.
- **M4: generic RED texts in quint pins.** The pins use the generic "State invariant failed". Include the divergent field and step from the real run: `quint_restart_authority.rs` :1067, 1097, 1123, 1138, 1152 and `quint_hook_ownership.rs` :993, 1012, 1028, 1068.
- **L1: RH-279 row.** The row is stale; align it with the corrected premise (ruling 6 and R44).
- **L3: RH-61.** Do not commit fixture constants known to be wrong. Make RH-61 DELIVER-OWNED like RH-62.
- **L7:** The summary says `TEARDOWN_BACKOFF_SCHEDULE` is unpinned. It is pinned beside `STOP_OVERDUE_AFTER` (§ 3.7.6).
- **L8:** Keep the delivery order (S1, then S2) explicit in the handoff.

## Subtractive findings (S)
- **S-1: write_order.rs.** It duplicates the seeded stop-contention world. Keep it until that world activates, mark it for deletion at activation, and fix its stale header.
- **S-2: stop_intent_store.rs.** Keep only `a_stop_intent_is_visible_to_a_prefix_scan_and_to_no_record_classifier`. The other five re-prove store primitives that are covered in `put_if_absent.rs`, `txn_require.rs` and `stop_intent/port.rs`.
- **S-3: seeded worlds.** Merge the six seeded scenarios into the four worlds of R46.
- **S-4: TeardownWorld and StopWorld.** Note for activation: express teardown as a StopScenario over StopWorld, once StopWorld is declared.
- **S-5: outstanding_launch composed tests.** Keep one composed case plus tests 5 and 6, and drop the rest, which are covered by planner and seeded tests. Fix the false header.
- **S-6: stop_intent composed tests.**
  - Delete `order.rs::two_deciders_over_one_allocation` (duplicates terminal_contention and port).
  - Fold the stop_pending below/above test into the exact-threshold test.
  - Delete the liveness-kill guard in `probe_cause.rs` if existing liveness tests assert the claim. Verify this by reading them.
- **S-7: twin planner files.** Delete the HEAD-compilable twins `vm_reclamation_lost_execution_plan.rs` and `outstanding_launch_planning.rs` at activation of their pending twins, and record that. Drop the duplicate old-blob decode.
- **S-8: subset proptests.** Delete the two subset proptests in `explains.rs` and the special-case idempotence test in `classify_end.rs`.
- **S-10: retire failure seams.** Use one seam: make `LedgerObservation` delegate to the `SimObservationStore` seam.
- **S-12: schema-absence guards.** Drop `the_teardown_stage_schema_gains_no_history_stage` and the gateway-draining guard. Keep the draining-absent RED.
- **S-13: neutraliser examples.** Add BEL and NUL to the `guest_text()` generator and drop the four loop examples, plus the history-render example twin.
- **S-14: stop-intent key classification.** Use `IntentKey::stopping_ids_of` instead of hand-spelled key classification in `support.rs::is_stop_intent_key` and `stop_intent/mod.rs::stopping_key`.
- **S-15: comments and stray code.** Remove the process narration: the activation procedure comment in mod.rs, the four seam wrapper fns in `stack.rs`, the repeated R39 withdrawn headers, and the rotting STATUS-at-HEAD headers. Fix the false `write_intent_raw` doc. Remove the stray `let _ = TransitionSource::Reconciler;` and its import.
- **S-H2: hook order in `LedgerDriver`.** It re-implements the VmDriver probe-supervision hooks. Either compose the production hook order, or document that the ledger only records and asserts the production order.

## Closed in the S1 and S2 round (2027-01-02)

Scope: the termination-record slice (S1) and the incarnation-identity slice (S2). Evidence: `test-scenarios.md`, "S1 and S2 closure", and `red-classification.md`, same heading.

- **F-1, S1/S2 files.** `TerminationRecord::from_ended_row` and `TerminationRecordError` are scaffolded (inert) as § 3.1 pins them. RH-16, RH-33, RH-51, RH-238, the S1/S2 part of the conformance driver and the G-1 history world of the seeded tree were declared on metal and checked; every remaining error is a missing owner name, listed per file. No temporary patch of `AllocStatusRow` was made (about 130 struct-literal sites; the layout change is DELIVER's). The checks also found and fixed four defects of ours: a `Custom.detail` type, private helper visibility with a macro import, `AllocStatusQuery` built with a defaulted field it does not have, and a bool argument given an error.
- **F-3, S1/S2 files.** RH-46, RH-47, RH-278 and RH-290 fail first on their own behaviour with distinct texts; the block is read non-fatally. Reordering exposed that RH-47 did not exercise a failing transaction (the runtime retries at once); it now parks the commit and its retry. RH-40 to RH-45 keep the block as their RED, ruled in the closure section.
- **F-4/H1.** The driver reads the standing intent through `AppState.stop_intents` as the `StopIntentView` port; the stale BLOCKER comments are gone; the compile check with the gate lifted lists nine errors, all missing owner API. **Reported, not fixed:** no pinned accessor yields the sequence number of the refusal `placement_refusals.last` shows, so the driver keeps a documented list of the instants it read back. The design decides whether to pin an accessor or mark `lastRefShown` model-only.
- **F-7.** The three `#[ignore]` fixture generators of `placement_refusal_tally.rs`, `stop_intent.rs` and `termination_record.rs` are gone.
- **F-9, S1/S2 rows.** RH-08, RH-11, RH-13, RH-15 and RH-23 are VACUOUS-AT-HEAD and are no longer counted as GUARD.
- **F-11.** Counts are reconciled for S1 and S2 (66 executable tests: 55 RED, 5 GUARD, 6 VACUOUS-AT-HEAD; 12 COMPILED-AT-ACTIVATION tests; RH-61 and RH-62 DELIVER-OWNED). The Draining inventory gains the teardown invariant's `live()` (replaced by `!is_terminal()`, S-11) and the new layout tests.
- **L1.** RH-279's row states the corrected premise (ruling 6, R44).
- **L3.** RH-61 is DELIVER-OWNED with no pinned bytes: `termination_record.rs` keeps an empty `FIXTURE_V1` placeholder only because the `dst-lint` envelope-coverage gate requires the constant.
- **L7.** The summary already states `TEARDOWN_BACKOFF_SCHEDULE` is pinned beside `STOP_OVERDUE_AFTER` (§ 3.7.6).
- **L8.** The delivery order (S1, then S2, then every other slice) is explicit in the closure section and in the feature-delta summary.
- **S-2, S-10, S-11** (done in earlier commits of this round or before it): one stop-intent store case kept, one retire-failure seam, `live()` removed.
- **R40 to R47 on S1/S2 tests.** The layout tests for the deletion of `Draining` (RH-328 to RH-332), the single refusal cause (R41) and the decider-only stop (R42) are in.

## Deferred to the slice that delivers it

Each item is a finding of this round that concerns a later slice's tests. It is applied in the DISTILL pass that precedes that slice's delivery. None was worked on in the S1/S2 round.

- **Stop intent, owed completion and withdrawal (D14, D17, D19, D20; G-6, G-8).**
  - F-1: `service_lifecycle_withdraw.rs`, `stop_intent_owed_completion.rs`, `planned_stop_decider.rs` compile with inert scaffolds or carry the recorded error list.
  - F-8/H3 (G-6): the fail-closed helper cases; the undecodable standing key at hydration, at the observer and at the reclamation executor; the arm's post-record re-read; the events `stop_intent.undecodable`, `stop_intent.clear_failed`, `stop_intent.sweep.boot_failed`; AC 663.
  - F-9: RH-74, the standing-over-no-intent port case, and RH-80 as a tautology until the schedule moves.
  - S-1 (`write_order.rs` header and deletion at activation), S-6 (three composed stop-intent cases), S-14 (`IntentKey::stopping_ids_of` in `support.rs::is_stop_intent_key` and `stop_intent/mod.rs::stopping_key`).
- **Exit join (D13, D15, D16, D18; G-5, G-7).**
  - F-1 for the pure cases `classify_end`, `explains`, the exit wire line, and `from_ended_row`'s stop fields on the record.
  - F-8/H3 (G-5): the events `exit.stop_claim_contradicted` and `guest.report.rejected` asserted through event capture.
  - F-5 (`OwnerStack::build_with` activation or use), F-6 and S-9 (dormant sim scripts, the unused getters), S-8 (the subset proptests of `explains.rs` and the idempotence special case of `classify_end.rs`), S-H2 (the `LedgerDriver` hook order).
  - M4: generic RED texts in `quint_restart_authority.rs` and `quint_hook_ownership.rs`.
- **Outstanding launch, cleanup pacing, probe-kill pacing (D8, D12; G-2 to G-4).**
  - F-1 for the planner pending files; S-5 (one composed case plus tests 5 and 6, and the false header); S-7 (delete the twin planner files at activation of their pending twins, drop the duplicate old-blob decode).
  - S-3 and S-4: merge the seeded scenarios into the four worlds of R46 and express the teardown as a `StopScenario` over `StopWorld` once declared; S-15 for whatever of the seeded-tree cleanup (activation-procedure comment in `mod.rs`, repeated R39 headers, STATUS-at-HEAD headers, the false `write_intent_raw` doc, the stray `TransitionSource::Reconciler`) remains.
- **CLI, neutraliser, wire, Draining deletion (D7; J5).** F-1 for the CLI typed render and the worker `vm_driver_stop_mark`; S-12 (drop the two schema-absence guards, keep the draining-absent RED); S-13 (BEL and NUL in `guest_text()`, drop the four loop examples and the history-render example twin).
- **Terminal-alloc-retirement's pending store and composed files** (`retirement_store.rs`, `retirement_failure_total.rs`, `write_basis_store.rs`, `composed_failure.rs`): F-1 belongs to that feature's DISTILL pass.
