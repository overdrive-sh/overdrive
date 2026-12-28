# Workload deletion (GH #211): evolution record

Finalized 2026-12-24. Feature directory (delivery history, kept): `docs/feature/workload-deletion/`.

## Summary

`overdrive workload delete <id>` (`DELETE /v1/workloads/:id?volumes=bool`) withdraws a workload and drives the node to hold nothing the workload owned: its allocations, VMM, cgroup scope and run directory; its dataplane entries (service map, Maglev, reverse NAT); its listener facts, frontend address `F` and service VIP; its mesh name; and, only under `--volumes`, its node-local volume, zeroed before it is removed. The workload is reported `Deleting` (with what remains) from acceptance until completion, then `Deleted` (describe answers 200, never 404). A same-id deploy is refused while the id is Deleting and is a first deploy afterwards. The delete survives a `serve` restart at any point with no second verb. `job stop` and `workload restart` stay non-destructive.

33 steps in 7 slices delivered through the production entry points (`overdrive serve`, `overdrive deploy`, the new verb). The DES log shows a complete trace for every step.

## Business context

Before this feature the only cleanup for a finished workload was wiping the data directory, which destroys every other workload and leaves volumes behind. J-OPS-008 (minted in DISCUSS) is the job: retire a workload completely, reclaim space and addresses, and reuse the id as if it had never existed, without a deleted workload's data ever reaching another workload. Persona: Ana Moreno (platform engineer). Outcome KPIs K1 to K5 are in `docs/feature/workload-deletion/feature-delta.md`; K5 (zeroed extents on reuse) is covered by the native-metal erase test.

## Key decisions

User rulings R1 to R5 (2026-12-06) and D1 to D16 are recorded in `docs/feature/workload-deletion/feature-delta.md` (DISCUSS sections). The DESIGN decisions DD-1 to DD-9 were approved by the user on 2026-12-06; each is one ADR under `docs/product/architecture/`:

