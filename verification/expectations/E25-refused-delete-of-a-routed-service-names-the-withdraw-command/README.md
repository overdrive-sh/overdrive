# E25 — an operator cannot delete a Service a public Route names; the refusal gives the exact withdraw command, and after withdrawing the same delete goes through

**Surface:** E (end-to-end: `serve` + `deploy` + `route withdraw` + `workload delete` through a real node) · **KPI:** none (feature outcome KPIs: 0 dangling Routes created by `workload delete`; 0 documented procedures that need `curl` for Route withdrawal) · **Status:** `satisfied` (valid for SHA `47fb773e` on native metal only; verdict from the independent audit dated 2026-12-28)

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
   before (not `Deleting`, allocation still Running), and a request for `https://pay.example.test/exact` is still answered 200 with the same body as before the refusal. Both Services run the same guest image, so the body cannot identify which Service answered; what is checked is the 200 and the identical body, plus the Route's declared target still being `pay-api` (the deploy of `pay-route` with `target.service = pay-api` is recorded in check P.3).
3. **Refused versus accepted, in the same node state.** While `pay-route` is still declared, `overdrive workload delete docs-site`
   (a Service no Route names) is accepted and prints `Deleting workload 'docs-site'.` The Route's existence does not block the delete of an
   unrelated workload.
4. **Withdrawing is one `overdrive` command and it ends the exposure.** `overdrive route withdraw pay-route` exits 0 and prints
   `Route 'pay-route' withdrawn.` followed by an `Endpoint:` line carrying the node's control-plane address, the same address
   `overdrive deploy` prints. With no Route left, the gateway unbinds its public listener (`docs/feature/public-ingress-gateway/feature-delta.md`, lifecycle boundary scenario "Route deletion": the current application moves to Draining and is then retired and unbound), so a request for `https://pay.example.test/` is refused at connect (curl exit 7, no HTTP response), and `GET /v1/gateway/status` reports `listener_bound:false`, `application.listener.state:"unbound"` and `application.unavailable:"route_absent"`.
5. **The same delete now goes through.** `overdrive workload delete pay-api`, run again unchanged, exits 0 and prints
   `Deleting workload 'pay-api'.`
6. **Withdrawing twice is harmless and says so.** A second `overdrive route withdraw pay-route` exits 0 and prints
   `Route 'pay-route' was already withdrawn.` followed by the `Endpoint:` line.

What would refute it: the first delete of `pay-api` is accepted, or exits 0, or prints `Deleting workload 'pay-api'.`; the refusal names no
Route or omits or misspells the `overdrive route withdraw pay-route` command (for example prints a `curl` instruction or a bare
Route id); `workload describe pay-api` after the refusal shows `Deleting` or a changed allocation set, or the hostname stops answering 200 with the same body; the delete of the unrouted `docs-site` is refused, or refused with a message naming `pay-route`; the withdraw output lacks
`Route 'pay-route' withdrawn.` or the `Endpoint:` line, exits non-zero, or the hostname still accepts a connection or answers an HTTP response after the withdraw, or the gateway status still reports the listener bound or lacks `route_absent`; the second delete of
`pay-api` after the withdraw is still refused; the second withdraw exits non-zero, errors, or prints `withdrawn.` as if it had acted.

## Claim correction

The original claim 4 predicted that after the withdraw the hostname "answers 404 (no Route)". That was a wrong prediction about pre-existing
gateway behaviour, not a feature defect: the public-ingress design unbinds the public listener when the last Route is withdrawn, so a client
gets connection refused, not a 404. The public-ingress feature-delta records this in its "Route deletion" row (commit `a5c3f09b4`, 2026-11-03):
the current application moves to Draining and is then retired and unbound.

Three capture attempts were made, all retained unchanged under `evidence/runs/`:

1. `20261228T064039.866400346Z-2199024`. It checked the 404 prediction. It also failed check 4.2, which compared the withdraw output's
   `Endpoint:` line to the deploy output's with a raw string comparison, so a trailing slash on one side failed the check. Check 4.2 now ignores
   one trailing slash.
2. `20261228T064343.353834157Z-2204747`. It recorded check 4.3 `NOT_OBSERVED`: every request ended `Failed to connect ... Connection refused`, and the
   gateway status showed `listener_bound:false`, `unavailable:"route_absent"`.
3. `20261228T064702.424693402Z-2209204`. The satisfying run, made after the claim and the runner's checks 4.2 and 4.3 were corrected.

Claim 2 was also made honest in the same correction: it no longer says the request is "answered by `pay-api`", since the two Services share
a guest image.

## Verification

The capture ran once per attempt on the native-metal substrate (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"):

```bash
cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E25
```

The runner is `runner.sh` in this directory. One `overdrive serve` with the gateway flags, the deploy of `pay-api`, `docs-site` and the Route, then in this order: the delete of
`pay-api` (refused, exit 2), `workload describe pay-api` and a request for the hostname, the delete of `docs-site` (accepted), `route withdraw
pay-route`, a request for the hostname, the delete of `pay-api` (accepted), and the second `route withdraw pay-route`. Every `overdrive` invocation's
stdout, stderr and exit code, and the client's responses, are saved verbatim. Three contrasting cases, not a matrix: refused
and accepted deletes, first and second withdraw. The refusal's correctness under concurrency and every Route-admission refusal are covered by the test tiers, not re-proved
here.

An independent auditor, who did not capture the evidence, reviewed the final run on 2026-12-28 and found all six sub-claims supported and the claim-4
correction honest. That audit sets the status above. The record applies to SHA `47fb773e` (working tree dirty, diff preserved) on native metal. It is not a
claim about later commits.

## Evidence

- Runner: `runner.sh`.
- Run metadata: `evidence/verification.yaml` (SHA `47fb773e2760e940ad5d1587ca64bbf93a1693aa`, substrate `native-metal`, runner exit 0).
- Check log: `evidence/run.log`. The final run ended with `failed_checks=0`.
- Final run directory: `evidence/runs/20261228T064702.424693402Z-2209204/` (per-command `.cmd`, `.out`, `.exit`, `.start` and `.end` files).
- Earlier attempts: `evidence/runs/20261228T064039.866400346Z-2199024/` and `evidence/runs/20261228T064343.353834157Z-2204747/`.
