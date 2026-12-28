# Slice 04: Gateway Route surface

## Goal
The Route declare, replace, conflict, status and gateway-disabled behaviour is proven through the server's public API; the operator text and document-shape checks stay in the CLI against a scripted control plane. Story: US-CTO-3 (system halves) with US-CTO-2 (CLI halves). Allowlist 20 → 19.

## IN
- File: `integration/public_ingress_gateway.rs` (8 tests, 956 lines, `serve_fixture` + `issue_fault_store`).
- System halves to `tests/conformance` using `RouteNode` / `PublicApi`: `route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed` (and no Route or gateway keys written), declare/replace/conflict (`the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status`), `a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers`, the issuance-failure status body, the disabled-node fixed body.
- CLI halves to scripted tests: the pinned three-line text in both stream modes, `CliError::InvalidSpec` for a document that is not exactly one Route table, one-shot outcome in both modes, `HttpStatus` typing.
- Check overlap first with `crates/overdrive-gateway/tests/integration/public_ingress_gateway.rs` and `tests/conformance/tests/route_withdrawal.rs` (the disabled-withdraw answer is already there).

## OUT
- New gateway behaviour; the gateway-status verb.

## Learning hypothesis
Confirms: the Route system halves have a non-duplicating home next to the route harness. Disproves if: the gateway crate already holds them (then they are the OQ-4 duplicate list, user-approved before deletion).

## Acceptance criteria
- [ ] AC4.1 The file starts no server; allowlist 19.
- [ ] AC4.2 Every one of the 8 tests is mapped once (moved, split, or an approved covering test).
- [ ] AC4.3 The `issue_fault_store` `#[path]` include leaves the CLI `integration.rs`.

## Driving ports
`DELETE/POST /v1/routes`, `GET` gateway status through `PublicApi`; CLI render functions for the scripted halves.

## Dependencies
Slice 02 (helper).

## Estimate
2 days.

## Demonstrable in one session
Conformance Route tests pass on Metal; `cargo nextest run -p overdrive-cli` renders the three pinned lines from a scripted answer.
