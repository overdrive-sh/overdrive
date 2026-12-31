# DESIGN review round 2 — terminal-alloc-retirement

Reviewed at `7f5dfbc36` (2026-12-31). Four lenses, model sonnet, DESIGN mode. No BLOCKER.

## Adversarial

Round-1 resolutions B1, M1/X-1, M2, M3 (partially re-checked), M4/V-5, S-H2/V-4, S-1, M5 verified against code.

- **MAJOR-1.** S-1 ran (findings-s1, WORKS, PROMOTE B) but feature-delta §2b, §2 D10 row, §9 V-9, §10, §13 still say "Open. Not run … D10 B cannot be accepted before it". Record V-9 Held, carry the tokio-style miss of the 50 µs prediction and the unmeasured 16,384 cap into §10 and the ADR.
- **MAJOR-2.** A failed scope read is a `HydrateError` (§3.4); since every restart creates a candidate, a persistent non-`NotFound` error stops restart, launch, finalise and teardown decisions for that workload — contradicting G-1 "Explicitly unaffected: restart budget and decisions". The optional retirement guard's failure must not gate the restart authority; e.g. an unreadable scope fact retains the candidate with the typed error logged, stated in G-1's failure projection.
- **MAJOR-3.** ADR-0416 joins D3 (owner/action) and D10 (host read mechanism) and embeds the `scopes_present` signature. Split; keep the signature in feature-delta §3.4a only.
- **MAJOR-4.** restart-history ruling 5 (2026-12-30, accepted, not in R14–R28) accepts "Y2": retirement lands the write basis before its first row deletion (its feature-delta lines 59, 113, 204, 846). §2a/ADR-0434 present D5 as open K/R; R requires the user to reverse an accepted ruling. Cite it.
- Minor: (1) review/draft history in feature-delta §2a, §3.1, §4, §12.2 and ADR-0415/0416/0418/0434; (2) scope guard has no model coverage, V-12 argues VM-only — state whether non-VM drivers create scopes in `workloads.slice` (`cgroup_manager.rs`); (3) classify retired rows' probe results, SVID issue-failure counters, `network_cleanup_pending` as occurrence-bearing or not; (4) deletion/stop/GC early-return branches (`workload_lifecycle.rs:1026-1030`, `:1070-1074`, `:1114-1118`) return the View untouched — say the prune applies there; (5) delivery order enforced only by scenario 11, which gates crash cause/count only.

## Subtractive

- **S-1.** Scope guard (f), `scoped_allocations`, `scopes_present` and spike S-1 defend "scope present, row terminal, no lease", which no production composition produces: the lease is assigned before any VMM and launch fails closed without a guest-network owner (`action_shim/mod.rs:1472-1487`); the lease is released only once the scope is gone (`:1504-1537`); boot reserves a lease from the row's address (`vm_reclamation_boot.rs:217-228`). Recommend option A (lease guard only), keeping B only if V-12 is falsified.
- **S-2.** D5's `WriteBasis` on every caller is sized widest; only the exit observer is unserialised. The narrower "conditional only on the observer's write" form was not evaluated; the single-route rejection rests on restart-history D13/R27.
- **S-3.** The R24-(a) index-removal step in the retire executor removes only already-dead entries; leave index lifetime to restart-history.
- **S-4.** Review-round history embedded in ADRs, feature-delta and spec README; move to review artifacts.
- **S-5.** The D5/D8 coupling table lists combinations never offered; one dependency sentence suffices.
- S-H1: the D8 hazard runs on D7's weakened main — check that weakening D8's own rule violates `OrdinalNeverRegresses`.

## Security

