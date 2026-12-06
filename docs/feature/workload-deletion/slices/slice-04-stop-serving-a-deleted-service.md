# Slice 04 — A deleted Service stops being served

**Story:** US-WD-4 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
Deleting a Service leaves no dataplane entry, no healthy backend row, no resolving mesh name and no listener fact behind.

## IN scope
- `DataplaneUpdateService(vip, [])` and the resulting `SERVICE_MAP`, Maglev and `REVERSE_NAT_MAP` cleanup, observed on a real kernel.
- The stale `service_backends` row (empty or removed) and the in-memory name and backend indexes.
- Listener-fact eviction after the purge lands; raw-TCP exposure disappears with the listeners.
- Route handling per R3 (decided): the delete output names every Route that references the workload; Routes stay declared.
- `job stop` keeps facts, VIP and `F` (regression guard).

## OUT of scope
- VIP and `F` release (slice 05); volumes (slice 03).
- Withdrawing one exposure alone (#380); the Route CLI verb (#355).
- Local-backend maps (removed, ADR-0322).

## Learning hypothesis
Disproves: "completing the delete last, with the hydrator still seeing its inputs through the deletion revision, strands neither the dataplane purge nor the DNS name." If it fails, the Service teardown needs its own driver rather than the existing reconcilers.
Confirms: the stop-purge machinery (`stopped_service_dataplane_purge`) extends to delete.

## Acceptance criteria
- After completion `bpftool map dump` shows no entry for the VIP in the service map, Maglev or reverse-NAT.
- The mesh name answers NXDOMAIN; the index holds no entry.
- No `service_backends` row for the Service reports a healthy backend.
- Listener facts are evicted only after the purge.
- A Route naming the workload is named in the delete output and stays declared.

## Dependencies
US-WD-1. Closest test model: `stopped_service_dataplane_purge.rs`.

## Effort and reference class
~1.5 days. Reference class: the stop-purge slice (ADR-0062 R-76), same hydrator path, one more terminal condition.

## Dogfood moment
Same day on Lima or metal: deploy a UDP Service, `dig` it, delete it, `dig` again, dump the maps.

## Pre-slice SPIKE
None.
