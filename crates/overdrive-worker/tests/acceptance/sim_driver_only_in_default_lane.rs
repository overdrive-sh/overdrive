//! US-02 Scenario 2.1 — Default lane uses `SimDriver`, no real processes.
//!
//! Default-lane fixture verifies that worker tests use `SimDriver`
//! (the in-memory `Driver` impl) and never spawn real processes.
//! PORT-TO-PORT: enters via the `Driver` driving port, asserts on
//! `AllocationHandle.pid` — `SimDriver` never sets a PID, so a
//! `Some(_)` would prove a real process was spawned.

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::path::PathBuf;
use std::sync::Arc;

use overdrive_core::id::{AllocationId, SpiffeId};
use overdrive_core::traits::driver::{
    AllocationSpec, Driver, DriverPayload, DriverType, Resources, VmPayload,
};
use overdrive_sim::adapters::driver::SimDriver;

#[tokio::test]
async fn default_lane_does_not_spawn_real_processes() {
    // Driving port — `Driver` trait, wired to `SimDriver`.
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));

    let spec = AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: AllocationId::new("alloc-default-lane").expect("valid alloc id"),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/payments")
            .expect("valid spiffe id"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/sleep".to_owned(),
            args: vec![],
            kernel: PathBuf::from("/nonexistent/kernel"),
            rootfs: PathBuf::from("/nonexistent/rootfs"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        // transparent-mtls-enrollment step 04-01 (JOIN-4/JOIN-6): off the
        // mTLS-composed boot gate — no provisioned netns/veth.
        transport: None,
    };

    // Action — enter through the driving port.
    let handle = driver
        .start(&spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect("SimDriver::start succeeds");

    // Observable outcome — SimDriver never assigns a PID. If this
    // ever returns `Some(_)`, a real process was spawned in the
    // default lane and the @real-io / default-lane separation has
    // collapsed.
    assert!(
        handle.pid.is_none(),
        "default-lane fixture must not spawn real processes; got pid {:?}",
        handle.pid
    );
    assert_eq!(handle.alloc, spec.alloc);
}
