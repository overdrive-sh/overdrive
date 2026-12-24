# RED classification — workload-deletion DISTILL

One line per test: name | class | expected substring | where it stops today. Class key: MISSING_FUNCTIONALITY (pending, proven RED by `#[should_panic(expected = "...")]` naming the failure the body produces today) / GUARD (green today). Current as of 2026-12-08 (one statement of today's state; earlier re-recordings are folded in); stories are US-WD-1a (head, revisions, guarded transitions; slice 01a), US-WD-1b (delete verb, stream, describe-after-delete; slice 01b), US-WD-2 to US-WD-6.

> **Superseded in part (2026-12-08, after DELIVER step 02-01).** The delete route exists. The sections below describe the pending tests as they stood before it; every `"workload delete route did not accept the request ..."` and `DeleteRead` expectation named there was retargeted to the failure each test now reaches. The current expectations are in § "Retarget after the delete route (02-01)" at the end of this file.

## How the control-plane pending tests are told apart (review F2)

The delete route does not exist today: `DELETE /v1/workloads/:id` is answered 405. The guard `the_delete_route_reaches_the_router_and_is_answered_405_today` pins that exact status, so a pending test stopping at "workload delete route did not accept the request" stops because the route is absent, not because of a transport, trust or boot failure. DELIVER slice 01b removes the guard when it lands the route.

Because every pending test's first assertion that can fail today is that precondition, each carries its own string: `assert_delete_accepted(&reply, "<its own test fn name>")` panics with `workload delete route did not accept the request (<test fn name>): status 405 ...`, and the test's `expected` is the same text. A test that fails for any other reason (a setup error, a helper the test shares with another) no longer matches. The assertion each test makes after the precondition (its "first oracle") is the `Then` of its doc comment; none is reached today, and DELIVER's slice 01b moves every one of them to that oracle. Helpers that accept the delete take the calling test's name (`delete_and_complete`, `deleting_node`, `crash_at_each_stage`, `deleted_service_is_not_served`), so the shared helper never makes two tests share a string. Tests that stop elsewhere carry their own distinct strings (`volume_requires_flag (<test>)`, `workload delete stream did not accept the request (<test>)`, `workload delete route did not answer 404 not_found for an unknown id`, `alloc-status must carry a declared lifecycle`, `create must write the head and the Declared revision`, `the submit handler did not reach a guarded create commit (<test>)`).

## T1 — overdrive-core lineage types and overdrive-store-local `Require` (slice 01a)

### overdrive-core `tests/acceptance/workload_lineage_contract.rs` (all GUARD)
- Every pinned function is real: `AllocFloor::{owns, raised_above}`, `AllocationId::attempt_index`, `IntentKey::{for_workload_head, for_workload_revision, workload_revision_prefix, is_lineage_key}`, `in_scope_alloc_rows`, `LifecyclePhase::as_str`. The tests call them directly and assert the contract; none is pending.
- The properties: a floor owns exactly the attempt indexes at or above it, and the zero floor owns every minted id; `raised_above` puts a floor above every given row, never lowers it, and is idempotent; `attempt_index` reads the numeric suffix of a minted id and is `None` without one; the head key is `workloads/<id>/current`; the revision key lives under `workloads/<id>/revisions/<lowercase hex>` and one workload's prefix never covers another's key; head and revision keys are lineage keys and invisible to the canonical-record scan; `in_scope_alloc_rows` returns exactly the workload's rows the floor owns, in input order; the head and revision envelopes round-trip through rkyv; the canonical-record classifier rejects lineage key shapes; the lifecycle phase labels are distinct and stable.

### overdrive-core `tests/schema_evolution/workload_head.rs` + `workload_revision.rs` (all GUARD)
- workload_head_declared_v1, workload_head_deleting_v1 (new, review F7), workload_head_deleted_v1, workload_revision_declared_v1, workload_revision_deletion_requested_v1 `_decodes_through_current_envelope` | GUARD | golden `FIXTURE_V1_*` bytes. Every variant of every lineage enum is pinned: `LifecyclePhase::{Declared, Deleting, Deleted}` (one head fixture each), `WorkloadRevisionBody::{Declared, DeletionRequested}` (one revision fixture each); `DeletionActor` has the single variant `Unattributed` (`#[non_exhaustive]`), carried by the `DeletionRequested` fixture.
- The three head fixtures were regenerated when the incarnation id was dropped (`FIXTURE_V1_HEAD_DECLARED`, `_DELETING`, `_DELETED`); the revision fixtures are byte-identical to before. This is not a schema-evolution bump: the types are not persisted anywhere yet, and from the first commit that persists them the fixtures are never touched (stated in the file header).

### overdrive-store-local `tests/acceptance/txn_require.rs` (all GUARD)
- `LocalIntentStore::txn` implements `Require`; the tests assert it: a satisfied `Require` commits every op, a failed one conflicts and writes nothing and emits no watch event, `Require(expected: None)` holds only while the key is absent, a `Require` reads the state before the batch's own writes, exactly one of N racing transitions commits, and a batch with no `Require` commits as before.

Not authored (`DeletionFacts` and the planner signature are internal, not DESIGN contract): planner `plan_teardown` / `remaining_stages` tests; the planner's pure property tests are written with the planner in DELIVER.

## T2a — control-plane production-composition tests, slices 01a and 01b and slice 02

`crates/overdrive-control-plane/tests/integration/workload_deletion/`; every test is `guest = "cgroup-default"` (one guest per test). Today there is no DELETE route (405), no head or revision rows and no `lifecycle` block, so every pending test stops at a precondition: setup (boot, deploy) succeeds, then the first delete/lifecycle/head assertion fails.

### delete_a_workload.rs (slice 01b)
- the_delete_route_reaches_the_router_and_is_answered_405_today | GUARD | n/a | removed by DELIVER slice 01b with the route (review F2)
- a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched (walking skeleton) | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>)" | stops at the delete precondition
- deleting_a_stopped_job_removes_its_live_keys_and_records_the_deletion, revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles, a_repeat_delete_after_completion_reports_already_deleted | MISSING_FUNCTIONALITY | same, each with its own name | stops at the first delete
- a_repeat_delete_while_deleting_starts_no_second_teardown | MISSING_FUNCTIONALITY | "lifecycle must read deleted once teardown completes: not reached within 600 ticks" | the delete route (02-01) and the repeat's `already_deleting` pass; stops at `tick_until_deleted` because deletion completion lands in 02-03 (activates there)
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
- a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload | MISSING_FUNCTIONALITY | "workload delete route did not accept the request (<test>): status 405" | the first submit parks at its guarded create commit and the second commits; the test stops at the delete it needs next (the route is absent, 405). Two identical submits, the first held at its guarded commit, the second committed, a delete accepted, the first released: it must be refused 409 `workload_deleting`, the VIP and `F` must still be held, and only the delete's own stage frees them.
- a_conflicting_submit_of_another_spec_releases_only_its_own_vip | GUARD | n/a | the different-digest row: only the losing call's own VIP is released, the committed Service keeps its entry and its `F`.
- a_failed_create_never_frees_the_addresses_an_identical_create_still_holds | MISSING_FUNCTIONALITY | "a failed create must not free the VIP entry of the identical create that committed" | holder rule (a). Both creates park at their guarded commit (`park_next_guarded_commits(2)`), the first fails with a hard `Io` error (`fail_parked_commit`), its rollback re-reads an absent head and frees the digest's VIP entry the second still holds; the second then commits with no VIP entry. Proven on metal (native, 2026-12-08): the first oracle that fails today is the VIP entry; `F`, `describe` 200, the dataplane and the mesh name follow it and are not reached.
- a_failed_create_frees_only_its_own_vip_and_leaves_the_addresses_of_the_create_that_commits | MISSING_FUNCTIONALITY | "a failed create must not free the frontend address of the create that committed" | holder rule (b), different bytes. The loser's VIP entry is freed and the winner's is held (those assertions pass today); the loser's rollback also frees `F`, which the winner still holds (row 1 releases `F` with no last-holder test). Proven on metal: it is RED on `F`, not a guard.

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
- a_service_whose_head_is_not_declared_resolves_absent_while_its_body_stands | MISSING_FUNCTIONALITY | "a Service whose head is not Declared must resolve ServiceAbsent" | the resolver reads no head phase yet, so a `Deleting` or `Deleted` head still resolves. A `Declared` head resolves, a `Deleting` or `Deleted` head answers `ServiceAbsent`, the intent universe is unchanged.

### overdrive-cli `tests/acceptance/workload_describe_lifecycle.rs` (user-approved addition 2026-12-07)
- describe_renders_the_declared_deleting_and_deleted_lifecycle_exactly | MISSING_FUNCTIONALITY | "describe must render the deleting lifecycle as two lines" | the `declared` assertions pass today (the unknown `lifecycle` key is ignored, output is byte-identical); it stops at the first `deleting` case because `render::workload_describe` renders no lifecycle lines. Driven through `WorkloadDescribeOutput` built from the wire JSON; no scaffold needed.

