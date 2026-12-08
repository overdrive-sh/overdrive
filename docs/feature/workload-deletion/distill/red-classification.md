# RED classification — workload-deletion DISTILL

One line per test: name | class | expected substring | where it stops today. Class key: MISSING_FUNCTIONALITY (pending, proven RED by `#[should_panic(expected = "...")]` naming the failure the body produces today) / GUARD (green today). Revised 2026-12-07 after the final review gate round 1 (rulings 1 to 4); stories are US-WD-1a (head, revisions, guarded transitions; slice 01a), US-WD-1b (delete verb, stream, describe-after-delete; slice 01b), US-WD-2 to US-WD-6.

## How the control-plane pending tests are told apart (review F2)

The delete route does not exist today: `DELETE /v1/workloads/:id` is answered 405. The guard `the_delete_route_reaches_the_router_and_is_answered_405_today` pins that exact status, so a pending test stopping at "workload delete route did not accept the request" stops because the route is absent, not because of a transport, trust or boot failure. DELIVER slice 01b removes the guard when it lands the route.

Because every pending test's first assertion that can fail today is that precondition, each carries its own string: `assert_delete_accepted(&reply, "<its own test fn name>")` panics with `workload delete route did not accept the request (<test fn name>): status 405 ...`, and the test's `expected` is the same text. A test that fails for any other reason (a setup error, a helper the test shares with another) no longer matches. The assertion each test makes after the precondition (its "first oracle") is the `Then` of its doc comment; none is reached today, and DELIVER's slice 01b moves every one of them to that oracle. Helpers that accept the delete take the calling test's name (`delete_and_complete`, `deleting_node`, `crash_at_each_stage`, `deleted_service_is_not_served`), so the shared helper never makes two tests share a string. Tests that stop elsewhere carry their own distinct strings (`volume_requires_flag (<test>)`, `workload delete stream did not accept the request (<test>)`, `workload delete route did not answer 404 not_found for an unknown id`, `alloc-status must carry a declared lifecycle`, `create must write the head and the Declared revision`, `the submit handler did not reach a guarded create commit (<test>)`).

## T1 — overdrive-core lineage types and overdrive-store-local `Require` (slice 01a)

### overdrive-core `tests/acceptance/workload_lineage_contract.rs`
- a_floor_owns_exactly_the_allocations_at_or_above_it | MISSING_FUNCTIONALITY | "AllocFloor::owns must hold exactly for attempt indexes at or above the floor" | `AllocFloor::owns` scaffold panic, re-panicked with the contract message
- the_zero_floor_owns_every_minted_allocation | MISSING_FUNCTIONALITY | "the zero floor must own every minted allocation" | `AllocFloor::owns` scaffold
- raising_a_floor_puts_it_above_every_row_without_lowering_it | MISSING_FUNCTIONALITY | "raised_above must put the floor above every given row" | `AllocFloor::raised_above` scaffold
- raising_a_floor_twice_over_the_same_rows_changes_nothing | MISSING_FUNCTIONALITY | "raised_above must be idempotent for the same rows" | `AllocFloor::raised_above` scaffold
- attempt_index_reads_the_numeric_suffix_of_a_minted_id | MISSING_FUNCTIONALITY | "attempt_index must read the numeric suffix of a minted allocation id" | `AllocationId::attempt_index` scaffold
- attempt_index_is_none_without_a_numeric_suffix | MISSING_FUNCTIONALITY | "an id without a numeric attempt suffix must have no attempt index" | `AllocationId::attempt_index` scaffold
- the_head_key_is_the_workload_key_plus_current | MISSING_FUNCTIONALITY | "the head key must be workloads/<id>/current" | `IntentKey::for_workload_head` scaffold
- revision_keys_live_under_their_workloads_revision_prefix | MISSING_FUNCTIONALITY | "the revision key must be workloads/<id>/revisions/<lowercase hex>" | `IntentKey::for_workload_revision` scaffold
- lineage_keys_are_classified_structurally | MISSING_FUNCTIONALITY | "head and revision keys must be lineage keys and invisible to the canonical-record scan" | `IntentKey::for_workload_head` / `is_lineage_key` scaffold
- in_scope_alloc_rows_returns_exactly_the_workloads_rows_the_floor_owns (proptest; user-approved addition 2026-12-07 for the contract DESIGN pinned after DISTILL, feature-delta § "Allocation-id scope for every reader") | MISSING_FUNCTIONALITY | "in_scope_alloc_rows must return exactly the workload's rows the floor owns, in input order" | `in_scope_alloc_rows` scaffold panic (new scaffold in `aggregate/lineage.rs`, pinned signature), re-panicked with the contract message
- head_envelope_roundtrips_through_rkyv, revision_envelope_roundtrips_through_rkyv | GUARD | n/a | real types; the head generator no longer carries an incarnation id (the head is `{generation, revision, phase, alloc_floor}`)
- the_canonical_record_classifier_already_rejects_lineage_key_shapes, lifecycle_phase_labels_are_distinct_and_stable | GUARD | n/a | structural `/` exclusion; real `as_str`

