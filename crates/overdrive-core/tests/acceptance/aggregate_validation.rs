//! Acceptance scenarios for phase-1-control-plane-core step 01-02 —
//! validating constructors reject malformed specs with structured
//! [`AggregateError`] before any archival attempt.
//!
//! Covers the §2.2 error-boundary scenarios from
//! `docs/feature/phase-1-control-plane-core/distill/test-scenarios.md`:
//!
//! * Scenario — Node construction rejects zero-byte memory capacity.
//! * Scenario — Job construction rejects a zero-replica count (field +
//!   value echoed in the message).
//! * Scenario — Job construction rejects a malformed `WorkloadId` before any
//!   archive attempt (pass-through via `AggregateError::Id(..)`).
//!
//! Also pins:
//!
//! * `Node::new` rejects forbidden chars in id / empty region via the
//!   same `#[from]` pass-through shape.
//! * `Allocation::new` rejects forbidden chars in each of its three
//!   id fields independently.
//! * Structural invariant — on the `Err` branch no `Job` / `Node` /
//!   `Allocation` value is constructed (the return type is `Result`,
//!   which makes archival-on-invalid unrepresentable).
//!
//! Per ADR-0015 §1 `ControlPlaneError::Aggregate(_)` will wrap these
//! variants via `#[from]` to surface as HTTP 400 in Slice 3 — the
//! variant shape pinned here is the one the HTTP layer consumes, so
//! these tests also defend the downstream contract.

// `expect` / `expect_err` are the standard idiom in test code — a panic
// with a message is exactly what you want when a precondition fails.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

