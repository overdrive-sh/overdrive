# ADR-0446: A destroyer commits its stop intent in one write before its first destroying effect, and only a probe kill is withdrawable until then

## Status

**Accepted 2026-12-31** (decision D20 of `restart-history-across-replacement`; the user's rulings R17 option (b), R29 and R30 of 2026-12-31, and the user's standing ruling of the same day to choose the correct option). The interface contract, race resolution, gate and failure projection are in the feature delta (§ 3.4d ports, § 3.4g, Gate G-8). It extends the intent of ADR-0440 with a commit state; the lifetime of the key is ADR-0445.

## Context

ADR-0440 records a stop intent before any destroying effect. Every destroyer (the stop arm, the reclamation executor, `EndLaunch`, the failing launch sites, the fail-closed helpers) records and destroys in one step, so a window between the record and the first destroying effect is open only when the destroyer errs after the record or the process dies there.

Only one cause has a verdict that can lapse in that window: a probe kill (liveness or startup). A probe verdict is a conditional observation that recovers. If the destroyer errs or dies after recording a probe kill and the verdict then recovers, an irreversible owed stop would stand over a healthy workload. Every other cause is a decision on desired state that does not lapse (the stop sentinel, the `Deleting` head, the generation), an executor's own decision under the supervision slot (a platform reclaim), or the record of a failure that already happened (`EndLaunch`, the fail-closed helpers, a failing launch site). A durable state that exists only to be withdrawn defends nothing for those causes.

A bare clear between the record and the first destroying effect (lease retirement, then `Driver::stop`) is not atomic with that effect: it leaves partial destruction with no intent, and the exit is then recorded with no cause. A withdrawal is safe only against a state that the destroyer moves before it destroys, by a transition that fails if the withdrawal landed first.

A probe intent that is still provisional can also stand while another decider acts. An operator, deletion or replacement stop is a decision no verdict revokes; if its destroyer found the probe's intent standing and kept it, the end would be recorded as a probe kill that the desired state had already decided, and ADR-0441's join and the restart rule of `WorkloadLifecycle` would read the probe's cause. And `ServiceLifecycle` planning a probe kill for a workload that no longer runs adds a second decider over an allocation whose stop is already owed.

## Decision

**Every destroyer commits its own end to the intent store in one durable write before its first destroying effect, and acts on the fact the commit returns. Only a probe kill first records its intent in a withdrawable state, `Recorded`, and its decider, `ServiceLifecycle`, may withdraw it until it is committed. A `Committed` intent is irreversible. A commit by a destroyer whose cause is not a probe kill supersedes a standing `Recorded` probe intent.**

1. The intent value carries a state, `Recorded` or `Committed`. Only a probe kill's `record` writes `Recorded`; `commit` writes `Committed` for every cause. A `Recorded` value is therefore always a probe cause.
2. `commit` takes the destroyer's own intended end and returns the fact now standing, the one the destroyer acts on:
   - over an absent key it inserts the destroyer's own end `Committed` (one durable write);
   - over a standing `Recorded` probe intent, for a destroyer whose cause is not a probe kill, it replaces the value with the destroyer's own end `Committed` in one conditional transaction that requires the key to hold the bytes read (supersession);
   - over a standing `Recorded` intent, for a probe kill's own commit, it commits the value read;
   - over a standing `Committed` intent it returns it and writes nothing (first committed wins).
3. A non-probe destroyer therefore pays one durable write, or a read when a `Committed` intent stands. A probe kill pays two writes, `record` then `commit`, because it must stay withdrawable until committed.
4. The withdrawal is one conditional transaction that requires the key to hold a `Recorded` value whose cause is the withdrawing decider's own probe cause, and deletes the key. Over a `Committed` value, a value of another cause or an absent key it deletes nothing and reports why. A withdrawal writes no row and no record and charges nothing to the restart budget: the allocation keeps running.
5. Commit and withdrawal run on one key in one store, each as a transaction that requires the key to hold the bytes it read, so exactly one wins. A commit that loses to a withdrawal re-reads, finds the key absent and inserts its own end; a withdrawal that loses to a commit finds `Committed` and reports it.
6. Only a probe kill is withdrawable. A withdrawal surface for any other cause would defend no reachable failure and would let a second decider cancel a user's stop.
7. A `Recorded` intent is not a stop that reached the workload. The exit join (ADR-0441) considers an intent only when `Committed`; a natural exit under a `Recorded` intent is the exit's own end and the writer clears the key.
8. `WorkloadLifecycle` owes the completion of every `Committed` intent, and, in a workload whose desired state is not `Run`, of every `Running` allocation whatever intent stands. A `Recorded` probe intent in a workload that runs is `ServiceLifecycle`'s: it re-emits the kill while its verdict holds and withdraws while it does not. `ServiceLifecycle` plans a probe kill and a withdrawal only while the workload runs (the head is `Declared` and the desired state is `Run`); otherwise the stop is `WorkloadLifecycle`'s to complete and its commit supersedes the probe intent. Backend membership leaves at a `Committed` intent and stays under a `Recorded` one.

