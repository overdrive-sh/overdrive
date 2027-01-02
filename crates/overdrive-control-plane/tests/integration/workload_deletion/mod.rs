//! Workload deletion, driven through the production composition (`run_server`
//! over the host bundle, the public HTTPS surface, the injected clock).
//!
//! `support` is the shared harness; the other modules are the scenarios of the
//! delete-a-volume-less-workload, reuse-the-id, stop-serving, return-the-addresses
//! and delete-at-any-moment slices, plus the seeded invariants.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

pub mod support;

mod acquirers_rollback;
mod delete_a_workload;
mod delete_at_any_moment;
mod delete_stream;
mod deleting_refusals;
mod deletion_invariants;
mod erase_volumes;
mod head_transitions;
mod return_the_service_addresses;
mod reuse_the_id;
mod revision_eviction;
mod stop_serving_a_deleted_service;
