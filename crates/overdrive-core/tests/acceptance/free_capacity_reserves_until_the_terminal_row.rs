//! A stopped allocation keeps its capacity reserved until its row is terminal (feature
//! `restart-history-across-replacement`, V-11: `free_capacity` is not a reader of the standing stop
//! intent, so an allocation whose stop is in flight holds its reservation).
//!
//! `free_capacity` reads only the row: the allocation reserves while its row is `Running` and stops
//! reserving when the row is in any other state. The stop path keeps the row `Running` until the
//! exit observer writes the terminal row (ADR-0443), so the reservation is released exactly then. A
//! GUARD: the behaviour holds at HEAD and must hold after the join lands.
//!
//! CONTRACT_SHAPE: pure-function. Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use overdrive_core::scheduler::free_capacity;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};

use super::scheduler_common::{make_alloc_running, make_node, res};

/// Given a node with one allocation on it
/// When the allocation's row is `Running` and when it is in each other state
/// Then the `Running` row reserves one envelope and no other state reserves anything.
#[test]
fn an_allocation_reserves_capacity_exactly_while_its_row_is_running() {
    let node = make_node("local", res(1_000, 4 * 1024 * 1024 * 1024));
    let per_alloc = res(400, 1024 * 1024 * 1024);
    let running = make_alloc_running("alloc-payments-0", "payments", "local");

    let held = free_capacity(&node, std::slice::from_ref(&running), &per_alloc);
    assert_eq!(held.cpu.millis(), 600, "a Running row reserves one envelope of CPU");
    assert_eq!(
        held.memory.bytes(),
        3 * 1024 * 1024 * 1024,
        "a Running row reserves one envelope of memory"
    );

    for state in
        [AllocState::Pending, AllocState::Suspended, AllocState::Terminated, AllocState::Failed]
    {
        let ended = AllocStatusRow { state, ..running.clone() };
        let free = free_capacity(&node, std::slice::from_ref(&ended), &per_alloc);
        assert_eq!(
            (free.cpu.millis(), free.memory.bytes()),
            (node.capacity.cpu.millis(), node.capacity.memory.bytes()),
            "a {state:?} row must reserve nothing"
        );
    }
}
