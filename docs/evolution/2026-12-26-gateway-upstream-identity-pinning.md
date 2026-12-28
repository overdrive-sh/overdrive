# Gateway upstream identity pinning: evolution record

Finalized 2026-12-26. Feature directory (delivery history, kept): `docs/feature/gateway-upstream-identity-pinning/`.

## Summary

A Route's public hostname now reaches only the workload its Service names. When the gateway selects a backend whose workload identity is not the identity of the Route's Service, the connector refuses it before the client mTLS handshake: the public answer is an empty 502, no handshake or request octet reaches the selected workload, and `serve` records one `warn` event naming the Route, the expected Service and the selected workload (bounded to one per Route generation per 60 s, the first at once). A backend id's identity association now retires with the id, so a read of a departed id is refused and the next holder of an endpoint gets a fresh id.

3 steps in 3 slices, delivered through the production entry points (`overdrive serve`, `overdrive deploy`, the public gateway). The DES log shows a complete trace for every step; DES integrity passes for all 3.

## Business context

Before this feature, deleting Service `A` while its public Route stayed declared, then deploying `B` that was handed `A`'s VIP on the same port, sent `A`'s public traffic to `B` (GH #423, recorded as a known gap by workload deletion). Outcome KPIs, from `feature-delta.md`:

| KPI | Claim | Result |
|---|---|---|
| K1 (north star, safety) | 0 of N requests reach a non-named workload across the recycled-VIP and new-VIP reproductions | Met: the two real-kernel conformance arms through `run_server` on native metal refuse with a status-only 502 (K1's measure names the receiving workload's receipt counter as the oracle); the seeded sim invariant holds across 64-seed replays |
| K2 (guardrail) | 0 false refusals after a restart or same-id redeploy | Met: `native_metal_kvm_public_ingress_gateway_still_serves_a_restarted_and_a_same_id_redeployed_service` and the end-to-end boundary stay green |
| K3 | The first refusal is identifiable from `serve` output at default verbosity | Met in substance, partially in wording: see E24 below |

K1/K3 baselines are in this record; `docs/product/kpi-contracts.yaml` is the docs-platform feature's contract only and does not track them (its header says other features record baselines in their evolution records), so it is unchanged.

## Key decisions

All approved by the user (DESIGN 2026-12-25; association retirement 2026-12-26). Design content: `feature-delta.md` (DDD-1 to DDD-10, interface contracts C-1 to C-6, gates G-1 and G-2).

| Decision | ADR |
|---|---|
| The identity a request may reach is `SpiffeId::for_workload(Route.service_listener().service())`, a pure function of the Route, granularity = workload id (amends ADR-0346 in place) | [ADR-0408](../product/architecture/adr-0408-a-gateway-request-reaches-only-the-workload-its-routes-service-names.md) |
| The connector compares before the handshake, with its own typed error `UpstreamNotRouteService`, mapped to a status-only 502; `NoBackend` stays 503; `authenticate` is unchanged as the cryptographic backstop | [ADR-0409](../product/architecture/adr-0409-the-gateway-connector-refuses-a-selected-backend-that-is-not-the-routes-service-before-the-handshake.md) |
| The refusal records one default-visible `warn` event per Route generation per 60 s, claimed by one atomic compare-exchange; no suppressed count, no knob | [ADR-0410](../product/architecture/adr-0410-an-identity-refusal-records-one-default-visible-event-per-route-per-interval.md) |
| A backend id's identity association and allocator memo retire together in the commit that removes the id from every committed generation | [ADR-0421](../product/architecture/adr-0421-a-backend-ids-identity-association-retires-with-the-id.md) |
| Binding each guest address to its holder's workload (proposed direction for #424, not part of this feature) | [ADR-0423](../product/architecture/adr-0423-a-guest-address-is-programmable-only-while-bound-to-its-holder.md) (Proposed) |

## Work completed

Source: `deliver/roadmap.json` and the DES log.

| Slice | Outcome | Step | Commits |
|---|---|---|---|
| 01 | Refuse a backend that is not the Route's Service: the connector gate, the status-only 502, ordering independence in the seeded sim (planner draws the two address rows) | 01-01 | b525ba4f1, review fixes 6d3342d5a, 0085af936, fdaae604c |
| 02 | Say why the hostname was refused: the expected identity derived once per Route generation on the snapshot, the bounded `warn` event, the two real-kernel conformance arms | 02-01 | f774aaa11 (RED log 4e1d00589) |
| 03 | The association retires with the id on apply and withdraw, one memo release site, Sim mirrors, seeded departed-id observation | 03-01 | e7888f7f5, Quint evidence 227deeed2, review fixes 4c42ac928, 3c65e3b89 |

Other deliverables: the Quint specification `specs/quint/public-ingress-gateway/` extended (38 checks; `verify-evidence` passes); the E24 verification capture; website documentation and a blog post (finalization record).

Gates: per-slice full suites on metal 865/865, 867/867 and 2161/2161; workspace clippy and doctests green each slice; a five-lens code review per slice with fixes applied. Mutation testing is disabled for this repo.

## The review-found race and the production trace that reshaped it

After slice 01, review found a race in the connector: the selected backend's identity is read from the association after `connect(2)`, and the association outlives its id (it is kept for the process lifetime, and the allocator memo is released only by a best-effort sweep). A late read of a departed id returns the old workload, so the identity is not bound to the selection. The first DESIGN answer was an epoch fence on the receipt (option b); it was modelled in Quint and iterated through review.

The reshaping came from a production-order trace done in DESIGN (`feature-delta.md` § "Association retires with its id", rows P1 to P7): a guest of workload A cannot answer at endpoint E after the dataplane programs E as B (the address is released only after the VMM is gone); and a workload's deletion does not complete until the dataplane purge landed, so a frontend never carries a second workload without an empty generation between. The only production window the fence defended was narrow (a boot-reserved lease or a cursor wrap before retraction), and the fence added a receipt-shaped contract for it. Retiring the association with its id closes the same read for less: the next holder of an endpoint gets a fresh id, and `backend_identities` stops growing without bound. The user chose that option (Decision A) on 2026-12-26 and ruled the Quint budget at 38 checks (Decision E). The fence's Decisions B and C were dropped as not applicable.

The same trace found a separate exposure that this feature does not close: after a `serve` restart the guest pool is empty while persisted `service_backends` rows survive, so a stale row can name an address the pool has reissued, and the wrong tenant can receive the gateway's ClientHello (the exact-peer handshake refuses it; no HTTP octet leaves). The user ruled this out of scope (2026-12-26); it is GH #424, with ADR-0423 as the proposed direction.

## Issues and limitations

| Item | State |
|---|---|
| [#423](https://github.com/overdrive-sh/overdrive/issues/423) the recycled-VIP Route reach | Closed by this feature at finalize, 2026-12-26 |
| [#424](https://github.com/overdrive-sh/overdrive/issues/424) stale persisted `service_backends` rows after a restart | Open. Scope widened by a comment on 2026-12-26 to include the exposure found here. ADR-0423 is the proposed direction, not accepted |
| [#425](https://github.com/overdrive-sh/overdrive/issues/425) the gateway keeps dialling the old VIP after a redeploy; the pin makes it safe, not live | Created by this feature (limitation L1). Open; the new-VIP case is no longer reachable through an operator delete since ADR-0424 (refuse-delete-of-a-routed-service, 2026-12-28) |
| [#352](https://github.com/overdrive-sh/overdrive/issues/352) one Route per node | Open limitation (L6) |
| [#355](https://github.com/overdrive-sh/overdrive/issues/355) no CLI verb to withdraw a dangling Route | Open limitation (L2); the no-CLI-verb part is resolved by `overdrive route withdraw` (refuse-delete-of-a-routed-service, 2026-12-28), and #355 stays open only for the gateway status verb |
| [#81](https://github.com/overdrive-sh/overdrive/issues/81), [#269](https://github.com/overdrive-sh/overdrive/issues/269) operator authorization and tenancy; whoever re-registers a deleted workload id receives the Route's traffic (L7) | Open, related |
| [#242](https://github.com/overdrive-sh/overdrive/issues/242) east-west intended-peer pinning | Open, out of scope (L4) |

The refusal being absent from `GET /v1/gateway/status` (L3) and the fixed 60 s interval (L5) are properties of the mechanism, not limitations, and have no issue.

## Lessons learned and issues encountered

- **02-01's RED was logged after GREEN.** The step's RED phase was not recorded before its GREEN. It was confirmed afterwards by restoring the pre-change files and observing the semantic RED, and the RED event was logged late (4e1d00589). The DES log is therefore complete but not in the order the contract intends.
- **Two conformance tests were red on main between e71685beb and 2d608d4d3.** The Quint spec moved ahead of its quint-connect driver (the spec was updated in DESIGN before DISTILL brought the driver level), so the conformance drivers failed on main for that interval until the ADR-0421 DISTILL commit brought them level.
- **ADR numbering collision.** An ADR-0422 from another feature collided with this feature's proposed address-binding ADR; ours was renumbered ADR-0423 (the file keeps its earlier slug, which is why the title and slug differ).
- **A first DESIGN answer was reshaped by a production trace** (above): the lesson is the repo's own rule, to ground the premise in the real composition before building a fence.
- **01-01 was blocked once** because the existing `dst_gateway_fault` test pinned a closed op-name list that the planner's two new rows broke; the acceptance designer extended it and the step re-ran.

## E24 status

`verification/expectations/E24-gateway-refusal-event-is-visible-at-default-verbosity/` is **partially satisfied** (independent audit 2026-12-26, native metal, kernel 7.0.0-48, SHA 4c42ac928). Claims 2 (carries nothing a client sent) and 3 (a refusal is told apart from a normal request) are satisfied. Claim 1 is partially satisfied: the WARN line prints at the default filter and names `route_id=pay-route`, `expected_service=pay-api` and the selected workload, but the default formatter does not print the event name, so `gateway.upstream.identity_refused` appears nowhere in `serve` output. The claim's wording is kept as authored and the deviation is recorded rather than reworded away. Attempt 1 (the runner grepped the event name) and attempt 2 are both retained. The website how-to and blog describe the line operators actually see.

## Finalization record

- **EDD verification:** E24, partially satisfied (above). It stays at its permanent home.
- **Documentation (committed in c034a81aa):**
  - new/updated under `website/content/docs/`: `how-to/expose-a-service-publicly.mdx`, `how-to/delete-a-workload.mdx`, `concepts/public-ingress-gateway.mdx`
- **Blog post:** `website/content/blog/the-gateway-refuses-a-recycled-address.mdx`
- **Validation:** website `typecheck`, `lint`, `build` and `test:blog` pass.
- **Reviewer verdict:** independent content review, three iterations. Iteration 3 left one MAJOR finding: the blog cited an internal ADR id and status. It was fixed by applying the reviewer's own suggested wording and the checks were re-run green. The final wording was not re-reviewed by a separate pass.
- **Review artifact:** none persisted; the reviews were held in the working session.
- **Closed issues:** #423, closed 2026-12-26 with a comment linking this record after its acceptance was checked against the delivered behaviour. #424 and #425 stay open.
- **Metal-box cleanup:** done 2026-12-26. The feature's remote checkout and build output (about 93 GB under `~/overdrive-worktrees/<checkout key>`) were removed after the E24 and Quint evidence was pulled back and committed. Run records under `/var/lib/overdrive-metal/runs/` are retained by design.
- **Known-gap records updated:** `docs/feature/workload-deletion/feature-delta.md` (the Scope limitations row and the 2026-12-21 user decision) and `docs/evolution/2026-12-24-workload-deletion.md` (the known-limitations row) now mark the recycled-VIP gap closed by this feature.

## Migrated and permanent artifacts

All lasting design content already lives in permanent homes; nothing was copied during finalization.

- ADRs: `docs/product/architecture/adr-0408-*.md`, `adr-0409-*.md`, `adr-0410-*.md`, `adr-0421-*.md` (accepted, implemented) and `adr-0423-*.md` (Proposed)
- Architecture: `docs/product/architecture/brief.md` (gateway section and the dataplane association row, updated at finalize from "accepted, not yet implemented" to implemented, with the ADR-0421 note and the open #424 exposure)
- Formal model: `specs/quint/public-ingress-gateway/` (permanent)
- Verification: `verification/expectations/E24-gateway-refusal-event-is-visible-at-default-verbosity/`
- Journeys and jobs: already in `docs/product/`

Retained only in delivery history (`docs/feature/gateway-upstream-identity-pinning/`, not copied): `feature-delta.md` (interface contracts C-1 to C-6, Lifecycle Gate Ownership, scenario list, test placement), `slices/`, `deliver/roadmap.json` and the DES execution log. The session marker `deliver/.develop-progress.json` is untracked and is removed as session-only state.
