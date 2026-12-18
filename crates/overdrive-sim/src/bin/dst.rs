#![allow(clippy::print_stdout, clippy::print_stderr, clippy::expect_used)]
//! `cargo dst` — DST harness binary.
//!
//! ADR-0006 specifies the contract:
//!
//! * Optional `--seed <u64>` — random u64 via OS entropy if absent.
//! * Optional `--only <NAME>` — narrow to one invariant.
//! * Seed is printed on **line 1** of stdout (survives a killed run).
//! * On completion, writes:
//!   * `target/dst/output.log` — human-readable mirror of stdout.
//!   * `target/dst/summary.json` — structured summary (schema in
//!     the `Summary` struct below).
//! * Exit status mirrors the harness — zero iff every invariant passed.
//!
//! `overdrive-sim` is a binary boundary for this entry point per
//! ADR-0003; `rand::random` is permitted here (the dst-lint gate only
//! scans `crate_class = "core"` crates). Using OS entropy for the seed
//! is deliberate per ADR-0006 — the seed is the *one* place real
//! entropy enters the DST stack.
//!
//! User-facing invocation: `cargo dst [--seed N] [--only INV]` via the
//! workspace cargo alias in `.cargo/config.toml`. Direct invocation:
//! `cargo run -p overdrive-sim --bin dst -- [--seed N] [--only INV]`.

// ADR-0391: the harness seeds its runtime through `tokio::runtime::Builder::rng_seed`, which exists
// only under `--cfg tokio_unstable`. `.cargo/config.toml` sets the cfg for every unix build; a
// `RUSTFLAGS` override replaces every configured rustflag and drops it, so refuse to build rather
// than run an unseeded runtime.
#[cfg(not(tokio_unstable))]
compile_error!(
    "the dst binary needs `--cfg tokio_unstable` (set by `.cargo/config.toml` \
     `[target.'cfg(unix)'] rustflags`); a `RUSTFLAGS` override drops it"
);

use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::str::FromStr as _;

use clap::Parser;
use color_eyre::eyre::{Result, WrapErr, bail};
use serde::Serialize;

use overdrive_sim::{
    Failure, Harness, Invariant, InvariantResult, InvariantStatus, RootSeed, RunReport,
    TwinMismatch, TwinnedReport,
};

// SCAFFOLD (DISTILL, dst-seed-exploration): binary-only pure modules. DELIVER wires them in and
// removes the allow.
#[allow(dead_code)]
mod quint;

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);

#[derive(Parser, Debug)]
#[command(about = "Run the Overdrive DST harness", version)]
struct Args {
    /// Seed for the harness. Defaults to fresh OS entropy.
    #[arg(long)]
    seed: Option<RootSeed>,
    /// Run only the named invariant (e.g. `sim-observation-lww-converges`).
    #[arg(long)]
    only: Option<String>,
}

fn main() -> ExitCode {
    if let Err(err) = color_eyre::install() {
        eprintln!("failed to install color-eyre: {err}");
        return ExitCode::FAILURE;
    }
    let args = Args::parse();
    match run(args.seed, args.only.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("dst failed: {err:?}");
            ExitCode::FAILURE
        }
    }
}

