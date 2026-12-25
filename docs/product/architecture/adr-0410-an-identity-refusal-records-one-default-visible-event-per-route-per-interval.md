# ADR-0410 — An identity refusal records one default-visible event per Route per interval

## Status

Proposed — pending user approval (DESIGN of `gateway-upstream-identity-pinning`, 2026-12-25).
Scope approved by the user's ruling Q2 (2026-12-25): one default-visible event naming
the Route, the expected Service and the selected workload, volume bounded against a
public client. The bound's mechanism is this decision.

## Context

Every upstream failure maps to the same empty `502`, and the event that tells causes
apart is debug-level, which `overdrive serve` does not print by default (its filter
defaults to `info`). After the pin, a recycled VIP looks like an unexplained 502. The
unauthenticated public client controls how many refusals occur. The gateway status
carries no reachability cause by decision
([ADR-0227](adr-0227-redacted-operator-gateway-status.md)) and stays unchanged.

## Decision

A refusal under [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md)
records one `warn`-level event naming the Route, the Service the Route expects and
the identity the dataplane selected. The bound is one atomic "last event at" on the
Route generation's snapshot, on the injected clock. The first refusal of a generation
records at once; a later refusal records only when at least 60 seconds have passed
since the previous event. The refusal that wins a single compare-exchange on that
cell is the one that records; a concurrent refusal that loses records nothing, so
exactly one of any set of concurrent refusals emits per interval. No count of
suppressed refusals is kept. The refusal itself is applied to every request. The
event carries no request content. No other upstream failure records it.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| One event per refused request | The public client sets the log volume. |
| Same bound, with a suppressed-count field on the next event (a second atomic and a second claim) | Beyond what ruling Q2 asked for (Route, expected Service, selected workload). The operator learns the refusal is ongoing from the event recurring every interval; an exact count adds a counter and a second concurrent update for no decision it enables. The no-counter variant is the one chosen. |
| One event when a Route enters the refused state, none until it leaves it | Bound independent of rate and time, but the only trace can be long gone when the customer report arrives, and it needs a state machine over outcomes. A reasonable alternative if the user prefers it. |
| Leave the debug event | Rejected by Q2. |
| A status cause or per-Route status | Reopens ADR-0227; a new surface. |

## Consequences

- At most one event per live Route generation per 60 seconds, whatever the request
  rate. The cell is shared by every connection that holds the generation's snapshot;
  an old generation held open by a keep-alive connection keeps its own bound.
- Each refusal costs one read of the injected clock and at most one compare-exchange;
  a refusal inside an open interval does one load and no write. Nothing is added to
  the success path.
- The interval is a constant of the mechanism with no operator knob.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) (event contract)
- [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0227](adr-0227-redacted-operator-gateway-status.md)