### overdrive-core `tests/schema_evolution/workload_head.rs` + `workload_revision.rs` (all GUARD)
- workload_head_declared_v1, workload_head_deleting_v1 (new, review F7), workload_head_deleted_v1, workload_revision_declared_v1, workload_revision_deletion_requested_v1 `_decodes_through_current_envelope` | GUARD | golden `FIXTURE_V1_*` bytes. Every variant of every lineage enum is pinned: `LifecyclePhase::{Declared, Deleting, Deleted}` (one head fixture each), `WorkloadRevisionBody::{Declared, DeletionRequested}` (one revision fixture each); `DeletionActor` has the single variant `Unattributed` (`#[non_exhaustive]`), carried by the `DeletionRequested` fixture.
- The three head fixtures were regenerated when the incarnation id was dropped (`FIXTURE_V1_HEAD_DECLARED`, `_DELETING`, `_DELETED`); the revision fixtures are byte-identical to before. This is not a schema-evolution bump: the types are not persisted anywhere yet, and from the first commit that persists them the fixtures are never touched (stated in the file header).

### overdrive-store-local `tests/acceptance/txn_require.rs`
- a_satisfied_require_commits_every_op_of_the_batch | MISSING_FUNCTIONALITY | "a batch whose Require is satisfied must commit every op" | `LocalIntentStore::txn` `Require` arm panics (surfaces as `Err`)
- a_failed_require_conflicts_and_writes_nothing | MISSING_FUNCTIONALITY | "a batch with one failed Require must return Ok(Conflict); got" | same
- a_failed_require_emits_no_watch_event | MISSING_FUNCTIONALITY | "before any event is judged" | same
- require_none_holds_only_while_the_key_is_absent | MISSING_FUNCTIONALITY | "Require(expected: None) on an absent key must commit" | same
- require_some_conflicts_on_an_absent_key | MISSING_FUNCTIONALITY | "Require(expected: Some) on an absent key must return Ok(Conflict)" | same
- a_require_sees_the_state_before_the_batch_writes_its_key | MISSING_FUNCTIONALITY | "Put(K) then Require(K == None)" | same
- a_require_is_not_satisfied_by_an_earlier_write_of_the_same_batch | MISSING_FUNCTIONALITY | "a Require must not see the batch's own earlier write" | same
- a_require_reads_the_pre_batch_value_after_an_overwrite_or_delete | MISSING_FUNCTIONALITY | "Put(K, new) then Require(K == old) must commit" | same
- of_n_racing_transitions_exactly_one_commits | MISSING_FUNCTIONALITY | "exactly one of" | same
- a_batch_without_a_require_commits_as_before | GUARD | n/a | existing txn behaviour

Not authored (`DeletionFacts` and the planner signature are internal, not DESIGN contract): planner `plan_teardown` / `remaining_stages` tests; the planner's pure property tests are written with the planner in DELIVER.

## T2a — control-plane production-composition tests, slices 01a and 01b and slice 02

`crates/overdrive-control-plane/tests/integration/workload_deletion/`; every test is `guest = "cgroup-default"` (one guest per test). Today there is no DELETE route (405), no head or revision rows and no `lifecycle` block, so every pending test stops at a precondition: setup (boot, deploy) succeeds, then the first delete/lifecycle/head assertion fails.

