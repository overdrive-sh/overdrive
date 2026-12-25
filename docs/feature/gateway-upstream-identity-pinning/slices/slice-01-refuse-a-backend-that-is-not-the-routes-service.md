# Slice 01 — Refuse a backend that is not the Route's Service

**Story:** US-GUIP-1 | **Job:** J-OPS-009 | **Feature:** `docs/feature/gateway-upstream-identity-pinning/feature-delta.md`

## Goal
A published hostname only ever reaches the Service its Route names. Retiring or changing that Service never hands the hostname to another application, whatever the teardown order.

## IN scope
- The gateway refuses a request whose dataplane-selected backend belongs to a workload other than the Route's Service; no request octet reaches that workload.
- The real reproduction through the production composition (`run_server` and the deploy and delete handlers, in-process; never the `overdrive` binary): a Service and its Route, deletion of the Service, a second Service onto the freed VIP and port, an external HTTPS request.
- The new-VIP variant: a Service redeployed with a changed digest while the gateway holds the old frontend.
- Guards against over-refusal: `workload restart` and same-id redeploy.
- A refusal leaves the gateway status row, the Route, the allocator and the delete flow unchanged.
- The public response for the refusal per ruling Q1 (recommended: status-only 502).

## OUT of scope
- The operator-visible event (slice 02).
- Re-resolving the gateway frontend when a VIP changes (L1, #425).
- Any change to the Route, the VIP allocator, the delete flow or `GET /v1/gateway/status`.
- Route withdrawal verb (#355); more than one Route (L6, #352); authorization (related #81, #269).

## Learning hypothesis
Disproves: "an identity comparison at the point the request is dialled closes the class without a teardown gate, a head watcher or a VIP quarantine." If it fails (for example, the expected identity cannot be established for a deleted Service without a store read, or the selected identity is not available before the handshake), the class needs a different owner than the connector, and DESIGN returns to the rejected alternatives with that evidence.

## Acceptance criteria
- Deploy A with a Route, delete A, deploy B onto A's VIP and port: a request for A's hostname is refused and B's workload receives no request octets.
- A Service redeployed with a changed digest and a new VIP, with B holding the old VIP and port: the same refusal.
- `workload restart` and a same-id redeploy of the named Service are served as today.
- The gateway status row is unchanged by a refusal; the Route, allocator and delete flow are untouched.
- No new per-request store read; `NoBackend` stays 503.

## Dependencies
public-ingress-gateway and workload-deletion, both delivered. Closest test model: `tests/conformance/tests/public_ingress_gateway_end_to_end.rs` and the E15 operator-journey expectation.

## Effort and reference class
~2 days. Reference class: the exact-peer slice of public-ingress-gateway (ADR-0346), one more comparison in the same place.

## Dogfood moment
Same day on native metal, through the conformance test that drives `run_server`: serve `pay-api` under its Route, delete `pay-api`, deploy `docs-site` onto the freed VIP and port, request the Route again and read `docs-site`'s receipt counter (no HTTP request, no handshake octet).

## Pre-slice SPIKE
None. DESIGN confirms by reading the vendored sources that the identity for the selected backend is available before any request octet is written (it is today: `connector.rs:55-65`); no kernel claim is made here.