/// Run the DST harness with the given `--seed` / `--only` args. Returns
/// `Ok(())` when every invariant passes; `Err` with a detailed message
/// when any invariant fails (so the binary exits non-zero).
fn run(seed: Option<RootSeed>, only: Option<&str>) -> Result<()> {
    // Resolve `--only` via the canonical Invariant enum — unknown names
    // surface as a friendly error *before* we emit the seed line, so
    // callers do not see a seed for a run that never executed.
    let only_variant = match only {
        Some(name) => Some(
            Invariant::from_str(name)
                .wrap_err_with(|| format!("--only name {name:?} is not a known invariant"))?,
        ),
        None => None,
    };

    // Resolve the seed: `--seed` overrides OS entropy. No other source
    // per ADR-0006 — env-var override belongs to 06-03.
    let effective_seed = seed.unwrap_or_else(fresh_seed);

    // Line 1 of stdout — emitted *before* building the harness so a
    // crash during composition still preserves the seed.
    println!("seed: {effective_seed}");

    // Plan the seed once and run the plan twice on independent runtimes: the two full digests
    // must agree (ADR-0396 twin check).
    let harness = only_variant.map_or_else(Harness::new, |v| Harness::new().only(v));
    let TwinnedReport { mut report, mismatches } =
        harness.run_twinned(effective_seed).wrap_err("DST harness failed to compose")?;
    fail_twin_mismatches(&mut report, &mismatches);

    // Render the human-readable log + structured summary, before we
    // propagate any failure — failure artifacts are *always* required
    // (ADR-0006 "Upload both artifacts regardless of success").
    write_artifacts(&report).wrap_err("writing DST artifacts")?;

    // Mirror the per-invariant progress to stdout so a developer
    // watching the terminal sees what ran.
    for result in &report.invariants {
        println!("{}", result_line(result));
    }

    if report.is_green() {
        println!(
            "dst: {n} invariants passed in {ms} ms (seed={seed})",
            n = report.invariants.len(),
            ms = report.wall_clock.as_millis(),
            seed = report.seed,
        );
        Ok(())
    } else {
        // Emit the failure block to stderr per ADR-0006. The first
        // failure is the canonical one for the reproduction line — the
        // JSON summary carries all of them for dashboards.
        let first =
            report.failures.first().expect("is_green() == false implies at least one failure");

        let only_arg =
            report.failures.first().map_or(String::new(), |f| format!(" --only {}", f.invariant));

        eprintln!();
        eprintln!("dst: FAILED");
        eprintln!("  seed       = {}", report.seed);
        eprintln!("  invariant  = {}", first.invariant);
        eprintln!("  tick       = {}", first.tick);
        eprintln!("  host       = {}", first.host);
        eprintln!("  cause      = {}", first.cause);
        eprintln!("  reproduce  = cargo dst --seed {}{only_arg}", report.seed);

        bail!("{n} invariant failure(s); see target/dst/summary.json", n = report.failures.len())
    }
}

/// Generate a fresh seed from OS entropy. The `dst` binary is a
/// boundary crate per ADR-0003, so `rand::random` is permitted here —
/// the dst-lint gate only scans `crate_class = "core"` crates.
fn fresh_seed() -> RootSeed {
    RootSeed::new(rand::random())
}

/// One progress line per scenario: its verdict and its full trace digest.
fn result_line(result: &InvariantResult) -> String {
    format!(
        "invariant: {name} status={status} tick={tick} host={host} digest={digest}",
        name = result.name,
        status = result.status.as_str(),
        tick = result.tick,
        host = result.host,
        digest = result.trace_digest,
    )
}

/// A scenario whose two executions of one plan differ did not pass: its result turns to a
/// failure, and the failure names the first diverging event.
fn fail_twin_mismatches(report: &mut RunReport, mismatches: &[TwinMismatch]) {
    for mismatch in mismatches {
        let cause = format!("twin-mismatch: {mismatch}");
        let Some(result) =
            report.invariants.iter_mut().find(|result| result.name == mismatch.invariant)
        else {
            continue;
        };
        result.status = InvariantStatus::Fail;
        result.cause.get_or_insert_with(|| cause.clone());
        report.failures.push(Failure {
            invariant: result.name.clone(),
            tick: result.tick,
            host: result.host.clone(),
            cause,
        });
    }
}

/// Directory artifacts land in: `$CARGO_TARGET_DIR/dst/` per ADR-0006
/// (post-rename — the artifact directory follows the producer rather
/// than the historical xtask wrapper). Respects `CARGO_TARGET_DIR`
/// when set (so per-test tempdirs work); otherwise falls back to
/// `target/`.
fn dst_artifact_dir() -> PathBuf {
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| PathBuf::from("target"), PathBuf::from);
    target.join("dst")
}

