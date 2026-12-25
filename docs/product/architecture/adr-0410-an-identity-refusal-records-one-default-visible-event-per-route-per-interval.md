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
the identity the dataplane selected. The first refusal of a Route generation records
at once; later refusals of that generation are counted and summarised in the next
event, which is recorded no sooner than 60 seconds after the previous one, read from
the injected clock. The refusal itself is applied to every request. The event carries
no request content. No other upstream failure records it.

## Alternatives considered

| Alternative | Why it lost |
|---|---|
| One event per refused request | The public client sets the log volume. |
| One event when a Route enters the refused state, none until it leaves it | Bound independent of rate and time, but the only trace can be long gone when the customer report arrives, and it needs a state machine over outcomes. A reasonable alternative if the user prefers it. |
| Leave the debug event | Rejected by Q2. |
| A status cause or per-Route status | Reopens ADR-0227; a new surface. |

## Consequences

- At most one event per Route generation per 60 seconds, whatever the request rate.
- The interval is a constant of the mechanism with no operator knob.

## Links

- [feature-delta](../../feature/gateway-upstream-identity-pinning/feature-delta.md) (event contract)
- [ADR-0409](adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md), [ADR-0227](adr-0227-redacted-operator-gateway-status.md)
