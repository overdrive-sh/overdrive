# Slice 01: Route-withdrawal CLI verb

## Goal
An operator withdraws a public Route with one `overdrive` command instead of hand-built `curl` with mTLS files. Story: US-RDR-1 (J-OPS-009). Ships before slice 02 (D4).

## IN
- A CLI verb (shape per feature-delta OQ-1; recommended `overdrive route withdraw <ID>`) calling the existing `ApiClient::withdraw_route`.
- Output: `Route '<id>' withdrawn.` / `Route '<id>' was already withdrawn.` then `Endpoint: <endpoint>`; non-zero exit and the existing `CliError` rendering for 409 (different Route live, `gateway_disabled`), 400, transport.
- Docs at finalize: `reference/cli.mdx`, `how-to/expose-a-service-publicly.mdx` (replace the curl block), `how-to/delete-a-workload.mdx` Limits bullet.

## OUT
- Any server change (no new endpoint, no new status code).
- The gateway-status verb (#355 stays open for it).
- The delete refusal (slice 02).

## Learning hypothesis
Confirms: the existing server contract (`Withdrawn`, `Unchanged`, 409 mismatch) gives an operator-readable result with no server work. Disproves if: the typed errors read poorly through the CLI and need server message changes (then DESIGN must raise a decision).

## Acceptance criteria
- [ ] AC1.1 Live Route withdrawn: output above, exit 0, hostname no longer routed.
- [ ] AC1.2 No Route declared: `was already withdrawn`, exit 0.
- [ ] AC1.3 Different Route id: server 409 message shown, exit non-zero, live Route untouched.
- [ ] AC1.4 Gateway disabled: `gateway_disabled`, exit non-zero.
- [ ] AC1.5 Malformed id: server validation message, exit non-zero; no client pre-validation.
- [ ] AC1.6 Transport and trust errors render as `deploy` does; endpoint from `~/.overdrive/config` only.

## Driving ports
`overdrive route withdraw` -> `ApiClient::withdraw_route` -> `DELETE /v1/routes/{id}`; set up with `overdrive deploy route.toml`.

## Dependencies
None (R-53 exists). Pre-req: gateway-enabled node.

## Estimate
About 1 day: one CLI command, rendering, tests of the verb against a scripted control plane in `overdrive-cli` (no subprocess, CLI's own surface only), the end-to-end journey through the public API in `tests/conformance`, three docs pages.

## Demonstrable in one session
`serve` with gateway flags, `deploy route.toml`, `curl` the hostname (answers), `overdrive route withdraw public-api`, `curl` again (404).
