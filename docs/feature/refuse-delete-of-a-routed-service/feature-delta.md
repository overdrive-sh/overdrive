<!-- markdownlint-disable MD024 -->
# refuse-delete-of-a-routed-service: feature delta

Wave: DISCUSS (2026-12-27). Brownfield, cross-cutting (control-plane handlers, CLI, docs). Origin: GH #427 and the Route-withdrawal half of GH #355 (the gateway-status verb stays in #355).

## Wave: DISCUSS / [REF] Persona ID

`ana-platform-engineer` (Ana Moreno), public-exposure and retirement lens (`docs/product/personas/ana-platform-engineer.yaml`, journey `docs/product/journeys/retire-a-workload.yaml`). No persona change.

## Wave: DISCUSS / [REF] JTBD one-liner

When Ana retires a Service that is published on a public hostname, she wants the platform to stop her from deleting it while a Route still names it and to give her a CLI verb to withdraw the Route, so the hostname never reaches a stranger's workload and she never leaves the `overdrive` CLI. Jobs: **J-OPS-009** (public hostname bound to its Service; outcome clause amended in `jobs.yaml`) and **J-OPS-008** (delete a workload). No new job.

## Wave: DISCUSS / [REF] Locked decisions

| ID | Decision | Date | Status |
|---|---|---|---|
| D1 | Deleting a Service that a public Route names is refused with 409. Reverses workload-deletion R3. Cascading the delete to the Route was considered and rejected: a delete must not silently remove public exposure. | 2026-12-27 | User ruling |
| D2 | The Route-set check and the deletion write are one guarded transaction (check-and-act atomic, `.claude/rules/rust.md`). A Route declared concurrently with a delete either commits first (the delete is refused) or is itself refused. The Route-admission check of D3 is part of the same guarded transaction: the workload head it reads and the Route-set write it gates are one atomic act. | 2026-12-27 | User ruling |
| D3 | Declaring a Route is refused unless the workload id it names is a Declared Service that exposes the named listener. Refused targets: an id that was never declared, a Deleting workload, a Deleted workload, a non-Service workload (for example a Job), and a Service that does not expose the named listener. The same check applies to a replacement of the live Route. | 2026-12-27 | User ruling (widened the same day from "Deleting only") |
| D4 | The Route-withdrawal CLI verb lands before or with the refusal, never after. No new server endpoint: the verb calls the existing `ApiClient::withdraw_route` (R-53) with the same trust handling and typed errors as the other commands. | 2026-12-27 | User ruling (intake) |
| D5 | Scope: the gateway-status verb, #425, #424 and lifting #352 are out. | 2026-12-27 | User ruling (intake) |
| D6 | **Strict only.** The reference between a Route and its Service is enforced on both sides: a Route cannot be declared for a Service that is not Declared (D3) and a Service a Route names cannot be deleted (D1). There is no loose mode: no `--keep-routes` or detach flag, no per-Route policy field, no node-wide setting. | 2026-12-27 | User ruling |

### D6 alternatives considered

Evidence: `docs/research/gateway/route-to-service-reference-integrity-comprehensive-research.md` (AWS ALB is the documented strict precedent, Gateway API the loose one, Heroku the cascade one).

