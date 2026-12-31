# Evolution — random-allocation-identity (ADR-0411 .. ADR-0414)

**Finalized:** 2026-12-31. **Feature slug:** `random-allocation-identity`.
**Decision records:** ADR-0411 (id form), ADR-0412 (randomness source),
ADR-0413 (ordinal and current allocation), ADR-0414 (incarnation floor is an
ordinal floor); all accepted, **not amended by this record**. They amend
ADR-0073, ADR-0104, ADR-0384 and ADR-0108 (see the feature delta).
**Waves run:** DESIGN → DISTILL → DELIVER → FINALIZE (no DISCUSS: this is the
prerequisite slice of GH #320).

---

## 1. Summary

An allocation id used to be `alloc-<workload>-<N>`, and the suffix did four jobs:
it named the workload, ordered allocations ("current" was the highest suffix),
scoped an incarnation (the floor), and kept ids unique because the counter
survived with the highest row. The feature separates those jobs.

- **Identity (ADR-0411).** An id is `alloc-` + 32 lowercase hex characters of 128
  random bits: opaque, fixed length (38 bytes), never reused. Nothing parses it.
  A fixed length also removes the class of long workload names that overflowed
  smaller OS limits (cgroup scope, run-dir socket path, rootfs clone).
- **Entropy (ADR-0412).** `TickContext` carries a `TickNonce` the runtime draws
  once per evaluation from an injected `Entropy`; `reconcile` stays pure and mints
  from it.
- **Order (ADR-0413).** `AllocStatusRow` carries `ordinal: AllocationOrdinal`,
  issued by `WorkloadLifecycle`; the current allocation is the highest ordinal.
  Every consumer that picked "the newest" by id order, position or the
  `updated_at` counter now selects by ordinal.
- **Scope (ADR-0414).** The incarnation floor is an ordinal floor
  (`owns(row)` is `row.ordinal >= floor`), hydrated into the state the mint reads.

The suffix machinery (`mint_alloc_id` counter, `next_allocation_attempt`,
`AllocationId::attempt_index`, suffix parsing in the exit observer) was deleted
in a single cut.

## 2. Business context

GH #320 retires terminal allocation rows. Retirement lets a counter derived from
surviving rows regress and reuse an id, so identity had to stop depending on the
rows that remain. This feature is the prerequisite slice: it makes retirement
safe. It does not retire rows (see section 8). No ADR had chosen deterministic
ids; Kubernetes (pod UID) and Nomad (alloc UUID) mint unique ids server-side and
carry order separately, which is the shape adopted here.

## 3. Key decisions and user rulings

| Id | Decision | ADR | Ruling |
|---|---|---|---|
| D1 | Opaque 128-bit random id, `alloc-` + 32 hex, never reused | 0411 | approved 2026-12-28 |
| D2 | `TickNonce` drawn once per evaluation from injected `Entropy` | 0412 | approved 2026-12-28 |
| D3 | Row ordinal issued by `WorkloadLifecycle`; current = highest ordinal | 0413 | approved 2026-12-28 |
| D4 | Incarnation floor is an ordinal floor | 0414 | approved 2026-12-28 |
| D5 | Boot entropy probe | — | **rejected** 2026-12-28 (dropped from the design) |
| — | Row schema is greenfield: `AllocStatusRowV1` changes in place, no envelope version, `FIXTURE_V1` regenerated | feature delta 3.1 | ruled 2026-12-28 |
| — | Wire **Shape B**: the ordinal stays off the wire; the CLI Attempt column is `i + 1` over ordinal-sorted rows | feature delta 3.6 | ruled 2026-12-29 |
| — | **Ordinal exhaustion withholds only the start.** `hydrate_actual` never refuses on an ordinal (`HydrateError::OrdinalExhausted` does not exist); the workload is *ordinal-exhausted* when no ordinal is issuable and the start is withheld (`Withheld::OrdinalsExhausted`, no action, View unchanged). Stop, finalisation, deletion and readiness are unchanged. Observable as `ordinals_exhausted: bool` on `GET /v1/allocs?job=<id>` (additive, default `false`) and a `workload describe` line | feature delta 3.1, 3.3 | ruled 2026-12-30, restated 2026-12-31 |

`ordinals_exhausted` is a state flag, not the ordinal, so it is consistent with
Shape B. `u32` is kept for the ordinal because ADR-0414 keeps the head floor
`u32`.

## 4. Work completed

15 DES-monitored steps over 5 slices (`deliver/roadmap.json`,
`deliver/execution-log.json`; every step ends GREEN and COMMIT PASS). Each slice
ran the full suite of the touched crates on metal, then a five-lens review
(adversarial, subtractive, bug hunter, security, performance) before the next
slice began.

| Slice | Steps | Content | Step commits |
|---|---|---|---|
| 01 Shape cut and test bodies | 01-01 .. 01-05 | cut the pinned shapes through the workspace with behaviour unchanged; regenerate row goldens; author ordinal-rule and selection tests; rewrite tests the behaviour steps would break; un-gate the conformance driver with a measured RED per test | `177cb106d`, `61ea0e93e`, `4263accec`, `ca8ac7b0e`, `9db1db507` |
| 02 Select by ordinal | 02-01, 02-02 | floor, in-scope rows, current allocation and start rules; listing, restart budget, streaming, tunnel and CLI pick the newest by ordinal | `90856e8ff`, `d80fbcd46` |
| 03 Issue the ordinal | 03-01, 03-02 | `max(floor, 1 + greatest in-scope ordinal)`; delete the bridge; refuse hydration at the last ordinal (later superseded by slice 05) | `96b546fab`, `22ded15e0` |
| 04 Opaque ids | 04-01 .. 04-04 | exit observer reads the workload from the row; rewrite suffix-parsing tests; mint from the tick nonce and delete the suffix machinery; regenerate DST and conformance goldens | `a2c423d66`, `64e72eff8`/`c768a296c`, `9c167b0fb`, `69c3ea669` |
| 05 Exhaustion withholds only the start | 05-01, 05-02 | author the exhaustion obligations (both causes against a `u32::MAX - 1` control, predicate agreement, wire field, describe line); withhold only the start and delete the hydrate refusal in a single cut | `9d6347691`, `6191122ba` |

Post-slice fixes: slice-one review findings (`3e4dbd61c`, `57f45403c`), final
slice review findings (`84cbe2135`), and the review-found restart-reader defect
(`e9b920231` test, `0e1911aaf` fix; section 5).

The Quint model `specs/quint/random-allocation-identity/` carries the identity
protocol; the DISTILL conformance driver replays it through quint-connect
against the production owner.

## 5. Lessons learned

**Model-vs-production alignment, found by the randomized conformance replay.**
Four rounds of `#[quint_run]` divergence were each traced to the spec's actions not
matching the owner's units of work, not to a production defect (the pattern
`design.md` § "Actions are the production owner's units of work" and
`testing.md` § "Quint conformance" describe). Each was fixed by re-stating the
model, not by patching a seed:

