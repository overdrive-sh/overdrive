//! Integration-test entrypoint for `overdrive-cli`.
//!
//! Per `.claude/rules/testing.md` and `crates/overdrive-cli/CLAUDE.md`,
//! integration tests that spin up a real in-process control-plane
//! server (real TLS, real reqwest) live under `tests/integration/*.rs`
//! and are gated behind the `integration-tests` feature. The inline
//! `mod integration { ... }` block shifts the module lookup base into
//! the `integration/` subdirectory — a Cargo integration-test crate
//! root resolves `mod foo;` against `tests/foo.rs`, not
//! `tests/integration/foo.rs`, so the wrapping inline module is
//! load-bearing.

#![cfg(feature = "integration-tests")]
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]
#![allow(clippy::unwrap_used)]

// The scripted control plane every CLI-surface test answers from; shared with
// `acceptance.rs`. A `#[path]` include resolves from this file's directory.
#[path = "common/scripted_control_plane.rs"]
mod scripted_control_plane;

mod integration {
    // GH #295 (NO-OVERRIDE-SEAMS, PORTS-CONFIG, FWD-PREREQ): the one
    // composition every in-process `serve` fixture boots through.
    mod serve_fixture;

    // public-ingress-gateway (S-PIG-42) and SVID issuance failure occurrence:
    // the scoped-fault, status-read-counting observation store,
    // `#[path]`-included from the control-plane test tree.
    #[path = "../../../overdrive-control-plane/tests/common/issue_fault_store.rs"]
    mod issue_fault_store;

    // nested-virtualization-for-vm-workloads: US-NV-0 (the node configuration file) and
    // US-NV-3 / G-1 (the nested admission gate).
    mod nested_virtualization_admission;
    mod nested_virtualization_restart;
    // guest-network-activation-bound (ADR-0380): a stop or shutdown supersedes a hung guest's
    // waiting activation.
    mod guest_activation_bound;
    // The end read over a real hypervisor with the exit gate closed.
    mod guest_end_observed_real_vmm;
    mod node_configuration;

    mod cluster_and_node_commands;
    mod cluster_init_removed;
    mod endpoint_from_config;

    // udp-service-support step 01-05 — S-04-A driving-adapter companion:
    // `overdrive deploy <udp-spec>` accepted via the direct
    // `commands::deploy::deploy` handler; the persisted
    // `WorkloadIntent::Service` intent carries `Proto::Udp` (C3 guard at
    // the spec → handler → intent boundary). Closes the deploy half of
    // S-04-A that step 01-03 (dataplane wire half) scoped out.
    mod deploy;
    mod deploy_udp_walking_skeleton;

    // service-allocation-readiness-and-ending D10 item 7 (S-36) — the streaming submit
    // lane's total request timeout is the server deadline plus 30 s.
    mod deploy_stream_request_timeout;

    // workload-deletion DD-9: how the delete stream ends (still-deleting vs deleted vs error).
    mod http_client;
    mod post_http_invalid_workload_id;
    mod walking_skeleton;
    mod workload_delete_stream_end;

    // Slice 02 step 02-04 — Tier 3 streaming submit:
    //   * S-WS-01 (happy path: real `/bin/sleep` → Succeeded → exit 0)
    // Legacy Service-kind streaming integration tests
    // (`streaming_submit_broken_binary`, `streaming_submit_converged_stopped`,
    // `streaming_submit_happy_path`) were removed in step 01-03e3
    // per single-cut greenfield discipline alongside the deleted
    // `SubmitEvent::Converged*` variants. The Service-kind dispatch
    // wiring is covered end-to-end by
    // `overdrive-control-plane::tests::acceptance::service_submit_dispatch_wiring`
    // (S-SHCP-WIRE-09 through WIRE-15).

    // workload-kind-discriminator slice 05 — Schedule kind submit /
    // alloc-status render surface + IntentStore persistence, with
    // KPI K5 byte-equal deferral URL across surfaces. Per ADR-0047
    // §1, §3 + slice 05 spec.
    mod deploy_schedule;

