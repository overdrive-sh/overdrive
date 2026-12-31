//! `cargo xtask quint` — typecheck and model-check the Quint specs under
//! `specs/quint/<subsystem>/`.
//!
//! Each subsystem directory may carry a `checks.toml` listing the model
//! checks to run:
//!
//! ```toml
//! [[check]]
//! name = "owner-one-session-per-cid"
//! spec = "owner_flows.qnt"          # relative to the subsystem dir
//! main = "flows_ok"
//! invariant = "Safety"              # or temporal = "<prop>", or run = "<name>"
//! backend = "apalache"              # "apalache" | "tlc" | "evaluator" (a run)
//! max_steps = 14                    # apalache only
//! expect = "holds"                  # "holds" | "violation"
//! ci = true                         # run under --ci
//! timeout_secs = 1800               # optional; default DEFAULT_TIMEOUT_SECS
//! heap_mb = 4096                    # optional; TLC / Apalache-server heap
//! workers = 4                       # optional; TLC only
//! ```
//!
//! A `run` names a `run` declaration of the spec, executed by `quint test`
//! on `backend = "evaluator"`; every named run must be listed this way, and
//! every module with a `step` relation must declare one ([`spec_run_problems`]).
//!
//! `expect = "holds"` passes only on a clean result (for a run: the run
//! passed); `expect = "violation"` passes only when the checker reports a
//! counterexample (for a run: an `expect` along it failed). A tool error
//! (parse / type / name-resolution failure, Apalache or TLC crash, an
//! unrecognised result) or a timeout fails the check regardless of
//! `expect` — neither is ever mistaken for a violation.
//!
//! The runner owns process lifetime, timeouts and parallelism so callers
//! never script their own watchdogs:
//!
//! - **Process groups.** Each check runs in its own process group (Quint
//!   plus the Apalache / TLC JVM it starts). The group is killed when the
//!   check ends on any path — clean exit, timeout, stall, runner
//!   error, or SIGINT / SIGTERM / SIGHUP of xtask. After the run the runner
//!   verifies that no process tagged with this run's id (an inherited
//!   environment marker) remains, and at start it
//!   sweeps processes left by a runner that was itself `SIGKILL`ed.
//! - **Timeouts.** Each attempt has a wall-clock budget (`--timeout`, else
//!   the check's `timeout_secs`, else [`DEFAULT_TIMEOUT_SECS`]); exceeding it
//!   yields [`Outcome::TimedOut`].
//! - **Client transport failures.** Quint compiles every check (both
//!   backends) through an Apalache server it starts on a private port, and
//!   talks to it over gRPC. The Quint 0.32 release binary is a `deno compile`
//!   build (the toolchain therefore installs the npm package under Node.js
//!   instead, see `infra/provision/install-quint.sh`), and its `node:http2` layer intermittently stops exchanging HTTP/2
//!   frames on a live connection, at any point of the handoff: a reflection
//!   reply never arrives within Quint's 5 s deadline (Quint exits non-zero
//!   before the first pass); the `run` request (the spec, ~30 MB for the
//!   larger subsystems) never completes, so the server stays up and idle; or
//!   a reply stops at the 64 KiB HTTP/2 receive window because no
//!   `WINDOW_UPDATE` is sent, so the server blocks mid-reply. Whether Quint
//!   then hangs or exits **0** without a verdict depends on whether its event
//!   loop still holds a handle: it exits 0 when the loop drains with the call
//!   still pending. The failure is neither load-driven nor check-specific:
//!   back-to-back owner-flows TLC checks failed 11 of 40 attempts two at a
//!   time and 11 of 48 twelve at a time.
//!
//!   Every stage therefore has a positive progress marker and a bound, and
//!   an attempt that misses one is killed: the server must print its start
//!   line within [`STARTUP_BOUND_SECS`] of the attempt's start; its first
//!   pass must follow within [`FIRST_PASS_BOUND_SECS`] of that line; a TLC
//!   check's Quint must announce the TLC run (it then holds the TLA+
//!   translation) within [`TRANSLATION_BOUND_SECS`] of the first pass; and
//!   once the server prints its outcome line (`The outcome is: …`), Quint
//!   must exit within [`COMPLETION_BOUND_SECS`]. A server that is merely
//!   listening is not progress, and the verdict is never read from the
//!   server's log — only Quint's own result and ITF trace count. Such a
//!   stall, and an exit that [`client_transport_failure`] recognises, is
//!   retried on a fresh port until the check has used [`MAX_ATTEMPTS`]
//!   attempts; the retry message names the stage, every attempt keeps its own
//!   log, and exhausting the budget is a tool error naming the stage. A
//!   timeout, a result, and every other tool error are final on the first
//!   attempt.
//! - **Timing.** Each check records its own time (`seconds`, the final
//!   attempt's run time), the run time of the attempts abandoned to client
//!   transport retries (`retry_seconds`), and the wall time from its first attempt's
//!   start to its verdict (`wall_seconds`, which also includes any wait for
//!   the budget between attempts). The `ci = true` two-minute rule applies to
//!   the check's own time: a `ci` check whose own time exceeds
//!   [`CI_BUDGET_SECS`] draws a warning naming the flags to change; it is not
//!   a failure.
//! - **Parallelism.** Checks run concurrently under a memory and CPU budget
//!   ([`resources`]): each check reserves memory and CPUs by backend — TLC
//!   its capped heap (passed to Quint through `--tlc-config`) and workers,
//!   Apalache its server heap plus one CPU for Z3 — and starts only when the
//!   reservation fits next to the running checks. `--jobs N` is an upper
//!   bound on the count (default: the CPU count). Each check has a private
//!   server port and a private `TMPDIR` / `java.io.tmpdir` (which also holds
//!   TLC's state queue) under `target/quint/` — never `/tmp`, a RAM disk in
//!   the Lima VM — removed when the attempt ends. The peak resident memory of
//!   each check's process group is sampled and reported beside its
//!   reservation.
//!
//! Output is run-scoped, so no run overwrites another's logs: every attempt
//! writes its full checker log to
//! `target/quint/<subsystem>/<run-id>/<check>/attempt-<n>.log` (attempts are
//! never overwritten within a run), an append-only `events.log` records each
//! attempt's start, end, kill, scratch cleanup and verdict, and an Apalache
//! counterexample's ITF trace lands beside them. Each subsystem gets a
//! `target/quint/<subsystem>/<run-id>/summary.json`; only the duration
//! history (`target/quint/<subsystem>/durations.json`) spans runs.
//!
//! `--record` (one full subsystem only) additionally replaces
//! `specs/quint/<subsystem>/evidence/` with the evidence of this run — see
//! [`evidence`] — and `cargo xtask quint verify-evidence` fails when that
//! evidence is stale against the current specs or records a missed `expect`.
//! Nothing else writes `evidence/`.
//!
//! The pure parts — [`parse_checks`], [`classify`] / [`judge`],
//! [`started_work`], [`LogScan`], [`deadline_check`] / [`client_transport_failure`] /
//! [`attempt_verdict`], [`effective_timeout`],
//! [`estimate_secs`] and [`parse_stat_state`] — are unit-tested here (admission
//! and resource parsing in [`resources`]);
//! [`typecheck`] and [`check`] shell out to `quint`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::net::TcpListener;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use color_eyre::eyre::{Context, Result, bail, eyre};
use serde::{Deserialize, Serialize};

pub mod evidence;
pub mod resources;
pub mod spec_index;
pub mod trace;

use resources::{Reservation, ResourceConfig, ResourceOverrides, Sizing};

/// Root of the Quint spec tree, relative to the workspace root.
pub const SPECS_DIR: &str = "specs/quint";
/// Per-subsystem check manifest file name.
pub const CHECKS_FILE: &str = "checks.toml";
/// Output root for logs and traces, relative to the workspace root.
pub const OUT_DIR: &str = "target/quint";

/// Marker Quint prints on a clean `verify` result (both backends).
const OK_MARKER: &str = "[ok] No violation found";
/// Marker Quint prints when the checker found a counterexample.
const VIOLATION_MARKER: &str = "error: found a counterexample";
/// Line Apalache prints as its server starts (before it is handed a job).
const SERVER_START_MARKER: &str = "Starting checker server on port";
/// Prefix of the line Apalache prints when it begins its first pass on a
/// check — the earliest evidence the server received and started the job.
const FIRST_PASS_MARKER: &str = "PASS #0:";
/// Prefix of the line the Apalache server prints when it has finished a
/// check (`The outcome is: NoError` / `Error` / …). Quint's own verdict
/// follows within a fraction of a second on a healthy attempt.
const OUTCOME_MARKER: &str = "The outcome is: ";
/// Prefix of the line Quint prints (TLC backend) once it holds the TLA+
/// translation from the Apalache server and starts TLC. After it, no gRPC
/// call is in flight.
const TLC_RUN_MARKER: &str = "[TLC] Running TLC model checker";

/// Per-attempt wall-clock budget when neither `--timeout` nor the check's
/// `timeout_secs` sets one.
pub const DEFAULT_TIMEOUT_SECS: u64 = 900;
/// How long the Apalache server may take to print its start line before the
/// attempt counts as a start-up hang.
pub const STARTUP_BOUND_SECS: u64 = 120;
/// How long after the server's start line Apalache may take to begin its
/// first pass before the attempt counts as a start-up hang. The longest
/// healthy gap measured was 19.5 s, with 24 checks on 8 CPUs.
pub const FIRST_PASS_BOUND_SECS: u64 = 45;
/// How long after the server's outcome line Quint may take to print its
/// verdict before the attempt counts as a completion stall. A healthy client
/// prints it within a second.
pub const COMPLETION_BOUND_SECS: u64 = 60;
/// How long after the first pass a TLC check's Quint client may take to
/// announce the TLC run.
///
/// Announcing it means the client has received the TLA+ translation; past this
/// bound the attempt counts as a translation stall. Healthy attempts start TLC itself
/// within 4.5 s of the first pass (340 attempts measured; median 0.4 s).
pub const TRANSLATION_BOUND_SECS: u64 = 60;
/// Attempts a check may use when the Quint client's transport to its Apalache
/// server fails.
///
/// That covers every stall stage and the exits [`client_transport_failure`]
/// recognises; each attempt is a fresh process group on a fresh port. The toolchain runs Quint's npm package under Node.js
/// (`infra/provision/install-quint.sh`), which showed no transport failure in
/// two full `ci = true` runs of `specs/quint/guest-flow-owner` (181 checks
/// each); one retry is a safety net, not a rate-hiding budget.
pub const MAX_ATTEMPTS: u32 = 2;
/// The own time above which a `ci = true` check draws a warning.
pub const CI_BUDGET_SECS: f64 = 120.0;
/// How often the peak resident memory of running checks is sampled.
const RSS_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// Environment variable carrying the run id into every child process, so
/// leftovers can be found even after re-parenting.
const RUN_MARKER_ENV: &str = "OVERDRIVE_XTASK_QUINT_RUN";
/// Supervisor poll interval.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Errors from reading and validating a `checks.toml`.
#[derive(Debug, thiserror::Error)]
pub enum ChecksError {
    /// The manifest is not valid TOML or does not match the schema.
    #[error("{path}: invalid checks manifest: {source}")]
    Parse {
        /// Manifest path.
        path: PathBuf,
        /// Underlying TOML error.
        #[source]
        source: toml::de::Error,
    },
    /// A `[[check]]` entry is structurally valid TOML but violates a rule.
    #[error("{path}: check `{name}`: {reason}")]
    InvalidCheck {
        /// Manifest path.
        path: PathBuf,
        /// The offending check's name.
        name: String,
        /// What is wrong with it.
        reason: String,
    },
}

/// Model-checking backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Bounded symbolic model checking (`quint verify`, the default).
    Apalache,
    /// Exhaustive explicit-state model checking (`quint verify --backend tlc`).
    Tlc,
    /// Quint's own evaluator executing one named `run` (`quint test`): the
    /// run is a scripted scenario of the spec's step relation, and passes
    /// when every `expect` along it holds.
    Evaluator,
}

impl Backend {
    /// Lowercase label, as written in `checks.toml` and passed to `--backend`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apalache => "apalache",
            Self::Tlc => "tlc",
            Self::Evaluator => "evaluator",
        }
    }
}

/// The result the check author expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Expect {
    /// The property holds (no counterexample within the search).
    Holds,
    /// The checker must produce a counterexample (witness / hazard check).
    Violation,
}

impl Expect {
    /// Lowercase label, as written in `checks.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Holds => "holds",
            Self::Violation => "violation",
        }
    }
}

/// The property a check verifies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Property {
    /// A state invariant (`--invariant`).
    Invariant(String),
    /// A temporal property (`--temporal`).
    Temporal(String),
    /// A named `run` declared by the spec, executed by `quint test`.
    Run(String),
}

/// One validated `[[check]]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Unique (per manifest) check name; also the output directory name.
    pub name: String,
    /// Spec file, relative to the subsystem directory.
    pub spec: PathBuf,
    /// Main module (`--main`).
    pub main: String,
    /// Property to check.
    pub property: Property,
    /// Checker backend.
    pub backend: Backend,
    /// Apalache step bound; `None` uses Quint's default. Always `None` for TLC.
    pub max_steps: Option<u32>,
    /// Expected outcome.
    pub expect: Expect,
    /// Whether `--ci` selects this check.
    pub ci: bool,
    /// Per-attempt wall-clock budget in seconds; `None` uses the default.
    pub timeout_secs: Option<u64>,
    /// Heap (MiB) of the TLC JVM or the Apalache server; `None` uses the
    /// run's default for the backend.
    pub heap_mb: Option<u64>,
    /// TLC worker threads (TLC only); `None` uses the run's default.
    pub workers: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    #[serde(default)]
    check: Vec<RawCheck>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    name: String,
    spec: PathBuf,
    main: String,
    invariant: Option<String>,
    temporal: Option<String>,
    run: Option<String>,
    backend: Backend,
    max_steps: Option<u32>,
    expect: Expect,
    #[serde(default)]
    ci: bool,
    timeout_secs: Option<u64>,
    heap_mb: Option<u64>,
    workers: Option<u32>,
}

/// Validate one raw `[[check]]` table against the checks parsed before it and
/// return the property it checks.
fn validate_check(
    c: &RawCheck,
    earlier: &[Check],
    invalid: &impl Fn(&str, &str) -> ChecksError,
) -> Result<Property, ChecksError> {
    if c.name.is_empty()
        || !c.name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(invalid(
            &c.name,
            "name must be non-empty [A-Za-z0-9_-] (it names the output directory)",
        ));
    }
    if earlier.iter().any(|existing| existing.name == c.name) {
        return Err(invalid(&c.name, "duplicate check name"));
    }
    if c.spec.is_absolute()
        || c.spec.components().any(|comp| matches!(comp, std::path::Component::ParentDir))
    {
        return Err(invalid(
            &c.name,
            "spec must be a relative path inside the subsystem directory",
        ));
    }
    let property = match (c.invariant.clone(), c.temporal.clone(), c.run.clone()) {
        (Some(inv), None, None) => Property::Invariant(inv),
        (None, Some(temp), None) => Property::Temporal(temp),
        (None, None, Some(run)) => Property::Run(run),
        (None, None, None) => {
            return Err(invalid(&c.name, "set exactly one of `invariant`, `temporal` or `run`"));
        }
        _ => {
            return Err(invalid(
                &c.name,
                "set exactly one of `invariant`, `temporal` or `run`, not both",
            ));
        }
    };
    match (&property, c.backend) {
        (Property::Run(_), Backend::Evaluator) => {}
        (Property::Run(_), _) => {
            return Err(invalid(
                &c.name,
                "a `run` requires backend = \"evaluator\" (it is executed by `quint test`)",
            ));
        }
        (_, Backend::Evaluator) => {
            return Err(invalid(
                &c.name,
                "backend = \"evaluator\" executes a named `run`; set `run`, not a property",
            ));
        }
        _ => {}
    }
    if c.backend == Backend::Evaluator && c.heap_mb.is_some() {
        return Err(invalid(
            &c.name,
            "`heap_mb` applies to the JVM backends (\"apalache\", \"tlc\") only",
        ));
    }
    match c.backend {
        Backend::Tlc | Backend::Evaluator if c.max_steps.is_some() => {
            return Err(invalid(
                &c.name,
                "`max_steps` applies to backend = \"apalache\" only (TLC is exhaustive; a \
                     run is its own bound)",
            ));
        }
        // Quint 0.32 prompts interactively ("proceed with Apalache
        // anyway? (y/N)") for temporal properties on Apalache and
        // reports no result non-interactively.
        Backend::Apalache if matches!(property, Property::Temporal(_)) => {
            return Err(invalid(&c.name, "temporal properties require backend = \"tlc\""));
        }
        Backend::Apalache | Backend::Tlc | Backend::Evaluator => {}
    }
    if c.timeout_secs == Some(0) {
        return Err(invalid(&c.name, "`timeout_secs` must be at least 1"));
    }
    if let Some(Err(e)) = c.heap_mb.map(resources::validate_heap_mb) {
        return Err(invalid(&c.name, &format!("`heap_mb`: {e}")));
    }
    match (c.backend, c.workers) {
        (Backend::Apalache | Backend::Evaluator, Some(_)) => {
            return Err(invalid(
                &c.name,
                "`workers` applies to backend = \"tlc\" only (Z3 and the evaluator are \
                     single-threaded)",
            ));
        }
        (Backend::Tlc, Some(0)) => {
            return Err(invalid(&c.name, "`workers` must be at least 1"));
        }
        _ => {}
    }
    Ok(property)
}

/// Parse and validate a `checks.toml` body. `path` is used for error
/// messages only.
pub fn parse_checks(path: &Path, body: &str) -> Result<Vec<Check>, ChecksError> {
    let raw: RawManifest = toml::from_str(body)
        .map_err(|source| ChecksError::Parse { path: path.to_path_buf(), source })?;
    let invalid = |name: &str, reason: &str| ChecksError::InvalidCheck {
        path: path.to_path_buf(),
        name: name.to_owned(),
        reason: reason.to_owned(),
    };

    let mut checks: Vec<Check> = Vec::with_capacity(raw.check.len());
    for c in raw.check {
        let property = validate_check(&c, &checks, &invalid)?;
        checks.push(Check {
            name: c.name,
            spec: c.spec,
            main: c.main,
            property,
            backend: c.backend,
            max_steps: c.max_steps,
            expect: c.expect,
            ci: c.ci,
            timeout_secs: c.timeout_secs,
            heap_mb: c.heap_mb,
            workers: c.workers,
        });
    }
    Ok(checks)
}

