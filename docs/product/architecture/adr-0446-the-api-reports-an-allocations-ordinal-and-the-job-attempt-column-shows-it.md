# ADR-0446: The API reports an allocation's ordinal and the Job Attempt column shows it

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D9). A user choice among options; not accepted until the user approves it. Replaces the Shape B ruling of `random-allocation-identity` (2026-12-29: `ordinal` not exposed, Attempt column `i + 1`), which that feature handed to this one.

## Context

`GET /v1/allocs?job=<id>` returns the workload's in-scope rows sorted by ordinal ascending; the CLI's Job attempts table prints `i + 1` over the response order as `Attempt`. `i + 1` equals the ordinal only while no row is removed. Once superseded rows retire (ADR-0417), the table holds the retained rows only, so `i + 1` would show the current allocation of a third restart as attempt 1, and the same allocation under a different number each time a neighbour retires. The Service table has no Attempt column; `describe` also shows the restarts count and the termination history from the records of `restart-history-across-replacement`. An ordinal is dense within an incarnation (an issue that wrote no row reuses its ordinal), never reused and never renumbered while the workload exists, and starts at 1 (ADR-0420, if approved; with the floor kept it is also at its initial value in production).

## Decision

`AllocStatusRowBody` gains `ordinal`, the allocation's ordinal within the workload's incarnation. The Job attempts table prints it as `Attempt`. Response order stays ordinal ascending. The Service table is unchanged. The field's exact shape and the OpenAPI change are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.7.

## Alternatives considered

- **Keep `i + 1`.** Violates stability: the number of an allocation changes as rows retire, and the current allocation of the fifth attempt reads as attempt 1. A misleading figure on an operator surface.
- **Remove the Attempt column.** Violates "nothing an operator depends on is lost": the attempt number of the allocation on screen is no longer shown anywhere (`Restarts` and the history are counts and a list, not the position of this row); `Exit`, `State` and `Started` then identify rows by nothing.
- **Show the restart count (`terminations`) in the column.** Violates meaning: a count of terminations of the workload, repeated on every row.
- **Expose the ordinal under another name (`attempt`).** Not adopted: the domain concept is the ordinal (ADR-0413), and two names for one number invite drift.

## Consequences

Positive: a stable, meaningful attempt number that survives retirement. Negative: one additive wire field (OpenAPI regenerated, a CLI test of the column's source), a public commitment to the ordinal's meaning that `random-allocation-identity` deliberately deferred.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.7; `docs/feature/random-allocation-identity/feature-delta.md` section 3.6; ADR-0413, ADR-0417, ADR-0420.
