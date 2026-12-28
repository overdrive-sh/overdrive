# Test scenarios — dst-seed-exploration (DISTILL)

Specification only: nothing here is parsed or executed. The executable form is Rust: `crates/overdrive-sim`, `crates/overdrive-control-plane`, and destination tests in `overdrive-core`. Contract source: `../feature-delta.md` (DESIGN) and ADRs 0390 to 0407. Tests are named by the promise they state; use the test name (not a scenario number) as the coordinate. DISCUSS has no artifacts and DEVOPS is absent (defaults used); DESIGN's wave decisions are consistent.

Conventions:

- **Lane**: `D` = default lane, `I` = `integration-tests` lane; every body is `host_pure` (no guest, no kernel state). Evidence tier is Tier 1 (in-process, logical or paused clock) unless a row says layer 3 (a subprocess of the `dst` binary).
- **Class** (full table in `red-classification.md`): `RED-real` = the body runs today and fails on its own assertion; `RED-scaffold` = the body is complete and fails at a scaffold panic naming the missing behaviour; `GREEN-guard` = passes today and guards a property DELIVER must keep.
- A pending test carries `#[should_panic(expected = "<the failing assertion or scaffold message>")]` with a complete body; DELIVER removes the marker, runs the body, and confirms the semantic RED before changing production code.
- Paths: **A** = `crates/overdrive-sim/tests/acceptance/`, **I** = `crates/overdrive-sim/tests/integration/`, **L** = `crates/overdrive-sim/src/`, **B** = `crates/overdrive-sim/src/bin/`, **CP** = `crates/overdrive-control-plane/`.
- Every test doc carries `CONTRACT_SHAPE:` (pure-function, bounded-change or unbounded-preservation).

## Walking skeleton

**A developer runs `cargo dst --seed 42` and gets the seed, a full trace digest per scenario and a summary CI can parse.** Driving port: the real `dst` binary (`CARGO_BIN_EXE_dst`) over the real `Harness`. Given a clean target directory, when the developer runs `dst --seed 42 --only sim-observation-lww-converges`, then the first stdout line is `seed: 42`, the result line carries a 64-hex full digest, `output.log` mirrors it, `summary.json` keeps `seed`, `git_sha`, `toolchain`, `invariants[]`, `failures[]`, `wall_clock_ms` with no failure fields, and the exit status is 0. Test: `I/dst_cli.rs::walking_skeleton_a_developer_runs_one_seed_and_gets_a_trace_digest_per_scenario` (RED-real). Fault stimulus: the scenario's own swarm. Layer 3, example-only.

## 1. Catalogue and clock (ADR-0390, 0392, 0393)

| Contract | Owner path | Oracle | Lane | Test (A/) | Class |
|---|---|---|---|---|---|
| the catalogue holds exactly the 19 timeline scenarios (the moved checks are not members) | `Invariant::ALL` | name set equality, no duplicates | D | dst_catalogue::the_catalogue_holds_exactly_the_nineteen_timeline_scenarios | RED-real |
| `SimClock::new` starts at a fixed epoch and reads no real time | `SimClock::new`, `Clock::unix_now` | two clocks built at different real times agree | D | dst_sim_clock::two_sim_clocks_built_at_different_real_times_read_the_same_wall_clock | RED-real |

The `.cargo/config.toml` rustflags, the known-cfg lint entry, the `compile_error!` guard, the removed `turmoil` dependency and the `cargo dst` alias have no test: the `dst` binary's compile-time `cfg(tokio_unstable)` guard and clippy's `unexpected_cfgs` enforce them (ADR-0391).

## 2. Seed streams and the schedule file (ADR-0392, ADR-0398)

Owner path: `Harness::plan` into `ScheduleFile::{write, read}`; the file is read back as TOML (the pinned persisted format). Lane D, Tier 1, file `A/dst_schedule.rs`. All RED-scaffold at `Harness::plan` unless noted.

| Contract | Oracle | Test |
|---|---|---|
| planning is a pure function of seed and scenario | two plans write byte-equal files, every scenario x 2 seeds | planning_is_a_pure_function_of_the_seed_and_the_scenario |
| two scenarios never share a stream | the draws pairwise distinct across scenarios | two_scenarios_never_share_a_draw_stream |
| draws follow the root seed | distinct `entropy_seed` per seed | each_scenario_draws_different_values_under_different_seeds |
| a plan names scenario, per-seed `RootSeed` and every draw as decimal strings; `gossip_delay_ms` only for the cluster scenario; `journal_landing_seed` only for the landing scenarios | key presence and type | a_planned_schedule_names_its_scenario_seed_and_every_run_time_draw |
| gossip delay drawn from 10..=100 ms, below the heal offset | many seeds | the_cluster_scenario_draws_its_gossip_delay_from_the_declared_range |
| the fault phase ends in exactly one last `heal` row; rows sorted; at least one fault row | row structure per scenario | a_planned_schedule_ends_in_one_heal_row_after_every_fault_row |
| write, read, write reproduces the file (proptest) | byte equality | a_schedule_file_round_trips_for_any_seed_and_scenario |
| a malformed schedule is a `Parse` error carrying its path (table of the rows `ScheduleFile` itself owns) | `read` errs; each row first proves the unmodified plan parses | a_malformed_schedule_is_a_parse_error_that_names_its_path |
| an absent file (`Io`) and an unparseable file (`Parse`) are distinct and carry the path (RED-scaffold at `ScheduleFile::read`) | variants | a_missing_file_and_an_unparseable_file_are_distinct_errors_that_name_the_path |
| writing to a directory path is `Io` carrying the path; nothing written | variant and path | writing_to_a_path_that_is_a_directory_is_an_io_error_carrying_the_path |
| every `fault-` op belongs to exactly one `FaultClass` (exhaustive match in the test); every class is drawn by some scenario | seeds x scenarios until every class is seen | every_fault_class_is_declared_by_some_scenario_and_every_fault_op_belongs_to_one_class |
| the workload ops the design names appear in their scenarios | seeds | the_workload_ops_the_design_names_appear_in_their_scenarios |

