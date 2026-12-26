# ADR-0417: A workload keeps its current allocation and five superseded ones

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D8. A scope limitation (a hardcoded limit with no config surface) is surfaced to the user as S2 with a proposed tracking issue; none is created.

## Context

Retained terminal rows serve diagnostics (`workload describe`, `GET /v1/allocs`) and the operator-facing restart-budget display. The order of "most recent" is the row ordinal (ADR-0413), not the id. Kubernetes keeps a count of old ReplicaSets per owner (`revisionHistoryLimit`, default 10) and Nomad keeps history by age; count-based retention needs no clock, which keeps the rule deterministic under simulation.

## Decision

The rows of the six highest ordinals of a workload (the current allocation and five superseded ones) are kept regardless of state. A row beyond that window is retired when it is terminal and lease-free; a row beyond the window that is not eligible stays and does not hold newer rows. The count is the constant `TERMINAL_ALLOC_RETENTION = 5`, not configurable, and independent of `RESTART_BACKOFF_CEILING`. The highest-ordinal row is never retired while the workload exists.

## Alternatives considered

- **Age-based retention.** Rejected: requires trusting wall clocks and puts a `Clock` in the retention rule.
- **Keep only the current allocation.** Rejected: the crash-loop history an operator reads after a failure would be gone immediately.
- **Per-workload configurable limit.** Not adopted: no consumer needs one yet; tracked as S2 for the user.
- **Retention equal to the restart ceiling.** Rejected as a coupling: no decision in this design depends on the two being equal.

## Consequences

Positive: bounded rows and View keys per workload (window plus blockers). Negative: `restart_budget_from_rows` reads the newest row with an exhausting terminal claim; after more than five later restarts that row can be retired and the display shows no exhaustion. Operators lose per-allocation history older than six allocations.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.3; ADR-0413, ADR-0416.
