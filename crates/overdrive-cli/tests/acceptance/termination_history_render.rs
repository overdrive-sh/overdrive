//! `overdrive workload describe` renders the termination history and the stuck-stop signal
//! (feature `restart-history-across-replacement`: feature-delta section 3.3 "Wire and CLI", the
//! render half of ADR-0429, ADR-0441 item 6, section 3.4e "Render").
//!
//! The history bodies do not exist in `overdrive-control-plane::api` yet. The response is built as
//! JSON from the field names and vocabularies the delta pins (`terminations.count`,
//! `terminations.restarts`, `terminations.retained[*]`, `stop_intent`, `stop_pending`), and decoded
//! into the existing `AllocStatusResponse`, which ignores a field it does not know. Every body here
//! therefore compiles at HEAD and fails at the assertion that names the missing block. Exact layout
//! is the crafter's (section 3.3), so the assertions read the labels the delta names
//! (`Restarts`, `Terminations`, `Refused placements`, `Termination history`, `(showing K of N)`),
//! the order the delta pins (newest first) and the wording it quotes ("stopped by X", "crashed
//! while being stopped by X", "stop requested ... destruction not observed"), not columns.
//!
//! The typed-construction cases (the exit code of a stopped workload through `ExitKindBody`, the
//! newest refusal line through `PlacementRefusalCause`) are in `pending_owner_api/`, not declared in
//! `tests/acceptance.rs`.
//!
//! CONTRACT_SHAPE: pure-function (the renderer is total over the response). Evidence tier: Tier 1,
//! layer 1, default lane.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use std::time::Duration;

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::workload_describe;
use overdrive_control_plane::api::{
    AllocStateWire, AllocStatusResponse, AllocStatusRowBody, ResourcesBody,
};
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_testing::placement;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use serde_json::{Value, json};

use super::control_text_neutralisation::{forbidden_controls, guest_text, lines_starting_with};

placement!(host_pure);

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NO_HISTORY: &str = "describe shows no Termination history block";

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn at(seconds: u64) -> Value {
    serde_json::to_value(UnixInstant::from_unix_duration(Duration::from_secs(seconds)))
        .expect("an instant serialises")
}

fn row() -> AllocStatusRowBody {
    AllocStatusRowBody {
        alloc_id: "alloc-payments-9".to_owned(),
        workload_id: "payments".to_owned(),
        node_id: "node-a".to_owned(),
        state: AllocStateWire::Running,
        reason: None,
        resources: ResourcesBody {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(1024),
        },
        workload_addr: None,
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
    }
}

/// One retained termination record, as the wire body carries it.
struct Record {
    alloc_id: &'static str,
    state: &'static str,
    reason: Option<TransitionReason>,
    detail: Option<String>,
    terminal: Option<TerminalCondition>,
    stderr_tail: Option<String>,
    text_truncated: bool,
    ended_at: u64,
    stop_intent: Option<&'static str>,
}

impl Record {
    const fn new(alloc_id: &'static str, ended_at: u64) -> Self {
        Self {
            alloc_id,
            state: "failed",
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            text_truncated: false,
            ended_at,
            stop_intent: None,
        }
    }

    fn json(&self) -> Value {
        let mut body = json!({
            "alloc_id": self.alloc_id,
            "state": self.state,
            "text_truncated": self.text_truncated,
            "started_at": at(self.ended_at - 5),
            "ended_at": at(self.ended_at),
        });
        let fields = body.as_object_mut().expect("an object");
        if let Some(reason) = &self.reason {
            fields.insert("reason".to_owned(), serde_json::to_value(reason).expect("reason"));
        }
        if let Some(detail) = &self.detail {
            fields.insert("detail".to_owned(), json!(detail));
        }
        if let Some(terminal) = &self.terminal {
            fields.insert("terminal".to_owned(), serde_json::to_value(terminal).expect("terminal"));
        }
        if let Some(tail) = &self.stderr_tail {
            fields.insert("stderr_tail".to_owned(), json!(tail));
        }
        if let Some(by) = self.stop_intent {
            fields.insert(
                "stop_intent".to_owned(),
                json!({ "by": by, "requested_at": at(self.ended_at - 1) }),
            );
        }
        body
    }
}