Corpus (`A/dst_corpus.rs`, lane D, `ScheduleFile::read` through the walk): `every_corpus_entry_replays_green_and_belongs_to_a_catalogue_scenario` (GREEN-guard over the real corpus; the scenario named in each report must equal its directory); RED-scaffold: `an_entry_with_a_row_op_that_no_longer_exists_is_rejected_with_its_path` (`ScheduleFile::read`) and `a_planned_entry_in_its_scenarios_directory_replays_green` (`Harness::plan`).

## 3. Replay, determinism, sensitivity, heal, spec planners (ADR-0390, 0391, 0394, 0396, 0401)

File `A/dst_replay.rs`, lane D, all RED-scaffold at `Harness::plan`. Owner path: `Harness::plan` then `Harness::replay` over the real owners with `Sim*` ports; one paused runtime per call. The across-seed distinct-digest gate (sensitivity) lives in the sweep (`distinct_traces` in `summary.json`), not in an acceptance cohort.

| Contract | Fault | Oracle | Test |
|---|---|---|---|
| for every scenario (`Invariant::ALL`) and each of 8 fixed seeds: plan once, replay from the planned run and from its written file; `Pass`; equal full digests; equal semantic digests; full differs from semantic; semantic differs from the empty digest | the swarm | verdict and digests | every_scenario_replays_green_and_deterministically_with_a_seed_shaped_trace |
| heal and liveness have teeth: without the `heal` row a persistent partition fails liveness | gossip partition | verdict with and without the row | removing_the_heal_row_from_a_persistent_partition_fails_the_liveness_check |
| gossip loss and reorder bite (proxy: the semantic digest changes when the row is removed; trace events are not observable, see upstream-issues) | loss, reorder | digest | the_gossip_loss_and_reorder_faults_change_what_the_cluster_scenario_observes |
| liveness holds after a wall-clock step back | `fault-wall-clock-step-back` | verdict | liveness_holds_after_a_wall_clock_step_back |
| a spec-covered plan has a `spec_trace` exactly when every row is on spec | attack, create-failure rows | `spec_trace.is_none()` against rows | a_spec_covered_plan_yields_a_spec_trace_exactly_when_every_row_is_on_spec |
| a shrunk schedule that loses its off-spec rows is validated again | removed rows | `spec_trace` before and after | a_shrunk_schedule_that_loses_its_off_spec_rows_is_validated_again |
| the gateway planner stays within the spec instance (`MAXR` 3 Route declares, `MAXG` 4 generations, `MAXC` 2 retained connections); a fresh gateway plan is validated (obligation 13d) | `SpecTrace::GatewayApplication` effects and status reads, any seed (proptest, 64 cases) | counts over the trace | the_gateway_planner_stays_within_the_specs_route_generation_and_connection_bounds |
| the volume planners respect the spec guards: a fresh on-spec plan is never dropped; launches begin in mint order (`WlStart` ordering guard); a reclaimed orphan survived a restart un-killed (`Reclaim` guard); the apply-time `WlStart` terminal-predecessor guard is the re-check whose violation yields `None` (obligation 13d) | `SpecTrace::NodeVolume` effects, any seed over the three volume scenarios (proptest, 64 cases) | rows against trace | the_volume_planners_respect_the_specs_launch_and_reclaim_guards |

Cross-process (layer 3, lane I, `I/dst_seeded_reproduction.rs`, ADR-0402): `one_seed_prints_one_full_digest_in_every_process_and_another_seed_prints_another` runs every scenario of `Invariant::ALL` at seed 42, seed 42 again (equal digest) and seed 43 (different digest), with `--validate-every 0`. RED today because the binary does not accept `--validate-every`.

## 4. Pure internals (crate-private, in-module, lane D, Tier 1, no I/O, all RED-scaffold at the named function)

