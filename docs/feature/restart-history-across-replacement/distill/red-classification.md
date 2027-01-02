# RED classification: restart history across replacement

Each pending test was compiled and run on native metal (`cargo xtask metal run -- cargo nextest run ... --features integration-tests,kvm-tests`) against the scaffolds of this wave. A pending test carries `#[should_panic(expected = "<text>")]`, so a pass of the marked test proves the run's panic message contained that text; the text below is that substring. Classification MISSING_FUNCTIONALITY is the correct RED: the assertion that names the missing behaviour failed; no setup error, import error or harness timeout produced it (a setup failure would not contain the text and the marked test would fail).

## J1 foundation

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-core` acceptance `termination_history_pure::terminations_count_the_ended_allocations_from_the_first_ordinal` | `termination count is not the dense count from the first ordinal` | MISSING_FUNCTIONALITY (scaffold count is 0) |
| `termination_history_pure::restarts_are_the_latest_ordinal_minus_the_first` | `restart count is not the latest ordinal minus the first` | MISSING_FUNCTIONALITY |
| `termination_history_pure::the_first_ordinal_of_an_incarnation_is_the_floor_never_below_one` | `first ordinal is not max(floor, 1)` | MISSING_FUNCTIONALITY (scaffold ignores the floor) |
| `termination_history_pure::the_end_keeping_cut_yields_a_bounded_flagged_suffix` | `trunc_end kept more than max bytes` | MISSING_FUNCTIONALITY |
| `termination_history_pure::a_bound_smaller_than_one_character_yields_an_empty_flagged_cut` | `trunc_end kept more than max bytes` | MISSING_FUNCTIONALITY |
| `termination_history_pure::a_vec_payload_keeps_whole_leading_elements_within_the_bound` | `kept more than max bytes in total` | MISSING_FUNCTIONALITY (scaffold caps nothing) |
| `termination_history_pure::a_string_payload_is_bounded_and_flagged` | `a string payload was not bounded` | MISSING_FUNCTIONALITY |
| `termination_history_pure::head_classifier::the_classifier_names_the_workload_of_a_head_key` | `the classifier did not name the workload of its head key` | MISSING_FUNCTIONALITY (scaffold accepts nothing) |
| `overdrive-store-local` integration `termination_history_store::every_first_terminal_write_appends_one_record::{sim_store, local_store}` | `termination record missing after the allocation ended by` | MISSING_FUNCTIONALITY (scaffold history is empty) |
| `termination_history_store::a_crash_loop_keeps_the_newest_records_in_ordinal_order::{sim_store, local_store}` | `does not keep the newest 10 records in ordinal order` | MISSING_FUNCTIONALITY |
| `termination_history_store::a_terminal_to_terminal_write_adds_no_record::{sim_store, local_store}` | `termination record missing after the allocation ended: the history holds 0 records after the re-stamps` | MISSING_FUNCTIONALITY |
| `termination_history_store::two_writers_racing_one_allocation_leave_one_record::{sim_store, local_store}` | `termination record missing after two writers raced one allocation` | MISSING_FUNCTIONALITY |
| `termination_history_store::a_workload_id_that_prefixes_another_sees_none_of_its_records::{sim_store, local_store}` | `termination record missing or leaked between workloads whose ids share a prefix` | MISSING_FUNCTIONALITY |
| `termination_history_store::another_incarnation_sees_no_record::{sim_store, local_store}` | `termination record missing after the allocation ended` | MISSING_FUNCTIONALITY |
| `termination_history_store::refusals_are_counted_exactly_with_the_newest_cause::{sim_store, local_store}` | `refusal count is not exact after 1 refusals` | MISSING_FUNCTIONALITY (scaffold records nothing) |
| `termination_history_store::the_count_sums_the_cells_of_every_node::{sim_store, local_store}` | `refusal count is not the sum over nodes` | MISSING_FUNCTIONALITY |
| `termination_history_store::a_refusal_cell_belongs_to_its_incarnation_and_workload::{sim_store, local_store}` | `refusal cells leaked between incarnations or workloads` | MISSING_FUNCTIONALITY |
| `termination_history_store::refusals_and_reclamation_emit_no_subscription_event::{sim_store, local_store}` | `refusal count is not exact: the recorded refusal is missing` | MISSING_FUNCTIONALITY (precondition; the silence assertion is behind it) |
| `termination_history_store::retiring_history_removes_only_the_named_workloads_earlier_incarnations::{sim_store, local_store}` | `refusal count is not exact: the recorded refusal is missing` | MISSING_FUNCTIONALITY (precondition; the reclamation assertions are behind it) |
| `termination_history_store::both_adapters_read_the_same_history_for_one_writer_sequence` | `termination record missing after the allocation ended by` | MISSING_FUNCTIONALITY |
| `overdrive-control-plane` integration `restart_history::describe_history::three_crashes_show_three_restarts_three_terminations_and_three_entries` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY (the handler answers no history) |
| `restart_history::describe_history::more_than_ten_terminations_show_the_exact_count_and_the_newest_ten` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::describe_history::a_completed_job_and_an_operator_stop_add_one_termination_each` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::describe_history::the_history_survives_a_control_plane_restart` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::describe_history::a_deleted_and_redeclared_workload_starts_with_no_history` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::describe_history::a_deleting_workload_shows_its_exact_history_and_no_restarts` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::completion::a_failing_reclaim_after_the_head_transaction_leaves_no_history_visible_and_the_boot_reclaims` | `the completion executor never asked for the finished incarnation's reclamation` | MISSING_FUNCTIONALITY (the head phase holds at HEAD and is asserted first; the history block is read non-fatally and asserted after the gate, F-3) |
| `restart_history::completion::a_failing_completion_transaction_leaves_the_history_exact_and_reclaims_nothing` | `the completion that followed the failed transaction never reclaimed the finished incarnation's history` | MISSING_FUNCTIONALITY (the completion commit and its retry are parked, so the head short of `Deleted` and the empty reclamation calls are asserted first and hold at HEAD, F-3) |
| `restart_history::completion::the_boot_reclaims_every_head_before_it_closes_lost_launches_and_a_failing_head_does_not_refuse_it` | `the boot step did not reclaim the history of` | MISSING_FUNCTIONALITY (the boot step does not exist; an earlier run of this test failed for a wrong reason, a leaked store handle holding the redb lock across the reboot, which was a defect of the test and is fixed) |
| `restart_history::wire::the_schema_declares_the_history_bodies_and_drops_the_per_row_crash_fields` | `the served schema lacks AllocStatusResponse.terminations` | MISSING_FUNCTIONALITY |
| `restart_history::wire::served_rows_carry_no_per_row_crash_fields_and_an_unrefused_workload_shows_zero_refusals` | `a served row still carries restart_count` | MISSING_FUNCTIONALITY |