/// What a check's run produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Clean result: no counterexample within the search.
    Holds,
    /// The checker reported a counterexample.
    Violation,
    /// Anything else — a parse/type/name error, a checker crash, output
    /// the runner does not recognise, or a repeated stall.
    ToolError,
    /// The attempt exceeded its wall-clock budget and was killed.
    TimedOut,
    /// The runner was interrupted (SIGINT / SIGTERM / SIGHUP) before the
    /// check finished.
    Interrupted,
}

impl Outcome {
    /// Lowercase label.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Holds => "holds",
            Self::Violation => "violation",
            Self::ToolError => "tool-error",
            Self::TimedOut => "timed-out",
            Self::Interrupted => "interrupted",
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Classify a `quint verify` run from its exit status and combined output.
///
/// Quint exits 0 on a clean result and 1 on BOTH a counterexample and a tool
/// error, so the exit code alone cannot separate them. A result counts only
/// with positive evidence: `Holds` needs exit 0 AND the `[ok]` marker (a
/// zero exit without it — e.g. an unanswered interactive prompt — is a tool
/// error); `Violation` needs a non-zero exit AND the counterexample marker.
pub fn classify(exit_success: bool, output: &str) -> Outcome {
    if exit_success {
        if output.contains(OK_MARKER) { Outcome::Holds } else { Outcome::ToolError }
    } else if output.contains(VIOLATION_MARKER) {
        Outcome::Violation
    } else {
        Outcome::ToolError
    }
}

/// Classify a `quint test --match '^<run>$'` execution of one named run.
///
/// As with [`classify`], a result needs positive evidence: `Holds` (the run
/// passed) needs exit 0 AND Quint's `ok <run> passed` line; `Violation` (an
/// `expect` along the run failed) needs a non-zero exit, Quint's
/// `<n>) <run> failed` line AND its `error: Tests failed` summary. Anything
/// else — including exit 0 with no line for the run, which is what Quint
/// prints when no run of that name exists in the main module — is a tool
/// error.
pub fn classify_run(exit_success: bool, output: &str, run: &str) -> Outcome {
    // Quint prints a run declared in an imported module, checked through an
    // instance, module-qualified (`ok a::b::Run passed`); the run name is the
    // last `::` segment and must match exactly.
    let names_run = |token: &str| token.rsplit("::").next() == Some(run);
    let passed = output.lines().any(|l| {
        let mut words = l.split_whitespace();
        words.next() == Some("ok")
            && words.next().is_some_and(names_run)
            && words.next() == Some("passed")
    });
    let failed = output.lines().any(|l| {
        l.split_once(") ").is_some_and(|(_, rest)| {
            let mut words = rest.split_whitespace();
            words.next().is_some_and(names_run) && words.next() == Some("failed")
        })
    });
    let has_summary = output.lines().any(|l| l.trim_start().starts_with("error: Tests failed"));
    if exit_success {
        if passed { Outcome::Holds } else { Outcome::ToolError }
    } else if failed && has_summary {
        Outcome::Violation
    } else {
        Outcome::ToolError
    }
}

/// Whether `outcome` satisfies `expect`. A tool error, timeout or
/// interruption never passes.
pub const fn judge(expect: Expect, outcome: Outcome) -> bool {
    matches!(
        (expect, outcome),
        (Expect::Holds, Outcome::Holds) | (Expect::Violation, Outcome::Violation)
    )
}

/// Locate the workspace root by walking up from the current directory to the
/// first `Cargo.toml` declaring `[workspace]`.
fn workspace_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir().wrap_err("reading current directory")?;
    for dir in cwd.ancestors() {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file()
            && fs::read_to_string(&manifest)
                .wrap_err_with(|| format!("reading {}", manifest.display()))?
                .lines()
                .any(|l| l.trim() == "[workspace]")
        {
            return Ok(dir.to_path_buf());
        }
    }
    bail!("no workspace Cargo.toml found above {}", cwd.display())
}

/// Recursively collect `*.qnt` files under `dir`, skipping hidden and
/// `_`-prefixed directories (tool caches such as `.tools/`, `_apalache-out/`).
fn collect_qnt(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .wrap_err_with(|| format!("reading {}", dir.display()))?
        .collect::<std::io::Result<_>>()
        .wrap_err_with(|| format!("reading {}", dir.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let file_type = entry.file_type().wrap_err_with(|| format!("stat {}", path.display()))?;
        if file_type.is_dir() {
            if !name.starts_with('.') && !name.starts_with('_') {
                collect_qnt(&path, out)?;
            }
        } else if path.extension().is_some_and(|e| e == "qnt") {
            out.push(path);
        }
    }
    Ok(())
}

fn quint_command() -> Command {
    Command::new("quint")
}

fn spawn_error(err: &std::io::Error) -> color_eyre::eyre::Report {
    if err.kind() == std::io::ErrorKind::NotFound {
        eyre!(
            "`quint` not found on PATH — the Lima VM provisions it \
             (infra/lima/overdrive-dev.yaml); CI installs it via \
             infra/provision/install-quint.sh. Run via `cargo xtask lima run -- cargo xtask quint …`"
        )
    } else {
        eyre!("spawning quint: {err}")
    }
}

/// `cargo xtask quint typecheck` — typecheck every `specs/quint/**/*.qnt`.
pub fn typecheck() -> Result<()> {
    let root = workspace_root()?;
    let specs = root.join(SPECS_DIR);
    if !specs.is_dir() {
        eprintln!("xtask quint typecheck: no {SPECS_DIR}/ directory; nothing to typecheck");
        return Ok(());
    }
    let mut files = Vec::new();
    collect_qnt(&specs, &mut files)?;
    let mut failed = Vec::new();
    for file in &files {
        let rel = file.strip_prefix(&root).unwrap_or(file);
        let output = quint_command()
            .arg("typecheck")
            .arg(file)
            .current_dir(&root)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| spawn_error(&e))?;
        if output.status.success() {
            eprintln!("  ok    {}", rel.display());
        } else {
            eprintln!("  FAIL  {}", rel.display());
            eprintln!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            failed.push(rel.display().to_string());
        }
    }
    if !failed.is_empty() {
        bail!(
            "{} of {} Quint file(s) failed to typecheck: {}",
            failed.len(),
            files.len(),
            failed.join(", ")
        )
    }
    eprintln!("xtask quint typecheck: {} file(s) typecheck", files.len());
    let dirs = subsystem_dirs(&specs)?;
    require_named_runs(&root, &dirs, "typecheck")?;
    require_known_driver_runs(&root, &dirs, "typecheck")
}

/// Resolve a spec's `from "<path>"` import against the importing file's path
/// (both relative to the subsystem directory, `/`-separated). Quint omits the
/// `.qnt` extension in imports.
pub(crate) fn resolve_import(from_rel: &str, import: &str) -> String {
    let mut parts: Vec<&str> = from_rel.split('/').collect();
    parts.pop();
    for part in import.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    let is_qnt = Path::new(&joined).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("qnt"));
    if is_qnt { joined } else { format!("{joined}.qnt") }
}

/// The spec files `rel` reaches: itself and, transitively, every file it
/// imports from.
fn reachable_specs(files: &BTreeMap<String, spec_index::QntIndex>, rel: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![rel.to_owned()];
    while let Some(next) = todo.pop() {
        if !seen.insert(next.clone()) {
            continue;
        }
        if let Some(idx) = files.get(&next) {
            todo.extend(idx.imports.iter().map(|i| resolve_import(&next, i)));
        }
    }
    seen
}

/// Spec/manifest coherence problems of one subsystem.
///
/// Works over its indexed spec files (keyed by path relative to the subsystem
/// directory, `/`-separated) and its `checks.toml` (`None` when the subsystem
/// has none). `label` is the subsystem directory as shown in messages.
///
/// Three problems are reported, one message each, naming the spec file, the
/// module and the run:
///
/// - a module that declares a `step` relation but no named `run` — the
///   design's critical scenarios are named runs of the stateful module;
/// - a named `run` no `[[check]]` lists (`run = "<name>"` with a `spec` that
///   is, or imports, the declaring file);
/// - a run check whose `run` is declared by no file its `spec` reaches.
pub fn spec_run_problems(
    label: &str,
    files: &BTreeMap<String, spec_index::QntIndex>,
    checks: Option<&[Check]>,
) -> Vec<String> {
    let manifest = format!("{label}/{CHECKS_FILE}");
    let run_checks: Vec<(&Check, &str, BTreeSet<String>)> = checks
        .unwrap_or_default()
        .iter()
        .filter_map(|c| match &c.property {
            Property::Run(run) => {
                let spec = c.spec.to_string_lossy().replace('\\', "/");
                Some((c, run.as_str(), reachable_specs(files, &spec)))
            }
            Property::Invariant(_) | Property::Temporal(_) => None,
        })
        .collect();
    let mut problems = Vec::new();
    for (rel, idx) in files {
        for m in &idx.modules {
            if m.step && m.runs.is_empty() {
                problems.push(format!(
                    "{label}/{rel}: module `{}` (line {}) declares a `step` relation but no named \
                     `run`; write a named `run` for each critical scenario the design names and \
                     list it in {manifest}",
                    m.name, m.line
                ));
            }
            for r in &m.runs {
                let listed =
                    run_checks.iter().any(|(_, run, reach)| *run == r.name && reach.contains(rel));
                if !listed {
                    let missing = if checks.is_some() {
                        format!("is not listed in {manifest}")
                    } else {
                        format!("is not listed: the subsystem has no {manifest}")
                    };
                    problems.push(format!(
                        "{label}/{rel}: run `{}` of module `{}` (line {}) {missing}; add a \
                         [[check]] with spec = \"{rel}\", main, run = \"{}\", backend = \
                         \"evaluator\"",
                        r.name, m.name, r.line, r.name
                    ));
                }
            }
        }
    }
    for (c, run, reach) in &run_checks {
        let declared =
            reach.iter().filter_map(|f| files.get(f)).any(|idx| idx.run_names().any(|n| n == *run));
        if !declared {
            problems.push(format!(
                "{manifest}: check `{}`: run `{run}` is declared neither in {} nor in a file it \
                 imports",
                c.name,
                c.spec.display()
            ));
        }
    }
    problems
}

/// Index every spec file under a subsystem directory (keyed relative to it)
/// and report its [`spec_run_problems`], reading its `checks.toml` when one
/// exists. A file that cannot be read, a spec the lexer cannot index, or an
/// invalid manifest is itself a reported problem.
fn subsystem_run_problems(root: &Path, dir: &Path) -> Result<Vec<String>> {
    let label = dir.strip_prefix(root).unwrap_or(dir).display().to_string();
    let mut problems = Vec::new();
    let mut paths = Vec::new();
    collect_qnt(dir, &mut paths)?;
    let mut files = BTreeMap::new();
    for path in paths {
        let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let body =
            fs::read_to_string(&path).wrap_err_with(|| format!("reading {}", path.display()))?;
        match spec_index::index(&body) {
            Ok(idx) => {
                files.insert(rel, idx);
            }
            Err(e) => problems.push(format!("{label}/{rel}: cannot index the spec: {e}")),
        }
    }
    let manifest = dir.join(CHECKS_FILE);
    let checks = if manifest.is_file() {
        let body = fs::read_to_string(&manifest)
            .wrap_err_with(|| format!("reading {}", manifest.display()))?;
        match parse_checks(&manifest, &body) {
            Ok(checks) => Some(checks),
            Err(e) => {
                problems.push(e.to_string());
                return Ok(problems);
            }
        }
    } else {
        None
    };
    problems.extend(spec_run_problems(&label, &files, checks.as_deref()));
    Ok(problems)
}

/// Fail with every [`spec_run_problems`] of the given subsystem directories.
fn require_named_runs(root: &Path, dirs: &[PathBuf], command: &str) -> Result<()> {
    let mut problems = Vec::new();
    for dir in dirs {
        problems.extend(subsystem_run_problems(root, dir)?);
    }
    if problems.is_empty() {
        return Ok(());
    }
    for p in &problems {
        eprintln!("  FAIL  {p}");
    }
    bail!(
        "xtask quint {command}: {} named-run problem(s); every stateful module carries named runs \
         for its critical scenarios, and every named run is listed in its subsystem's \
         {CHECKS_FILE} (.claude/rules/design.md § \"Concurrent protocols carry a model-checked \
         Quint specification\")",
        problems.len()
    )
}

/// Fail when a conformance driver pins, with `#[quint_test]`, a run that a spec
/// of the given subsystem directories no longer declares: the
/// `unknown-quint-run` rule of `cargo xtask conformance-lint`, applied on the
/// command that checks the spec, so renaming or deleting a pinned run fails
/// where the spec changes (.claude/rules/design.md § "How results feed the
/// design").
fn require_known_driver_runs(root: &Path, dirs: &[PathBuf], command: &str) -> Result<()> {
    let violations = crate::conformance_lint::unknown_runs_under(root, dirs)?;
    if violations.is_empty() {
        return Ok(());
    }
    for v in &violations {
        eprintln!("{}", crate::conformance_lint::render_violation(v));
    }
    bail!(
        "xtask quint {command}: {} conformance driver(s) pin a run the spec no longer declares; \
         update each driver in the same commit as the spec, marking it pending where production \
         has not caught up (.claude/rules/design.md § \"How results feed the design\")",
        violations.len()
    )
}

/// The subsystem directories under `specs/quint/`: every directory directly
/// below it, sorted.
fn subsystem_dirs(specs: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(specs).wrap_err_with(|| format!("reading {}", specs.display()))? {
        let entry = entry.wrap_err_with(|| format!("reading {}", specs.display()))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type().wrap_err_with(|| format!("stat {}", entry.path().display()))?.is_dir()
            && !name.starts_with('.')
            && !name.starts_with('_')
        {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

/// Selection filters for [`check`].
#[derive(Debug, Clone, Default)]
pub struct CheckFilter {
    /// Only checks marked `ci = true`.
    pub ci: bool,
    /// Only this subsystem: a directory name under `specs/quint/`, or a
    /// path (containing `/`) to a subsystem directory elsewhere.
    pub subsystem: Option<String>,
    /// Only the check with this name.
    pub name: Option<String>,
}

/// Execution options for [`check`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckOptions {
    /// Upper bound on concurrent checks; `None` uses the CPU budget.
    pub jobs: Option<usize>,
    /// Budget and per-backend sizing overrides.
    pub resources: ResourceOverrides,
    /// Per-attempt timeout override in seconds (wins over `timeout_secs`).
    pub timeout_secs: Option<u64>,
    /// Record the subsystem's `evidence/`: run only the checks whose inputs
    /// changed since the recorded evidence and merge their results into it.
    pub record: bool,
    /// With `record`: run every check, ignoring the recorded evidence.
    pub full: bool,
}

/// The wall-clock budget of one attempt: the `--timeout` override, else the
/// check's `timeout_secs`, else [`DEFAULT_TIMEOUT_SECS`].
pub fn effective_timeout(cli: Option<u64>, check: Option<u64>) -> Duration {
    Duration::from_secs(cli.or(check).unwrap_or(DEFAULT_TIMEOUT_SECS))
}

/// How a running attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptEnd {
    /// Quint exited on its own.
    Exited {
        /// Whether the exit status was zero.
        success: bool,
    },
    /// The attempt exceeded its wall-clock budget and was killed.
    TimedOut,
    /// The Quint client / Apalache server pair stopped making progress at
    /// one of its stages; the attempt was killed.
    Stalled(Stall),
}

/// Where an attempt stalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stall {
    /// The Apalache server did not print its start line within the start-up
    /// bound.
    ServerNotUp,
    /// The server started, but no first pass followed within the first-pass
    /// bound: Quint never handed it the job.
    NoFirstPass,
    /// TLC backend: the server began translating the spec to TLA+, but Quint
    /// did not announce the TLC run within the translation bound: the client
    /// never took the translation.
    NoTranslation,
    /// The server printed its outcome line, but Quint printed no verdict
    /// within the completion bound: the client never took the result.
    NoClientResult,
}

impl Stall {
    /// The stage the attempt stalled at, as shown in retry messages.
    pub const fn stage(self) -> &'static str {
        match self {
            Self::ServerNotUp => "start-up",
            Self::NoFirstPass => "first pass",
            Self::NoTranslation => "translation",
            Self::NoClientResult => "after completion",
        }
    }
}

/// The stall bounds of an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallBounds {
    /// From the attempt's start to the server's start line.
    pub server: Duration,
    /// From the server's start line to the first pass.
    pub first_pass: Duration,
    /// TLC backend: from the first pass to Quint's TLC-run line.
    pub translation: Duration,
    /// From the server's outcome line to Quint's exit with its verdict.
    pub completion: Duration,
}

impl StallBounds {
    /// The runner's bounds: [`STARTUP_BOUND_SECS`], [`FIRST_PASS_BOUND_SECS`],
    /// [`TRANSLATION_BOUND_SECS`] and [`COMPLETION_BOUND_SECS`].
    pub const RUNNER: Self = Self {
        server: Duration::from_secs(STARTUP_BOUND_SECS),
        first_pass: Duration::from_secs(FIRST_PASS_BOUND_SECS),
        translation: Duration::from_secs(TRANSLATION_BOUND_SECS),
        completion: Duration::from_secs(COMPLETION_BOUND_SECS),
    };
}

/// A progress marker in an attempt's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Marker {
    /// The server's start line.
    ServerUp,
    /// The first pass.
    FirstPass,
    /// Quint's TLC-run line: the client took the TLA+ translation.
    Translated,
    /// The server's outcome line.
    Finished,
}

/// Incremental scan of an attempt's log for its progress markers.
///
/// The markers are the server's start line, its first pass, Quint's TLC-run
/// line and the server's outcome line. Only complete lines are classified, so
/// a line split across two reads is seen once, whole.
#[derive(Debug, Default)]
pub struct LogScan {
    /// Bytes of the log consumed so far.
    fed: u64,
    /// The trailing incomplete line.
    partial: Vec<u8>,
    /// The markers seen so far; a marker, once seen, stays seen.
    seen: BTreeSet<Marker>,
}

impl LogScan {
    /// Bytes of the log consumed so far: where the next read starts.
    pub const fn fed(&self) -> u64 {
        self.fed
    }