- **X-1.** Same as adversarial MAJOR-2: a failed scope read ends the whole WorkloadLifecycle evaluation for live workloads. Pin the failure projection.
- X-H1: `scopes_present` joins `<alloc>.scope` from an id decoded via rkyv, which may skip `validate_label`; pin a grammar-validated id or reject `/`. Pre-existing in `kill_scope` (`vm_host_state.rs:224`).
- X-H2: hard delete without tombstone matters only under gossip (#337).

## Performance

- **P-1.** Same as adversarial MAJOR-1 (stale S-1 status).
- **P-2.** `scopes_present` is `async`; the tokio style costs ~170 µs at k=6 vs ~41 µs sync; state the I/O style in the budget.
- **P-3.** §12.2 omits the follow-up prune evaluation: each retirement costs one extra evaluation, one more node-wide scan and one more View fsync than counted.
- P-H1/H3: production scope density unquantified; ordinary-delete latency unmeasured (needs exclusive admission — user decision).

## Resolution

Everything stays PROPOSED. Verified against HEAD code and the artifacts; Quint re-recorded on metal (run `342281-1798737503.961`, 18 of 18 checks as expected, `verify-evidence` passes).

- **MAJOR-1** (stale S-1 status): fixed. V-9 is Held, §2b, §9, §10, §13 and ADR-0416 carry the S-1 results and its misses (tokio style 3.4x over the 50 µs prediction; sync 4 to 15 percent over at N of 1,000 or more with all present; 16,384 cap unmeasured). S-1 is recorded as evidence about B against C, not as a decision input.
- **MAJOR-2** (failed scope read stops restart/teardown): resolved by removal. D10 recommends A (no scope guard), so there is no host read and no new hydration failure mode (G-1 failure projection says so). If the user rules B, §3.4a pins that a failed scope read is not a `HydrateError`: the candidate is retained, the typed error logged, every other decision proceeds.
- **MAJOR-3** (ADR-0416 joins D3 and D10, embeds a signature): fixed. ADR-0416 is D3 only; the scope guard is a rejected alternative in it; the `scopes_present` signature lives only in feature-delta §3.4a (present only if B is ruled).
- **MAJOR-4** (restart-history ruling 5, Y2): fixed. §2a, ADR-0434 and the D5 row cite ruling 5 (accepted 2026-12-30, its Approvals table, D9 and Interaction sections): the obligation to land the basis before the first row deletion is accepted and carried here; R reverses it. D5 is presented truthfully against it; the roadmap order is stated in §12.1 (2a).
- **Minor 1** (history in artifacts): fixed in feature-delta, ADR-0415/0416/0434/0448 and the spec README/comments; history stays in `review-round-*.md`.
- **Minor 2** (non-VM drivers, V-12): verified. The sole creator of a workload scope is `VmDriver` (`create_workload_scope`, one call site `vm_driver.rs:1565`), the only production `Driver`; the `VmHostState` rustdoc remark about exec allocations describes no driver in the tree. Recorded in §2b and V-12 with the re-test trigger (a new `Driver` that creates a scope).
- **Minor 3** (classify discarded facts): done in new §2c. Probe results are convergent state; the occurrence ring has no production reader; the SVID issue-failure counter is a monotone, operator-visible occurrence count that no record carries. That is a loss, so it is surfaced as D12 with options O1/O2/O3; not hidden. `network_cleanup_pending` is not stored (computed from lease and row).
- **Minor 4** (early-return branches): fixed. The retire append and the View prune are specified in `reconcile` over whatever `reconcile_inner` returns (the wrapper at `workload_lifecycle.rs:262-329`), so the stop, absent-intent and withheld branches are covered; the prune keeps keys issued by the tick.
- **Minor 5** (delivery order): fixed. §12.1 states scenario 11 gates the termination count and causes only; the D5 order is enforced because scenario 4's store-level case names `WriteBasis`; D12 discards are decided by ruling, not delivery order.
- **S-1** (scope guard unreachable): accepted after re-verifying V-12. The guard, `scoped_allocations`, `scopes_present` and the guard's model coverage are removed from the recommendation; B stays as the user's alternative (§3.4a). The planner guard in the model is the lease only; the scope-lease coupling is explicit assumption A5 (V-12).
- **S-2** (narrow D5): evaluated as K-narrow in §2a and ADR-0434. Rejected on correctness: it relies on a per-writer exclusion proof (V-3) that no type enforces and adds the second write route ADR-0434 rejects. K on every caller stays recommended; the user may choose K-narrow.
- **S-3** (R24 index step): accepted. Removed from §3.3, §2a and ADR-0416; the index's lifetime is restart-history's.
- **S-4** (history in ADRs/feature-delta/README): same as Minor 1.
- **S-5** (D5/D8 table): replaced by one dependency sentence in §2a.
- **S-H1** (D8's own rule vs `OrdinalNeverRegresses`): checked by the modeler. D8 has no rule of its own to weaken: keeping the floor is equally correct, and every weakening that violates the invariant belongs to D2 (retiring the current row) or D7 (a redeploy that sees the deleted incarnation's rows). The check `tar-hazard-incarnation-floor-removed` was D7's weakening under D8's name; it is deleted and §8 says so. D7's hazard covers the dependency.
- **X-1** (security restatement of MAJOR-2): same resolution.
- **X-H1** (`scopes_present` path join from a decoded id): moot under A; if B is ruled the contract must use a grammar-validated `AllocationId` (the pre-existing `kill_scope` join is not this feature's).
- **X-H2** (hard delete without tombstone only matters under gossip): already stated (GH #337, single-node today); no change.
- **P-1** (stale S-1 status): same as MAJOR-1.
- **P-2** (async I/O style cost): moot under A; under B §12.2 states 22 to 57 µs sync and 120 to 180 µs tokio at six candidates.
- **P-3** (follow-up prune evaluation): fixed in §12.2: one extra evaluation, one extra node-wide scan and one extra View fsync per retirement.
- **P-H1/H3** (delete latency, scope density): scope density moot under A. Delete latency stays unmeasured; the measurement is proposed in §10 as a benchmark under exclusive admission (user decision), no budget claim rests on it.