### delete_a_workload.rs (slice 01b)
- the_delete_route_reaches_the_router_and_is_answered_405_today | GUARD | n/a | removed by DELIVER slice 01b with the route (review F2)
- a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched (walking skeleton) | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- deleting_a_stopped_job_removes_its_live_keys_and_records_the_deletion, revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles, a_repeat_delete_while_deleting_starts_no_second_teardown, a_repeat_delete_after_completion_reports_already_deleted | MISSING_FUNCTIONALITY | same, each with its own name | stops at the first delete
- deleting_an_unknown_id_is_not_found_lists_declared_ids_and_changes_nothing | MISSING_FUNCTIONALITY | "workload delete route did not answer 404 not_found for an unknown id" | 405 from the missing route

### delete_stream.rs (slice 01b)
- the_delete_stream_reports_accepted_then_progress_on_change_then_deleted, a_disconnected_delete_stream_does_not_cancel_the_delete | MISSING_FUNCTIONALITY | "workload delete stream did not accept the request (<test>)" | 405, empty body

### deleting_refusals.rs (slice 01a for the describe/lifecycle tests, slice 01b for the refusals)
- submit_stop_restart_and_tunnel_of_a_deleting_workload_are_refused_and_write_nothing, stop_restart_and_tunnel_of_a_deleted_workload_answer_not_found, describe_returns_the_spec_while_deleting_and_not_found_once_deleted, alloc_status_of_a_deleted_workload_is_ok_with_a_deleted_lifecycle_and_no_rows | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- alloc_status_of_a_declared_workload_carries_the_declared_lifecycle | MISSING_FUNCTIONALITY | "alloc-status must carry a declared lifecycle" | no `lifecycle` block (slice 01a)
- alloc_status_of_a_never_declared_id_is_not_found | GUARD | n/a | 404 today

### head_transitions.rs (slice 01a, the delete and completion rows slice 01b)
- creating_a_workload_writes_the_body_the_kind_the_head_and_a_declared_revision | MISSING_FUNCTIONALITY | "create must write the head and the Declared revision" | key set is `{<body>, kind}` (the head is asserted `{generation 1, Declared, alloc_floor zero}`)
- resubmitting_the_same_bytes..., submitting_another_spec..., stopping_a_declared_workload..., restarting_a_stopped_workload... | GUARD | n/a | rows that hold today
- deleting_a_declared_workload_appends_the_deletion_revision_and_moves_the_head_to_deleting, completing_a_deletion_removes_the_live_keys_and_moves_the_head_to_deleted | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- a_stop_or_a_restart_racing_a_delete_leaves_exactly_one_outcome_and_no_stray_marker | MISSING_FUNCTIONALITY | same | first round (one test over `{stop, restart}`; review S5 merged the stop and restart race tests)

### reuse_the_id.rs (slice 02; all stop at the delete precondition, each with its own name)
- redeploying_identical_bytes_after_completion_is_a_fresh_declare, a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor, deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation, old_crash_facts_are_not_visible_after_a_redeploy, an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload, redeploying_during_deleting_is_refused_naming_the_state_and_writes_nothing | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | the crash and exhaustion setups run to completion first

### acquirers_rollback.rs (slices 01a/01b; the Acquirers obligation, new)
- a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>): status 405" | since step 01-04 the first submit parks at its guarded create commit and the second commits; the test stops at the delete it needs next (the route is absent, 405). Two identical submits, the first held at its guarded commit, the second committed, a delete accepted, the first released: it must be refused 409 `workload_deleting`, the VIP and `F` must still be held, and only the delete's own stage frees them.
- a_conflicting_submit_of_another_spec_releases_only_its_own_vip | GUARD (green since step 01-04) | n/a | the different-digest row: only the losing call's own VIP is released, the committed Service keeps its entry and its `F`.

## T2b — control-plane production-composition tests, slices 04, 05, 06, the invariants and the CLI argv

### stop_serving_a_deleted_service.rs (slice 04)
- a_deleted_tcp_service_leaves_no_dataplane_entry_name_or_healthy_backend, a_deleted_udp_service_leaves_no_dataplane_entry_name_or_healthy_backend, addresses_and_listener_facts_are_released_only_after_the_dataplane_purge_landed, a_route_naming_the_deleted_service_is_reported_and_stays_declared | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- stop_and_restart_keep_the_vip_the_frontend_address_and_the_listener | GUARD | n/a | D3 regression
- The gateway's `ServiceAbsent` for a non-`Declared` head is covered by a resolver unit test in `overdrive-gateway` (user ruling 3), below.

