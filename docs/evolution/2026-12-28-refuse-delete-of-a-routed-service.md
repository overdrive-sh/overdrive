# Refuse delete of a routed Service: evolution record

Finalized 2026-12-28. Feature directory (delivery history, kept): `docs/feature/refuse-delete-of-a-routed-service/`.

## Summary

A Service that a public Route names can no longer be deleted, and a Route can no longer name anything but a Declared Service that exposes its listener. `overdrive workload delete <id>` is refused with 409 `workload_named_by_route` while the Route set names the workload, and the message gives the exact command to run: `workload 'pay-api' is named by Route 'pay-route'. Withdraw it first: overdrive route withdraw pay-route`. A Route naming an undeclared, Deleting, Deleted or non-Service workload, or a listener the Service does not expose, is refused with 409 `route_target_refused`, for a replacement of the live Route as well as a first declaration. The new verb `overdrive route withdraw <ID>` ends a hostname's public exposure from the CLI, replacing the hand-built `curl` call. The reference is strict on both sides: there is no flag, policy field or node-wide setting that loosens it.

Each side is one guarded `IntentStore::txn` that requires the key the other writes, so a delete and a Route declaration racing on the same workload cannot both succeed. The delete's `Routes still declared (not withdrawn)` line and the `routes` list on the delete response and accepted event are gone.

4 steps in 2 slices, delivered through the production entry points (`overdrive serve`, `overdrive deploy`, `overdrive workload delete`, `overdrive route withdraw`). DES integrity passes for all 4 steps.

## Business context

Before this feature, `delete_workload` read the Route set before its guarded commit, listed the Route ids in its output and never refused (workload-deletion R3). The Route stayed declared by name, the gateway's cached frontend for it went stale, and the hostname answered 503, then 502 once another workload took the freed VIP. `submit_route` validated only the Route's shape, so a Route could also name an id that was never declared, a Deleting or Deleted workload, or a Job, each producing the same dangling Route. Withdrawing a Route needed `curl` with three hand-passed certificate files. Origin: GH #427 and the withdraw half of GH #355. Job: J-OPS-009 (public hostname bound to its Service, outcome clause amended in `jobs.yaml`) with J-OPS-008 (delete a workload).

Outcome KPIs, from `feature-delta.md`:

| KPI | Claim | Result |
|---|---|---|
| Dangling Routes created by `workload delete` | 0 (baseline: every delete of a routed Service) | Met: the delete commit requires the Route-set row it read; the conformance journey and both orderings of the race pin it through `run_server` |
| Routes naming a non-Declared, non-Service target | 0 at any observation (baseline: any id accepted) | Met: per-class admission tests plus the held-commit interleavings and the incarnation case |
| Documented procedures that need `curl` for Route withdrawal | 0 (baseline: 2) | Met: both how-tos and the CLI reference use `overdrive route withdraw`; the verb is covered by the CLI acceptance and handler-mapping tests |

`docs/product/kpi-contracts.yaml` is the docs-platform feature's contract only; these baselines are recorded here.

## Key decisions

All approved by the user on 2026-12-27 (DISCUSS D1 to D6; DESIGN DDD-1 to DDD-5). Design content, the pinned interface contracts and the Lifecycle Gate Ownership section are in `feature-delta.md`.

| Decision | Record |
|---|---|
| D1/DDD-1: the `Declared` to `Deleting` commit is refused (409) while the Route set names the workload; cascading the delete to the Route rejected (a delete must not silently remove public exposure); reverses workload-deletion R3 | [ADR-0424](../product/architecture/adr-0424-a-workload-that-a-public-route-names-cannot-be-deleted.md) |
| D3/DDD-2: the Route-set owner admits a Route only for a Declared Service exposing the listener, classified by one head-first read shared with the gateway's frontend resolver; closes "Route admission is unchanged" in workload-deletion DD-9 | [ADR-0425](../product/architecture/adr-0425-a-route-is-admitted-only-for-a-declared-service-that-exposes-its-listener.md) |
| D2/DDD-3: the two guards are store transactions, each requiring the key the other writes; no new store primitive | [ADR-0426](../product/architecture/adr-0426-the-route-and-workload-guards-are-store-transactions-each-requiring-the-key-the-other-writes.md) |
| D4/DDD-5: `overdrive route withdraw <ID>` calls the existing `ApiClient::withdraw_route`; no new server endpoint | interface contract in `feature-delta.md` |
| DDD-4: wire: a typed 409 `workload_named_by_route` and one 409 `route_target_refused` (the class in the message); `routes` removed from the delete response and event | interface contract in `feature-delta.md` |
| D6: strict only. No `--keep-routes`, no per-Route policy, no warn-and-confirm. Alternatives and evidence: loose (Gateway API), cascade (Heroku), strict (AWS ALB) in `docs/research/gateway/route-to-service-reference-integrity-comprehensive-research.md` | DISCUSS D6 |