use overdrive_core::aggregate::{
    AggregateError, Allocation, AllocationSpecInput, DriverInput, Job, JobSpecInput, Node,
    NodeSpecInput, ResourcesInput, Service,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::IdParseError;

// ---------------------------------------------------------------------------
// Job: zero replicas → Validation { field: "replicas", message contains "0" }
// ---------------------------------------------------------------------------

#[test]
fn job_from_spec_rejects_zero_replicas_with_validation_variant_naming_replicas_field_and_including_value_0_in_message()
 {
    // Given a Job spec whose replicas field is zero.
    let spec = JobSpecInput {
        id: "payments".to_string(),
        replicas: 0,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(2000),
            memory: ByteSize::new(4 * 1024 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    };

    // When Ana calls the validating constructor.
    let err = Job::from_submit(spec).expect_err("zero replicas must be rejected");

    // Then the error is the Validation variant naming the replicas field.
    match err {
        AggregateError::Validation { field, ref message } => {
            assert_eq!(field, "replicas", "field must name `replicas`; got {field:?}");
            assert!(
                message.contains('0'),
                "message must echo the invalid value 0; got {message:?}"
            );
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
    // And the Display form ties field + message together so the HTTP
    // layer can render it verbatim per ADR-0015.
    assert!(err.to_string().contains("replicas"), "Display must include the field; got {err}");
}

// ---------------------------------------------------------------------------
// Job: forbidden space in id → Id(IdParseError::InvalidChar { .. })
// Structural guarantee: on Err, no Job value is constructed (return type).
// ---------------------------------------------------------------------------

#[test]
fn job_from_spec_rejects_forbidden_space_in_id_via_id_parse_error_passthrough_without_constructing_job()
 {
    // Given a Job spec whose id contains a forbidden space character.
    let spec = JobSpecInput {
        id: "PAY MENTS".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(2000),
            memory: ByteSize::new(4 * 1024 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    };

    // When Ana calls the validating constructor.
    let result = Job::from_submit(spec);

    // Then the result is Err — and the type system guarantees no Job
    // is constructed on this branch. `Result<Job, _>::Err` does not
    // carry a `Job`; any downstream archival call would require a
    // `Job` by type, so no rkyv::to_bytes call on an invalid input is
    // reachable from this code path. The sentinel here is structural.
    let err = result.expect_err("forbidden char in id must be rejected");

    // And the variant is the pass-through from IdParseError via `#[from]`.
    match err {
        AggregateError::Id(IdParseError::InvalidChar { kind, ch, index }) => {
            assert_eq!(
                kind, "WorkloadId",
                "InvalidChar must name the WorkloadId kind; got {kind:?}"
            );
            assert_eq!(ch, ' ', "InvalidChar must carry the offending char; got {ch:?}");
            // The space sits at index 3 in "pay mentS" after lowercasing
            // ("PAY MENTS" -> "pay ments"), per validate_label's
            // case-insensitive pipeline. Assert the index is within the
            // string — not the exact position, since the lowering is an
            // implementation detail that shifts indices only if the
            // casing rule changes.
            assert!(
                index < "PAY MENTS".len(),
                "InvalidChar index must be within the input; got {index}"
            );
        }
        other => panic!("expected AggregateError::Id(InvalidChar), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Job: zero memory → Validation { field: "memory", .. }
// ---------------------------------------------------------------------------

#[test]
fn job_from_spec_rejects_zero_memory_with_validation_variant_naming_memory_field() {
    // Given a Job spec with zero memory and every other field valid.
    let spec = JobSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput { cpu: CpuQuantity::from_millis(2000), memory: ByteSize::new(0) },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    };

    // When Ana calls the validating constructor.
    let err = Job::from_submit(spec).expect_err("zero memory must be rejected");

    // Then the error names the memory field.
    match err {
        AggregateError::Validation { field, message: _ } => {
            assert_eq!(field, "memory", "field must name `memory`; got {field:?}");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Node: zero memory → Validation { field: "memory", .. }
// ---------------------------------------------------------------------------

#[test]
fn node_new_rejects_zero_memory_with_validation_variant_naming_memory_field() {
    // Given a Node spec with zero memory and every other field valid.
    let spec = NodeSpecInput {
        id: "worker-01".to_string(),
        region: "eu-west-1".to_string(),
        cpu: CpuQuantity::from_millis(8000),
        memory: ByteSize::new(0),
    };

    // When Ana calls the validating constructor.
    let err = Node::new(spec).expect_err("zero memory must be rejected");

    // Then the error names the memory field.
    match err {
        AggregateError::Validation { field, message: _ } => {
            assert_eq!(field, "memory", "field must name `memory`; got {field:?}");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Node: forbidden char in id → Id(InvalidChar { kind: "NodeId", .. })
// ---------------------------------------------------------------------------

#[test]
fn node_new_rejects_forbidden_char_in_id_via_id_parse_error_passthrough() {
    // Given a Node spec whose id contains a forbidden space character.
    let spec = NodeSpecInput {
        id: "worker 01".to_string(),
        region: "eu-west-1".to_string(),
        cpu: CpuQuantity::from_millis(8000),
        memory: ByteSize::new(16 * 1024 * 1024 * 1024),
    };

    // When Ana calls the validating constructor.
    let err = Node::new(spec).expect_err("forbidden char in NodeId must be rejected");

    // Then the variant is the pass-through from IdParseError.
    match err {
        AggregateError::Id(IdParseError::InvalidChar { kind, ch, .. }) => {
            assert_eq!(kind, "NodeId", "InvalidChar must name the NodeId kind; got {kind:?}");
            assert_eq!(ch, ' ', "InvalidChar must carry the offending char; got {ch:?}");
        }
        other => panic!("expected AggregateError::Id(InvalidChar for NodeId), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Node: empty region → Id(Empty { kind: "Region" })
// ---------------------------------------------------------------------------

#[test]
fn node_new_rejects_empty_region_via_id_parse_error_passthrough() {
    // Given a Node spec whose region is empty.
    let spec = NodeSpecInput {
        id: "worker-01".to_string(),
        region: String::new(),
        cpu: CpuQuantity::from_millis(8000),
        memory: ByteSize::new(16 * 1024 * 1024 * 1024),
    };

    // When Ana calls the validating constructor.
    let err = Node::new(spec).expect_err("empty region must be rejected");

    // Then the variant is the pass-through from IdParseError::Empty.
    match err {
        AggregateError::Id(IdParseError::Empty { kind }) => {
            assert_eq!(kind, "Region", "Empty must name the Region kind; got {kind:?}");
        }
        other => panic!("expected AggregateError::Id(Empty for Region), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Allocation: forbidden char in each of the three id fields independently.
// ---------------------------------------------------------------------------

#[test]
fn allocation_new_rejects_forbidden_char_in_allocation_id() {
    let spec = AllocationSpecInput {
        id: "BAD ID".to_string(),
        workload_id: "payments".to_string(),
        node_id: "worker-01".to_string(),
    };
    let err = Allocation::new(spec).expect_err("forbidden AllocationId char must be rejected");
    match err {
        AggregateError::Id(IdParseError::InvalidChar { kind, .. }) => {
            assert_eq!(kind, "AllocationId", "must name AllocationId kind; got {kind:?}");
        }
        other => panic!("expected AggregateError::Id(InvalidChar for AllocationId), got {other:?}"),
    }
}

#[test]
fn allocation_new_rejects_forbidden_char_in_job_id() {
    // Given a valid AllocationId and NodeId but a forbidden char in workload_id.
    let spec = AllocationSpecInput {
        id: "a1b2c3d4".to_string(),
        workload_id: "BAD JOB".to_string(),
        node_id: "worker-01".to_string(),
    };
    let err = Allocation::new(spec).expect_err("forbidden WorkloadId char must be rejected");
    match err {
        AggregateError::Id(IdParseError::InvalidChar { kind, .. }) => {
            assert_eq!(kind, "WorkloadId", "must name WorkloadId kind; got {kind:?}");
        }
        other => panic!("expected AggregateError::Id(InvalidChar for WorkloadId), got {other:?}"),
    }
}

#[test]
fn allocation_new_rejects_forbidden_char_in_node_id() {
    // Given a valid AllocationId and WorkloadId but a forbidden char in node_id.
    let spec = AllocationSpecInput {
        id: "a1b2c3d4".to_string(),
        workload_id: "payments".to_string(),
        node_id: "BAD NODE".to_string(),
    };
    let err = Allocation::new(spec).expect_err("forbidden NodeId char must be rejected");
    match err {
        AggregateError::Id(IdParseError::InvalidChar { kind, .. }) => {
            assert_eq!(kind, "NodeId", "must name NodeId kind; got {kind:?}");
        }
        other => panic!("expected AggregateError::Id(InvalidChar for NodeId), got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Structural rkyv-sentinel check — `Job::from_submit` signature returns
// `Result<Job, AggregateError>`. On the Err branch no `Job` exists by
// construction, so no downstream archival call is reachable. This test
// documents the structural guarantee; no runtime wrapper is needed
// because the type system enforces it.
// ---------------------------------------------------------------------------

#[test]
fn err_branch_of_from_spec_carries_no_job_value_by_construction() {
    // Given invalid input.
    let spec = JobSpecInput {
        id: "PAY MENTS".to_string(),
        replicas: 0, // triply-invalid, picks up whichever fails first
        resources: ResourcesInput { cpu: CpuQuantity::from_millis(2000), memory: ByteSize::new(0) },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    };

    // When Ana calls from_spec.
    let result: Result<Job, AggregateError> = Job::from_submit(spec);

    // Then the return type is Result<Job, _>. On Err, the value
    // discriminant carries no Job. This is the structural sentinel —
    // a future implementation cannot "leak" a partially-constructed
    // Job to the archival path unless it changes the return type.
    // Any call site that attempts to pass an `AggregateError` to
    // something expecting a `Job` will fail to compile.
    assert!(result.is_err(), "triply-invalid input must produce Err");

    // And assert the Err arm pattern — this is what downstream
    // archival-gating code will branch on.
    match result {
        Err(_) => {
            // No `Job` in scope on this branch. The type system
            // enforces it — no runtime sentinel needed.
        }
        Ok(job) => panic!("Ok branch should be unreachable, got {job:?}"),
    }
}

// ---------------------------------------------------------------------------
// Property test — every zero-replica input produces the same variant shape.
// ---------------------------------------------------------------------------

mod property {
    use super::*;
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use proptest::prelude::*;

    proptest! {
            /// For any otherwise-valid Job spec where `replicas == 0`,
            /// `from_spec` must always return `Validation { field: "replicas", .. }`.
            /// This closes the mutation gap on the `replicas == 0` guard per
            /// testing.md mutation target "Newtype FromStr and validators".
            #[test]
            fn zero_replicas_always_yields_replicas_validation(
                cpu in 0u32..10_000,
                mem in 1u64..=u64::MAX,
            ) {
                let spec = JobSpecInput {
                    id: "payments".to_string(),
                    replicas: 0,
                    resources: ResourcesInput { cpu: CpuQuantity::from_millis(cpu), memory: ByteSize::new(mem) },
                    driver: DriverInput::Vm(overdrive_core::aggregate::VmInput { volume: None,
                        command: "/bin/true".to_string(),
                        args: vec![],
                        kernel: "/kernel".to_owned(),
                        rootfs: "/rootfs".to_owned(),
                        nested_virtualization: false,
    }),
                };
                match Job::from_submit(spec) {
                    Err(AggregateError::Validation { field, .. }) => {
                        prop_assert_eq!(field, "replicas");
                    }
                    other => prop_assert!(
                        false,
                        "expected Validation{{field: \"replicas\"}}, got {:?}",
                        other
                    ),
                }
            }

            /// For any otherwise-valid Job spec where `memory == 0`
            /// and `replicas >= 1`, `from_spec` must return
            /// `Validation { field: "memory", .. }`.
            #[test]
            fn zero_memory_always_yields_memory_validation(
                cpu in 0u32..10_000,
                replicas in 1u32..=1_000_000,
            ) {
                let spec = JobSpecInput {
                    id: "payments".to_string(),
                    replicas,
                    resources: ResourcesInput { cpu: CpuQuantity::from_millis(cpu), memory: ByteSize::new(0) },
                    driver: DriverInput::Vm(overdrive_core::aggregate::VmInput { volume: None,
                        command: "/bin/true".to_string(),
                        args: vec![],
                        kernel: "/kernel".to_owned(),
                        rootfs: "/rootfs".to_owned(),
                        nested_virtualization: false,
    }),
                };
                match Job::from_submit(spec) {
                    Err(AggregateError::Validation { field, .. }) => {
                        prop_assert_eq!(field, "memory");
                    }
                    other => prop_assert!(
                        false,
                        "expected Validation{{field: \"memory\"}}, got {:?}",
                        other
                    ),
                }
            }

            /// For any otherwise-valid Node spec where `memory == 0`,
            /// `new` must return `Validation { field: "memory", .. }`.
            #[test]
            fn node_zero_memory_always_yields_memory_validation(
                cpu in 0u32..10_000,
            ) {
                let spec = NodeSpecInput {
                    id: "worker-01".to_string(),
                    region: "eu-west-1".to_string(),
                    cpu: CpuQuantity::from_millis(cpu),
                    memory: ByteSize::new(0),
                };
                match Node::new(spec) {
                    Err(AggregateError::Validation { field, .. }) => {
                        prop_assert_eq!(field, "memory");
                    }
                    other => prop_assert!(
                        false,
                        "expected Validation{{field: \"memory\"}}, got {:?}",
                        other
                    ),
                }
            }
        }
}

// ---------------------------------------------------------------------------
// Service: zero memory → Validation { field: "memory", .. }
// Closes the mutation gap on the `resources.memory.bytes() == 0` guard in
// `Service::from_submit` (Phase 5 aggregate gate, May 2026). Symmetric
// to the equivalent Job / Node tests above.
// ---------------------------------------------------------------------------

fn canonical_service_spec() -> ServiceSpecInput {
    ServiceSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_string() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

#[test]
fn service_from_submit_rejects_zero_memory_with_validation_variant_naming_memory_field() {
    // Given a Service spec with zero memory and every other field valid.
    let mut spec = canonical_service_spec();
    spec.resources.memory = ByteSize::new(0);

    // When Ana calls the validating constructor.
    let err = Service::from_submit(spec).expect_err("zero memory must be rejected");

    // Then the error names the memory field — same shape as Job /
    // Node so the HTTP layer per ADR-0015 maps it uniformly to 400.
    match err {
        AggregateError::Validation { field, message: _ } => {
            assert_eq!(field, "memory", "field must name `memory`; got {field:?}");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Service: duplicate (port, protocol) → Validation { field: "listeners", .. }
// Closes the mutation gap on the `!seen.insert(key)` duplicate-detection
// guard in `Service::from_submit`. Two listeners sharing (8080, tcp)
// MUST be rejected; the existing positive path is covered by
// `service_vip_submit_acceptance.rs` but the negative path on the
// duplicate-detection branch had no kill before this commit.
// ---------------------------------------------------------------------------

#[test]
fn service_from_submit_rejects_duplicate_listener_port_protocol_with_validation_naming_listeners_field()
 {
    // Given a Service spec with two identical listeners on the same
    // (port, protocol) pair.
    let mut spec = canonical_service_spec();
    spec.listeners = vec![
        ListenerInput { port: 8080, protocol: "tcp".to_string() },
        ListenerInput { port: 8080, protocol: "tcp".to_string() },
    ];

    // When Ana calls the validating constructor.
    let err = Service::from_submit(spec).expect_err("duplicate (port, protocol) must be rejected");

    // Then the error names the listeners field and the Display form
    // includes both port and protocol so the operator-facing error
    // message names the offending pair.
    match err {
        AggregateError::Validation { field, ref message } => {
            assert_eq!(field, "listeners", "field must name `listeners`; got {field:?}");
            assert!(
                message.contains("8080") && message.contains("tcp"),
                "message must echo offending (port, protocol); got {message:?}"
            );
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Service: probe mechanic validation on the API path.
//
// Regression tests for the bug where `from_submit` passed probe
// descriptors without content validation. A `ProbeDescriptor` with
// `path: "health"` (no leading `/`) passed admission, reached the
// worker, and caused an indefinite service hang — the probe loop
// built `http://127.0.0.1:8080health`, hyper rejected it, and
// `supervised_probe_loop` swallowed the error without writing a
// `ProbeResultRow`, so no startup attempt was consumed and the startup
// window never closed.
// ---------------------------------------------------------------------------

use overdrive_core::aggregate::probe_descriptor::{ProbeDescriptor, ProbeMechanic};
use overdrive_core::observation::{ProbeIdx, ProbeRole};

fn make_http_probe(path: &str) -> ProbeDescriptor {
    ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Startup,
        mechanic: ProbeMechanic::Http { path: path.to_owned(), port: 8080, host: None },
        timeout_seconds: 5,
        interval_seconds: 2,
        max_attempts: 30,
        failure_threshold: None,
        success_threshold: None,
    }
}

#[test]
fn service_from_submit_rejects_http_probe_path_without_leading_slash() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![make_http_probe("health")];

    let err = Service::from_submit(spec)
        .expect_err("http probe path without leading `/` must be rejected");

    match err {
        AggregateError::Validation { field, ref message } => {
            assert_eq!(field, "startup_probes", "field must name `startup_probes`; got {field:?}");
            assert!(message.contains('/'), "message must mention `/`; got {message:?}");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_rejects_empty_http_probe_path() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![make_http_probe("")];

    let err = Service::from_submit(spec).expect_err("empty http probe path must be rejected");

    match err {
        AggregateError::Validation { field, .. } => {
            assert_eq!(field, "startup_probes");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_rejects_https_in_probe_path() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![make_http_probe("https://example.com/healthz")];

    let err = Service::from_submit(spec).expect_err("https:// in probe path must be rejected");

    match err {
        AggregateError::Validation { field, ref message } => {
            assert_eq!(field, "startup_probes");
            assert!(message.contains("https://"), "message must mention https://; got {message:?}");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_rejects_http_probe_with_zero_port() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Startup,
        mechanic: ProbeMechanic::Http { path: "/healthz".to_owned(), port: 0, host: None },
        timeout_seconds: 5,
        interval_seconds: 2,
        max_attempts: 30,
        failure_threshold: None,
        success_threshold: None,
    }];

    let err = Service::from_submit(spec).expect_err("http probe with port 0 must be rejected");

    match err {
        AggregateError::Validation { field, .. } => {
            assert_eq!(field, "startup_probes");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_rejects_tcp_probe_with_zero_port() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Startup,
        mechanic: ProbeMechanic::Tcp { host: "127.0.0.1".to_owned(), port: 0 },
        timeout_seconds: 5,
        interval_seconds: 2,
        max_attempts: 30,
        failure_threshold: None,
        success_threshold: None,
    }];

    let err = Service::from_submit(spec).expect_err("tcp probe with port 0 must be rejected");

    match err {
        AggregateError::Validation { field, .. } => {
            assert_eq!(field, "startup_probes");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_validates_readiness_probes_too() {
    let mut spec = canonical_service_spec();
    spec.readiness_probes = vec![make_http_probe("health")];

    let err = Service::from_submit(spec)
        .expect_err("readiness probe without leading `/` must be rejected");

    match err {
        AggregateError::Validation { field, .. } => {
            assert_eq!(field, "readiness_probes");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_validates_liveness_probes_too() {
    let mut spec = canonical_service_spec();
    spec.liveness_probes = vec![make_http_probe("health")];

    let err = Service::from_submit(spec)
        .expect_err("liveness probe without leading `/` must be rejected");

    match err {
        AggregateError::Validation { field, .. } => {
            assert_eq!(field, "liveness_probes");
        }
        other => panic!("expected AggregateError::Validation, got {other:?}"),
    }
}

#[test]
fn service_from_submit_accepts_valid_http_probe() {
    let mut spec = canonical_service_spec();
    spec.startup_probes = vec![make_http_probe("/healthz")];

    let service =
        Service::from_submit(spec).expect("valid http probe with absolute path must be accepted");
    assert_eq!(service.startup_probes.len(), 1);
}

// Sanity counter-check — two listeners with the SAME port but DIFFERENT
// protocols (tcp + udp) are accepted (the dedup key is (port, protocol),
// not port alone). Without this, a future mutation that flips the key
// to `port` alone would pass the duplicate-rejection test above but
// silently reject legitimate dual-protocol listeners.
#[test]
fn service_from_submit_accepts_same_port_with_different_protocols() {
    let mut spec = canonical_service_spec();
    spec.listeners = vec![
        ListenerInput { port: 8080, protocol: "tcp".to_string() },
        ListenerInput { port: 8080, protocol: "udp".to_string() },
    ];

    let service = Service::from_submit(spec)
        .expect("(8080, tcp) and (8080, udp) are distinct listener pairs");
    assert_eq!(service.listeners.len(), 2, "both listeners must round-trip into the aggregate");
}
