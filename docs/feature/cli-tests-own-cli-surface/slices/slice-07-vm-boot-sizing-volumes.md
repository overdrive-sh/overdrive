# Slice 07: VM boot failures, sizing and volumes

## Goal
Boot-failure causes, declared sizing and volume survival are proven by their owners; rendered wording is tested as pure rendering with no server. Story: US-CTO-4. Allowlist 15 → 12.

## IN
- Files: `vm_boot_failure_vocabulary.rs` (10 live + 1 RED), `vm_resources_sizing.rs` (4), `volume_survives.rs` (9).
- `vm_boot_failure_vocabulary`: typed `TransitionReason`, residue and leak checks (`assert_no_allocation_scoped_vm_residue`) to worker/conformance; the 17 `render::workload_describe` assertions to pure render tests over constructed snapshots (they need no server, so no scripted control plane).
- `scheduled_vm_workload_reaches_running_when_its_first_firing_becomes_due` keeps `#[should_panic(expected = "RED scaffold")]` and its placement.
- `vm_resources_sizing`: guest-observed vCPU and memory to worker/conformance; the `Memory:` line of `describe` to a pure render test.
- `volume_survives`: host or control-plane kvm lane, or a conformance volume file (profile `volume-pool`); the one `render::workload_describe` call becomes a pure render assertion.

## OUT
- New volume or sizing behaviour.

## Learning hypothesis
Confirms: render assertions split off with no server and no new helper. Disproves if: any wording assertion depends on a field only a real server populates (then it is a system assertion and moves with the tests).

## Acceptance criteria
- [ ] AC7.1 The three files start no server; allowlist 12.
- [ ] AC7.2 24 tests accounted for (23 live + the RED); the RED test is still proven RED after the move.
- [ ] AC7.3 Each wording assertion appears exactly once, in a test that calls `render::workload_describe` over a constructed snapshot.
- [ ] AC7.4 Green on ordinary native Metal.

## Driving ports
Exported handler public API; `render::workload_describe(&WorkloadDescribeOutput)`.

## Dependencies
Slices 05 and 06 (helpers, `serve_lifetime_support` importers).

## Estimate
3 days; cut by file.

## Demonstrable in one session
Metal run passes the moved volume and sizing tests; host-lane CLI run passes the render tests; `placement-lint` shows 12.
