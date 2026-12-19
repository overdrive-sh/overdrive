//! Workload declarations for fixtures that write allocation rows below the
//! submit handler.
//!
//! In production every allocation row belongs to a declared workload: the submit
//! handler writes the body, kind, revision and head in one transaction before any
//! reconciler can place an allocation. A reader that scopes a workload's rows by
//! its head finds none for an id with no head, so a fixture that seeds rows for
//! an id declares that id first. Declaring the same spec again writes nothing.

use overdrive_core::aggregate::{
    DriverInput, Job, JobSpecInput, ResourcesInput, Service, VmInput, WorkloadIntent,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::intent_store::IntentStore;

fn vm(command: &str) -> DriverInput {
    DriverInput::Vm(VmInput {
        volume: None,
        command: command.to_owned(),
        args: Vec::new(),
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: false,
    })
}

const fn resources() -> ResourcesInput {
    ResourcesInput { cpu: CpuQuantity::from_millis(100), memory: ByteSize::new(128 * 1024 * 1024) }
}

/// Declare the Job `id` as the submit handler does.
pub async fn declare_job<S: IntentStore + ?Sized>(store: &S, id: &str) {
    let job = Job::from_submit(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: vm("/bin/sleep"),
    })
    .expect("valid job spec");
    declare_workload(store, &WorkloadIntent::Job(job)).await;
}

/// Declare the Service `id` (one TCP listener on 8080) as the submit handler does.
pub async fn declare_service<S: IntentStore + ?Sized>(store: &S, id: &str) {
    let service = Service::from_submit(ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: vm("/bin/serve"),
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
        startup_probes: Vec::new(),
        readiness_probes: Vec::new(),
        liveness_probes: Vec::new(),
    })
    .expect("valid service spec");
    declare_workload(store, &WorkloadIntent::Service(service)).await;
}

/// A declared head whose floor owns every attempt index: the head a stream or
/// reader scopes allocation rows by when the fixture seeds rows below the
/// submit handler without declaring the workload.
pub fn floor_zero_head() -> overdrive_core::aggregate::lineage::WorkloadHead {
    use overdrive_core::aggregate::lineage::{AllocFloor, LifecyclePhase, WorkloadHead};
    WorkloadHead {
        generation: 1,
        revision: overdrive_core::id::ContentHash::of(b"floor-zero"),
        phase: LifecyclePhase::Declared,
        alloc_floor: AllocFloor::ZERO,
    }
}
