# Research: Observable "stopping/draining" allocation state vs straight-to-terminated

**Date**: 2026-12-17 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium-High (platform survey High for K8s/ECS/Fly/Nomad client behaviour; Overdrive crash-window analysis Medium) | **Sources**: 15 cited (9 external, 6 in-repo clusters)

## Executive Summary

The question: when an orchestrator stops a running workload, should the node agent write an observable intermediate state ("stopping"/"draining") before the stop runs, or go from "running" to "terminated" when the stop completes? The survey splits the platforms into two groups. **Nomad and Kubernetes record the stop decision on the intent side and keep the observed state at "running" until the workload has actually ended.** Nomad sets `DesiredStatus=stop` while `ClientStatus` stays `running`. Kubernetes sets `deletionTimestamp` while the pod phase stays `Running`, and kubectl's "Terminating" is a display value, not a phase. **ECS and Fly Machines do expose an observed transitional state** (`DEACTIVATING`/`STOPPING`/`DEPROVISIONING`; `stopping`/`destroying`). In ECS the intermediate states exist because real extra work happens in them (load-balancer deregistration, ENI detach). In neither group does the observed intermediate state carry a safety decision that the intent-side signal does not already carry. The one safety-relevant use found, Kubernetes' EndpointSlice `terminating` condition, is derived from the intent-side `deletionTimestamp`, not from a kubelet-reported state.

For Overdrive, nothing in production writes `AllocState::Draining` today. It is read in about eight places with meanings that would change if a producer appeared: `scheduler.rs` stops reserving capacity for it, ADR-0109 treats it as "ending, handoff incomplete", `plan_teardown` waits on it, and the Quint model counts it as live. A stop is bounded (2 s shutdown-request deadline plus 10 s grace in `vm_driver.rs`), the exit observer already writes `Terminated` for intentional stops during the stop, and a crash mid-stop is, from the row's point of view, indistinguishable from a crash just before the stop.

**Recommendation: (a)** keep production as is and collapse the model's `WlEnd` and `WorkerEnd` into one step, with one caveat for the model (the crash window with VMM dead and row still `Running`; see Recommendation). Operator visibility of "being stopped" is better served by a **third option (d)**: derive "stopping" at read time from intent (the stop sentinel or head phase `Deleting`) plus a `Running` row. That is the pattern of Nomad desired/client status, the Kubernetes `deletionTimestamp`, and Overdrive's own ADR-0336. Option (d) is a proposal for the user to add, not required for the model collapse. Option (c) costs a new producer, a second writer racing the exit observer, and a capacity-accounting change, and it prevents no failure that Overdrive can reach.

## Research Methodology