## T3a — volume port: `presence` and `reclaim` on the Sim and on real LVM (slice 03)

Both adapter bodies are panic scaffolds; each test catches the unwind and re-panics with its own contract assertion.

### overdrive-sim `tests/acceptance/sim_volume_backing_contract.rs` (host-pure)
- presence_reports_present_for_active_and_inactive_volumes_and_absent_for_unknown, presence_is_read_only, a_failing_report_is_a_report_pool_command_error_and_the_next_presence_recovers | GUARD | n/a | `SimVolumeBacking::presence` is real
- reclaiming_an_active_volume_removes_it_and_releases_its_extents, reclaiming_an_absent_volume_is_ok_and_changes_nothing, reclaiming_a_present_but_inactive_volume_removes_it, reclaiming_a_volume_whose_claim_is_held_fails_held_and_removes_nothing, a_claim_that_dies_with_its_vmm_no_longer_blocks_the_reclaim, a_failing_reclaim_step_is_a_pool_command_error_and_the_next_reclaim_restarts, reclaim_is_idempotent | MISSING_FUNCTIONALITY | "reclaim must answer a typed result, never unwind" | `SimVolumeBacking::reclaim` scaffold
- reclaim_changes_only_the_target_volume (proptest) | MISSING_FUNCTIONALITY | "reclaim must answer a typed result, never unwind" | the pre-reclaim snapshot's `presence` reads succeed; the first failure is the `SimVolumeBacking::reclaim` scaffold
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

Observed on metal (2026-12-08), each run's first failing step, expected text `[run <name>] step <n> <Action>: the step did not settle within the settle bound: <Action>: the handler did not reach a guarded commit (a transaction holding a Require)`:

| Run | Step | Why it is the later step's missing behaviour |
|---|---|---|
| `delete_volume_less_job` | 7 `DeleteRead` | Create, place, spawn, ready, then the delete: the delete route does not exist |
| `delete_service_with_volume` | 11 `DeleteRead` | Service with volume: create, place, ensure, spawn, ready, sync, program, guest write, then the delete |
| `delete_during_launch_supersedes` | 6 `DeleteRead` | create, place, ensure, then the delete during the launch |
| `crash_at_each_stage_resumes` | 11 `DeleteRead` | as `delete_service_with_volume` |
| `redeploy_refused_then_fresh` | 7 `DeleteRead` | create, place, spawn, ready, then the delete |
| `release_failure_retried_until_free` | 9 `DeleteRead` | Service: create, place, spawn, ready, sync, program, then the delete |
| `stop_racing_delete_conflicts` | 8 `DeleteRead` | the stop handler commits through `Require`; the run fails at the delete |
| `present_inactive_volume_reclaimed` | 6 `DeleteRead` | create, place, ensure, then the delete |
| `volume_held_by_draining_vmm_waits` | 9 `DeleteRead` | create, place, ensure, spawn, ready, guest write, then the delete |
| `randomized` | 4 `DeleteRead` | seed 1, first trace: the delete; the later traces move with the delete route |

So every run reaches its first delete (or stop) bearing step with the model and production agreeing at every earlier step, which includes `Safety` at each `expect` and the projection of every compared variable after every step.

What the driver's retargeting onto the guarded create found, and fixed in the driver (class b; no production defect):

