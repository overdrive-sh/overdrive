//! From the output of `quint test` to one verdict per run, and the decision that follows from a
//! verdict: the startup probe (ADR-0401, ADR-0402).
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. The shapes are crate-private, chosen by
//! DISTILL (ADR-0401, ADR-0402). The recorded
//! `quint test` outputs are in `crates/overdrive-sim/tests/fixtures/quint/`.

/// The verdict on one generated run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The run held: every action was enabled, every projected state equal, `Safety` held.
    Pass,
    /// Quint rejected the trace (an `expect` that does not hold, or an action not enabled).
    Rejected {
        /// The text Quint reported for the run.
        detail: String,
    },
    /// The tool failed: unparseable output, a run missing from the report, a typecheck failure.
    ToolError {
        /// What went wrong.
        detail: String,
    },
}

/// One verdict per expected run name, in the order given. A pure function of the exit status,
/// the combined output and the run names the module declared.
pub fn map_verdicts(
    exit_status: i32,
    output: &str,
    expected_runs: &[&str],
) -> Vec<(String, Verdict)> {
    let _ = (exit_status, output, expected_runs);
    panic!("RED scaffold: map_verdicts is not implemented (ADR-0401)")
}

/// The pinned minimum Quint version (the version V-6 measured).
pub const MINIMUM_QUINT_VERSION: &str = "0.32.0";

