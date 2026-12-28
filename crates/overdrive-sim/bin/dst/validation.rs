//! The Quint validation offering by cadence: which traces of which runs are offered, what Quint said, and the refusal when `quint` cannot be probed.

use crate::cli::{Args, Mode};
use crate::failure::{FailureKind, FailureRecord, reproduce_replay};
use crate::quint::Quint;
use crate::quint::Validation as TraceValidation;
use crate::quint::render::MAX_RUNS_PER_CHUNK;
use crate::seed::{SeedRun, reproduce_seed};
use crate::summary::{Console, Outcome, QuintReport, dst_artifact_dir};
use color_eyre::eyre::Result;
use overdrive_sim::{
    Invariant, InvariantStatus, RootSeed, RunReport, ScheduleFile, ScheduleFileError, SpecCoverage,
    SpecRun, spec::SpecBinding, spec_coverage,
};
use parking_lot::{Mutex, MutexGuard};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Whether the trace of the fresh seed at `index` is validated: every Nth, the first included;
/// `0` validates none.
pub const fn validates_fresh_seed(validate_every: u64, index: u64) -> bool {
    validate_every != 0 && index.is_multiple_of(validate_every)
}

/// Whether a corpus entry or a replayed file with a spec is validated: always, unless `0`.
pub const fn validates_stored_schedule(validate_every: u64) -> bool {
    validate_every != 0
}

/// Where a trace came from, and so how its failure reproduces.
#[derive(Debug, Clone)]
pub enum Origin {
    /// A fresh seed.
    Seed(RootSeed),
    /// A schedule file: a corpus entry or a replayed file.
    File(PathBuf),
}

impl Origin {
    pub fn describe(&self) -> String {
        match self {
            Self::Seed(seed) => format!("seed={seed}"),
            Self::File(path) => format!("file={}", path.display()),
        }
    }

    /// The command that reproduces `scenario`'s run from this origin.
    fn reproduce(&self, scenario: &str) -> String {
        match self {
            Self::Seed(seed) => reproduce_seed(*seed, Some(scenario)),
            Self::File(path) => reproduce_replay(path),
        }
    }

    /// Where a trace sorts in a report: files by path, then seeds by `RootSeed` value.
    fn sort_key(&self) -> (u8, &Path, u64) {
        match self {
            Self::File(path) => (0, path, 0),
            Self::Seed(seed) => (1, Path::new(""), seed.get()),
        }
    }
}

/// A spec-covered trace of a passing scenario: its key, and what Quint said once it has.
pub struct PendingTrace {
    pub origin: Origin,
    pub scenario: String,
    verdict: Option<TraceValidation>,
}

impl PendingTrace {
    fn sort_key(&self) -> (u8, &Path, u64, &str) {
        let (kind, path, seed) = self.origin.sort_key();
        (kind, path, seed, &self.scenario)
    }
}

/// A derived run waiting for a chunk, under the slot of the trace it judges.
struct Queued {
    slot: usize,
    run: SpecRun,
}

/// A chunk's worth of queued runs: at most `MAX_RUNS_PER_CHUNK`, all of one binding.
struct Chunk {
    items: Vec<Queued>,
}

/// The derived runs not yet in a chunk, one queue per binding, and the verdicts of the chunks that
/// ran, each under the slot of the trace it judged.
struct Queue {
    waiting: Vec<(&'static SpecBinding, Vec<Queued>)>,
    judged: Vec<(usize, TraceValidation)>,
}

impl Queue {
    /// Hand over the verdicts of the chunks that ran, by slot.
    fn settle(&mut self) -> BTreeMap<usize, TraceValidation> {
        std::mem::take(&mut self.judged).into_iter().collect()
    }

    /// The next chunk: the first binding with a full chunk of queued runs, or, in the final
    /// drain, with any queued run.
    fn take_chunk(&mut self, drain: bool) -> Option<Chunk> {
        for (_, queued) in &mut self.waiting {
            let ready = queued.len() >= MAX_RUNS_PER_CHUNK || (drain && !queued.is_empty());
            if !ready {
                continue;
            }
            let rest = queued.split_off(queued.len().min(MAX_RUNS_PER_CHUNK));
            let items = std::mem::replace(queued, rest);
            return Some(Chunk { items });
        }
        None
    }
}

/// The spec binding of a scenario the library binds.
pub const fn binding_of_scenario(scenario: Invariant) -> Option<&'static SpecBinding> {
    match spec_coverage(scenario) {
        SpecCoverage::Covered(binding) => Some(binding),
        SpecCoverage::Uncovered => None,
    }
}

/// The part of a validation the sweep's workers share with the thread that offers traces.
struct Shared<'quint> {
    quint: Option<&'quint Quint>,
    queue: Mutex<Queue>,
}