/// Structured summary written to `summary.json`.
///
/// The top-level failure fields (`invariant`, `failing_invariant`,
/// `tick`, `host`, `cause`, `reproduce`) are populated from the first
/// failure on a red run, and omitted on a green run. They exist so CI
/// dashboards can read the failure without descending into the
/// `failures` array.
///
/// # Field-naming compatibility
///
/// `.github/workflows/ci.yml` parses the top-level `.seed`, `.invariant`,
/// `.tick`, `.host`, `.reproduce` fields. The roadmap AC additionally
/// requires `.failing_invariant` + `.cause` under the same shape. Both
/// are emitted so neither consumer has to pick one — renaming any field
/// requires a matching update to the CI workflow (and the WS-3
/// acceptance test).
#[derive(Serialize)]
struct Summary {
    seed: u64,
    git_sha: String,
    toolchain: String,
    invariants: Vec<InvariantEntry>,
    failures: Vec<FailureEntry>,
    wall_clock_ms: u128,
    // Top-level failure fields — populated only on red runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failing_invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tick: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reproduce: Option<String>,
}

#[derive(Serialize)]
struct InvariantEntry {
    name: String,
    status: String,
    tick: u64,
    host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

#[derive(Serialize)]
struct FailureEntry {
    invariant: String,
    tick: u64,
    host: String,
    cause: String,
}

fn write_artifacts(report: &RunReport) -> Result<()> {
    use std::fmt::Write as _;

    let dir = dst_artifact_dir();
    std::fs::create_dir_all(&dir).wrap_err_with(|| format!("create_dir_all({})", dir.display()))?;

    // Human-readable log — mirrors stdout shape so a developer who
    // downloaded the artifact sees exactly what they would have seen
    // on the console.
    let log_path = dir.join("output.log");
    let mut log = String::new();
    writeln!(log, "seed: {}", report.seed).ok();
    for result in &report.invariants {
        writeln!(log, "{}", result_line(result)).ok();
    }
    if report.is_green() {
        writeln!(
            log,
            "dst: {n} invariants passed in {ms} ms (seed={seed})",
            n = report.invariants.len(),
            ms = report.wall_clock.as_millis(),
            seed = report.seed,
        )
        .ok();
    } else {
        for failure in &report.failures {
            writeln!(
                log,
                "FAILED: invariant={invariant} tick={tick} host={host} cause={cause}",
                invariant = failure.invariant,
                tick = failure.tick,
                host = failure.host,
                cause = failure.cause,
            )
            .ok();
        }
    }
    std::fs::write(&log_path, log).wrap_err_with(|| format!("write {}", log_path.display()))?;

    // Top-level failure fields — populated from the first failure so
    // CI dashboards + the WS-3 AC can read the failure detail without
    // descending into `failures[0]`.
    let first_failure = report.failures.first();
    let reproduce =
        first_failure.map(|f| format!("cargo dst --seed {} --only {}", report.seed, f.invariant));

    // Structured summary — CI dashboards parse this.
    let summary = Summary {
        seed: report.seed.get(),
        git_sha: git_sha(),
        toolchain: toolchain(),
        invariants: report
            .invariants
            .iter()
            .map(|r| InvariantEntry {
                name: r.name.clone(),
                status: r.status.as_str().to_owned(),
                tick: r.tick,
                host: r.host.clone(),
                cause: r.cause.clone(),
            })
            .collect(),
        failures: report
            .failures
            .iter()
            .map(|f| FailureEntry {
                invariant: f.invariant.clone(),
                tick: f.tick,
                host: f.host.clone(),
                cause: f.cause.clone(),
            })
            .collect(),
        wall_clock_ms: report.wall_clock.as_millis(),
        invariant: first_failure.map(|f| f.invariant.clone()),
        failing_invariant: first_failure.map(|f| f.invariant.clone()),
        tick: first_failure.map(|f| f.tick),
        host: first_failure.map(|f| f.host.clone()),
        cause: first_failure.map(|f| f.cause.clone()),
        reproduce,
    };
    let summary_path = dir.join("summary.json");
    let serialised = serde_json::to_string_pretty(&summary).wrap_err("serialise summary.json")?;
    std::fs::write(&summary_path, serialised)
        .wrap_err_with(|| format!("write {}", summary_path.display()))?;

    Ok(())
}

fn git_sha() -> String {
    Command::new("git").args(["rev-parse", "--short", "HEAD"]).output().ok().map_or_else(
        || "unknown".to_owned(),
        |out| {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                "unknown".to_owned()
            }
        },
    )
}

