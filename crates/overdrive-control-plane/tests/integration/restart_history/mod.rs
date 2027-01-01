//! Restart history across replacement (`docs/feature/restart-history-across-replacement`), driven
//! through the production composition.
//!
//! One `Node` is one lifetime of `run_server` (`workload_deletion::support`): the public HTTPS
//! surface, the injected clock and a `SimDriver` scripted only at the driven port. Every state is
//! reached through the routes, the driver's exits and the observation store's own decorated port; no
//! row, record, head or tally is seeded. The oracle is the `alloc_status` handler's JSON, read by
//! field name (`terminations`, `placement_refusals`), which is the surface an operator's `describe`
//! renders.
//!
//! Every scenario is PENDING: the handler answers no history today, so each test fails at the
//! assertion that names the missing block and carries `#[should_panic(expected = ...)]` with that
//! text. The DELIVER step that makes the behaviour true removes the marker. Placement: guest group
//! `cgroup-default`, as every body that boots `run_server`.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::time::Duration;

use serde_json::Value;

use super::terminal_alloc_retirement::tick_until_running_at;
use super::workload_deletion::support::Node;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;

mod completion;
mod describe_history;
mod wire;

/// The `terminations` block of `GET /v1/allocs?job=<id>`, when the handler answers one.
pub async fn terminations(node: &Node, id: &str) -> Option<Value> {
    node.describe_lifecycle(id).await.body.get("terminations").cloned()
}

/// `terminations.count`, with a message naming the missing block when the handler has none.
pub async fn termination_count(node: &Node, id: &str) -> u64 {
    terminations(node, id)
        .await
        .expect("alloc_status carries no terminations block")
        .get("count")
        .and_then(Value::as_u64)
        .expect("terminations.count is a number")
}

/// The allocation that is `Running` now.
pub async fn running_alloc(node: &Node, id: &str) -> AllocationId {
    node.alloc_rows(id)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Running)
        .expect("a running allocation")
        .alloc_id
}

/// Crashes the running allocation of `id` through the driver's exit port and ticks until its
/// successor at `next_ordinal` runs.
pub async fn crash_until_running_at(node: &Node, id: &str, next_ordinal: u32) {
    let running = running_alloc(node, id).await;
    node.driver.inject_exit_after(
        &running,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );
    tick_until_running_at(node, id, next_ordinal).await;
}