### return_the_service_addresses.rs (slice 05)
- both_addresses_are_free_when_the_delete_completes, a_failed_allocator_delete_keeps_the_delete_deleting_and_is_retried_paced_until_free, a_second_delete_after_a_same_spec_redeploy_releases_again | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- The six serve-restart one-point tests were deleted (review S1): `crash_at_each_stage_resumes` and `a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot` cover them.

### delete_at_any_moment.rs (slice 06)
- a_delete_during_an_in_flight_launch_supersedes_the_launch, a_crash_looping_service_is_deleted_and_no_restart_is_placed, a_delete_waits_for_the_worker_to_end_the_allocation, boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- The restart race moved into `head_transitions.rs` (merged with the stop race); the four serve-restart one-point tests were deleted (S1).

### deletion_invariants.rs
- a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot (Service only, review S2), deleting_one_workload_touches_nothing_another_workload_owns_at_any_stage (D13) | MISSING_FUNCTIONALITY | same pattern | stops at the delete precondition
- The hand-rolled seeded honest-state schedule explorers (Service and Job) and the Job crash variant were deleted (S2, S3); the honest-state invariant is `Safety` compared at every step by the conformance driver (`quint_wd_randomized` and the named runs).

### overdrive-cli `tests/acceptance/workload_delete_cli_surface.rs` (slice 01b)
- workload_delete_parses_the_id_with_volumes_and_detach | MISSING_FUNCTIONALITY | "the delete verb is not defined" | clap rejects the unknown `delete` subcommand. The bare-id and the clap-behaviour tests were dropped (S6).

### overdrive-control-plane `tests/acceptance/completion_executor_late_success.rs` (slice 01b; new, boundary scenario "late success")
- a_late_completion_on_a_deleted_head_is_a_no_op | MISSING_FUNCTIONALITY | "completion executor on a non-Deleting head must be a no-op that answers Ok (deleted head)" |
- a_late_completion_on_a_redeployed_head_is_a_no_op | MISSING_FUNCTIONALITY | "completion executor on a non-Deleting head must be a no-op that answers Ok (redeployed head)" |
- a_completion_for_an_id_without_a_head_is_a_no_op | MISSING_FUNCTIONALITY | "completion executor on a non-Deleting head must be a no-op that answers Ok (head absent)" | the head key constructor is a scaffold, then the executor is a scaffold (`RED scaffold: workload-deletion action executors are not implemented`); both become that message. Contract: `Action::CompleteWorkloadDeletion { workload_id, correlation }` dispatched through the shim meets a head that is not `Deleting`: `Ok`, no key of the store changes.

### overdrive-gateway `src/frontend.rs` (slice 04; new, ruling 3)
- a_service_whose_head_is_not_declared_resolves_absent_while_its_body_stands | MISSING_FUNCTIONALITY | "a Service whose head is not Declared must resolve ServiceAbsent" | the head key constructor is a scaffold (the resolver reads no head yet). A `Declared` head resolves, a `Deleting` or `Deleted` head answers `ServiceAbsent`, the intent universe is unchanged.

### overdrive-cli `tests/acceptance/workload_describe_lifecycle.rs` (slice 02-08; user-approved addition 2026-12-07)
- describe_renders_the_declared_deleting_and_deleted_lifecycle_exactly | MISSING_FUNCTIONALITY | "describe must render the deleting lifecycle as two lines" | the `declared` assertions pass today (the unknown `lifecycle` key is ignored, output is byte-identical); it stops at the first `deleting` case because `render::workload_describe` renders no lifecycle lines. Driven through `WorkloadDescribeOutput` built from the wire JSON; no scaffold needed.

## T3a — volume port: `presence` and `reclaim` on the Sim and on real LVM (slice 03)

Both adapter bodies are panic scaffolds; each test catches the unwind and re-panics with its own contract assertion.

