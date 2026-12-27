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
1. Happy path: `public-api` is declared for `pay-api`; `overdrive route withdraw public-api` prints `Route 'public-api' withdrawn.`; `curl https://pay.example.test/` now answers 404 (no Route).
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
- [ ] AC2.1 A delete of a workload named by a Route is refused (409), names each Route id, nothing is written, and the workload stays `Declared` with its allocations running.
- [ ] AC2.2 After the Route is withdrawn, the same delete is accepted and runs as before.
- [ ] AC2.3 A Route naming another workload does not affect the delete.
- [ ] AC2.4 The refusal applies with and without `--detach` and with or without `--volumes` (ordering against the `volume_requires_flag` refusal per OQ-5). There is no flag or setting that lets the delete proceed while a Route names the workload (D6).
- [ ] AC2.5 A delete and a Route declaration naming the same workload, issued concurrently, never both succeed: either the delete is refused or the Route is refused (D2). Seeded `overdrive-sim` invariant; seed printed.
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
- **After:** run `overdrive deploy route.toml` -> sees a refusal that names the workload and says why it cannot be named (text per OQ-2), exit non-zero; `GET /v1/gateway/status` shows no new Route.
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
Who: operators declaring Routes. Does what: cannot publish a hostname for a target that is not a Declared Service. By how much: 0 Routes naming a non-Declared, non-Service target at any observation. Measured by: the seeded invariant of AC2.5 and the per-class acceptance tests. Baseline: unguarded (any id is accepted).

## Wave: DISCUSS / [REF] Definition of Done

1. Every AC passes in tests that drive the production composition in-process (`run_server`, public API and CLI handlers, never the binary); the journey `delete -> refused -> route withdraw -> delete` runs through the CLI handlers.
2. Seeded `overdrive-sim` invariant for D2 (delete versus Route declare); seed printed; real-composition conformance test for the two-owner contract (Route set owner and workload head owner) under `tests/conformance` or the owning crate (DESIGN decides).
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
Recommendation (DESIGN pins the wire shape; this is the operator-facing text): delete refusal `workload 'pay-api' is named by Route 'public-api'. Withdraw it first: overdrive route withdraw public-api` (several Routes: ids joined by `, ` and one withdraw line per id); Route-admission refusals, one per target class: `workload 'pay-api' is being deleted; a Route cannot name it`, `workload 'pay-apii' is not declared; deploy the Service before declaring a Route that names it`, `workload 'pay-api' was deleted; ...`, `workload 'nightly-report' is not a Service; a Route can name only a Service`, `Service 'pay-api' does not expose listener 9090`. Withdraw success `Route 'public-api' withdrawn.`, replay `Route 'public-api' was already withdrawn.`, each followed by `Endpoint: <endpoint>` as in `deploy`. Error code names left to DESIGN; clients branch on `error`, not the message.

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

All seven are OPEN for DESIGN to present to the user; none is ruled.

## Wave: DISCUSS / [REF] Wave decisions summary

D1 to D6 locked (D3 covers Route admission for any non-Declared-Service target; D6 is strict only, with alternatives recorded above). Slices 01 (verb) then 02 (refusal and guard). Journey `retire-a-workload.yaml` step 6 added; `jobs.yaml` J-OPS-009 outcome amended. Open questions OQ-1 to OQ-7 for DESIGN to present to the user; OQ-7 is the material one. No scope limitation added, no issue proposed. DIVERGE absent: this wave was scoped from the issues, per intake.

## Changed Assumptions

Quoted verbatim from `docs/feature/workload-deletion/feature-delta.md` (Decisions):

> - **R3, Routes.** Left untouched and named in the delete output.

And the matching resource-table row (`:88`): "Public L7 Route naming the workload ... untouched; gateway answers `ServiceAbsent` ... **leaves** (R3): left declared, named in the delete output (S04)".

**Reversed (user ruling 2026-12-27, D1).** A Route that names a workload now blocks its delete: the delete is refused (409) until the operator withdraws the Route; a delete never changes the Route set. The delete output no longer names Routes (OQ-3). Knock-on corrections: `gateway-upstream-identity-pinning` feature-delta "Correction (2026-12-27)" said refusal "will" remove the new-VIP case at the operator level; it does so only for deletes after this feature ships. The "Route admission is unchanged" sentence in workload-deletion DD-9 is superseded by D3: Route admission requires a Declared Service. Existing artifacts stay as history until finalize updates them.
