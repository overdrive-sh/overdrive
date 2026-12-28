# Slice 09: Operator tunnel and fixture retirement

## Goal
The tunnel contract is proven through the server's wire; the last three CLI fixtures go. Story: US-CTO-6. Allowlist 7 → 0.

## IN
- Files: `operator_tunnel_refusals.rs` (4), `operator_tunnel_routing.rs` (6), `operator_tunnel_session.rs` (7), `operator_tunnel_teardown.rs` (6); fixtures `operator_tunnel_support.rs`, `vsock_support.rs`, `serve_fixture.rs`.
- Conformance addition: an HTTP/1 upgrade client speaking the `overdrive-tunnel/1` frames (`DATA`, `HALF_CLOSE`, `END`), replacing `commands::tunnel::tunnel` as the driver; `/proc/net/tcp` observers move with `TunnelRun`'s replacement; `tunnel-peer` guest app in the guest kit (approved under OQ-3).
- Refusals: the three refusals to the control-plane suite or conformance; the HTTP/1-upgrade guard test is raw HTTP. Compare with `crates/overdrive-control-plane/tests/acceptance/tunnel_refusals.rs` before moving (OQ-4).
- Split `the_six_failure_classes_print_six_distinct_messages`: CLI texts stay covered by `acceptance/tunnel_cli_surface.rs`, the server messages move; the `ConnectionLost` mapping gets a scripted CLI test.
- Delete `serve_lifetime_support.rs`, `fixtures/standin_hypervisor.rs` if unused, `serve_fixture.rs`, `vsock_support.rs`, `operator_tunnel_support.rs`, and the corresponding `mod` lines.

## OUT
- Any change to `tunnel_cli_surface.rs`; new tunnel behaviour; per-service tunnel authorization.

## Learning hypothesis
Confirms: a raw upgrade client in conformance carries the tunnel wire byte-exactly, so the tunnel contract no longer needs the CLI client. Disproves if: the CLI framing is part of the contract under test (then the client half is a CLI-surface test and is scripted).

## Acceptance criteria
- [ ] AC9.1 Allowlist has 0 entries; the three fixtures are deleted; no `mod` line for them remains.
- [ ] AC9.2 23 tunnel tests accounted for; the 10 s end bound, 16 MiB each way and 1 GiB stream cases keep their constants.
- [ ] AC9.3 `tunnel_cli_surface.rs` passes unchanged.
- [ ] AC9.4 Green on ordinary native Metal; no hand-installed rule or listener the product does not install.

## Driving ports
Exported handler's tunnel route over HTTP/1 upgrade; `PublicApi` for deploy/stop/restart.

## Dependencies
Slices 01, 05, 08; OQ-3.

## Estimate
3 days.

## Demonstrable in one session
Metal run passes the tunnel tests; `cargo xtask placement-lint` prints no `cli-test-starts-server` and the allowlist is empty.
