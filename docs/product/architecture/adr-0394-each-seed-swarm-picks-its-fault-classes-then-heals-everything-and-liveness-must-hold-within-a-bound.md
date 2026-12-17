# ADR-0394 — Each seed swarm-picks its fault classes, then heals everything, and liveness must hold within a tick bound

## Status

**Accepted** (feature `dst-seed-exploration`, decision D6; approved by the user 2026-12-01, with the user's later rulings on fault classes, clearing hooks and scenario extension). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Fault vocabulary, planning and heal". Companion: ADR-0395.

## Context

About sixty fault hooks exist across the Sim adapters. None is drawn from a seed; each scenario fires the few its author wrote, so a property that needs a combination of two faults is never tried. Several persistent faults have no clearing form, and `SimClock::step_wall_clock_back` cannot be undone.

## Decision

Each timeline scenario declares the fault classes that can affect its property: the scenario's world holds (or its extension adds) the adapter the class mutates, the owner reacts to the fault in a way the property constrains, and, for a scenario validated against a Quint spec (ADR-0401), the fault has an action in the spec's alphabet. A scenario that fires no hook of a declared class today is extended so that it receives it; there is no "only what it fires today" rule.

For each seed the planner draws, from the scenario's `faults` stream, k of the n declared classes (k uniform in 1..=n, the swarm-testing pick) and a weight for each chosen class; the weight sets how many fault rows of that class are planned. The run has two phases:

1. **Fault phase**, bounded: workload and fault rows interleave; safety checks run after every row.
2. **Heal phase**: one `heal` row clears every remaining fault by its clearing form (a one-shot fault self-clears; the gossip router's `heal_all` re-offers withheld deliveries). The driver then advances the paused clock up to the scenario's declared liveness bound, and the scenario's liveness must hold by then.

Every persistent fault has a clearing form; sim-only clearing hooks are added where one is missing. `SimClock::step_wall_clock_back` stays a one-off jump with no undo; liveness must still hold after it. The heal derives the classes to clear from the fault rows that remain in the schedule, so a shrunk schedule heals exactly what it still faulted.

## Alternatives considered

- **Every applicable fault on every seed.** Rejected: faults that mask each other make the failing combination unreadable, and a property that breaks only when a fault is absent is never exercised (swarm testing; `docs/research/testing/formal-verification-and-dst-comprehensive-research.md`).
- **Fixed per-scenario fault lists.** Rejected: that is the status quo.
- **No heal phase; assert liveness under standing faults.** Rejected: "eventually" is falsifiable only once faults stop.
- **Drop the classes that cannot be cleared.** Rejected by the user; the clearing hooks are added.
- **A heal row listing the classes to clear.** Rejected: a shrink that removes a fault row would leave a heal naming a class that no longer faulted.

## Consequences

- Each scenario states its declared classes and a liveness bound with its reason; both are reviewed in DISTILL.
- Fault parameters are materialised explicit values in the schedule (ADR-0398), so removing one row never changes what another does.
- Scenario bodies grow: they gain fault rows they do not fire today and oracles that state what the owner promises under the fault. A scenario whose first run under a fault exposes an owner defect reports it as an ordinary DST failure; that is the purpose of the extension.
- The vocabulary has no transport-partition class: no scenario property observes a dropped `SimTransport` datagram.