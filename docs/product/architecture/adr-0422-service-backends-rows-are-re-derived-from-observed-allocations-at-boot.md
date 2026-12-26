# ADR-0422 — `service_backends` rows are re-derived from the observed allocations at boot

## Status

Proposed. Not approved by the user. Numbered 0422 because origin/main carries ADRs up to at least
0421; renumber if another ADR lands first. It supports the claim of
[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md)
across a serve restart and is independent of
[ADR-0421](adr-0421-a-backend-ids-identity-association-retires-with-the-id.md): either can be accepted
or reversed without the other.

## Context

A `service_backends` row is persisted observation. `ServiceLifecycle` derives it from the allocation
rows, `ServiceMapHydrator` copies its backends into the dataplane, and the transparent-mTLS resolve
index lists it. After an `overdrive serve` restart the dataplane's maps and the guest address pool are
empty, boot reclamation ends or reserves every VM of the previous process, and no boot step rewrites a
row, so the rows still describe the previous process's allocations. Nothing orders `ServiceLifecycle`
ahead of the hydrator or of the launches that follow, and the pool grants the same low guest addresses
again in whatever order the launches are admitted. A Service launched after the restart can therefore
hold the address another Service's stale row names; the hydrator programs that row, and a Route to the
other Service sends the gateway's first flight to the wrong workload until the row is rewritten. The
exact-peer handshake refuses the stranger, so no request octet leaves; the property the user ruled on
(no octet to a workload the dataplane did not hold programmed as the Route's Service) does not hold
across a restart. The feature delta's restart-window trace walks the order with code citations.

## Decision

At boot, after boot reclamation has ended or reserved the previous process's VMs and before the
convergence loop, the gateway and any address grant, a boot step re-derives every `service_backends`
row of the node's Services from the observed allocation rows, by the one derivation `ServiceLifecycle`
already uses, and writes the rows that differ through the executor the loop uses. A failure of the step
refuses the boot. The step is idempotent, so a crash during it is repaired by the next boot.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| Accept the exposure and state it as outside the property | Leaves a reachable wrong-recipient flight after every restart that swaps addresses, when the closure is one boot step |
| Order the loop so the hydrator's first evaluation follows `ServiceLifecycle`'s first pass | Changes the order of two reconcilers and the wakeup model: the hydrator has no interests and is woken by the resync pass and by `ServiceLifecycle`'s hand-off, which is emitted only when a row changes, so an unchanged row waits for the next 30 s pass; a failed first pass stalls programming; the resolve index still reads stale rows |
| The guest pool refuses an address a persisted backend row names | A new cross-owner rule between the pool and the observation rows; addresses held until a row rewrite releases them (a new release event); a small prefix can be exhausted by stale rows; the resolve index still reads stale rows |
| The hydrator programs only backends whose allocation row is non-terminal | A second derivation of the set `ServiceLifecycle` derives, which can drift; changes steady-state programming; the resolve index is unprotected |
| Stamp rows with a boot epoch and have consumers refuse earlier epochs | A versioned-envelope bump of the row, a writer rule on epoch change, a filter in each consumer and a persisted boot counter, for the same property |

## Consequences

- No row of a previous process is programmed or listed before it is re-derived, so both consumers of
  the rows (hydrator and resolve index) are covered by one fix at the stale fact.
- Boot gains one pass over the node's Services: one hydration and at most one write per Service, once
  per `serve`; steady state is unchanged.
- The derivation exists once: the reconciler's in-loop projection and the boot step share it.
- A read or write failure at boot refuses the boot with a typed reason instead of serving stale rows.
- A VM whose scope stays busy keeps its address reserved, so no launch is granted it; that case needs
  no row change.
- A guest that answers while the dataplane programs another workload within one serve lifetime stays
  outside the property; it requires a pool wrap.
- The model is a separate Quint subsystem and is not a conformance target; acceptance scenarios
  through `run_server` cover the property.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) § "Association retires with its id (proposed)" (restart-window trace, Decision F, contract C-8, Gate G-3, boundary scenarios B10 to B15, formal protocol model)
- [ADR-0421](adr-0421-a-backend-ids-identity-association-retires-with-the-id.md), [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0079](adr-0079-backend-discovery-bridge-converges-on-the-rows-it-manages.md)