    /// The server's start line was seen.
    pub fn server_up(&self) -> bool {
        self.seen.contains(&Marker::ServerUp)
    }

    /// The first pass was seen.
    pub fn started(&self) -> bool {
        self.seen.contains(&Marker::FirstPass)
    }

    /// Quint's TLC-run line was seen: the client took the TLA+ translation.
    pub fn translated(&self) -> bool {
        self.seen.contains(&Marker::Translated)
    }

    /// The server's outcome line was seen.
    pub fn finished(&self) -> bool {
        self.seen.contains(&Marker::Finished)
    }

    /// Consume the next bytes of the log.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.fed += bytes.len() as u64;
        self.partial.extend_from_slice(bytes);
        let Some(last_nl) = self.partial.iter().rposition(|&b| b == b'\n') else { return };
        let complete: Vec<u8> = self.partial.drain(..=last_nl).collect();
        for line in String::from_utf8_lossy(&complete).lines() {
            if line.contains(SERVER_START_MARKER) {
                self.seen.insert(Marker::ServerUp);
            }
            if line.starts_with(FIRST_PASS_MARKER) {
                self.seen.insert(Marker::FirstPass);
            }
            if line.starts_with(TLC_RUN_MARKER) {
                self.seen.insert(Marker::Translated);
            }
            if line.starts_with(OUTCOME_MARKER) {
                self.seen.insert(Marker::Finished);
            }
        }
    }

    /// Whether the client/server handoff is over for `backend`, so the rest
    /// of the log need not be scanned: the server's outcome line (Apalache)
    /// or Quint's TLC-run line (TLC, after which no gRPC call is in flight).
    pub fn handoff_done(&self, backend: Backend) -> bool {
        match backend {
            Backend::Apalache => self.finished(),
            Backend::Tlc => self.translated(),
            Backend::Evaluator => true,
        }
    }
}

/// Whether a check's output shows the Apalache server started.
pub fn server_started(output: &str) -> bool {
    output.contains(SERVER_START_MARKER)
}

/// Whether a check's output shows Apalache began work on it.
pub fn started_work(output: &str) -> bool {
    output.lines().any(|l| l.starts_with(FIRST_PASS_MARKER))
}

/// Whether a check's output shows Quint took the TLA+ translation and
/// started TLC (TLC backend).
pub fn tlc_started(output: &str) -> bool {
    output.lines().any(|l| l.starts_with(TLC_RUN_MARKER))
}

/// Whether a check's output holds the server's outcome line.
pub fn server_finished(output: &str) -> bool {
    output.lines().any(|l| l.starts_with(OUTCOME_MARKER))
}

/// How far a still-running attempt has got, as time since each marker was
/// first seen in its log (`None` = not yet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Since the server's start line.
    pub server_up: Option<Duration>,
    /// Since the first pass.
    pub first_pass: Option<Duration>,
    /// TLC backend only: since the first pass, while Quint's TLC-run line is
    /// still missing (`None` once it is seen, and always for Apalache).
    pub awaiting_translation: Option<Duration>,
    /// Since the server's outcome line.
    pub server_done: Option<Duration>,
}

/// Decide whether a still-running attempt must be killed.
///
/// `elapsed` runs from the attempt's start. The overall timeout takes
/// precedence over every stall bound. Once the server has finished, only the
/// completion bound applies; while a TLC check awaits its translation, only
/// the translation bound; once Apalache has started the job otherwise, no
/// stall bound applies (the check is working); before that, the first-pass
/// bound runs from the server's start line and the server bound from the
/// attempt's start.
pub fn deadline_check(
    elapsed: Duration,
    progress: Progress,
    timeout: Duration,
    bounds: StallBounds,
) -> Option<AttemptEnd> {
    if elapsed >= timeout {
        return Some(AttemptEnd::TimedOut);
    }
    if let Some(done) = progress.server_done {
        return (done >= bounds.completion).then_some(AttemptEnd::Stalled(Stall::NoClientResult));
    }
    if let Some(wait) = progress.awaiting_translation {
        return (wait >= bounds.translation).then_some(AttemptEnd::Stalled(Stall::NoTranslation));
    }
    if progress.first_pass.is_some() {
        return None;
    }
    let stall = progress.server_up.map_or_else(
        || (elapsed >= bounds.server).then_some(Stall::ServerNotUp),
        |up| (up >= bounds.first_pass).then_some(Stall::NoFirstPass),
    );
    stall.map(AttemptEnd::Stalled)
}

/// What to do after an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptVerdict {
    /// The check is finished with this outcome.
    Final {
        /// The check's outcome.
        outcome: Outcome,
        /// Human-readable cause for a non-result outcome.
        cause: Option<String>,
    },
    /// Retry the check in a fresh process group on a fresh server port.
    Retry {
        /// The client/server stage the attempt failed at ([`Stall::stage`]).
        stage: &'static str,
        /// Why the attempt was abandoned.
        cause: String,
    },
}

/// A Quint client transport failure recognised in an exited attempt's
/// output: the stage, and what happened.
///
/// Two shapes qualify, and nothing else does:
///
/// - The server started but never began the job, whatever the exit status:
///   Quint's reflection or `run` call failed before reaching the server (the
///   reflection reply never arrives within its 5 s deadline, or the `run`
///   request never completes).
/// - Quint exited **0** without its verdict after the server began the job,
///   while its call was still in flight (Apalache: any time before Quint
///   prints its verdict; TLC: before its TLC-run line). Quint 0.32 `verify`
///   exits 0 only after printing a result, so a silent 0 means the runtime's
///   event loop drained with the gRPC call still pending.
///
/// A non-zero exit after the first pass is Quint's own error report, and an
/// exit before the server started is a spec or CLI error (including the
/// unanswered Apalache-temporal prompt, which exits 0): neither is a client
/// transport failure.
pub fn client_transport_failure(
    backend: Backend,
    success: bool,
    output: &str,
) -> Option<(&'static str, String)> {
    let code = if success { "0" } else { "non-zero" };
    if backend == Backend::Evaluator || !server_started(output) {
        return None;
    }
    if !started_work(output) {
        return Some((
            Stall::NoFirstPass.stage(),
            format!(
                "Apalache server started but Quint exited {code} before the first pass (its \
                 reflection or `run` call never reached the server)"
            ),
        ));
    }
    if !success || (backend == Backend::Tlc && tlc_started(output)) {
        return None;
    }
    let stage = if server_finished(output) {
        Stall::NoClientResult.stage()
    } else if backend == Backend::Tlc {
        Stall::NoTranslation.stage()
    } else {
        "during check"
    };
    Some((
        stage,
        format!(
            "Quint exited 0 without its verdict while its call to the Apalache server was in \
             flight ({stage}): the client dropped the pending call"
        ),
    ))
}

/// Turn an ended attempt (1-based `attempt`) into a verdict.
///
/// A client transport failure — a stall at start-up, before the first pass,
/// awaiting the TLC translation, or after the server finished, or an exit
/// [`client_transport_failure`] recognises — is retried on a fresh port until
/// the check has used [`MAX_ATTEMPTS`]; the last one is a tool error naming
/// the stage. A timeout, a result, and any other tool error are final. A
/// verdict is never read from the server's log: only Quint's own result (and
/// ITF trace) counts, so a completion stall is retried, not classified.
pub fn attempt_verdict(
    attempt: u32,
    check: &Check,
    end: AttemptEnd,
    output: &str,
    timeout: Duration,
    bounds: StallBounds,
) -> AttemptVerdict {
    let transport = |stage: &'static str, what: String| {
        if attempt < MAX_ATTEMPTS {
            AttemptVerdict::Retry {
                stage,
                cause: format!(
                    "{what}; process group killed, retrying on a fresh port (attempt {} of \
                     {MAX_ATTEMPTS})",
                    attempt + 1
                ),
            }
        } else {
            AttemptVerdict::Final {
                outcome: Outcome::ToolError,
                cause: Some(format!(
                    "Quint client failed ({stage}) on {attempt} attempts (fresh port each); \
                     last: {what}"
                )),
            }
        }
    };
    match end {
        AttemptEnd::Exited { success } => {
            let outcome = match &check.property {
                Property::Run(run) => classify_run(success, output, run),
                Property::Invariant(_) | Property::Temporal(_) => classify(success, output),
            };
            if outcome != Outcome::ToolError {
                return AttemptVerdict::Final { outcome, cause: None };
            }
            if let Some((stage, what)) = client_transport_failure(check.backend, success, output) {
                return transport(stage, what);
            }
            AttemptVerdict::Final {
                outcome,
                cause: Some(format!(
                    "quint exited {} without a recognised result (see the attempt log)",
                    if success { "0" } else { "non-zero" }
                )),
            }
        }
        AttemptEnd::TimedOut => AttemptVerdict::Final {
            outcome: Outcome::TimedOut,
            cause: Some(format!(
                "exceeded the {}s timeout; process group killed",
                timeout.as_secs()
            )),
        },
        AttemptEnd::Stalled(stall) => {
            let what = match stall {
                Stall::ServerNotUp => {
                    format!("Apalache server did not start within {}s", bounds.server.as_secs())
                }
                Stall::NoFirstPass => format!(
                    "Apalache server started but Quint never handed it the job (no first pass \
                     within {}s of the server's start)",
                    bounds.first_pass.as_secs()
                ),
                Stall::NoTranslation => format!(
                    "Quint client did not take the TLA+ translation (no TLC run within {}s of \
                     the first pass)",
                    bounds.translation.as_secs()
                ),
                Stall::NoClientResult => format!(
                    "Quint client did not return after the server finished (no verdict within \
                     {}s of the server's outcome line)",
                    bounds.completion.as_secs()
                ),
            };
            transport(stall.stage(), what)
        }
    }
}

/// Run times of one check, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheckTiming {
    /// The check's own time: the final attempt's run time.
    pub seconds: f64,
    /// Run time of the earlier attempts, abandoned to client transport retries.
    pub retry_seconds: f64,
    /// From the first attempt's start to the verdict, including any wait for
    /// the budget between attempts.
    pub wall_seconds: f64,
}

impl CheckTiming {
    /// Split per-attempt run times (in start order; the last is the final
    /// attempt) and the wall time into a [`CheckTiming`]. No attempt means
    /// the check never started.
    pub fn from_attempts(attempt_secs: &[f64], wall_seconds: f64) -> Self {
        let (seconds, retry_seconds) = match attempt_secs.split_last() {
            // Fold from +0.0: `Sum` for f64 starts at -0.0.
            Some((last, earlier)) => (*last, earlier.iter().fold(0.0, |acc, s| acc + s)),
            None => (0.0, 0.0),
        };
        Self { seconds, retry_seconds, wall_seconds }
    }
}

/// Whether a `ci = true` check's own time breaks the two-minute rule. Only a
/// result (holds / violation) measures the check; a timeout or tool error
/// already fails it.
pub fn ci_overrun(ci: bool, outcome: Outcome, seconds: f64) -> bool {
    ci && matches!(outcome, Outcome::Holds | Outcome::Violation) && seconds > CI_BUDGET_SECS
}

/// The flags an author can change to bring a `ci` check under the rule.
fn ci_overrun_hint(c: &Check) -> String {
    let bound = match (c.backend, c.max_steps) {
        (Backend::Apalache, Some(n)) => format!("lower `max_steps` (now {n})"),
        (Backend::Apalache, None) => "set a lower `max_steps` (now Quint's default)".to_owned(),
        (Backend::Tlc, _) => "shrink the model's constants or raise `workers`".to_owned(),
        (Backend::Evaluator, _) => "shorten the run".to_owned(),
    };
    format!("{bound}, or set `ci = false`")
}

/// Estimated wall-clock seconds for a run, plus the count without history.
///
/// `durations` are previous per-check seconds (`None` = no history) run on
/// `jobs` workers. The estimate is the larger of the total work spread over the workers and
/// the single longest check; checks without history are not included.
pub fn estimate_secs(durations: &[Option<f64>], jobs: usize) -> (f64, usize) {
    let known: Vec<f64> = durations.iter().flatten().copied().collect();
    let unknown = durations.len() - known.len();
    let total: f64 = known.iter().sum();
    let longest = known.iter().copied().fold(0.0_f64, f64::max);
    #[allow(clippy::cast_precision_loss)]
    let spread = total / jobs.max(1) as f64;
    (spread.max(longest), unknown)
}

/// The state letter of a `/proc/<pid>/stat` line (`R`, `S`, `Z`, …).
pub fn parse_stat_state(stat: &str) -> Option<char> {
    // `pid (comm) state …` — `comm` may contain spaces and `)`, so split
    // after the LAST `)`.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().next()?.chars().next()
}

fn subsystems(specs: &Path, only: Option<&str>) -> Result<Vec<(String, PathBuf)>> {
    if let Some(only) = only.filter(|o| o.contains('/')) {
        let dir = fs::canonicalize(only).wrap_err_with(|| format!("resolving {only}"))?;
        if !dir.join(CHECKS_FILE).is_file() {
            bail!("no {} found", dir.join(CHECKS_FILE).display());
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| eyre!("{} has no directory name", dir.display()))?;
        return Ok(vec![(name, dir)]);
    }
    if let Some(name) = only {
        let dir = specs.join(name);
        if !dir.join(CHECKS_FILE).is_file() {
            bail!("no {} found for subsystem `{name}`", dir.join(CHECKS_FILE).display());
        }
        return Ok(vec![(name.to_owned(), dir)]);
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(specs).wrap_err_with(|| format!("reading {}", specs.display()))? {
        let entry = entry.wrap_err_with(|| format!("reading {}", specs.display()))?;
        let path = entry.path();
        if path.join(CHECKS_FILE).is_file() {
            found.push((entry.file_name().to_string_lossy().into_owned(), path));
        }
    }
    found.sort();
    Ok(found)
}

// ---------------------------------------------------------------------------
// Signals
// ---------------------------------------------------------------------------

/// Signal number received by the runner, or 0.
static SIGNALLED: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    // Only an atomic store: async-signal-safe.
    SIGNALLED.store(sig, Ordering::SeqCst);
}

/// Route SIGINT / SIGTERM / SIGHUP to [`SIGNALLED`] so the supervisor loop
/// can kill every process group before exiting.
fn install_signal_handlers() -> Result<()> {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: `on_signal` performs a single atomic store, which is
        // async-signal-safe; the handler stays valid for the process lifetime.
        let prev = unsafe { libc::signal(sig, handler) };
        if prev == libc::SIG_ERR {
            bail!("installing handler for signal {sig}: {}", std::io::Error::last_os_error());
        }
    }
    Ok(())
}

fn signalled() -> Option<i32> {
    match SIGNALLED.load(Ordering::SeqCst) {
        0 => None,
        sig => Some(sig),
    }
}

// ---------------------------------------------------------------------------
// Process groups
// ---------------------------------------------------------------------------

/// `SIGKILL` every process in group `pgid`. An already-empty group is fine.
fn kill_group(pgid: i32) -> Result<()> {
    if pgid <= 1 {
        bail!("refusing to signal process group {pgid}");
    }
    // SAFETY: plain syscall; a negative pid addresses the process group, and
    // `pgid > 1` excludes the "every process" (-1) and own-group (0) forms.
    let rc = unsafe { libc::kill(-pgid, libc::SIGKILL) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            bail!("killing process group {pgid}: {err}");
        }
    }
    Ok(())
}

/// `SIGKILL` one process. An already-gone process is fine.
fn kill_pid(pid: i32) -> Result<()> {
    if pid <= 1 {
        bail!("refusing to signal pid {pid}");
    }
    // SAFETY: plain syscall on a positive pid.
    let rc = unsafe { libc::kill(pid, libc::SIGKILL) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            bail!("killing pid {pid}: {err}");
        }
    }
    Ok(())
}

/// A spawned check: Quint is the leader of its own process group, and every
/// process it starts (the Apalache / TLC JVM) stays in that group. Dropping
/// the guard kills the whole group and reaps Quint, so no exit path —
/// including an early `?` return — leaves the group running.
struct Group {
    pgid: i32,
    child: Child,
    reaped: bool,
}

impl Group {
    fn spawn(cmd: &mut Command) -> Result<Self> {
        let child = cmd.process_group(0).spawn().map_err(|e| spawn_error(&e))?;
        let pgid = i32::try_from(child.id()).wrap_err("child pid out of range")?;
        Ok(Self { pgid, child, reaped: false })
    }

    /// Kill the group (the leader may already have exited while its JVM
    /// lingers) and reap the leader.
    fn terminate(&mut self) -> Result<()> {
        kill_group(self.pgid)?;
        if !self.reaped {
            self.child.wait().wrap_err("reaping quint")?;
            self.reaped = true;
        }
        Ok(())
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Err(err) = self.terminate() {
            eprintln!("xtask quint: cleanup of process group {}: {err:#}", self.pgid);
        }
    }
}

/// Whether a `/proc/<pid>/…` read failed because the process is gone (or
/// is a kernel thread, whose `environ` reads fail with `ESRCH`).
fn vanished(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH)
}

/// Every live (non-zombie) process carrying a run marker, as
/// `(pid, marker value)`. Processes whose
/// `/proc` entries vanish or are unreadable mid-scan are skipped: a racing
/// exit is not a leftover, and an unreadable `environ` belongs to another
/// user, which this runner (spawning as its own user) cannot have started.
/// Returns an empty list where `/proc` does not exist (non-Linux hosts).
fn scan_processes() -> Result<Vec<(i32, String)>> {
    let proc_dir = Path::new("/proc");
    if !proc_dir.is_dir() {
        return Ok(Vec::new());
    }
    let own = i32::try_from(std::process::id()).wrap_err("own pid out of range")?;
    let mut out = Vec::new();
    for entry in fs::read_dir(proc_dir).wrap_err("reading /proc")? {
        let entry = entry.wrap_err("reading /proc")?;
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        if pid == own {
            continue;
        }
        let stat = match fs::read_to_string(entry.path().join("stat")) {
            Ok(s) => s,
            Err(e) if vanished(&e) => continue,
            Err(e) => return Err(eyre!("reading /proc/{pid}/stat: {e}")),
        };
        let marker = match fs::read(entry.path().join("environ")) {
            Ok(env) => env.split(|b| *b == 0).find_map(|kv| {
                let kv = std::str::from_utf8(kv).ok()?;
                kv.strip_prefix(RUN_MARKER_ENV)?.strip_prefix('=').map(str::to_owned)
            }),
            Err(e) if vanished(&e) || e.kind() == std::io::ErrorKind::PermissionDenied => None,
            Err(e) => return Err(eyre!("reading /proc/{pid}/environ: {e}")),
        };
        // A zombie / dead task has already released everything it held.
        if matches!(parse_stat_state(&stat), Some('Z' | 'X' | 'x')) {
            continue;
        }
        if let Some(marker) = marker {
            out.push((pid, marker));
        }
    }
    Ok(out)
}

