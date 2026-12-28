# RED classification: cli-tests-own-cli-surface (DISTILL, 2026-12-28)

All runs went through `cargo xtask metal run --` on the native Metal box (`substrate=native`), from this worktree. `.env` was copied from the sibling workspace `bujumbura-v1` (gitignored; it carried `OVERDRIVE_METAL_TARGET`, `OVERDRIVE_METAL_KERNEL`, `OVERDRIVE_METAL_ROOTFS`). Nothing ran on Lima or bare.

This is a test-relocation feature. The behaviour every moved test asserts already exists, so a body written for it passes today. A `#[should_panic(expected = ...)]` pending marker (`testing.md` § "RED acceptance scaffolds and activation") would therefore fail (the body does not panic), and a bare `panic!` body is forbidden. No pending scaffold is committed. Each test is classified by what is actually true of it.

## Classes

- `GREEN_ON_ARRIVAL`: authored and landed now; compiles and passes against today's code. Non-vacuity is shown by withholding the stimulus.
- `SEAM_ABSENT`: authored in full in `feature-delta.md` § "New tests (authored bodies)"; not committed, because it cannot compile until a seam the design pins exists. Its RED is the missing seam; its first DELIVER paste is GREEN, then shown RED once with its stimulus withheld (SC6, AC1.3).
- `DERIVED`: a move or split part. The source body is the oracle; RED-then-GREEN at the destination on native Metal before the source is deleted.

## Authored and landed

All in `crates/overdrive-cli/src/commands/serve.rs`, `#[cfg(test)] mod refusals_before_the_server_starts`. Placement: crate default `overdrive_test_default!(host_pure)`; `placement-lint` clean.

| Test | Class | Result | Evidence (run id) |
|---|---|---|---|
| `serve_refuses_to_start_when_cgroup_fs_probe_fails` | GREEN_ON_ARRIVAL, non-vacuous | pass; FAIL with the probe fault withheld: `a failed cgroupfs probe must refuse the boot with CliError::ProbeRefused, not a transport error: Transport { endpoint: "https://127.0.0.1:0", cause: "the adapters builder must not run: refused boot" }` | pass `edd162cdfeb282b8f21e13f8`, `db9223d1076acf330c4ffd23` (after the clippy fix); withheld `b533812a2abd1d9dd799f859` (4 passed, 1 failed, the one named here); the edit was reverted from the saved copy (the `WITHHELD` marker is absent from the file) |
| `node_file::sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key` | GREEN_ON_ARRIVAL | pass | same runs |
| `node_file::sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key` | GREEN_ON_ARRIVAL | pass | same runs |
| `node_file::sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section` | GREEN_ON_ARRIVAL | pass | same runs |
| `node_file::sad_a_missing_node_file_refuses_boot_naming_the_path` | GREEN_ON_ARRIVAL | pass | same runs |

Limit, stated: the four node-file tests assert "refused before the probe" by arming the probe to fail, so a refusal made after the probe would be `ProbeRefused`, not `NodeConfiguration`. That ordering check was not separately mutation-proven (it would need the production order of `serve.rs:215-256` swapped). The withheld run above removes the probe fault, which leaves those four green by design.

Other gates in the same session: `cargo clippy -p overdrive-cli --all-targets --features integration-tests,kvm-tests -- -D warnings` first failed (`expect_used`, `err_expect`, `doc_markdown` in the new module, run `d3f518412c18c9643423a5e5`), was fixed in scope (`#[allow(..., reason)]` on the test module, a `refusal()` helper), then clean (`6bddf57c86d90b67dc7d7e26`). `cargo xtask placement-lint` exit 0 with no findings (`aa8815cce0471ad137a9a744`). `cargo fmt -p overdrive-cli` applied. A first nextest run failed to build for lack of the BPF object (`241548ca35ffc4b8ed182486`, `target/bpf/overdrive_bpf.o` absent); `cargo xtask bpf-build` on Metal (`34e7204c25cc4897ce5d2614`) fixed the environment, not the test.

## Seam absent (bodies in the feature-delta)

| Test | Seam it needs | Class | Why not committed |
|---|---|---|---|
| `an_operator_interrupt_stops_a_healthy_serve_with_status_zero` (CLI-U, `serve_lifetime.rs`) | private `ServeLifetime::run_with` (crafter, step 08-b) | SEAM_ABSENT | does not compile; adding a scaffold `run_with` would be unrequested production surface |
| `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` (CLI-U) | same | SEAM_ABSENT | same |
| `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` (CLI-U) | same | SEAM_ABSENT | same |
| `a_fail_stop_shutdown_that_ends_with_a_typed_error_is_still_drained_before_exit` (CLI-U) | same | SEAM_ABSENT | same; new observable (the source never drove the error branch) |
| `a_scripted_tunnel_refusal_prints_nothing_to_stdout` (CLI-S) | `common/scripted_control_plane.rs` (`Answer::Json` on the tunnel path) | SEAM_ABSENT | the helper does not exist until slice 02 |
| `end_of_stdin_is_sent_to_the_connection_as_half_close`, `a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout`, `a_scripted_upgrade_then_drop_maps_to_connection_lost` (CLI-S) | helper A1 upgrade route (slice 09) | SEAM_ABSENT | the route does not exist; each characterises existing CLI behaviour, so GREEN on first paste |
| the seven `placement_lint.rs` tests of the end shape | `scan_cli_sources(&sources)` without an allowlist (crafter, step 10-a) | SEAM_ABSENT | does not compile against `scan_cli_sources(&sources, allowlist)` today |
| `the_workspace_cli_tests_hold_to_the_rule` (end shape) | same | SEAM_ABSENT | additionally RED by design on any tree where a CLI file still boots the server |

## Derived (no new body written now)

All 174 baseline tests, grouped in `baseline-inventory.md`. The three CP and two CLI-S parts that a split creates, the table-driven `workload_describe_names_each_vm_boot_failure_cause`, the CONF part `a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id`, `vsock_density` at 3 VMs and the `vsock-density` family are derived or pinned in the feature-delta; none was run in DISTILL (no source was moved, by constraint).

## Not run, and why

- Baseline of the 174 source tests on Metal: not run (the inventory was pinned from source by instruction; the source tests are unchanged by DISTILL).
- `conformance-lint`, `dst-lint`: not run; no conformance or `core`-class source changed.
- The full suite of `overdrive-cli`: not run (DISTILL changed one file's test module; the slice-cadence rule runs the full suite per slice in DELIVER).