1. **Deletion completes within evaluations.** One evaluation applies the whole
   planner output; the model had split it into finer actions.
2. **Service teardown has stages.** Between all-rows-terminal and the completing
   evaluation a Service releases its frontend and VIP, one stage per evaluation
   (`TEARDOWN = 2` for the fixture); the model had completed deletion at once.
3. **A held target while a launch is parked.** The scheduler admits one
   evaluation per target and holds it until dispatch completes, so no second
   evaluation runs over a `Pending` row.
4. **An evaluation under deletion stops running rows.** `plan_teardown` ends every
   `Running` row in the same evaluation, and a launch parked when the head
   enters `Deleting` is abandoned before `Running`.

The workload-deletion spec was reissued under the same alignment
(`5ee3a4429`, with the ordinal-rule index issue in `96ba96dcc`). The lesson is
the one the rule states: write the owner's execution model into the spec README
first, then the actions.

**A restart reader bypassed the ordinal-aware decision.** The slice review found
that restart readers other than the reconciler's start decision did not honour
ordinal exhaustion: an exhausted workload's failed allocation kept its guest-network
lease indefinitely, owed a restart wake, and the deploy stream announced a
restart that never came; a deleting workload was also reported exhausted. Fixed
by making every restart reader consult the same decision (`0e1911aaf`), pinned
first by `e9b920231`. The shape generalises: when a decision has one owner, every
reader must call the owner's predicate, never re-derive it.

