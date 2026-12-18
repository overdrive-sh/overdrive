//! Acceptance test entrypoint for `overdrive-store-local`.
//!
//! Each scenario from `docs/feature/phase-1-foundation/distill/test-scenarios.md`
//! is translated to a Rust integration-test module under
//! `tests/acceptance/*.rs` per ADR-0005. This entrypoint wires those
//! modules into Cargo's single integration-test binary.

// `expect` / `expect_err` are the standard idiom in test code — a panic
// with a message is exactly what you want when a precondition fails.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

use overdrive_testing_macros::overdrive_test_default;

overdrive_test_default!(host_pure);

mod acceptance {
    //! Phase-1-foundation — US-03 `LocalIntentStore` acceptance scenarios.
    //!
    //! Per ADR-0020 (drop `commit_index` from Phase 1) the
    //! `commit_index_monotonic` and `per_entry_commit_index` modules
    //! were deleted in step 01-04 of `redesign-drop-commit-index` —
    //! the counter they asserted no longer exists.
    mod local_store_basic_ops;
    mod local_store_error_paths;
    // pending-owner-api: `LocalIntentStore::open_in_memory` (feature-delta § "In-memory stores for
    // scenarios"). The body is authored against the pinned signature and cannot compile until it
    // lands; the step that lands it removes this gate.
    #[cfg(any())]
    mod local_store_in_memory;
    mod phantom_writes;
    mod put_if_absent;
    mod snapshot_roundtrip;

    // backend-instance-replacement step 01-01 — `TxnOp::IncrementU64`
    // atomic-monotonic bump-and-clear store primitive (ADR-0073 § item 4).
    mod txn_increment_u64;

    // workload-deletion — `TxnOp::Require`, the conditional-transaction guard
    // of every lifecycle transition (DD-2; ADR-0382).
    mod txn_require;

    // Phase-1-control-plane-core — step 03-06 `LocalObservationStore`.
    mod local_observation_store;

    // service-vip-allocator Phase 5 (Phase-5 aggregate mutation gate,
    // May 2026) — `IntentStore::scan_prefix` contract on `LocalIntentStore`,
    // plus the `open()`-time recovery-walk filter that skips
    // workload suffix-keys (`/stop`, `/kind`) while pre-decoding
    // aggregate envelope keys. Kills the three surviving mutants on
    // `redb_backend.rs:149` (`||` → `&&`), `:397` (`Ok(vec![])`), and
    // `:409` (`delete !`) — all introduced by this feature's
    // PersistentServiceVipAllocator + WorkloadIntent migration work.
    mod scan_prefix_contract;

    // reconcilers-own-hydration — regression lock for the ADR-0073
    // `workloads/<id>/generation` boot-refusal bug: `open()`'s
    // boot-validation walk must skip the `/generation` sub-key via the
    // shared `IntentKey::is_canonical_workload_record` predicate.
    mod reopen_after_generation_bump;

    // netns-density-295 R5-PROBE-MERGE — the probe-result row merges on its
    // run sequence identically in LocalObservationStore and the sim store.
    mod probe_result_merge;

    // SVID issuance failure occurrence (R-46): the workload failure record.
    mod workload_svid_issue_status;

    // node-local-persistent-volume (GH #348): `TransitionReason::VmVolumeUnavailable`
    // crosses the observation-store envelope.
    mod volume_unavailable_row_roundtrip;
}
