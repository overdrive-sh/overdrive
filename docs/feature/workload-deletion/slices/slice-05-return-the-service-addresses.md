# Slice 05 — Return the VIP and frontend address

**Story:** US-WD-5 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
A deleted Service's VIP and mesh frontend address `F` are free when the delete completes, a failed release is retried until the allocator says so, and stop and restart release nothing.

## IN scope
- The release and the "still held?" check work after a delete however it was interrupted (the spec stays readable while Deleting, DD-1); one mechanism for both addresses.
- Release decided from allocator state through `ServiceVipView` and `FrontendAddrAllocator`; retried until free; pacing inputs only in the View.
- Deleting `released_for_deletion`; `FrontendAddrAllocator::release` gets its first production caller, on delete only.
- Restart-safety across the boot rebuild of `F` (DD-6).

## OUT of scope
- Cluster-consistent `F` (#388); VIP pool resizing; dataplane purge (slice 04).

## Learning hypothesis
Disproves: "one source for the spec digest serves both allocators and survives a restart between acceptance and release." If it fails, the VIP and `F` need separate release mechanisms and the delete record must carry more state.
Confirms: no View marker is needed for release.

## Acceptance criteria
- Both addresses free at completion (asserted at the allocator ports).
- Injected allocator delete failure during real `serve` + `deploy` + delete ends with the VIP free (Tier 1 through the allocator port).
- Stop and restart never release.
- Deploy, delete, same-spec redeploy, delete releases again.
- A `serve` restart between acceptance and release still ends with both free.

## Dependencies
Slice 01b, slice 04. Pinned at `vip_allocator_lifecycle.rs` ("design gap surfaced during #251 fix").

## Effort and reference class
~1.5 days. Reference class: ADR-0049 amendment (release-on-deletion), `release_service_vip` executor (`action_shim/mod.rs:3369`).

## Dogfood moment
Same day: deploy and delete Services in a loop under real `serve` and watch pool occupancy return to baseline.

## Pre-slice SPIKE
None.