**Fixture defects caught by crafters.** Crafters stopped (no invented API) when
activated tests could not pass for fixture reasons, and routed them back:
step 01-01 (the trajectory golden Debug text shifted by the new ordinal line),
step 02-02 (all rows used `ordinal::first()`; the workload-lifecycle reconciler
was not registered and the view seed was a no-op), and step 05-02 (the
stored-row exhaustion fixture used a Job natural exit, contradicting feature
delta 3.3; fixed by exhausting a restartable Service, `c39d2f758`). The
BLOCKED_BY_DEPENDENCY entries are in the execution log.

## 6. Issues encountered

- **Rebase conflicts with the concurrent `cli-tests-own-cli-surface` feature**
  while landing steps on `main`; resolved, with the affected tests re-run on
  metal before each push.
- **Failures in the `quint_probe_count` and `quint_restart_authority` drivers**
  during full-suite runs were caused by other features' spec changes, not by this
  feature, and were not fixed here.
- The Job restart result in the operator checks reads as "backoff exhausted" after
  an operator stop. That is by design (ADR-0335, #301) and is recorded in O09 as
  informational.

## 7. Finalization record

**Documentation (updated):**

- `website/content/docs/reference/cli.mdx`
- `website/content/docs/how-to/delete-a-workload.mdx`
- `website/content/docs/how-to/tunnel-into-a-vm-service.mdx`

**Blog post:** `website/content/blog/allocation-ids-that-carry-no-meaning.mdx`.

**Validation (website/):** `bun run typecheck`, `bun run lint`, `bun run build`,
`bun run assert:one-index`, `bun run test:blog` — all pass.

**Reviewer verdict:** approved after round 2 (round 1 CHANGES_REQUESTED; the two
blocking findings and all non-blocking ones closed; four residual wording defects
fixed). Review artifact:
`docs/feature/random-allocation-identity/deliver/docs-review.md`.

**EDD expectation:** O09 (`verification/expectations/O09-allocation-ids-are-opaque-and-the-newest-allocation-is-current/`)
captured on native metal at SHA `0e1911aaf`; **satisfied after independent audit**
(`evidence/audit.md`, verdict recorded verbatim). The audit found wording that
named surface the product lacks (an `alloc status` verb, a Service Attempt column,
a Service headline); the wording was corrected in the README ("Correction after
capture") and the runner now labels the Job checks informational. The captured
evidence was not edited and the capture was not re-run. This is an expectation
wording defect, not a product defect.

**GitHub issues:** #320 **commented, left open**. This feature makes retirement
safe; it does not retire rows. No issue was closed.

**Metal cleanup:** pending user ruling. The next feature reuses this workspace's
checkout, and temporary worktree checkouts cannot be identified safely. Nothing
was removed.

**Phase B (migration):** the ADRs already live in `docs/product/architecture/`
(adr-0411 .. adr-0414), so no ADR migration applies. The destination map's
architecture, scenario and UX sources do not exist for this feature (the design is
in `feature-delta.md`, kept in place as delivery history; the scenarios are in
`distill/test-scenarios.md`, which has no walking-skeleton file). No other artifact
needs migrating.

## 8. Open item

**Terminal rows are not yet removed (#320).** Allocation rows are still never
retired. The sibling feature `docs/feature/terminal-alloc-retirement/` builds on
this one and carries that work.

## 9. Evidence pointers

- Decision records: `docs/product/architecture/adr-0411-…`, `adr-0412-…`,
  `adr-0413-…`, `adr-0414-…`.
- Feature workspace (preserved): `docs/feature/random-allocation-identity/`
  (`feature-delta.md`, `distill/test-scenarios.md`,
  `deliver/{roadmap.json,execution-log.json,docs-review.md}`).
- Formal model: `specs/quint/random-allocation-identity/README.md`.
- Verification: `verification/expectations/O09-…/`.
