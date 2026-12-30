//! Submitting one `[vm]` job through the public API and polling its first allocation row.
//!
//! The pollers share one row-selection rule (the first row the API lists), one timeout message and
//! one fail-fast rule, so a scenario file never carries a poller of its own.

use std::path::Path;
use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse, AllocStatusRowBody};
use overdrive_core::TransitionReason;
use overdrive_core::transition_reason::StoppedBy;

use crate::PublicApi;

/// How often a state poller re-reads the row.
const STATE_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// How often a terminal-condition poller re-reads the row.
const TERMINAL_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Whether `state` is one an allocation never leaves (a restart is a fresh allocation).
const fn is_terminal_state(state: AllocStateWire) -> bool {
    matches!(state, AllocStateWire::Terminated | AllocStateWire::Failed)
}

/// What one poll saw: whether the wanted row was reached, the last response, and every distinct
/// state the first row passed through, in order.
#[derive(Debug)]
pub struct RowPoll {
    pub reached: bool,
    pub last: AllocStatusResponse,
    pub observed: Vec<AllocStateWire>,
}

impl PublicApi {
    /// Submit one single-replica VM Job (`job` + `vm` + `resources`) through the public API and
    /// return its id. Each allocation sources its own kernel and rootfs from its `vm` block.
    ///
    /// Every VM deploy checks the server's acknowledgement: [`PublicApi::submit_workload`] asserts
    /// the response is `200`, names the submitted `id` as its `workload_id`, and reports the
    /// outcome `inserted`.
    pub async fn deploy_vm_job(
        &self,
        id: &str,
        command: &str,
        kernel: &Path,
        rootfs: &Path,
    ) -> String {
        self.deploy_vm_job_sized(id, command, kernel, rootfs, "500m", "128MiB").await
    }

    /// [`Self::deploy_vm_job`] with the declared `[resources]` figures (`cpu` as `"2000m"`,
    /// `memory` as `"2147483648B"`) chosen by the caller.
    pub async fn deploy_vm_job_sized(
        &self,
        id: &str,
        command: &str,
        kernel: &Path,
        rootfs: &Path,
        cpu: &str,
        memory: &str,
    ) -> String {
        let body = serde_json::json!({ "spec": {
            "kind": "job",
            "id": id,
            "replicas": 1,
            "resources": { "cpu": cpu, "memory": memory },
            "vm": { "command": command, "args": [], "kernel": kernel, "rootfs": rootfs },
        }});
        self.submit_workload(id, &body).await;
        id.to_owned()
    }

    /// One read of the workload's allocation rows; a failed read panics naming the cause.
    pub async fn describe_once(&self, workload_id: &str) -> AllocStatusResponse {
        self.try_alloc_status(workload_id)
            .await
            .unwrap_or_else(|cause| panic!("workload status must succeed while polling: {cause}"))
    }