    // Slice 03 step 03-02 — S-CLI-03 Tier 3 jq-pipeline-equivalent:
    // a pipe-redirected stdout (non-TTY) without --detach MUST
    // auto-select the JSON-ack lane and emit a single parseable JSON
    // object whose `spec_digest` is 64 lowercase-hex chars. CLAUDE.md
    // forbids `Command::spawn`, so this is the in-process equivalent
    // of the shell pipeline; see file rustdoc for the full mapping.
    mod submit_jq_pipeline;

    // workload-kind-discriminator slice 03 — kind-aware workload-describe
    // Job render. KPI K3 byte-equality between rendered Exit column
    // and persisted exit_code (S-03-08 proptest 1024 cases). Per
    // step 02-02 acceptance criteria + ADR-0047 §1 / §4.
    mod workload_describe;

    // cgroup-fs-port step 01-06 — E2 walking-skeleton: composition root
    // probes RealCgroupFs BEFORE worker subsystem startup; on probe
    // failure emits `health.startup.refused` event and returns
    // `CliError::ProbeRefused`. Per ADR-0054 § Composition root wiring.
    mod serve_probe_refusal;
    // node-local-persistent-volume (GH #348, ADR-0314) — the volume pool boot gate.
    mod volume_boot_probe;
    // Gated behind `kvm-tests` by the file-level cfg, like its siblings.
    mod volume_survives;

    // public-ingress-gateway — the operator CLI against the production
    // handlers (S-PIG-36 on a gateway-disabled composition).
    mod public_ingress_gateway;

    // refuse-delete-of-a-routed-service: the CLI's mapping of the Route withdrawal
    // answers (US-RDR-1), against a scripted control plane.
    mod route_withdraw_error_mapping;

    // service-health-check-probes step 01-03e3-fix — CLI submit-side
    // dispatch routing. Closes the gap 01-03e3 missed: a Service-kind
    // TOML through `deploy_streaming` must route to the new
    // `deploy_streaming_service` (the `ServiceSubmitEvent` consumer),
    // and reach the ServiceSubmitEvent consumer.
    mod service_submit_streaming_cli_dispatch;

    // backend-instance-replacement slice 01 step 01-04 — the e2e
    // production-loop closer: `overdrive workload restart` driven as a
    // direct CLI handler-call against an in-process run_server through
    // the production POST /v1/workloads/:id/restart route.
    //   * S-BIR-CLI-RESTART-SUCCESS — declared workload (absent /stop) →
    //     RestartOutput with deterministic Restarted label.
    //   * S-BIR-CLI-RESTART-RESUMED — declared workload stopped via the
    //     production stop verb (present /stop) → RestartOutput with
    //     deterministic Resumed label.
    //   * S-BIR-CLI-RESTART-UNKNOWN — undeclared workload → typed 404 →
    //     non-zero exit code.
    mod workload_restart;

    // microvm-driver-cloud-hypervisor (GH #42) Slice 01 — the walking
    // skeleton: `[vm]`+`[job]` deploys through the same verb as every current workload,
    // a real Cloud Hypervisor VM boots, and the guest's real exit code
    // reaches `overdrive workload describe`. RED scaffold — DELIVER fills
    // one scenario at a time starting with S-VM-01. See
    // `docs/feature/microvm-driver-cloud-hypervisor/distill/test-scenarios.md`
    // § Slice 01 for the full scenario set; this file scaffolds US-VM-1's
    // five UAT scenarios (S-VM-01..05) only — the remaining Slice 01
    // AC-derived scenarios and Slices 02-05 are scaffolded by DELIVER at
    // the start of their own RED phase, per `distill/wave-decisions.md`
    // DWD-06.
    mod vm_walking_skeleton;
    // AC-09 named VM boot-failure vocabulary (DWD-24).
    //   * Step 03-05 / S-VM-34 — real serve + deploy + workload describe
    //     proof for an absent configured rootfs, including exact cause
    //     vocabulary and zero leaked allocation-scoped VM resources.
    //   * Step 03-06 / S-VM-33, S-VM-35, S-VM-36, S-VM-41 — the remaining
    //     four named Slice-02 causes across that same production path:
    //     a kernel deleted after composition, a hypervisor removed after
    //     composition, a guest that never beacons, and a kernel replaced
    //     with an image the host cannot load.
    mod vm_boot_failure_vocabulary;

