# RED classification: cli-tests-own-cli-surface (DISTILL, 2026-12-28)

All runs went through `cargo xtask metal run --` on the native Metal box (`substrate=native`), from this worktree. `.env` was copied from the sibling workspace `bujumbura-v1` (gitignored; it carried `OVERDRIVE_METAL_TARGET`, `OVERDRIVE_METAL_KERNEL`, `OVERDRIVE_METAL_ROOTFS`). Nothing ran on Lima or bare.

This is a test-relocation feature. The behaviour every moved test asserts already exists, so a body written for it passes today. A `#[should_panic(expected = ...)]` pending marker (`testing.md` § "RED acceptance scaffolds and activation") would therefore fail (the body does not panic), and a bare `panic!` body is forbidden. No pending scaffold is committed. Each test is classified by what is actually true of it.

## Classes

- `GREEN_ON_ARRIVAL`: authored and landed now; compiles and passes against today's code. Non-vacuity is shown by withholding the stimulus.
- `SEAM_ABSENT`: authored in full in `feature-delta.md` § "New tests (authored bodies)"; not committed, because it cannot compile until a seam the design pins exists. Its RED is the missing seam; its first DELIVER paste is GREEN, then shown RED once with its stimulus withheld (SC6, AC1.3).
- `DERIVED`: a move or split part. The source body is the oracle; RED-then-GREEN at the destination on native Metal before the source is deleted.

## Authored and landed

All in `crates/overdrive-cli/src/commands/serve.rs`, `#[cfg(test)] mod refusals_before_the_server_starts` (the probe test) and its nested `mod node_file` (the four node-file tests). Lane: **the default lane for both**, one binary (`overdrive-cli` lib tests), no `integration-tests` gate on either. Reason: both modules call `run_with_adapters` over `SimCgroupFs` and a builder that never builds, so neither starts a listener, store, subprocess or guest; the only real I/O is a `tempfile::TempDir` that is private to the process and removed on drop (the probe test already needs one for `args`), which is not shared state and finishes in milliseconds (`testing.md` § "Integration vs unit gating" is about shared or heavy infrastructure). Splitting one module across two lanes would also let a default `nextest` run silently omit four of the five refusal tests. Placement: crate default `overdrive_test_default!(host_pure)`; `placement-lint` clean.

| Test | Class | Result | Evidence (run id) |
|---|---|---|---|
| `serve_refuses_to_start_when_cgroup_fs_probe_fails` | GREEN_ON_ARRIVAL, non-vacuous | pass. RED with the probe fault withheld (stimulus only, assertions untouched): `a failed cgroupfs probe must refuse the boot with CliError::ProbeRefused, not a transport error: Transport { endpoint: "https://127.0.0.1:0", cause: "the adapters builder must not run: refused boot" }` | pass `3670bafedd945e27e7d11bb7` (integration-tests lane) and `af1fd047a06e1c6d9c3695cf` (default lane); withheld `f1693394baa59b53c929268c` |
| `node_file::sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key` | GREEN_ON_ARRIVAL, non-vacuous | pass. RED with the bad file withheld (`beacon_port = 9999`): `boot must be refused for a reserved [vsock] beacon_port by the node file, before the probe: ProbeRefused { cause: "CgroupFs probe round-trip mismatch: ..." }` | same runs |
| `node_file::sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key` | GREEN_ON_ARRIVAL, non-vacuous | pass. RED with the bad file withheld (`id = "edge-1"`): same `ProbeRefused` text | same runs |
| `node_file::sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section` | GREEN_ON_ARRIVAL, non-vacuous | pass. RED with the bad file withheld (both `client_iface` and `backend_iface` present): same `ProbeRefused` text | same runs |
| `node_file::sad_a_missing_node_file_refuses_boot_naming_the_path` | GREEN_ON_ARRIVAL, non-vacuous | pass. RED with the named file existing (empty): same `ProbeRefused` text | same runs |

**What the probe test asserts (all three sentinel assertions restored; one dropped with its reason).** (a) the `ProbeRefused` Display contains `CgroupFs probe refused` and `round-trip mismatch`, so the operator sees the probe and its substrate cause; (b) a `health.startup.refused` event carries `reason = cgroup_fs.probe` and a `cause` field containing the typed probe error text `CgroupFs probe round-trip mismatch` (not a flattened string); (c) no event whose name contains `preflight` fired; and the adapters builder never ran. Source assertions not carried, with the reason: the empty-`data_dir` and `!probe_root.exists()` checks (a `RealCgroupFs` probe-root artefact; under `SimCgroupFs` there is no probe root and nothing else in `run_with_adapters` before the builder touches `data_dir`; DESIGN row for file 10); and the `!trust_triple(..).exists()` assertion this DISTILL first added, **deleted from the probe test and from the four node-file tests**: `run_with_adapters` writes the trust triple only after `run_server`, which is reachable only through the builder, so under this seam the assertion cannot fail and is the same fact as "the builder never ran", which is asserted. DESIGN's listing of "trust triple not written" for the node-file tests is discharged by that builder assertion; stated, not hidden.

**One-off ordering proof (shown, not retained).** The "refused before probe, store or bind" ordering (`serve.rs` `run_with_adapters`: node file, then probe, then builder) was proven by a one-off edit of production code, run on Metal and reverted: the probe block was moved above `load_node_config`. Result, run `9ea9d6cae6bb13fc099f9153`: the four node-file tests FAIL with `ProbeRefused { cause: "CgroupFs probe round-trip mismatch ..." }` where `NodeConfiguration` was required; the probe test still passes (its order relative to the builder is unchanged). The edit was reverted from a saved copy (`grep -c 'SWAPPED-ONE-OFF\|WITHHELD' serve.rs` is 0; `git diff` shows no production line of `serve.rs` changed). Nothing of this is committed: no test of the swap is retained.

Other gates, on the final tree (default lane, both modules): `cargo fmt -p overdrive-cli --check` clean; `cargo xtask metal run -- cargo clippy -p overdrive-cli --all-targets --features integration-tests -- -D warnings` clean (`c9a86dcc45612c2b0c96b27a`), and with `integration-tests,kvm-tests` clean (`3117d0118567f6475f160227`); `cargo xtask placement-lint` exit 0 with no finding (`911627157355930c04db8ec4`); nextest of the five tests passes with the feature (`2079a07bc1784ae1832ceffb`) and without it (`af1fd047a06e1c6d9c3695cf`). The withheld and swap runs above were taken with the node-file module still behind `integration-tests`; the lane change removed only that `cfg` attribute, so the asserted code and the evidence are unchanged. Earlier environment note: the first nextest build of the session needed `cargo xtask bpf-build` for `target/bpf/overdrive_bpf.o`.

## Seam absent (bodies in the feature-delta)

| Test | Seam it needs | Class | Why not committed |
|---|---|---|---|
| `an_operator_interrupt_stops_a_healthy_serve_with_status_zero` (CLI-U, `serve_lifetime.rs`; strengthened to carry D30) | private `ServeLifetime::run_with` (crafter, step 08-b) | SEAM_ABSENT | does not compile; adding a scaffold `run_with` would be unrequested production surface |
| `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` (CLI-U) | same | SEAM_ABSENT | same |
| `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` (CLI-U) | same | SEAM_ABSENT | same |
| `a_scripted_tunnel_refusal_prints_nothing_to_stdout` (CLI-S, slice 03) | `common/scripted_control_plane.rs` (`Answer::Json` on the tunnel path), which slice 02 lands | GREEN_ON_ARRIVAL at slice 03 (SEAM_ABSENT today only because the helper is not yet in the tree) | the helper does not exist until slice 02; once it does the CLI behaviour exists, so the first paste is GREEN and is shown RED once with the scripted refusal withheld (a 200 upgrade answer) |
| `end_of_stdin_is_sent_to_the_connection_as_half_close`, `a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout`, `a_scripted_upgrade_then_drop_maps_to_connection_lost` (CLI-S, the three slice-09 tunnel tests) | helper A1 upgrade route (slice 09) | SEAM_ABSENT | the route does not exist; each characterises existing CLI behaviour, so GREEN on first paste |
| the `placement_lint.rs` tests of the end shape (the six unit tests and the workspace guard) | `scan_cli_sources(&sources)` without an allowlist (crafter, step 10-a) | SEAM_ABSENT | does not compile against `scan_cli_sources(&sources, allowlist)` today |
| `the_workspace_cli_tests_hold_to_the_rule` (end shape) | same | SEAM_ABSENT | additionally RED by design on any tree where a CLI file still boots the server |

Removed from the spec: `a_fail_stop_shutdown_that_ends_with_a_typed_error_is_still_drained_before_exit`. It has no source twin and covers no baseline assertion (the source never drove the error branch of the fail-stop shutdown), so it was new scope (`design.md` § "No unrequested scope"); the CLI-U lifetime tests are three, not four. The scripted lifetime handle no longer needs the typed-error ending or the `ServerShutdownError` imports.

## Derived (no new body written now)

All 174 baseline tests, grouped in `baseline-inventory.md`. The three CP and two CLI-S parts that a split creates, the table-driven `workload_describe_names_each_vm_boot_failure_cause`, the CONF part `a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id`, `vsock_density` at 3 VMs and the `vsock-density` family are derived or pinned in the feature-delta; none was run in DISTILL (no source was moved, by constraint).

## Not run, and why

