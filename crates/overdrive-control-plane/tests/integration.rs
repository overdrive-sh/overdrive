//! Integration-test entrypoint for `overdrive-control-plane`.
//!
//! Per `.claude/rules/testing.md` §"Integration vs unit gating":
//! integration tests — those that touch real infrastructure
//! (filesystem, network, subprocesses, real consensus / gossip) or
//! whose wall-clock exceeds the default unit-test budget — live under
//! `crates/{crate}/tests/integration/*.rs` and are wired into a single
//! Cargo integration-test binary by this entrypoint.
//!
//! Gated behind the `integration-tests` feature — see the feature
//! comment in `overdrive-control-plane/Cargo.toml`.

#![cfg(feature = "integration-tests")]
// `expect` is the standard idiom in test code — a panic with a message
// is exactly what you want when a precondition fails.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]
#![allow(clippy::unwrap_used)]
// `submit_a_body` / `submit_b_body` style bindings naturally read as
// "submission A's body" vs "submission B's body" in scenarios that
// pin a property across two submits. The `similar_names` lint flags
// the shared prefix; renaming to `_payments_body` / `_frontend_body`
// would couple the variable name to a fixture detail, which is worse.
#![allow(clippy::similar_names)]
#![allow(clippy::print_stderr)]

// The inline `mod integration { ... }` mirrors the `tests/acceptance.rs`
// pattern: an integration-test crate root resolves `mod foo;` against
// `tests/foo.rs`, not `tests/integration/foo.rs`. Wrapping the
// declarations in an inline module of the matching name shifts the
// lookup base so the per-scenario files under `tests/integration/`
// resolve naturally.
mod integration {
    //! Per ADR-0020 (drop `commit_index` from Phase 1) the
    //! `per_entry_commit_index` module was deleted in step 01-04 of
    //! `redesign-drop-commit-index` — the per-entry index assertion
    //! has no consumer on the post-ADR-0020 wire shape.

    // nested-virtualization-for-vm-workloads (US-NV-0): the node configuration file loader.
    mod node_config_loader;

    // The end read over a real hypervisor with the exit gate closed.
    mod guest_end_observed_real_vmm;

    // Declares a workload as the submit handler does, for fixtures that seed
    // allocation rows below it. The file is shared with the acceptance binary,
    // which uses `floor_zero_head` and `declare_service`; this binary uses
    // neither, and an unused-item allowance can only be placed on the mount.
    #[allow(dead_code)]
    #[path = "../common/declared_workload.rs"]
    pub mod declared_workload;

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

    // single-node-dataplane-wiring step 01-03 (ADR-0061 § 1) — shared
    // `lo`-named `DataplaneConfig` helper for SimDataplane-override
    // fixtures. `#[path]`-included (each `tests/*.rs` is its own crate
    // root) so the same SSOT source backs both the acceptance and
    // integration binaries and the `lo`/`lo` shape cannot drift.
    #[path = "../common/dataplane_lo.rs"]
    pub mod dataplane_lo;

    // GH #295 (NO-OVERRIDE-SEAMS, STORES-IN, PORTS-CONFIG, FWD-PREREQ) — the
    // driven-adapter bundles every `serve` fixture boots over: the host
    // bundle with the non-VM fixtures' simulations replaced by name.
    #[path = "../common/node_adapters.rs"]
    pub mod node_adapters;

    // cli-tests-own-cli-surface: the control plane's boot module for the VM-path tests of the
    // node: `Node`, `boot`, `deploy_job`, and (`kvm-tests`) `recording_vmm` and `vm_job`, over
    // `node_adapters_with_vm`. The helpers only the real-guest tests call carry the `kvm-tests` cfg
    // inside the module; the real-guest test files below carry it on the file, so every mod line
    // here is ungated.
    mod nested_virtualization_restart;
    #[path = "../common/node.rs"]
    pub mod node;

