# Slice 01: Conformance hosts a real-guest lane

## Goal
Prove `tests/conformance` can host `Lane`-shaped real-guest tests through the public API, using the two leaf files nothing else imports. Story: US-CTO-1 (`job_id: infrastructure-only`). Allowlist 36 → 34.

## IN
- Move `integration/guest_public_dns.rs` (4 tests) and `integration/nested_virtualization_guest.rs` (2 tests) to `tests/conformance`, names and assertions unchanged.
- Add only what these six need to the conformance harness: deploy, describe (allocation rows through the public API) and stop for a VM Service/Job, a `RemotePeer`, the scripted DNS upstream and host resolver file. Each addition is listed for user approval (feature-delta OQ-3).
- Placement `#[overdrive_test(guest = "cgroup-default", profile = "nested")]` (profile as DESIGN pins) on each test.
- Delete the two source files, their `mod` lines in `integration.rs` and their allowlist entries.

## OUT
- `vsock_support::Lane` stays in the CLI for its other importers; it is not rewritten here.
- Kill-and-reboot of the server (slice 08), the tunnel client (slice 09).
- Any change to `PublicApi` beyond what the six tests call.

## Learning hypothesis
Confirms: conformance (no `overdrive-cli` dependency, no `kvm-tests` feature, guest placement by attribute) can run real-guest, public-API-driven tests that previously used CLI handlers, so slices 05-09 are mechanical. Disproves if: describe, `RemotePeer` or `HostResolverFile::take()` cannot work without the CLI's serve fixture (then DESIGN revisits where the harness lives, OQ-3).

## Acceptance criteria
- [ ] AC1.1 Six tests exist in `tests/conformance` under their original names with their original assertions; the two files are gone from the CLI.
- [ ] AC1.2 Allowlist has 34 entries; `placement-lint`, `conformance-lint` clean.
- [ ] AC1.3 Each test is guest-placed and passes on an ordinary native Metal run; each also fails when its stimulus is withheld (shown once, not retained).
- [ ] AC1.4 `tests/conformance/Cargo.toml` has no `overdrive-cli` dependency.

## Driving ports
`run_server` through the conformance harness; `PublicApi` (`submit_workload`, `get`, `stop_workload`); no CLI handler.

## Dependencies
None. Pre-req: Metal box with a prepared guest kit.

## Estimate
2-3 days (the harness additions dominate).

## Demonstrable in one session
`cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` lists and passes the six; `placement-lint` reports 34 allowlist entries.
