//! Acceptance-test entrypoint for `overdrive-control-plane`.
//!
//! Per ADR-0005 and `.claude/rules/testing.md`, acceptance tests live
//! under `tests/acceptance/*.rs` and are wired into a single
//! Cargo integration-test binary via this entrypoint. The inline
//! `mod acceptance { ... }` block shifts the module lookup base into
//! the `acceptance/` subdirectory — an integration-test crate root
//! resolves `mod foo;` against `tests/foo.rs`, not
//! `tests/acceptance/foo.rs`, so the wrapping inline module is
//! load-bearing.
//!
//! Acceptance tests in this crate stay in the default unit lane —
//! they exercise only in-process serde round-trips and utoipa schema
//! emission, no real infrastructure.

#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]
#![allow(clippy::unwrap_used)]
#![expect(
    clippy::doc_markdown,
    reason = "acceptance scenarios retain repository-required Contract Shape metadata"
)]

mod acceptance {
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
                ipnet::Ipv4Net::new_assert(Ipv4Addr::new(100, 95, 0, 0), 16),
                Ipv4Addr::new(100, 95, 0, 1),
                Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0x295)),
            ))
        }
    }

    // SVID issuance failure occurrence: a delegating observation store whose
    // faults are scoped to one write or read and which counts reads.
    #[path = "../common/issue_fault_store.rs"]
    pub mod issue_fault_store;
    // Declares a workload as the submit handler does, for fixtures that seed
    // allocation rows below it.
    #[path = "../common/declared_workload.rs"]
    pub mod declared_workload;
    mod svid_issue_failure_occurrence;

    mod workload_lifecycle_startup_probe_hydration;

    // netns-density-295 — control-plane-owned scratch complement contract.
    mod netns_density_guest_network;
    // netns-density-295 S-ND295-65 — no optional switch gates protection, DNS,
    // or supervisor composition (source scan).
    mod crash_ending_authority;
    pub mod hooked_driver;
    mod required_serve_ports_source_scan;
    pub mod restart_authority_world;
    mod startup_gated_backend_eligibility;
    mod startup_stop_authority;
    // single-node-dataplane-wiring step 01-03 (ADR-0061 § 1) — shared
    // `lo`-named `DataplaneConfig` helper for SimDataplane-override
    // fixtures (the `job_stop_*` acceptance tests boot `run_server`).
    // `#[path]`-included (each `tests/*.rs` is its own crate root) so
    // the same SSOT source backs both the acceptance and integration
    // binaries and the `lo`/`lo` shape cannot drift. Gated behind
    // `integration-tests` — its only consumers (`job_stop_*`) are.
    #[cfg(feature = "integration-tests")]
    #[path = "../common/dataplane_lo.rs"]
    pub mod dataplane_lo;

    // GH #295 (NO-OVERRIDE-SEAMS, STORES-IN, PORTS-CONFIG, FWD-PREREQ) — the
    // driven-adapter bundles every `serve` fixture boots over: the host
    // bundle with the non-VM fixtures' simulations replaced by name.
    #[cfg(feature = "integration-tests")]
    #[path = "../common/node_adapters.rs"]
    pub mod node_adapters;

    // VM-path dispatch fixture: the action shim driven through the
    // production guest-network seam over a booted `AppState`.
    #[path = "../common/vm_dispatch.rs"]
    pub mod vm_dispatch;

    // S-CP-09 — AllocStatusRow rkyv round-trip with the new
    // `reason: Option<TransitionReason>` and `detail: Option<String>`
    // fields per ADR-0032 §3 (Amendment 2026-04-30) and §4.
    mod alloc_status_row_archive_roundtrip;

    // S-AS-01 / S-AS-07 / S-AS-08 / S-AS-09 (Slice 01 step 01-03) —
    // `AllocStatusResponse` extension, handler hydration via observation
    // rows + `WorkloadLifecycleView`, 404 on missing job. KPI-03 satisfaction.
    mod alloc_status_snapshot;

    // service-health-check-probes (US-06 / K4; EDD O02) — `GET /v1/allocs`
    // carries the probe surface: the intent-side declarations and the
    // observation-side rows the CLI joins into the `Probes:` section.
    // Pinned at the control-plane port so the handler's own contract has
    // its own killer (the operator-facing proof lives in
    // `overdrive-cli::integration::workload_describe_probes`, in a
    // package this crate's mutation run does not execute).
    mod alloc_status_probes;
    // node-local-persistent-volume (GH #348): `AllocStatusResponse.volume`.
    mod alloc_status_capacity_wait;
    mod alloc_status_volume;
    mod capacity_wait_composition;
    mod launch_lane_supersession;

    mod api_type_shapes;
    // workload-resources-human-readable (GH #372).
    mod cluster_status_lists_both_reconcilers;
    mod workload_resources_wire;

    // GH #266 (ADR-0084 §5, Piece B) — the interest-router fan-out behaviour
    // (S-266-08/09/12/14/15/16/22 + the single-cut migration scenarios
    // S-266-10/13/18/20 and the SD-6 build-side exclusion pin), driving
    // `spawn_interest_router` directly against a `SimObservationStore` in the
    // default DST lane. The walking skeleton S-266-01 (booting the real
    // `run_server_with_obs_and_driver`) lives in the integration binary.
    mod interest_router;

    // S-AS-02 (Slice 01 step 02) — `TransitionRecord.reason` is the
    // `TransitionReason` enum from `overdrive-core`. Compile-time
    // type-identity witness; the snapshot/streaming surfaces share the
    // SAME type so byte-equality is structural.
    // dial-by-name-responder step 01-04 (ADR-0072 REV-2, GH #243) — the
    // `dns_responder::frontend_addr_allocator` proptests. S-DBN-FRONTEND-01..04:
    // membership in 10.98.0.0/16 + disjointness from the two other /16s,
    // idempotency across an alloc cycle (SQ1-elimination), withhold-not-release
    // (Finding-2), and collision-free distinct assignment + reclaim. Default
    // unit lane (in-process, pure allocator — no kernel/netns/socket). RED
    // scaffolds (production `todo!()` bodies land GREEN in the same slice).
    mod dns_frontend_allocator;
    // dial-by-name-responder step 01-03 (ADR-0072 REV-2, GH #243) — the pure
    // `answer_for` projection (S-DBN-ANSWER-01..05) and the List-then-Watch
    // `NameIndex` that maps each resolvable `<workload>` to its stable frontend addr
    // F (S-DBN-ANSWER-04 + S-DBN-IDX-01..04). Default unit lane (in-process;
    // SimObservationStore + FrontendAddrAllocator — no kernel/netns/socket).
    // `answer_for` is THE primary mutation-gate target (DDN-4).
    mod dns_answer_for;
    // dial-by-name-responder step 01-05 (ADR-0072 REV-3, GH #243) — the
    // FrontendAddrAllocator WRITER seam. S-DBN-ASSIGN-01..04: assign-on-declare
    // through the `submit_workload` driving port (Service-only guard),
    // idempotent across resubmit + no-eviction-on-conflict, the empty-on-boot
    // converge-on-boot rebuild from declared-Service intent, and the
    // single-owner WRITER feeding the SAME instance the `name_index` reads.
    // Default unit lane (in-process: LocalIntentStore + Sim* + the pure
    // allocator — no kernel/netns/socket).
    /// guest-public-dns-resolution (GH #382): the forwarder contract and the owned-range
    /// list, default lane, scripted ports.
    mod dns_forwarder;
    mod dns_frontend_assigner;
    mod dns_name_index;
    mod dns_owned_ranges;
    // dial-by-name-responder step 02-00 (ADR-0072 REV-2, GH #243) — the re-keyed
    // `MtlsResolve`/`BackendIndex` proptests. S-DBN-REKEY-01..04: frontend ->
    // first-by-Ord live-backend translation, frontend-hit-zero-healthy ->
    // MeshUnreachable, the proto axis as a key field (Finding-1), and the
    // backward-compatible additive by_addr EXTEND. S-DBN-FAILCLOSED-01: the
    // three-way fail-closed-on-frontend-subnet-miss arm (the structural defense,
    // Finding-3). S-DBN-EQUIV-01: DST equivalence over the same call sequence.
    // Default unit lane (in-process; the BackendIndex/classify data structure —
    // no kernel/netns/socket; the socket is irreducibly Tier-3, DDN-4). RED
    // scaffolds (production `classify` `todo!()` on the new arms land GREEN in
    // the same step).
    mod mtls_resolve_rekey;
    // dial-by-name-responder step 01-02 (ADR-0072, GH #243) — the
    // `dns_responder::wire` codec proptests. S-DBN-WIRE-01..04: A-record
    // round-trip through hickory, NODATA-SOA / NXDOMAIN-SOA with MINIMUM=1,
    // and the deterministic-per-`Clock` SOA SERIAL. Default unit lane
    // (in-process, no real I/O) — the irreducibly-Tier-1 half of the DNS
    // surface (the socket loop is Tier-3, DDN-4). RED scaffolds.
    mod dns_wire;
    mod error_mapping_exhaustive;
    mod eval_broker_collapse;
    mod gateway_status_read_error_mapping;
    #[cfg(feature = "integration-tests")]
    mod job_stop_idempotent;
    #[cfg(feature = "integration-tests")]
    mod job_stop_intent_key;
    #[cfg(feature = "integration-tests")]
    mod job_stop_unknown;
    mod route_set_error_mapping;
    mod tunnel_refusals;
    mod tunnel_select;
    mod tunnel_supervisor;
    mod tunnel_wire;
    mod workload_lifecycle_backoff;
    // `pending_no_capacity_renders_reason` was retired in slice 01 step
    // 01-03: the legacy `AllocStatusRowBody.reason: Option<String>`
    // surface is replaced by the typed `Option<TransitionReason>` per
    // the cause-class refactor (ADR-0032 §3 Amendment 2026-04-30).
    // S-AS-06 in `alloc_status_render` covers the new contract:
    // Pending-no-capacity renders an explicit reason row, never
    // `Allocations: 0`.
    // Tests for the deleted legacy `SubmitEvent` enum were removed
    // in step 01-03e3 alongside the enum deletion per single-cut
    // discipline (`CLAUDE.md` § `feedback_single_cut_greenfield_migrations.md`):
    //   * `submit_event_serialization` — proptest round-trips of the
    //     deleted `SubmitEvent` / `TerminalReason` enums.
    //   * `streaming_channel_closed` — exercised the legacy
    //     `build_stream` channel-closed arm via `TerminalReason::
    //     StreamInterrupted`; replaced by `service_submit_dispatch_wiring::
    //     s_shcp_wire_14_broadcast_closed_synthesises_stream_interrupted`
    //     in this same step.
    //   * `transition_reason_type_identity` — compile-time witness on
    //     `TransitionRecord.reason` (still pinned by `alloc_status_snapshot`).
    mod row_body_conversions;
    // `runtime_convergence_loop.rs` consumes the `*_for_test`
    // accessors on `ReconcilerRuntime` that are gated behind
    // `#[cfg(any(test, feature = "integration-tests"))]`. The
    // accessors are visible inside the crate's own `cfg(test)` build
    // but NOT inside the integration-test binary's view of the lib
    // crate (cfg(test) does not propagate to dependencies). Gate the
    // module to match.
    #[cfg(feature = "integration-tests")]
    mod runtime_convergence_loop;
    mod runtime_registers_noop_heartbeat;
    // service-kind-vm-workloads (GH #257) — one-server-boot composition
    // ownership. RED scaffold avoids fabricating a second runner or a
    // test-only production path before DELIVER lands ADR-0090.
    mod service_kind_vm_workloads;
    mod submit_job_idempotency;
    mod trust_triple_getters;

    // backend-instance-replacement slice-01 step 01-03 — `restart_workload`
    // HTTP handler: the 404-no-mutation posture (S-BIR-HANDLER-404), the
    // one-atomic-bump+clear txn + intent retention + one enqueue
    // (S-BIR-HANDLER-TXN), and the cosmetic outcome-label classification
    // from the `/stop` check-exists read (S-BIR-HANDLER-OUTCOME-RESUMED /
    // -RESTARTED, DDD-11). Per ADR-0073 § "The six pinned signatures"
    // items 2 + 4 + 6. Default-lane: the handler is invoked directly over a
    // real `LocalIntentStore`-backed `AppState`);
    // observable outcomes are read back at the `IntentStore` boundary and
    // the runtime broker counter.
    mod restart_workload_intent_key;
    mod restart_workload_outcome;
    mod restart_workload_unknown;

    // backend-instance-replacement — read-side generation coupling. Closes
    // the untested seam between the writer (`restart_workload_intent_key`,
    // raw store) and the generation DECISION logic
    // (`runtime_convergence_loop`, hand-built state literals): drives the
    // reconciler's REAL read of `workloads/<id>/generation` through
    // `run_convergence_tick` and asserts the max `issued_generation` stamp is to the
    // bumped value — locking `generation_value` to the writer's key
    // (`IntentKey::for_workload_generation`) and the `IncrementU64` decode
    // (`TxnOp::decode_counter`). Gated behind `integration-tests` for the
    // `run_convergence_tick` + `loaded_workload_lifecycle_views_for_test`
    // visibility reason (see `runtime_convergence_loop` above).
    #[cfg(feature = "integration-tests")]
    mod generation_read_coupling;

    // wire-spec end-to-end — retained VM wire-shape and action projections.
    mod action_shim_restart_uses_spec_from_action;

    // cli-submit-vs-deploy-and-alloc-status — Slice 02 step 02-01.
    // S-CP-04 broadcast property test + S-CP-05 classifier scenarios.
    mod lifecycle_broadcast;

    // cli-submit-vs-deploy-and-alloc-status — Slice 02 step 02-03.
    // Content-negotiated submit_workload + streaming_submit_loop with
    // select! cap timer + lagged-recovery fallback.
    // Scenarios: S-CP-01, S-CP-02, S-CP-03, S-CP-06, S-CP-07,
    // S-CP-08, S-CP-10 (#[ignore]'d per wave-decisions.md).
    mod streaming_submit;

    // issue-141-persist-backoff-inputs step 02-01 — runtime
    // construction-site verification: `run_convergence_tick`
    // populates `TickContext.now_unix` from the injected `Clock`
    // (`state.clock`), exactly once per tick.
    mod tick_context_now_unix_runtime;

    // GH #160 — `service_backends` ObservationStore table wires
    // through to `hydrate_desired` for `ServiceMapHydrator`.
    mod service_backends_hydrate_desired;

    // ADR-0276 — a Service publishes each attempt's pool-assigned address
    // across a restart (composed shim -> hydrate -> backend row).
    mod service_backend_address_across_restart;

    // workload-spiffe-identity (ADR-0344, V-3): the published backend names its workload.
    mod service_backend_names_its_workload;

    // service-vip-allocator step 02-02 — TOML `[dataplane.vip_allocator]`
    // parser surface. S-VIP-15/16/17/18: section presence + delegation to
    // `VipRange::new` for the three type-level invariants + structured
    // `health.startup.refused` event on every refusal.
    mod vip_allocator_config_parsing;

    // nested-virtualization-for-vm-workloads (US-NV-0): the `[vsock]` section parser.
    mod node_vsock_section_parser;

    // service-vip-allocator step 02-03d — Service-arm submit_workload /
    // alloc_status code paths. Six S-VIP scenarios per ADR-0049
    // (amended 2026-05-15) + ADR-0050 + ADR-0051.
    mod service_vip_submit_acceptance;

    // service-vip-allocator step 03-02 — action-shim dispatch arm for
    // Action::ReleaseServiceVip. S-VIP-06 PARTIAL (dispatch layer only;
    // reconciler emission in 03-01; end-to-end S-VIP-06 + S-VIP-07 in
    // 03-03).
    mod release_service_vip_dispatch;

    // dial-by-name-responder step 02-02 review-resolution D1 — default-lane
    // PBT pinning the `FinalizeFailed` `workload_addr` forward-carry branch
    // (`Stable` keeps the prior row's per-instance addr; a genuine terminal
    // drops it to `None`). Kills the four branch mutants the Tier-3-only
    // S-DBN-WS could not reach in-lane (GH #248). Default-lane: real
    // `action_shim::dispatch` + sim adapters, no root/Lima/integration-tests.
    mod finalize_failed_forward_carries_workload_addr;

    // ADR-0078 § D6 T-C / T-G / T-H — the action shim writes the
    // crash-observability facts (`last_terminated` + `restart_count`) at
    // the real § D2 call sites: RestartAllocation snapshots + increments,
    // a driver-rejected restart forwards, FinalizeFailed does not
    // self-duplicate, StopAllocation forwards. Default-lane: real
    // `action_shim::dispatch` + sim adapters. The Tier-3 sibling driving
    // the REAL exit observer through two crash cycles (T-F) lives at
    // `tests/integration/workload_lifecycle/crash_observability_two_cycles.rs`.
    mod action_shim_crash_observability;

    // greptile PR #268 P1 — a `Running`-observation write failure must not
    // strand the started workload. The StartAllocation / RestartAllocation
    // arms now `driver.stop` the just-spawned workload before propagating a
    // failed `obs.write(Running)`, dropping the exit watcher's Running-gate
    // sender (orphan-path release) and reclaiming the footprint instead of
    // leaving it orphaned-live where `VmReclamation` cannot reach it.
    // Default-lane: real `action_shim::dispatch` + `SimDriver` (live_count)
    // + `SimObservationStore` (inject_write_failure).
    mod action_shim_running_write_failure_stops_alloc;

    // Regression: Service workload convergence must not panic via stale
    // `unreachable!()` in `read_job`. Gated behind `integration-tests`
    // for the same reason as `runtime_convergence_loop` — the
    // `run_convergence_tick` accessor is `#[cfg(any(test, feature =
    // "integration-tests"))]`.
    #[cfg(feature = "integration-tests")]
    mod service_workload_convergence_no_panic;

    // backend-discovery-bridge-service-reachability — Service-arm
    // convergence emission. Service workloads must produce a non-empty
    // alloc_status row stream with kind == Service. Closes the
    // coverage gap that let the read_job Service-arm defect slip past
    // the sibling no_panic test. See:
    // docs/feature/backend-discovery-bridge-service-reachability/deliver/rca-service-arm-convergence.md
    // Gated behind `integration-tests` for the same `run_convergence_tick`
    // visibility reason as `service_workload_convergence_no_panic`.
    #[cfg(feature = "integration-tests")]
    mod service_workload_emits_start_allocation;

    // backend-discovery-bridge-service-reachability — UI-05
    // architectural remediation (the cross-reconciler handoff RCA
    // surfaced during step 02-04 walking-skeleton investigation).
    // Two acceptance properties:
    //   1. The bridge emits `Action::EnqueueEvaluation` alongside
    //      every `WriteServiceBackendRow` so the
    //      `service-map-hydrator` ticks on the bridge-written row.
    //   2. The production boot registers BOTH the bridge AND the
    //      hydrator against the runtime (the hydrator was missing
    //      pre-UI-05; architecture.md § 4.7 / § 6 misclaimed it
    //      was `// existing` wiring).
    mod service_map_hydrator_registered_at_boot;

    // Regression: ADR-0028 ordering invariant — preflight must
    // execute before the workloads-slice bootstrap in `run_server`.
    // See `docs/feature/fix-preflight-ordering/bugfix-rca.md`.
    mod preflight_before_workloads_bootstrap;

    // service-health-check-probes — Tier 1 acceptance for the
    // `ServiceLifecycleReconciler` per ADR-0055 + wire shape
    // evolution per ADR-0056. RED scaffolds.
    //   * Slice 01 (US-01 / US-08): Stable / EarlyExit / StartupProbeFailed
    //   * Slice 04 (US-04 / K2): readiness → Backend.healthy
    //   * Slice 05 (US-05 / K3): liveness → RestartAllocation
    //   * Cross-cutting: reconcile-fn purity + View-no-derived-state
    //   * Wire shape: ServiceSubmitEvent::Stable / Failed serde roundtrip
    /// Service-health-check-probes step 01-03d — composition-root
    /// `ProbeRunner` Earned-Trust gate per ADR-0054 § 7.
    mod probe_runner_boot_gate;
    // ADR-0080 § D4 / § D7 items 4 + 5 — `Stable` is NON-terminal, so
    // the action shim routes it to `on_alloc_stable` (retire the
    // startup role, keep the supervisor) rather than
    // `on_alloc_terminal` (tear everything down). A genuine terminal
    // and a `StopAllocation` still stop the whole supervisor.
    mod stable_does_not_stop_probe_supervision;
    mod terminal_hook_ownership;
    // D9 (ADR-0261): liveness supervision begins at `Stable`.
    mod liveness_begins_at_stable;
    // GAP-1 corrective patch — real ServiceLifecycle hydrate impls
    // (`hydrate_desired` / `hydrate_actual` join intent + observation
    // + LWW probe projection per the Phase 01 structural gap audit).
    // See `.context/01-03-structural-gap-audit.md`.
    mod service_lifecycle_hydrate;
    mod service_lifecycle_liveness;
    // ADR-0087 single restart authority — end-to-end liveness
    // terminate → restart → exhaust trajectory (S-ROH-A-06).
    mod single_restart_authority_liveness_trajectory;
    // GAP-7 closure — end-to-end witness that ProbeRunner → row →
    // hydrate → ServiceLifecycleReconciler emits Stable. See
    // `.context/01-03-structural-gap-audit.md` GAP-7.
    mod service_lifecycle_probe_to_stable;
    mod service_lifecycle_purity;
    mod service_lifecycle_readiness;
    // GAP-9 — runtime self-re-enqueue witness (Shape B). Uses the
    // `loaded_service_lifecycle_views_for_test` runtime accessor, which is
    // `#[cfg(any(test, feature = "integration-tests"))]`; cfg(test) does
    // not propagate to dependencies from an integration-test binary, so
    // gate the module behind the feature (mirrors `runtime_convergence_loop`).
    #[cfg(feature = "integration-tests")]
    mod service_lifecycle_runtime_reenqueue;
    // D14 P1 (S-54) — startup stop gate per probe mechanic.
    mod service_lifecycle_startup_stop_gate;
    // Finding-1 runtime witness — svid-lifecycle stays enqueued across
    // cadences while an IssueSvid is mid-backoff (uses the test-only
    // `loaded_svid_lifecycle_views_for_test` accessor; same feature gate).
    mod service_lifecycle_stable;
    mod service_submit_event_taxonomy;
    mod service_submit_event_v2;
    #[cfg(feature = "integration-tests")]
    mod svid_lifecycle_runtime_backoff_reenqueue;
    // BUG-1 regression — the svid-lifecycle actual (held) side is scoped to the
    // TARGET workload, so a `workload/payments` convergence tick never drops a
    // DIFFERENT workload's still-live SVID (ADR-0067 D5b; the global actual fed
    // the reconciler's ¬running ∧ held → DropSvid loop every other workload's
    // held entry). Same `run_convergence_tick` integration-tests gate as its
    // sibling above.
    #[cfg(feature = "integration-tests")]
    mod svid_lifecycle_actual_scoped_to_workload;
    // workload-spiffe-identity (ADR-0344 / ADR-0345): an allocation's SVID names its workload;
    // sibling allocations each keep their own SVID under it. Same `run_convergence_tick` gate.
    #[cfg(feature = "integration-tests")]
    mod workload_svid_identity_shared_by_allocations;
    // Bugfix regression — a D6 trust-bundle refresh failure inside the `IssueSvid`
    // action-shim executor must be SURFACED via a structured
    // `issue_svid.trust_bundle_refresh_failed` warning (pre-fix the `Err` arm was
    // silently swallowed, contradicting the function's own comment) while staying
    // non-fatal: the SVID was already minted + audited + held (K4), so the hold is
    // not unwound and the dispatch still returns `Ok`. Richer ObservationStore
    // surfacing tracked in issue #223. Same `run_convergence_tick`
    // integration-tests gate as its siblings above.
    #[cfg(feature = "integration-tests")]
    mod issue_svid_surfaces_bundle_refresh_failure;
    // BUG-2 regression — a `svid-lifecycle` tick whose `IssueSvid` dispatch
    // FAILS must still self-re-enqueue (the persisted retry memory re-drives on
    // a later tick) instead of stalling forever. Pre-fix the early `?` on the
    // shim error skipped the `if has_work { submit }` self-re-enqueue. Same
    // `run_convergence_tick` integration-tests gate as its siblings above.
    #[cfg(feature = "integration-tests")]
    mod svid_lifecycle_reenqueues_on_dispatch_failure;

    // service-health-check-probes step 01-03e3 — handler dispatch
    // wiring for Service-kind submit. S-SHCP-WIRE-09 through
    // S-SHCP-WIRE-15 cover the production dispatch path from
    // handlers.rs:498 through build_service_stream end-to-end.
    mod service_submit_dispatch_wiring;

    // service-allocation-readiness-and-ending D7 / D9 / D10 — pure-function obligations
    // of the Service deploy stream (S-26 projection, S-34 derivation).
    mod alloc_status_restart_budget_terminals;

    // random-allocation-identity: opaque allocation ids — creation order and the exit
    // observer's escalation workload come from rows, never from the id text; an exhausted
    // ordinal space is refused at hydration.
    mod alloc_status_creation_order;
    mod alloc_status_ordinal_stamping;
    mod allocation_selection_by_ordinal;
    mod completion_executor_late_success; // workload-deletion: late success on a non-Deleting head
    mod exit_observer_escalation_workload;
    mod progress_deadline_derivation;
    mod service_stream_last_attempt_wire;
    mod service_stream_restartable_stop_projection;
    mod workload_lifecycle_ordinal_exhaustion;

    // service-allocation-readiness-and-ending D10 / D11 — the Service deploy stream's
    // progress deadline and recorded-verdict snapshot, over one shared composition of
    // the production handlers, reconcilers, shim and probe runner (`Sim*` at the driven
    // ports). Composed on the reconciler convergence tick, so the `integration-tests`
    // feature gates them like their siblings above.
    #[cfg(feature = "integration-tests")]
    mod guest_listeners_http_rejection;
    #[cfg(feature = "integration-tests")]
    mod service_stream_progress_deadline;
    #[cfg(feature = "integration-tests")]
    mod service_stream_recorded_verdict;
    #[cfg(feature = "integration-tests")]
    mod service_stream_support;
    #[cfg(feature = "integration-tests")]
    mod workload_resources_submit_refusal;

    // udp-service-support US-01 / S-01-F (ADR-0060 D1a) — RED scaffold.
    // IPv6 VIP rejected at the action-shim as an operator-visible Failed
    // row via ServiceFrontend::new (NOT a late opaque DataplaneError).
    mod service_frontend_ipv6_rejected;

    // public-ingress-gateway — S-PIG-65 hydration half: the gateway-SVID
    // reconciler's hydration reads the one identity view and the audit rows of
    // the gateway subject; the disabled composition's canonical empty read.
    mod public_ingress_gateway_hydration;

    // reconciler-listener-fact-view step 01-03 — edge-half of invariant
    // B (ADR-0062 § Decision (2)). After a sequence of real submissions
    // through the `submit_workload` driving port, the edge-maintained
    // `ListenerFactStore` equals a fresh `rebuild_from_intent` over the
    // same committed intent set + allocator (handler edge agrees with
    // the boot rebuild).
    mod listener_fact_byte_equivalence_invariant;

    // reconciler-listener-fact-view step 01-04 — the read-path switch
    // (ADR-0062 § Decision (3); feature-delta sub-decisions 3-5).
    // Invariant A (steady-state hydrate sources the fact from the
    // in-memory keyed store, not an intent-store scan), Invariant C
    // (the hydrate path never holds the `listener_facts` guard across
    // an `.await`), and the BE-1/BE-2/BE-3 behavior-equivalence pins
    // for the source change.
    mod listener_fact_hydrate_equivalence;
    mod listener_fact_lock_discipline_invariant;
    mod listener_fact_zero_scan_invariant;

    // workflow-primitive DISTILL (GH #39, J-PLAT-005) — control-plane-side
    // (engine↔reconciler boundary + emit) RED scaffolds per
    // `docs/feature/workflow-primitive/distill/test-scenarios.md`. Both
    // `#[should_panic(expected = "RED scaffold")]`; the workflow-lifecycle
    // reconciler (ADR-0064 §5) + `ctx.emit_action` action-channel handoff
    // (ADR-0064 §4) land in DELIVER slices 01 / 03. Default lane (Sim*
    // in-process); the real-redb journal-persistence scenario (S-WP-01-04)
    // lives under `tests/integration/workflow_journal/`.
    mod action_shim_dispatches_start_workflow_to_engine; // S-WP-01-11
    mod lifecycle_reconciler_rehydrates_on_restart; // S-WP-01-08
    mod workflow_emit_action_lands_in_raft_channel;
    mod workflow_engine_replay_cursor; // S-WP-01-05 replay-cursor unit tests // S-WP-03-03
    // ADR-0064 §5 — start registers a running instance in the live set
    // (preserved from the deleted terminal-labels test; the live-set surface
    // it pinned survives the workflow_result_label deletion).
    mod workflow_engine_live_instance_registration;
    // Bug fix (fix-workflow-concurrent-start-guard) — a second `start` for an
    // already-live instance must be a no-op; without the atomic
    // live_instances claim it spawned a second drive against the same journal,
    // interleaving appends the positional cursor cannot replay (ADR-0064 §5).
    mod workflow_engine_concurrent_start_guard;
    mod workflow_engine_writes_terminal_row; // slice-01 AC5 — engine writes terminal obs row
    // Bug fix (fix-workflow-terminal-redrive) — start must short-circuit on a
    // durable Terminal: a restart over an already-terminal journal must not
    // append a second Terminal nor re-run the author body (RCA Option 1).
    mod workflow_engine_terminal_short_circuit;
    // Bug fix — a panicked `async fn run` must converge to a Failed
    // terminal + unconditional live-instance teardown (catch_unwind + RAII
    // drop guard), not strand the instance.
    mod workflow_panic_converges_to_failed_terminal;

    // workflow-result-error-model DISTILL (ADR-0065; resolves #217) — NEW
    // control-plane RED scaffolds for the genuinely-new engine-side
    // behaviour the reshape introduces. All `#[should_panic(expected =
    // "RED scaffold")]`; import no unbuilt type. The existing engine /
    // action-shim / lifecycle workflow tests above were MIGRATED in step
    // 01-03 (Terminal/obs `result` → `status: WorkflowStatus`; body
    // contentless success/failure → `Ok(())` / `Err(TerminalError)`;
    // `input_digest` assertion target → `ContentHash::of(&spec.input)` is
    // DEFERRED to step 03-01 per the roadmap).
    //
    //   - NEW-2  (Slice 03)  input_digest divergence — the executable #217
    //     acceptance: two distinct inputs of one kind ⇒ distinct digests.
    //   - NEW-4  (Slice 03)  MalformedInput terminal — undecodable start
    //     input ⇒ engine-minted WorkflowStatus::Failed{MalformedInput},
    //     body never entered.
    //   - NEW-5  (Slice 04)  budget-exhaustion mints BudgetExhausted — STAYS
    //     RED until Slice 04 (the retry-re-drive loop). DELIVER Slices 01-03
    //     do NOT activate it.
    mod workflow_budget_exhaustion_mints_terminal; // NEW-5 / D4 (Slice 04)
    mod workflow_input_digest_divergence; // NEW-2 / D5 / #217
    mod workflow_malformed_input_terminal; // NEW-4 / D2 / D3

    // workflow-result-error-model ADR-0065 Amendment (2026-06-07) Gap 1 — a
    // `ctx.run` step that resolves to `Err(StepError::Terminal)` fails the
    // workflow TERMINALLY (propagated, never re-driven), the new behaviour the
    // `retryable | terminal` step-error union adds. DST sibling:
    // `WorkflowStepTerminalShortCircuits`.
    mod workflow_step_terminal_short_circuits;

    // dst-seed-exploration DISTILL — destination of the DST check
    // `workflow-terminal-status-projection` (ADR-0393): a body-authored terminal projects
    // `Failed { Explicit }` and the journal and observation terminals are byte-equal.
    mod workflow_body_authored_terminal_projects_failed;

    // dst-seed-exploration DISTILL — ADR-0403 postconditions P1-P4 (terminal publication).
    mod workflow_terminal_publication;

    // dst-seed-exploration DISTILL — shared fixtures of the journal-fault workflow tests below.
    mod workflow_publication_support;

    // dst-seed-exploration DISTILL — ADR-0404 retry in place of journal appends and reloads,
    // deterministic failures, cooperative shutdown, the retry wait outside the step budget.
    mod workflow_journal_append_retry;

    // dst-seed-exploration DISTILL — ADR-0405 `start` claims before it loads.
    mod workflow_start_claims_before_loading;

    // dst-seed-exploration DISTILL — ADR-0407 a retried append is idempotent by journal length.
    mod workflow_append_retry_is_idempotent;

    // workflow-result-error-model ADR-0065 Amendment (2026-06-07) Gap 2 — a
    // per-`ctx.run` `RunRetryPolicy` (set on the `RunStep` builder) governs the
    // engine's whole-workflow re-drive count: a step with `max_attempts = 1`
    // exhausts after ONE re-drive (not the global `WORKFLOW_RETRY_BUDGET`),
    // minting `BudgetExhausted`. DST sibling:
    // `WorkflowPerStepRetryPolicyGovernsRedrive`.
    mod workflow_per_step_retry_policy_governs_redrive;

    // workload-identity-manager (GH #35) — DISTILL RED scaffolds for the
    // in-process control-plane side of ADR-0067: `IssueSvid` action-shim
    // audit-before-hold semantics and the `IdentityRead` read contract.
    mod identity_mgr_read_contract;
    mod issue_svid_action_shim;

    // microvm-driver-cloud-hypervisor step 02-02 (ADR-0083 §D7, GH #42) —
    // S-VM-77 (the claim releases on every `RetryOutcome` arm) and S-VM-78
    // (`hydrate_actual`'s observe-first/supervision-last read order). See
    // this file's own module docs for why it lives here rather than at the
    // `crates/overdrive-core/` path the roadmap note suggested.
    #[cfg(feature = "integration-tests")]
    mod vm_failed_start_artifact_disposal;
    mod vm_reclamation_claim_lifecycle;

    // reconcilers-own-hydration step 02-01 (ADR-0086 S1) — the `HydrationContext`
    // read-surface audit (S-ROH-B-09, the primary S1 gate). The four read-port
    // injectability-edge DST scaffolds (S-ROH-B-05..B-08, `#[ignore]`-blocked on
    // the 02-05 Sim read-ports) are appended to the already-declared
    // `listener_fact_hydrate_equivalence` module (its existing BE-2 test owns the
    // ListenerFacts read-path skip behavior, so it anchors the four).
    mod hydration_context_read_surface_audit;

    // reconcilers-own-hydration step 02-03 (ADR-0086 S2-gate) — the S-ROH-B-01
    // baseline: the pre-move hydrated `AnyState` per reconciler, snapshotted from
    // the STILL-PRESENT central `hydrate_*` free fns and committed as the
    // characterization golden. It is the sole expected baseline the 02-04
    // B-01/B-03 equivalence bars have after the single-cut S3 deletion. Captured
    // BEFORE 02-04 removes the free fns (hard sequencing gate).
    mod hydration_characterization_golden;
    mod history_wire_spelling;
}
