# RED classification — refuse-delete-of-a-routed-service (DISTILL)

Run on metal, native substrate, 2026-12-27 (`cargo xtask metal run -- cargo nextest run ... --features integration-tests`).

- `overdrive-system-conformance`, `-E 'binary(~route_)'`: `Summary [57.676s] 30 tests run: 30 passed, 0 skipped` (27 new route tests plus the three pre-existing `route_service_identity` tests).
- `overdrive-cli` and `overdrive-control-plane`, `-E 'test(route_withdraw) | test(public_ingress_gateway) | test(openapi_delete_surface) | test(workload_delete_cli_surface)'`: `Summary [191.258s] 55 tests run: 55 passed, 2177 skipped`.
- `cargo check --all-targets --features integration-tests` and `cargo clippy --all-targets --features integration-tests,kvm-tests -- -D warnings` on the three crates: clean. `cargo xtask placement-lint`: clean. `cargo xtask conformance-lint`: clean.

"Passed" means: a pending test passed under `#[should_panic(expected = ...)]` (RED; the `expected` substring is the assertion message the body produces today, so a setup or fixture failure with another message would fail the test); a guard passed with no marker. No test is BROKEN (no import, fixture or setup failure).

## Conformance (`tests/conformance/tests/`)

| Test | Class | Semantic RED (what is missing today) |
|---|---|---|
| route_reference_delete_refusal::a_delete_of_a_service_a_route_names_is_refused_and_writes_nothing | RED | the delete is accepted (200) instead of 409 `workload_named_by_route` |
| route_reference_delete_refusal::after_the_route_is_withdrawn_the_same_delete_is_accepted | RED | the first delete is accepted while the Route is declared |
| route_reference_delete_refusal::a_route_naming_another_workload_does_not_affect_the_delete | GUARD | n/a |
| route_reference_delete_refusal::the_refusal_holds_with_the_volumes_flag_and_on_the_streaming_lane | RED | the `volumes=true` delete is accepted, no refusal on either lane |
| route_reference_delete_refusal::an_accepted_delete_answers_without_a_routes_field_on_both_lanes | RED | the accepted answer carries `routes` |
| route_reference_delete_refusal::a_delete_with_the_gateway_enabled_and_no_route_declared_is_accepted | GUARD | n/a |
| route_reference_delete_refusal::a_delete_on_a_node_without_the_gateway_is_unchanged | GUARD | n/a |
| route_reference_delete_refusal::stop_and_restart_of_a_routed_service_are_unaffected | GUARD | n/a |
| route_reference_delete_refusal::the_route_refusal_precedes_the_volumes_flag_refusal | RED | the answer is `volume_requires_flag`, the Route is not consulted |
| route_reference_admission::a_route_naming_a_workload_that_was_never_declared_is_refused | RED | the Route is accepted (201) |
| route_reference_admission::a_route_naming_a_deleting_service_is_refused | RED | the Route is accepted |
| route_reference_admission::a_route_naming_a_deleted_service_is_refused | RED | the Route is accepted |
| route_reference_admission::a_route_naming_a_job_is_refused | RED | the Route is accepted |
| route_reference_admission::a_route_naming_a_listener_the_service_does_not_expose_is_refused | RED | the Route is accepted |
| route_reference_admission::a_route_naming_a_declared_service_and_its_listener_is_accepted | GUARD | n/a |
| route_reference_admission::a_freshly_deployed_service_and_a_stopped_service_are_admissible | GUARD | n/a |
| route_reference_admission::a_different_route_with_a_bad_target_is_refused_as_a_slot_conflict_not_as_a_bad_target | GUARD | n/a (slot conflict exists today; guards admission ordering once admission lands) |
| route_reference_admission::replacing_the_live_route_with_a_bad_target_is_refused_and_the_live_route_stays | RED | the replacement is accepted (`Replaced`) |
| route_reference_admission::after_the_delete_completes_and_the_id_is_deployed_again_a_route_naming_it_is_accepted | RED | the Route naming the Deleted id is accepted |
| route_reference_races::a_delete_that_loses_to_a_route_declared_in_the_same_moment_is_refused | RED | the held delete commits after the Route apply (its commit does not require the Route set): assertion `the delete that lost the race to a Route declaration must be refused` |
| route_reference_races::a_route_that_loses_to_a_delete_committed_in_the_same_moment_is_refused | RED (precondition timeout) | the owner's apply is a plain `put`, never a guarded `txn`: `the owner's Route apply must be a guarded commit, but no guarded commit was held before the delete` |
| route_reference_races::a_route_held_across_a_delete_and_a_redeploy_is_judged_against_the_new_incarnation | RED (precondition timeout) | same fact, own string: `... but none was held across the delete and the redeploy` |
| route_reference_races::a_delete_whose_commits_conflict_twice_on_the_route_set_answers_the_delete_specific_conflict | RED (precondition timeout) | the delete does not `Require` the Route-set row, so no second guarded delete commit follows the Route-set change: `the delete must require the Route-set row, but no second guarded delete commit followed the Route-set change` |
| route_withdrawal::withdrawing_the_live_route_ends_its_public_exposure | GUARD | n/a (endpoint exists today) |
| route_withdrawal::withdrawing_when_no_route_is_declared_reports_unchanged | GUARD | n/a |
| route_withdrawal::withdrawing_a_different_route_id_is_refused_and_the_live_route_stays | GUARD | n/a |
| route_withdrawal::withdrawing_on_a_gateway_disabled_node_answers_gateway_disabled | GUARD | n/a |
| route_withdrawal::a_malformed_route_id_is_refused_by_validation_naming_the_id_field | GUARD | n/a |

## Control plane (`crates/overdrive-control-plane/tests/integration/openapi_delete_surface.rs`)

| Test | Class | Semantic RED |
|---|---|---|
| openapi_delete_surface::the_delete_response_and_event_schemas_carry_no_routes_property | RED | both schemas carry `routes` |

## CLI (`crates/overdrive-cli/tests/`)

| Test | Class | Semantic RED |
|---|---|---|
| acceptance::route_withdraw_cli_surface::route_withdraw_parses_the_id_as_typed_without_validating_it | GUARD (green on the declarative clap scaffold) | n/a |
| acceptance::route_withdraw_cli_surface::a_withdrawn_route_renders_the_withdrawn_line_then_the_endpoint | RED | `render::route_withdrawn` is a RED scaffold |
| acceptance::route_withdraw_cli_surface::an_already_withdrawn_route_renders_the_replay_line_then_the_endpoint | RED | same |
| acceptance::workload_delete_render::an_accepted_delete_renders_no_routes_still_declared_line | RED | the accepted event renders `Routes still declared (not withdrawn): route-a` (message `an accepted delete must not render a Routes still declared line`) |
| integration::route_withdraw_error_mapping::a_withdrawn_answer_is_a_withdrawn_output_for_the_typed_id | RED | `commands::route::withdraw` is a RED scaffold |
| integration::route_withdraw_error_mapping::an_unchanged_answer_is_an_unchanged_output_not_an_error | RED | same |
| integration::route_withdraw_error_mapping::a_conflict_answer_is_the_typed_status_error_with_the_servers_body | RED | same |
| integration::route_withdraw_error_mapping::a_gateway_disabled_answer_is_the_typed_status_error | RED | same |
| integration::route_withdraw_error_mapping::a_malformed_route_id_is_sent_as_typed_and_the_servers_validation_error_is_returned | RED | same |
| integration::route_withdraw_error_mapping::an_unreachable_endpoint_is_a_transport_error_naming_it_as_deploy_renders_it | RED | same |

### Race tests and precondition timeouts

The three race tests marked "precondition timeout" cannot reach a later assertion today: their interleaving needs a guarded commit that production does not yet issue (the owner's apply is a plain `put`; the delete does not `Require` the Route-set row), so the only RED reachable is the bounded wait for the held commit. Each carries its own `expected` string naming the missing production fact, so one cannot pass for another's reason. The incarnation test's body also asserts the pinned refusal ("Service 'api' does not expose listener 8080/tcp") once the commit exists, which a stale admission would fail.

### Added 2026-12-27

Two tests added on the user's approval; both ran on metal (native): `2 tests run: 2 passed, 428 skipped` (the guard passes plainly, the render test passes under `#[should_panic]`); clippy `-D warnings` on `overdrive-system-conformance` and `overdrive-cli` (`--all-targets --features integration-tests,kvm-tests`) and `placement-lint` clean. The render test reads `DeleteEvent` from its JSON wire form with a `routes` member, so its body compiles unchanged after DELIVER removes the field (serde ignores the unknown member) and passes once the line is gone. The detached `DeleteOutput` render has no such form (a plain struct built with `routes`), so it is not covered by a pending test; DELIVER edits the existing `detached` helper and the old line-asserting test (`a_streaming_delete_names_the_routes_that_stay_declared_on_the_next_line`), which asserts the superseded behaviour and is removed with the field.

### CLI pending tests

The CLI handler and render pending tests are RED on the scaffold marker (`RED scaffold: ... is not implemented`), the repo convention. Their bodies after the scaffold call (the typed output, the id received by the scripted server, the rendered lines with the trailing-slash `Endpoint:`) are therefore unproven until DELIVER activates them: a body bug behind the scaffold call would surface only then.

Totals: 39 tests. 26 RED-pending (conformance 16, control plane 1, CLI 9), 13 guards that pass today (conformance 12, CLI 1). 0 BROKEN.
