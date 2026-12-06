# ADR-0386: Address release is decided from allocator state

## Status

Accepted (2026-12-06, user approval of DD-6). DESIGN of `workload-deletion`, GH #211; D3, D4. Closes DISCUSS OQ3.

## Context

`service_vip_release_emission` needs `service_spec_digest`, derived from a body no production path withdraws, and an act-once `released_for_deletion` marker is fsynced before the release runs, so one failed allocator write is never retried (`reconcilers.md` § "A View decides when to act, never whether an effect is in place"). The frontend address `F` is in memory, keyed by mesh name, rebuilt at boot from the intent scan (Service bodies), and `FrontendAddrAllocator::release` and `ListenerFactStore::remove_workload` have no production caller. Releasing the VIP before the dataplane purge leaves `ServiceMapHydrator` unable to derive the service id; evicting facts early strands the slot.

## Decision

After the service purge is observed (backend row empty, programmed fingerprint `None`), the planner emits, each tick and only for what is still held: one in-memory release of the service frontend (listener facts and the frontend address together) while either is present, and the existing VIP release while the allocator reports a VIP for the digest. "Held" is read through the listener-fact, frontend-address (a new read port) and VIP views; "done" is the allocator reporting free. The digest is `spec_digest` of the declared revision's intent. `released_for_deletion` and `service_vip_release_emission` are deleted. Because the body stays through Deleting, `F` is re-assigned at boot for a Deleting Service and then released; no `F` persistence is added. Stop and restart never emit these actions (D3).

## Alternatives considered

- **Keep an act-once View marker.** Rejected: the defect #211 names.
- **Persist `F`.** Rejected: not needed, rebuilt from the body that still exists; cross-node consistency is #388.
- **Release everything in one tick regardless of purge.** Rejected: strands the dataplane purge (G-4 counterexample).

## Consequences

Positive: retry falls out of level-triggered convergence; a restart between purge and release still frees both addresses. Negative: one new action (the existing VIP release is reused) and one new read port; hydrator `managed_targets` is narrowed to rows with a listener fact so evicted services stop logging an unresolvable-proto warning each pass.

Links: ADR-0049 (amended 2026-06-28), ADR-0062, ADR-0072, ADR-0385; GH #388.
