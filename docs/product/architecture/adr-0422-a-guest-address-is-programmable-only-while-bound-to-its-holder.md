# ADR-0422 — A guest address is programmable only while it is bound to its holder's workload

## Status

Proposed. Not approved by the user. It is the proposed direction for GH
[#424](https://github.com/overdrive-sh/overdrive/issues/424) (a stale persisted `service_backends` row
names a guest address the pool has reissued after a serve restart) and is decided in that feature's
DESIGN; it is not part of the scope of `gateway-upstream-identity-pinning`. Numbered 0422 because
origin/main carries ADRs up to at least 0421; renumber if another ADR lands first. It would support the
claim of
[ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md)
across address reuse and a serve restart, and it is independent of
[ADR-0421](adr-0421-a-backend-ids-identity-association-retires-with-the-id.md): either can be accepted
or reversed without the other. The file name keeps its earlier slug so existing links resolve; rename it
with `git mv` when the user accepts the title.

## Context

A guest address is a per-allocation lease of `GuestAddressPool`. The dataplane programs a backend at
that address from a `service_backends` row, which `ServiceLifecycle` derives from the allocation rows
and `ServiceMapHydrator` copies into the dataplane. The address is released before any of those names is
retracted: the stop path retires the lease, reaps the VMM, releases the lease at the one release site,
and only then writes the terminal allocation row; `ServiceLifecycle` rewrites the row after that, and
the hydrator reprograms after the row. The pool also restarts empty with its cursor at the lowest
offset, while the rows of the previous process persist. Between the release and the reprogramming, or
after a restart, another workload's guest can be granted an address the dataplane still programs as a
different workload's backend, and the gateway's first flight reaches that stranger. The exact-peer
handshake refuses it and no request octet leaves; the property the user ruled on (no octet to a
workload the dataplane did not hold programmed as the Route's Service) does not hold. A model check of
the earlier proposal (re-derive the rows at boot) found a ten-step counterexample in which a busy scope
is reclaimed after boot: the release still precedes the row rewrite. Observing the rows and the
programming to decide when an address is free cannot close the window, because an evaluation that read
the old state can still write after the observation.

## Decision

The dataplane binds each guest-prefix address to the workload whose lease holds it, and programs a
guest-prefix backend only while its address is bound to that backend's workload. The start path binds
the address after the pool grants it. The one lease-release site unbinds the address, which withdraws it
from every committed generation, before it frees the lease. The binding and the lease are created and
removed together, so a name the dataplane holds for an address implies the lease that holds it; a
stale row, a late evaluation or a restart cannot program an address for a workload that does not hold
it.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| Accept the exposure and state it as outside the property | Leaves a reachable wrong-recipient flight after every restart that swaps addresses and after every reclaimed busy scope, when the closure is a bounded dataplane rule |
| Re-derive every `service_backends` row at boot (the earlier proposal) | Does not touch the in-loop order (release, terminal row, row rewrite, hydrator); the model counterexample passes through it |
| Release a lease only after every row and programmed backend naming it has dropped it | The release site would read two stores, and an evaluation that read the old state can write a name after the read; closing that needs a naming claim on both writers plus a boot reservation for the empty pool, and retained leases count toward the attachment cap |
| Rewrite the row before the lease is released, as one sequence | The row's author derives it from the allocation row, which is written after teardown; reversing that needs a new allocation state or a second row author, and it leaves the hydrator's programming out of the sequence |
| The pool refuses to grant an address a persisted row or programmed backend names | The read and the grant are separate steps, so a name written between them is missed; in-flight writers are invisible to the read; the read repeats on every launch |

## Consequences

- The dataplane refuses at commit, under the existing apply-commit guard, any guest-prefix backend whose
  address is not bound to the backend's workload, so the check and the programming are one step. No
  reconciler order, in-flight evaluation, stale row or allocator policy is part of the argument.
- A serve restart needs no boot step for the gateway property: bindings and the pool are both empty
  after boot, so a persisted row naming a previous address programs nothing until that address is
  granted again to the same workload.
- A lease reserved at boot for a busy scope has no binding, so its address is programmed for nobody and
  the later release unbinds nothing.
- A row stale against the lease stays in the store until `ServiceLifecycle` rewrites it; the hydrator
  derives its survivor set with the same pure rule, so a stale row does not cause repeated dispatches.
- The mesh dial-by-name path lists the persisted rows through the resolve index and reads the same stale
  rows; this decision does not cover it, and its peer pinning refuses a stranger. Whether #424 widens
  to that consumer is decided in #424's DESIGN.
- Per launch one dataplane commit; per release one commit-section pass over the committed generations;
  per `update_service` one in-memory lookup per guest backend inside the existing section; nothing on
  the request path. Not measured.
- The model is a separate Quint subsystem and is not a conformance target; acceptance scenarios through
  `run_server` cover the property.

## Links

- GH [#424](https://github.com/overdrive-sh/overdrive/issues/424), the feature this decision is proposed for
- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) § "Association retires with its id (proposed)" (the restart-window trace and the scope limitation this decision would lift)
- [ADR-0421](adr-0421-a-backend-ids-identity-association-retires-with-the-id.md), [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0233](adr-0233-commit-gated-backend-identity-publication.md)
