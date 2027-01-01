//! Acceptance test entrypoint for `overdrive-reconcilers`.
//!
//! Wires the per-scenario modules under `tests/acceptance/*.rs` into Cargo's
//! single integration-test binary (ADR-0005 layout).

// `expect` / `expect_err` are the standard idiom in test code — a panic with a
// message is exactly what you want when a precondition fails.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

use overdrive_testing_macros::overdrive_test_default;

overdrive_test_default!(host_pure);

mod acceptance {
    //! Step 02-02 (S2 of ADR-0086) — crate-extraction gate.
    mod crate_extraction_import_rewrite_compiles;
    // service-kind-vm-workloads (GH #257) — proves that VM-originated probe
    // rows retain the existing ServiceLifecycle/WorkloadLifecycle ownership
    // split. RED scaffolds only; the reconcilers are reused unchanged.
    mod service_kind_vm_workloads;

    // vm-recreation-allocation-id-reuse corrective re-DISTILL (GH #284 /
    // ADR-0105/0108/0109) — driver-neutral WorkloadLifecycle acceptance
    // properties for predecessor→fresh-successor RestartAllocation,
    // accepted-row current selection, candidate-keyed retry memory, durable
    // issued-ID reservations, terminal handoff, and checked exhaustion.
    // Complete bodies carry reasoned markers owned by the future re-DELIVER
    // roadmap; the rejected VM/Exec action split is not retained.
    mod vm_recreation_allocation_identity;

    // netns-density-295 R5-PROBE-COUNT — ServiceLifecycle counts probe runs
    // from the row's same_status_runs and acts once per crossed run.
    mod probe_run_count;

    // service-allocation-readiness-and-ending D8 item 1 / R2-2 (S-38) — CBOR evolution of the
    // startup-stop retry memory and the removed `stable_announced` key.
    mod startup_last_acted_run_evolution;

    // service-allocation-readiness-and-ending D10 item 5 (S-34) — the startup deadline
    // derivation extracted from `spec_facts_for_service`.
    mod startup_deadline;

    // ADR-0276 O4 — `ServiceAllocPhase::from_row` totality over
    // `AllocState x Option<Ipv4Addr>`; `NotRunningState` excludes Running.
    mod service_alloc_phase_totality;

    // node-local-persistent-volume (GH #348, ADR-0310) — the intent → `VolumePayload`
    // projection at the three `WorkloadLifecycle` sites.
    mod generation_replacement_pending;
    mod launch_abandoned_count;
    mod restart_generation_reconcile;
    mod start_blocked_only_by_capacity;
    // terminal-alloc-retirement (GH #320): the decisions do not depend on the rows retirement
    // removes, and the next View names only held rows or this tick's issue.
    mod terminal_alloc_retirement_decisions;
    mod workload_lifecycle_ordinal_exhaustion;
    mod workload_lifecycle_ordinal_rule;
    mod workload_volume_projection;
    // restart-history-across-replacement (D16, ADR-0442) — the planner over an allocation no surface names.
    mod vm_reclamation_lost_execution_plan;
    // restart-history-across-replacement (D8, D12; ADR-0433, ADR-0438; Gates G-2, G-3, G-4) — the
    // outstanding launch and the pacing of the cleanup and probe-kill re-emissions.
    mod cleanup_pacing;
    mod outstanding_launch_planning;
    mod probe_kill_pacing;
}