/// The startup probe's decision: `quint --version` is at least [`MINIMUM_QUINT_VERSION`], the
/// accept canary passes, and the reject canary is rejected as an assertion failure (not a tool
/// error). `Err` carries the reason printed after `dst: REFUSED quint:`.
pub fn probe_outcome(
    version_output: &str,
    accept_canary: &Verdict,
    reject_canary: &Verdict,
) -> Result<(), String> {
    let _ = (version_output, accept_canary, reject_canary);
    panic!("RED scaffold: probe_outcome is not implemented (ADR-0402)")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_PASS: &str = include_str!("../../../tests/fixtures/quint/quint-test-all-pass.txt");
    const REJECTIONS: &str =
        include_str!("../../../tests/fixtures/quint/quint-test-rejections.txt");
    const TYPECHECK_ERROR: &str =
        include_str!("../../../tests/fixtures/quint/quint-test-typecheck-error.txt");

    fn verdict_of(verdicts: &[(String, Verdict)], run: &str) -> Verdict {
        verdicts
            .iter()
            .find(|(name, _)| name == run)
            .unwrap_or_else(|| panic!("no verdict for run {run}"))
            .1
            .clone()
    }

    /// Contract: runs the report lists as passing are `Pass`. Oracle: the verdict per run over a
    /// recorded real `quint test` output. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn runs_reported_as_passing_are_pass() {
        let verdicts = map_verdicts(0, ALL_PASS, &["trace_1", "trace_2"]);

        assert_eq!(
            verdicts,
            vec![("trace_1".to_owned(), Verdict::Pass), ("trace_2".to_owned(), Verdict::Pass),]
        );
    }

    /// Contract: an `expect` that does not hold and an action that is not enabled are both
    /// rejections of the trace, and one rejection does not hide a passing sibling. Oracle: the
    /// verdict per run over a recorded real output holding a pass, a state mismatch and a
    /// disabled action. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn a_state_mismatch_and_a_disabled_action_are_rejections_beside_a_passing_run() {
        let verdicts = map_verdicts(1, REJECTIONS, &["trace_1", "trace_2", "trace_3"]);

        assert_eq!(verdict_of(&verdicts, "trace_1"), Verdict::Pass);
        match verdict_of(&verdicts, "trace_2") {
            Verdict::Rejected { detail } => assert!(
                detail.contains("Expect condition does not hold true"),
                "the rejection must carry Quint's text; got {detail:?}"
            ),
            other => panic!("trace_2 must be rejected, got {other:?}"),
        }
        match verdict_of(&verdicts, "trace_3") {
            Verdict::Rejected { detail } => assert!(
                detail.contains("Cannot continue to \"expect\""),
                "the rejection must carry Quint's text; got {detail:?}"
            ),
            other => panic!("trace_3 must be rejected, got {other:?}"),
        }
    }

    /// Contract: a typecheck failure is a tool error for every run, never a rejection of a
    /// trace. Oracle: the verdict per run over a recorded real typecheck failure. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn a_typecheck_failure_is_a_tool_error_for_every_run() {
        let verdicts = map_verdicts(1, TYPECHECK_ERROR, &["trace_1", "trace_2"]);

        for (run, verdict) in &verdicts {
            assert!(
                matches!(verdict, Verdict::ToolError { .. }),
                "run {run} must be a tool error after a typecheck failure; got {verdict:?}"
            );
        }
        assert_eq!(verdicts.len(), 2, "one verdict per expected run");
    }

    /// Contract: a run the report does not mention is a tool error, never a pass. Oracle: the
    /// verdict of a run name absent from a recorded real output, beside a present one. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn a_run_missing_from_the_report_is_a_tool_error() {
        let verdicts = map_verdicts(0, ALL_PASS, &["trace_1", "trace_9"]);

        assert_eq!(verdict_of(&verdicts, "trace_1"), Verdict::Pass);
        assert!(
            matches!(verdict_of(&verdicts, "trace_9"), Verdict::ToolError { .. }),
            "a run absent from the report must be a tool error"
        );
    }

    /// Contract: a run is matched by its whole name: `trace_10` in the report is not `trace_1`
    /// (a chunk holds up to ten runs). Oracle: the verdicts over a report in the recorded `quint
    /// test` line shape that lists `trace_10` alone. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn a_run_is_matched_by_its_whole_name_so_trace_10_is_not_trace_1() {
        let output = "\n  ok\n    ok trace_10 passed 1 test(s)\n\n  1 passing (10ms)\n";

        let verdicts = map_verdicts(0, output, &["trace_1", "trace_10"]);

        assert!(
            matches!(verdict_of(&verdicts, "trace_1"), Verdict::ToolError { .. }),
            "trace_1 is absent from the report; trace_10's line must not stand for it"
        );
        assert_eq!(verdict_of(&verdicts, "trace_10"), Verdict::Pass);
    }

    /// Contract: output that is not a `quint test` report is a tool error for every run. Oracle:
    /// the verdicts over empty and garbage output. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_verdicts is not implemented")]
    fn unparseable_output_is_a_tool_error_for_every_run() {
        for output in ["", "segmentation fault\n"] {
            let verdicts = map_verdicts(139, output, &["trace_1"]);
            assert!(
                matches!(verdicts[0].1, Verdict::ToolError { .. }),
                "output {output:?} must be a tool error; got {:?}",
                verdicts[0].1
            );
        }
    }

    /// Contract: the startup probe refuses a Quint older than the pinned minimum, an accept
    /// canary that does not pass, and a reject canary that is not an assertion rejection (a tool
    /// error does not count: the probe must see the tool reject, not fail). Oracle: the probe's
    /// decision and reason. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: probe_outcome is not implemented")]
    fn the_probe_refuses_an_unfit_quint_and_accepts_a_fit_one() {
        let rejected =
            Verdict::Rejected { detail: "Expect condition does not hold true".to_owned() };
        let tool_error = Verdict::ToolError { detail: "parsing failed".to_owned() };

        assert_eq!(probe_outcome("0.32.0\n", &Verdict::Pass, &rejected), Ok(()));
        assert_eq!(probe_outcome("0.33.1\n", &Verdict::Pass, &rejected), Ok(()));
        assert!(probe_outcome("0.31.9\n", &Verdict::Pass, &rejected).is_err(), "too old");
        // The comparison is numeric per component, not textual.
        assert_eq!(probe_outcome("0.100.0\n", &Verdict::Pass, &rejected), Ok(()));
        assert_eq!(probe_outcome("1.0.0\n", &Verdict::Pass, &rejected), Ok(()));
        assert!(probe_outcome("0.4.0\n", &Verdict::Pass, &rejected).is_err(), "0.4.0 < 0.32.0");
        assert!(probe_outcome("garbage", &Verdict::Pass, &rejected).is_err(), "no version");
        assert!(probe_outcome("0.32.0\n", &rejected, &rejected).is_err(), "accept canary rejected");
        assert!(
            probe_outcome("0.32.0\n", &Verdict::Pass, &Verdict::Pass).is_err(),
            "reject canary passed"
        );
        assert!(
            probe_outcome("0.32.0\n", &Verdict::Pass, &tool_error).is_err(),
            "reject canary must be rejected as an assertion failure, not a tool error"
        );
    }
}