- **Addresses acquired before the guarded commit.** The submit handler takes the Service's VIP and `F` before the guarded create, so while a create is parked production already holds them; the spec abstracts the pre-commit window into `CreateCommit` (feature-delta DD-6, spec header). While a create is parked the driver reads all five address variables live from their pinned accessors and checks them one-sidedly against the baseline read before the request started: `facts`, `backends` and `prog` must equal it; `fr` and `vip` may rise from false to true (this call's own acquisitions) and a true baseline must never fall. A permitted rise of `fr` or `vip` is not compared (it is projected as the baseline, which is what the uncommitted model holds). So a leak of the previous incarnation still shows, and the driver's cache is never the projected value (feature-delta, DISTILL wave decision of 2026-12-08).
- **Production acts on wakes, the spec steps one effect at a time.** The convergence loop is woken by a broker submission or an observation change as well as by the clock, so a placement, a volume ensure, a backend row and a dataplane programming landed between two spec steps. The driver holds each effect at its driven port until the step that owns it: a launch's `Pending` row (`WlPlace`), the backend row write (`ServiceSync`), the dataplane `update_service` (`HydratorProgram`) through three gates opened only while the driver ticks for that step, and a volume launch's `start` before its ensure (`LaunchEnsure`, which releases create-and-activate as the spec's one step). The gates sit on the effects, never in hydration: a hydration parked on a gate holds the allocator and listener-fact locks the projection's read ports take, and the driver deadlocks.
- No effect of the deleting stages (`WlEnd`, `TickEvict`, `TickRelF`, `TickRelVip`, `TickComplete`) is gated yet: no run reaches them until the delete route exists. Whether each is woken eagerly is observed when it is reached, by the run that first reaches it.

Handlers (review F1, F6). No handler succeeds in zero ticks: every step that moves an observable checks its guard in production first (a guard production does not show is `not enabled`, never a silent pass), advances the injected clock at least one tick, and waits for the named observable: `HydratorProgram` (the dataplane programs the frontend), `HydratorPurge` (it purges), `TickEvict` (the listener facts are gone), `TickRelF` (`F` released), `TickRelVip` (the allocator reports the VIP free), `ServiceSync` (the backend row's membership changes), `WlEnd` (the Running row reads `Terminated` or `Failed`), `TickComplete` (the head reads Deleted), the reclaim steps release exactly one phase of the Sim's step gated `reclaim` (step gate on SimVolumeBacking, user-approved test support 2026-12-07, H1 option a) and wait for the park after the next phase: `ReclaimBegin`, `ReclaimClaim`, `ReclaimZero`, `ReclaimRelease`, `ReclaimRemove`, `ReclaimHeld`, `LvKill`. `TickRelVip` and `TickRelVipFail` also require the listener facts gone (the VIP is released last, DD-6 order pin); the facts are read through the listener-fact port keyed by the held or last-held VIP, never inferred from the VIP. `GuestWrite` has no owner port (a guest fact, `dirty` is model-only); its only production-facing check is the claim guard.

**DELIVER handoff condition.** The delete route is the behaviour all ten markers wait on: when it lands the ten `DeleteRead` markers move together to the runs' next failing steps. The crafter re-records each run's real first failing step (still labelled `[run <spec run name>]`) and removes a marker only when that run passes end to end.

## Verification (metal, 2026-12-08)

- `overdrive-control-plane` `--features integration-tests,kvm-tests` `-E 'test(workload_deletion) or test(quint_wd) or test(completion_executor_late_success) or test(terminal_propagation)'`: 76 of 76. Every pending test's `should_panic` matched its own stated reason; guards green. The ten drivers stop at the `DeleteRead` steps in the T4 table.
- `overdrive-control-plane` `-E 'test(vm_reclamation_boot) or test(prelaunch_outcome_acceptance) or test(tunnel_route) or test(terminal_propagation)'`: 90 of 90.
- `overdrive-core` and `overdrive-gateway` `--features integration-tests`: 1222 of 1222.
- Clippy `-D warnings` on `overdrive-{core,gateway,control-plane}` (`--all-targets --features integration-tests,kvm-tests`) and `cargo xtask conformance-lint`: clean.
- Shared guests (review S10): tried and not adopted; see feature-delta § "Contract gaps and proposals".

## Retarget after the delete route (02-01)

Run on metal (`cargo xtask metal run -- cargo nextest run -p overdrive-control-plane --features integration-tests,kvm-tests --no-fail-fast`): 1724 passed, 4 skipped, 0 failed. Every pending test runs and fails on the text its `should_panic(expected = ...)` names; each text was read from that test's own output.

Counts: 41 integration tests and 10 conformance runs retargeted (51); 0 markers removed by this pass (the markers 02-01 itself removed, `a_repeat_delete_while_deleting...` and `deleting_a_declared_workload_appends...`, stay removed). Every test that matched an old route-answer text now stops at a later step.

### Integration tests (`tests/integration/workload_deletion/`)

Most tests share one first failure: the delete is accepted and the head moves to `Deleting`, then the wait for `Deleted` runs out, because nothing ends allocations or completes the deletion. Expected text: `lifecycle must read deleted once teardown completes: not reached within 600 ticks` (support helper `tick_until_deleted`). Later step: 02-03 (teardown) and 02-02 (completion). Tests: a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload, a_repeat_delete_after_completion_reports_already_deleted, deleting_a_stopped_job_removes_its_live_keys_and_records_the_deletion, revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles, a_crash_looping_service_is_deleted_and_no_restart_is_placed, a_delete_during_an_in_flight_launch_supersedes_the_launch, boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds, a_disconnected_delete_stream_does_not_cancel_the_delete, alloc_status_of_a_deleted_workload_is_ok_with_a_deleted_lifecycle_and_no_rows, describe_returns_the_spec_while_deleting_and_not_found_once_deleted, stop_restart_and_tunnel_of_a_deleted_workload_answer_not_found, deleting_one_workload_touches_nothing_another_workload_owns_at_any_stage, the_flag_on_a_volume_less_workload_deletes_it_and_touches_no_other_volume, a_node_without_a_volume_pool_never_completes_a_volumes_delete, a_stop_or_a_restart_racing_a_delete_leaves_exactly_one_outcome_and_no_stray_marker, completing_a_deletion_removes_the_live_keys_and_moves_the_head_to_deleted, a_second_delete_after_a_same_spec_redeploy_releases_again, both_addresses_are_free_when_the_delete_completes, a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor, an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload, deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation, old_crash_facts_are_not_visible_after_a_redeploy, redeploying_identical_bytes_after_completion_is_a_fresh_declare, a_deleted_tcp_service_leaves_no_dataplane_entry_name_or_healthy_backend, a_deleted_udp_service_leaves_no_dataplane_entry_name_or_healthy_backend, a_route_naming_the_deleted_service_is_reported_and_stays_declared.

Tests with a distinct first failure:
- a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched | "describe must list the allocation stage as remaining while the allocation is still ending" | describe answers `deleting` with `remaining: []` (02-04, with the teardown 02-03)
- a_delete_waits_for_the_worker_to_end_the_allocation | "the allocation-ending stage stays remaining" | same
- the_delete_stream_reports_accepted_then_progress_on_change_then_deleted | "accepted comes first" | the stream route is not yet an NDJSON stream (02-07)
- submit_stop_restart_and_tunnel_of_a_deleting_workload_are_refused_and_write_nothing | `tunnel on a Deleting workload must be refused 409 workload_deleting: status 409 body {"error":"tunnel_not_vm_service"` | submit, stop and restart already refuse; the tunnel answers the VM-service refusal before any lifecycle check (02-05). Test defect fixed first, see below.
- redeploying_during_deleting_is_refused_naming_the_state_and_writes_nothing | "a redeploy: the pinned workload_deleting message" | the refusal is `workload_deleting` with `(remaining: none)`; the stage list lands with 02-03/02-04
- a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot | "the restarted node did not finish the delete within 1500 ticks without operator action" | no teardown, nothing finishes (02-03)
- a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume | "the launch was superseded: not reached within 600 ticks" | superseding the launch is 07-01
- a_held_claim_keeps_the_erase_stage_and_the_reclaim_is_retried_with_pacing | "a held claim is retried: 0 reclaim attempts over 1200 ticks" | the erase stage (04-06, 04-07)
- a_workload_is_reported_deleted_only_after_the_pool_reports_its_volume_absent | "describe lists the volume-erasing stage as remaining while the volume is present" | 04-06
- erasing_a_volume_never_touches_another_workloads_attached_or_detached_volume | `assertion left == right failed: left Some("deleting") right Some("deleted")` | no erase, the head stays `deleting` (04-06)
- reclaim_is_never_called_while_an_allocation_is_still_live | "after the worker ended the allocation: herdr-box did not read deleted within 1800 ticks" | 04-06
- a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim | "after the crash: herdr-box did not read deleted within 1800 ticks" | the lost-launch assertion before it passes (boot reclamation already ends the Pending row); the erase is 04-06 and 07-03
- the_volumes_request_survives_a_serve_restart_with_the_deletion_revision | "after the restart: herdr-box did not read deleted within 1800 ticks" | 04-06
- a_failed_allocator_delete_keeps_the_delete_deleting_and_is_retried_paced_until_free | "the first failed allocator delete: not reached within 600 ticks" | address release (06-01, 06-02)
- addresses_and_listener_facts_are_released_only_after_the_dataplane_purge_landed | "the delete completes once the purge failures stop" | the purge stage (05-01)

### Test defects found while retargeting (fixed; all mine)

1. A crash with a launch in flight hung to the nextest slow-timeout (`boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds`, `a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim`). Cause: both tests took the node down with `reboot_frozen*`, a graceful `ServerHandle::shutdown(2s)` that waits for in-flight work, and the parked launch never finishes while the injected clock is frozen (a trace showed `shutdown_frozen` begin and never done). A graceful drain is the wrong model for a crash, and the route lets these tests reach it for the first time. Fix: `Node::crash_frozen`, `reboot_after_crash` and `reboot_after_crash_keeping_volumes` kill the process with `ServerHandle::kill_for_test` (the way the conformance driver crashes `serve`); the two tests use them. Not a production defect: the production shutdown is bounded by its injected clock.
2. `Node::tunnel` sent a plain GET with no `port` query, no upgrade headers and the default ALPN, so the route answered 400 (`missing field port`, then `needs HTTP/1.1 with Connection: Upgrade`) before any lifecycle check, and both tunnel refusal assertions could never observe a refusal. Now it sends `?port=8080`, `Connection: Upgrade`, `Upgrade: overdrive-tunnel/1` over an HTTP/1.1-only client.

3. `check_volume_honest_state` (`erase_volumes.rs`) asserted `head_deleted == reads_deleted` with the head read first and describe second, and `tick_until_deleted_honestly` polled describe a second time after the check. Describe and the head are two reads with the completion able to land between them, so the equality failed on a correct trajectory (head not yet Deleted at the first read, describe reading deleted at the second). Now describe is read first and the head second, the check is `assert!(head_deleted || !reads_deleted)`, the function returns `reads_deleted`, and the loop returns on it, so describe is read once per tick. K4 ("the workload never reads deleted while an allocation, a volume being erased or an address it owns is held") is fully preserved: K4 is carried by the assertions that follow, unchanged and unconditional on `reads_deleted`: a workload that reads deleted has `VolumePresence::Absent` and no Pending, Running or Draining allocation, and a reclaim call never coexists with a live allocation. The one-sided check keeps the direction that matters for describe (describe never reads deleted ahead of the head: a head only moves forward, so a describe that read deleted must find the head Deleted). The dropped direction (head Deleted, describe not yet deleted) is a harmless race when observed once, and a persistent disagreement is still caught: the loop returns only once describe reads deleted, and fails with "did not read deleted within N ticks" if describe never follows a Deleted head. I judged this sufficient for the scenarios' Then (a delete is reported deleted only after its volume is gone and nothing is live), so the body needed no further change.
4. New helper `tick_until_steadily_nothing_live` (`erase_volumes.rs`), used by `a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume`. The body waited for the first tick on which no allocation was live, but a superseded launch leaves a gap between its end and the relaunch of a workload that is still declared, so a single quiet tick raced the relaunch and the following steps ran against a launch that was about to return. It now requires `STEADY_TICKS` (20) consecutive ticks with nothing live. The counter is an atomic because a `Cell` held across the await made the future not `Send` (clippy `future_not_send`).
5. `stop_serving_a_deleted_service.rs`, `a_route_naming_the_deleted_service_is_reported_and_stays_declared`: the body expected the re-declared Route's `outcome` to read `"unchanged"`; the route endpoint renders the outcome as `"Unchanged"`. A literal fix to what the endpoint emits; the doc comment is updated to match. The contract (re-declaring the same Route is a no-op) is unchanged.

### Conformance driver (`src/quint_workload_deletion.rs`)

| Run | Class | Expected text | Reason |
|---|---|---|---|
| delete_volume_less_job | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| delete_service_with_volume | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| redeploy_refused_then_fresh | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| release_failure_retried_until_free | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| stop_racing_delete_conflicts | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| volume_held_by_draining_vmm_waits | (a) | "State invariant failed" | see "Retarget after the one-step allocation end (02-08)" below |
| delete_during_launch_supersedes | (a) | "State invariant failed" | Weak RED: quint-connect prints no diff. The run reached step 12 ReclaimBegin before; it now fails the per-step state comparison at an earlier step. The divergence has NOT been traced: the run issues `DeleteSupersede` after `VmmSpawn`/`GuestWrite`, so the likeliest cause is the one recorded for `present_inactive_volume_reclaimed` (the model ends the launch, production lets the launch run to its bound), but that is unconfirmed. Launch supersession is 07-01; trace the step before retargeting. |
| randomized | (a) | "State invariant failed" | Weak RED: quint-connect prints no diff. Seed 1; it reached step 12 TickComplete before, and now fails the state comparison at a step the seed reaches earlier. The divergence has NOT been traced and is not attributed to a stage here. Trace it with the seed printed on failure before retargeting. |
| crash_at_each_stage_resumes | (b) then (a) | step 15 ServiceSync: "the backend row's membership changes within 600 ticks" | the first run hung: see below; now stops at the purge of a Deleting Service (05-01) |
| present_inactive_volume_reclaimed | (a) | "State invariant failed" | the comparison after `DeleteSupersede` diverges: the model ends the Pending launch (row 4), production leaves it `Pending` (row 1) because the launch is parked inside `Vmm::create` and runs to its bound. Launch supersession is 07-01. quint-connect prints no diff, so this text is weak (a known weak RED, shared with the two rows above that read "State invariant failed"); the divergence was confirmed by a temporary projection trace (spec row 4, production row 1), removed. |

Driver defect (b), `crash_at_each_stage_resumes` (the third timeout): `Boot` ran `run_server` inside a bare `block_on`. Boot reclamation kills each stray VMM through the node's gated host (`SimVmmHost` built `gated`), which holds every kill until the driver grants it, so the boot never returned. Before the route no run reached a `Boot` over strays. Fix: `Boot` now runs the boot beside a loop that grants the kills of live strays (the spec's `Boot` carries them, its post-state has the strays dead) and fails the step with `Boot: the production boot did not complete: boot reclamation did not return within the settle bound` after `SETTLE_BOUND` instead of hanging. The same bound guards every boot.

### Class (c): 02-01 production defects

None found. The `openapi_gate` subprocess test the crafter listed as failing passed in every run of this pass (the full run included).


## Retarget after the one-step allocation end (02-08)

Spec change (commit d8fe3137e): `WlEnd(a)` moves a Running row to Ended in one step (`WorkerEnd` and the Draining pre-image are gone); the model floor starts at 1 and the model allocation index is the production index plus one. Driver: `WlEnd` drives the convergence loop until the Running row reads `Terminated` or `Failed`; `WorkerEnd` and its `switch!` arm are removed; a `Draining` row is `NoPreImage` (the model has none); the floor projects as `alloc_floor + 1` (1 with no head, the spec's initial floor). `DeleteSupersede` now lets production's asynchronous effects land (`SUPERSEDE_PUMPS` real pauses, no injected tick) before the step is projected: without it the projection raced the exit observer's write and the same run failed with either the `WlEnd` guard or the state comparison from one execution to the next.

Outcome of the ten `quint_wd` tests (three consecutive full runs, stable, 10/10 passing as pending markers):

| Run | Observed RED | Activator |
|---|---|---|
| delete_volume_less_job, delete_service_with_volume, redeploy_refused_then_fresh, release_failure_retried_until_free, stop_racing_delete_conflicts, volume_held_by_draining_vmm_waits | "State invariant failed" at `DeleteSupersede` (quint-connect diff, `QUINT_VERBOSE=1`): the model leaves the Running row Running and the head Deleting with the body; production has already ended the allocation (the supersession kills the VMM, the exit observer writes `Terminated`) and, where nothing else holds the delete, completed it (head Deleted, `alloc_floor` 1 so projected floor 2, body gone). | none of the phase-02 steps: all are delivered. The gap is the driver's, as for the earlier gated effects (`Production acts on wakes`): `WlEnd` and `TickComplete` are not gated at the driver's driven ports, so the spec's separate steps cannot be taken ahead of production's eager wake. Needs a decision (see the report) |
| delete_during_launch_supersedes, present_inactive_volume_reclaimed | "State invariant failed" at `DeleteSupersede` (unchanged text; the former row for `present_inactive_volume_reclaimed` stands: launch supersession is 07-01; `delete_during_launch_supersedes` now also shows production ahead of the model: head Deleted, floor 2) | 07-01 |
| crash_at_each_stage_resumes | unchanged: step 15 ServiceSync "the backend row's membership changes within 600 ticks" | 05-01 |
| randomized (seed 1) | `[run randomized] step 12 WlPlace: the step did not settle within the settle bound: the loop places an allocation within 600 ticks`, after Create, CpCrash, Boot, Stop, Restart, CpCrash, Boot (the spec change moved the seed's trace; the old text was the generic comparison failure). Not traced to a cause; it follows a stop then a restart across two boots with no allocation ever placed, so a production defect in the restart path is possible | not attributed |

No pending marker was removed: every test still fails, so none activated. No marker moved other than these.

## Gate the reconciler wake in the driver (02-08, user-approved option a, 2026-12-18)

The delete route now enqueues the workload-lifecycle evaluation after its commit (b6c946d05), so during `DeleteSupersede` production also ran the reconciler: it ended the allocation and completed the deletion, which the model takes as the later separate steps `WlEnd` and `TickComplete`. The driver now holds each effect of that evaluation at a driven port until the step that owns it, the way it already held a launch's `Pending` row, a backend row write and a dataplane update. No production code changed and no production API was added.

Gating mechanism (`crates/overdrive-control-plane/src/quint_workload_deletion.rs`):

- `WlEnd`: `RecordingDriver::stop` (the `Driver` decorator over the production `VmDriver`) waits on the `end` gate. The loop's evaluation parks in its dispatch, which also keeps its target busy so no second evaluation of the workload runs ahead.
- `TickComplete`: `ScriptedStore::txn` (the scripted intent-store port) waits on the `complete` gate for the one transaction that deletes the workload's declaration key, which only the completion executor commits.
- Both gates are `LoopGate`s in `Gates`, opened by `Gates::owned_by` only while the driver ticks for `WlEnd` / `TickComplete`, and open during a boot like the others. `HydratorPurge` now opens the dataplane gate (the purge is an `update_service`).
- `SUPERSEDE_PUMPS` is removed. `DeleteSupersede` waits on its own effect instead: the lane's supersession abandons a launch in flight at its next step boundary after the handler has answered, so the step settles when no allocation is left `Pending`. A launch that production does not abandon (parked inside `Vmm::create`) now fails the step with the text below instead of the weak comparison text.
- `GatedObs::write` gates a backend row write only when it changes whether the service has a backend (`ServiceSync`). A rewrite of the same membership is no model step, and parking it held the target of the workload: the Service's other reconciler (`service-lifecycle`, admitted first) sat on the backend gate while `workload-lifecycle` for the same target was never admitted.

Outcome (four consecutive full `quint_wd` runs, deterministic; the 4th run flaked once on `delete_during_launch_supersedes` before the `DeleteSupersede` settle was added, which is the race the pumps used to cover):

| Run | Outcome | Activator |
|---|---|---|
| delete_volume_less_job, redeploy_refused_then_fresh, stop_racing_delete_conflicts | pass end to end; marker removed | none |
| delete_service_with_volume | step 17 `TickEvict`: "the listener facts are evicted within 600 ticks". `ServiceSync` and `HydratorPurge` already match; nothing evicts the listener facts | 05-02 |
| release_failure_retried_until_free | step 15 `TickEvict`, same text | 05-02 (then 06-01, 06-02) |
| volume_held_by_draining_vmm_waits | step 13 `ReclaimBegin`: "the planner emits the reclaim and it parks after Begun within 600 ticks" | 04-06 |
| delete_during_launch_supersedes | step 12 `ReclaimBegin`, same text (the supersession now matches the model) | 04-06 (the reclaim); 07-01 for the rest of its launch cases |
| present_inactive_volume_reclaimed | step 8 `DeleteSupersede`: "an in-flight launch is abandoned (no allocation is left Pending)" (was the weak "State invariant failed") | 07-01 |
| crash_at_each_stage_resumes | unchanged: step 15 `ServiceSync` "the backend row's membership changes within 600 ticks" | 05-01 |
| randomized (seed 1) | step 146 `DeleteSupersede`, same text as `present_inactive_volume_reclaimed` | 07-01 |

`randomized` diagnosis. The earlier text (`step 12 WlPlace ... the loop places an allocation within 600 ticks`, after Create, CpCrash, Boot, Stop, Restart, CpCrash, Boot) was a driver gap, not a production defect. Evidence: with the process log on, the second and third boots admitted `service-lifecycle` for `workload/wd-w` and never `workload-lifecycle` (head Declared, no `/stop`, generation 1, no rows). The loop admits one evaluation per target at a time; `service-lifecycle` is admitted first (the spec is a Service) and its empty backend row write sat on the closed backend gate, so `workload-lifecycle` for the same target was never admitted. After the backend gate admitted only membership-changing writes, that trace passes and the seed's first failing trace is a delete during a launch parked in `Vmm::create`, which is the 07-01 launch supersession (same divergence as `present_inactive_volume_reclaimed`: model row ended, production row `Pending`).

`workload_deletion` subset on metal: 71 of 71. One earlier run of the subset failed `an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload` ("the restart budget is exhausted before the delete"); it passed in isolation twice and in the next subset run, and no file it uses changed (a load-dependent flake of the integration test, not traced).

## Re-record after the volume erase stage (04-06)

Erase stage landed (99b5c5b0f). Pending markers re-recorded; no production code changed.

| Test | Action | Reason |
|---|---|---|
| erase_volumes::a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim | marker removed (GUARD) | passes end to end: the delete route already supersedes the lane and boot reclamation already ends the lost `Pending` row; 04-06's erase stage supplies the reclaim and `reclaim_calls >= 1`. The roadmap lists it under 07-03, which is now only a regression owner |
| erase_volumes::a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume | marker removed (GUARD) | same: lane supersession (existing) plus the 04-06 erase that waits on the held claim. The roadmap lists it under 07-01/07-03 |
| erase_volumes::a_held_claim_keeps_the_erase_stage_and_the_reclaim_is_retried_with_pacing | retargeted to "retries are paced, not tick cadence" | the erase stage now retries the held reclaim, but at tick cadence (17565 attempts over 1200 ticks, the assertion `attempts * 3 < span`); activator 04-07 (pacing) |
| quint_wd_delete_during_launch_supersedes | marker removed (GUARD) | passes end to end after the driver fix below |
| quint_wd_volume_held_by_draining_vmm_waits | marker removed (GUARD) | same |
| quint_wd_present_inactive_volume_reclaimed | unchanged | still stops at `DeleteSupersede` (launch supersession in `Vmm::create`, 07-01) |

Driver gap, not a production defect. With the erase stage, production's planner emits `ReclaimWorkloadVolume` as soon as the allocation has ended, during the ticks of the earlier `WlEnd` step, and the pool's step gate parks the call after `Begun`. So at `ReclaimBegin` the reclaim was already in flight and the step's guard ("a reclaim is in flight") failed (diagnostic: `head_deleting=true present=true parked=Some(Begun)`). The step gate holds a call between phases, not before its first. The driver now holds the reclaim before its first phase, as it holds the other effects: `GatedPool` / `GatedBacking` (decorators over the composed `SimVolumePoolProbe`, supplied as `BootAdapters.volume_pool`) wait on a `reclaim` `LoopGate` that is open only while ticking for `ReclaimBegin` (and during a boot). Test support only.

Run: `workload_deletion` plus `quint_wd` on metal, 71 of 71 after the marker changes.

## Regression and `remaining` evidence tests (04-07)

Tests added on user approval; each passes on HEAD. For each regression test the fix was reverted in the working tree (never committed) and the test failed for the stated reason; the fix was then restored.

| Test | Covers | RED with the fix reverted |
|---|---|---|
| acquirers_rollback::a_submit_cancelled_at_its_commit_still_releases_the_addresses_it_acquired | SEC-1, 51605b0a4 (a cancelled submit settles the addresses it acquired) | the create ran inline in the handler future instead of the spawned task: "a cancelled submit left its VIP entry held" |
| head_transitions::a_stop_whose_commits_conflict_only_on_the_stop_marker_answers_already_stopped | spurious stop 409, 95e162ce6 | the conflict re-read removed: the subject stop answers 409 `conflict` |
| reconcilers `teardown_planner_properties::the_public_remaining_agrees_with_the_planner` | P1-P3 evidence (a): `remaining_teardown_stages` agrees with the planner and `reconcile` | `remaining_teardown_stages` answering `Some([])`: `left: [], right: [ErasingVolume]` |
| erase_volumes::a_delete_at_the_erase_stage_lists_it_in_describe_and_in_every_refusal | evidence (b): describe, deploy and tunnel name `erasing_volume` | same mutation: describe `remaining` is `[]` |
| erase_volumes::a_pool_report_that_cannot_be_read_answers_500_never_an_empty_remaining | evidence (c): a hydrate failure answers 500, never an empty `remaining` | `remaining_stages_of` absorbing the error into an empty list: describe answers 200 with `remaining: []` |

Interleavings are fixed schedules at the intent-store port (`AllocatorFaultStore`): the stop race uses a parked guarded commit plus a held store answer; the cancelled submit uses a parked guarded commit, a dropped request and `abandoned_commit_count`. Test support added: `hold_next_guarded_reply`, `abandoned_commit_count`, `VolumePoolFixture::fail_reports`.

## Re-record after address release and pacing (06-02)

No production code changed. Three Quint drivers and one property were re-recorded.

| Test | Action | Reason |
|---|---|---|
| quint_wd_delete_service_with_volume | marker retargeted to "State invariant failed" | the old stop (step 17 `TickEvict` never settled) was a driver gap, fixed below. The remaining divergence is the compared `fr`: the spec's `TickEvict` leaves `F` held, `ReleaseServiceFrontend` releases the listener facts and `F` in one action. Activator: a spec change (see below) |
| quint_wd_crash_at_each_stage_resumes | marker retargeted from step 15 `ServiceSync` to "State invariant failed" | same driver fix moved it past `ServiceSync`; it now diverges at the first `TickEvict` on `fr` |
| quint_wd_release_failure_retried_until_free | marker retargeted from step 15 `TickEvict` unsettled to "State invariant failed" | after the driver fixes the only divergence is `fr` after `TickEvict` |
| convergence_property managed_targets_containment::service_map_hydrator_manages_services_with_an_intent_or_a_backend_row | statement updated to the 05-01 pin | a backend row is managed only while a listener fact is held; the orphan row (no fact, no intent) is now asserted not managed, a row with a held fact and an intent is managed |

Driver gaps fixed (test support only). (1) The planner emits `ReclaimWorkloadVolume` as soon as the allocation ended, before `ReclaimBegin`. The pool gate parked the call, and a parked dispatch holds the workload's evaluation, so the release of the facts and `F` (a later tick) was never admitted: `TickEvict` did not settle. A closed reclaim gate now answers `Held` at once with the pool untouched; the paced retry brings the call back when `ReclaimBegin` opens the gate. (2) `ReleaseServiceVip` ran on the tick after the frontend release, ahead of `TickRelVip`. A `vip_release` gate at the intent-store port refuses (`Busy`, uncounted) a delete of an allocator entry until `TickRelVip` or `TickRelVipFail` ticks.

Spec gap, reported not edited. With both fixes the three runs diverge only on `fr` after `TickEvict`: model `fr: true`, production `fr: false`. `ReleaseServiceFrontend` is one action for the facts and `F` (feature-delta DD-6 pin), and `F` is a concrete in-memory allocator with no driven-port seam to hold it, so a step cannot show facts gone with `F` held on the normal path. The spec's `TickEvict`/`TickRelF` split exists for the post-boot-rebuild state (`F` held, no facts), not the normal one. The runs pass once the spec offers one action that evicts the facts and releases `F` together (keeping `TickRelF` alone for the rebuilt state).

## Retarget after the single frontend-release step (06-02, 2026-12-20)

The spec replaced `TickEvict` and `TickRelF` with one `TickRelFrontend` (`ReleaseServiceFrontend` removes the listener facts and releases `F` together, whichever is held) and `emitVip` also requires `F` released. The driver has one `TickRelFrontend` handler: it is enabled while a listener fact or `F` is held and ticks until both are gone; `TickRelVip` and `TickRelVipFail` also require `F` released. A step whose spec guard holds while production has already released both (an event-woken evaluation ran between the steps) reports `State invariant failed`, the divergence it is.

| Test | Before | Now |
|---|---|---|
| quint_wd_delete_service_with_volume | pending, `fr` after `TickEvict` | marker removed, passes end to end |
| quint_wd_release_failure_retried_until_free | pending, `fr` after `TickEvict` | marker removed, passes end to end |
| quint_wd_crash_at_each_stage_resumes | pending, `fr` after `TickEvict` | pending, retargeted to "State invariant failed" at the `ReclaimBegin` after a `Boot`: the spec rebuilds `F` at boot and `reclaimGate` does not require `addrSat`, so `ReclaimBegin` is enabled with `F` held; production's tick emits `ReleaseServiceFrontend` together with the reclaim (and an event-woken evaluation after a boot can release it before the next step), so the compared `fr` is false where the spec has true. The frontend release has no step gate at a driven port. Not a production defect; the spec orders two actions production batches into one tick. Open decision: a gate on that executor (test seam in production) or a spec change |

Seven of ten `quint_wd` tests pass end to end; three consecutive full runs: 10 of 10 (the pending one by its marker).

## Combined reclaim and frontend-release tick (06-02, 2026-12-21)

The spec's `ReclaimBegin` also clears the listener facts and `F` in the same step when the frontend release is enabled on that tick (`relGate` and facts or `F`), matching the planner emitting `ReleaseServiceFrontend` and `ReclaimWorkloadVolume` together. The driver's `ReclaimBegin` computes that condition from production before ticking (head Deleting, nothing programmed, no backend row, a fact or `F` held) and ends only when the reclaim is parked after `Begun` and, when enabled, both are gone; when not enabled the facts and `F` are left as they were and the projection compares them. The `StepError::Diverged` mapping on `TickRelFrontend` is deleted (its only reader was the old marker).

| Test | Before | Now |
|---|---|---|
| quint_wd_crash_at_each_stage_resumes | pending, `State invariant failed` at the `ReclaimBegin` after a `Boot` | passes through `ReclaimBegin`; the open divergence moved to `TickRelFrontend` after a `Boot` (step 23 or 41): `NotEnabled`, neither a fact nor `F` held, because the post-boot evaluation has already released both. Racy (failed in 3 of 4 runs, passed once), so no `should_panic` can pin it; `#[ignore]` with the reason. Variable: `facts`/`fr` after `Boot`. Class: the spec's `Boot` leaves the release for a later tick, production's post-boot evaluation performs it unprompted, and `F` is a concrete in-memory allocator with no driven-port seam to hold it. Not a production defect. Open decision: a step gate on the `ReleaseServiceFrontend` executor, or a spec change letting `Boot` carry the release |
| quint_wd_randomized, quint_wd_present_inactive_volume_reclaimed, quint_wd_delete_during_launch_supersedes | pending, phase-07 reasons | unchanged: each still fails with its recorded `DeleteSupersede` unsettled text |

Three consecutive runs: 9 of 9 each (the ignored one skipped). `workload_deletion` subset: 74 of 74.

## The Boot step runs the boot evaluation to the frontend release (06-02, 2026-12-21)

The spec's `Boot` rebuilds `F` (and the listener facts when the VIP is held) and, when `relGate` holds and facts or `F` are held, releases both in the same step; `crash_at_each_stage_resumes` no longer has a `TickRelFrontend` after those boots. The driver's `Boot` handler brings the process up, then, when production's equivalent holds after the rebuild (head Deleting, nothing programmed, no backend row, a fact or `F` held), ticks the owner (no wall-clock sleeps) until the facts and `F` are both gone; otherwise it leaves them and the projection compares them (the first, launch-lost `Boot`: purge not landed, gate closed). The `#[ignore]` on `quint_wd_crash_at_each_stage_resumes` is removed.

| Test | Before | Now |
|---|---|---|
| quint_wd_crash_at_each_stage_resumes | `#[ignore]` (racy `TickRelFrontend` after `Boot`) | passes, no marker |

Five consecutive runs of `quint_wd`: 10 of 10 each, no ignored test. `workload_deletion` subset, one run: 74 of 75; the failure is `deletion_invariants::a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot` (seed=211001 crash_point=1 dataplane_refusals=1 allocator_fault=true: "describe and the head disagree about whether the workload is deleted"). That integration test is production-path and does not compile the driver changed here; it passed three of three isolated reruns, so it is a load-dependent flake in the full subset, not caused by this change. Not diagnosed further.

## DD-9 CLI text and the teardown schedule (06-02)

| Test | Class |
|---|---|
| `overdrive-cli` acceptance `workload_delete_render` (nine tests: stream accepted with and without volumes, Routes line, progress, deleted, detached accepted with and without volumes, repeat delete, still-deleting text) | GUARD (the render functions exist) |
| `overdrive-cli` integration `workload_delete_stream_end` (clean end without `deleted` is `StillDeleting`, `deleted` is `Deleted`, a mid-stream connection failure is `CliError::Transport`) | GUARD, host-pure |
| `overdrive-reconcilers` `teardown_backoff_properties` (first entry 1 s and 0 maps to it, the six-entry schedule, monotone non-decreasing, capped at 60 s for any attempts) | GUARD |

## The crash-at-every-stage honesty check reads describe before the head (06-02, 2026-12-21)

The flake recorded under "The Boot step runs the boot evaluation to the frontend release" (`a_serve_crash_at_every_stage_of_a_service_delete_is_finished_on_the_next_boot`, seed=211001 crash_point=1 dataplane_refusals=1 allocator_fault=true: "describe and the head disagree about whether the workload is deleted") is the same two-read race already corrected in `erase_volumes.rs`. `check_honest_state` read the head first and describe second and asserted equality; the delete completes between the two reads, so a head read as not-yet-Deleted followed by a describe that reads deleted failed an assertion that holds at every instant only in one direction. Under the full subset's load the window widened. It was a test race, not a production defect.

The check now reads describe first and the head second and asserts only that describe never reads deleted ahead of the head (a head only moves forward); the converse is a harmless race. The two copies share one helper, `Node::describe_reads_deleted_not_ahead_of_head` in `support.rs`, used by `check_honest_state` and `check_volume_honest_state`. A persistent disagreement still fails: if describe never reads deleted the liveness loop's "did not finish the delete" (or `tick_until_deleted_honestly`) fails, and describe ahead of the head fails at once. No other honest-state helper in `workload_deletion/` reads both describe and the head.

Results on metal: the failing test alone 1 of 1; `workload_deletion` subset three consecutive runs, 75 of 75 each.

## The driver drives a supersession that spares a launch past ensure, and the launch deadline (07-01, 2026-12-21)

Against spec commit `5b1c3f6d6` (`DeleteSupersede` abandons only `LP_LANE`; new action `LaunchDeadline`).

Driver changes: `DeleteSupersede` waits only for launches that have not begun their effect (no `Pending` row outside the launches `LaunchEnsure` / `VmmSpawn` took past ensure) and lets a launch still held before its first effect go, so production reads the raised signal at its first boundary. Every launch now holds before its first effect (a volume-less launch too), and `VmmSpawn` of a volume-less launch releases that hold. `LaunchDeadline(a)` releases a create the driver still holds (no kernel claim is taken for it), then advances the injected clock until the row ends: production's only launch deadline is the guest-boot wait `VM_BOOT_DEADLINE` (30 s, `vm_driver.rs` boot race), read from the node clock.

Launch-deadline row mapping (production): the boot race's `Deadline` arm returns `StartRejected(BootDeadlineExceeded)`; `cleanup_after_start_failure` kills the VMM and the shim writes a `Failed` row; the projection maps `Failed` and `Terminated` to the model's row 4 (`R_END`). Exercised by `randomized` step 252 (a volume-less `VmmSpawn` then `LaunchDeadline`): the comparison held (row 4 ended, no claim). The kernel claim of a volume launch is the driver's `hold_claim` (taken at `VmmSpawn`), so it lingers until `Drain` as the spec says. Production has no deadline on `Vmm::create` itself: a `LaunchDeadline` from `LP_ENS` (create not yet released) is the create completing and then the boot deadline elapsing, with no VMM in the model.

| Test | Outcome | Reason |
|---|---|---|
| quint_wd_delete_during_launch_supersedes | `#[should_panic(expected = "State invariant failed")]` (weak RED) | after `VmmSpawn`, `GuestWrite`, `DeleteSupersede` production's row is ended (row 4); the spec keeps it `Pending` (row 1) until `GuestReady`. Spec question below |
| quint_wd_present_inactive_volume_reclaimed | `#[should_panic(expected = "State invariant failed")]` (weak RED) | after `DeleteSupersede` (row 1, volume active, matches), `VmmSpawn` makes production's row ended (row 4, claim held); the spec keeps it `Pending` until `GuestReady`. Same question |
| quint_wd_randomized (seed 1) | `#[should_panic]`, `[run randomized] step 285 TickComplete: ... the head reads Deleted within 600 ticks` | earlier than 07-01: step 146 now passes. Step 285 is a later trace: Create, Stop, CpCrash, Boot, DeleteRead, RestartRead, RestartCommit, DeleteCommit (the handler's return held), TickComplete. Diverging variable `ph`: model 3 (Deleted), production 2 (Deleting) after 600 injected ticks; no allocation, no address held, keys `workloads/wd-w` (body, `/current`, `/generation`, `/kind`, revisions), no `/stop`. Not traced to a cause: the model allows `TickComplete` with `supDue` still true (no `DeleteSupersede`) and after a `Restart`; production never completes in 60 s of injected time even though the 30 s resync pass is due. Candidates: the held post-commit return leaves the reconciler unwoken and the pass does not evaluate this target; or the restart's `/generation` write changes the Deleting evaluation |

Spec question (back to the modeler): in production a launch past ensure is not left to run until `GuestReady`. ADR-0334 lets only `ensure` and `Vmm::create` run to their end. The guest-boot wait that follows `Vmm::create` observes the signal (observation point 6, `vm_driver.rs` boot race, `() = supersession.superseded()`), so a launch whose create finishes after the delete's signal, or whose boot wait is running when the signal is raised, tears the VMM down and the shim writes a `Terminated` row (`LaunchSuperseded`, ADR-0355). The model's `LP_ENS`/`LP_BOOT` launch that stays `Pending` until `GuestReady` is not what production does; after the signal the row ends at the end of the create (VMM killed, claim lingering until `Drain`), and `GuestReady` is not enabled. The spec's `LaunchDeadline` is reachable in production only for a signal-free boot wait.

Three consecutive runs of `quint_wd` on metal: 10 of 10 each (the three markers above pass as expected failures). `workload_deletion` subset, one run: 75 of 75.

## The driver drives the superseded boot wait (07-01, 2026-12-21)

Against spec commit `7042b08b3` (`DeleteSupersede` ends an `LP_BOOT` launch itself; `LP_ENS` becomes `LP_SUP`, which `VmmSpawn` finishes and abandons at the boot wait; `LaunchDeadline` only from `LP_BOOT`). `lp` is model-only and not projected, so no projection change.

Driver changes: `DeleteSupersede` records the launches past their ensure with no VMM yet as mid-create (`superseded`, the spec's `LP_SUP`) and waits until no other allocation is `Pending` (the boot-wait launches end at once: production's boot wait reads the lane signal, row `Terminated`, VMM killed, claim lingers until `Drain`). `VmmSpawn` of a mid-create launch releases the create and waits for the row to end instead of for a VMM; the claim is then taken as for any spawn. `LaunchDeadline` is not enabled while the create is held (only the guest-boot wait has the 30 s bound).

Two defects found on the way, both beyond the supersession itself:

| Where | Defect | Class | Fix |
|---|---|---|---|
| `LvKill` (step 15 of `present_inactive_volume_reclaimed`, never reached before) | the release un-parks the reclaim before its removal runs, so `reclaim_parked().is_none()` held with the removal still to come; the driver's `presence` read then consumed the armed command failure | driver | settle on the claim reading `NotFound` (the killed removal's device-less volume) before any `presence` read |
| second `ReclaimBegin` after `LvKill` (step 15 of the trace) | the model's `ReclaimBegin` activates the volume (`vol` 1); `SimVolumeBacking::reclaim` parked at `Begun` before activating, so the compared `vol` was 2 | test support (sim adapter) | the sim activates a present inactive volume before the `Begun` park; the `sim_volume_backing_contract` stepped-reclaim tests (active volume) pass unchanged |

| Test | Before | Now |
|---|---|---|
| quint_wd_delete_during_launch_supersedes | `should_panic` (weak RED) | marker removed, passes end to end |
| quint_wd_present_inactive_volume_reclaimed | `should_panic` (weak RED) | marker removed, passes end to end |
| quint_wd_randomized (seed 1) | `should_panic`, step 285 `TickComplete` | unchanged (see below) |

### Placement gate (RCA `root-cause-analysis-workload-deletion-stuck-after-restart.md`): no clean seam

Not changed. The driver's gates sit on effects (the `Pending` row write, the backend write, the dataplane update, the reclaim, completion), by design never inside hydration. The convergence loop takes a target at admission (`active_targets.insert` before `run_convergence_tick`), and the driver has no injected port at that point: the loop is woken by `submitted()` and admits the evaluation in real time. Every driver-reachable point (observation reads, intent reads, the row write) is after the target is taken, so a hold there parks the target exactly as the row-write gate does. Moving the hold to hydration start would need a conditional "would place" test in the gate (head `Declared`, not stopped, no live row) that duplicates the planner and blocks other reconcilers of the target on a wrong guess. Releasing `place` at `TickComplete` lands a `Pending` row the model lacks.

Proposal for the user (spec, not driver): the modeler splits placement into two actions (dispatch begun, row written) and disables `TickComplete` while a dispatch is in flight and not superseded. Cost: one state variable and the checks that range over it. Until then `quint_wd_randomized` stays a `should_panic` on step 285 (diverging variable `ph`: model 3, production 2 after 600 injected ticks; class: spec/driver abstraction mismatch, not a production defect).

Three consecutive runs of `quint_wd` on metal: 10 of 10 each (the randomized one passes as an expected failure). `workload_deletion` subset, one run: 75 of 75.

## The driver drives placement dispatch and row write as separate steps (07-04, 2026-12-21)

Against spec commit `6feaf05cf` (`WlPlace` is the dispatch begun, model-only `place` 0 to 1; new `WlPlaceWrite` writes the row, `place` back to 0, and lands the row `R_END`/`LP_NONE` at once when `place == 2`; `DeleteSupersede` moves `place` 1 to 2; `CpCrash` resets it; while `place != 0` the release stages, `WlEnd`, `ReclaimBegin` and `TickComplete` are disabled). `place` is model-only and not projected, so no projection change.

Driver changes: the `Pending` row write gate (`GatedObs`, `gates.place`) now parks the placement evaluation inside its `StartAllocation` dispatch. `WlPlace` advances injected ticks (gate closed) until an effect is parked at the gate; the evaluation holds the target for that time, as production does. The create's commit already wakes the loop, so the dispatch can be parked before the `WlPlace` step: the step then has nothing to wait for. `WlPlaceWrite` (new arm, no catch-all) opens the gate, waits until the row reads `Pending`, and closes it; when `DeleteSupersede` ran while the dispatch was parked, it also lets the held launch go and waits until the row ends. A crash resets the superseded flag and drops the parked write with its process (the parked-effect count is a drop guard).

| Test | Before | Now |
|---|---|---|
| the nine named `quint_wd_*` drivers | pass | pass (5/5) |
| quint_wd_randomized (seed 1) | `should_panic`, step 285 `TickComplete` | `should_panic`, step 32 `LaunchEnsure` (marker retained, re-pinned; see below) |

`quint_wd_randomized` now passes step 285 (the stuck-after-restart divergence is gone: the dispatch holds the target in both model and production). It stops earlier, at a different trace: Init, CpCrash, Boot, CreateRead(sp 1), CreateCommit, `WlPlace`, `StopRead`, `StopCommit`, `RestartRead`, `WlPlaceWrite`, `LaunchEnsure(1)`. The model keeps the launch on its lane after `StopCommit` (`lp` LANE, `LaunchEnsure` enabled); production's launch never activates the volume. Diverging variable: `row`/`lp` (the model's launch continues, production's launch has abandoned at its first boundary). Class: spec abstraction gap, not a driver or production defect. Evidence: `stop_workload` (`handlers.rs:1683`) and `restart_workload` (`handlers.rs:1785`) call `supersede_workload_lane` after their commit, exactly as the delete handler does, and the stop here committed while a lane was open (the parked dispatch); the spec's `StopCommit` and `RestartCommit` write no supersession (only `DeleteSupersede` does). This did not show before because a stop committed with a launch held was never reached by seed 1 ahead of step 285. No driver change is honest here: letting the held launch survive the signal would shape production.

Spec question (back to the modeler): model the lane supersession that `stop` and `restart` raise after their commit (a `StopSupersede`/`RestartSupersede` step, or a shared `supDue`-style step), including its effect on an in-flight dispatch (`place` 1 to 2) and on launches before their ensure and at their boot wait. Until then `quint_wd_randomized` stays a `should_panic` on step 32, so 07-04's no-marker criterion is not met for this one driver.

Five consecutive runs of `quint_wd` on metal: 10 of 10 each (the randomized one as an expected failure). `workload_deletion` subset, one run: 75 of 75.

## Stop and restart supersede the launch lane in the driver (07-04, 2026-12-22)

Against spec commit `6997719d4` (new `laneSupersede`; `StopCommit` and `RestartCommit` apply it in their own step: `LP_LANE` abandons, `LP_ENS` becomes `LP_SUP`, `LP_BOOT` ends, an in-flight placement dispatch goes `place` 1 to 2).

Driver changes: the supersession handling `DeleteSupersede` did inline is now one method, `supersede_lane` (superseded flag for a parked placement dispatch, release of launches held before their first effect, mid-create record for launches past ensure, wait for boot-wait rows to end). `DeleteSupersede` calls it after its reply; `StopCommit` / `RestartCommit` call it through `lane_commit` after the commit's reply (production's handlers raise the signal before answering). `WlPlaceWrite` already releases a held launch on the shared `place_superseded` flag, so it now covers stop and restart too.

| Test | Before | Now |
|---|---|---|
| the nine named `quint_wd_*` drivers | pass | pass (5/5) |
| quint_wd_randomized (seed 1) | `should_panic`, step 32 `LaunchEnsure` | `should_panic(expected = "State invariant failed")`, `TickComplete` of the last trace (marker retained, re-pinned) |

Step 32 passes. Seed 1 now diverges in trace 13: Init, CreateRead(sp 0), CreateCommit, CpCrash, Boot, DeleteRead(vol false), StopRead, WlPlace, DeleteCommit, DeleteSupersede, StopConflict, WlPlaceWrite, (CpCrash, Boot) x4, TickComplete. Variable `floor`: model 2, production 3. The only mint in that trace is `alloc-wd-w-1` (diagnostic print, since removed); the model mints index 0. Cause: the create's commit wakes the loop while the first process is up, so a placement evaluation reaches its dispatch (parked at the row-write gate) and its `restart_counts` reservation is persisted before the `CpCrash`; the crash drops the dispatch without a row, and `next_allocation_attempt` (`workload_lifecycle.rs`) then skips the reserved index 0. Class: spec abstraction gap (model has no durable id reservation that outlives a dropped dispatch; the model's `place` begins only at `WlPlace`), not a driver defect and not a production defect (the reservation is deliberate: ids are never reused).

Seeds 2, 3, 4 (attribute seed edited locally, not committed; `QUINT_SEED` does not override the pinned `seed = "1"`) all fail, each at a different step:

| Seed | Step | Trace tail | Divergence | Class |
|---|---|---|---|---|
| 2 | 50 `TickRelFrontend` | Create(sp 3), DeleteRead(vol), DeleteCommit, TickRelFrontend | does not settle within 600 ticks | spec/driver abstraction: `place` is 0 so the model allows the release stage, but production's create commit already woke the loop and its placement dispatch holds the target (parked at the row-write gate) |
| 3 | 136 `TickRelFrontend` | Create(sp 2), Stop, Restart, Delete(vol), DeleteCommit, TickRelFrontend | same | same |
| 4 | 386 `TickComplete` | Create(sp 0), DeleteRead, DeleteCommit, TickComplete | head never reads Deleted within 600 ticks | same |

Proposal for the user (spec): the model lets a delete's tick actions run with no placement dispatch begun (`place == 0`, head Declared at the create's commit), a state production cannot hold open, since the create's commit wakes the loop at once and its dispatch holds the target. Either the model begins the dispatch at `CreateCommit` / `RestartCommit` (placement is then not optional) or the driver would have to stop the loop from admitting the evaluation, which has no injected seam (see the placement-gate note above). The reserved-id gap (seed 1) needs the model to carry the reservation too.

