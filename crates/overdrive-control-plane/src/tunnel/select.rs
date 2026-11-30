//! Pure instance selection (C5).
// SCAFFOLD: true
#![allow(clippy::needless_pass_by_value, clippy::doc_markdown)]

use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::observation_store::AllocStatusRow;

use super::TunnelRefusal;

/// Selects the allocation a tunnel dials: the pinned one when eligible, else
/// the eligible row with the greatest `updated_at` (ties: greatest
/// `AllocationId`).
pub fn select_tunnel_allocation(
    _rows: &[AllocStatusRow],
    _workload: &WorkloadId,
    _node: &NodeId,
    _pin: Option<&AllocationId>,
) -> Result<AllocationId, TunnelRefusal> {
    panic!("RED scaffold: tunnel allocation selection is not implemented")
}
