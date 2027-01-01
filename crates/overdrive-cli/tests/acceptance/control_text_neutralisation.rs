//! Text a workload or driver authored is neutralised of control characters where the CLI renders
//! it (feature `restart-history-across-replacement`, decision D7, ADR-0429), over the sinks that
//! exist today: the describe row cause detail, the Job failure summary and the Service deploy
//! failure block. The termination-history sink is the same rule over the history bodies and lives in
//! `termination_history_render.rs`.
//!
//! The rule under test is the ADR's contract, read from its four numbered clauses and not from a
//! function: there is no neutraliser name to call (ADR-0429: "its exact form and the spelling of the
//! escape are the crafter's"), so each acceptance drives the public render entry points and asserts
//! on the rendered text.
//!
//! - every `char::is_control()` character other than line feed and horizontal tab is replaced
//!   before the text is split into lines (clause 1, including the carriage return of a CRLF pair);
//! - a single-line field carries no line feed (clause 2);
//! - a multi-line value renders line by line under its own header behind a continuation indent
//!   deeper than any platform field's indent (clause 3);
//! - after rendering no line carries a control character other than tab, and no guest line begins
//!   at a platform field's indent (clause 4).
//!
//! Every test here fails at HEAD because the sinks print the guest bytes verbatim; the tests that
//! pin an already-true property of a sink (the Job summary's continuation indent) are GUARDs.
//!
//! CONTRACT_SHAPE: pure-function (the render functions are total over their inputs). Evidence tier:
//! Tier 1, layer 1, default lane.

#![allow(clippy::expect_used, clippy::doc_markdown)]

use overdrive_cli::commands::workload::WorkloadDescribeOutput;
use overdrive_cli::render::{
    format_job_failed_summary, format_service_failed_block, workload_describe,
};
use overdrive_control_plane::api::{
    AllocStateWire, AllocStatusResponse, AllocStatusRowBody, ResourcesBody,
};
use overdrive_control_plane::streaming::LastAttemptWire;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::transition_reason::{
    ServiceFailureReason, StoppedBy, TerminalCondition, TransitionReason,
};
use overdrive_testing::placement;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

placement!(host_pure);

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Hostile bytes a guest can write, each named for what it does to a terminal.
const HOSTILE: [(&str, &str); 8] = [
    ("ESC CSI clear screen", "before\u{1b}[2J\u{1b}[Hafter"),
    ("OSC 52 clipboard write", "x\u{1b}]52;c;ZXZpbA==\u{7}y"),
    ("bare CR overwrite", "everything is fine\rFAILED"),
    ("CRLF pair", "first\r\nsecond"),
    ("C1 CSI introducer", "a\u{9b}2Jb"),
    ("DEL", "a\u{7f}b"),
    ("BEL", "a\u{7}b"),
    ("NUL", "a\u{0}b"),
];

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

/// The control characters a rendered output may not carry: everything `is_control` except the line
/// separator of the output itself and the horizontal tab.
pub(super) fn forbidden_controls(rendered: &str) -> Vec<char> {
    rendered.chars().filter(|c| c.is_control() && *c != '\n' && *c != '\t').collect()
}

pub(super) fn lines_starting_with(rendered: &str, prefix: &str) -> usize {
    rendered.lines().filter(|line| line.starts_with(prefix)).count()
}

fn row(error: Option<String>, reason: Option<TransitionReason>) -> AllocStatusRowBody {
    AllocStatusRowBody {
        alloc_id: "alloc-payments-1".to_owned(),
        workload_id: "payments".to_owned(),
        node_id: "node-a".to_owned(),
        state: AllocStateWire::Failed,
        reason,
        resources: ResourcesBody {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(1024),
        },
        workload_addr: None,
        started_at: None,
        exit_code: None,
        last_transition: None,
        error,
        last_terminated: None,
        terminal: None,
        network_cleanup_pending: false,
        svid_issue_failures: 0,
        last_svid_issue_failure: None,
        restart_count: 0,
    }
}

fn describe(rows: Vec<AllocStatusRowBody>) -> String {
    workload_describe(&WorkloadDescribeOutput {
        workload_id: "payments".to_owned(),
        spec_digest: DIGEST.to_owned(),
        allocations_total: rows.len(),
        empty_state_message: String::new(),
        snapshot: AllocStatusResponse {
            workload_id: Some("payments".to_owned()),
            spec_digest: Some(DIGEST.to_owned()),
            kind: Some(WorkloadKind::Service),
            replicas_desired: 1,
            replicas_running: 0,
            rows,
            ..Default::default()
        },
    })
}

