# Research: Route-to-Service Reference Integrity Across Platforms

**Date**: 2026-12-27 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium (per-platform ratings below) | **Sources**: 22 pages fetched (official docs unless stated)

## Executive Summary

Platforms split into four models. **Strict reference check**: AWS ALB refuses `DeleteTargetGroup` while any action references the group (`ResourceInUse`) and refuses `CreateRule` naming a missing group (`TargetGroupNotFound`). **Ownership cascade**: Heroku and (by docs inference) Fly, Render and Railway scope a hostname to one app/service, so destroying the owner frees the hostname; the route cannot outlive the thing it names. **Loose with status**: Kubernetes Gateway API accepts an HTTPRoute naming a missing backend, sets `ResolvedRefs=False` / `BackendNotFound`, and the spec mandates a 500 for traffic to the invalid backend. The reference is a namespace/name, so it re-resolves when the Service appears. Ingress is looser still: the spec is silent and the behaviour is controller-defined. **Warn-and-confirm**: Northflank warns when removing a domain linked to deployments; its documentation says nothing about deleting a service that has a linked domain.

Key reading for Overdrive: the evidence supports two internally consistent designs. Strict (refuse on both sides) is what AWS does. Loose-with-status is what Gateway API does, and it works there because the reference is by name and re-resolves; a VIP-bound route does not have that property. No platform surveyed documents a "refuse unless a flag is passed" delete for a route-referenced backend; the closest is Northflank's UI-level warning, and Cloud Run's `--force-override` (which covers domain re-assignment, not service deletion).

Documentation is frequently silent on delete-with-dangling-route (Cloud Run, Render, Railway, Fly, Northflank, Consul). Those are recorded as "undocumented"; they are not inferred.

## Research Methodology
**Search Strategy**: Direct fetch of each platform's official docs / API reference / official GitHub source, plus targeted web searches where a page 404'd. Access date for all sources: 2026-12-27.
**Source Selection**: Per task override, a platform's own documentation is a single authoritative source. Trusted-list domains used: kubernetes.io, docs.aws.amazon.com, cloud.google.com / docs.cloud.google.com, developer.hashicorp.com, fly.io / docs.fly.io, developers.cloudflare.com, github.com (kubernetes-sigs/gateway-api). Override domains: northflank.com, render.com, docs.railway.com, devcenter.heroku.com. Community forums (station.railway.com, discuss.hashicorp.com, Google Groups) are labelled **community / not authoritative** and used only as pointers.
**Quality Standards**: Per-platform single-authority sources, so most confidences are Medium; High only where the spec text is explicit. Documented vs inferred is labelled in each section. Fetch tool returns summarised extracts; quoted strings are as returned by the fetch tool and should be re-checked against the live page before being quoted externally.
**Adversarial validation**: One fetched page (docs.fly.io flyctl apps-destroy) contained agent-directed instructions; ignored and flagged.

## Platform Findings

