# ADR-0395 — The sim observation gossip router gains message-loss, reorder and node-stall hooks

## Status

**Accepted** (feature `dst-seed-exploration`, decision D6b; approved by the user 2026-12-01). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Sim fault hooks". Companion: ADR-0394.

## Context

`.claude/rules/testing.md` § "Fault injection catalogue" promises packet loss, reordering and a Corrosion gossip stall for the DST tier. The sim gossip router has one fixed delay for every message, per-link FIFO queues, and partition/repair; it has no loss, no reorder and no stall. Convergence of last-write-wins observation rows is exactly the property those faults threaten.

## Decision

`SimObservationCluster` gains three hooks, each deterministic, parameterised by explicit values the planner draws and the schedule materialises, and acting only on the deliveries pending at the call (nothing is armed for later): withhold up to N of the pending deliveries on a link; deliver up to W of the pending deliveries on a link in reverse order; stall a node so it neither sends nor applies deliveries until unstalled. `heal_all` repairs partitions, unstalls nodes, and re-offers every delivery that loss withheld. The router draws nothing: no randomness enters a hook.

## Alternatives considered

- **Probabilistic loss and reorder inside the router.** Rejected: outcomes depend on how many draws preceded, so a shrunk schedule (ADR-0399) would change which messages are lost.
- **Budgets armed at the call and consumed by later traffic.** Rejected: what a hook affects would depend on rows that follow it, so a shrink that removes another row could change it; acting on the pending deliveries keeps each row's effect local, at the cost that a hook called with nothing pending does nothing.
- **Loss is permanent.** Rejected: the sim has no anti-entropy, so last-write-wins rows would never converge and the liveness check of ADR-0394 would fail by construction.
- **Leave the catalogue's promise unkept.** Rejected by the user.

## Consequences

- "Loss" in the sim means withheld until heal. This models a transport that retransmits after repair; it does not model Corrosion's own sync protocol and claims nothing about it.
- The cluster builder and the observation `PeerState` lose their dead seed parameter (ADR-0392).