impl Shared<'_> {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock()
    }

    /// Queue a derived run for the next chunk of its binding.
    fn enqueue(&self, item: Queued) {
        let binding = item.run.binding();
        let mut queue = self.queue();
        match queue.waiting.iter_mut().find(|(bound, _)| *bound == binding) {
            Some((_, queued)) => queued.push(item),
            None => queue.waiting.push((binding, vec![item])),
        }
    }

    /// Run one queued chunk if there is one to run: a full chunk, or any in the final `drain`.
    /// `false` when nothing was runnable.
    fn run_chunk(&self, drain: bool) -> bool {
        let Some(quint) = self.quint else { return false };
        let Some(chunk) = self.queue().take_chunk(drain) else { return false };
        let runs: Vec<&SpecRun> = chunk.items.iter().map(|item| &item.run).collect();
        let verdicts = quint.validate_chunk(&runs, true);
        if verdicts.len() != chunk.items.len() {
            unreachable!("validate_chunk judges every run of the chunk exactly once");
        }
        let mut queue = self.queue();
        for (item, verdict) in chunk.items.iter().zip(verdicts) {
            queue.judged.push((item.slot, verdict));
        }
        true
    }
}

/// Quint validation across one invocation: which traces are offered, what Quint said, and when
/// each chunk goes out. Offers queue a trace the moment it is derived; the sweep's workers take a
/// full chunk when one is queued, and `conclude` drains the rest.
pub struct Validation<'quint> {
    pub every: u64,
    pub jobs: usize,
    /// Every offered trace, in hand-off order.
    slots: Vec<PendingTrace>,
    shared: Arc<Shared<'quint>>,
}

impl<'quint> Validation<'quint> {
    /// No validation: nothing is offered and nothing is reported.
    #[cfg(test)]
    pub fn off() -> Self {
        Self::new(None, 0, 1)
    }

    pub fn new(quint: Option<&'quint Quint>, every: u64, jobs: usize) -> Self {
        let queue = Queue { waiting: Vec::new(), judged: Vec::new() };
        Self {
            every,
            jobs,
            slots: Vec::new(),
            shared: Arc::new(Shared { quint, queue: Mutex::new(queue) }),
        }
    }

    /// The handle the sweep's workers run full chunks through.
    pub fn chunk_worker(&self) -> ChunkWorker<'quint> {
        ChunkWorker(Arc::clone(&self.shared))
    }

    /// Queue the traces of the passing, spec-covered scenarios of `report` under `origin`.
    fn offer(&mut self, origin: &Origin, report: &RunReport) {
        if self.shared.quint.is_none() {
            return;
        }
        for result in report.invariants.iter().filter(|r| r.status == InvariantStatus::Pass) {
            let Some(trace) = &result.spec_trace else { continue };
            let slot = self.slots.len();
            let mut pending = PendingTrace {
                origin: origin.clone(),
                scenario: result.name.clone(),
                verdict: None,
            };
            match trace {
                Err(reason) => {
                    pending.verdict = Some(TraceValidation::NotValidated(reason.to_string()));
                }
                Ok(run) => self.shared.enqueue(Queued { slot, run: run.clone() }),
            }
            self.slots.push(pending);
        }
    }

    /// Offer a fresh seed's report when its index is scheduled.
    pub fn offer_seed(&mut self, index: u64, run: &SeedRun) {
        if validates_fresh_seed(self.every, index) {
            self.offer(&Origin::Seed(run.seed), &run.report);
        }
    }

    /// Offer a corpus entry's or replayed file's report.
    pub fn offer_file(&mut self, file: &Path, report: &RunReport) {
        if validates_stored_schedule(self.every) {
            self.offer(&Origin::File(file.to_path_buf()), report);
        }
    }

    /// Validate what is still queued, on `--jobs` workers: every chunk of at most twenty runs of
    /// one binding, as many as can start.
    fn drain(&self) {
        std::thread::scope(|scope| {
            for _ in 0..self.jobs {
                scope.spawn(|| while self.shared.run_chunk(true) {});
            }
        });
    }

    /// Validate what was offered: print what was not validated, and add the failures and the
    /// `quint` summary entry to `outcome`.
    pub fn conclude(mut self, outcome: &mut Outcome, console: &mut Console) {
        let Some(quint) = self.shared.quint else { return };
        self.drain();
        let mut judged = self.shared.queue().settle();
        let mut resolved: Vec<(PendingTrace, TraceValidation)> = std::mem::take(&mut self.slots)
            .into_iter()
            .enumerate()
            .map(|(slot, mut pending)| {
                let verdict =
                    pending.verdict.take().or_else(|| judged.remove(&slot)).unwrap_or_else(|| {
                        unreachable!("a derived run is judged by exactly one chunk")
                    });
                (pending, verdict)
            })
            .collect();
        resolved.sort_by(|(a, _), (b, _)| a.sort_key().cmp(&b.sort_key()));
        let mut validated = 0_usize;
        let mut not_validated: BTreeMap<String, usize> = BTreeMap::new();
        let mut tool_errors: BTreeSet<String> = BTreeSet::new();
        for (pending, verdict) in &resolved {
            match verdict {
                TraceValidation::Validated => validated += 1,
                TraceValidation::NotValidated(reason) => {
                    *not_validated.entry(reason.clone()).or_default() += 1;
                    console.line(&format!(
                        "quint: {} {} not validated: {reason}",
                        pending.scenario,
                        pending.origin.describe()
                    ));
                }
                TraceValidation::Rejected { spec, run, detail, kept } => {
                    outcome.failures.push(pending.rejected(spec, run, detail, kept.as_ref()));
                }
                TraceValidation::ToolError(detail) => {
                    if tool_errors.insert(detail.clone()) {
                        outcome.failures.push(pending.tool_error(detail));
                    }
                }
            }
        }
        if !resolved.is_empty() {
            console.line(&format!(
                "quint {}: {validated} validated, {} not validated",
                quint.version(),
                not_validated.values().sum::<usize>()
            ));
        }
        outcome.quint = Some(QuintReport {
            version: quint.version().to_owned(),
            traces_validated: validated,
            not_validated,
        });
    }
}