    // microvm-driver-cloud-hypervisor step 02-03 (ADR-0083 §D7, brief.md
    // §105a, GH #42) — the Tier-3 suite for the `VmReclamation`
    // reconciler's two executors: S-VM-21/22/25 (both shapes)/23/30/81.
    // See the file's own module doc for the scenario map and the
    // cgroup-child-blocker fixture-construction rationale.
    mod vm_reclamation_tier3;

    // microvm-driver-cloud-hypervisor step 04-01 (AC-11, brief.md §105 /
    // feature-delta [D3], GH #42) — the operator-facing Tier-3 proof that
    // VM exit classification is guest-authoritative, never derived from the
    // hypervisor's own exit status: S-VM-42 (un-reported VMM death is a
    // crash, @mandatory:mutation_target / K1), S-VM-43 (host-killed
    // hypervisor restarts like a crash / K5), S-VM-44 (agent EXIT 0 is the
    // completed terminal), S-VM-45 (operator stop consumes no restart
    // budget). The classification chain (classify_vm_exit /
    // exit_observer::classify / WorkloadLifecycle restart-backoff) is REUSED
    // UNCHANGED; this file drives it end-to-end.
    mod vm_stop_restart_and_vmm_death;

    // microvm-driver-cloud-hypervisor step 06-01 (AC-17, US-VM-5, ADR-0082
    // §D2, GH #42) — the Tier-3 guest-observed vCPU-sizing proof:
    //   * S-VM-69 — cpu = '2' boots a guest reporting exactly 2 online
    //     CPUs, observed FROM INSIDE the guest (available_parallelism →
    //     exit code → beacon EXIT), never against VmConfig.vcpus.
    //   * S-VM-70 — cpu = '250m' (sub-core) floors at 1 online CPU and the
    //     allocation reaches Running.
    // Gated behind `kvm-tests` (real Cloud Hypervisor boot). The pure
    // derivation `@property` half (S-VM-73) lives in overdrive-core's
    // `tests/acceptance/vm_resources_derivation.rs`.
    mod vm_resources_sizing;

    // guest-stack-transparent-mtls-intercept (GH #222) — Tier-3 metal EGRESS
    // ATs (S-GTI-01..08 + S-GTI-12 teardown lock). Gated behind `kvm-tests` (real Cloud Hypervisor
    // boot; a netns cannot model "no host struct sock"). DISTILL RED
    // scaffolds — DELIVER drives them through `serve` + `deploy` +
    // `workload {describe,restart,stop}` and joins the module to
    // `host-kernel-shared`. See the module doc + `distill/test-scenarios.md`.
    mod guest_stack_mtls_egress;

    // netns-density-295 correctness-recovery proof over the `serve` lifetime
    // port (`commands::serve_lifetime`), in-process, native metal only:
    //   * §3.6 — the lifetime owner consumes the typed shared-network
    //     fail-stop request (selection, ten-second outer bound, status 1).
    mod serve_lifetime_fail_stop;
    mod serve_lifetime_support;

    // netns-density-295 vsock native-metal lanes through `overdrive serve` +
    // `overdrive deploy`: the walking skeleton (P6-S13, 14-01), the native
    // fault matrix (P6-S14, 14-02) and the density / fail-closed cells
    // (P6-S15, 14-05). Each file carries its own
    // `#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]`.
    mod vsock_density;
    mod vsock_fault_matrix;
    mod vsock_support;
    mod vsock_walking_skeleton;

    // operator-tcp-tunnel (US-OTT-1..4): `commands::tunnel::tunnel` with injected stdio against a
    // real `serve`. `_refusals` runs without a guest; the other three drive a real guest running
    // `tunnel-peer` and are gated behind `kvm-tests` by their file-level cfg.
    mod operator_tunnel_refusals;
    mod operator_tunnel_routing;
    mod operator_tunnel_session;
    mod operator_tunnel_support;
    mod operator_tunnel_teardown;
}
