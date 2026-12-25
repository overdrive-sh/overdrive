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

Why minted: no gateway job exists, and the closest candidates do not carry this progress. J-SEC-003 covers east-west mTLS on the wire and states that intended-peer pinning is not provided in v1 (tracked as #178 in `jobs.yaml`; **not verified with `gh` in this run**); J-OPS-008 covers deletion, whose own record names this gap as known and unfixed. `relates_to` J-SEC-003, J-OPS-008. Forces: **Push** a deleted Service's public hostname can reach a stranger's application and gateway mTLS blesses it. **Pull** the hostname is bound to the Service it names, whatever the teardown order. **Anxiety** a new check that refuses a legitimate redeploy of the same Service, or one that silently drops traffic with no explanation. **Habit** Routes stay declared when a Service is deleted (R3); operators do not withdraw Routes first.

## Wave: DISCUSS / [REF] Locked decisions

| ID | Decision | Source |
|---|---|---|
| D1 | Persona Ana Moreno (extended), reviewer Sam Okafor; job J-OPS-009 (minted). Feature type cross-cutting (gateway connector, mTLS identity check). | Orchestrator decisions 1 and 4 |
| D2 | **The gateway refuses to carry a request to any backend whose workload identity is not the Route's Service.** Observable outcome: no HTTP request octet reaches the wrong workload, and the public client receives a refusal, never the wrong workload's response. | #423 Acceptance |
| D3 | **The refusal closes the class independent of teardown ordering.** It holds whether or not the gateway has re-evaluated the Route, whether the VIP was freed before or after the Route changed, and for a Service whose spec digest changed and received a new VIP while the gateway still holds the old frontend. | #423 Direction |
| D4 | **Fail closed.** If the Route's expected Service cannot be established or the selected backend's identity is unavailable, the request is refused; it is never served on a best-effort basis. | `design.md` § "Design the correct mechanism"; ADR-0346 posture |
| D5 | **Not over-refusing.** A request for Route `R` is still served when the selected backend is any allocation of the workload the Route names, including a fresh instance after `workload restart` and a same-id redeploy after delete. (Identity today is per workload id, not per allocation or spec digest: ADR-0344/0346.) | ADR-0346; no regression of the existing exact-peer walking skeleton |
| D6 | **The Route, the Service VIP allocator and the delete flow are unchanged.** Routes stay declared on delete (R3), a freed VIP is still reused at once (ADR-0049), the gateway still re-evaluates on Route-set, certified-key and identity changes only. This feature adds a check at the point a request is dialled, not a second teardown mechanism. | #423 rejected alternatives; workload-deletion R3 |
| D7 | **Rejected alternatives (recorded, per the issue):** the gateway watching referenced workload heads and withdrawing (races the VIP release); a teardown gate on the gateway's status row (an ordering fix only); quarantining freed VIPs (a timing heuristic). DESIGN may add alternatives it finds; it must not silently pick one of these. | #423; `design.md` § "Design the correct mechanism" |
| D8 | **Driven only through production entry points:** real `overdrive serve` with the gateway enabled, real `overdrive deploy` of Services and the Route, real `overdrive workload delete`, a real external HTTPS request. No test-installed Route, map entry, VIP, receipt or identity. A `Sim*` adapter at a port boundary is allowed. | CLAUDE.md § vertical slices |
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

Not part of the premise, checked and set aside: `SpiffeId::for_workload` is a pure function of the `WorkloadId` (`id.rs:320-337`), so the Route's Service already determines the expected identity without a store read (a fact for DESIGN, not a decision).

## Wave: DISCUSS / [REF] Scope assessment: PASS

2 stories (US-GUIP-1 core, US-GUIP-2 approved by ruling Q2), 2 to 3 bounded contexts (gateway connector and exchange; the gateway-client mTLS adapter in the dataplane crate if DESIGN puts the comparison there; no change to the allocator, the delete flow or the Route), estimated 2 to 3 days. No oversized signal met. No split needed.

## Wave: DISCUSS / [REF] User stories

Both trace to **J-OPS-009**. Persona Ana Moreno. Neither is `@infrastructure`.

### US-GUIP-1: A Route's public hostname reaches only the Service it names

**Job:** J-OPS-009

**Elevator Pitch:**
- **Before:** Ana deletes `pay-api` (Route `pay.example.test` stays declared) and deploys `docs-site`, which is allocated `pay-api`'s freed VIP `10.96.0.2` and also listens on `8443`; `curl https://pay.example.test/` now returns `docs-site`'s pages, and the gateway reports a valid mTLS upstream.
- **After:** Ana runs the same `curl https://pay.example.test/` and sees a refusal (an empty `502 Bad Gateway` from the gateway); `docs-site`'s own log shows no request, and `curl https://docs.example.test/` still serves `docs-site`.
- **Decision enabled:** Ana decides she can delete a published Service without first withdrawing its Routes, and decides whether to redeploy `pay-api` or withdraw the dangling Route.

**Problem:** Ana Moreno publishes `pay-api` at `pay.example.test` through a Route. When she retires `pay-api`, the Route stays declared by design, the gateway keeps the frontend it resolved, and the Service VIP allocator hands the freed VIP to the next Service. The gateway then sends `pay.example.test` traffic to whichever backend the dataplane selects for that VIP and port and authenticates *that* backend, so a different application answers a hostname declared for `pay-api`.

**Who:** Operator on a single-node host with the public gateway enabled.

**Solution (behavior):** for every request the gateway carries, the backend selected by the dataplane must be a backend of the workload the Route names; otherwise the request is refused before any request octet is written to that backend, and the public client gets a status-only refusal (outcome Q1). The decision holds on the gateway's resolved frontend as it stands, without waiting for a re-evaluation, and for a Service whose spec digest changed and received a new VIP.

**Domain examples:**
1. **Recycled VIP.** Ana deploys `pay-api` (VIP `10.96.0.2`, TCP `8443`) and Route `pay.example.test` to `pay-api:8443`. She deletes `pay-api` and, once the delete completes, deploys `docs-site` (VIP `10.96.0.2`, TCP `8443`). A request to `pay.example.test` is refused; `docs-site` sees nothing.
2. **Spec change, new VIP.** `pay-api` is redeployed under the same id with a changed spec, so its digest changes and it is allocated `10.96.0.3` because `docs-site` holds `10.96.0.2`. The gateway still dials `10.96.0.2:8443`. A request to `pay.example.test` is refused; `docs-site` sees nothing.
3. **Legitimate redeploy.** Ana deletes `pay-api` and redeploys the same spec under the same id before touching the Route. `pay-api` is allocated `10.96.0.2` again, and a request to `pay.example.test` is served by the new `pay-api` instance. A second Route, `docs.example.test` to `docs-site:8443`, serves `docs-site` throughout.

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
  Then the client receives a refusal and no docs-site content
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

Scenario: Other Routes are unaffected by a refused Route
  Given Route "pay.example.test" is being refused because of a recycled VIP
  And Route "docs.example.test" names Service "docs-site" on TCP 8443
  When a client requests https://docs.example.test/
  Then the client receives docs-site's response
```

**Acceptance criteria:**
- [ ] A request for a Route is refused when the backend the dataplane selected for the Route's resolved `(VIP, port)` belongs to a workload other than the Route's Service; no request octet reaches that workload (asserted at the receiving workload's side).
- [ ] The reproduction in D2 (deploy A with a Route, delete A, deploy B onto A's VIP and port) serves no traffic to B, through real `serve` + `deploy` + `workload delete` and a real external request.
- [ ] The same holds for a Service redeployed with a changed digest and a new VIP while the gateway still holds the old frontend.
- [ ] A request for a Route whose named Service is served by any of its own instances (first deploy, `workload restart`, same-id redeploy) is served as today.
- [ ] A refused Route does not change what any other Route serves, and does not change the Route, the allocator or the delete flow (D6).
- [ ] The public client's refusal carries no body naming the other workload (status-only, as the existing 502/503 responses are).
- [ ] The refusal does not depend on whether the gateway re-evaluated: it is asserted with the gateway holding its frozen frontend.
- [ ] The per-request path adds no store read and no extra network round trip (guardrail; DESIGN states the cost budget).

**Technical notes:** the exposure window is from B's backend being programmed under A's old `(VIP, port)` until a Route-set change makes the gateway re-evaluate. The candidate mechanism (D9) compares two identities that are already available at connect time; the Route's Service id determines the expected SPIFFE identity (`SpiffeId::for_workload`). Real-kernel evidence is the EDD capture on native metal, driven through `overdrive serve` (tests never spawn the binary; the in-process lanes drive `run_server`). The existing gateway end-to-end boundary `tests/conformance/tests/public_ingress_gateway_end_to_end.rs` and EDD expectation E15 are the closest models. **Dependencies:** none (all prerequisites delivered). **KPIs:** K1, K2.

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
3. **A client hammering a refused hostname.** 5,000 requests in a minute for `pay.example.test` produce a bounded number of events, not 5,000.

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
  When 5000 requests arrive for https://pay.example.test/ within one minute
  Then the number of identity-refusal events is bounded and the refusal is still applied to every request

Scenario: The event never carries request content
  Given a refused request carried an Authorization header and a path with a customer id
  When the refusal event is recorded
  Then the event contains no header value and no request path
```

**Acceptance criteria:**
- [ ] A refusal by US-GUIP-1 produces an event at a level printed by `overdrive serve` by default, naming Route, expected Service and selected workload.
- [ ] A `NoBackend` outcome and every other upstream failure keep their current status and do not produce the identity-refusal event.
- [ ] The event volume for one refused Route is bounded regardless of public request rate; the refusal itself is applied to every request.
- [ ] The event contains no request header, path, query or body byte.

**Technical notes:** ADR-0227 keeps reachability out of the gateway status (`GET /v1/gateway/status` has no upstream-failure cause and there is no per-Route status). That boundary is kept, not reopened: this story adds a log event only. There is no `overdrive gateway status` verb or renderer today. The unauthenticated public client is the actor that controls event volume, hence the bound. **Dependencies:** US-GUIP-1. **KPIs:** K3. **Approved by:** Q2 = (a).

## Wave: DISCUSS / [REF] Slice map and story map

Story map (one persona, one goal: a published hostname only ever reaches its Service):

| Declare and publish | Run and serve | Retire or change the Service | Hostname after the change | Diagnose |
|---|---|---|---|---|
| deploy Service, deploy Route (exists) | public request served by the Service (exists, E15) | delete (exists, R3: Route stays) / redeploy with new spec (exists) | **refuse a backend that is not the Route's Service (US-GUIP-1)** | **say why (US-GUIP-2, proposed)** |

| # | Slice | Outcome | Story | Learning hypothesis (disproves X if it fails) |
|---|---|---|---|---|
| 01 | `slices/slice-01-refuse-a-backend-that-is-not-the-routes-service.md` (walking skeleton, ~2 days) | A deleted or changed Service's hostname never reaches another workload | US-GUIP-1 | An identity comparison at the point the request is dialled closes the class without any new teardown ordering, watcher or allocator change |
| 02 | `slices/slice-02-say-why-the-hostname-was-refused.md` (~1 day) | Ana sees, at default verbosity, which workload answered a refused hostname, with bounded volume | US-GUIP-2 | One bounded event is enough for an operator to tell an identity refusal from a dead backend |

**Priority rationale.** 01 first: it is the security outcome, demonstrable alone through the real reproduction, and satisfies #423's acceptance. 02 second: it adds operator diagnosis on top of a refusal that already exists; it is independently shippable, and without it the system is safe but opaque. Value x urgency / effort: 01 (5 x 5 / 3), 02 (3 x 2 / 1). Riskiest assumption (D5: pinning to workload id does not over-refuse a legitimate redeploy) is exercised by 01's scenarios 4 and 5, so it is validated first.

## Wave: DISCUSS / [REF] WS strategy

Brownfield evaluation (Decision 2, "Depends"): the gateway, `serve`, `deploy`, `workload delete`, the Route, the VIP allocator, SVID issuance and the public-ingress end-to-end boundary all exist and run in production. Missing: the comparison of the selected backend's identity with the Route's Service, and an identity-refusal event. **The walking skeleton is slice 01**: the real reproduction through real `serve` + `deploy` + `workload delete` + a real external request, thin and live, extending the existing gateway composition. Strategy **B** (real local resources, real `serve`), with `Sim*` adapters only at port boundaries; the CLI-binary evidence is an EDD capture on native metal (tests never spawn the `overdrive` binary; in-process lanes drive `run_server`). Slice 02 thickens one outcome on the same path.

## Wave: DISCUSS / [REF] Driving ports

1. `overdrive serve` with the four `--gateway-*` flags (composition root, `run_server`). 2. `overdrive deploy <SERVICE_SPEC>` and `overdrive deploy <ROUTE_SPEC>`. 3. `overdrive workload delete <id>` (the cause) and `overdrive workload restart <id>` (the guard). 4. The public TLS + HTTP/1.1 listener on TCP/443 (the request under test). 5. `GET /v1/gateway/status` (unchanged; asserted not to gain a reachability cause). 6. The `overdrive serve` log output (slice 02). 7. The IntentStore and ObservationStore ports for assertions; `bpftool` for the EDD capture.

## Wave: DISCUSS / [REF] Pre-requisites

- **public-ingress-gateway**: delivered (the gateway, Route, receipt-selected exact-peer mTLS, the end-to-end boundary and E15). #54 closed.
- **workload-deletion (#211)**: delivered and finalized; supplies the delete verb, VIP release, R3 and the known-gap record.
- ADR-0346 (exact peer = selected backend's workload identity) is the contract this feature extends; DESIGN amends or supersedes it (operative, so amendment history is appropriate per `design.md`).
- Nothing in DIVERGE or DISCOVER.

## Wave: DISCUSS / [REF] Out of scope

- Withdrawing a Route from the CLI, or on delete (#355; R3 stays).
- Re-resolving the gateway's frontend when a Service's VIP changes (L1, [#425](https://github.com/overdrive-sh/overdrive/issues/425)).
- Quarantining or delaying reuse of freed VIPs; changing the allocator; a gateway watcher of workload heads (D7).
- East-west (mesh) intended-peer pinning for workload-to-workload traffic: tracked as #178 per `jobs.yaml` (not re-verified here); the gateway upstream leg is the only surface this feature covers.
- Surfacing upstream reachability or per-Route state in `GET /v1/gateway/status` or a new CLI verb (ADR-0227).
- Operator authorization of Route changes (#81, #269).

## Wave: DISCUSS / [REF] Outcome KPIs

Objective: retiring or changing a published Service never sends its public traffic to another application.

| # | Who | Does what | By how much | Baseline | Measured by | Type |
|---|---|---|---|---|---|---|
| K1 | A public client of a Route whose Service was deleted or changed | Is never served another workload's response through that hostname | 0 of N requests delivered to a non-named workload across the recycled-VIP and new-VIP reproductions; 100% refused | 100% delivered to B in the reproduction (code trace) | Conformance test through `run_server` with a seeded sim and the receiving workload's receipt counter; one EDD capture on native metal | Leading, safety |
| K2 | A public client of a live Route | Is still served by the Route's Service after a restart or same-id redeploy | 100% of requests served (0 false refusals) in the restart and same-id redeploy scenarios | 100% served today | Existing end-to-end boundary plus the scenarios above | Guardrail |
| K3 | Ana, operator | Identifies an identity refusal from `serve` output without reading source | 100% of refusals produce a bounded event naming Route, expected and selected; event count for a 5,000-request flood stays at or under a design-set bound | 0%: debug-level only | Acceptance test over captured serve output (slice 02, if approved) | Leading |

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
- **DQ6. Event bound mechanism** for US-GUIP-2 (per Route per interval, count-and-sample, or another), if Q2 = (a).
- **DQ7. Test shapes.** A seeded `overdrive-sim` invariant for the ordering independence (D3) and a real-kernel exercise of the reproduction; whether the conformance test under `tests/conformance` or a crate lane owns each. Quint is not obviously needed (no new concurrent protocol); DESIGN records `Not applicable` with evidence or models it.

## Wave: DISCUSS / [REF] Scope limitations and tracking issues

| # | Limitation | Where pinned | Tracking |
|---|---|---|---|
| L1 | After a Service is redeployed with a new VIP, the gateway keeps dialling the old address and the hostname stays refused (or 503) until the Route set changes; the pin makes this safe, not live. | Q3, US-GUIP-1 technical notes | [#425](https://github.com/overdrive-sh/overdrive/issues/425), created on the Q3 ruling. |
| L2 | A dangling Route is withdrawn only by `DELETE /v1/routes/:id`; no CLI verb. | workload-deletion R3 | #355 (existing, open; cited from the workload-deletion record, not re-fetched) |
| L3 | The gateway refusal is not visible in `GET /v1/gateway/status` or a per-Route status. | Q2, ADR-0227 | None: a property of the chosen mechanism (the status excludes reachability by decision), not something withheld from the feature |
| L4 | East-west intended-peer pinning for workload-to-workload mTLS. | J-SEC-003 text, `jobs.yaml` | #178 per `jobs.yaml` (**not verified with `gh` in this run**); out of scope |

Downstream obligations (not limitations): at finalize, the "Known gap" row at `docs/feature/workload-deletion/feature-delta.md:603`, its record at `:663` and the operator docs that name the limitation (`website/content/docs/how-to/delete-a-workload.mdx`, per the #211 closing comment) must be updated to describe the pin, and #423 closed with a comment linking the evolution record (`finalize.md`).

## Wave: DISCUSS / [REF] Definition of Done (9 items)

1. Every story's UAT scenarios pass through real `serve` + `deploy` + `workload delete` + a real external request (D8).
2. All supporting tests pass: unit, a seeded `overdrive-sim` invariant for the ordering independence (seed printed), `Sim*`-port Tier 1 tests, the `integration-tests` lane.
3. Real-kernel evidence for the reproduction on the native metal host (EDD capture, reviewed by a different agent, captured before any docs page or blog post).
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
| 3+ domain examples, real data | PASS (3) | PASS (3) |
| 3-7 UAT scenarios | PASS (6) | PASS (4) |
| AC derived from UAT | PASS | PASS |
| Right-sized (1-3 days) | PASS (~2 days) | PASS (~1 day) |
| Technical notes / constraints | PASS | PASS |
| Dependencies tracked | PASS | PASS (US-GUIP-1) |
| Outcome KPIs | PASS (K1, K2) | PASS (K3) |
| `job_id` (J-OPS-009) and Elevator Pitch | PASS | PASS |

**DoR status: PASSED for US-GUIP-1 and US-GUIP-2.** Q1-Q3 are ruled (see User rulings). The per-wave peer review was not run (no review agent dispatched in this run); the consolidated review fires at the end of DISTILL.

## Wave: DISCUSS / [REF] Wave decisions summary

- D1-D9 locked above; the issue's Direction is the **candidate** (D9), its three rejected alternatives recorded (D7); material design choices go to DESIGN (DQ1-DQ7).
- Scope Assessment: PASS (2 stories, 2 to 3 contexts, about 3 days).
- Walking skeleton: brownfield, slice 01, strategy B.
- Premise grounding: every reproduction step is reachable through `serve` + `deploy` + `workload delete` with the gateway enabled; traced, not executed. The first RED in DISTILL must reproduce it.
- Upstream changes: none (no DISCOVER/DIVERGE). Source corrections are to the issue's framing, not a prior wave.
- Risks: no validated job (J-OPS-009 minted from the issue and code); over-refusal of a legitimate same-id redeploy (D5, scenarios 4 and 5); a safe-but-down hostname after a digest change (Q3, L1); log amplification by a public client (Q2); the check's per-request cost (DQ5).
- Tier-2 expansions triggered (not rendered, per instruction): **`alternatives-considered`** (cross-context complexity: the behaviour spans the gateway, the dataplane identity path and the allocator, and the issue carries three rejected alternatives plus DQ1-DQ2); **`gherkin-scenarios`** (AC ambiguity: the refusal status is shared by US-GUIP-1 and US-GUIP-2 and readers could disagree until Q1 is ruled). Not triggered: multi-stakeholder (2 personas), compliance (no regulatory term), WS strategy D.
