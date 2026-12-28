//! Quint trace validation, owned by the `dst` binary only (ADR-0401, ADR-0402, ADR-0422).
//!
//! The library derives the runs of a spec-bound scenario and names no Quint text: the generic
//! chunk renderer, the verdict parser and the `quint` spawn live here. This is the one place a
//! process named `quint` is started; no `#[test]` and no library module reaches it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::corpus::panic_detail;

use overdrive_sim::spec::{SpecBinding, SpecRun};

pub mod render;
pub mod verdict;

use render::{RUN_MATCH, RenderedChunk, render_canary_chunk, render_spec_chunk};
use verdict::{Verdict, map_verdicts, probe_outcome};

/// The checkout the binary was built from: the specs are referenced in place under it.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap_or_else(|| unreachable!("the crate sits two levels under the repository root"))
        .to_path_buf()
}

/// What validation concluded about one trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validation {
    /// Every action was enabled, every projected state equal and `Safety` held.
    Validated,
    /// Quint rejected the trace.
    Rejected {
        /// The spec module the trace was validated against.
        spec: &'static str,
        /// The run name in the generated module.
        run: String,
        /// Quint's text.
        detail: String,
        /// The retained module and Quint's output, when they were kept.
        kept: Option<(PathBuf, PathBuf)>,
    },
    /// The library did not validate the trace, or it is outside the spec instance: it is counted
    /// as not validated and is never a rejection.
    NotValidated(String),
    /// The tool failed: no verdict on this trace.
    ToolError(String),
}

/// A `quint` that passed the startup probe.
pub struct Quint {
    version: String,
    /// `$CARGO_TARGET_DIR/dst`, absolute.
    artifacts: PathBuf,
    /// Counter that gives every generated module a file of its own.
    chunks: AtomicUsize,
}

/// `quint test` ran over one module: its exit status and the merged output.
struct QuintRun {
    status: i32,
    output: String,
}

impl Quint {
    /// Probe `quint` for every spec binding the invocation involves: `quint --version` is at
    /// least the pinned minimum, and one generated chunk holding an accept canary and a reject
    /// canary yields exactly those verdicts. `Err` is the reason printed after
    /// `dst: REFUSED quint:`.
    pub fn probe(bindings: &[&'static SpecBinding], artifacts: &Path) -> Result<Self, String> {
        let artifacts = std::path::absolute(artifacts)
            .map_err(|error| format!("cannot resolve {}: {error}", artifacts.display()))?;
        let version_run = Command::new("quint")
            .arg("--version")
            .output()
            .map_err(|error| format!("cannot run `quint --version`: {error}"))?;
        let version_output = String::from_utf8_lossy(&version_run.stdout).into_owned();
        let quint = Self {
            version: version_output.split_whitespace().next().unwrap_or_default().to_owned(),
            artifacts,
            chunks: AtomicUsize::new(0),
        };
        for binding in bindings {
            let spec_file = repository_root().join(binding.file);
            let judged = quint.run_chunk(binding.trace, false, |directory| {
                render_canary_chunk(binding, directory, &spec_file)
            })?;
            probe_canaries(&version_output, &judged, binding.owner)?;
        }
        Ok(quint)
    }

    /// The `quint --version` text.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Validate one chunk in one process: at most `MAX_RUNS_PER_CHUNK` runs of one binding. A
    /// panic or a tool error is returned as `ToolError` for every run of the chunk.
    pub fn validate_chunk(&self, runs: &[&SpecRun], retain: bool) -> Vec<Validation> {
        let Some(first) = runs.first() else { return Vec::new() };
        let binding = first.binding();
        let spec_file = repository_root().join(binding.file);
        let steps: Vec<&[overdrive_sim::spec::DerivedStep]> =
            runs.iter().map(|run| run.steps()).collect();
        // A panicking worker is the chunk's tool error, never a lost verdict.
        let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_chunk(binding.trace, retain, |directory| {
                render_spec_chunk(binding, directory, &spec_file, &steps)
            })
        }))
        .unwrap_or_else(|payload| {
            Err(format!("quint chunk worker panicked: {}", panic_detail(payload.as_ref())))
        });
        validations_of(judged, binding.owner, runs.len())
    }

    /// Render (into `label`'s directory), run and judge one chunk.
    fn run_chunk(
        &self,
        label: &str,
        retain: bool,
        render: impl FnOnce(&Path) -> RenderedChunk,
    ) -> Result<Judged, String> {
        let serial = self.chunks.fetch_add(1, Ordering::SeqCst) + 1;
        let directory = self.artifacts.join("quint").join(label);
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("create_dir_all({}): {error}", directory.display()))?;
        let chunk: RenderedChunk = render(&directory);
        let module = directory.join(format!("chunk-{serial}.qnt"));
        std::fs::write(&module, &chunk.source)
            .map_err(|error| format!("write {}: {error}", module.display()))?;
        let spawned = spawn_test(&module, &chunk.module);
        let judged = spawned.as_ref().map_err(Clone::clone).map(|run| {
            let names: Vec<&str> = chunk.run_names.iter().map(String::as_str).collect();
            let verdicts = map_verdicts(run.status, &run.output, &names);
            let rejected =
                verdicts.iter().any(|(_, verdict)| matches!(verdict, Verdict::Rejected { .. }));
            let kept = (rejected && retain)
                .then(|| self.retain(label, serial, &module, &run.output))
                .flatten();
            Judged { verdicts, kept }
        });
        // A leftover module is removed whatever happened; a failure to remove it is not the
        // trace's.
        let _ = std::fs::remove_file(&module);
        judged
    }

    /// Keep a rejected chunk's module and Quint's output beside the failure files.
    fn retain(
        &self,
        label: &str,
        serial: usize,
        module: &Path,
        output: &str,
    ) -> Option<(PathBuf, PathBuf)> {
        let failures = self.artifacts.join("failures");
        let stem = format!("quint-{label}-chunk-{serial}");
        let (kept_module, kept_output) =
            (failures.join(format!("{stem}.qnt")), failures.join(format!("{stem}.out")));
        let kept = std::fs::create_dir_all(&failures)
            .and_then(|()| std::fs::copy(module, &kept_module))
            .and_then(|_| std::fs::write(&kept_output, output));
        match kept {
            Ok(()) => Some((kept_module, kept_output)),
            Err(error) => {
                eprintln!("dst: cannot keep the rejected quint chunk {stem}: {error}");
                None
            }
        }
    }
}