| Alternative | Verdict | Why |
|---|---|---|
| Loose, Kubernetes / Gateway-API style: allow the delete, leave a dangling Route, re-resolve the Service by name (GH #425) | Rejected | A delete must not silently remove public exposure. Once in-place Service updates exist (rolling deploys GH #64, revision tracking GH #180, GH #400) a spec change no longer goes through delete, so strict costs nothing in the normal update workflow. This is a policy choice, not forced by binding: an Overdrive Route already stores the Service by name (`ServiceListenerReference`: workload id, port, protocol); the VIP is only the gateway's cached lookup key into the BPF service map. |
| Warn-and-confirm, or an opt-in loose flag | Rejected for now | Unrequested scope. It can be added later without breaking anything, because it only relaxes a refusal. |
| Cascade: delete the Route with the Service | Rejected | See D1 (Heroku shape). |

#425 stays out of scope (D5).

No PROPOSED decisions are added; every open choice is an OPEN QUESTION below.

## Wave: DISCUSS / [REF] Grounding (production premise)

Traced in the code, not designed here.
- `delete_workload` reads `routes_naming` (the `public-ingress/route-set` row, `handlers.rs:1478`) *before* its guarded commit and lists the ids in its output; it never refuses (R3). The read is outside the commit, which is the check-and-act gap D2 closes.
- `submit_route` (`handlers.rs:2387`) validates only the Route's shape and reads no workload head: it applies the Route through the gateway Route owner. Today a Route can therefore name a never-declared id, a Deleting or Deleted workload, or a non-Service workload such as a Job, and each produces exactly the dangling Route this feature removes. D3 closes all of them.
- A Route names its Service by name (`ServiceListenerReference`: workload id, port, protocol). It does not bind to the Service's VIP. The gateway caches the resolved frontend (VIP and port) as its lookup key into the BPF service map; that cache is why a Route to a deleted Service answers 503 and then 502 once another workload takes the freed VIP, and it is the subject of #425 (out of scope).
- `withdraw_route` (`handlers.rs:2446`) is `DELETE /v1/routes/{id}`: 200 `Withdrawn`, 200 `Unchanged` when no Route is declared, 409 when a different Route id is live (`WithdrawIdMismatch`), 409 `gateway_disabled`, 400 on a malformed id, 503 when the Route owner is gone. `ApiClient::withdraw_route` has no production caller by ruling R-53.
- Routes are declared through `overdrive deploy route.toml` (`deploy_resource`, `[route]` document); no other CLI verb touches Routes. One Route per node (#352).
- Today's delete output line `Routes still declared (not withdrawn): <ids>` and the docs limitation "No CLI verb withdraws a Route" (`website/content/docs/how-to/delete-a-workload.mdx:172`) both end with this feature.
- Production path to the state D1 removes: `overdrive deploy pay-api.toml`, `overdrive deploy route.toml`, `overdrive workload delete pay-api` (grounded; reachable on a gateway-enabled node).

## Wave: DISCUSS / [REF] User stories

All stories are drivable through `overdrive serve`, `overdrive deploy` and the `overdrive` CLI. None is `@infrastructure`.

### US-RDR-1: Withdraw a public Route from the CLI

`job_id: J-OPS-009`

**Problem.** Ana Moreno published `pay-api` at `pay.example.test` with `overdrive deploy route.toml`. To take the hostname down she has to open `~/.overdrive/operator`, hand-pass `ca.pem`, `client.pem` and `client-key.pem` to `curl` and call `DELETE /v1/routes/public-api`. Every other operation is an `overdrive` verb.

**Solution.** One CLI verb withdraws the Route by id, with the trust handling and typed errors of the other commands. Verb shape per OQ-1; the text below uses the recommended `overdrive route withdraw <ID>`.

#### Elevator Pitch
- **Before:** Ana withdraws a Route with `curl --cacert ca.pem --cert client.pem --key client-key.pem --request DELETE "$(cat endpoint)/v1/routes/public-api"`.
- **After:** run `overdrive route withdraw public-api` -> sees `Route 'public-api' withdrawn.` then `Endpoint: https://127.0.0.1:7001`.
- **Decision enabled:** Ana can end a hostname's public exposure from the CLI and then decide to delete or replace the Service behind it.

#### Domain examples
1. Happy path: `public-api` is declared for `pay-api`; `overdrive route withdraw public-api` prints `Route 'public-api' withdrawn.`; `curl https://pay.example.test/` is now refused at connect, because the gateway unbinds its public listener when the last Route is withdrawn (status: `listener_bound:false`, `route_absent`).
2. Already gone: no Route is declared; the same command prints `Route 'public-api' was already withdrawn.` and exits 0.
3. Wrong id: Route `public-api` is live; `overdrive route withdraw docs-site` is refused (server 409), prints the server's message, exits non-zero, `public-api` still serves.
4. Gateway disabled: node started without `--gateway-*` flags; the command prints the `gateway_disabled` error and exits non-zero.

#### Acceptance criteria (UAT)
- [ ] AC1.1 Withdrawing the live Route prints `Route '<id>' withdrawn.` and `Endpoint: <endpoint>`, exits 0, and a request for its hostname is no longer routed.
- [ ] AC1.2 With no Route declared, the command prints `Route '<id>' was already withdrawn.` and exits 0 (matches the server's `Unchanged`; OQ-4).
- [ ] AC1.3 A different Route's id is refused with the server's 409 message; exit non-zero; the live Route is untouched.
- [ ] AC1.4 A gateway-disabled node answers `gateway_disabled`; exit non-zero.
- [ ] AC1.5 A malformed id is refused with the server's validation message; exit non-zero. The CLI does not pre-validate (R-53: the disabled check stays observable before the id is parsed).
- [ ] AC1.6 Transport failure and untrusted-endpoint errors use the existing `CliError` rendering, identical to `deploy`; the endpoint comes from `~/.overdrive/config` only.

#### Outcome KPIs
Who: platform engineers withdrawing a Route. Does what: do it with one `overdrive` command instead of hand-built `curl`. By how much: 0 documented procedures that need `curl` for Route withdrawal (today 2: the delete how-to and the expose how-to). Measured by: docs grep and the CLI acceptance test. Baseline: 2.

### US-RDR-2: Refuse to delete a Service a Route names

`job_id: J-OPS-008` (with J-OPS-009)

**Problem.** Ana deletes `pay-api` while Route `public-api` names it. The Route stays declared by name, the gateway's cached frontend for it goes stale, and the hostname answers 503, then 502 once another workload takes the freed VIP. The delete output mentions the Route only after the delete is irreversible.

**Solution.** The delete is refused while any Route names the workload; the error names each Route and says how to withdraw it. Check and write are one guarded transaction (D2).

#### Elevator Pitch
- **Before:** `overdrive workload delete pay-api` prints `Deleting workload 'pay-api'.` then `Routes still declared (not withdrawn): public-api`, and the hostname dangles.
- **After:** run `overdrive workload delete pay-api` -> sees the refusal naming `public-api` and the withdraw command (text per OQ-2), exit non-zero, `workload describe pay-api` unchanged; after `overdrive route withdraw public-api` the same delete prints `Deleting workload 'pay-api'.`
- **Decision enabled:** Ana decides whether to end the public exposure before retiring the Service, instead of discovering a dangling hostname afterwards.

#### Domain examples
1. Refused: `pay-api` (Service) and Route `public-api` -> 409, message names `public-api`, nothing changed (not Deleting, VIP and allocations intact).
2. After withdrawing: the same delete proceeds exactly as in workload-deletion.
3. Unrelated Route: Route `public-api` names `docs-site`; `overdrive workload delete pay-api` proceeds, no Route line.
4. Concurrent: `overdrive deploy route.toml` (naming `pay-api`) races `overdrive workload delete pay-api`; exactly one wins, and the loser is refused with its own message (D2).

#### Acceptance criteria (UAT)
- [ ] AC2.1 A delete of a workload named by a Route is refused (409), names the Route id (one Route until #352; see DESIGN Changed Assumptions), nothing is written, and the workload stays `Declared` with its allocations running.
- [ ] AC2.2 After the Route is withdrawn, the same delete is accepted and runs as before.
- [ ] AC2.3 A Route naming another workload does not affect the delete.
- [ ] AC2.4 The refusal applies with and without `--detach` and with or without `--volumes` (ordering against the `volume_requires_flag` refusal per OQ-5). There is no flag or setting that lets the delete proceed while a Route names the workload (D6).
- [ ] AC2.5 A delete and a Route declaration naming the same workload, issued concurrently, never both succeed: either the delete is refused or the Route is refused (D2). Evidence: deterministic interleaving tests of both orders (superseded: see DESIGN Changed Assumptions).
- [ ] AC2.6 The accepted delete output and response no longer carry `Routes still declared (not withdrawn)` or a `routes` list (OQ-3).
- [ ] AC2.7 `describe`, a repeat delete of an already-`Deleting` workload and the delete of a workload with no Route are unchanged (OQ-6 for the repeat case).

#### Outcome KPIs
Who: operators deleting Services. Does what: never leave a dangling Route through a delete. By how much: 0 dangling Routes created by `workload delete` (today: every delete of a routed Service creates one). Measured by: acceptance and conformance test through `run_server`. Baseline: 100% of routed deletes.

### US-RDR-3: Refuse a Route whose target is not a Declared Service

`job_id: J-OPS-009`

**Problem.** Ana's `pay-api` is Deleting, or was deleted, or never existed under that id, or the id names a Job. A scripted `overdrive deploy route.toml` that names it is accepted today: `submit_route` checks only the Route's shape. It publishes a hostname for something that is not a running Service and creates exactly the dangling Route D1 removes.

**Solution.** Declaring a Route is refused unless its workload id is a Declared Service exposing the named listener (D3); the Route set is unchanged. The check and the Route-set write are in the same guarded transaction as US-RDR-2 (D2). A Service must be deployed before a Route names it.

#### Elevator Pitch
- **Before:** `overdrive deploy route.toml` for a Deleting, Deleted, undeclared or non-Service target prints `Route 'public-api' declared.`
- **After:** run `overdrive deploy route.toml` -> sees a refusal that names the workload and says why it cannot be named (text per OQ-2), exit non-zero; the Route set is unchanged.
- **Decision enabled:** Ana knows the hostname was not published and fixes the cause: deploys the Service first, waits for the delete to finish and redeploys it, or corrects the id.

#### Domain examples
1. Deleting: `pay-api` is Deleting (volume still erasing); Route naming it -> refused, Route set unchanged.
2. Never declared: Route names `pay-apii` (typo); refused, the message names the id.
3. Deleted: `pay-api` was deleted and not redeployed; Route naming it -> refused.
4. Non-Service: `nightly-report` is a Job; Route naming it -> refused.
5. Missing listener: `pay-api` is a Declared Service that exposes port 8080; Route names its port 9090 -> refused.
6. Declared: `pay-api` is Declared and exposes the listener; the Route is accepted as today.
7. Same-id redeploy: `pay-api` was deleted, deployed again, is Declared; the Route is accepted.
8. Race: see AC2.5.

#### Acceptance criteria (UAT)
- [ ] AC3.1 A Route naming a Deleting workload is refused; the Route set and gateway state are unchanged.
- [ ] AC3.2 A Route naming a workload id that was never declared is refused; the Route set is unchanged.
- [ ] AC3.3 A Route naming a Deleted workload is refused; the Route set is unchanged.
- [ ] AC3.4 A Route naming a non-Service workload (a Job) is refused; the Route set is unchanged.
- [ ] AC3.5 A Route naming a Declared Service but a listener it does not expose is refused; the Route set is unchanged.
- [ ] AC3.6 A Route naming a Declared Service and a listener it exposes is accepted as today (201/200 outcomes unchanged).
- [ ] AC3.7 Replacing the live Route with one whose target fails any of AC3.1 to AC3.5 is refused and the existing Route stays live.
- [ ] AC3.8 After the delete completes and the id is deployed again, a Route naming it is accepted.

Eight ACs share one admission check and one refusal path, so they are parametrized over the target class at DISTILL; the scenario count is still within one guard.

#### Outcome KPIs
Who: operators declaring Routes. Does what: cannot publish a hostname for a target that is not a Declared Service. By how much: 0 Routes naming a non-Declared, non-Service target at any observation. Measured by: the deterministic interleaving tests of AC2.5 and the per-class acceptance tests (superseded: see DESIGN Changed Assumptions). Baseline: unguarded (any id is accepted).

## Wave: DISCUSS / [REF] Definition of Done

1. Every AC passes in tests that drive the production composition in-process (`run_server`, never the binary); the journey `delete -> refused -> route withdraw -> delete` runs through the server's public API in `tests/conformance`, and the `route withdraw` verb is tested against a scripted control plane in `overdrive-cli` (`testing.md` § "Classify external execution before writing it"; see DESIGN Changed Assumptions).
2. Deterministic interleaving tests for D2 (delete versus Route declare, both orders and the incarnation case; superseded: see DESIGN Changed Assumptions); real-composition conformance test for the two-owner contract (Route set owner and workload head owner) under `tests/conformance` or the owning crate (DESIGN decides).
3. Placement declaration on every new integration test; no `.feature` files.
4. Docs updated at finalize: `how-to/delete-a-workload.mdx` (line 76 Routes line, Limits bullet at 172), `how-to/expose-a-service-publicly.mdx` (curl withdrawal, the recycled-VIP limitation text, and that the Service must be deployed before a Route names it), `reference/cli.mdx` (new verb, delete section line 253), plus a blog post, per `finalize.md`. Current-state prose only.
5. `docs/feature/workload-deletion/feature-delta.md` and `gateway-upstream-identity-pinning/feature-delta.md` known-gap rows (`:602`, `:306`) updated at finalize; #427 closed, #355 commented (verb half delivered, status verb remains).
6. No scope limitation introduced without a tracked issue (see Out of scope).

## Wave: DISCUSS / [REF] Out of scope

- The gateway-status CLI verb: stays in #355 (open).
- #425 (re-resolve a Route's Service by name when its VIP changes): out of scope, and the strict policy of D6 means this feature does not depend on it.
- A loose mode, a `--keep-routes` or detach flag, a per-Route policy field, a node-wide setting, or warn-and-confirm (rejected, D6).
- #424, and lifting the one-Route-per-node limit #352.
- Withdrawing one public raw-TCP exposure without stopping the Service: #380.
- Cascading delete of the Route (rejected, D1).
- Operator authorization on withdraw and delete: #81, #269.

No new scope limitation is introduced; none needs a proposed issue.

## Wave: DISCUSS / [REF] WS strategy

No walking skeleton: `overdrive serve`, `overdrive deploy` and `overdrive workload delete` exist. Each slice is production-drivable on its own; slice 1 is usable value (replaces `curl`), slice 2 is the refusal.

## Wave: DISCUSS / [REF] Driving ports

`overdrive route withdraw` (verb per OQ-1) -> `ApiClient::withdraw_route` -> `DELETE /v1/routes/{id}`; `overdrive workload delete` -> `DELETE /v1/workloads/{id}`; `overdrive deploy <route.toml>` -> `POST /v1/routes`. No new HTTP endpoint (D4); the 409 body for the refusals is DESIGN's contract to pin.

## Wave: DISCUSS / [REF] Pre-requisites

Existing: R-53 `ApiClient::withdraw_route`, ADR-0381/0382 guarded workload head transitions, the `public-ingress/route-set` row and its owner task. Gateway enabled on the node for any Route work.

## Wave: DISCUSS / [REF] Story map and slice prioritization

Backbone: declare Route -> (see Route named) -> withdraw Route -> delete Service.

| Slice | Stories | Outcome | Priority |
|---|---|---|---|
| 01 Route withdrawal verb | US-RDR-1 | Operator ends public exposure from the CLI | 1: value alone; prerequisite for slice 2 (D4) |
| 02 Refusal and guard | US-RDR-2, US-RDR-3 | A routed Service cannot be deleted; a Route can name only a Declared Service; one transaction | 2: depends on slice 1; US-2 and US-3 share the guard and cannot be split without a window where the race stays open |

Scope assessment: PASS, 3 stories, 3 contexts (CLI, workload handlers, Route set owner), about 3 to 4 days (D3's wider admission check adds per-class tests, not a context). Slice briefs in `slices/`.

## Wave: DISCUSS / [REF] Outcome KPIs

Per story above. Guardrail: delete of an unrouted workload and every existing deploy/describe output stay byte-identical (excluding the removed Routes line).

## Wave: DISCUSS / [REF] DoR validation (9 items)

| # | Item | Evidence |
|---|---|---|
| 1 | Problem in domain language | Each story's Problem names Ana, `pay-api`, `public-api`, the curl and dangling-Route pain |
| 2 | Persona specific | Ana Moreno, `ana-platform-engineer.yaml` |
| 3 | 3+ domain examples with real data | 4, 4, 8 examples above |
| 4 | UAT in G/W/T style, 3-7 scenarios | 6, 7, 8 ACs are scenario-level (US-RDR-3's eight are one admission check parametrized over target class); Gherkin is written at DISTILL from them (project forbids `.feature` files) |
| 5 | AC derived from UAT | AC1.x to AC3.x |
| 6 | Right-sized | Slice 1 about 1 day; slice 2 about 2 to 3 days |
| 7 | Technical notes and constraints | Grounding section; D2 atomicity; R-53; no new endpoint |
| 8 | Dependencies resolved or tracked | Slice 2 depends on slice 1 (D4); all else exists; open questions listed below, none blocks DESIGN |
| 9 | Outcome KPIs measurable | KPI blocks per story with baseline and method |
| + | job_id traceability | US-RDR-1: J-OPS-009; US-RDR-2: J-OPS-008; US-RDR-3: J-OPS-009 (all in `jobs.yaml`) |
| + | Elevator Pitch per story | present, each with an exact command and output |

## Wave: DISCUSS / [REF] Open questions

**OQ-1 CLI verb shape and placement.**
Context: Routes are declared with `overdrive deploy route.toml`; existing groups are `job`, `workload`, `node`, `cluster`. The #355 status verb will also need a home.
Problem: pick a verb that is discoverable from the 409 error and consistent.
Options: (a) new group `overdrive route withdraw <ID>`; (b) `overdrive workload ...` is wrong (a Route is not a workload); (c) `overdrive deploy --withdraw route.toml` (symmetric with deploy, but overloads deploy and needs a file for an id); (d) `overdrive gateway route withdraw <ID>` (groups with a later `gateway status`, longer).
Recommendation: (a). Withdraw takes the id because the server takes the id and the 409 error names ids. A later `gateway status` can be its own group under #355.

**OQ-2 Exact error and output text.**
Context: the CLI renders the server's `ErrorBody.message`.
Problem: the operator needs to learn which Route and which command.
Recommendation (DESIGN pins the wire shape; this is the operator-facing text): delete refusal `workload 'pay-api' is named by Route 'public-api'. Withdraw it first: overdrive route withdraw public-api` (one Route id until #352; the several-ids form is not implemented, see DESIGN Changed Assumptions); Route-admission refusals, one per target class: `workload 'pay-api' is being deleted; a Route cannot name it`, `workload 'pay-apii' is not declared; deploy the Service before declaring a Route that names it`, `workload 'pay-api' was deleted; ...`, `workload 'nightly-report' is not a Service; a Route can name only a Service`, `Service 'pay-api' does not expose listener 9090`. Withdraw success `Route 'public-api' withdrawn.`, replay `Route 'public-api' was already withdrawn.`, each followed by `Endpoint: <endpoint>` as in `deploy`. Error code names left to DESIGN; clients branch on `error`, not the message.

**OQ-3 Remove the `Routes still declared (not withdrawn)` output and `routes` response field.**
Context: after D1 a delete can be accepted only with no naming Route, except Routes declared in the race the guard refuses, so the list is always empty.
Options: remove the line and the field; keep an always-empty field for wire stability.
Recommendation: remove both, single cut (greenfield; no deprecation). DESIGN pins the wire change, including the OpenAPI spec.

**OQ-4 Withdrawing an unknown or already-withdrawn id.**
Context: server today returns 200 `Unchanged` when no Route is declared and 409 when a different Route is live. Not 404.
Options: keep (idempotent success on empty, 409 on mismatch); add a 404.
Recommendation: keep the server unchanged (D4: no new server behaviour); the CLI renders `Unchanged` as `was already withdrawn`.

**OQ-5 Order of refusals in `workload delete`.**
Context: a routed Service with a volume and no `--volumes` hits two refusals.
Options: Route first; volume flag first.
Recommendation: Route first, because it is the one that cannot be fixed by retyping the command, and an operator who withdraws the Route should not then be refused for the flag. DESIGN confirms against the guarded-transaction order.

**OQ-6 Repeat delete of an already-Deleting workload.**
Context: a workload that went Deleting before this feature (or via a path D2 cannot exclude) may still be named by a Route. A repeat delete is `already_deleting` and writes nothing.
Problem: should the Route refusal also apply to a repeat delete?
Options: repeat delete stays `already_deleting` and writes nothing; a repeat delete is refused while a Route names the workload.
Recommendation: unchanged (`already_deleting`); the guard governs only the Declared -> Deleting transition. DESIGN confirms and records.

**OQ-7 Route row exists while the gateway is disabled.**
Context: `withdraw_route` answers `gateway_disabled` on a node started without the gateway flags, while `delete_workload` reads the Route-set row from the store regardless. If a Route was declared and `serve` restarts without the flags, delete is refused and withdraw is refused: no CLI way out.
Problem: premise not confirmed reachable (depends on whether the row persists across such a restart and whether the delete check should count it). Per `development.md` "Ground the premise", DESIGN must trace this and propose.
Options: delete counts only Routes when the gateway is enabled; withdraw works on the stored row regardless; the remedy is restarting with the flags.
Recommendation: DESIGN traces and proposes; if reachable, the remedy must be drivable through the CLI (restart `serve` with the flags is acceptable if stated in the error).
Resolved by: user ruling 2026-12-27, recorded in DESIGN Open questions (the state is not production-reachable; no mechanism, no test obligation).

All seven were OPEN for DESIGN to present to the user. Resolution map: OQ-1 DDD-5; OQ-2 DDD-4 and the pinned wire table (DESIGN Interface contracts); OQ-3 DDD-4; OQ-4 DDD-5 (server unchanged); OQ-5 DDD-1; OQ-6 DDD-1; OQ-7 the 2026-12-27 user ruling (DESIGN Open questions).

## Wave: DISCUSS / [REF] Wave decisions summary

D1 to D6 locked (D3 covers Route admission for any non-Declared-Service target; D6 is strict only, with alternatives recorded above). Slices 01 (verb) then 02 (refusal and guard). Journey `retire-a-workload.yaml` step 6 added; `jobs.yaml` J-OPS-009 outcome amended. Open questions OQ-1 to OQ-7 for DESIGN to present to the user; OQ-7 is the material one. No scope limitation added, no issue proposed. DIVERGE absent: this wave was scoped from the issues, per intake.

## Changed Assumptions

Quoted verbatim from `docs/feature/workload-deletion/feature-delta.md` (Decisions):

> - **R3, Routes.** Left untouched and named in the delete output.

And the matching resource-table row (`:88`): "Public L7 Route naming the workload ... untouched; gateway answers `ServiceAbsent` ... **leaves** (R3): left declared, named in the delete output (S04)".

**Reversed (user ruling 2026-12-27, D1).** A Route that names a workload now blocks its delete: the delete is refused (409) until the operator withdraws the Route; a delete never changes the Route set. The delete output no longer names Routes (OQ-3). Knock-on corrections: `gateway-upstream-identity-pinning` feature-delta "Correction (2026-12-27)" said refusal "will" remove the new-VIP case at the operator level; it does so only for deletes after this feature ships. The "Route admission is unchanged" sentence in workload-deletion DD-9 is superseded by D3: Route admission requires a Declared Service. Existing artifacts stay as history until finalize updates them.

---

# DESIGN (Morgan, 2026-12-27) — decisions accepted

> Status: **Accepted** (user, 2026-12-27: DDD-1 to DDD-5; Formal protocol model Not applicable; deterministic interleaving tests in place of a seeded `overdrive-sim` scheduler). ADRs: [0424](../../product/architecture/adr-0424-a-workload-that-a-public-route-names-cannot-be-deleted.md), [0425](../../product/architecture/adr-0425-a-route-is-admitted-only-for-a-declared-service-that-exposes-its-listener.md), [0426](../../product/architecture/adr-0426-the-route-and-workload-guards-are-store-transactions-each-requiring-the-key-the-other-writes.md). Paradigm: object-oriented (CLAUDE.md). Style: the existing modular monolith, ports-and-adapters; this design adds no crate, no process, no store primitive.

## Wave: DESIGN / [REF] Grounded premises

| # | Premise | Evidence (production path) |
|---|---|---|
| P1 | The delete's Route read is outside its commit | `delete_workload` calls `routes_naming` (`handlers.rs:1532`) before `decide_and_commit_delete`, whose txn is `[Require(head), Put revision, Put head]` (`:1441-1454`) |
| P2 | The Route-set owner writes with a plain `put`, after its own read | `PublicRouteSetOwner::write` calls `intent.put` (`route_set.rs:151-157`); `apply` reads then writes (`:159-175`) |
| P3 | `Require` may name a key the batch does not write, is evaluated against state at write-transaction begin, redb writes are serial | `intent_store.rs:142-166`; `redb_backend.rs:357-375`; tests `txn_require.rs` |
| P4 | A Declared head pins the spec: a differing resubmit is `Conflict`; head bytes change only on a delete transition (Declared to Deleting) or a new incarnation. Head bytes never recur for one id: `generation` is monotone for the life of the id (`lineage.rs:259-261`), the delete writes `generation + 1` (`handlers.rs:1357`), a redeploy over a `Deleted` head writes `prior.generation + 1` (`handlers.rs:1065-1068`), and the revision hash covers the generation. `Require(head bytes)` therefore has no ABA across Declared, Deleting, Deleted and redeploy. The body row `IntentKey::for_workload(id)` is written only in the same guarded transaction as the head: create writes body, kind, revision and head in one `txn` (`handlers.rs:641-655`), and deletion completion deletes the body and rewrites the head in one `txn` (`complete_workload_deletion.rs:91-103`); no other production writer exists. A body read after the head therefore either belongs to the head read or implies the head has since changed | `decide_submit` (`handlers.rs:874-882`); stop writes only `/stop`, restart only `/generation` (`:1659-1676`, `:1773-1783`) |
| P5 | The gateway already has the Declared-head, Service and listener resolution, collapsing head classes to `ServiceAbsent`. It reads the body row first and the head second (`frontend.rs:71-79`), the wrong order for a guard whose `Require` pins the head: a body read before the head can belong to an older incarnation than the head | `IntentServiceFrontendResolver` (`frontend.rs:33-98`) |
| P6 | The Route set is a singleton (`PublicRouteSetV1 { route: Option<Route> }`), so at most one Route names a workload until #352 lifts it | `public_ingress.rs`, ADR-0221; `routes_naming` today returns a sorted `Vec` and returns `Option<RouteId>` under this design |
| P7 | The delete refusal's atomic counterpart for `Deleting`/`Deleted` is already the gateway answering `ServiceAbsent` for a non-Declared head | DD-9 of workload-deletion; `frontend.rs:33-53` |

Production path to every state the design defends: `overdrive deploy pay-api.toml`, `overdrive deploy route.toml`, `overdrive workload delete pay-api` (P1, P2). No state here is test-only.

## Wave: DESIGN / [REF] Decisions

Each decision is accepted (user, 2026-12-27).

| ID | Decision | Rejected alternatives | ADR |
|---|---|---|---|
| DDD-1 | The `Declared` to `Deleting` commit is refused (409) while the Route set names the workload; repeat delete of `Deleting`/`Deleted` unchanged (OQ-6); Route refusal precedes the `--volumes` refusal (OQ-5) | allow + warn; cascade; refuse repeat deletes | 0424 |
| DDD-2 | The Route-set owner admits a Route (declare, replace) only for a `Declared` Service exposing the listener, classified from a head-first read, then the body row | check in `submit_route`; check only `Deleting` | 0425 |
| DDD-3 | Atomicity: the delete commit also requires the Route-set row bytes it read; the owner's apply commit requires the head bytes it read and writes via `txn`; no new store primitive | owner-mediated query; shared mutex; merged aggregate; new primitive | 0426 |
| DDD-4 | Wire: a typed 409 `workload_named_by_route` for the delete refusal, one 409 `route_target_refused` for every admission refusal; remove `routes` from the delete response and event (OQ-3) | structured Route-id field on `ErrorBody`; one error code per target class; keep an always-empty `routes` | none (interface contract) |
| DDD-5 | CLI: `overdrive route withdraw <ID>` (OQ-1), rendering per OQ-2/OQ-4, server unchanged | `workload`-group verb; `deploy --withdraw`; `gateway route withdraw` | none (interface contract) |

## Wave: DESIGN / [REF] Existing-system analysis and reuse (principle: extend over create)

Contract shape per component (effect-isolation mandate): *bounded-change* = declared mutation set; *pure* = return-only.

| Component | Action | Why no alternative | Contract shape and assertion mechanism |
|---|---|---|---|
| `IntentStore::txn` / `TxnOp::Require` (`intent_store.rs`) | REUSE, unchanged | P3 covers both guards | bounded-change; existing `txn_require` acceptance tests and the stop and restart tests, which already exercise a `Require` on a key the batch does not write |
| `handlers::decide_and_commit_delete` / `routes_naming` | EXTEND | the delete decision already owns the head read and commit | bounded-change: the delete commit writes `{revision key, head key}` only, requires `{head, route-set key}`; a refusal writes nothing; the Route-set row is byte-identical after every delete |
| `handlers::delete_workload`, `api::DeleteWorkloadResponse`, `api::DeleteEvent::Accepted`, CLI `DeleteOutput`, `render::delete_routes_line` | EXTEND (remove the `routes` field and line) | single cut, greenfield | wire/OpenAPI change; openapi `check` gate |
| `gateway::route_set::PublicRouteSetOwner::apply`, `PublicRouteSetError` | EXTEND | already the single serialized writer of the row (ADR-0221, 0222) | bounded-change: apply writes the one key `public-ingress/route-set` only through a `txn` requiring the named workload's head bytes; a refusal and `Unchanged` write nothing; tested through the production owner |
| `gateway::frontend::IntentServiceFrontendResolver` read of head, body, listener | EXTEND: one read function returning `(head bytes, classification)`: head first, then for a `Declared` head the body row, then the kind and listener check. The owner's admission and the resolver both call it; the owner `Require`s exactly the head bytes returned, the resolver ignores them. The resolver's read is reordered to head first, and it still reports `ServiceAbsent` / `TargetNotService` / `ListenerAbsent` unchanged. The function covers head, declaration and listener only. The resolver's `spec_digest` and `assigned_vip` step stays in the resolver: a freshly deployed Service with no VIP yet must still be admissible | two classifiers would let admission and serving drift (P5, `rust.md` SSOT) | the classification is pure over `(head bytes, body bytes, reference)` after the reads; the read order is pinned below; crafter decides module placement. The resolver's existing tests seed the body row and a head, and keep working after the swap to head first |
| `handlers::submit_route`, `route_set_error` | EXTEND (map the new error variants) | | pure mapping; table-driven test over variants |
| `handlers::withdraw_route`, `ApiClient::withdraw_route` | REUSE, unchanged (D4) | | |
| CLI: `Command::Route(RouteCommand)`, `commands::route::withdraw`, `render::route_withdrawn` | CREATE NEW | no existing verb touches a Route besides `deploy` (a file, not an id); OQ-1 rejected overloading `deploy` | `commands::route::withdraw` is one `ApiClient` call; no state |
| New store primitive, new crate, new port | none | P3 | |

## Wave: DESIGN / [REF] Component decomposition and C4

Components touched: operator CLI (`overdrive-cli`), control-plane handlers (`overdrive-control-plane`), Route-set owner (`overdrive-gateway`), the IntentStore (`overdrive-store-local`). No new container.

```mermaid
C4Context
  title System Context — Route withdrawal and reference integrity
  Person(ana, "Platform engineer", "Retires Services and manages the public Route")
  System(od, "Overdrive node", "Control plane, Route-set owner, public gateway")
  System_Ext(client, "Public client", "Requests the Route's hostname")
  Rel(ana, od, "Withdraws a Route and deletes a Service through the CLI")
  Rel(client, od, "Requests the public hostname over HTTPS")
```

```mermaid
C4Container
  title Container — changed components only
  Person(ana, "Platform engineer")
  Container(cli, "overdrive CLI", "Rust, clap", "route withdraw, workload delete, deploy")
  Container(cp, "Control-plane handlers", "axum", "delete_workload, submit_route, withdraw_route")
  Container(owner, "Route-set owner", "tokio task in overdrive-gateway", "Serializes Route apply and withdraw; admits the target")
  ContainerDb(store, "IntentStore", "redb", "Workload heads, public-ingress/route-set row")
  Rel(ana, cli, "Runs verbs through")
  Rel(cli, cp, "Calls over mTLS HTTPS")
  Rel(cp, store, "Commits the delete as a guarded transaction in")
  Rel(cp, owner, "Sends apply and withdraw commands to")
  Rel(owner, store, "Reads heads and commits the Route set as a guarded transaction in")
```

## Wave: DESIGN / [REF] Interface contracts (pinned)

### Store contract (DDD-3)

No change to `IntentStore` or `TxnOp`. The contract the two sides rely on, in terms of the existing `Require`: a batch holding `Require(k, v)` for a key `k` it does not write commits only if `k` holds exactly `v` (`None` = absent) at write-transaction begin, before any write; otherwise `Ok(Conflict)`, nothing written. Both guards below depend on exactly this and on nothing else.

**Delete commit** (the `Declared` branch of `decide_and_commit_delete`), per attempt: read the head (bytes and decode, as today); read the row `IntentKey::public_route_set()` (bytes or absent) and decode it (an undecodable row is the existing typed `RouteDecode` 500, fail closed, never "no Route"); if it names the workload, refuse (below) with nothing written; else apply the `--volumes` refusal as today; else `txn([Require(head key, head bytes read), Require(route-set key, route-set bytes read or None), Put(revision key), Put(head key)])`. `Conflict` re-reads and re-decides; the attempt budget is the existing `GUARDED_TRANSITION_ATTEMPTS` (2). Either `Require` can cause a `Conflict` (a head change or a Route-set row change), so an exhausted budget on the delete answers 409 `conflict` with the message `workload '<id>' or the public Route set changed while the delete was being committed; retry`, a delete-only constructor beside `conflicting_transition`, which keeps its head-only text for stop and restart (they `Require` only the head). The Route-set row is read only in the `Declared` branch (OQ-6: `Deleting` and `Deleted` answer as today without reading it).

**Route apply commit** (`PublicRouteSetOwner`), one owner turn: read the Route-set slot; if it holds a Route with a different id, `OccupiedByDifferentRoute` as today (slot precedence unchanged); if the slot holds an equal Route, return `Unchanged` with nothing written and no head read; otherwise (empty slot, or the same id with a different Route) admit the target, then `txn([Require(head key of the named workload, head bytes read), Put(route-set key, new set bytes)])`. A `Conflict` re-reads the slot and the head and re-decides until decided. Each `Conflict` means the named workload's head bytes changed, and head bytes change only by an operator-paced delete or create commit (P4, never recurring), so the loop has no attempt budget, no `TargetContended` variant and no wire row for it. The owner's commit does not require the Route-set row: the owner's task is the row's only writer (withdraw runs in the same task; boot's `put_if_absent` precedes the first command).

**Admission read (pinned).** One read function returns `(head bytes, classification)` for the named workload `W` and the Route's `ServiceListenerReference`. It reads, in this order: (1) the head row `IntentKey::for_workload_head(W)`, bytes and decode, **first**; (2) for a `Declared` head only, the body row `IntentKey::for_workload(W)`, decoded as the workload-intent envelope; (3) the kind and listener check. The owner `Require`s exactly the head bytes the function returns, never a re-read. The resolver in `gateway::frontend` calls the same function (its current body-then-head order is changed) and ignores the head bytes. The body row is written only in the same guarded transaction as the head (P4), so a body that is not the one the head read in (1) names implies the head bytes changed after (1): the owner's `Require` conflicts and the loop re-decides. No revision row is read. A `Declared` head whose body row is absent means the head moved between the two reads (deletion completion removes the body), so the function re-reads from the head; an absent body under unchanged head bytes, or an undecodable body, is an `Intent` or `Decode` store fault, never a refusal.

Withdraw: unchanged (`put` of the empty set), unguarded.

### Owner errors (`overdrive_gateway::route_set`)

`PublicRouteSetError` gains one variant and keeps the rest:

- `TargetRefused { service: WorkloadId, refusal: RouteTargetRefusal }`

`RouteTargetRefusal` is a closed sum, public in the same module, and is the typed result of the shared classifier: `NeverDeclared` (no head), `Deleting`, `Deleted`, `NotAService` (a Job, a Schedule or any non-Service kind), `ListenerNotExposed { port, protocol }` (the port and protocol of the Route's `ServiceListenerReference`, the same types `ServiceFrontendResolveError::ListenerAbsent` carries). Admission precedence for a `Declared` head: not a Service, then listener not exposed. It stays server-side: the wire carries one code.

### Control-plane error and wire (DDD-4)

`ControlPlaneError` gains `WorkloadNamedByRoute { workload_id: WorkloadId, route: RouteId }` and `RouteTargetRefused { service: WorkloadId, refusal: RouteTargetRefusal }`; `route_set_error` maps `TargetRefused` to the latter. `routes_naming` returns `Option<RouteId>` (the Route set holds at most one Route, P6). Never flatten to `Internal` or a bare string at this boundary (`rust.md`). All bodies are the existing `ErrorBody { error, message, field: None }`; no field is added to `ErrorBody` (the message carries the id; clients branch on `error`). Texts below are the operator-visible contract (OQ-2); an implementation changes them only with the user.
| Endpoint, condition | Status | `error` | `message` |
|---|---|---|---|
| `DELETE /v1/workloads/{id}`, a Route names it | 409 | `workload_named_by_route` | `workload 'pay-api' is named by Route 'public-api'. Withdraw it first: overdrive route withdraw public-api` |
| `DELETE /v1/workloads/{id}`, `Require` conflicts on both attempts | 409 | `conflict` | `workload 'pay-api' or the public Route set changed while the delete was being committed; retry` |
| `POST /v1/routes`, never declared | 409 | `route_target_refused` | `workload 'pay-apii' is not declared; deploy the Service before declaring a Route that names it` |
| `POST /v1/routes`, `Deleting` | 409 | `route_target_refused` | `workload 'pay-api' is being deleted; a Route cannot name it` |
| `POST /v1/routes`, `Deleted` | 409 | `route_target_refused` | `workload 'pay-api' was deleted; deploy the Service before declaring a Route that names it` |
| `POST /v1/routes`, not a Service | 409 | `route_target_refused` | `workload 'nightly-report' is not a Service; a Route can name only a Service` |
| `POST /v1/routes`, listener missing | 409 | `route_target_refused` | `Service 'pay-api' does not expose listener 9090/tcp` |

Status choice: every refusal is 409 (the request is well-formed and conflicts with current state; 400 is reserved for shape, 404 for a missing path resource). `openapi` responses for both operations already list 409; the schema text is updated, no new status.

`DeleteWorkloadResponse` loses `routes`; `DeleteEvent::Accepted` loses `routes` (OQ-3: single cut, greenfield). Regenerate the OpenAPI document (`cargo run -p overdrive-control-plane --bin openapi -- generate`, run on metal) and `check` it.

### CLI contract (DDD-5; OQ-1, OQ-2, OQ-4)

- `Command::Route(RouteCommand)` with `RouteCommand::Withdraw { id: String }`, help text "Withdraw the public Route with this id." Takes the id as a string and does not pre-validate (R-53, AC1.5). `WorkloadCommand::Delete`'s doc comment drops "Routes naming the workload stay declared".
- `overdrive_cli::commands::route::withdraw(WithdrawRouteArgs { id: String, config_path: PathBuf }) -> Result<WithdrawRouteOutput, CliError>`; `WithdrawRouteOutput { route_id: String, outcome: RouteWithdrawOutcome, endpoint: Url }`, following `DeployArgs` / `DeployOutput`. `endpoint` is read from `ApiClient::base_url()`, like `DeployOutput`, `RouteDeployOutput` and `DeleteOutput`, so the rendered `Endpoint:` line matches theirs (including the trailing slash). One `ApiClient::withdraw_route` call; the trust handling and `CliError::HttpStatus` rendering are `deploy`'s. `route_id` is the server's canonical id.
- `render::route_withdrawn(&WithdrawRouteOutput) -> String`: `Route '<id>' withdrawn.` for `Withdrawn`, `Route '<id>' was already withdrawn.` for `Unchanged`, each followed by `Endpoint: <endpoint>`. 409 and 400 bodies render through the existing `CliError::HttpStatus` path (the server message, non-zero exit).
- Removed: `DeleteOutput.routes`, `render::delete_routes_line`, the `Routes still declared` line in `workload_delete_accepted` and `workload_delete_event`.
- Unknown or already-withdrawn id (OQ-4): server unchanged. An empty slot answers 200 `Unchanged`; a different live id answers 409 `conflict` naming both ids. No 404 is added.
- `ApiClient::withdraw_route` (`overdrive-cli/src/http_client.rs:353-364`) already percent-encodes the id: it appends it with `Url::path_segments_mut().push(id)`, which encodes `/`, `?` and `#` inside the one segment. The crafter keeps that call and does not pre-encode the id (double encoding), and the verb passes the operator's string through unchanged. The ApiClient is not modified (D4).

### Conformance projection

None: the Formal protocol model is Not applicable, so no Quint specification and no conformance driver is added for this feature.

### Impact on the workload-deletion conformance driver

`quint_workload_deletion.rs` drives the production `delete_workload` over `ScriptedStore` (a delegating `IntentStore`, lines 329-497). Read against this design: (1) `ScriptedStore::get` delegates to the inner store, so the new Route-set `get` is served; (2) the driver composes no Route-set or gateway configuration (the file's only gateway reference is the observation-port wrapper `gateway_application_status_row`), so the row is absent, the delete reads `None` and adds `Require(route-set key, None)`, which the inner store satisfies; (3) `ScriptedStore::txn` parks the next `txn` holding any `Require` (line 453), and the delete's extra `Require` rides the same single `txn`, so the park and release points are unchanged; (4) no Route-set owner runs, so no second guarded `txn` competes for the one-shot `arm_park`. No driver change is required. DISTILL confirms in `boot_process` that the server config's gateway is `None`. The `specs/quint/workload-deletion/` model is unchanged: the Route-set row is not a modelled variable and, with no Route-set row present, the added `Require` never fails.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Workload head `Declared` to `Deleting` | `delete_workload` commit (ADR-0382) | the delete was accepted and teardown may start | head bytes read; (new) Route-set row bytes read | `Deleting` to `Deleted` completion, stop, restart, describe, the gateway's own serving |
| Route-set row names a Route | `PublicRouteSetOwner` (ADR-0221/0222) | the one public Route is declared | (new) the named workload's head and declaration | withdrawal; the gateway's evaluate and 503/404 behaviour; the Route's generation admission, certified-key and frontend resolution |
| Workload head `Deleting` to `Deleted` | `CompleteWorkloadDeletion` (ADR-0389) | teardown is finished | the staged teardown | any Route read: a `Deleting` workload cannot be named by a Route |

### Gate G-1 — delete refused while a Route names the workload

- **Existing evidence:** ADR-0381/0382/0389; `delete_workload` (`handlers.rs:1524`) to `decide_and_commit_delete` (`:1422`) to the guarded `txn` writing the revision and `Deleting` head (`:1441-1454`); today it reads Routes before the commit (`:1532`) and ignores them (R3).
- **Owner:** the delete handler, in the one commit that writes the `Deleting` head.
- **Promise:** at the instant the head moves to `Deleting`, the Route-set row holds exactly the bytes the handler read, and those bytes name no Route for the workload.
- **Affected state:** the `Declared` to `Deleting` transition only.
- **Failure projection:** Route names it: 409 `workload_named_by_route`, nothing written. Route-set row undecodable: existing typed `RouteDecode` 500 (fail closed, as today). Store fault: existing `Intent`. Commit `Conflict` twice (head or Route-set row changed): 409 `conflict` with the delete-specific message. Duplicate, repeat: `already_deleting` / `already_deleted` (no gate). Disconnect: delete is not cancelled by disconnect (unchanged). Late success: a delete that read a Route-free set and loses the race to a Route apply gets `Conflict`, re-reads, and refuses; it never resurrects.
- **Explicitly unaffected:** `Deleting` to `Deleted` completion; repeat delete; stop and restart (they `Require` only the head and do not touch the Route set); the gateway's serving of other Routes; `describe`.
- **Ordering:** read head, then read Route-set row, then the `--volumes` refusal, then the one `txn`. No new timeout; no deadline is multiplied (the commit has none).
- **Counterexample (why not earlier/broader, e.g. gate at `stop`):** a Stopped Service with a Route is a legitimate state (the Route answers 503 until restart); refusing `stop` would break routine operations. The gate sits at the one irreversible transition.
- **Evidence lane:** unit (`decide_and_commit_delete` with a seeded Route set: refusal, ordering, nothing written); in-process `run_server` tests through the delete handler and CLI; the deterministic interleaving tests below.

### Gate G-2 — Route admission requires a Declared Service exposing the listener

- **Existing evidence:** ADR-0221/0222; `submit_route` (`handlers.rs:2387`) to `commands.routes().apply` to `PublicRouteSetOwner::apply` (`route_set.rs:159`) to `intent.put`; no workload read exists today.
- **Owner:** the Route-set owner, inside the command turn that writes the row.
- **Promise:** at the instant the Route set changes, the named workload's head holds exactly the bytes the owner read, they are `Declared`, the declaration they name is a Service, and it exposes the port and protocol.
- **Affected state:** the Route-set row's write by `apply` (declare, replace). An equal Route already in the slot is answered `Unchanged` with no write and no head read: it was admitted when it committed, and since then its target cannot leave `Declared` (the delete is refused while the row names it).
- **Failure projection:** per `RouteTargetRefusal` class (table above): 409 `route_target_refused`, Route set unchanged, the existing Route (if any) stays live. Gone owner: 503 `OwnerUnavailable`. Gateway disabled: 409 `gateway_disabled` before parse (unchanged). Store fault: `Intent`/`Decode`. `Conflict`: the owner re-reads and re-decides (no budget, no wire row; each conflict is an operator-paced head change). Cancelled caller: the owner finishes its turn; the command's effect is whatever committed. Disconnect of the Route-set owner mid-turn: `OwnerUnavailable`.
- **Explicitly unaffected:** `withdraw`; the gateway's per-request evaluation (still 503 `ServiceAbsent` for a non-Declared head, ADR-0408 identity pin, `ServiceVipUnavailable`); Route generation, certified-key and frontend admission; a Declared Service that is Stopped (still admissible); a freshly deployed Service with no VIP yet (admission does not read the VIP).
- **Ordering:** slot read and `OccupiedByDifferentRoute` first, then the head read, then the body-row read, then the one `txn` (read order pinned in the interface contract). One owner turn; no new deadline.
- **Counterexample (why not at the HTTP handler):** handler reads head `Declared`, delete commits, the owner writes: dangling Route. The check must be inside the owner's commit guard.
- **Evidence lane:** owner unit tests through the production owner; in-process `run_server` per-class tests; the deterministic interleaving tests below.

### Boundary scenarios (executable obligations for DISTILL)

1. Gate available: no Route names the workload, delete accepted, `Deleting`; Declared Service exposing the listener, Route accepted (201/200 as today).
2. Gate refusing: Route names it, delete 409, `Declared` and allocations untouched; each of the five target classes refused, Route set byte-identical; replace with a bad target refused, live Route unchanged.
3. Unrelated state: Route naming another workload does not affect the delete; delete of an unrouted workload output unchanged minus the Routes line; `Deleting` to `Deleted` completes when a Route naming another workload exists; stop/restart of a routed Service unaffected.
4. Late success: delete and apply racing on one workload, either order, exactly one succeeds and the loser is refused with its own message; a refused delete never later turns the workload `Deleting`.
5. Disconnect/repeat: as in the G-1 and G-2 failure projections (a disconnect does not cancel a commit under way; a repeat answers from the committed state).
6. Gateway not configured: the Route-set row is absent, delete behaviour is as today (`Require(route-set, None)` holds).

### Race evidence for AC2.5: deterministic interleaving tests

The store's serial `Require` decides the race (P3), and the race has two keys and one `txn` per side, so its orders are enumerable and need no scheduler. The obligations:

1. **Delete loses.** A delegating `IntentStore` wrapper over the production store (the shape of `ScriptedStore` in `quint_workload_deletion.rs:329-497`) holds the delete's first guarded `txn` at the driven port; the test commits the Route apply through the production owner; the wrapper releases the delete. Outcome: the delete's `txn` returns `Conflict`, the re-read sees the Route, the delete answers 409 `workload_named_by_route`, the head is still `Declared`.
2. **Apply loses.** The same wrapper holds the owner's guarded `txn`; the test commits the delete through the production handler; the wrapper releases the owner. Outcome: `Conflict`, the owner re-reads, sees `Deleting`, answers `route_target_refused`, the Route-set row is unchanged.
3. **Incarnation.** The wrapper holds the owner's guarded `txn`; the test deletes `W`, completes its deletion and redeploys it (a new `Declared` head, a higher generation); the wrapper releases the owner. Outcome: `Conflict` (the head bytes differ), the owner re-reads and admits against the new head. Pins that head bytes do not recur (P4).
Obligations 1 to 3 drive the production composition (the `run_server` HTTP handlers and the production Route-set owner) with the deterministic store wrapper at the `IntentStore` port.

DISTILL note: the existing `ScriptedStore` park keys on "any `Require`". Both the delete's `txn` and the owner's apply `txn` carry a head `Require`, so the wrapper must discriminate by op list: the owner's `txn` is the one that `Put`s the Route-set key; the delete's is the one that `Put`s the revision and head keys.

The injection point is the `IntentStore` port the handlers and the owner persist through; nothing is written by hand and no production code is shaped for the test (`development.md` § "Production code is not shaped by simulation"). Evidence tier: unit and in-process integration; no Tier 3 (no kernel or wire effect). A seeded `overdrive-sim` scheduler and a liveness check are not used: a scheduler over two single-`txn` sides explores no interleaving that obligations 1 and 2 name, and the only retry has no clock (see Changed Assumptions).

## Wave: DESIGN / [REF] Formal protocol model

**Verdict: Not applicable (no Quint specification), accepted by the user 2026-12-27, with the argument below; no `quint-modeler` dispatch.**

The invariant is "if the Route-set row names `W`, `W`'s head is `Declared`". Two writers (the delete handler, the Route-set owner task) each commit one `IntentStore::txn` that `Require`s the key the other writes (ADR-0426). The store evaluates every `Require` at write-transaction begin with serial write transactions (`redb_backend.rs:357-375`; assumption A6 already carried by `specs/quint/workload-deletion/`). Each side's outcome is decided by exactly one atomic step, its `txn`; its reads only propose the batch. A `Conflict` writes nothing and re-reads. By path:

- **Delete first, apply first.** The delete rewrites the head (`generation + 1`), so the owner's `Require(head bytes)` fails; the apply rewrites the Route-set row, so the delete's `Require(row bytes or None)` fails. Either loser re-reads and refuses.
- **Incarnation path** (Declared, Deleting, Deleted, redeploy, head rewritten). The cycle needs the delete to commit, which requires the row to name no Route for `W`. An apply that read an older head then fails its `Require`, because head bytes never recur for one id (P4: monotone `generation`, revision hash covers it). No ABA; the owner re-reads and admits against the new incarnation.
- **Head and declaration read.** Under the head-first order, the body row is written only with the head (P4), so a body that is not the one the head names implies the head bytes the `Require` pins have changed. The classification is decided by the one atomic `txn`.
- **Owner's `Unchanged` replay.** It writes nothing and decides nothing about `W`: the row already holds the equal Route, and a row naming `W` makes every delete of `W` refuse. A replay therefore cannot race a successful delete.
- **Withdraw as another writer of the row.** It runs in the owner's task, so it is serialized with apply. It only removes the name; if it commits between a delete's read and its `txn`, the delete's `Require` fails and the re-read finds no Route, so the delete proceeds. It cannot break the invariant.
- **Boot `put_if_absent`** of the empty set runs in `PublicRouteSetOwner::open` (`application.rs:160`, from `UnboundGatewayBuilder::new`, `lib.rs:4579`), before the server task is spawned (`lib.rs:5381`), so no delete or apply observes the key between absent and the canonical empty set.
- **Owner restart or crash.** A command is one read phase and one atomic `txn`; a crash before the `txn` writes nothing, and a crash during it is the store's atomicity. No state outlives a turn. Stop and restart `Require` the head but do not rewrite it, so they neither race nor conflict an apply.

No interleaving remains in which more than one atomic step decides an outcome, no timer or fairness assumption exists, and the owner's loop terminates once the head stops changing (operator-paced). A model would restate the store's `Require` contract and the read-order rule. The gateway-application spec (`specs/quint/public-ingress-gateway/`) models the application's reaction to a Route command; a refused command is a no-op on the modelled state, so it is unchanged. The evidence is the deterministic interleaving tests above and the existing `txn_require` tests.

## Wave: DESIGN / [REF] Quality attributes, risks, enforcement

- Reliability/integrity: invariant "the Route set names only Declared workloads" by two guarded commits (ADR-0426).
- Performance: delete adds one point read of the Route-set row and one `Require`; apply adds one head read and one body-row read and replaces a `put` with a `txn`. Both are cold, operator-triggered paths; budget: no new fsync (the commit already fsyncs once), no hot-path (per-request) work. The gateway's request path is untouched.
- Security: no new trust boundary, no new endpoint, no identity material. Authorization stays #81/#269. The refusal messages name workload and Route ids already visible to an operator who can call these endpoints.
- Maintainability: one shared Declared-Service-and-listener read for admission and serving (P5).
- Enforcement: the existing dst-lint covers `overdrive-gateway`/`overdrive-control-plane`. Compile-time: `RouteTargetRefusal` and the new error variants are closed enums matched exhaustively in `route_set_error`.
- Earned Trust: no new adapter or external dependency; the guard is a store contract already probed and tested (`txn_require.rs`).
- External integrations: none. No contract-test annotation needed.
- Domain naming: no roadmap step IDs in names.

## Wave: DESIGN / [REF] Validation items

None. No validation item is contract-shaping or open. The store semantics of `Require` on a key the batch does not write (P3) are read in `redb_backend.rs:357-375` and exercised by `txn_require.rs` and the stop and restart tests.

## Wave: DESIGN / [REF] Open questions

No design question is open. One item is owned by a later wave:

| ID | Item | Owner |
|---|---|---|
| DOC-1 | Finalize-time doc and feature-delta edits listed in the DoD (`delete-a-workload.mdx`, `expose-a-service-publicly.mdx`, `cli.mdx`, workload-deletion `:602`, gateway-upstream-identity-pinning `:306`) | the finalize wave; unchanged by DESIGN |

No scope limitation is introduced; no issue is proposed.

**OQ-7 closed (user ruling 2026-12-27).** A Route row stored while `serve` restarts without the `--gateway-*` flags is not production-reachable: the gateway flags are image-defined on the appliance and never withdrawn (CLAUDE.md § "Overdrive runs on its own appliance OS"; `development.md` § "Ground the premise"). The state carries no mechanism and no test obligation; the delete check reads the Route-set row regardless of gateway configuration (scenario 6).

## Wave: DESIGN / [REF] Changed Assumptions

Supersedes (quoted above under DISCUSS Changed Assumptions): workload-deletion R3 (ADR-0424) and "Route admission is unchanged" in DD-9 (ADR-0425). `docs/product/architecture/brief.md` gains a short Application Architecture entry. The two superseded feature-delta rows stay as history until finalize updates them.

DISCUSS text this design changes (the DISCUSS text above carries a pointer to each change):

- DoD item 1, quoted: "the journey `delete -> refused -> route withdraw -> delete` runs through the CLI handlers". Changed: the journey runs through the server's public API in `tests/conformance`, and the `route withdraw` verb is tested against a scripted control plane in `overdrive-cli`, because `overdrive-cli` tests cover the CLI's own surface only (`testing.md` § "Classify external execution before writing it"). Slice 01's estimate follows.

- AC2.5, quoted: "A delete and a Route declaration naming the same workload, issued concurrently, never both succeed: either the delete is refused or the Route is refused (D2). Seeded `overdrive-sim` invariant; seed printed." Changed: the behaviour is unchanged; the evidence is the deterministic interleaving tests of both orders, and the incarnation test, driven through the production composition (section "Race evidence for AC2.5"), not a seeded `overdrive-sim` scheduler. Reason: each side's outcome is decided by one `txn` whose `Require` the store evaluates serially, so a scheduler explores nothing the two enumerated orders do not. The same change applies to DoD item 2 ("Seeded `overdrive-sim` invariant for D2 ... seed printed") and to the US-RDR-3 KPI measurement ("the seeded invariant of AC2.5"), which becomes the interleaving tests and the per-class acceptance tests. The real-composition test of DoD item 2 stays.
- AC2.1, quoted: "names each Route id". Changed: the Route set is a singleton until #352 lifts the one-Route-per-node limit, so the refusal names the one Route id, and the delete error carries one `RouteId`. The several-ids text of OQ-2 ("ids joined by `, ` and one withdraw line per id") is not implemented.
- OQ-2 admission refusals, quoted: "Error code names left to DESIGN". Pinned: one code `route_target_refused` for every admission refusal, the class carried in the message.
---

# DISTILL (Quinn, 2026-12-27)

> Reconciliation passed: no contradiction between DISCUSS and DESIGN stands unresolved. DESIGN changes three DISCUSS items (AC2.1 one Route id, AC2.5 and DoD item 2 interleaving tests instead of a seeded scheduler, DoD item 1 journey through the public API plus a scripted control plane for the CLI); each is recorded under DESIGN Changed Assumptions and the DISCUSS text above carries a pointer to it, so this wave tests the DESIGN reading. (No DEVOPS artifact; the default environment matrix does not apply, every test boots the in-process production composition). Rust project: no `.feature` files, no BDD step layer; Mandate-12 step-reuse is not applicable. Pending tests are `#[should_panic(expected = ...)]` bodies that run on every run (`testing.md` § "RED acceptance scaffolds and activation"). Per-test classification: `distill/red-classification.md`.

## Wave: DISTILL / [REF] Test list and AC trace

The behavioural contract spans two production owners (the control-plane delete handler and the gateway Route-set owner), so its tests are system conformance tests in `tests/conformance` (crate `overdrive-system-conformance`), driven through the public HTTPS API of the in-process server. `overdrive-cli` holds only the CLI's own surface. State: P = pending RED, G = guard (passes today and stays green). Every guest test carries `#[overdrive_test(guest = "cgroup-default")]`.

**`tests/conformance/tests/route_reference_delete_refusal.rs`** (US-RDR-2)

| Test | AC / boundary | State |
|---|---|---|
| `a_delete_of_a_service_a_route_names_is_refused_and_writes_nothing` | AC2.1, G-1 refusing, boundary 2, code `workload_named_by_route` + exact text | P |
| `after_the_route_is_withdrawn_the_same_delete_is_accepted` | AC2.2, AC2.6, journey `retire-a-workload` step 6 (refused, withdraw, delete) | P |
| `a_route_naming_another_workload_does_not_affect_the_delete` | AC2.3, boundary 3 (completion unaffected) | G |
| `the_refusal_holds_with_the_volumes_flag_and_on_the_streaming_lane` | AC2.4 (`volumes=true`, NDJSON lane, refusal before any event) | P |
| `an_accepted_delete_answers_without_a_routes_field_on_both_lanes` | AC2.6 (removed `routes` field, JSON and NDJSON `accepted`) | P |
| `a_delete_with_the_gateway_enabled_and_no_route_declared_is_accepted` | AC2.7, boundary 1 | G |
| `a_delete_on_a_node_without_the_gateway_is_unchanged` | boundary 6 (`Require(route-set, None)` holds) | G |
| `stop_and_restart_of_a_routed_service_are_unaffected` | boundary 3, G-1 counterexample | G |
| `the_route_refusal_precedes_the_volumes_flag_refusal` | OQ-5 / DDD-1 ordering | P |

**`tests/conformance/tests/route_reference_admission.rs`** (US-RDR-3)

| Test | AC / boundary | State |
|---|---|---|
| `a_route_naming_a_workload_that_was_never_declared_is_refused` | AC3.2, exact text | P |
| `a_route_naming_a_deleting_service_is_refused` | AC3.1 | P |
| `a_route_naming_a_deleted_service_is_refused` | AC3.3 | P |
| `a_route_naming_a_job_is_refused` | AC3.4 | P |
| `a_route_naming_a_listener_the_service_does_not_expose_is_refused` | AC3.5 | P |
| `a_route_naming_a_declared_service_and_its_listener_is_accepted` | AC3.6 (201 `Declared`, 200 `Unchanged`, `Replaced`), boundary 1 | G |
| `a_freshly_deployed_service_and_a_stopped_service_are_admissible` | G-2 unaffected states (no VIP read, Stopped admissible) | G |
| `replacing_the_live_route_with_a_bad_target_is_refused_and_the_live_route_stays` | AC3.7 (three bad targets, Route set byte-identical) | P |
| `after_the_delete_completes_and_the_id_is_deployed_again_a_route_naming_it_is_accepted` | AC3.8 | P |
| `a_different_route_with_a_bad_target_is_refused_as_a_slot_conflict_not_as_a_bad_target` | apply-commit order: slot read (409 `conflict`) before admission | G |

**`tests/conformance/tests/route_reference_races.rs`** (AC2.5, ADR-0426)

| Test | AC / boundary | State |
|---|---|---|
| `a_delete_that_loses_to_a_route_declared_in_the_same_moment_is_refused` | AC2.5, race obligation 1, boundary 4 | P |
| `a_route_that_loses_to_a_delete_committed_in_the_same_moment_is_refused` | AC2.5, obligation 2, boundary 4 | P |
| `a_route_held_across_a_delete_and_a_redeploy_is_judged_against_the_new_incarnation` | obligation 3 (P4: head bytes never recur): the redeploy exposes only 9090/tcp, so the held Route naming 8080/tcp is refused; a stale admission would accept it | P |
| `a_delete_whose_commits_conflict_twice_on_the_route_set_answers_the_delete_specific_conflict` | G-1 failure projection, 409 `conflict` delete-only text | P |

**`tests/conformance/tests/route_withdrawal.rs`** (US-RDR-1, what `DELETE /v1/routes/{id}` answers; the endpoint exists today)

| Test | AC | State |
|---|---|---|
| `withdrawing_the_live_route_ends_its_public_exposure` | AC1.1 (the same Route declares afresh) | G |
| `withdrawing_when_no_route_is_declared_reports_unchanged` | AC1.2 | G |
| `withdrawing_a_different_route_id_is_refused_and_the_live_route_stays` | AC1.3 | G |
| `withdrawing_on_a_gateway_disabled_node_answers_gateway_disabled` | AC1.4 | G |
| `a_malformed_route_id_is_refused_by_validation_naming_the_id_field` | AC1.5 (server side) | G |

**`overdrive-control-plane`, `tests/integration/openapi_delete_surface.rs`** (single-crate wire-schema check over the generated OpenAPI document, beside `openapi_gate`)

| Test | AC / boundary | State |
|---|---|---|
| `the_delete_response_and_event_schemas_carry_no_routes_property` | DDD-4 / OQ-3 wire change | P (`placement!(host_pure)`) |

**`overdrive-cli`, the CLI's own surface** (`placement!(host_pure)`; no `serve`)

| Test | AC | State |
|---|---|---|
| `acceptance::route_withdraw_cli_surface::route_withdraw_parses_the_id_as_typed_without_validating_it` | AC1.1 argv, AC1.5 | G (green on the declarative clap scaffold) |
| `acceptance::route_withdraw_cli_surface::a_withdrawn_route_renders_the_withdrawn_line_then_the_endpoint` | AC1.1 text | P |
| `acceptance::route_withdraw_cli_surface::an_already_withdrawn_route_renders_the_replay_line_then_the_endpoint` | AC1.2 text | P |
| `acceptance::workload_delete_render::an_accepted_delete_renders_no_routes_still_declared_line` | AC2.6 (render side; the streaming `accepted` event read from its wire form) | P |
| `integration::route_withdraw_error_mapping::a_withdrawn_answer_is_a_withdrawn_output_for_the_typed_id` | AC1.1 (handler against a scripted control plane) | P |
| `integration::route_withdraw_error_mapping::an_unchanged_answer_is_an_unchanged_output_not_an_error` | AC1.2 | P |
| `integration::route_withdraw_error_mapping::a_conflict_answer_is_the_typed_status_error_with_the_servers_body` | AC1.3 | P |
| `integration::route_withdraw_error_mapping::a_malformed_route_id_is_sent_as_typed_and_the_servers_validation_error_is_returned` | AC1.5 (no client pre-validation) | P |
| `integration::route_withdraw_error_mapping::an_unreachable_endpoint_is_a_transport_error_naming_it_as_deploy_renders_it` | AC1.6 | P |

38 tests: 25 pending RED, 13 guards. Nearly every pending test is an error, refusal or interleaving path, well above 40%. Every AC (1.1-1.6, 2.1-2.7, 3.1-3.8) and boundary scenario (1-6) is covered, with the rulings below for the three not testable through production. One test per behaviour: the CLI-handler versions of the delete refusal, the streaming refusal, the undeclared-target Route and the withdraw-then-delete journey are the conformance tests above, not repeated through CLI handlers (this includes the typed `gateway_disabled` answer: the handler maps it through the same `?` path as the 409 `conflict` test).

## Wave: DISTILL / [REF] Rulings on obligations not covered by a test

1. **AC2.7, repeat delete of a `Deleting` workload (OQ-6).** After this feature no production path leaves a Route naming a `Deleting` workload (the delete is refused while one does, and admission refuses a `Deleting` target), so the case the OQ describes cannot be produced without writing the head by hand. The repeat-delete answer (`already_deleting`, nothing written) is unchanged code and stays covered by the existing `workload_deletion` tests. No new test. The `describe` half of AC2.7 is recorded no-obligation: `describe` is untouched by this feature (no handler, wire or render path of it changes), so no new test defends it; the existing `describe` tests stay.
2. **G-1, undecodable Route-set row (`RouteDecode` 500, fail closed).** No production path writes a row that fails to decode. A test would have to hand-write the row, which `testing.md` forbids ("drive causes, not fabricated consequences"). No-obligation ruling at this tier: there is no production producer of the state, and the existing fail-closed arm (`RouteDecode` 500) is unchanged by this feature, so no crafter unit test is assigned.
3. **Owner-only evidence** (`Unchanged` writes nothing and reads no head; `Intent`/`Decode` faults). The `Unchanged` replay is covered through the owner at the HTTP surface (`Unchanged` outcome, row byte-identical). "No head read" is internal and has no port-exposed observable; not asserted.
4. **Head-first read order (DESIGN "Admission read (pinned)").** There is no port-exposed observable between the two reads of one owner turn, so the order itself is a recorded no-obligation. Its observable consequence is tested: the incarnation test (`a_route_held_across_a_delete_and_a_redeploy_is_judged_against_the_new_incarnation`) holds the owner's commit across a delete and a redeploy to a different listener set, and a stale classification would admit the Route.

## Wave: DISTILL / [REF] Test placement and precedent

- Behaviour tests live in `tests/conformance`. `.claude/rules/testing.md` § "Classify external execution before writing it" places a test with the behaviour it proves, not with the entry point it starts; § "Root-level system conformance" and `tests/conformance/CLAUDE.md` admit a contract that crosses two or more production owners, observed through the exported server handler started in-process and its public API. The contract here crosses the control-plane delete handler and the gateway Route-set owner. Scenario files hold only setup, stimulus and assertions; the composition, API client, held-commit helper and bounded waiting are the shared harness `tests/conformance/src/route_reference.rs` (module `route_reference`), beside `DirectHandlerHarness` and `PublicApi` in `src/lib.rs` (the harness gains `PublicApi::from_trust_config_without_timeout` and `PublicApi::delete_accepting`). Precedent: `tests/conformance/tests/shared_guest_network_fail_stop_recovery.rs` (in-process handler, simulated external ports, public API only, `#[overdrive_test(guest = "cgroup-default")]`).
- No CLI handler, stdout or config discovery drives API-owned behaviour, and no test spawns the binary.
- The race tests inject `GatedIntentStore`, a delegating `IntentStore` installed through `BootAdapters.stores.intent`, the bundle seam every production boot is built from (`tests/conformance/CLAUDE.md`: "accepted injected production-owner helpers ... to inject an approved driven-port fault"). It holds one side's `txn` before the store decides it and discriminates the two sides by the keys the `txn` puts. It needs no production API.
- `overdrive-cli` tests cover the CLI's own surface only: argv parsing and operator text (`tests/acceptance/route_withdraw_cli_surface.rs`, `placement!(host_pure)`, precedent `workload_delete_cli_surface.rs`) and the handler's mapping of the answers a scripted control plane sends (`tests/integration/route_withdraw_error_mapping.rs`, `placement!(host_pure)`, precedent `workload_delete_stream_end.rs`). The handler is called in-process; no subprocess.
- `openapi_delete_surface.rs` is a single-crate wire-schema check of the generated document and lives in `overdrive-control-plane` beside `openapi_gate.rs`.
- A node that boots `serve` is a guest-group test, never `native_launcher`.

## Wave: DISTILL / [REF] Driving adapter coverage

| Driving adapter | Covered through |
|---|---|
| `DELETE /v1/workloads/{id}` (JSON and NDJSON lanes, `volumes`) | conformance `route_reference_delete_refusal`, `route_reference_races` |
| `POST /v1/routes` | conformance `route_reference_admission`, `route_reference_races` |
| `DELETE /v1/routes/{id}` | conformance `route_withdrawal`, journey in `route_reference_delete_refusal` |
| `overdrive route withdraw <ID>` | argv by `Cli::try_parse_from`; handler mapping by `commands::route::withdraw` against a scripted control plane (6 tests); text by `render::route_withdrawn` |

Entry points are the production composition's (`run_server_with_obs_and_driver` over `NodeAdapters::host`). No test installs or binds anything production does not.

## Wave: DISTILL / [REF] Adapter coverage

| Driven adapter | Real-I/O scenario |
|---|---|
| `IntentStore` (redb `LocalIntentStore`) | every conformance test; the race tests wrap it with the delegating `GatedIntentStore` at the port and write nothing by hand |
| Route-set owner task | production owner in every Route test (races hold its guarded `txn`) |
| Operator HTTPS surface (mTLS, reqwest) | every conformance test |
| `SimDriver`, `SimDataplaneComposer`, `SimGatewayAdapters`, `SimClock`, `SimKek`, `SimCgroupFs` | external or non-deterministic ports faked per the Architecture of Reference |

## Wave: DISTILL / [REF] Scaffolds

Only API the accepted design pins (DDD-5, "CLI contract"). Each carries `// SCAFFOLD: true` and panics `RED scaffold: ... is not implemented`.

| File | Item |
|---|---|
| `crates/overdrive-cli/src/commands/route.rs` (new; `pub mod route;` in `commands/mod.rs`) | `WithdrawRouteArgs { id, config_path }`, `WithdrawRouteOutput { route_id, outcome: RouteWithdrawOutcome, endpoint: Url }`, `withdraw` (scaffold body) |
| `crates/overdrive-cli/src/render.rs` | `route_withdrawn` (scaffold body) |
| `crates/overdrive-cli/src/cli.rs` | `Command::Route(RouteCommand)`, `RouteCommand::Withdraw { id }` (declarative clap, real: not a panic body) |
| `crates/overdrive-cli/src/main.rs` | the `Command::Route` dispatch arm calling the two scaffolds |

No server-side scaffold: the conformance tests need no new production API. The new `ControlPlaneError` variants, `RouteTargetRefusal`, `PublicRouteSetError::TargetRefused` and the admission read function are not scaffolded because no test names them.

The scaffold follows the pinned `endpoint: Url` (read from `ApiClient::base_url()`), so the rendered `Endpoint:` line carries the trailing slash like the sibling outputs; the render tests expect `https://127.0.0.1:7001/`.

Test-support (DISTILL-owned): `tests/conformance/src/route_reference.rs` (`RouteNode`, `GatedIntentStore`, `Reply`, `Universe`, `named_by_route`, `assert_delete_accepted`). The harness mints the Route's manual certified key valid across the injected clock's fixed wall-clock epoch (2023-11-14); the real-clock `PublicPki` of the gateway conformance tests is valid from 2025 and is refused by the boot under `SimClock`. "Nothing was written" is asserted over every intent-store entry read at the driven port (the store the handlers persist through) plus the lifecycle state and running replicas the public API reports; heads are compared as bytes, never decoded.

## Wave: DISTILL / [REF] Pre-requisites

DESIGN driving ports above; metal host with the guest kit prepared (`guest-kit-prepare`, `kmod-load`); gateway enabled in the test composition. `quint_workload_deletion.rs` confirmation (DESIGN impact note): its driver composes no gateway, so the delete's added `Require(route-set, None)` is satisfied; boundary 6 above exercises the same shape through `run_server` and passes today. No driver change.

## Wave: DISTILL / [REF] Existing tests that change when the feature lands

Forward-compatible edits made now (they pass before and after): the CLI `public_ingress_gateway.rs` tests that declared `VALID_ROUTE` / `route_input` (`api`, 8080/tcp) now deploy the Service `api` first (`deploy_api_service_at`), because admission refuses an undeclared target.

Also made now, before the feature lands (user ruling 2026-12-27), in `tests/conformance/tests/public_ingress_gateway_route_service_identity.rs`: the two end-to-end reproductions `native_metal_kvm_public_ingress_gateway_refuses_a_deleted_services_hostname_once_another_workload_holds_its_address` and `..._refuses_a_redeployed_services_old_address_held_by_another_workload` are deleted, because a delete of a routed Service is now refused and a Route to a non-Declared Service is not admitted, so their trigger is unreachable (the identity pin keeps its crate-level tests in `overdrive-gateway`, `overdrive-sim`). `native_metal_kvm_public_ingress_gateway_still_serves_a_restarted_and_a_same_id_redeployed_service` is rewritten so its same-id-redeploy half withdraws the Route, deletes, redeploys, declares the Route again and asserts the hostname serves; it passes before and after. The harness constant `OTHER_SERVICE_ID` is removed with its last user.

Edits that cannot be made until the production change lands, owned by the DELIVER step that makes the change, in the same commit as it:

| Test | Why it changes |
|---|---|
| `crates/overdrive-control-plane/tests/integration/workload_deletion/stop_serving_a_deleted_service.rs::a_route_naming_the_deleted_service_is_reported_and_stays_declared` | asserts R3 (delete accepted, Route reported and left declared); reversed by D1. Delete it (the conformance tests replace it). |
| `workload_deletion/support.rs::delete_response_routes` and its use in `delete_a_workload.rs:48` | asserts the `routes` array exists on the accepted answer; field removed |
| `workload_deletion/delete_stream.rs:51` | asserts `accepted.routes` is an array; field removed |
| `overdrive-cli/tests/acceptance/workload_delete_render.rs` | builds `DeleteOutput.routes` / `DeleteEvent::Accepted.routes`, asserts the `Routes still declared` line |
| `overdrive-cli/tests/integration/workload_delete_stream_end.rs` | scripted NDJSON `accepted` line and `DeleteEvent::Accepted` carry `routes` |
| `api/openapi.yaml` | regenerated; `openapi_gate` check passes only after |

**Owner-level callers (user-approved).** Admission puts a head and body read inside `PublicRouteSetOwner::apply`. Every owner-level world that applies a Route already declares the `api` Service (id `api`, 8080/tcp, Declared head and body) through the existing test-support `overdrive_core::testing::workload::declare_workload` at the `IntentStore` port: `public_ingress_gateway_relay.rs`, `held_probe_doubles.rs` (shared by `admission_acceptance`, `probe_completion_acceptance`, `quint_gateway_application`), `overdrive-sim`'s `gateway_application.rs` invariant and `gateway_relay_exchange.rs`. They keep working unchanged. The exception is the eight `Plan::route_only(..)` worlds of `crates/overdrive-gateway/tests/integration/public_ingress_gateway.rs`, which apply a Route naming `api` over a store with no workload. User-approved and made now (it passes before and after the feature lands): `unbound` declares `api` for every `route_only` plan through the same `declare_workload` call, keeping the empty VIP view (a helper `api_service_intent` shares the Service spec with `persist_api_service`). Five of the eleven `route_only` call sites apply a Route (`ROUTE_LIFECYCLE`, `COMPETING_ROUTE`, `WRONG_ID_WITHDRAW`, `CONCURRENT_CLAIMS`, `CARDINALITY`); the other six (key and withdraw-from-empty worlds) get the same Service because `Plan` carries no per-test flag and a flag would add surface.

## Wave: DISTILL / [REF] DISTILL completeness (composed behaviour under deliberate failure)

| Cross-boundary AC | Contract / invariant | Owner path | Fault stimulus | Outcome oracle | Tier |
|---|---|---|---|---|---|
| AC2.5 delete loses | the Route-set row names `W` only if `W` is `Declared` | `DELETE /v1/workloads` handler, store `txn` | delete's `txn` held; owner commits the Route; release | 409 `workload_named_by_route`; lifecycle `declared`; Route stays; still `declared` after 30 ticks | in-process conformance, deterministic (both keys, one `txn` per side) |
| AC2.5 apply loses | same | Route-set owner `txn` | owner's `txn` held; delete commits; release | 409 `route_target_refused` (is being deleted); Route-set row byte-identical | same |
| incarnation | head bytes never recur (P4); a held apply is judged against the new head | owner `txn`, delete, completion, redeploy | owner's `txn` held across delete, completion, redeploy to a Service exposing only 9090/tcp | 409 `route_target_refused` "does not expose listener 8080/tcp"; head bytes differ; Route-set bytes unchanged | same |
| delete conflict budget | exhausted guarded delete is a delete-specific 409 | handler, store `txn` | Route-set row changed on both attempts | 409 `conflict`, exact text; lifecycle `declared` | same |
| AC2.1, AC2.4, OQ-5 | a routed delete never moves the head | handler, both lanes, volume Service | `volumes=true`, NDJSON, volume Service | refusal code and text; universe unchanged | in-process conformance |
| AC3.1-3.5, 3.7, 3.8 | Route admission target classes | owner via `POST /v1/routes` | one per class; replacement; redeploy | 409 `route_target_refused`, exact text; Route-set bytes byte-identical | in-process conformance |
| journey | a refused delete is recoverable by withdrawing | public API | delete, withdraw, delete | typed 409, then accepted | in-process conformance |

Evidence tier is in-process conformance only: no kernel or wire effect, so no Tier 3, as DESIGN states. Both orders and the incarnation are enumerated (no scheduler), so no seed exists to print. The Quint specification is Not applicable; no conformance driver is added.

Mandate checks: Mandate 8 universes are port-exposed (intent entries at the driven port, public lifecycle and replica counts, Route-set bytes, response bodies); no PBT is used (layer 3+, Mandate 9/11: sad paths are named examples); Contract Shape declared per test (`bounded-change` or `pure-function`).

## Wave: DISTILL / [REF] EDD expectation

One expectation, user-approved 2026-12-27: `verification/expectations/E25-refused-delete-of-a-routed-service-names-the-withdraw-command/` (E25, status `pending`; anchors US-RDR-2 AC2.1/AC2.2 and US-RDR-1 AC1.1/AC1.2). It is a point-in-time capture of the operator journey "refused delete, withdraw, delete, second withdraw" through the built `overdrive` binary on native metal, not a test; the in-process tests above pin the contract.
