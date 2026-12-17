# ADR-0405 — `WorkflowEngine::start` takes the instance claim before it loads the journal

## Status

Accepted 2026-12-17 as decision 2 of ADR-0403 (review finding B1); recorded as its own decision, unchanged in content, at the design review of 2026-12-18. Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal publication" (P5). Model: `specs/quint/workflow-terminal/` (hazard `wt-hazard-stale-load-before-claim`). Composes with ADR-0403, ADR-0064 § 5 and ADR-0066.

## Context

`start` loads the journal, checks it for a `Terminal`, and only then takes the instance claim. A duplicate `start` that loaded before the original finished can win the claim after the original ended, trust its stale load, and re-drive a finished instance, appending a second `Terminal` (the journal store has no dedup). The reconciler can re-emit `StartWorkflow` for a live instance, so the interleaving is reachable on the appliance.

## Decision

`start` takes the instance claim first and loads the journal under it. The terminal check and the drive use that single load. A `start` that cannot take the claim is a no-op.

## Alternatives considered

- **Load before the claim and trust the load (the current order).** Rejected: the stale-load race above.
- **Load before the claim and re-load after it.** Rejected: the first load is then redundant; one load under the claim is sufficient.
- **Deduplicate `Terminal` entries in the journal store.** Rejected: it changes the persisted append contract of ADR-0066 to defend a state the claim already makes unreachable.

## Consequences

- At most one `Terminal` entry is ever appended per instance.
- A load error in `start` is returned to the caller and releases the claim.
- No persisted or wire format changes; the claim is held during a republish and released when it ends.
