//! Quint trace validation, owned by the `dst` binary only (ADR-0401, ADR-0402, ADR-0422).
//!
//! The library derives the runs of a spec-bound scenario and names no Quint text: the generic
//! chunk renderer, the verdict parser and the `quint` spawn live here. This is the one place a
//! process named `quint` is started; no `#[test]` and no library module reaches it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use overdrive_sim::SpecTrace;
use overdrive_sim::spec::{SpecBinding, SpecRun};

pub mod mapping;
pub mod render;
pub mod verdict;

use mapping::{MappedStep, MappedTrace};
use render::{
    MAX_RUNS_PER_CHUNK, RUN_MATCH, RenderedChunk, Spec, render_canary_chunk, render_spec_chunk,
};
use verdict::{Verdict, map_verdicts, probe_outcome};

impl Spec {
    /// The directory name under `quint/` that holds this spec's generated modules.
    const fn label(self) -> &'static str {
        match self {
            Self::GatewayApplication => "gateway",
        }
    }

    /// The name a rejection reports for this spec.
    const fn owner(self) -> &'static str {
        match self {
            Self::GatewayApplication => "gateway_application",
        }
    }

    /// The spec file, referenced in place from the repository root.
    fn file(self) -> PathBuf {
        let relative = match self {
            Self::GatewayApplication => {
                "specs/quint/public-ingress-gateway/gateway_application.qnt"
            }
        };
        repository_root().join(relative)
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

/// A trace the library derived (or mapped) and the chunk of its spec that holds its run.
enum Pending<'trace> {
    /// A run derived in the library from a spec binding.
    Derived(&'trace SpecRun),
    /// A gateway trace mapped in the binary.
    Mapped(Spec, MappedTrace),
}

impl Quint {
    /// Probe `quint` for every spec binding and mapped spec the invocation involves:
    /// `quint --version` is at least the pinned minimum, and one generated chunk holding an accept
    /// canary and a reject canary yields exactly those verdicts. `Err` is the reason printed after
    /// `dst: REFUSED quint:`.
    pub fn probe(
        specs: &[Spec],
        bindings: &[&'static SpecBinding],
        artifacts: &Path,
    ) -> Result<Self, String> {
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
        for spec in specs {
            let judged = quint.run_chunk(spec.label(), false, |directory| {
                render::render_chunk(*spec, directory, &spec.file(), &canaries())
            })?;
            probe_canaries(&version_output, &judged, spec.owner())?;
        }
        Ok(quint)
    }

    /// The `quint --version` text.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Validate `traces`, one verdict per trace in order. A derived run is rendered by the generic
    /// renderer, a gateway trace is mapped first; runs go through `quint test` in chunks of at
    /// most ten per spec. A trace the library did not validate is answered without rendering or
    /// spawning anything. A rejected chunk's module and output are kept under `failures/` when
    /// `retain` is set; every other chunk file is deleted.
    pub fn validate(&self, traces: &[SpecTrace], retain: bool) -> Vec<Validation> {
        let mut results: Vec<Option<Validation>> = vec![None; traces.len()];
        let mut pending: Vec<(usize, Pending<'_>)> = Vec::with_capacity(traces.len());
        for (index, trace) in traces.iter().enumerate() {
            match trace {
                SpecTrace::NodeVolume(Ok(run)) => pending.push((index, Pending::Derived(run))),
                SpecTrace::NodeVolume(Err(reason)) => {
                    results[index] = Some(Validation::NotValidated(reason.to_string()));
                }
                SpecTrace::GatewayApplication(steps) => match mapping::map_gateway(steps) {
                    Ok(mapped) => {
                        pending.push((index, Pending::Mapped(Spec::GatewayApplication, mapped)));
                    }
                    Err(error) => {
                        results[index] = Some(Validation::NotValidated(error.to_string()));
                    }
                },
            }
        }
        self.validate_derived(&pending, retain, &mut results);
        self.validate_mapped(&pending, retain, &mut results);
        results
            .into_iter()
            .map(|result| result.unwrap_or_else(|| unreachable!("every trace got a verdict")))
            .collect()
    }

    /// The derived runs, chunked per binding.
    fn validate_derived(
        &self,
        pending: &[(usize, Pending<'_>)],
        retain: bool,
        results: &mut [Option<Validation>],
    ) {
        let runs: Vec<(usize, &SpecRun)> = pending
            .iter()
            .filter_map(|(index, entry)| match entry {
                Pending::Derived(run) => Some((*index, *run)),
                Pending::Mapped(..) => None,
            })
            .collect();
        let mut bindings: Vec<&'static SpecBinding> = Vec::new();
        for (_, run) in &runs {
            if !bindings.contains(&run.binding()) {
                bindings.push(run.binding());
            }
        }
        for binding in bindings {
            let of_binding: Vec<&(usize, &SpecRun)> =
                runs.iter().filter(|(_, run)| run.binding() == binding).collect();
            let spec_file = repository_root().join(binding.file);
            for chunk in of_binding.chunks(MAX_RUNS_PER_CHUNK) {
                let steps: Vec<&[overdrive_sim::spec::DerivedStep]> =
                    chunk.iter().map(|(_, run)| run.steps()).collect();
                let judged = self.run_chunk(binding.trace, retain, |directory| {
                    render_spec_chunk(binding, directory, &spec_file, &steps)
                });
                let validations = validations_of(judged, binding.owner, chunk.len());
                for ((index, _), validation) in chunk.iter().zip(validations) {
                    results[*index] = Some(validation);
                }
            }
        }
    }

    /// The mapped traces, chunked per spec.
    fn validate_mapped(
        &self,
        pending: &[(usize, Pending<'_>)],
        retain: bool,
        results: &mut [Option<Validation>],
    ) {
        for spec in [Spec::GatewayApplication] {
            let of_spec: Vec<(usize, &MappedTrace)> = pending
                .iter()
                .filter_map(|(index, entry)| match entry {
                    Pending::Mapped(candidate, trace) if *candidate == spec => {
                        Some((*index, trace))
                    }
                    _ => None,
                })
                .collect();
            for chunk in of_spec.chunks(MAX_RUNS_PER_CHUNK) {
                let runs: Vec<MappedTrace> =
                    chunk.iter().map(|(_, trace)| (*trace).clone()).collect();
                let judged = self.run_chunk(spec.label(), retain, |directory| {
                    render::render_chunk(spec, directory, &spec.file(), &runs)
                });
                let validations = validations_of(judged, spec.owner(), chunk.len());
                for ((index, _), validation) in chunk.iter().zip(validations) {
                    results[*index] = Some(validation);
                }
            }
        }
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

/// The gateway's accept canary and reject canary: the same run over its initial state, the second
/// with one projected value flipped.
fn canaries() -> [MappedTrace; 2] {
    let canary = |expect: &str| MappedTrace {
        prelude: "init",
        steps: vec![MappedStep { actions: Vec::new(), expect: expect.to_owned() }],
    };
    [
        canary(
            "st.current.map(o => o.gid) == Set() and st.draining.map(o => o.gid) == Set() and Safety",
        ),
        canary(
            "st.current.map(o => o.gid) == Set(1) and st.draining.map(o => o.gid) == Set() and Safety",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use overdrive_sim::NotValidated;

    use super::*;

    /// A `Quint` that never spawned anything: a trace the library did not validate must be
    /// answered without ever reaching `quint`.
    fn unspawned() -> Quint {
        Quint {
            version: "0.33.1".to_owned(),
            artifacts: PathBuf::from("/nonexistent/dst"),
            chunks: AtomicUsize::new(0),
        }
    }

    /// Contract: a volume trace outside the spec instance (an allocation ordinal above
    /// `TRACE_NA`, more fault-budget actions than `TRACE_FB`, 6 and 6) or one the derivation
    /// cannot classify arrives as `Some(Err(NotValidated))` and is reported as not validated
    /// with its reason: never a rejection, never a tool error, and nothing is rendered or
    /// spawned for it. Oracle: the `Validation` per trace of an un-probed `Quint` (the test
    /// would fail on a spawn error). Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn a_volume_trace_the_library_did_not_validate_is_not_validated_with_its_reason_never_a_rejection()
     {
        let reasons = [
            "an action argument is above the spec's ordinal bound",
            "the run draws on the fault budget beyond the spec's bound",
            "a row the spec has no action for",
        ];
        let traces: Vec<SpecTrace> =
            reasons.iter().map(|reason| SpecTrace::NodeVolume(Err(NotValidated(reason)))).collect();

        let results = unspawned().validate(&traces, true);

        assert_eq!(results.len(), reasons.len(), "one validation per trace");
        for (result, reason) in results.iter().zip(reasons) {
            match result {
                Validation::NotValidated(text) => {
                    assert!(text.contains(reason), "the reason must be reported; got {text:?}");
                }
                other => panic!(
                    "a trace the library did not validate must be not validated, got {other:?}"
                ),
            }
        }
    }
}
