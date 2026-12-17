#![allow(clippy::expect_used, clippy::unwrap_used)]
//! Acceptance scenarios for step 06-02 — default invariant catalogue
//! evaluates and green-passes within the wall-clock budget.
//!
//! Covers:
//!
//! * §1.1 WS-1 — clean-clone `cargo dst` is green within <60 s.
//! * §7.1 scenario 1 — harness reports every Sim adapter and a real
//!   `LocalIntentStore` backing the run.
//! * §7.1 scenario 2 — every scenario of `Invariant::ALL` ran (the loop below).
//!
//! The run passes `--validate-every 0`:
//! the catalogue includes the four scenarios with a Quint spec, and a test run by nextest must
//! never reach the `quint` spawn (ADR-0402, ruling 2026-12-09). The catalogue is `Invariant::ALL`;
//! no test keeps its own list.
//!
//! Each scenario invokes the compiled `dst` binary as a subprocess,
//! following the DWD-04 / ADR-0005 driving-port discipline. Artifact
//! assertions read `summary.json` — the single source of truth on what
//! actually ran.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use overdrive_sim::Invariant;

/// Absolute path to the compiled `dst` binary for the current cargo
/// test invocation. `CARGO_BIN_EXE_dst` is injected by Cargo.
fn dst_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_dst"))
}

fn workspace_root() -> PathBuf {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    crate_dir
        .parent()
        .expect("overdrive-sim crate dir must have a parent")
        .parent()
        .expect("crates/ must have a parent (the workspace root)")
        .to_path_buf()
}

fn run_dst(target_dir: &Path, extra_args: &[&str]) -> Output {
    let mut cmd = Command::new(dst_bin());
    for arg in extra_args {
        cmd.arg(arg);
    }
    cmd.current_dir(workspace_root());
    cmd.env("CARGO_TARGET_DIR", target_dir);
    cmd.output().expect("dst binary must be invokable")
}

fn read_summary(target_dir: &Path) -> serde_json::Value {
    let path = target_dir.join("dst").join("summary.json");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("summary.json must exist at {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("summary.json must be valid JSON")
}

/// The catalogue's scenarios, by canonical name: `Invariant::ALL` itself, so no test keeps a list
/// that can drift from it.
fn catalogue() -> Vec<&'static str> {
    Invariant::ALL.iter().map(|invariant| invariant.as_canonical()).collect()
}

// -----------------------------------------------------------------------------
// §1.1 WS-1 — Clean-clone cargo dst is green within the wall-clock budget
// -----------------------------------------------------------------------------

/// The whole default catalogue runs, every invariant passes, and the
/// wall-clock budget (<60 s per KPI K1) is met.
///
/// Pending RED: the binary does not yet accept `--validate-every`, so the run exits 2 and its
/// stderr is in the assertion message.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "unexpected argument '--validate-every'")]
fn default_catalogue_is_green_within_wall_clock_budget() {
    let target = tempfile::tempdir().expect("tempdir for CARGO_TARGET_DIR");
    let out = run_dst(target.path(), &["--seed", "42", "--validate-every", "0"]);

    assert!(
        out.status.success(),
        "dst --seed 42 must succeed; stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );

    let summary = read_summary(target.path());

    // Seed echoed.
    assert_eq!(summary["seed"].as_u64(), Some(42), "summary seed must echo --seed; got {summary}");

    // Every invariant is present, passing, and carries a non-empty host.
    let invariants = summary["invariants"].as_array().expect("invariants array");
    assert_eq!(invariants.len(), catalogue().len(), "catalogue length");

    for expected in catalogue() {
        let entry = invariants
            .iter()
            .find(|e| e["name"].as_str() == Some(expected))
            .unwrap_or_else(|| panic!("catalogue missing {expected}: {summary}"));
        assert_eq!(
            entry["status"].as_str(),
            Some("pass"),
            "{expected} must pass on seed=42; got {entry}",
        );
        let host = entry["host"].as_str().expect("host must be present");
        assert!(!host.is_empty(), "{expected} must report a host");
    }

    // Zero failures.
    assert_eq!(
        summary["failures"].as_array().map(Vec::len),
        Some(0),
        "green run has no failures; got {summary}",
    );

    // Wall-clock budget — KPI K1 target is 60 s on an M-class laptop.
    // CI can be slower, so the assertion is the KPI ceiling, not a tight
    // perf gate. A mutation that makes the harness sleep for minutes
    // will fail here.
    let wall_clock_ms = summary["wall_clock_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("wall_clock_ms must be a u64; got {summary}"));
    assert!(
        wall_clock_ms < 60_000,
        "wall-clock budget: KPI K1 ceiling is 60_000 ms; got {wall_clock_ms} ms (summary: {summary})",
    );
}