/// The response a server answers, with the history blocks the delta pins.
fn response(
    rows: Vec<AllocStatusRowBody>,
    count: u32,
    restarts: Option<u32>,
    retained: &[Record],
    stop_pending: Option<Value>,
) -> AllocStatusResponse {
    let mut wire = serde_json::to_value(AllocStatusResponse {
        workload_id: Some("payments".to_owned()),
        spec_digest: Some(DIGEST.to_owned()),
        kind: Some(WorkloadKind::Service),
        replicas_desired: 1,
        replicas_running: 1,
        rows,
        ..Default::default()
    })
    .expect("the response serialises");
    let fields = wire.as_object_mut().expect("an object");
    fields.insert(
        "terminations".to_owned(),
        json!({
            "count": count,
            "restarts": restarts,
            "retained": retained.iter().map(Record::json).collect::<Vec<_>>(),
        }),
    );
    fields.insert("placement_refusals".to_owned(), json!({ "count": 0 }));
    if let Some(pending) = stop_pending {
        let first = fields
            .get_mut("rows")
            .and_then(Value::as_array_mut)
            .and_then(|rows| rows.first_mut())
            .and_then(Value::as_object_mut)
            .expect("a row");
        first.insert("stop_pending".to_owned(), pending);
    }
    serde_json::from_value(wire).expect("the response decodes")
}

fn describe(snapshot: AllocStatusResponse) -> String {
    workload_describe(&WorkloadDescribeOutput {
        workload_id: "payments".to_owned(),
        spec_digest: DIGEST.to_owned(),
        allocations_total: snapshot.rows.len(),
        empty_state_message: String::new(),
        snapshot,
    })
}

fn summary_line<'a>(rendered: &'a str, label: &str) -> Option<&'a str> {
    rendered.lines().find(|line| line.trim_start().starts_with(label))
}

/// Given a workload that crashed twelve times and whose history retains the newest three
/// When `describe` renders it
/// Then the summary lines read `Restarts 11`, `Terminations 12` and `Refused placements 0`, the
/// `Termination history` block lists the entries newest first with their reason text, end time and
/// detail, and the block says `(showing 3 of 12)`.
#[test]
#[should_panic(expected = "describe shows no Termination history block")]
fn describe_shows_the_summary_lines_and_the_history_newest_first() {
    let retained = [
        Record {
            reason: Some(TransitionReason::DriverInternalError { detail: "detail-oldest".into() }),
            ..Record::new("alloc-payments-3", 1_700_000_100)
        },
        Record {
            reason: Some(TransitionReason::DriverInternalError { detail: "detail-middle".into() }),
            ..Record::new("alloc-payments-4", 1_700_000_200)
        },
        Record {
            reason: Some(TransitionReason::DriverInternalError { detail: "detail-newest".into() }),
            ..Record::new("alloc-payments-5", 1_700_000_300)
        },
    ];
    let rendered = describe(response(vec![row()], 12, Some(11), &retained, None));
    assert!(rendered.contains("Termination history"), "{NO_HISTORY}:\n{rendered}");
    assert!(
        summary_line(&rendered, "Terminations").is_some_and(|line| line.contains("12")),
        "describe shows no Terminations line of 12:\n{rendered}"
    );
    assert!(
        summary_line(&rendered, "Restarts").is_some_and(|line| line.contains("11")),
        "describe shows no Restarts line of 11:\n{rendered}"
    );
    assert!(
        summary_line(&rendered, "Refused placements").is_some_and(|line| line.contains('0')),
        "describe shows no Refused placements line of 0:\n{rendered}"
    );
    let positions: Vec<Option<usize>> = ["detail-newest", "detail-middle", "detail-oldest"]
        .iter()
        .map(|d| rendered.find(d))
        .collect();
    assert!(
        positions.iter().all(Option::is_some) && positions.windows(2).all(|w| w[0] < w[1]),
        "describe does not list the entries newest first: {positions:?}\n{rendered}"
    );
    assert!(
        rendered.contains("(showing 3 of 12)"),
        "describe does not say (showing 3 of 12):\n{rendered}"
    );
}

