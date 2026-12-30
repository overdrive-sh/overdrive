//! Step 02-03 — Shared REST request/response types carry utoipa
//! `ToSchema` derives and finalised field sets.
//!
//! Step 01-01 (`redesign-drop-commit-index`, ADR-0020): the
//! `commit_index` field is dropped from `SubmitWorkloadResponse`,
//! `WorkloadDescription`, and `ClusterStatus`; `SubmitWorkloadResponse` now
//! carries `{workload_id, spec_digest, outcome}` and `WorkloadDescription`
//! carries `{spec, spec_digest}`. A new `IdempotencyOutcome` enum at
//! the api layer distinguishes `inserted` from `unchanged`. The 409
//! Conflict path remains an HTTP-status concern — never an enum value.
//!
//! These tests pin the wire contract exposed by
//! `overdrive_control_plane::api`. The CLI (Slice 5, ADR-0014) will
//! import these same types, so field names and shapes here ARE the
//! REST contract.
//!
//! Every request/response type:
//!   1. Round-trips through `serde_json::to_string` -> `from_str`.
//!   2. Carries `utoipa::ToSchema` so the `cargo openapi-gen`
//!      checked-in artifact (ADR-0009) stays derivable.
//!   3. Matches the field set pinned by the step AC verbatim —
//!      renaming breaks the contract surface.

use overdrive_control_plane::api::{
    AllocStatusResponse, AllocStatusRowBody, BrokerCountersBody, ClusterStatus, ErrorBody,
    IdempotencyOutcome, NodeList, NodeRowBody, SubmitWorkloadRequest, SubmitWorkloadResponse,
    WorkloadDescription, WorkloadLifecycleBody,
};
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::api::describe::DescribeSpecOutput;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use proptest::prelude::*;
use utoipa::ToSchema;

use overdrive_testing::placement;

placement!(host_pure);

fn sample_job_spec() -> JobSpecInput {
    JobSpecInput {
        id: "payments".to_string(),
        replicas: 3,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/sbin/init".to_string(),
            args: vec![],
            kernel: "/srv/vm/kernel".to_string(),
            rootfs: "/srv/vm/rootfs.ext4".to_string(),
            nested_virtualization: false,
        }),
    }
}

/// CONTRACT_SHAPE: pure-function.
#[test]
fn submit_job_request_round_trips_through_serde_json() {
    let original = SubmitWorkloadRequest { spec: SubmitSpecInput::Job(sample_job_spec()) };
    let wire = serde_json::to_string(&original).expect("serialise SubmitWorkloadRequest");
    let round_tripped: SubmitWorkloadRequest =
        serde_json::from_str(&wire).expect("deserialise SubmitWorkloadRequest");
    assert_eq!(round_tripped.spec, original.spec);
}

fn unknown_driver_key() -> impl Strategy<Value = String> {
    "[a-z]{1,12}".prop_map(|suffix| format!("driver_{suffix}"))
}

proptest! {
    /// Each bounded generated representative unsupported driver key follows
    /// the existing generic serde failure without granting any one removed
    /// spelling a permanent compatibility contract.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn submit_request_rejects_unknown_driver_keys(driver_key in unknown_driver_key()) {
        let original = SubmitWorkloadRequest { spec: SubmitSpecInput::Job(sample_job_spec()) };
        let mut request = serde_json::to_value(&original).expect("valid VM request serializes");

        let control: SubmitWorkloadRequest = serde_json::from_value(request.clone())
            .expect("the unchanged VM request is the passing control");
        prop_assert_eq!(control.spec, original.spec);

        request
            .get_mut("spec")
            .and_then(serde_json::Value::as_object_mut)
            .expect("Job input is a JSON object")
            .insert(driver_key, serde_json::json!({"value": "unsupported"}));

        prop_assert!(serde_json::from_value::<SubmitWorkloadRequest>(request).is_err());
    }
}