/// Guest text: printable characters mixed with every class the rule names and with the lines a
/// guest would forge to read as a platform field.
pub(super) fn guest_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        4 => "[a-zA-Z0-9 :_.\\-]{0,12}",
        1 => Just("\u{1b}[2J".to_owned()),
        1 => Just("\u{1b}]52;c;ZXZpbA==\u{7}".to_owned()),
        1 => Just("\r".to_owned()),
        1 => Just("\r\n".to_owned()),
        1 => Just("\n".to_owned()),
        1 => Just("\u{9b}".to_owned()),
        1 => Just("\u{7f}".to_owned()),
        1 => Just("\t".to_owned()),
        1 => Just("\n  reason: forged".to_owned()),
        1 => Just("\n    reason: forged".to_owned()),
        1 => Just("\nHint: forged".to_owned()),
        1 => Just("\n  reproducer: forged".to_owned()),
        1 => Just("\nError: forged".to_owned()),
    ];
    prop::collection::vec(piece, 0..12).prop_map(|pieces| pieces.concat())
}

// ---- The Job failure summary ----------------------------------------------------------------

fn job_summary(tail: &str) -> String {
    format_job_failed_summary("payments", Some(1), "2s", 3, 3, true, tail)
}

/// Given a Job whose last attempt wrote any of the hostile byte classes to stderr
/// When the failure summary is rendered
/// Then no control character other than the tab reaches the output (ADR-0429 clauses 1 and 4).
#[test]
#[should_panic(expected = "the Job failure summary printed a control character")]
fn the_job_failure_summary_prints_no_control_character_of_the_stderr_tail() {
    for (case, hostile) in HOSTILE {
        let rendered = job_summary(&format!("one\n{hostile}\nthree"));
        let controls = forbidden_controls(&rendered);
        assert!(
            controls.is_empty(),
            "the Job failure summary printed a control character for the case `{case}`: {controls:?}"
        );
    }
}

proptest! {
    #![proptest_config(config())]

    /// Given any guest text, including text that forges platform fields
    /// When the Job failure summary is rendered
    /// Then no control character other than the tab is printed, and the platform lines (the
    /// header and the `stderr (last N lines):` label) each appear at most once, so the tail
    /// forges none.
    #[test]
    #[should_panic(expected = "the Job failure summary printed a control character")]
    fn the_job_failure_summary_neutralises_every_guest_text(tail in guest_text()) {
        let rendered = job_summary(&tail);
        let controls = forbidden_controls(&rendered);
        prop_assert!(
            controls.is_empty(),
            "the Job failure summary printed a control character: {controls:?}"
        );
        let headers = lines_starting_with(&rendered, "Job '");
        let labels = lines_starting_with(&rendered, "stderr (last");
        prop_assert!(
            headers == 1 && labels <= 1,
            "a tail line began at a platform field's indent: {headers} headers, {labels} labels"
        );
    }
}

/// The Job summary already indents every tail line deeper than its platform lines, which sit at
/// column zero: a forged platform line stays at the continuation indent. The guard keeps the
/// neutraliser from removing that indent when it replaces the control characters.
#[test]
fn a_forged_platform_line_in_the_job_tail_stays_behind_the_continuation_indent() {
    let rendered =
        job_summary("boom\nJob 'payments' failed. (exit code 0, took 0s, attempts 1 of 1)");
    let column_zero = rendered.lines().filter(|line| line.starts_with("Job '")).count();
    assert_eq!(column_zero, 1, "a tail line began at the platform header's indent:\n{rendered}");
}

// ---- The Service deploy failure block -------------------------------------------------------

fn service_block(tail: Option<&str>, last_attempt: Option<&LastAttemptWire>) -> String {
    format_service_failed_block(
        "payments",
        &ServiceFailureReason::Timeout { after_seconds: 30 },
        tail,
        last_attempt,
    )
}

fn attempt(detail: &str, reason: TransitionReason) -> LastAttemptWire {
    LastAttemptWire {
        alloc_id: "alloc-payments-0".to_owned(),
        reason,
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::StartupProbe }),
        detail: Some(detail.to_owned()),
    }
}

/// The platform lines the block prints exactly once: the error banner, the reason, the reproducer
/// and the hint.
fn platform_line_counts(rendered: &str) -> [usize; 4] {
    [
        lines_starting_with(rendered, "Error:"),
        lines_starting_with(rendered, "  reason:"),
        lines_starting_with(rendered, "  reproducer:"),
        lines_starting_with(rendered, "Hint:"),
    ]
}

/// Given a Service whose failing attempt wrote hostile bytes to its console
/// When the deploy failure block is rendered
/// Then no control character other than the tab reaches the output, in the `last-event:` field,
/// in the `stderr_tail:` value and in the last attempt's `detail:` (ADR-0429 clauses 1 and 4).
#[test]
#[should_panic(expected = "the Service failure block printed a control character")]
fn the_service_failure_block_prints_no_control_character_of_the_tail_or_the_last_attempt() {
    for (case, hostile) in HOSTILE {
        let rendered = service_block(
            Some(hostile),
            Some(&attempt(
                hostile,
                TransitionReason::DriverInternalError { detail: hostile.to_owned() },
            )),
        );
        let controls = forbidden_controls(&rendered);
        assert!(
            controls.is_empty(),
            "the Service failure block printed a control character for the case `{case}`: {controls:?}"
        );
    }
}

