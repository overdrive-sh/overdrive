//! Quint trace validation, owned by the `dst` binary only (ADR-0401, ADR-0402, ADR-0422).
//!
//! The library derives the runs of a spec-bound scenario and names no Quint text: the generic
//! chunk renderer, the verdict parser and the `quint` spawn live here. This is the one place a
//! process named `quint` is started; no `#[test]` and no library module reaches it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::corpus::panic_detail;

use overdrive_sim::spec::{NotValidated, SpecBinding, SpecRun};

pub mod render;
pub mod verdict;

use render::{
    MAX_RUNS_PER_CHUNK, RUN_MATCH, RenderedChunk, render_canary_chunk, render_spec_chunk,
};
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

    /// Validate `traces`, one verdict per trace in order. A derived run is rendered by the generic
    /// renderer; runs go through `quint test` in chunks of at most twenty per binding. A trace
    /// the library did not validate is answered without rendering or spawning anything. A
    /// rejected chunk's module and output are kept under `failures/` when `retain` is set; every
    /// other chunk file is deleted. One chunk at a time: the shrink oracle validates one run.
    pub fn validate(
        &self,
        traces: &[Result<SpecRun, NotValidated>],
        retain: bool,
    ) -> Vec<Validation> {
        self.validate_concurrently(traces, retain, 1)
    }

    /// [`Self::validate`] with the chunks of a binding running at most `jobs` `quint test`
    /// processes at once (Decision 12).
    pub fn validate_concurrently(
        &self,
        traces: &[Result<SpecRun, NotValidated>],
        retain: bool,
        jobs: usize,
    ) -> Vec<Validation> {
        let mut results: Vec<Option<Validation>> = vec![None; traces.len()];
        let mut runs: Vec<(usize, &SpecRun)> = Vec::with_capacity(traces.len());
        for (index, trace) in traces.iter().enumerate() {
            match trace {
                Ok(run) => runs.push((index, run)),
                Err(reason) => {
                    results[index] = Some(Validation::NotValidated(reason.to_string()));
                }
            }
        }
        self.validate_derived(&runs, retain, jobs, &mut results);
        results
            .into_iter()
            .map(|result| result.unwrap_or_else(|| unreachable!("every trace got a verdict")))
            .collect()
    }

    /// The derived runs, chunked per binding; a binding's chunks run at most `jobs` at once and
    /// the bindings follow one another, the model the budget's reserve counts batches by.
    fn validate_derived(
        &self,
        runs: &[(usize, &SpecRun)],
        retain: bool,
        jobs: usize,
        results: &mut [Option<Validation>],
    ) {
        let mut bindings: Vec<&'static SpecBinding> = Vec::new();
        for (_, run) in runs {
            if !bindings.contains(&run.binding()) {
                bindings.push(run.binding());
            }
        }
        for binding in bindings {
            let of_binding: Vec<&(usize, &SpecRun)> =
                runs.iter().filter(|(_, run)| run.binding() == binding).collect();
            let spec_file = repository_root().join(binding.file);
            let chunks: Vec<&[&(usize, &SpecRun)]> =
                of_binding.chunks(MAX_RUNS_PER_CHUNK).collect();
            let judged_chunks = run_bounded(chunks, jobs, |chunk| {
                let steps: Vec<&[overdrive_sim::spec::DerivedStep]> =
                    chunk.iter().map(|(_, run)| run.steps()).collect();
                // A panicking worker is the chunk's tool error, never a lost verdict.
                let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.run_chunk(binding.trace, retain, |directory| {
                        render_spec_chunk(binding, directory, &spec_file, &steps)
                    })
                }))
                .unwrap_or_else(|payload| {
                    Err(format!("quint chunk worker panicked: {}", panic_detail(payload.as_ref())))
                });
                (chunk, validations_of(judged, binding.owner, chunk.len()))
            });
            for (chunk, validations) in judged_chunks {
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

/// `work` over every item of `items`, at most `jobs` calls in flight at once, each item once; the
/// results come back in the order of `items`. A panic in `work` propagates once every call has
/// ended.
fn run_bounded<T: Send, R: Send>(
    items: Vec<T>,
    jobs: usize,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let workers = jobs.max(1).min(items.len());
    let mut results: Vec<(usize, R)> = Vec::with_capacity(items.len());
    let queue = Mutex::new(items.into_iter().enumerate());
    let finished = Mutex::new(&mut results);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some((index, item)) = next else { break };
                    let result = work(item);
                    finished.lock().unwrap_or_else(PoisonError::into_inner).push((index, result));
                }
            });
        }
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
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

#[cfg(test)]
mod tests {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use overdrive_sim::{NotValidated, SpecRun};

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
        let traces: Vec<Result<SpecRun, NotValidated>> =
            reasons.iter().map(|reason| Err(NotValidated(reason))).collect();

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