| Module | Tests |
|---|---|
| L/trace.rs (`first_divergence`) | identical_traces_have_no_divergence; a_differing_event_is_reported_with_its_index_and_both_events; a_trace_that_stops_early_diverges_where_it_stops |
| L/trace.rs (`full_digest`, `semantic_digest`) | the_full_digest_of_a_fixed_trace_is_the_pinned_golden (64-hex over `at_ns_le8 ‖ len_le4 ‖ label ‖ len_le4 ‖ detail`); event_times_move_the_full_digest_but_not_the_semantic_digest; driver_events_do_not_enter_the_semantic_digest; the_semantic_digest_depends_on_order_label_detail_and_the_final_state; a_scenario_whose_rows_move_but_whose_events_do_not_fails_the_sensitivity_gate (obligation 2: 32 distinct full digests, one semantic digest, gate verdict `Insensitive`; with a seed-dependent detail `Sensitive`) |
| L/trace.rs (`sensitivity`, `TraceDigest`) | one_distinct_digest_over_thirty_two_seeds_is_insensitive; two_distinct_digests_over_thirty_two_seeds_is_sensitive; fewer_than_thirty_two_seeds_is_not_evaluated; a_trace_digest_prints_as_sixty_four_lowercase_hex_characters_and_parses_back |
| L/shrink.rs | a_schedule_no_row_can_be_removed_from_is_returned_unchanged; shrinking_returns_exactly_the_needed_rows_in_schedule_order (proptest; the heal row is never removed) |
| B/quint/mapping.rs, render.rs, verdict.rs | volume and gateway trace mapping to the reference table; imports, run chaining and instance restatement; verdicts, rejections, tool errors and the startup probe, over recorded real `quint test` outputs (`tests/fixtures/quint/`). No test spawns `quint`. |

The shapes of these internals are the crafter's; the tests pin behaviour only.

## 5. Sim hook contracts (ADR-0394, ADR-0395)

File `A/dst_sim_hooks.rs`, lane D, Tier 1 on a logical clock. One test per hook contract; all RED-scaffold at the hook named. `clear_update_service_failures` has its own hook-contract test (ruling 2026-12-09); heal-phase liveness in the scenarios covers the other clearing hooks, so they have no tests of their own.

| Contract | Test |
|---|---|
| `lose_pending` withholds the oldest on the named link only; time does not undo it; `heal_all` re-offers in original order; asking for more than is pending withholds all pending | losing_pending_deliveries_withholds_the_oldest_on_the_named_link_until_heal_all |
| `clear_update_service_failures` drops the unconsumed queued update failures; the consumed one left the map unchanged; the next `update_service` applies; scripting still works afterwards | clearing_update_failures_drops_the_unconsumed_ones_and_restores_normal_updates |
| `reorder_pending` reverses the window on the named link only; a window of one and an empty link change nothing | reordering_pending_deliveries_reverses_the_window_on_the_named_link_only |
| a stalled node applies and emits nothing, keeps local writes, flushes in order on `unstall` | a_stalled_node_applies_and_emits_nothing_but_keeps_its_local_writes |
| after `heal_all` and a drain every peer holds the LWW merge of every write, for any fault sequence (proptest) | after_heal_all_and_a_drain_every_peer_holds_the_last_write_wins_merge_of_every_write |

"Identical behaviour when unused" is guarded by the existing `sim_observation_gossip*.rs` and `sim_observation_lww_converges.rs` tests, which must stay green.

## 6. The `dst` command surface and artifacts (ADR-0397)

Files `I/dst_cli.rs`, `I/dst_harness_smoke.rs`, `I/dst_clean_clone_green.rs`, lane I, layer 3, example-only; own `CARGO_TARGET_DIR` per run. Flag parsing as such (clap) is not tested beyond the examples below.

| Contract | Oracle | Test | Class |
|---|---|---|---|
| walking skeleton (above) | stdout, `output.log`, `summary.json`, exit 0 | dst_cli::walking_skeleton_a_developer_runs_one_seed_and_gets_a_trace_digest_per_scenario | RED-real |
| `--seeds N` prints `sweep root seed: R` first, runs N seeds, names the seed on every result line, writes `sweep_root_seed`, `seeds_run`, `scenarios[].distinct_traces` | stdout and summary | dst_cli::a_sweep_prints_its_root_seed_first_and_reports_the_traces_it_saw | RED-real |
| `--budget` does not exist: clap rejects it as an unknown argument and no seed runs | exit 2, no seed run | dst_cli::a_budget_flag_is_clap_s_unknown_argument_error_and_no_seed_runs | RED-real |
| an unknown or removed scenario name is a usage error: exit 2, no seed line | exit and stderr | dst_cli::sad_an_unknown_or_removed_scenario_name_is_a_usage_error | RED-real |
| `--validate-every 0` runs a spec-covered scenario with no `quint` available | exit 0, digest, no `quint` field | dst_cli::validate_every_zero_runs_a_spec_covered_scenario_without_quint | RED-real (flag missing) |
| a replay of an unreadable or unparseable file is a DST failure: exit 1, `schedule-file` failure, reproduce line | exit, stderr, summary | dst_cli::sad_a_replay_of_an_unreadable_or_unparseable_file_exits_one_and_records_a_schedule_file_failure | RED-real |
| a replay that fails a scenario check (cluster schedule with a partition and the `heal` row removed) is exit 1, with the failure block on stderr, top-level `seed`, `invariant`, `failing_invariant`, `tick`, `host`, `cause`, `reproduce` kept, and a `failures[]` record `kind`/`seed`/`invariant`/`reproduce` (obligations 10 and 12, red run) | exit, stderr, summary | dst_cli::sad_a_replay_that_fails_a_scenario_check_exits_one_and_keeps_the_summary_fields_ci_parses | RED-scaffold |
| a plan written by the library and replayed by the binary prints the seed run's digest | digest equality | dst_cli::a_planned_schedule_replayed_by_the_binary_prints_the_digest_of_the_seed_run | RED-scaffold |
| the default catalogue is green within the wall-clock budget | exit 0, summary | dst_clean_clone_green::default_catalogue_is_green_within_wall_clock_budget | RED-real (flag missing) |
| a fixed seed exits 0 and writes the artifacts | exit, `output.log`, `summary.json` | dst_harness_smoke::dst_with_fixed_seed_exits_zero_and_writes_artifacts | RED-real (flag missing) |
| a random seed is named on the first stdout line | stdout | dst_harness_smoke::first_line_of_stdout_names_the_seed_when_random | RED-real (flag missing) |