**Search Strategy**: direct fetch of upstream docs and source (Nomad `api/allocations.go`, `client/allocrunner/alloc_runner.go`, `nomad/structs/funcs.go`; Kubernetes pod-lifecycle, pod-termination and EndpointSlice docs; AWS ECS lifecycle docs; Fly Machine-states docs); direct reads of the Overdrive repo at the cited lines.
**Source Selection**: Types: official docs, GitHub upstream source (preferred for exact state semantics), in-repo code and ADRs. Reputation: high / medium-high (github.com). Verification: each platform claim traced to its doc or source line; cross-platform claims compared across 4 platforms.
**Quality Standards**: Target 3 sources per claim; the platform claims are single-authoritative-source each (the platform's own docs or code), cross-confirmed by structural agreement across platforms. Fly docs (fly.io, redirected to docs.fly.io) and AWS ECS docs (docs.aws.amazon.com) are used and labelled as vendor documentation.

## Findings

### Overdrive current state

**F-O1. Production does one step: the row stays `Running` while `driver.stop` runs, then `Terminated` is written.** The `StopAllocation` arm reads the prior row (`action_shim/mod.rs:3207`), retires the guest-network lease (`:3216`), calls `driver.stop(&handle)` for each resolved driver (`:3217-3223`), then runs `mtls_lifecycle.stop_alloc` and `teardown_for_dispatch` (`:3228-3229`). Only then does it enter the compound write loop, which re-reads the LWW winner and writes `AllocState::Terminated` with `Stopped{Reconciler}` (`:3247-3319`). No row is written before `driver.stop`. Confidence: High (direct read).

**F-O2. Nothing in production writes `AllocState::Draining`.** A grep over `crates/**/src` finds `Draining` only in the enum (`overdrive-core/src/traits/observation_store.rs:213`), `Display` (`:245`), wire mapping (`overdrive-control-plane/src/api.rs:1196,1209`), renderers (`overdrive-cli/src/render.rs:820`), reader predicates, and tests. No `state: AllocState::Draining` is constructed in a non-test source path. The feature delta says the same (`docs/feature/workload-deletion/feature-delta.md:1188`, G-8: "nothing writes `Draining`"). The only non-test `AllocationState::Draining` is a driver-side enum variant (`traits/driver.rs:516`). The enum doc says `draining` is "the transient state a node reports while migrating an allocation away" (`observation_store.rs:200-202`), i.e. a migration meaning that has no producer either. Confidence: High.

**F-O3. Readers already assign `Draining` semantics, and several would change behaviour if a producer appeared.**
- `AllocState::is_terminal` excludes `Draining`: "transient-and-restartable, NOT terminal" (`observation_store.rs:223-235`).
- `scheduler.rs:144-145`: "`Terminated`, `Pending`, `Draining`, and `Suspended` allocations do not reserve capacity — only `Running` does" (`free_capacity` filters `state == Running`, `:157`). Writing `Draining` before the VMM is dead would release scheduler capacity while the VM still holds memory and the guest-network slot.
- `workload_lifecycle.rs:1697-1699`: a `Draining` current row yields `Withheld::NothingOwed` (no replacement, no restart). `:1820` `is_restartable` counts `Draining` with `Terminated | Failed`. `:2121` and `:4658` treat `Pending | Running | Draining` as the live set. `plan_teardown` stops only `Running` rows and waits on `Pending`/`Draining` ("`Draining` rows through the worker", `:2166-2168`; feature-delta `:858`).
- ADR-0109: "`Draining` still represents an ending operation whose ownership handoff is incomplete"; replacement waits for `Failed`/`Terminated`; "liveness depends on the existing ending owner eventually publishing `Failed` or `Terminated`, without adding a timeout or recovery mechanism" (`adr-0109-...:13-14,52-56`).
- `streaming.rs:558-560` treats `Draining` as non-terminal for Job streams; `tunnel/select.rs:62-69` lists it in the state ordering; `CrashFacts::advance` treats `Draining` as a non-terminal next state that carries monotone facts forward (`tests/acceptance/crash_facts_advance.rs:381,508-518`).
Confidence: High for the quoted lines; the "would change behaviour" conclusions are interpretation.

**F-O4. The exit observer already writes the stop's `Terminated` row, so a stop has two potential writers.** `Driver::stop` sets `intentional_stop` before signalling; the observer "collapses to `Terminated` regardless of kind" (`worker/exit_observer.rs:40-48`, classify at `:573-600`). The shim's own comment says the observer "may fire before or after this arm's cleanup" and that it re-reads the LWW winner after cleanup and after a rejected write, with a two-proposal bound (`action_shim/mod.rs:3233-3245`). A pre-stop `Draining` write would be a third write in this contention with its own ordering against the observer.

**F-O5. The stop is bounded and short.** `VM_SHUTDOWN_REQUEST_DEADLINE = 2 s` and `VM_STOP_GRACE = 10 s` (`overdrive-worker/src/vm_driver.rs:72,77`); `stop` moves `Live -> EndingInFlight` synchronously so a later `status()` reports `NotFound` immediately (`vm_driver.rs:2108-2123`). So under (a) an operator sees `Running` for roughly up to the grace period plus cleanup. Confidence: Medium-High (constants read; total includes cleanup time not measured).

**F-O6. Boot reclamation ends non-terminal rows and refuses terminal ones.** `execute_reclaim_allocation` writes `Terminated`/`PlatformReclaimed` after `kill_scope` + `discard_artifacts`, with a write-time terminality guard that makes a terminal row a no-op (`action_shim/reclamation.rs:195-214`); the boot form ends the row even when the scope stays busy (`:238-247`). A control-plane crash mid-stop under (a) leaves a `Running` row that reclamation ends exactly as for any crash. Under (c) it would leave a `Draining` row, which ADR-0109 says no replacement may follow until a terminal row is published, so recovery would rely on the reclamation path handling `Draining` rows. Whether reclamation selects `Draining` rows was not verified (see Knowledge Gaps).

**F-O7. Precedent for derived, non-persisted display states exists.** ADR-0336: the "waiting for guest-network capacity" state "is derived at read time from the stop sentinel, the workload's allocation rows, the reconciler's View and the committed generation, and the pool's occupancy; nothing is persisted for it" (`adr-0336-...:21-23`), using one shared pure decision so display and reconciler cannot drift (`:24-36`).

**F-O8. The Quint model uses `Draining` as a row that is live but has no effect.** `WlEnd` sets `R_DRAIN` on a `Running` row when stopped or `Deleting` (`workload_deletion.qnt:285-289`); `WorkerEnd` sets `R_END`, clears the launch phase and sets `alive=false` (`:291-295`). `live(s,a)` counts `R_PEND|R_RUN|R_DRAIN` (`:158`). The header states that each stage action is one atomic step and "a crash between them equals a crash before" (`:20-23`). The model's `WlEnd` does not change `alive` or the claim; the kernel-visible effect happens at `WorkerEnd`. The model's `Draining` therefore stands for "stop in flight", a state production never records. Confidence: High.

### Nomad

**F-N1. Intent and observed status are separate fields; no client-status "stopping".** From `api/allocations.go` (hashicorp/nomad `main`): `AllocDesiredStatusRun = "run" // Allocation should run`, `AllocDesiredStatusStop = "stop" // Allocation should stop`, `AllocDesiredStatusEvict = "evict" // Allocation should stop, and was evicted`; `AllocClientStatus` = `pending`, `running`, `complete`, `failed`, `lost`, `unknown`. The `Allocation` struct carries `DesiredStatus`, `DesiredDescription`, `ClientStatus`, `ClientDescription`, `DesiredTransition`, `TaskStates`. The server writes the desired side; the client writes the client side. Source: [nomad api/allocations.go](https://raw.githubusercontent.com/hashicorp/nomad/main/api/allocations.go), accessed 2026-12-17. Confidence: High.

**F-N2. Client status is derived from task states and has no killing branch.** In `client/allocrunner/alloc_runner.go`, `getClientStatus` returns, in order, `failed` ("Failed tasks"), `running` ("Tasks are running"), `pending` ("No tasks have started"), `complete` ("All tasks have completed"); it reads only task states pending/running/dead and never `DesiredStatus`. While a stop is in progress the alloc therefore reports `running`. A stop is detected in `handleAllocUpdate` as `stopping := !ar.Alloc().TerminalStatus() && update.TerminalStatus()`, followed by `ar.killTasks()` (leader first, then non-sidecar tasks concurrently, then sidecars); each kill records a `TaskKilling` task event. Source: [nomad client/allocrunner/alloc_runner.go](https://raw.githubusercontent.com/hashicorp/nomad/main/client/allocrunner/alloc_runner.go), accessed 2026-12-17. Confidence: High on the derivation; Medium on exact line locations (the fetch summarizer did not return line numbers).

**F-N3. "Being stopped" is visible at task granularity as events, not as an alloc state.** `nomad/structs/structs.go`: `TaskStatePending="pending"`, `TaskStateRunning="running"`, `TaskStateDead="dead"` ("Terminal state of task"); events `TaskKilling = "Killing"` ("a kill signal has been sent to the task"), `TaskKilled = "Killed"` ("a user has killed the task"), `TaskTerminated = "Terminated"` ("the task was started and exited"). Source: [nomad nomad/structs/structs.go](https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/structs.go) (offset 200000), accessed 2026-12-17. Confidence: High. The observable "stopping" is an append-only event, the same shape ADR-0078 argues for occurrences.

**F-N4. The server-side safety use keys on terminality, not on an intermediate state.** `AllocsFit` skips allocations only when `alloc.ClientTerminalStatus()` ("Do not consider the resource impact of terminal allocations"); a desired-stop alloc whose client has not yet reported terminal still counts against the node. Source: [nomad nomad/structs/funcs.go](https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/funcs.go), accessed 2026-12-17. Confidence: High on the quoted loop; the definition of `ClientTerminalStatus` could not be fetched (see Knowledge Gaps). This is the same rule as Overdrive's capacity accounting under (a).

**F-N5. Stop timing knobs are on the task.** `kill_timeout`: "Nomad first sends a kill_signal. If the task does not exit before the configured timeout, SIGKILL is sent", capped by the agent's `max_kill_timeout` (default 30 s). `shutdown_delay`: the wait "between removing its service registrations from Consul or Nomad, and sending it a shutdown signal". Source: [Nomad job spec task](https://developer.hashicorp.com/nomad/docs/job-specification/task), accessed 2026-12-17. Confidence: High. Service deregistration is an ordered step inside the stop, not a separate allocation state.

### Kubernetes

**F-K1. "Terminating" is not a phase.** Phases are `Pending`, `Running`, `Succeeded`, `Failed`, `Unknown`; a `Terminating` value "may appear in the `Status` field of some kubectl commands" while a pod is being deleted and is a display field, not the phase. The page also says the phase "is not intended to be a comprehensive state machine". Source: [Pod Lifecycle](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/), accessed 2026-12-17. Confidence: High.

**F-K2. Intent-side: the API server records the deletion decision; the kubelet then executes.** "The Pod in the API server is updated with the time beyond which the Pod is considered 'dead' along with the grace period... `kubectl describe` shows `Terminating`... as soon as the kubelet sees that a Pod has been marked as terminating, the kubelet begins the local Pod shutdown process": `preStop` hook (default `terminationGracePeriodSeconds` 30 s, one-off 2 s extension), then TERM to process 1, then KILL at grace expiry, then the Pod is deleted from the API server. If the kubelet restarts mid-termination, "the cluster retries from the start including the full original grace period". Source: [Termination of Pods](https://kubernetes.io/docs/concepts/workloads/pods/pod-termination/), accessed 2026-12-17. Confidence: High.

**F-K3. The only observed-side change is a terminal phase written after the containers ended.** "Since Kubernetes 1.27, the kubelet transitions deleted Pods to a terminal phase (`Failed` or `Succeeded` depending on the exit statuses of the pod containers) before their deletion from the API server" (static pods and force-deleted pods without a finalizer excepted). Container state moves `Running -> Terminated` per container; `preStop` runs "before the container enters the `Terminated` state". Source: [Pod Lifecycle](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/). Confidence: High.

**F-K4. The one routing safety use hangs off the intent-side signal.** EndpointSlice `terminating`: "For endpoints backed by a Pod, this condition is set when the Pod is first deleted (that is, when it receives a deletion timestamp, but most likely before the Pod's containers exit)." Proxies ignore terminating endpoints unless all are terminating and some are `serving`; `ready` = `serving && !terminating`. The control plane, not the kubelet, evaluates removal "at the same time as the kubelet is starting graceful shutdown". Source: [EndpointSlices](https://kubernetes.io/docs/concepts/services-networking/endpoint-slices/), accessed 2026-12-17. Confidence: High.

### Amazon ECS (vendor documentation, labelled)

**F-E1. ECS exposes an observed transitional state because real work sits in it.** `lastStatus` vs `desiredStatus` are tracked separately. States: `PROVISIONING`, `PENDING`, `ACTIVATING`, `RUNNING`, `DEACTIVATING` ("additional steps before the task is stopped. For example... target group deregistration occurs during this state"), `STOPPING` ("waiting on the container agent... sends the stop signal... then `SIGKILL` after `StopTimeout`"), `DEPROVISIONING` ("additional steps after the task has stopped... the ENI needs to be detached and deleted"), `STOPPED`, `DELETED` (transition, shown only in `describe-tasks`). Source: [ECS task lifecycle](https://docs.aws.amazon.com/AmazonECS/latest/developerguide/task-lifecycle-explanation.html), accessed 2026-12-17. Confidence: High that these states exist; the docs do not say which component writes each (the agent vs the ECS control plane), which is a gap. Each intermediate state is a stage of the stop, with a defined action in it.

### Fly Machines (vendor documentation, labelled)

**F-F1. Fly exposes `stopping` and `destroying` as transient states.** `stopping`: "Transitioning from started to stopped", leads to `stopped`, flagged stuck beyond 5 minutes (depends on `kill_timeout`); `destroying`: "User asked for the Machine to be completely removed", leads to `destroyed` (stuck over 5 minutes); `stopped`: "Exited, either on its own or explicitly stopped". Source: [Fly Machine states](https://docs.fly.io/machines/machine-states) (redirected from fly.io/docs), accessed 2026-12-17. Confidence: High on the table; the docs do not say whether any control-plane decision (placement, billing, routing) reads `stopping` rather than treating it as display. Note that Fly's `destroying` is recorded at request time, i.e. closer to an intent marker than an observed state.

## Comparison Table

| Platform | Intent-side "stop decided" | Observed intermediate state while stop runs | Who writes it | Observed state at stop completion | Used for a safety decision? |
|---|---|---|---|---|---|
| Nomad | `DesiredStatus=stop/evict` (server) | None at alloc level; `ClientStatus` stays `running`; task event `Killing` | client (events, task state) | `complete`/`failed` from task states | Resource accounting keys on client-terminal; non-terminal still counts |
| Kubernetes | `deletionTimestamp` + grace (apiserver) | None in phase (`Running`); `Terminating` is display; container state `Running` until exit | kubelet (phase/containers) | terminal phase (1.27+) then object deleted | Yes, but off the intent signal: EndpointSlice `terminating` set at `deletionTimestamp` |
| ECS | `desiredStatus=STOPPED` | `DEACTIVATING`, `STOPPING`, `DEPROVISIONING` | not stated in docs | `STOPPED` | Not documented; states mark real steps (LB deregister, ENI detach) |
| Fly Machines | request recorded (`destroying` at request) | `stopping`, `destroying`, "stuck" after 5 min | not stated | `stopped`/`destroyed` | Not documented |
| Overdrive today | head phase `Deleting` / stop sentinel (`stopF`) | None: row `Running` during `driver.stop` | shim + exit observer | `Terminated` | Capacity counts `Running` only; replacement waits on terminal row |
| Overdrive (c) | same | `Draining` row before stop | shim (new) | `Terminated` | `Draining` stops reserving capacity unless `scheduler.rs` changes |

Pattern: 2 of 4 platforms (Nomad, Kubernetes) keep the observed state at `running` and show the stop through the intent field; 2 of 4 (ECS, Fly) show an observed transitional state. The two that do carry real per-stage work (ECS) or a timeout monitor (Fly "stuck"). The safety-relevant signal (Kubernetes routing) is read from intent.

## Recommendation

**Choose (a): keep production as is; collapse `WlEnd` + `WorkerEnd` in the Quint model into one step. Do not add `Draining` writes.** Add (d) later only if the user wants "stopping" visible to operators.

Reasoning tied to reachable failures and observability:

1. **No reachable failure is prevented by (c).** The two failures a pre-stop `Draining` row could address are a crash mid-stop and a second actor starting a replacement during the stop. A crash mid-stop leaves the row `Running` under (a); boot reclamation ends it as it ends any crashed allocation (F-O6). A replacement during the stop is already blocked because replacement requires a terminal predecessor (ADR-0109) and `Running` is not terminal. The exit observer's `Terminated` write during the stop is not a crash because `intentional_stop` is set before the signal (F-O4), so the restart budget is unaffected under both options.
2. **(c) adds mechanism with a real cost** (design.md "Correct, and no more than correct"): a new producer, a third writer in the shim/observer LWW contention that needs its own check-and-act (write `Draining` only if the row is still `Running`; skip if the observer's `Terminated` already won), a changed capacity story (`scheduler.rs:144` would release capacity at `Draining` while the VMM still runs, so either the scheduler changes or the VM is under-counted for up to the grace period), a ADR-0109 liveness obligation that currently has no owner ("existing ending owner... eventually publishing"), and Quint/driver conformance rework. `CrashFacts::advance` is unaffected (F-O3), so that cost is nil.
3. **Platform evidence does not require it.** Nomad and Kubernetes, the two systems closest to Overdrive's reconciler model, show a stopping workload through intent (desired=stop, `deletionTimestamp`) while the observed state remains running (F-N1, F-N2, F-K1-K3). ECS's intermediate states mark distinct actions that Overdrive's stop does not have as separately observable steps; Fly's `stopping` gives a "stuck" signal that Overdrive gets from the bounded stop (F-O5).
4. **Operator view during a stop.** Under (a) `overdrive workload describe` shows `Running` for up to roughly the 10 s grace plus cleanup (F-O5). Under (c) it would show `Draining` for the same window, and for no longer if the control plane crashed (the row would stay `Draining` until reclamation). The extra information is the same fact that the stop sentinel or `Deleting` head already records, so (d) provides it without a persisted state.

**What each option costs**
- **(a):** the model loses the `Draining` step. This is correct only if the collapse does not hide a reachable state. The model abstracts the stop as atomic, but production has a window where the VMM is dead and the row is still `Running` (the claim lingers; the shim writes `Terminated` after cleanup). I recommend the modeler check that the model already reaches "row `Running`, VMM dead, crash" (via the lane-supersession path, where the VMM is killed and the claim lingers) or add that single state as a named crash point rather than keep `Draining`. This is an interpretation (Medium); the model was not run.
- **(c):** as listed in point 2, plus a write on every stop before the VMM is touched (one extra observation-store write per stop, off the hot path).
- **(d), the third option:** read-time projection from intent (stop sentinel, or head phase `Deleting`) plus a `Running` row, following ADR-0336. Costs one derived renderer field and a shared pure predicate so the display cannot disagree with the planner; no row, no wake, no View field, no model change. Tracking: any limitation (no start time of the stop, no history) would need an issue and user approval per CLAUDE.md; I have not created one. This is a proposal, and the user decides whether to add it.

Confidence in the recommendation: Medium-High. The platform pattern and the Overdrive reader inventory are well sourced; the model-collapse safety rests on the check named above.

## Knowledge Gaps

### Gap 1: Nomad `Allocation.TerminalStatus` / `ClientTerminalStatus` definitions
**Issue**: the exact definitions (whether `DesiredStatus=stop` alone is "server terminal") sit past the 300,000-character fetch limit of `structs.go`. **Attempted**: raw `structs.go` (three offsets), pkg.go.dev (documentation withheld for licence reasons), web search (returned only forks). **Recommendation**: read `Allocation.ServerTerminalStatus`/`ClientTerminalStatus` in a local clone of hashicorp/nomad. Impact: F-N4 rests on the `AllocsFit` loop alone.

### Gap 2: Who writes ECS/Fly transitional states and whether any control decision reads them
**Issue**: both vendor docs describe states, not writers or consumers. **Attempted**: ECS lifecycle page, Fly machine-states page. **Recommendation**: treat as display for the comparison; do not rely on it.

### Gap 3: Does boot reclamation select `Draining` rows?
**Issue**: only the write-time terminal guard and the executor were read; the selection predicate (`reclaimable_allocations`, `workload_lifecycle.rs:449`) was not. **Recommendation**: confirm before any option that creates `Draining` rows.

### Gap 4: Nomad/Kubernetes line-exact citations
**Issue**: external source was fetched through a summarizing fetcher; line numbers were not returned. **Recommendation**: pin to a release tag and line numbers if this goes into an ADR.

### Gap 5: Firecracker/Cloud-Hypervisor platforms
**Issue**: not surveyed (optional in the brief); the Fly Machines page is the only microVM-platform evidence.

## Conflicting Information

### Conflict 1: the meaning of `Draining` inside Overdrive
**Position A**: "the transient state a node reports while migrating an allocation away" — `observation_store.rs:200-202`.
**Position B**: "an ending operation whose ownership handoff is incomplete" — ADR-0109 `:13-14`; `plan_teardown` treats it as "being torn down by the worker" (`workload_lifecycle.rs:930`).
**Assessment**: ADR-0109 and the reconciler are the operative readers; the enum doc is older. A producer written for (c) would have to pick one meaning, and the two imply different replacement behaviour.

## Source Analysis

| Source | Domain | Reputation | Type | Access Date | Cross-verified |
|---|---|---|---|---|---|
| Nomad api/allocations.go | github.com (raw) | Medium-High | upstream source | 2026-12-17 | Y (structural, with client code) |
| Nomad client/allocrunner/alloc_runner.go | github.com (raw) | Medium-High | upstream source | 2026-12-17 | N |
| Nomad nomad/structs/structs.go | github.com (raw) | Medium-High | upstream source | 2026-12-17 | Y (api package) |
| Nomad nomad/structs/funcs.go | github.com (raw) | Medium-High | upstream source | 2026-12-17 | N |
| Nomad job spec: task | developer.hashicorp.com | High | official docs | 2026-12-17 | N |
| K8s Pod Lifecycle | kubernetes.io | High | official docs | 2026-12-17 | Y (pod-termination) |
| K8s Termination of Pods | kubernetes.io | High | official docs | 2026-12-17 | Y |
| K8s EndpointSlices | kubernetes.io | High | official docs | 2026-12-17 | Y (pod-termination step 3) |
| ECS task lifecycle | docs.aws.amazon.com | High | vendor docs (labelled) | 2026-12-17 | N |
| Fly Machine states | fly.io / docs.fly.io | High (trusted list) | vendor docs (labelled) | 2026-12-17 | N |
| Overdrive code, ADR-0109, ADR-0336, feature-delta, Quint spec | in-repo | n/a | primary | 2026-12-17 | Y (code vs ADR vs model) |

Reputation: High: 6 (60%) | Medium-high: 4 (40%) external. Avg about 0.92.

## Recommendations for Further Research
1. Read `Allocation.TerminalStatus`/`ClientTerminalStatus` from a local Nomad clone to close Gap 1.
2. Run the Quint collapse against the existing runs and confirm the "VMM dead, row Running, crash" state is reachable (or add it as one named crash point).
3. Confirm `reclaimable_allocations` row selection (Gap 3) before any design that creates `Draining` rows.

## Full Citations
[1] HashiCorp. "api/allocations.go". github.com/hashicorp/nomad (main). https://raw.githubusercontent.com/hashicorp/nomad/main/api/allocations.go. Accessed 2026-12-17.
[2] HashiCorp. "client/allocrunner/alloc_runner.go". https://raw.githubusercontent.com/hashicorp/nomad/main/client/allocrunner/alloc_runner.go. Accessed 2026-12-17.
[3] HashiCorp. "nomad/structs/structs.go". https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/structs.go. Accessed 2026-12-17.
[4] HashiCorp. "nomad/structs/funcs.go". https://raw.githubusercontent.com/hashicorp/nomad/main/nomad/structs/funcs.go. Accessed 2026-12-17.
[5] HashiCorp. "task block". https://developer.hashicorp.com/nomad/docs/job-specification/task. Accessed 2026-12-17.
[6] Kubernetes. "Pod Lifecycle". https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/. Accessed 2026-12-17.
[7] Kubernetes. "Termination of Pods". https://kubernetes.io/docs/concepts/workloads/pods/pod-termination/. Accessed 2026-12-17.
[8] Kubernetes. "EndpointSlices". https://kubernetes.io/docs/concepts/services-networking/endpoint-slices/. Accessed 2026-12-17.
[9] AWS. "Amazon ECS task lifecycle". https://docs.aws.amazon.com/AmazonECS/latest/developerguide/task-lifecycle-explanation.html. Accessed 2026-12-17.
[10] Fly.io. "Machine states". https://docs.fly.io/machines/machine-states. Accessed 2026-12-17.

## Research Metadata
Duration: about 25 tool turns | Examined: 10 external pages, about 20 in-repo files/ranges | Cited: 10 external | Cross-refs: 4 | Confidence: High 60%, Medium 40% | Tool limits: raw `structs.go` capped near 300k chars; pkg.go.dev docs withheld | Output: docs/research/orchestration/allocation-stopping-state-comprehensive-research.md