| ID | Decision | ADR |
|---|---|---|
| DD-1 | A workload's lifecycle is an immutable revision lineage under a head (`current`); phases Declared / Deleting / Deleted; the head persists as a tombstone; history bounded at 12 | [ADR-0381](../product/architecture/adr-0381-a-workload-lifecycle-is-an-immutable-revision-lineage-under-a-head.md), [ADR-0389](../product/architecture/adr-0389-the-declaration-is-removed-in-the-completion-transaction.md) (the declaration stays through Deleting and is removed in the completion transaction) |
| DD-2 | Lifecycle transitions are conditional transactions (`TxnOp::Require`, `TxnOutcome::Conflict`) | [ADR-0382](../product/architecture/adr-0382-lifecycle-transitions-are-conditional-transactions.md) |
| DD-3 | Spec generation and restart generation stay two counters | [ADR-0383](../product/architecture/adr-0383-spec-generation-and-restart-generation-stay-separate.md) |
| DD-4 | An incarnation is an allocation floor in the head; no incarnation id, no rows deleted | [ADR-0384](../product/architecture/adr-0384-an-incarnation-is-an-allocation-floor-in-the-head.md) |
| DD-5 | `WorkloadLifecycle` drives teardown in a Deleting branch and completes last | [ADR-0385](../product/architecture/adr-0385-workload-lifecycle-drives-teardown-and-completes-last.md) |
| DD-6 | Address release is decided from allocator state and retried until the allocator reports free; no act-once View marker | [ADR-0386](../product/architecture/adr-0386-address-release-is-decided-from-allocator-state.md) |
| DD-7 | Volume erase is a pool operation (`presence`, `reclaim`) with no persistent `reclaiming` marker (approved deviation from #211's E2) | [ADR-0387](../product/architecture/adr-0387-volume-erase-is-a-pool-operation-without-a-persistent-marker.md) |
| DD-8 | The deletion audit record is the deletion revision plus the head's `deleted_at`; actor `Unattributed` until #81 | [ADR-0388](../product/architecture/adr-0388-the-deletion-audit-record-is-the-deletion-revisions.md) |
| DD-9 | Wire and CLI surface (outcomes `Accepted / AlreadyDeleting / AlreadyDeleted`, NDJSON progress, `lifecycle` on describe, 409 `workload_deleting` and `volume_requires_flag`) | interface contract in `feature-delta.md` (no ADR) |

User rulings after DESIGN (all in `feature-delta.md`): ruling 1 to 4 of 2026-12-07 (test-support read ports, no Tier-3 `bpftool` test with the real-kernel evidence moved to the EDD capture, gateway resolver covered by a unit test, US-WD-1 split into 1a and 1b); 2026-12-20 (teardown backoff schedule with no attempt cap, the zero pass holding a convergence slot tracked by #260, the delete stream with no client time limit); 2026-12-21 (the recycled-VIP Route reach is a known gap tracked by #423; the purge-wake latency of up to one 30 s resync period is accepted).

## Work completed

Source: `deliver/roadmap.json` and the DES log (33 steps, each with RED, GREEN and COMMIT).

| Slice | Outcome | Steps |
|---|---|---|
| 01a | Record the lifecycle and guard its transitions: allocation floor and attempt index, head and revision keys with a structural lineage classifier, atomic `Require` op, create as one guarded transaction, guarded stop and restart, lifecycle block on describe | 01-01 to 01-07 |
| 01b (walking skeleton) | Delete a volume-less Job: the delete route and deletion revision, completion executor, Deleting teardown branch, describe with what remains, refusals of submit, stop, restart and tunnel on a Deleting id, fresh declare over a Deleted head, NDJSON stream that survives a disconnect, the `workload delete` verb | 02-01 to 02-08 |
| 02 | Reuse the id as a first deploy: floor-scoped hydration and readers, describe reads only the current incarnation | 03-01 to 03-03 |
| 03 | Erase volumes with `--volumes`: sim and LVM `presence` and `reclaim` (whole-device zero under the exclusive claim), refusal without the flag, the `ErasingVolume` stage, paced retries | 04-02 to 04-07 |
| 04 | Stop serving a deleted Service: the `PurgingService` stage waits for the dataplane purge, facts and `F` released only after it, gateway answers `ServiceAbsent` for a non-Declared head | 05-01 to 05-03 |
| 05 | Return the addresses, even through a failed release: VIP released from allocator state, paced retry until free | 06-01, 06-02 |
| 06 | Delete at any moment: in-flight launch, slow worker and lost launch; crash-looping Service; erase never overlaps a launch across a crash; crash at every stage with nothing of another workload touched | 07-01 to 07-04 |

Beyond the roadmap steps, DELIVER also produced:

- The Quint specification `specs/quint/workload-deletion/` with named runs, hazard variants and recorded evidence, and its quint-connect conformance driver `crates/overdrive-control-plane/src/quint_workload_deletion.rs`.
- The real-kernel verification capture E23 (below).
- Two root-cause analyses: `docs/analysis/root-cause-analysis-workload-deletion-stuck-after-restart.md` and `docs/analysis/root-cause-analysis-workload-deletion-tick-until-flakes.md`.
- Website documentation and a blog post (finalization record).

## Lessons learned and issues encountered

**Quint actions must be the owner's units of work.** The first spec modelled placement, release and reservation as fine-grained actions. Seven alignment rounds each fixed the seeds then failing and found no production defect, because the production owner runs one evaluation as one atomic step. The spec was rewritten so each action is one evaluation of one target (a reconciler tick that hydrates, plans and applies the whole planner output), one executor completion, or one environment event. The discipline is now a rule: `.claude/rules/design.md` ("Actions are the production owner's units of work") and `.claude/rules/testing.md` (a diverging randomized trace with no production defect is a spec-shape finding, routed to DESIGN, not patched per seed). Evidence: `docs/feature/workload-deletion/design/quint-workload-deletion-findings-1.md` and `-2.md`.

**The `ConvergenceScheduler` extraction.** For the conformance driver to step the real admission rather than a copy, the admission loop had to be an owner the driver could construct. Commit 7896825c3 ("refactor(control-plane): the convergence scheduler is an owner; boot no longer starts it") extracted it; 9c2dde843 narrowed it to its callers; e193e948f made it check its target claim. The driver now steps the production scheduler (2bbcdd172).

**Admission order became part of the model.** Evaluations that share a target (`workload/<id>` is shared by WorkloadLifecycle and ServiceLifecycle) are admitted oldest first, and the order matters to the protocol. The spec gained: the reclamation fan-out order at boot (a boot that reclaims a VMM queues the workload evaluation first, 61e50d13c), router submits for every observation kind, the self re-enqueue, and an explicit resync pass (16d387f5c, f92f32968). The driver checks the admission order against the spec (f30063372).

**Describe race (F-1), found by the real-kernel capture.** During the E23 native-metal capture, `describe` could read the head and the body in two reads; a delete completing between them made describe answer 404 for a workload whose delete had just completed, where the contract is 200 with the Deleted lifecycle. It was fixed with a single-snapshot read of head and body (aa3aab2c9, "describe answers from one read of the head and body"). Regression test: `a_describe_overtaken_by_the_completion_of_the_delete_reads_a_consistent_lifecycle_not_unknown` in `crates/overdrive-control-plane/tests/integration/workload_deletion/delete_at_any_moment.rs`. The finding validates the decision to take real-kernel evidence in an EDD capture: no in-process test had produced that interleaving.

**Transient reverse-NAT conflict after a `serve` restart (F-2).** The capture also showed a transient reverse-NAT conflict after a restart. It is pre-existing and not caused by deletion. Tracked in [#424](https://github.com/overdrive-sh/overdrive/issues/424).

**A flaky proptest.** `classification_is_total_over_arbitrary_backends` drew backend addresses from a generator that could land in the VIP range, so it failed intermittently. The generator now excludes the VIP range (36b5161cf). Per the project rule, a flaky proptest is a generator bug, not a rerun.

**Other issues.** The DESIGN review caught that the issue text predated the code (`/v1/workloads`, R-76, ADR-0322; the "ADR-0220" retirement citation in #320 and #337 points at an unrelated decision); the corrections table is in `feature-delta.md`. The Acquirers holder rule (a create registers as a holder of its `F` and VIP before acquiring; a rollback releases only as the last holder) closed a rollback race found in a delivered slice (2026-12-08).

## Known limitations (each tracked)

| Limitation | Issue |
|---|---|
| A deleted Service's public Route can reach another workload through a recycled VIP (the gateway keeps its resolved frontend) | #423 (closed 2026-12-26 by [gateway-upstream-identity-pinning](2026-12-26-gateway-upstream-identity-pinning.md)) |
| A stuck delete (hung block device, undrained claim, persistent lvm failure) cannot be cancelled or forced; a volume-declaring workload on a node with no volume pool stays Deleting | #398 |
| The revision lineage, `current` pointer and spec generation built here (split from #180 items 1 to 3) | #397 (built by this feature) |
| History retention is fixed at 12; heads of ever-deleted ids are never evicted | #180 |
| A workload with a volume cannot be deleted without `--volumes`; volumes are not listable | #396 |
| Deletion actor is `Unattributed`; any endpoint client can delete | #81, #269 |
| The deletion record has no operator read surface and no durable occurrence in the observation store | #265 |
| `F` release is node-local | #388 |
| Observation rows and Views of deleted workloads are not reclaimed | #320, #337 |
| One volume per workload erased | #364 |
| The zero pass holds one convergence slot for its duration; bounding an awaited dispatch | #260 |
| Withdrawing one public exposure alone (#380); #355 is referenced under the feature's scope limitations in `feature-delta.md` | #380, #355 (the Route withdraw verb has since landed: ADR-0424/0425, refuse-delete-of-a-routed-service, 2026-12-28; #355 stays open only for the gateway status verb) |

## Finalization record

- **EDD verification:** `verification/expectations/E23-operator-deletes-a-workload-and-nothing-it-owned-stays-on-the-node/` (satisfied, narrowed to observed surfaces; the different-fox re-check passed on 2026-12-24). It stays at its permanent home and is not copied.
- **Documentation (committed in eb195b78a, "docs(website): delete a workload, and how we built it"):**
  - new: `website/content/docs/how-to/delete-a-workload.mdx`
  - updated: `website/content/docs/reference/cli.mdx`, `how-to/keep-data-in-a-vm-volume.mdx`, `how-to/deploy-a-workload.mdx`, `concepts/node-local-volumes.mdx`, `concepts/service-names.mdx`, `concepts/public-ingress-gateway.mdx` (all under `website/content/docs/`)
- **Blog post:** `website/content/blog/deleting-a-workload-and-everything-it-owned.mdx`
- **Validation:** `bun run typecheck`, `lint`, `build`, `test:blog` (ALL BLOG ACCEPTANCE CHECKS PASSED) and `assert:one-index` (55 pages, 20 blog) all pass.
- **Reviewer verdict:** independent content review, three rounds. All blocking findings were resolved; the last blocking finding (an edited refusal output) was fixed and verified byte for byte against the E23 capture.
- **Review artifact:** none persisted. The reviews were held in the working session and no review file was written.
- **Closed issues:** #211, closed 2026-12-24 with a comment linking this record, the E23 evidence and the how-to. Its scope comments were checked against the delivery; the local-backend items it once listed were removed with that path (#351).
- **Metal-box cleanup:** 2026-12-24. Every piece of evidence the record cites was pulled back and committed first (E23 evidence, Quint evidence). This workspace's remote checkout on the metal box (`overdrive-worktrees/9a1477a3…`, 248 GB of build and scratch output) was removed; `/home` went from 1.3 TB to 983 GB used. The `/tmp/wd-head`, `/tmp/wd-main-gate` and `/tmp/wd-pre01b` scratch checkouts were already gone (tmpfs). Left in place on purpose: the loaded `ovd_fwd` module and the shared guest-kit artefacts other workspaces use.

## Migrated and permanent artifacts

All lasting design content already lives in permanent homes; nothing was copied during finalization.

- ADRs: `docs/product/architecture/adr-0381-*.md` to `adr-0389-*.md`
- Architecture: `docs/product/architecture/brief.md` (workload deletion addendum) and `c4-diagrams.md` (workload deletion)
- Formal model: `specs/quint/workload-deletion/` (permanent, never archived)
- Verification: `verification/expectations/E23-operator-deletes-a-workload-and-nothing-it-owned-stays-on-the-node/`
- Analyses: `docs/analysis/root-cause-analysis-workload-deletion-*.md`
- Rules: `.claude/rules/design.md`, `.claude/rules/testing.md`

Retained only in delivery history (`docs/feature/workload-deletion/`, not copied): `feature-delta.md` (interface contracts, Lifecycle Gate Ownership, test inventory, fault-injection table), `slices/`, `design/quint-workload-deletion-findings-{1,2}.md`, `distill/red-classification.md`, `deliver/roadmap.json`, the DES execution log, `.nwave/des/logs/`.
