# Slice 06: VM reclaim and crash

## Goal
Reclamation and crash-mid-launch are proven against the production owners from the owners' suites. Story: US-CTO-4. Allowlist 17 → 15.

## IN
- Files: `vm_reclamation_tier3.rs` (11 tests) and `vm_crash_mid_launch.rs` (1).
- `vm_crash_mid_launch` to `overdrive-host` beside `vmm_launch_in_scope.rs`, with `fixtures/standin_hypervisor.rs` moving with it.
- Reclamation tests to the control-plane/host `kvm-tests` lane or conformance (OQ-3); restart and byte-unchanged terminal-row assertions stay exact.
- Delete `serve_lifetime_support.rs` imports from these two (the file itself goes with its last importer in slice 09).

## OUT
- Boot-failure vocabulary, volumes, sizing (slice 07).

## Learning hypothesis
Confirms: reclamation tests need only `run_server` plus a real data directory, not the CLI's serve entry. Disproves if: they rely on `kill_serve_owner` of a CLI `ServeHandle` (then slice 08's kill/reboot primitive moves earlier).

## Acceptance criteria
- [ ] AC6.1 Both files start no server; allowlist 15.
- [ ] AC6.2 12 tests keep names and assertions; `restart_orphan_terminal_row_is_byte_unchanged_after_reclamation` and the failed-stop twin stay byte-exact.
- [ ] AC6.3 `standin_hypervisor.rs` has one importer (the moved test) and no copy in the CLI crate.
- [ ] AC6.4 Green on ordinary native Metal.

## Driving ports
`run_server` with `NodeAdapters::host`; `CloudHypervisorVmm::with_binary` for the crash test.

## Dependencies
Slice 05 helpers.

## Estimate
2 days.

## Demonstrable in one session
Metal nextest of the host and control-plane kvm lanes passes the 12; `placement-lint` shows 15.
