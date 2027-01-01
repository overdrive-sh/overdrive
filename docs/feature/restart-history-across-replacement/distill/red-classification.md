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
| `restart_history::completion::a_failing_reclaim_after_the_head_transaction_leaves_no_history_visible_and_the_boot_reclaims` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::completion::a_failing_completion_transaction_leaves_the_history_exact_and_reclaims_nothing` | `alloc_status carries no terminations block` | MISSING_FUNCTIONALITY |
| `restart_history::completion::the_boot_reclaims_every_head_before_it_closes_lost_launches_and_a_failing_head_does_not_refuse_it` | `the boot step did not reclaim the history of` | MISSING_FUNCTIONALITY (the boot step does not exist; an earlier run of this test failed for a wrong reason, a leaked store handle holding the redb lock across the reboot, which was a defect of the test and is fixed) |
| `restart_history::wire::the_schema_declares_the_history_bodies_and_drops_the_per_row_crash_fields` | `the served schema lacks AllocStatusResponse.terminations` | MISSING_FUNCTIONALITY |
| `restart_history::wire::served_rows_carry_no_per_row_crash_fields_and_an_unrefused_workload_shows_zero_refusals` | `a served row still carries restart_count` | MISSING_FUNCTIONALITY |

The composed tests fail at their first assertion about the history (the handler answers none). Assertions behind that first failing one (for example the post-reclaim and ordering assertions of `completion.rs`) are complete but are proven RED by the DELIVER step that makes the first assertion true, one step at a time; they are not claimed proven here.
