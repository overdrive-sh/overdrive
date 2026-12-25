# ADR-0408 — A gateway request reaches only the workload its Route's Service names

## Status

Proposed — pending user approval (DESIGN of `gateway-upstream-identity-pinning`, 2026-12-25).
If accepted, this ADR amends [ADR-0346](adr-0346-gateway-client-mtls-requires-the-selected-backends-workload-identity.md),
which is implemented.

## Context

[ADR-0346](adr-0346-gateway-client-mtls-requires-the-selected-backends-workload-identity.md)
makes the gateway require that the upstream peer's sole SPIFFE URI SAN equal the
workload identity of the backend the dataplane selected. The selected backend is
whatever the dataplane programmed for the Route's resolved `(VIP, port)` at connect
time. The comparison therefore proves the peer is the backend the dataplane chose;
it never consults the Route.

The Route names its Service (`ServiceListenerReference.service`, a `WorkloadId`), and
the gateway resolves that name to a VIP once, keeping the frontend until the Route set
changes. A Route stays declared when its Service is deleted
([workload-deletion R3](../../feature/workload-deletion/feature-delta.md)), and the
Service VIP allocator frees a VIP at teardown and hands the lowest free VIP to the
next Service ([ADR-0049](adr-0049-platform-issued-service-vip-allocator.md), reuse on release). The
same stale frontend arises when a Service is redeployed with a changed spec and
receives a new VIP. In both cases the dataplane selects a backend of another
workload, the selected identity names that workload, and the existing check passes:
a hostname declared for one Service is answered by another application
(GH #423; premise traced in the feature delta).

Identity available at the peer is the workload identity only
([ADR-0344](adr-0344-a-workload-svid-names-the-workload-not-the-allocation.md)): the
SVID carries neither the allocation nor the spec digest.

## Decision

The identity a gateway request may reach is the workload identity of the Service the
Route names: `SpiffeId::for_workload` of the Route's Service, a pure function of the
Route that needs no store read. The authenticated upstream peer must carry exactly
that identity. The pin is at workload granularity: every allocation of the named
workload is served (restart, same-id redeploy); any other workload is refused. The
dataplane's selected identity stays an input to the gateway, but no longer defines
what is allowed.

This amends ADR-0346: its "selected backend's workload identity" becomes "the Route's
Service workload identity"; the remainder of ADR-0346 and ADR-0234 (separate trust
domains, gateway SVID, no `AllocationId`, no plaintext or alternate-backend fallback)
is unchanged.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| Keep "peer equals selected backend" and add a gateway watcher that withdraws on head change (#423 rejected alternative) | Races the VIP release; only an ordering fix; the gateway would hold a second teardown mechanism (D7). |
| Gate on the gateway status row, or quarantine freed VIPs (#423 rejected alternatives) | Timing heuristics over the allocator; do not cover the new-VIP case. |
| Pin the spec digest or an incarnation | The SVID does not carry either, so the peer cannot prove it; it would also refuse a same-id redeploy with a new spec (D5). |
| Pin the allocation | ADR-0234's mistake, superseded by ADR-0346 for the same reason. |
| Re-resolve the frontend from the head on every request | A store read on the request path (guardrail) and a distinct liveness outcome tracked in #425. |

## Consequences

- A hostname is bound to a workload id, not to application content: redeploying an
  unrelated application under the same id is served, as for every other identity in
  the platform (ADR-0344).
- A Service whose VIP changed stays refused or 503 until the Route set changes; the
  pin makes this safe, not live (#425). The stale frontend lasts as long as a public
  keep-alive connection admitted under it survives: a connection's lease retains one
  snapshot for its whole life, up to `max_requests_per_connection` requests. The pin
  applies to every one of those requests.
- The pin binds the hostname to a workload id. Whoever re-registers that id after a
  delete receives its traffic and is correctly authenticated as that workload. This
  is intended (D5) under the single-operator model; operator authorization of Route
  and workload changes and tenancy are tracked in #81 and #269, and withdrawing a
  dangling Route from the CLI in #355.
- The Route, the allocator and the delete flow are unchanged.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) (interface contract, Lifecycle Gate Ownership)
- [ADR-0346](adr-0346-gateway-client-mtls-requires-the-selected-backends-workload-identity.md), [ADR-0344](adr-0344-a-workload-svid-names-the-workload-not-the-allocation.md), [ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md), [ADR-0234](adr-0234-exact-peer-gateway-client-mtls.md)
