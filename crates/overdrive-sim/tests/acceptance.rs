//! Acceptance test entrypoint for `overdrive-sim`.
//!
//! Each scenario from `docs/feature/phase-1-foundation/distill/test-scenarios.md`
//! is translated to a Rust integration-test module under
//! `tests/acceptance/*.rs` per ADR-0005. This entrypoint wires those
//! modules into Cargo's single integration-test binary.

// `expect` / `expect_err` are the standard idiom in test code.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

mod acceptance {
    //! Phase-1-foundation acceptance scenarios.

    #[allow(dead_code)]
    pub mod serve_ports {
        use std::collections::BTreeMap;
        use std::net::Ipv4Addr;
        use std::sync::Arc;

        use overdrive_control_plane::guest_network::GuestAddressPool;
        use overdrive_core::guest_network::{GuestNetworkExecGate, GuestNetworkExecWiring};
        use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
        use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
        use overdrive_sim::adapters::clock::SimClock;
        use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
        use overdrive_sim::adapters::mtls_enforcement::SimMtlsEnforcement;
        use overdrive_sim::adapters::{SimIdentityRead, SimMtlsIntercept, SimMtlsResolve};
        use overdrive_worker::mtls_intercept_port::MtlsIntercept;
        use overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker;

        pub fn worker() -> Arc<MtlsInterceptWorker> {
            let enforcement: Arc<dyn MtlsEnforcement> = Arc::new(SimMtlsEnforcement::new(
                Arc::new(SimIdentityRead::new(BTreeMap::new(), None)),
                MtlsLimits::default(),
                Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
            ));
            let resolve: Arc<dyn MtlsResolve> =
                Arc::new(SimMtlsResolve::new(BTreeMap::new(), MtlsResolution::NonMesh));
            let intercept: Arc<dyn MtlsIntercept> = Arc::new(SimMtlsIntercept::new());
            Arc::new(MtlsInterceptWorker::new(
                enforcement,
                resolve,
                Arc::new(SimClock::new()),
                intercept,
            ))
        }

        pub fn owner() -> Arc<SimSharedGuestNetworkOwner> {
            Arc::new(SimSharedGuestNetworkOwner::default())
        }

        pub fn exec_gate() -> Arc<GuestNetworkExecGate> {
            GuestNetworkExecWiring::new(Arc::new(SimClock::new())).gate()
        }

