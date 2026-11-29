//! Overdrive worker subsystem — `VmDriver`, workload-cgroup management,
//! and the boot-time `node_health` row writer.
//!
//! Per ADR-0029, the worker subsystem is its own crate (class
//! `adapter-host`) so that the boundary between the control-plane and
//! the worker is enforced at compile time. The control-plane crate
//! sees only the `Driver` trait surface (from `overdrive-core`); the
//! impl is plugged in by the binary at `AppState` construction time.
//!
// `forbid(unsafe_code)` is intentionally NOT set: `Driver::stop` on
// Linux invokes `libc::kill(pid, SIGTERM)`, which requires `unsafe`.
// Per `.claude/rules/development.md`, the worker crate is class
// `adapter-host` — host-OS interaction is its raison d'être. The
// workspace-wide `unsafe_op_in_unsafe_fn = deny` lint still requires
// every `unsafe { ... }` block to be explicit, with a `// SAFETY:`
// comment documenting the precondition.
#![deny(unsafe_op_in_unsafe_fn)]
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]

// netns-density-295 DG-4 (D17) — `BeaconIntake`, the node's bound beacon
// listener over the core `BeaconIo` port.
pub mod beacon_intake;
pub mod cgroup_manager;
pub mod guest_listener_board;
// transparent-mtls-host-socket (D-MTLS-14, GH #26; step 06-02, SD-1(a)) —
// the worker's intercept-install + leg-acquire role: the IP_TRANSPARENT
// leg-C listener, the inbound nft-TPROXY install (+ ip rule/route
// companions) with RAII teardown, and the outbound/inbound leg-acquire that
// builds the `InterceptedConnection` for `MtlsEnforcement::enforce`.
pub mod mtls_intercept;
// mtls-intercept-install-fault-seam (GH #250, ADR-0076) — the per-alloc
// intercept-INSTALL driven port (`MtlsIntercept`), its RAII guard marker
// trait (`InterceptGuard`), and the production `HostMtlsIntercept` binding.
// Makes the three privileged install primitives `start_alloc` performs
// substitutable at the composition root.
pub mod mtls_intercept_port;
// transparent-mtls-host-socket (D-MTLS-16 / D-MTLS-17, GH #26; step 06-03) —
// the (β) worker-side mTLS intercept-and-enforce lifecycle component the
// action-shim fires alongside the driver hooks. Held by `AppState` as
// `Option<Arc<MtlsInterceptWorker>>`.
pub mod mtls_intercept_worker;
pub mod node_health;
// SCAFFOLD: true — service-health-check-probes feature.
// ProbeRunner subsystem per ADR-0054 §2. Lands GREEN across slices
// 01 (TCP / Earned Trust), 02 (HTTP), 03 (Exec).
pub mod probe_runner;
// microvm-driver-cloud-hypervisor (GH #42), step 01-07 — `VmDriver`,
// the `Driver` implementation over `Arc<dyn Vmm>` (ADR-0082 §§D3-D4).
pub mod vm_driver;

pub use beacon_intake::{BeaconIntake, BeaconIntakeError};
pub use cgroup_manager::{CgroupManager, CgroupPath};
pub use guest_listener_board::GuestListenerBoard;
pub use node_health::{
    NodeConfig, NodeHealthWriteError, NodeSectionError, parse_node_section, resolve_node_id,
};
pub use vm_driver::{BeaconObservation, VmDriver, VmHostLayout};

use std::sync::Arc;

use overdrive_core::id::NodeId;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::observation_store::ObservationStore;

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);

/// Worker-startup boundary per ADR-0029.
///
/// Performs every step the worker subsystem needs to "be started"
/// before the control-plane accepts traffic. Phase 1 single-purpose:
/// writes the local node's `NodeHealthRow` to the `ObservationStore`
/// per ADR-0025 step 5.
///
/// The helper exists as the contract-boundary entry point so the
/// control-plane composition root (`run_server_with_obs_and_driver`)
/// only knows the worker subsystem by its `start_local_node` driving
/// port — never by the internal `node_health` module's helpers. Phase
/// 2+ additions (heartbeat reconciler scheduling, capacity probe,
/// driver-readiness handshake) extend this function without changing
/// the boundary.
///
/// `Clock` is required at construction per
/// `.claude/rules/development.md` § "Port-trait dependencies": the
/// caller injects the host or sim implementation explicitly so tests
/// cannot silently inherit wall-clock behaviour by forgetting to
/// override.
///
/// # Errors
///
/// Returns the typed [`NodeHealthWriteError`] from the inner writer
/// when the region or the obs-store write fails. The
/// composition root converts via `#[from]` into the top-level
/// `ControlPlaneError::NodeHealthWrite` variant — never flattened to
/// `Internal(String)` per `.claude/rules/development.md` § "Never
/// flatten a typed error to `Internal(String)` at a composition
/// boundary".
pub async fn start_local_node(
    obs: &Arc<dyn ObservationStore>,
    node_id: NodeId,
    config: &NodeConfig,
    clock: &Arc<dyn Clock>,
) -> Result<(), NodeHealthWriteError> {
    node_health::write_node_health_row(obs, node_id, config, clock).await
}
