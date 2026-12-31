# ADR-0415: Terminal allocation rows are retired by id through one observation-store operation

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D4). Not accepted until the user approves it.

## Context

The observation store has no delete: the only `remove` on any observation table is the per-allocation occurrence eviction inside `write_alloc_lifecycle`. An allocation leaves four row families: its `alloc_status` row, its `alloc_lifecycle_occurrences`, its probe-result rows and its `workload_svid_issue_status` row. Allocation ids are random and never reused (ADR-0411), so a retired id cannot come back by minting; it can come back only through a late writer that creates a row from nothing. The probe runner is one: a probe tick that is already past its cancellation check runs to completion and `write_probe_result` writes the probe table without reading the allocation row (`probe_runner/mod.rs`, `observation_backend.rs`). The same tick cannot run before the allocation's `Running` row, so a probe write for an allocation with no row is never legitimate. A tick already past its check runs to its own `timeout_seconds` (default 5 s) after `stop_alloc`, while deletion retires the row in the next evaluation, so on the delete path of a Service with a wedged guest the late write lands after the retirement and nothing retires it (reachable by code; not observed in 54 real stops against a guest that answered at once, kernel 7.0.0-48: `spike/findings-p2-late-writers.md`). Other writers of these families run inside an awaited dispatch of the workload's target, which the scheduler serialises with the evaluation that retires; the exit observer is the other late writer (ADR-0434).

## Decision

`ObservationStore` gains `retire_allocations(alloc_ids)`. For each named allocation it removes the four row families in one atomic mutation. A held row that is not terminal makes the whole call fail with `RetirementRefused` and changes nothing; an id with no row is skipped; repeating the call changes nothing; no subscription event is emitted. `write_probe_result` for an allocation that holds no `alloc_status` row is a no-op decided in the same transaction as the write. The store checks the terminal precondition because removing a live allocation's row orphans a VM or a lease and no operator can repair it on the appliance. The exact signature, error variant and contract are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.1.

## Alternatives considered

- **A per-workload monotone retirement watermark that rejects writes below it.** Violates nothing required but defends a failure that does not exist: ids are never reused, and the one late creator is made conditional. It would add a persisted table and an envelope and pin newer rows behind an old blocker.
- **Per-allocation tombstones with a reaper.** Violates the no-clock property: age-based tombstone expiry is the Cassandra `gc_grace` and Corrosion reaper failure mode (research F13), and it needs a clock in the retention rule.
- **Retire inside `write_alloc_lifecycle` as an eviction of the oldest rows (as the occurrence ring does).** Violates the guards: the store knows no lease, host artifact or count basis, so it would delete rows other owners still read.
- **Make the probe runner stop before the terminal row is written.** Violates atomicity: cancellation cannot interrupt a tick past its check, so a row can still land; the claim must be made where the write is decided.
- **Drop the store-side terminal check (the planner names only terminal rows).** Not adopted: the check costs one state read inside the transaction and the failure it prevents is unrecoverable; a planner defect is one of Overdrive's own failures.

## Consequences

Positive: one operation, no persisted state, no new envelope; a late probe write cannot leave a row. Negative: all 20 `ObservationStore` implementers gain a required method (2 adapters, 18 forwarders); `write_probe_result` pays one point read inside its existing write transaction; retirement is single-node: deleting rows under gossip merge is GH #337's question (a never-reused id makes a per-id delete marker sufficient there, but merge behaviour is unproven).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.1, 4 (G-1); ADR-0411, ADR-0416, ADR-0434; GH #337.