### overdrive-sim `tests/acceptance/sim_volume_backing_contract.rs` (host-pure)
- presence_reports_present_for_active_and_inactive_volumes_and_absent_for_unknown, presence_is_read_only, a_failing_report_is_a_report_pool_command_error_and_the_next_presence_recovers | GUARD (green since slice 01-07) | n/a | `SimVolumeBacking::presence` is real
- reclaiming_an_active_volume_removes_it_and_releases_its_extents, reclaiming_an_absent_volume_is_ok_and_changes_nothing, reclaiming_a_present_but_inactive_volume_removes_it, reclaiming_a_volume_whose_claim_is_held_fails_held_and_removes_nothing, a_claim_that_dies_with_its_vmm_no_longer_blocks_the_reclaim, a_failing_reclaim_step_is_a_pool_command_error_and_the_next_reclaim_restarts, reclaim_is_idempotent | MISSING_FUNCTIONALITY | "reclaim must answer a typed result, never unwind" | `SimVolumeBacking::reclaim` scaffold
- reclaim_changes_only_the_target_volume (proptest) | MISSING_FUNCTIONALITY | "reclaim must answer a typed result, never unwind" | the pre-reclaim snapshot's `presence` reads now succeed (slice 01-07); the first failure is the `SimVolumeBacking::reclaim` scaffold (until 04-02)
- a_node_without_a_pool_never_reports_a_volume_absent (proptest) | GUARD | n/a | `NoVolumePool` is real
- with_no_step_gate_nothing_parks_and_arming_one_workload_leaves_another_unchanged | GUARD | n/a | the step gate's default is no gate and its state is real today (H1 option a)
- a_stepped_reclaim_parks_after_each_phase_and_resumes_one_phase_per_release, a_stepped_reclaim_released_from_begun_ends_held_when_another_opener_holds_the_claim, a_killed_removal_leaves_the_volume_present_and_inactive, a_dropped_stepped_reclaim_reads_as_not_parked_and_the_gate_stays_armed | MISSING_FUNCTIONALITY | "a stepped reclaim must park after each phase and resume one phase at a time" | the spawned `reclaim` scaffold never parks (its pause points are DELIVER's `reclaim` body)

### overdrive-host `tests/integration/volume_pool_reclaim.rs` (guest = "cgroup-default", profile = "volume-pool")
- reclaiming_an_active_volume_zeroes_every_block_before_its_extents_are_reused, reclaiming_a_present_but_inactive_volume_activates_zeroes_and_removes_it, reclaiming_a_volume_whose_claim_is_held_fails_held_and_zeroes_nothing, a_busy_removal_is_a_remove_pool_command_error_and_the_next_reclaim_succeeds, reclaiming_one_volume_changes_only_that_logical_volume, reclaiming_an_absent_volume_is_ok_and_changes_nothing | MISSING_FUNCTIONALITY | "reclaim must answer a typed result, never unwind" | `LvmVolumeBacking::reclaim` scaffold
- a_reclaim_killed_mid_zero_leaves_the_volume_and_the_next_reclaim_restarts | MISSING_FUNCTIONALITY | "a reclaim in flight must hold the volume's claim until it is killed" | the forked child panics at the scaffold
- presence_and_the_claim_report_the_same_facts_as_the_sim_for_every_volume_state | MISSING_FUNCTIONALITY | "presence must answer from lvs for every workload" | `LvmVolumeBacking::presence` scaffold
- a_failing_lvs_is_a_report_pool_command_error | MISSING_FUNCTIONALITY | "a failing report must be PoolCommand Report" | same

## T3b — control-plane production-composition tests, volume slices (US-WD-3, US-WD-6)

`erase_volumes.rs`; every test is `guest = "cgroup-default"`. The node launches through the **production `VmDriver` over a `SimVmm`** (review F3; the hand-written `VolumeDriver` is gone): the driver ensures the volume, waits for the claim and starts the VMM, which holds the kernel claim while it lives, and a simulated guest answers each launch's READY over the Sim beacon, as the conformance driver composes it. The pool is supplied through `BootAdapters.volume_pool` and handed to the driver as its `VolumeBacking`, over the same `SimVolumeBacking`. Scripting that used `SimDriver` (a held stop, a parked start, a crash) is now the simulated machine's: a held `Vmm::terminate`, a parked `Vmm::create` after the claim check, `SimVmm::exit_process`. Everything before the delete precondition (deploy a volume workload to Running, a crash and the replacement launch, a held claim) therefore runs for real on the production driver today and is exercised by the pending tests up to that precondition.

- a_delete_without_the_flag_is_refused_naming_the_flag_and_changes_nothing, a_workload_refused_without_the_flag_keeps_its_volume_across_a_restart | MISSING_FUNCTIONALITY | "volume_requires_flag (<test>)" | 405 from the missing route
- the_flag_on_a_volume_less_workload_deletes_it_and_touches_no_other_volume, a_workload_is_reported_deleted_only_after_the_pool_reports_its_volume_absent, erasing_a_volume_never_touches_another_workloads_attached_or_detached_volume, reclaim_is_never_called_while_an_allocation_is_still_live, a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim, a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume, a_held_claim_keeps_the_erase_stage_and_the_reclaim_is_retried_with_pacing, the_volumes_request_survives_a_serve_restart_with_the_deletion_revision, a_node_without_a_volume_pool_never_completes_a_volumes_delete | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- stopping_a_volume_workload_keeps_its_volume, restarting_a_volume_workload_launches_against_the_same_volume, a_plain_redeploy_of_a_declared_volume_workload_keeps_the_same_volume, a_data_directory_restart_over_a_volume_with_no_declared_workload_erases_nothing | GUARD | n/a | green today (they now also prove the production `VmDriver` composition launches and stops a volume workload)
- Deleted (review S3, S4): the seeded volume honest-state and volume crash explorers, the refusal-while-erasing duplicate (`deleting_refusals.rs` covers the refusals), the pool-command-retry duplicate and the present-inactive test (`present` does not distinguish active from inactive; Tier 3's `reclaiming_a_present_but_inactive_volume_activates_zeroes_and_removes_it` and the Sim contract cover it).

## T4 — Quint conformance driver `crates/overdrive-control-plane/src/quint_workload_deletion.rs` (main `wd_conf`)

All ten drivers run the production `run_server_with_obs_and_driver` composition at `Init` (boot, boot reclamation, public API) over the production `VmDriver`. Class: MISSING_FUNCTIONALITY (proven RED via `#[should_panic(expected)]`). Each run carries its own label in the failure (review F5): the driver prefixes every step failure with `[run <spec run name>]`.

Observed on metal after step 01-04 (the guarded create), each run's first failing step, expected text `[run <name>] step <n> <Action>: the step did not settle within the settle bound: <Action>: the handler did not reach a guarded commit (a transaction holding a Require)`:

| Run | Step | Why it is the later step's missing behaviour |
|---|---|---|
| `delete_volume_less_job` | 7 `DeleteRead` | Create, place, spawn, ready, then the delete: the route does not exist (slice 02-01) |
| `delete_service_with_volume` | 11 `DeleteRead` | Service with volume: create, place, ensure, spawn, ready, sync, program, guest write, then the delete (02-01) |
| `delete_during_launch_supersedes` | 6 `DeleteRead` | create, place, ensure, then the delete during the launch (02-01) |
| `crash_at_each_stage_resumes` | 11 `DeleteRead` | as `delete_service_with_volume` (02-01) |
| `redeploy_refused_then_fresh` | 7 `DeleteRead` | create, place, spawn, ready, then the delete (02-01) |
| `release_failure_retried_until_free` | 9 `DeleteRead` | Service: create, place, spawn, ready, sync, program, then the delete (02-01) |
| `stop_racing_delete_conflicts` | 8 `DeleteRead` | the stop handler now commits through `Require` (step 01-05); the run now fails at the delete (02-01) |
| `present_inactive_volume_reclaimed` | 6 `DeleteRead` | create, place, ensure, then the delete (02-01) |
| `volume_held_by_draining_vmm_waits` | 9 `DeleteRead` | create, place, ensure, spawn, ready, guest write, then the delete (02-01) |
| `randomized` | 4 `DeleteRead` | seed 1, first trace: the delete (02-01); the later traces move with the delete route |

So after 01-04 every run reaches its first delete (or stop) bearing step with the model and production agreeing at every earlier step, which includes `Safety` at each `expect` and the projection of every compared variable after every step.

What the 01-04 retarget found, and fixed in the driver (class b; no production defect):

- **Addresses acquired before the guarded commit.** The submit handler takes the Service's VIP and `F` before the guarded create, so while a create is parked production already holds them; the spec abstracts the pre-commit window into `CreateCommit` (feature-delta DD-6, spec header). The projection of `fr`, `vip`, `facts`, `backends`, `prog` while a create is parked is the one read just before the request started (`pre_create`), so a leak of the previous incarnation still shows and the parked create's own acquisitions do not.
- **Production acts on wakes, the spec steps one effect at a time.** The convergence loop is woken by a broker submission or an observation change as well as by the clock, so a placement, a volume ensure, a backend row and a dataplane programming landed between two spec steps. The driver holds each effect at its driven port until the step that owns it: a launch's `Pending` row (`WlPlace`), the backend row write (`ServiceSync`), the dataplane `update_service` (`HydratorProgram`, `HydratorPurge`) through three gates opened only while the driver ticks for that step, and a volume launch's `start` before its ensure (`LaunchEnsure`, which releases create-and-activate as the spec's one step). The gates sit on the effects, never in hydration: a hydration parked on a gate holds the allocator and listener-fact locks the projection's read ports take, and the driver deadlocks.
- No effect of the deleting stages (`WlEnd`, `WorkerEnd`, `TickEvict`, `TickRelF`, `TickRelVip`, `TickComplete`) is gated yet: no run reaches them until the delete route exists. Whether each is woken eagerly is observed when it is reached, by the run that first reaches it.

Handlers (review F1, F6). No handler succeeds in zero ticks: every step that moves an observable checks its guard in production first (a guard production does not show is `not enabled`, never a silent pass), advances the injected clock at least one tick, and waits for the named observable: `HydratorProgram` (the dataplane programs the frontend), `HydratorPurge` (it purges), `TickEvict` (the listener facts are gone), `TickRelF` (`F` released), `TickRelVip` (the allocator reports the VIP free), `ServiceSync` (the backend row's membership changes), `WlEnd`/`WorkerEnd` (the row reaches the named state), `TickComplete` (the head reads Deleted), the reclaim steps release exactly one phase of the Sim's step gated `reclaim` (step gate on SimVolumeBacking, user-approved test support 2026-12-07, H1 option a) and wait for the park after the next phase: `ReclaimBegin`, `ReclaimClaim`, `ReclaimZero`, `ReclaimRelease`, `ReclaimRemove`, `ReclaimHeld`, `LvKill`. `TickRelVip` and `TickRelVipFail` also require the listener facts gone (the VIP is released last, DD-6 order pin); the facts are read through the listener-fact port keyed by the held or last-held VIP, never inferred from the VIP. `GuestWrite` has no owner port (a guest fact, `dirty` is model-only); its only production-facing check is the claim guard.

**DELIVER handoff condition.** Each of the later delete-bearing steps moves its runs: when the delete route lands (02-01) the eleven `DeleteRead` markers move together to the runs' next failing steps (`stop_racing_delete_conflicts` already moved from step 7 `StopRead` to step 8 `DeleteRead` when 01-05 landed). The crafter re-records each run's real first failing step (still labelled `[run <spec run name>]`) and removes a marker only when that run passes end to end.

## Verification (metal, 2026-12-07, after this revision)

- `cargo check --workspace --all-targets --features integration-tests`: green.
- `overdrive-control-plane` `-E 'test(workload_deletion) or test(quint_wd) or test(completion_executor_late_success)'`: 73 of 73 (every pending test's `should_panic` matched its own stated reason; guards green).
- `overdrive-core`, `overdrive-store-local`, `overdrive-sim`, `overdrive-host`, `overdrive-cli`, `overdrive-gateway` with `--features integration-tests`: 2093 of 2093.
- `cargo xtask conformance-lint` and `cargo xtask placement-lint`: clean. Clippy `-D warnings` on `overdrive-{control-plane,core,cli,gateway,store-local,sim,host}` (`--all-targets --features integration-tests`): clean. rustfmt on the touched files: applied.
- Shared guests (review S10): tried and not adopted; see feature-delta § "Contract gaps and proposals".

- Re-recorded after slice 01-07 (`SimVolumeBacking::presence` real): `overdrive-control-plane` + `overdrive-sim` `-E 'test(workload_deletion) or test(quint_wd) or test(completion_executor_late_success) or binary(acceptance)'` on metal: 809 of 809. Ten drivers now stop at `[run <name>] step 2 CreateRead`; `reclaim_changes_only_the_target_volume` stops at the `SimVolumeBacking::reclaim` scaffold.

- Re-recorded after step 01-04 (the guarded create) on metal: `overdrive-control-plane` `-E 'test(workload_deletion) or test(quint_wd) or test(completion_executor_late_success)'`: 73 of 73. The ten drivers stop at the steps in the T4 table (delete route absent, stop not yet guarded); `a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload` stops at the delete route (405) and `a_conflicting_submit_of_another_spec_releases_only_its_own_vip` is green. Clippy `-D warnings` on `overdrive-control-plane` (`--all-targets --features integration-tests,kvm-tests`) and `cargo xtask conformance-lint`: clean.
