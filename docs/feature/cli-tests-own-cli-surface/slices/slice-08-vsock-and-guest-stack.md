# Slice 08: Vsock and guest stack

## Goal
Vsock fault, density, walking-skeleton, guest-stack mTLS egress and serve fail-stop contracts are driven through the public API; the cohort-shaped density test is resolved. Story: US-CTO-5. Allowlist 12 → 7.

## IN
- Files: `vsock_fault_matrix.rs` (5), `vsock_density.rs` (2), `vsock_walking_skeleton.rs` (1, ~250 lines), `guest_stack_mtls_egress.rs` (9), `serve_lifetime_fail_stop.rs` (4).
- Conformance harness addition: kill-and-reboot of the exported handler over the retained data directory (replaces `kill_serve_owner`/`reboot_serve`), plus the capture and ephemeral-range guards from `vsock_support` (approved under OQ-3).
- `vsock_density`: small fixed case to conformance; the 64-VM point as OQ-5 is ruled.
- `guest_stack_mtls_egress`: non-mesh passthrough, cleanup-owner and exit-78 tests to conformance; the describe render test to a pure render test; the five synthetic packet-decoder tests (one a proptest) to `overdrive-testing` or host with no guest; `assert_exact_operator_stopped_service_lifecycle_delta` moves with `vsock_walking_skeleton`.
- `serve_lifetime_fail_stop`: supervisor and nft behaviour to conformance beside `shared_guest_network_fail_stop_recovery.rs`; CLI-owned precedence and exit mapping per OQ-7.
- `vsock_walking_skeleton` may be split into 2-3 tests only if every assertion is kept once.

## OUT
- Tunnel files, fixtures (slice 09).

## Learning hypothesis
Confirms: the conformance harness can restart the production server over a retained data directory and observe reclamation without CLI handlers. Disproves if: a test needs the CLI `ServeHandle` itself (OQ-7).

## Acceptance criteria
- [ ] AC8.1 The five files start no server; allowlist 7.
- [ ] AC8.2 21 tests accounted for; the proptest keeps its case count.
- [ ] AC8.3 No system test uses `commands::deploy`, `describe` or `stop` as its driver.
- [ ] AC8.4 `vsock_density`'s 64-VM test is not left at cohort size in a conformance lane.
- [ ] AC8.5 Green on ordinary native Metal.

## Driving ports
Exported handler; `PublicApi`; host nft/netlink observers.

## Dependencies
Slices 01, 05; OQ-3, OQ-5, OQ-7.

## Estimate
3+ days; cut `guest_stack_mtls_egress` (2,600 lines) from the rest if needed.

## Demonstrable in one session
Metal run passes the fault matrix; `placement-lint` shows 7.
