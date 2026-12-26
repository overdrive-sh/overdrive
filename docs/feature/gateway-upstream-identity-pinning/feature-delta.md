# Feature-Delta — gateway-upstream-identity-pinning (DISCUSS)

> Status: DISCUSS authored 2026-12-25 by Luna (nw-product-owner). Lean density, Tier-1 `[REF]` sections. Slice briefs under `slices/`. DISCUSS owns WHAT and the observable outcome; the mechanism, every API shape and the ADR amendment belong to DESIGN. The issue's Direction is recorded as the **candidate**, not a decision. No GitHub issue was created; every proposed deferral is surfaced as a question for the user, not written as a forward pointer.
> Source (reference only): GH #423, labels `security`, `area/gateway`, no comments. Raised by the workload-deletion review (#211, closed) and recorded there as a known gap.

## Wave: DISCUSS / [REF] Reading checklist

- ✓ GH #423 body (no comments exist); GH #211 thread (read in full: scope, rulings, the delivered-and-finalized comment); GH #424 and #251 (read; unrelated or already settled, see Source corrections)
- ✓ Issue searches before claiming anything new: "gateway upstream identity", "service VIP reuse", "gateway route workload delete", "SVID gateway mTLS upstream", "workload-deletion". Nothing found that tracks a VIP quarantine, a Route-declared upstream identity, or re-resolving a frozen frontend. #423 is the only issue for the pin.
- ✓ `docs/product/jobs.yaml` (all job entries through J-OPS-008, the changelog), `docs/product/vision.md` (grepped for gateway / public / Route: no hit; read as context only), `docs/product/personas/ana-platform-engineer.yaml`, `sam-platform-security-engineer.yaml` (first 80 lines), `docs/product/journeys/retire-a-workload.yaml`, `docs/product/outcomes/registry.yaml` § OUT-PIG-*
- ✓ `docs/feature/workload-deletion/feature-delta.md` (DISCUSS format reference; lines 1-140, 500-675 read: R3, DD-6, DD-9, the "Known gap" row at line 603 and the user decision at line 663); `slices/slice-04-stop-serving-a-deleted-service.md`
- ⊘ `docs/feature/public-ingress-gateway/feature-delta.md` (about 7,400 lines): not read whole. Its heading structure, driving ports, outcome ids and persona/journey references came from a delegated read-only sweep; the gateway contract passages below are cited from that sweep and from the ADRs it named.
- ✓ ADRs located by sweep, cited not re-read in full: ADR-0346 (gateway mTLS requires the selected backend's workload identity; supersedes ADR-0234), ADR-0344/0347 (workload SVID names the workload), ADR-0049 (Service VIP allocator; 2026-05-19 reuse-on-release amendment), ADR-0227 (status never carries reachability), ADR-0242 (503 vs 502 by one observable receipt). `brief.md:2215` states the current contract: "any allocation of that workload passes, another workload fails closed" (relative to the **selected backend**).
- ✓ Code, through delegated read-only sweeps plus my own spot checks of `id.rs:328` (`SpiffeId::for_workload`), `connector.rs:55-65` (selected identity then `authenticate`) and `exchange.rs:242-257` (503 for `NoBackend`, 502 for every other connect error, a debug-level event). Other `file:line` cites are from the sweep.
- ⊘ DIVERGE and DISCOVER artifacts for this feature: none exist. Recorded as a risk: J-OPS-009 is minted from the issue, the code and the workload-deletion record, not customer research.
- ⊘ No shell in this run: `gh` reads went through a delegated agent. No test was run and no code was executed, so the reproduction below is a **code trace**, not an observed run.

## Wave: DISCUSS / [REF] Source corrections (issue and records versus the tree)

| Statement | Tree today |
|---|---|
| #423 says the finding was "X-1" in the workload-deletion review | No "X-1" row exists in `docs/feature/` for this finding (the `X-1` hits belong to unrelated features). The only in-repo record is the "Known gap" row at `docs/feature/workload-deletion/feature-delta.md:603` and the user decision at `:663`. |
| `docs/feature/public-ingress-gateway/` is the prior feature | It has no DISCUSS wave and no persona, job or KPI numbering; it uses R-n rulings and `OUT-PIG-*` outcome ids. `docs/product/jobs.yaml` has **no gateway job**. |
| #423 Direction: `connect` and `GatewayClientMtls::authenticate` take the Route's expected identity | Today `connect(frontend, deadline)` resolves the identity from the dataplane's **selected backend** and passes that to `authenticate` (`connector.rs:55-65`). The existing check is "peer SAN equals selected backend identity" (ADR-0346). It is a different comparison from "selected backend identity equals the Route's Service". |
| #424 (hydrator refuses a first update after restart on a stale reverse-NAT key) is adjacent | Not related: it concerns guest-address collisions after a `serve` restart, not VIP identity at the gateway. Referenced only to avoid confusing the two. |

## Wave: DISCUSS / [REF] Persona

**Ana Moreno** (`docs/product/personas/ana-platform-engineer.yaml`), Overdrive platform engineer, now through a sixth lens: **operator who publishes a Service on a public hostname**. She runs `pay-api` behind the Route `pay.example.test`, and `docs-site` as a second Service. She retires `pay-api` with `overdrive workload delete`; the Route stays declared (workload-deletion R3), and she expects the hostname to stop answering or to fail, never to answer with another application's pages. **Sam Okafor** (`sam-platform-security-engineer.yaml`) is the reviewing stakeholder: he asks whether "mTLS to the upstream" means "a valid workload" or "the workload this hostname was declared for". No new persona record; Ana's file gains the lens, entry point, trigger and success signal.

## Wave: DISCUSS / [REF] JTBD one-liner

New job **J-OPS-009** (minted, added to `docs/product/jobs.yaml`): *When I publish a Service on a public hostname through a Route and that Service later goes away or changes (deleted, redeployed with a new spec, its address handed to another Service), I want the gateway to carry public traffic for that hostname only to the Service the Route names and to refuse any other workload, so that retiring or changing a Service can never hand its public traffic to someone else's application.*

Why minted: no gateway job exists, and the closest candidates do not carry this progress. J-SEC-003 covers east-west mTLS on the wire and states that intended-peer pinning is not provided in v1 (tracked as [#242](https://github.com/overdrive-sh/overdrive/issues/242), intended-peer SVID pinning for transparent mTLS); J-OPS-008 covers deletion, whose own record names this gap as known and unfixed. `relates_to` J-SEC-003, J-OPS-008. Forces: **Push** a deleted Service's public hostname can reach a stranger's application and gateway mTLS blesses it. **Pull** the hostname is bound to the Service it names, whatever the teardown order. **Anxiety** a new check that refuses a legitimate redeploy of the same Service, or one that silently drops traffic with no explanation. **Habit** Routes stay declared when a Service is deleted (R3); operators do not withdraw Routes first.

## Wave: DISCUSS / [REF] Locked decisions

| ID | Decision | Source |
|---|---|---|
| D1 | Persona Ana Moreno (extended), reviewer Sam Okafor; job J-OPS-009 (minted). Feature type cross-cutting (gateway connector, mTLS identity check). | Orchestrator decisions 1 and 4 |
| D2 | **The gateway refuses to carry a request to any backend whose workload identity is not the Route's Service.** Observable outcome: no HTTP request octet reaches the wrong workload, and the public client receives a refusal, never the wrong workload's response. | #423 Acceptance |
| D3 | **The refusal closes the class independent of teardown ordering.** It holds whether or not the gateway has re-evaluated the Route, whether the VIP was freed before or after the Route changed, and for a Service whose spec digest changed and received a new VIP while the gateway still holds the old frontend. | #423 Direction |
| D4 | **Fail closed.** If the Route's expected Service cannot be established or the selected backend's identity is unavailable, the request is refused; it is never served on a best-effort basis. | `design.md` § "Design the correct mechanism"; ADR-0346 posture |
| D5 | **Not over-refusing.** A request for Route `R` is still served when the selected backend is any allocation of the workload the Route names, including a fresh instance after `workload restart` and a same-id redeploy after delete. (Identity today is per workload id, not per allocation or spec digest: ADR-0344/0346.) | ADR-0346; no regression of the existing exact-peer walking skeleton |
| D6 | **The Route, the Service VIP allocator, the gateway status row and the delete flow are unchanged.** Routes stay declared on delete (R3), a freed VIP is still reused at once (ADR-0049), the gateway still re-evaluates on Route-set, certified-key and identity changes only. This feature adds a check at the point a request is dialled, not a second teardown mechanism. | #423 rejected alternatives; workload-deletion R3 |
| D7 | **Rejected alternatives (recorded, per the issue):** the gateway watching referenced workload heads and withdrawing (races the VIP release); a teardown gate on the gateway's status row (an ordering fix only); quarantining freed VIPs (a timing heuristic). DESIGN may add alternatives it finds; it must not silently pick one of these. | #423; `design.md` § "Design the correct mechanism" |
| D8 | **Driven only through the production composition:** the tests drive `run_server` with the gateway enabled and its public API in-process (never the `overdrive` binary, `testing.md`), submitting the Services and the Route and deleting the workload through the same handlers the CLI calls, and issuing a real external HTTPS request. No test-installed Route, map entry, VIP, receipt or identity. A `Sim*` adapter at a port boundary is allowed. The operator journey itself uses `overdrive deploy <SPEC>` and `overdrive workload delete <id>`. | CLAUDE.md § vertical slices; `testing.md` |
| D9 | **The candidate mechanism (not decided):** the connector is given the Route's expected Service identity and compares it with the selected backend's identity before any request octet is written. DESIGN owns where the expected identity is held, the exact comparison point relative to the handshake, the error taxonomy and whether ADR-0346 is amended or superseded. | #423 Direction; `design.md` § "Surface material design decisions" |

## Wave: DISCUSS / [REF] Premise grounding (design.md § "Ground the premise")

The question: does the state the issue defends against occur in a real deploy, or only when a test overrides a production layer? Each step below is traced to a production call site with the real adapters composed (sweep citations; **traced, not executed**). **Every step is reachable in production.** The one precondition is that the gateway is enabled: it is off by default and needs the four `--gateway-*` serve flags (`cli.rs:106-122`; `ServerConfig.gateway` defaults to `None`, `lib.rs:1027-1028`).

| Reproduction step | Production producer |
|---|---|
| Gateway running with real composition | `run_server` builds the client mTLS (`lib.rs:5049-5058`), starts the gateway runtime (`lib.rs:5342-5360`); `GatewayApplicationOwner` builds `GatewayUpstreamConnector::new(dataplane, client_mtls, ...)` (`application.rs:277`) and `IntentServiceFrontendResolver` (`application.rs:173`). No `*_override`. |
| Deploy Service A with a Route | `overdrive deploy <SERVICE_SPEC>` then `overdrive deploy <ROUTE_SPEC>`. The Route names its Service by `ServiceListenerReference { service: WorkloadId, port, protocol }` (`public_ingress.rs:299-336`). The resolver reads the body, requires a `Declared` head, computes the spec digest, asks `assigned_vip(digest)` and builds the frontend (`frontend.rs:62-100`). |
| `overdrive workload delete A` leaves the Route | `delete_workload` only reads `routes_naming` (`handlers.rs:1478-1493`) and lists the Routes in its output (`render.rs:192-199`). It never withdraws one; withdrawal is only `DELETE /v1/routes/:id` (#355, no CLI verb). |
| The gateway keeps the old frontend | The owner's `run` loop watches only the Route set; `evaluate` re-runs on Route-set, certified-key, identity change or watch `Lagged` (`application.rs:1371-1425`). A workload head becoming `Deleting` or `Deleted` is not an input. Each request dials `self.lease.snapshot().frontend()` (`exchange.rs:242-243`). A fresh `evaluate` would answer `ServiceAbsent` (`frontend.rs:36-51`) but never runs. |
| A's VIP is freed and handed to B at once | Teardown emits `ReleaseServiceVip` (`workload_lifecycle.rs:2371-2385`, `release_service_vip.rs`); `ServiceVipAllocator::allocate` returns the lowest free VIP and `release` simply removes the memo entry, documented as intended (`service_vip.rs:97-126`, `:178-187`; ADR-0049 2026-05-19). B is allocated by its own spec digest (`handlers.rs:597`). |
| B listens on A's port | A Service declares its own listeners; the "services cannot share an endpoint" rule prevents simultaneous sharing only. |
| The dataplane selects B | The BPF hook selects whichever backend is programmed for `(VIP, port)`; the connector validates only that the receipt matches the intent it registered (`connector.rs:117-142`). `ServiceMapHydrator` programs B's row under that key. |
| The gateway authenticates B | `connect` takes the selected backend's identity (`dataplane.selected_backend_identity`) and hands **that** to `authenticate` as the expected peer (`connector.rs:55-65`). `check_selected_peer` requires a chain to the trust bundle and exactly one SPIFFE SAN equal to the selected identity (`gateway_client.rs:54-89`). B's SVID is `spiffe://overdrive.local/workload/docs-site` (`id.rs:328`); it equals itself, so the check passes. The Route's Service is never consulted. |

Between delete and B's deploy the request gets `NoBackend` (503), because the purge removes A's service-map entries. The exposure exists only from the moment B's backend is programmed under A's old key.

The Route set is capped at one Route per node (ADR-0221; a second Route is refused with 409), so the gateway serves exactly one hostname and every scenario below involves one Route (L6).

Not part of the premise, checked and set aside: `SpiffeId::for_workload` is a pure function of the `WorkloadId` (`id.rs:320-337`), so the Route's Service already determines the expected identity without a store read (a fact for DESIGN, not a decision).

## Wave: DISCUSS / [REF] Scope assessment: PASS

2 stories (US-GUIP-1 core, US-GUIP-2 approved by ruling Q2), 2 to 3 bounded contexts (gateway connector and exchange; the gateway-client mTLS adapter in the dataplane crate if DESIGN puts the comparison there; no change to the allocator, the delete flow or the Route), estimated 2 to 3 days. No oversized signal met. No split needed.

## Wave: DISCUSS / [REF] User stories

Both trace to **J-OPS-009**. Persona Ana Moreno. Neither is `@infrastructure`.

### US-GUIP-1: A Route's public hostname reaches only the Service it names

**Job:** J-OPS-009

**Elevator Pitch:**
- **Before:** Ana deletes `pay-api` (Route `pay.example.test` stays declared) and deploys `docs-site`, which is allocated `pay-api`'s freed VIP `10.96.0.2` and also listens on `8443`; `curl https://pay.example.test/` now returns `docs-site`'s pages, and the gateway reports a valid mTLS upstream.
- **After:** Ana runs the same `curl https://pay.example.test/` and sees a refusal (an empty `502 Bad Gateway` from the gateway); `docs-site`'s own log shows no HTTP request and no handshake octet, only a connection the gateway closed.
- **Decision enabled:** Ana decides she can delete a published Service without first withdrawing its Routes, and decides whether to redeploy `pay-api` or withdraw the dangling Route.

**Problem:** Ana Moreno publishes `pay-api` at `pay.example.test` through a Route. When she retires `pay-api`, the Route stays declared by design, the gateway keeps the frontend it resolved, and the Service VIP allocator hands the freed VIP to the next Service. The gateway then sends `pay.example.test` traffic to whichever backend the dataplane selects for that VIP and port and authenticates *that* backend, so a different application answers a hostname declared for `pay-api`.

**Who:** Operator on a single-node host with the public gateway enabled.

**Solution (behavior):** for every request the gateway carries, the backend selected by the dataplane must be a backend of the workload the Route names; otherwise the request is refused before any request octet is written to that backend, and the public client gets a status-only refusal (outcome Q1). The decision holds on the gateway's resolved frontend as it stands, without waiting for a re-evaluation, and for a Service whose spec digest changed and received a new VIP.

**Domain examples:**
1. **Recycled VIP.** Ana deploys `pay-api` (VIP `10.96.0.2`, TCP `8443`) and Route `pay.example.test` to `pay-api:8443`. She deletes `pay-api` and, once the delete completes, deploys `docs-site` (VIP `10.96.0.2`, TCP `8443`). A request to `pay.example.test` is refused; `docs-site` sees nothing.
2. **Spec change, new VIP.** `pay-api` is redeployed under the same id with a changed spec, so its digest changes and it is allocated `10.96.0.3` because `docs-site` holds `10.96.0.2`. The gateway still dials `10.96.0.2:8443`. A request to `pay.example.test` is refused; `docs-site` sees nothing.
3. **Legitimate redeploy.** Ana deletes `pay-api` and redeploys the same spec under the same id before touching the Route. `pay-api` is allocated `10.96.0.2` again, and a request to `pay.example.test` is served by the new `pay-api` instance.

**UAT scenarios:**
```gherkin
Scenario: A published Service keeps serving its own hostname
  Given Ana's Route "pay.example.test" names Service "pay-api" on TCP 8443
  And "pay-api" is Running and the gateway has resolved its VIP 10.96.0.2
  When a client requests https://pay.example.test/
  Then the client receives pay-api's response

Scenario: A recycled VIP does not hand a deleted Service's hostname to another application
  Given Ana deleted "pay-api" and its Route "pay.example.test" is still declared
  And "docs-site" was deployed afterwards and holds VIP 10.96.0.2 and TCP 8443
  When a client requests https://pay.example.test/
  Then the client receives a status-only 502 and no docs-site content
  And docs-site's workload receives no request octets

Scenario: A Service redeployed with a new spec is not served by a stranger at its old address
  Given "pay-api" was redeployed with a changed spec and now holds VIP 10.96.0.3
  And "docs-site" holds VIP 10.96.0.2 on TCP 8443, the address the gateway resolved earlier
  When a client requests https://pay.example.test/
  Then the client receives a refusal and no docs-site content
  And docs-site's workload receives no request octets

Scenario: A same-id redeploy is still served
  Given Ana deleted "pay-api" and redeployed the same spec under the same id
  And "pay-api" holds VIP 10.96.0.2 again and its Route was never touched
  When a client requests https://pay.example.test/
  Then the client receives pay-api's response

Scenario: A restarted instance of the named Service is still served
  Given "pay-api" was replaced by "overdrive workload restart pay-api" and is Running as a new instance
  When a client requests https://pay.example.test/
  Then the client receives pay-api's response

Scenario: A refusal changes nothing else about the gateway
  Given Route "pay.example.test" is being refused because of a recycled VIP
  When Ana reads the gateway status
  Then the gateway status row is the same as before the first refusal
  And the Route is still declared and "docs-site" holds its VIP unchanged
  And once "docs-site" is deleted and no backend remains, a request for https://pay.example.test/ answers 503
```

**Acceptance criteria:**
- [ ] A request for a Route is refused when the backend the dataplane selected for the Route's resolved `(VIP, port)` belongs to a workload other than the Route's Service; no request octet reaches that workload (asserted at the receiving workload's side).
- [ ] The reproduction in D2 (deploy A with a Route, delete A, deploy B onto A's VIP and port) serves no traffic to B, through the production composition (`run_server`, D8) and a real external request.
- [ ] The same holds for a Service redeployed with a changed digest and a new VIP while the gateway still holds the old frontend.
- [ ] A request for a Route whose named Service is served by any of its own instances (first deploy, `workload restart`, same-id redeploy) is served as today.
- [ ] A refusal leaves the gateway status row unchanged, a request with no backend still answers 503, and the Route, the allocator and the delete flow are untouched (D6).
- [ ] The public client's refusal carries no body naming the other workload (status-only, as the existing 502/503 responses are).
- [ ] The refusal does not depend on whether the gateway re-evaluated: it is asserted with the gateway holding its frozen frontend.
- [ ] The per-request path adds no store read and no extra network round trip (guardrail; DESIGN states the cost budget).

**Technical notes:** the exposure window is from B's backend being programmed under A's old `(VIP, port)` until a Route-set change makes the gateway re-evaluate. The candidate mechanism (D9) compares two identities that are already available at connect time; the Route's Service id determines the expected SPIFFE identity (`SpiffeId::for_workload`). Real-kernel evidence is the conformance tests that drive `run_server` on native metal (tests never spawn the `overdrive` binary). The existing gateway end-to-end boundary `tests/conformance/tests/public_ingress_gateway_end_to_end.rs` and EDD expectation E15 are the closest models. **Dependencies:** none (all prerequisites delivered). **KPIs:** K1, K2.

### US-GUIP-2: Ana can tell why a hostname is being refused

**Job:** J-OPS-009

**Elevator Pitch:**
- **Before:** A refused request is an empty `502` and the only trace is a debug-level `gateway.upstream.connect_failed` event, which `overdrive serve` does not print at its default verbosity, so Ana cannot tell a recycled VIP from a crashed backend.
- **After:** Ana reads the `overdrive serve` output after a customer reports `pay.example.test` returning 502 and sees one event at default verbosity naming the Route, the Service the Route expects (`pay-api`) and the workload the dataplane selected (`docs-site`).
- **Decision enabled:** Ana decides whether to redeploy `pay-api` or withdraw the dangling Route, rather than hunting a dead backend.

**Problem:** Ana Moreno gets a customer report that `pay.example.test` returns 502. Every upstream failure, from a refused connection to a refused identity, maps to the same empty 502, and the event that tells them apart is debug-level, so she restarts `pay-api` looking for a crash that is not there.

**Who:** Operator on a single-node host with the public gateway enabled.

**Solution (behavior):** when the gateway refuses a request because the selected backend is not the Route's Service, it records one event at a level `serve` prints by default, naming the Route, the expected Service and the workload actually selected; it never records request content and its volume is bounded against a hostile client (Q2). The public response is unchanged from US-GUIP-1.

**Domain examples:**
1. **Recycled VIP.** `pay.example.test` refused because `docs-site` holds `pay-api`'s old VIP: the event names Route `pay-route`, expected `pay-api`, selected `docs-site`.
2. **No backend, not a mismatch.** `pay-api` has no healthy backend: the existing 503 and its behavior are unchanged and no mismatch event appears.
3. **A client hammering a refused hostname.** 5,000 requests for `pay.example.test` within 59 seconds produce one event, recorded at the first refusal; the next event can record only 60 seconds later.

**UAT scenarios:**
```gherkin
Scenario: The operator can see which workload answered a refused hostname
  Given Route "pay-route" names Service "pay-api" and "docs-site" holds pay-api's old VIP and port
  When a client requests https://pay.example.test/
  Then the serve output at its default verbosity contains one event naming Route "pay-route", expected Service "pay-api" and selected workload "docs-site"

Scenario: A missing backend is not reported as an identity refusal
  Given "pay-api" has no healthy backend
  When a client requests https://pay.example.test/
  Then the client receives 503 and no identity-refusal event is recorded

Scenario: A flood of refused requests does not flood the log
  Given Route "pay-route" is being refused because of a recycled VIP
  When 5000 requests arrive for https://pay.example.test/ within 59 seconds
  Then exactly one identity-refusal event is recorded, at the first refusal, and every request is refused
  And a refusal 60 seconds after that event records one more
  And a new generation of the Route re-opens the bound

Scenario: The event never carries request content
  Given a refused request carried an Authorization header and a path with a customer id
  When the refusal event is recorded
  Then the event contains no header value and no request path
```

**Acceptance criteria:**
- [ ] A refusal by US-GUIP-1 produces an event at a level printed by `overdrive serve` by default, naming Route, expected Service and selected workload.
- [ ] A `NoBackend` outcome and every other upstream failure keep their current status and do not produce the identity-refusal event.
- [ ] The first refusal records an event at once, then at most one event per 60 s per Route generation, whatever the public request rate; a new Route generation re-opens the bound; the refusal itself is applied to every request.
- [ ] The event contains no request header, path, query or body byte.

**Technical notes:** ADR-0227 keeps reachability out of the gateway status (`GET /v1/gateway/status` has no upstream-failure cause and there is no per-Route status). That boundary is kept, not reopened: this story adds a log event only. There is no `overdrive gateway status` verb or renderer today. The unauthenticated public client is the actor that controls event volume, hence the bound. **Dependencies:** US-GUIP-1. **KPIs:** K3. **Approved by:** Q2 = (a). The event is printed at default verbosity.

## Wave: DISCUSS / [REF] Slice map and story map

Story map (one persona, one goal: a published hostname only ever reaches its Service):

| Declare and publish | Run and serve | Retire or change the Service | Hostname after the change | Diagnose |
|---|---|---|---|---|
| deploy Service, deploy Route (exists) | public request served by the Service (exists, E15) | delete (exists, R3: Route stays) / redeploy with new spec (exists) | **refuse a backend that is not the Route's Service (US-GUIP-1)** | **say why (US-GUIP-2, proposed)** |

| # | Slice | Outcome | Story | Learning hypothesis (disproves X if it fails) |
|---|---|---|---|---|
| 01 | `slices/slice-01-refuse-a-backend-that-is-not-the-routes-service.md` (walking skeleton, ~2 days) | A deleted or changed Service's hostname never reaches another workload | US-GUIP-1 | An identity comparison at the point the request is dialled closes the class without any new teardown ordering, watcher or allocator change |
| 02 | `slices/slice-02-say-why-the-hostname-was-refused.md` (~1 day) | Ana sees, at default verbosity, which workload answered a refused hostname, with bounded volume | US-GUIP-2 | One bounded event is enough for an operator to tell an identity refusal from a dead backend |

**Priority rationale.** 01 first: it is the security outcome, demonstrable alone through the real reproduction, and satisfies #423's acceptance. 02 second: it adds operator diagnosis on top of a refusal that already exists; it is shippable after slice 01, and without it the system is safe but opaque. Value x urgency / effort: 01 (5 x 5 / 3), 02 (3 x 2 / 1). Riskiest assumption (D5: pinning to workload id does not over-refuse a legitimate redeploy) is exercised by 01's scenarios 4 and 5, so it is validated first.

## Wave: DISCUSS / [REF] WS strategy

Brownfield evaluation (Decision 2, "Depends"): the gateway, `serve`, `deploy`, `workload delete`, the Route, the VIP allocator, SVID issuance and the public-ingress end-to-end boundary all exist and run in production. Missing: the comparison of the selected backend's identity with the Route's Service, and an identity-refusal event. **The walking skeleton is slice 01**: the real reproduction through the production composition (`run_server`, the deploy and delete handlers, a real external request), thin and live, extending the existing gateway composition. Strategy **B** (real local resources, real `run_server`), with `Sim*` adapters only at port boundaries; tests never spawn the `overdrive` binary, and the one EDD capture is the operator-visible event at default verbosity (E24, slice 02). Slice 02 thickens one outcome on the same path.

## Wave: DISCUSS / [REF] Driving ports

1. `overdrive serve` with the four `--gateway-*` flags (composition root, `run_server`; tests call `run_server`). 2. `overdrive deploy <SPEC>` for the Service and the Route (tests call the same handlers). 3. `overdrive workload delete <id>` (the cause) and `overdrive workload restart <id>` (the guard), likewise. 4. The public TLS + HTTP/1.1 listener on TCP/443 (the request under test). 5. `GET /v1/gateway/status` (unchanged; asserted not to gain a reachability cause). 6. The `overdrive serve` log output (slice 02). 7. The IntentStore and ObservationStore ports for assertions; the real `serve` output for the E24 capture.

## Wave: DISCUSS / [REF] Pre-requisites

- **public-ingress-gateway**: delivered (the gateway, Route, receipt-selected exact-peer mTLS, the end-to-end boundary and E15). #54 closed.
- **workload-deletion (#211)**: delivered and finalized; supplies the delete verb, VIP release, R3 and the known-gap record.
- ADR-0346 (exact peer = selected backend's workload identity) is the contract this feature extends; DESIGN amends or supersedes it (operative, so amendment history is appropriate per `design.md`).
- Nothing in DIVERGE or DISCOVER.

## Wave: DISCUSS / [REF] Out of scope

- Withdrawing a Route from the CLI, or on delete (#355; R3 stays).
- Re-resolving the gateway's frontend when a Service's VIP changes (L1, [#425](https://github.com/overdrive-sh/overdrive/issues/425)).
- Quarantining or delaying reuse of freed VIPs; changing the allocator; a gateway watcher of workload heads (D7).
- East-west (mesh) intended-peer pinning for workload-to-workload traffic: tracked as [#242](https://github.com/overdrive-sh/overdrive/issues/242) (intended-peer SVID pinning for transparent mTLS); the gateway upstream leg is the only surface this feature covers.
- Surfacing upstream reachability or per-Route state in `GET /v1/gateway/status` or a new CLI verb (ADR-0227).
- Operator authorization of Route changes: related to #81 (operator certificate init, create and revoke) and #269 (multi-tenancy primitives); not delivered here.
- Serving more than one Route or hostname (L6, #352).

## Wave: DISCUSS / [REF] Outcome KPIs

Objective: retiring or changing a published Service never sends its public traffic to another application.

| # | Who | Does what | By how much | Baseline | Measured by | Type |
|---|---|---|---|---|---|---|
| K1 | A public client of a Route whose Service was deleted or changed | Is never served another workload's response through that hostname | 0 of N requests delivered to a non-named workload across the recycled-VIP and new-VIP reproductions; 100% refused | 100% delivered to B in the reproduction (code trace) | Conformance tests through `run_server` on native metal (real kernel), with the receiving workload's receipt counter; a seeded `overdrive-sim` invariant for the ordering independence | Leading, safety |
| K2 | A public client of a live Route | Is still served by the Route's Service after a restart or same-id redeploy | 100% of requests served (0 false refusals) in the restart and same-id redeploy scenarios | 100% served today | Existing end-to-end boundary plus the scenarios above | Guardrail |
| K3 | Ana, operator | Identifies an identity refusal from `serve` output without reading source | The first refusal records an event naming Route, expected and selected at default verbosity; at most one event per 60 s per Route generation, so a 5,000-request flood within 59 seconds yields one | 0%: debug-level only | Conformance test over the event on the injected clock; EDD expectation E24 captures the event at default verbosity from the real `serve` output | Leading |

Guardrails (must not degrade): per-request gateway latency and per-request store reads (no new store read); `NoBackend` stays 503; every other upstream failure keeps its current status; existing exact-peer tests and E15 stay green. North star: K1. Hypothesis: we believe comparing the selected backend's identity with the Route's Service at the point of dial will let Ana retire a published Service without withdrawing its Routes first; we will know this is true when K1 holds in both reproductions and K2 shows no false refusal.

## Wave: DISCUSS / [REF] User rulings

Ruled by the user on 2026-12-25, each taking the recommendation below:

- **Q1 = (a):** a refused mismatched backend answers the public client `502 Bad Gateway`, status-only. 503 keeps meaning only that the dataplane selected no backend.
- **Q2 = (a):** the refusal records one default-visible event naming the Route, the expected Service and the selected workload, with volume bounded against a public client. US-GUIP-2 and slice 02 are in scope. The gateway status is unchanged (ADR-0227).
- **Q3 = (a):** re-resolving the frontend after a VIP change is out of scope, tracked as L1 in [#425](https://github.com/overdrive-sh/overdrive/issues/425).

The questions as put to the user:


**Q1. What does the public client see when the gateway refuses a mismatched backend?**
- *Context:* the gateway answers 503 for `NoBackend` and 502 for every other upstream failure, including a wrong-valid peer today (`exchange.rs:245-257`; ADR-0242 says the split is decided by one observable receipt). Responses are status-only.
- *Problem:* a client of `pay.example.test` sees a status that either says "no backend for this hostname" or "the gateway failed upstream".
- *Options:* (a) 502, the existing class for an upstream the gateway refused; (b) 503, as if `pay-api` has no backend, which is also literally true; (c) a new status.
- *Recommendation:* (a) 502. It matches how the gateway already treats a wrong valid peer, keeps 503 meaning only "the dataplane selected nothing", and changes no ADR-0242 meaning. This pins an observable contract, so it needs your ruling.

**Q2. How visible should the refusal be to the operator, and may it add a log event?**
- *Context:* the only trace today is a debug-level event; `GET /v1/gateway/status` carries no upstream-failure cause by design (ADR-0227), and there is no gateway CLI verb.
- *Problem:* after the pin, safe traffic looks like an unexplained 502. An unauthenticated public client controls how many refusals occur, so a per-request event would let it fill the log.
- *Options:* (a) a bounded event at a default-visible level naming Route, expected Service and selected workload (US-GUIP-2); (b) leave the debug event (US-GUIP-1 only); (c) add a status cause or per-Route status (reopens ADR-0227, a new surface).
- *Recommendation:* (a). It adds no surface beyond one log event and keeps ADR-0227. If you choose (b), drop slice 02 and US-GUIP-2. The bound itself is a DESIGN detail.

**Q3. After the pin, does a Service redeployed with a new VIP get its public traffic back without any Route change?**
- *Context:* the gateway keeps its resolved frontend and re-evaluates only on Route-set, certified-key and identity changes. If `pay-api` is redeployed with a changed digest while `docs-site` holds its old VIP, the pin refuses the stranger, but the gateway keeps dialling the old address, so `pay.example.test` stays refused (or 503) until the Route set changes. This is the same exposure window as today, now safe but not live.
- *Problem:* safe but down. The issue's rejected "watch the heads and withdraw" alternative was rejected as the **safety** mechanism; as a **liveness** improvement it is a separate question.
- *Options:* (a) out of this feature; propose a separate issue (proposed L1 below); (b) put re-resolving the frontend on a head or VIP change into this feature as a third story.
- *Recommendation:* (a). It is a distinct outcome with its own design (it must not reintroduce a race), the issue asks only for the refusal, and adding it here is unrequested scope.

## Wave: DISCUSS / [REF] Open DESIGN questions

DESIGN surfaces any material choice below to the user; these are not decided here.

- **DQ1. Identity granularity.** The candidate pins the workload id (the SVID names the workload, shared by every allocation, ADR-0344). Alternatives: pin the spec digest or an incarnation (would refuse a legitimate redeploy with a new spec, contradicting D5) or the allocation (superseded ADR-0234 pinned the exact allocation and was replaced for the same reason).
- **DQ2. Where the expected identity is held and compared:** carried with the resolved frontend, derived from the Route per request, or passed through `connect` and `authenticate` as the issue proposes; and whether the comparison runs before the handshake with the wrong backend or inside it. Observable requirement fixed here: no request octet reaches the wrong workload; the gateway's own handshake traffic is not a workload-visible request.
- **DQ3. Error taxonomy.** Whether the new refusal reuses the existing peer-mismatch error or is its own variant, so the operator-visible event (US-GUIP-2) and the 502 mapping read it directly (no flattening, `rust.md` § Errors).
- **DQ4. ADR and registry.** ADR-0346 is operative: amendment or supersession history is appropriate. `brief.md:2215` and `OUT-PIG-GATEWAY-EXACT-PEER` (`docs/product/outcomes/registry.yaml`) state the current "selected backend" contract and must move with it.
- **DQ5. Per-request cost budget** of the added comparison on the gateway request path (no store read; no extra round trip), stated for the performance reviewer.
- **DQ6. Event bound mechanism** for US-GUIP-2 (per Route per interval, count-and-sample, or another).
- **DQ7. Test shapes.** A seeded `overdrive-sim` invariant for the ordering independence (D3) and a real-kernel exercise of the reproduction; whether the conformance test under `tests/conformance` or a crate lane owns each. Quint is not obviously needed (no new concurrent protocol); DESIGN records `Not applicable` with evidence or models it.

## Wave: DISCUSS / [REF] Scope limitations and tracking issues

| # | Limitation | Where pinned | Tracking |
|---|---|---|---|
| L1 | After a Service is redeployed with a new VIP, the gateway keeps dialling the old address and the hostname stays refused (or 503) until the Route set changes; the pin makes this safe, not live. | Q3, US-GUIP-1 technical notes | [#425](https://github.com/overdrive-sh/overdrive/issues/425), created on the Q3 ruling. |
| L2 | A dangling Route is withdrawn only by `DELETE /v1/routes/:id`; no CLI verb. | workload-deletion R3 | [#355](https://github.com/overdrive-sh/overdrive/issues/355) (open: CLI verbs for gateway status and Route withdrawal) |
| L3 | The gateway refusal is not visible in `GET /v1/gateway/status` or a per-Route status. | Q2, ADR-0227 | None: a property of the chosen mechanism (the status excludes reachability by decision), not something withheld from the feature |
| L4 | East-west intended-peer pinning for workload-to-workload mTLS. | J-SEC-003 text, `jobs.yaml` | [#242](https://github.com/overdrive-sh/overdrive/issues/242) (open: intended-peer SVID pinning for transparent mTLS); out of scope |
| L5 | The 60 s refusal-event interval is a constant without a knob. | ADR-0410, DESIGN user ruling 3 | None: a property of the mechanism, not something the feature withholds |
| L6 | One Route per node bounds this feature to a single Route's hostname. | ADR-0221 (a second Route returns 409) | [#352](https://github.com/overdrive-sh/overdrive/issues/352) (open: public ingress gateway serving several Routes and hostnames on one listener) |
| L7 | Name reuse: whoever re-registers a deleted workload id receives the Route's traffic and is correctly authenticated. This is the single-operator model's intended behaviour. | ADR-0408 (DDD-1, DDD-2) | None new. Operator authorization and tenancy that would bound it are related to #81 (operator certificate init, create and revoke) and #269 (multi-tenancy primitives). |

Downstream obligations (not limitations): at finalize, the "Known gap" row at `docs/feature/workload-deletion/feature-delta.md:603`, its record at `:663` and the operator docs that name the limitation (`website/content/docs/how-to/delete-a-workload.mdx`, per the #211 closing comment) must be updated to describe the pin, and #423 closed with a comment linking the evolution record (`finalize.md`).

## Wave: DISCUSS / [REF] Definition of Done (9 items)

1. Every story's UAT scenarios pass in tests that drive the production composition in-process (`run_server` and the public API, never the `overdrive` binary) with a real external request (D8). The operator journey uses `overdrive deploy` and `overdrive workload delete`.
2. All supporting tests pass: unit, a seeded `overdrive-sim` invariant for the ordering independence (seed printed), `Sim*`-port Tier 1 tests, the `integration-tests` lane.
3. Real-kernel evidence for the reproduction: the conformance tests through `run_server` on the native metal host. EDD expectation E24 captures the refusal event at default verbosity, reviewed by a different agent and captured before any docs page or blog post.
4. The recycled-VIP reproduction and the new-VIP reproduction are each proven RED against the unfixed gateway first, then GREEN.
5. Placement declaration for every new integration test; no `.feature` files.
6. Docs: `website/content/docs` pages (the gateway and delete how-tos) and a blog post, per `finalize.md`; the workload-deletion known-gap record updated.
7. ADR-0346 amendment or supersession, `brief.md` and `OUT-PIG-GATEWAY-EXACT-PEER` updated by the architect agent, not inline.
8. Guardrails verified: no new per-request store read; `NoBackend` stays 503; existing exact-peer tests and E15 stay green; Route, allocator and delete flow unchanged.
9. Adversarial and subtractive review after each slice (project practice); #423 closed on delivery.

## Wave: DISCUSS / [REF] Definition of Ready validation

| DoR item | US-GUIP-1 | US-GUIP-2 |
|---|---|---|
| Problem in domain language | PASS | PASS |
| Persona specific (Ana, pay-api / docs-site) | PASS | PASS |
| 3+ domain examples, real data | PASS (3: recycled VIP `10.96.0.2`, spec change to `10.96.0.3`, same-id redeploy; all `pay-api`, `docs-site`, `pay.example.test`) | PASS (3: recycled VIP event, `NoBackend`, 5,000-request flood) |
| 3-7 UAT scenarios | PASS (6) | PASS (4) |
| AC derived from UAT | PASS: octets and 502 (scenario 2), new VIP (3), served (1, 4, 5), unchanged status, 503, Route, allocator, delete (6); the per-request-cost AC is a guardrail for DESIGN's budget, not a scenario | PASS: event fields (1), `NoBackend` (2), 60 s bound and generation re-open (3), no request content (4) |
| Right-sized (1-3 days) | PASS (~2 days) | PASS (~1 day) |
| Technical notes / constraints | PASS | PASS |
| Dependencies tracked | PASS: public-ingress-gateway and workload-deletion delivered; limitations cited by verified issue: L1 #425, L2 #355, L4 #242, L6 #352; L7 related to #81, #269 | PASS: US-GUIP-1 (slice 01) |
| Outcome KPIs | PASS (K1, K2) | PASS (K3) |
| `job_id` (J-OPS-009) and Elevator Pitch | PASS | PASS |

**DoR status: PASSED for US-GUIP-1 and US-GUIP-2.** Q1-Q3 are ruled (see User rulings). The consolidated review at the end of DISTILL approved these sections.

## Wave: DISCUSS / [REF] Wave decisions summary

- D1-D9 locked above; the issue's Direction is the **candidate** (D9), its three rejected alternatives recorded (D7); material design choices go to DESIGN (DQ1-DQ7).
- Scope Assessment: PASS (2 stories, 2 to 3 contexts, about 3 days).
- Walking skeleton: brownfield, slice 01, strategy B.
- Premise grounding: every reproduction step is reachable through `serve` + `deploy` + `workload delete` with the gateway enabled; traced, not executed. The first RED in DISTILL must reproduce it.
- Upstream changes: none (no DISCOVER/DIVERGE). Source corrections are to the issue's framing, not a prior wave.
- Risks: no validated job (J-OPS-009 minted from the issue and code); over-refusal of a legitimate same-id redeploy (D5, scenarios 4 and 5); a safe-but-down hostname after a digest change (Q3, L1); log amplification by a public client (Q2); the check's per-request cost (DQ5).
- Tier-2 expansions triggered (not rendered, per instruction): **`alternatives-considered`** (cross-context complexity: the behaviour spans the gateway, the dataplane identity path and the allocator, and the issue carries three rejected alternatives plus DQ1-DQ2); **`gherkin-scenarios`** (AC ambiguity: the refusal status is shared by US-GUIP-1 and US-GUIP-2 and readers could disagree until Q1 is ruled). Not triggered: multi-stakeholder (2 personas), compliance (no regulatory term), WS strategy D.

---

# DESIGN

> Status: DESIGN authored 2026-12-25 by Morgan (nw-solution-architect), lean tier, application/components scope. **Approved by the user on 2026-12-25** (see `[REF] User approvals`). ADR-0408, 0409 and 0410 are `Accepted`; the ADR-0346 amendment is accepted; `brief.md` states the accepted contract. Revised 2026-12-25 after the four-reviewer DESIGN round (findings live in the review artifact). Not run: any shell command (no shell in the authoring runs), and no code or test was executed; every trace is a code reading.

## Wave: DESIGN / [REF] User approvals

The user approved the DESIGN on 2026-12-25 with these rulings:

| ID | Ruling | ADR |
|---|---|---|
| DDD-1 / DDD-2 (decision 1) | (a) The Route is pinned to its Service's workload id. The name-reuse residual (whoever re-registers that workload id after a delete receives its traffic) is accepted under the single-operator model (#81, #269). | ADR-0408 |
| DDD-3 / DDD-6 (decision 2) | (a) The connector compares before the handshake; the refusal is its own typed error variant, mapped to a status-only 502. | ADR-0409 |
| DDD-8 (decision 3) | (a) The refusal event: the first refusal records at once, then at most one per 60 s per Route generation, claimed by one compare-exchange; no counter, no knob. The fixed interval is a property of the mechanism (L5: not a limitation, no issue). | ADR-0410 |
| DDD-9 (decision 4) | (a) The EDD capture is narrowed to the operator-visible event at default verbosity; the reproduction stays in conformance. | none |

Spike S-1 is skipped by the user. DISTILL's first RED against the unfixed gateway is the premise check.

## Wave: DESIGN / [REF] Reading checklist and premise re-grounding

- Read in full: `connector.rs`, `exchange.rs` 180-330, `frontend.rs` 1-100, `ports.rs` 70-410, `gateway_client.rs` (`HostGatewayClientMtls`), `application.rs` snapshot (2010-2051), ADR-0346, ADR-0242, brief 2205-2222 and 11385-11397, the `OUT-PIG-GATEWAY-EXACT-PEER` registry row, `selection_receipt.qnt` header. Read in the revision round: the teardown planner, the VIP allocator and its release shim, the service-map hydrator's target derivation, the gateway connection lease and the leg-C inbound path (evidence in the premise table below). `handlers.rs` delete body beyond `routes_naming` (`handlers.rs:1478-1532`): it only lists Routes, "Nothing is withdrawn".
- **Re-grounded, gateway half, by reading the production call chain:** `exchange.rs:242-243` dials `self.lease.snapshot().frontend()`; `connector.rs:55-65` resolves the selected backend's identity and passes **that** to `authenticate`; `check_selected_peer` (`gateway_client.rs:54-66`) compares the peer SAN with it only. The Route's Service (`Route::service_listener().service()`, `public_ingress.rs:443`) is never consulted on this path. Every call site is the production composition; no `*_override` is involved. The allocator half is traced in code below (two steps the first draft left unconfirmed); **it is traced, not executed.** The reproduction is requested as spike S-1 and is also DISTILL's first RED against the unfixed gateway.
- **Premise trace, allocator and dataplane half (production call sites, real composition, no `*_override`):**

  | Step | Evidence |
  |---|---|
  | (a) Production `workload delete` emits the VIP release, so the next Service can take the VIP | The teardown planner emits `Action::ReleaseServiceVip { spec_digest, .. }` once the frontend half is gone and the purge landed (`crates/overdrive-reconcilers/src/workload_lifecycle.rs:2378-2386`). The action shim dispatches it (`crates/overdrive-control-plane/src/action_shim/mod.rs:3618-3619`) to `PersistentServiceVipAllocator::release` (`action_shim/release_service_vip.rs:71-73`), which removes the digest's memo entry (`crates/overdrive-dataplane/src/allocators/service_vip.rs:153-155`; ADR-0049 reuse on release). The next `allocate` returns the first allocatable address not held in the memo (`service_vip.rs:105-138`), so a different digest takes the freed VIP. |
  | (b) The purge on delete leaves B's backend selectable under A's old `(VIP, port)` once B is programmed | The purge counts as landed only when the `service_backends` rows for each declared listener's `ServiceId` have no backends and nothing is programmed for the frontend (`workload_lifecycle.rs:746-779`); the VIP release is gated on it (`:2378-2380`). So the old key is empty when the VIP is freed. `ServiceId` is derived from `(vip, port, protocol)` alone (`crates/overdrive-reconcilers/src/service_map_hydrator.rs:362-366`; `service_lifecycle.rs:905`), not from the workload, so B on the same VIP and port derives the same `ServiceId`. The hydrator's managed targets are built from every workload intent whose digest has an assigned VIP (`service_map_hydrator.rs:357-366`), so B's backends are programmed under that key. The gateway's frozen frontend names that key, and the connect4 program resolves it in `SERVICE_MAP` and rewrites to whatever backend is there (`crates/overdrive-bpf/src/programs/cgroup_connect4_gateway.rs:15-22`). |

  Not traced to execution: the timing of B's backend becoming healthy, and `ServiceLifecycle` writing the `service_backends` row. Those are ordinary deploy behaviour the reproduction exercises.
- Source corrections to DISCUSS: (1) `GatewayClientMtls::authenticate` already takes the **expected** identity (`expected_peer`), and after the connector's gate passes the selected identity equals the Route's, so its call is unchanged. (2) `connect` and `GatewayUpstreamConnectError` are `pub(crate)` to `overdrive-gateway`; no cross-crate Rust surface changes. (3) The request path connects upstream **per request** (`one_request` calls `connector.connect` each time), so there is no cached upstream whose identity could go stale.

## Wave: DESIGN / [REF] Decisions (DDD)

All approved by the user on 2026-12-25 (`[REF] User approvals`). DQ = the DISCUSS question each answers.

| ID | Decision | DQ | ADR |
|---|---|---|---|
| DDD-1 | The identity a request may reach is `SpiffeId::for_workload(Route.service_listener().service())`: a pure function of the Route, no store read. It replaces "the selected backend's identity" as the expected identity. | DQ2, DQ4 | 0408 (amends 0346) |
| DDD-2 | Granularity is the workload id. The SVID names only the workload (ADR-0344), so a spec digest, incarnation or allocation cannot be proven by the peer; pinning any of them would also break D5 (restart, same-id redeploy). | DQ1 | 0408 |
| DDD-3 | The comparison runs in the connector after receipt validation and selected-identity resolution and before the client mTLS handshake. A mismatch ends the connect with a typed error; cleanup closes the socket. No handshake or request octet reaches the selected workload (its listener sees a TCP connection that closes: the selection needs `connect(2)`). | DQ2 | 0409 |
| DDD-4 | `GatewayClientMtls::authenticate` and its call are unchanged: it keeps comparing the peer with the selected identity, which DDD-3 has already shown equal to the Route's. That check remains the cryptographic backstop for the peer that actually answers. `HostGatewayClientMtls` and the sim adapters are unchanged. | DQ2 | 0409 |
| DDD-5 | The expected identity is derived once per Route generation and carried with the generation's snapshot beside the frontend, so a frontend is never paired with another Route's identity. A public connection's lease retains one snapshot for the connection's whole life (`application.rs:2293-2306`); a re-evaluation promotes a new snapshot for new connections and does not change what an existing connection sees. The connector holds no Route knowledge: the exchange hands it the expected identity. | DQ2 | 0409 |
| DDD-6 | A new connector error variant, `UpstreamNotRouteService { expected, selected }`, is the only error for this refusal; the exchange maps it to an empty 502 (Q1) and does not flatten it. `NoBackend` stays 503; every other failure keeps its status. | DQ3 | 0409 |
| DDD-7 | ADR-0346 is **amended in place** (it is implemented, so amendment history is appropriate), not superseded: its separate-trust-domain, gateway-SVID and no-fallback clauses stand. `brief.md` states the accepted contract. The `OUT-PIG-GATEWAY-EXACT-PEER` registry row states the accepted contract (the selected backend must also be the Route's Service workload id). | DQ4 | 0346, 0408 |
| DDD-8 | The refusal event: name `gateway.upstream.identity_refused`, level `warn` (the CLI default filter is `info`, `overdrive-cli/src/main.rs:29`), bounded to one per Route generation per 60 s on the injected clock, the first at once. One atomic "last event at" on the generation's snapshot is claimed by one compare-exchange whose own result decides which concurrent refusal emits. No suppressed-count field. | DQ6 | 0410 |
| DDD-9 | Test shapes: connector-level acceptance with the existing doubles; one extension of the existing seeded gateway scenario for ordering independence; the reproduction through `run_server` in the existing gateway conformance boundary; one EDD capture on native metal, scoped to the operator-visible refusal event at default verbosity (the reproduction stays in conformance). No new lane, no Quint. | DQ7 | none |
| DDD-10 | Rejected alternatives recorded in the ADRs: #423's three (watcher, status gate, VIP quarantine), pinning digest, incarnation or allocation, re-resolving per request, authenticate-only (the issue's Direction taken literally), reusing the peer-mismatch error, 503 for a mismatch, an edge-triggered event, an event carrying a suppressed count. | - | 0408-0410 |

## Wave: DESIGN / [REF] Architecture style and C4

Style unchanged: modular monolith, ports-and-adapters. The gateway crate (`overdrive-gateway`) owns the connector; the dataplane crate adapts `GatewayClientMtls`. The change adds a comparison inside an existing component and a parameter to an existing crate-private call. **C4 Context and Container diagrams are unchanged**: the canonical diagrams at `c4-diagrams.md#public-ingress-gateway-canonical-c4` already show the gateway, the dataplane receipt, the mTLS leg and the allocator; no container, component or relationship is added, so no diagram is edited. Enforcement: the existing `dst-lint` scan keeps `overdrive-gateway` free of host I/O; the comparison is pure.

## Wave: DESIGN / [REF] Component decomposition

| Component | Path | Change |
|---|---|---|
| Upstream connector | `crates/overdrive-gateway/src/connector.rs` | EXTEND: compare the expected identity with the selected identity after `selected_backend_identity` and before `authenticate`; one new error variant; `authenticate` and its call unchanged |
| Request exchange | `crates/overdrive-gateway/src/runtime/exchange.rs` | EXTEND: take the expected identity from the lease's snapshot; map the new variant to 502 and record the bounded event instead of the debug `connect_failed` event |
| Application snapshot / generation | `crates/overdrive-gateway/src/application.rs` | EXTEND: derive the expected identity once per generation from the Route and carry it with the snapshot (internal shape is the crafter's); hold the event limiter's one atomic per generation |
| Gateway-client mTLS port and `HostGatewayClientMtls` | `crates/overdrive-gateway/src/ports.rs`, `crates/overdrive-dataplane/src/mtls/gateway_client.rs` | UNCHANGED |
| Frontend resolver, Route, allocator, delete flow, status | unchanged (D6) | UNCHANGED |

## Wave: DESIGN / [REF] Driving ports

Unchanged from DISCUSS: `overdrive serve` (gateway flags), `overdrive deploy`, `overdrive workload delete|restart`, the public HTTPS listener, `GET /v1/gateway/status` (asserted unchanged), and the `serve` log output (the event). The pure-read ports the gate reads (`ServiceFrontendResolve`, `GatewayConnectDataplane::selected_backend_identity`) gain no write method.

## Wave: DESIGN / [REF] Driven ports and adapters

| Port | Adapter | Change |
|---|---|---|
| `GatewayConnectDataplane` (`selected_backend_identity`) | `HostGatewayConnectDataplane`, sim | none |
| `GatewayClientMtls` (`authenticate`) | `HostGatewayClientMtls`, `ScriptedMtls` double, sim | none |
| `Clock` (injected into connector and exchange services) | `SystemClock` / `SimClock` | read for the event interval; no new port |

No new port. The event is emitted through `tracing`, as every gateway event is.

## Wave: DESIGN / [REF] Reuse Analysis

| Existing component | Overlap | Decision | Contract shape · universe · assertion mechanism |
|---|---|---|---|
| `GatewayUpstreamConnector::connect` | prepare-then-dial, receipt, identity, mTLS, cleanup | EXTEND | bounded-change: registers one intent and one ledger slot, both released on every return; universe = that intent, that slot, the connected socket. Asserted by the existing `assert_fail_closed_residue_is_empty` shape (no intent, no receipt, ledger empty, one cleanup, no byte upstream) |
| `check_selected_peer` / `authenticate` | peer SAN equality | REUSE unchanged | pure comparison inside a bounded-change call; neither the value nor the call changes |
| `SpiffeId::for_workload` | derives workload identity from `WorkloadId` | REUSE | pure-function (return-only) |
| `GatewayUpstreamConnectError` | closed error enum | EXTEND (one variant) | pure data |
| `exchange.rs` status mapping and `connect_failed` debug event | maps errors to 503/502 | EXTEND | the exchange's effects are write-to-client and `tracing`; the mapping is a pure match |
| Interval limiter for the event | none in the gateway (grep: no rate limiter) | CREATE NEW (internal, crate-private) | bounded-change: one atomic "last event at" per generation snapshot, claimed by one compare-exchange; universe = that one cell. Justification: no existing alternative bounds a log by rate; the public client controls refusal count (ruling Q2). Asserted under `SimClock` with a 5,000-request burst and with concurrent refusals at one instant (exactly one emits) |
| Quint / conformance driver for `selection_receipt.qnt` | models open, take, read_identity, cleanup | REUSE unchanged | the new comparison follows `read_identity`, adds no state and no ordering |

## Wave: DESIGN / [REF] Technology choices

None new. `tracing` (MIT), `thiserror` (MIT/Apache-2.0), `std::sync::atomic`, the existing injected `Clock`. All already in the workspace.

## Wave: DESIGN / [REF] Interface contracts

Everything here is the contract the crafter builds to. Anything not named is internal. No new `pub` or cross-crate item exists.

### C-1. `GatewayUpstreamConnector::connect` (`pub(crate)`)

`connect` is crate-private, so its parameter list is the crafter's. The contract is who compares, against what, and before what: **the connector** compares **the expected upstream identity the exchange supplies** (the workload identity of the Route's Service) against **the identity it resolves for the selected backend**, **after receipt validation and before the client mTLS handshake**. It returns the authenticated upstream (`GatewayUpstream`) or `GatewayUpstreamConnectError`, as today.

- **Precondition.** The expected identity is the workload identity of the Service the Route that produced the frontend names (DDD-1, DDD-5). The caller never derives it from the dataplane. It is total: a Route always has a Service.
- **Sequence and outcomes** (the order is the contract):
  1. admission, ledger reservation, `open_upstream`, dial, receipt: unchanged outcomes (`Capacity`, `CleanupLedgerFull`, `Prepare`, `ConnectTimeout`, `Connect`, `Receipt`, `ReceiptMismatch`).
  2. receipt `NoBackend` -> `NoBackend`. No identity is resolved, no comparison runs.
  3. receipt `Selected` -> resolve the selected backend's identity; failure -> `SelectedIdentity` (unchanged; no comparison).
  4. **selected identity not equal to expected -> `UpstreamNotRouteService { expected, selected }`**. No handshake begins; no octet is written; cleanup runs exactly as for any failure after the receipt.
  5. equal -> `authenticate` exactly as today (its expected peer is the selected identity, which now equals the Route's); its errors map to `Mtls(..)` unchanged.
- **Postcondition on `Ok`.** The peer certificate's sole SPIFFE URI SAN equals the selected identity, which equalled the expected identity. Equality is exact `SpiffeId` equality: no prefix, no case folding beyond what `SpiffeId` already canonicalises.
- **Edge cases.** Selected identity from a different trust-domain or path shape: unequal, refused. Selected equals expected but the peer presents another workload: `Mtls(PeerSpiffeMismatch { expected, actual })`, unchanged variant, no identity-refused event. Cancellation (the future dropped) at any await: the existing cleanup guard releases intent and slot; the comparison holds no resource. Idempotent: no state is kept between calls.
- **Observable invariant.** No request octet is ever written to an upstream whose authenticated peer is not the expected identity; and when the dataplane selects another workload, not even a handshake octet is.

### C-2. `GatewayUpstreamConnectError::UpstreamNotRouteService` (`pub(crate)` enum, new variant)

Fields: `expected: SpiffeId`, `selected: SpiffeId`. Distinct from `Mtls(PeerSpiffeMismatch)`. `Display` states that the selected backend is not the Route's Service (identities may appear: they are not secret). Mapped by the exchange to an empty `502 Bad Gateway`; it is never converted to `Internal` or to a string.

### C-3. The exchange's use of C-1

The Route match, the frontend and the expected identity of one request all come from the connection lease's snapshot. The lease retains one `Arc` snapshot for the connection's whole life (`application.rs:2293-2306`) and `snapshot()` returns that same value, so the two reads in `one_request` (`exchange.rs:233`, `:242`) cannot differ; the contract only requires that the expected identity is taken from that snapshot and never derived from the dataplane. On `UpstreamNotRouteService` the exchange answers an empty 502 with the same lingering-reject path as other 502s and does not log the debug `gateway.upstream.connect_failed` for this variant.

### C-4. The refusal event (observable contract)

| Property | Value |
|---|---|
| Name / target | `gateway.upstream.identity_refused` / `overdrive::gateway_connector` |
| Level | `WARN` |
| Fields | `route_id` (the Route's `RouteId`, Display), `expected_service` (the Route's `WorkloadId`), `selected_identity` (the selected `SpiffeId`, Display) |
| Never carries | any request header, method, path, query, authority beyond the Route's own id, or body octet; the client address |
| Bound | one atomic "last event at" on the generation's snapshot, the time of the previous event on the injected clock (unset before the first). A refusal reads the clock once; if the cell is unset or at least 60 s old it attempts one compare-exchange from the value it read to now. **That compare-exchange's own result decides who emits:** the refusal that wins records the event; a refusal that loses, or that finds the interval open, records nothing and does not retry. So exactly one of any set of concurrent refusals emits per interval (`rust.md` § "Check-and-act must be atomic"). The first refusal of a generation records at once. The refusal is applied to every request regardless. The cell is shared by every connection holding that snapshot, and a new Route generation starts a new bound; at most one event per live generation per interval. No counter and no suppressed-count field. |
| Not recorded for | `NoBackend`, `SelectedIdentity`, `Mtls(..)`, `Connect`, `Receipt*`, admission or ledger errors |

### C-5. Public response

Unchanged shape: status-only `502 Bad Gateway`, empty body, existing lingering-reject behaviour. No identity appears in the response. `GET /v1/gateway/status` is unchanged and gains no field.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

### State-ownership matrix

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Route promotion (generation, frontend resolved) | `GatewayApplicationOwner` | the Route and frontend were coherent when promoted | Route set, certified key, identity, `ServiceFrontendResolve` | request delivery of a Service's current backend |
| Gateway status | `GatewayStatusReads` (ADR-0227) | redacted gateway/Route admission facts, no reachability | owner state | any upstream failure cause |
| Selection receipt `NoBackend` / `Selected` | dataplane hook, read by the connector | the hook's verdict for one intent | the service map | identity |
| Selected backend identity | dataplane association (ADR-0347) | the workload most recently programmed at that endpoint | `update_service` commits | Route admission, workload lifecycle |
| Upstream peer authentication | `GatewayClientMtls` | the peer chained to the bundle with one SPIFFE SAN equal to the expected identity | peer certificate | NoBackend, Route status |
| Workload lifecycle phase (`Declared`, `Deleting`, `Deleted`) | `WorkloadLifecycle` reconciler | the workload's own teardown progress | intent, observation | the gateway's request delivery |
| Service VIP assignment | `ServiceVipAllocator` (ADR-0049) | a digest has a VIP, freed VIPs are reused | spec digest | which workload may answer a Route |

### Gate G-1 — Route's Service identity gate

- **Existing evidence:** ADR-0346 (peer equals selected), ADR-0242 (503 only for `NoBackend`), ADR-0344/0347 (identity names the workload; association follows the programmed workload). Production path: `run_server` -> `GatewayApplicationOwner` (builds the connector, `application.rs:277`) -> accept loop -> `serve_connection` -> `one_request` -> `connector.connect` (`exchange.rs:243`) -> `authenticate` -> `HostGatewayClientMtls`. G-1 writes no state; it changes only what `connect` returns. The event limiter (C-4) is a separate log bound on the snapshot; it never gates delivery.
- **Owner:** `GatewayUpstreamConnector::connect`, the narrowest owner of "which upstream may carry this request"; the expected value is owned by the Route generation.
- **Promise:** a request is delivered only to an upstream whose identity, as selected by the dataplane and as authenticated on the wire, is the workload identity of the Route's Service.
- **Affected state:** the result of one `connect` (delivery of one request).
- **Failure projection:**
  - selected is another workload: `UpstreamNotRouteService` -> 502, one bounded event;
  - selected identity unavailable or malformed: `SelectedIdentity` -> 502, no event (unchanged);
  - handshake timeout, bad chain, no or malformed SAN, peer differs: `Mtls(..)` -> 502 (unchanged);
  - `NoBackend`: 503 (unchanged), gate not reached;
  - cancelled or disconnected client: the future is dropped; the guard releases intent and slot;
  - duplicate: not applicable, no state.
- **Explicitly unaffected:** Route promotion and status, gateway status, workload lifecycle and its teardown order, the allocator and VIP reuse, `NoBackend` 503, every other Route's delivery, the public TLS leg and the gateway SVID lifecycle.
- **Ordering:** after receipt validation and identity resolution; before the handshake. It consumes no timeout budget of its own (a comparison of two values already in hand); the existing request and connect deadlines bound everything.
- **Counterexamples (why not broader or earlier).** (a) Gating at Route evaluation or on the workload head: a Service redeployed with a changed digest has a `Declared` head and a new VIP while the gateway still dials the old VIP now held by another workload; the head says nothing about who answers the old frontend. (b) Gating on the allocation or spec digest: `workload restart` produces a new allocation of the same workload, the same Route must still be served (D5). (c) Gating only at the handshake: the stranger receives the gateway's ClientHello first and the operator event would depend on the stranger's certificate.
- **Evidence lane:** pure/unit (connector with the existing doubles), seeded `overdrive-sim` (ordering independence), integration through `run_server` (reproduction), native-metal EDD capture (real kernel selection on a recycled VIP).

### Required boundary scenarios (executable obligations)

| # | Scenario | Oracle | Lane |
|---|---|---|---|
| B1 | Gate available: selected equals the Route's Service (first deploy, `workload restart`, same-id redeploy) | request served; the pre-feature path is unchanged | unit + conformance |
| B2 | Gate unavailable: selected identity missing (`BackendIdentityMissing`) | `SelectedIdentity`, 502, no event, no handshake, residue empty | unit |
| B3 | Unrelated states: a refusal leaves the gateway status row unchanged and `NoBackend` still answers 503, with no identity-refused event on those paths; the Route, allocator and delete flow untouched | status codes; status JSON equality before and after; absence of `gateway.upstream.identity_refused` on the `NoBackend` and unchanged-status paths | unit + conformance |
| B4 | Late success: a refused Route that later has its own Service answering again (same-id redeploy on the old VIP) is served on the next request; no verdict is cached between requests. Re-association of the endpoint is discharged by the existing `selection_receipt.qnt` runs and V-2, not re-scripted here | conformance redeploy | conformance |
| B5 | Disconnect/reconnect: a `connect` future dropped after the receipt, at the new comparison's early return, leaves no intent, receipt or ledger slot. Reconnect keeps no state: the next request is a fresh connect | extends the S-PIG-134 residue shape (one case) | unit |
| B6 | Feature disabled: gateway not enabled (`ServerConfig.gateway = None`) activates nothing; and with no mismatch the event is never recorded | boot test, event absent | integration |

Seeded `overdrive-sim` invariant (DQ7, D3): across every seeded ordering of {delete A, VIP release, deploy B on A's VIP and port, redeploy A with a new digest, Route re-evaluate}, **safety:** the receiving-workload counter of any workload other than the Route's Service never increments for that Route's hostname; **liveness:** a request after the Service answers on its own current frontend is served. Seed printed on failure. The safety and liveness clauses extend the existing invariant `GatewayApplicationGenerationLifecycleIsSafe` (no new invariant) in `crates/overdrive-sim/src/invariants/gateway_application.rs`. That scenario today models Route generations and the connect probe, not workloads, so DISTILL adds the workload and VIP rows it needs (open question 1). **DELIVER obligation:** the seeded planner draws both lifecycle rows, in the same DELIVER step that makes the gate GREEN, because drawing them earlier turns the existing 64-seed replays red on the unfixed gateway; the seeded replays go green with the fix. Until that step, the four hand-written orderings in `crates/overdrive-sim/tests/acceptance/dst_gateway_route_service_gate.rs` are the RED witness for the safety clause.

## Wave: DESIGN / [REF] Formal protocol model

**Not applicable.** The gate is a stateless per-request equality over two values read at connect time; it creates no state shared between owners and establishes no ordering (teardown ordering is explicitly irrelevant, D3), and the 60-second event bound is a log limiter, not a protocol. The existing `specs/quint/public-ingress-gateway/selection_receipt.qnt` models `open, take, read_identity, cleanup`; the new comparison follows `read_identity`, adds no variable and no action, so the model and its conformance driver are unchanged. The safety property this feature adds, "no request octet reaches a workload other than the Route's Service", is **not** modelled in Quint and gets no ghost variable. It is discharged by two named artifacts: the seeded `overdrive-sim` invariant `GatewayApplicationGenerationLifecycleIsSafe` (safety clause above), which checks it across every seeded ordering of teardown, VIP reuse and re-evaluation, and boundary scenario B4 together with the conformance reproduction, which checks it through `run_server` against the receiving workload's own inbound byte counter. **No quint-modeler dispatch needed.**

## Wave: DESIGN / [REF] Kernel claims

None new. The design relies on connect-time selection by the gateway's own `cgroup/connect4` program, cited by ADR-0242 as `kernel/bpf/cgroup.c:1664-1665 @ v7.0` and unchanged here. The refusal runs entirely in userspace after the receipt.

## Wave: DESIGN / [REF] Security view (appliance threat model)

Attacker: an unauthenticated public client; failure: Overdrive's own stale frontend. What the client controls: request rate and the Host/path (the Route match is unchanged). Reachable consequences: (a) another workload answering a hostname (closed by G-1); (b) log flooding (closed by the 60 s bound); (c) connection churn toward the other workload's address: each refused request still opens one TCP connection to the selected backend. That is bounded by the existing connect admission budget and ledger, and is strictly less than today, when the other workload receives the whole request. The selected workload's leg-C accepts the connection and ends it at EOF before the handshake completes; the owner-opened guest relay dial, which is what counts against the per-allocation flow quota, is made only after a successful server handshake (`crates/overdrive-dataplane/src/mtls/inbound.rs:55-68`), so a refused request takes no quota slot. Residual (intended, D5): the pin binds a hostname to a workload id, so whoever re-registers that id after a delete receives its traffic and is authenticated; ADR-0408 states it and names #81 and #269. Secrets: the event carries SPIFFE ids and a Route id only. Cleanup: the existing guard closes the socket and completes the ledger record. Foreign software on the node and root compromise are out of scope (CLAUDE.md).

## Wave: DESIGN / [REF] Cost budgets

- **Hot path per request:** one `SpiffeId` equality on a path that already does a `connect(2)`, a BPF hook, a receipt read and an mTLS handshake. Zero extra store reads, zero extra syscalls, zero extra round trips, zero per-request allocation (the expected identity is derived once per Route generation and borrowed). Satisfies the DISCUSS guardrail.
- **Refusal path (refusals only; nothing on the success path):** cheaper than today's 502 (no handshake). The limiter adds, per refusal, one read of the injected clock and at most one compare-exchange on the generation's snapshot; the event itself at most once per 60 s per live Route generation. A refusal that finds the interval open does one load and no write.
- **Validation budget:** approximately 3 new connector acceptance tests (the existing `host_pure` doubles) including one for the limiter's concurrent-refusal case, 1 extension of the seeded gateway invariant, 1 conformance scenario set in the existing gateway end-to-end boundary (recycled VIP, new VIP, restart, same-id redeploy), and the EDD capture of proposal P2 below. No new lane, feature, xtask command, Quint check or benchmark. No competing-mechanism choice here was made on performance grounds, so no benchmark spike is requested.
- **EDD capture scope (decided, ruling 4).** The EDD capture is narrowed to the operator-visible event as `overdrive serve` prints it at its default verbosity (the `info` filter in `overdrive-cli/src/main.rs:29`). Conformance already reproduces the recycled-VIP and new-VIP cases through `run_server` against the receiving workload's byte counter, so the reproduction is not repeated as an EDD capture. Cost: one native-metal capture (exclusive host admission). Rejected: the full reproduction as an EDD capture (duplicates conformance, costs more host time); no capture (leaves the default-verbosity claim of US-GUIP-2 unobserved).

## Wave: DESIGN / [REF] Validation items

| # | Item | Class | Status |
|---|---|---|---|
| V-1 | Reproduction: deploy A + Route, delete A, deploy B on A's freed VIP and port, request A's hostname: B answers on an unfixed gateway (the premise; DISTILL's first RED) | premise check, now code-traced (see the premise table); not contract-shaping: its falsification would make the feature moot but would change no contract DISTILL pins | **Spike S-1 skipped by the user** (2026-12-25): the premise is code-traced and DISTILL's first RED against the unfixed gateway runs the same reproduction, so a separate probe adds no evidence DISTILL will not produce. DISTILL's first RED is the premise check |
| V-2 | `selected_backend_identity` returns the recycled workload's identity on a recycled endpoint | not contract-shaping: discharged by ADR-0347 and the `selection_receipt.qnt` re-association runs; if it were stale, the handshake backstop still refuses | covered by those runs |

A first-draft validation item about the refused connection's leg-C residue and flow quota is removed: the quota is counted at the owner-opened relay dial, which happens only after a successful server handshake (`mtls/inbound.rs:55-68`), and a refused request never starts one.

**Spike S-1 (skipped by the user, 2026-12-25; not run).** The hypothesis, prediction and falsification below are the script DISTILL's first RED follows against the unfixed gateway. Hypothesis: on the unfixed gateway, with the gateway enabled, the sequence deploy `pay-api` (TCP 8443) + Route `pay.example.test`, `workload delete pay-api`, deploy `docs-site` (TCP 8443) returns `docs-site`'s response for `pay.example.test`. Prediction: `docs-site` is allocated `pay-api`'s old VIP; the request returns 200 with `docs-site` content; the gateway logs no error; `docs-site` records the request. Falsification: a 502/503, or a different VIP for `docs-site`, or the Route being refused at resolution. Also run the second variant: redeploy `pay-api` with a changed spec while `docs-site` holds the old VIP, expecting `docs-site` content (or 503 if its backend is gone). Run through `run_server`/`serve` on the metal host (ordinary `metal run` of a throwaway probe under `spike-scratch/`, `spike.md`); record `uname -r` (7.0 required) and paste output.

## Wave: DESIGN / [REF] Scope limitations and tracking

| # | Limitation | Pinned where | Tracking |
|---|---|---|---|
| L1 | A Service whose VIP changed stays refused/503 until the Route set changes | ADR-0408 consequences | #425 (existing, created on the Q3 ruling) |
| L5 (decided **not** a limitation, ruling 3) | The 60 s event interval is a constant without a knob | ADR-0410 | none: a property of the mechanism, not something the feature withholds |

No issue is created by this run. L2-L4 from DISCUSS are unchanged.

## Wave: DESIGN / [REF] Open questions for DISTILL

1. Where the seeded invariant's dataplane double learns a recycled identity: extend the existing gateway sim rig or add a minimal `SimGatewayConnectDataplane` re-association script (rig owner decides; no new production surface).
2. Whether the recycled-VIP and new-VIP scenarios are one `tests/conformance` fixture with two arms (preferred: one composition) and which guest group places it (`cgroup-default`; native-launcher is not allowed for product tests).
3. Registry and docs: `OUT-PIG-GATEWAY-EXACT-PEER`, the workload-deletion known-gap row (`workload-deletion/feature-delta.md:603`) and `website/content/docs/how-to/delete-a-workload.mdx` move at finalize, after approval.
4. The conformance oracle for "no octet reaches the other workload" is the other workload's inbound byte counter, not the gateway's own record.

## Wave: DESIGN / [REF] Handoff

To DISTILL (acceptance-designer): interface contract C-1..C-5, gate G-1 and scenarios B1-B6, the seeded invariant, the reproduction (DISTILL's first RED against the unfixed gateway, which is the premise check; S-1 was skipped by the user). To platform-architect: no external integration is added; no contract-test annotation. Architecture enforcement: no new module boundary; `dst-lint` already scans `overdrive-gateway`. The four-reviewer round ran once; this revision answers it. The user approved the design on 2026-12-25.

## Wave: DESIGN / [REF] Association retires with its id (proposed)

> Status: **Proposed.** The user ruled on Decisions A to E on 2026-12-26 (recorded below); Decision F is proposed and not ruled on. The section and its ADRs stay Proposed until the design review completes; nothing here is carried into DISTILL or dispatched to DELIVER before then. ADRs: [ADR-0421](../../product/architecture/adr-0421-a-backend-ids-identity-association-retires-with-the-id.md) (Proposed; Decisions A and D) and [ADR-0422](../../product/architecture/adr-0422-service-backends-rows-are-re-derived-from-observed-allocations-at-boot.md) (Proposed; Decision F; numbered 0422 because origin/main carries ADRs up to at least 0421). Every trace is a code reading; nothing was built, run or executed. Citations marked † were read by the architect at the cited line; the restart-window trace was read in full by the architect. `vendors/linux` is not checked out in the authoring worktree, so this section makes no kernel claim.

### Race evidence (code reading, cited)

The connector reads the selected backend's identity after the connect from an association that outlives its id; the identity is not bound to the selection.

| # | Claim | Evidence |
|---|---|---|
| R1 | The connect and receipt come first, the identity read follows, the comparison and handshake follow the read | `crates/overdrive-gateway/src/connector.rs:59` (`dial`), `:60-63` (`selected_backend_identity(selected.backend_id)`), `:65` (comparison), `:74-77` (`authenticate`) † |
| R2 | The hook selects at the start of `connect(2)`; the receipt carries only `(outcome, backend_id)` | `crates/overdrive-bpf/src/programs/cgroup_connect4_gateway.rs:57-99`; `crates/overdrive-bpf/src/maps/gateway_connect.rs:43-51` |
| R3 | A `BackendId` names an endpoint; the memo is keyed by `(ip, port, proto)`, the counter is monotone and an id is never reissued | `crates/overdrive-dataplane/src/allocators/backend_id.rs:58-70`, `:84-86` (`release` drops the memo entry only) † |
| R4 | A different workload at a memoised endpoint keeps the id and the association is overwritten at publication | `crates/overdrive-dataplane/src/lib.rs:1417-1429`, `:1700-1708` †; ADR-0347 |
| R5 | The read returns the association at call time and waits for an in-flight commit | `crates/overdrive-dataplane/src/gateway_connect.rs:448-461` † |
| R6 | An id that leaves every generation keeps its association for the process lifetime, and its memo is released only when the post-commit `BACKEND_MAP` sweep removed the id. A late read of the departed id returns the old workload | `lib.rs:1722`, `:1758-1759`, `:1763-1802` †; `gateway_connect.rs:38-47` † |
| R7 | The retention has no consumer beyond the connector's own late read: the only stated reason is "historical Applied identities stay readable for old receipts" (`lib.rs:1722`) and the equivalence test that pins it (`tests/integration/gateway_connect_dataplane_equivalence.rs:226-236` †). ADR-0233 and ADR-0241 reject reconstructing the identity from current rows and keep one association per id so a receipt resolves the generation the socket met; neither says an association must outlive its id. The unbounded growth of `backend_identities` (one entry per id ever minted) is a consequence, not a goal | `adr-0233` Alternatives; `adr-0241` Decision |
| R8 | The handshake's exact-peer check still refuses a stranger, so no HTTP octet leaves; the gateway's ClientHello is sent first, which DDD-3 says does not happen | `connector.rs:71-77` †; DDD-3 |

### Production reachability (M-2: guest address, VMM exit, row change, re-programming)

Question: can a guest of workload B answer at endpoint E while the dataplane programs E as workload A, or the reverse?

| # | Step in production order | Evidence |
|---|---|---|
| P1 | The guest address is a per-allocation lease from `GuestAddressPool`, handed out **next-fit**: the cursor advances past each grant, so a freed address is granted again only after the cursor wraps the /16 or the pool is rebuilt empty at `serve` restart | `crates/overdrive-control-plane/src/guest_network.rs:641`, `:670`, `:685-703` † |
| P2 | The one release site releases the lease only when the allocation's cgroup scope is observed absent; a present scope retires the lease and holds the address | `crates/overdrive-control-plane/src/action_shim/mod.rs:1496-1526` † |
| P3 | The scope is removed only when the VMM is reaped; a killed-but-unreaped VMM keeps its scope and so its address | `crates/overdrive-worker/src/vm_driver.rs:1800-1801` †; ADR-0348 |
| P4 | After release the allocation's `Terminated` row is written; `ServiceLifecycle` then rewrites the `service_backends` row; `ServiceMapHydrator` then dispatches `update_service`, which removes E | `action_shim/mod.rs:3440-3470`; `crates/overdrive-reconcilers/src/service_lifecycle.rs:1138-1190`; `service_map_hydrator.rs:371-432`; `crates/overdrive-dataplane/src/lib.rs:2016-2057` † |
| P5 | A workload's deletion does not complete, and its VIP is not freed, until the dataplane purge landed: the `service_backends` row has no backends and nothing is programmed for the frontend. So a frontend never carries a second workload without an empty generation between | `crates/overdrive-reconcilers/src/workload_lifecycle.rs:746-779` † |
| P6 | One endpoint under two VIPs is refused before any mutation; the check compares the VIP address only, so one endpoint may sit in several frontends of the same VIP, which are one workload | `lib.rs:1396` † |
| P7 | A serve restart empties the guest pool, the allocator memo and every association together (the maps are not pinned, SR-2); persisted `service_backends` rows are programmed again by the hydrator, and `ServiceLifecycle` is not ordered before the hydrator at boot | `specs/quint/public-ingress-gateway/README.md` (SR-2); spec run `serve_restart_replacement`; `crates/overdrive-control-plane/src/vm_reclamation_boot.rs:215-229` |

Conclusions, each from the rows above:

1. **A guest of A cannot answer at E after the dataplane programs E as B** (P2, P3: the address is released only after the VMM is gone, and release precedes the row change that precedes re-programming).
2. **Within one `serve` lifetime a guest of B cannot be handed E while the dataplane still programs E as A**, unless the next-fit cursor lands on E inside the interval between the release and the `update_service` that removes E (P1, P4). That needs a pool wrap, 65 000 launches long, to end exactly in that window. It is a state the allocator's policy, not a guarantee, excludes.
3. **A live `BackendId` is never re-associated to a different workload on the production path**: the only places a second workload could meet a memoised endpoint are another VIP (refused, P6) and the same frontend after its VIP was recycled (an empty generation lies between, P5). The empty generation removes the id from every generation, and R6's late memo release is the only thing that keeps the memo alive across it. When the memo is released with the id (this section's decision), the next holder of E gets a fresh id.
4. **After a serve restart, the dataplane can program E as A from a stale persisted row while the guest at E is B** (P7, P1: the pool restarts at the lowest addresses). Neither association retirement nor any stamp closes it: the dataplane's belief is stale and no change of its own state is observed. The restart-window trace below walks the boot order and shows the exposure is reachable on the production path; Decision F proposes the closure.

V-3 (the production-order trace) is done and is not an open item.

### User rulings of 2026-12-26 (recorded; the section and ADR-0421 stay Proposed until the design review completes)

- **Decision A: option 1** (retire the association with its id, in the same commit that removes the id from every committed generation). Rejected alternatives live in ADR-0421 only.
- **Decision B and Decision C: not applicable** (they existed only for the epoch-fence option, which was not chosen).
- **Decision D: approved.**
- **Decision E: 38 Quint checks** (the user deferred to the recommendation).
- **Decision F: "do the boot-ordering trace now, inside this feature."** The trace is the next subsection; the resulting decision is proposed below and is not ruled on.

### Restart-window trace (Decision F)

Question: after an `overdrive serve` restart with a public Route declared and Services persisted, can a new workload's guest hold an address that the dataplane programs as a backend of a different Service, and can the gateway dial it before that row is corrected? Every citation was read at the cited line by the architect; nothing was run. `vendors/linux` is not checked out: no kernel claim is made, and the claim that the gateway's connect reaches the guest that holds a guest address comes from the accepted DESIGN's premise and is unverified here.

| # | Step in boot order | Evidence |
|---|---|---|
| T1 | The VIP allocator and the listener facts are bulk-loaded from intent before `AppState` exists; the guest pool is built empty with its next-fit cursor at the first usable offset | `crates/overdrive-control-plane/src/lib.rs:4441`, `:4451`, `:4626-4630`; `guest_network.rs:567-570` |
| T2 | `vm_reclamation_boot::converge` runs first among the host steps: it closes every `Pending` row of this node `Terminated`, then plans from the rows, the host scopes, run directories and clones, and the supervision set, which is `Observed(empty)` at a fresh boot, so every non-terminal VM allocation with host residue is reclaimed (scope killed, terminal row written, evaluations submitted) before the loop dispatches anything | `lib.rs:4860`; `vm_reclamation_boot.rs:85`, `:103-130`, `:240-254`; `vm_reclamation.rs:155-196`; `action_shim/reclamation.rs:11-16` |
| T3 | A scope that stays busy keeps its guest address: the row's address is reserved as a `Retiring` lease, so no launch is granted it | `vm_reclamation_boot.rs:157-161`, `:217-229`; `guest_network.rs:740-769` |
| T4 | No boot step rewrites a `service_backends` row. The rows are persisted in the redb table `observation_service_backends`; the boot reads them (resolve index, DNS responder) and never writes them | `observation_backend.rs:133-134`, `:381-396`; `lib.rs:4690-4723`, `:5026` (reads); no `WriteServiceBackendRow` or `service_backends` write in `lib.rs`, `vm_reclamation_boot.rs` or `action_shim/reclamation.rs` |
| T5 | The convergence loop is built `Unstarted` inside `boot_server` and started by the caller after it returns; the gateway's `builder.start` runs inside `boot_server`, and its gate promotes and binds 443 only with a usable gateway identity, whose lifecycle submits its evaluation to the runtime the loop drains | `lib.rs:5153-5163`, `:5385-5406`; `gateway/src/application.rs:1611-1635`, `:1740-1745`, `:1776-1777` |
| T6 | Once started, the loop runs the boot resync pass on its first iteration and admits up to 8 evaluations concurrently from the broker; nothing orders `ServiceLifecycle` before `ServiceMapHydrator` or either before `WorkloadLifecycle`. The interest router has queued the `alloc_status` evaluations before the start | `convergence_scheduler.rs:51-52`, `:100-101`, `:135-140`, `:174-203`; `lib.rs:5181-5210` |
| T7 | The hydrator manages every `service_backends` row that has a listener fact, takes the row's backends verbatim as desired, drops backends in `10.99.0.0/16`, and dispatches `DataplaneUpdateService` when the programmed fingerprint differs (empty after a restart). The guest prefix is `100.95.0.0/16`, so guest backends are programmed. It consults no allocation row | `service_map_hydrator.rs:107-134`, `:287-297`, `:339-356`, `:381-410`, `:461-479`; `veth_provisioner.rs:249`; `guest_transport/mod.rs:594` |
| T8 | `ServiceLifecycle` derives the row from the allocation rows and writes it only when it differs from the observed row; the hand-off to the hydrator is enqueued with that write | `service_lifecycle.rs:1137-1176`, `:1153-1159`, `:1185-1188` |
| T9 | The only production grant of a guest address is the pool's `assign`, reached from the action shim's start path, so only inside the loop; the next-fit cursor starts at the first usable offset, so grants repeat the pre-restart addresses in whatever order the launches are admitted | `action_shim/mod.rs:1374`, `:1424`; `guest_network.rs:592-683`, `:685-704` |

Conclusions:

1. **No VM from before the restart answers in the loop.** T2 and T3: each is killed and its row ended before the loop starts, or its address is reserved.
2. **The exposure is reachable on the production path.** `overdrive serve` restarts (crash, upgrade, reboot) with two VM Services A and B that were launched A at `e_a`, B at `e_b`, and a Route to A's Service. After the restart the pool is empty with the cursor at the lowest offset (T1, T9) and the launches are admitted in an order no code fixes (T6); if B's relaunch is granted `e_a`, B's guest holds `e_a`. A's persisted row still names `e_a` (T4); the hydrator's first evaluation programs it as A's backend (T7); the hook selects `e_a` for the Route, the dataplane's association names A, the connector's comparison passes, and the gateway's ClientHello reaches B's guest; the exact-peer handshake refuses it and no HTTP octet is sent. The window ends when `ServiceLifecycle`'s first evaluation of A's workload writes the row and the hydrator dispatches the removal (T8); it is not ordered ahead of B's launch (T6), and it extends by the hydrator's backoff when `update_service` fails, or by the 30 s resync period when either reconciler's hydration fails. The numeric bound is not measured; in the common case the row rewrite (milliseconds) precedes B's guest answering (a VM boot), and the design does not rely on that.
3. **The same stale rows feed the mesh path.** The resolve index List-seeds from the same `service_backends` rows (`lib.rs:4690-4723`), so a dial by name can also reach a stranger at the stale address; the peer pinning refuses it. Not traced further; the closure below is at the row, so it covers both consumers.
4. **Inside one serve lifetime the stranger is not reachable** except through a pool wrap (conclusion 2 of the production-reachability list above); the restart is the production path that produces the exposure.

The boot trace is done; no open item remains for it.

### Decisions for the user (numbered; PROPOSE mode)

Decisions A to E are ruled (see above); Decision D's text is kept because the statements it names are the implementation scope.

**Decision D: accepted statements this design reverses (approved 2026-12-26).** Reversed: (i) `lib.rs:1722` and `:1758-1759` ("historical Applied identities stay readable for old receipts", "Applied identities are never removed"); (ii) `gateway_connect.rs:38-47` ("An `Applied` association is never removed for the process lifetime"); (iii) `Dataplane::update_service` documentation, `crates/overdrive-core/src/traits/dataplane.rs:174-180`, gains the retirement edge case; (iv) the equivalence test step "an old receipt's identity stays readable after the Service empties", `tests/integration/gateway_connect_dataplane_equivalence.rs:226-236`; (v) S-PIG-72, `tests/integration/public_ingress_gateway_hook.rs:320-405`, which asserts no read of a selected id is ever an error: its racing update replaces the backend each round, so a read of the departed prior id is `BackendIdentityMissing` by design; the test's claim narrows to the id the racing update publishes. Not reversed: `public_ingress_gateway_hook.rs:261-273` (a restart already yields `BackendIdentityMissing`); ADR-0347's re-association of a live id and its consequence bullet; `ports.rs:102-107` gains one sentence.
**Decision E: Quint budget (ruled 2026-12-26: 38 checks).** Recorded evidence (`specs/quint/public-ingress-gateway/evidence/summary.md`, run on kernel 7.0.0-48): 39 checks, `receipt-safety-tlc` 1025.5 s (non-CI, `timeout_secs = 2400`); the `checks.toml` header says about 1400 s for it, which the recorded run contradicts and the modeler corrects. The count is 38 (4 TLC safety + 9 TLC hazards + 25 runs: minus the two `*_during_connect_is_refused` runs, the `noFence` hazard and the fence state; plus the departure run and the `keepDeparted` hazard). The fence variables leave the state space, so the exhaustive check is expected to fall to the pre-fence figure; the modeler reports the measured number, no estimate is recorded here. Decision F adds a separate subsystem with 6 checks (its own budget line, below).

**Decision F: re-derive every `service_backends` row from the observed allocations at boot, before the convergence loop starts (proposed; ADR-0422, Proposed).**

- *Context.* `service_backends` rows are persisted observation: `ServiceLifecycle` derives them from the allocation rows, `ServiceMapHydrator` copies them into the dataplane, and the resolve index lists them. After a serve restart the dataplane and the guest address pool are empty while the rows are the previous process's (T1, T4). Boot reclamation ends every VM allocation of the previous process (T2) but writes no row.
- *Problem.* An operator who restarts `serve` with two VM Services sees, until each Service's first row rewrite lands, the dataplane programming an address from the previous process's rows. Pool grants repeat the same low addresses in an order the loop does not fix (T6, T9), so a relaunch of Service B can hold the address A's row names; a Route to A then sends its ClientHello to B's guest (conclusion 2 of the trace). The exact-peer handshake refuses it and no HTTP octet is sent, so what leaves is the gateway's first flight to a stranger, not request data; it contradicts the claim the user ruled on (DDD-3: no octet to a workload the dataplane did not hold programmed as the Route's Service). The code gives the window no bound (T6, conclusion 2).
- *Options.*
  1. **Accept; state it in DDD-3 as outside the property.** Cost: none. The exposure stays reachable after every restart that swaps addresses, and DDD-3 says so. Not recommended: the closure is small and removes the condition rather than describing it.
  2. **Boot-epoch re-derivation of the rows (recommended).** One boot step, after boot reclamation and before the loop starts, hydrates each `ServiceLifecycle` target through the reconciler's own `managed_targets` and `hydrate_actual`, computes the rows with the one pure derivation the reconciler already uses, and writes the rows that differ through the existing row-write executor. After it, no row names a backend the allocation rows do not derive, before the hydrator can program anything and before the pool can grant an address. Owner: the boot composition sequences it; the derivation stays `ServiceLifecycle`'s. Cost: one pass over the managed targets at boot (one hydration and at most one write per Service, once per boot), zero in steady state; one new public planner function in `overdrive-reconcilers`, one boot module and one typed boot-refusal variant in the control plane; six Quint checks; two acceptance tests. It reuses the boot-reclamation precedent (`vm_reclamation_boot::converge`: one observation function, one pure diff, one executor). It covers both consumers of the rows (hydrator and resolve index) because the fix is at the stale fact, not at a consumer.
  3. **Order the loop: the hydrator's first evaluation after `ServiceLifecycle`'s first pass.** Cost: a scheduler ordering between two reconcilers and a completion record for the first pass, a state-meaning change to the wakeup model (the hydrator has no interests and is woken by the resync pass and by `ServiceLifecycle`'s hand-off, which is emitted only when a row changes, so an unchanged row would wait for the next 30 s pass); a failed `ServiceLifecycle` hydration would stall programming; the resolve index still reads the stale rows. Rejected.
  4. **The pool refuses an address a persisted backend row names.** Cost: a new cross-owner rule between the guest pool and the observation rows, addresses held until a row rewrite releases them (a new release event from a row change), exhaustion of a small prefix by stale rows; the resolve index still reads the stale rows. Rejected.
  5. **The hydrator programs only backends whose allocation row is non-terminal.** Cost: a second derivation of the set `ServiceLifecycle` derives (two copies that can drift), a changed steady-state programming semantic, the resolve index unprotected; no new port (the allocation rows are readable through the hydration context). Rejected.
  6. **Stamp each row with a boot epoch; the hydrator and the resolve index refuse rows of an earlier epoch.** Cost: a versioned-envelope bump of `ServiceBackendRow` (ADR-0048 procedure, a new fixture), a writer rule that rewrites on epoch change, a filter in each consumer, and a boot counter to persist. Rejected: larger than option 2 for the same property.
- *Recommendation.* Option 2. It is the only option that makes the stale row unrepresentable before any consumer reads it, it changes neither a state meaning nor the order of two reconcilers, and it follows the pattern boot reclamation already uses. If you choose option 1, the DDD-3 sentence and the Security view carry the residual, and Gate G-3, C-8 and the Quint subsystem are dropped. No scope-limitation issue is proposed: the property is the correctness of a derived row at boot, not a capability the feature withholds; the busy-scope case keeps its address reserved (T3).

### Components and reuse

| Component | Path | Change |
|---|---|---|
| Service-row derivation (Decision F) | `crates/overdrive-reconcilers/src/service_lifecycle.rs` (`service_backend_row_actions`) | EXTEND: the existing pure derivation is exposed as the planner `plan_service_backend_rows` (C-8) and the in-loop reconcile calls it; one derivation, two callers |
| Boot row re-derivation (Decision F) | `crates/overdrive-control-plane/src/service_backends_boot.rs` (new module, beside `vm_reclamation_boot.rs`), `lib.rs` (`boot_server`, one call after `vm_reclamation_boot::converge`) | NEW: no existing alternative; boot reclamation writes no row (T4) and the loop is the only other writer. Executor: the existing `action_shim::write_service_backend_row::dispatch` |
| Dataplane association and commit guard | `crates/overdrive-dataplane/src/lib.rs` (`apply_service`, `withdraw_service`, `settle_cleanup`, `BackendIdentityState`) | EXTEND: retirement of departed ids and release of their memo inside the commit section, after the identity publication and the tracker update; the departing set is the key's prior generation minus the ids any committed generation of any frontend names |
| Gateway connect dataplane | `crates/overdrive-dataplane/src/gateway_connect.rs` | EXTEND: type doc; the read is unchanged |
| Sim adapters | `crates/overdrive-sim/src/adapters/gateway.rs:1363` and the sim dataplane association | EXTEND: retire at departure so Host and Sim agree |
| Quint models and conformance driver | `specs/quint/public-ingress-gateway/selection_receipt.qnt`, `crates/overdrive-dataplane/src/quint_selection_receipt.rs`; new subsystem `specs/quint/service-backends-boot/` | EXTEND the first (below); NEW the second (model only, Formal protocol model) |
| Port, connector, intent, BPF programs, maps, receipt layout, hydrator, pool, dataplane steady state | `overdrive-gateway`, `overdrive-bpf`, `ServiceMapHydrator`, `GuestAddressPool` | UNCHANGED |

Reuse analysis (Decision A): no existing mechanism removes an association; the commit section already computes the live id set (`lib.rs:1767-1768`) and the memo release (`:1796-1801`) that retirement moves into the commit. Contract shape: bounded-change. Universe: `backend_identities` entries and allocator memo entries of the ids departing in one commit; every other id, the maps and the in-flight reads are untouched. The read stays a pure read and the driving port gains no write method. Assertion mechanism: the dataplane equivalence test (Host and Sim) plus the Quint runs and the seeded invariant below.

### Interface contract

#### C-6. Retirement of an association (observable contract; no signature change)

- **Where it is stated.** `GatewayConnectDataplane::selected_backend_identity` (`ports.rs:102-111`) and `Dataplane::update_service` (`traits/dataplane.rs:174-180`) gain these clauses; no signature, type or variant is added.
- **Postcondition of a committed `update_service` for a frontend.** For every `BackendId` the frontend's prior generation named and no committed generation of any frontend names after the update (an empty set included): `selected_backend_identity(id)` returns `BackendIdentityMissing { backend_id: id }`, and the endpoint's next programming is given a `BackendId` never issued before. An id some other frontend still names keeps its association.
- **Unchanged.** A same-workload replacement at a memoised endpoint changes no id and no association; a weight or health update, an added endpoint and another Service's commit retire nothing; a re-association of a live id (ADR-0347) behaves as today.
- **Failure and ordering.** Retirement runs in the section that publishes, after the outer swap and the identity publication, under the write guard, so a read waits for it exactly as it waits for a commit today (ADR-0233). A pre-commit failure retires nothing (the undo log is unchanged). `withdraw_service` retires after every outer-slot delete succeeded, in the same section as the tracker removal (`lib.rs:1740-1745`); a mid-loop delete failure retires nothing and the hydrator's retry completes it. The post-commit `BACKEND_MAP` and reverse-NAT sweeps stay best-effort and independent of retirement: a deferred sweep leaves an orphan map entry under an id no generation names and cannot make an association readable.
- **Observable invariant.** A `Selected` receipt's id is readable only while some committed generation names it; once none does it is `BackendIdentityMissing` for the process lifetime, so a read of a departed id never returns a workload.

#### C-7. Unchanged

`GatewayConnectIntent`, `GatewaySelectionReceipt`, the BPF receipt layout, `open_upstream`, `take_receipt`, `cleanup`, `authenticate`, `UpstreamNotRouteService`, C-1..C-5 of the accepted DESIGN. The connector surfaces `BackendIdentityMissing` through the existing `SelectedIdentity` arm: 502, no handshake, no `gateway.upstream.identity_refused` event (B2 of G-1), debug `gateway.upstream.connect_failed` carrying the error text. That debug line is the operator-visible record; `gateway.upstream.receipt.validated` is not emitted for a failed read.

#### C-8. Boot re-derivation of the `service_backends` rows (Decision F; proposed)

- **The planner (`overdrive-reconcilers`, public).** `pub fn plan_service_backend_rows(actual: &ServiceLifecycleState, tick: &TickContext) -> Vec<Action>` returns exactly the `Action::WriteServiceBackendRow` actions the reconciler's row projection emits for one workload target (none when every observed row already equals the derivation, none when the workload has no service dataplane identity). Pure: no `.await`, no clock, no store. `ServiceLifecycle::reconcile` calls it and adds the hydrator hand-off (`Action::EnqueueEvaluation`) per written row; the derivation exists once. Preconditions: `actual` was hydrated by `ServiceLifecycle::hydrate_actual`. Edge cases: a workload with no allocation rows yields rows with empty backends where an observed row names backends; a workload with no declared Service yields nothing; a second call over the post-write observation yields nothing (idempotent).
- **The boot step (`overdrive-control-plane`, public, beside `vm_reclamation_boot`).** `pub async fn service_backends_boot::converge(state: &AppState) -> Result<(), service_backends_boot::ConvergeError>`. Runs once in `boot_server` immediately after `vm_reclamation_boot::converge` returns `Ok` and before the stale sweep, the shared owner, the gateway start and the convergence loop. It builds the per-tick hydration context the loop uses (`build_hydration_context`), enumerates `ServiceLifecycle::managed_targets`, hydrates each target through `ServiceLifecycle::hydrate_actual`, calls `plan_service_backend_rows` with a `TickContext` taken from the same snapshot constructor the loop uses, and executes each returned `WriteServiceBackendRow` through `action_shim::write_service_backend_row::dispatch`. It evaluates no other reconciler, persists no View and dispatches no other action.
- **Postcondition on `Ok`.** For every managed target of `ServiceLifecycle`, the stored `service_backends` rows of the workload's services equal the planner's derivation from the allocation rows observed after boot reclamation; no row of a previous process names a backend those rows do not derive. A row the planner leaves unchanged is not rewritten. A row that was written has a `LogicalTimestamp` that dominates the prior row, so a later in-loop write dominates it in turn.
- **Failure.** A read failure in `managed_targets` or `hydrate_actual`, or a write failure, ends the step with a typed `ConvergeError` (read, hydrate, write); `boot_server` refuses the boot: `health.startup.refused` with reason `service_backends.boot`, the failed boot owners shut down as the reclamation refusal does, and `ControlPlaneError` gains a dedicated variant with `#[from]` for the error (never `internal(...)`). A partial boot leaves only rewritten rows, which are correct under the same derivation; the next boot repeats the step (idempotent).
- **Ordering and no new timeout.** After reclamation (the allocation rows it ended are terminal, rows `Pending` are closed) and after the VIP-allocator and listener-fact bulk loads (T1); before any `DataplaneUpdateService`, any `GuestAddressPool::assign` and the gateway start. No deadline is added.
- **Unchanged.** `ServiceMapHydrator`, `GuestAddressPool`, the dataplane, the gateway, the resolve index, the reconciler wakeup model, `ServiceBackendRow` layout and its envelope.

### Lifecycle Gate Ownership: addition

State-ownership row to add to the matrix:

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Selected backend identity | `EbpfDataplane` (association and commit guard, ADR-0233, ADR-0347) | the workload programmed at the id's endpoint in a committed generation that still names the id; none once no generation names it | the committed generations, the identity publication, the retirement in the same commit section | Route promotion and status, `NoBackend` (503, no read), the commit itself, orphan GC and reverse-NAT cleanup, weight and health updates, every other intent |

#### Gate G-2: association-retirement gate

- **Existing evidence.** ADR-0233, ADR-0347; production path: `run_server` → gateway application owner → `one_request` → `connector.connect` → `selected_backend_identity` (`connector.rs:60-63`) → `EbpfDataplane` (`gateway_connect.rs:448`); writers: `ServiceMapHydrator` → `Action::DataplaneUpdateService` → `update_service` → `apply_service` (`lib.rs:1668`) / `withdraw_service` (`lib.rs:1724`).
- **Owner.** `EbpfDataplane`.
- **Promise.** A read returns an identity only for an id some committed generation names.
- **Affected state.** The result of one `selected_backend_identity` call.
- **Failure projection.** Id retired, never published or reserved: `BackendIdentityMissing`; dataplane restart: every association is gone, `BackendIdentityMissing`; cancelled caller: the future is dropped and the cleanup guard removes the intent; duplicate read: same result; unavailable or timeout: not applicable (an in-memory read behind the commit guard).
- **Explicitly unaffected.** The states in the matrix row above.
- **Ordering.** Outer swap, identity publication, tracker update, retirement, `BACKEND_MAP`/reverse-NAT sweeps, guard released; no new timeout.
- **Counterexample.** Retiring at the orphan sweep instead of the commit: a sweep failure (`gc::GcError`, `lib.rs:1779-1795`) leaves the departed id readable; retirement at the commit does not depend on the sweep.
- **Evidence lane.** Unit and equivalence (Host and Sim), seeded `overdrive-sim`, Quint; integration through `run_server`. No Tier 3 obligation: the change is userspace and reads no kernel fact.

State-ownership row to add for Decision F:

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| `service_backends` row (a service's backend set) | `ServiceLifecycle`'s derivation (in the loop by the reconciler, once at boot by `service_backends_boot::converge`) | the backends it names are exactly those the allocation rows derive as of its last write | the allocation rows (after boot reclamation at boot), the listener facts and VIP assignments | allocation `Running`, `Stable` and health, address grants, the hydrator's wakeups, Route promotion and the gateway bind, the dataplane's programming of rows the derivation leaves unchanged |

#### Gate G-3: boot row re-derivation gate (Decision F; proposed)

- **Existing evidence.** ADR-0083 § D7 (boot reclamation precedes the loop), ADR-0079 (a row has one convergent author per field), `.claude/rules/reconcilers.md` § "converge-on-boot". Production path: `run_server` → `boot_server` → `vm_reclamation_boot::converge` (`lib.rs:4860`) → [new step] → stale sweep → … → loop started by the caller after `boot_server` returns (`lib.rs:5153-5163`) → `ServiceMapHydrator::hydrate_desired` reads the rows (`service_map_hydrator.rs:467-479`) → `DataplaneUpdateService`.
- **Owner.** The boot composition (`boot_server`) sequences the step; the derivation stays `ServiceLifecycle`'s.
- **Promise.** When the step returns, no persisted `service_backends` row names a backend the allocation rows do not derive.
- **Affected state.** The stored `service_backends` rows of this node's managed services, and whether the boot completes.
- **Failure projection.** Observation or intent read failure, hydration failure: boot refused (`health.startup.refused`, reason `service_backends.boot`, typed variant); write failure: same; timeout: not applicable (no deadline is added; the observation store operations carry their own bounds); cancelled: the boot is abandoned, rows written so far are correct under the derivation and the next boot repeats the step; duplicate: the second run writes nothing; malformed row: not applicable (the planner compares typed rows, and an undecodable row is the store's own refusal).
- **Explicitly unaffected.** The states in the matrix row above. The step does not delay, advance, revoke or reinterpret an allocation's lifecycle state, a probe result, a Route status or the gateway's gate.
- **Ordering.** After boot reclamation completes and the bulk loads (T1, T2); before the stale sweep, the shared owner, the gateway start, the loop and every `assign`; one pass; no timeout.
- **Counterexample.** Moving the gate to the gateway (withhold 443 until rows converge) leaves the resolve index and the hydrator reading the stale rows and needs a new "converged" signal; moving it into the hydrator (skip its first evaluation) leaves an unchanged row unprogrammed until the next 30 s resync pass, because the hand-off is emitted only when a row changes (`service_lifecycle.rs:1153-1159`, `:1185-1188`).
- **Evidence lane.** Pure unit (the planner, equivalence with the reconciler's in-loop output), acceptance through `run_server` with `SimDriver` and a recording dataplane in the default or integration lane (DISTILL decides, by `testing.md` § "Integration vs unit gating"), the Quint model, a seeded invariant. No Tier 3 obligation: nothing here reads a kernel fact.

DDD-3 restated: **no handshake or request octet is sent to a workload the dataplane did not hold programmed as the Route's Service at the read; an id that left programming is never read as a workload; and, after a serve restart, no row of the previous process is programmed before it is re-derived from the allocation rows. The handshake exact-peer check remains the backstop for the peer that physically answers.** Outside the property: a guest that answers at an endpoint while the dataplane programs another workload there within one serve lifetime (a pool wrap, conclusion 2 of the production-reachability list); the dataplane cannot observe the guest. If the user chooses Decision F option 1, the second clause is replaced by the restart exposure of the trace.

### Required boundary scenarios (additions)

| # | Scenario | Oracle | Lane |
|---|---|---|---|
| B7 | Gate available: a health or weight update, an added endpoint, or another Service's commit during the connect | the read returns the identity; the request is served | unit + equivalence |
| B8 | Gate unavailable: the selected id leaves programming (withdraw) before the read; the next request on the same Route is a new connect | `BackendIdentityMissing` → `SelectedIdentity` → 502; no handshake, no byte upstream, residue empty; the next connect is decided afresh | unit + equivalence + seeded |
| B9 | The endpoint is programmed again, for another workload, after the withdraw | the endpoint has a fresh `BackendId`; the old id stays `BackendIdentityMissing`; the fresh id reads the new workload | equivalence + seeded |
| B10 | Gate available (Decision F): `serve` restarts with Services A and B launched at addresses `e_a` and `e_b`; after the restart B is relaunched first and granted `e_a` | the first `update_service` the recording dataplane receives for A's frontend names no backend at `e_a`; for B's frontend it names `e_a` only after B's allocation is `Running` there; a Route to A is `NoBackend` (503) until A's relaunch is programmed, never a connect to `e_a` | acceptance via `run_server` + model |
| B11 | Gate unavailable: the observation store fails a read or a write during `service_backends_boot::converge` | boot refused with `health.startup.refused`, reason `service_backends.boot`, the typed variant; the loop never starts; nothing is programmed; the gateway does not bind | acceptance via `run_server` |
| B12 | Unrelated state: an allocation whose row is correct before the restart and still non-terminal after boot reclamation (a non-VM allocation) | its backend stays in the row and no row write occurs for it; allocation lifecycle states are untouched | unit (planner) + acceptance |
| B13 | Late success: an allocation becomes `Running` after the boot step | `ServiceLifecycle`'s in-loop write dominates the boot-written row (`LogicalTimestamp::dominating`); the row names the new backend; the boot-written empty row is never restored | acceptance + seeded |
| B14 | Disconnect and restart: serve crashes between boot reclamation and the end of the step | the next boot repeats reclamation and the step; rows written earlier are correct under the derivation; the result equals an uninterrupted boot | acceptance (crash injected through the existing driven ports) |
| B15 | Feature disabled: the gateway composition is disabled, or the node declares no Service | the step runs as a pass over zero or non-gateway targets, writes nothing it would not write in the loop, and activates no gateway mechanism | acceptance |

A dataplane restart between registration and read is unreachable (a dataplane restart is a serve restart); the disabled-feature path is the existing B6.

Seeded `overdrive-sim` invariant for Decision F (the harness composes the boot in DISTILL's rig, or DISTILL records that it cannot and uses the acceptance scenarios alone): after a restart event, **safety:** the first `update_service` the sim dataplane receives for a frontend names only backends whose allocation row, at that moment, is non-terminal and holds that address; **liveness:** once the schedule quiesces every `Running` allocation's backend is programmed. Cause driven, never seeded: the restart is an event, the relaunch order comes from the pool and the admission order, not from a scripted row. Seed printed on failure.

Seeded `overdrive-sim` invariant: extend `GatewayApplicationGenerationLifecycleIsSafe` rows with a withdraw followed by a re-programming of the same endpoint for another workload, scheduled between registration and read; **safety:** a read that returns `Ok(identity)` for an id implies a committed generation of the sim dataplane names that id and its programmed workload is `identity`; **liveness:** a request after the schedule quiesces is served. The sim rig's hand-over row is the production-reachable sequence (withdraw, then program), never an in-place swap. Seed printed on failure.

### Formal protocol model

**Required.** Dispatch `quint-modeler` on `specs/quint/public-ingress-gateway/` (module `selection_receipt`), decision ADR-0421; a second dispatch creates `specs/quint/service-backends-boot/` for decision ADR-0422 (below). The committed spec (`selection_receipt.qnt` at commit `20aeb44d8`) models the earlier epoch design; the delta is relative to it. Not run by the architect.

**Delta for Decision A (ruled 2026-12-26).**

1. **Remove** the fence: variables `epoch`, `chg`, `reg`, `selw` and every `epoch' = ..., chg' = ..., reg' = ..., selw' = ...` clause (in `update_begin`, `update_rejected_rnat`, `update_apply`, `commit`, `publish`, `rollback`, `open`, `kernel_connect`, `kernel_connect_det`, `take`, `read_identity`, `cleanup`, `restart`, `idle`, `init`); the pure defs `stampIds`, `stampedChg`, `stampedEpoch`, `chgOf`; the constant `BUG_NOFENCE`; the action `read_identity_refused`, the `ConfStep` variant `read_identity_refused`, the connection phase `refused`; the field `g.rdBad` and the invariant `IdentifiedSawStableWorkload` (and its entry in `Safety`); the runs `takeover_during_connect_is_refused` and `departure_during_connect_is_refused` and their `checks.toml` entries; the hazard `receipt_bugNoFence` and its `checks.toml` entry `receipt-hazard-no-fence`; the header paragraph on the fence (lines 60-66) and the model-only list entries for them (line 70). Restore `different_workload_takeover` to its pre-fence expectations: the mid-run `read_identity(1)` after the takeover is enabled and `ident.get(taken.get(1).sel) == 2` holds for cookie 1.
2. **Retire at departure.** New pure def `departedIds(prior: int -> int, newOuter: int -> (int -> int)): Set[int]` = ids of `prior` that no generation of `newOuter` names. In `update_apply`: `ident'` is the merged map minus `departedIds(entsOf(outer, key), newOuter)`, and `g.prog'` drops the same ids (so `AssociationFollowsProgrammedWorkload`'s key-set equality holds); `memo'` already releases through `gcMemo`. In the phased path: `commit` drops the departed ids from `g.prog`, and `publish` drops them from `ident` (the ids are `infl.prior.keys()` not named by any generation of `outer` at `publish`). `rollback` retires nothing.
3. **Reader.** `read_identity(c)` gains the precondition `ident.keys().contains(sel)`: a read of a retired id is the port's `BackendIdentityMissing`, not a model step, so it has no action. A named run asserts it with `.fail()`.
4. **Invariant** `NoAssociationWithoutGeneration`: `(not(guard)) implies ident.keys().forall(id => outer.keys().exists(k => outer.get(k).keys().contains(id)))`. Add it to `Safety`.
5. **Hazard** (one, for the decision): `keepDeparted` (`BUG_KEEP = OFF.contains("keepDeparted")`): the departed ids stay in `ident` and `g.prog`; main `receipt_bugKeepDeparted` in `hazard/selection_receipt_hazards.qnt`; `checks.toml` entry `receipt-hazard-keep-departed`, invariant `NoAssociationWithoutGeneration`, `expect = "violation"`, `ci` per the measured time (the modeler sets it). No witness and no bounded copy.
6. **Named run** `departure_retires_the_association` (main `receipt_conf`; `MAXUPD = 3` fits three updates): `update_apply(1,1)`, `open(1)`, `kernel_connect_det(1)`, `take(1,1)`, `update_apply(1,0)`, `.expect(ident == Map() and memo == Map() and outer.keys().size() == 0 and Safety)`, `.then(read_identity(1)).fail()`, `cleanup(1)`, `update_apply(1,1)`, `.expect(ident == Map(2 -> 1) and memo == Map(1 -> 2) and next_bid == 3 and Safety)`. In `replacement_reuses_backend_id` the tail expectation after `update_apply(1,0)` becomes `ident == Map()`.
7. **Check delta.** 39 → 38: −2 runs, −1 hazard (`noFence`), +1 run (`departure_retires_the_association`), +1 hazard (`keepDeparted`). Update the `checks.toml` header: 38 checks = 4 TLC safety + 9 TLC hazards + 25 runs; slow non-CI checks as measured (the header figure of about 1400 s contradicts the recorded 1025.5 s).
8. **Conformance mapping (DISTILL).** `read_identity(c)` maps to the same owner call (`selected_backend_identity(backend)`); its handler **must return `Ok`** (the model enables the step only while the association exists; `BackendIdentityMissing` fails the step). The projection of `ident[id]` is unchanged: `selected_backend_identity(BackendId)` per probed id, `Ok` bound, `BackendIdentityMissing` absent, which now also observes retirement after `update_apply(1,0)`. No new projected variable, no new accessor, no pinned-table row change; the line in `docs/feature/workload-spiffe-identity/feature-delta.md` § "Formal protocol model" stays valid and is not edited. `departure_retires_the_association` is pinned with `#[quint_test]`.

Assumptions of `selection_receipt.qnt`: A-K1, A-K2, SR-1, SR-2 unchanged. **A-P1:** the guest pool grants next-fit and releases only after the VMM is reaped (P1-P3); discharged by the guest-network pool tests and ADR-0348, not by the model.

**New subsystem for Decision F (ADR-0422): `specs/quint/service-backends-boot/`, module `boot_rows`.** A separate subsystem keeps the 1025 s `receipt-safety-tlc` check untouched and does not collide with the delta above, which another modeler applies to `selection_receipt.qnt`. Dispatch `quint-modeler` with this delta; files are `boot_rows.qnt`, `hazard/boot_rows_hazards.qnt`, `checks.toml`, `README.md`. The architect does not run it.

*Execution model (state it in the README).* One atomic step of the owner is: `boot_reclaim` = the join of every reclamation executor of `vm_reclamation_boot::converge` (they run to completion together, ADR-0350); `boot_rederive` = one pass of `service_backends_boot::converge` over all managed targets (every planner output at once); `start_loop` = the caller starting the convergence loop; `lifecycle_eval(w)` = one evaluation of `ServiceLifecycle` for workload `w` (derives and writes its whole row); `hydrator_eval(w)` = one evaluation of the hydrator for `w`'s service (programs the whole survivor set); `launch(w)` = the action shim's start path granting an address from the pool and the guest then holding it. After `start_loop` the loop interleaves `launch`, `lifecycle_eval`, `hydrator_eval` and `terminate` in any order (T6).

*State.* `phase` in `{down, booting, loop, refused}`; `epoch` counter bounded by `MAXRESTART = 1`; `holder: addr -> wl or none` (environment fact: which workload's guest answers at an address; model-only); `alloc: wl -> {none, running(addr), terminated}` (allocation rows, persisted); `rows: wl -> Set[addr]` (the service's `service_backends` row, persisted); `programmed: wl -> Set[addr]` (the dataplane, lost on restart); `cursor: addr` and `leased: Set[addr]` (the pool, lost on restart; a `stuck` lease survives as a reservation); ghost `foreignDial: bool`; `launches: int` (per epoch). Constants: `WL = {A, B}`, `ADDR = {1, 2, 3}`, `MAXLAUNCH = 2` per epoch (assumption A-B1: a pool wrap within one epoch is excluded; the wrap is a 65 000-launch event, T9 and conclusion 4 of the trace).

*Actions.* `launch(w)`: next-fit grant from `cursor` skipping `leased`, `alloc[w] := running(a)`, `holder[a] := w`, bounded by `MAXLAUNCH`; `terminate(w)`: environment, `holder[a]` cleared, lease released (release-last, P2-P3), `alloc[w] := terminated`; `lifecycle_eval(w)`: `rows[w] := {a : alloc[w] == running(a)}`; `hydrator_eval(w)`: `programmed[w] := rows[w]`; `dial(w)`: the gateway connects to some `a` in `programmed[w]`, `foreignDial'` is true when `holder[a]` is a workload other than `w` (a holder of none is a refused connect, not a disclosure); `crash_restart`: environment, `phase := down`, `programmed := empty`, `cursor := 1`, `leased := empty`, rows, `alloc` and `holder` persist; `boot_reclaim`: `down -> booting`, every `running` allocation becomes `terminated` and its holder is cleared, except a `stuck(w)` environment choice, which keeps the holder and a `leased` reservation at its address (T3); `boot_rederive`: `booting`, the same derivation as `lifecycle_eval` for every `w` at once; `boot_refuse`: `booting -> refused` (the failure of `boot_rederive`; `programmed` stays empty, the loop never starts); `start_loop`: `booting -> loop`, enabled only after `boot_rederive` has run in this epoch. Fairness only on `lifecycle_eval`, `hydrator_eval` and `boot_rederive` (Overdrive's own actions); none on guests or the environment.

*Invariant* `NoForeignDial`: `not(foreignDial)`. No second invariant.

*Hazard* (one, for ADR-0422): `skipRederive` (`BUG_SKIP = OFF.contains("skipRederive")`): `start_loop` is enabled without `boot_rederive`; main `boot_rows_bugSkipRederive`; `checks.toml` entry `boot-rows-hazard-skip-rederive`, invariant `NoForeignDial`, `expect = "violation"`. Expected counterexample: `launch(A)`, `launch(B)`, `lifecycle_eval` for both, `hydrator_eval` for both, `crash_restart`, `boot_reclaim`, `start_loop`, `launch(B)` (granted address 1), `hydrator_eval(A)` programs address 1, `dial(A)`.

*Named runs (main `boot_rows_conf`, all `backend = "evaluator"`, `ci = true`).* `restart_swaps_addresses_with_rederivation` (the counterexample's prefix with `boot_rederive` before `start_loop`; after `hydrator_eval(A)` expect `programmed.get(A) == Set()` and `NoForeignDial`); `boot_failure_refuses_without_programming` (`boot_refuse`; expect `phase == "refused"`, `programmed == empty`, no `launch` enabled); `crash_during_boot_repeats_the_step` (`crash_restart` in `booting`, then `boot_reclaim`, `boot_rederive`, `start_loop`; expect `NoForeignDial`); `stuck_vm_keeps_its_address_reserved` (`stuck(A)` at address 1; `launch(B)` is granted address 2; `hydrator_eval` programs the row; `dial(A)` and `dial(B)` hold `NoForeignDial`). One safety check: `boot-rows-safety-tlc` (TLC, exhaustive over the constants above, `NoForeignDial`).

*Check count and budget.* 6 checks, all expected under two minutes and marked `ci = true`; the modeler reports the measured times. This is a separate budget line from Decision E's 38.

*Assumptions, each with its discharge.* **A-B1** the pool restarts at the first usable offset and does not wrap inside an epoch (T1, T9): discharged by the guest-network pool tests; the read of `guest_network.rs:567-570`, `:685-704` is in this section. **A-B2** boot reclamation ends or reserves every VM of the previous process before the loop (T2, T3): discharged by the `vm_reclamation_boot` tests (ADR-0350). **A-B3** a guest at an address answers for its holder only, and the gateway's connect reaches the holder: the premise of the accepted DESIGN and of DISTILL's first RED; unverified here, no kernel claim made.

*Conformance (DISTILL).* The module is a model-only specification, not a quint-connect target: the owner of the ordering is the boot composition, which has no per-step driving port, and every variable but `phase` is an environment or persisted fact. DISTILL covers the property by the acceptance scenarios B10 to B14 below, driven through `run_server` with `SimDriver` and a recording dataplane. This is a ruling inside Decision F, not a separate decision.

### Kernel claims

None. Retirement and the boot step are in-process state and observation-store writes; `vendors/linux` is not checked out in the authoring worktree. The kernel-side claims of the rejected kernel-generation alternative, any claim about SYN retransmission timing, and the claim that the gateway's connect reaches the guest holding a guest address (A-B3) are not made here and are unverified.

### Security view

Attacker: an unauthenticated public client and Overdrive's own stale state. Retirement makes a stale frontend unable to name a departed workload and bounds the association table by live ids; it adds no input, no surface and no secret. The restart exposure (the trace) is one the exact-peer handshake backstops: the client cannot choose it, it needs a serve restart and a stale row, and no HTTP octet is sent; the gateway's ClientHello reaches a workload the Route does not name. Decision F removes the stale row before any consumer reads it. The boot step adds no input and no listener: it reads intent and observation rows the boot already reads and writes rows through the executor the loop uses; a failing read or write refuses the boot, so the failure leaves the node unserved, not exposed.

### Cost budgets

- **Hot path per request:** unchanged; the read takes the same read guard and identity lock. Zero new allocation, syscall, map or BPF change.
- **Commit path:** retirement is one pass over the key's prior ids against the live set the section already builds, and removal of the matching `backend_identities` and memo entries; no kernel work.
- **Memory:** `backend_identities` is bounded by live ids (growth per minted id ends).
- **Boot path (Decision F):** one pass over `ServiceLifecycle`'s managed targets once per boot: one hydration and at most one row write per workload target. Steady state: zero. Not measured; boot cost grows with the number of declared Services and is paid once per `serve`.
- **Validation:** Decision A: 38 Quint checks (Decision E), about 3 acceptance tests (retirement equivalence Host and Sim, connector `SelectedIdentity` on a retired id, the amended S-PIG-72), 1 seeded-invariant extension. Decision F: 6 Quint checks in a separate subsystem (all `ci = true`, expected under two minutes, unmeasured), about 3 acceptance scenarios through `run_server` (B10, B11, B14; B12, B13 and B15 ride the same fixture), 1 planner unit test, 1 seeded-invariant clause. No new lane, feature, benchmark, spike or kernel configuration.

### Validation items

| # | Item | Class | Status |
|---|---|---|---|
| V-3 | Production order of address release, VMM exit, row change and re-programming | premise grounding | Done: P1-P7 and conclusions 1-4 above |
| V-4 | Model check of the extended `selection_receipt.qnt` (invariants hold; the decision's hazard violates; the named runs pass; `verify-evidence` clean) | model | Open: needs the `quint-modeler` dispatch; blocks only the approval of Decision A's design review, not a contract |
| V-5 | Boot trace: guest pool, reclamation, persisted rows, hydrator, gateway start, new launches | premise grounding | Done: T1-T9 and the conclusions of the restart-window trace; the window's numeric bound is not measured and changes no contract |
| V-6 | Model check of `specs/quint/service-backends-boot/` (the invariant holds; `skipRederive` violates; the four runs pass; `verify-evidence` clean) | model | Open: needs the `quint-modeler` dispatch; runs before the user is asked to accept Decision F |

### Scope limitations

None added. A refusal on a retired id is a property of the mechanism, not a withheld capability: no issue. Decision F adds no cap, limit or excluded input; a node that is not restarted pays nothing. The pool's wrap (conclusion 2 of the production-reachability list) is a property of the chosen allocator policy, not a withheld capability; the trace found no limitation the design imposes that needs an issue.

### Handoff note

Not ready for DISTILL: Decision F is open, and V-4 and V-6 need the `quint-modeler` dispatches. If approved, DISTILL authors the Quint conformance mapping for `selection_receipt.qnt`, the retirement equivalence test, the amended S-PIG-72, the Decision F acceptance scenarios B10 to B15 and the seeded rows.

---

# DISTILL

> Status: DISTILL authored 2026-12-25 by Quinn (nw-acceptance-designer). Rust acceptance tests only (no `.feature` files: `.claude/rules/testing.md`); GIVEN/WHEN/THEN lives in the test doc comments and in this prose. Every body is authored in full; tests of unimplemented behaviour are compiled and marked `#[should_panic(expected = "<the assertion that fails today>")]`, tests that pass today are plain tests.

## Wave: DISTILL / [REF] Reconciliation and premise check

- **Reconciliation passed: 0 contradictions.** DISCUSS D1-D9, rulings Q1-Q3 and DESIGN DDD-1..10 agree. Two refinements, not contradictions: DISCUSS D9's candidate ("`authenticate` takes the Route's identity") became DDD-3/4 (compare in the connector before the handshake, `authenticate` unchanged); DISCUSS "no request octet" became DDD-3's stronger "no handshake octet either". Both were already recorded in DESIGN "Source corrections". The DEVOPS wave does not exist (default matrix: one native-metal host).
- **The premise (V-1, spike S-1 skipped) is observed, not traced.** Against the unfixed gateway, through `run_server` with real VM Services on native metal (Linux 7.0.0-48, `substrate=native`), both reproductions answered the Route's hostname with the other workload's response: `left: 200  right: 502` in each arm, after the production allocator handed `docs-site` the VIP `api`'s delete freed (asserted: `GET /v1/workloads/docs-site` reports `api`'s VIP) and, in the new-VIP arm, gave the redeployed `api` a different VIP. Runs `27a64bd2376943542a398b31` (both arms), `6b23f019b076aec774fcc8fa`.
- **A DISCUSS scenario is unreachable and is not tested.** US-GUIP-1 scenario 6 ("other Routes are unaffected by a refused Route") and boundary B3's "another Route still serves" need two Routes, but the Route set is closed at one (`route_set_cardinality_zero_one_and_many_is_closed_at_one`). Per `development.md` § "Ground the premise" a state only a test override could produce is not a feature. B3 is discharged by what is reachable: the gateway status row is equal before and after a refusal, `NoBackend` stays 503 with no event, and the Route/allocator/delete flow are the production ones in the conformance run. The cap is existing, tracked design ([#352](https://github.com/overdrive-sh/overdrive/issues/352), open: several Routes and hostnames on one listener; DISCUSS L6), so no issue is proposed.
- **The 5,000-request flood of US-GUIP-2 is exercised as a 30-request burst, twice** (two intervals, 60 injected seconds apart). The contract is "one event per Route generation per 60 s whatever the rate"; 5,000 separate public connections through the relay rig prove nothing 30 do not, at 150 times the run time.

## Wave: DISTILL / [REF] Scenario list

Contract/invariant, production owner path, fault stimulus, outcome oracle and evidence tier per scenario (`testing.md` § "DISTILL completeness gate"). Status: **P** pending (`should_panic`, RED for the stated reason), **G** guard (passes today; must stay green). `C-n`, `G-1`, `Bn` are DESIGN's.

| # | Test (crate, file) | Contract | Owner path and stimulus | Oracle | Tier | St |
|---|---|---|---|---|---|---|
| 1 | `a_selected_backend_of_another_workload_is_refused_before_any_handshake` (`overdrive-gateway`, `src/connector.rs` `acceptance`) | C-1.4, C-2: unequal identity -> `UpstreamNotRouteService{expected,selected}`, no handshake | `GatewayUpstreamConnector::connect` over a real loopback frontend; the dataplane double resolves the selected backend to `docs-site`, expected is `api` | error variant and fields; mTLS attempts 0; one identity lookup; intent, receipt, ledger empty; the frontend's listener received 0 octets | unit (host_pure) | P |
| 2 | `a_refusal_caches_nothing_and_the_next_connect_is_decided_afresh` (same) | B4, C-1 "no state kept" | refused connect, then the address returns to `api`, then connect again | second connect reaches the handshake with `api`'s identity; residue empty | unit | P |
| 3 | `the_routes_own_service_reaches_the_handshake_with_its_own_identity` (same) | C-1.5 equal -> unchanged path; B1 | connect with selected == expected | handshake attempted once with expected peer == `api`; today's `Mtls` error surfaces unchanged | unit | G |
| 4 | `the_routes_own_service_reaches_the_handshake_with_its_own_identity` (same; test 3) | D5, DDD-2 at the connector tier: the pin is the workload id, so the selected backend's allocation is not part of the comparison | covered by test 3 (the identity double resolves a backend to a workload, never an allocation); D5 across restart and same-id redeploy is proven at the relay tier (test 13) and by test 19 | see tests 3, 13, 19 | unit / integration / Tier 3 | G |
| 5 | `no_backend_is_not_a_route_service_refusal` (same) | C-1.2, Q1: `NoBackend` stays | `NoBackend` receipt while the identity double would say `docs-site` | `NoBackend`; no identity lookup; no handshake | unit | G |
| 6 | `an_unresolvable_selected_identity_is_not_reported_as_a_route_service_refusal` (same) | B2, C-1.3 | identity lookup fails | `SelectedIdentity`; residue empty; no handshake | unit | G |
| 7 | `a_peer_that_differs_from_the_selected_identity_keeps_the_handshake_error` (same) | C-1.5 edge: selected == expected, peer differs | scripted `PeerSpiffeMismatch` | `Mtls(PeerSpiffeMismatch)`, not the new variant | unit | G |
| 8 | `a_recycled_service_address_answers_a_status_only_502_and_reaches_no_other_workload` (`overdrive-gateway`, `tests/integration/public_ingress_gateway_relay.rs`) | C-3, C-5, B3 | public TLS client -> exchange -> connector over the production `GatewayBuilder`, real redb Route store; selection recycled to `docs-site` with no re-evaluation; `docs-site` authenticates fine on the wire | public statuses `[502]`, no `docs-site` in the response, no upstream leg armed, no `authenticate`, one open and one cleanup, residue `(0,0)`, status row equal before and after | integration | P |
| 9 | `the_first_refusal_records_one_warn_event_naming_route_service_and_selected_workload` (same) | C-4 name, target, level, fields, never-carries | refused request carrying `Authorization: Bearer s3cret` and `/customers/4711?token=s3cret` | exactly one event `gateway.upstream.identity_refused`, `WARN`, target `overdrive::gateway_connector`, exactly the fields `route_id`, `expected_service`, `selected_identity`; no field contains the secret, path or hostname; no debug `gateway.upstream.connect_failed` event is logged for this refusal (C-3; captured at every level) | integration | P |
| 10 | `a_flood_of_refusals_records_one_event_per_sixty_seconds_and_refuses_every_request` (same) | C-4 bound; US-GUIP-2 | 30 refusals at one injected instant; clock to +59 s; to +60 s; 30 more | 1 event, still 1 at 59 s, 2 at 60 s, 2 after the second burst; every request 502 | integration | P |
| 11 | `a_new_route_generation_reopens_the_refusal_event` (same) | C-4 "a new generation starts a new bound" | refusal, Route replaced (new generation Current), refusal again at the same instant | 2 events | integration | P |
| 12 | `concurrent_refusals_at_one_instant_record_exactly_one_event` (same) | C-4 compare-exchange decides | 16 public connections refused at one instant on a multi-thread runtime | exactly 1 event; 16 refusals | integration | P |
| 13 | `the_routes_own_service_is_served_and_records_no_refusal_event` (same) | B1, B6 | two requests with `api` selected | `[200]` each; no event | integration | G |
| 14 | `no_backend_stays_a_503_and_records_no_refusal_event` (same) | B3, Q1 | nothing programmed | 503; no event | integration | G |
| 15 | `a_peer_that_differs_from_the_selected_identity_is_a_502_with_no_refusal_event` (same) | C-4 "not recorded for `Mtls`" | peer on the wire differs | 502; no upstream leg; no event | integration | G |
| 16 | `no_seeded_ordering_reaches_a_workload_other_than_the_routes_service` (`overdrive-sim`, `tests/acceptance/dst_gateway_route_service_gate.rs`) | D3, seeded safety and liveness on `GatewayApplicationGenerationLifecycleIsSafe` | the production owner over the Sim relay, Sim connect dataplane and Sim dataplane; rows `hand-address-to-other-workload` / `return-address-to-route-service` (added to the lifecycle row enum) in the orderings the planner draws over 12 seeds (about half hold the hand-over and return rows among Route generations, owner restarts and requests); the test requires at least one plan to hold the hand-over | world fails when an upstream leg is armed while the other workload holds the address (seed in the message); a request after `return-address` must be served | Tier 1, in-process | P |
| 17 | `native_metal_kvm_..._refuses_a_deleted_services_hostname_once_another_workload_holds_its_address` (`tests/conformance`, `tests/public_ingress_gateway_route_service_identity.rs`) | K1, G-1 recycled-VIP arm | `run_server` + public API: deploy `api` and the Route, `DELETE /v1/workloads/api`, deploy `docs-site` on the freed VIP, external request | `docs-site` holds `api`'s VIP (premise assert); status 502; at least one `gateway.upstream.identity_refused` event naming `public-api`, `api`, `docs-site` (the 60 s bound runs on the node's real clock and the status poll may span an interval, so exactly-once is the exchange tier's claim, tests 9-12); `docs-site`'s own request counter read through its own Route is 0 | Tier 3 native metal, guest `cgroup-default` | P |
| 18 | `native_metal_kvm_..._refuses_a_redeployed_services_old_address_held_by_another_workload` (same file) | K1, G-1 new-VIP arm | as 17, then `api` redeployed with `129MiB` | `api` holds a different VIP (premise assert); 502; the event; `docs-site` counter 0 | Tier 3 | P |
| 20 | `an_unresolvable_selected_identity_is_a_502_with_no_refusal_event` (same file as 8) | B2, C-4 "not recorded for `SelectedIdentity`" | the double cannot resolve the selected backend's identity | 502; no upstream leg, no handshake, residue `(0,0)`; no refusal event | integration | G |
| 19 | `native_metal_kvm_..._still_serves_a_restarted_and_a_same_id_redeployed_service` (same file) | K2, D5, B1 | `POST /restart`, then delete and same-spec redeploy, Route never touched | 200 each; same VIP back; no refusal event | Tier 3 | G |

The existing connector tests were edited only to pass the Route's own identity as the new argument (`route_service()`); their assertions are unchanged and they pass. B5: the comparison has no `.await`, so there is no new drop point; its early return is covered by test 1's residue assertions and the existing drop-mid-handshake connector test. B4's last clause (a refused Route later answered by its own Service is served; no verdict is cached) is covered at the connector (test 2: the next connect is decided afresh, nothing kept) and in the seeded sim (test 16: a request after the address returns to the Route's Service is served). DESIGN also named the conformance lane; **ruling: not added there.** Through `run_server` the Route's frozen frontend names the old address, so "answered by its own Service again" needs the allocator to hand the freed VIP back to `api` after `docs-site` is deleted, which is another two VM launches in a 56 s guest run and an allocator choice the test does not control; it would re-prove, at 100 times the cost, what tests 2 and 16 already prove by construction (the connector keeps no state between connects). B6: with no gateway configured nothing is activated, which the existing boot test covers unchanged; the event is absent in the guards above.

## Wave: DISTILL / [REF] Adapter coverage

| Adapter / port | Real or Sim here | Where |
|---|---|---|
| `GatewayConnectDataplane` (hook receipt, `selected_backend_identity`) | test double (1-15); `SimGatewayConnectDataplane` over `SimDataplane` re-association (16); real `EbpfDataplane` and connect4 hook (17-19) | the recycled endpoint's identity is re-associated through each adapter's own `update_service` |
| `GatewayClientMtls` | `ScriptedMtls` (1-7); `ArmingMtls` (8-15); `SimGatewayClientMtls` (16); `HostGatewayClientMtls` (17-19). Unchanged by the feature | |
| `GatewayRelay` | `SimGatewayRelay` (8-16); kernel-TLS relay (17-19) | |
| `Clock` | `SimClock` (the 60 s bound) | 10, 11, 12 |
| `ServiceVipAllocator`, delete flow, Route set | production (17-19) | no test installs a VIP, Route entry, map or identity |

## Wave: DISTILL / [REF] Test placement

- `#[cfg(all(test, feature = "integration-tests"))] mod acceptance` in `connector.rs`: the connector's `connect` is `pub(crate)`, so its acceptance bodies are source-local, as the existing connector tests are (`placement!(host_pure)`).
- `crates/overdrive-gateway/tests/integration/public_ingress_gateway_relay.rs`: the existing exchange rig (`World`, `SimGatewayRelay`) is the only place a public request reaches the exchange; `#[overdrive_test(guest = "cgroup-default")]` as every test there. Loopback second octets 140..=144 (header table updated). One dev-dependency added, `tracing-subscriber` (event capture, as the control-plane boot file does).
- `crates/overdrive-sim/tests/acceptance/dst_gateway_route_service_gate.rs`, `placement!(host_pure)`, default lane, beside `dst_gateway_fault.rs`.
- `tests/conformance/tests/public_ingress_gateway_route_service_identity.rs`: the contract spans the gateway, allocator, delete flow, dataplane and VM Services through the exported server handler, so it is root-level conformance; `guest = "cgroup-default"`, never `native_launcher`. Octets 124..=126. One fixture (`GatewayWorld`) with two arms, answering DESIGN's open question 2. Harness additions in `tests/conformance/src/gateway.rs`: `deploy_service_as`, `declare_route_to`, `delete_workload_and_wait`, `restart_workload`, `service_vip`, `wait_running_service`, `public_status_once_a_backend_is_selected`, `OTHER_SERVICE_ID`; `deploy_service` and `declare_route` now delegate to them.
- No Quint (DESIGN: not applicable), no new lane, feature, xtask command or benchmark.

## Wave: DISTILL / [REF] Scaffolds

The accepted contract names the variant (C-2) but not `connect`'s parameter list (C-1: "the crafter's"). `connect` is `pub(crate)`, so this is internal structure, not API; but the bodies need a compilable seam, so the scaffold is the smallest one:

- `GatewayUpstreamConnectError::UpstreamNotRouteService { expected: SpiffeId, selected: SpiffeId }` with the C-2 `Display`, `#[expect(dead_code)]` until the comparison constructs it (the expectation turns into a lint error the moment it is constructed, which is the signal to delete it).
- `GatewayUpstreamConnector::connect(frontend, _expected: &SpiffeId, deadline)`: the argument is accepted and not read. The tests call it as `connect(frontend, &expected, deadline)`; if the crafter changes the call shape, the call sites in `connector.rs` `acceptance` move with it (they are the only callers besides the exchange).
- `exchange.rs` passes `SpiffeId::for_workload(route.service_listener().service())` computed per request, a stand-in. DDD-5 (derive once per generation, carry on the snapshot, hold the limiter's atomic there) is the crafter's, and no test depends on where it is held.
- No `pub` item, no wire or persisted shape, and no change to `GatewayClientMtls`, the dataplane or the allocator.

Test-support surface is DISTILL's and is not production: the double's selectable identity and backend id; `OriginDataplane::hand_the_address_to`; the sim world's `other_workload_since_legs` oracle, `Ports.dataplane/presented_peer/client`, and the two new lifecycle row variants (`GatewayLifecycleRow`).

## Wave: DISTILL / [REF] RED classification

All run on the unfixed gateway on native metal (substrate=native, 7.0.0-48-generic). "Pending" tests pass because they panic with the stated text, which is the assertion the missing behaviour fails.

| Test | Why it is RED today (verbatim panic) |
|---|---|
| 1, 2 | `the selected backend belongs to another workload, so it is refused: Mtls(PeerSpiffeMismatch { expected: .../workload/docs-site, actual: .../workload/other })` (the handshake began with `docs-site`) |
| 8 | `the recycled address answers a status-only 502, never the other workload's response` left `[200]` right `[502]` |
| 9, 10, 11, 12 | `the refusal records exactly one gateway.upstream.identity_refused event` left `0` right `1` |
| 16 | the replay verdict fails with `... upstream leg(s) were armed toward a workload other than the Route's Service` |
| 17, 18 | `the recycled address answers a status-only 502` / `the old address answers a status-only 502`, left `200` right `502` |

Runs: connector `4c3dbaae1061a1b32a1c05e1` (21 passed), exchange `de1bd2fd482956ee4f8e7858` (9 passed, after the final-review revision: tests 8-15 and 20), sim `21a60797a19016b8bd2e4c73` (1 passed), conformance `6b23f019b076aec774fcc8fa` (3 passed, 56 s), panic texts `27a64bd2376943542a398b31`, `d84437c68959f72d31b758d2`, `6aadb1025dfa8e88359695d6`. Gates, all exit 0: `cargo fmt --check`, `cargo clippy --all-targets --features integration-tests -D warnings` (`1fe3b73444a4a65cb1108e78`), `placement-lint`, `conformance-lint`, `dst-lint`, plus the 38 existing `dst_gateway_fault` / `dst_schedule` tests. After the final-review revision (test 9 also asserts the generic `gateway.upstream.connect_failed` debug event is absent, test 15 proves the collector sees that event so the absence means something, test 20 added): fmt `0d0914d58e38516f33831c46`, clippy `a29ccf9d4599254678d1170f`, placement-lint `7d2124c03dd0056e291f7456`, conformance-lint `5f3aff9710aa77a44b45dd83`, dst-lint `e6a30576f775241bafb7f9e5`, sim `55d1e5317e58ea41873cfaef`, all exit 0. The new connect_failed assertion in test 9 comes after the event-count assertion and cannot be RED today (today the stranger is served 200 and nothing is logged as a failure); it is a GREEN-time guard against mapping the new variant through the generic failure branch. Each pending test's marker is removed by DELIVER in the step that implements the behaviour; its body is not edited.

## Wave: DISTILL / [REF] Answers to DESIGN's open questions

1. **Recycled identity in the seeded rig:** no new double. The world already composes `SimGatewayConnectDataplane` over `SimDataplane`; re-programming the frontend's endpoint with another workload's backend re-associates the held backend id (`dataplane.rs` "the id follows the workload now programmed there", the V-2 behaviour), and the Sim client presents that workload's identity. Two rows were added to the lifecycle row enum. **The planner does not draw them yet** (drawing them would turn the existing 64-seed replays red on the unfixed gateway, and those tests are not pending); test 16 adds them to planned schedule files, as every test in that directory edits written files. DESIGN makes drawing them a DELIVER obligation in the step that makes the gate GREEN (see the handoff list).
2. **One conformance fixture, two arms:** yes (`GatewayWorld`, two tests, one process and guest each). The restart and same-id guard is a third test on the same fixture.
3. **Guest group:** `cgroup-default`, profile `nested-launch-rustc` (the existing gateway end-to-end placement). The conformance guest binary is the existing one; no guest change.
4. **Oracle:** narrowed to request granularity. "No request reaches the other workload" is the other workload's own request counter (`GET /count` of the existing conformance guest), read through a Route that names it, after the refusal: the receiving side, not the gateway's record. The guest counts requests whose head it read, so it cannot see an octet-level difference such as a stray TLS handshake. "No handshake octet and no request octet" is proven at the connector tier (no `authenticate`, the frontend's listener received 0 octets, test 1) and at the exchange tier (no upstream leg armed, no handshake attempted, test 8); the conformance run does not claim it.

## Wave: DISTILL / [REF] Handoff and notes for DELIVER

- Pending tests to activate, in implementation order: 1, 2, 8, 9, 10, 11, 12, 16, 17, 18. Remove only the `#[should_panic]` marker, confirm the semantic RED above, make it GREEN in the same step.
- Obligations no test pins, DELIVER's:
  1. Replace the per-request `SpiffeId::for_workload(route.service_listener().service())` in `exchange.rs` with a derivation once per Route generation, carried on the snapshot (DDD-5 and the zero-per-request-allocation cost budget). Nothing observes where it is derived; tests 3-4 and 8 pass either way.
  2. Hold the refusal limiter's atomic on the per-generation snapshot (C-4: shared by every connection of that snapshot, a new generation starts a new bound). Tests 11 and 12 pin the behaviour (new generation re-opens; one winner under concurrency), not the location.
  3. Make the seeded planner draw the two address rows (`hand-address-to-other-workload`, `return-address-to-route-service`) in the same step that makes the gate GREEN (DESIGN, Formal protocol model); the 64-seed replays go green with the fix, and the hand-written orderings of test 16 stay as the RED witness until then.
- Event contract fixed by tests 9-12: warn level, target `overdrive::gateway_connector`, exactly three fields, 60 s on the injected clock, first at once, one winner of concurrent refusals, a new Route generation re-opens.
- EDD: `verification/expectations/E24-gateway-refusal-event-is-visible-at-default-verbosity/` authored, status `pending`, not captured (capture by a different agent at DELIVER/DEVOPS, before any docs page or blog post).
- Environment: the `.env` copied from the sibling workspace pointed at `ubuntu@151.115.99.251`, whose host key changed and which refused the key; `administrator@173.208.208.92` (kernel 7.0.0-48, provisioned) was used. `kmod-load` was not needed (module already loaded).
- No GitHub issue created; no deferral introduced beyond DESIGN's L1 (#425).
