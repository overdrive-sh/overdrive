# ADR-0381: A workload's lifecycle is an immutable revision lineage under a head

## Status

Accepted (2026-12-06, user approval of DD-1). DESIGN of `workload-deletion`, GH #211; builds #397 (split from #180 items 1–3).

## Context

Nothing deletes a `workloads/<id>` key today. The user ruled (R4) that a delete appends a deletion revision, that spec history is kept under a fixed bound, and that a deleted id stays describable (not 404). ADR-0050 deferred `current` and `revisions/<hash>` to #180 and said the aggregate body bytes stay byte-identical when they land. A deleted id must not read as never declared, and an id may be redeployed any number of times, including with byte-identical bytes.

## Decision

A workload id has a **head** (`workloads/<id>/current`): a monotone spec generation, the revision it names, a lifecycle phase (`Declared`, `Deleting`, `Deleted` with its deletion time) and the allocation floor that scopes its incarnation (ADR-0384). Under it sit **immutable revision rows** (`workloads/<id>/revisions/<hash>`): a `Declared` revision carrying the archived intent, and a `DeletionRequested` revision carrying the audit facts (ADR-0388). A revision's key is the hash of its own archived bytes, generation included, so a redeploy of identical bytes is a new row and no row is ever rewritten. The body `workloads/<id>` remains the live declaration of the current Declared revision with unchanged bytes. The head is never evicted (a permanent tombstone, so a deleted id reads `Deleted` and its generation never regresses); revision rows are bounded per id by a small fixed count, oldest generation evicted when a revision is appended. The feature-delta pins the bound, the types and every transition.

## Alternatives considered

- **A bare `deleting` sentinel key, no lineage.** Rejected: contradicts R4's revision history; nothing for audit or #180.
- **Make the head the only copy of the spec (drop the body).** Rejected for this feature: rewrites every reader in one cut for no reachable failure; the body is write-once per incarnation and written in the same transaction as its revision, so the two copies cannot diverge.
- **Content-address a Declared revision by `spec_digest`.** Rejected: delete then redeploy of the same file collides on one key and rewrites an "immutable" row.

## Consequences

Positive: existing readers are untouched (the canonical-record classifier already excludes `current` and `revisions/*`); a deleted id describes as deleted; history survives completion. Negative: spec bytes are stored twice while Declared; one small head row per ever-used id is never evicted (the tombstone policy is #180's).

Links: feature-delta § DESIGN (lineage types, head-transition table); ADR-0048, ADR-0050, ADR-0383, ADR-0389; GH #180, #211.