    // The scoped-fault, status-read-counting observation store the gateway status wire tests boot over.
    mod gateway_status_wire;
    #[path = "../common/issue_fault_store.rs"]
    pub mod issue_fault_store;
    // A capturing `tracing` layer for the structured events the restart-history design names.
    #[path = "../common/event_capture.rs"]
    pub mod event_capture;
    // guest-network-activation-bound (ADR-0380): a stop or shutdown supersedes a hung guest's
    // waiting activation.
    mod guest_activation_bound;
    // nested-virtualization-for-vm-workloads: US-NV-0 (the node configuration file's boot facts)
    // and US-NV-3 / G-1 (the nested admission gate).
    mod nested_virtualization_admission;
    // A host that cannot confine refuses the VM workload (SimVmm-injected, no hypervisor).
    mod vm_start_failure_classification;
    // The VM driver's composition at boot: absent capability, a failing probe, a non-reflink staging
    // directory.
    mod node_configuration;
    mod vm_driver_composition_refusals;
    // cli-tests-own-cli-surface: the operator-tunnel refusals that need no guest, and the trust
    // triple a boot writes outliving the server's shutdown.
    mod operator_tunnel_refusals;
    mod trust_triple_survives_shutdown;
    // node-local-persistent-volume (GH #348, ADR-0314) — the volume pool boot gate.
    mod volume_boot_probe;

    // VM-path dispatch fixture: the action shim driven through the
    // production guest-network seam over a booted `AppState`.
    #[path = "../common/vm_dispatch.rs"]
    pub mod vm_dispatch;

    // Node-local persistent volume (GH #348): the composed node the
    // capacity-wait tests drive, shared with the acceptance binary's cheap
    // guards through `#[path]` (it resolves `super::serve_ports`). The
    // capacity-wait tests fill the real guest address pool to its cap of
    // 16,384 attachments (about 56 s per fill on a debug build), so they run
    // under `integration-tests`.
    mod alloc_status_capacity_wait;
    mod capacity_wait_composition;
    #[path = "../acceptance/capacity_wait_composition.rs"]
    pub mod capacity_wait_rig;

    // built-in-ca (GH #28) — DISTILL RED scaffolds. `ca_equivalence` is the
    // central `Ca` trait-contract enforcement test driving BOTH `RcgenCa`
    // (host) and `SimCa` (sim) through the same call sequence (ADR-0063 D8;
    // development.md § "The DST equivalence test is the structural guard").
    // This crate is the only home — it dev-deps both host and sim adapters.
    // `ca_boot_and_audit` proves the consumer wiring: refuse-to-start
    // (Earned Trust), root reuse across restart, audit-row write, no silent
    // issuance, re-issue without restart.
    mod ca_boot_and_audit;
    mod ca_equivalence;

    mod cluster_status_booted_registry;
    mod concurrent_submit_toctou;
    mod describe_round_trip;
    mod dns_forward_permit_derivation;
    mod dns_forwarding_real_wire;
    /// native-benchmark-program (ADR-0307): the per-datagram `QueryObserver` the DNS
    /// responder reports service time to, and the byte-identical reply contract with
    /// `NoQueryObserver`. Guest `cgroup-default` (binds `:53`).
    mod dns_query_observer;
    /// dial-by-name-responder step 02-01 (ADR-0072 REV-2, GH #243) — Tier-3
    /// acceptance for the `DnsResponder` socket loop + the `run_server`
    /// Earned-Trust boot gate (S-DBN-BIND-01/02/03). Drives the PRODUCTION
    /// `DnsResponder::{probe,serve}` (wildcard `0.0.0.0:53` IP_PKTINFO bind,
    /// per-gateway-addr fallback, `ipi_spec_dst` source-pin) and the boot
    /// refuse-on-unbindable-port / unreadable-store path. `getent` is the
    /// source-pin litmus (NEVER `dig` alone, DDN-5). Root + Lima; SKIP
    /// otherwise. No Tier-2 backstop (DDN-4) — irreducibly real-kernel.
    mod dns_responder_bind;
    mod dns_upstream_host;
    /// GH #295 S-ND295-05A — a killed restart's second
    /// `run_server_with_obs_and_driver` starts with an empty per-server
    /// guest-attachment pool.
    mod guest_attachment_pool_per_server;
    mod idempotent_resubmit;
    /// Regression test for the boot-time `node_health` write per
    /// ADR-0025 § 3 step 5 (amended by ADR-0029). `start_local_node`
    /// in `run_server_with_obs_and_driver` writes the row. See
    /// `docs/feature/fix-orphaned-node-health-writer/deliver/rca.md`.
    /// mtls-intercept-install-fault-seam step 04-01 (GH #250 / ADR-0076 §5.2) —
    /// Tier-3 acceptance for the intercept-install FAIL-CLOSED CALL-SITE
    /// ORDERING. Drives the production action shim through the guest-network seam on both the
    /// `StartAllocation` and `RestartAllocation` arms with a `SimMtlsIntercept`
    /// armed to refuse the leg-F bind: the arms `return` BEFORE
    /// `release_for_exit_emission` / `on_alloc_running`, so a now-`Failed`
    /// allocation never releases its exit watcher.
    mod mtls_install_fail_closed;

