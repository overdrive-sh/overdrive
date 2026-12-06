# ADR-0385: `WorkloadLifecycle` drives teardown from observed state and completes last

## Status

Accepted (2026-12-06, user approval of DD-5). DESIGN of `workload-deletion`, GH #211. Closes DISCUSS OQ1 and OQ8.

## Context

A Deleting workload needs, in order of prerequisite: its allocations ended, its service purged from the dataplane, its addresses released, its volume erased (on request), then the head moved to `Deleted`. `WorkloadLifecycle` owns allocation ending (ADR-0087, single restart authority) and holds the lane for the workload's target: `LaneTable` is keyed by `TargetResource` only (`reconciler_runtime.rs:175-196`), so one launch dispatch finishes before the next hydration of that target. The GC branch ends `Running` rows only; `Pending` rows end through lane supersession (ADR-0334) or boot reclamation (`LaunchLostWithControlPlane`); `Draining` rows end through the worker.

## Decision

`WorkloadLifecycle` gains a Deleting branch. For a head in `Deleting`, `hydrate_desired` yields no job (nothing is placed or restarted), and a pure planner decides each stage from observed state every tick (stage table in the feature-delta): stop `Running` rows; wait for `Pending`/`Draining`; wait for the service purge that `ServiceLifecycle` and `ServiceMapHydrator` perform through their existing stop path; emit the address releases and the volume reclaim; emit `CompleteWorkloadDeletion` when every applicable stage is satisfied. No View field records that a stage is done; the View keeps only pacing inputs (attempts, last attempt time), and `next_evaluation_at` returns the retry deadline because the purge, allocators and pool are host-backed. The delete handler calls `supersede_workload_lane` so an in-flight launch abandons at its next step boundary. `CompleteWorkloadDeletion` is the only writer of the `Deleted` head.

## Alternatives considered

- **A new `workload-deletion` reconciler.** Rejected: on target `workload/<id>` its tick replaces WL's lane token and breaks supersession; on another target namespace it needs a new canonical prefix, reads WL's rows, and splits the answer to "is the workload gone" across two owners. The lane exclusivity WL already provides is what makes E3 hold without a second mechanism.
- **Have the handler run teardown synchronously.** Rejected: not restart-safe, and the node has no operator to resume it.
- **Stop `Pending` rows from the reconciler.** Rejected: a `Pending` row has no driver runtime to stop; cooperative supersession and boot reclamation are the existing, tested endings.

## Consequences

WL grows a branch and a pure `plan_teardown`; WL's `managed_targets` keeps `Deleting` heads and drops `Deleted` ones from the rows-derived half. `service_vip_release_emission` and `released_for_deletion` leave WL (ADR-0386). Reliance on boot reclamation preceding the first tick is an explicit assumption (A4), modelled and covered by a sim ordering test.

Links: ADR-0084, ADR-0086, ADR-0087, ADR-0334, ADR-0381; `.claude/rules/reconcilers.md`.
