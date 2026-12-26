# ADR-0421 — A gateway identity read fails closed when the selected endpoint's programmed workload changed since the intent was registered

## Status

Proposed. Not approved by the user. If approved, it amends the consequence bullet of
[ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md)
that accepts a read after a re-association, and refines the input of the comparison in
[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md).

## Context

[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md)
compares the selected backend's identity with the Route's Service identity before the handshake,
so that no handshake octet reaches another workload. The identity the connector compares is read
after the connect from the dataplane's association of the receipt's `BackendId`. That association
is not immutable: a different workload at a memoised endpoint keeps the endpoint's `BackendId` and
the id is re-associated ([ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md));
an id that leaves every generation keeps its last association, and a later workload at that
endpoint is given a fresh id. The read therefore returns the association at the time of the read,
not at the time of the selection. A connect whose interval (the hook, the TCP handshake, the task
wake-up) overlaps such a change is compared against a workload the socket did not connect to, and
the gateway's ClientHello can reach a workload that is not the Route's Service. ADR-0347 recorded
the re-association read as accepted because the handshake still refuses the peer; the contract of
ADR-0409 says no handshake octet is sent.

## Decision

The dataplane owns a monotone association epoch, advanced under the commit guard by every commit
that changes the workload programmed at an existing `BackendId`'s endpoint or removes an id from
every committed generation, and stamps each such id with the epoch. The registered intent records
the epoch before any hook can run for it. The identity read takes the intent and returns the id's
identity only if the id's stamp is not later than the intent's recorded epoch; otherwise it fails
closed with its own typed error, which the connector maps through its existing selected-identity
failure (502, no handshake). A change observed by the read is refused even if it was reverted
(the stamp is an epoch, not a value comparison). Weight and health updates, added endpoints and
other Services' commits are not changes. Userspace only: the BPF hook, the receipt layout and the
maps are unchanged.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| The hook writes a commit generation into the receipt, read from the inner map it selected from | Correct, but needs a wider receipt in two mirrored crates, two more inner-array slots, a verifier re-baseline for a hook with no Tier 2 backstop, a retention rule for superseded generations that needs the registered-intent set this decision already uses, and Tier 3-only proof. Its sole gain, a refusal window starting at the hook instead of at registration, is unmeasured and bounded by one connect. No gain is shown, so the simpler mechanism stays. |
| A new `BackendId` per `(endpoint, workload)`, old ids keep their identity | Rejected in ADR-0347 (two live ids per endpoint, a consumed id per takeover). It also leaves the departure form (an id that left and a fresh id for another workload) and a connect answered later by a new holder unfixed, because a stale immutable id still passes the comparison. |
| Resolve the identity inside `take_receipt` | The window from the hook to `take_receipt` still contains the TCP handshake; it narrows the race and does not close it. |
| Pin the identity at selection only | Closes the case where selection saw the stranger; passes the case where selection saw the Route's Service and the stranger answers later. The late read closes the opposite direction; the property needs both. |
| Reword the ADR-0409 claim and keep the handshake as the only gate | Leaves the operator-visible claim (no stranger receives a handshake octet) weaker than stated, at no mechanism cost. |

## Consequences

- A request whose connect interval overlaps a takeover or departure of its own selected endpoint is
  refused (502, no event) though the handshake might have passed. The next request is a new intent
  and is decided afresh; nothing is cached.
- The property proven is relative to the dataplane's programmed state: a guest that answers at an
  endpoint while the dataplane programs another workload there for longer than the interval is
  outside it, and the exact-peer handshake check remains the backstop for that peer.
- The port method `GatewayConnectDataplane::selected_backend_identity` gains the intent parameter
  and the error enum gains one variant. The Quint selection-receipt model, its named runs and its
  conformance driver change; the BPF programs do not.
- The association of an id is still not immutable. The property that holds instead: a read that
  succeeds returns an identity that was the endpoint's programmed workload for the whole interval
  from registration to the read.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) § "Receipt-bound selected identity (proposed)" (interface contract, Gate G-2, formal protocol model)
- [Quint model](../../../specs/quint/public-ingress-gateway/README.md)
- [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md), [ADR-0233](adr-0233-commit-gated-backend-identity-publication.md), [ADR-0232](adr-0232-gateway-connect-selected-backend-receipt.md)