Formal protocol model: ruled not applicable by the user (2026-12-27). Each side's outcome is decided by one `txn` whose `Require` the store evaluates serially, so no interleaving has more than one deciding step; the evidence is the deterministic interleaving tests, not a Quint specification. The head bytes never recur for one id (monotone `generation`, revision hash covers it), so `Require(head bytes)` has no ABA across delete and redeploy.

DESIGN changed three DISCUSS items, each recorded under "Changed Assumptions": AC2.1 names the one Route id (the Route set is a singleton until #352), AC2.5 is evidenced by deterministic interleaving tests instead of a seeded scheduler, and the DoD journey runs through the server's public API in `tests/conformance` rather than through CLI handlers.

## Work completed

Source: `deliver/roadmap.json`, the DES log and `git log`.

| Slice | Outcome | Step | Commits |
|---|---|---|---|
| 01 | `overdrive route withdraw <ID>`: one `ApiClient::withdraw_route` call, the withdrawn and already-withdrawn renderings, the dispatch arm | 01-01 | 0c3f9dbc6 (log 1b24e647a; follow-ups 868a24fe8, 2d39b2027, 0f2ddd37a) |
| 02 | Refuse the delete while a Route names the workload; the delete commit requires the Route-set row it read; Route-first ordering before the `--volumes` refusal | 02-01 | c0692e3b1 (log 4afb1286b) |
| 02 | Remove `routes` from the delete response and accepted event, regenerate OpenAPI, drop the CLI line, in one commit with every consumer | 02-02 | 970ed5d13 |
| 02 | Route admission: one head-first Declared-Service read shared by the owner and the frontend resolver, `route_target_refused` per target class, the owner's apply as a `txn` requiring the head bytes it read | 02-03 | ef2af4431 (progress 47fb773e2) |

Earlier waves: DISCUSS 514782fe0, 043b3c208; DESIGN 69f61aba3, f33e31e33; DISTILL beb333db3, 331d07c45, ba5832f3e, roadmap 974a47411.

Other deliverables: the E25 verification capture, operator documentation and a blog post (finalization record), and the `placement-lint` check described under "Lessons".

### Gates

- Slice 1 full suite, `overdrive-cli` and conformance: 428/428.
- Slice 2 full suite, `overdrive-control-plane`, `overdrive-gateway`, `overdrive-cli`, `overdrive-system-conformance`: 2441/2442. The one failure is `overdrive-cli` `vsock_fault_matrix::the_serve_owners_death_resets_every_far_end_and_the_next_boot_reclaims_the_vm` (Eof where Reset was expected). It reproduces on the slice-1 commit with no slice-2 change and is outside this feature; it is not fixed or tracked here.
- Workspace clippy `-D warnings` and doctests green. DES integrity verified for all 4 steps.
- Mutation testing is disabled by project policy; no mutation gate ran.
- A five-lens code review followed each slice: no blockers. Findings applied: test narration cleanup and one duplicated test removed.

## Lessons learned and issues encountered

- **Behaviour tests were first placed in `overdrive-cli`.** DISTILL put the delete and admission behaviour tests in `overdrive-cli`; they start `serve` in-process, so they were proving server and cross-owner behaviour. They were moved to `tests/conformance`, with the CLI keeping only its own surface (argument parsing, rendering, mapping of scripted control-plane answers). The incident produced a `.claude/rules/testing.md` rule ("A test belongs with the behaviour it proves, not with the entry point it starts"), a `placement-lint` check (`cli-test-starts-server`, c379d345d) and GH #428, which tracks moving the legacy CLI tests that still start the server.
- **Two reproductions retired.** Two identity-pin conformance reproductions of the previous feature (the `native_metal_kvm_..._refuses_...` end-to-end tests) were retired in 974a47411 because their trigger, a Route naming a workload that is gone, became unreachable under ADR-0424 and ADR-0425. The pin's connector gate still covers a recycled address that arrives by another route; the retired tests only built it through the now-refused delete.
- **02-01's RED was logged before it was run.** The RED event is stamped 00:41, ahead of the run that confirmed it. The DES log is complete but the order is not the one the contract intends.
- **02-02 ran RED for one of four activated tests.** The other three are pinned by their `should_panic` strings. 01-01's RED is logged `SKIPPED` as not applicable: the pending state was pre-proven RED by the DISTILL scaffolds, and the markers were removed and driven to GREEN.
- **02-03 was blocked once.** Its first GREEN failed: three owner-level worlds in `public_ingress_gateway_boot_shutdown.rs` declared a Route with no Service deployed and now got 409 `route_target_refused`. The fixtures were brought level (they deploy the Service first, as production must) and GREEN passed at 03:50.
- **The one failing slice-2 test is pre-existing** (above), reproduced on the slice-1 commit rather than assumed.
- **Check order mattered for atomicity.** The owner's old resolver read the body row before the head; a `Require` that pins the head needs the head read first, or a body from an older incarnation can pass. The shared read is head-first for that reason.

## Issues and limitations

| Item | State |
|---|---|
| [#427](https://github.com/overdrive-sh/overdrive/issues/427) delete leaves a dangling Route | Resolved by this feature; to be closed at finalize |
| [#355](https://github.com/overdrive-sh/overdrive/issues/355) CLI verbs for the gateway | Partly delivered: the Route withdraw verb. The gateway status verb remains; the issue stays open with a comment |
| [#428](https://github.com/overdrive-sh/overdrive/issues/428) legacy `overdrive-cli` tests that start the server | Created during this feature |
| [#425](https://github.com/overdrive-sh/overdrive/issues/425), [#424](https://github.com/overdrive-sh/overdrive/issues/424), [#352](https://github.com/overdrive-sh/overdrive/issues/352) | Untouched. #425 does not matter to the strict policy; #352 means the refusal names one Route |

No new scope limitation was introduced. A property of the mechanism, not a limitation: the refusal names a single Route because the Route set is a singleton until #352 lifts it.

## E25 status

`verification/expectations/E25-refused-delete-of-a-routed-service-names-the-withdraw-command/` is **satisfied** (independent audit 2026-12-28, native metal, SHA `47fb773e`, valid for that SHA and substrate only). Verified: the refused delete exits non-zero and prints the withdraw command, a refusal changes nothing (describe unchanged, hostname still answers 200 with the same body), an unrouted Service's delete is accepted in the same node state, `route withdraw` prints `Route 'pay-route' withdrawn.` and the `Endpoint:` line and ends the exposure, the same delete then goes through, and a second withdraw prints `was already withdrawn.`

Claim correction: the first claim predicted a 404 after the withdraw. That was a wrong prediction about pre-existing behaviour: the public-ingress design unbinds the listener when the last Route is withdrawn, so a client gets connection refused and the gateway status reports `listener_bound:false`, `unavailable:"route_absent"`. The claim, the runner's check 4.2 (a trailing slash on one side of the endpoint comparison) and check 4.3 were corrected; all three capture attempts are retained unchanged under `evidence/runs/`, and the satisfying run is the third (`20261228T064702.424693402Z-2209204`).

## Finalization record

- **EDD verification:** E25, satisfied (above). It stays at its permanent home.
- **Documentation (committed in e61b73a7b), under `website/content/docs/`:**
  - `how-to/delete-a-workload.mdx`
  - `how-to/expose-a-service-publicly.mdx`
  - `reference/cli.mdx`
  - `concepts/public-ingress-gateway.mdx`
- **Blog post:** `website/content/blog/refuse-to-delete-a-service-a-route-names.mdx`
- **Validation:** website `bun run typecheck`, `lint`, `build`, `assert:one-index` (57 pages, 22 blog) and `test:blog` all passed.
- **Reviewer verdict:** independent documentation review (`nw-documentarist-reviewer`, 2026-12-28): approved, with non-blocking fixes applied (the concept-page refusal sentence, the blog's run-count sentence, the Quint definition).
- **Review artifact:** none committed; the review output was conversational.
- **Closed issues:** #427 is to be closed with a comment linking this record. #355 stays open (verb half delivered, status verb remains).
- **Metal cleanup: after the E25 evidence was pulled back, the box's remote checkouts this feature used were removed on 2026-12-28 (`~/overdrive-worktrees/d9a346cc…`, 116 GB, the workspace checkout with its build output; `~/overdrive-worktrees/ea88baf5…`, 21 GB, a temporary checkout used to confirm the unrelated `vsock_fault_matrix` failure on the pre-slice-2 commit).**
- **Known-gap records:** `docs/feature/workload-deletion/feature-delta.md` (R3 and the DD-9 admission row) and `docs/feature/gateway-upstream-identity-pinning/feature-delta.md` (the known-gap row) carry a present-tense note that ADR-0424 and ADR-0425 and the withdraw verb close the gap (DISCUSS DoD item 5); the earlier text stays as history. The matching rows in the two earlier evolution records were annotated the same way.

## Migrated and permanent artifacts

Phase B is a no-op: every lasting artifact of this feature already lives in a permanent location, and nothing was copied during finalization.

- ADRs: `docs/product/architecture/adr-0424-*.md`, `adr-0425-*.md`, `adr-0426-*.md`
- Architecture: `docs/product/architecture/brief.md` (section "Route-to-Service reference integrity")
- Research: `docs/research/gateway/route-to-service-reference-integrity-comprehensive-research.md`
- Verification: `verification/expectations/E25-refused-delete-of-a-routed-service-names-the-withdraw-command/`
- Journeys and jobs: `docs/product/journeys/retire-a-workload.yaml` and `docs/product/jobs.yaml` (J-OPS-008, J-OPS-009), already in `docs/product/`
- Formal model: none (ruled not applicable)

Retained only in delivery history (`docs/feature/refuse-delete-of-a-routed-service/`, not copied): `feature-delta.md` (interface contracts, Lifecycle Gate Ownership, test list and placement), `slices/`, `distill/red-classification.md`, `deliver/roadmap.json` and the DES execution log.
