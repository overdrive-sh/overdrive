# ADR-0409 — The gateway connector refuses a selected backend that is not the Route's Service before the handshake

## Status

Accepted — approved by the user 2026-12-25 (DESIGN of `gateway-upstream-identity-pinning`).

Pending proposal: [ADR-0421](adr-0421-a-gateway-identity-read-fails-closed-when-the-selected-endpoints-programmed-workload-changed-since-the-intent-was-registered.md) (Proposed) refines the input of the comparison below (the selected identity is read bound to the intent). This decision is unchanged until that proposal is approved.

## Context

[ADR-0408](adr-0408-a-gateway-request-reaches-only-the-workload-its-routes-service-names.md)
fixes what identity a request may reach. Where that identity is compared, and what
the public client and the operator see on a mismatch, are separate choices. The
connector already performs, per request: one selection (receipt), resolution of the
selected backend's identity, then the client mTLS handshake with an exact-peer check
([ADR-0346](adr-0346-gateway-client-mtls-requires-the-selected-backends-workload-identity.md)).
A request is a fresh upstream connect each time, so no upstream state is cached
across requests. The user ruled (Q1, 2026-12-25) that a refused mismatch answers
`502 Bad Gateway`, status only, and that 503 keeps meaning only that the dataplane
selected no backend ([ADR-0242](adr-0242-backend-unavailability-is-a-typed-outcome-at-the-gateway-consuming-port.md)).

The selection happens inside `connect(2)`, so the TCP connection to the selected
backend exists before any identity is known; a refusal can only avoid what follows.

## Decision

The connector receives the Route's expected identity and, after the receipt is
validated and the selected backend's identity is resolved, compares the two. A
mismatch ends the connect before the handshake with its own typed error that carries
both identities; the connector's cleanup closes the dialled socket and releases its
intent and ledger slot. No handshake octet and no request octet reach the selected
workload. The public response is an empty `502`. A match proceeds to the existing
client mTLS handshake unchanged: its exact-peer check against the selected identity,
now shown equal to the Route's, stays as the cryptographic backstop for the peer that
actually answers. The gateway-client mTLS port and its call are untouched.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| Pass the Route's identity to the handshake only and let the peer-mismatch error carry the answer (the issue's Direction taken literally) | Sends a handshake to the stranger first; leaves the dataplane's selected-identity resolution with no gate and no caller, so ADR-0347's association would be unused; the operator event would depend on the stranger presenting a valid certificate. |
| Reuse the existing peer-mismatch error for the new refusal | One variant for two distinct causes (stale frontend versus a bad peer), so the event and the status mapping would need to read a field to tell them apart (`rust.md` § Errors). |
| Answer 503 as if the Service had no backend | Rejected by Q1: 503 keeps meaning "no selected backend". |
| Compare at Route evaluation or on the workload head | Does not close the frozen-frontend case or a new VIP; it is the withdraw-on-head mechanism #423 rejected. |

## Consequences

- The refused request costs one `connect(2)` to the other workload's address (the
  selection needs it) and no more; a refused request is cheaper than today's. The
  other workload's inbound leg ends the connection at EOF before its handshake, and
  the guest relay dial, the step that takes a flow-quota slot, follows only a
  successful handshake, so a refused request takes no slot.
- Both gates must hold for a request to be delivered: the selected identity and the
  authenticated peer each equal the Route's Service identity.
- A mismatch discovered only at the handshake (selected equals the Route's Service,
  peer differs) stays the existing peer-mismatch failure.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) (interface contract)
- [ADR-0408](adr-0408-a-gateway-request-reaches-only-the-workload-its-routes-service-names.md), [ADR-0346](adr-0346-gateway-client-mtls-requires-the-selected-backends-workload-identity.md), [ADR-0242](adr-0242-backend-unavailability-is-a-typed-outcome-at-the-gateway-consuming-port.md), [ADR-0240](adr-0240-single-upstream-attempt-per-public-request.md)