/// What a sweep's worker holds to run the full chunks of a validation: it shares the queue the
/// offers fill.
pub struct ChunkWorker<'quint>(Arc<Shared<'quint>>);

impl ChunkWorker<'_> {
    /// Run one full chunk if one is queued; `false` when none ran.
    pub fn run_full_chunk(&self) -> bool {
        self.0.run_chunk(false)
    }
}

impl PendingTrace {
    /// The failure of a trace Quint rejected.
    pub fn rejected(
        &self,
        spec: &str,
        run: &str,
        detail: &str,
        kept: Option<&(PathBuf, PathBuf)>,
    ) -> FailureRecord {
        use std::fmt::Write as _;

        let mut cause = format!("quint rejected {spec} run {run}: {}", detail.trim());
        if let Some((module, output)) = kept {
            write!(cause, " (module {}, output {})", module.display(), output.display()).ok();
        }
        let (seed, schedule) = match &self.origin {
            Origin::Seed(seed) => (Some(*seed), None),
            Origin::File(path) => (None, Some(path.clone())),
        };
        let reproduce = self.origin.reproduce(&self.scenario);
        FailureRecord {
            invariant: Some(self.scenario.clone()),
            schedule,
            ..FailureRecord::unplayed(FailureKind::QuintRejected, seed, cause, reproduce)
        }
    }

    /// The failure of a chunk Quint could not judge: attributed to no seed.
    pub fn tool_error(&self, detail: &str) -> FailureRecord {
        FailureRecord::unplayed(
            FailureKind::QuintError,
            None,
            format!("quint failed: {detail}"),
            self.origin.reproduce(&self.scenario),
        )
    }
}

/// The spec bindings the invocation validates against; empty when validation is off or no
/// scenario of the invocation has a spec.
///
/// `replay` is the parsed `--replay` file, read once by the caller: a file that did not parse
/// involves no scenario, and the replay path reports its `schedule-file` failure.
pub fn bindings_involved(
    args: &Args,
    replay: Option<&Result<ScheduleFile, ScheduleFileError>>,
) -> Vec<&'static SpecBinding> {
    if args.validate_every == 0 {
        return Vec::new();
    }
    let scenarios: Vec<Invariant> = match (replay, args.only) {
        (Some(read), _) => read.iter().map(ScheduleFile::invariant).collect(),
        (None, Some(only)) => vec![only],
        (None, None) => Invariant::ALL.to_vec(),
    };
    let mut bindings: Vec<&'static SpecBinding> = Vec::new();
    for binding in scenarios.into_iter().filter_map(binding_of_scenario) {
        if !bindings.contains(&binding) {
            bindings.push(binding);
        }
    }
    bindings
}

/// Probe `quint` for the bindings the invocation involves. `Ok(None)` when it involves none.
pub fn probe_quint(
    args: &Args,
    replay: Option<&Result<ScheduleFile, ScheduleFileError>>,
) -> Result<Option<Quint>, String> {
    let bindings = bindings_involved(args, replay);
    if bindings.is_empty() {
        return Ok(None);
    }
    Quint::probe(&bindings, &dst_artifact_dir()).map(Some)
}

/// The outcome of an invocation `quint` refused before any seed ran.
pub fn refused(reason: &str, started: Instant) -> Outcome {
    eprintln!("dst: REFUSED quint: {reason}");
    Outcome {
        mode: Mode::Replay(None),
        seeds_run: 0,
        runs: Vec::new(),
        failures: vec![FailureRecord::unplayed(
            FailureKind::Refused,
            None,
            format!("quint: {reason}"),
            "cargo dst --validate-every 0".to_owned(),
        )],
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    }
}
