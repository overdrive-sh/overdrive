# Final DESIGN review round — findings (HEAD e27833fa3)

Four lenses (adversarial, subtractive, security, performance), Sonnet, DESIGN mode.

## Adversarial
- B1 brief.md:2186-2188 entry is stale. It is dated 2026-12-29, says D13-D17 are "proposed", and describes a "process-local shim index" that R24 deleted. It omits D18-D20, R14-R31, commit/withdraw, the retained exit and ExecutionLost. Rewrite it to the accepted state.
- B2 Handoff item 5 says "29 named runs". checks.toml has 32 runs, 51 checks and 14 violation checks. The Handoff header gates DISTILL on spec edits that are already done. § Formal protocol model still says 26 runs and 12 hazards. § Budgets still says 43/43, 935,074 states, 114.1 s and "unmeasured". The header and handoff list R14-R28 only, missing R29-R31.
- B3 Damaged or contradictory normative text:
  - ADR-0433 Decision 2 reads as "superseded launch whose record failed ends uncharged", which contradicts § 3.4a (LaunchDispositionLost, charged).
  - ADR-0446 clause 1 "(superseded, , by clause 7)".
  - § 3.4d "and, , its supersession".
  - Item 16 "the approach is .".
  - Item 18 title "(; ...".
  - § Budgets "(, § Spec changes item 18)".
  - The § 3.4c Validation bullet "no row, claim released, § 3.4f ends it" contradicts R27 (retained, claim held, retried).
- Non-blocking:
  - Two ADRs are numbered 0446 (terminal-alloc-retirement's Proposed api-reports-an-allocations-ordinal); 0417 is also duplicated.
  - ADR-0427 Status calls 0439/0441 Proposed.
  - ADR-0427 point 3 says the record carries "nothing else", but R23 adds stop_intent and observed_exit, and the § 3.1 table omits both.
  - The ADR-0103 note says PROPOSED.
  - ADR-0266 has no supersession note.
  - The § 3.5 "intended-end record" reuse row is stale.
  - Approvals row 11 (Option 1b) is not marked replaced by R24.
  - R26 "split by property" is not marked superseded in part by R31.
  - R31 needs explicit user confirmation, because the standing ruling does not name a budget overrun.
  - Item 18 predicted R29/R30 would cut states, but th_main still shows 1,598,028.
  - D19 has no hazard and no no-teeth ruling.
  - § 3.6 model-only list omits platLive.
  - The home of STOP_OVERDUE_AFTER is unpinned: TEARDOWN_BACKOFF_SCHEDULE is private in overdrive-reconcilers/workload_lifecycle.rs:2479 and core cannot depend on it, and the observer and ServiceLifecycle share it.
  - § 3.4d cites V-12 for the helper exposure, which is the wrong item.
  - G-6 Ordering omits the commit.
  - "Required boundary scenarios G-2" is misplaced.
  - ADR-0443 and ADR-0446 Alternatives carry review history.

## Subtractive
- S-1 "Spec changes the rulings require" (delta ~774-835) is a spent modeler work order that duplicates the spec README and checks.toml, with stale counts. Keep only the design-level statements (rulings, execution-model assumptions, the validation approach) and point to the README. First confirm the README carries the item-17 and item-18 text.
- S-2 Broken fragments, plus a doubled "specs/quint/termination-history/" header paragraph (lines 778/782).
- S-3 Approvals rows 11 and 13 and line 257 point to sections that no longer exist ("§ 3.4a Intended-end index", "§ Executor, 'Intended end'"). Retarget the pointers or collapse the rows to one line marked replaced. Keep the provenance.
- S-4 The same contracts are restated in many places:
  - the tally-cell field list (ADR-0436:17 is Rust-shaped, which ADRs bar; delta D6; § 3.1);
  - the backoff schedule, 7 times;
  - the concurrent-writer outcome (3.4a 264/284);
  - the residual LaunchDispositionLost charged, 4 times;
  - the 3.4b marker ranking duplicating ADR-0438;
  - acceptance 607/613;
  - the G-3/4/5 case lists.
  Keep one statement and use pointers elsewhere, as D1-D5 already do.
- S-5 Scope-limitations items 10 (delete dead AllocState::Draining) and 11 (typed StandingStopIntent witness) are unruled agent proposals inside an accepted delta. Remove them from the delta; the orchestrator surfaces them to the user. Item order is also 1-7, 9, 10, 11, 8.

## Security
- X-1 A hostile guest controls the `EXIT ... <none|term|kill>` stop word. Under a standing Committed intent, R19 explains `exited N term` for any N, and `signaled 15 term` / `signaled 9 kill`. A crash after commit but before Driver::stop reached the guest (or during the arm's retries) can therefore be laundered as a stop-explained Terminated with the stopper's claim, instead of Failed. The host independently knows whether and when it wrote SHUTDOWN / began terminate (vm_driver.rs:961). The design names no host-side check of the guest's delivery claim. The budget is unaffected; attribution in the operator-visible record and the Job/stream verdict is forged. The fix direction is to pin the contract (make the fact observable on the host).
- X-2 The `GuestEnd::Signaled { signal: u8 }` and exit-code domains are unpinned (e.g. signal 0, 65-255). Pin the accepted domain and the outcome of a violation.
- Not checked: whether the in-place AllocStatusRow field addition (stop_intent / observed_exit) is pinned with an envelope version and a golden fixture (development.md § rkyv schema evolution).

## Performance
- P-1 § Budgets says the stop starts "two commits later". The design actually has 3 fsyncs before the first destroying effect: the G-3 cleanup_emissions View insert fsynced before dispatch, then the record, then the commit.
- P-2 Every non-probe destroyer pays record (Recorded) then commit (Committed): 2 sequential intent-store fsyncs. Only a probe kill is withdrawable, so Recorded is not observable for other causes. A single put_if_absent of Committed would give the same durable pre-effect fact in 1 fsync, with the conditional commit only over a standing Recorded probe intent. Evaluate this: the split adds a state, an fsync and a crash branch.
- P-3 The writer queue is stated as 8 recording commits. Derived: 24 per burst (record + commit + clear per stop), on the same redb file as the operator writes (stop_workload, deploy, delete). Measurement request: vm-lifecycle stop arm with 8 concurrent stops plus one concurrent operator write.
- P-4 § Budgets validation figures are stale. Recorded values: th-safety 213.1 s and 1,598,028 states; th-live-stop-completes 271.5 s; th-live-delete-completes 174.6 s; th-live-lost-ended 151.4 s. The series sum is 2,323.1 s (38.7 min, 3.2x the 12-minute ceiling). R26 accepted the overrun at 20.9 min.
- Hypotheses: per-evaluation standing-intent point gets at node scale (up to about 2x16,384 per 30 s pass); 32 named runs at about 7.5 s each is tool-startup dominated.
