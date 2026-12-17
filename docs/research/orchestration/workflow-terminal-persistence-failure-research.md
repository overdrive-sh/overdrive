# Research: How durable-execution engines handle failure to persist a workflow's terminal result

**Date**: 2026-12-14 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium | **Sources**: 14 (5 vendor-primary, not on trusted list)

(Section order: Findings, Answers by question, then Recommendation, then Methodology, Executive Summary and the rest.)

## Findings

Source marking: `[T]` = trusted domain per `.nwave/trusted-source-domains.yaml` (github.com medium-high; learn.microsoft.com, docs.aws.amazon.com, kubernetes.io high). `[V]` = vendor primary source, domain not on the trusted list (docs.temporal.io, docs.restate.dev, restate.dev, docs.dbos.dev, inngest.com, apple.github.io). Content fetched through a summarising fetcher; quotes are as reported by it and marked where only a paraphrase was available.

### F1. DBOS: unbounded in-place retry of DB errors, with a capped, jittered backoff; terminal write is guarded by `status == PENDING`
- Evidence: `db_retry` loop is `while True:` with the code comment "Retried without limit, so say what to look at if it never clears."; backoff starts at 1.0 s, doubles to a 60 s cap, jittered `backoff * (0.5 + random.random())`; a pool timeout uses the same backoff "with no overall deadline". Non-retriable errors are re-raised immediately. Source: [dbos-transact-py `_sys_db.py`](https://raw.githubusercontent.com/dbos-inc/dbos-transact-py/main/dbos/_sys_db.py) [T]. 
- `update_workflow_outcome` is wrapped in `@db_retry()`, and "applies only to a PENDING row still owned by owner_xid" (`.where(ws.c.status == PENDING)`); a failed guard returns `False` rather than raising. The output payload is written only if the status write lands ("leave no orphan payload"). Same source [T].
- When `update_workflow_outcome` returns False the execution is parked: "We couldn't update the workflow status: park the execution." and waits for the outcome the owner records. Source: [`_core.py`](https://raw.githubusercontent.com/dbos-inc/dbos-transact-py/main/dbos/_core.py) [T].
- `_serialize_exception_for_persistence` exists so that a serialisation failure "still ends in ERROR ... instead of being left PENDING and re-executed on every recovery." Same [T].
- Docs: "Every workflow input and step output is durably stored in the system database"; a checkpointed step "is never re-executed"; an interrupted step is retried on recovery, so steps should be idempotent. [docs.dbos.dev/architecture](https://docs.dbos.dev/architecture) [V]. The docs page is silent on what happens when a checkpoint write fails; the answer is only in code.
- Confidence: High for the Python SDK (primary source code, two files agree); DBOS's other SDKs not checked.
- Analysis: the closest match to option (a): retry the same write in place, no deadline, capped backoff with jitter, log a hint. Terminal immutability is a conditional write (compare-and-set on status), not publish ordering.

### F2. Temporal / Cadence: the persistence layer retries transient errors only; a timeout on the history-update is deliberately not retried in place (outcome unknown); the in-memory state is discarded and reloaded; the worker/task layer re-drives
- Temporal `UpdateWorkflowExecution` goes through a retryable persistence wrapper (`backoff.ThrottleRetryContext(ctx, op, p.policy, p.isRetryable)`); which errors are retryable is decided by a predicate passed at construction, not visible in that file. [persistence_retryable_clients.go](https://raw.githubusercontent.com/temporalio/temporal/main/common/persistence/persistence_retryable_clients.go) [T].
- Cadence states it outright: `updateWorkflowExecutionWithRetry` retries only transient errors and "// timeout error is not retryable for update workflow execution"; callers check `isOperationPossiblySuccessfulError(err)` and, when true, still notify downstream with `persistenceError` set. [cadence `execution/context.go`](https://raw.githubusercontent.com/cadence-workflow/cadence/master/service/history/execution/context.go) [T].
- Both discard cached mutable state on any failed update: Temporal `updateWorkflowExecutionWithNew` defers `if retError != nil { c.Clear() }`, and `Clear()` nils `MutableState` so the next access reloads from the DB; Cadence has the same `c.Clear()` on `retError != nil`. [temporal `workflow/context.go`](https://raw.githubusercontent.com/temporalio/temporal/main/service/history/workflow/context.go) [T]. The server layer does not classify the error further: transaction code only calls `persistence.OperationPossiblySucceeded(err)` to still notify task/history listeners and returns the error. [transaction_impl.go](https://raw.githubusercontent.com/temporalio/temporal/main/service/history/workflow/transaction_impl.go) [T].
- Completion is one atomic write: on `RespondWorkflowTaskCompleted` with `CompleteWorkflowExecution`, History makes one `UpdateWorkflowExecution` call that appends "WorkflowTaskCompleted, WorkflowExecutionCompleted" and updates mutable state and tasks; "Only after 'Update Succeed' does the Frontend return success to the Worker." [temporal `docs/architecture/workflow-lifecycle.md`](https://raw.githubusercontent.com/temporalio/temporal/main/docs/architecture/workflow-lifecycle.md) [T]. So the terminal event is never published before it is durable, and a failed write returns an error to the worker instead of a result.
- The only persistence error that makes Temporal fail a workflow is a size limit: "if updateErr resulted in TransactionSizeLimitError then fail workflow" (reload, force-terminate, persist again). Other errors are returned; "Mutable state was already persisted and doesn't need to be cleared although error is returned to the worker." [respondworkflowtaskcompleted/api.go](https://raw.githubusercontent.com/temporalio/temporal/main/service/history/api/respondworkflowtaskcompleted/api.go) [T].
- Docs (vendor): the Workflow Task Timeout (default 10 s, max 120 s) exists to "recognize whether a Worker has gone down so that the Workflow Execution can be recovered on a different Worker"; a failed Workflow Task does not itself fail the workflow ("the Workflow will continue to run, but will not complete"). [docs.temporal.io/encyclopedia/detecting-workflow-failures](https://docs.temporal.io/encyclopedia/detecting-workflow-failures) [V].
- Confidence: Medium. Temporal and Cadence agree on shape (clear cache, reload, error to caller, unknown outcome not retried blindly). Not verified in code: the exact retry predicate and policy values, and the SDK's retry of the Respond call.
- Analysis: this is a release-and-re-drive model (option c) with an unknown-outcome guard. The workflow task is replayed from history, which is deterministic, so replaying cannot change an already-committed terminal: if the write did land, the reload sees a closed execution.

### F3. Azure Durable Task Framework / Durable Functions: a failed commit abandons the work item; the activity may run again; an unhandled orchestrator exception ends Failed and cannot be retried
- Doc: "an external change can succeed, but recording the activity's completion can fail, causing the operation to execute again" (at-least-once activity execution); "When an activity result is successfully recorded in orchestration history, replay reuses that result without executing the activity again." [learn.microsoft.com durable orchestrations](https://learn.microsoft.com/en-us/azure/azure-functions/durable/durable-functions-orchestrations) [T].
- Doc: "If there's an unhandled exception in an orchestrator function, the orchestration instance finishes in a `Failed` state. You can't retry an orchestration instance after it fails." Same [T].
- Doc: Azure Storage gives no transactional guarantee between table and queue writes, so the provider uses eventual-consistency patterns; MSSQL and Durable Task Scheduler give stronger consistency. Same [T].
- Code: `WorkItemDispatcher` does not retry a failed work item in `ProcessWorkItemAsync`; on an exception it calls `AbortWorkItem` (set to `AbandonTaskOrchestrationWorkItemAsync`) and `SafeReleaseWorkItem`, and applies a backoff delay via `GetDelayInSecondsAfterOnProcessException` (default 0); redelivery depends on the backend fetch. The dispatch loop keeps running on persistent failure. [WorkItemDispatcher.cs](https://raw.githubusercontent.com/Azure/durabletask/main/src/DurableTask.Core/WorkItemDispatcher.cs) [T]. `TaskOrchestrationDispatcher` ends with an un-wrapped `await orchestrationService.CompleteTaskOrchestrationWorkItemAsync(...)`; the terminal write happens inside that backend call. [TaskOrchestrationDispatcher.cs](https://github.com/Azure/durabletask/blob/main/src/DurableTask.Core/TaskOrchestrationDispatcher.cs) [T] (summariser inference, not a quoted comment).
- Confidence: Medium (docs plus partial code; the backends' behaviour on commit failure not read).
- Analysis: release-and-redeliver (option c). The orchestration looks "Running" until redelivered; no distinct stuck state.

### F4. Restate: log-first; a step or completion is committed only once the log append has quorum; failed attempts are retried by the server with backoff and then paused
- Blog: "Events get always added to the log first, and once they are received by the processor they are acted upon"; a step is committed when the append gets a write quorum; the new leader after a failover re-executes any step whose commit did not happen; stale-epoch appends are ignored. [restate.dev anatomy blog](https://restate.dev/blog/the-anatomy-of-a-durable-execution-stack-from-first-principles/) [V]. The article is silent on what happens on an append failure.
- Docs: "Restate retries all errors with an exponential backoff strategy"; default policy retries a limited number of times "after which the invocation will be paused if no progress can be made" (`on-max-attempts` may be `kill`); a paused invocation can be resumed. Transient errors are retryable, "Terminal errors are permanent and should not be retried." [docs.restate.dev error-handling](https://docs.restate.dev/guides/error-handling) [V]. Search result also reports v1.6.2 changelog: invocations now pause by default when max retries are exhausted. [V]
- Docs on `ctx.run`: stores the result in the execution log; on a lost connection Restate "retries the invocation in a new attempt"; the old attempt's "side effects still happen"; use an idempotency key for non-idempotent calls. [journaling results](https://docs.restate.dev/develop/ts/journaling-results) [V].
- v1.7.3 release notes (via search summary): a partition processor whose local store is ahead of the log tail is parked and reported as broken rather than retried forever. [newreleases.io](https://newreleases.io/project/github/restatedev/restate/release/v1.7.3) (secondary mirror, not trusted; Low).
- Confidence: Medium-Low for the append-failure path (docs silent; not confirmed in `github.com/restatedev` code in this session).
- Analysis: Restate separates infrastructure failure of the log (the server, not the workflow, absorbs it: backpressure and retry) from handler errors; a distinct, operator-visible `paused` state exists for retry exhaustion.

### F5. AWS Step Functions
- Standard workflows: "exactly-once model, where your tasks and states are never run more than once, unless you have specified Retry behavior"; "Execution state internally persists between state transitions." History kept 90 days. [docs.aws.amazon.com Standard vs Express](https://docs.aws.amazon.com/step-functions/latest/dg/concepts-standard-vs-express.html) [T].
- Behaviour on an internal failure to persist the terminal state is not documented; the service is a black box. Only the guarantee is given. (See Knowledge Gaps.)
- Error classification: "When a state reports an error, Step Functions defaults to failing the entire state machine execution"; `States.Runtime` "isn't retriable, and will always cause the execution to fail"; `Retry` has `MaxAttempts` default 3, `IntervalSeconds` 1, `BackoffRate` 2.0, optional `MaxDelaySeconds` (unlimited if unset) and `JitterStrategy` (default NONE). Catchers do not apply to "top-level state machine execution failures". [docs.aws.amazon.com error handling](https://docs.aws.amazon.com/step-functions/latest/dg/concepts-error-handling.html) [T]. Task-level retry/catch is user policy over user-visible errors; it says nothing about the service's own persistence errors.
- Confidence: High for the published guarantees, no evidence for the failure path.

### F6. Inngest
- After a step succeeds the SDK sends its result and Inngest "saves it in the run's state store"; retries replay the handler and skip completed steps. The docs warn "a side effect can complete before its step result is saved, so the step may run again" (paraphrase by fetcher). The page does not describe how function completion is persisted, run statuses, or executor save failures. [inngest.com how-functions-are-executed](https://www.inngest.com/docs/learn/how-functions-are-executed) [V].
- Confidence: Low (single vendor page, silent on the question). Treated as: at-least-once steps, terminal-persistence behaviour undocumented.

### F7. FoundationDB: ambiguity is explicit, and idempotency is the caller's job
- `commit_unknown_result`: the client cannot tell whether a commit succeeded (lost proxy connection or a failure during commit). "either committed or not and if it didn't commit, it will never commit in the future" (the transaction is no longer in flight). `on_error()` treats it as retryable, so a naive retry loop "can apply the transaction twice"; remedy: generate IDs before the retry loop, check for an existing side effect, or write a unique marker key. [apple.github.io/foundationdb developer guide](https://apple.github.io/foundationdb/developer-guide.html) [V].
- `on_error()` backs off "to make sure we don't overwhelm the cluster"; `set_retry_limit()` caps retries; `set_timeout()` raises a non-retryable `transaction_timed_out`, and timeout/cancellation errors "lack the guarantee that `commit_unknown_result` provides. A retry may race with the abandoned transaction, which can still commit later." Same [V].
- Confidence: Medium-High (one authoritative vendor source, very specific). Not cross-verified in a second source.
- Analysis: the relevant lesson is not retry policy but that a deadline-based give-up (option b) creates exactly the "abandoned write may still commit later" race, whereas a definite failure (`commit_unknown_result` resolved) does not.

### F8. Kubernetes Job controller: terminal conditions are added late, after the evidence is durably accounted, and the API server refuses to disable them
- Docs: terminal states are `Complete` and `Failed`; "In Kubernetes v1.31 and later the Job controller delays the addition of the terminal conditions, `Failed` or `Complete`, until all of the Job Pods are terminated"; the earlier `FailureTarget` / `SuccessCriteriaMet` conditions are the decision, usable "without having to wait for the controller to add a terminal condition"; "there is no automatic Job restart once the Job status is `type: Failed`". The tracking finalizer: "The controller removes the finalizer only after the Pod has been accounted for in the Job status". [kubernetes.io Job](https://kubernetes.io/docs/concepts/workloads/controllers/job/) [T]. The page does not state a general immutability rule.
- Code (validation): `ValidateJobStatusUpdate` rejects an update where the old status had `Failed`, `Complete` or `FailureTarget` True and the new one does not: "cannot disable the terminal %s=True condition"; completion time is immutable once set; Complete=True together with Failed=true is rejected. Gated by the `RejectDisablingTerminalCondition` option (default not confirmed). [pkg/apis/batch/validation/validation.go](https://github.com/kubernetes/kubernetes/blob/master/pkg/apis/batch/validation/validation.go) [T].
- Code (controller): a `syncJob` error is requeued via `queue.AddRateLimited(key)` with an exponential limiter from `DefaultJobApiBackOff` 1 s to `MaxJobApiBackOff` 1 m, with no give-up; `flushUncountedAndRemoveFinalizers` writes status before removing finalizers, so a failed update returns early and the finalizers stay; syncJob "respect[s] the previous reconcile results" by evaluating pre-existing `SuccessCriteriaMet` / `FailureTarget` before transforming `FailureTarget` to `Failed`. [job_controller.go](https://raw.githubusercontent.com/kubernetes/kubernetes/master/pkg/controller/job/job_controller.go) [T].
- Operator view while the status update keeps failing: nothing new appears on the Job (no terminal condition); pods keep the tracking finalizer ("My pod stays terminating" is the documented symptom). Docs-level inference, not a documented state.
- Confidence: High for ordering and requeue; Medium for finality (stated in validation code, not in docs).
- Analysis: the closest structural analogue to ADR-0403. Decision recorded first (FailureTarget), terminal published last, durable evidence before releasing the holder (finalizer), unbounded rate-limited retry capped at 1 minute, plus a server-side guard against reversal.

## Answers by question

### Q1. Retry in place vs give up vs release and re-drive
| System | What happens when the final/commit write fails | Option |
|---|---|---|
| DBOS (py) | `db_retry` unbounded, 1 s to 60 s capped, jittered; "Retried without limit" | (a) |
| Kubernetes Job | `syncJob` error requeued rate-limited, 1 s to 1 m, no give-up; finalizers held | (a), via reconciler requeue |
| Restate | log append retried with exp. backoff 10 ms to 1 s (config defaults); invocation-level errors retried 500 ms x2 to 1 m, 70 attempts, then `pause` | (a) for log, bounded + paused for handler |
| FoundationDB | `on_error` backoff loop; caller may cap with retry limit or timeout; unknown result is the caller's to resolve | (a) with caller-chosen (b) |
| Temporal / Cadence | no in-place retry for a timed-out history update ("timeout error is not retryable"); error returned to the caller, cache cleared and reloaded; worker task times out and is re-driven | (c) |
| Azure DTFx | work item abandoned and released; dispatcher backs off; redelivery by backend | (c) |
| Step Functions / Inngest | undocumented | none |

Cross-reference: 3 independent engines (DBOS, K8s Job, Restate log layer) retry the same write indefinitely with a capped backoff; 2 (Temporal/Cadence, DTFx) release and re-drive. No engine documents give-up-after-a-deadline for the terminal write; the nearest deadline mechanism, FDB `set_timeout`, is for the caller and carries the abandoned-write race. Confidence: Medium-High.

### Q2. What operators see while the terminal cannot be persisted
- Nobody documents a dedicated "stuck persisting terminal" state. Observed pattern: the instance reads as still running / pending (DBOS PENDING, K8s Job without a terminal condition, Temporal "Running", DTFx Running), and the fault surfaces in logs and metrics. Temporal: failed Workflow Task means "the Workflow will continue to run, but will not complete" [V]. Restate does add an explicit `paused` state, but only for invocation retry exhaustion, not for log failure [V].
- DBOS adds a distinct non-terminal case: a lost status write parks the execution (`fail_if_missing=True`) rather than reporting a result [T].
- Confidence: Medium (absence of documentation, not documented absence).

### Q3. Can a published terminal change? How is it prevented?
- Persist-before-publish: Temporal returns success to the worker only after the single `UpdateWorkflowExecution` succeeds (events+mutable state in one write) [T]; K8s writes `FailureTarget`/`SuccessCriteriaMet` before terminal and removes finalizers only after accounting [T]; Restate acts on an event only after it is read back from the log [V].
- Conditional write: DBOS terminal write is `WHERE status = PENDING` and owner-matched; a lost guard returns False and the execution parks [T]. Azure: `Failed` cannot be retried [T]. Temporal: a closed execution cannot take further events (docs: Closed means "cannot make further progress") [V].
- Server-side reversal guard: K8s validation rejects disabling a True terminal condition [T].
- None of the engines publishes a result and later durably records a different one; Temporal/Cadence/DTFx avoid the problem by determinism of replay, which ADR-0403's own WA5 note says Overdrive cannot assume for infra-error-dependent bodies. Confidence: High for persist-before-publish; Medium for the immutability being a stated guarantee.

### Q4. Persistence failure of a step result: fatal or retryable?
- Retryable infra problem in every documented engine: DBOS `db_retry` on connection/pool/serialization errors, non-retriable errors re-raised; Restate "Transient errors are retryable ... usually infrastructure problems" vs terminal errors "application logic"; Temporal retries and does not fail the workflow for a persistence error (only `TransactionSizeLimitError` fails it); DTFx re-runs the activity (at-least-once).
- The distinction is drawn at the error class: infrastructure/transient vs application-terminal (Restate docs; DBOS predicate; Temporal predicate), not at "which call failed". A deterministic data problem (size limit, unserialisable exception) is the only persistence error mapped to workflow failure, and DBOS even routes serialisation failure to ERROR so the run is not "re-executed on every recovery".
- Step Functions: `States.Runtime` always fails the execution; task errors are user policy.
- No engine, in the documents read, turns a plain transient journal-write failure into a durable `Failed` outcome. Confidence: Medium-High (4 engines agree).

### Q5. Bounding, shutdown, repeated side effects
- Bounds: DBOS 1 s to 60 s cap + jitter, no deadline [T]; K8s 1 s to 1 m [T]; Restate append 10 ms to 1 s, invocation 500 ms x2 to 1 m, 70 attempts then pause [V]; FDB backoff + optional retry limit/timeout [V]; Step Functions `MaxDelaySeconds` optional, `MaxAttempts` default 3 [T].
- Shutdown/cancellation while retrying: not documented in any engine read. Only indirect evidence: DBOS parks on a cancelled run rather than persisting ERROR [T]; Restate parks a broken processor [V]. Gap.
- Avoiding repeated side effects: all rely on journaled results being replayed (DBOS "never re-executed" once checkpointed; DTFx; Inngest; Restate) plus caller idempotency keys; every doc admits a side effect can complete before its result is recorded, so the step runs again (DTFx, Restate, Inngest, DBOS). None can avoid this. Re-driving therefore repeats exactly the not-yet-journaled steps. Confidence: High.

## Source cross-check of ADR-0403's two premises
1. "Re-driving repeats every step whose result did not reach the journal" (ADR-0403 rejection of option c): confirmed as the general behaviour of every engine (Q5). It is the stated reason Temporal/DTFx accept at-least-once activities and need idempotency keys.
2. "Infra-error step-result append failure decides `Failed{Explicit}`": contradicts the observed classification (Q4); no engine surveyed makes a transient step-result write failure into a terminal workflow failure.


## Recommendation

Framing: ADR-0403 option (a) = retry the same `Terminal` append in place, capped backoff, no deadline, cooperative stop on shutdown, instance reads as running. (b) = give up after a deadline. (c) = release the claim and let `WorkflowLifecycle` re-drive.

### R1. Terminal-append failure: option (a) is supported; (b) is not; (c) is the Temporal/Azure shape and rests on assumptions Overdrive does not hold
- **(a) retry in place, capped backoff, no deadline. Confidence: Medium-High.** DBOS (`while True`, 1 s to 60 s, jitter, "Retried without limit, so say what to look at if it never clears"), the Kubernetes Job controller (rate-limited requeue 1 s to 1 m, no give-up, finalizers held until status is durable) and Restate's log appender (10 ms to 1 s) all do this for their own durable-store writes. The two documented structural neighbours (DBOS, K8s Job) also give a model for operator view: no terminal appears, the fault is logged. Two details to adopt from them: a backoff cap (60 s class, not 1 s class: a failing disk should not be hammered) with jitter, and an error log that says what to look at, emitted rate-limited rather than per attempt (DBOS comment).
- **(b) give up after a deadline. Confidence: Medium-High that it should be rejected.** No surveyed engine gives up on the terminal write. The FoundationDB guide gives the mechanism-level reason: after a timeout or cancel, "a retry may race with the abandoned transaction, which can still commit later". For redb the write is local, so the abandoned-write race is smaller, but the decision made at the deadline (what status to publish instead?) has nowhere correct to go: either nothing (which is (a) with a pause) or a different status (the very change ADR-0403 forbids).
- **(c) release and re-drive. Confidence: Medium.** It is how Temporal/Cadence (timed-out update is "not retryable"; state cleared and reloaded; workflow task re-driven) and Azure DTFx (abandon and redeliver) behave, so it is mainstream. It works there because they re-drive deterministic replay against a journal whose own commit is atomic and because they accept at-least-once activities. The cost ADR-0403 cites (re-running every step whose result is not journaled, on every resync pass, while the disk fails) is exactly what the Azure docs describe ("an external change can succeed, but recording the activity's completion can fail, causing the operation to execute again") and Temporal/Restate/Inngest/DBOS docs all concede. Temporal mitigates with a unit of work that includes the terminal event in the same atomic write as the last step's result; Overdrive appends them separately (RunResult then Terminal).
- **Hybrid worth noting (not an ADR-0403 option; a proposal under CLAUDE.md "agents propose, the user adds"):** none of the engines combine (a) with a distinct visible state, except Restate's `paused` (for handler retry exhaustion) and DBOS's parked status. ADR-0403's "reads as running + structured error event" is consistent with the K8s/DBOS/Temporal norm. Whether an operator-visible "terminal pending" marker is wanted is a user decision; the evidence says peers do not provide one.
- **Shutdown while retrying. Confidence: Low.** No engine documents it. The only supporting facts: K8s requeue is cancelled with the controller's queue shutdown and re-derived on restart (inference, not read); DBOS parks cancelled runs instead of persisting ERROR. The ADR-0403 choice (stop cooperatively, journal has no `Terminal`, next process re-drives and, with the claim gone, re-runs the body) is sound only if the body's decision is replay-deterministic, which leads to R2.

### R2. Infra-error step-result append failure deciding `Failed{Explicit}` (ADR-0065 amendment point 4)
- **Finding: it departs from every surveyed engine. Confidence: Medium-High.** DBOS retries DB errors and only re-raises non-retriable ones; Restate distinguishes transient (infrastructure, retry) from terminal (application logic); Temporal fails a workflow for a persistence error only for a size limit; DTFx re-runs the activity; Step Functions fails the execution only for definite runtime errors (`States.Runtime`) or user-visible task errors. No engine turns a transient write failure of a step result into a durable workflow failure.
- **Why it matters for ADR-0403.** ADR-0403 correctly makes a decided terminal immutable. Combined with point 4, a transient disk fault that lasts long enough to fail one `RunResult` append permanently fails a workflow that a healthy disk would complete: the immutability promise is kept but the fact it makes immutable is a fault artefact. The ADR itself notes this ("this ADR does not change what counts as a terminal").
- **What the other engines do instead (options for the user, not recommendations to implement):** (i) retry the step-result append in place exactly as for the terminal (DBOS `db_retry`; Restate log retry), so the body never sees an infra error and point 4 stops being reachable on a persistent-but-healing fault; (ii) treat the infra error as non-terminal at the ctx boundary and re-drive (Temporal/Azure shape), which collides with the no-repeat-effects concern; (iii) keep point 4 but only after the same unbounded retry fails to complete, which is equivalent to (i) since there is no deadline. Peers support (i) most strongly (DBOS, Restate, K8s). The consequence under (i) is that an infra error is never a terminal, and the `ctx` surface needs no `Failed{Explicit}` for it; that is an ADR-0065 design change and needs user approval and an independent review per `.claude/rules/design.md`.
- DBOS adds one more precedent for the boundary: a failure of a deterministic serialisation step is mapped to ERROR so that the run is not "left PENDING and re-executed on every recovery". If Overdrive wants some persistence errors to be terminal, this is the class (an encode error that will never succeed), not an I/O error.

### R3. Immutability mechanism (Q3)
ADR-0403 (persist, then publish; never re-drive a journal with a `Terminal`) matches Temporal's and Restate's ordering. DBOS and the K8s API server add a second layer peers use that ADR-0403 lacks: a conditional write that refuses to change an existing terminal (DBOS `WHERE status = PENDING AND owner`, K8s `cannot disable the terminal ... condition`). For Overdrive the equivalent is the `JournalStore::append` contract rejecting a second `Terminal`; whether that already exists was not checked (out of scope). Confidence: Medium.

### Confidence summary
| Claim | Confidence |
|---|---|
| Persist-before-publish is universal | High |
| Peers that retry the terminal write do so unbounded with a capped backoff (DBOS, K8s, Restate log) | Medium-High |
| No engine gives up on the terminal write | Medium (undocumented for Step Functions, Inngest, Temporal SDK retry) |
| Re-driving repeats un-journaled effects everywhere | High |
| Infra-error to terminal Failed is an outlier | Medium-High |
| Shutdown-while-retrying semantics | Low (undocumented) |

## Research Methodology
**Search Strategy**: read Overdrive ADR-0403, ADR-0065 (classification lines), and the feature-delta § "Workflow terminal publication"; then fetched each engine's primary docs and, where docs were vague, source code from github.com (Temporal, Cadence, Azure durabletask, DBOS, Kubernetes). Web fetches were passed through a summarising model, so quotes are as reported by it; code claims that the summariser itself labelled as inference are marked so.
**Source Selection**: engine primary sources first; trusted-domain list from `.nwave/trusted-source-domains.yaml` (github.com medium-high, learn.microsoft.com / docs.aws.amazon.com / kubernetes.io high). Vendor domains not on the list (docs.temporal.io, docs.restate.dev, restate.dev, docs.dbos.dev, www.inngest.com, apple.github.io) are marked `[V]` vendor primary source; the list's excluded domains were not used. One non-listed secondary mirror (newreleases.io) is cited once and flagged Low.
**Quality Standards**: 3 sources per claim where possible; claims on a single vendor are rated Medium or lower. Independence: Temporal and Cadence share code ancestry (Cadence is Temporal's origin), so they count as one family for confidence.

## Executive Summary
Across the engines surveyed, the final write is never published before it is durable (Temporal returns success only after the single history update; Restate acts on events read back from its log; Kubernetes decides first and publishes the terminal condition last; DBOS writes the outcome conditionally on `PENDING`). On failure, two families exist. DBOS, the Kubernetes Job controller and Restate's log layer retry the same write in place without a deadline, using a capped, jittered backoff (60 s, 1 m, 1 s caps respectively); the instance simply stays non-terminal and the fault is logged. Temporal, Cadence and Azure Durable Task clear their cached state and hand the work back to a retried task or redelivered work item, which re-runs any effect whose result was not recorded; every such engine documents that effects are therefore at-least-once. None of the engines documents giving up after a deadline for the terminal write. For ADR-0403 this supports option (a), argues against (b), and shows (c) is mainstream but pays the repeated-effect cost the ADR names.

The sharper finding is on classification: no surveyed engine turns a transient failure to record a step result into a durable workflow failure. Retryable infrastructure errors are separated from terminal application errors (Restate, DBOS), and Temporal fails a workflow for a persistence error only on a size limit. ADR-0065's point 4 (infra error in a ctx op becomes `Failed{Explicit}`) is therefore an outlier, and ADR-0403 makes its outcome immutable. Documentation is silent on shutdown while retrying, on Step Functions and Inngest failure paths, and on Temporal's SDK-side retry of the completion call; those are recorded as gaps.

## Source Analysis
| Source | Domain | Reputation | Type | Access | Cross-verified |
|---|---|---|---|---|---|
| dbos-transact-py `_sys_db.py`, `_core.py` | github.com | Medium-High (0.8) | source code | 2026-12-14 | Y (docs.dbos.dev [V]; two files agree) |
| temporal `context.go`, `transaction_impl.go`, `respondworkflowtaskcompleted/api.go`, `workflow-lifecycle.md`, `persistence_retryable_clients.go` | github.com | 0.8 | source/docs | 2026-12-14 | Y (Cadence code, docs.temporal.io [V]) |
| cadence `execution/context.go` | github.com | 0.8 | source | 2026-12-14 | partially (shares ancestry with Temporal) |
| Azure durabletask `WorkItemDispatcher.cs`, `TaskOrchestrationDispatcher.cs` | github.com | 0.8 | source | 2026-12-14 | Y (learn.microsoft.com) |
| Durable orchestrations overview | learn.microsoft.com | High (1.0) | official docs | 2026-12-14 | Y |
| Step Functions Standard vs Express; error handling | docs.aws.amazon.com | 1.0 | official docs | 2026-12-14 | N (silent on the failure path) |
| Kubernetes Job docs | kubernetes.io | 1.0 | official docs | 2026-12-14 | Y (job_controller.go, validation.go on github.com) |
| kubernetes `job_controller.go`, `validation.go` | github.com | 0.8 | source | 2026-12-14 | Y |
| Restate error-handling, journaling-results, server-config | docs.restate.dev | vendor, not listed (0.6 equiv.) | vendor docs | 2026-12-14 | partially (blog) |
| Restate anatomy blog | restate.dev | vendor, not listed | vendor blog | 2026-12-14 | partially |
| Temporal docs (workflow-execution, detecting-workflow-failures) | docs.temporal.io | vendor, not listed | vendor docs | 2026-12-14 | Y (code) |
| DBOS architecture | docs.dbos.dev | vendor, not listed | vendor docs | 2026-12-14 | Y (code) |
| Inngest how functions are executed | www.inngest.com | vendor, not listed | vendor docs | 2026-12-14 | N |
| FoundationDB developer guide | apple.github.io | vendor, not listed | vendor docs | 2026-12-14 | N |
| Restate v1.7.3 release mirror | newreleases.io | not listed, secondary | mirror | 2026-12-14 | N (Low) |

Reputation: trusted-domain sources 11 of 16 (medium-high or high); vendor-primary 5 of 16; avg approx 0.8 for trusted, vendor sources used only for their own system's behaviour.

## Knowledge Gaps
1. **Temporal SDK-side retry of `RespondWorkflowTaskCompleted`, and the server's retry predicate/policy values.** Attempted: docs.temporal.io, `persistence_retryable_clients.go` (predicate injected elsewhere), sdk-core `retry.rs` (404 on the path tried, search did not surface it). Recommend reading `common/persistence/client/` factory and `sdk-core/client/src/retry.rs` directly.
2. **Restate behaviour when a Bifrost append for invocation completion fails** beyond the config defaults (retry interval 10 ms to 1 s). Docs and blog are silent; `github.com/restatedev/restate` source not read (searches did not surface the appender code). The config reference does not state a maximum number of append attempts.
3. **AWS Step Functions and Inngest internal persistence-failure behaviour** is undocumented (closed services).
4. **Shutdown or cancellation during an in-flight persistence retry** is undocumented for every engine; only indirect evidence for DBOS and K8s.
5. **DTFx**: what the Azure Storage / MSSQL / Scheduler backends do on a failed `CompleteTaskOrchestrationWorkItemAsync`; only the dispatcher side was read, and the summariser's reading of the unwrapped `await` is inference.
6. **Kubernetes**: whether `RejectDisablingTerminalCondition` is on by default, and the Job docs state no general finality rule.
7. **DBOS**: only the Python SDK was read; `record_operation_result` (step checkpoint) was past the fetch window, so the step-result-write retry is inferred from the `db_retry` decorator being applied to the outcome write, not read for the checkpoint write.
8. **FoundationDB's own commit path** (commit proxy / resolver / tlog) was not researched, only the client contract; it is not a workflow engine and was used as the unknown-outcome reference.

## Conflicting Information
No direct conflicts. One tension: Cadence says a history-update timeout is deliberately not retried, while DBOS and K8s retry everything transient indefinitely. Assessment: not a contradiction; Cadence's reason is an unknown outcome on a remote multi-node store (the same reason FDB gives for `commit_unknown_result`), which does not apply to a single-node local redb append whose failure leaves nothing (ADR-0403 WA1), as long as that assumption holds for an `fsync` error after commit began (redb's behaviour on that was not researched).

## Recommendations for Further Research
1. Read redb's failure semantics for a commit whose fsync fails (does the transaction possibly persist?). It decides whether the unknown-outcome concern in Cadence/FDB applies to `RedbJournalStore::append`.
2. Read `github.com/restatedev/restate` for how the partition processor handles a failed completion append and what status the operator sees.
3. Read `temporalio/sdk-core` retry behaviour for completion RPCs and the Temporal server persistence retry predicate.

## Full Citations
[1] DBOS. `dbos/_sys_db.py`, `dbos/_core.py`. https://github.com/dbos-inc/dbos-transact-py. Accessed 2026-12-14.
[2] DBOS. "Architecture". https://docs.dbos.dev/architecture. Accessed 2026-12-14.
[3] Temporal Technologies. `service/history/workflow/context.go`, `transaction_impl.go`, `api/respondworkflowtaskcompleted/api.go`, `common/persistence/persistence_retryable_clients.go`, `docs/architecture/workflow-lifecycle.md`. https://github.com/temporalio/temporal. Accessed 2026-12-14.
[4] Temporal. "Detecting Workflow failures"; "Workflow Execution". https://docs.temporal.io/encyclopedia/detecting-workflow-failures ; https://docs.temporal.io/workflow-execution. Accessed 2026-12-14.
[5] Cadence. `service/history/execution/context.go`. https://github.com/cadence-workflow/cadence. Accessed 2026-12-14.
[6] Microsoft. "Durable orchestrations overview". https://learn.microsoft.com/en-us/azure/azure-functions/durable/durable-functions-orchestrations. Accessed 2026-12-14.
[7] Azure. `DurableTask.Core/WorkItemDispatcher.cs`, `TaskOrchestrationDispatcher.cs`. https://github.com/Azure/durabletask. Accessed 2026-12-14.
[8] AWS. "Choosing workflow type in Step Functions"; "Handling errors in Step Functions workflows". https://docs.aws.amazon.com/step-functions/latest/dg/concepts-standard-vs-express.html ; .../concepts-error-handling.html. Accessed 2026-12-14.
[9] Restate. "Error handling"; "Journaling results"; "Server configuration reference". https://docs.restate.dev/guides/error-handling ; https://docs.restate.dev/develop/ts/journaling-results ; https://docs.restate.dev/references/server-config.md. Accessed 2026-12-14.
[10] Restate. "The anatomy of a durable execution stack from first principles". https://restate.dev/blog/the-anatomy-of-a-durable-execution-stack-from-first-principles/. Accessed 2026-12-14.
[11] Inngest. "How functions are executed". https://www.inngest.com/docs/learn/how-functions-are-executed. Accessed 2026-12-14.
[12] Apple. "FoundationDB Developer Guide". https://apple.github.io/foundationdb/developer-guide.html. Accessed 2026-12-14.
[13] Kubernetes. "Jobs". https://kubernetes.io/docs/concepts/workloads/controllers/job/. Accessed 2026-12-14.
[14] Kubernetes. `pkg/controller/job/job_controller.go`; `pkg/apis/batch/validation/validation.go`. https://github.com/kubernetes/kubernetes. Accessed 2026-12-14.

## Research Metadata
Duration: ~30 turns | Examined: ~35 fetches/searches | Cited: 14 sources | Cross-refs: Q1 3+2 families, Q3 4 engines, Q4 4 engines | Confidence: High 20%, Medium 60%, Low 20% | Output: docs/research/orchestration/workflow-terminal-persistence-failure-research.md