/// One chunk's verdicts, and the files kept when a run of it was rejected.
struct Judged {
    verdicts: Vec<(String, Verdict)>,
    kept: Option<(PathBuf, PathBuf)>,
}

/// One `Validation` per run of a judged chunk of `runs` runs.
fn validations_of(
    judged: Result<Judged, String>,
    spec: &'static str,
    runs: usize,
) -> Vec<Validation> {
    match judged {
        Ok(judged) => judged
            .verdicts
            .into_iter()
            .map(|(run, verdict)| match verdict {
                Verdict::Pass => Validation::Validated,
                Verdict::Rejected { detail } => {
                    Validation::Rejected { spec, run, detail, kept: judged.kept.clone() }
                }
                Verdict::ToolError { detail } => Validation::ToolError(detail),
            })
            .collect(),
        Err(detail) => vec![Validation::ToolError(detail); runs],
    }
}

/// The startup probe's decision over one canary chunk: the accept canary passed and the reject
/// canary was rejected as an assertion failure. `spec` names the spec in the refusal.
fn probe_canaries(version_output: &str, judged: &Judged, spec: &str) -> Result<(), String> {
    let (accepted, rejected) = match judged.verdicts.as_slice() {
        [(_, accepted), (_, rejected)] => (accepted, rejected),
        other => return Err(format!("the canary chunk gave {} verdicts", other.len())),
    };
    probe_outcome(version_output, accepted, rejected)
        .map_err(|reason| format!("{reason} (spec {spec})"))
}

/// `quint test` over the runs of `module` in `file`, the output of both streams merged.
fn spawn_test(file: &Path, module: &str) -> Result<QuintRun, String> {
    let output = Command::new("quint")
        .args(["test", "--main", module, "--match", RUN_MATCH])
        .arg(file)
        .output()
        .map_err(|error| format!("cannot run `quint test`: {error}"))?;
    let mut merged = String::from_utf8_lossy(&output.stdout).into_owned();
    merged.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(QuintRun { status: output.status.code().unwrap_or(-1), output: merged })
}
