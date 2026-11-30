//! ADR-0366 gate G-1 input — `WorkloadIntent::requests_nested_virtualization` over the VM driver
//! declaration, for every workload kind that can be submitted.
//!
//! Driving port: the pure predicate on the intent aggregate. Evidence layer 1 (pure).

use overdrive_core::aggregate::{
    DriverInput, Job, JobSpecInput, ResourcesInput, Service, VmInput, WorkloadIntent,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use proptest::prelude::*;

fn job(nested: bool) -> Job {
    Job::from_submit(JobSpecInput {
        id: "probe".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            command: "/bin/probe".to_owned(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            volume: None,
            nested_virtualization: nested,
        }),
    })
    .expect("a valid VM job spec")
}

fn service(nested: bool) -> Service {
    let job = job(nested);
    Service {
        id: job.id,
        replicas: job.replicas,
        resources: job.resources,
        driver: job.driver,
        listeners: vec![],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

/// A plain VM Job does not request nesting; an opted-in one does.
#[test]
fn a_job_requests_nesting_exactly_when_its_vm_opts_in() {
    assert!(!WorkloadIntent::Job(job(false)).requests_nested_virtualization());
    assert!(WorkloadIntent::Job(job(true)).requests_nested_virtualization());
}

/// The predicate is not per kind: a Service reads the same declaration.
#[test]
fn a_service_requests_nesting_exactly_when_its_vm_opts_in() {
    assert!(!WorkloadIntent::Service(service(false)).requests_nested_virtualization());
    assert!(WorkloadIntent::Service(service(true)).requests_nested_virtualization());
}

/// For either kind and either flag value, the predicate equals the flag.
#[test]
fn property_the_predicate_equals_the_declared_flag() {
    let config =
        ProptestConfig { cases: 16, failure_persistence: None, ..ProptestConfig::default() };
    proptest!(config, |(as_job in any::<bool>(), nested in any::<bool>())| {
        let intent = if as_job {
            WorkloadIntent::Job(job(nested))
        } else {
            WorkloadIntent::Service(service(nested))
        };
        prop_assert_eq!(intent.requests_nested_virtualization(), nested);
    });
}