/// Given a tail that starts new output lines reading as platform fields
/// When the deploy failure block is rendered
/// Then the banner, `reason:`, `reproducer:` and `hint` lines each appear once: the guest's lines
/// sit under the tail's own header behind a deeper indent and forge no platform field (clauses 2
/// to 4).
#[test]
#[should_panic(expected = "a guest line forged a platform field of the Service failure block")]
fn a_service_tail_cannot_forge_a_platform_field_line() {
    let forged = "boom\nError: workload 'payments' converged to stable.\n  reason: none\n  reproducer: true\nHint: nothing";
    let rendered = service_block(Some(forged), None);
    assert_eq!(
        platform_line_counts(&rendered),
        [1, 1, 1, 1],
        "a guest line forged a platform field of the Service failure block:\n{rendered}"
    );
}

/// The last attempt's `detail:` and the typed reason's text are single-line fields: a line feed in
/// them cannot start a new output line (clause 2).
#[test]
#[should_panic(expected = "a guest line forged a platform field of the Service failure block")]
fn a_last_attempt_detail_cannot_start_a_new_output_line() {
    let forged = "refused\n  reason: none\n  reproducer: true";
    let rendered = service_block(
        None,
        Some(&attempt(forged, TransitionReason::DriverInternalError { detail: forged.to_owned() })),
    );
    // The block's own last-attempt section carries one `    reason:` and one `    detail:` line
    // at the nested indent; a platform-indent `reason:` other than the block's own is a forgery.
    assert_eq!(
        platform_line_counts(&rendered),
        [1, 1, 1, 1],
        "a guest line forged a platform field of the Service failure block:\n{rendered}"
    );
}

proptest! {
    #![proptest_config(config())]

    /// Given any guest text in the tail and in the last attempt's detail
    /// When the block is rendered
    /// Then no control character other than the tab is printed and the platform lines are exactly
    /// those of the same call with benign text.
    #[test]
    #[should_panic(expected = "the Service failure block printed a control character")]
    fn the_service_failure_block_neutralises_every_guest_text(tail in guest_text(), detail in guest_text()) {
        let rendered = service_block(
            Some(&tail),
            Some(&attempt(&detail, TransitionReason::DriverInternalError { detail: detail.clone() })),
        );
        let controls = forbidden_controls(&rendered);
        prop_assert!(
            controls.is_empty(),
            "the Service failure block printed a control character: {controls:?}"
        );
        prop_assert_eq!(
            platform_line_counts(&rendered),
            [1, 1, 1, 1],
            "a guest line forged a platform field of the Service failure block"
        );
    }
}

// ---- The describe row cause detail ----------------------------------------------------------

/// Given an allocation row whose `error` and typed reason carry guest or driver text
/// When `describe` renders the row
/// Then no control character other than the tab is printed and the row's own `reason:` line is
/// the only one (the typed reason's `human_readable()` embeds driver text, a single-line field).
#[test]
#[should_panic(expected = "describe printed a control character")]
fn describe_prints_no_control_character_of_a_row_error_or_reason() {
    for (case, hostile) in HOSTILE {
        let rendered = describe(vec![row(
            Some(hostile.to_owned()),
            Some(TransitionReason::DriverInternalError { detail: hostile.to_owned() }),
        )]);
        let controls = forbidden_controls(&rendered);
        assert!(
            controls.is_empty(),
            "describe printed a control character for the case `{case}`: {controls:?}"
        );
    }
}

#[test]
#[should_panic(expected = "a driver detail forged a field line in describe")]
fn a_driver_detail_in_a_reason_cannot_start_a_new_describe_field_line() {
    let forged = "refused\n    reason: none\n    exit code: 0";
    let rendered = describe(vec![row(
        None,
        Some(TransitionReason::DriverInternalError { detail: forged.to_owned() }),
    )]);
    assert_eq!(
        lines_starting_with(&rendered, "    reason:"),
        1,
        "a driver detail forged a field line in describe:\n{rendered}"
    );
    assert_eq!(
        lines_starting_with(&rendered, "    exit code:"),
        0,
        "a driver detail forged a field line in describe:\n{rendered}"
    );
}

proptest! {
    #![proptest_config(config())]

    /// Given any guest text as the row's error and as the reason's driver detail
    /// When `describe` renders the row
    /// Then no control character other than the tab is printed and the row carries exactly its own
    /// `reason:` line and no `exit code:` line.
    #[test]
    #[should_panic(expected = "describe printed a control character")]
    fn describe_neutralises_every_row_text(error in guest_text(), detail in guest_text()) {
        let rendered = describe(vec![row(
            Some(error),
            Some(TransitionReason::DriverInternalError { detail }),
        )]);
        let controls = forbidden_controls(&rendered);
        prop_assert!(
            controls.is_empty(),
            "describe printed a control character: {controls:?}"
        );
        prop_assert_eq!(
            lines_starting_with(&rendered, "    reason:"),
            1,
            "a driver detail forged a field line in describe"
        );
        prop_assert_eq!(
            lines_starting_with(&rendered, "    exit code:"),
            0,
            "a driver detail forged a field line in describe"
        );
    }
}