        pub fn pool() -> Arc<GuestAddressPool> {
            Arc::new(GuestAddressPool::new(
                "100.95.0.0/16".parse().expect("static guest prefix"),
                Ipv4Addr::new(100, 95, 0, 1),
                Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0x295)),
            ))
        }
    }

    // US-04 — ObservationStore trait + SimObservationStore.
    mod sim_observation_gossip;
    mod sim_observation_gossip_mechanics;
    mod sim_observation_lww_converges;
    mod sim_observation_row_readers;
    mod sim_observation_single_peer;
    // transparent-mtls-enrollment 01-03 (F-D) — the REAL broadcast-overflow →
    // `SubscriptionEvent::Lagged` mapping in `SimObservationStore::
    // subscribe_all_events`, the production trigger the resolve-adapter's
    // synthetic doubles bypass.
    mod sim_observation_lagged_overflow;
    // Diagnostics for the silent-LWW-drop defect
    // (`docs/analysis/root-cause-analysis-cross-restart-lww-counter-regression.md`
    // § 2.3 / § 8.2 fix 1): `observation.lww.rejected` fires on a losing
    // write and stays quiet on an accepted one.
    mod sim_observation_lww_reject_logging;

    // Step 01-01 — LWW conformance harness invocation. RED scaffold;
    // GREEN counterpart is step 01-02 (lands the harness in
    // `overdrive-core::testing::observation_store`).
    mod lww_conformance;

    // fix-issuance-ordinal-toctou Step 01-01 — issuance-ordinal
    // allocation conformance against `SimObservationStore` (ADR-0063 D6
    // rev 8). Drives `next_issuance_ordinal` through the DST-equivalence
    // sequence: monotonic-and-unique under concurrency + independent of
    // the audit table.
    mod issuance_ordinal_conformance;

    // US-06 §6.1 — Sim adapters for every nondeterminism port.
    mod sim_adapters_deterministic;

    // fix-terminated-slot-accumulation Step 01-01 — RED scaffold:
    // SimDriver allocations map cardinality must return to zero after
    // start+stop cycles. Mirror of the host-side regression in
    // `crates/overdrive-worker/tests/integration/exec_driver/
    // live_map_bounded.rs`.
    mod sim_driver_live_map_bounded;

    // dst-seed-exploration DISTILL — seeded timeline exploration: the catalogue after the static
    // checks move, seed streams and the schedule file, replay and determinism, the corpus guard,
    // the sim fault hooks, `SimClock` epoch, and the build contract. RED scaffolds are
    // `#[should_panic(expected = ..)]`; see
    // `docs/feature/dst-seed-exploration/distill/test-scenarios.md`.
    mod dst_catalogue;
    mod dst_corpus;
    mod dst_replay;
    mod dst_schedule;
    mod dst_sensitivity;
    // pending-owner-api: `Harness::run_twinned`, `TwinnedReport`, `TwinMismatch` (feature-delta
    // § "Twin comparison surface"). The body is authored against the pinned signatures and cannot
    // compile until they land; the step that lands them removes this gate.
    mod dst_sim_clock;
    mod dst_sim_hooks;
    mod dst_support;
    #[cfg(any())]
    mod dst_twin;
    mod dst_workflow_terminal;
    mod workflow_fault_support;

    // guest-stack-transparent-mtls-intercept BTR-1 — fixed-seed catalogue pin
    // for the registered Stop/exit-observer contention invariant.
    mod terminal_contention;
    // service-kind-vm-workloads S-SVM-17 — seeded terminal-authority
    // invariant. It observes only that terminal state wins and a dead backend
    // never becomes eligible again; it does not prescribe ProbeRunner drain,
    // join, tombstone, or late-write suppression machinery.
    mod service_kind_vm_terminal_invariant;

    // Step 02-02 — `ReconcilerIsPure` holds for `WorkloadLifecycle` (scenario 3.2).
    mod reconciler_is_pure_with_workload_lifecycle;

    // reconciler-memory-redb Step 01-03 — `SimViewStore` is a lossless
    // CBOR-byte cache for arbitrary `View` values (ADR-0035 §2 /
    // wave-decisions §D6 `ViewStoreRoundtripIsLossless`).
    mod sim_view_store;

    // built-in-ca (GH #28) — DISTILL RED scaffolds for `SimCa` DST
    // determinism (ADR-0063 D1/D7, KPI K5): fixture P-256 keys +
    // SeededEntropy serials -> bit-identical issuance from a seed. Layer 2,
    // example-only per Mandate 9 (DST determinism is same-seed-same-bytes).
    mod sim_ca_deterministic;
    // workflow-primitive DISTILL (GH #39, J-PLAT-005) — the DST-invariant
    // home for the durable-workflow scenarios per
    // `docs/feature/workflow-primitive/distill/test-scenarios.md`. All
    // `#[should_panic(expected = "RED scaffold")]`; the engine,
    // `SimJournalStore`, and the graduated `ReplayEquivalenceProvision
    // Record` / `WorkflowJournalWriteOrdering` / `WorkflowExactlyOnce
    // EffectOnResume` invariants (ADR-0064 §6) land in DELIVER slices
    // 01–03.  Slice 01:
    mod journal_records_inputs_not_derived; // S-WP-01-05
    mod replay_equivalence_provision_record_invariant; // S-WP-01-09 (K4)
    mod workflow_committed_step_survives_crash; // S-WP-01-07
    mod workflow_crash_resume_exactly_once; // S-WP-01-06 WALKING SKELETON
    mod workflow_journal_write_ordering; // S-WP-01-10
    // Slice 02 (ctx.sleep):
    mod replay_equivalence_holds_across_sleep; // S-WP-02-04
    mod workflow_sleep_crash_pre_sleep_step_not_repeated; // S-WP-02-01
    mod workflow_sleep_records_deadline_not_remaining; // S-WP-02-03
    mod workflow_sleep_resumes_to_original_deadline; // S-WP-02-02
    // Slice 03 (signals + emit):
    mod replay_equivalence_holds_across_signal_and_emit; // S-WP-03-05
    mod workflow_emit_action_at_least_once_on_failed_record; // emit_action at-least-once (live-path)
    mod workflow_emit_action_not_re_emitted_after_crash; // S-WP-03-04
    mod workflow_signal_already_seen_not_rewaited; // S-WP-03-02
    mod workflow_signal_wait_reblocks_after_crash; // S-WP-03-01

    // workload-identity-manager (GH #35) — DISTILL RED scaffolds for
    // `SimIdentityRead` equivalence and the running-set identity DST
    // invariant. DELIVER replaces the pending bodies once the sim double and
    // invariant are introduced.
    mod identity_read_equivalence;

    // transparent-mtls-host-socket (GH #26) step 02-02 — the structural guard
    // for the `MtlsEnforcement` contract. Drives `SimMtlsEnforcement` through the
    // 4-method contract sequence for BOTH directions and asserts the
    // Established-vs-fail-closed OUTCOME (ADR-0069 F3). The host-arm equivalence
    // evidence is the real-kernel Tier-3 `mtls_agent_handshake` /
    // `mtls_composed_walking_skeleton` (the host adapter's `enforce` is a kernel
    // I/O boundary, ungated-in-sim by design).
    mod mtls_enforcement_equivalence;

    // reconcilers-own-hydration step 02-03 (ADR-0086 S2-gate) — the S-ROH-B-02
    // baseline: the pre-move seeded reconcile trajectory (emitted Actions + View
    // evolution + observation rows) under a FIXED seed, captured from the
    // still-present hydrate path and committed as the replay-equivalence golden.
    // Also proves the trajectory is bit-reproducible under the seed. Captured
    // BEFORE the 02-04 S3 cut (hard sequencing gate).
    mod hydration_trajectory_golden;

    // reconcilers-own-hydration step 02-04 (ADR-0086 S3) — S-ROH-B-03: the
    // port-driven `AnyReconciler::hydrate_*` forwarding wraps each concrete
    // `Self::State` into the matching `AnyState` variant, on both hydration
    // sides, for all eight variants (the structural enum-dispatch bar
    // complementing the byte-equality / trajectory goldens).
    mod hydration_move_equivalence;

    // reconcilers-own-hydration review D2 — populated-host equivalence for
    // `VmReclamation::hydrate_actual` (the non-trivial observe()+supervision
    // projection the 02-03 golden pins only at EMPTY State).
    mod vm_reclamation_hydrate_actual_equivalence;

    // netns-density-295 S-ND295-53 — seeded activation ordering against the
    // EXEC gate: activation waits out a recovery or a latched quiescence and
    // never turns it into a failure (D-295-R5).
    mod netns_density_activation_order;
    // netns-density-295 S-ND295-07 (E8 seeded) — seeded interleavings of a
    // stopping allocation's element-removal failure, its retries, and
    // same-address successor starts: the address is never reassigned while
    // the predecessor's lease is held (D-295-R7, R10).
    mod netns_density_retiring_cleanup;
    // netns-density-295 EVMOD-PORT — the SimFlowForwarder arbiter of the
    // forwarder facts (pending DELIVER step 4; Tier-3 pair: overdrive-fwd).
    mod sim_flow_forwarder;
    // public-ingress-gateway S-PIG-31/32 — the two Gateway Application lifecycle
    // invariants through the DST harness (pending DELIVER
    // gateway-application-invariants).
    mod gateway_application_lifecycle;
    // public-ingress-gateway S-PIG-102/103 — seeded kernel-relay exchange and
    // drain/force-abort runs over `SimGatewayRelay` (pending DELIVER
    // kernel-relay-exchange-driver).
    mod gateway_relay_exchange;

    // node-local-persistent-volume (GH #348): the VolumeBacking port contract on the sim twin.
    mod sim_volume_backing_contract;
    // node-local-persistent-volume (GH #348, ADR-0348, ADR-0349): the stuck-VM sim hooks' contract.
    mod sim_stuck_vm_contract;
    // node-local-persistent-volume (GH #348): the three seeded volume launch invariants through
    // the DST harness (pending DELIVER: the volume launch path and `SimVolumeBacking`).
    mod volume_launch_invariants;

    // workload-spiffe-identity (ADR-0347, DR-1(b)): replacement and takeover at a memoised
    // endpoint through `SimDataplane`, and the seeded restart-replacement interleaving through
    // the real `ServiceMapHydrator`.
    mod workload_identity_replacement;
}
