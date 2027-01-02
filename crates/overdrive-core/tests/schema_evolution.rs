//! Schema-evolution test entrypoint — per ADR-0048 § 6 and
//! `.claude/rules/testing.md` § "Archive schema-evolution roundtrip".
//!
//! Every rkyv-versioned envelope ships a per-version golden-bytes
//! fixture in `tests/schema_evolution/<envelope_snake>.rs`. Each test
//! constructs the canonical `V<N>` payload, decodes it through the
//! current envelope shape, calls `into_latest()`, and asserts equality
//! against a canonical `Latest` projection. Pre-existing fixtures are
//! NEVER touched — adding a new variant adds a new fixture and a new
//! assertion in the same commit.
//!
//! This file is the Cargo test-binary entrypoint. Per submodule rules,
//! `mod schema_evolution { ... }` shifts the lookup base from
//! `tests/<file>.rs` to `tests/schema_evolution/<file>.rs`.

// `expect` is the standard idiom in test code — a panic with a message
// is exactly what you want when a fixture precondition fails. Matches
// the convention used by `tests/acceptance.rs`.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

use overdrive_testing_macros::overdrive_test_default;

overdrive_test_default!(host_pure);

mod schema_evolution {
    mod alloc_lifecycle_occurrence_row;
    mod alloc_status_row;
    // restart-history-across-replacement (deletion of `AllocState::Draining`): the archived tags of
    // every layout that embeds `AllocState`.
    mod alloc_state_layout;
    mod gateway_application_status_row;
    mod harness;
    mod node_health_row;
    // restart-history-across-replacement (ADR-0436): the refusal tally cell, born at V1.
    mod placement_refusal_tally;
    mod probe_result_row;
    mod public_certified_key;
    mod public_certified_key_status_row;
    mod public_route_set;
    mod service_backend_row;
    // restart-history-across-replacement (ADR-0440): the stop intent, born at V1.
    mod stop_intent;
    mod termination_record;
    mod workload_intent;
    // workload-resources-human-readable (GH #372, DD-5): the existing fixtures decode unchanged
    // through the new `ByteSize` / `CpuQuantity` types.
    mod workload_resources_fixtures;
    mod workload_svid_issue_status_row;

    // built-in-ca (GH #28) — DISTILL RED scaffolds for the two new rkyv
    // envelopes (ADR-0063 D2/D6, ADR-0048 golden-bytes obligation).
    mod issued_certificate_row;
    mod root_ca_key;

    // workflow-result-error-model (ADR-0065 § 5 / D5; resolves #217) — the
    // mandatory golden-bytes fixture for the `WorkflowStartEnvelope` (V1).
    // The fixture FILE (`tests/schema_evolution/workflow_start.rs`) pins the
    // V1 archived layout of the durable `Action::StartWorkflow` start intent
    // (`WorkflowStartEnvelope` / `WorkflowStartV1`), created in
    // `overdrive-core::workflow` in DELIVER Slice 01 (step 01-02).
    // workload-deletion (ADR-0381) — the revision-lineage head and revision envelopes.
    mod workflow_start;
    mod workload_head; // workload-deletion: golden bytes of the head envelope (slice 01a)
    mod workload_revision; // workload-deletion: golden bytes of the revision envelope (slice 01a)
}
