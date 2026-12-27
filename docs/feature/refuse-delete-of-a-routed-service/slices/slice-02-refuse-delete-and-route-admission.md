# Slice 02: Refuse delete of a routed Service and refuse a Route to a non-Declared-Service target

## Goal
A Service that a Route names cannot be deleted, and a Route can name only a Declared Service that exposes the named listener, with the check and the write in one guarded transaction. Strict only: no loose mode or flag (D6). Stories: US-RDR-2 (J-OPS-008), US-RDR-3 (J-OPS-009). Requires slice 01 shipped (D4).

## IN
- `DELETE /v1/workloads/{id}` answers 409 while any Route names the workload; the error names the Route (one Route id until #352) and says how to withdraw it (text per OQ-2).
- `POST /v1/routes` refuses a Route whose workload id is not a Declared Service exposing the named listener (D3): never declared, Deleting, Deleted, a non-Service workload such as a Job, or a Service without that listener. The same check applies to a replacement of the live Route.
- Route-set check and deletion write, and the Route-admission check and Route-set write, are one guarded transaction; a concurrent Route declaration either commits first (delete refused) or is refused (D2).
- Remove `Routes still declared (not withdrawn)` from the delete output and `routes` from the response/event (OQ-3).
- Docs at finalize: `delete-a-workload.mdx`, `expose-a-service-publicly.mdx` (deploy the Service before the Route), `reference/cli.mdx` delete section, workload-deletion and gateway-upstream-identity-pinning known-gap rows; blog post.

## OUT
- Cascading delete of the Route (rejected, D1).
- Any loose mode, `--keep-routes` or detach flag, per-Route policy field, node-wide setting, or warn-and-confirm (rejected, D6).
- Gateway-status verb, #425, #424, #352.

## Learning hypothesis
Confirms: one transaction over two owners (workload head, Route set) is expressible without a new store primitive and closes the race for both the delete and the Route-admission side. Disproves if: the Route set owner task and the workload head cannot be guarded together, which sends the ownership question back to DESIGN (a user decision).

## Acceptance criteria
- [ ] AC2.1 Delete of a Route-named workload: 409, the Route id named, nothing written, workload stays Declared and running.
- [ ] AC2.2 After the Route is withdrawn the same delete proceeds as before.
- [ ] AC2.3 A Route naming another workload does not affect the delete.
- [ ] AC2.4 Refusal holds with and without `--detach` and `--volumes` (order per OQ-5); no flag or setting lets the delete proceed (D6).
- [ ] AC2.5 Concurrent delete and Route declaration never both succeed; deterministic interleaving tests (delete loses, apply loses, incarnation).
- [ ] AC2.6 Accepted delete output and response carry no Routes line or `routes` field.
- [ ] AC2.7 Unrouted delete, repeat delete of a Deleting id (OQ-6), and `describe` unchanged.
- [ ] AC3.1 Route naming a Deleting workload refused; Route set unchanged.
- [ ] AC3.2 Route naming a never-declared workload id refused; Route set unchanged.
- [ ] AC3.3 Route naming a Deleted workload refused; Route set unchanged.
- [ ] AC3.4 Route naming a non-Service workload (a Job) refused; Route set unchanged.
- [ ] AC3.5 Route naming a Declared Service but a listener it does not expose refused; Route set unchanged.
- [ ] AC3.6 Route naming a Declared Service and an exposed listener accepted as today.
- [ ] AC3.7 Replacing the live Route with one failing any of AC3.1 to AC3.5 is refused; the live Route stays.
- [ ] AC3.8 After delete completes and the id is redeployed, a Route naming it is accepted.

## Driving ports
`overdrive workload delete`, `overdrive deploy route.toml`, `overdrive route withdraw`; in-process `run_server` composition.

## Dependencies
Slice 01. Existing ADR-0381/0382 head transitions and the Route owner task. Open: OQ-1 to OQ-7 (OQ-7 material).

## Estimate
About 2 to 3 days: handlers, guard, response and OpenAPI change, output removal, per-class admission tests (parametrized), conformance and deterministic interleaving tests, docs. Fifteen ACs, but AC3.1 to AC3.5 are one check parametrized over the target class: DESIGN may split US-RDR-3 into its own slice if the guard allows it without leaving the race open; DISCUSS keeps them together.

## Demonstrable in one session
`deploy pay-api.toml`, `deploy route.toml`, `workload delete pay-api` (refused, names `public-api`), `route withdraw public-api`, `workload delete pay-api` (proceeds), `deploy route.toml` while Deleting or after Deleted (refused), `deploy route.toml` naming a typo id (refused).
