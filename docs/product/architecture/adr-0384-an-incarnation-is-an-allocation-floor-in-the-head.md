# ADR-0384: An incarnation is an allocation floor in the head

## Status

> Note: the floor's unit (the attempt suffix of the allocation id) is amended by [ADR-0414](adr-0414-an-incarnation-floor-is-an-ordinal-floor.md): the floor compares `AllocStatusRow.ordinal`, and `AllocFloor::owns` takes a row.

Accepted (2026-12-06, user approval of DD-4). DESIGN of `workload-deletion`, GH #211; R4, D15. Closes DISCUSS OQ4.

## Context

A same-id redeploy must not inherit the earlier incarnation's rows or reconciler state (restart budget, terminal claims, crash facts). Observation rows are keyed by `AllocationId` alone; `alloc_status` rows carry `workload_id`; the observation store has no delete (#320 owns reclaim); `ViewStore::delete` has no production caller and nothing prunes a retired target. Allocation ids are `alloc-<workload>-<N>` and `current_alloc` already depends on the numeric suffix being monotone (ADR-0073).

## Decision

The head holds an allocation floor, and the floor alone identifies the current incarnation: there is no incarnation id (nothing reads one; the floor is what scopes rows). A row belongs to the current incarnation iff its allocation index is at or above the floor; every reader that selects rows by workload id goes through one scoped accessor that applies that predicate. Completion raises the floor above every row of the deleted incarnation; the next create copies the head's floor. A newly minted allocation index is never below the floor (the mint takes the maximum of the floor and the indexes already issued). Reconciler Views are neither reset nor deleted: their entries are keyed by allocation id, so an entry below the floor is never read.

## Alternatives considered

- **An `incarnation` field on `AllocStatusRow`, the lifecycle-occurrence rows and every other row family.** Rejected: an ADR-0048 envelope bump per family, every row writer (shim, exit observer) must stamp it, and probe rows are keyed by allocation id anyway. The suffix floor reuses the monotonicity the restart design already relies on.
- **Reset the View at completion or call `ViewStore::delete`.** Rejected: unnecessary once rows are scoped, and it introduces the unused-pruning mechanism #320 will design.
- **An incarnation id beside the floor in the head.** Rejected: no reader or writer uses it; the floor already distinguishes every incarnation, and an unread field is a second copy of what the floor says.
- **Time-based scoping (rows older than the create).** Rejected: depends on clocks across nodes and crash timing.

> Note (2026-12-30): [ADR-0437](adr-0437-a-workload-head-carries-an-incarnation-identity-that-every-history-record-carries.md) adds an incarnation identity beside the floor. This ADR rejected "an incarnation id beside the floor" because nothing read one; the termination-history families of `restart-history-across-replacement` are the readers (a placement refusal consumes no ordinal, so the floor cannot scope it). The floor itself, its unit and its scoping of allocation rows are unchanged.

## Consequences

Positive: no schema change to any row; no row deleted (D15). Negative: the scope rests on the allocation-id grammar (the same coupling as `current_alloc`); a row whose suffix does not parse is out of scope; terminal rows of deleted incarnations remain until #320.

Links: ADR-0073, ADR-0381; GH #320.