    /// ADR-0077 § D7 Layer 3 (T2) — the cross-restart LWW regression test.
    /// Drops and reopens a REAL `LocalObservationStore` on one redb path,
    /// then drives `action_shim::dispatch` at `tick = 0` (the literal
    /// initialiser in `ConvergenceScheduler::new`) and asserts the write WINS
    /// the LWW merge. An in-memory fixture cannot express the substrate
    /// behaviour this pins — "the tick resets while the rows do not."
    mod lww_counter_survives_restart;

    /// GH #295 S-ND295-59 — `GET /v1/allocs` reports an allocation whose
    /// network cleanup has not finished as cleanup-pending, never as a
    /// running replica.
    mod network_cleanup_pending_status;

    mod node_health_writer_runs_at_boot;
    mod observation_empty_rows;
    /// reconciler-convergence-guarantees Slice 01 — a deploy recovers by
    /// itself after a hydrate, View-write or dataplane-update fault because
    /// the runtime re-evaluates every managed target each period.
    mod reconciler_resync_pass;
    /// R-76 (ADR-0062 amendment 2026-11-10) — a stopped Service's last backend
    /// is purged from the service map, and the outcome holds after a node
    /// restart.
    mod stopped_service_dataplane_purge;

    // GH #266 (ADR-0084 §5, Piece B) — S-266-01 walking skeleton: the
    // production entry `run_server_with_obs_and_driver` spawns the interest
    // router. Boots the real server (Sim obs + `SimClock` + `SimDriver`) and
    // asserts `interest_router_running()`; the router is wired by the boot,
    // not the test.
    mod interest_router_run_server;
    /// `ReconcilerRuntime` ↔ `ViewStore` wiring (step 01-06 of
    /// `reconciler-memory-redb`). Probe-failure refusal + bulk-load at
    /// register + `WriteThroughOrdering` per ADR-0035 §5/§6.
    mod reconciler_runtime_view_store;
    /// `RedbViewStore` adapter (step 01-04 of `reconciler-memory-redb`).
    /// Real-fs round-trip + per-reconciler table isolation + Earned-Trust
    /// probe coverage per ADR-0035 § Earned Trust + §4.
    mod redb_view_store;
    /// Regression for the per-call `Box::leak` defect in
    /// `RedbViewStore::table_def` — see
    /// `docs/feature/refactor-reconciler-static-name/deliver/bugfix-rca.md`.
    /// Asserts `Reconciler::NAME` is a compile-time anchor and that
    /// `write_through_bytes` accepts `&'static str` directly.
    mod redb_view_store_no_leak;
    mod restart_generation_invariant;
    /// single-node-dataplane-wiring step 01-04 (ADR-0061 § 8 / § 5) —
    /// Tier-3 regression for the serve-boot dataplane wiring. Drives the
    /// real `provision` + `EbpfDataplane::new_with_pin_dir` seam: (HAPPY)
    /// default veth config attaches TWO DISTINCT XDP programs to TWO
    /// distinct veth ifaces with NO `DataplaneBootError`, asserted via
    /// observable kernel state (`ip link show prog/xdp id`); (DIAGNOSTIC)
    /// both ifaces = one real iface surfaces the typed
    /// `DataplaneError::IfaceXdpSlotBusy` on a REAL `EBUSY`.
    mod serve_boot_provisions_veth;
    mod server_lifecycle;
    /// phase-2-xdp-service-map Slice 08 (US-08) — service-map
    /// hydrator dispatch RED scaffold per
    /// `docs/feature/phase-2-xdp-service-map/distill/test-scenarios.md`
    /// S-2.2-28. Body panics until DELIVER fills it.
    mod service_map_hydrator_dispatch;
    /// netns-density-295 recovery proof §3.4 — lower element deletion /
    /// read-back failure through the real `StopAllocation` owner path.
    mod shared_element_cleanup_failure;