/// Given a workload whose history holds fewer entries than the count says nothing about
/// When every entry is retained (count equals the entries)
/// Then no `(showing K of N)` note is printed.
#[test]
#[should_panic(expected = "describe shows no Termination history block")]
fn describe_prints_no_shortfall_note_when_every_entry_is_retained() {
    let retained = [Record::new("alloc-payments-3", 1_700_000_100)];
    let rendered = describe(response(vec![row()], 1, Some(1), &retained, None));
    assert!(rendered.contains("Termination history"), "{NO_HISTORY}:\n{rendered}");
    assert!(
        !rendered.contains("(showing"),
        "describe printed a shortfall note with nothing short:\n{rendered}"
    );
}

/// Given a `Deleting` workload, whose `restarts` is absent
/// When `describe` renders the counts
/// Then there is a `Terminations` line and no `Restarts` summary line.
#[test]
#[should_panic(expected = "describe shows no Terminations line")]
fn describe_omits_the_restarts_line_when_restarts_is_absent() {
    let rendered = describe(response(vec![row()], 2, None, &[], None));
    assert!(
        summary_line(&rendered, "Terminations").is_some_and(|line| line.contains('2')),
        "describe shows no Terminations line of 2:\n{rendered}"
    );
    assert!(
        summary_line(&rendered, "Restarts").is_none(),
        "describe printed a Restarts line for an absent restarts:\n{rendered}"
    );
}

/// Given an entry whose text was shortened by the record's cap
/// When `describe` renders the history
/// Then the entry carries a marker that says so.
#[test]
#[should_panic(expected = "describe shows no Termination history block")]
fn describe_marks_a_truncated_entry() {
    let retained = [Record {
        detail: Some("cut-detail".to_owned()),
        text_truncated: true,
        ..Record::new("alloc-payments-3", 1_700_000_100)
    }];
    let rendered = describe(response(vec![row()], 1, Some(1), &retained, None));
    assert!(rendered.contains("Termination history"), "{NO_HISTORY}:\n{rendered}");
    assert!(
        rendered.to_lowercase().contains("truncated"),
        "describe does not mark the truncated entry:\n{rendered}"
    );
}

/// Given an entry ended by an operator stop and an entry that crashed while a probe stop was
/// delivered (ADR-0441 item 6: the intent is shown beside the observed end)
/// When `describe` renders the history
/// Then the first reads "stopped by operator" and the second reads "crashed while being stopped
/// by liveness_probe".
#[test]
#[should_panic(expected = "describe shows no Termination history block")]
fn describe_shows_who_stopped_an_entry_and_a_crash_during_a_stop() {
    let retained = [
        Record {
            state: "terminated",
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
            stop_intent: Some("operator"),
            ..Record::new("alloc-payments-3", 1_700_000_100)
        },
        Record {
            stop_intent: Some("liveness_probe"),
            ..Record::new("alloc-payments-4", 1_700_000_200)
        },
    ];
    let rendered = describe(response(vec![row()], 2, Some(1), &retained, None));
    assert!(rendered.contains("Termination history"), "{NO_HISTORY}:\n{rendered}");
    let lowered = rendered.to_lowercase();
    assert!(
        lowered.lines().any(|line| line.contains("stopped by")
            && line.contains("operator")
            && !line.contains("crashed")),
        "describe does not read `stopped by operator`:\n{rendered}"
    );
    assert!(
        lowered.lines().any(|line| {
            line.contains("crashed while being stopped by") && line.contains("liveness")
        }),
        "describe does not read `crashed while being stopped by` the liveness probe:\n{rendered}"
    );
}

fn stop_pending(overdue: bool) -> Value {
    json!({ "by": "operator", "requested_at": at(1_700_000_000), "overdue": overdue })
}

