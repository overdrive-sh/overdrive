//! Terminal allocation retirement (GH #320), driven through the production composition.
//!
//! One `Node` is one lifetime of `run_server` over the host bundle every `serve` fixture uses
//! (`workload_deletion::support`): the public HTTPS surface, the injected clock, a `SimDriver`
//! scripted only at the driven port. Every state is reached through the routes and the driver's
//! scripting; no row, View key or head is seeded. The oracles are the read ports the production
//! consumers use: `alloc_status_rows`, the per-allocation probe, occurrence and SVID-status reads,
//! the persisted Views (`ViewStoreExt::bulk_load`, never `reconcile`'s return value) and the head.
//!
//! The scenarios of this directory are PENDING unless marked a guard: each names the behaviour the accepted design
//! (`docs/feature/terminal-alloc-retirement/feature-delta.md`) delivers and fails today for the stated
//! reason, so each carries `#[should_panic(expected = ...)]` naming that failure. The DELIVER step
//! that makes the behaviour true removes the marker. A test without the marker is a regression
//! guard that holds today and must keep holding. `docs/feature/terminal-alloc-retirement/distill/`
//! maps every test to its decision, gate and activating step.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::collections::BTreeSet;

use overdrive_control_plane::view_store::ViewStoreExt as _;
use overdrive_core::id::AllocationId;
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_reconcilers::WorkloadLifecycleView;
use overdrive_reconcilers::service_lifecycle::ServiceLifecycleView;

use super::workload_deletion::support::{MAX_TICKS, Node};
use crate::integration::issue_fault_store::ParkedWrite;

mod composed_faults;
mod deletion;
mod doubles;
mod leases;
mod retention;
mod seeded_world;
mod wire;

/// The 1-based ordinal of a row.
pub fn ordinal_of(row: &AllocStatusRow) -> u32 {
    row.ordinal.to_string().parse().expect("a numeric ordinal")
}

/// The ordinals of every row the store holds for `id`, ascending.
pub async fn held_ordinals(node: &Node, id: &str) -> Vec<u32> {
    let mut ordinals: Vec<u32> = node.alloc_rows(id).await.iter().map(ordinal_of).collect();
    ordinals.sort_unstable();
    ordinals
}

/// The ids of every row the store holds for `id`.
pub async fn held_ids(node: &Node, id: &str) -> BTreeSet<AllocationId> {
    node.alloc_rows(id).await.into_iter().map(|row| row.alloc_id).collect()
}

/// Ticks until a `Running` row at `ordinal` exists.
pub async fn tick_until_running_at(node: &Node, id: &str, ordinal: u32) {
    node.tick_until(&format!("{id} runs allocation ordinal {ordinal}"), || async move {
        node.alloc_rows(id)
            .await
            .iter()
            .any(|row| row.state == AllocState::Running && ordinal_of(row) == ordinal)
    })
    .await;
}

/// `POST /v1/workloads/:id/restart`, then ticks until the successor at `ordinal` runs.
pub async fn restart_until_running_at(node: &Node, id: &str, ordinal: u32) {
    let reply = node.restart(id).await;
    assert!(reply.ok(), "restart {id}: {}", reply.raw);
    tick_until_running_at(node, id, ordinal).await;
}

/// Gives the loop `ticks` injected ticks to retire whatever it will retire.
pub async fn let_retirement_settle(node: &Node, ticks: usize) {
    node.settle(ticks).await;
}

/// Ticks until a write parked at the decorated store has reached the port.
pub async fn tick_until_parked(node: &Node, parked: &ParkedWrite, what: &str) {
    for _ in 0..MAX_TICKS {
        if futures::FutureExt::now_or_never(parked.entered()).is_some() {
            return;
        }
        node.tick().await;
    }
    panic!("{what} never reached the store within {MAX_TICKS} ticks");
}

/// The persisted `workload-lifecycle` View of `workload/<id>` (the default when none is stored).
pub async fn workload_view(node: &Node, id: &str) -> WorkloadLifecycleView {
    let target = TargetResource::new(&format!("workload/{id}")).expect("a valid target");
    node.views()
        .bulk_load::<WorkloadLifecycleView>("workload-lifecycle")
        .await
        .expect("the View store reads")
        .remove(&target)
        .unwrap_or_default()
}

/// The persisted `service-lifecycle` View of `workload/<id>` (the default when none is stored).
pub async fn service_view(node: &Node, id: &str) -> ServiceLifecycleView {
    let target = TargetResource::new(&format!("workload/{id}")).expect("a valid target");
    node.views()
        .bulk_load::<ServiceLifecycleView>("service-lifecycle")
        .await
        .expect("the View store reads")
        .remove(&target)
        .unwrap_or_default()
}

/// Which of the per-allocation row families still hold something for `alloc`.
pub async fn surviving_families(node: &Node, alloc: &AllocationId) -> Vec<&'static str> {
    let obs = node.obs();
    let mut families = Vec::new();
    if obs.alloc_status_row(alloc).await.expect("alloc row read").is_some() {
        families.push("alloc_status");
    }
    if !obs.alloc_lifecycle_occurrences(alloc).await.expect("occurrence read").is_empty() {
        families.push("alloc_lifecycle_occurrences");
    }
    if !obs.list_probe_results_for_alloc(alloc).await.expect("probe read").is_empty() {
        families.push("probe_results");
    }
    if obs.workload_svid_issue_status_row(alloc).await.expect("svid status read").is_some() {
        families.push("workload_svid_issue_status");
    }
    families
}