Other `dst_harness_smoke` tests (fixed-seed first line, `--only` narrowing) are GREEN-guards. Exit 1 for the failure kinds that need a failing scenario (`invariant`, `twin-mismatch`, `insensitive`, the Quint kinds) has no subprocess test; the Quint kinds are covered by the pure verdict tests.

## 7. The static checks that move (ADR-0393)

Rule: coverage by name in the owning crate means deletion alone; real content with no equivalent gets a default-lane destination test in the same change; vacuous checks with no coverage were deleted outright (ruling 2026-12-09). Paths relative to `crates/`.

| Check | Disposition and named coverage |
|---|---|
| single-leader, at-least-one-reconciler-registered, desired-replica-count-converges, no-double-scheduling | deleted outright, no test |
| intent-never-crosses-into-observation | `overdrive-core/tests/compile_fail.rs::compile_fail_cases` |
| snapshot-roundtrip-bit-identical | `overdrive-store-local/tests/acceptance/snapshot_roundtrip.rs::snapshot_roundtrip_is_byte_identical_across_local_store_instances`; proptest is gated |
| entropy-determinism-under-reseed | `overdrive-sim/tests/acceptance/sim_adapters_deterministic.rs::sim_entropy_u64_is_deterministic_under_fixed_seed` |
| duplicate-evaluations-collapse, broker-drain-order-is-deterministic | `overdrive-control-plane/tests/acceptance/eval_broker_collapse.rs` |
| reconciler-is-pure | `overdrive-sim/tests/acceptance/reconciler_is_pure_with_workload_lifecycle.rs` |
| dispatch-routing-is-name-restricted | `overdrive-control-plane/tests/acceptance/runtime_convergence_loop.rs::eval_dispatch_runs_only_the_named_reconciler` (gated) |
| intent-store-returns-caller-bytes | `overdrive-store-local/tests/acceptance/local_store_basic_ops.rs::a_value_written_can_be_read_back` |
| job-scheduled-after-submission | gated `overdrive-control-plane/tests/integration/workload_lifecycle/submit_to_running.rs` |
| view-store-roundtrip-is-lossless | `overdrive-sim/tests/acceptance/sim_view_store.rs`; gated redb roundtrip |
| bulk-load-is-deterministic | **destination test**: `overdrive-control-plane/tests/integration/redb_view_store.rs::bulk_load_returns_targets_in_key_order_regardless_of_write_order` (GREEN-guard) |
| backend-set-swap-atomic | Tier 3 `overdrive-dataplane/tests/integration/atomic_swap.rs` |
| maglev-distribution-even | **destination test**: `overdrive-core/tests/maglev_permutation.rs::generate_distributes_slots_evenly_under_equal_weights` (GREEN-guard) |
| maglev-deterministic | `overdrive-core/tests/maglev_permutation.rs::generate_is_deterministic` |
| reverse-nat-lockstep | `overdrive-sim/tests/sim_dataplane_reverse_nat_per_proto.rs`; **destination test** `sim_dataplane_service_endpoint_ownership.rs::shrinking_a_service_by_one_backend_purges_exactly_its_key_and_restoring_it_brings_it_back` |
| sanity-checks-fire-before-service-map | Tier 2/3 `overdrive-bpf/tests/integration/sanity_prologue_drops.rs` |
| hydrator-idempotent-steady-state, supervised-vm-survives-every-tick, vm-reclamation-idempotent-steady-state | folded into their scenarios; no test of their own |
| workflow-terminal-status-projection | **destination test**: `overdrive-control-plane/tests/acceptance/workflow_body_authored_terminal_projects_failed.rs` (GREEN-guard) |
| workflow-step-terminal-short-circuits | `overdrive-control-plane/tests/acceptance/workflow_step_terminal_short_circuits.rs` |
| ending-in-flight-is-never-reclaimed | `overdrive-core/tests/acceptance/vm_reclamation_plan_purity.rs` decision-table row |
| service-backend-keys-are-disjoint | **destination test**: `overdrive-sim/tests/sim_dataplane_service_endpoint_ownership.rs::a_service_naming_an_endpoint_another_service_owns_is_refused_and_changes_nothing` (GREEN-guard) |