    /// Poll the first allocation row until `wanted` accepts it or `max_wait` expires. Never
    /// panics on a timeout: the caller reads `reached`.
    pub async fn poll_first_row(
        &self,
        workload_id: &str,
        max_wait: Duration,
        interval: Duration,
        wanted: impl Fn(&AllocStatusRowBody) -> bool + Send,
    ) -> RowPoll {
        let deadline = tokio::time::Instant::now() + max_wait;
        let mut observed = Vec::new();
        loop {
            let last = self.describe_once(workload_id).await;
            if let Some(row) = last.rows.first() {
                if observed.last() != Some(&row.state) {
                    observed.push(row.state);
                }
                if wanted(row) {
                    return RowPoll { reached: true, last, observed };
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return RowPoll { reached: false, last, observed };
            }
            tokio::time::sleep(interval).await;
        }
    }

    /// Poll until the first row is in `wanted`; panics on a timeout.
    ///
    /// Fails at once when `wanted` is not terminal and the first row is: an allocation never
    /// leaves `Terminated` or `Failed`, and this poller reads only the first row, so such a row
    /// can never become wanted. Waiting out `max_wait` would only delay the same verdict.
    pub async fn poll_until_state(
        &self,
        workload_id: &str,
        wanted: AllocStateWire,
        max_wait: Duration,
    ) -> RowPoll {
        let fail_fast = !is_terminal_state(wanted);
        let poll = self
            .poll_first_row(workload_id, max_wait, STATE_POLL_INTERVAL, |row| {
                row.state == wanted || (fail_fast && is_terminal_state(row.state))
            })
            .await;
        let row = poll.last.rows.first();
        assert!(
            poll.reached,
            "workload {workload_id} did not reach {wanted:?} within {max_wait:?}; observed: \
             {:?}; last row: {row:?}",
            poll.observed,
        );
        assert!(
            row.is_some_and(|row| row.state == wanted),
            "workload {workload_id} reached the terminal state {:?} and can never reach \
             {wanted:?}; observed: {:?}; row: {row:?}",
            row.map(|row| row.state),
            poll.observed,
        );
        poll
    }

    /// [`Self::poll_until_state`] for `Running`.
    pub async fn poll_until_running(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> AllocStatusResponse {
        self.poll_until_state(workload_id, AllocStateWire::Running, max_wait).await.last
    }

    /// [`Self::poll_until_state`] for `Terminated`.
    pub async fn poll_until_terminated(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> AllocStatusResponse {
        self.poll_until_state(workload_id, AllocStateWire::Terminated, max_wait).await.last
    }

    /// [`Self::poll_until_state`] for `Failed`, with every state the row passed through.
    pub async fn poll_until_failed_recording_states(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> (AllocStatusResponse, Vec<AllocStateWire>) {
        let poll = self.poll_until_state(workload_id, AllocStateWire::Failed, max_wait).await;
        (poll.last, poll.observed)
    }

    /// Poll until the first row is terminal with its terminal condition recorded; `None` when
    /// `max_wait` expires first.
    pub async fn try_poll_until_terminal(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> Option<AllocStatusResponse> {
        let poll = self
            .poll_first_row(workload_id, max_wait, TERMINAL_POLL_INTERVAL, |row| {
                is_terminal_state(row.state) && row.terminal.is_some()
            })
            .await;
        poll.reached.then_some(poll.last)
    }

    /// [`Self::try_poll_until_terminal`]; panics on a timeout.
    pub async fn poll_until_terminal(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> AllocStatusResponse {
        if let Some(terminal) = self.try_poll_until_terminal(workload_id, max_wait).await {
            return terminal;
        }
        let last = self.describe_once(workload_id).await;
        panic!(
            "workload {workload_id} did not reach a terminal state within {max_wait:?}; last \
             row: {:?}",
            last.rows.first(),
        );
    }

    /// Poll until the workload has rows and every row is terminal; panics on a timeout.
    ///
    /// Unlike [`Self::poll_until_terminal`], which reads the first row only, this waits out a
    /// workload whose history holds more than one allocation (a predecessor and its replacement),
    /// so a caller that stops the workload knows its hypervisor is reaped.
    pub async fn poll_until_every_row_terminal(
        &self,
        workload_id: &str,
        max_wait: Duration,
    ) -> AllocStatusResponse {
        let deadline = tokio::time::Instant::now() + max_wait;
        loop {
            let last = self.describe_once(workload_id).await;
            if !last.rows.is_empty() && last.rows.iter().all(|row| is_terminal_state(row.state)) {
                return last;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {workload_id} did not settle every retained allocation row terminal \
                 within {max_wait:?}; rows={:?}",
                last.rows,
            );
            tokio::time::sleep(STATE_POLL_INTERVAL).await;
        }
    }

    /// Poll until Platform Reclamation retains `predecessor_id` as `Terminated` and a distinct
    /// allocation is `Running` with fresh-row history (no restarts, no prior termination);
    /// panics on a timeout.
    pub async fn poll_until_fresh_vm_running_after_reclaim(
        &self,
        workload_id: &str,
        predecessor_id: &str,
        max_wait: Duration,
    ) -> AllocStatusResponse {
        let deadline = tokio::time::Instant::now() + max_wait;
        loop {
            let out = self.describe_once(workload_id).await;
            let predecessor_retained = out.rows.iter().any(|row| {
                row.alloc_id == predecessor_id
                    && row.state == AllocStateWire::Terminated
                    && matches!(
                        row.reason,
                        Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
                    )
            });
            let fresh_running = out.rows.iter().any(|row| {
                row.alloc_id != predecessor_id
                    && row.state == AllocStateWire::Running
                    && row.restart_count == 0
                    && row.last_terminated.is_none()
            });
            if predecessor_retained && fresh_running {
                return out;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {workload_id} did not retain predecessor {predecessor_id} and publish a \
                 fresh Running VM within {max_wait:?}; rows={:?}",
                out.rows,
            );
            tokio::time::sleep(STATE_POLL_INTERVAL).await;
        }
    }
}
