//! The durable stop intent (`docs/feature/restart-history-across-replacement`, ADR-0440, ADR-0443,
//! ADR-0445, ADR-0446; feature-delta sections 3.4d, 3.4e, 3.4g; Gates G-6 and G-8), driven through
//! the production composition.
//!
//! One `Node` is one lifetime of `run_server` (`workload_deletion::support`): the public HTTPS
//! surface, the injected clock and a `SimDriver` scripted only at the driven port. Faults enter at
//! the intent-store decorator (`AllocatorFaultStore`: fail the stop-intent write, fail the clear) and
//! at the driver (`hold_allocation_stops`: every stop fails). No row, key or head is seeded, with one
//! stated exception: the corruption case writes an undecodable value at the intent key, the only way
//! that state arises (feature-delta section 3.4d).
//!
//! The oracle is the intent store itself: the delta pins the key (`workloads/<id>/stopping/<alloc>`)
//! and the value (`StopIntentEnvelope::V1`), so the tests read the key and decode the value with the
//! envelope. The composed cases do not name the concrete adapter of the five ports; `port.rs` drives it
//! directly over the real intent store (`PersistentStopIntents`, feature-delta section 3.7.1).
//!
//! Every scenario is PENDING: nothing writes a stop intent at HEAD, so each fails at the assertion
//! that names the missing behaviour and carries `#[should_panic(expected = ...)]` with that text.
//! The DELIVER step that makes the behaviour true removes the marker. Placement: guest group
//! `cgroup-default`, as every body that boots `run_server`.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::collections::BTreeMap;

use bytes::Bytes;
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{StopIntentEnvelope, StopIntentV1};
use overdrive_core::transition_reason::TerminalCondition;

use super::workload_deletion::support::{Node, VolumeNode, probed_service_spec};

mod kill_scope_retry;
mod lifetime;
mod observable;
mod order;
mod port;
mod probe_cause;
mod terminal_contention;

/// The allocation that is `Running` now.
pub async fn running_alloc(node: &Node, id: &str) -> AllocationId {
    node.alloc_rows(id)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Running)
        .expect("a running allocation")
        .alloc_id
}

/// The intent key of one allocation, spelled by the delta's pinned format.
pub fn stopping_key(id: &str, alloc: &AllocationId) -> String {
    format!("workloads/{id}/stopping/{alloc}")
}

/// Every stop-intent key of `id` as it stands in the intent store, by allocation, with its bytes.
pub async fn stop_intents(node: &Node, id: &str) -> BTreeMap<AllocationId, Bytes> {
    node.workload_keys(id)
        .await
        .into_iter()
        .filter_map(|(suffix, bytes)| {
            let alloc = suffix.strip_prefix("stopping/")?;
            Some((AllocationId::new(alloc).expect("a valid allocation id in the key"), bytes))
        })
        .collect()
}

/// Decode the value of a stop-intent key through its envelope.
pub fn decode(bytes: &[u8]) -> StopIntentV1 {
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(bytes);
    rkyv::from_bytes::<StopIntentEnvelope, rkyv::rancor::Error>(&aligned)
        .expect("the stored intent decodes through its envelope")
        .into_latest()
        .expect("the envelope projects to its latest payload")
}

/// The first row of `id` that is the allocation `alloc`.
pub async fn row_state(node: &Node, id: &str, alloc: &AllocationId) -> AllocState {
    node.alloc_rows(id)
        .await
        .into_iter()
        .find(|row| &row.alloc_id == alloc)
        .expect("the allocation's row")
        .state
}

/// How many ticks a probed Service's liveness verdict, its kill and its recovery take at most: the
/// probe runs every second and fails past three consecutive runs, and the convergence loop ticks
/// every 100 ms of the injected clock.
pub const VERDICT_TICKS: usize = 200;

/// Advance the injected clock tick by tick until `pred` holds; `false` when it does not within
/// `ticks` ticks (the caller's assertion names the missing behaviour).
pub async fn holds_within<F, Fut>(node: &Node, ticks: usize, mut pred: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..ticks {
        if pred().await {
            return true;
        }
        node.tick().await;
    }
    pred().await
}

/// The probed Service `id`, on a node that launches on the simulated VMM under the production
/// `VmDriver` and probes through the production probe runner over the guest-stream dial port, with
/// every probe passing, ticked until its replica is `Running` and `Stable` (liveness supervision
/// begins there). Returns the node and the running allocation.
pub async fn boot_probed_service(dir: &tempfile::TempDir, id: &str) -> (Node, AllocationId) {
    let node = Node::boot_with_volumes(dir, VolumeNode::NoPool).await;
    node.probes_pass();
    let reply = node.submit(probed_service_spec(id, 8080)).await;
    assert!(reply.ok(), "submit {id}: {}", reply.raw);
    node.tick_until(&format!("{id} is Running and Stable"), || async {
        node.alloc_rows(id).await.iter().any(|row| {
            row.state == AllocState::Running
                && matches!(row.terminal, Some(TerminalCondition::Stable { .. }))
        })
    })
    .await;
    let alloc = running_alloc(&node, id).await;
    (node, alloc)
}

/// The stop intent of `alloc`, once one stands within `ticks` ticks.
pub async fn intent_within(
    node: &Node,
    id: &str,
    alloc: &AllocationId,
    ticks: usize,
) -> Option<StopIntentV1> {
    holds_within(node, ticks, || async { stop_intents(node, id).await.contains_key(alloc) })
        .await
        .then_some(())?;
    stop_intents(node, id).await.get(alloc).map(|bytes| decode(bytes))
}
