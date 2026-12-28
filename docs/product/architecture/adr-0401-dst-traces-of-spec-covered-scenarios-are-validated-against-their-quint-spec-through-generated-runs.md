# ADR-0401 — DST traces of spec-covered scenarios are validated against their Quint spec through generated runs

## Status

**Accepted** (feature `dst-seed-exploration`, user rulings on trace validation, 2026-12-08). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Quint trace validation". Evidence: `docs/feature/dst-seed-exploration/spike/findings-quint-composed.md`. Companion: ADR-0402.

**Superseded in part by ADR-0422** (user approval 2026-12-26): the clauses marked "[superseded by ADR-0422]" below. The library, not the `dst` binary, derives the spec actions, and the spec's trace module fixes the instance parameters.

## Context

A DST scenario drives a production owner over `Sim*` adapters on a seeded schedule; a Quint specification states what the owner may do. Nothing connects the two: quint-connect conformance replays the *spec's* traces against the owner, while DST produces traces of the *owner* under schedules and faults the spec's generator does not choose. A run can pass every scenario check and still take a step the spec forbids.

Four DST scenarios have an owner with a model-checked spec: the three volume scenarios (`node_volume.qnt`) and the gateway application generation lifecycle (`gateway_application.qnt`). The others have none; GH #413 tracks the missing or partial specs.

The composed-trace spike showed that a Quint module generated from a trace accepts real traces from planners that respect the spec's guards, rejects negative controls, and costs a few seconds per chunk; the existing volume and gateway schedules, written without the spec's guards in mind, were mostly rejected. A TLC route also worked at several times the cost per trace.

## Decision

The trace of each spec-covered scenario is validated against the spec by one route: a Quint module generated from the trace, importing the spec in place, with one `run` per trace, evaluated by `quint test`. Each step checks that the action is enabled in the spec, that the state read through the production owner's pinned accessors equals the spec's state, and that the spec's `Safety` holds. The module's shape is in the feature-delta § "Quint trace validation" → "Generated module".

- The scenario records raw effects observed at the owner and its driven ports plus the projected state; the `dst` binary maps effects to spec actions [superseded by ADR-0422: the library derives them]. Effects are never derived from the schedule's intent, and the state never comes from the scenario's own bookkeeping.
- Only projected variables are validated; model-only variables are unconstrained. For `node_volume` the projection is the volume's active state and the claim, read through `VolumeBacking::claim_state`. The allocation state is not compared: no accessor of the DST volume world reports it correctly, and the quint-connect driver, which composes the reconciler and the rows, keeps the full projection. The spec still advances it from the action sequence, so every action's guard is checked.
- A trace is validated only if every row of its schedule has a spec action. A row that deliberately violates a spec guard (the single-writer attack) or a fault with no action in the spec's alphabet is a distinct row `op`; a schedule holding one is checked by the scenario's own invariants only. The attack stays in the catalogue.
- A scenario's planner respects the spec's guards and the spec instance's bounds. A guard that does not hold at apply time drops the trace from validation; it is never reported as a rejection.
- A guest that sends no READY within the boot deadline is recorded as a start outcome of its own and maps to the spec's `BootDeadline` action, so such a run is validated, not dropped. The generated module instantiates the spec with its boot-deadline parameter enabled. The spec is unchanged. [superseded by ADR-0422: the spec's `vol_trace` instance enables it]
- The gateway scenario records the status rows the owner publishes, in order; the `dst` binary derives the spec's stage, probe-result, withdraw and retire actions and their numbering from consecutive rows [superseded by ADR-0422: the gateway's derivation type does]. A lagged subscription, or more stages than the spec instance allows, leaves the trace unvalidated.
- Runs are generated in chunks, because every `quint test` process pays a fixed cost (about 1.1 s for a gateway chunk, 3.4 s for a volume chunk) and evaluation is linear in the number of runs per module over the measured range (gateway 1.11 s + 0.155 s per run, volume 3.36 s + 0.253 s per run; `docs/feature/dst-seed-exploration/spike/findings-quint-chunk-throughput.md`). A chunk holds enough runs to amortise the fixed cost and no more than the cap in the feature-delta.
- A rejected trace is an ordinary DST failure (ADR-0402). No new spec is written by this feature.

## Alternatives considered

- **Compile the spec to TLA+ and run TLC.** Rejected: several times the cost per trace and a JVM; its one advantage, naming the failing step, is not needed (the failure reports the spec and run, and the retained module shows the rest).
- **Validate every scenario.** Not possible: most have no spec (GH #413).
- **Write the missing specs in this feature.** Rejected by ruling.
- **Compose the reconciler and observation rows into the volume scenarios to project every variable.** Rejected: it makes three scenarios far larger and duplicates the quint-connect driver's composition.
- **Project the allocation state from `Driver::live_allocations()` and exit events anyway.** Rejected: read from source, they cannot report the spec's states; a projection built from the scenario's bookkeeping would compare the model with itself.
- **Map the single-writer attack to a stutter or drop it.** Rejected: the attack is the scenario's purpose; its trace is simply not validated.
- **Keep the boot deadline out of validated runs (scenarios always play READY, any other outcome drops the trace).** Rejected: a boot-deadline start is a reachable owner outcome the spec already models, and dropping it leaves that path unvalidated.
- **Record gateway probe release and failure as effects numbered by the world.** Rejected: production delivers no result for a superseded gate and the fault hook is the schedule's intent, so a world-numbered effect is not an owner observation; the published status rows are.
- **Extend the quint-connect drivers to replay DST traces.** Rejected: quint-connect replays spec-generated traces against a driver; owner-side traces would need a second driver per spec.
- **Run the owner trace through the spec's invariants only.** Rejected: an invariants-only run accepted a mutated trace; state equality is what catches it.

## Consequences

- Validation is only as strong as the projection: a variable no owner accessor exposes is not checked.
- A schedule with an attack or unmapped fault row is validated by nothing but the scenario's invariants.
- A planned schedule must stay inside the spec instance's bounds; a drift in the spec's constant list fails typecheck loudly rather than being skipped [superseded by ADR-0422: it fails the spec's own typecheck, and the build for every name the library binds].
- Scenarios without a spec are unvalidated until their specs exist.
