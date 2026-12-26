# E24 — when the gateway refuses a hostname because another workload answers at its address, `overdrive serve` says so at its default verbosity

**Surface:** O (operator CLI output) · **KPI:** K3 · **Status:** `partially-satisfied` (audited 2026-12-26 by a reviewer who did not capture it)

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
3. **A refusal is told apart from a normal request.** A contrasting control, a request for a hostname whose Service is serving
   normally, produces no such event.

What would refute it: no such line at the default filter (the event exists only at debug), a line that names no Route, expected
Service or selected workload, a line containing the header value or the path, or an event line for the control request.

## Verification

Captured at DELIVER or DEVOPS, by a different person or agent than the implementation author, against the built `overdrive` binary
on the native-metal substrate (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"): one
`overdrive serve` started with the gateway flags and no log-level override, the deploy of the two Services and the Route, the delete
of `pay-api`, and the requests above, recording verbatim `serve` stdout and stderr, the client's responses and exit codes. A
handful of deliberately contrasting requests, not a matrix. The refusal's correctness and the event's bound (one per 60 s, whatever the
rate) are covered by the test tiers, not re-proved here. A reviewer who did not capture the evidence judges "names Route, expected Service and selected
workload" and "carries no request content" from the captured text and sets the status.

## Evidence

Captured 2026-12-26 on the native-metal host (`substrate=native`, kernel `7.0.0-48-generic`, `systemd-detect-virt` = `none`) at
commit `4c42ac928a8773aa16090a4ad4e6fe18db85914c` (working tree dirty only by this directory's `runner.sh`, `evidence/`, an unrelated
`.serena/project.yml` and an unrelated `.develop-progress.json`; see `evidence/dirty-status.txt`). Built binary
`target/debug/overdrive` (default features), sha256 `35a76981109c4d6c7b47d58940a4b4277c332b2b757203780dfb02bcceeb3f9f`.
Invoked with `cargo xtask metal run --exclusive -- env OVERDRIVE_E24_CONFIRM=1 verification/harness/run-expectation.sh E24`.
`serve` ran with the four `--gateway-*` flags and no log-level variable (`03-serve-env-log-vars.out`: none set); the CLI's built-in
default filter is `info` (`crates/overdrive-cli/src/main.rs:29`). The runner drives only the built binary and `curl`.

| Attempt | Metal run id | Evidence | Outcome |
|---|---|---|---|
| 1 | `7033bab6cfcd3c47f170d26e` | `evidence/runs/20261226T201858.155500367Z-3568934/`, `evidence/attempt-1-harness/` | The refusal happened (`502`) and the WARN line was printed, but the runner's checks V.1 to V.3 grepped the literal event name `gateway.upstream.identity_refused`, which the default formatter does not print, so they failed. Kept unedited as the first failure. |
| (none) | `1ab73d66fa89658d9f79f44a` | none (refused before START) | The runner refused a pre-existing scratch directory left by attempt 1 (its cleanup did not remove it). No run directory was written. The runner now removes its scratch, and the leftover was removed by hand. |
| 2 | `f58417573658a27a126a036f` | `evidence/runs/20261226T202321.255991251Z-3576962/` | The capture below. The runner now selects the refusal line by its message text and records the event-name check apart as V.0. Harness manifest: `evidence/verification.yaml` (`execution_status: failed` because V.0 is NOT_OBSERVED). |

### What attempt 2 observed (raw files under its run directory)

Setup: `pay-api` and `docs-site` are the checked-in public-ingress example's VM Service (`examples/public-ingress-gateway/service.toml`)
with the id changed, port 8080; Route `pay-route`, host `pay.example.test`, `certified_key = "api-origin"`, `target.service = "pay-api"`
(`02-specs.out`); a generated test CA; `curl --resolve pay.example.test:443:127.0.0.1`, TLS 1.3, `Authorization: Bearer
e24-bearer-7f3a9c51d2`, customer id `cus_8841337`.

- Control, while `pay-api` serves (the node holds one Route, so the control is the same Route before the delete, as the claim allows):
  `C1-control-exact-attempt-01` `GET /exact` returned `http_code=200`; `C2-control-sensitive-path` `GET /customers/cus_8841337/exact`
  with the same header returned `http_code=404` (the guest answers unknown paths 404, so the request reached the guest). After both,
  `serve` stdout and stderr held no refusal line (check C.3, `C3-serve-streams-after-controls.out`).
- `D1-delete-pay-api` completed; `D3`/`D4` `docs-site` Running; `docs-site`'s VIP `10.96.0.2` equals `pay-api`'s (`D.3`).
- Refused request: `T1-refused-request-attempt-01` `GET https://pay.example.test/customers/cus_8841337/exact` with the header returned
  `HTTP/1.1 502 Bad Gateway`, `Content-Length: 0`, `ssl_verify_result=0`, curl exit 0, first attempt.
- The `serve` stdout (`03-serve.stdout`, `03-serve.stderr` holds only `Joined session keyring`) contains, at the default filter, exactly
  one refusal line (`T3-event-lines.out`):

```text
2026-12-26T20:23:40.925301Z  WARN upstream identity is not the Route's Service; the request is a 502 route_id=pay-route expected_service=pay-api selected_identity=spiffe://overdrive.local/workload/docs-site
```

  The file carries ANSI colour codes around the level and field names; the line above is that text with them stripped. A second WARN
  line follows 0.7 ms later: `shared mTLS enforcement refused the connection error=peer verification failed against the trust bundle: client
  closed before presenting a verified certificate`. The only other WARN in the run is the startup Aya `SERVICE_MAP` notice.
- The literal text `gateway.upstream.identity_refused` appears nowhere in `serve` output (V.0 NOT_OBSERVED, `T3-event-name-lines.out` is
  empty). The bearer value and the customer id appear nowhere in `serve` output (V.4, V.5).

### Claim by claim, as the raw evidence reads (verdicts are the auditor's)

1. Visible without turning anything up, WARN, names Route, expected Service and selected workload: the line above is printed at the
   default filter, at `WARN`, and names `route_id=pay-route`, `expected_service=pay-api` and a `selected_identity` ending
   `/workload/docs-site`. One deviation from the claim's wording: the claim says the output contains "one event named
   `gateway.upstream.identity_refused`", and that name is not printed by the default formatter (target and event name are omitted), so
   an operator sees the message and fields, not the name.
2. Carries nothing a client sent: neither `e24-bearer-7f3a9c51d2`, `cus_8841337` nor `customers` appears in the event line or in any
   `serve` output.
3. Told apart from a normal request: the two control requests produced no refusal line; the one refused request produced one.

Host state after the run: `99-final-sweep.out` shows no VMM process, no `alloc-*` scope, no netns; the `ip overdrive-mtls` nft table is
present in both the baseline (`00-baseline-sweep.out`) and the final sweep, so it predates the run.

## Audit (2026-12-26)

An independent reviewer, who neither implemented the feature nor captured the evidence, read the raw run
`evidence/runs/20261226T202321.255991251Z-3576962/` (native metal, kernel `7.0.0-48-generic`, SHA `4c42ac928`).

| Claim | Verdict | Evidence |
|---|---|---|
| 1. One event named `gateway.upstream.identity_refused` at warning level, naming the Route, the expected Service and the selected workload | Partially satisfied | `03-serve.stdout:134` is one WARN line at the default filter: `upstream identity is not the Route's Service; the request is a 502 route_id=pay-route expected_service=pay-api selected_identity=spiffe://overdrive.local/workload/docs-site`. The default formatter does not print the event name, so `gateway.upstream.identity_refused` appears nowhere in the output (V.0 not observed). The operator-facing substance holds; the claim's literal wording does not. |
| 2. Carries nothing a client sent | Satisfied | Neither the bearer value, the customer id nor the path appears in any `serve` output. |
| 3. A refusal is told apart from a normal request | Satisfied | The two control requests (200 and a guest 404 on the same Route while `pay-api` served) produced no refusal line; the refused request produced exactly one. The control is the same Route before the delete, because a node holds one Route. |

The claim is kept as it was authored before the capture. The deviation in claim 1 is recorded here rather than reworded away.
Attempt 1's harness grepped for the event name and failed; attempt 2 selects the line by its message text and keeps the name check
(V.0) as a separate, failing item. Both attempts are retained. A second WARN 0.7 ms after the refusal (`shared mTLS enforcement refused
the connection ... client closed before presenting a verified certificate`) is the client closing after the 502.