/// Kill processes left behind by an earlier runner that died without
/// cleaning up (e.g. `SIGKILL`): tagged with a run marker whose runner pid is
/// no longer alive. Returns how many were killed.
fn sweep_stale(run_id: &str) -> Result<usize> {
    let mut killed = 0;
    for (pid, marker) in scan_processes()? {
        if marker == run_id {
            continue;
        }
        let runner_alive = marker
            .split('-')
            .next()
            .and_then(|p| p.parse::<i32>().ok())
            .is_some_and(|p| Path::new(&format!("/proc/{p}")).exists());
        if !runner_alive {
            kill_pid(pid)?;
            killed += 1;
        }
    }
    Ok(killed)
}

/// Processes still tagged with this run's marker.
fn leftovers(run_id: &str) -> Result<Vec<i32>> {
    Ok(scan_processes()?
        .into_iter()
        .filter(|(_, marker)| marker == run_id)
        .map(|(pid, _)| pid)
        .collect())
}

/// Wait up to `bound` for `leftovers` to become empty; returns what remains.
fn await_gone(run_id: &str, bound: Duration) -> Result<Vec<i32>> {
    let deadline = Instant::now() + bound;
    loop {
        let still = leftovers(run_id)?;
        if still.is_empty() || Instant::now() >= deadline {
            return Ok(still);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn cmdline(pid: i32) -> String {
    fs::read(format!("/proc/{pid}/cmdline")).map_or_else(
        |e| format!("<cmdline unreadable: {e}>"),
        |b| {
            let s = String::from_utf8_lossy(&b).replace('\0', " ");
            s.trim().chars().take(160).collect()
        },
    )
}

/// Verify no process tagged with this run's marker remains. Processes are
/// tracked by the inherited environment marker rather than by process-group
/// id, so a recycled pgid can never select an unrelated process. Every
/// group was already `SIGKILL`ed, so first allow the kernel a few seconds
/// to finish tearing members down; anything still present after that is a
/// genuine escapee — reported, killed, and an error if it survives.
fn verify_no_orphans(run_id: &str) -> Result<()> {
    let found = await_gone(run_id, Duration::from_secs(5))?;
    if found.is_empty() {
        eprintln!("xtask quint check: verified no Quint/JVM process from this run remains");
        return Ok(());
    }
    for pid in &found {
        eprintln!(
            "xtask quint check: leftover pid {pid} outside its process group: {}",
            cmdline(*pid)
        );
        kill_pid(*pid)?;
    }
    let still = await_gone(run_id, Duration::from_secs(5))?;
    if still.is_empty() {
        eprintln!("xtask quint check: killed {} leftover process(es)", found.len());
        Ok(())
    } else {
        bail!("process(es) from this run survived SIGKILL: {still:?}")
    }
}

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

/// Pick a free loopback port for this attempt's Apalache server, so Quint
/// spawns a private server rather than attaching to one another process
/// already runs (whose working directory, heap, and lifetime this run does
/// not control). Ports already handed out in this run are never reused.
fn free_port(used: &mut BTreeSet<u16>) -> Result<u16> {
    for _ in 0..64 {
        let listener = TcpListener::bind("127.0.0.1:0").wrap_err("binding a probe port")?;
        let port = listener.local_addr().wrap_err("reading probe port")?.port();
        if used.insert(port) {
            return Ok(port);
        }
    }
    bail!("could not find an unused loopback port")
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Append one timestamped line to a check's `events.log`.
fn event(out_dir: &Path, line: &str) -> Result<()> {
    let path = out_dir.join("events.log");
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .wrap_err_with(|| format!("opening {}", path.display()))?;
    writeln!(f, "{:.3} {line}", unix_now()).wrap_err_with(|| format!("writing {}", path.display()))
}

/// Remove an ended attempt's scratch `tmp-<n>/` (TLC's state queue,
/// Quint's TLA+ translation, JVM temp files) and log it. Logs, the ITF trace
/// and `events.log` stay. A failed removal is logged and reported, never
/// fatal: it costs disk, not evidence.
fn remove_scratch(out_dir: &Path, attempt: u32) -> Result<()> {
    let tmp = out_dir.join(format!("tmp-{attempt}"));
    match fs::remove_dir_all(&tmp) {
        Ok(()) => event(out_dir, &format!("attempt {attempt} scratch {} removed", tmp.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => {
            eprintln!("xtask quint check: could not remove {}: {e}", tmp.display());
            event(out_dir, &format!("attempt {attempt} scratch {} NOT removed: {e}", tmp.display()))
        }
    }
}

/// One selected check.
struct Job {
    subsystem: String,
    dir: PathBuf,
    check: Check,
    out_dir: PathBuf,
    timeout: Duration,
    /// Heap and workers the check runs with.
    sizing: Sizing,
    /// What the check holds while it runs.
    reservation: Reservation,
}

/// One attempt in flight.
struct Running {
    job: usize,
    attempt: u32,
    /// The Apalache server's port (`None` for a run: `quint test` uses no
    /// server).
    port: Option<u16>,
    started: Instant,
    /// Progress markers read from the log so far.
    scan: LogScan,
    /// When the server's start line was first seen in the log.
    server_up: Option<Instant>,
    /// When the first pass was first seen in the log.
    first_pass: Option<Instant>,
    /// When the server's outcome line was first seen in the log.
    server_done: Option<Instant>,
    log_path: PathBuf,
    group: Group,
    /// Peak resident memory of the attempt's process group (MiB).
    peak_rss_mb: u64,
}

/// Final per-check record (also the `summary.json` row).
#[derive(Debug, Clone, Serialize)]
struct CheckRecord {
    name: String,
    backend: Backend,
    expect: Expect,
    outcome: Outcome,
    pass: bool,
    /// The check's own time: the final attempt's run time.
    seconds: f64,
    /// Run time of the attempts abandoned to client transport retries.
    retry_seconds: f64,
    /// From the first attempt's start to the verdict.
    wall_seconds: f64,
    attempts: u32,
    timeout_secs: u64,
    cause: Option<String>,
    log: PathBuf,
    /// Heap (MiB) of the TLC JVM or the Apalache server.
    heap_mb: u64,
    /// TLC workers (1 for Apalache).
    workers: u32,
    /// Reserved memory (MiB).
    reserved_mem_mb: u64,
    /// Reserved CPUs.
    reserved_cpus: u32,
    /// Peak resident memory of the check's process group over its attempts (MiB).
    peak_rss_mb: u64,
}

#[derive(Debug, Serialize)]
struct Summary<'a> {
    subsystem: &'a str,
    run_id: &'a str,
    started_unix: f64,
    finished_unix: f64,
    jobs: usize,
    mem_budget_mb: u64,
    cpu_budget: u32,
    peak_system_used_mb: Option<u64>,
    interrupted_by_signal: Option<i32>,
    checks: Vec<&'a CheckRecord>,
}

/// File (per subsystem) holding the last measured seconds of every check
/// that produced a result, merged across runs; feeds the estimate only.
const DURATIONS_FILE: &str = "durations.json";

/// Read a subsystem's `durations.json`. A missing file means no history; an
/// unreadable or malformed one is reported and treated as empty (it only
/// feeds the estimate).
fn read_durations(path: &Path) -> BTreeMap<String, f64> {
    let body = match fs::read_to_string(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(e) => {
            eprintln!("xtask quint check: ignoring {} for the estimate: {e}", path.display());
            return BTreeMap::new();
        }
    };
    serde_json::from_str(&body).unwrap_or_else(|e| {
        eprintln!("xtask quint check: ignoring {} for the estimate: {e}", path.display());
        BTreeMap::new()
    })
}

/// Previous per-check durations, keyed by `(subsystem, check)`.
fn prior_durations(root: &Path, subsystems: &BTreeSet<&str>) -> BTreeMap<(String, String), f64> {
    let mut out = BTreeMap::new();
    for sub in subsystems {
        for (name, secs) in read_durations(&root.join(OUT_DIR).join(sub).join(DURATIONS_FILE)) {
            out.insert(((*sub).to_owned(), name), secs);
        }
    }
    out
}

/// `MemTotal` and `MemAvailable` in MiB; `None` where `/proc/meminfo` is
/// absent (non-Linux hosts) or lacks the field.
fn meminfo() -> (Option<u64>, Option<u64>) {
    fs::read_to_string("/proc/meminfo").map_or((None, None), |info| resources::parse_meminfo(&info))
}

/// Resident memory (MiB) per process group, for the given groups only.
fn group_rss_mb(pgids: &BTreeSet<i32>) -> BTreeMap<i32, u64> {
    let mut pages: BTreeMap<i32, u64> = BTreeMap::new();
    let Ok(entries) = fs::read_dir("/proc") else { return BTreeMap::new() };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        // A process that exits mid-scan is simply not counted.
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        if let Some((pgrp, rss)) = resources::parse_stat_pgrp_rss(&stat)
            && pgids.contains(&pgrp)
        {
            *pages.entry(pgrp).or_default() += rss;
        }
    }
    // SAFETY: sysconf has no preconditions.
    let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
    pages.into_iter().map(|(g, p)| (g, p * page / (1024 * 1024))).collect()
}

/// Add the `quint` subcommand and arguments for `j`'s attempt to `cmd`.
///
/// Returns the Apalache server's port and heap: none for a run (`quint test`
/// uses no server), the check's own heap for Apalache, the compile-only cap
/// for TLC (Quint keeps the server up through the TLC run).
fn configure_quint_command(
    cmd: &mut Command,
    j: &Job,
    attempt: u32,
    ports: &mut BTreeSet<u16>,
) -> Result<(Option<u16>, u64)> {
    let c = &j.check;
    let out_dir = &j.out_dir;
    Ok(if let Property::Run(run) = &c.property {
        cmd.arg("test")
            .arg(j.dir.join(&c.spec))
            .arg(format!("--main={}", c.main))
            .arg(format!("--match=^{run}$"))
            .arg("--verbosity=2");
        (None, 0)
    } else {
        let port = free_port(ports)?;
        cmd.arg("verify")
            .arg(j.dir.join(&c.spec))
            .arg(format!("--main={}", c.main))
            .arg(format!("--backend={}", c.backend.as_str()))
            // TLC prints its counterexample only from verbosity 3 (Quint 0.32
            // writes no ITF for the TLC backend); the evidence keeps it.
            .arg(format!("--verbosity={}", if c.backend == Backend::Tlc { 3 } else { 2 }))
            .arg(format!("--server-endpoint=localhost:{port}"));
        match &c.property {
            Property::Invariant(inv) => cmd.arg(format!("--invariant={inv}")),
            Property::Temporal(prop) => cmd.arg(format!("--temporal={prop}")),
            Property::Run(_) => unreachable!("a run is executed by `quint test` above"),
        };
        if let Some(steps) = c.max_steps {
            cmd.arg(format!("--max-steps={steps}"));
        }
        let heap = match c.backend {
            Backend::Apalache => {
                cmd.arg(format!("--out-itf={}", out_dir.join("trace.itf.json").display()));
                j.sizing.heap_mb
            }
            Backend::Tlc => {
                // Quint launches TLC as `java <maxHeap> -Xss515m … -workers <workers>`,
                // defaulting to -Xmx8G / auto; `--tlc-config` is its supported
                // override (quint/src/tlc.ts, TlcRuntimeConfig).
                let cfg = out_dir.join(format!("tlc-config-{attempt}.json"));
                let body = serde_json::json!({
                    "maxHeap": format!("-Xmx{}m", j.sizing.heap_mb),
                    "workers": j.sizing.workers,
                });
                fs::write(&cfg, body.to_string())
                    .wrap_err_with(|| format!("writing {}", cfg.display()))?;
                cmd.arg(format!("--tlc-config={}", cfg.display()));
                resources::COMPILE_HEAP_MB
            }
            Backend::Evaluator => unreachable!("parse_checks pairs the evaluator with a run"),
        };
        (Some(port), heap)
    })
}

fn start_attempt(
    jobs: &[Job],
    job: usize,
    attempt: u32,
    run_id: &str,
    ports: &mut BTreeSet<u16>,
) -> Result<Running> {
    let j = &jobs[job];
    let out_dir = &j.out_dir;
    if attempt == 1 {
        // The output dir is run-scoped and new: creating it (not reusing an
        // existing one) guarantees no earlier run's trace or log is mistaken
        // for this run's, and none is overwritten. Later attempts keep
        // earlier attempts' files.
        if let Some(parent) = out_dir.parent() {
            fs::create_dir_all(parent)
                .wrap_err_with(|| format!("creating {}", parent.display()))?;
        }
        fs::create_dir(out_dir).wrap_err_with(|| format!("creating {}", out_dir.display()))?;
    }
    let tmp = out_dir.join(format!("tmp-{attempt}"));
    fs::create_dir_all(&tmp).wrap_err_with(|| format!("creating {}", tmp.display()))?;
    let tmp_str = tmp.to_str().ok_or_else(|| eyre!("non-UTF-8 path {}", tmp.display()))?;
    if tmp_str.contains(char::is_whitespace) {
        bail!("TMPDIR {tmp_str} contains whitespace, which JAVA_TOOL_OPTIONS cannot carry");
    }
    let log_path = out_dir.join(format!("attempt-{attempt}.log"));
    let log =
        File::create(&log_path).wrap_err_with(|| format!("creating {}", log_path.display()))?;
    let log_err = log.try_clone().wrap_err("duplicating log handle")?;
    let mut cmd = quint_command();
    let (port, server_heap_mb) = configure_quint_command(&mut cmd, j, attempt, ports)?;
    // Every JVM in the group sees only the CPUs the check reserved, so its
    // GC and compiler threads stay within the reservation.
    let java_tool_options = format!(
        "-XX:-UsePerfData -XX:ActiveProcessorCount={} -Djava.io.tmpdir={tmp_str}",
        j.reservation.cpus
    );
    // Apalache writes `_apalache-out/` into its working directory; its
    // launcher honours JVM_ARGS (heap) and puts `java.io.tmpdir` under
    // TMPDIR; Quint puts TLC's metadir under TMPDIR. JAVA_TOOL_OPTIONS
    // covers every other JVM temp use and disables the hsperfdata file the
    // JVM otherwise writes to /tmp. All of these default to /tmp, a
    // RAM-backed tmpfs in the Lima VM that a large state space can exhaust.
    cmd.current_dir(out_dir)
        .env("TMPDIR", &tmp)
        .env("JAVA_TOOL_OPTIONS", java_tool_options)
        .env(RUN_MARKER_ENV, run_id)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);
    if port.is_some() {
        cmd.env("JVM_ARGS", format!("-Xmx{server_heap_mb}m"));
    }
    let group = Group::spawn(&mut cmd)?;
    event(
        out_dir,
        &format!(
            "attempt {attempt} start pgid={} port={} timeout={}s heap={}MiB workers={} \
             server_heap={server_heap_mb}MiB reserved={} log={}",
            group.pgid,
            port.map_or_else(|| "none".to_owned(), |p| p.to_string()),
            j.timeout.as_secs(),
            j.sizing.heap_mb,
            j.sizing.workers,
            j.reservation,
            log_path.display()
        ),
    )?;
    Ok(Running {
        job,
        attempt,
        port,
        started: Instant::now(),
        scan: LogScan::default(),
        server_up: None,
        first_pass: None,
        server_done: None,
        log_path,
        group,
        peak_rss_mb: 0,
    })
}

/// Poll one attempt; `Some(end)` once it has ended (and been killed).
/// Reads only the log bytes appended since the last poll, and stops reading
/// once the client/server handoff is over ([`LogScan::handoff_done`]).
fn poll_attempt(
    r: &mut Running,
    backend: Backend,
    timeout: Duration,
    out_dir: &Path,
) -> Result<Option<AttemptEnd>> {
    if let Some(status) = r.group.child.try_wait().wrap_err("polling quint")? {
        r.group.reaped = true;
        return Ok(Some(AttemptEnd::Exited { success: status.success() }));
    }
    if backend == Backend::Evaluator {
        // `quint test` starts no server: only the timeout applies.
        return Ok((r.started.elapsed() >= timeout).then_some(AttemptEnd::TimedOut));
    }
    if !r.scan.handoff_done(backend) {
        let mut log = File::open(&r.log_path)
            .wrap_err_with(|| format!("opening {}", r.log_path.display()))?;
        log.seek(SeekFrom::Start(r.scan.fed()))
            .wrap_err_with(|| format!("seeking {}", r.log_path.display()))?;
        let mut fresh = Vec::new();
        log.read_to_end(&mut fresh)
            .wrap_err_with(|| format!("reading {}", r.log_path.display()))?;
        r.scan.feed(&fresh);
        if r.server_up.is_none() && r.scan.server_up() {
            r.server_up = Some(Instant::now());
        }
        if r.first_pass.is_none() && r.scan.started() {
            r.first_pass = Some(Instant::now());
        }
        if r.server_done.is_none() && r.scan.finished() {
            r.server_done = Some(Instant::now());
            event(
                out_dir,
                &format!(
                    "attempt {} server outcome line seen after {:.1}s; awaiting Quint's verdict \
                     (bound {COMPLETION_BOUND_SECS}s)",
                    r.attempt,
                    r.started.elapsed().as_secs_f64()
                ),
            )?;
        }
    }
    let awaiting_translation = (backend == Backend::Tlc && !r.scan.translated())
        .then_some(r.first_pass)
        .flatten()
        .map(|t| t.elapsed());
    let progress = Progress {
        server_up: r.server_up.map(|t| t.elapsed()),
        first_pass: r.first_pass.map(|t| t.elapsed()),
        awaiting_translation,
        server_done: r.server_done.map(|t| t.elapsed()),
    };
    Ok(deadline_check(r.started.elapsed(), progress, timeout, StallBounds::RUNNER))
}

/// Read and filter every selected `[[check]]` into a [`Job`].
fn select_jobs(
    root: &Path,
    specs: &Path,
    filter: &CheckFilter,
    opts: CheckOptions,
    res: &ResourceConfig,
    run_id: &str,
) -> Result<Vec<Job>> {
    let mut jobs: Vec<Job> = Vec::new();
    for (subsystem, dir) in subsystems(specs, filter.subsystem.as_deref())? {
        let manifest = dir.join(CHECKS_FILE);
        let body = fs::read_to_string(&manifest)
            .wrap_err_with(|| format!("reading {}", manifest.display()))?;
        for c in parse_checks(&manifest, &body)? {
            if filter.ci && !c.ci {
                continue;
            }
            if filter.name.as_deref().is_some_and(|n| n != c.name) {
                continue;
            }
            jobs.push(Job {
                out_dir: run_dir(root, &subsystem, run_id).join(&c.name),
                timeout: effective_timeout(opts.timeout_secs, c.timeout_secs),
                sizing: res.sizing(&c),
                reservation: res.reservation(&c),
                subsystem: subsystem.clone(),
                dir: dir.clone(),
                check: c,
            });
        }
    }
    Ok(jobs)
}

/// `target/quint/<subsystem>/<run-id>/`: everything one run writes for one
/// subsystem.
fn run_dir(root: &Path, subsystem: &str, run_id: &str) -> PathBuf {
    root.join(OUT_DIR).join(subsystem).join(run_id)
}

/// Previous measured seconds of each job (`None` = no history).
fn job_history(root: &Path, jobs: &[Job]) -> Vec<Option<f64>> {
    let subsystem_names: BTreeSet<&str> = jobs.iter().map(|j| j.subsystem.as_str()).collect();
    let prior = prior_durations(root, &subsystem_names);
    jobs.iter().map(|j| prior.get(&(j.subsystem.clone(), j.check.name.clone())).copied()).collect()
}

/// Print the run header and the duration estimate.
fn announce(
    jobs: &[Job],
    history: &[Option<f64>],
    res: &ResourceConfig,
    max_jobs: usize,
    run_id: &str,
) {
    // Typical concurrency: how many average reservations fit the budget.
    let n = u64::try_from(jobs.len()).unwrap_or(u64::MAX).max(1);
    let mean_mem = jobs.iter().map(|j| j.reservation.mem_mb).sum::<u64>() / n;
    let mean_cpus = (jobs.iter().map(|j| u64::from(j.reservation.cpus)).sum::<u64>() / n).max(1);
    let by_mem = usize::try_from(res.budget.mem_mb / mean_mem.max(1)).unwrap_or(usize::MAX);
    let by_cpu = usize::try_from(u64::from(res.budget.cpus) / mean_cpus).unwrap_or(usize::MAX);
    let parallel = max_jobs.min(by_mem).min(by_cpu).max(1);
    let (estimate, no_history) = estimate_secs(history, parallel);
    let worst_unknown = jobs
        .iter()
        .zip(history)
        .filter(|(_, h)| h.is_none())
        .fold(Duration::ZERO, |acc, (j, _)| acc + j.timeout);
    let worst_unknown_min =
        worst_unknown.as_secs_f64() / 60.0 / f64::from(u32::try_from(parallel).unwrap_or(u32::MAX));
    eprintln!(
        "xtask quint check: {} check(s), budget {} (--jobs ≤ {max_jobs}), TLC heap {} MiB × {} \
         workers, Apalache heap {} MiB + 1 CPU, start-up bounds {STARTUP_BOUND_SECS}s to the server, {FIRST_PASS_BOUND_SECS}s \
         from it to the first pass, {TRANSLATION_BOUND_SECS}s from it to a TLC check's TLC run, \
         {COMPLETION_BOUND_SECS}s from its outcome to Quint's verdict, client failures retried up to \
         {MAX_ATTEMPTS} attempts, run id {run_id}",
        jobs.len(),
        res.budget,
        res.tlc_heap_mb,
        res.tlc_workers,
        res.apalache_heap_mb,
    );
    for j in jobs.iter().filter(|j| !j.reservation.fits(res.budget)) {
        eprintln!(
            "xtask quint check: {}/{} reserves {}, more than the budget; it will run alone",
            j.subsystem, j.check.name, j.reservation
        );
    }
    let unknown_note = if no_history == 0 {
        String::new()
    } else {
        format!(
            "; {no_history} check(s) without history (worst case +{worst_unknown_min:.1} min \
             of timeouts)"
        )
    };
    eprintln!(
        "xtask quint check: estimate ~{:.1} min at ~{parallel} concurrent from previous \
         durations{unknown_note}",
        estimate / 60.0
    );
}

/// Run-wide facts for `summary.json` and the evidence.
struct RunInfo<'a> {
    run_id: &'a str,
    started_unix: f64,
    max_jobs: usize,
    budget: Reservation,
    peak_system_used_mb: Option<u64>,
    interrupted: Option<i32>,
}

/// The supervisor: a single-threaded poll loop that admits queued attempts
/// under the resource budget and polls the running ones.
struct Supervisor<'a> {
    jobs: &'a [Job],
    res: ResourceConfig,
    max_jobs: usize,
    run_id: &'a str,
    run_start: Instant,
    ports: BTreeSet<u16>,
    /// `(job, attempt)` in start order.
    queue: VecDeque<(usize, u32)>,
    running: Vec<Running>,
    /// Sum of the running checks' reservations.
    in_use: Reservation,
    /// The queue head and since when it has been blocked by the budget.
    head_blocked: Option<(usize, Instant)>,
    records: Vec<Option<CheckRecord>>,
    first_started: Vec<Option<Instant>>,
    /// Run time of each ended attempt per job, in start order.
    attempt_secs: Vec<Vec<f64>>,
    /// Peak resident memory per job over all its attempts (MiB).
    peak_rss_mb: Vec<u64>,
    last_sample: Instant,
    /// Peak of `MemTotal - MemAvailable` during the run (MiB).
    peak_system_used_mb: Option<u64>,
}

impl<'a> Supervisor<'a> {
    fn new(
        jobs: &'a [Job],
        order: &[usize],
        res: ResourceConfig,
        max_jobs: usize,
        run_id: &'a str,
    ) -> Self {
        Self {
            jobs,
            res,
            max_jobs,
            run_id,
            run_start: Instant::now(),
            ports: BTreeSet::new(),
            queue: order.iter().map(|&i| (i, 1)).collect(),
            running: Vec::new(),
            in_use: Reservation::default(),
            head_blocked: None,
            records: vec![None; jobs.len()],
            first_started: vec![None; jobs.len()],
            attempt_secs: vec![Vec::new(); jobs.len()],
            peak_rss_mb: vec![0; jobs.len()],
            last_sample: Instant::now(),
            peak_system_used_mb: None,
        }
    }

    fn stamp(&self, t: Instant) -> String {
        format!("[{:>7.1}s]", t.duration_since(self.run_start).as_secs_f64())
    }

    /// Run until every check has a final verdict (`None`) or a signal
    /// arrives (`Some(signal)`).
    fn run(&mut self) -> Result<Option<i32>> {
        loop {
            if let Some(sig) = signalled() {
                return Ok(Some(sig));
            }
            self.fill()?;
            if self.running.is_empty() {
                return Ok(None);
            }
            std::thread::sleep(POLL_INTERVAL);
            if self.last_sample.elapsed() >= RSS_SAMPLE_INTERVAL {
                self.sample_memory();
            }
            let mut i = 0;
            while i < self.running.len() {
                let j = &self.jobs[self.running[i].job];
                if let Some(end) =
                    poll_attempt(&mut self.running[i], j.check.backend, j.timeout, &j.out_dir)?
                {
                    let r = self.running.remove(i);
                    self.finish_attempt(r, end)?;
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Record the resident memory of every running group and of the host.
    fn sample_memory(&mut self) {
        self.last_sample = Instant::now();
        let pgids: BTreeSet<i32> = self.running.iter().map(|r| r.group.pgid).collect();
        let rss = group_rss_mb(&pgids);
        for r in &mut self.running {
            if let Some(mb) = rss.get(&r.group.pgid) {
                r.peak_rss_mb = r.peak_rss_mb.max(*mb);
            }
        }
        if let (Some(total), Some(avail)) = meminfo() {
            let used = total.saturating_sub(avail);
            self.peak_system_used_mb = Some(self.peak_system_used_mb.map_or(used, |p| p.max(used)));
        }
    }

    /// Start queued attempts while their reservations fit the budget.
    fn fill(&mut self) -> Result<()> {
        while let Some(&(head, _)) = self.queue.front() {
            let blocked_for = match self.head_blocked {
                Some((job, since)) if job == head => since.elapsed(),
                _ => Duration::ZERO,
            };
            let reqs: Vec<Reservation> =
                self.queue.iter().map(|(job, _)| self.jobs[*job].reservation).collect();
            let Some(pick) = resources::admit(
                &reqs,
                self.in_use,
                self.running.len(),
                self.max_jobs,
                self.res.budget,
                blocked_for,
                Duration::from_secs(resources::HEAD_BYPASS_SECS),
            ) else {
                // The head waits on the budget (not on --jobs): start its clock.
                let head_fits = self.in_use.plus(reqs[0]).fits(self.res.budget);
                if self.running.len() < self.max_jobs
                    && !head_fits
                    && self.head_blocked.is_none_or(|(job, _)| job != head)
                {
                    self.head_blocked = Some((head, Instant::now()));
                }
                break;
            };
            let (job, attempt) = self
                .queue
                .remove(pick)
                .unwrap_or_else(|| unreachable!("admit returns an index into the queue"));
            if pick == 0 {
                self.head_blocked = None;
            }
            let r = start_attempt(self.jobs, job, attempt, self.run_id, &mut self.ports)?;
            self.first_started[job].get_or_insert(r.started);
            let j = &self.jobs[job];
            self.in_use = self.in_use.plus(j.reservation);
            let sizing = match j.check.backend {
                Backend::Tlc => {
                    format!("heap {} MiB, {} workers", j.sizing.heap_mb, j.sizing.workers)
                }
                Backend::Apalache => format!("heap {} MiB", j.sizing.heap_mb),
                Backend::Evaluator => "quint test".to_owned(),
            };
            eprintln!(
                "{} start  {}/{} [{}] attempt {attempt} reserves {} ({sizing}); in use {} of {} \
                 port {} timeout {}s ({} running, {} queued)",
                self.stamp(r.started),
                j.subsystem,
                j.check.name,
                j.check.backend.as_str(),
                j.reservation,
                self.in_use,
                self.res.budget,
                r.port.map_or_else(|| "none".to_owned(), |p| p.to_string()),
                j.timeout.as_secs(),
                self.running.len() + 1,
                self.queue.len(),
            );
            self.running.push(r);
        }
        Ok(())
    }

    fn record(
        &self,
        job: usize,
        outcome: Outcome,
        attempts: u32,
        cause: Option<String>,
        log: PathBuf,
    ) -> CheckRecord {
        let j = &self.jobs[job];
        let wall = self.first_started[job].map_or(0.0, |t| t.elapsed().as_secs_f64());
        let timing = CheckTiming::from_attempts(&self.attempt_secs[job], wall);
        CheckRecord {
            name: j.check.name.clone(),
            backend: j.check.backend,
            expect: j.check.expect,
            outcome,
            pass: judge(j.check.expect, outcome),
            seconds: timing.seconds,
            retry_seconds: timing.retry_seconds,
            wall_seconds: timing.wall_seconds,
            attempts,
            timeout_secs: j.timeout.as_secs(),
            cause,
            log,
            heap_mb: j.sizing.heap_mb,
            workers: j.sizing.workers,
            reserved_mem_mb: j.reservation.mem_mb,
            reserved_cpus: j.reservation.cpus,
            peak_rss_mb: self.peak_rss_mb[job],
        }
    }

    /// Kill an ended attempt's group, release its reservation, judge it, and
    /// either requeue (stall retry) or record the final verdict.
    fn finish_attempt(&mut self, mut r: Running, end: AttemptEnd) -> Result<()> {
        // Always kill the group: Quint may exit while its JVM lingers.
        r.group.terminate()?;
        let j = &self.jobs[r.job];
        self.in_use = Reservation {
            mem_mb: self.in_use.mem_mb.saturating_sub(j.reservation.mem_mb),
            cpus: self.in_use.cpus.saturating_sub(j.reservation.cpus),
        };
        self.peak_rss_mb[r.job] = self.peak_rss_mb[r.job].max(r.peak_rss_mb);
        let output =
            fs::read(&r.log_path).wrap_err_with(|| format!("reading {}", r.log_path.display()))?;
        let verdict = attempt_verdict(
            r.attempt,
            &j.check,
            end,
            &String::from_utf8_lossy(&output),
            j.timeout,
            StallBounds::RUNNER,
        );
        let attempt_secs = r.started.elapsed().as_secs_f64();
        self.attempt_secs[r.job].push(attempt_secs);
        event(
            &j.out_dir,
            &format!(
                "attempt {} end {end:?} after {attempt_secs:.1}s; peak rss {} MiB; group {} \
                 killed; verdict {verdict:?}",
                r.attempt, r.peak_rss_mb, r.group.pgid
            ),
        )?;
        remove_scratch(&j.out_dir, r.attempt)?;
        let now = self.stamp(Instant::now());
        match verdict {
            AttemptVerdict::Retry { stage, cause } => {
                eprintln!(
                    "{now} retry  {}/{} (client failed: {stage}): {cause}",
                    j.subsystem, j.check.name
                );
                self.queue.push_front((r.job, r.attempt + 1));
            }
            AttemptVerdict::Final { outcome, cause } => {
                let rec = self.record(r.job, outcome, r.attempt, cause, r.log_path);
                let retries = if r.attempt > 1 {
                    format!(
                        " + {:.1}s in {} client retr{}, {:.1}s wall",
                        rec.retry_seconds,
                        r.attempt - 1,
                        if r.attempt == 2 { "y" } else { "ies" },
                        rec.wall_seconds
                    )
                } else {
                    String::new()
                };
                eprintln!(
                    "{now} {}   {}/{} expect={} got={outcome} ({:.1}s{retries}, peak {} of {} \
                     MiB){}",
                    if rec.pass { "PASS" } else { "FAIL" },
                    j.subsystem,
                    j.check.name,
                    j.check.expect.as_str(),
                    rec.seconds,
                    rec.peak_rss_mb,
                    rec.reserved_mem_mb,
                    rec.cause.as_deref().map_or(String::new(), |c| format!(" — {c}")),
                );
                if !rec.pass {
                    eprintln!("            log: {}", rec.log.display());
                }
                self.records[r.job] = Some(rec);
            }
        }
        Ok(())
    }

    /// Signal received: kill every in-flight group and mark every
    /// unfinished check `interrupted`.
    fn interrupt(&mut self, sig: i32) -> Result<()> {
        eprintln!(
            "xtask quint check: signal {sig} received; killing {} running check(s)",
            self.running.len()
        );
        for r in &mut self.running {
            r.group.terminate()?;
            self.attempt_secs[r.job].push(r.started.elapsed().as_secs_f64());
            let j = &self.jobs[r.job];
            event(&j.out_dir, &format!("attempt {} killed: runner got signal {sig}", r.attempt))?;
            remove_scratch(&j.out_dir, r.attempt)?;
            self.peak_rss_mb[r.job] = self.peak_rss_mb[r.job].max(r.peak_rss_mb);
        }
        for i in 0..self.jobs.len() {
            if self.records[i].is_none() {
                let rec = self.record(
                    i,
                    Outcome::Interrupted,
                    self.running.iter().find(|r| r.job == i).map_or(0, |r| r.attempt),
                    Some(format!("runner received signal {sig}")),
                    self.jobs[i].out_dir.clone(),
                );
                self.records[i] = Some(rec);
            }
        }
        Ok(())
    }
}

/// Write one `summary.json` per subsystem.
fn write_summaries(
    root: &Path,
    jobs: &[Job],
    records: &[CheckRecord],
    info: &RunInfo<'_>,
) -> Result<()> {
    let finished_unix = unix_now();
    let subsystem_names: BTreeSet<&str> = jobs.iter().map(|j| j.subsystem.as_str()).collect();
    for sub in subsystem_names {
        let summary = Summary {
            subsystem: sub,
            run_id: info.run_id,
            started_unix: info.started_unix,
            finished_unix,
            jobs: info.max_jobs,
            mem_budget_mb: info.budget.mem_mb,
            cpu_budget: info.budget.cpus,
            peak_system_used_mb: info.peak_system_used_mb,
            interrupted_by_signal: info.interrupted,
            checks: jobs
                .iter()
                .zip(records)
                .filter(|(j, _)| j.subsystem == sub)
                .map(|(_, r)| r)
                .collect(),
        };
        let path = run_dir(root, sub, info.run_id).join("summary.json");
        let body = serde_json::to_string_pretty(&summary).wrap_err("encoding summary.json")?;
        fs::write(&path, body).wrap_err_with(|| format!("writing {}", path.display()))?;
        eprintln!("xtask quint check: wrote {}", path.display());

        // Merge this run's measured durations (each check's own time) into
        // the estimate history; a tool error, timeout or interruption
        // measured nothing representative.
        let dpath = root.join(OUT_DIR).join(sub).join(DURATIONS_FILE);
        let mut durations = read_durations(&dpath);
        for r in &summary.checks {
            if matches!(r.outcome, Outcome::Holds | Outcome::Violation) {
                durations.insert(r.name.clone(), r.seconds);
            }
        }
        let body = serde_json::to_string_pretty(&durations).wrap_err("encoding durations")?;
        fs::write(&dpath, body).wrap_err_with(|| format!("writing {}", dpath.display()))?;
    }
    Ok(())
}

/// `cargo xtask quint check` — run the selected `checks.toml` entries and fail
/// unless every outcome matches its `expect`.
///
/// With `opts.record`, the selection must be one full subsystem
/// ([`evidence::validate_record_args`]). Only the checks whose recorded result
/// is stale ([`evidence::plan_record`]) run, or all of them with `opts.full`;
/// a completed run then writes that subsystem's `evidence/` — the new results
/// merged with the unchanged recorded ones — whatever the verdicts (an
/// interrupted run records nothing).
pub fn check(filter: &CheckFilter, opts: CheckOptions) -> Result<()> {
    if opts.record {
        evidence::validate_record_args(filter)?;
    }
    let root = workspace_root()?;
    let specs = root.join(SPECS_DIR);
    let subsystem_path = filter.subsystem.as_deref().is_some_and(|s| s.contains('/'));
    if !specs.is_dir() && !subsystem_path {
        if filter.subsystem.is_some() || filter.name.is_some() {
            bail!("no {SPECS_DIR}/ directory");
        }
        eprintln!("xtask quint check: no {SPECS_DIR}/ directory; nothing to check");
        return Ok(());
    }
    let dirs: Vec<PathBuf> =
        subsystems(&specs, filter.subsystem.as_deref())?.into_iter().map(|(_, dir)| dir).collect();
    require_named_runs(&root, &dirs, "check")?;
    require_known_driver_runs(&root, &dirs, "check")?;
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let res = ResourceConfig::resolve(opts.resources, cpus, meminfo().0);
    let started_unix = unix_now();
    let run_id = format!("{}-{started_unix:.3}", std::process::id());
    let mut jobs = select_jobs(&root, &specs, filter, opts, &res, &run_id)?;
    let record_state = if opts.record && !jobs.is_empty() {
        let state = prepare_record(&jobs, opts.full)?;
        jobs.retain(|j| state.plan.runs(&j.check.name));
        Some(state)
    } else {
        None
    };
    if let Some(state) = record_state.as_ref().filter(|_| jobs.is_empty()) {
        return record_unchanged(&root, state, &run_id, started_unix);
    }
    if jobs.is_empty() {
        if let Some(name) = &filter.name {
            bail!("no check named `{name}` matches the selection");
        }
        eprintln!("xtask quint check: no checks selected");
        return Ok(());
    }

    let max_jobs =
        opts.jobs.unwrap_or_else(|| usize::try_from(res.budget.cpus).unwrap_or(usize::MAX)).max(1);

    install_signal_handlers()?;
    let swept = sweep_stale(&run_id)?;
    if swept > 0 {
        eprintln!("xtask quint check: killed {swept} process(es) left by an earlier, dead runner");
    }
    let history = job_history(&root, &jobs);
    announce(&jobs, &history, &res, max_jobs, &run_id);

    let order = resources::longest_first(&history);
    let mut sup = Supervisor::new(&jobs, &order, res, max_jobs, &run_id);
    let interrupted = sup.run()?;
    if let Some(sig) = interrupted {
        sup.interrupt(sig)?;
    }
    let wall = sup.run_start.elapsed();
    let peak_system_used_mb = sup.peak_system_used_mb;
    let records: Vec<CheckRecord> = std::mem::take(&mut sup.records)
        .into_iter()
        .map(|r| {
            r.unwrap_or_else(|| unreachable!("every job ends in a final verdict or interrupt"))
        })
        .collect();
    drop(sup);
    verify_no_orphans(&run_id)?;

    let info = RunInfo {
        run_id: &run_id,
        started_unix,
        max_jobs,
        budget: res.budget,
        peak_system_used_mb,
        interrupted,
    };
    write_summaries(&root, &jobs, &records, &info)?;
    // Record before printing the table, so the table can show which
    // counterexamples lost their trace. A recording failure is kept, not
    // returned, so the table and every other failure are still reported.
    let recorded = record_state
        .and_then(|state| record_evidence(&root, &jobs, &records, &info, &state).transpose());
    let trace_errors: BTreeMap<&str, &evidence::TraceRecordError> = match &recorded {
        Some(Ok(report)) => {
            report.trace_errors.iter().map(|(name, err, _)| (name.as_str(), err)).collect()
        }
        _ => BTreeMap::new(),
    };
    print_table(&jobs, &records, wall, &info, &trace_errors);
    let subsystem_names: BTreeSet<&str> = jobs.iter().map(|j| j.subsystem.as_str()).collect();
    for sub in subsystem_names {
        eprintln!("logs: {}", run_dir(&root, sub, &run_id).display());
    }
    // End of run: what went wrong with the evidence, last, where it is seen.
    let evidence_failures = report_evidence(recorded.as_ref());

    conclude(&jobs, &records, interrupted, &evidence_failures)
}

/// Turn the run's records into its result: an error naming every check that
/// missed its expectation, the interrupting signal or the evidence problems,
/// or `Ok` when all passed.
fn conclude(
    jobs: &[Job],
    records: &[CheckRecord],
    interrupted: Option<i32>,
    evidence_failures: &[String],
) -> Result<()> {
    let failures: Vec<String> = jobs
        .iter()
        .zip(records)
        .filter(|(_, r)| !r.pass)
        .map(|(j, r)| {
            format!(
                "{}/{} (expected {}, got {})",
                j.subsystem,
                r.name,
                r.expect.as_str(),
                r.outcome
            )
        })
        .collect();
    if let Some(sig) = interrupted {
        bail!(
            "interrupted by signal {sig}; {} of {} check(s) unfinished or failed",
            failures.len(),
            jobs.len()
        );
    }
    if failures.is_empty() && evidence_failures.is_empty() {
        eprintln!("xtask quint check: {} check(s) passed", jobs.len());
        return Ok(());
    }
    bail!(final_message(&failures, jobs.len(), evidence_failures))
}

/// Print what `--record` did — the evidence directory, or why nothing was
/// recorded, and every counterexample recorded without its trace — and
/// return those problems for the final error.
fn report_evidence(recorded: Option<&Result<evidence::RecordReport>>) -> Vec<String> {
    let mut problems = Vec::new();
    match recorded {
        None => {}
        Some(Err(err)) => {
            eprintln!("xtask quint check: evidence NOT recorded: {err:#}");
            problems.push(format!("evidence not recorded: {err:#}"));
        }
        Some(Ok(report)) => {
            eprintln!(
                "xtask quint check: recorded {} check(s) into {} ({} run now, {} carried over \
                 unchanged)",
                report.checks,
                report.evidence_dir.display(),
                report.checks - report.carried_over,
                report.carried_over
            );
            for (name, err, log) in &report.trace_errors {
                let line = format!(
                    "{name}: counterexample recorded WITHOUT its trace — {err}{}",
                    log.as_deref().map_or(String::new(), |l| format!(
                        " (full log: {})",
                        report.evidence_dir.join(l).display()
                    ))
                );
                eprintln!("xtask quint check: {line}");
                problems.push(line);
            }
        }
    }
    problems
}

/// The run's final error: missed `expect`s, then evidence problems.
fn final_message(failures: &[String], total: usize, evidence_failures: &[String]) -> String {
    let mut parts = Vec::with_capacity(2);
    if !failures.is_empty() {
        parts.push(format!(
            "{} of {total} Quint check(s) failed:\n  {}",
            failures.len(),
            failures.join("\n  ")
        ));
    }
    if !evidence_failures.is_empty() {
        parts.push(format!("evidence problems:\n  {}", evidence_failures.join("\n  ")));
    }
    parts.join("\n")
}

/// What `--record` decided before the run.
struct RecordState {
    subsystem: String,
    dir: PathBuf,
    /// Input hashes taken before the run.
    inputs: BTreeMap<String, String>,
    plan: evidence::RecordPlan,
}

/// Decide, from the subsystem's recorded evidence and current inputs, which
/// of its checks `--record` must run, and say so.
fn prepare_record(jobs: &[Job], full: bool) -> Result<RecordState> {
    let first = jobs.first().unwrap_or_else(|| unreachable!("caller checked non-empty"));
    let checks: Vec<Check> = jobs.iter().map(|j| j.check.clone()).collect();
    let inputs = evidence::hash_inputs(&first.dir)?;
    let tools = evidence::ToolKey::from(&evidence::current_tools()?);
    let prior = evidence::load_prior(&first.dir)?;
    let plan = evidence::plan_record(
        &prior,
        full,
        &tools,
        &checks,
        &inputs,
        &evidence::index_specs(&first.dir)?,
    );
    eprintln!(
        "xtask quint check --record {}: {} of {} check(s) to run, {} carried over unchanged",
        first.subsystem,
        plan.rerun.len(),
        plan.order.len(),
        plan.reuse.len()
    );
    for (name, reason) in &plan.rerun {
        eprintln!("  run   {name}: {reason}");
    }
    Ok(RecordState { subsystem: first.subsystem.clone(), dir: first.dir.clone(), inputs, plan })
}

/// `--record` when no check is stale: nothing runs; the evidence is rewritten
/// from the carried-over results (dropping checks no longer in the manifest).
fn record_unchanged(
    root: &Path,
    state: &RecordState,
    run_id: &str,
    started_unix: f64,
) -> Result<()> {
    let report = evidence::record(&record_meta(root, state, run_id, started_unix, 1), &[], &[])?;
    eprintln!(
        "xtask quint check: nothing stale; recorded {} check(s) into {} (all carried over \
         unchanged)",
        report.checks,
        report.evidence_dir.display()
    );
    Ok(())
}

fn record_meta<'a>(
    root: &'a Path,
    state: &'a RecordState,
    run_id: &'a str,
    started_unix: f64,
    jobs: usize,
) -> evidence::RunMeta<'a> {
    evidence::RunMeta {
        root,
        subsystem: &state.subsystem,
        dir: &state.dir,
        run_id,
        started_unix,
        finished_unix: unix_now(),
        jobs,
        inputs: state.inputs.clone(),
        plan: &state.plan,
    }
}

/// `--record`: write the subsystem's `evidence/` after a completed run (`None`
/// when the run was interrupted and nothing was recorded).
fn record_evidence(
    root: &Path,
    jobs: &[Job],
    records: &[CheckRecord],
    info: &RunInfo<'_>,
    state: &RecordState,
) -> Result<Option<evidence::RecordReport>> {
    if let Some(sig) = info.interrupted {
        eprintln!("xtask quint check: interrupted by signal {sig}; evidence not recorded");
        return Ok(None);
    }
    evidence::record(
        &record_meta(root, state, info.run_id, info.started_unix, info.max_jobs),
        jobs,
        records,
    )
    .map(Some)
}

/// `cargo xtask quint verify-evidence` — fail unless recorded evidence is current and passing.
///
/// Every selected subsystem's `evidence/summary.json` must have been
/// recorded against its current `.qnt` files and `checks.toml`, and every
/// recorded outcome must match its `expect`. Reads files only; needs no
/// Quint toolchain.
pub fn verify_evidence(subsystem: Option<&str>) -> Result<()> {
    let root = workspace_root()?;
    let specs = root.join(SPECS_DIR);
    let subsystem_path = subsystem.is_some_and(|s| s.contains('/'));
    if !specs.is_dir() && !subsystem_path {
        if subsystem.is_some() {
            bail!("no {SPECS_DIR}/ directory");
        }
        eprintln!("xtask quint verify-evidence: no {SPECS_DIR}/ directory; nothing to verify");
        return Ok(());
    }
    let mut failed = Vec::new();
    let selected = subsystems(&specs, subsystem)?;
    for (name, dir) in &selected {
        let manifest = dir.join(CHECKS_FILE);
        let body = fs::read_to_string(&manifest)
            .wrap_err_with(|| format!("reading {}", manifest.display()))?;
        let checks = parse_checks(&manifest, &body)?;
        let problems = evidence::verify_dir(dir, &checks)?;
        if problems.is_empty() {
            eprintln!("  ok    {name}: evidence matches the specs; every outcome met `expect`");
        } else {
            eprintln!("  FAIL  {name}:");
            for p in &problems {
                eprintln!("          {p}");
            }
            failed.push(name.clone());
        }
    }
    if failed.is_empty() {
        eprintln!("xtask quint verify-evidence: {} subsystem(s) verified", selected.len());
        Ok(())
    } else {
        bail!(
            "Quint evidence is stale or failing for {}; re-record with \
             `cargo xtask quint check --subsystem <dir> --record` (re-runs only the stale checks)",
            failed.join(", ")
        )
    }
}

fn print_table(
    jobs: &[Job],
    records: &[CheckRecord],
    wall: Duration,
    info: &RunInfo<'_>,
    trace_errors: &BTreeMap<&str, &evidence::TraceRecordError>,
) {
    let width =
        jobs.iter().map(|j| j.subsystem.len() + 1 + j.check.name.len()).max().unwrap_or(5).max(5);
    eprintln!();
    eprintln!(
        "{:<width$}  {:<8}  {:<9}  {:<11}  {:>8}  {:>3}  {:>7}  {:>8}  {:>14}  {:>8}  RESULT",
        "CHECK",
        "BACKEND",
        "EXPECT",
        "OUTCOME",
        "SECS",
        "TRY",
        "RETRY S",
        "WALL S",
        "RESERVED",
        "PEAK MiB"
    );
    for (j, r) in jobs.iter().zip(records) {
        eprintln!(
            "{:<width$}  {:<8}  {:<9}  {:<11}  {:>8.1}  {:>3}  {:>7.1}  {:>8.1}  {:>14}  {:>8}  {}",
            format!("{}/{}", j.subsystem, r.name),
            r.backend.as_str(),
            r.expect.as_str(),
            r.outcome.as_str(),
            r.seconds,
            r.attempts,
            r.retry_seconds,
            r.wall_seconds,
            format!("{}M/{}cpu", r.reserved_mem_mb, r.reserved_cpus),
            r.peak_rss_mb,
            match (r.pass, trace_errors.get(r.name.as_str())) {
                (true, None) => "PASS".to_owned(),
                (false, None) => "FAIL".to_owned(),
                (pass, Some(err)) =>
                    format!("{} — NO TRACE: {err}", if pass { "PASS" } else { "FAIL" }),
            },
        );
    }
    eprintln!(
        "wall clock: {:.1}s; budget {}; peak host memory in use: {}",
        wall.as_secs_f64(),
        info.budget,
        info.peak_system_used_mb.map_or_else(|| "unknown".to_owned(), |m| format!("{m} MiB")),
    );
    for w in ci_warnings(jobs, records) {
        eprintln!("{w}");
    }
}

/// One warning per `ci = true` check whose own time breaks the two-minute
/// rule ([`ci_overrun`]).
fn ci_warnings(jobs: &[Job], records: &[CheckRecord]) -> Vec<String> {
    jobs.iter()
        .zip(records)
        .filter(|(j, r)| ci_overrun(j.check.ci, r.outcome, r.seconds))
        .map(|(j, r)| {
            format!(
                "warning: {}/{} is `ci = true` but took {:.1}s of its own time (rule: ≤ \
                 {CI_BUDGET_SECS:.0}s); {} in {}",
                j.subsystem,
                r.name,
                r.seconds,
                ci_overrun_hint(&j.check),
                j.dir.join(CHECKS_FILE).display()
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<Vec<Check>, ChecksError> {
        parse_checks(Path::new("checks.toml"), body)
    }

    fn reason(body: &str) -> String {
        match parse(body) {
            Err(ChecksError::InvalidCheck { reason, .. }) => reason,
            other => panic!("expected InvalidCheck, got {other:?}"),
        }
    }

    const APALACHE_INV: &str = r#"
[[check]]
name = "owner-one-session-per-cid"
spec = "owner_flows.qnt"
main = "flows_ok"
invariant = "OneLiveSession"
backend = "apalache"
max_steps = 14
expect = "holds"
ci = true
"#;

    /// A check of `backend` (a TLC check carries no `max_steps`).
    fn chk(backend: Backend) -> Check {
        let mut c = parse(APALACHE_INV).expect("parses").remove(0);
        c.backend = backend;
        if backend == Backend::Tlc {
            c.max_steps = None;
        }
        c
    }

    const RUN_CHECK: &str = r#"
[[check]]
name = "owner-happy-path"
spec = "owner_flows.qnt"
main = "flows_ok"
run = "happyPath"
backend = "evaluator"
expect = "holds"
ci = true
"#;

    #[test]
    fn parses_a_named_run_check_on_the_evaluator() {
        let c = parse(RUN_CHECK).expect("parses").remove(0);
        assert_eq!(c.property, Property::Run("happyPath".into()));
        assert_eq!(c.backend, Backend::Evaluator);
        assert_eq!(Backend::Evaluator.as_str(), "evaluator");
    }

    #[test]
    fn a_run_and_the_evaluator_go_together_and_take_no_jvm_settings() {
        // A run on a model checker, and the evaluator with a property.
        assert!(
            reason(&RUN_CHECK.replace("\"evaluator\"", "\"tlc\""))
                .contains("requires backend = \"evaluator\"")
        );
        let prop = RUN_CHECK.replace("run = \"happyPath\"", "invariant = \"Safety\"");
        assert!(reason(&prop).contains("executes a named `run`"));
        // A run together with a property.
        let both = RUN_CHECK.replace("run =", "invariant = \"S\"\nrun =");
        assert!(reason(&both).contains("not both"));
        for (field, needle) in [
            ("max_steps = 3", "max_steps"),
            ("heap_mb = 1024", "heap_mb"),
            ("workers = 2", "workers"),
        ] {
            let body = RUN_CHECK.replace("ci = true", &format!("ci = true\n{field}"));
            assert!(reason(&body).contains(needle), "{field}: {}", reason(&body));
        }
    }

    // `quint test` output captured from Quint v0.32.0.
    const RUN_PASSED_OUT: &str =
        "\n  counter\n    ok passes passed 1 test(s)\n\n  1 passing (68ms)\n";
    const RUN_FAILED_OUT: &str = "\n  counter\n    1) fails failed after 1 test(s)\n\n  1 failed\n\n  1) fails:\n       Error [QNT508]: Expect condition does not hold true\n    Use --seed=0xf4a344e530218208 --match=fails to repeat.\nerror: Tests failed\n";
    const RUN_MISSING_OUT: &str = "\n  counter\n\n";

    #[test]
    fn classify_run_accepts_module_qualified_names_by_last_segment() {
        let pass_q = "\n  t\n    ok table_ok::shared_table::Happy passed 1 test(s)\n";
        let fail_q = "\n  t\n    1) table_ok::shared_table::Happy failed after 1 test(s)\nerror: Tests failed\n";
        // bare form
        assert_eq!(classify_run(true, "    ok Happy passed 1 test(s)\n", "Happy"), Outcome::Holds);
        // qualified form
        assert_eq!(classify_run(true, pass_q, "Happy"), Outcome::Holds);
        // same suffix, different run: no prefix or suffix match
        assert_eq!(classify_run(true, pass_q, "appy"), Outcome::ToolError);
        assert_eq!(classify_run(true, pass_q, "UnHappy"), Outcome::ToolError);
        assert_eq!(classify_run(true, pass_q, "shared_table"), Outcome::ToolError);
        // failing qualified form
        assert_eq!(classify_run(false, fail_q, "Happy"), Outcome::Violation);
        assert_eq!(classify_run(false, fail_q, "appy"), Outcome::ToolError);
    }

    #[test]
    fn classify_run_requires_quints_line_for_that_run() {
        assert_eq!(classify_run(true, RUN_PASSED_OUT, "passes"), Outcome::Holds);
        assert_eq!(classify_run(false, RUN_FAILED_OUT, "fails"), Outcome::Violation);
        // `--match` naming no run exits 0 with no line: never a pass.
        assert_eq!(classify_run(true, RUN_MISSING_OUT, "nosuch"), Outcome::ToolError);
        // Another run's line, or a marker with the wrong exit status, is no result.
        assert_eq!(classify_run(true, RUN_PASSED_OUT, "pass"), Outcome::ToolError);
        assert_eq!(classify_run(false, RUN_PASSED_OUT, "passes"), Outcome::ToolError);
        assert_eq!(classify_run(true, RUN_FAILED_OUT, "fails"), Outcome::ToolError);
        // A non-zero exit that is not a failed run (a parse error) is a tool error.
        assert_eq!(classify_run(false, NAME_ERROR_OUT, "fails"), Outcome::ToolError);
    }

    #[test]
    fn a_run_is_judged_by_quint_test_and_never_retried_as_a_transport_failure() {
        let (t, s) = (SECS(900), BOUNDS);
        let run = |name: &str| Check {
            property: Property::Run(name.into()),
            ..parse(RUN_CHECK).expect("parses").remove(0)
        };
        assert_eq!(
            attempt_verdict(1, &run("passes"), EXIT_0, RUN_PASSED_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::Holds, cause: None }
        );
        assert_eq!(
            attempt_verdict(
                1,
                &run("fails"),
                AttemptEnd::Exited { success: false },
                RUN_FAILED_OUT,
                t,
                s
            ),
            AttemptVerdict::Final { outcome: Outcome::Violation, cause: None }
        );
        // No server, so a silent exit 0 is a tool error, not a dropped call.
        assert!(matches!(
            attempt_verdict(1, &run("nosuch"), EXIT_0, RUN_MISSING_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(_) }
        ));
    }

    fn idx(src: &str) -> spec_index::QntIndex {
        spec_index::index(src).expect("indexes")
    }

    const STATEFUL: &str = "module owner {\n  var n: int\n  action init = n' = 0\n  action step = n' = n + 1\n  run happyPath = init.then(step)\n}\nmodule owner_ok { import owner.* from \"./owner\" }\n";

    #[test]
    fn imports_resolve_relative_to_the_importing_file() {
        assert_eq!(resolve_import("owner.qnt", "./landing"), "landing.qnt");
        assert_eq!(resolve_import("hazard/h.qnt", "../owner"), "owner.qnt");
        assert_eq!(resolve_import("hazard/h.qnt", "./x.qnt"), "hazard/x.qnt");
        assert_eq!(resolve_import("h.qnt", "../outside"), "../outside.qnt");
    }

    #[test]
    fn a_stateful_module_without_a_named_run_is_a_problem() {
        let files = BTreeMap::from([
            ("owner.qnt".to_owned(), idx("module owner { action init = true action step = true }")),
            // A definitions-only module needs no run.
            ("landing.qnt".to_owned(), idx("module landing { pure def f(x: int): int = x }")),
        ]);
        let problems = spec_run_problems("specs/quint/sub", &files, Some(&[]));
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].starts_with("specs/quint/sub/owner.qnt: module `owner` (line 1) declares a `step` relation but no named `run`"),
            "{}",
            problems[0]
        );
    }

    #[test]
    fn every_named_run_must_be_listed_and_every_listed_run_must_exist() {
        let files = BTreeMap::from([
            ("owner.qnt".to_owned(), idx(STATEFUL)),
            ("hazard/h.qnt".to_owned(), idx("module h { import owner.* from \"../owner\" }")),
        ]);
        let run_check = |spec: &str, run: &str| Check {
            spec: PathBuf::from(spec),
            property: Property::Run(run.into()),
            ..parse(RUN_CHECK).expect("parses").remove(0)
        };
        // Unlisted: named file, module, run and line.
        let problems = spec_run_problems("specs/quint/sub", &files, Some(&[]));
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].contains("specs/quint/sub/owner.qnt: run `happyPath` of module `owner` (line 5) is not listed in specs/quint/sub/checks.toml"),
            "{}",
            problems[0]
        );
        // No manifest at all.
        let none = spec_run_problems("specs/quint/sub", &files, None);
        assert!(none[0].contains("the subsystem has no specs/quint/sub/checks.toml"), "{none:#?}");
        // Listed directly, or through a spec that imports the declaring file.
        assert!(
            spec_run_problems("s", &files, Some(&[run_check("owner.qnt", "happyPath")])).is_empty()
        );
        assert!(
            spec_run_problems("s", &files, Some(&[run_check("hazard/h.qnt", "happyPath")]))
                .is_empty()
        );
        // A listed run nothing declares, alongside the run left unlisted.
        let typo = spec_run_problems("s", &files, Some(&[run_check("owner.qnt", "happyPth")]));
        assert_eq!(typo.len(), 2, "{typo:#?}");
        assert!(
            typo.iter().any(|p| p.contains(
                "check `owner-happy-path`: run `happyPth` is declared neither in owner.qnt"
            )),
            "{typo:#?}"
        );
        // An invariant check does not list a run.
        let inv = parse(APALACHE_INV).expect("parses");
        assert_eq!(spec_run_problems("s", &files, Some(&inv)).len(), 1);
    }

    #[test]
    fn parses_apalache_invariant_check() {
        let checks = parse(APALACHE_INV).expect("valid manifest");
        assert_eq!(
            checks,
            vec![Check {
                name: "owner-one-session-per-cid".into(),
                spec: "owner_flows.qnt".into(),
                main: "flows_ok".into(),
                property: Property::Invariant("OneLiveSession".into()),
                backend: Backend::Apalache,
                max_steps: Some(14),
                expect: Expect::Holds,
                ci: true,
                timeout_secs: None,
                heap_mb: None,
                workers: None,
            }]
        );
    }

    #[test]
    fn parses_tlc_temporal_violation_and_defaults_ci_false() {
        let checks = parse(
            r#"
[[check]]
name = "hazard"
spec = "hazard/x.qnt"
main = "m"
temporal = "Live"
backend = "tlc"
expect = "violation"
"#,
        )
        .expect("valid manifest");
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].property, Property::Temporal("Live".into()));
        assert_eq!(checks[0].backend, Backend::Tlc);
        assert_eq!(checks[0].expect, Expect::Violation);
        assert_eq!(checks[0].max_steps, None);
        assert!(!checks[0].ci);
    }

    #[test]
    fn empty_manifest_has_no_checks() {
        assert!(parse("").expect("empty is valid").is_empty());
    }

    #[test]
    fn rejects_both_invariant_and_temporal() {
        let body = APALACHE_INV.replace("expect", "temporal = \"T\"\nexpect");
        assert!(reason(&body).contains("not both"));
    }

    #[test]
    fn rejects_neither_invariant_nor_temporal() {
        let body = APALACHE_INV.replace("invariant = \"OneLiveSession\"\n", "");
        assert!(reason(&body).contains("exactly one"));
    }

    #[test]
    fn rejects_max_steps_on_tlc() {
        let body = APALACHE_INV.replace("\"apalache\"", "\"tlc\"");
        assert!(reason(&body).contains("max_steps"));
    }

    #[test]
    fn rejects_temporal_on_apalache() {
        let body = APALACHE_INV.replace("invariant =", "temporal =");
        assert!(reason(&body).contains("require backend = \"tlc\""));
    }

    #[test]
    fn rejects_duplicate_names() {
        let body = format!("{APALACHE_INV}{APALACHE_INV}");
        assert!(reason(&body).contains("duplicate"));
    }

    #[test]
    fn rejects_spec_escaping_subsystem_dir() {
        assert!(
            reason(&APALACHE_INV.replace("\"owner_flows.qnt\"", "\"../x.qnt\""))
                .contains("relative path")
        );
        assert!(
            reason(&APALACHE_INV.replace("\"owner_flows.qnt\"", "\"/abs/x.qnt\""))
                .contains("relative path")
        );
    }

    #[test]
    fn rejects_name_unsafe_as_directory() {
        assert!(
            reason(&APALACHE_INV.replace("owner-one-session-per-cid", "a/b"))
                .contains("name must be")
        );
        assert!(
            reason(&APALACHE_INV.replace("\"owner-one-session-per-cid\"", "\"\""))
                .contains("name must be")
        );
    }

    #[test]
    fn rejects_unknown_backend_expect_and_field() {
        for body in [
            APALACHE_INV.replace("\"apalache\"", "\"z3\""),
            APALACHE_INV.replace("\"holds\"", "\"fails\""),
            APALACHE_INV.replace("ci = true", "ci = true\ntimeout = 3"),
            APALACHE_INV.replace("ci = true", "ci = true\ntimeout_secs = -3"),
            APALACHE_INV.replace("ci = true", "ci = true\ntimeout_secs = \"30\""),
        ] {
            assert!(matches!(parse(&body), Err(ChecksError::Parse { .. })), "{body}");
        }
    }

    #[test]
    fn rejects_missing_required_field() {
        let body = APALACHE_INV.replace("main = \"flows_ok\"\n", "");
        assert!(matches!(parse(&body), Err(ChecksError::Parse { .. })));
    }

    // Output excerpts captured from Quint v0.32.0 (Apalache 0.56.1 / TLC).
    const OK_OUT: &str = "The outcome is: NoError\n[ok] No violation found (2824ms).\n";
    const VIOLATION_OUT: &str =
        "[violation] Found an issue (626ms).\nerror: found a counterexample\n";
    const NAME_ERROR_OUT: &str =
        "error: [QNT404] Name 'nosuch' not found\nerror: name resolution failed\n";
    const TLC_ERROR_OUT: &str =
        "[failure] TLC encountered an error (193ms).\nerror: TLC error (see output above)\n";
    const PROMPT_OUT: &str = "Consider using --backend tlc, which fully supports temporal properties.\n\
                              Do you want to proceed with Apalache anyway? (y/N) ";

    #[test]
    fn classify_requires_positive_evidence() {
        assert_eq!(classify(true, OK_OUT), Outcome::Holds);
        assert_eq!(classify(false, VIOLATION_OUT), Outcome::Violation);
        // Exit 1 without the counterexample marker is a tool error, not a violation.
        assert_eq!(classify(false, NAME_ERROR_OUT), Outcome::ToolError);
        assert_eq!(classify(false, TLC_ERROR_OUT), Outcome::ToolError);
        assert_eq!(classify(false, ""), Outcome::ToolError);
        // Exit 0 without the [ok] marker (e.g. an unanswered prompt) is a tool error.
        assert_eq!(classify(true, PROMPT_OUT), Outcome::ToolError);
        assert_eq!(classify(true, ""), Outcome::ToolError);
        // Markers are honoured only with the matching exit status.
        assert_eq!(classify(true, VIOLATION_OUT), Outcome::ToolError);
        assert_eq!(classify(false, OK_OUT), Outcome::ToolError);
    }

    #[test]
    fn judge_matches_expectation_and_never_passes_tool_error() {
        assert!(judge(Expect::Holds, Outcome::Holds));
        assert!(judge(Expect::Violation, Outcome::Violation));
        assert!(!judge(Expect::Holds, Outcome::Violation));
        assert!(!judge(Expect::Violation, Outcome::Holds));
        assert!(!judge(Expect::Holds, Outcome::ToolError));
        assert!(!judge(Expect::Violation, Outcome::ToolError));
    }

    #[test]
    fn parses_optional_timeout_secs_and_rejects_zero() {
        let body = APALACHE_INV.replace("ci = true", "ci = true\ntimeout_secs = 1800");
        assert_eq!(parse(&body).expect("valid manifest")[0].timeout_secs, Some(1800));
        assert_eq!(parse(APALACHE_INV).expect("valid manifest")[0].timeout_secs, None);
        let zero = APALACHE_INV.replace("ci = true", "ci = true\ntimeout_secs = 0");
        assert!(reason(&zero).contains("timeout_secs"));
    }

    #[test]
    fn parses_heap_and_workers_and_rejects_invalid_ones() {
        let tlc = APALACHE_INV.replace("\"apalache\"", "\"tlc\"").replace("max_steps = 14\n", "");
        let body = tlc.replace("ci = true", "ci = true\nheap_mb = 6144\nworkers = 4");
        let c = &parse(&body).expect("valid manifest")[0];
        assert_eq!((c.heap_mb, c.workers), (Some(6144), Some(4)));
        let body = APALACHE_INV.replace("ci = true", "ci = true\nheap_mb = 2048");
        assert_eq!(parse(&body).expect("valid manifest")[0].heap_mb, Some(2048));
        assert!(
            reason(&APALACHE_INV.replace("ci = true", "ci = true\nworkers = 2"))
                .contains("`workers` applies to backend = \"tlc\"")
        );
        assert!(reason(&tlc.replace("ci = true", "ci = true\nworkers = 0")).contains("at least 1"));
        assert!(reason(&tlc.replace("ci = true", "ci = true\nheap_mb = 100")).contains("heap_mb"));
        assert!(matches!(
            parse(&tlc.replace("ci = true", "ci = true\nheap_mb = \"4g\"")),
            Err(ChecksError::Parse { .. })
        ));
    }

    #[test]
    fn every_existing_manifest_still_parses() {
        let specs = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(SPECS_DIR);
        let Ok(entries) = fs::read_dir(&specs) else { return };
        for entry in entries {
            let manifest = entry.expect("dir entry").path().join(CHECKS_FILE);
            if manifest.is_file() {
                let body = fs::read_to_string(&manifest).expect("read manifest");
                parse_checks(&manifest, &body).expect("existing manifest parses");
            }
        }
    }

    #[test]
    fn effective_timeout_prefers_cli_then_check_then_default() {
        assert_eq!(effective_timeout(Some(5), Some(60)), Duration::from_secs(5));
        assert_eq!(effective_timeout(None, Some(60)), Duration::from_secs(60));
        assert_eq!(effective_timeout(None, None), Duration::from_secs(DEFAULT_TIMEOUT_SECS));
    }

    const SECS: fn(u64) -> Duration = Duration::from_secs;

    const BOUNDS: StallBounds = StallBounds {
        server: Duration::from_secs(120),
        first_pass: Duration::from_secs(45),
        translation: Duration::from_secs(60),
        completion: Duration::from_secs(60),
    };
    const NO_TRANSLATION: AttemptEnd = AttemptEnd::Stalled(Stall::NoTranslation);

    fn up(server: u64) -> Progress {
        Progress { server_up: Some(SECS(server)), ..Progress::default() }
    }

    fn working(server: u64, pass: u64) -> Progress {
        Progress { first_pass: Some(SECS(pass)), ..up(server) }
    }
    const NOT_UP: AttemptEnd = AttemptEnd::Stalled(Stall::ServerNotUp);
    const NO_PASS: AttemptEnd = AttemptEnd::Stalled(Stall::NoFirstPass);
    const NO_RESULT: AttemptEnd = AttemptEnd::Stalled(Stall::NoClientResult);

    #[test]
    fn deadline_check_orders_timeout_before_startup_hang() {
        let t = SECS(900);
        let none = Progress::default();
        // Server not up yet: the server bound runs from the attempt's start.
        assert_eq!(deadline_check(SECS(10), none, t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(119), none, t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(120), none, t, BOUNDS), Some(NOT_UP));
        // Server up: the first-pass bound runs from the server's start line,
        // and the server bound no longer applies.
        assert_eq!(deadline_check(SECS(150), up(44), t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(50), up(45), t, BOUNDS), Some(NO_PASS));
        // A check Apalache has started is never a start-up hang.
        assert_eq!(deadline_check(SECS(800), working(790, 788), t, BOUNDS), None);
        let pass_only = Progress { first_pass: Some(SECS(700)), ..none };
        assert_eq!(deadline_check(SECS(800), pass_only, t, BOUNDS), None);
        assert_eq!(
            deadline_check(SECS(900), working(890, 888), t, BOUNDS),
            Some(AttemptEnd::TimedOut)
        );
        // A timeout shorter than either bound fires as a timeout.
        assert_eq!(deadline_check(SECS(5), none, SECS(5), BOUNDS), Some(AttemptEnd::TimedOut));
        assert_eq!(deadline_check(SECS(60), up(50), SECS(60), BOUNDS), Some(AttemptEnd::TimedOut));
    }

    #[test]
    fn deadline_check_bounds_a_tlc_check_awaiting_its_translation() {
        let t = SECS(900);
        let awaiting =
            |wait| Progress { awaiting_translation: Some(SECS(wait)), ..working(5, wait) };
        // The healthy gap is seconds; the bound is 60 s from the first pass.
        assert_eq!(deadline_check(SECS(10), awaiting(4), t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(65), awaiting(59), t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(66), awaiting(60), t, BOUNDS), Some(NO_TRANSLATION));
        // Once Quint announced the TLC run, TLC may take its whole budget.
        assert_eq!(deadline_check(SECS(899), working(895, 890), t, BOUNDS), None);
        // The overall timeout still wins.
        assert_eq!(
            deadline_check(SECS(70), awaiting(64), SECS(70), BOUNDS),
            Some(AttemptEnd::TimedOut)
        );
    }
    #[test]
    fn server_started_reads_the_start_line() {
        assert!(server_started("Starting checker server on port 45655...   I@22:21:49.830\n"));
        assert!(!server_started("[TLC] Compiling to TLA+ (via Apalache)...\n"));
    }

    #[test]
    fn timing_separates_own_time_from_retries_and_wall() {
        // The L-1 case: a 120 s start-up hang, then an 18 s check.
        let t = CheckTiming::from_attempts(&[120.1, 18.0], 138.3);
        assert!((t.seconds - 18.0).abs() < 1e-9, "{t:?}");
        assert!((t.retry_seconds - 120.1).abs() < 1e-9, "{t:?}");
        assert!((t.wall_seconds - 138.3).abs() < 1e-9, "{t:?}");
        let one = CheckTiming::from_attempts(&[7.5], 7.6);
        assert_eq!(one, CheckTiming { seconds: 7.5, retry_seconds: 0.0, wall_seconds: 7.6 });
        // No retry renders as 0.0, not -0.0.
        assert!(one.retry_seconds.is_sign_positive(), "{one:?}");
        let none = CheckTiming::from_attempts(&[], 0.0);
        assert_eq!(none, CheckTiming { seconds: 0.0, retry_seconds: 0.0, wall_seconds: 0.0 });
        let three = CheckTiming::from_attempts(&[1.0, 2.0, 4.0], 9.0);
        assert_eq!(three, CheckTiming { seconds: 4.0, retry_seconds: 3.0, wall_seconds: 9.0 });
    }

    #[test]
    fn ci_overrun_applies_to_ci_results_over_two_minutes_only() {
        assert!(!ci_overrun(true, Outcome::Violation, 18.0));
        assert!(!ci_overrun(true, Outcome::Holds, CI_BUDGET_SECS));
        assert!(ci_overrun(true, Outcome::Holds, 120.1));
        assert!(ci_overrun(true, Outcome::Violation, 300.0));
        assert!(!ci_overrun(false, Outcome::Holds, 300.0));
        for o in [Outcome::TimedOut, Outcome::ToolError, Outcome::Interrupted] {
            assert!(!ci_overrun(true, o, 900.0), "{o}");
        }
    }

    #[test]
    fn ci_overrun_hint_names_the_flags_to_change() {
        let mut c = parse(APALACHE_INV).expect("parses").remove(0);
        c.max_steps = Some(14);
        let hint = ci_overrun_hint(&c);
        assert!(hint.contains("`max_steps` (now 14)") && hint.contains("`ci = false`"), "{hint}");
        c.max_steps = None;
        assert!(ci_overrun_hint(&c).contains("Quint's default"));
        c.backend = Backend::Tlc;
        let hint = ci_overrun_hint(&c);
        assert!(hint.contains("`workers`") && hint.contains("`ci = false`"), "{hint}");
    }

    #[test]
    fn started_work_needs_the_first_pass_not_a_listening_server() {
        // Captured from the hung attempt: server up and idle, job never sent.
        let hung = "[TLC] Compiling to TLA+ (via Apalache)...\n\
                    Starting checker server on port 45655...   I@22:21:49.830\n\
                    The Apalache server is running on port 45655. Press Ctrl-C to stop.\n";
        assert!(!started_work(hung));
        assert!(started_work(&format!(
            "{hung}PASS #0: SanyParser                                I@22:10:03.506\n"
        )));
        assert!(!started_work(""));
    }

    #[test]
    fn attempt_verdict_classifies_every_end() {
        let (t, s) = (SECS(900), BOUNDS);
        let (apa, tlc) = (chk(Backend::Apalache), chk(Backend::Tlc));
        assert_eq!(
            attempt_verdict(1, &apa, AttemptEnd::Exited { success: true }, OK_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::Holds, cause: None }
        );
        assert_eq!(
            attempt_verdict(2, &apa, AttemptEnd::Exited { success: false }, VIOLATION_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::Violation, cause: None }
        );
        match attempt_verdict(1, &apa, AttemptEnd::Exited { success: false }, NAME_ERROR_OUT, t, s)
        {
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(_) } => {}
            other => panic!("expected tool error with cause, got {other:?}"),
        }
        // A timeout is its own outcome, even when the log already holds a
        // counterexample marker — never a violation, never retried.
        match attempt_verdict(1, &apa, AttemptEnd::TimedOut, VIOLATION_OUT, t, s) {
            AttemptVerdict::Final { outcome: Outcome::TimedOut, cause: Some(c) } => {
                assert!(c.contains("900s"), "{c}");
            }
            other => panic!("expected timed-out, got {other:?}"),
        }
        match attempt_verdict(1, &apa, NOT_UP, "", t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "start-up");
                assert!(
                    cause.contains("did not start") && cause.contains("attempt 2 of 2"),
                    "{cause}"
                );
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        match attempt_verdict(1, &tlc, NO_PASS, "", t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "first pass");
                assert!(
                    cause.contains("never handed it the job") && cause.contains("45s"),
                    "{cause}"
                );
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        match attempt_verdict(1, &tlc, NO_TRANSLATION, "", t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "translation");
                assert!(cause.contains("TLA+ translation") && cause.contains("60s"), "{cause}");
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        // Captured: Quint exited after the server started, before any pass.
        let reflection = "Starting checker server on port 36103...   I@22:42:50.782\n\
                          The Apalache server is running on port 36103. Press Ctrl-C to stop.\n\
                          error: Error querying reflection endpoint: Error: 4 DEADLINE_EXCEEDED\n";
        let failed = AttemptEnd::Exited { success: false };
        match attempt_verdict(1, &apa, failed, reflection, t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "first pass");
                assert!(cause.contains("exited non-zero before the first pass"), "{cause}");
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        // A failure after the first pass, or one that never started the
        // server (a spec error), is final on the first attempt.
        let crashed = format!("{reflection}PASS #0: SanyParser\nerror: boom\n");
        assert!(matches!(
            attempt_verdict(1, &apa, failed, &crashed, t, s),
            AttemptVerdict::Final { outcome: Outcome::ToolError, .. }
        ));
        assert!(matches!(
            attempt_verdict(1, &apa, failed, NAME_ERROR_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::ToolError, .. }
        ));
        // A counterexample is never retried, whatever precedes it.
        assert!(matches!(
            attempt_verdict(1, &apa, failed, &format!("{reflection}{VIOLATION_OUT}"), t, s),
            AttemptVerdict::Final { outcome: Outcome::Violation, .. }
        ));
    }

    #[test]
    fn client_failures_are_retried_until_the_attempt_budget_then_named() {
        let (t, s) = (SECS(900), BOUNDS);
        for attempt in 1..MAX_ATTEMPTS {
            assert!(
                matches!(
                    attempt_verdict(attempt, &chk(Backend::Tlc), NO_PASS, "", t, s),
                    AttemptVerdict::Retry { .. }
                ),
                "attempt {attempt} of {MAX_ATTEMPTS} must be retried"
            );
        }
        match attempt_verdict(MAX_ATTEMPTS, &chk(Backend::Tlc), NO_PASS, "", t, s) {
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(c) } => {
                assert!(
                    c.contains("Quint client failed (first pass) on 2 attempts")
                        && c.contains("never handed it the job"),
                    "{c}"
                );
            }
            other => panic!("expected tool error, got {other:?}"),
        }
        // The budget holds for an exit-classified failure too.
        let silent = format!("{SERVER_UP_LOG}PASS #0: SanyParser   I@23:46:14.993\n");
        match attempt_verdict(MAX_ATTEMPTS, &chk(Backend::Tlc), EXIT_0, &silent, t, s) {
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(c) } => {
                assert!(c.contains("(translation) on 2 attempts"), "{c}");
            }
            other => panic!("expected tool error, got {other:?}"),
        }
    }

    /// The server lines of an attempt log up to the server's start (Quint
    /// v0.32.0 / Apalache 0.56.1).
    const SERVER_UP_LOG: &str = "\
[TLC] Compiling to TLA+ (via Apalache)...
# APALACHE version: 0.56.1 | build: 70cdaf4                       I@23:46:12.732
Starting checker server on port 45061...                          I@23:46:12.739
The Apalache server is running on port 45061. Press Ctrl-C to stop.
";
    const EXIT_0: AttemptEnd = AttemptEnd::Exited { success: true };

    #[test]
    fn a_silent_exit_0_mid_call_is_a_client_failure_and_nothing_else_is() {
        let (t, s) = (SECS(900), BOUNDS);
        // Captured: `owner-flows-half-close-completes` in run
        // `guest-flow-owner/141172-1791580741.146` — Quint exited 0 after 6.6 s
        // with the log ending at the first pass of the TLA+ translation: no
        // TLC run, no verdict.
        let tlc_silent = format!("{SERVER_UP_LOG}PASS #0: SanyParser   I@23:46:14.993\n");
        match attempt_verdict(1, &chk(Backend::Tlc), EXIT_0, &tlc_silent, t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "translation");
                assert!(
                    cause.contains("exited 0 without its verdict")
                        && cause.contains("attempt 2 of 2"),
                    "{cause}"
                );
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        assert_eq!(
            client_transport_failure(Backend::Tlc, true, &tlc_silent).map(|(stage, _)| stage),
            Some("translation")
        );
        // Apalache: a silent exit while the server checks, or after it finished.
        let apa_working =
            format!("{SERVER_UP_LOG}PASS #0: SanyParser\nPASS #1: TypeCheckerSnowcat\n");
        assert_eq!(
            client_transport_failure(Backend::Apalache, true, &apa_working).map(|(st, _)| st),
            Some("during check")
        );
        assert_eq!(
            client_transport_failure(Backend::Apalache, true, COMPLETION_STALL_LOG)
                .map(|(st, _)| st),
            Some("after completion")
        );
        // Not client failures: TLC ran (no gRPC call in flight any more) and
        // Quint still exited 0 without a verdict …
        let tlc_ran = format!("{tlc_silent}[TLC] Running TLC model checker...\n");
        assert_eq!(client_transport_failure(Backend::Tlc, true, &tlc_ran), None);
        assert!(matches!(
            attempt_verdict(1, &chk(Backend::Tlc), EXIT_0, &tlc_ran, t, s),
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(_) }
        ));
        // … the unanswered Apalache-temporal prompt, which exits 0 before any
        // server is started …
        assert_eq!(client_transport_failure(Backend::Apalache, true, PROMPT_OUT), None);
        assert!(matches!(
            attempt_verdict(1, &chk(Backend::Apalache), EXIT_0, PROMPT_OUT, t, s),
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(_) }
        ));
        // … and a non-zero exit after the first pass: Quint's own error report.
        assert_eq!(client_transport_failure(Backend::Tlc, false, &tlc_silent), None);
        assert_eq!(client_transport_failure(Backend::Apalache, true, ""), None);
    }

    #[test]
    fn log_scan_sees_the_tlc_run_line_and_ends_the_handoff() {
        let mut scan = LogScan::default();
        scan.feed(SERVER_UP_LOG.as_bytes());
        scan.feed(b"PASS #0: SanyParser   I@23:38:48.203\n[TLC] Running TLC mod");
        assert!(scan.started() && !scan.translated(), "a partial line must not count: {scan:?}");
        assert!(!scan.handoff_done(Backend::Tlc));
        scan.feed(b"el checker...\n\nTLC2 Version 2.19 of 08 August 2024\n");
        assert!(scan.translated() && scan.handoff_done(Backend::Tlc), "{scan:?}");
        // The TLC-run line does not end an Apalache check's handoff.
        assert!(!scan.handoff_done(Backend::Apalache));
        assert!(tlc_started("[TLC] Running TLC model checker...\n"));
        assert!(!tlc_started("[TLC] Compiling to TLA+ (via Apalache)...\n"));
    }
    /// Lines of the attempt log of `owner-flows-safety-apalache-deep` in run
    /// `guest-flow-owner/754432-1791487082.104`: the server finished at
    /// ~585 s (`The outcome is: NoError`), Quint never printed its verdict,
    /// and the attempt sat idle until its 1800 s timeout. The log ends here.
    const COMPLETION_STALL_LOG: &str = "\
Output directory: /w/target/quint/guest-flow-owner/754432-1791487082.104/owner-flows-safety-apalache-deep/_apalache-out/server/2026-10-08T21-18-04_15848072029784814273
# APALACHE version: 0.56.1 | build: 70cdaf4                       I@21:18:04.059
Starting checker server on port 35017...                          I@21:18:04.067
The Apalache server is running on port 35017. Press Ctrl-C to stop.
PASS #0: SanyParser                                               I@21:18:06.719
PASS #1: TypeCheckerSnowcat                                       I@21:18:07.396
State 14: state invariant 2 holds.                                I@21:27:44.635
State 14: state invariant 6 holds.                                I@21:27:49.454
Step 14: picking a transition out of 30 transition(s)             I@21:27:49.460
The outcome is: NoError                                           I@21:27:49.547
";

    #[test]
    fn log_scan_sees_the_server_finish_in_the_captured_stalled_log() {
        // Fed in uneven chunks, splitting lines (and the outcome line itself)
        // across reads, as the poll loop does.
        let bytes = COMPLETION_STALL_LOG.as_bytes();
        let outcome_at = COMPLETION_STALL_LOG.find("The outcome is").expect("fixture has it");
        let mut scan = LogScan::default();
        let mut at = 0;
        for chunk in bytes[..outcome_at + 7].chunks(37) {
            scan.feed(chunk);
            at += chunk.len();
        }
        assert!(scan.server_up() && scan.started(), "{scan:?}");
        assert!(!scan.finished(), "a partial outcome line must not count: {scan:?}");
        scan.feed(&bytes[at..]);
        assert!(scan.finished(), "{scan:?}");
        assert_eq!(scan.fed(), bytes.len() as u64);

        // Before the outcome line nothing has finished.
        let mut early = LogScan::default();
        early.feed(&bytes[..outcome_at]);
        assert!(early.started() && !early.finished(), "{early:?}");
        // A TLC log (no Apalache outcome line) never finishes the scan.
        let mut tlc = LogScan::default();
        tlc.feed(b"[TLC] Compiling to TLA+ (via Apalache)...\nModel checking completed.\n");
        assert!(!tlc.finished(), "{tlc:?}");
        // A line merely mentioning the outcome is not the server's line.
        let mut quoted = LogScan::default();
        quoted.feed(b"note: The outcome is: NoError\n");
        assert!(!quoted.finished(), "{quoted:?}");
    }

    #[test]
    fn deadline_check_bounds_the_wait_for_quint_after_the_server_finished() {
        let t = SECS(1800);
        let done = |server, d| Progress { server_done: Some(SECS(d)), ..working(server, server) };
        // The captured case: started, server up for ~583 s, finished.
        assert_eq!(deadline_check(SECS(586), done(583, 0), t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(645), done(642, 59), t, BOUNDS), None);
        assert_eq!(deadline_check(SECS(646), done(643, 60), t, BOUNDS), Some(NO_RESULT));
        // The overall timeout still wins.
        assert_eq!(
            deadline_check(SECS(1800), done(1797, 30), t, BOUNDS),
            Some(AttemptEnd::TimedOut)
        );
    }
    #[test]
    fn completion_stall_is_retried_and_never_read_as_a_verdict() {
        let (t, s) = (SECS(1800), BOUNDS);
        let apa = chk(Backend::Apalache);
        // A stall: retry on a fresh port, naming the stage — not `holds`,
        // although the server log says `NoError`.
        match attempt_verdict(1, &apa, NO_RESULT, COMPLETION_STALL_LOG, t, s) {
            AttemptVerdict::Retry { stage, cause } => {
                assert_eq!(stage, "after completion");
                assert!(
                    cause.contains("Quint client did not return after the server finished")
                        && cause.contains("60s"),
                    "{cause}"
                );
            }
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
        // The last attempt's stall: a tool error naming the cause.
        match attempt_verdict(MAX_ATTEMPTS, &apa, NO_RESULT, COMPLETION_STALL_LOG, t, s) {
            AttemptVerdict::Final { outcome: Outcome::ToolError, cause: Some(c) } => {
                assert!(
                    c.contains("Quint client failed (after completion) on 2 attempts")
                        && c.contains("Quint client did not return after the server finished"),
                    "{c}"
                );
            }
            other => panic!("expected tool error, got {other:?}"),
        }
        // When Quint does print its verdict, that verdict is the result.
        let healthy = format!(
            "{COMPLETION_STALL_LOG}[ok] No violation found (585753ms).\nYou may increase --max-steps.\n"
        );
        assert_eq!(
            attempt_verdict(1, &apa, EXIT_0, &healthy, t, s),
            AttemptVerdict::Final { outcome: Outcome::Holds, cause: None }
        );
        // Quint exiting 0 without a verdict after the server finished is the
        // client dropping the call — retried, never `holds` from the server's line.
        match attempt_verdict(1, &apa, EXIT_0, COMPLETION_STALL_LOG, t, s) {
            AttemptVerdict::Retry { stage, .. } => assert_eq!(stage, "after completion"),
            other @ AttemptVerdict::Final { .. } => panic!("expected retry, got {other:?}"),
        }
    }
    #[test]
    fn stall_stages_are_named() {
        assert_eq!(Stall::ServerNotUp.stage(), "start-up");
        assert_eq!(Stall::NoFirstPass.stage(), "first pass");
        assert_eq!(Stall::NoTranslation.stage(), "translation");
        assert_eq!(Stall::NoClientResult.stage(), "after completion");
    }
    #[test]
    fn judge_never_passes_timeout_or_interrupt() {
        for expect in [Expect::Holds, Expect::Violation] {
            assert!(!judge(expect, Outcome::TimedOut));
            assert!(!judge(expect, Outcome::Interrupted));
        }
    }

    #[test]
    fn estimate_spreads_known_work_and_counts_unknown() {
        assert_eq!(estimate_secs(&[Some(60.0), Some(60.0), None], 2), (60.0, 1));
        assert_eq!(estimate_secs(&[Some(10.0), Some(10.0), Some(10.0), Some(10.0)], 2), (20.0, 0));
        // The longest check bounds the estimate from below.
        assert_eq!(estimate_secs(&[Some(300.0), Some(10.0)], 4), (300.0, 0));
        assert_eq!(estimate_secs(&[None, None], 3), (0.0, 2));
    }

    #[test]
    fn parse_stat_state_handles_spaces_and_parens_in_comm() {
        assert_eq!(parse_stat_state("1234 (java) S 1 1200 1200 0 -1"), Some('S'));
        assert_eq!(parse_stat_state("77 (a b) c)) Z 5 66 66 0"), Some('Z'));
        assert_eq!(parse_stat_state("garbage"), None);
    }

    #[test]
    fn outcome_labels_are_distinct() {
        let all = [
            Outcome::Holds,
            Outcome::Violation,
            Outcome::ToolError,
            Outcome::TimedOut,
            Outcome::Interrupted,
        ];
        let labels: BTreeSet<&str> = all.iter().map(|o| o.as_str()).collect();
        assert_eq!(labels.len(), all.len());
        assert_eq!(serde_json::to_string(&Outcome::TimedOut).expect("json"), "\"timed-out\"");
    }

    #[test]
    fn collect_qnt_skips_hidden_and_underscore_dirs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        for p in ["a.qnt", "sub/b.qnt", "sub/notes.md", ".tools/c.qnt", "_apalache-out/d.qnt"] {
            let path = tmp.path().join(p);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(&path, "").expect("write");
        }
        let mut found = Vec::new();
        collect_qnt(tmp.path(), &mut found).expect("walk");
        let rel: Vec<_> = found
            .iter()
            .map(|p| p.strip_prefix(tmp.path()).expect("prefix").to_path_buf())
            .collect();
        assert_eq!(rel, vec![PathBuf::from("a.qnt"), PathBuf::from("sub/b.qnt")]);
    }
}