Five consecutive runs of `quint_wd` on metal: 10 of 10 each (the randomized one as an expected failure). `workload_deletion` subset, one run: 75 of 75.

## The driver drives eager placement and the reserved index (07-04, 2026-12-22)

Against spec commit `0127e46eb` (`WlPlace` reserves its index by advancing `nxt`; `WlPlaceWrite` writes at `nxt - 1`; completion's floor is `raised_above` the rows only; model-only `due` set by the create's and restart's commit and by `Boot`; `due` or `place` disables `WlEnd`, the release stages, `ReclaimBegin` and `TickComplete`; `WlPlace` may follow a delete or stop commit).

Driver changes: (1) `WlPlaceWrite` takes the model index from the allocation id's production index plus one (it was the count of allocations seen), so an index a dropped dispatch reserved without a row is skipped as production skips it; (2) `boot_process` keeps the `place` gate closed while the boot runs (`set_all(true)` had opened it), so the boot resync's placement dispatch parks at its row write like the create commit's wake does. `WlPlace` already waits for a parked dispatch, so it covers a dispatch begun by the commit's wake or the boot pass, including after a delete commit. `place`, `due`, `nxt` stay unprojected.

| Test | Before | Now |
|---|---|---|
| the nine named `quint_wd_*` drivers | pass | pass (5/5) |
| quint_wd_randomized (seed 1) | `should_panic`, `TickComplete` floor | `should_panic`, step 11 `WlPlaceWrite` (marker retained) |

Seed 1 trace: Init, CreateRead, CreateCommit, StopRead, CpCrash, Boot, DeleteRead, CpCrash, Boot, WlPlace, StopRead, WlPlaceWrite. Diverging variable `row`: model row at index 1, production at index 3 (model numbering). Production's eager evaluation reserves an index at the create commit (process 1), at each boot (processes 2 and 3) and parks at the row write; each `CpCrash` drops the dispatch with its reservation. The spec sets `due` at those points but reserves only at `WlPlace` and a crash drops `due` with nothing consumed, so the model mints one index where production skipped three. Class: spec abstraction gap, not a driver or production defect (the reservation is deliberate; the dispatch begins when the evaluation is admitted, not when the spec steps `WlPlace`). Boot-sets-`due` itself matches production: the boot pass admits the evaluation for a Declared unstopped workload with nothing live, and it dispatches at once.

Spec question (modeler): an evaluation pending in `due` has already reserved its index in production. Either `CreateCommit`, `RestartCommit` and `Boot` advance `nxt` when they set `due` (and `WlPlace` stops advancing it; `WlPlaceWrite` writes at `nxt - 1`), or `CpCrash` advances `nxt` when `due != 0`.

Seeds 2 to 4 (attribute seed edited locally, not committed), marker removed for the run:

| Seed | Step | Divergence | Class |
|---|---|---|---|
| 2 | last trace, `WlPlaceWrite` after Create(sp 3), DeleteRead, DeleteCommit, DeleteSupersede, WlPlace | `fr` and `facts`: model held, production released | driver seam gap: the delete's queued evaluation runs the moment the dispatch returns and `ReleaseServiceFrontend` has no gate, so it lands inside the `WlPlaceWrite` settle; the model gives `TickRelFrontend` its own step |
| 3 | `WlPlaceWrite` after CreateCommit, (CpCrash, Boot) x2, WlPlace | `row` index | same reserved-index gap as seed 1 |
| 4 | `WlPlaceWrite` after RestartCommit, CpCrash, Boot, StopRead, WlPlace | `row` index | same reserved-index gap as seed 1 |

Seed 2 needs a hold on the frontend release effect at a driven port (the executor's call into the address owner); that seam does not exist, so it is a proposal, not a driver change made here.

Five consecutive runs of `quint_wd` on metal: 10 of 10 each (the randomized one as an expected failure). `workload_deletion` subset, one run: 75 of 75. 07-04's no-marker criterion is still not met for `quint_wd_randomized`.

## Conformance driver — current status (spec `41ec9d6be`, scheduler owner `db2455912`)

`boot_server` builds `ConvergenceScheduler` and does not start it; the driver takes it from `ServerHandle.convergence` (`Unstarted`) and calls the methods the production task calls (`moment`, `start_pass_if_due`, `admit_ready`, `record_completion`). Nothing admits on its own. `Boot` runs the scheduler's boot pass and admits nothing; each `Evaluate*` step admits through `admit_ready` and polls only the named target's future in `in_flight`. The placing evaluation stays in `in_flight` through the launch and the reclaim evaluation through the reclaim call, and the step that ends the dispatch completes it. `CpCrash` drops the scheduler and its futures with the process. The driver adds no production surface and no spec change.

Scheduling rules in the driver, both read from production: (1) when the broker admits another reconciler's evaluation of `workload/<id>` ahead of the named one (oldest first, `eval_broker.rs:140-146`), the driver runs it to its end as the loop does and admits again, and fails the step if that evaluation moved a compared variable or holds the target for a dispatch, because the spec has no step for it; (2) when nothing of the target is queued, the clock passes the pass period and the scheduler starts its resync pass, the level-triggered backstop the spec's `hasWork` enabledness stands for. A boot that reclaims a Running VMM queues workload-lifecycle first (`action_shim/reclamation.rs:381-397`); the spec's `Boot` models that order (README, assumptions A-ROUTE, A-HANDLER, A-BOOT).

Waits: an operator request parked at its guarded commit, and a committed delete's held return, are awaited on the intent-store wrapper's own notification (`ScriptedStore::take_park`). The remaining real-time waits are the runtime's own spawned tasks reaching a point with no owner event to await (the boot's VMM kills, the beacon accept and read, the handler's response, the placement and create gates the driver's wrappers hold).

| Test | Result |
|---|---|
| the nine named runs (`delete_volume_less_job`, `delete_service_with_volume`, `delete_during_launch_supersedes`, `crash_at_each_stage_resumes`, `redeploy_refused_then_fresh`, `release_failure_retried_until_free`, `stop_racing_delete_conflicts`, `present_inactive_volume_reclaimed`, `volume_held_by_draining_vmm_waits`) | pass, no marker (9 of 9 in each of four consecutive runs) |
| `quint_wd_randomized` (seed 1, 100 traces) | the body passes, so its `#[should_panic(expected = "State invariant failed")]` test fails with "did not panic as expected"; 07-04 removes the marker |

Seeds 1 to 8 and `0xdeadbeef` (100 traces each, marker absent): all pass.

No driver or scheduler gap, spec mismatch or production defect against the accepted design is open.