- Baseline of the 174 source tests on Metal: not run (the inventory was pinned from source by instruction; the source tests are unchanged by DISTILL).
- `conformance-lint`, `dst-lint`: not run; no conformance or `core`-class source changed.
- The full suite of `overdrive-cli`: not run (DISTILL changed one file's test module; the slice-cadence rule runs the full suite per slice in DELIVER).

## DELIVER: step 01-02 (guest_public_dns, nested_virtualization_guest, vm_crash_mid_launch)

Each moved test was shown RED once with its stimulus withheld, then GREEN, on native Metal (`substrate=native`).

| Test | Stimulus withheld | RED (run `2a9f1f9d6a2fe9d8cd1c2680`) | Class |
|---|---|---|---|
| `a_vm_guest_resolves_a_public_name_through_its_default_resolver_and_connects` | the workload submission | `workload gpd-ws: a terminal allocation not reached within 120s; rows: []` | MISSING_FUNCTIONALITY |
| `the_dev_boxs_usual_names_resolve_and_a_nonexistent_name_fails_definitely_and_promptly` | same | same message, `gpd-names` | MISSING_FUNCTIONALITY |
| `an_upstream_answer_in_the_mesh_frontend_range_never_reaches_the_guest` | same | same message, `gpd-owned` | MISSING_FUNCTIONALITY |
| `with_the_upstream_unreachable_the_guest_lookup_ends_with_a_definite_error` | same | same message, `gpd-down` | MISSING_FUNCTIONALITY |
| `an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` | same | same message, `nested-probe` | MISSING_FUNCTIONALITY |
| `sad_a_plain_guest_on_an_undeclared_node_has_no_virtualization_flag_and_does_not_hang` | same | same message, `plain-probe` | MISSING_FUNCTIONALITY |
| `a_serve_crash_just_after_the_vmm_is_spawned_leaves_nothing_outside_a_scope_boot_reclaims` | `GuestWorld::kill` | panic at the `reboot follows kill or shutdown` precondition (`guest_world.rs`), then the test timed out at 600 s in teardown | MISSING_FUNCTIONALITY (the crash never happened) |

GREEN: all seven pass, Metal run `98b2bd9203d5bf138164144c` (7 passed, 19.0 s); full conformance package `66f8ba62debe82a5e50ed8ca` (50 passed).

Notes:
- The step's criterion filter `test(guest_public_dns) | ...` matches test names, not binaries, and selects nothing; the runs above use `binary(guest_public_dns) | binary(nested_virtualization_guest) | binary(vm_crash_mid_launch)`.
- The temporary edits that withheld the stimuli were reverted before GREEN.

### Slice 01 review fixes (2026-12-29)

- Dead surface removed: `GuestWorld::config_path`, the unused `TraceHistory` parameter of `boot`/`boot_with` (and the `install_global` calls that fed it in `GuestLane` and the crash test), and two of the three `VM_RUN_ROOT` copies.
- `GuestWorld::kill` returns the `AbruptServerResidue` report; the crash test asserts its `gateway` stage is `None` (gateway disabled).
- `GuestLane::wait_rows` reports the last status-request failure on timeout (`PublicApi::try_alloc_status`).
- `GuestWorld` requires a multi-thread test runtime (`boot_with` asserts it; the crash test is now `multi_thread`). Unwind probe: the crash test forced to panic right after `submit_workload` (temporary edit, reverted), Metal run `2e0607454127974b4576b4c3`: FAIL on the probe panic, in-guest run finished in 3.48 s (host half 41.1 s including guest boot); no 600 s teardown hang.

## DELIVER: step 02-01 (scripted control plane; files 1, 3, 4, 5, 11, 12; CP parts)

All runs on native Metal (`substrate=native`). Every converted CLI-S test and both CP parts was shown RED once with its stimulus withheld, then GREEN. The withheld edits were temporary and reverted from saved copies (`grep WITHHELD` over the touched files is empty).

Withheld stimulus: every scripted answer (`ScriptedControlPlane::on` made a no-op, so each unscripted request gets a 404); for the tests whose stimulus is the input, `replicas = 0` made `3`, the malformed TOML made a valid spec, and the dead endpoint `https://127.0.0.1:1` left unset (route withdraw AC1.6 and deploy (d), (e)). CP parts: the posted VM command changed to `/bin/WITHHELD`; the posted UDP listener changed to `tcp`.

| Run | Scope | Result |
|---|---|---|
| `e7870922b110a3604e8f7cff` | all 21 CLI-S tests and both CP parts, stimulus withheld | 21 FAIL on their intended assertion (CLI: `HttpStatus 404 not_scripted` where the scripted answer or the typed error was expected; CP: `/bin/WITHHELD` and `tcp` listener assertions); 2 PASS vacuously: deploy `submit_with_malformed_toml_syntax_returns_invalid_spec` (the withheld spec was still invalid) and `submit_transport_error_display_does_not_contain_raw_reqwest_token` (a 404 has no `reqwest` token) |
| `eb2f6fa743981adda2dea950` | the six `deploy` tests, malformed spec made fully valid, and `submit_transport_error_display_does_not_contain_raw_reqwest_token` given a `CliError::Transport` precondition guard | 6 of 6 FAIL |
| `6a0bda73d89d1de62cd5bd59` | GREEN, all 23 (CLI: service_kind_vm_workloads 3, deploy 6, deploy_udp 1, endpoint_from_config 1, service_submit_streaming 1, submit_jq 1, route_withdraw 4, workload_delete_stream_end 3; CP: 2) | 23 passed |

Gates: clippy `-D warnings` `overdrive-cli`, `overdrive-control-plane` (`--all-targets --features integration-tests,kvm-tests`) `88a479814958835e7319a31a`; clippy xtask `b75a5323bc73753b292cc405`; `placement-lint` `dedfc22eee225555d3f29ec6`; `conformance-lint` `4b09ecd29fe8af524032648d`; `dst-lint` `71a1186f1137aa4b929fbefb`. The GREEN run preceded a doc-attribute-only edit (`#![allow(clippy::doc_markdown)]`) on three files; clippy compiled the final tree.

Deviations from the pinned helper shape, both test support: `Answer::NdjsonThenBreak { lines }` (the delete stream's mid-stream connection failure, source test `a_connection_that_fails_mid_stream_stays_a_transport_error`, has no other expression in `Answer::{Json, Ndjson}`), and `submit_acknowledgement(workload_id, spec_digest) -> Answer` (the `POST /v1/workloads` 200 body serialised from `SubmitWorkloadResponse`, used by five files). One strengthened assertion: deploy `submit_transport_error_display_does_not_contain_raw_reqwest_token` now asserts `CliError::Transport` before its token checks, because it passed vacuously with the dead endpoint withheld. No nextest filter named the moved files, so none was deleted.

## DELIVER: step 02-02 (cluster_and_node_commands, http_client; CP part cluster_status_booted_registry)

All runs on native Metal (`substrate=native`). Each converted CLI-S test and the CP part was shown RED once with its stimulus withheld, then GREEN. The withheld edits were temporary and reverted from saved copies (no `WITHHELD` marker remains in the touched files).

Withheld stimulus: every scripted answer (`ScriptedControlPlane::on` made a no-op, so each request gets a 404 `not_scripted`); the dead endpoint `https://127.0.0.1:1` left unset (both Transport tests); `TrustCa::Matching` in place of `Mismatched` (TLS-mismatch); a valid config in place of the corrupt-base64 one (ConfigLoad). CP part: the request path changed to `/v1/cluster/info-WITHHELD`.

| Run | Scope | Result |
|---|---|---|
| `0653829795b876fddefe47b6` | the 9 CLI-S tests (3 `cluster_and_node_commands`, 6 `http_client`), stimulus withheld | 9 of 9 FAIL on the intended assertion (`HttpStatus 404 not_scripted` where the scripted answer was expected; `expected CliError::Transport ... got HttpStatus 404`; status `404` vs `400`; `expect_err` on a valid config) |
| `f2de54dbaca203938c21e121` | CP part, path withheld | FAIL: `decode the cluster status: ... EOF while parsing a value` (MISSING_FUNCTIONALITY: the booted status was never read) |
| `2e405fcf245513151ee223b7` | GREEN, the 9 CLI-S tests | 9 passed |
| `0d9799873c7a157d9bdc8245` | GREEN, the CP part | 1 passed |

Gates: clippy `-D warnings` `overdrive-cli`, `overdrive-control-plane` (`--all-targets --features integration-tests,kvm-tests`) `6b4aa9eb1fca99855c1301c8`; clippy xtask `f76d0011c8e00693d93d162c`; `placement-lint` `c259b2e4541d9d4bbe21bc67`; `conformance-lint` `e0168bd32f3f28bf5b7589c2`; `dst-lint` `83dc488edb434009e206fd5d`.

Accounting (baseline rows 11-13, 22-28): 11 split (CP `cluster_status_booted_registry` + CLI-S `cluster_status_renders_typed_output_from_scripted_cluster_info`, D2 drops `dispatched >= 1`); 12 CLI-S (D1); 13 CLI-S; 22 CLI-S (D3); 23 dropped whole (D4); 24 CLI-S (D5); 25, 27, 28 CLI-S; 26 CLI-S (D6). Covering tests for D1-D6 exist: `node_health_writer_runs_at_boot`, `observation_empty_rows`, `convergence_loop_spawned_in_production_boot`, `submit_round_trip`, `describe_round_trip`. Allowlist: 27 to 25. No nextest filter named the two files, so none was deleted. Test support: `scripted_control_plane.rs` unchanged. The CP part's `settled` read waits for `queued == 0` only, since `dispatched >= 1` is dropped (D2).

## DELIVER: slice 02 review fixes (step 02-02)

All runs on native Metal (`substrate=native`). Each changed assertion was shown RED once with its stimulus withheld (temporary edits, reverted from saved copies; none remains), then GREEN.

| Run | Scope | Result |
|---|---|---|
| `8c034e1ac7c7136748eab54d` | scripted digest replaced by a constant (`spec_digest` ignored) | 7 FAIL on `the control plane's digest is mapped unchanged` (deploy x2, deploy_udp, endpoint_from_config, http_client, submit_jq, service_kind_vm_workloads) |
| `d9c350cdba528e2909186811` | scripted outcome `Unchanged`; node list scripted empty; delete stream scripted with no lines before the break | 9 FAIL: 7 on the outcome assertion, node list `rows` `[]` vs the scripted row, delete-stream `seen` `[]` vs `[Accepted]` |
| `417a7fa83e92101a63b19b8a` | TOML written with `replicas = 4` | FAIL: `the replica count sent is the TOML's` (left 4, right 3) |
| `f28b66b727f1eb06874a4676` | CP settle condition `dispatched >= 1_000_000` | FAIL: `boot resync pass did not settle within 10s; last broker counters: queued=0 cancelled=0 dispatched=1` (the bound fires; a real boot pass dispatches 1) |
| `819dab34b1ca5483b4f04d41` | GREEN, 29 CLI tests (deploy, deploy_udp, endpoint_from_config, submit_jq, http_client, cluster_and_node_commands, route_withdraw, workload_delete_stream_end, service_kind_vm_workloads) | 29 passed |
| `997a7bb14082fa18f08fd35e` | GREEN, the 3 CP parts | 3 passed |

B-H1: the first GREEN attempt failed (runs `5afaf2aec6119cb2fdef0c18` and, on the same tree, `de2af0b1cd4f3e2cb1e085bb`): with the error queued straight behind the lines the CLI saw no event (`seen` empty). `NdjsonThenBreak` now sends the lines, waits 100 ms, then fails the connection; the pre-break `Accepted` reaches the CLI before the transport error.

Gates: clippy `-D warnings` `overdrive-cli`, `overdrive-control-plane` (`--all-targets --features integration-tests,kvm-tests`) `215c43d0690358d362b444fe`; `placement-lint` `54caf5adcf2b7766722fcb19`.

## DELIVER: step 03-01 (03-a: volume_boot_probe, nested_virtualization_restart, guest_activation_bound, nested_virtualization_admission, node_configuration, serve_probe_refusal)

Each moved test was shown RED once with its stimulus withheld, then GREEN, on native Metal (`substrate=native`), one RED run and one GREEN run over the same 16-test selection: `-p overdrive-control-plane --features integration-tests,kvm-tests -E 'binary(integration) & test(/^integration::(volume_boot_probe|nested_virtualization_restart|guest_activation_bound|nested_virtualization_admission|node_configuration)::/)'`.

RED run `55a4a316ca311ceee6ed93c4`: 16 run, 0 passed, 16 failed. GREEN run `ef59129328819b4e0516c4fb`: 16 run, 16 passed. Every RED is an assertion on the withheld behaviour (MISSING_FUNCTIONALITY), not a setup error. The stimulus edits were temporary and reverted before GREEN.

| Test (destination `crates/overdrive-control-plane/tests/integration/`) | Stimulus withheld | RED (run `55a4a316ca311ceee6ed93c4`) | Class |
|---|---|---|---|
| `volume_boot_probe::sad_a_broken_volume_pool_refuses_startup` | the broken pool (absent probe instead) | `a present but broken volume pool must refuse startup (tools_or_device_mapper_unusable)` | MISSING_FUNCTIONALITY |
| `volume_boot_probe::a_node_with_no_labelled_partition_boots_and_logs_not_composed` | the absent pool (composed pool instead) | `the boot must log volume_backing.not_composed` | MISSING_FUNCTIONALITY |
| `volume_boot_probe::guard_a_healthy_pool_boots_without_a_refusal_or_a_not_composed_event` | the healthy pool (absent pool instead) | `events.named("volume_backing.not_composed").is_empty()` fails | MISSING_FUNCTIONALITY |
| `volume_boot_probe::a_deployed_volume_workload_launches_through_the_composed_volume_pool` | the workload submission | `the launch must create the VMM through the composed pool` | MISSING_FUNCTIONALITY |
| `nested_virtualization_restart::a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching` | the first boot's nesting declaration | `the opted-in workload must be admitted while the node declares nested virtualization (nested-probe): the submit answered 409 Conflict` | MISSING_FUNCTIONALITY |
| `guest_activation_bound::a_node_shutdown_during_a_hung_guest_activation_completes_cleanly` | the workload submission | `setup: hung-shutdown never reached Running with its VMM created` | MISSING_FUNCTIONALITY |
| `guest_activation_bound::a_stop_during_a_hung_guest_activation_takes_effect_before_the_deadline` | the workload submission | `setup: hung-stop never reached Running with its VMM created` | MISSING_FUNCTIONALITY |
| `nested_virtualization_admission::sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting` | the missing declaration (file declares nesting) | `an opted-in deploy on a node that does not declare nesting is a 409` | MISSING_FUNCTIONALITY |
| `nested_virtualization_admission::sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting` | same | same | MISSING_FUNCTIONALITY |
| `nested_virtualization_admission::sad_an_explicit_false_declaration_refuses_like_an_absent_one` | the `false` declaration (`true` instead) | same | MISSING_FUNCTIONALITY |
| `nested_virtualization_admission::plain_vms_are_unaffected_on_a_node_that_does_not_declare_nesting` | the missing declaration | same | MISSING_FUNCTIONALITY |
| `nested_virtualization_admission::an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting` | the declaration (none instead) | `the submit must be admitted: 409 Conflict` | MISSING_FUNCTIONALITY |
| `node_configuration::the_node_id_and_region_in_the_file_are_the_booted_nodes` | `[node] id` | `the [node] id in the file must be the booted node's id` | MISSING_FUNCTIONALITY |
| `node_configuration::without_a_node_id_in_the_file_the_nodes_id_is_local` | the absence of `[node] id` (`edge-1` instead) | `with no [node] id the node's id must be "local"` | MISSING_FUNCTIONALITY |
| `node_configuration::the_vsock_ports_in_the_file_are_the_ports_the_node_bound` | the `[vsock]` section | `the [vsock] flow ports in the file must be the bound ports` | MISSING_FUNCTIONALITY |
| `node_configuration::a_deployed_workloads_allocation_is_placed_on_the_nodes_configured_id` | `[node] id` | `every allocation must be placed on the configured node id edge-1` (alloc on `local`) | MISSING_FUNCTIONALITY |

**S3 baseline rows.** Each resolves to a destination above or to D22:

- `volume_boot_probe` (4): the four CP tests above, names unchanged.
- `nested_virtualization_restart` (1): the CP test above. D22 drops the rendered-wording line (`does not declare it ([node] nested_virtualization)`), covered by `crates/overdrive-core/tests/acceptance/driver_start_failure.rs:221-228` with D21's test. Every other assertion is kept.
- `guest_activation_bound` (2) and `nested_virtualization_admission` (5): CP, names unchanged. The refusal asserts the 409, the typed body (`error`, `field`, message) and the 404 of the describe route (`GET /v1/allocs?job=<id>`); the VIP is read from the describe body.
- `node_configuration`: the four boot-fact tests are CP under their names. The four refusal tests are the CLI-U tests in `crates/overdrive-cli/src/commands/serve.rs` (landed and green before this step, unchanged).
- `serve_probe_refusal` (1): the CLI-U `serve_refuses_to_start_when_cgroup_fs_probe_fails` (landed before this step, unchanged). The CLI source file is deleted.

**Gates.** Every gate went through `cargo xtask metal run --`:

- CLI refusal tests, 5 of 5 pass, run `04ccffe49c7adcf1a30732cd`.
- Compile and clippy `-D warnings`, `--all-targets`:
  - `overdrive-control-plane` with `integration-tests` only (no `kvm-tests`), run `f93051d3775875f5496e0961`. This is criterion 6.
  - `overdrive-cli` and `overdrive-control-plane` with `integration-tests,kvm-tests`, run `1f4895a359e6401faa7499a3`.
  - `xtask`, run `6ab7deeee84f4cd2c3888f6c`.
- `placement-lint` `b699299e49942d5ed42a1488`, `conformance-lint` `801df06ec96c8902c222d633` and `dst-lint` `4b79e1feb320b35df396302b` exit 0.
- The `placement_lint` unit tests, including the workspace guard, pass 10 of 10, run `ec9dff4e2f33dfa0b4e0cb50`.
- The allowlist reads 21.

No nextest filter named any of the six moved files (the CLI catch-all matched them), so no filter was deleted.

## DELIVER step 03-02: tunnel refusals, walking_skeleton, workload_restart

Every test went RED once with its stimulus withheld (a temporary edit, reverted), then GREEN, on native Metal.

| Test | Stimulus withheld | RED failure (MISSING_FUNCTIONALITY) | Run |
|---|---|---|---|
| `tunnel_cli_surface::a_scripted_tunnel_refusal_prints_nothing_to_stdout` | the refusal: the scripted answer is a 200 instead of the 404/409 | status `200`, expected `404` | `c36b8dc7a206d27f2e0c4260` |
| `walking_skeleton::walking_skeleton_ws1_ws2_ws3_post_adr_0020_wire_shape` | the scripted submit acknowledgement | `HttpStatus 404 not_scripted` | `c36b8dc7a206d27f2e0c4260` |
| `workload_restart::workload_restart_for_declared_workload_returns_restart_output` | the `Restarted` answer (scripted `Resumed`) | label `Resumed`, expected `Restarted` | `c36b8dc7a206d27f2e0c4260` |
| `workload_restart::workload_restart_for_unknown_workload_returns_typed_404_and_nonzero_exit` | the 404 answer | `not_scripted`, expected `not_found` | `c36b8dc7a206d27f2e0c4260` |
| `walking_skeleton::describe_for_unknown_workload_returns_typed_http_status_404_with_actionable_message` | the 404 answer | `not_scripted`, expected `not_found` | `a2b710b135aa0fa272954aae` |
| `workload_restart::workload_restart_of_stopped_workload_returns_resumed` | the `Resumed` answer (scripted `Restarted`) | label `Restarted`, expected `Resumed` | `a2b710b135aa0fa272954aae` |
| CP `operator_tunnel_refusals::an_unknown_service_...`, `a_job_is_refused_...`, `a_service_with_no_running_instance_...` | the declared Service or Job | `404 not_found` instead of the refusal | `b0479c48fbacc543857a7e53` |
| CP `trust_triple_survives_shutdown::config_file_remains_on_disk_after_serve_shutdown` | the file (removed before shutdown) | persistence assertion | `b0479c48fbacc543857a7e53` |
| CP `operator_tunnel_refusals::a_request_that_is_not_an_http1_upgrade_is_refused_before_selection` | the non-upgrade request (the upgrade headers are sent) | `409`, expected `400` | `ce3e6948dcd4707239bd1298` |

GREEN: control plane 5 of 5, run `63b1f1fc26b19bcf1769f10a`; CLI 12 of 12 (the three files and the tunnel surface), run `4115680b43268cbecad6363f`.

**Baseline rows.** Rows 31-34 (`operator_tunnel_refusals`): the four tests are CP under their names; row 31's empty-stdout assertion is the CLI-S `a_scripted_tunnel_refusal_prints_nothing_to_stdout`, which asserts it for a scripted 404 and a scripted 409. Row 40 (`walking_skeleton_ws1_...`): CLI-S, with D12 and D29 dropping the digest and outcome, resubmit, 409, cluster status, and the race-window rows assertions (covering tests named in the OQ-4 list). Row 41: CLI-S, D13. Row 42: CP `config_file_remains_on_disk_after_serve_shutdown`. Rows 43-45 (`workload_restart`): CLI-S, D14 drops the three server outcomes.

The scripted plane's upgrade route was not needed: a non-101 JSON answer is what `open_tunnel` turns into `TunnelCliError::Refused`.

**Step 03-02 gates.** Every gate went through `cargo xtask metal run --`: clippy `-D warnings`, `--all-targets`, `integration-tests,kvm-tests`, on `overdrive-cli`, `overdrive-control-plane` and `xtask`, run `990cc8144ff21b9eb0d6c5f7`; `placement-lint` `72773082f9cb264d0f283ebc`, `conformance-lint` `132f480916cc36c2acc3eb96`, `dst-lint` `33c2217afd2edc7a80421254` exit 0; the `placement_lint` unit tests, 10 of 10, run `a5ec09534a02ddff7b299a40`. The allowlist reads 18. `walking_skeleton.rs` and `workload_restart.rs` hold no `run_server|run_with_adapters|serve::run|serve_fixture` token. `serve_with_volume_pool` and `serve_with_vm_and_volume_pool` are deleted from `serve_fixture.rs` (no caller after 03-01); `serve_with_vm` stays because the VM files still call it. No nextest filter named the three moved files, so none was deleted.

## DELIVER step 03-02 review fixes (slice 03 review, 2026-12-29)

Each changed assertion went RED once with its stimulus withheld or its source swapped (a temporary edit, reverted), then GREEN, on native Metal. Every RED is MISSING_FUNCTIONALITY: the assertion fired, not a setup error.

| Test | Change | Stimulus withheld | RED failure | Run |
|---|---|---|---|---|
| CP `nested_virtualization_restart::a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching` | B-1: the settle and the asserts require an allocation of the restarted node (id not among the first start's) that is `Failed` with the typed reason `VmNestedNotOffered` | the withdrawn-declaration cause (the typed reason required is `LaunchSuperseded`, which the restarted node's row does not carry; the first start's stale `alloc-nested-probe-0` is `Terminated` / `LaunchSuperseded` and is excluded by id) | `nested-probe never reached an allocation of the restarted node that failed for the withdrawn declaration` | `56d03b810ecb6c1046aa4886` |
| CLI-U `refusals_before_the_server_starts::serve_refuses_to_start_when_cgroup_fs_probe_fails` | F2: `data_dir` stays empty after the refusal | a store file written under `data_dir` | `a refused probe opens no store under data_dir`, left 1, right 0 | `1301db79f044774cb76b9a4d` |
| CP `operator_tunnel_refusals::a_job_is_refused_because_tunnels_need_a_vm_service` | F4: the HTTP/1.1 client is the shared `http1_client_trusting_the_trust_triple` | the HTTP/1.1 client (the shared HTTP/2 client used instead) | `(400, "validation")`, expected `(409, "tunnel_not_vm_service")` | `1301db79f044774cb76b9a4d` |
| CLI-S `tunnel_cli_surface::a_scripted_tunnel_refusal_prints_nothing_to_stdout` | F1: the scripted 404 and 409 bodies come from the control plane's own `to_response` | the refusal (scripted answer is a 200) | status `200`, expected `404` | `f2a464fa63aef15e1fc83f8a` |

GREEN, final tree: the seven touched control-plane files, the CLI-U refusals module, `tunnel_cli_surface`, `walking_skeleton` and `workload_restart`, 54 of 54 with `integration-tests,kvm-tests`, run `d693c539108aed3384ced0b6` (earlier GREEN of the same selection before the formatting touch-up: `764b9e1a8e53d030c8d33078` for the control plane, 21 of 21, and `023584a244479b644d9b123f` for the CLI, 33 of 33).

**Gates.** Every gate went through `cargo xtask metal run --`: clippy `-D warnings`, `--all-targets`, `integration-tests,kvm-tests`, `overdrive-cli` and `overdrive-control-plane`, run `fac8b12cf746da15fe54111d`; `overdrive-control-plane` with `integration-tests` only, run `020e3faae892c62d028c38e1`; `placement-lint`, run `dac4e48537c0fddfd873a50e`. The `tunnel_cli_surface`, `walking_skeleton` header, `serve` and `integration.rs` comment edits (F3, S-6) change no assertion.

**Accounting.** D31 (the real `NotADirectory` substrate error), D32 (the probe root never created) and D33 ("binding nothing: no trust triple") are recorded in the OQ-4 list of the feature-delta; the empty `data_dir` is restored, not dropped.

## DELIVER step 04-01: gateway Route surface (slice 04)

All runs on native Metal (`substrate=native`) through `cargo xtask metal run --`. Every body was authored GREEN_ON_ARRIVAL (the behaviour exists), so each was shown RED once by withholding its stimulus with a temporary edit, then restored byte-identical (verified by `cmp` against a saved copy) and re-run GREEN.

Source `public_ingress_gateway.rs` (9 tests) resolves as: 3 CLI-S whole (`route_deploy_is_one_shot_...`, `route_deploy_operator_text_...`, `a_route_document_that_is_not_exactly_one_route_table_...`), 3 splits (`...gateway_disabled...` deploy and `...the_operator_client_declares...` and `...status_point_read_failure...`), 2 CP whole (issuance failure, disabled fixed body), 1 CONF with a partial drop (disabled withdraw; D18). Tests lost: 0. The invalid-id withdraw ordering and the Route POST invalid-id answer are CONF; the status projection is CP.

| Test | Lane | Stimulus withheld for RED | RED run | GREEN run |
|---|---|---|---|---|
| `public_ingress_gateway::route_deploy_is_one_shot_with_the_same_outcome_in_both_stream_modes` | CLI-S | scripted Route answer is 500, not 201 (`the Route deploy succeeds: HttpStatus 500`) | `29abe0ee3eb36b353bde47ca` | `9aa8279c6e71beeb6e43f220` |
| `public_ingress_gateway::route_deploy_operator_text_is_the_pinned_three_lines_in_both_stream_modes` | CLI-S | same | same | same |
| `public_ingress_gateway::a_route_document_that_is_not_exactly_one_route_table_is_rejected_and_deploys_nothing` | CLI-S | the unknown-field document made valid (`expected the typed InvalidSpec rejection, got Err(HttpStatus 500)`) | same | same |
| `public_ingress_gateway::route_deploy_on_a_gateway_disabled_node_maps_409_to_http_status_in_both_stream_modes` | CLI-S | scripted answer is a successful Route answer, not the 409 (`status left: 500 right: 409` under the combined edit) | same | same |
| `public_ingress_gateway::the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status` | CLI-S | scripted 201 is 500 | same | same |
| `public_ingress_gateway::a_scripted_status_500_maps_to_http_status` | CLI-S | the status answer is a 200 projection (`expected the typed HTTP 500, got Ok(..)`) | same | same |
| `public_ingress_gateway.rs::route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed` | CONF | gateway enabled on the node | `dd5df9b99e3159ce54ef7e1f` | `ffda888f03f3ce10ffd8045e` |
| `public_ingress_gateway.rs::route_withdraw_on_a_gateway_disabled_node_is_rejected_before_the_id_is_parsed` | CONF | gateway enabled on the node | same | same |
| `public_ingress_gateway.rs::a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id` | CONF | a valid Route id posted | same | same |
| `gateway_status_wire::the_gateway_status_projects_enabled_and_the_configured_address` | CP | gateway disabled at boot | `9389854c192bba2d19588448` | `956ff53c489130a52106fbcb` |
| `gateway_status_wire::a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers` | CP | no fault armed (the 500 never comes) | same | same |
| `gateway_status_wire::a_gateway_whose_issuance_keeps_failing_reports_the_count_and_cause_on_the_status_body` | CP | audit write fault not armed (`timed out waiting for a recorded issuance failure`) | same | same |
| `gateway_status_wire::a_disabled_node_answers_the_fixed_body_without_reading_a_stale_row` | CP | the second boot keeps the gateway enabled | same | same |

Two differences from the source, both from what production answers: the invalid-id POST answers `400 validation` with `field: null` and the message `invalid Route ID: ...` (the source asserted only the code), so the CONF part asserts the message names the Route ID, not a `field`; and the CP read-failure test asserts, on the real `run_server` wire body of each of the three fault cases, the 500 status, the fixed `gateway_status_read` code and message, no field, and none of the forbidden strings (D17 reversed at the slice 04 review; the mapping unit test stays beside it). The CLI-S bodies are built from `to_response(ControlPlaneError::..)` and the response types, never hand-written JSON. `issue_fault_store` is no longer mounted in the CLI integration binary (its only user left); the control-plane integration binary mounts the one copy.

Gates: placement-lint `74268a46d0a91e825018cd5d`, conformance-lint `d7f912043def4fbee0ae5489`, dst-lint `41e91e7c175b776a3b895c78`, xtask placement_lint tests `48b648e7c4d9076312394791`, all exit 0. Clippy `-D warnings`: overdrive-cli and overdrive-control-plane (`--all-targets --features integration-tests,kvm-tests`) `8490d9296e52253e346876d8`; overdrive-system-conformance with `integration-tests` and xtask `e72aef8f858cc659d1e9893a`; overdrive-system-conformance without it `583a8224222a4bcfd95e338e`. The CLI-S file's grep for `run_server|run_with_adapters|serve::run|serve_fixture` is empty. The allowlist is 17 entries.

### Slice 04 review fixes (2026-12-29)

Native Metal runs. Each changed assertion was shown RED with a temporary edit, then restored byte-identical (`cmp`) and run GREEN.

| Change | RED | GREEN |
|---|---|---|
| F1: the scripted 400 carries `field: Some("id")` while the test asserts `None` (`the Route submit names no field`, `left: Some("id") right: None`) | `00b9346f7cf2ff91a91c7ead` | `70b6403b21db979bbccf0653` (CLI `public_ingress_gateway`, 6 passed) |
| F2: status derived from the outcome | none: no assertion turns on the success status (the client maps 200 and 201 alike), so there is nothing to withhold; the six CLI tests pass with the 200 answers | `70b6403b21db979bbccf0653` |
| F3: a forbidden string present in the real wire body is added to the scan (`the 500 body leaks "gateway status could not" (application=true ...)`, reached after the code, message and field assertions passed) | `513bb401f9a77105031ca4cd` | `2b127e6a8cc3d361cd439583` (CP `gateway_status_wire` and `public_ingress_gateway_boot_shutdown`, `integration-tests,kvm-tests`, 22 passed) |
| S-1, S-2: refactors with no assertion change | n/a | `2b127e6a8cc3d361cd439583` |

Conformance `public_ingress_gateway` (unchanged): `e7b220b1dd0b31435314a029`, 3 passed. Clippy `-D warnings`, `overdrive-cli` and `overdrive-control-plane`, `--all-targets --features integration-tests,kvm-tests`: `552379b28abfd3aa95edc635` (an earlier run, `fcd161ac2d53d84d5d4649a3`, caught a `future_not_send` on the new `post_json`, fixed with a `Sync` bound). `placement-lint`: `8e0d5774182c43c3074f86ea`.

### Slice 05, step 05-02: `vm_stop_restart_and_vmm_death` (file 14, 15 tests)

Native Metal runs. Each moved test was shown RED with its stimulus withheld by a temporary edit, then restored and run GREEN.

| Test | Destination | Stimulus withheld | RED | GREEN |
|---|---|---|---|---|
| `guest_exit_without_agent_report_is_unreported_crash_never_completed` | CONF | the workload submit is skipped (`workload status must succeed while polling: HTTP 404 ... workloads/vm-unreported`) | `1a1a9b5aef810afe3d6bfe82` | `e3092064de9570dd3e8f3244` |
| `host_killed_hypervisor_is_a_crash_treated_like_a_crashed_process` | CONF | same | same | same |
| `agent_reported_exit_zero_reaches_the_completed_terminal` | CONF | same | same | same |
| `operator_stop_is_terminated_and_consumes_no_restart_budget` | CONF | same | same | same |
| `stopping_a_vm_reaches_the_operator_stop_terminal_like_a_process` | CONF | same | same | same |
| `unresponsive_guest_is_stopped_within_bounded_grace_never_a_crash` | CONF | same | same | same |
| `restarted_vm_boots_from_a_clean_unmodified_rootfs_copy` | CONF | same | same | same |
| `guest_supervisor_reaps_its_command_group_and_preserves_direct_child_status` | CONF | same | same | same |
| `guest_control_stream_errors_keep_bounded_teardown_and_original_error` | CONF | same | same | same |
| `hypervisor_runs_bounded_nonroot_and_landlock_confined` | HOST `vmm_launch_confinement.rs` | no launch through the `Vmm` port | `4374f550bcbbccb24cf4177b` | `18e3e12862c135fe7dd5deea`, `c2c72dfdb16a5d448f937162` |
| `confinement_ruleset_follows_declared_rootfs_path_not_a_hardcoded_dir` | HOST | same | same | same |
| `vm_landlock_rules_are_exactly_the_exclusive_run_dir_write` | HOST | same | same | same |
| `confined_deploy_leaves_operator_kernel_and_rootfs_mode_and_bytes_unchanged` | HOST | same | same | same |
| `host_that_cannot_confine_refuses_the_workload_and_never_starts_unconfined` | CP `vm_start_failure_classification.rs` | no `ConfinementUnavailable(Landlock)` injected | `4374f550bcbbccb24cf4177b` | `c2c72dfdb16a5d448f937162` |
| `confinement_adds_no_new_operator_surface` | CLI-S `render_workload_describe.rs` (D25: the completion assertion is dropped) | forbidden word added to the rendered text | `4374f550bcbbccb24cf4177b` | `c2c72dfdb16a5d448f937162` |

The host RED run `4374f550...` preceded a fix that waits for the hypervisor API socket before reading `/proc`; the final GREEN run `c2c72dfd...` covers the fixed bodies (6 passed). Conformance GREEN: 9 passed. Gates: clippy `-D warnings` on overdrive-cli, overdrive-control-plane, overdrive-host (`bd73e92cf4bb12e10cd9c01c`), overdrive-system-conformance with and without `integration-tests` (`b7d22cbcf4a1ef3af9f7f0f4`, `41d24630a59585b4d3f14cf5`), xtask (`0decb99fd80b9236131535ef`); placement-lint `e39bffbce99ce7f02ca9eda5`, conformance-lint `22a1f46a647f034eab9a8e92`, dst-lint `5038cbd36a500b7c6afa1365`, all exit 0. The CLI source, its mod line, its nextest `host-kernel-shared` filter and its allowlist entry are removed (allowlist 17 to 16). Tests lost: 0 (rows 71-85 resolve to CONF 9, HOST 4, CP 1, CLI-S 1).

### Slice 05, step 05-03: `vm_walking_skeleton` (file 15, 14 tests)

Native Metal runs. Each moved test was shown RED with its stimulus withheld by a temporary edit, then restored and run GREEN (`5e27c1633d3b4abf2d49890a`, 14 passed: conformance 9, host 1, control plane 3, CLI-S 1, `integration-tests,kvm-tests`).

| Test | Destination | Stimulus withheld | RED | GREEN |
|---|---|---|---|---|
| `vm_workload_runs_to_completion_and_exit_code_reaches_operator` | CONF | the workload submit is skipped (`workload status must succeed while polling`, HTTP 404) | `b532584ef9a4c9ddbaf54588` | `5e27c1633d3b4abf2d49890a` |
| `vm_non_zero_guest_exit_code_is_reported_not_the_hypervisors` | CONF | same | same | same |
| `vm_guest_that_never_starts_is_never_reported_running` | CONF | same | same | same |
| `vm_platform_contains_the_hypervisor_it_started` | CONF | same | same | same |
| `vm_deadline_arm_leaks_nothing` | CONF | same | same | same |
| `vm_guest_exit_report_is_never_overwritten_by_vmm_teardown_exit` | CONF | same | same | same |
| `vm_that_exceeds_declared_memory_is_diagnosed_as_oom_not_bare_signal_9` | CONF | same | same | same |
| `two_vm_jobs_on_one_serve_each_boot_from_the_rootfs_their_own_spec_named` | CONF | same | same | same |
| `vm_registry_reports_vm_supported_when_cloud_hypervisor_present_and_healthy` | CONF | the same id is submitted twice, so the answer is not `inserted` (the claim is the deploy acceptance itself, asserted inside `submit_workload`) | same | same |
| `every_cloud_hypervisor_thread_carries_the_launch_filter_under_its_own_filters` | HOST `vmm_launch_seccomp.rs` | the expected filter count is lowered by one for every thread, as if the launch filter were absent (`Seccomp_filters` observed 2 where 1 expected, on a live VMM reached through its control channel) | `fbc62ccbfbcad707381bbac5` | `5e27c1633d3b4abf2d49890a` |
| `vm_absent_boots_node_with_no_vm_entry_and_classifies_deploy_naming_capability` | CP `vm_driver_composition_refusals.rs` | `PATH` keeps `cloud-hypervisor` (the VM driver is composed, the deploy fails with `VmKernelNotFound`, not the absent-capability wording) | same | same |
| `vm_capability_flag_probe_failure_injected_via_vmm_override_refuses_boot` | CP | no probe fault injected (`the boot must be REFUSED, but the node came up`) | same | same |
| `vm_non_reflink_staging_directory_refuses_boot_via_executed_ficlone` | CP | the image directory is on the reflink-capable staging root (the node came up) | same | same |
| `vm_workload_deploys_through_the_same_verb_as_a_process_workload` | CLI-S `integration/vm_walking_skeleton.rs` (D27: `Inserted` and `workload_id` dropped, the scripted plane echoes them; the request's Job and VM driver arm are asserted) | the deploy call is skipped (`exactly one request reaches the control plane: []`) | `7e07fb00f7618aa77c0ad582` | same |

V8: the Sim-dataplane variants run on the guest world's real dataplane and are green. V9: the composition wording is asserted on the typed `ControlPlaneError` `Display`; the CLI wrapper adds none, so no CLI-S assertion carries it. The CLI `vm_walking_skeleton.rs` holds only the scripted deploy test; grep for `run_server|run_with_adapters|serve::run|serve_fixture` is empty. No `serve_fixture.rs` item lost its last caller (`serve`, `serve_with_vm`, `VmPorts`, `DataplaneChoice` still have importers), so none is deleted. Gates: clippy `-D warnings` on overdrive-cli, overdrive-control-plane, overdrive-host and overdrive-system-conformance with `integration-tests,kvm-tests` (`1baed5eb957d80d8043544a3`), conformance without features (`fa69aed68bfccad81c931407`), xtask (`fb7b533878bad8161ae08a45`); placement-lint `8b51ac8ac0cd17846937da27`, conformance-lint `0f2cf528de11385974d1353c`, dst-lint `32bdf5d49095bb0e42560fed`, all exit 0. The CLI source's server-booting content, its nextest `host-kernel-shared` filter and its allowlist entry are removed (allowlist 16 to 15). Tests lost: 0 (rows 86-99 resolve to CONF 9, HOST 1, CP 3, CLI-S 1 with D27).

### Slice 05, review fixes (steps 05-01 to 05-03)

Native Metal runs, `integration-tests` (conformance, CLI acceptance) or `integration-tests,kvm-tests` (host, control plane). Each changed or restored assertion was shown RED with a temporary test-side edit, then restored and run GREEN. Pre-change host baseline: `f31b6779f3c11a37a772e135`, 4 passed.

| Fix | Test | Temporary edit | RED | GREEN |
|---|---|---|---|---|
| H1 / X-1: the guest-up gate | `confinement_ruleset_follows_declared_rootfs_path_not_a_hardcoded_dir`, `confined_deploy_leaves_operator_kernel_and_rootfs_mode_and_bytes_unchanged` | the clone staging directory is closed to the confined identity (`0700`), so the hypervisor cannot reach its rootfs clone: both fail at the gate (`NeverConnected` after 60 s) | `03521a0a01589b8dbddab41f` | `0e479d13a6c07bb282f8fbb7`, final tree `8953d724cecd14cb0fbfa43b` (5 passed with the seccomp test) |
| X-3, restored: production confinement composition (the production half of S-VM-49, dropped by the move) | `vm_platform_contains_the_hypervisor_it_started` | (a) uid check inverted: `the production-launched hypervisor must run non-root; ruid=4200 euid=4200` | `eaae8d0922d674cbcafc51e5` | `9385b440dc45f043e37fd733` |
| | same | (b) `--landlock` renamed in the assertion | `a480b56b673eea0873fd560f` | same |
| | same | (c) run root changed to `/run/overdrive/vmTEMPRED` | `50294abc6bbced7209f6594e` | same |
| B-H1: containment keyed on the alloc id | same | the expected scope gets a prefix the real scope lacks (`alloc-vm-contained-0` appears in the real cgroup line, so the old `contains(id)` check passed) | `bf009b0c90aae671d6dbbfbd` | same |
| M1: restored fail-fast | `vm_workload_runs_to_completion_and_exit_code_reaches_operator` | polled with `poll_until_running`; the guest exits 0 first: `reached the terminal state Some(Terminated) and can never reach Running` after 15.9 s, not 60 s | `e3e12be2650e39052bb5ba52` | `9385b440dc45f043e37fd733` (19 passed: walking skeleton 9, stop/restart 9, crash mid-launch 1) |
| M4: typed refusal | `vm_capability_flag_probe_failure_injected_via_vmm_override_refuses_boot`, `vm_non_reflink_staging_directory_refuses_boot_via_executed_ficlone` | the expected variants swapped (`LandlockFlagAbsent`, `KvmUnreachable`); the observed typed errors were `VmmBoot(Probe { LandlockLsmAbsent })` and `VmmBoot(Probe { ReflinkUnsupported })`, so both variants are reachable at `run_server` and both are asserted with `matches!`, beside the `Display` check | `fa4e66efb9ee72d55bb28bf3` | `2690d8adf63b2eaae28f5534` |
| L2: `deploy_job` asserts `Inserted` | every control-plane `deploy_job` caller | the expected outcome set to `Unchanged` (`the deploy must be accepted as a fresh insert`) | same | `f49338fee092928af66fda15` (11 passed: the 4 above plus `nested_virtualization_restart`, `guest_activation_bound`, `operator_tunnel_refusals`) |
| M5 / X-4: `confinement_adds_no_new_operator_surface` renders rows that carry confinement data | CLI-S `render_workload_describe.rs` | the cause-line match changed to a string the render never prints; the render of a refused control is `reason: vm confinement control landlock unavailable: ...`, the only line that names it | `fe853bc247aca3cf925efbaf` | `c80dd7406bfe934aee2b3b85` |

Notes. (1) The H1 RED closes the staging directory, not the Landlock grant: Cloud Hypervisor derives the disk grant from the actual disk path, so no test-side edit can make the grant wrong, and the DAC denial is the only test-side way to stop the confined hypervisor reaching its rootfs. (2) The same edit made `hypervisor_runs_bounded_nonroot_and_landlock_confined` and `vm_landlock_rules_are_exactly_the_exclusive_run_dir_write` fail on `/proc` reads of the dead hypervisor, which shows they also require a live process; their assertions are unchanged. (3) M3: S-VM-12 is gated on `kvm-tests` again, in an inline `cloud_hypervisor_absent` module with its helpers; it ran in the `f49338fee092928af66fda15` and `2690d8adf63b2eaae28f5534` runs. (4) No assertion changed in the refactors (M1 pollers, M2 per-caller terminal semantics, S-1/S-2 promoted helpers, B-1 mount guard, `process_alive` in `vm_crash_mid_launch`); the GREEN runs above cover them.


## DELIVER: step 06-01 (vm_reclamation_tier3 → tests/conformance/tests/vm_reclamation.rs)

Native Metal (`substrate=native`), conformance with `integration-tests`. The eleven tests keep their names and every assertion. The unclean shutdown is `GuestWorld::kill` where a VMM must survive (S-VM-30, 23, 81, 28, 84c); the three tests with nothing left running shut the server down gracefully (S-VM-25a, 84a, 84b). The reboot is `GuestWorld::reboot`. Rows are read with `PublicApi`, and every allocation id comes from a row. The hidden-hypervisor boot of S-VM-30 is a `CloudHypervisorVmm` pointed at a missing binary, so the VMM probe fails and the node boots with no `Vm` driver (the old test hid `cloud-hypervisor` from `PATH`).

| Tests | Stimulus withheld | RED (run `7f4fffecf14b999afe2b21b3`) | Class |
|---|---|---|---|
| all eleven | the workload submission (`deploy_vm_job` does not submit) | each: `workload status must succeed while polling: HTTP 404 Not Found: {"error":"not_found","message":"workloads/<id>"}`; 11 failed, 0 passed | MISSING_FUNCTIONALITY |

The one temporary edit (`deploy_vm_job` skips `submit_workload`) is the stimulus every test shares; it was reverted (`grep -c RED-WITHHELD` is 0) before GREEN.

GREEN: run `92216cedfa26520f95dd07ac`, 11 passed in 47.0 s. `restarted_vm_boots_from_a_clean_unmodified_rootfs_copy` (it now calls the shared `PublicApi::poll_until_fresh_vm_running_after_reclaim`) passes in run `a8938d1d29318e274c54bde9`.

Shared-poller change: `tests/conformance/src/vm_job.rs` gains `poll_until_every_row_terminal` (the old per-file poller waited for every row terminal; `poll_until_terminal` reads the first row) and `poll_until_fresh_vm_running_after_reclaim`, which moved from `vm_stop_restart_and_vmm_death.rs` so the helper has one copy.

Other changes: the CLI source and its `mod` line are gone; `CLI_SERVER_BOOT_ALLOWLIST` reads 14; the `host-kernel-shared` nextest override that named the file is deleted (each test now runs in its own guest). Two doc references to the old file were updated (`overdrive-cli/Cargo.toml`, `overdrive-sim/src/invariants/vm_reclamation.rs`) and the doc in `vm_stop_restart_and_vmm_death.rs`.

Gates on the final tree: clippy `-D warnings` on overdrive-system-conformance with `integration-tests` (`f534895819bdc75542870d52`) and without (`0be6e3d33065fe623a045663`), overdrive-cli with `integration-tests,kvm-tests` (`54ef908ff67978bd05b537df`), xtask (`d6714bde415132c119103dcf`); `placement-lint` (`47270051a86cd875ebc36e12`), `conformance-lint` (`4a925b7c9d4e8f6c722f64e5`) and `dst-lint` (`73bdaf751a3abff12408a1d7`) exit 0.

### Slice 06 review fixes (B-1)

The survival check `assert_vm_survived_server_loss` runs between the loss of the server and the reboot. RED: every `GuestWorld::kill` was replaced by a stop of the workload, a wait for every row terminal and a graceful shutdown; S-VM-30, 23, 81, 28 and 84c all failed on `the scope of <alloc> must survive the loss of the server`, run `8aba7b59bacca8c55c467a3e`, 0 passed, 5 failed (MISSING_FUNCTIONALITY of the survival, not a setup error). The edit was reverted. GREEN: run `a968564ceb43e659a372fee4`, 34 passed across `vm_reclamation`, `vm_stop_restart_and_vmm_death`, `vm_crash_mid_launch` and the two gateway tests. Gates: clippy `-D warnings` on overdrive-system-conformance without `integration-tests` `1bbb25138961be5cf74f831d`, with `92d9b407c98c075817862bb7`; `conformance-lint` `a9a8dc6a453f17b8114c5c36`; `placement-lint` `3e7867b6af14cdd22e878497`.


## DELIVER: step 07-01 (vm_boot_failure_vocabulary, vm_resources_sizing, volume_survives)

Native Metal (`substrate=native`). Resolution of the 24 baseline rows (111 to 134): 8 vocabulary tests, the RED scaffold, 4 sizing tests and 9 volume tests are conformance (`tests/conformance/tests/{vm_boot_failure_vocabulary,vm_resources_sizing,volume_survives}.rs`, same names; volume tests carry `profile = "volume-pool"` and use the production composition's volume pool); row 117 goes to `vm_start_failure_classification.rs` and row 120 to `vm_driver_composition_refusals.rs` in the control plane; the eight render halves are rows of the new CLI-S table test `workload_describe_names_each_vm_boot_failure_cause`; D21 (`VmKernelNotFound` render), D23 (volume line) and D26 (`Memory:` line) are dropped as the plan states. `kill_serve_owner` is `GuestWorld::kill`. No test is lost.

| Tests | Stimulus withheld | RED (run `ee1264028ce1d890349b4c44`) | Class |
|---|---|---|---|
| all 23 moved tests that run (8 vocabulary, 4 sizing, 9 volume, 2 control plane) | the workload submission (`deploy_vm_job_sized`, the two volume deploy helpers and the control plane `deploy_job` do not submit) | each: `describe <id>` answers 404 or the workload poll fails; `24 tests run: 1 passed, 23 failed` (the one pass is the `should_panic` RED scaffold, which stays pending and listed) | MISSING_FUNCTIONALITY |

The temporary edits (`tests/conformance/src/vm_job.rs`, `volume_survives.rs`, `crates/overdrive-control-plane/tests/common/node.rs`) were restored from copies before GREEN.

GREEN: run `f70d147fc4213a4e23164962`, `24 tests run: 24 passed`. The CLI table test passes in run `dcd03a135278af9e60395f5e` (`-p overdrive-cli --features integration-tests,kvm-tests`). The CLI table test is pure and new; its stimulus-withheld RED was not run separately.

Volume journeys leave a VMM running when the body ends; the first GREEN attempt failed in teardown (`host links, namespaces, scopes, run directories and clone staging restored exceeded 15s`, run `f577437a59f35d9f9241effb`) until each journey stopped its workloads and waited for every row terminal before `tear_down` (`Journey::finish`). `tests/conformance/src/vm_job.rs` gains `PublicApi::deploy_vm_job_sized`; `deploy_vm_job` delegates to it.

Other changes: the three CLI sources, their `mod` lines and the three allowlist entries are gone (`CLI_SERVER_BOOT_ALLOWLIST` reads 11); the two `host-kernel-shared` nextest overrides naming the CLI files are deleted, the volume slow-timeout now names the conformance binary, and the two other conformance binaries join the guest slow-timeout filter. No `serve_fixture` or `serve_lifetime_support` item lost its last caller (`serve_args`, `serve`, `serve_with_vm`, `DataplaneChoice`, `VmPorts` and `kill_serve_owner` all still have callers). `grep -rn 'fn stage_rootfs_with_extra_binary\|fn build_spin_binary\|fn proc_status_ids' crates/overdrive-cli` returns nothing.

Gates on the final tree: clippy `-D warnings` on overdrive-cli, overdrive-control-plane and xtask with `integration-tests,kvm-tests` (`66842db7d6e9347b160dae16`); overdrive-system-conformance with `integration-tests` (`c38674038c878e53726d28f8`) and without (`f5730c9426970510afd83ddf`); `placement-lint` (`b5c5f36bfd6769fdeecdc875`), `conformance-lint` (`125f73c5dc3b5f9b89470303`) and `dst-lint` (`0a3123926e5f19c4236b6e2f`) exit 0.

### Slice 07 review fixes

Native Metal (`substrate=native`).

- F2 (restored render assertions, `workload_describe_renders_the_ratified_parts_of_each_boot_failure_cause`). RED: the boot-deadline cause was built with `deadline_ms: 31_000` while the test asserts `30000`; the render read `after 31000ms` and the test failed on `the render must name the deadline in milliseconds`, run `3307554e0ffa125e6419a4ea`, 0 passed, 1 failed (MISSING_FUNCTIONALITY of the assertion's subject, not a setup error). The edit was reverted. GREEN: run `e749e5cc2c46557b7046dcf4` (with the table test and the golden test, 3 passed) and, on the final tree, run `2ba0e7648e73cef194cd0db0` (8 passed with the two control-plane files).
- F3 (acknowledgement). `deploy_vm_job_sized` submits through `PublicApi::submit_workload`, which asserts `workload_id` and the outcome. Proof the check is live: the expected id was temporarily changed to `{id}-x` and `sub_core_cpu_250_yields_one_guest_online_cpu_and_reaches_running` failed on `left: "vm-cpu-250"`, `right: "vm-cpu-250-x"`, run `76a928e590ee49df4473984b`. Reverted.
- F1 (volume startup probes). The volume journeys now send the production parser's default startup probes. GREEN: run `ce9f1c2b665613026c352a3a`, `22 tests run: 22 passed` across `vm_boot_failure_vocabulary`, `vm_resources_sizing` and `volume_survives` (an earlier run on the same tree before a clippy-only edit, `e038c08e4a0dfb72628804e5`, also 22 passed). Control-plane pair: `2ca75a09b16658767b4fd166`, 6 passed.
- Gates on the final tree: clippy `-D warnings` on overdrive-cli, overdrive-control-plane and overdrive-testing with `integration-tests,kvm-tests` (`d045fbd49e5d187bbb32b1a7`) and on overdrive-system-conformance with `integration-tests` (`8e148e8edcdac4eea1d8cf53`); `placement-lint` (`1e96f0543a6d714d75759f73`) and `conformance-lint` (`5b0acb291eebe203e0fc5a06`) exit 0.


## DELIVER: step 08-01 (vsock_fault_matrix, vsock_density, vsock_walking_skeleton, guest_stack_mtls_egress, CP real-nft)

Native Metal (`substrate=native`). The 17 baseline rows resolve as: `vsock_fault_matrix` (5), `vsock_density` (2, now 3 VMs under `nested`, `ATTACHMENTS >= 3` guarded) and `vsock_walking_skeleton` (1) to `tests/conformance/tests/`; `guest_stack_mtls_egress` to 3 conformance tests, 4 decoder tests in `tests/conformance/src/wire_capture.rs`, 1 harness test in `src/guest_stack.rs`, 1 dropped (D28), with D24 dropping only the frozen render comparison; the server halves of `serve_lifetime_fail_stop` to `shared_network_fail_stop_real_nft.rs` (2 tests). Tests lost: 0.

| Tests | Stimulus withheld | RED | Class |
|---|---|---|---|
| the 8 vsock tests | the workload submission (`GuestLane` submit helpers return the id without posting) | run `004e5c80fa1b7a10e6a06436`: 8 failed, 0 passed (`workload status must succeed while polling: HTTP 404 ... workloads/density-01`, or the allocation never appears within its bound) | MISSING_FUNCTIONALITY |
| `guest_stack_mtls_egress` (3 guest tests) | the stimulus of each | run `5b422a1d3f44c7405a5edd91` | MISSING_FUNCTIONALITY |
| the 4 decoder tests and the harness test | the decoded input / the cleanup completion | run `cde26602557486a30b9aed5f` | MISSING_FUNCTIONALITY |
| `shared_network_fail_stop_real_nft` (2) | the nft fault | run `a40e6bcce6d1bfc88e733b8a` (2 failed) | MISSING_FUNCTIONALITY |

The temporary edit was reverted (`grep -c RED-WITHHELD` is 0 in `tests/conformance/src/guest_lane.rs`).

GREEN: vsock set run `ed16f94a798258d8ff5e7be0` (7 of 8; `a_guest_reset_ends_the_vmm_and_resets_every_far_end` observed `Eof` for `Reset` while the 8 ran together) and, alone, run `d057612aa63d836c0dcf9d01` (passed). guest_stack, wire_capture and harness tests: run `e4f5772270da18f13c89507e`. CP real-nft: run `caaf17ed7983f3f6b7171f04`. The guest-reset result under concurrency is open for the slice review (a race between the peer's read and the device release, not seen in isolation).

Gates: clippy `-D warnings` on overdrive-cli and overdrive-control-plane with `integration-tests,kvm-tests` (`4b0f01532f839403825d6ee7`), overdrive-system-conformance with (`3a8ff356c9de26e09d5658f9`) and without `integration-tests` (`0669e03545fc82e48da62fa1`), xtask (`91e3b5723bf872f4a2f5956c`); placement-lint (`4541c020d017d02b5fb9359b`), conformance-lint (`d2c2d8463addf9ded1830d32`), dst-lint (`c52e263706d4397bd21209ff`). `CLI_SERVER_BOOT_ALLOWLIST` reads 7.

Shapes added: `GuestWorld::boot_seeded` (a seeded data directory before the first start, for the remote identity), `GuestLane::{boot_with_remote_identity, deploy_hold_service, deploy_v6_peer, deploy_v6_client, stop, snapshot, running_alloc, running_alloc_with_console, wait_console, world_mut}`. `UplinkGuard` moved unmodified (it still shells out to `ip`, marked `subprocess-ok`); its rebuild on `NetNs`/`TestCidrLease` is open.

## DELIVER: step 08-03 (serve lifetime over `run_with`)

Native Metal (`substrate=native`). The 4 baseline rows of `serve_lifetime_fail_stop` resolve as: `an_operator_interrupt_stops_a_healthy_serve_with_status_zero`, `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` and `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` to the three CLI-U tests in `serve_lifetime.rs`; the server halves of `a_repaired_shared_network_loss_never_ends_serve` to the control-plane `shared_network_fail_stop_real_nft` tests (08-01), its two CLI-owned verdicts (no bound armed while waiting, a later SIGINT exits 0) to D30 in the interrupt test. Tests lost: 0. `CLI_SERVER_BOOT_ALLOWLIST` reads 6.

| Test | Stimulus withheld | RED | Class |
|---|---|---|---|
| `an_operator_interrupt_stops_a_healthy_serve_with_status_zero` | the SIGINT delivered before the wait (no wait interval) | `with no request and no signal the lifetime keeps serving` | MISSING_FUNCTIONALITY |
| `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` | the internal request never sent | `the lifetime ends: Elapsed(())` (the interrupt wins and shutdown waits for a bound that is never armed) | MISSING_FUNCTIONALITY |
| `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` | the clock never advanced | `the lifetime ends once the bound elapses: Elapsed(())` | MISSING_FUNCTIONALITY |

RED run `b0dbd526c98e97d850eafefb` (3 failed, 0 passed); the temporary edits were reverted (`RED-WITHHELD` count 0). The production-mutation check of the first test (a `clock.sleep` armed while waiting) was not run. GREEN: compile and first pass `3fc689218295afe419a93d37` (3 of 3), final tree `2929196d4d4ef1df224425f8` (3 of 3, default lane, no server).

Compile fix-up (no assertion changed): the `other` arm of the fail-stop `match` names `ServeExit::Stopped { .. }` for `clippy::match_wildcard_for_single_variants`.

Gates: clippy `-D warnings` on overdrive-cli and xtask with `integration-tests,kvm-tests` (`946c5c8e48460bc49aa4d646`) and overdrive-cli with no features (`af6896453b83f6f94c06199b`); `placement-lint` (`c8da4698f291b403eeec1169`), `conformance-lint` (`1ae2a8d2d4a073ce6c15b8c8`), `dst-lint` (`3548cfafcfe681302b955e5b`) exit 0.

## DELIVER: step 08-04 (slice 08 review fixes)

Native Metal (`substrate=native`).

| Changed assertion | Stimulus | RED | Class |
|---|---|---|---|
| repaired-loss test: the unhealthy and restored events are scoped to after `lost_at` (B-H3) | the scope moved an hour past the loss | run `8132bdd3ab7630f738178219`: `the repair is reported: guest_network.shared_owner_restored was never emitted` | MISSING_FUNCTIONALITY |
| fail-stop test: the server drains within `DRAIN_BOUND` | the drain bound cut to 1 ms in the same run | stayed GREEN: the drain returns `Ok` well inside 1 ms, so the assertion is a strengthening that no bound-only mutation can turn RED; it fails only if `shutdown` returns an error | not demonstrable |
| bench tag-set equality, positive interval, bounded deploy loop | none withheld | not run RED: each fails only on a production defect (a crossed attachment, a non-positive clock interval, a hung deploy); the first smoke run (`49397649ff1ae91aa91238d0`) failed on the new warm-up reading the VMM binary by a bare name, which was removed | n/a |

The temporary edits were reverted (`3600` and `from_millis(1)` counts 0 in the test file). GREEN: the control-plane real-nft test (2) and the conformance guest binaries `vsock_walking_skeleton`, `guest_stack_mtls_egress`, `vsock_density`, `vsock_fault_matrix`: run `e612f6f7b00879ba1023f3be`, 12 of 13 (`a_guest_reset_ends_the_vmm_and_resets_every_far_end` observed `Eof` for `Reset` beside other guests; the pre-existing flake, see the DISTILL observations); `vsock_fault_matrix` alone `5e1f1353dbdbe588c3fe6e09`, 5 of 5; CLI `serve_lifetime` and the decoder tests `f2aa84bf626d6fa1fd7b5353`, 7 of 7; bench crate `ae0358d090e98e1c6e31c99d`, 11 of 11 (`vm_lifecycle` unchanged plus the `vsock_density` smoke); smoke alone `240b20b7cedfe91cb10d1487`, 40.2 s.

Gates: compile `953babc23670478428ede0ef`; clippy `-D warnings` on conformance, bench families, control plane and CLI with `integration-tests,kvm-tests` `881aeea8dc4a9ec8998d25d3` (the first run `aec6cf12523499d8ff4f599c` failed `too_long_first_doc_paragraph` on two doc comments, fixed); `conformance-lint` `4a5947e8fe22bf0cc599ef0c`; `placement-lint` `d4f93654b038c48aba51bd98`; `dst-lint` `553d6ef085c08c03799ac976`.


## DELIVER: step 09-01 (scripted upgrade route, three scripted tunnel tests, conformance `UpgradeClient`)

Native Metal (`substrate=native`). The helper answers the upgrade through the same axum-server stack as the JSON routes (V6, see `deliver/validation-budget.md`); `CLI_SERVER_BOOT_ALLOWLIST` is unchanged at 6.

| Test | Stimulus withheld (scripted answer changed) | RED | Class |
|---|---|---|---|
| `end_of_stdin_is_sent_to_the_connection_as_half_close` | `EndAfterHalfClose` replaced by `DropAfter101` | `the session ends END(Completed): Err(Tunnel { source: ConnectionLost })` | MISSING_FUNCTIONALITY |
| `a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout` | `SendThenEnd` replaced by `DropAfter101` | `the session ends END(Completed): Err(Tunnel { source: ConnectionLost })` | MISSING_FUNCTIONALITY |
| `a_scripted_upgrade_then_drop_maps_to_connection_lost` | `DropAfter101` replaced by `SendThenEnd { frames: [], end: Completed }` | `a drop with no END is ConnectionLost: Ok(())` | MISSING_FUNCTIONALITY |

RED run `e6290b901ed7272947a101de` (3 failed, 0 passed); the temporary edits were reverted (the test file restored byte for byte). GREEN: `tunnel_cli_surface` (the three new tests plus the slice 03 refusal test and the pure tests) run `7d9ada87052744807fe222d8`, 10 of 10, default lane, no server.

Compile: conformance `b9504a123e5fd7471662ed77` (with `tunnel_client.rs`; `cargo tree -p overdrive-system-conformance` names no `overdrive-cli`). `UpgradeClient` has no test in this step: its consumers are the three conformance tunnel files that move in step 09-02, and a test of its own would need a server.

Gates: clippy `-D warnings` on overdrive-cli with `integration-tests,kvm-tests` `4e113774a8a09a73bf753410`, on conformance with `a013dae3d5f01bb0b93e03a9` and without `3b4bc0093a6c2d3ff92c8980` the feature (the first two runs, `6f9e20604ef03b72296db342` and `a6973edeeaa55918aa8d2248`, failed `doc_markdown` and `format_push_string` in `tunnel_client.rs`, fixed); `placement-lint` `fd08445baf8d1a3f1e7240ce`, `conformance-lint` `d5d44dc993e8696ecc24da2f`, `dst-lint` `4290feeb8f1ffb310f363880` exit 0.


## DELIVER: step 09-02 (the three operator tunnel suites move to conformance; the last CLI fixtures go)

Native Metal (`substrate=native`). `operator_tunnel_routing` (6), `operator_tunnel_session` (7) and `operator_tunnel_teardown` (6) now run in `tests/conformance/tests/` under their original names, through `UpgradeClient` (profile `nested`, no `serial`: each guest is its own isolation boundary). `overdrive-cli` lost the three sources and `serve_fixture.rs`, `vsock_support.rs`, `operator_tunnel_support.rs`; `CLI_SERVER_BOOT_ALLOWLIST` is `&[]`.

Stimulus withheld: the `Connection: Upgrade` and `Upgrade: overdrive-tunnel/1` request headers of `UpgradeClient::open` (replaced by an inert header) in one temporary edit, reverted (`grep -c stimulus-withheld tunnel_client.rs` is 0).

| Class | Tests | RED | Class |
|---|---|---|---|
| positive sessions (12 session and teardown tests, plus the pin and restart routing journeys) | every test that `connect`s | `the tunnel to <svc>:2222 was refused: 400 validation the tunnel route needs HTTP/1.1 with Connection: Upgrade and Upgrade: overdrive-tunnel/1` | MISSING_FUNCTIONALITY |
| refusal tests (`a_stopped_service_...`, `an_undeclared_port_...`, `a_running_guest_that_accepts_nothing_...`) | assertion `(400, "validation")` against the expected `(409, "tunnel_no_running_instance")`, `(409, "tunnel_port_not_declared")`, `(502, "tunnel_guest_refused")` | MISSING_FUNCTIONALITY |
| `the_six_failure_classes_print_six_distinct_messages` | five identical refusal bodies, so the five-distinct-messages assertion fails | MISSING_FUNCTIONALITY |

RED run `aa7a78a0a15e813d942f6749`: 19 of 19 FAIL. GREEN run `d894713f528365116582418a`: 19 of 19 pass (30 s).

Baseline mapping for rows 26, 27 and 29 (19 tests, 0 lost): every test resolves to its conformance destination under the original name. D19: `stopping_the_service_...allocation_ended_cause...` drops the pinned CLI text of `AllocationEnded` (the CLI texts are `tunnel_cli_surface`'s). D20: `the_six_failure_classes_print_six_distinct_messages` keeps the five refusal bodies and the mid-session stop ending `AllocationEnded`, and drops its CLI-text half. The stalled-operator test splits: conformance asserts the stream ends with no `END` frame and that shutdown returns; the CLI half is the existing `a_scripted_upgrade_then_drop_maps_to_connection_lost`. Refusal tests no longer assert an empty stdout: a refusal opens no session, so there is no stream.

Harness additions (one copy each): `GuestLane::deploy_service`, `restart`, `upgrade_client`; `GuestWorld::trust_config_path`; in `tunnel_client.rs`: byte readers on the session (`read_exactly`, `read_line`, `stays_quiet`, `read_until_end`), `Ending`, `within`, the bound constants, `deploy_peer`, `wait_listening`, `conn_lines`, and the `/proc/net/tcp` observers. `next_frame` now treats a connection reset or abort as the end of stream with no `END`, and panics when the stream ends inside a frame (a mid-frame abort is not a clean drop). The established-connection check identifies the tunnel session's own connection (its local port, read from the 101 response's `HttpInfo`) and waits for that connection, seen from either end, to be gone. It no longer compares a snapshot of the lane's connections to the server against a baseline (slice 09 review D1: the baseline included the lane's pooled `PublicApi` keep-alive connection, so a pool reconnect failed it falsely and a coincident close could mask a leak). RED for the check: the vanished-operator test with the session leaked (`std::mem::forget`) fails with "the vanished operator's connection is gone" (run `ae42b74a64227ef2e9289699`); GREEN with the drop restored (runs `a0a79e871d6fbb22595e721e`, `3c330cbf31efa949d4d051f9`, `28d1e95743c9581b18108901`).

Gates: clippy `-D warnings`: overdrive-cli `integration-tests,kvm-tests` `6eec63a5636bb4e8db0f55ac`, conformance with `c9f1a4477238705cd3d83701` and without `5c8effdb66c75052d9ce19f1` the feature, xtask `27f16b11c36e145ea3ab6032`; `placement-lint` `c809b8c45cf5e81cf0d31c24` (no `cli-test-starts-server`, no `stale-cli-server-boot-allowlist`), `conformance-lint` `662dd1f89ee2f2ba2efc5a66`, `dst-lint` `097619f0f52f9c7a65d2d315`, all exit 0. `grep -rn 'overdrive_cli::commands' tests/conformance` returns nothing. The `placement_lint.rs` unit tests pass their own allowlists, so the empty const needed no change to them; the end shape stays step 10-02.


## DELIVER: step 10-01 (workload_describe re-placed host_pure; guest_end_observed_real_vmm moves to the control plane)

Native Metal (`substrate=native`). The 27 `workload_describe` tests changed from `guest = "cgroup-default"` to `host_pure` (bodies and names unchanged; the two in `capacity_wait_empty_state` edited individually). `guest_end_observed_real_vmm.rs` and `guest_end_observed_real_vmm/facts.rs` moved to `crates/overdrive-control-plane/tests/integration/`; the mod line moved with them. Placement unchanged (`guest = cgroup-default`, `profile = nested-launch`). No `.config/nextest.toml` entry names the file. Tests lost: 0. Tests added: 0.

Stimulus withheld: the `kill -KILL <vmm pid>` of the moved test replaced by `kill -0` in one temporary edit, reverted (`grep -c stimulus-withheld facts.rs` is 0).

| Test | RED | Class |
|---|---|---|
| `the_end_of_a_real_vmm_carries_the_kill_that_ended_it_while_the_exit_gate_is_still_closed` | the end read never resolves, so `the end read resolves while the exit gate is closed` times out (FAIL at 40 s) | MISSING_FUNCTIONALITY |

The 27 `workload_describe` tests have unchanged bodies, so their RED is not applicable; they are shown GREEN as host_pure.

RED run `5b203db4db00f38c4cf18b86`. GREEN: moved test `6a6c6b82b31d51a9df993fad` (1 of 1, control-plane binary); `workload_describe` `be8add14a7d2e862b9fde321` (27 of 27, host_pure).

Gates: clippy `-D warnings` with `integration-tests,kvm-tests`: overdrive-cli `75498006822a5895a8fe3a73`, overdrive-control-plane `02fd63dc8602ea5d32174f1c`; `placement-lint` `29c163bdd04db75d95917db0`, `conformance-lint` `bf4d01a0c2063b267e1e6c2b`, `dst-lint` `f192c51277589a95a5668648`, all exit 0.

## DELIVER: step 10-02 (placement-lint end shape; allowlist, nextest catch-all and unused CLI dev-dependencies removed)

Native Metal (`substrate=native`). `mod tests` of `xtask/src/placement_lint.rs` replaced by the authored end shape (six unit tests, two rewritten, plus `the_workspace_cli_tests_hold_to_the_rule` calling `scan_cli_sources(&sources)`); `LISTED` and the three allowlist-only tests deleted. Tests lost: 3 (allowlist-only, with their rule). Tests added: 0.

Stimulus added: a temporary `crates/overdrive-cli/tests/zz_temp_boot.rs` calling `run_server`, deleted after the run.

| Test | RED | Class |
|---|---|---|
| `the_workspace_cli_tests_hold_to_the_rule` | `left: ["cli-test-starts-server crates/overdrive-cli/tests/zz_temp_boot.rs ..."]`, `right: []` | MISSING_FUNCTIONALITY (the guard rejects the planted file; GREEN once removed) |

RED run `9ab1baf5437000d7c49b7fe2` (`placement_lint` filter: 6 passed, 1 failed). `placement-lint` on the same tree reported `cli-test-starts-server crates/overdrive-cli/tests/zz_temp_boot.rs` (run `8be4d91eba239c48d351e6d3`; the follow-on compile error is the stub file's own).

GREEN: whole xtask suite `9b90a8110b6431f2c199370e` (317 of 317); `cargo check --workspace --all-targets --features integration-tests,kvm-tests` `50cd685ee2cc18f0ab738b4e`; clippy `-D warnings` on xtask and overdrive-cli `b69860f69fa37375a080a01b`; `placement-lint` `5d60e7f7c37aca3c1f2a19b6`, `conformance-lint` `d010e987f06b841fc21bbc19`, `dst-lint` `e45453fde101d50a4f3709bb`, all exit 0. The greps for `CLI_SERVER_BOOT_ALLOWLIST`, `stale-cli-server-boot-allowlist`, a pending `#428` migration and the nextest CLI catch-all are empty.
