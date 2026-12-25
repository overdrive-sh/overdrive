# E24 — when the gateway refuses a hostname because another workload answers at its address, `overdrive serve` says so at its default verbosity

**Surface:** O (operator CLI output) · **KPI:** K3 · **Status:** `pending` (authored at DISTILL; not captured)

- Anchor: US-GUIP-2 and its UAT scenarios "The operator can see which workload answered a refused hostname" and "The event never carries request content" (`docs/feature/gateway-upstream-identity-pinning/feature-delta.md` § User stories)
- Anchor: ruling Q2 = (a) and K3 (`docs/feature/gateway-upstream-identity-pinning/feature-delta.md` § User rulings, § Outcome KPIs)
- Anchor: DDD-8 and contract C-4, ADR-0410 (`docs/feature/gateway-upstream-identity-pinning/feature-delta.md` § Decisions, § Interface contracts), and DESIGN ruling 4 narrowing this capture to the operator-visible event

This is a point-in-time feature-verification record (`.claude/rules/verification.md`), not a test. It does **not** repeat the recurring
tests that prove the refusal itself and the event's bound: the connector and exchange tests of `overdrive-gateway`, the seeded
gateway scenario in `overdrive-sim`, and the `tests/conformance` reproduction through `run_server`. It records, once, what an
operator reading the output of the built `overdrive serve` actually sees.

## The claim

Ana Moreno runs the built default-feature `overdrive` binary on a native-metal node with the public gateway enabled and an
ordinary log filter (no verbosity flag, no `RUST_LOG`). She has a Service `pay-api` behind the Route `pay.example.test`. She retires
`pay-api` with `overdrive workload delete pay-api` (the Route stays declared), then deploys a second Service `docs-site` that
listens on the same port and is handed `pay-api`'s freed address. A client then requests `https://pay.example.test/`, and Ana reads
the `serve` output afterwards.

1. **The refusal is visible without turning anything up.** The `serve` output contains one event named
   `gateway.upstream.identity_refused` at warning level. It names the Route (`pay-route` in her spec), the Service the Route expects
   (`pay-api`) and the workload the node selected (`docs-site`), so she can tell this from a crashed backend without reading source.
2. **It carries nothing a client sent.** The request that provoked it carried a header `Authorization: Bearer <token>` and a path
   with a customer id. Neither the header value nor the path appears anywhere in the event line.
3. **A flood does not flood the log.** After the first event, a burst of further requests for the same hostname inside one minute
   adds no second event line, while every one of those requests still receives the refusal. A contrasting control, a request for a
   hostname whose Service is serving normally, produces no such event.

What would refute it: no such line at the default filter (the event exists only at debug), a line that names no Route, expected
Service or selected workload, a line containing the header value or the path, or one line per request in the burst.

## Verification

Captured at DELIVER or DEVOPS, by a different person or agent than the implementation author, against the built `overdrive` binary
on the native-metal substrate (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"): one
`overdrive serve` started with the gateway flags and no log-level override, the deploy of the two Services and the Route, the delete
of `pay-api`, and the requests above, recording verbatim `serve` stdout and stderr, the client's responses and exit codes. A
handful of deliberately contrasting requests, not a matrix. The refusal's correctness and the event's exact bound are covered by the
test tiers, not re-proved here. A reviewer who did not capture the evidence judges "names Route, expected Service and selected
workload" and "carries no request content" from the captured text and sets the status.

## Evidence

None yet: authored at DISTILL, to be captured when the feature is ready to verify. No claim in this file is evidence.
