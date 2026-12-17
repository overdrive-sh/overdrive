// pending-owner-api: Driver::await_end_observed (ADR-0380 contract C-2), added by the work that
// bounds `activate_guest_network`. The module below compiles only once the trait has the method;
// that work removes the gate on the next line and nothing else in this file.
#![cfg(any())]
//! The VM driver's end read is independent of the exit-event gate (feature
//! `guest-network-activation-bound`, ADR-0380 contract C-2, boundary scenario
//! "the exit read is independent of the gate").
//!
//! The shim's activation wait must learn that the VMM ended while the Running-confirmed gate is
//! still closed: the exit watcher parks at that gate after the guest report drains, and the shim
//! releases it only after activation. `Driver::await_end_observed` therefore resolves when the
//! watcher observed the end, without requiring or causing `release_for_exit_emission`, without
//! emitting, taking or reordering an `ExitEvent`, and without changing `status()`.
//!
//! Driven through the real `VmDriver` over `SimVmm` and the production beacon intake (the
//! established fixture of `netns_density_exec_release`): the VMM is killed at the `Vmm` port.
//! Oracle: the read's resolution, the exit receiver's emptiness, `status()`, and the exit event
//! that follows the gate's release. Evidence tier: layer 2, in-process, `host_pure`. The
//! real-VMM guest-placed variant of this obligation is reported as a fixture gap in
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md` (T-14).

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::panic,
    reason = "reasoned-pending acceptance bodies use exact diagnostics and real beacon fixtures"
)]

use std::sync::Arc;
use std::time::Duration;

use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverPayload, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::vm::config::{Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfinement, VmmIdentity};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::{SimCgroupAccounting, SimCgroupFs, SimVmm};
use overdrive_worker::VmDriver;
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use tempfile::TempDir;
use tokio::sync::mpsc::error::TryRecvError;

use super::support::BeaconHarness;

fn probe_runner(board: &Arc<overdrive_worker::GuestListenerBoard>) -> Arc<ProbeRunner> {
    Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::new(SimClock::new()),
        Arc::new(SimObservationStore::single_peer(
            NodeId::new("act-bound-end").expect("node id"),
            0,
        )) as Arc<dyn ObservationStore>,
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ))
}

fn layout(tmp: &TempDir) -> VmHostLayout {
    let kernel = tmp.path().join("vmlinuz");
    let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
    header[..4].copy_from_slice(b"\x7fELF");
    std::fs::write(&kernel, header).expect("stage kernel");
    std::fs::write(tmp.path().join("rootfs.img"), b"act-bound-rootfs").expect("stage rootfs");
    VmHostLayout {
        cgroup_root: tmp.path().join("cgroup"),
        run_dir_root: tmp.path().join("run"),
        clone_index_dir: tmp.path().join("clone-index"),
        clone_staging_dir: tmp.path().join("clone-staging"),
        arch: HostArch::X86_64,
        confinement: VmConfinement::confined(
            VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
            1024,
        ),
    }
}

fn spec(tmp: &TempDir, alloc: &AllocationId) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/act-bound").expect("SPIFFE ID"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: tmp.path().join("vmlinuz"),
            rootfs: tmp.path().join("rootfs.img"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: Some(super::support::transport(
            "100.95.0.2".parse().expect("guest address"),
            "100.95.0.1".parse().expect("gateway"),
            0,
        )),
    }
}

async fn yields() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

/// Boots the real driver over `SimVmm`, starts `name` (the guest reports READY, so `start`
/// returns Running with the exit-event gate closed) and returns everything the scenarios read.
async fn started(
    tmp: &TempDir,
    name: &str,
) -> (VmDriver, SimVmm, AllocationHandle, GuestNetworkExecWiring) {
    let wiring = GuestNetworkExecWiring::new(Arc::new(SimClock::new()));
    assert!(wiring.supervisor().open_after_boot());
    let vmm = SimVmm::new(Arc::new(SimClock::new()));
    let beacon = BeaconHarness::new(&vmm);
    let board = Arc::new(overdrive_worker::GuestListenerBoard::new());
    let driver = VmDriver::new(
        beacon.vmm(Arc::new(vmm.clone())),
        Arc::new(SimClock::new()),
        Arc::new(SimCgroupFs::new()),
        Arc::new(SimCgroupAccounting::new()),
        probe_runner(&board),
        wiring.gate(),
        layout(tmp),
        beacon.intake().await,
        board,
        None,
        Arc::new(overdrive_sim::SimVmHostState::new()),
        false,
    );
    let alloc = AllocationId::new(name).expect("allocation id");
    let assignment = spec(tmp, &alloc);
    let owned_driver = driver.clone();
    let owned_spec = assignment.clone();
    let start = tokio::spawn(async move {
        owned_driver
            .start(&owned_spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
    });
    let _guest = beacon.dial_ready(&assignment).await;
    let handle = start.await.expect("start joins").expect("READY admits the VM");
    (driver, vmm, handle, wiring)
}

/// A VMM killed while the exit-event gate is closed resolves the end read at once: no exit event
/// was emitted, the gate was not released, and `status()` is unchanged. The exit event follows
/// only when the gate is released.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn the_end_of_the_vmm_is_observed_while_the_exit_gate_is_still_closed() {
    let tmp = TempDir::new().expect("tempdir");
    let (driver, vmm, handle, _wiring) = started(&tmp, "act-bound-end-observed").await;
    let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");
    let status_before = driver.status(&handle).await.expect("status");
    assert_eq!(status_before, AllocationState::Running);

    let reader = {
        let driver = driver.clone();
        let handle = handle.clone();
        tokio::spawn(async move { driver.await_end_observed(&handle).await })
    };
    yields().await;
    assert!(!reader.is_finished(), "the VMM is up: its end is unresolved");

    assert!(vmm.kill(handle.pid.expect("the handle names the VMM")), "the VMM is killed");
    tokio::time::timeout(Duration::from_secs(1), reader)
        .await
        .expect("the end read resolves while the exit gate is closed")
        .expect("the read joins");
    yields().await;
    assert!(
        matches!(exits.try_recv(), Err(TryRecvError::Empty)),
        "no ExitEvent is emitted before the gate is released"
    );
    assert_eq!(
        driver.status(&handle).await.expect("status"),
        status_before,
        "the end read does not change status()"
    );

    driver.release_for_exit_emission(&handle).await;
    let event = tokio::time::timeout(Duration::from_secs(1), exits.recv())
        .await
        .expect("the exit event follows the gate's release")
        .expect("an exit event");
    assert_eq!(event.alloc, handle.alloc);
}

/// The read is a level: asked after the end was observed it resolves on its first poll, and for an
/// allocation the driver does not supervise (never started, stopped, reclaimed) it resolves on its
/// first poll too.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn the_end_read_is_a_level_and_resolves_for_an_unsupervised_allocation() {
    use futures::FutureExt;

    let tmp = TempDir::new().expect("tempdir");
    let (driver, vmm, handle, _wiring) = started(&tmp, "act-bound-end-level").await;
    assert!(vmm.kill(handle.pid.expect("the handle names the VMM")));
    tokio::time::timeout(Duration::from_secs(1), driver.await_end_observed(&handle))
        .await
        .expect("the end resolves");
    assert!(
        driver.await_end_observed(&handle).now_or_never().is_some(),
        "a level already true resolves on its first poll"
    );

    let stranger = AllocationHandle {
        alloc: AllocationId::new("act-bound-never-started").expect("id"),
        pid: None,
    };
    assert!(
        driver.await_end_observed(&stranger).now_or_never().is_some(),
        "an allocation the driver does not hold resolves on its first poll"
    );
}
