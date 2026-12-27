# Slice 02: Refuse delete of a routed Service and Route to a Deleting workload

## Goal
A Service that a Route names cannot be deleted, and a Route cannot name a Deleting workload, with the check and the write in one guarded transaction. Stories: US-RDR-2 (J-OPS-008), US-RDR-3 (J-OPS-009). Requires slice 01 shipped (D4).

## IN
- `DELETE /v1/workloads/{id}` answers 409 while any Route names the workload; the error names each Route and says how to withdraw it (text per OQ-2).
- `POST /v1/routes` refuses a Route naming a Deleting workload (D3), including a replacement of the live Route.
- Route-set check and deletion write are one guarded transaction; a concurrent Route declaration either commits first (delete refused) or is refused (D2).
- Remove `Routes still declared (not withdrawn)` from the delete output and `routes` from the response/event (OQ-3).
- Docs at finalize: `delete-a-workload.mdx`, `expose-a-service-publicly.mdx`, `reference/cli.mdx` delete section, workload-deletion and gateway-upstream-identity-pinning known-gap rows; blog post.

## OUT
- Cascading delete of the Route (rejected, D1).
- Route to an undeclared or Deleted workload (OQ-6, user decision pending).
- Gateway-status verb, #425, #424, #352.

## Learning hypothesis
Confirms: one transaction over two owners (workload head, Route set) is expressible without a new store primitive and closes the race. Disproves if: the Route set owner task and the workload head cannot be guarded together, which sends the ownership question back to DESIGN (a user decision).

## Acceptance criteria
- [ ] AC2.1 Delete of a Route-named workload: 409, each Route id named, nothing written, workload stays Declared and running.
- [ ] AC2.2 After the Route is withdrawn the same delete proceeds as before.
- [ ] AC2.3 A Route naming another workload does not affect the delete.
- [ ] AC2.4 Refusal holds with and without `--detach` and `--volumes` (order per OQ-5).
- [ ] AC2.5 Concurrent delete and Route declaration never both succeed; seeded invariant, seed printed.
- [ ] AC2.6 Accepted delete output and response carry no Routes line or `routes` field.
- [ ] AC2.7 Unrouted delete, repeat delete of a Deleting id, and `describe` unchanged.
- [ ] AC3.1 Route naming a Deleting workload refused; Route set unchanged.
- [ ] AC3.2 Route naming a Declared workload accepted as today.
- [ ] AC3.3 Replacing the live Route with one naming a Deleting workload is refused; the live Route stays.
- [ ] AC3.4 After delete completes and the id is redeployed, a Route naming it is accepted.

## Driving ports
`overdrive workload delete`, `overdrive deploy route.toml`, `overdrive route withdraw`; in-process `run_server` composition.

## Dependencies
Slice 01. Existing ADR-0381/0382 head transitions and the Route owner task. Open: OQ-1 to OQ-9 (6 and 8 material).

## Estimate
About 2 to 3 days: handlers, guard, response and OpenAPI change, output removal, conformance and sim invariant, docs. Seven-plus ACs: DESIGN may split AC3.x into its own slice if the guard allows it without leaving the race open; DISCUSS keeps them together.

## Demonstrable in one session
`deploy pay-api.toml`, `deploy route.toml`, `workload delete pay-api` (refused, names `public-api`), `route withdraw public-api`, `workload delete pay-api` (proceeds), `deploy route.toml` while Deleting (refused).