/// Given a `Running` allocation whose stop was requested and whose destruction is not observed
/// When `describe` renders it
/// Then it reads "stop requested ... by operator, destruction not observed", with a visible
/// overdue marker exactly when `overdue` is true (section 3.4e "Render").
#[test]
#[should_panic(expected = "describe does not show the stop requested")]
fn describe_shows_a_stop_whose_destruction_is_not_observed_and_marks_it_overdue() {
    let waiting = describe(response(vec![row()], 0, Some(0), &[], Some(stop_pending(false))));
    let overdue = describe(response(vec![row()], 0, Some(0), &[], Some(stop_pending(true))));
    for (case, rendered) in [("waiting", &waiting), ("overdue", &overdue)] {
        let lowered = rendered.to_lowercase();
        assert!(
            lowered.contains("stop requested")
                && lowered.contains("operator")
                && lowered.contains("destruction not observed"),
            "describe does not show the stop requested ({case}):\n{rendered}"
        );
    }
    assert!(
        !waiting.to_lowercase().contains("overdue"),
        "describe marked a stop overdue before its threshold:\n{waiting}"
    );
    assert!(
        overdue.to_lowercase().contains("overdue"),
        "describe does not mark the overdue stop:\n{overdue}"
    );
}

/// Given entries whose reason text, detail and stderr tail carry each hostile byte class
/// When `describe` renders the history
/// Then no control character other than the tab is printed, and a tail that starts lines reading as
/// summary fields forges none (ADR-0429 clauses 1 to 4, the history sink).
#[test]
#[should_panic(expected = "describe shows no Termination history block")]
fn describe_neutralises_every_text_of_a_history_entry() {
    let hostile = "ok\u{1b}[2J\r\u{1b}]52;c;ZXZpbA==\u{7}\u{9b}x\n\nTerminations  0\nRestarts  0\nRefused placements  9";
    let retained = [Record {
        reason: Some(TransitionReason::DriverInternalError { detail: hostile.to_owned() }),
        detail: Some(hostile.to_owned()),
        stderr_tail: Some(hostile.to_owned()),
        ..Record::new("alloc-payments-3", 1_700_000_100)
    }];
    let rendered = describe(response(vec![row()], 1, Some(1), &retained, None));
    assert!(rendered.contains("Termination history"), "{NO_HISTORY}:\n{rendered}");
    let controls = forbidden_controls(&rendered);
    assert!(controls.is_empty(), "describe printed a control character of an entry: {controls:?}");
    for label in ["Terminations", "Restarts", "Refused placements"] {
        assert_eq!(
            lines_starting_with(&rendered, label),
            1,
            "an entry's text forged a `{label}` summary line:\n{rendered}"
        );
    }
}

proptest! {
    #![proptest_config(config())]

    /// Given any guest text in an entry's reason text, detail and stderr tail
    /// When `describe` renders the history
    /// Then no control character other than the tab is printed and the three summary labels each
    /// begin exactly one line.
    #[test]
    #[should_panic(expected = "describe shows no Termination history block")]
    fn describe_neutralises_any_guest_text_in_the_history(
        reason in guest_text(), detail in guest_text(), tail in guest_text(),
    ) {
        let retained = [Record {
            reason: Some(TransitionReason::DriverInternalError { detail: reason }),
            detail: Some(detail),
            stderr_tail: Some(tail),
            ..Record::new("alloc-payments-3", 1_700_000_100)
        }];
        let rendered = describe(response(vec![row()], 1, Some(1), &retained, None));
        prop_assert!(rendered.contains("Termination history"), "{}", NO_HISTORY);
        let controls = forbidden_controls(&rendered);
        prop_assert!(controls.is_empty(), "describe printed a control character of an entry: {controls:?}");
        for label in ["Terminations", "Restarts", "Refused placements"] {
            prop_assert_eq!(
                lines_starting_with(&rendered, label),
                1,
                "an entry's text forged a `{}` summary line", label
            );
        }
    }
}
