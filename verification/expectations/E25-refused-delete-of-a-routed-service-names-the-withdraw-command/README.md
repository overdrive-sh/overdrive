# E25 — an operator cannot delete a Service a public Route names; the refusal gives the exact withdraw command, and after withdrawing the same delete goes through

**Surface:** E (end-to-end: `serve` + `deploy` + `route withdraw` + `workload delete` through a real node) · **KPI:** none (feature outcome KPIs: 0 dangling Routes created by `workload delete`; 0 documented procedures that need `curl` for Route withdrawal) · **Status:** `pending`

- Anchor: US-RDR-2 AC2.1 (a delete of a workload a Route names is refused, names the Route, nothing is written, the workload stays `Declared` with its allocations running) and AC2.2 (after the Route is withdrawn the same delete is accepted) (`docs/feature/refuse-delete-of-a-routed-service/feature-delta.md` § User stories)
- Anchor: US-RDR-1 AC1.1 (withdrawing the live Route prints `Route '<id>' withdrawn.` and `Endpoint: <endpoint>`, exits 0, and its hostname is no longer routed) and AC1.2 (with no Route declared the command prints `Route '<id>' was already withdrawn.` and exits 0) (`docs/feature/refuse-delete-of-a-routed-service/feature-delta.md` § User stories)
- Anchor: the pinned operator texts, DDD-4 and DDD-5 (`docs/feature/refuse-delete-of-a-routed-service/feature-delta.md` § Interface contracts: the `workload_named_by_route` message and the `route_withdrawn` rendering)

This is a point-in-time feature-verification record (`.claude/rules/verification.md`), not a test. It does **not** re-prove what the recurring
tests already pin: the guarded delete commit, both orderings of a concurrent delete and Route declaration, the Route-admission
refusals, and the journey `delete, refused, withdraw, delete` through the server's public API in `tests/conformance`, and the
`route withdraw` verb against a scripted control plane in `overdrive-cli`. It records, once, what an operator reading the output of the
built `overdrive` binary against a real node sees.

## The claim

Ana Moreno runs the built default-feature `overdrive` binary on a native-metal node started with the public gateway enabled. She has
deployed a Service `pay-api` (the checked-in public-ingress example's VM Service, id changed) and a public Route `pay-route` for
`pay.example.test` whose target is `pay-api`. A second Service `docs-site` is also deployed, and no Route names it.

1. **The delete is refused and the refusal is actionable.** `overdrive workload delete pay-api` exits non-zero and its output
   contains `workload 'pay-api' is named by Route 'pay-route'. Withdraw it first: overdrive route withdraw pay-route`. It names the
   Route and gives the exact command to run; she can copy it. It does not print `Deleting workload 'pay-api'.` and does not print a
   `Routes still declared` line.
2. **A refusal changes nothing.** After the refused delete, `overdrive workload describe pay-api` shows the same declared state as
   before (not `Deleting`, allocation still Running), and a request for `https://pay.example.test/` is still answered by `pay-api`.
3. **Refused versus accepted, in the same node state.** While `pay-route` is still declared, `overdrive workload delete docs-site`
   (a Service no Route names) is accepted and prints `Deleting workload 'docs-site'.` The Route's existence does not block the delete of an
   unrelated workload.
4. **Withdrawing is one `overdrive` command and it ends the exposure.** `overdrive route withdraw pay-route` exits 0 and prints
   `Route 'pay-route' withdrawn.` followed by an `Endpoint:` line carrying the node's control-plane address, the same address
   `overdrive deploy` prints. A request for `https://pay.example.test/` is then no longer routed (it answers 404, no Route).
5. **The same delete now goes through.** `overdrive workload delete pay-api`, run again unchanged, exits 0 and prints
   `Deleting workload 'pay-api'.`
6. **Withdrawing twice is harmless and says so.** A second `overdrive route withdraw pay-route` exits 0 and prints
   `Route 'pay-route' was already withdrawn.` followed by the `Endpoint:` line.

What would refute it: the first delete of `pay-api` is accepted, or exits 0, or prints `Deleting workload 'pay-api'.`; the refusal names no
Route or omits or misspells the `overdrive route withdraw pay-route` command (for example prints a `curl` instruction or a bare
Route id); `workload describe pay-api` after the refusal shows `Deleting` or a changed allocation set, or the hostname stops answering from
`pay-api`; the delete of the unrouted `docs-site` is refused, or refused with a message naming `pay-route`; the withdraw output lacks
`Route 'pay-route' withdrawn.` or the `Endpoint:` line, exits non-zero, or the hostname is still routed afterwards; the second delete of
`pay-api` after the withdraw is still refused; the second withdraw exits non-zero, errors, or prints `withdrawn.` as if it had acted.

## Verification

To be captured at DELIVER or DEVOPS, by a different person or agent than the implementation author, against the built
`overdrive` binary on the native-metal substrate (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"):

```bash
cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E25
```

One `overdrive serve` with the gateway flags, the deploy of `pay-api`, `docs-site` and the Route, then in this order: the delete of
`pay-api` (refused), `workload describe pay-api` and a request for the hostname, the delete of `docs-site` (accepted), `route withdraw
pay-route`, a request for the hostname, the delete of `pay-api` (accepted), and the second `route withdraw pay-route`. Record verbatim
stdout, stderr and exit code of every `overdrive` invocation and the client's responses. Three contrasting cases, not a matrix: refused
and accepted deletes, first and second withdraw. A runner script is written at capture time; none exists now, so the harness records
`pending`. The refusal's correctness under concurrency and every Route-admission refusal are covered by the test tiers, not re-proved
here. A reviewer who did not capture the evidence judges each numbered claim from the captured text and sets the status.

## Evidence

None yet. Status `pending`.