    /// GH #295 S-ND295-13D, composed — the fresh-process boot member clear's
    /// refusal through `run_server_with_obs_and_driver` (G-295-1 rows 2 and 4).
    mod boot_member_clear_refusal;

    /// GH #295 PORTS-CONFIG (ADR-0218) — kernel-assigned vsock listener
    /// ports read back through `ServerHandle::vsock_ports`, held, and
    /// distinct across two `serve`s on one host.
    mod serve_kernel_assigned_vsock_ports;
    // D-17 (GH #295): the through-`serve` owner observation cells (R5-57,
    // R5-41) on native metal with guest-kit microVMs.
    #[cfg(feature = "kvm-tests")]
    mod guest_flow_through_serve;
    // service-allocation-readiness-and-ending, Gate G-10 (10) and the guest
    // half of `guest_report`: real-boot guest-kit microVMs on native metal.
    #[cfg(feature = "kvm-tests")]
    mod guest_listener_real_boot;
    /// GH #295 S-ND295-00 — composed production-startup ordering and
    /// scratch-probe refusal through the accepted shared-owner port.
    mod shared_guest_network_startup;
    /// The server halves of the shared guest-network fail-stop under a real nft fault:
    /// the typed shutdown request within the recovery deadline, and none for a repaired loss.
    #[cfg(feature = "kvm-tests")]
    mod shared_network_fail_stop_real_nft;
    /// GH #295 S-ND295-29B (recovery proof §3.3, moved from `overdrive-sim`) —
    /// the composed server recovers every shared-network component through
    /// its required ports.
    mod shared_network_supervisor_recovery;
    mod submit_round_trip;
    // restart-history-across-replacement: what describe shows of the termination history, and the
    // deletion completion's order (head transaction, reclaim, boot reclaim).
    mod restart_history;
    // restart-history-across-replacement (ADR-0440 to ADR-0446): the durable stop intent.
    mod outstanding_launch;
    mod stop_intent;
    // restart-history-across-replacement (ADR-0439 to ADR-0444): the faithful exit, its join with the
    // stop intent, and the lost-execution end.
    mod exit_join;
    // The server halves of the CLI's Service-deploy tests: what a submitted Service's
    // committed intent carries.
    mod submit_service_vm_driver_intent;
    mod submit_udp_service_intent;
    /// `TerminalCondition` propagation — step 02-02 of
    /// `reconciler-memory-redb`. Action shim threads `Action.terminal`
    /// onto BOTH `AllocStatusRow.terminal` AND `LifecycleEvent.terminal`
    /// in the same call frame; per ADR-0037 §4 drift between the two
    /// surfaces is structurally impossible.
    mod terminal_propagation;
    mod tls_bootstrap;
    /// single-node-dataplane-wiring step 01-02 — Tier-3 idempotent
    /// veth provision (ADR-0061 § 3.1). Drives real `ip(8)` through
    /// `veth_provisioner::provision`: creates-when-absent +
    /// adopts-pre-existing-without-recreating.
    mod veth_provision_idempotent;
    /// workflow-primitive DISTILL (GH #39, J-PLAT-005) — `@real-io`
    /// journal-persistence scenario S-WP-01-04 (US-WP-2 AC1/AC2, K5/O6).
    /// Exercises a REAL `RedbJournalStore` (real redb file) per
    /// `.claude/rules/testing.md` § "Integration vs unit gating".
    /// `#[should_panic(expected = "RED scaffold")]` until DELIVER slice 01
    /// lands `RedbJournalStore` + the `JournalStore` port (ADR-0066).
    pub mod workflow_journal {
        mod journal_writes_to_redb;
    }
    /// workflow-primitive slice 01 — step 01-08 — end-to-end production
    /// composition proof (ADR-0064 §5). A fixture trigger reconciler emits
    /// `Action::StartWorkflow` → the real `WorkflowEngine` composed into
    /// `AppState` drives `ProvisionRecord` to terminal → the
    /// `WorkflowTerminal` observation row appears → the workflow-lifecycle
    /// reconciler converges to terminated; the `ctx.call` effect fired
    /// exactly once. Real redb (journal + obs + intent) + real engine.
    pub mod workflow_e2e {
        mod reconciler_emit_drives_workflow_to_terminal;
        // step 03-03 — a fixture trigger reconciler emits StartWorkflow for
        // an EmittingWorkflow whose ctx.emit_action flows through the
        // PRODUCTION emit-drain task into action_shim::dispatch, driving a
        // second workflow to a terminal observation row.
        mod workflow_emit_action_drives_through_production_composition;
    }
    /// phase-1-first-workload — slice 3 (US-03) — walking skeletons.
    pub mod workload_lifecycle {
        mod convergence_loop_spawned_in_production_boot;
        /// ADR-0078 § D6 T-F — TWO crash-restart cycles through the REAL
        /// exit observer and action shim. The ONLY test that fails when a
        /// writer forward-carries `last_terminated` / `restart_count`
        /// wrongly: T-A tests the pure function, T-C and the rewritten
        /// `crash_recovery` both assert `== 1` after one cycle, so only a
        /// second cycle observes a resetting writer.
        mod crash_observability_two_cycles;
        mod crash_recovery;
        mod crash_recovery_obs_write_rejected;
        mod exit_observer;
        /// A crash that loses the last-writer-wins race to a `Stable` row is
        /// rebuilt on the winner and replaced, never dropped.
        mod exit_observer_lost_race;
        /// Step 01-01 of `fix-exit-observer-running-gate` — RED
        /// regression for the producer-ordering race between the
        /// action shim's `obs.write(Running)` and the worker exit
        /// observer's `ExitEvent` consumption. Today's
        /// `RetryOutcome::NoPriorRow` arm drops the event silently
        /// for sub-millisecond-exit workloads. See
        /// `docs/feature/fix-exit-observer-running-gate/deliver/rca.md`.
        mod exit_observer_running_gate;
        mod stop_to_terminated;
        mod submit_to_running;
        /// Wait helpers for Tier-3 integration tests that drive the
        /// spawned convergence loop via `SimClock`. See module docs.
        pub mod wait;
    }
    /// phase-1-first-workload — slice 4 (US-03 final) —
    /// cgroup-isolation harness. Per ADR-0028 the control-plane
    /// boots through a 4-step pre-flight check + creates its own
    /// slice.
    mod cgroup_isolation {
        /// Step 01-01 of `fix-cgroup-subtree-control-delegation` —
        /// RED regression for the missing `subtree_control` write.
        /// See module-level docs for the GREEN transition (step
        /// 01-02). Holds AC2 + AC3 (sibling
        /// `alloc_start_does_not_emit_resource_limit_warning`).
        mod alloc_scope_has_writable_cpu_weight_and_memory_max;
        mod idempotent_slice_creation;
        mod preflight_falls_back_to_parent_slice_on_empty_scope;
        mod preflight_missing_cpu;
        mod preflight_no_delegation;
        mod preflight_proc_filesystems_unreadable;
        mod preflight_proc_self_cgroup_malformed;
        mod preflight_reads_enclosing_slice;
        mod preflight_refuses_when_both_scope_and_parent_slice_lack_delegation;
        mod preflight_subtree_control_missing_is_not_delegation;
        mod preflight_subtree_control_unreadable;
        mod preflight_v1_host;
        mod server_enrols_in_slice;
        /// Step 01-02 of `fix-cgroup-subtree-control-delegation` —
        /// idempotency regression for both the control-plane and the
        /// new `create_workloads_slice_with_controllers` inits. A
        /// second boot of the supervisor must re-enable controllers
        /// as a kernel no-op rather than EBUSY.
        mod subtree_control_delegation_is_idempotent;
    }