/// RED-phase pin (Step 01-01): `SubmitWorkloadResponse` MUST carry
/// `{workload_id, spec_digest, outcome}` per ADR-0020. The `outcome`
/// field MUST round-trip as `IdempotencyOutcome::Inserted` on the
/// fresh-insert path. This test compiles only against the new
/// post-ADR-0020 wire shape — by name, the
/// `submit_response_carries_spec_digest_and_outcome_inserted`
/// scenario.
#[test]
fn submit_response_carries_spec_digest_and_outcome_inserted() {
    let digest = "deadbeef".repeat(8);
    let original = SubmitWorkloadResponse {
        workload_id: "payments".to_string(),
        spec_digest: digest.clone(),
        outcome: IdempotencyOutcome::Inserted,
        vip: None,
    };
    let wire = serde_json::to_string(&original).expect("serialise SubmitWorkloadResponse");
    let round_tripped: SubmitWorkloadResponse =
        serde_json::from_str(&wire).expect("deserialise SubmitWorkloadResponse");
    assert_eq!(round_tripped.workload_id, "payments");
    assert_eq!(round_tripped.spec_digest, digest);
    assert_eq!(round_tripped.outcome, IdempotencyOutcome::Inserted);
}

/// RED-phase pin (Step 01-01): the `IdempotencyOutcome::Unchanged`
/// arm renders to `"unchanged"` on the wire and round-trips back.
/// This is the byte-equal idempotent re-submission path —
/// distinct from the 409 Conflict path which is HTTP-status, not an
/// enum value (ADR-0015 §4 amendment via ADR-0020).
#[test]
fn submit_response_carries_outcome_unchanged_on_idempotent_resubmit() {
    let digest = "abcdef01".repeat(8);
    let original = SubmitWorkloadResponse {
        workload_id: "payments".to_string(),
        spec_digest: digest.clone(),
        outcome: IdempotencyOutcome::Unchanged,
        vip: None,
    };
    let wire = serde_json::to_string(&original).expect("serialise SubmitWorkloadResponse");
    // The lowercase JSON form is the wire contract — pinned via
    // `#[serde(rename_all = "lowercase")]` on `IdempotencyOutcome`.
    assert!(
        wire.contains(r#""outcome":"unchanged""#),
        "outcome must serialise lowercase; got: {wire}"
    );
    let round_tripped: SubmitWorkloadResponse =
        serde_json::from_str(&wire).expect("deserialise SubmitWorkloadResponse");
    assert_eq!(round_tripped.outcome, IdempotencyOutcome::Unchanged);
    assert_eq!(round_tripped.spec_digest, digest);
}

#[test]
fn idempotency_outcome_serialises_lowercase_inserted() {
    let wire = serde_json::to_string(&IdempotencyOutcome::Inserted).expect("serialise Inserted");
    assert_eq!(wire, r#""inserted""#);
    let parsed: IdempotencyOutcome = serde_json::from_str(&wire).expect("deserialise Inserted");
    assert_eq!(parsed, IdempotencyOutcome::Inserted);
}

#[test]
fn idempotency_outcome_serialises_lowercase_unchanged() {
    let wire = serde_json::to_string(&IdempotencyOutcome::Unchanged).expect("serialise Unchanged");
    assert_eq!(wire, r#""unchanged""#);
    let parsed: IdempotencyOutcome = serde_json::from_str(&wire).expect("deserialise Unchanged");
    assert_eq!(parsed, IdempotencyOutcome::Unchanged);
}

/// CONTRACT_SHAPE: pure-function.
#[test]
fn job_description_round_trips_with_typed_spec() {
    // Post-ADR-0064 `WorkloadDescription.spec` is the kind-discriminated
    // `DescribeSpecOutput` oneOf; a Job describes as the `Job` arm.
    let original = WorkloadDescription {
        spec: DescribeSpecOutput::Job(sample_job_spec()),
        spec_digest: "deadbeef".repeat(8),
    };
    let wire = serde_json::to_string(&original).expect("serialise WorkloadDescription");
    let round_tripped: WorkloadDescription =
        serde_json::from_str(&wire).expect("deserialise WorkloadDescription");
    assert_eq!(round_tripped.spec, original.spec);
    assert_eq!(round_tripped.spec_digest.len(), 64);
    assert_eq!(round_tripped.spec_digest, original.spec_digest);
}

#[test]
fn cluster_status_round_trips_through_serde_json() {
    let original = ClusterStatus {
        mode: "single".to_string(),
        region: "eu-west-1".to_string(),
        reconcilers: vec!["workload_lifecycle".to_string(), "node_lifecycle".to_string()],
        broker: BrokerCountersBody { queued: 1, cancelled: 2, dispatched: 3 },
    };
    let wire = serde_json::to_string(&original).expect("serialise ClusterStatus");
    let round_tripped: ClusterStatus =
        serde_json::from_str(&wire).expect("deserialise ClusterStatus");
    assert_eq!(round_tripped.mode, "single");
    assert_eq!(round_tripped.region, "eu-west-1");
    assert_eq!(round_tripped.reconcilers, original.reconcilers);
    assert_eq!(round_tripped.broker.queued, 1);
    assert_eq!(round_tripped.broker.cancelled, 2);
    assert_eq!(round_tripped.broker.dispatched, 3);
}

/// RED-phase pin (Step 01-01): `ClusterStatus` MUST NOT carry a
/// `commit_index` field on the wire after ADR-0020. Pure-drop
/// (no rename to `writes_since_boot`); the four-field shape
/// `{mode, region, reconcilers, broker}` is the contract.
#[test]
fn cluster_status_does_not_serialise_commit_index_field() {
    let status = ClusterStatus {
        mode: "single".to_string(),
        region: "local".to_string(),
        reconcilers: Vec::new(),
        broker: BrokerCountersBody::default(),
    };
    let wire = serde_json::to_string(&status).expect("serialise ClusterStatus");
    assert!(
        !wire.contains("commit_index"),
        "ClusterStatus must not surface commit_index post-ADR-0020; got: {wire}"
    );
}

#[test]
fn broker_counters_body_round_trips_through_serde_json() {
    let original = BrokerCountersBody { queued: 100, cancelled: 5, dispatched: 95 };
    let wire = serde_json::to_string(&original).expect("serialise BrokerCountersBody");
    let round_tripped: BrokerCountersBody =
        serde_json::from_str(&wire).expect("deserialise BrokerCountersBody");
    assert_eq!(round_tripped.queued, 100);
    assert_eq!(round_tripped.cancelled, 5);
    assert_eq!(round_tripped.dispatched, 95);
}

/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: unbounded-preservation.
#[allow(clippy::doc_markdown, reason = "Contract Shape declarations use the exact mandated token")]
#[test]
fn alloc_status_response_round_trips_with_empty_and_populated_rows() {
    // Phase 1 ships the empty-array case — US-03 AC pins this.
    let empty = AllocStatusResponse::default();
    let wire = serde_json::to_string(&empty).expect("serialise empty AllocStatusResponse");
    // Empty default — defaulted u32 fields render as 0; rows is [].
    assert!(wire.contains(r#""rows":[]"#), "empty wire must include rows: []; got {wire}");
    let round_tripped: AllocStatusResponse =
        serde_json::from_str(&wire).expect("deserialise empty AllocStatusResponse");
    assert!(round_tripped.rows.is_empty());

    // Slice 01 step 01-03 — the populated shape carries the typed
    // `AllocStateWire` state, structured `resources`, optional
    // `last_transition` and `error` fields, plus the envelope's
    // identity + replica counts + restart_budget block.
    let populated = AllocStatusResponse {
        workload_id: Some("payments".to_owned()),
        spec_digest: Some("0".repeat(64)),
        replicas_desired: 1,
        replicas_running: 1,
        rows: vec![AllocStatusRowBody {
            alloc_id: "alloc-1".to_owned(),
            workload_id: "payments".to_owned(),
            node_id: "node-a".to_owned(),
            state: overdrive_control_plane::api::AllocStateWire::Running,
            reason: None,
            resources: overdrive_control_plane::api::ResourcesBody {
                cpu: CpuQuantity::from_millis(500),
                memory: ByteSize::new(134_217_728),
            },
            workload_addr: Some("10.99.128.2".parse().expect("valid workload address")),
            started_at: None,
            exit_code: None,
            last_transition: None,
            error: None,
            last_terminated: None,
            terminal: None,
            network_cleanup_pending: false,
            svid_issue_failures: 0,
            last_svid_issue_failure: None,
            restart_count: 0,
        }],
        restart_budget: Some(overdrive_control_plane::api::RestartBudget {
            used: 0,
            max: 5,
            exhausted: false,
        }),
        kind: None,
        vip: None,
        listeners: vec![],
        issued_certificates: vec![],
        probes: vec![],
        probe_results: vec![],
        capacity_wait: None,
        ordinals_exhausted: false,
        volume: None,
        lifecycle: WorkloadLifecycleBody::Declared,
    };
    let wire = serde_json::to_string(&populated).expect("serialise populated AllocStatusResponse");
    let round_tripped: AllocStatusResponse =
        serde_json::from_str(&wire).expect("deserialise populated AllocStatusResponse");
    assert_eq!(
        round_tripped.rows[0].workload_addr,
        Some("10.99.128.2".parse().expect("valid workload address")),
        "the canonical workload address must round-trip exactly"
    );
    assert_eq!(
        serde_json::to_value(&round_tripped).expect("round-tripped response as JSON value"),
        serde_json::to_value(&populated).expect("original response as JSON value"),
        "the complete populated response, including every adjacent field, must be preserved"
    );
}

#[test]
fn node_list_round_trips_with_empty_and_populated_rows() {
    let empty = NodeList { rows: Vec::new() };
    let wire = serde_json::to_string(&empty).expect("serialise empty NodeList");
    assert_eq!(wire, r#"{"rows":[]}"#);
    let round_tripped: NodeList = serde_json::from_str(&wire).expect("deserialise empty NodeList");
    assert!(round_tripped.rows.is_empty());

    let populated = NodeList {
        rows: vec![NodeRowBody { node_id: "node-a".to_owned(), region: "us-east-1".to_owned() }],
    };
    let wire = serde_json::to_string(&populated).expect("serialise populated NodeList");
    let round_tripped: NodeList =
        serde_json::from_str(&wire).expect("deserialise populated NodeList");
    assert_eq!(round_tripped.rows.len(), 1);
}

#[test]
fn error_body_round_trips_with_field_none_and_field_some() {
    // ADR-0015 pins `{ error, message, field }`. `field: None` must
    // serialise (axum error handlers emit it verbatim per ADR-0015).
    let without_field = ErrorBody {
        error: "validation".to_string(),
        message: "replicas must be non-zero".to_string(),
        field: None,
    };
    let wire = serde_json::to_string(&without_field).expect("serialise ErrorBody");
    let round_tripped: ErrorBody = serde_json::from_str(&wire).expect("deserialise ErrorBody");
    assert_eq!(round_tripped.error, "validation");
    assert_eq!(round_tripped.message, "replicas must be non-zero");
    assert_eq!(round_tripped.field, None);

    let with_field = ErrorBody {
        error: "validation".to_string(),
        message: "replica count must be non-zero".to_string(),
        field: Some("replicas".to_string()),
    };
    let wire = serde_json::to_string(&with_field).expect("serialise ErrorBody with field");
    let round_tripped: ErrorBody =
        serde_json::from_str(&wire).expect("deserialise ErrorBody with field");
    assert_eq!(round_tripped.field.as_deref(), Some("replicas"));
}

/// The `ToSchema` derive is what keeps `cargo openapi-gen`
/// derivable (ADR-0009). Rather than inspecting the generated schema
/// shape (which is utoipa-version-sensitive), we pin that every type
/// in the API module implements `ToSchema` at all — a missing derive
/// fails compilation of this test via the trait-bounded generic helper.
#[test]
fn every_api_type_implements_utoipa_to_schema() {
    fn assert_to_schema<T: ToSchema>() {}

    assert_to_schema::<SubmitWorkloadRequest>();
    assert_to_schema::<SubmitWorkloadResponse>();
    assert_to_schema::<WorkloadDescription>();
    assert_to_schema::<ClusterStatus>();
    assert_to_schema::<BrokerCountersBody>();
    assert_to_schema::<AllocStatusResponse>();
    assert_to_schema::<AllocStatusRowBody>();
    assert_to_schema::<NodeList>();
    assert_to_schema::<NodeRowBody>();
    assert_to_schema::<ErrorBody>();
    assert_to_schema::<IdempotencyOutcome>();
    // Step 04-02 — wire-shape input twins per ADR-0031 §8 / DWD-8.
    // `JobSpecInput` already carried `ToSchema` (Step 02-03); the 3
    // supporting types land here now that they are registered in
    // `OverdriveApi`'s `components(schemas(...))`.
    assert_to_schema::<JobSpecInput>();
    assert_to_schema::<ResourcesInput>();
    assert_to_schema::<DriverInput>();
}
