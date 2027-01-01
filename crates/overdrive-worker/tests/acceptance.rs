//! Acceptance-test entrypoint for `overdrive-worker`.
//!
//! Default-lane tests only — pure-Rust, in-process. Runs on every
//! `cargo nextest run -p overdrive-worker` invocation without
//! `--features integration-tests`. Real-process / real-cgroup tests
//! live under `tests/integration/`.

#![allow(clippy::expect_used)]
#![allow(clippy::unwrap_used)]

use overdrive_testing::overdrive_test_default;

overdrive_test_default!(host_pure);

mod acceptance {
    // Shared `VmDriver` beacon-intake / guest-transport fixtures (GH #295
    // vsock attachment cut): the simulated guest side of the node beacon
    // intake and the claimed-CID transport handoff.
    mod support;

    mod cgroup_manager;
    // nested-virtualization-for-vm-workloads (US-NV-0): the `[node]` section parser.
    mod node_section_parser;
    // `cgroup_path_roundtrip` / `cgroup_path_validation` RELOCATED to
    // `overdrive-core/tests/acceptance/` (review remediation, step 01-01
    // F6) — `CgroupPath` itself lives in `overdrive_core::cgroup`
    // (ADR-0082 §D2, gap 1, GH #42); testing it only through this crate's
    // re-export left a scoped `-p overdrive-core` mutation run blind to
    // the `FromStr` rejection killers.
    mod sim_cgroup_fs;
    mod sim_driver_only_in_default_lane;

    // service-health-check-probes — Tier 1 acceptance (Sim adapters)
    // for the ProbeRunner subsystem per ADR-0054. Slices 01 / 02 / 03.
    // RED scaffolds — production bodies land in DELIVER.
    mod probe_runner_http_outcome;
    // D14 item 3 (S-53) — the guest-listener probe task's startup rows.
    mod guest_listener_probe_rows;
    // D13 item 10 (S-50, S-51, S-52) — the host-side board of reported listeners.
    mod guest_listener_board;
    // GAP-7 closure — `ProbeRunner::start_alloc` spawns per-descriptor
    // supervised tick tasks. See
    // `.context/01-03-structural-gap-audit.md` GAP-7.
    mod probe_runner_supervised_tick;
    mod probe_runner_tcp_outcome;
    // service-kind-vm-workloads (GH #257) — registration-time target
    // projection and VmDriver hook delegation. Test-only RED scaffolds;
    // production API remains exactly the accepted ADR-0090 shape.
    mod service_kind_vm_workloads;
    // GH #295 (S-ND295-28) — deterministic real-`VmDriver` EXEC-release
    // schedules through the gate-coupled seven-arg constructor: recovery
    // waits without taking the pending EXEC, claim-before-detection
    // cancellation leaves no second writer, and FailStop wakes the waiter
    // without writing EXEC. Authored in its live home at
    // `tests/acceptance/netns_density_exec_release.rs`; visible after the
    // F-01 seven-argument constructor cut, while every body remains a
    // reasoned `#[ignore]` pending the later worker-release activation step.
    mod netns_density_exec_release;
    // guest-network-activation-bound (ADR-0380 C-2): pending the trait method it names; the
    // file's first line is the gate.
    mod vm_driver_end_observed;
    // restart-history-across-replacement (D13, D18) — a stop's exit event and the publication order.
    mod vm_driver_stop_event;
    // microvm-driver-cloud-hypervisor (GH #42), step 01-07 — S-VM-76 +
    // crafter-authored race-arm examples against SimVmm (ADR-0082
    // §§D3-D4).
    mod vm_driver_stop_totality;
    // node-local-persistent-volume (GH #348): ADR-0348 stuck-VM stop, ADR-0351/0352 scope ownership.
    mod vm_driver_scope_single_remover;
    mod vm_driver_stop_unreaped;
    // Step 03-05 (DWD-24) — typed VmDriver start-failure join: structured
    // cause selection, verbatim diagnostics, early-exit/deadline facts,
    // initial/restart parity, and allocation-scoped cleanup.
    mod vm_driver_start_failure_contract;
    // node-local-persistent-volume (GH #348): the launch path's volume gates.
    mod launch_supersession;
    mod node_volume_launch;
    // Step 03-09 (DWD-26 / ADR-0083 §§D3f-D3h) — S-VM-85: the clone-index
    // link outlives the clone it points at, on every interleaving.
    // Component-scope acceptance against SimVmm over a real filesystem
    // (no guest boot), the same ADR-0082 §D4 carve-out as S-VM-76.
    // RED scaffold — production body lands in DELIVER.
    mod vm_driver_clone_index;
    // netns-density-295 DG-4 / QPROJ-4 (D17) — the node beacon intake over
    // the core `BeaconIo` port (`SimBeaconIo`) and `VmDriver::beacon_observation`.
    mod vsock_beacon_intake;
}