    /// `cargo openapi-{gen,check}` library + binary scenarios — relocated
    /// from xtask when the OpenAPI gate moved into overdrive-control-plane.
    /// Covers test-scenarios.md §3.3. See § "xtask is build / test / dev
    /// orchestration, NOT a runtime entry point" in
    /// `.claude/rules/development.md` for the layering rationale.
    mod openapi_gate;
    /// service-vip-allocator step 03-03 — end-to-end VIP lifecycle:
    /// submit → allocate → action-shim release-dispatch → reuse on
    /// next submit. Owns S-VIP-06 (end-to-end) and S-VIP-07 (released-
    /// VIP reuse) per the DISTILL test-scenarios contract.
    mod vip_allocator_lifecycle;
    // workload-deletion: the delete route, the lifecycle head and id reuse through `run_server`.
    mod workload_deletion;
    // terminal-alloc-retirement (GH #320): superseded rows are retired, deletion retires every row.
    mod terminal_alloc_retirement;

    // random-allocation-identity: opaque, ordered allocation ids across an operator's journey.
    mod random_allocation_identity;

    // refuse-delete-of-a-routed-service: the wire change of the delete surface (DDD-4).
    mod openapi_delete_surface;
    mod backend_discovery_bridge {
        mod boot_composition;
    }

