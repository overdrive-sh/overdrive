# ADR-0389: The declaration is removed in the completion transaction, not at the delete call

## Status

Accepted (2026-12-06, user approval of DD-1). DESIGN of `workload-deletion`, GH #211; E1, R4. **Changes D10's timing** (DISCUSS: the live keys are removed by the delete); see the feature-delta "Changed assumptions".

## Context

A Deleting workload needs, until its last teardown step, its declared kind, listeners, digest and declared volume. `ServiceLifecycle` and `ServiceMapHydrator` hydrate from the body and purge the dataplane through the existing stop path only while it is present; the boot rebuilds of listener facts and the frontend address scan bodies; `read_job` returns no digest exactly when the body is absent. Entry contract E1 says the intent is removed only after the node reports the volume removed, and a same-id redeploy is refused meanwhile.

## Decision

Accepting a delete appends the deletion request and moves the head to `Deleting`; the body, the kind, `/stop`, `/generation` and every other live sibling stay. Placement treats a `Deleting` head as withdrawn (nothing is placed or restarted). The one transaction that moves the head to `Deleted` also removes the body and every non-lineage sibling of the id, the sibling set decided by the key type's classifier and never by a list. The id is therefore held by the declaration itself until everything the workload owned has been released.

## Alternatives considered

- **Remove the body when the delete is accepted** (D10 as worded). Rejected: every consumer of the body would need a withdrawn-spec fallback, the purge and the digest read would strand (the OQ1 failure), and stop/restart/submit would need a separate "held" signal.
- **Remove the live siblings at the delete but keep the body.** Rejected: a stray `/stop` written by a racing handler cannot then be told from a live one; removal at completion, under the head guard (ADR-0382), leaves no window.

## Consequences

Positive: E1 holds literally; no reader changes; the VIP digest is always readable while a release is owed. Negative: consumers that treat body presence as live must also consult the head (placement, `tunnel`, the gateway resolver); the feature-delta lists each.

Links: ADR-0381, ADR-0382, ADR-0385; feature-delta § DESIGN.
