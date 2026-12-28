# RED classification — dst-seed-exploration (DISTILL)

Every pending test is `#[should_panic(expected = "...")]` over a complete body, so a pass in nextest means the body ran and failed for the stated reason; an unrelated panic does not satisfy the substring. Classes: `RED-real` = the body runs against today's code and its own assertion fails; `RED-scaffold` = the body fails at a `RED scaffold` panic naming the missing behaviour; `GREEN-guard` = passes today and guards a property DELIVER must keep. A test is BROKEN only if a setup, fixture or import error reaches no assertion; none is. Test names are the coordinates; contracts are in `test-scenarios.md`.

## `overdrive-sim`, default lane

| Test(s) | Class | Expected substring / fails because |
|---|---|---|
| `dst_catalogue`, `dst_sim_clock` | RED-real | "the catalogue must hold exactly the 19 timeline scenarios"; "a SimClock must start at a fixed epoch, not at the host's wall clock" |
| `dst_corpus` real-corpus walk | GREEN-guard | corpus walk has teeth once an entry exists |
| `dst_corpus` stale row op | GREEN-guard | the entry is now a cluster-scenario entry (the one scenario with a schedule file type), so the reader's unknown-op rejection is what the walk reports; the earlier body used `volume-single-writer`, which any reader rejects with "has no schedule file type yet", a vacuous pass |
| `dst_corpus` planned entry; `dst_schedule` (all but the file-error test and the ones re-pinned below); `dst_replay` (including the two spec-bounds proptests, except the ones re-pinned below); `trace.rs` composed sensitivity test (`semantic_digest is not implemented`); `dst_workflow_terminal` | RED-scaffold | `RED scaffold: Harness::plan is not implemented` (the cluster scenario only is planned now; every other scenario still panics here) |
| `dst_replay::removing_the_heal_row_from_a_persistent_partition_fails_the_liveness_check` | RED-real | "over 32 seeds the cluster scenario must plan a gossip partition" |
| `dst_replay::the_gossip_loss_and_reorder_faults_change_what_the_cluster_scenario_observes` | RED-real | "over 32 seeds the cluster scenario must plan gossip-loss" |
| `dst_schedule::a_planned_schedule_ends_in_one_heal_row_after_every_fault_row` | RED-real | "a swarm picks at least one fault class" |
| `dst_schedule::the_cluster_scenario_draws_its_gossip_delay_from_the_declared_range` | GREEN-guard | pending marker removed after the cluster planner landed |
| `dst_schedule` missing-versus-unparseable file | RED-scaffold | `RED scaffold: ScheduleFile::read is not implemented` |
| `dst_sim_hooks` | RED-scaffold | `RED scaffold: SimObservationCluster::lose_pending is not implemented`; `...::reorder_pending...`; `...::stall...`; the LWW proptest `RED scaffold: SimObservationCluster::`; `clearing_update_failures_drops_the_unconsumed_ones_and_restores_normal_updates` `RED scaffold: SimDataplane::clear_update_service_failures is not implemented` |
| `workflow_journal_write_ordering::a_failed_step_record_is_retried_in_place_and_the_body_does_not_advance` | RED-real | "the instance must stay live while its step append is retried" |
| `workflow_emit_action_at_least_once_on_failed_record::a_send_whose_action_emitted_record_fails_re_emits_on_resume` | RED-real | "must stay live while its ActionEmitted record is retried" |
| `workflow_journal_write_ordering` named-invariant and healthy-run tests | GREEN-guard | |
| `SimJournalStore` contract tests (`src/adapters/journal.rs`) | GREEN-guard | |
| `sim_dataplane_service_endpoint_ownership` | GREEN-guard | destination tests of moved checks |
| In-module unit: `trace.rs`, `shrink.rs`, `bin/quint/{mapping,render,verdict}.rs` | RED-scaffold | `RED scaffold: full_digest`, `semantic_digest`, `first_divergence`, `sensitivity`, `TraceDigest Display`, `shrink_rows`, `map_volume`, `map_gateway`, `relative_import_path`, `render_chunk`, `map_verdicts`, `probe_outcome` "is not implemented" |

## `overdrive-sim`, integration lane (layer 3)

The binary does not accept `--validate-every` yet, so any test that passes it exits 2. These five fail on that and nothing else; clap's message reaches the assertion text through the captured stderr:

| Test | Class | Expected substring |
|---|---|---|
| `dst_seeded_reproduction::one_seed_prints_one_full_digest_in_every_process_and_another_seed_prints_another` | RED-real | `unexpected argument '--validate-every'` |
| `dst_clean_clone_green::default_catalogue_is_green_within_wall_clock_budget` | RED-real | `unexpected argument '--validate-every'` |
| `dst_harness_smoke::dst_with_fixed_seed_exits_zero_and_writes_artifacts` | RED-real | `unexpected argument '--validate-every'` |
| `dst_harness_smoke::first_line_of_stdout_names_the_seed_when_random` | RED-real | `unexpected argument '--validate-every'` |
| `dst_cli::validate_every_zero_runs_a_spec_covered_scenario_without_quint` | RED-real | `unexpected argument '--validate-every'` |