    /// workload-identity-manager (GH #35) — DISTILL RED scaffolds for the
    /// Layer-3 walking skeleton and bounded audited restart re-issue.
    pub mod workload_identity_manager {
        mod lifecycle;
    }

    /// public-ingress-gateway — S-PIG-59, S-PIG-100 and the enabled-boot arms
    /// (S-PIG-02 I, 57 I, 58, 60 I, 61, 62, 74): boot and graceful shutdown
    /// through `run_server` with the gateway disabled, enabled and gated.
    mod public_ingress_gateway_boot_shutdown;

    // public-ingress-gateway — S-PIG-38, 43, 52 and 64: the exact-peer client
    // mTLS against a real rustls peer. The seal a `HostGatewayClientMtls` needs
    // is minted only by `UnboundGatewayBuilder::into_builder`, whose host codec
    // edge exists in this crate and not in `overdrive-dataplane`. The test PKI
    // is the dataplane suite's own helper, `#[path]`-included unchanged.
    #[path = "../../../overdrive-dataplane/tests/integration/helpers/mtls_pki.rs"]
    pub mod mtls_pki;
    mod public_ingress_gateway_mtls;

    /// built-in-ca-operator-composition (folds GH #40 + GH #215) — DISTILL RED
    /// scaffolds for the Layer-3 (Lima) operator surfaces this feature
    /// completes: `overdrive serve` persistent-CA boot / restart-adopt /
    /// refuse-to-start (Slice ②, EDD D01/O04), and the rotate-correlation
    /// `IssueSvid` executor dispatch (Slice ①). Per
    /// docs/feature/built-in-ca-operator-composition/distill/test-scenarios.md
    /// (S-OC-06..10). `#[ignore]` until the production wiring lands per slice —
    /// the runtime surface is `#[cfg(feature = "integration-tests")]` and only
    /// reachable under Lima.
    ///
    /// The Slice ③ issued-certificates summary render (S-OC-11 / S-OC-12, EDD
    /// O05) lives in `overdrive-cli`
    /// (`tests/integration/workload_describe.rs`), NOT here: its driving port is
    /// the single live `overdrive_cli::render::workload_describe` renderer, and
    /// `overdrive-control-plane` cannot depend on `overdrive-cli` (that is the
    /// only illegal dependency direction). The original DISTILL placement was a
    /// defect, relocated single-cut in step 03-02.
    mod built_in_ca_operator_composition {
        /// Feature-delta § D1-AMEND — the `alloc_status` server projection
        /// selects the CURRENT issued cert by monotonic `IssuanceOrdinal`,
        /// not `issued_at` (closes step-0302 review findings 1 + 2). Drives
        /// the real `alloc_status` handler; replaces the deleted misplaced
        /// render-layer scaffold.
        mod alloc_status_issued_certificates;
        /// workload-spiffe-identity (ADR-0345) — one issued-certificate row per allocation (V2 row).
        mod alloc_status_per_allocation_certificates;
        mod rotate_issue_svid_dispatch;
        mod serve_persistent_ca;
    }
}
