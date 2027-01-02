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
