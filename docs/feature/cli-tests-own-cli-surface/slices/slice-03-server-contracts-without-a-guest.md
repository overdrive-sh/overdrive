# Slice 03: Server contracts without a guest live with the server

## Goal
Node-file, boot-refusal, submit idempotency, restart-sentinel and volume-pool contracts are proven where the server is, not through the CLI. Story: US-CTO-3. Allowlist 26 → 20.

## IN
- Files: `node_configuration.rs` (8), `walking_skeleton.rs` (3), `workload_restart.rs` (3), `volume_boot_probe.rs` (4), `nested_virtualization_restart.rs` (1), `serve_probe_refusal.rs` (1).
- Also `guest_activation_bound.rs` (2, not on the issue list; it imports `nested_virtualization_restart::{boot, deploy_job, recording_vmm, vm_job}`) per OQ-6.
- Server halves to the control-plane suite or conformance `DirectHandlerHarness`: node file id/region/ports and refusals, digest equality, `Inserted` then `Unchanged`, 409, cluster status, sentinel semantics (`Restarted`/`Resumed`/404), probe and volume-pool refusal.
- CLI halves to scripted tests (slice 02 helper): restart label preservation and non-zero exit, output envelope fields, `describe` text for the withdrawn nested declaration.
- Delete `serve_fixture` helpers no remaining importer uses (the fixture itself waits for slice 09).

## OUT
- `serve_lifetime_fail_stop.rs` (slice 08). The CLI-owned `serve` surface rulings (OQ-7) beyond `serve_probe_refusal`.

## Learning hypothesis
Confirms: node-file loading, boot refusal and the probe are reachable through the exported handler without the CLI's `ServeArgs`. Disproves if: the node-file loader or the probe refusal mapping lives in the CLI crate; those tests are then CLI-owned and become host_pure loader tests, and the "refuses boot" claim needs another proof (OQ-7).

## Acceptance criteria
- [ ] AC3.1 The six files and `guest_activation_bound.rs` start no server; allowlist 20.
- [ ] AC3.2 The eight `node_configuration` tests keep names and assertions where DESIGN places them.
- [ ] AC3.3 Every split test is in the mapping table: each assertion appears once.
- [ ] AC3.4 `nested_virtualization_restart`'s helper exports have no remaining CLI importer.

## Driving ports
Exported server handler public API (`PublicApi`, `ServerConfig` composition) for the system halves; CLI handlers against a scripted server for the CLI halves.

## Dependencies
Slice 02 (scripted helper). OQ-6, OQ-7.

## Estimate
3 days.

## Demonstrable in one session
`cargo nextest run -p overdrive-control-plane` (and conformance on Metal for guest-placed ones) pass the moved tests; `placement-lint` shows 20 entries.