The describe and wire tests fail at their first assertion about the history (the handler answers none). The three gate cases of `completion.rs` (RH-46, RH-47, RH-278) fail first on the gate's own behaviour, with distinct texts, and read the history block non-fatally (review round 1, F-3). Assertions behind that first failing one (for example the post-reclaim and ordering assertions of `completion.rs`) are complete but are proven RED by the DELIVER step that makes the first assertion true, one step at a time; they are not claimed proven here.

## J2a stop intent

Each pending test was compiled and run on native metal with `--features integration-tests,kvm-tests`; each `#[should_panic(expected = "<text>")]` test passed, so its panic message contained the text below. The COMPILED-AT-ACTIVATION files are not declared in a module tree and were not run.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-core` acceptance `stop_intent_pure::the_stopping_classifier_recovers_the_ids_of_every_stopping_key` | `stopping_ids_of does not recover the ids of a stopping key` | MISSING_FUNCTIONALITY (scaffold classifier accepts nothing) |
| `stop_intent_pure::the_probe_cause_of_an_end_is_its_probe_stopper_claim` | `probe_kill does not name the probe cause of the end` | MISSING_FUNCTIONALITY (scaffold answers `None`) |
| `stop_intent_pure::an_intent_is_withdrawable_iff_recorded_and_a_probe_kill` | `is_withdrawable refuses a Recorded probe intent` | MISSING_FUNCTIONALITY (scaffold answers `false`) |
| `stop_intent::order::a_stop_intent_stands_while_destruction_is_owed_and_the_end_carries_its_cause` | `no stop intent stands for an allocation whose destruction is owed` | MISSING_FUNCTIONALITY (nothing writes an intent; the arm already tried to stop, asserted before) |
| `stop_intent::order::a_stopper_whose_intent_cannot_be_recorded_destroys_nothing_and_completes_once_it_can` | `the execution was destroyed while its stop intent could not be recorded` | MISSING_FUNCTIONALITY (the arm destroys without recording) |
| `stop_intent::order::an_undecodable_standing_intent_blocks_the_destruction_and_is_never_replaced` | `the execution was destroyed over an undecodable stop intent` | MISSING_FUNCTIONALITY (the arm reads no intent) |
| `stop_intent::lifetime::a_failed_clear_leaves_an_orphan_that_the_boot_sweep_removes` | `a failed clear left no orphan: no stop intent was recorded for the stop` | MISSING_FUNCTIONALITY (the boot-sweep assertion is behind this one) |
| `stop_intent::lifetime::a_restart_over_a_running_row_with_a_standing_intent_completes_the_stop` | `no stop intent stands for an allocation whose destruction is owed` | MISSING_FUNCTIONALITY (the survival, completion and clear assertions are behind this one) |
| `stop_intent::observable::the_allocation_leaves_its_backend_row_at_the_stop_intent` | `the allocation is still a backend of its service at its stop intent` | MISSING_FUNCTIONALITY (preconditions, one backend then the row still `Running`, held) |

Assertions behind the first failing one in the composed tests are complete and are proven RED by the DELIVER step that makes the first assertion true, and GREEN by the same step.

## J2b exit join

Each pending test was compiled and run on native metal with `--features integration-tests,kvm-tests`; each `#[should_panic(expected = "<text>")]` test passed, so its panic message contained the text below (a substring unique to the named assertion). The COMPILED-AT-ACTIVATION files are not declared in a module tree and were not run. Assertions behind the first failing one in a composed test are complete and are proven RED by the DELIVER step that makes the first assertion true.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-reconcilers` acceptance `vm_reclamation_lost_execution_plan::a_non_terminal_allocation_with_no_surface_and_no_claim_is_planned_for_reclamation` | `the planner emitted nothing for a Running allocation no host surface names` (run output: `left: {}`, `right: {AllocationId("alloc-lost-0")}`; minimal input one allocation, claim free) | MISSING_FUNCTIONALITY (the planner takes candidates from host surfaces only) |
| `exit_join::crash_during_stop::a_crash_during_an_operator_stop_is_recorded_as_the_crash_it_is` | `a crash during a stop was recorded as the stop's own end` | MISSING_FUNCTIONALITY (the flag collapses the exit into the operator's stop) |
| `exit_join::observer_write_failure::an_exit_whose_row_write_fails_is_retained_and_written_once_when_the_store_recovers` | `the retained exit was never written: the row stayed Running` (the preconditions before it held: the other allocation's exit recorded, the failing row `Running` through a resync period, no successor) | MISSING_FUNCTIONALITY (the observer gives up after its round and releases the claim) |
| `exit_join::observer_write_failure::a_process_death_with_an_unwritten_exit_ends_the_allocation_as_a_lost_execution_at_boot` | `the allocation whose exit was never written stayed Running after the restart` | MISSING_FUNCTIONALITY (no lost-execution end) |
| `exit_join::lost_execution::a_running_row_with_no_surface_and_no_claim_is_ended_as_a_lost_execution` | `a Running row with no live task and no host surface was never ended` | MISSING_FUNCTIONALITY (the planner has no case for it) |
| `exit_join::lost_execution::a_vacant_scope_over_a_running_row_is_a_lost_execution_not_a_platform_kill` | `an execution with no live task was recorded as a platform kill` | MISSING_FUNCTIONALITY (the executor ends every surfaced row `PlatformReclaimed`) |
| `exit_join::lost_execution::a_boot_over_a_running_row_with_no_surface_ends_it_as_a_lost_execution` | `the boot left a Running row with no live task and no host surface` | MISSING_FUNCTIONALITY |
| `exit_join::write_order::an_operator_stop_is_written_once_by_the_observer_in_the_pinned_order` | `a stop's first and only terminal write is not the observer's (operator stop)` | MISSING_FUNCTIONALITY |
| `exit_join::write_order::a_replacement_stop_is_written_once_by_the_observer_in_the_pinned_order` | `a stop's first and only terminal write is not the observer's (replacement stop)` | MISSING_FUNCTIONALITY |
| `overdrive-worker` acceptance `vm_driver_stop_event::a_stop_is_reported_as_exactly_one_exit_event` | `a VmDriver stop emitted no exit event for the stop it caused` | MISSING_FUNCTIONALITY (the watcher returns without sending for an `EndingInFlight` entry) |

One test passed at HEAD that was authored as RED and is a GUARD: `vm_driver_stop_event::a_stop_publishes_the_exit_before_it_removes_the_scope` did not panic at HEAD (the in-process schedule runs the watcher before `stop` reaches its cleanup), so it carries no marker and keeps the order from regressing in process; the contract that no schedule can reorder it is the native-metal case of V-17.

One flake found and fixed before commit: a natural crash whose allocation was already `Stable` keeps `terminal: Some(Stable { .. })` on its crash row at HEAD, so the crash oracles assert "no stop claim" and `a_natural_crash_before_an_operator_stop_stays_its_own_end` compares the claim before and after the stop.

## J3 outstanding launch and pacing

Each test was compiled and run on native metal (`--features integration-tests`, plus `kvm-tests` where the crate declares it); each `#[should_panic(expected = "<text>")]` test passed, so its panic message contained the text below. The COMPILED-AT-ACTIVATION file is not declared in a module tree and was not run. The per-site in-crate cases are generated one test per (arm, site): eight tests per scenario, all eight RED.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-reconcilers` acceptance `cleanup_pacing::*` (six RED) | `an owed stop was re-emitted inside its backoff window` with the detail of each case (`at step 1, t=0 ms (entry Some((1, 0))): emitted true, due false` for the proptest; `at 0.5 s of a 1 s window`; `allocation 1 is inside its window`; `at 0.1 s of a 1 s window`; `the same cause at 0.05 s`) | MISSING_FUNCTIONALITY (every evaluation re-emits an owed stop) |
| `probe_kill_pacing::*` (six RED) | `a persistently owed probe kill was not re-emitted on the schedule`; `a probe kill was not emitted exactly when the pacing rule says it is due`; `a held-back kill is not re-evaluated at its deadline`; `a probe kill was re-emitted inside its backoff window: a newer row at 0.1 s`; `...: allocation 0 is inside its window`; `(instant, service emitted, workload emitted)` | MISSING_FUNCTIONALITY (the run-sequence markers gate emission: once per newer row, never for a stale last row) |
| `outstanding_launch_planning::an_outstanding_launch_is_owed_an_end_in_every_branch` | `a stuck Pending launch is owed no end action` (minimal input: one `Pending` row, stopped or withdrawn phase) | MISSING_FUNCTIONALITY (stop and GC branches stop only `Running` rows) |
| `outstanding_launch_planning::a_running_workload_mints_no_successor_over_an_outstanding_launch` | `a successor was minted over an outstanding launch` (`StartAllocation` ordinal 2 over a `Pending` ordinal 1; minimal `history = []`, `attempts = 0`) | MISSING_FUNCTIONALITY (`Launch::Fresh` over a `Pending` current) |
| `overdrive-control-plane` lib `action_shim::prelaunch_outcome_acceptance::outstanding_launch::intended_end_is_committed::*` (eight) | `no stop intent stands for the failed launch` | MISSING_FUNCTIONALITY (no site records its intended end) |
| `...::commit_precedes_effects::*` (eight) | `the stop intent was not written before the site's first destroying effect` (no stop-intent key was written) | MISSING_FUNCTIONALITY |
| `...::next_evaluation_ends_launch::*` (eight) | `the outstanding launch was not ended by the next evaluation` (the row stays `Pending`) | MISSING_FUNCTIONALITY |
| `...::unrecordable_intent_destroys_nothing::*` (eight) | `an effect ran although the stop intent could not be recorded` | MISSING_FUNCTIONALITY (the sites destroy first) |
| `...::a_competing_terminal_write_during_the_cleanup_stands_and_is_not_restamped` | `the competing terminal row did not stand` (the evaluation never reaches the cleanup, so the row is still `Pending`) | MISSING_FUNCTIONALITY |
| `outstanding_launch::a_stuck_launch_does_not_block_the_deletion_of_its_workload` | `lifecycle must read deleted once teardown completes` (not reached within 600 ticks) | MISSING_FUNCTIONALITY |

One correction made before commit: the run-branch "no successor" property was first authored as a GUARD; the run on metal showed HEAD mints `StartAllocation` ordinal 2 over a `Pending` current, so it is RED and the stopped and withdrawn halves are the GUARD. Four probe-kill cases first passed at HEAD because they reused one probe run sequence (the marker held them); they now arrive newer rows, as production's probe runner does, and are RED.

## J4 conformance drivers

Run on native metal (`--features integration-tests,kvm-tests`, `--lib`); `#[should_panic(expected = "State invariant failed")]` is quint-connect's own panic text for a state divergence, the divergence detail is in the second column (read with `QUINT_VERBOSE=1`).

| Test | Divergence observed | Classification |
|---|---|---|
| `restart_authority_late_pass_before_commit_ends_the_owed_stop` | `at[0].row`: spec `running`, production `t_startup` (the startup stop still writes a row) | MISSING_FUNCTIONALITY (D13 and D17: the stop arm writes no row) |
| `restart_authority_committed_probe_kill_completes_though_the_verdict_lapses` | `at[0].row`: spec `running`, production `t_startup` | MISSING_FUNCTIONALITY (same) |
| `restart_authority_conformance_ra_conf` (seed `0x64adf2d3`) | diverges on a stopped startup row, as above | MISSING_FUNCTIONALITY (same) |
| `quint_hook_ownership_failed_observer_write_is_retried_holding_the_claim` | at `StopEffects`: `sup` spec true, production false; `row` spec false, production true | MISSING_FUNCTIONALITY (D13: the arm writes the row and fires the hook) |
| `quint_hook_ownership_observer_death_with_retained_event_is_ended_by_reclamation` | same as above | MISSING_FUNCTIONALITY |
| `quint_hook_ownership_randomized_traces` (existing marker, now also covering `Retry` and `ProcessDies`) | any trace with a stop diverges at `StopEffects` | MISSING_FUNCTIONALITY |

`restart_authority_startup_stopped_row_restarts_operator_stopped_row_does_not` passed at HEAD and is a GUARD. The base driver `quint_termination_history.rs` is COMPILED-AT-ACTIVATION (its 34 tests do not compile at HEAD), so it has no RED text; its un-gated compile at HEAD fails with 14 errors that name the missing pinned API listed in test-scenarios.md J4.

## J5 CLI, wire and Draining inventory

Run on native metal with `cargo xtask metal run -- cargo nextest run -p overdrive-cli -p overdrive-core -p overdrive-control-plane --features integration-tests,kvm-tests --no-fail-fast -E '<the J5 filters>'`: 27 tests run, 27 passed (each RED test passed because its panic contained the `expected` text below; the GUARDs passed on their own assertions). A first run of the Job summary proptest failed for a defect in the test (its baseline compared the platform-line count of an empty tail against a non-empty one); it was fixed to count the header and the `stderr (last` label directly and re-run. No test failed for a setup, import or harness reason after that.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `control_text_neutralisation::the_job_failure_summary_neutralises_every_guest_text` | `the Job failure summary printed a control character` | MISSING_FUNCTIONALITY |
| `control_text_neutralisation::a_service_tail_cannot_forge_a_platform_field_line` | `a guest line forged a platform field of the Service failure block` | MISSING_FUNCTIONALITY (the inline `last-event:` and `stderr_tail:` forms print raw newlines) |
| `control_text_neutralisation::a_last_attempt_detail_cannot_start_a_new_output_line` | `a guest line forged a platform field of the Service failure block` | MISSING_FUNCTIONALITY |
| `control_text_neutralisation::the_service_failure_block_neutralises_every_guest_text` | `the Service failure block printed a control character` | MISSING_FUNCTIONALITY |
| `control_text_neutralisation::a_driver_detail_in_a_reason_cannot_start_a_new_describe_field_line` | `a driver detail forged a field line in describe` | MISSING_FUNCTIONALITY |
| `control_text_neutralisation::describe_neutralises_every_row_text` | `describe printed a control character` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_shows_the_summary_lines_and_the_history_newest_first` | `describe shows no Termination history block` | MISSING_FUNCTIONALITY (the response decodes; `terminations` is not a field of `AllocStatusResponse` and is ignored) |
| `termination_history_render::describe_prints_no_shortfall_note_when_every_entry_is_retained` | `describe shows no Termination history block` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_omits_the_restarts_line_when_restarts_is_absent` | `describe shows no Terminations line` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_marks_a_truncated_entry` | `describe shows no Termination history block` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_shows_who_stopped_an_entry_and_a_crash_during_a_stop` | `describe shows no Termination history block` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_shows_a_stop_whose_destruction_is_not_observed_and_marks_it_overdue` | `describe does not show the stop requested` | MISSING_FUNCTIONALITY |
| `termination_history_render::describe_neutralises_any_guest_text_in_the_history` | `describe shows no Termination history block` | MISSING_FUNCTIONALITY (same) |
| `overdrive-control-plane` integration `restart_history::wire::the_allocation_state_schema_no_longer_declares_draining` | `the served AllocStateWire still declares draining` | MISSING_FUNCTIONALITY (the variant exists at HEAD) |

GUARDs that passed at HEAD with no marker: `control_text_neutralisation::a_forged_platform_line_in_the_job_tail_stays_behind_the_continuation_indent`; `overdrive-core` acceptance `free_capacity_reserves_until_the_terminal_row::an_allocation_reserves_capacity_exactly_while_its_row_is_running`; `overdrive-control-plane` acceptance `svid_lifecycle_actual_scoped_to_workload::a_held_svid_stays_until_the_allocations_terminal_row_is_written`, `streaming_submit::a_job_stream_announces_a_stop_only_from_the_event_carrying_the_stoppers_claim` and `::a_service_stream_announces_a_stop_only_from_the_event_carrying_the_stoppers_claim`.

COMPILED-AT-ACTIVATION, no RED text: `pending_owner_api/termination_history_typed_render.rs` (2 tests), `restart_history/pending_owner_api/history_wire_round_trip.rs` (2 tests); they name `api::{TerminationRecordBody, ExitKindBody, StopIntentBody, StopCauseBody, TerminationHistoryBody, PlacementRefusalBody, PlacementRefusalLastBody}` and the two new `AllocStatusResponse` fields. They were written against the pinned names and are not compiled at HEAD.

## Rework for R37 to R39 and the rulings of 2027-01-01

Each test below was compiled and run on native metal (`cargo xtask metal run -- cargo nextest run ... --features integration-tests,kvm-tests`) against the scaffold of this round; the `expected` substring matched the panic the body produced. The guest-placed bodies ran in the `cgroup-default` guest. Every observed failure is MISSING_FUNCTIONALITY: the assertion that names the behaviour fires, none is an import, fixture or setup failure. One fixture failure was found and fixed before the classification was taken: the closer cases reopened a data directory whose first lifetime still held the intent-store handle (`Database already open`), and the corrupt-head boot case was first staged as unreachable; the design ruling of 2027-01-01 made it reachable and it is RH-304 and RH-305; both were test bugs, not RED.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-core` acceptance `stop_intent_pure::the_launch_disposition_lost_reason_converts_to_its_own_row_reason` | `the launch disposition lost reason converts to another reason` | MISSING_FUNCTIONALITY (the scaffold converts it to a driver error) |
| `stop_intent_pure::a_capped_end_bounds_every_string_and_flags_a_shortening` | `IntendedEnd::capped kept a string longer than the bound` | MISSING_FUNCTIONALITY (the scaffold caps nothing) |
| `overdrive-control-plane` integration `stop_intent::port::*` (13 tests) | `record wrote no key`, `the standing intent was not returned`, `commit wrote no key`, `the probe intent was not superseded`, `a probe's own commit keeps its first instant`, `the first committed intent was not returned`, `standing did not read the committed intent`, `an undecodable intent was not reported as an envelope error`, `the recorded probe intent was not withdrawn`, `a withdrawal that must refuse deleted or misnamed`, `a clear left the key standing`, `a failing store write was not reported as a store error`, `the second lost race was not a store error` | MISSING_FUNCTIONALITY (the inert adapter reads and writes nothing) |
| `overdrive-control-plane` acceptance `history_wire_spelling::the_stop_cause_is_the_word_of_the_decider_one_to_one` | `StopCauseBody does not project the decider` | MISSING_FUNCTIONALITY (the scaffold answers `operator`) |
| `history_wire_spelling::the_stop_cause_reads_the_decider_and_nothing_else` | `the stop cause does not separate two deciders` | MISSING_FUNCTIONALITY |
| `stop_intent::observable::a_stuck_stop_is_overdue_exactly_at_the_threshold_and_not_a_millisecond_before` | `no stop intent stands to time the overdue boundary from` | MISSING_FUNCTIONALITY (the class and request-time assertions and the boundary are behind it) |
| `stop_intent::observable::a_wall_clock_that_steps_back_is_not_overdue_and_never_panics_the_read` | `the alloc_status row carries no stop_pending for a committed stop` | MISSING_FUNCTIONALITY |
| `stop_intent::observable::the_arm_logs_a_completion_overdue_event_only_at_or_past_the_threshold` | `the arm emitted no stop.completion_overdue event past the threshold` | MISSING_FUNCTIONALITY (the event is not emitted; the capture installs and sees no such event) |
| `restart_history::completion::a_conflicting_head_write_leaves_the_history_exact_and_reclaims_nothing_until_it_completes` | `the completion that followed the conflict never reclaimed the finished incarnation` | MISSING_FUNCTIONALITY (the landed conflict and the empty reclamation calls hold at HEAD and are asserted first, F-3) |
| `restart_history::completion::a_failing_reclamation_is_reported_per_head_and_does_not_refuse_the_boot_or_stop_the_pass` | `the boot step did not report the head whose reclamation failed` | MISSING_FUNCTIONALITY (no boot reclaim step, no event) |
| `outstanding_launch::after_a_process_death_boots_closer_ends_the_pending_row_with_the_standing_intents_end` | `boot's closer did not write the standing intent's end` | MISSING_FUNCTIONALITY (the closer reads no intent and writes `LaunchLostWithControlPlane`) |
| `exit_join::observer_join::a_sigkill_after_only_term_was_delivered_is_a_crash_not_the_stop` | `a SIGKILL after only TERM was delivered was recorded as the stop's own end` | MISSING_FUNCTIONALITY |
| `exit_join::observer_join::a_sigkill_after_kill_was_delivered_is_the_stops_own_end` | `the end carries the stopper's claim` | MISSING_FUNCTIONALITY (the row carries no stopper's claim: the join reads no intent) |
| `overdrive-reconcilers` lib `deleting_branch_outstanding_launch_and_pacing::a_deleting_workload_ends_an_outstanding_launch` | `a stuck Pending launch is owed no end action in the Deleting branch` | MISSING_FUNCTIONALITY |
| `deleting_branch_outstanding_launch_and_pacing::a_deleting_workloads_owed_stop_is_emitted_on_the_teardown_schedule` | `a deleting workload's owed stop was re-emitted inside its backoff window` | MISSING_FUNCTIONALITY |

GUARDs that passed with no marker: `stop_intent_pure` (seven: the decider conversions, the reason conversions, the codec round trip, non-envelope bytes, `capped` within the bound), `stop_intent::port::standing_over_no_intent_is_none_and_writes_nothing`, `history_wire_spelling` (four spellings and the exit-kind round trip), `outstanding_launch::with_no_intent_boots_closer_ends_the_pending_row_as_lost_with_the_control_plane`.

COMPILED-AT-ACTIVATION, no RED text (undeclared, compile against owner API that DELIVER adds): `exit_join/pending_owner_api/reclamation_executor_surface.rs` (4 tests), `overdrive-reconcilers` `pending_owner_api/probe_kill_emission_entries.rs` (3 tests) and the replacement-stop cases of `pending_owner_api/outstanding_launch_planner.rs`.

Corrections to the earlier classification: the pending bodies that built `IntendedEnd` with a `TransitionReason` now build the typed end; the withdrawn phases were removed from the pacing and outstanding-launch planner tests; `outstanding_launch_planning::a_terminal_row_is_not_an_outstanding_launch` keeps its stopped phase only.

## Composed refusal through the production start path (RH-290 to RH-292)

Compiled and run on native metal (`cargo xtask metal run -- cargo nextest run -p overdrive-control-plane --lib --features integration-tests,kvm-tests -E 'test(placement_refusal)'`); the `expected` substring matched the panic each body produced at its first read of the handler's block. To prove the bodies beyond that first read, the block read was temporarily replaced by a synthetic answer in a scratch run (not committed): the lost-race tick returned an admission refusal, the second refusal and the delete-to-`deleted` loop completed, and the failures then moved to the count assertions, so none of the RED texts below hides a fixture error.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `action_shim::prelaunch_outcome_acceptance::placement_refusal::a_placement_that_loses_the_race_for_the_last_slot_is_counted_and_shown` | `alloc_status carries no placement_refusals block` | MISSING_FUNCTIONALITY (the handler answers no block; the shim's refusal is a log line only) |
| `placement_refusal::the_count_is_exact_across_refusals_and_shows_the_newest` | `alloc_status carries no placement_refusals block` | MISSING_FUNCTIONALITY |
| `placement_refusal::a_refused_workload_that_is_deleted_and_declared_again_starts_with_no_refusals` | `alloc_status carries no placement_refusals block` | MISSING_FUNCTIONALITY |

No production source, scaffold or API was added; the tests name none that does not exist at HEAD. The sibling tests of `prelaunch_outcome_acceptance` still pass (76 of 76 selected tests in the run).

## Probe kill and terminal contention composed through a node (RH-293 to RH-301)

Compiled and run on native metal (`cargo xtask metal run -- cargo nextest run -p overdrive-control-plane --features integration-tests,kvm-tests -E 'test(stop_intent::)'`): 34 of 34 passed in that lane (the eight RED bodies on their matched `expected` text, the GUARD, and the earlier stop-intent cases). The wider run with `erase_volumes`, which also uses the `NoPool` node the harness change touches, passed 51 of 51.

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `stop_intent::probe_cause::a_probe_kill_that_is_only_recorded_is_withdrawn_when_the_probe_recovers` | `a liveness verdict past its threshold recorded no stop intent` | MISSING_FUNCTIONALITY (the verdict ends the allocation directly; no intent is recorded) |
| `probe_cause::a_probe_kill_that_committed_before_the_probe_recovered_is_final` | `a liveness verdict past its threshold committed no stop intent` | MISSING_FUNCTIONALITY |
| `terminal_contention::a_probe_kill_that_committed_first_outranks_a_later_operator_stop` | `a liveness verdict past its threshold committed no stop intent` | MISSING_FUNCTIONALITY |
| `terminal_contention::an_operator_stop_supersedes_a_recorded_probe_kill` | `a liveness verdict past its threshold recorded no stop intent` | MISSING_FUNCTIONALITY |
| `terminal_contention::a_system_stop_supersedes_a_recorded_probe_kill` | `a liveness verdict past its threshold recorded no stop intent` | MISSING_FUNCTIONALITY |
| `terminal_contention::a_natural_crash_before_a_probe_kill_commits_is_the_exits_own_end` | `a liveness verdict past its threshold recorded no stop intent` | MISSING_FUNCTIONALITY |
| `terminal_contention::a_natural_crash_during_a_system_stop_is_the_exits_own_end` | `the Deleting teardown committed no stop intent before destroying` | MISSING_FUNCTIONALITY (the teardown's stop records nothing before destroying) |
| `terminal_contention::an_operator_stop_that_committed_first_outranks_a_later_system_stop` | `the operator's stop committed no stop intent before the deletion` | MISSING_FUNCTIONALITY |

COMPILED-AT-ACTIVATION: none. No body names an API that does not exist at HEAD; the withdrawal is observed as the key leaving the store, never as `Action::WithdrawStopIntent`.

Limit of the evidence: every RED test stops at its first read of the intent, so the assertions after it (the supersession's claim, the crash's `Failed` state, the record count, the clear) compile and are not run until DELIVER removes the marker. No production source, scaffold or API was added.


## Stop destruction, corrupt heads and unexplained exits (RH-302 to RH-313)

Each test was run on native metal (`cargo xtask metal run -- cargo nextest run ... --features integration-tests,kvm-tests`); the `expected` substring matched the panic the body produced, and the `VmDriver` node tests ran in the `cgroup-default` guest. Every failure is MISSING_FUNCTIONALITY.

| Test | Failure text observed | Classification |
|---|---|---|
| `stop_intent::kill_scope_retry::a_stop_whose_vmm_cannot_be_reaped_keeps_the_row_running_and_re_drives_the_kill_on_the_backoff` and `::a_kill_scope_that_fails_after_the_record_neither_loses_nor_duplicates_the_end` | `an operator stop committed no stop intent before destroying` | MISSING_FUNCTIONALITY (the assertions after it are not exercised at HEAD) |
| `restart_history::completion::a_corrupt_head_no_boot_step_refuses_is_reported_by_id_and_the_pass_continues` and `::a_corrupt_head_of_a_workload_with_rows_is_reported_and_then_refuses_the_boot` | `the boot step did not report the corrupt head of` | MISSING_FUNCTIONALITY (the step does not exist; the boot refusal half of the second holds at HEAD and was asserted first) |
| `exit_join::observer_join::a_kill_claim_over_a_stop_that_never_ran_is_a_crash_not_the_stop` and `::a_vmm_only_exit_without_a_terminate_is_a_crash_not_the_stop` | `the arm's stop, run after the exit, re-stamped the crash with its own claim` | MISSING_FUNCTIONALITY (at HEAD the arm writes a terminal row over the exit's; the while-parked assertion holds) |
| `::a_vmm_only_exit_after_the_hosts_terminate_with_a_clear_oom_read_is_the_stops_own_end` | `the end carries the stopper's claim` | MISSING_FUNCTIONALITY |
| `::a_vmm_only_exit_with_an_unreadable_oom_read_is_a_crash_not_the_stop` | `a VMM death with an unreadable OOM read was recorded as the stop's own end` | MISSING_FUNCTIONALITY |

GUARD that passed at HEAD with no marker: `observer_join::a_kill_claim_over_a_failed_shutdown_write_is_a_crash_not_the_stop`.

COMPILED-AT-ACTIVATION, no RED text: `exit_join/pending_owner_api/observed_exit_reader_cases.rs` (3 tests); it names `AllocStatusRow.observed_exit` and `AllocStatusRow.stop_intent`.

## Seeded `overdrive-sim` invariants (RH-314 to RH-327)

These are run by the DST binary, not by nextest, so the unit of evidence is a seed. A scenario is either **registered** (it must pass on every seed of the gate) or **undeclared** under `crates/overdrive-sim/src/invariants/pending_owner_api/termination_history/` (COMPILED-AT-ACTIVATION). The undeclared tree was compile-checked by declaring it temporarily on metal (`#[path]`), registering the four new invariants and re-pointing `TerminalContentionConverges` at the replacement: only the documented names errored (`WorkloadHead.incarnation`, `AllocStatusRow.stop_intent`, `TransitionReason::{LaunchDispositionLost, ExecutionLost}`, the exit observer's two new arguments, `TEARDOWN_BACKOFF_SCHEDULE`). To see what each scenario judges at HEAD, the five seams that name those (`stack.rs`, bottom, and the observer call) were then stubbed (constant incarnation, no intent, two placeholder reasons, the six-argument observer call, the schedule at its HEAD value) and `cargo run -p overdrive-sim --bin dst -- --only <name> --seeds N` was run on native metal. All of it was reverted.

| Scenario | Status | Failure text observed at HEAD (seams stubbed) | Classification |
|---|---|---|---|
| `teardown-trajectory-ordered` (registered) | GUARD: passes at HEAD | none: 64 seeds, twin-checked; the gate sweep of all 20 scenarios passes. With the held set forgotten in the scenario, 8 of 8 seeds fail `teardown.mints_nothing violated: workload ... acquired [...] after its delete committed; it held []` (the oracle has teeth) | not RED |
| `completion-switches-history-visibility` | COMPILED-AT-ACTIVATION | `history.records_exactly_the_ended_allocations violated at sample N: visible {}, ended rows {alloc-...}`; `history.incarnation_advances_at_completion violated at sample N: the head went Deleting/1 to Deleted/1` | MISSING_FUNCTIONALITY (no history family in the sim store; no incarnation on the head) |
| `outstanding-launch-ends` | COMPILED-AT-ACTIVATION | `launch.mints_nothing violated: allocation alloc-... (ordinal AllocationOrdinal(2)) was minted while alloc-... was still Pending` (9 of 9 seeds) | MISSING_FUNCTIONALITY (no `EndLaunch`: a `Pending` current mints a successor, the behaviour D8 removes) |
| `cleanup-re-emission-paced` | COMPILED-AT-ACTIVATION | `re_emission_is_paced violated for alloc-... (Stop branch): emission 2 went out 100ms after emission 1, inside its backoff window of 1s; stop offsets [0ns, 100ms, 200ms, ...]`, and the same on the delete branch | MISSING_FUNCTIONALITY (the owed stop is re-emitted every evaluation; the launch branch was not separately captured) |
| `probe-kill-re-emission-paced` | COMPILED-AT-ACTIVATION | `re_emission_is_paced violated for alloc-... (liveness probe kill): emission 3 went out 1s after emission 2, inside its backoff window of 2s; stop offsets [0ns, 1s, 2s, 3s, ...]` (3 of 3 seeds) | MISSING_FUNCTIONALITY (one re-emission per newer probe row; no schedule) |
| `terminal-contention-converges` (replacement), operator, system and replacement causes | COMPILED-AT-ACTIVATION | `the terminal write came from Reconciler (Executor), the design gives it to Observer` | MISSING_FUNCTIONALITY (the stop arm still writes the row, D17) |
| same, natural crash | COMPILED-AT-ACTIVATION | `0 termination records exist for the allocation, expected one` (the writer, the `Failed` end and the absence of an intent hold before it) | MISSING_FUNCTIONALITY (no history family); the rest is a GUARD half |
| same, stuck launch | COMPILED-AT-ACTIVATION | `the allocation never ended: Pending` | MISSING_FUNCTIONALITY (no `EndLaunch`) |
| same, platform reclaim | COMPILED-AT-ACTIVATION | `the intent beside the end is None, the design gives a committed one of Some(PlatformReclaimed)` | MISSING_FUNCTIONALITY (the executor commits no intent; with the `stop_intent_of` seam stubbed to `None`, the text is the seam's as much as HEAD's) |
| same, lost execution | COMPILED-AT-ACTIVATION | `the allocation never ended: Running` | MISSING_FUNCTIONALITY (a `Running` row with no surface and no claim is not a candidate at HEAD) |
| same, liveness-probe kill | COMPILED-AT-ACTIVATION | not separately captured in the sweep output (a run restricted to the cause was refused a lease by another workspace's run); at HEAD the stop arm writes the row, as for the operator stop | expected MISSING_FUNCTIONALITY, unobserved |
| `oracles::tests` (3 tests) | COMPILED-AT-ACTIVATION | pass with the schedule shimmed at its HEAD value | not RED |

Nothing in this section is RED in the `#[should_panic]` sense: the scenarios are not nextest tests. The registered invariant is the only one that runs in the gate at HEAD.

## Review round 1 (subtractive and hygiene findings)

Removed with their tests (`test-scenarios.md`, "Review round 1"): `stop_intent_store.rs` primitive cases (GUARDs), `order::two_deciders_over_one_allocation_leave_the_first_intent_standing`, `observable::a_stuck_stop_is_shown_as_requested_and_marked_overdue_past_the_threshold` (folded into the exact-threshold case), `outstanding_launch` run, stopped and backoff cases, the three hostile-class loop cases and the history example of `control_text_neutralisation` and `termination_history_render`, the gateway-application draining guard and the teardown-stage guard of `restart_history::wire`, and the liveness-kill sanity case of `probe_cause`. Re-run on metal after the change, with the same `expected` texts: every surviving test of `stop_intent`, `outstanding_launch`, `exit_join`, `restart_history` and `workload_deletion` (102 and 47 tests passed), `history_wire_spelling`, the cli `control_text_neutralisation` and `termination_history_render` cases, the reconciler pacing and planner cases, the store-local stop-intent and history cases and the core `schema_evolution` binary. The classification of `IntentKey::stopping_ids_of` in the test support made the stop-intent fault decorators inert at HEAD (the scaffold accepts nothing); no RED text changed.

`TerminationRecordEnvelope`'s fixture file (RH-61) is DELIVER-OWNED and carries no GUARD status: it stays because `dst-lint` requires a `FIXTURE_V1` constant for every envelope.

## S1 and S2 closure (2027-01-02)

Run on native metal against the scaffolds, `cargo nextest run ... --features integration-tests,kvm-tests` over the 66 executable S1 and S2 tests: 66 passed (55 RED whose `#[should_panic(expected)]` text matched, 5 GUARD, 6 VACUOUS-AT-HEAD). Classification of the tests this round added or changed:

| Test | Failure text observed (`expected` substring, matched) | Classification |
|---|---|---|
| `overdrive-core` schema_evolution `alloc_state_layout::the_archived_alloc_state_tags_are_dense_after_the_deletion_of_draining` (RH-328) | `is not dense after the deletion of Draining` | MISSING_FUNCTIONALITY (`Draining` still holds tag 2) |
| `alloc_state_layout::the_alloc_status_row_archives_its_state_with_the_dense_tag` (RH-329) | same | MISSING_FUNCTIONALITY |
| `alloc_state_layout::the_occurrence_rows_to_archives_with_the_dense_tag` (RH-330) | same | MISSING_FUNCTIONALITY |
| `alloc_state_layout::the_occurrence_rows_from_archives_with_the_dense_tag` (RH-331) | same | MISSING_FUNCTIONALITY |
| `alloc_state_layout::the_termination_records_state_archives_with_the_dense_tag` (RH-332) | same | MISSING_FUNCTIONALITY |
| `restart_history::completion::a_failing_completion_transaction_leaves_the_history_exact_and_reclaims_nothing` (RH-47) | `the completion that followed the failed transaction never reclaimed the finished incarnation's history` | MISSING_FUNCTIONALITY. The earlier version of this test asserted the head after a few ticks and failed first on `a failed completion transaction must leave the head short of Deleted`: the runtime retries a failed completion as soon as its evaluation completes, so the head read `Deleted` and the failing transaction was never observed. Both the commit and its retry are now parked |
| `action_shim::prelaunch_outcome_acceptance::placement_refusal::a_placement_that_loses_the_race_for_the_last_slot_is_counted_and_shown` (RH-290) | `alloc_status carries no placement_refusals block` | MISSING_FUNCTIONALITY (the production refusal at the cap holds at HEAD and is asserted first) |

Relabelled, not RED: RH-08, RH-11, RH-13, RH-15, RH-23 are VACUOUS-AT-HEAD (the inert scaffold makes them hold); they were counted as GUARD before this round.

### COMPILED-AT-ACTIVATION, S1 and S2

Not classified by a run of their own, because none compiles at HEAD. Each was declared in a scratch target or temporarily in its tree and checked on metal; the errors that remained are listed per file in `test-scenarios.md`, "S1 and S2 closure". Every one is a missing owner name (`AllocStatusRow.{ended_at, incarnation, stop_intent, observed_exit}`, `WorkloadHead.incarnation`, the response fields `terminations` and `placement_refusals`, the wire bodies `TerminationHistoryBody`, `TerminationRecordBody`, `StopIntentBody`, `TransitionReason::ExecutionLost`, `Invariant::CompletionSwitchesHistoryVisibility`). No test fails for a setup or import error of its own: the three defects the first checks found (a `Custom.detail` type, private helper visibility with a macro import, a driver's `AllocStatusQuery` and bool fault argument) are fixed.

