//! How a node composes (or refuses to compose) its VM driver at boot: a host without
//! `cloud-hypervisor` boots with no VM entry and classifies a VM deploy naming the missing capability; a
//! VMM whose capability probe fails refuses the boot; a VMM whose staging directory is genuinely not
//! reflink-capable refuses the boot through an executed `FICLONE` (S-VM-12, S-VM-13, S-VM-75).
//!
//! # Owner path, stimulus, oracle
//!
//! The production `run_server` over the `NodeAdapters` bundle. The stimulus of the first test is a real
//! `PATH` without `cloud-hypervisor` while the node boots, then a VM deploy through the operator API.
//! The second replaces the VMM (and its coupled beacon) with a `SimVmm` armed with a capability-flag probe
//! fault; the third replaces it with a real `CloudHypervisorVmm` whose image directory is a tmpfs. Oracle:
//! the allocation row the first node describes, and, for the two refused boots, the `Display` of the typed
//! `ControlPlaneError` `run_server` returns (the composition wording lives on that type; the CLI wrapper
//! adds only the endpoint framing).
//!
//! # Tier and placement
//!
//! Tier 3, a real in-process serve in a guest, example-only (Mandate 11). The first test hides the host's real
//! `cloud-hypervisor` and the third boots a real Cloud Hypervisor probe, so both need `kvm-tests`.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use overdrive_control_plane::error::{ControlPlaneError, VmmBootError};
use overdrive_control_plane::run_server;
use overdrive_core::traits::vmm::VmmProbeError;
use overdrive_sim::{SimVmm, SimVmmProbeFault};
use overdrive_testing::overdrive_test;

use super::node_adapters::{VmPorts, node_adapters_with_vm, test_config};

/// The data and operator-config directories of one node under `tmp`.
fn node_dirs(tmp: &Path) -> (PathBuf, PathBuf) {
    let data_dir = tmp.join("data");
    let config_dir = tmp.join("conf");
    for dir in [&data_dir, &config_dir] {
        std::fs::create_dir_all(dir).expect("create the node's directory");
    }
    (data_dir, config_dir)
}

/// Boots `run_server` with the VM driver's ports replaced by `ports`, and returns what the boot answered.
async fn boot_refused(tmp: &Path, ports: VmPorts) -> ControlPlaneError {
    let (data_dir, config_dir) = node_dirs(tmp);
    let config = test_config(data_dir, config_dir);
    let adapters = node_adapters_with_vm(&config, ports);
    match run_server(config, adapters).await {
        Ok(_handle) => panic!("the boot must be REFUSED, but the node came up"),
        Err(error) => error,
    }
}

/// S-VM-12 runs a real `which cloud-hypervisor` and boots against the host's own `PATH`, so it
/// needs a host that has the hypervisor installed: `kvm-tests`.
#[cfg(feature = "kvm-tests")]
mod cloud_hypervisor_absent {
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    use overdrive_control_plane::api::AllocStateWire;
    use overdrive_control_plane::run_server;
    use overdrive_core::TransitionReason;
    use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use overdrive_core::id::AllocationId;
    use overdrive_testing::overdrive_test;
    use serial_test::serial;

    use super::super::node::{Node, deploy_job};
    use super::super::node_adapters::{node_adapters, test_config};

