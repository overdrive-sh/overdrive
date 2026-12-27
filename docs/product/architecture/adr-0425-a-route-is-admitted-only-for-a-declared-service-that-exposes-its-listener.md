# ADR-0425: A Route is admitted only for a Declared Service that exposes its listener

## Status

Accepted (user, 2026-12-27; feature `refuse-delete-of-a-routed-service`, GH #427, DDD-2). Supersedes the sentence "Route admission is unchanged" in workload-deletion DD-9 (`docs/feature/workload-deletion/feature-delta.md`); that behaviour is implemented (`submit_route` validates only the Route's shape), so the supersession is explicit. ADR-0221 / ADR-0222 are not changed: the singleton Route set and the Route-set owner keep their meaning.

## Context

`submit_route` checks a Route's shape and applies it through the Route-set owner. It never reads the target workload. A Route can therefore name a never-declared id, a `Deleting` or `Deleted` workload, a Job, or a Service that does not expose the named port. Each publishes a hostname for something the gateway cannot serve, and each is the dangling Route [ADR-0424](adr-0424-a-workload-that-a-public-route-names-cannot-be-deleted.md) removes from the delete side. Strictness on one side only leaves the other side open. User ruling D3 (2026-12-27), D6.

## Decision

The Route-set owner applies a Route (declare or replace) only when the named workload's head is `Declared`, its declared intent is a Service, and that Service exposes the named port and protocol. The owner reads the head first and the workload's body row second, inside the same command turn that writes the Route set, and the write is guarded by the head bytes it read ([ADR-0426](adr-0426-the-route-and-workload-guards-are-store-transactions-each-requiring-the-key-the-other-writes.md)), so the guard pins the declaration that was classified: the body row is written only in the same transaction as the head, so a body that is not the one the head names implies the head changed and the guard conflicts. The gateway's frontend resolver reads in the same order through the same read function, which returns the head bytes with the classification. Admission does not read the Service's VIP: a freshly deployed Service with no VIP yet is admissible. The refusal carries the class of the target (never declared, `Deleting`, `Deleted`, not a Service, listener not exposed). Replaying an equal Route returns `Unchanged` without admission: a Route in the slot was admitted when it committed, and its target cannot leave `Declared` while the row names it. A Route-set owner that is gone is still `OwnerUnavailable`; a disabled gateway still answers `gateway_disabled` before any parse or read. Withdrawal is not guarded.

The owner, not the HTTP handler, owns the check: the handler cannot make read and write one act, and the owner already holds the store and the Service-resolution logic ([ADR-0222](adr-0222-public-ingress-route-and-gateway-application-owner.md) places Route admission with it).

## Alternatives considered

- **Admission in `submit_route`, before calling the owner.** Rejected: the read and the owner's write are two acts with the delete able to commit between them; the owner would still need the guard, so the handler read would be a stale duplicate.
- **Admit anything; the gateway answers 503 for a bad target.** Rejected by D3: the Route set would still hold the dangling Route.
- **Read the declaration through the revision row the head names.** Considered and unnecessary: body and head are written atomically, so a body read after the head cannot be older than the head, and a newer body conflicts the head `Require`.
- **Check only that the target is not `Deleting`.** Rejected by D3 (widened): an undeclared id, a Job and a missing listener are the same dangling Route.

## Consequences

Positive: a Route set that names only Declared Services; one resolution rule shared with the gateway's frontend resolver. Negative: a Service must be deployed before a Route names it (an operator script that declares the Route first now fails); the owner's existing tests that apply a Route with no declared Service need a seeded Service. The Declared spec is immutable (a differing resubmit is `Conflict`, `decide_submit`), so the head bytes the commit requires also pin the listener set, and head bytes never recur for one id (monotone generation), so the guard has no ABA across delete and redeploy.
Links: [feature-delta DESIGN](../../feature/refuse-delete-of-a-routed-service/feature-delta.md) (DDD-2, DDD-4, interface contracts, Lifecycle Gate Ownership G-2); ADR-0221, ADR-0222, ADR-0408.