    /// Upper bound on any wait inside a test's `work`: a guard against a hang when the helper
    /// under test runs fewer calls at once than it must. Never an assertion on elapsed time.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// Counts the calls of `work` that are in flight at once. The first `wave` arrivals hold
    /// inside `work` until all `wave` of them have arrived, so a helper that runs `wave` calls
    /// concurrently always reaches a peak of `wave`, with no timing assumption.
    struct Probe {
        in_flight: AtomicUsize,
        peak: AtomicUsize,
        arrivals: Mutex<usize>,
        arrived: Condvar,
    }

    impl Probe {
        fn new() -> Self {
            Self {
                in_flight: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
                arrivals: Mutex::new(0),
                arrived: Condvar::new(),
            }
        }

        /// One call of `work`: enter, hold if among the first `wave`, leave. `false` when the
        /// first wave never gathered (the helper ran fewer calls at once than `wave`).
        fn call(&self, wave: usize) -> bool {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            let mut arrivals = self.arrivals.lock().unwrap();
            let index = *arrivals;
            *arrivals += 1;
            self.arrived.notify_all();
            let gathered = index >= wave || {
                let (_guard, timeout) = self
                    .arrived
                    .wait_timeout_while(arrivals, HANG_GUARD, |arrived| *arrived < wave)
                    .unwrap();
                !timeout.timed_out()
            };
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            gathered
        }

        fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }
    }

    /// Contract: at most `jobs` calls of `work` are in flight at once, and the bound is reached
    /// when there is enough work: `jobs = 1` runs one call at a time, `jobs = 3` over six or more
    /// items runs exactly three at once, and fewer items than jobs run all of them at once.
    /// Oracle: the peak of an in-flight counter, with the first `min(jobs, items)` calls held
    /// until they have all arrived. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn at_most_jobs_calls_are_in_flight_and_the_bound_is_reached_when_there_is_enough_work() {
        // (jobs, items)
        let cases: [(usize, usize); 7] = [(1, 1), (1, 6), (3, 6), (3, 20), (4, 9), (8, 2), (2, 0)];
        for (jobs, items) in cases {
            let probe = Probe::new();
            let wave = jobs.min(items);

            let gathered = run_bounded((0..items).collect(), jobs, |_| probe.call(wave));

            assert_eq!(gathered.len(), items, "one result per item at --jobs {jobs}");
            assert!(
                gathered.iter().all(|gathered| *gathered),
                "{wave} calls must be in flight together with {items} items at --jobs {jobs}"
            );
            assert_eq!(
                probe.peak(),
                wave,
                "peak in-flight calls for {items} items at --jobs {jobs}"
            );
        }
    }

    /// Contract: every item is processed exactly once, however the items divide among the jobs.
    /// Oracle: the multiset of items `work` saw. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn every_item_is_processed_exactly_once() {
        for (jobs, items) in [(1, 7), (3, 6), (4, 25), (8, 3), (5, 0)] {
            let seen = Mutex::new(Vec::new());

            let _ = run_bounded((0..items).collect(), jobs, |item: usize| {
                seen.lock().unwrap().push(item);
            });

            let mut seen = seen.into_inner().unwrap();
            seen.sort_unstable();
            assert_eq!(
                seen,
                (0..items).collect::<Vec<_>>(),
                "each of {items} items exactly once at --jobs {jobs}"
            );
        }
    }

    /// Contract: results come back in the order of `items`, even when later items finish first.
    /// Oracle: item 0 is held until the last item has finished, so with three jobs the last
    /// finishes first; the returned results must still read item 0 first. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    fn results_come_back_in_item_order_even_when_later_items_finish_first() {
        let items = 6_usize;
        let last_finished = Mutex::new(false);
        let finished = Condvar::new();
        let finish_order = Mutex::new(Vec::new());

        let results = run_bounded((0..items).collect(), 3, |item: usize| {
            if item == 0 {
                let held = last_finished.lock().unwrap();
                let (_held, timeout) =
                    finished.wait_timeout_while(held, HANG_GUARD, |done| !*done).unwrap();
                assert!(!timeout.timed_out(), "the last item never finished while item 0 ran");
            }
            finish_order.lock().unwrap().push(item);
            if item == items - 1 {
                *last_finished.lock().unwrap() = true;
                finished.notify_all();
            }
            item * 10
        });

        assert_eq!(results, (0..items).map(|item| item * 10).collect::<Vec<_>>());
        let finish_order = finish_order.into_inner().unwrap();
        assert_eq!(
            finish_order.last(),
            Some(&0),
            "item 0 finished last, so the results were reordered by input position, not by \
             completion; finish order {finish_order:?}"
        );
    }
}