    /// A `[vm]` Job whose artifacts are named but never read: the claim under test is decided before any
    /// artifact is opened.
    fn vm_job_naming(id: &str, kernel: &Path, rootfs: &Path) -> JobSpecInput {
        JobSpecInput {
            id: id.to_owned(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(500),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/sbin/exit0".to_owned(),
                args: vec![],
                kernel: kernel.display().to_string(),
                rootfs: rootfs.display().to_string(),
                nested_virtualization: false,
            }),
        }
    }

    /// Every directory in `PATH` EXCEPT the one containing `cloud-hypervisor`. "A host with no
    /// cloud-hypervisor binary installed" is this real `PATH`-resolution fact: `cloud-hypervisor` genuinely
    /// cannot be `exec`'d by this process while the mutation lasts.
    fn path_without_cloud_hypervisor() -> String {
        let ch_dir = Command::new("which")
            .arg("cloud-hypervisor")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .and_then(|resolved| Path::new(&resolved).parent().map(Path::to_path_buf))
            .expect(
                "cloud-hypervisor must be resolvable via `which` on this host before we can hide it",
            );

        std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .filter(|dir| Path::new(dir) != ch_dir.as_path())
            .collect::<Vec<_>>()
            .join(":")
    }

    /// S-VM-12 — cloud-hypervisor absent: the node boots with no `Vm` entry in the driver registry, and a
    /// subsequent `[vm]` deploy is not silently accepted-and-hung: it is classified `Failed`, naming the
    /// absent capability, not a parse error.
    ///
    /// **Honest scope note.** This proves the shipped dispatch-time fallback (the action shim's
    /// `drivers.get(driver_kind) -> None` arm): the deploy is ACCEPTED at admission and the allocation goes
    /// Pending to Failed at scheduling/dispatch time. It does not prove a hard admission-time rejection.
    ///
    /// ```gherkin
    /// Given a host with no cloud-hypervisor binary installed
    /// When the node boots and Ana deploys a [vm] spec
    /// Then the node boots and the deploy is accepted
    /// And the allocation is Failed, naming that no vm driver is composed on this node
    /// ```
    #[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[serial(env)]
    async fn vm_absent_boots_node_with_no_vm_entry_and_classifies_deploy_naming_capability() {
        let tmp = tempfile::Builder::new()
            .prefix("vm-absent-")
            .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
            .expect("tempdir on the staging root");
        let (data_dir, config_dir) = super::node_dirs(tmp.path());
        let config = test_config(data_dir, config_dir.clone());

        let original_path = std::env::var_os("PATH");
        let broken_path = path_without_cloud_hypervisor();
        // SAFETY: `#[serial(env)]` guarantees exclusive access to `PATH` for the duration of this test.
        unsafe {
            std::env::set_var("PATH", &broken_path);
        }
        let adapters = node_adapters(&config);
        let booted = run_server(config, adapters).await;
        // SAFETY: restoring the pre-test PATH, still inside the `#[serial(env)]` window. The composition
        // root's discover and probe already ran inside the `run_server(..).await` above, so the driver
        // registry is fully decided by the time it returns; the deploy below never reads `PATH`.
        unsafe {
            match &original_path {
                Some(p) => std::env::set_var("PATH", p),
                None => std::env::remove_var("PATH"),
            }
        }
        let handle = booted.unwrap_or_else(|error| {
            panic!("a node with no cloud-hypervisor installed must still boot: {error}")
        });
        let node = Node::attach(handle, &config_dir).await;

        let id = "vm-absent";
        deploy_job(
            &node,
            id,
            vm_job_naming(id, &tmp.path().join("kernel"), &tmp.path().join("rootfs.ext4")),
            "deploy of a [vm] spec must be ACCEPTED at admission even when no Vm driver is composed \
             (SD-5: capability absence is not a parse error)",
        )
        .await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let row = loop {
            let snapshot = node.describe(id).await;
            if let Some(row) = snapshot.rows.first()
                && matches!(row.state, AllocStateWire::Failed | AllocStateWire::Terminated)
            {
                break row.clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a [vm] deploy on a node with NO Vm driver entry must reach a terminal state (never \
                 hang Pending forever); last snapshot: {:?}",
                snapshot.rows.first(),
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        assert_eq!(
            row.state,
            AllocStateWire::Failed,
            "a [vm] deploy on a node with NO Vm driver entry must reach Failed (never silently \
             succeed), got {:?}",
            row.state,
        );
        let reason_text =
            row.reason.as_ref().map(TransitionReason::human_readable).unwrap_or_default();
        assert!(
            reason_text.contains("vm")
                && reason_text.contains("no")
                && reason_text.contains("composed"),
            "the classification must NAME the absent capability (\"no vm driver composed on this \
             node\"), not a generic/unnamed failure -- got reason={:?}",
            row.reason,
        );

        node.shutdown().await.expect("clean shutdown");
    }

    /// S-VM-82 — a `[job]` + `[vm]` deploy to a booted node whose VM capability probe did not pass
    /// reaches `Failed` with a cause that NAMES the absent VM capability and WHERE the specific probe
    /// reason was recorded, instead of a bare internal-shaped error. The class stays
    /// `DriverInternalError` (no variant is minted); only the registry-miss detail carries the
    /// capability naming and the boot-log pointer.
    ///
    /// Message-actionability only: S-VM-12 owns that the node boots, the deploy is admitted and the
    /// allocation fails. The node is produced the same way, by hiding `cloud-hypervisor` from `PATH`
    /// across the composition root's synchronous discover and probe. That exercises capability
    /// ABSENCE, not a probe that ran and FAILED; the registry-miss arm cannot distinguish them.
    ///
    /// ```gherkin
    /// Given the node booted on a host where the VM capability probe does not pass
    /// When Ana deploys a [job] + [vm] spec
    /// Then the allocation is Failed and the cause names the absent VM capability and where the
    ///   specific probe reason was recorded
    /// And the cause is the existing unclassified cause, no variant minted
    /// ```
    /// CONTRACT_SHAPE: bounded-change.
    #[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[serial(env)]
    async fn absent_vm_capability_names_what_is_missing_not_an_internal_platform_error() {
        /// The phrase that names WHAT is missing.
        const ABSENT_CAPABILITY_PHRASE: &str = "vm capability probe did not pass";
        /// The pointer to WHERE the specific probe reason was recorded: the startup-log event
        /// `compose_vm_driver` emits.
        const RECORDED_REASON_POINTER: &str = "driver.vm.not_composed";
        /// The unclassified cause's wording prefix.
        const UNCLASSIFIED_LABEL: &str = "driver internal error";

        // Test integrity: neither phrase may already be part of the unclassified label, or the
        // containment checks below would pass for free.
        assert!(!UNCLASSIFIED_LABEL.contains(ABSENT_CAPABILITY_PHRASE));
        assert!(!UNCLASSIFIED_LABEL.contains(RECORDED_REASON_POINTER));

        let tmp = tempfile::Builder::new()
            .prefix("vm-no-capability-")
            .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
            .expect("tempdir on the staging root");
        let (data_dir, config_dir) = super::node_dirs(tmp.path());
        let config = test_config(data_dir.clone(), config_dir.clone());

        let original_path = std::env::var_os("PATH");
        let broken_path = path_without_cloud_hypervisor();
        // SAFETY: `#[serial(env)]` guarantees exclusive access to `PATH` for the duration of this test.
        unsafe {
            std::env::set_var("PATH", &broken_path);
        }
        let adapters = node_adapters(&config);
        let booted = run_server(config, adapters).await;
        // SAFETY: restoring the pre-test PATH, still inside the `#[serial(env)]` window. The composition
        // root's discover and probe already ran inside the `run_server(..).await` above; the deploy below
        // never reads `PATH`.
        unsafe {
            match &original_path {
                Some(p) => std::env::set_var("PATH", p),
                None => std::env::remove_var("PATH"),
            }
        }
        let handle = booted.unwrap_or_else(|error| {
            panic!("a node with no cloud-hypervisor installed must still boot: {error}")
        });
        let node = Node::attach(handle, &config_dir).await;

        // The artifact paths are inert: with no `Vm` entry the action shim's `drivers.get(..) ->
        // None` arm fires at dispatch, before any driver runs, so neither is ever opened.
        let kernel = tmp.path().join("kernel");
        let rootfs = tmp.path().join("rootfs.ext4");
        let id = "vm-no-capability";
        deploy_job(
            &node,
            id,
            vm_job_naming(id, &kernel, &rootfs),
            "deploy of a [vm] spec must be ACCEPTED even when no Vm driver is composed",
        )
        .await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let row = loop {
            let snapshot = node.describe(id).await;
            if let Some(row) = snapshot.rows.first()
                && row.state == AllocStateWire::Failed
            {
                break row.clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a [vm] deploy on a node with NO Vm driver entry must reach Failed; last row: {:?}",
                snapshot.rows.first(),
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let alloc = AllocationId::new(&row.alloc_id).expect("server allocation id is valid");
        let reason =
            row.reason.clone().expect("a failed VM allocation must carry a structured reason");
        let detail = row.error.clone().expect("the registry-miss detail must be preserved");

        // No variant is minted: the registry miss is the EXISTING unclassified cause carrying its
        // enriched detail.
        assert_eq!(
            reason,
            TransitionReason::DriverInternalError { detail: detail.clone() },
            "S-VM-82: a registry miss must be the EXISTING unclassified cause, no TransitionReason \
             variant minted",
        );
        assert!(
            detail.contains(ABSENT_CAPABILITY_PHRASE),
            "S-VM-82: the detail must NAME the absent VM capability: {detail}",
        );
        assert!(
            detail.contains(RECORDED_REASON_POINTER),
            "S-VM-82: the detail must point at WHERE the specific probe reason was recorded \
             ({RECORDED_REASON_POINTER:?}): {detail}",
        );

        // A dispatch-time registry miss runs no driver, so it leaks nothing.
        super::super::vm_start_failure_classification::assert_no_allocation_scoped_vm_residue(
            &alloc, &rootfs, &data_dir,
        );

        node.shutdown().await.expect("clean shutdown");
    }
}

/// S-VM-13 — cloud-hypervisor present but a capability the host cannot supply is missing: the node
/// refuses to boot, naming the probe. Injected through the `NodeAdapters` bundle's VM ports (ADR-0219,
/// `Required`; ADR-0083 §D8): a `SimVmm` carrying a capability-flag probe fault declares "cloud-hypervisor
/// IS present", so the composition root's hard refusal fires, never the capability-absence soft skip of
/// S-VM-12. This fault class has no genuinely lying real host in the test envelope, so the injection is
/// the sanctioned mechanism.
///
/// ```gherkin
/// Given a cloud-hypervisor whose capability probe reports the Landlock LSM absent
/// When the node boots
/// Then the boot is refused with an error naming the probe failure and Landlock
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_capability_flag_probe_failure_injected_via_vmm_override_refuses_boot() {
    let tmp = tempfile::Builder::new()
        .prefix("vm-probe-fault-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the staging root");
    let sim_vmm = SimVmm::new(Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    sim_vmm.inject_probe_failure(SimVmmProbeFault::LandlockLsmAbsent);
    let beacon = Arc::new(overdrive_sim::adapters::SimBeaconIo::new(sim_vmm.clone()));

    let error = boot_refused(tmp.path(), VmPorts { vmm: Arc::new(sim_vmm), beacon }).await;

    assert!(
        matches!(
            error,
            ControlPlaneError::VmmBoot(VmmBootError::Probe {
                source: VmmProbeError::LandlockLsmAbsent { .. }
            })
        ),
        "the refusal must be the typed Landlock-absent probe failure, got: {error:?}"
    );
    let rendered = error.to_string();
    assert!(
        rendered.contains("VM driver probe refused") && rendered.contains("Landlock"),
        "the boot refusal must surface a message naming the probe failure, mirroring \
         MtlsEnforcement::probe's refusal shape -- got: {rendered}"
    );
}

/// S-VM-75 — cloud-hypervisor present, capability flags all satisfied, but the VM staging directory is
/// genuinely non-reflink: the node refuses to boot via an EXECUTED `FICLONE` ioctl, never an fstype string
/// comparison. A REAL `CloudHypervisorVmm` is pointed (through its test-only `with_image_dir`) at a real
/// tmpfs directory under `/dev/shm`, and injected through the same VM ports S-VM-13 uses; the seam is
/// `Arc<dyn Vmm>`, adapter-agnostic.
///
/// ```gherkin
/// Given a cloud-hypervisor whose image directory is a tmpfs
/// When the node boots
/// Then the boot is refused with an error naming that reflink is unsupported
/// ```
#[cfg(feature = "kvm-tests")]
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_non_reflink_staging_directory_refuses_boot_via_executed_ficlone() {
    let tmp = tempfile::Builder::new()
        .prefix("vm-non-reflink-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the staging root");
    let non_reflink_dir = tempfile::Builder::new()
        .prefix("overdrive-vm-ws-s-vm-75-")
        .tempdir_in("/dev/shm")
        .expect("create a tmpfs probe-image-dir under /dev/shm (guaranteed tmpfs on Linux)");
    let real_vmm_non_reflink = overdrive_host::CloudHypervisorVmm::new()
        .with_image_dir(non_reflink_dir.path().to_path_buf());

    // The probe refuses before the beacon is bound; the production beacon port pairs with the real VMM
    // (DG-4: a VMM and its beacon travel together).
    let error = boot_refused(
        tmp.path(),
        VmPorts {
            vmm: Arc::new(real_vmm_non_reflink),
            beacon: Arc::new(overdrive_host::beacon_io::VsockBeaconIo::new()),
        },
    )
    .await;

    assert!(
        matches!(
            error,
            ControlPlaneError::VmmBoot(VmmBootError::Probe {
                source: VmmProbeError::ReflinkUnsupported { .. }
            })
        ),
        "the refusal must be the typed reflink-unsupported probe failure, got: {error:?}"
    );
    let rendered = error.to_string();
    assert!(
        rendered.contains("VM driver probe refused") && rendered.contains("reflink"),
        "the boot refusal must name ReflinkUnsupported -- got: {rendered}"
    );
}