Existing tests that name a removed evaluator are deleted or rewritten with it in DELIVER: `invariant_evaluators.rs`, `invariant_roundtrip.rs`, `acceptance/reconciler_invariants_pass.rs`, `sim_dataplane_reverse_nat_per_proto.rs::reverse_nat_lockstep_passes_under_per_proto_fan_out`, `harness_determinism.rs` (uses `Harness::run(u64)`).

## 8. Per-scenario fault classes: owner promise and oracle (design rule R6)

A class with no written owner promise got no oracle and was dropped from its scenario; dropped cells are not listed. Common to the scan reconcilers (#26, #28, #29, #36): the read-failure hooks fail `alloc_status_rows()` and the service-row reads only; a hydrate error ends the tick with no View write and the next resync pass retries it, so each evaluator treats a hydrate error as a skipped tick and reads its own oracle through a non-faulted path (`alloc_status_snapshot`).

| Scenario | Class | Owner promise | Oracle after fault and heal |
|---|---|---|---|
| #4 sim-observation-lww-converges | gossip partition, loss, reorder, stall | queued deliveries survive a partition and deliver after repair; loss is withheld until heal, never permanent (ADR-0395) | after `heal_all` and a drain, `check_lww_convergence` and every peer holds the LWW winner of every write |
| #5, #30, #31, #33, #35 workflow scenarios | journal fsync failure | retryable append failures are retried in place; the body never sees them (ADR-0404); effects at-least-once, exactly-once only for recorded steps | no phantom entry; no infrastructure terminal ever journaled or published; after heal the run reaches the terminal the fault-free run reaches |
| #5, #31, #33, #35 | observation write failure | a failed terminal row write is logged and non-fatal; a re-`start` on a journal holding `Terminal` republishes it | after heal and one re-`start` the row equals the journal `Terminal`; exactly one `Terminal` entry |
| #18 | view-store fsync failure | a failed `write_through_bytes` persists nothing | `bulk_load` returns the last successful view; after heal the next write succeeds |
| #24 | dataplane update failure | a failed update leaves the map unchanged; the hydrator reads `actual` back from the programmed fingerprint | after the scripted failures drain the programmed fingerprint equals the desired set and the next tick emits no action |
| #26 | driver exit; observation write failure | every consumed exit event yields an observation row, a degraded event, or a structured error log; retryable write kinds back off 50/100/200 ms, four attempts | the (a)/(b)/(c) disjunction holds; retryable count <= 3 gives (a), else (b) |
| #26, #27 | clock wall-step-back | LWW order is the logical counter; skew cannot invert ordering | rows and events unchanged by the step |
| #27, #28, #29 | driver stop failure | a non-`NotFound` stop error returns before any terminal write; the reconciler re-emits Stop while the row is `Running` | no terminal row while failing; after heal a re-dispatch converges |
| #28, #29, #36 | observation read failure | hydrate-skip rule | invariants hold on every tick; convergence after heal |
| #29 | driver start rejection; clock wall-step-back | a rejection becomes a `Failed` row restarted after 1 s; the backoff deadline is recomputed from `last_failure_seen_at` | a fresh allocation reaches `Running`, later by at most the step |
| #36 | observation write failure; clock wall-step-back | audit-before-hold; a failed issue backs off 1 s; near-expiry is `not_after <= now + 1800 s` | every held SVID has an audit row and `not_after > unix_now`; every Running allocation held after heal; `max_back` below 1800 s |
| #39 | vm-host fault | `kill_scope` idempotent, a failure leaves the host unchanged; `discard_artifacts` total; a failed `observe` is a hydrate error | the supervised non-terminal VM is never reclaimed at any fault point; after heal nothing terminal or unsupervised is attributable to a host surface |
| #42, #43 | gateway fault | a failed candidate is never promoted; a stale completion never promotes; shutdown returns a typed report (`is_clean()` false under a cleanup fault) | Current never replaced by a failed candidate; listener unbound, nothing Staged or Current after shutdown |
| #44, #45, #46 | vmm, volume-backing fault | a lost claim race or create failure is an ordinary start failure charged to the restart budget; `ensure` idempotent | #44 at most one VMM and no launch while the claim is held; #45 one volume, one device; #46 no claim-held start failure inside the 30 s bound |

Hazard for DELIVER in #44 to #46: `RecordingVmm::create` holds the claim before `inner.create` and never releases it on `Err`, so `inject_create_failure` leaves a held claim with no process and #46 would report a false violation. Fix the recording double before arming the class.

## 9. DISTILL-declared values

| Value | Declared | Reason |
|---|---|---|
| `GOSSIP_DELAY_MS` (cluster scenario) | inclusive 10..=100 ms | above the 10 ms the harness builds today, below the `heal` offset so deliveries land before the heal |
| liveness bound per scenario | provisional: #4 one `advance` past the delay after `heal_all`; #24 F+1 ticks at 1 s; #28 3 ticks; #33 and #35 the retry budget plus one re-`start`; #42 30 s; #43 5 s; #44 to #46 30 s | numeric values for scenarios whose world does not exist yet are confirmed by the DELIVER reviewer against the owning constants |
| `max_back` per scenario | whole seconds in 1..=`max_back`, smaller than every wall-clock duration liveness needs (SVID validity 3600 s and its 1800 s threshold) | #35's 1 ms `max_duration` forces a rule decision |
| journal-retry clock | 1 s doubling to 60 s, jitter in [w/2, w], first error event then once per 60 s of clock time per instance (ADR-0404) | tests step the injected clock in bounded 1 s steps past 130 s |

## 10. Workflow journal retry and terminal publication (ADR-0403 to ADR-0407)

Contract: a reported workflow terminal never changes; the row is written only from a `Terminal` already durable in the journal (P1 to P4); a retryable journal failure (`JournalStoreError::Io`) on any append or on a re-drive reload is retried in place with the claim held, never reaching the body and never producing an infrastructure-derived terminal status; deterministic errors (`Encode`, `Decode`, `Unusable`) are terminal. Owner path: `WorkflowEngine::start` over a scripted `JournalStore` double wrapping `SimJournalStore` (per-attempt: lands, fails unlanded, fails landed, `Unusable`), `SimObservationStore`, `SimClock`; the redb adapter through `RedbJournalStore::open_with`. Faults are driven through the journal port, never by seeding the disputed state. Evidence tier: Tier 1 (logical clock) unless the row says otherwise. Oracle universe (CONTRACT_SHAPE bounded-change): the instance's journal, the correlation's row, the live claim, the body entry count, the captured `tracing` events (fields `workflow_id`, `entry_kind`, `attempt`, `error`).

Pending form: `#[should_panic(expected = ...)]` on a complete body; the substring is the assertion that fails against HEAD (`red-classification.md`). File abbreviations: **PUB** = CP/tests/acceptance/workflow_terminal_publication.rs, **RETRY** = workflow_journal_append_retry.rs, **CLAIM** = workflow_start_claims_before_loading.rs, **IDEM** = workflow_append_retry_is_idempotent.rs, **DST** = A/dst_workflow_terminal.rs, **REDB** = CP/src/journal/redb_recovery_tests.rs, **QC** = CP/src/workflow_runtime/quint_terminal.rs.

### Publication (ADR-0403, P1 to P4; PUB)

| Contract | Fault stimulus | Test | Class |
|---|---|---|---|
| a healthy run publishes the row from the one durable `Terminal`; claim released after | none | a_healthy_run_publishes_the_row_from_the_one_durable_terminal | GREEN-guard |
| a failed `Terminal` append keeps the instance live, writes no row, does not re-drive the body | journal failure armed before first drive | a_failed_terminal_append_keeps_the_instance_live_and_publishes_no_row | RED-real |
| after heal the retry appends the SAME decided status, then publishes | fault cleared, clock past the retry interval | a_failed_terminal_append_retried_after_the_heal_publishes_the_status_it_decided | RED-real |
| after heal, with no further `start`, the instance leaves the live set, the journal holds one `Terminal`, and the row equals it (ADR-0404 P4) | fault cleared, clock advanced | a_healed_instance_finishes_on_its_own_without_a_further_start | RED-real |
| failed append, process death, heal, one more `start`: the statuses ever published hold one value | drop the engine (fresh row store) | a_failed_terminal_append_then_a_restart_never_changes_the_reported_terminal | RED-real |
| a journaled `Terminal` is republished; body never re-driven; no second `Terminal`; no claim | restart over a journaled terminal | a_journaled_terminal_is_republished_and_the_body_is_never_redriven | GREEN-guard |
| a failed row write after a durable `Terminal` releases the claim; the next `start` republishes | one queued observation write failure | a_failed_row_write_after_a_durable_terminal_releases_the_claim_and_the_next_start_republishes | GREEN-guard |
| a second instance keeps its row and journal through the first one's append failure | failure armed while instance 1 drives | a_second_instance_keeps_its_row_and_journal_through_the_first_ones_append_failure | GREEN-guard |

### Retry in place (ADR-0404; RETRY)

| Contract | Fault stimulus | Test | Class |
|---|---|---|---|
| a failed ctx-op append parks the body and is retried in place; no infrastructure terminal | step append `Io` | a_failed_step_append_parks_the_body_and_is_retried_in_place_without_an_infrastructure_terminal | RED-real |
| a failed re-drive reload (a read) is retried in place and decides no status | reload `Io` | a_failed_re_drive_reload_is_retried_in_place_and_decides_no_status | RED-real |
| a failed `RetryAttempted` append is retried in place and the re-drive goes ahead; the retry consumes no `max_attempts` (the P8 test asserts it) | `RetryAttempted` append `Io` | a_failed_retry_attempt_record_is_retried_in_place_and_the_re_drive_goes_ahead | RED-real |
| wait doubles from 1 s, capped at 60 s, no attempt limit; each wait is jittered inside its window and the gaps spread across draws (a constant w/2 or constant full-window wait fails) | persistent fault, clock stepped over many attempts | the_retry_wait_doubles_is_capped_and_is_jittered_within_its_window | RED-real |
| the wait restarts at 1 s for the next append | two faulted appends | the_retry_wait_starts_again_at_one_second_for_the_next_append | RED-real |
| retries never change the randomness the body sees (retry stream is private) | faulted vs fault-free run | retries_never_change_the_randomness_the_body_sees | RED-real |
| first failure logged as `workflow.journal.retry_failed` with `workflow_id`, `entry_kind`, `attempt` 1, `error` | first `Io` | the_first_append_failure_is_logged_with_the_pinned_structured_fields | RED-real |
| a failed reload is logged with `entry_kind = "reload"`, `attempt` 1, `error` | reload `Io` | a_failed_re_drive_reload_is_logged_with_the_reload_entry_kind | RED-real |
| the event is rate-limited to once per 60 s of clock time per instance | persistent fault, clock past 60 s | the_append_failure_event_is_rate_limited_to_once_a_minute_per_instance | RED-real |
| deterministic failures end `Failed { Explicit }`, no retry, one test per append site: ctx-op append, `RetryAttempted` append, reload | `Encode`/`Decode`/`Unusable` | a_deterministic_step_append_failure_..., a_deterministic_retry_attempt_record_failure_..., a_deterministic_re_drive_reload_failure_... | GREEN-guard x3 |
| an unusable `Terminal` append ends the retry with one error event; nothing published; claim released | `Unusable` on `Terminal` append | an_unusable_terminal_append_ends_the_retry_with_the_error_event_and_publishes_nothing | RED-real |
| `request_shutdown` ends every waiting instance at its next sleep boundary: no `Terminal`, no row, claim released, journal unchanged | shutdown during a retry wait | request_shutdown_ends_a_waiting_instance_without_a_terminal_a_row_or_a_claim | RED-scaffold |
| `request_shutdown` leaves an instance that is not waiting alone | shutdown with a healthy instance | request_shutdown_leaves_an_instance_that_is_not_waiting_in_a_retry_alone | RED-scaffold |
| P8: the retry wait is excluded from `max_duration`; the retry consumes no `max_attempts` or `RunRetryPolicy` budget | long outage between attempts | a_long_journal_outage_between_attempts_does_not_exhaust_the_step_budget | RED-real |

The signal-notification append is the same class as the ctx-op append and is not covered separately. The P7 composition-root ordering (`ServerHandle::shutdown` calls `request_shutdown` after `convergence` and before `emit_drain`) is observed through the pinned `workflow_engine` stage events (feature-delta P7); its composition-root test is still to be authored.

### Claim before load (ADR-0405; CLAIM)

| Contract | Fault stimulus | Test | Class |
|---|---|---|---|
| `start` claims the instance before it loads the journal | a load held mid-flight | start_claims_the_instance_before_it_loads_the_journal | RED-real |
| a second `start` during a stale load cannot append a second `Terminal` | held load, concurrent start | a_second_start_during_a_stale_load_cannot_append_a_second_terminal | RED-real |
| a failed load in `start` returns the error and releases the claim | load `Io` | a_failed_journal_load_in_start_returns_the_error_and_releases_the_claim | GREEN-guard |
| a failed `Started` append returns the error and releases the claim | `Started` append `Io` | a_failed_started_append_returns_the_error_and_releases_the_claim | GREEN-guard |

The one-drive guarantee for concurrent starts of one instance is covered by the existing `workflow_engine_concurrent_start_guard.rs`.

### Idempotent retry (ADR-0407; IDEM)

| Contract | Fault stimulus | Test | Class |
|---|---|---|---|
| a step append that failed but landed is success on retry: exactly one entry | fails-landed | a_failed_step_append_that_landed_is_success_on_retry_with_exactly_one_entry | RED-real |
| a step append that failed unlanded is appended once on retry | fails-unlanded | a_failed_step_append_that_did_not_land_is_appended_once_on_retry | RED-real |
| a landed `Terminal` is confirmed by the reload, never appended twice, and the row waits for it | fails-landed on `Terminal` | a_failed_terminal_append_that_landed_is_confirmed_by_reload_and_never_appended_twice | RED-real |
| the confirming reload is itself retried | reload `Io` after fails-landed | the_reload_that_confirms_a_landed_terminal_is_itself_retried | RED-real |

### Redb adapter recovery (ADR-0406; REDB)

Lane `I`, all RED-scaffold at `RedbJournalStore::open_with is not implemented`. Faults are injected through a `redb::StorageBackend` factory at the Write, SyncData and Read calls.

| Contract | Test |
|---|---|
| a failed storage call returns retryable `Io`; the next call succeeds and every earlier entry survives (database dropped and reopened lazily) | a_failed_storage_call_returns_a_retryable_io_error_and_the_next_call_succeeds |
| a persistent fault fails every call with `Io` until the disk heals, with no database-already-open conflict; after heal `load_journal().len()` holds the committed entries (a failed `sync_data` commit may have landed, so a bounded surplus is allowed) | a_persistent_fault_fails_every_call_with_io_until_the_disk_heals |
| a file that is not a redb file is `Unusable`, not retried | a_file_that_is_not_a_redb_file_is_refused_as_unusable_and_not_retried |

### `SimJournalStore` semantics (`L/adapters/journal.rs`, lane D, GREEN-guard)

`JournalStoreError { Encode, Decode, Unusable, Io }`; while the fault is armed `append` and `load_journal` return retryable `Io`; with `with_landing(seed)` (a `ChaCha8Rng` draw) each failing append lands or not; a landed entry is invisible while armed and present after the clear; `probe` refuses while armed; a failing append that did not land leaves nothing and the next append takes step zero. Tests: round trip (proptest), unknown instance, contiguous steps, fsync failure persists nothing, probe clean and under failure, armed read returns `Io`, landed entry invisible while armed, unlanded append takes step zero, probe sentinel id.

### DST oracle (DST; lane D)

The executable oracle is the real DST surface: the workflow scenarios (#33, #35) plan a restart after a journal fault and a landing seed, and DELIVER lifts the terminal-stability checks into their evaluators. The control-plane tests above specify the same promises through `WorkflowEngine::start`.

| Contract | Test | Class |
|---|---|---|
| the workflow scenarios plan a restart after a journal fault in some seeds | the_workflow_scenarios_plan_a_restart_after_a_journal_fault_in_some_seeds | RED-scaffold (`Harness::plan`) |
| planned landing seeds exercise both outcomes of a failing append | the_planned_landing_seeds_of_a_sweep_exercise_both_outcomes_of_a_failing_append | RED-scaffold (`Harness::plan`) |
| a planned fault-then-restart schedule replays with a stable terminal | a_planned_failed_append_then_restart_schedule_replays_with_a_stable_terminal | RED-scaffold (`Harness::plan`) |

The held-load interleaving cannot be driven through the sim; CLAIM is the only place it is driven.

### Workflow engine shutdown stage (P7; layer 3; `integration-tests` lane)

| Contract | Test | Class |
|---|---|---|
| `ServerHandle::shutdown` stops the workflow engine in its own `workflow_engine` stage, after `convergence` completes and before `emit_drain` begins, on every shutdown | `public_ingress_gateway_boot_shutdown.rs::shutdown_stops_the_workflow_engine_between_convergence_and_emit_drain` | RED-real |

Given a node booted in process through `run_server` with the default configuration; When the operator shuts the node down gracefully; Then the `serve.shutdown.*` stage events, restricted to `convergence`, `workflow_engine` and `emit_drain`, read `complete(convergence)`, `begin(workflow_engine)`, `complete(workflow_engine)`, `begin(emit_drain)`, `complete(emit_drain)`. Contract shape: bounded-change. Driving port: `run_server` and `ServerHandle::shutdown`; the oracle is the tracing events named by P7, captured with the file's existing `EventCollector`. Placement: `#[overdrive_test(guest = "cgroup-default")]` with `#[serial(cgroup)]`, as its neighbours. Pending marker: `#[should_panic(expected = "the shutdown must stop the workflow engine in a workflow_engine stage")]` over the complete body; DELIVER removes it when the events are emitted.

### Quint conformance (`specs/quint/workflow-terminal/`, main `wt_conf`; QC; lane `I`)

Eight named runs pinned with `#[quint_test]` plus one randomized `#[quint_run]` (pinned `seed = "0x2a"`, `max_samples = 1`, `max_steps = 12`); every action is mapped to a driving-port call (`WorkflowEngine::start`, journal and row-store fault hooks, an engine rebuild); no handler is empty. Projection: `journal` through `JournalStore::load_journal` on the driver's journal double with the fault lifted for the read, `row` from `workflow_terminal_rows`, `live` from `live_instances`. Invariants asserted through the per-step comparison: published terminal never changes, a row implies a durable terminal, the journal terminal is immutable, plus the retry-in-place and idempotent-retry runs.

| Run | Class |
|---|---|
| happy_path_publishes_after_durable_terminal; crash_between_append_and_row_write_republishes_from_journal; terminal_in_journal_is_never_redriven | GREEN-guard |
| failed_terminal_append_then_restart_keeps_the_terminal; failed_terminal_append_retried_after_heal_publishes_the_same_status; step_append_failure_parks_the_body_and_retries_in_place; duplicate_start_while_the_claim_is_held_is_a_noop; failed_terminal_append_that_committed_is_idempotent_on_retry; wt_conf randomized | RED-real (diverged on `row`) |

## 11. Re-baselined tests (ADR-0404)

These asserted that a failed journal append surfaces to the body or ends the instance `Failed { Explicit }`. They now assert the retry-in-place observable.

| Test | Class |
|---|---|
| A/workflow_journal_write_ordering.rs::a_failed_step_record_is_retried_in_place_and_the_body_does_not_advance | RED-real |
| A/workflow_emit_action_at_least_once_on_failed_record.rs::a_send_whose_action_emitted_record_fails_re_emits_on_resume | RED-real |

`evaluate_workflow_journal_write_ordering` and the catalogue-wide harness, `reconciler_invariants_pass` and `invariant_evaluators` tests are unchanged by DISTILL: the evaluator is rewritten with the engine change in DELIVER, and the RED for it is the control-plane retry-in-place test above.
