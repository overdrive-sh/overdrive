//! Pure instance selection (C5).

use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};

use super::TunnelRefusal;

/// Selects the allocation a tunnel dials: the pinned one when eligible
/// (`AllocNotRunning` otherwise, never another instance), else the eligible
/// row with the greatest `updated_at` (ties: greatest `AllocationId`).
///
/// Eligible: a row of `workload` on `node`, `Running`, with a workload
/// address. The row read is a hint; the owner's dial is the authority.
///
/// # Errors
///
/// [`TunnelRefusal::AllocNotRunning`] when `pin` is not an eligible row;
/// [`TunnelRefusal::NoRunningInstance`] when nothing is eligible.
pub fn select_tunnel_allocation(
    rows: &[AllocStatusRow],
    workload: &WorkloadId,
    node: &NodeId,
    pin: Option<&AllocationId>,
) -> Result<AllocationId, TunnelRefusal> {
    let on_this_node = || rows.iter().filter(|r| &r.workload_id == workload && &r.node_id == node);
    let eligible = || {
        on_this_node().filter(|r| r.state == AllocState::Running && r.workload_addr.is_some())
    };
    if let Some(pin) = pin {
        return eligible()
            .find(|r| &r.alloc_id == pin)
            .map(|chosen| chosen.alloc_id.clone())
            .ok_or(TunnelRefusal::AllocNotRunning);
    }
    eligible()
        .reduce(|best, candidate| if supersedes(candidate, best) { candidate } else { best })
        .map(|chosen| chosen.alloc_id.clone())
        .ok_or_else(|| TunnelRefusal::NoRunningInstance {
            workload: workload.clone(),
            observed: distinct_states(on_this_node().map(|r| r.state)),
        })
}

/// Whether `candidate` is chosen over `best`: the greater `updated_at`
/// (counter, then writer) wins; an identical timestamp falls to the greater
/// `AllocationId`.
fn supersedes(candidate: &AllocStatusRow, best: &AllocStatusRow) -> bool {
    if candidate.updated_at == best.updated_at {
        return candidate.alloc_id > best.alloc_id;
    }
    candidate.updated_at.dominates(&best.updated_at)
}

/// The distinct states, each once, in `AllocState` declaration order.
fn distinct_states(states: impl Iterator<Item = AllocState>) -> Vec<AllocState> {
    let mut present = [false; 6];
    for state in states {
        present[declaration_rank(state)] = true;
    }
    ALL_STATES.into_iter().filter(|s| present[declaration_rank(*s)]).collect()
}

const ALL_STATES: [AllocState; 6] = [
    AllocState::Pending,
    AllocState::Running,
    AllocState::Draining,
    AllocState::Suspended,
    AllocState::Terminated,
    AllocState::Failed,
];

const fn declaration_rank(state: AllocState) -> usize {
    match state {
        AllocState::Pending => 0,
        AllocState::Running => 1,
        AllocState::Draining => 2,
        AllocState::Suspended => 3,
        AllocState::Terminated => 4,
        AllocState::Failed => 5,
    }
}
