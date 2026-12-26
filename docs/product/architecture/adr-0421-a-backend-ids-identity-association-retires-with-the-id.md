# ADR-0421 — A backend id's identity association retires with the id

## Status

Proposed. The user chose this decision over the alternatives below on 2026-12-26; the ADR stays
Proposed until the design review completes. It narrows the retention of an association beyond its id
that [ADR-0233](adr-0233-commit-gated-backend-identity-publication.md) and
[ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md) state, and
supports the comparison in
[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md).

## Context

[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md)
compares the selected backend's identity with the Route's Service identity before the handshake, so
that no handshake octet reaches a workload the dataplane did not hold programmed as the Route's
Service. The property is relative to the dataplane's programmed state. The connector reads the
identity after the connect from the dataplane's association of the receipt's `BackendId`.

An association is never removed: an id that leaves every committed generation keeps its last
workload for the process lifetime, and the allocator memo of its endpoint is released only when the
post-commit map sweep removed the id. The only recorded reason for the retention is that an old
receipt can still resolve; the connector is the only reader and reads within the connect interval.

This decision defends two things and no more:

- **A read of an id that departed between selection and read.** On the production path such a read
  can return a stranger only in a narrow window: the endpoint's guest address is released only after
  its VMM is reaped, so a guest of another workload holds the address while the dataplane still
  programs it only if the pool grants it before the row change retracts it (a boot-reserved lease the
  cursor never advanced past, or a cursor wrap).
- **The unbounded growth of the association table**: one entry per id ever minted, never removed.

It does not close the larger exposure. After a serve restart a stale persisted row can name a guest
address the pool has reissued, and the wrong tenant can then receive the gateway's ClientHello (SNI
and ALPN for the Route's hostname); the exact-peer check refuses it and no HTTP octet is sent. That
exposure is tracked by GH [#424](https://github.com/overdrive-sh/overdrive/issues/424), whose proposed
direction is [ADR-0422](adr-0422-a-guest-address-is-programmable-only-while-bound-to-its-holder.md)
(Proposed), and is not changed here.

A live id is not re-associated to a different workload on the production path: another VIP at the
endpoint is refused, and a recycled frontend passes through an empty generation first.

## Decision

In the commit that removes a `BackendId` from every committed generation, the dataplane removes the
id's association and releases the id's allocator memo together, in the same write-guard section that
publishes. This holds on both production paths: a departure within a non-empty update, and the empty
update that withdraws a frontend. The post-commit `BACKEND_MAP` sweep no longer releases any memo.
The memo release is part of retirement because a retired id whose memo is still held would be handed
to the endpoint's next programming and published `Applied` for whichever workload is programmed
there, which makes a departed id readable again as a different workload. A read of a retired id fails
closed with the existing missing-identity error, which the connector already maps to a 502 with no
handshake and no identity-refusal event; no error variant is added. The endpoint's next programming
is given a fresh id. A re-association of a live id (ADR-0347) is unchanged. Userspace only: the port,
the intent, the BPF hook, the receipt layout and the maps are unchanged.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| Retire the association and also fence a live id's re-association with a registration-bound epoch (a cross-crate intent field, a new port parameter and error) | It closes a re-association that the production path does not produce (another VIP is refused and a recycled frontend passes through an empty generation); only the seeded sim produces it. It costs a port and intent change across eight implementers and seven literals, a larger exhaustively checked model and a conservative extra refusal. Not chosen (user ruling 2026-12-26) |
| The hook writes a commit generation into the receipt, read from the inner map it selected from | Needs a wider receipt in two mirrored crates, two more inner-array slots, a verifier re-baseline for a hook with no Tier 2 backstop, a retention rule that needs the set of registered intents, and Tier 3-only proof; no measured gain |
| A new `BackendId` per `(endpoint, workload)`, old ids keep their identity | Ruled out by ADR-0347 (two live ids per endpoint, a consumed id per takeover) |
| Retire the association at the commit but release the memo only when the sweep removed the id | A deferred sweep keeps the memo, so the endpoint's next programming reuses the retired id and publishes it for the workload now programmed there; a receipt naming the id then reads that workload. Rollback already releases the memo without waiting on a map removal |
| Resolve the identity inside `take_receipt` | The window from the hook to `take_receipt` still contains the TCP handshake; it narrows and does not close |
| Pin the identity at selection only | Closes the case where selection saw the stranger; passes the case where selection saw the Route's Service and the stranger answers later |
| Reword the ADR-0409 claim and keep the handshake as the only gate | Leaves the association table unbounded and the operator-visible claim weaker, at no mechanism cost |

## Consequences

- A connect whose selected id leaves programming before the read is refused (502, no handshake)
  instead of being compared against the departed workload. This includes an id that departs because
  the same workload's replacement is programmed at another endpoint: every id departure refuses an
  in-flight connect that selected it. The cost is one failed request, the next request is a new
  connect decided afresh and nothing is cached; the cost is accepted.
- The association table is bounded by the ids some generation names.
- Retirement does not depend on the best-effort map sweep: a deferred sweep leaves an orphan map
  entry under an id no generation names and cannot make an association readable or an id reusable.
  The orphan entry is the existing cleanup-debt exposure of ADR-0233; no slot of any published inner
  map names the id, so the hook cannot select it. A later update's scan removes the entry.
- The property proven is relative to the dataplane's programmed state. After a serve restart the
  wrong tenant can receive the ClientHello until #424 closes (see Context); this decision does not
  change that.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) § "Association retires with its id (proposed)" (production reachability, interface contract, reversed statements, Gate G-2, formal protocol model, boundary scenarios)
- [Quint model](../../../specs/quint/public-ingress-gateway/README.md)
- [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0347](adr-0347-dataplane-backend-identity-association-carries-the-workload-identity.md), [ADR-0233](adr-0233-commit-gated-backend-identity-publication.md), [ADR-0232](adr-0232-gateway-connect-selected-backend-receipt.md)
