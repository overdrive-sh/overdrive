# ADR-0424: A workload that a public Route names cannot be deleted

## Status

Proposed (feature `refuse-delete-of-a-routed-service`, GH #427). Not accepted: the user has not approved DDD-1 / DDD-5 of the feature-delta. Supersedes the workload-deletion ruling R3 ("Routes: left untouched and named in the delete output", `docs/feature/workload-deletion/feature-delta.md`). R3 is implemented and operative (`delete_workload` reads the Route set and lists the ids), so the supersession is explicit.

## Context

A public Route stores its Service by workload id (`ServiceListenerReference`), never by VIP. Deleting the Service leaves the Route declared. The gateway then caches a frontend (VIP and port) for the Route; the Route answers 503 once the head is not `Declared`, and 502 if another workload takes the freed VIP (ADR-0408 pins identity per request but cannot make a deleted target reachable). The delete output names the Route only after the delete is irreversible, and no CLI verb withdraws a Route. Research: `docs/research/gateway/route-to-service-reference-integrity-comprehensive-research.md` (ALB strict, Gateway API loose, Heroku cascade).

User rulings 2026-12-27 (feature-delta D1, D6): the delete is refused, there is no loose mode and no cascade.

## Decision

The `Declared` to `Deleting` transition of a workload is refused (409) while the public Route set names that workload. The check reads the Route-set row; the refusal commits nothing. A delete never changes the Route set. A repeat delete of a `Deleting` or `Deleted` workload is unchanged: the guard governs only the `Declared` to `Deleting` commit. A delete accepted at one instant and a Route naming the workload cannot both hold: the atomicity is [ADR-0426](adr-0426-the-route-and-workload-guards-are-store-transactions-each-requiring-the-key-the-other-writes.md).

The refusal counts the stored Route whether or not this node's public gateway is enabled: the row, not the running gateway, is the reference being protected (proposed, pending the user's ruling on DDD-5). The withdraw that follows needs the gateway enabled and answers `gateway_disabled` otherwise.

## Alternatives considered

- **Loose (Kubernetes / Gateway API): allow the delete, leave the Route dangling.** Rejected by user ruling D6. A delete would silently create public exposure of a missing or recycled backend.
- **Cascade: withdraw the Route in the same delete.** Rejected by D1. A delete must not silently remove public exposure.
- **Warn and confirm, or an opt-in `--keep-routes` flag.** Rejected for now (D6): unrequested scope; it only relaxes a refusal and can be added later.
- **Keep R3 and fix the gateway to re-resolve by name (#425).** Out of scope; the strict policy does not depend on it.

## Consequences

Positive: no Route created by a delete can dangle; the operator learns of the Route before the irreversible step. Negative: the delete of a routed Service needs two operator steps (withdraw, then delete); a node whose gateway is disabled but whose store still holds a Route refuses the delete until the gateway is enabled and the Route withdrawn (DDD-5); on the appliance, where the `serve` unit is image-defined, enabling it is an image change. A Route written before this feature that already names a `Deleting` or `Deleted` workload stays until withdrawn; withdraw works against it unchanged.

Links: [feature-delta DESIGN](../../feature/refuse-delete-of-a-routed-service/feature-delta.md) (DDD-1, DDD-4, DDD-5, interface contracts); ADR-0381, ADR-0382, ADR-0221.