fn toolchain() -> String {
    Command::new("rustc").arg("--version").output().ok().map_or_else(
        || "unknown".to_owned(),
        |out| {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                "unknown".to_owned()
            }
        },
    )
}

/// Guard against the status enum's kebab-case serialisation silently
/// drifting — `InvariantStatus::Pass.as_str()` MUST stay "pass".
#[allow(dead_code)]
const fn _status_enum_used() -> InvariantStatus {
    InvariantStatus::Pass
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    //! Library-level unit tests — these are what cargo-mutants uses to
    //! kill mutations in this file.

    use super::*;

    #[test]
    fn fresh_seed_produces_distinct_values_across_calls() {
        let a = fresh_seed();
        let b = fresh_seed();
        // The probability of a 64-bit collision from `OsRng` is 2^-64 —
        // a flake here is signalling a mutation that pinned the seed to
        // a constant, not a real RNG collision.
        assert_ne!(a, b, "fresh_seed must sample OS entropy, not return a constant");
    }

    #[test]
    fn git_sha_is_non_empty_or_unknown_sentinel() {
        let sha = git_sha();
        assert!(!sha.is_empty(), "git_sha must never return an empty string");
        // Accept either a hex-ish short SHA (git available) or the
        // fallback sentinel. A mutation to a fixed non-sentinel string
        // (e.g. "xyzzy") will fail both branches.
        assert!(
            sha == "unknown" || sha.chars().all(|c| c.is_ascii_hexdigit()),
            "git_sha must look like a git short-SHA or the 'unknown' sentinel; got {sha:?}"
        );
    }

    #[test]
    fn toolchain_looks_like_rustc_version_or_unknown_sentinel() {
        let tc = toolchain();
        assert!(!tc.is_empty(), "toolchain must never return an empty string");
        assert!(
            tc.contains("rustc") || tc == "unknown",
            "toolchain must contain 'rustc' or be the 'unknown' sentinel; got {tc:?}"
        );
    }

    #[test]
    fn dst_artifact_dir_ends_in_dst() {
        let dir = dst_artifact_dir();
        assert_eq!(
            dir.file_name().and_then(|s| s.to_str()),
            Some("dst"),
            "artifact directory must end in 'dst' per ADR-0006; got {dir:?}"
        );
    }

    #[test]
    fn write_artifacts_writes_log_and_summary_on_green_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // Point CARGO_TARGET_DIR at our tempdir so the artifacts land
        // under tmp/dst/.
        let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());

        let report = RunReport {
            seed: RootSeed::new(1234),
            invariants: vec![overdrive_sim::InvariantResult {
                name: "sim-observation-lww-converges".to_owned(),
                status: InvariantStatus::Pass,
                tick: 100,
                host: "host-0".to_owned(),
                cause: None,
                trace_digest: "0".repeat(64).parse().expect("64 hex digits"),
                semantic_digest: "0".repeat(64).parse().expect("64 hex digits"),
                spec_trace: None,
            }],
            wall_clock: std::time::Duration::from_millis(5),
            failures: Vec::new(),
        };
        write_artifacts(&report).expect("write_artifacts");
        drop(guard);

        let log_path = tmp.path().join("dst").join("output.log");
        let summary_path = tmp.path().join("dst").join("summary.json");
        assert!(log_path.is_file());
        assert!(summary_path.is_file());

        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(log.starts_with("seed: 1234"), "log line 1 must name the seed; got {log}");
        assert!(log.contains("sim-observation-lww-converges"));
        assert!(log.contains("1 invariants passed"));

        let summary: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&summary_path).unwrap()).unwrap();
        assert_eq!(summary["seed"].as_u64(), Some(1234));
        assert_eq!(
            summary["invariants"][0]["name"].as_str(),
            Some("sim-observation-lww-converges")
        );
        assert_eq!(summary["invariants"][0]["status"].as_str(), Some("pass"));
        assert_eq!(summary["failures"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn write_artifacts_records_failures_on_red_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let guard = EnvGuard::set("CARGO_TARGET_DIR", tmp.path().to_str().unwrap());

        let report = RunReport {
            seed: RootSeed::new(9),
            invariants: vec![overdrive_sim::InvariantResult {
                name: "sim-observation-lww-converges".to_owned(),
                status: InvariantStatus::Fail,
                tick: 42,
                host: "host-1".to_owned(),
                cause: Some("two leaders".to_owned()),
                trace_digest: "0".repeat(64).parse().expect("64 hex digits"),
                semantic_digest: "0".repeat(64).parse().expect("64 hex digits"),
                spec_trace: None,
            }],
            wall_clock: std::time::Duration::from_millis(5),
            failures: vec![overdrive_sim::Failure {
                invariant: "sim-observation-lww-converges".to_owned(),
                tick: 42,
                host: "host-1".to_owned(),
                cause: "two leaders".to_owned(),
            }],
        };
        write_artifacts(&report).expect("write_artifacts");
        drop(guard);

        let log_path = tmp.path().join("dst").join("output.log");
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(
            log.contains("FAILED") && log.contains("two leaders"),
            "failure log must name FAILED and cause; got {log}"
        );

        let summary: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(tmp.path().join("dst").join("summary.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(summary["failures"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            summary["failures"][0]["invariant"].as_str(),
            Some("sim-observation-lww-converges")
        );
        assert_eq!(summary["failures"][0]["cause"].as_str(), Some("two leaders"));
    }

    /// Serialises env-var mutation across tests in this module — cargo
    /// runs `#[test]` cases in parallel threads by default, which would
    /// race two tests both setting `CARGO_TARGET_DIR` to different
    /// values and reading back the written artifact. The guard's
    /// `MutexGuard` is held for the lifetime of the `EnvGuard`, so the
    /// env-var write, the subsequent artifact write, and the artifact
    /// read all sit under the same critical section.
    static ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// RAII guard that restores (or clears) an env var on drop. Scoped
    /// narrowly to these tests; real DST code reads through the
    /// injected traits, not process env.
    struct EnvGuard {
        key: &'static str,
        prior: Option<String>,
        // Lock field ordering matters: declared last, dropped first per
        // Rust's field-drop order, so the env-var restore in
        // `Drop for EnvGuard` runs while still holding the lock.
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            // Acquire the env-mutation lock *before* reading or writing
            // the env var — a concurrent test might be mid-mutation.
            // `.unwrap_or_else(...)` tolerates poisoning: a previous
            // panicked test is still protected against interleaving,
            // the residual env-var state is restored by this guard
            // anyway, and failing here would cascade unrelated tests.
            let lock = ENV_MUTEX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let prior = std::env::var(key).ok();
            // SAFETY: Rust 2024's set_var is unsafe because concurrent
            // getenv in other threads is UB. `ENV_MUTEX` serialises all
            // env-var mutation in this module's tests; real DST code
            // never touches process env (it reads through injected
            // traits). No other thread in this process reads
            // `CARGO_TARGET_DIR` concurrently.
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, prior, _lock: lock }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: see EnvGuard::set — we still hold `_lock`.
            unsafe {
                match &self.prior {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }
}
