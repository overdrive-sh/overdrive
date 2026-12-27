# ADR-0426: The Route and workload guards are store transactions, each requiring the key the other writes

## Status

Accepted (user, 2026-12-27; feature `refuse-delete-of-a-routed-service`, GH #427, DDD-3).

## Context

[ADR-0424](adr-0424-a-workload-that-a-public-route-names-cannot-be-deleted.md) reads the Route-set row before the delete commits; [ADR-0425](adr-0425-a-route-is-admitted-only-for-a-declared-service-that-exposes-its-listener.md) reads the workload head before the Route-set write. Today the delete handler reads the Route set outside its commit, and the Route-set owner writes with a plain `put`. Two writers (the delete handler and the Route-set owner task) each decide from a key the other writes. `rust.md` § "Check-and-act must be atomic" forbids the split. User ruling D2.

The intent store already offers the primitive: a `Require` guard in `IntentStore::txn` may name any key, is evaluated against the state at write-transaction begin before any write, and conflicts the whole batch if it fails (ADR-0382; `redb_backend.rs:357-375`, redb write transactions serial).

## Decision

Each side commits one store transaction that requires the key the other side writes.

- The delete commit requires the head bytes it read **and** the Route-set row bytes it read (absent when the row is absent).
- The Route-set owner's apply commit requires the head bytes of the named workload it read and writes the Route set.

Whichever transaction commits first changes the key the other requires, so the second reports `Conflict`, writes nothing, and its owner re-reads and re-decides: the delete then sees the Route and refuses; the apply then sees `Deleting` and refuses. The owner re-reads and re-decides until decided: each `Conflict` means the named workload's head bytes changed, and head bytes change only on an operator-paced delete or create commit, so the loop needs no attempt budget. The unbounded loop relies on the `IntentStore::txn` contract that a batch returns `Conflict` only when a `Require` mismatches (`intent_store.rs:339-342`); store faults return `Err`, which ends the turn. No store primitive is added and no lock or shared owner is introduced. The owner's own transaction does not require the Route-set row: the owner's task is its only writer (withdraw runs in the same task).

## Alternatives considered

- **Route the delete's Route check through the Route-set owner task (a command that answers "does a Route name X").** Rejected: the answer is stale the moment it is returned; the delete would still need a store guard, and the delete would depend on the gateway being enabled (the owner exists only then).
- **A process-wide mutex shared by the delete handler and the owner.** Rejected for the reason ADR-0382 rejected it: correct only in one process; the guard would live in handlers, not the store.
- **Move the Route set under the workload head transaction (one aggregate).** Rejected: the Route set is a node-singleton aggregate (ADR-0221) with its own owner; merging them couples the gateway's lifecycle to every workload head write.
- **A new multi-key conditional primitive on the store.** Rejected: `Require` already expresses it.
- **A Quint module with a conformance driver for the two guards.** Rejected: it would restate the store's `Require` contract and the read-order rule, which deterministic interleaving tests falsify directly.

## Consequences

Positive: the invariant "the Route set names only Declared workloads" holds across every commit, by the store's own contract, with no new surface. Negative: any change of the Route-set row can `Conflict` a delete that read the old bytes; the delete's existing two-attempt re-read absorbs it. The gateway's boot writes the canonical empty set before the server is spawned, so it cannot conflict a delete. The Route-set owner gains a re-decide loop.

Links: [feature-delta DESIGN](../../feature/refuse-delete-of-a-routed-service/feature-delta.md) (DDD-3, store contract, Formal protocol model); ADR-0382.
