# ADR-0446: A recorded stop intent is committed before the first destroying effect, and a probe kill withdraws it until then

## Status

**Accepted 2026-12-31** (decision D20 of `restart-history-across-replacement`; the user's ruling R17, option (b), of 2026-12-31). The interface contract, race resolution, gate and failure projection are in the feature delta (§ 3.4g, Gate G-8). It extends the record of ADR-0440 with a commit state; the lifetime of the key is ADR-0445.

## Context

ADR-0440 records a stop intent before any destroying effect and never withdraws it. The arm records and destroys in one step, so the gap between the record and the first destroying effect is open only when the arm errs after the record or the process dies there. In that gap a probe whose verdict has since recovered still loses its execution. Kubernetes clears a stale cause (KEP-3329) because a Pod without a `deletionTimestamp` is still running; the equivalent fact here is the key.

A bare clear between the record and the arm's first destroying effect (lease retirement, then `Driver::stop`) is not atomic with that effect: it leaves partial destruction with no intent, and the exit is then recorded with no cause. A withdrawal is safe only against a state that the destroyer moves before it destroys, by a transition that fails if the withdrawal landed first.

## Decision

**The stop intent value carries a state, `Recorded` or `Committed`. Every destroyer moves the intent to `Committed` by a conditional transaction before its first destroying effect. A probe kill, and only a probe kill, may be withdrawn by its decider, `ServiceLifecycle`, while the intent is `Recorded`; a `Committed` intent is irreversible.**

1. The record (ADR-0440) writes `Recorded`. The commit is one conditional intent transaction that requires the key to hold the bytes the destroyer read and writes the same value with state `Committed`; over an already `Committed` value it is a no-op that reports `Committed`; over an absent key it reports `Gone` and writes nothing.
2. The withdrawal is one conditional intent transaction that requires the key to hold a `Recorded` value whose cause is the withdrawing decider's own probe cause, and deletes the key. Over a `Committed` value, a value of another cause or an absent key it deletes nothing and reports why.
3. The two transactions are on one key in one store, so exactly one wins. A commit that finds the key gone re-reads the allocation's row: terminal, the destroyer runs the idempotent cleanup only; non-terminal, it records its own intent once more and commits it, and a second `Gone` is a `ShimError` for the paced re-emission. A withdrawal that finds `Committed` is a no-op.
4. Only a probe kill is withdrawable, because only its verdict is a conditional observation that can recover. The operator stop, the system stop, the deletion stop and the replacement stop are decisions on desired state (the stop sentinel, the `Deleting` head, the generation); a platform reclaim is decided by the executor under the supervision slot after it read the scope occupied; an `EndLaunch` and the fail-closed helpers record a failure that already happened. None of those has a condition that lapses, so none gets a withdrawal.
5. A `Recorded` intent is not a stop that reached the workload. The exit join (ADR-0441) considers an intent only when `Committed`; a natural exit under a `Recorded` intent is the exit's own end and the writer clears the key. `WorkloadLifecycle` owes the completion of a `Committed` intent and of a `Recorded` intent that is not withdrawable; a `Recorded` probe intent is `ServiceLifecycle`'s: it re-emits the kill while its verdict holds and withdraws while it does not. Backend membership leaves at a `Committed` intent and at a `Recorded` intent that is not withdrawable.
6. A withdrawal writes no row and no record and charges nothing to the restart budget: the allocation keeps running.

## Alternatives considered

The requirement is that a kill never follows a lapsed verdict that the system could still observe, and that no destroying effect runs under an intent that a withdrawal can remove (R1: a recorded cause is the true one, never lost to partial destruction).

- **Never withdraw (the first intent stands to the end, ADR-0440 as first proposed).** Violates the first half: a probe that recovers inside the gap between the record and the destroy still loses its execution, although the verdict is observable and the kill was not yet begun.
- **A bare clear of the key by `ServiceLifecycle` or by the decider.** Violates the second half: a clear between the record and the first destroying effect is not atomic with it and leaves partial destruction with no intent; and a reconciler would hold a write port, which ADR-0440 forbids.
- **Withdrawal for every cause.** Violates the minimum-mechanism rule (`.claude/rules/design.md` § "Correct, and no more than correct"): the other causes have no lapsing condition, so the surface defends no reachable failure, and a withdrawable operator stop would let a second decider cancel a user's stop.
- **A lease or version counter on the intent.** Violates the same rule for the same failure: the state in the value and the conditional transaction already settle the race, and a counter adds a field and a renewal path with no further observable.
- **Make the arm's destroying effects one atomic unit.** Not available: the effects span the host (lease, `Driver::stop`, mTLS, network, `kill_scope`) and the intent store, which cannot commit together.

The chosen option has the exposure every option has: between the commit and the first destroying effect a process death leaves a `Committed` intent over an undestroyed execution, which `WorkloadLifecycle` completes (ADR-0443). Build cost, stated and not weighed: one value state, two one-operation ports, one withdraw action and its executor, one commit per stop on the stop's path, and one model hazard.

## Consequences

Positive: a probe kill whose verdict lapses before the destroy is withdrawn with no effect on the allocation; once a destroying effect has begun the intent cannot be removed, so the exit always has its cause; no reconciler holds a write port.

Negative: one more intent-store commit per destroyed allocation, before its first destroying effect (a benchmark is requested, feature delta § Budgets); a second pure planner case in `ServiceLifecycle` and one paced emission class; a `Gone` outcome the destroyers handle.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4g, Gate G-8); ADR-0087, ADR-0438, ADR-0440, ADR-0441, ADR-0443, ADR-0445; `.claude/rules/design.md`, `.claude/rules/reconcilers.md`.