| Test | Class | Expected substring |
|---|---|---|
| `dst_cli::walking_skeleton_...` | RED-real | "the result line must carry the scenario's full trace digest" |
| `dst_cli::a_sweep_prints_its_root_seed_first_...` | RED-real | "a sweep of 4 seeds must pass" |
| `dst_cli::a_budget_flag_is_clap_s_unknown_argument_error_and_no_seed_runs` | RED-real | "`--budget` must be rejected as an unknown argument" |
| `dst_cli::sad_an_unknown_or_removed_scenario_name_is_a_usage_error` | RED-real | "an unknown scenario name is a usage error" |
| `dst_cli::sad_a_replay_of_an_unreadable_or_unparseable_file_...` | RED-real | "an unreadable schedule file is a DST failure" |
| `dst_cli::a_planned_schedule_replayed_by_the_binary_...` | RED-real | "a planned schedule replays green" (`--replay` not implemented) |
| `dst_cli::sad_a_replay_that_fails_a_scenario_check_exits_one_...` | RED-real | "over 32 seeds the cluster scenario must plan a gossip partition" |
| `dst_harness_smoke` fixed-seed first line, `--only` narrowing | GREEN-guard | |

The substrings of the walking-skeleton, sweep, budget, unknown-scenario and unreadable-replay tests were set when the tests were authored; whether each is still the first failing assertion (and not the missing `--validate-every` flag) has not been re-verified individually.

## `overdrive-control-plane`, default lane

| Test(s) | Class | Expected substring |
|---|---|---|
| `workflow_terminal_publication`: failed append keeps live; retried after heal; healed instance finishes on its own; append then restart | RED-real | "the instance must stay live while its Terminal append fails"; "no row may exist before the Terminal is durable"; "the healed instance must hold exactly one Terminal without a further start"; "a reported terminal changed across the restart" |
| `workflow_terminal_publication`: healthy run, journaled terminal republished, failed row write, second instance | GREEN-guard | |
| `workflow_journal_append_retry`: step, reload and `RetryAttempted` append retried in place | RED-real | "the instance must stay live while its step append is retried"; "...while the re-drive reload fails"; "...while the RetryAttempted append is retried" |
| `workflow_journal_append_retry`: wait doubling, cap and jitter; wait restart; private randomness | RED-real | "the engine must keep re-attempting the append with no attempt limit"; "the step append must be re-attempted until it succeeds"; "the faulted run must complete with the body's output" |
| `workflow_journal_append_retry`: first-failure event; reload event; once-a-minute event | RED-real | "the first failure of the append must be logged"; "the failed reload must be logged"; "the append failure must be logged again after a minute" |
| `workflow_journal_append_retry`: unusable `Terminal` append; P8 long outage | RED-real | "no row may be published when the Terminal append is unusable"; "a retry wait must not count toward max_duration" |
| `workflow_journal_append_retry`: shutdown tests | RED-scaffold | `RED scaffold: WorkflowEngine::request_shutdown is not implemented` |
| `workflow_journal_append_retry`: deterministic failures (one per append site) | GREEN-guard | |
| `workflow_start_claims_before_loading`: claim before load; stale load | RED-real | "the instance must be claimed before its journal load begins"; "a stale load must not produce a second Terminal entry" |
| `workflow_start_claims_before_loading`: failed load, failed `Started` append | GREEN-guard | |
| `workflow_append_retry_is_idempotent` | RED-real | "the retry of a landed step append must complete the run"; "the retry of an unlanded step append must complete the run"; "the row must wait for the retry to confirm the landed Terminal"; "the instance must stay live while the confirming reload fails" |
| `workflow_body_authored_terminal_projects_failed` | GREEN-guard | destination test of a moved check |

## `overdrive-control-plane`, `integration-tests` lane

| Test(s) | Class | Expected substring |
|---|---|---|
| `journal/redb_recovery_tests.rs` (all three) | RED-scaffold | `RedbJournalStore::open_with is not implemented` |
| `quint_terminal.rs`: `failed_terminal_append_then_restart_keeps_the_terminal`, `failed_terminal_append_retried_after_heal_publishes_the_same_status`, `step_append_failure_parks_the_body_and_retries_in_place`, `duplicate_start_while_the_claim_is_held_is_a_noop` | RED-real | "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"none\", row: \"none\", live: true }" |
| `quint_terminal.rs`: `failed_terminal_append_that_committed_is_idempotent_on_retry` | RED-real | same, with `journal: \"Failed\"` |
| `quint_terminal.rs`: randomized `wt_conf` (seed `0x2a`, 12 steps) | RED-real | "workflow terminal state diverged on `row`: the model has" |
| `public_ingress_gateway_boot_shutdown.rs::shutdown_stops_the_workflow_engine_between_convergence_and_emit_drain` (layer 3, `guest = "cgroup-default"`) | RED-real | "the shutdown must stop the workflow engine in a workflow_engine stage" (run on metal: today `complete(convergence)` is followed directly by `begin(emit_drain)`) |
| `quint_terminal.rs`: `happy_path_publishes_after_durable_terminal`, `crash_between_append_and_row_write_republishes_from_journal`, `terminal_in_journal_is_never_redriven` | GREEN-guard | |

The four runs that share one substring cannot be told apart by it: they differ in the model's own state per run, and the engine produces the same wrong `row` for each today. Once DELIVER fixes the engine they diverge from each other.

## `overdrive-core`, default lane

`tests/maglev_permutation.rs::generate_distributes_slots_evenly_under_equal_weights`, `overdrive-control-plane` `tests/integration/redb_view_store.rs::bulk_load_returns_targets_in_key_order_regardless_of_write_order`: GREEN-guard destination tests of moved checks.
