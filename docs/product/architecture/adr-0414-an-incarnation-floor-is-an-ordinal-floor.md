# ADR-0414: An incarnation floor is an ordinal floor

## Status

Proposed (DESIGN of `random-allocation-identity`). Not accepted until the user approves decision D4. Amends ADR-0384 (accepted and implemented): the floor stays in the workload head, its unit changes from the id suffix to the row ordinal. Superseded in the sibling feature if ADR-0420 is approved.

## Context

ADR-0384 scopes a same-id redeploy's rows by a floor over the suffix and rejected an `incarnation` field on every row family because each family needs an envelope bump and every writer must stamp it. Without a suffix the floor needs a new unit. `AllocStatusRow` gains `ordinal` anyway (ADR-0413), and occurrence and probe rows are keyed by allocation id and reached through the allocation row. The mint previously stayed above the floor only because the View ledger (not reset at deletion) held the old keys.

## Decision

`owns(row)` is `row.ordinal >= floor`. Completion raises the floor to one above the highest ordinal of the rows it reads, as today. The floor is hydrated into `WorkloadLifecycleState` and the ordinal rule never issues below it, so a redeclared id issues in scope without relying on the View. The head layout is unchanged (`u32`); its meaning moves from suffix to ordinal. Reconciler Views are neither reset nor deleted: their entries are keyed by unique ids and an entry for an out-of-scope allocation is never read.

## Alternatives considered

- **An incarnation id stamped on every row** (for example the head generation). Rejected: every creator must receive and stamp it, an extra field beside the ordinal that already does the job, and the generation's semantics were not traced in this design.
- **Membership held by the owner** (the View lists the incarnation's ids). Rejected: nine readers outside `WorkloadLifecycle` scope rows (`handlers.rs:2046,2568`, `streaming.rs`, `service_lifecycle.rs:952`, `vm_reclamation.rs:368`, `svid_lifecycle.rs:655`) and may not read another reconciler's View (`reconcilers.md`).
- **Retire the old incarnation's rows at deletion and drop the floor.** Not in this slice: it needs the retirement operation and a teardown stage; it is the sibling feature's ADR-0420.

## Consequences

Positive: the floor machinery and its readers are unchanged apart from the predicate, the mint no longer depends on View residue, and the "scope rests on the id grammar" coupling is gone. Negative: an incarnation's rows remain until the sibling feature retires them (as today).

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 3.1-3.3; ADR-0384, ADR-0413.
