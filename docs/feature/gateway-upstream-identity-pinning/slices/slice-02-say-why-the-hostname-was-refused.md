# Slice 02 — Say why the hostname was refused

**Story:** US-GUIP-2 | **Job:** J-OPS-009 | **Feature:** `docs/feature/gateway-upstream-identity-pinning/feature-delta.md`

## Goal
When the gateway refuses a request because the selected backend is not the Route's Service, Ana can see that from `overdrive serve` at default verbosity: which Route, which Service was expected, which workload was selected.

## IN scope
- One event at a default-visible level for the identity refusal, naming Route, expected Service and selected workload.
- A volume bound, so an unauthenticated public client cannot fill the log by repeating a refused request: the first refusal records at once, then at most one event per 60 s per Route generation; a new Route generation re-opens the bound; the refusal is still applied to every request.
- No request header, path, query or body byte in the event.
- `NoBackend` and every other upstream failure keep their current status and produce no identity-refusal event.

## OUT of scope
- Any change to `GET /v1/gateway/status`, a per-Route status or a gateway CLI verb (ADR-0227).
- Metrics (none exist in the gateway today).

## Learning hypothesis
Disproves: "one bounded log event is enough for an operator to tell an identity refusal from a dead backend." If it fails, the diagnosis needs a status surface, which reopens ADR-0227 and is a user decision.

## Acceptance criteria
- A refusal produces a bounded event, visible at default verbosity, with Route, expected Service and selected workload.
- A 5,000-request flood for one refused Route within 59 seconds yields one event while every request is still refused; the next event can record 60 s after it; a new Route generation re-opens the bound.
- The event contains no request content.
- A `NoBackend` request returns 503 and produces no identity-refusal event.

## Dependencies
Slice 01 (this slice is shippable after it, not independently).

## Effort and reference class
~1 day. Reference class: the existing `gateway.upstream.*` events in `connector.rs` and `exchange.rs`.

## Dogfood moment
After slice 01's reproduction, read the `serve` output and find the one event that names `pay-api` and `docs-site`.

## Pre-slice SPIKE
None.
