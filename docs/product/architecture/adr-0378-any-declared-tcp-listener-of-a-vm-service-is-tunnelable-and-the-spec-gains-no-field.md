# ADR-0378 — Any declared TCP listener of a VM Service is tunnelable and the spec gains no field

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-7; approved by the user 2026-11-29).

## Context

A Service spec declares `[[listener]]` entries (port and protocol). The guest-flow owner already refuses a dial to any port that is not a declared TCP listen port of an Active VM lease (`NotServing`). Declaring a listener makes the port a mesh backend and a probe target. The operator HTTPS API authenticates no client today (#81) and has no per-service authorization (#269).

## Decision

Any declared TCP listener of a VM Service can be tunnelled. No workload-side opt-in field is added. The handler refuses a Job, Schedule or non-VM Service and an undeclared port with distinct typed refusals; the owner refuses an undeclared port again as the authority.

## Alternatives considered

- **A per-listener or per-Service `tunnel = true` spec field.** Prevents an operator from tunnelling to a listener the owner meant to be mesh-only. Costs a spec field, parser, validation, an ADR and a projection into the owner's declared-port set. The prior art gates on the caller (GCP IAM role, Kubernetes RBAC verb), not on the workload; caller authorization is #269. Rejected for this feature; adding it needs its own proposal.
- **A separate `[[tunnel]]` port list.** Same cost, plus a port that is tunnelable but not a listener would not pass the owner's declared-port admission. Rejected.

## Consequences

- Declaring port 22 for the tunnel also makes it a Service listener (frontend, probes, mesh backend).
- Any operator who can reach the endpoint can tunnel to any declared listener of any VM Service: tracked on #269 (authorization) and #81 (identity).
