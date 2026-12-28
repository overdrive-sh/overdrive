# Slice 02: CLI-surface tests against a scripted control plane

## Goal
Every assertion about the CLI's own surface in eight files runs host_pure against a scripted control plane; the system halves reach the control-plane suite or a named covering test. Story: US-CTO-2. Allowlist 34 → 26.

## IN
- Files: `acceptance/service_kind_vm_workloads.rs` (3), `cluster_and_node_commands.rs` (3), `deploy.rs` (6), `deploy_udp_walking_skeleton.rs` (1), `endpoint_from_config.rs` (1), `http_client.rs` (7), `service_submit_streaming_cli_dispatch.rs` (1), `submit_jq_pipeline.rs` (1).
- One scripted-control-plane recipe in the home approved under OQ-2, replacing the copies in `route_withdraw_error_mapping.rs`, `workload_delete_stream_end.rs` and the two in `service_kind_vm_workloads.rs`.
- Scripted answers needed: `POST /v1/workloads` 200 and 400 (`field=replicas`), NDJSON stream, `GET /v1/cluster/info`, `GET /v1/nodes`, `GET /v1/allocs`, a server whose CA differs from the trust triple, a dead port for `Transport`.
- System halves: `Inserted`/digest, persisted `Proto::Udp`, persisted `WorkloadDriver::Vm` go to the control-plane suite; node_list/round-trip duplicates only as OQ-4 is ruled.
- `service_submit_streaming_cli_dispatch` gets a stated outcome instead of tolerated errors.
- Mapping table (assertion -> destination) committed; placements become host_pure.

## OUT
- Server contracts with no CLI half (slice 03), the gateway file (slice 04).
- Rewriting acceptance tests that already start no server.

## Learning hypothesis
Confirms: one small scripted server covers every CLI-surface assertion in these files, including the TLS-mismatch case, so later slices reuse it. Disproves if: a CLI assertion depends on a server behaviour a script cannot state without re-implementing the server (then it is a system assertion and moves).

## Acceptance criteria
- [ ] AC2.1 The eight files start no server; allowlist 26.
- [ ] AC2.2 Each CLI assertion exists in a host_pure test with its scripted answer stated in the test.
- [ ] AC2.3 Each removed system assertion has a destination test or an approved covering test (OQ-4); tests lost 0.
- [ ] AC2.4 The recipe exists once; the old copies are deleted.
- [ ] AC2.5 `cli_submit_streaming_service_routes_to_service_submit_event_consumer` asserts a stated rendered outcome.

## Driving ports
`overdrive_cli::commands::*` and `ApiClient::from_config` against a scripted TLS server on `127.0.0.1:0`.

## Dependencies
User approval of the helper home (OQ-2). Otherwise none.

## Estimate
3 days; DESIGN may cut after `http_client.rs` (file boundary only).

## Demonstrable in one session
`cargo nextest run -p overdrive-cli` on the default host lane passes the eight files with no guest and no server.