### 1. Northflank
**Binding**: by IDs and names, not address. Assign-subdomain body: `serviceId` ("The ID of the service to assign the subdomain to."), `projectId`, `portName` ("The name of the port that will be assigned to the subdomain."). Source: [Assign service to subdomain](https://northflank.com/docs/v1/api/domains/assign-service-to-subdomain).

**Delete side (service)**: **Undocumented.** The [Delete service API page](https://northflank.com/docs/v1/api/services/delete-service) lists only permission ("Project > Services > General > Delete") and volume handling; it mentions no domains, subdomains or linked domains. The earlier reading is **confirmed**: delete-service behaviour with linked domains is undocumented.
- The [Link a domain to a port](https://northflank.com/docs/v1/application/domains/link-a-domain-to-a-port) page contains: "Move or unlink domains before removing the port exposure that they require." It does not say what happens if the port is removed or the service deleted. This is advice, not a documented refusal or cascade.
- The [Remove a domain](https://northflank.com/docs/v1/application/domains/remove-a-domain) page: "You will be notified if the domain or subdomain is currently linked to any deployments"; "Removing an apex domain will also remove any subdomains associated with it." This is warn-and-confirm on the **domain** side, not the service side. The [Delete domain API](https://northflank.com/docs/v1/api/domains/delete-domain) says only "Deletes a domain and each of its registered subdomains." (no linked-deployment check documented).
- Unassign: [Unassign subdomain](https://northflank.com/docs/v1/api/domains/unassign-subdomain) "Removes a subdomain from its assigned service." Unlinking can "re-assign them to other ports without having to update your DNS records or re-verify". If the default `code.run` endpoint was disabled, "it will now be active again".
- The "delete service leaves/removes the link" outcome and the dangling response are not documented; not inferred.

**Declare side**: The assign page documents only a 200 response and field validation (IDs: letters/digits/hyphens; `portName` 1-8 chars). It does not document behaviour for a missing service/project/port. Prerequisites (link page): "a verified subdomain added to your Northflank team", "a public or VPC-accessible port configured for a service". Implication (inference): the port must exist at link time. Re-resolve by name: undocumented.
**Dangling surfacing**: undocumented.
**Confidence**: Medium on binding and domain-side warning; Low on service-delete behaviour (silent).

### 2. Kubernetes Ingress (networking.k8s.io/v1)
**Binding**: by name: `service: name: test, port: number: 80` ([Ingress concept page](https://kubernetes.io/docs/concepts/services-networking/ingress/)); the reference resolves in the Ingress's own namespace.
**Delete side (Service)**: The Ingress page does not describe any delete check, finalizer or cascade. Deleting a Service is therefore, by absence of any documented rule, **allowed (d)**; the Ingress object is left in place. (Inference: the page is silent; the Service API has no reverse-reference check.) What clients see is **controller-defined**: the page says "If `defaultBackend` is not set, the handling of requests that do not match any of the rules will be up to the ingress controller". Community reports (not authoritative: [kubernetes-sig-network thread](https://groups.google.com/g/kubernetes-sig-network/c/t6TYb-cuTxM)) describe 503 when a service has no endpoints and 404 from the default backend when no rule matches; ingress-nginx's own docs were not retrieved.
**Declare side**: The page has no statement that the Service must exist; the Ingress API server accepts it (inference from silence; "Resource backends... will fail validation if both are specified" is the only documented validation, and concerns mutual exclusivity). No status condition on Ingress for a missing backend is documented in the page. Re-resolve on reappearance: by name, controller-driven (inference).
**Dangling surfacing**: none in the Ingress API; Ingress status carries only load-balancer addresses. Controller logs/events only (undocumented here).
**Note**: the page states "The Ingress API has been frozen"; Gateway API is the successor.
**Confidence**: Medium (spec silent; behaviour is controller-specific).

### 3. Kubernetes Gateway API HTTPRoute
Sources: [httproute_types.go](https://github.com/kubernetes-sigs/gateway-api/blob/main/apis/v1/httproute_types.go) and [shared_types.go](https://github.com/kubernetes-sigs/gateway-api/blob/main/apis/v1/shared_types.go) (official repo; the gateway-api.sigs.k8s.io `/api-types/httproute/` page returned 404 at fetch time).
**Binding**: by name (`backendRef` group/kind/name/namespace); never by address.
**Declare side**: **Accepted (loose-with-status).** Quote: "A BackendRef is invalid if: It refers to a resource that does not exist. In this case, the Reason must be set to `BackendNotFound`"; "In all cases, the implementation MUST ensure the `ResolvedRefs` Condition on the Route ... is set to `status: False`, with a Reason and Message that indicate what is the cause of the error." Cross-namespace without ReferenceGrant: `RefNotPermitted`. `RouteConditionResolvedRefs` lists False reasons `RefNotPermitted`, `InvalidKind`, `BackendNotFound`, `UnsupportedProtocol`; `RouteReasonBackendNotFound`: "used with the "ResolvedRefs" condition when one of the Route's rules has a reference to a resource that does not exist."
**Data-plane behaviour**: "If *all* entries in BackendRefs are invalid, and there are also no filters specified in this route rule, *all* traffic which matches this rule MUST receive a 500 status code." and "500 status codes MUST be returned for requests that would have otherwise been routed to an invalid backend." (Mixed valid/invalid backends: invalid share gets 500, weights unchanged.)
**Delete side**: Deleting the Service is **allowed (d)**; the Route flips to `ResolvedRefs=False`/`BackendNotFound` (the spec requires that condition for a nonexistent resource; it does not describe the Service delete itself). Re-resolve when a Service of that name reappears: follows from controllers reconciling the status condition against current state (inference; the quoted text defines invalidity as a property of current state, not a latch).
**Dangling surfacing**: yes: status condition on the Route with Reason + Message; visible via `kubectl describe httproute`.
**Confidence**: High on declare-side and 500 requirement (spec text explicit); Medium on delete-side flow (inferred from "does not exist" semantics).

### 4. AWS Application Load Balancer
**Binding**: by ARN (resolved ID), not name.
**Delete side**: **Refused (a).** [DeleteTargetGroup](https://docs.aws.amazon.com/elasticloadbalancing/latest/APIReference/API_DeleteTargetGroup.html): "You can delete a target group if it is not referenced by any actions." Error `ResourceInUse`: "A specified resource is in use. HTTP Status Code: 400". Deleting the group does not affect registered targets.
**Declare side**: **Refused.** [CreateRule](https://docs.aws.amazon.com/elasticloadbalancing/latest/APIReference/API_CreateRule.html) error `TargetGroupNotFound`: "The specified target group does not exist. HTTP Status Code: 400".
**Dangling surfacing**: n/a: the dangling state is unrepresentable. (Not covered by the doc: what happens for a target group with zero registered targets; that is a different, empty-backend case.)
**Confidence**: High (explicit API contract).

### 5. Google Cloud Run domain mappings
Sources: [Mapping custom domains](https://docs.cloud.google.com/run/docs/mapping-custom-domains), [gcloud run domain-mappings create](https://docs.cloud.google.com/sdk/gcloud/reference/run/domain-mappings/create).
**Binding**: mapping names a service by name (`--service`: "Create domain mapping for the given service. ... This must be specified.").
**Delete side (service)**: **Undocumented.** The mapping page does not address deleting a service that has a mapping. Domain mappings are marked "in the preview launch stage... not production-ready ... not recommended for production services."
**Declare side**: Undocumented for a nonexistent service (gcloud page says nothing). Reassigning an already-mapped domain requires `--force-override` ("That domain will be removed from the other service to point to this one."), which is a conflict guard on the **domain**, not a service-existence guard.
**Dangling surfacing**: undocumented. Load-balancer serverless-NEG alternative not researched (see gaps).
**Confidence**: Low (silent docs).

### 6. Fly.io
Sources: [Custom domain docs](https://docs.fly.io/networking/custom-domain), [flyctl apps destroy](https://docs.fly.io/flyctl/apps-destroy).
**Binding**: certificates/hostnames are per app ("List the certificates associated with an app"; "Remove a certificate from an app for the given hostname"). The hostname is a property of the app, not a standalone route object.
**Delete side**: `apps destroy` is "Permanently destroy the apps named as arguments. This can't be undone." The page does not mention certificates or hostnames, so cascade of certs is **undocumented** (ownership model implies the hostname config cannot outlive the app; inference). DNS left at the customer's registrar is outside Fly's control; the custom-domain page does not cover dangling DNS.
**Declare side**: no separate route-to-service reference exists; hostname is added to an existing app (the app must exist to run `fly certs add -a`; inference).
**Dangling surfacing**: undocumented.
**Confidence**: Low-Medium.

### 7. Render
Sources: [Custom domains](https://render.com/docs/custom-domains); API reference listing "Delete a custom domain for a service given the service id and custom domain id or name" (via [api-docs.render.com](https://api-docs.render.com/reference/delete-custom-domain), surfaced by search, not fetched).
**Binding**: custom domains are children of a service (service-id-scoped API path); by ID.
**Delete side**: **Undocumented** (the custom-domains page does not cover service deletion; `render.com/docs/delete-service` returned 404). Ownership model implies cascade/free (inference).
**Declare side**: domain is added to an existing service; reference-to-missing-service not applicable (child resource).
**Dangling surfacing**: undocumented. Tangential: after disabling the onrender.com subdomain "all requests to it receive a 404 response".
**Confidence**: Low.

### 8. Railway
Source: [Working with domains](https://docs.railway.com/networking/domains/working-with-domains).
**Binding**: "Custom domains can be added to a Railway service" (child of service).
**Delete side**: **Undocumented** in the fetched page (no mention of service deletion or domain removal). Community reports ([station.railway.com](https://station.railway.com/questions/custom-domain-taklamakangreenwall-org-st-37d2450a), not authoritative) describe a domain "stuck on deleted service" requiring support to release it and a `404 "Application not found"` with `x-railway-fallback` header served by Railway's edge for unbound domains. Treated as pointer only.
**Declare side**: Domain added to existing service; before verification "requests to your custom domain will return a 404 error even after the CNAME resolves".
**Confidence**: Low.

### 9. Heroku
Source: [Custom domains](https://devcenter.heroku.com/articles/custom-domains).
**Binding**: domains belong to an app. "A given domain can be added to only a single Heroku app."
**Delete side**: **Cascade/free (b).** "If you destroy the app, any custom domains assigned to it gets freed. You can subsequently assign them to other apps." Customer-side DNS is not cleaned: "If you decide to remove a Heroku app but do not remove or update your corresponding DNS record, you become vulnerable to Subdomain Takeover attacks." What a dangling DNS name serves is undocumented.
**Declare side**: n/a (domain is added to an existing app; `example.com is currently in use by another app` on conflict).
**Dangling surfacing**: none documented (freed domain, only the takeover warning).
**Confidence**: High on cascade; Low on dangling response.

### 10. Cloudflare Tunnel public hostnames
Sources: [Common errors](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/troubleshoot-tunnels/common-errors/), [DNS records](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/routing-to-tunnel/dns/).
**Binding**: hostname → tunnel (CNAME to tunnel ID) → ingress rule `service` string (an address/URL such as `http://localhost:8080`), unchecked at config time (no validation documented; ingress-config page 404'd).
**Delete side**: tunnel delete behaviour **undocumented** on fetched pages ("The page doesn't say what happens"). Independent DNS record: "The DNS record and the tunnel are independent." "If a tunnel stops, the DNS record is not deleted — visitors will see a `1016` error." (**Note**: the common-errors page attributes a tunnel-not-connected state to error **1033**: "indicates your tunnel is not connected to Cloudflare's network"; the DNS page attributes 1016 to the stopped-tunnel case. Treat the two code attributions as unresolved; see Conflicts.)
**Dangling origin**: **502** "Unable to reach the origin service. The service may be down or it may not be responding to traffic from cloudflared" when the tunnel is up but the origin is unreachable (connection refused, wrong port/protocol).
**Declare side**: accepted without origin check (origin is an address, not a named resource); error appears at request time.
**Dangling surfacing**: tunnel status (Inactive/Down/Degraded/Healthy) in dashboard; origin failures in `cloudflared` logs.
**Confidence**: Medium (explicit on 502/1033; silent on delete).

### 11. Consul API gateway / ingress gateway (Nomad)
Sources: [Ingress gateway](https://developer.hashicorp.com/consul/docs/north-south/ingress-gateway) ("Ingress gateways are deprecated. Use Consul API gateways..."), [API gateway overview](https://developer.hashicorp.com/consul/docs/north-south/api-gateway), [HTTP route reference](https://developer.hashicorp.com/consul/docs/reference/config-entry/http-route).
**Binding**: by service name in the Consul catalog.
**Delete/declare**: The fetched official pages are **silent** on a route naming a service with no registered instances / missing service. Community forum reports ([discuss.hashicorp.com](https://discuss.hashicorp.com/t/is-it-possible-to-create-httproute-with-external-service-as-backend/61239), not authoritative) show `ResolvedRefs=False`/`BackendNotFound` on Consul's Kubernetes API gateway, matching Gateway API semantics. Nomad itself has no ingress object; it delegates to Consul. 
**Confidence**: Low.

### Not researched
Kong, Envoy Gateway, Traefik, and Cloud Run via load-balancer serverless NEG: out of turn budget (see Knowledge Gaps).

## Comparison Table

| Platform | Delete side | Declare side | Binding | Dangling surfaced? |
|---|---|---|---|---|
| Northflank | Undocumented for service delete. Domain delete: warns if linked to deployments (warn-and-confirm, domain side) | Undocumented (only field validation; port must exist per prerequisites) | serviceId + projectId + portName (IDs/names) | Undocumented |
| K8s Ingress | Allowed (no documented check); controller-defined response (commonly 503/404, community) | Accepted (spec silent) | Name (namespace-local) | No (no status condition) |
| Gateway API HTTPRoute | Allowed; Route flips to `ResolvedRefs=False`/`BackendNotFound`; traffic gets 500 (MUST) | Accepted; same status + 500 | Name (group/kind/name/ns) | Yes: Route status condition |
| AWS ALB | Refused: `ResourceInUse` (400) | Refused: `TargetGroupNotFound` (400) | ARN (resolved ID) | n/a (unrepresentable) |
| Cloud Run domain mapping | Undocumented | Undocumented | Service name (`--service`) | Undocumented |
| Fly.io | `apps destroy` permanent; cert/hostname fate undocumented (ownership model) | Hostname attached to existing app | Per-app | Undocumented |
| Render | Undocumented (child of service) | Child of existing service | Service ID (path-scoped) | Undocumented |
| Railway | Undocumented officially (community: stuck/orphaned domain, edge 404 "Application not found") | Child of existing service; 404 until verified | Service child | Undocumented |
| Heroku | Cascade: domains freed on app destroy | n/a (domain added to existing app) | Per-app | No (takeover warning only) |
| Cloudflare Tunnel | Tunnel delete undocumented; DNS record independent and not deleted | Accepted, no origin check | Tunnel ID + origin address string | Tunnel status; 502 / 1033 / 1016 at request time |
| Consul API gw | Undocumented officially (community: `BackendNotFound`) | Undocumented officially | Service name | Via Gateway API status (community) |

## Synthesis: Models

1. **Strict reference check (refuse both sides)**: AWS ALB. Dangling is unrepresentable; the cost is ordering constraints on the operator (remove rule, then group). Evidence: High.
2. **Ownership cascade**: Heroku (documented); Fly, Render, Railway (domain is a child/attribute of the app/service; inference). The route has no independent lifecycle. This is the model when the route object is *part of* the service rather than a separate resource; it is not directly analogous when the route is a separate resource that names a service (Overdrive's case).
3. **Loose with status + name binding**: Kubernetes Gateway API (and Consul on k8s, community). Declare and delete both allowed; the dangling state is a first-class, queryable condition; the data plane fails closed with a defined code (500) rather than a wrong-target response; the reference re-resolves by name. Ingress is the weaker variant (loose, no status, controller-defined response).
4. **Warn-and-confirm**: Northflank, only on the domain-removal side and documented as a UI notification; nothing documented on service deletion. Cloud Run `--force-override` is a flag-gated override but for domain re-assignment. No platform in the survey documents a flag-gated override of a refused delete of a referenced backend (gap, not evidence of absence).
5. **Silent / unspecified**: Cloud Run, Render, Railway, Fly, Northflank (service delete), Consul. Platforms with separate hostname resources often leave this undocumented, so these cannot be cited as support for any model.

## Implications for Overdrive

Mapping evidence onto the three candidate models. This section does not choose.

Context: a public Route names a Service's listener; today the Route binds to the Service's VIP; a freed VIP can be reassigned; the upstream identity pin makes a recycled VIP answer 502; deleting a Route-named Service currently leaves the Route dangling (503 then 502).

**Strict (refuse delete of a Route-named Service; refuse Route to a missing Service).**
- Precedent: AWS ALB, the only platform with explicit documented refusal on both sides (High). Heroku/ownership-style platforms avoid the question by making the route a child.
- Fit: removes the dangling state and the VIP-recycling question for the delete path; cost is operator sequencing (withdraw Route, then delete Service) and a Route-withdrawal verb. Strictness covers declare only at declare time; it does not on its own cover a Service being deleted by another path.

**Loose, Kubernetes-style (allow both, surface dangling, re-resolve by name; issue #425).**
- Precedent: Gateway API (High on spec text): status condition with reason, mandated fail-closed code (500), name-based binding that re-resolves.
- Evidence caveat: the precedent's safety rests on binding **by name**. Overdrive's current Route binds to the VIP; the evidence does not show any platform that is loose *and* address-bound. Under Gateway API the fail-closed behaviour is a spec MUST, and Overdrive's analogue is the identity pin (502 on recycled VIP), which fail-closes but with a different code than the 503-then-502 sequence seen today. Whether name re-resolution means delete-then-recreate silently re-attaches the Route is a policy question the evidence only shows Gateway API answering "yes".
- Ingress shows the weak variant (loose, no status, undefined response); the evidence supports the status condition as the distinguishing feature.

**Warn-and-confirm (refuse unless explicit flag).**
- Precedent: weakest. Northflank's warning is documented only for domain removal and only as a notification; Cloud Run's `--force-override` guards domain conflicts. No surveyed platform documents refusing delete of a referenced backend unless forced. Evidence is a design extrapolation, not a platform pattern.

Cross-cutting evidence: (a) platforms that fail closed on a dangling route do so with a defined code (500 in Gateway API; 502 for Cloudflare unreachable origin); none serve a different workload; (b) every platform that allows dangling either surfaces status (Gateway API) or leaves it unsurfaced (Ingress, Heroku DNS) and the unsurfaced cases carry a documented takeover/confusion risk (Heroku subdomain takeover warning).

## Knowledge Gaps

- **Northflank service-delete vs linked domains**: Looked at: Delete service API, Assign/Unassign subdomain, Delete domain, Link a domain to a port, Remove a domain. All silent. Recommendation: test against a sandbox account or ask support. Confirmed the earlier reading.
- **Cloud Run, Render, Railway, Fly, Consul delete/declare behaviour**: official pages silent; Render `delete-service` and Cloudflare tunnel delete/ingress pages returned 404 (possibly moved). Recommendation: re-fetch with current URLs or test empirically.
- **Ingress controller behaviour for missing Service** (ingress-nginx / Traefik / Envoy Gateway): official controller docs not retrieved; only community reports (503/404). Recommendation: read ingress-nginx source/docs.
- **gateway-api.sigs.k8s.io** HTTPRoute page returned 404; spec taken from the official repo source comments instead.
- **Kong, Envoy Gateway, Traefik** not researched.
- **ALB listener rule when target group exists but is empty** (503 behaviour) not researched.

## Conflicting Information
### Conflict 1: Cloudflare error code for a stopped tunnel
**Position A**: "If a tunnel stops, the DNS record is not deleted — visitors will see a `1016` error." Source: [Cloudflare DNS routing page](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/routing-to-tunnel/dns/).
**Position B**: "A `1033` error indicates your tunnel is not connected to Cloudflare's network". Source: [Common errors](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/troubleshoot-tunnels/common-errors/).
**Assessment**: Both are Cloudflare official; unresolved. May reflect different eras of the docs. Not decision-relevant beyond "provider-specific error page, not the app's".

## Source Analysis
| Source | Domain | Reputation | Type | Access | Cross-verified |
|---|---|---|---|---|---|
| Gateway API httproute_types.go / shared_types.go | github.com (kubernetes-sigs, official) | High (official repo) | official | 2026-12-27 | Y (two files agree) |
| Kubernetes Ingress concept | kubernetes.io | High | official | 2026-12-27 | N |
| AWS DeleteTargetGroup / CreateRule | docs.aws.amazon.com | High | official | 2026-12-27 | Y (paired) |
| Cloud Run mapping / gcloud | docs.cloud.google.com | High | official | 2026-12-27 | N |
| Northflank docs (6 pages) | northflank.com | High (override, own docs) | official | 2026-12-27 | Partially |
| Heroku custom domains | devcenter.heroku.com | High (override) | official | 2026-12-27 | N |
| Fly custom domain, apps destroy | docs.fly.io | High | official | 2026-12-27 | N |
| Render custom domains | render.com | High (override) | official | 2026-12-27 | N |
| Railway domains | docs.railway.com | High (override) | official | 2026-12-27 | N |
| Cloudflare common errors, DNS routing | developers.cloudflare.com | High | official | 2026-12-27 | Y (conflict noted) |
| Consul pages | developer.hashicorp.com | High | official | 2026-12-27 | N |
| station.railway.com, discuss.hashicorp.com, Google Groups | community | Low-Medium (pointers only, not cited as fact) | community | 2026-12-27 | N |

## Recommendations for Further Research
1. Empirically test Northflank service delete with a linked subdomain, and Cloud Run domain-mapping with deleted service (docs silent).
2. Read ingress-nginx / Envoy Gateway / Traefik source for missing-backend response and status surfacing.
3. If Overdrive chooses the loose model, research how Gateway API implementations handle delete-then-recreate with a different backing Service identity (Service UID) to inform the VIP/identity-pin question.

## Full Citations
[1] kubernetes-sigs. "httproute_types.go". github.com/kubernetes-sigs/gateway-api. https://github.com/kubernetes-sigs/gateway-api/blob/main/apis/v1/httproute_types.go. Accessed 2026-12-27.
[2] kubernetes-sigs. "shared_types.go". https://github.com/kubernetes-sigs/gateway-api/blob/main/apis/v1/shared_types.go. Accessed 2026-12-27.
[3] Kubernetes. "Ingress". https://kubernetes.io/docs/concepts/services-networking/ingress/. Accessed 2026-12-27.
[4] AWS. "DeleteTargetGroup". https://docs.aws.amazon.com/elasticloadbalancing/latest/APIReference/API_DeleteTargetGroup.html. Accessed 2026-12-27.
[5] AWS. "CreateRule". https://docs.aws.amazon.com/elasticloadbalancing/latest/APIReference/API_CreateRule.html. Accessed 2026-12-27.
[6] Northflank. "Assign service to subdomain". https://northflank.com/docs/v1/api/domains/assign-service-to-subdomain. Accessed 2026-12-27.
[7] Northflank. "Unassign subdomain". https://northflank.com/docs/v1/api/domains/unassign-subdomain. Accessed 2026-12-27.
[8] Northflank. "Delete service". https://northflank.com/docs/v1/api/services/delete-service. Accessed 2026-12-27.
[9] Northflank. "Delete domain". https://northflank.com/docs/v1/api/domains/delete-domain. Accessed 2026-12-27.
[10] Northflank. "Remove a domain". https://northflank.com/docs/v1/application/domains/remove-a-domain. Accessed 2026-12-27.
[11] Northflank. "Link a domain to a port". https://northflank.com/docs/v1/application/domains/link-a-domain-to-a-port. Accessed 2026-12-27.
[12] Google Cloud. "Mapping custom domains". https://docs.cloud.google.com/run/docs/mapping-custom-domains. Accessed 2026-12-27.
[13] Google Cloud. "gcloud run domain-mappings create". https://docs.cloud.google.com/sdk/gcloud/reference/run/domain-mappings/create. Accessed 2026-12-27.
[14] Fly.io. "Custom domains"; "flyctl apps destroy". https://docs.fly.io/networking/custom-domain ; https://docs.fly.io/flyctl/apps-destroy. Accessed 2026-12-27.
[15] Render. "Custom domains". https://render.com/docs/custom-domains. Accessed 2026-12-27.
[16] Railway. "Working with domains". https://docs.railway.com/networking/domains/working-with-domains. Accessed 2026-12-27.
[17] Heroku. "Custom domains". https://devcenter.heroku.com/articles/custom-domains. Accessed 2026-12-27.
[18] Cloudflare. "Common errors"; "DNS records" (Tunnel). URLs in section 10. Accessed 2026-12-27.
[19] HashiCorp. "Ingress gateway"; "API gateway"; "HTTP route". developer.hashicorp.com/consul/docs/... Accessed 2026-12-27.

## Research Metadata
Examined ~26 pages/searches | Cited 19 primary + community pointers | Cross-refs: ALB pair, Gateway API files, Cloudflare pair | Confidence: High ~25% (ALB, Gateway API, Heroku cascade), Medium ~30%, Low ~45% (many undocumented) | Output: docs/research/gateway/route-to-service-reference-integrity-comprehensive-research.md