### Why the result holds

The requirements are: the durable stop fact exists before the first destroying effect of every destroyer; a probe kill stays withdrawable until committed; any non-probe commit supersedes a `Recorded` probe intent; every write and state on the stop path defends a reachable failure.

A `Recorded` value defends exactly one failure, a probe kill whose destroyer dies or errs between record and commit over a verdict that then recovers. A non-probe cause has no revocable verdict, so a `Recorded` state before its commit defends nothing: a crash between such a record and its commit leaves the same owed stop that a crash after a direct `Committed` insert leaves, and no reader acts on the difference. The split record-then-commit for every cause would pay a second durable write (a second fsync of the intent store ahead of the first destroying effect) and a crash branch for every operator, system, deletion, replacement, platform, launch and fail-closed stop to defend nothing.

A crash at every point is safe. Before the write nothing stands and the decision is re-derived from observed rows. After it a `Committed` intent stands and is owed by `WorkloadLifecycle`, the reclamation drive or the destroyer's own path. A supersession is one atomic transaction, so the key holds the probe intent or the superseding intent. A probe kill's crash between `record` and `commit` leaves a withdrawable `Recorded` intent that belongs to `ServiceLifecycle`. The boot sweep of ADR-0445 deletes only keys over terminal or absent rows, so it never removes a standing owed intent. The model checks this: `specs/quint/termination-history/`, its named runs and hazard variants (feature delta § Formal protocol model).

## Alternatives considered

- **Every destroyer records, then commits (two writes).** Violates the minimum-mechanism rule (`.claude/rules/design.md` § "Correct, and no more than correct"): for a non-probe cause the `Recorded` state defends nothing, and it costs a second fsync ahead of the first destroying effect, a state and a crash branch.
- **A single insert of a `Committed` value for every cause, with no `Recorded` state.** Violates "a probe kill stays withdrawable until committed": a probe kill whose destroyer dies or errs after the insert and whose verdict then recovers leaves an irreversible owed stop over a healthy workload.
- **Withdrawal for every cause.** Violates the same minimum-mechanism rule: the other causes have no lapsing condition, and a withdrawable operator stop would let a second decider cancel a user's stop.
- **A bare clear of the key by `ServiceLifecycle` or by the decider.** Violates atomicity with the first destroying effect, which leaves partial destruction with no intent, and a reconciler would hold a write port, which ADR-0440 forbids.
- **The first intent stands over a `Recorded` probe intent (insert-if-absent only).** Violates "the cause of an end is the decider that made the destruction unavoidable": an operator, deletion or replacement stop that no verdict revokes ends recorded as a probe kill, so `describe` reports a stop by a probe that the operator made.
- **The destroyer withdraws the probe intent, then records its own.** Violates atomicity and the single withdrawal authority: between the delete and the insert no intent stands and a second decider can record, and every destroyer would hold the withdraw port that only `ServiceLifecycle` holds.
- **`ServiceLifecycle` keeps planning probe kills for a workload that does not run.** Violates the same cause requirement and lets two reconcilers contend over one key while the stop is already owed.
- **A lease or version counter on the intent.** Violates the minimum-mechanism rule: the state in the value and the conditional transaction already settle the race.
- **Make the destroying effects one atomic unit.** Not available: the effects span the host (lease, `Driver::stop`, mTLS, network, `kill_scope`) and the intent store, which cannot commit together.

The chosen option has the exposure every option has: between the commit and the first destroying effect a process death leaves a `Committed` intent over an undestroyed execution, which `WorkloadLifecycle` completes (ADR-0443). A second exposure is bounded to one evaluation: a probe kill planned from a hydration that read the workload as running, whose destroyer commits after the operator's stop landed, ends with whichever decider commits first; both are true causes. Build cost, stated and not weighed: one value state, five one-operation ports, one withdraw action and its executor, one commit per destroyed allocation, one hydrated fact.

## Consequences

Positive: a probe kill whose verdict lapses before the destroy is withdrawn with no effect on the allocation; once a destroying effect has begun the intent cannot be removed, so the exit always has its cause; a non-probe stop pays one durable write on its path; no reconciler holds a write port; an operator, deletion or replacement stop is recorded as itself, never as a probe kill it did not wait for.

Negative: one intent-store commit per destroyed allocation before its first destroying effect, two for a probe kill (a benchmark is requested, feature delta § Budgets); a second pure planner case in `ServiceLifecycle` and one paced emission class; the commit takes the destroyer's own end.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, § 3.4g, Gate G-8); ADR-0087, ADR-0438, ADR-0440, ADR-0441, ADR-0443, ADR-0445; `.claude/rules/design.md`, `.claude/rules/reconcilers.md`.
