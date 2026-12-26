//! Quint trace validation, owned by the `dst` binary only (ADR-0401, ADR-0402).
//!
//! The library names no Quint action and no spec path: the effect-to-action mapping, the module
//! renderer, the verdict parser and the `quint` spawn live here. This is the one place a process
//! named `quint` is started; no `#[test]` and no library module reaches it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use overdrive_sim::SpecTrace;

pub mod mapping;
pub mod render;
pub mod verdict;

use mapping::{MappedStep, MappedTrace, MappingErrorKind};
use render::{MAX_RUNS_PER_CHUNK, RenderedChunk, Spec};
use verdict::{Verdict, map_verdicts, probe_outcome};

impl Spec {
    /// The directory name under `quint/` that holds this spec's generated modules.
    const fn label(self) -> &'static str {
        match self {
            Self::NodeVolume => "volume",
            Self::GatewayApplication => "gateway",
        }
    }

    /// The spec file, referenced in place from the repository root.
    fn file(self) -> PathBuf {
        let relative = match self {
            Self::NodeVolume => "specs/quint/node-local-volume/node_volume.qnt",
            Self::GatewayApplication => {
                "specs/quint/public-ingress-gateway/gateway_application.qnt"
            }
        };
        repository_root().join(relative)
    }

    /// The spec a trace is validated against.
    pub const fn of(trace: &SpecTrace) -> Self {
        match trace {
            SpecTrace::NodeVolume(_) => Self::NodeVolume,
            SpecTrace::GatewayApplication(_) => Self::GatewayApplication,
        }
    }

    /// The trace mapped to the spec's actions.
    fn map(trace: &SpecTrace) -> Result<MappedTrace, mapping::MappingError> {
        match trace {
            SpecTrace::NodeVolume(steps) => mapping::map_volume(steps),
            SpecTrace::GatewayApplication(steps) => mapping::map_gateway(steps),
        }
    }
}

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
    /// Quint rejected the trace, or the trace holds an effect with no enabled spec action.
    Rejected {
        /// The spec the trace was validated against.
        spec: Spec,
        /// The run name in the generated module, or `mapping` when no module was written.
        run: String,
        /// Quint's text, or the mapping error.
        detail: String,
        /// The retained module and Quint's output, when they were kept.
        kept: Option<(PathBuf, PathBuf)>,
    },
    /// The derivation could not classify the trace, or it is outside the spec instance: it is
    /// counted as not validated and is never a rejection.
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
    /// Probe `quint` for every spec in `specs`: `quint --version` is at least the pinned minimum,
    /// one generated chunk holding an accept canary and a reject canary yields exactly those
    /// verdicts. `Err` is the reason printed after `dst: REFUSED quint:`.
    pub fn probe(specs: &[Spec], artifacts: &Path) -> Result<Self, String> {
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
        for spec in specs {
            let judged = quint.run_chunk_text(*spec, &canaries(*spec), false)?;
            let (accepted, rejected) = match judged.verdicts.as_slice() {
                [(_, accepted), (_, rejected)] => (accepted, rejected),
                other => return Err(format!("the canary chunk gave {} verdicts", other.len())),
            };
            probe_outcome(&version_output, accepted, rejected)
                .map_err(|reason| format!("{reason} (spec {})", spec.label()))?;
        }
        Ok(quint)
    }

    /// The `quint --version` text.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Validate `traces`, one verdict per trace in order. A trace is mapped, rendered into chunks
    /// of at most ten runs per spec, and run through `quint test`. A rejected chunk's module and
    /// output are kept under `failures/` when `retain` is set; every other chunk file is deleted.
    pub fn validate(&self, traces: &[SpecTrace], retain: bool) -> Vec<Validation> {
        let mut results: Vec<Option<Validation>> = vec![None; traces.len()];
        let mut mapped: Vec<(Spec, usize, MappedTrace)> = Vec::with_capacity(traces.len());
        for (index, trace) in traces.iter().enumerate() {
            let spec = Spec::of(trace);
            match Spec::map(trace) {
                Ok(trace) => mapped.push((spec, index, trace)),
                Err(error) => results[index] = Some(validation_of_mapping_error(spec, &error)),
            }
        }
        for spec in [Spec::NodeVolume, Spec::GatewayApplication] {
            let of_spec: Vec<&(Spec, usize, MappedTrace)> =
                mapped.iter().filter(|(candidate, ..)| *candidate == spec).collect();
            for chunk in of_spec.chunks(MAX_RUNS_PER_CHUNK) {
                let runs: Vec<MappedTrace> =
                    chunk.iter().map(|(_, _, trace)| trace.clone()).collect();
                for ((_, index, _), validation) in
                    chunk.iter().zip(self.run_chunk(spec, &runs, retain))
                {
                    results[*index] = Some(validation);
                }
            }
        }
        results
            .into_iter()
            .map(|result| result.unwrap_or_else(|| unreachable!("every trace got a verdict")))
            .collect()
    }

    /// Render, run and judge one chunk: one `Validation` per run.
    fn run_chunk(&self, spec: Spec, runs: &[MappedTrace], retain: bool) -> Vec<Validation> {
        match self.run_chunk_text(spec, runs, retain) {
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
            Err(detail) => vec![Validation::ToolError(detail); runs.len()],
        }
    }

    /// The verdicts of one chunk, and the files a rejected chunk keeps.
    fn run_chunk_text(
        &self,
        spec: Spec,
        runs: &[MappedTrace],
        retain: bool,
    ) -> Result<Judged, String> {
        let serial = self.chunks.fetch_add(1, Ordering::SeqCst) + 1;
        let directory = self.artifacts.join("quint").join(spec.label());
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("create_dir_all({}): {error}", directory.display()))?;
        let chunk: RenderedChunk = render::render_chunk(spec, &directory, &spec.file(), runs);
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
                .then(|| self.retain(spec, serial, &module, &run.output))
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
        spec: Spec,
        serial: usize,
        module: &Path,
        output: &str,
    ) -> Option<(PathBuf, PathBuf)> {
        let failures = self.artifacts.join("failures");
        let stem = format!("quint-{}-chunk-{serial}", spec.label());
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

/// `quint test` over the runs of `module` in `file`, the output of both streams merged.
fn spawn_test(file: &Path, module: &str) -> Result<QuintRun, String> {
    let output = Command::new("quint")
        .args(["test", "--main", module, "--match", "^trace_"])
        .arg(file)
        .output()
        .map_err(|error| format!("cannot run `quint test`: {error}"))?;
    let mut merged = String::from_utf8_lossy(&output.stdout).into_owned();
    merged.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(QuintRun { status: output.status.code().unwrap_or(-1), output: merged })
}

fn validation_of_mapping_error(spec: Spec, error: &mapping::MappingError) -> Validation {
    match error.kind {
        MappingErrorKind::Unmapped => Validation::Rejected {
            spec,
            run: "mapping".to_owned(),
            detail: error.to_string(),
            kept: None,
        },
        MappingErrorKind::NotValidated(_) => Validation::NotValidated(error.to_string()),
    }
}

/// The accept canary and the reject canary of a spec: the same run over a prefix the spec
/// accepts, the second with one projected value flipped.
fn canaries(spec: Spec) -> [MappedTrace; 2] {
    let (prelude, accept, reject) = match spec {
        Spec::NodeVolume => (
            // A declared volume is not created yet: not active, no claim.
            "init.then(Declare)",
            "st.active == false and (st.claim != 0) == false and Safety",
            "st.active == true and (st.claim != 0) == false and Safety",
        ),
        Spec::GatewayApplication => (
            "init",
            "st.current.map(o => o.gid) == Set() and st.draining.map(o => o.gid) == Set() and Safety",
            "st.current.map(o => o.gid) == Set(1) and st.draining.map(o => o.gid) == Set() and Safety",
        ),
    };
    let canary = |expect: &str| MappedTrace {
        prelude,
        steps: vec![MappedStep { actions: Vec::new(), expect: expect.to_owned() }],
        launches: 0,
        faults: 0,
    };
    [canary(accept), canary(reject)]
}
