# Slice 05: VM run and stop

## Goal
VM exit and stop classification, confinement and the VM journey are proven by the owner, and the shared VM helpers are promoted out of the CLI crate. Story: US-CTO-4. Allowlist 19 → 17.

## IN
- Files: `vm_walking_skeleton.rs` (14), `vm_stop_restart_and_vmm_death.rs` (14).
- Cross-owner terminals and the journey (`vm_workload_runs_to_completion_and_exit_code_reaches_operator`, `host_killed_hypervisor_is_a_crash_treated_like_a_crashed_process`, `operator_stop_is_terminated_and_consumes_no_restart_budget`, `unresponsive_guest_is_stopped_within_bounded_grace_never_a_crash`) to conformance (checking overlap with `vm_lifecycle_completion.rs`).
- Single-owner tests (seccomp filter, Landlock rules, reflink refusal, guest-supervisor reaping, guest-control teardown with the in-file `Vmm` double) to host or worker.
- `confinement_adds_no_new_operator_surface` becomes a pure `render::workload_describe` test.
- Promote `TeardownBound`, `write_toml`, `build_spin_binary`, `stage_rootfs_with_extra_binary`, `vm_job_toml` to the home OQ-3 selects; keep each CLI importer compiling until it leaves.
- The two boot-refusal tests that assert `CliError.to_string()` assert the server's refusal through the public API instead; the string they check is the server's.

## OUT
- Reclamation, boot-failure vocabulary, sizing, volumes (slices 06-07).

## Learning hypothesis
Confirms: helpers can be promoted once and shared without a flag day, and a mixed 14-test file splits by owner cleanly. Disproves if: the helpers depend on `serve_fixture` internals (then DESIGN chooses OQ-3 option b for this cluster).

## Acceptance criteria
- [ ] AC5.1 Both files start no server; allowlist 17.
- [ ] AC5.2 28 tests accounted for; the single CLI-surface test is host_pure.
- [ ] AC5.3 Promoted helpers exist once; the CLI importers in later slices compile against them.
- [ ] AC5.4 Each moved real-guest test is green on ordinary native Metal.

## Driving ports
Exported handler public API; `Vmm`/`VmDriver` ports for single-owner tests.

## Dependencies
Slice 01 harness; OQ-3.

## Estimate
3+ days; cut by file (`vm_walking_skeleton` first, it owns the helpers).

## Demonstrable in one session
Metal run of the moved package passes the stop/exit tests; `placement-lint` shows 17.
