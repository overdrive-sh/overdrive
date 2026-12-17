# ADR-0393 — The DST catalogue holds only scenarios with a schedule; static checks move to their owning crates

## Status

**Accepted** (feature `dst-seed-exploration`, decision D5 with the user ruling of 2026-12-01; O-1 ruled between 2026-12-01 and 2026-12-08). Per-invariant disposition: `docs/feature/dst-seed-exploration/feature-delta.md` § "Catalogue disposition".

## Context

`Invariant::ALL` holds 46 entries. About half evaluate a fixed input once: a store roundtrip, a pure function twice, a registry count, a pure `plan_reclamation` over identical ticks. A seed explores nothing in them, yet every sweep would pay to run them and the sensitivity gate (ADR-0396) would flag each as insensitive. Several assert nothing real: `single-leader` is true by construction, `at-least-one-reconciler-registered` reads a constant, `dispatch-routing-is-name-restricted` checks a loop the harness wrote, three workload invariants run over empty inputs, `backend-set-swap-atomic` is tautological.

## Decision

The DST catalogue holds only **timeline scenarios**: a scenario is in DST when it executes an ordered sequence of events over time whose order, timing or faults a seed can vary. Everything else leaves DST in this feature as a single cut: the variant is deleted from `Invariant`, `Invariant::ALL` and the harness dispatch, in the same change that settles where its coverage lives. One rule decides each case:

- A check whose coverage already exists by name in the owning crate is **deleted outright**; the change cites that coverage.
- A check with real content and no equivalent gets its equivalent as a default-lane unit test or proptest in the owning crate in the same change.
- A check that asserts nothing real (vacuous or tautological) is **deleted**, never copied verbatim. Where the property it names is real and nothing covers it, one real test of that property lands in the owning crate. Where the property is not real (true by construction, a constant, empty inputs) nothing replaces it. Coverage in the integration lane counts as coverage by name. (User ruling 2026-12-09, applying O-1 to the five uncovered checks: four deleted outright, one real test added.)
- A property that holds at every event of a scenario's own stream is that scenario's **per-event check**, not a catalogue entry. One rule covers the whole family: the "eventually converges" property of a reconciler or store is the scenario (`hydrator-eventually-converges`, `vm-reclamation-converges`, `write-through-ordering`); the matching per-tick safety and steady-state idempotence properties are that scenario's per-event and post-convergence checks. So `supervised-vm-survives-every-tick` and `vm-reclamation-idempotent-steady-state` fold into `vm-reclamation-converges`, and `hydrator-idempotent-steady-state` folds into `hydrator-eventually-converges`.

## Alternatives considered

- **Keep static checks in DST and sweep them too.** Rejected: pays sweep time for no exploration and fails the sensitivity gate by construction.
- **Keep them but run once per sweep.** Rejected: two kinds of entry with two scheduling rules, away from the code they defend.
- **Land a verbatim copy of each vacuous check in its crate.** Rejected: an equivalent of a vacuous check is a vacuous test.
- **Defer the move.** Rejected by the user.

## Consequences

- `cargo dst --only <deleted-name>` stops resolving; `Invariant::from_str` rejects the deleted names.
- The default lane gains the moved tests; the DST lane shrinks to the scenarios that explore.
- Moved tests live where their dependencies permit: a moved test that needs `SimClock` for `overdrive-reconcilers` is an integration test under that crate's `tests/` (a dev-dependency edge on `overdrive-sim`), not a unit test inside `src/`, which would link the crate under test twice.
