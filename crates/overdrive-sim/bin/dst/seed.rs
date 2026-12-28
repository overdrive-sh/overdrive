//! Seed execution and the sweep: one seed's run and its twin check, the worker threads, and the digest ledgers that gate a sweep.

use crate::cli::{Args, Limit, Mode};
use crate::corpus::panic_detail;
use crate::failure::{FailureKind, FailureRecord};
use crate::summary::{Console, Outcome, seed_lines};
use crate::validation::{Validation, validation_reserve};
use color_eyre::eyre::Result;
use overdrive_sim::{
    Harness, Invariant, InvariantStatus, RootSeed, RunReport, SENSITIVITY_MIN_SEEDS, Sensitivity,
    SpecBinding, TraceDigest, TwinMismatch, TwinnedReport, sensitivity,
};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// Stack for a seed worker: the timeline drivers hold large futures on the calling thread, and a
/// spawned thread gets far less than the main thread by default.
pub const WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

/// A seed as the artifacts print it: its decimal value, or `none` when no seed ran.
pub fn seed_text(seed: Option<RootSeed>) -> String {
    seed.map_or_else(|| "none".to_owned(), |seed| seed.to_string())
}

/// One seed's executions: its report and the failures it produced.
#[derive(Debug, Clone)]
pub struct SeedRun {
    pub seed: RootSeed,
    pub report: RunReport,
    pub failures: Vec<FailureRecord>,
}

impl SeedRun {
    /// A scenario whose two executions of one plan differ did not pass: its result turns to a
    /// failure, and the failure names the first diverging event.
    pub fn new(seed: RootSeed, mut report: RunReport, mismatches: &[TwinMismatch]) -> Self {
        let mut failures: Vec<FailureRecord> = report
            .failures
            .iter()
            .map(|failure| FailureRecord {
                kind: FailureKind::Invariant,
                seed: Some(seed),
                invariant: Some(failure.invariant.clone()),
                tick: failure.tick,
                host: failure.host.clone(),
                cause: failure.cause.clone(),
                reproduce: reproduce_seed(seed, Some(&failure.invariant)),
                schedule: None,
            })
            .collect();
        for mismatch in mismatches {
            let cause = format!("twin-mismatch: {mismatch}");
            let Some(result) =
                report.invariants.iter_mut().find(|result| result.name == mismatch.invariant)
            else {
                failures.push(FailureRecord {
                    invariant: Some(mismatch.invariant.clone()),
                    ..FailureRecord::unplayed(
                        FailureKind::Harness,
                        Some(seed),
                        format!(
                            "DST harness reported a twin mismatch for a scenario with no result \
                             in the report: {mismatch}"
                        ),
                        reproduce_seed(seed, Some(&mismatch.invariant)),
                    )
                });
                continue;
            };
            result.status = InvariantStatus::Fail;
            result.cause.get_or_insert_with(|| cause.clone());
            failures.push(FailureRecord {
                kind: FailureKind::TwinMismatch,
                seed: Some(seed),
                invariant: Some(result.name.clone()),
                tick: result.tick,
                host: result.host.clone(),
                cause,
                reproduce: reproduce_seed(seed, Some(&result.name)),
                schedule: None,
            });
        }
        Self { seed, report, failures }
    }
}

pub fn reproduce_seed(seed: RootSeed, invariant: Option<&str>) -> String {
    invariant.map_or_else(
        || format!("cargo dst --seed {seed}"),
        |name| format!("cargo dst --seed {seed} --only {name}"),
    )
}

/// A seed worker's answer.
pub struct SeedAnswer {
    pub index: u64,
    pub seed: RootSeed,
    pub result: Result<(RunReport, Vec<TwinMismatch>), String>,
}

/// Run one seed, its twin check when `twin`. A harness that cannot be composed, or that panics, is
/// an `Err` naming what happened; the seed's reproduce line is the failure record's.
pub fn execute_seed(
    seed: RootSeed,
    only: Option<Invariant>,
    twin: bool,
) -> Result<(RunReport, Vec<TwinMismatch>), String> {
    std::panic::catch_unwind(|| run_seed(seed, only, twin)).unwrap_or_else(|payload| {
        Err(format!("DST harness panicked: {}", panic_detail(payload.as_ref())))
    })
}

pub fn run_seed(
    seed: RootSeed,
    only: Option<Invariant>,
    twin: bool,
) -> Result<(RunReport, Vec<TwinMismatch>), String> {
    let compose =
        |err: overdrive_sim::harness::HarnessError| format!("DST harness failed to compose: {err}");
    let harness = only.map_or_else(Harness::new, |inv| Harness::new().only(inv));
    if twin {
        let TwinnedReport { report, mismatches } = harness.run_twinned(seed).map_err(compose)?;
        Ok((report, mismatches))
    } else {
        Ok((harness.run(seed).map_err(compose)?, Vec::new()))
    }
}

/// Run `seed` with its twin check and print its result lines.
pub fn run_single(
    seed: RootSeed,
    only: Option<Invariant>,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let answer = SeedAnswer { index: 0, seed, result: execute_seed(seed, only, true) };
    let (run, failures) = absorb(answer, console);
    if let Some(run) = &run {
        validation.offer_seed(0, run);
    }
    let runs: Vec<SeedRun> = run.into_iter().collect();
    let failures = runs.iter().flat_map(|run| run.failures.clone()).chain(failures).collect();
    Outcome {
        mode: Mode::Single(seed),
        seeds_run: 1,
        runs,
        failures,
        distinct_traces: None,
        quint: None,
        wall_clock: started.elapsed(),
    }
}

/// Turn a worker's answer into a seed run (printing its lines) or a harness failure.
pub fn absorb(answer: SeedAnswer, console: &mut Console) -> (Option<SeedRun>, Vec<FailureRecord>) {
    match answer.result {
        Ok((report, mismatches)) => {
            let run = SeedRun::new(answer.seed, report, &mismatches);
            for line in seed_lines(&run) {
                console.line(&line);
            }
            (Some(run), Vec::new())
        }
        Err(cause) => {
            let failure = FailureRecord::unplayed(
                FailureKind::Harness,
                Some(answer.seed),
                cause,
                reproduce_seed(answer.seed, None),
            );
            (None, vec![failure])
        }
    }
}

/// What a sweep keeps of the seeds it ran: counts, failures, the digests the sensitivity gate
/// needs and the few runs the summary reads, never every seed's report.
#[derive(Default)]
pub struct SweepLedger {
    pub seeds_run: usize,
    pub first: Option<(u64, SeedRun)>,
    pub earliest_failing: BTreeMap<String, (u64, SeedRun)>,
    pub run_failures: Vec<(u64, FailureRecord)>,
    pub harness_failures: Vec<(u64, FailureRecord)>,
    pub digests: DigestLedger,
}

impl SweepLedger {
    pub fn record(
        &mut self,
        index: u64,
        run: Option<SeedRun>,
        harness_failures: Vec<FailureRecord>,
    ) {
        self.seeds_run += 1;
        self.harness_failures.extend(harness_failures.into_iter().map(|failure| (index, failure)));
        let Some(run) = run else { return };
        self.digests.record(&run);
        self.run_failures.extend(run.failures.iter().cloned().map(|failure| (index, failure)));
        for result in run.report.invariants.iter().filter(|r| r.status == InvariantStatus::Fail) {
            let earlier =
                self.earliest_failing.get(&result.name).is_some_and(|(seen, _)| *seen <= index);
            if !earlier {
                self.earliest_failing.insert(result.name.clone(), (index, run.clone()));
            }
        }
        if self.first.as_ref().is_none_or(|(seen, _)| index < *seen) {
            self.first = Some((index, run));
        }
    }

    pub fn into_outcome(mut self, root: RootSeed, started: Instant) -> Outcome {
        let (distinct, insensitive) = self.digests.gate(root);
        let mut retained: BTreeMap<u64, SeedRun> = self.earliest_failing.into_values().collect();
        retained.extend(self.first);
        self.run_failures.sort_by_key(|(index, _)| *index);
        self.harness_failures.sort_by_key(|(index, _)| *index);
        let failures = self
            .run_failures
            .into_iter()
            .chain(self.harness_failures)
            .map(|(_, failure)| failure)
            .chain(insensitive)
            .collect();
        Outcome {
            mode: Mode::Sweep(root),
            seeds_run: self.seeds_run,
            runs: retained.into_values().collect(),
            failures,
            distinct_traces: Some(distinct),
            quint: None,
            wall_clock: started.elapsed(),
        }
    }
}

/// Run a sweep of fresh seeds `RootSeed::sweep_seed(root, i)` on `--jobs` workers, each seed on
/// its own runtime, then apply the sensitivity gate.
pub fn run_sweep(
    root: RootSeed,
    limit: Limit,
    args: &Args,
    started: Instant,
    console: &mut Console,
    validation: &mut Validation<'_>,
) -> Outcome {
    let jobs = args.worker_jobs();
    let next = AtomicU64::new(0);
    // The derived traces collected so far, per binding: a budgeted sweep keeps back the time to
    // validate them.
    let collected: Mutex<Vec<(&'static SpecBinding, usize)>> = Mutex::new(Vec::new());
    let (sender, receiver) = mpsc::channel::<SeedAnswer>();
    let mut ledger = SweepLedger::default();

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let sender = sender.clone();
            let next = &next;
            let collected = &collected;
            std::thread::Builder::new()
                .stack_size(WORKER_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let reserve = validation_reserve(
                            &collected.lock().unwrap_or_else(PoisonError::into_inner),
                            jobs,
                        );
                        if !limit.admits(index, started.elapsed() + reserve) {
                            break;
                        }
                        let seed = RootSeed::sweep_seed(root, index);
                        let twin = index.is_multiple_of(args.twin_every);
                        let result = execute_seed(seed, args.only, twin);
                        if sender.send(SeedAnswer { index, seed, result }).is_err() {
                            break;
                        }
                    }
                })
                .expect("the OS must grant a worker thread");
        }
        drop(sender);
        for answer in receiver {
            let index = answer.index;
            let (run, failures) = absorb(answer, console);
            if let Some(run) = &run {
                validation.offer_seed(index, run);
                *collected.lock().unwrap_or_else(PoisonError::into_inner) = validation.derived();
            }
            ledger.record(index, run, failures);
        }
    });

    ledger.into_outcome(root, started)
}

/// One scenario's semantic digests over the fresh seeds, kept as the count and the distinct set.
pub struct ScenarioDigests {
    pub seeds: usize,
    pub distinct: BTreeSet<TraceDigest>,
    pub host: String,
}

/// Semantic digests per scenario over the fresh seeds, for the sensitivity gate.
#[derive(Default)]
pub struct DigestLedger {
    pub scenarios: BTreeMap<String, ScenarioDigests>,
}

impl DigestLedger {
    pub fn record(&mut self, run: &SeedRun) {
        for result in &run.report.invariants {
            let seen = self.scenarios.entry(result.name.clone()).or_insert_with(|| {
                ScenarioDigests { seeds: 0, distinct: BTreeSet::new(), host: result.host.clone() }
            });
            seen.seeds += 1;
            seen.distinct.insert(result.semantic_digest);
        }
    }

    /// Distinct semantic digests per scenario, and a failure for every scenario that saw one
    /// digest over enough seeds.
    pub fn gate(&self, root: RootSeed) -> (BTreeMap<String, usize>, Vec<FailureRecord>) {
        let mut distinct = BTreeMap::new();
        let mut failures = Vec::new();
        for (name, seen) in &self.scenarios {
            distinct.insert(name.clone(), seen.distinct.len());
            if sensitivity(&seen.digests_for_gate()) != Sensitivity::Insensitive {
                continue;
            }
            failures.push(FailureRecord {
                kind: FailureKind::Insensitive,
                seed: Some(root),
                invariant: Some(name.clone()),
                tick: 0,
                host: seen.host.clone(),
                cause: format!(
                    "insensitive: {n} seeds produced one semantic trace digest; no seed changes \
                     what this scenario does",
                    n = seen.seeds
                ),
                reproduce: format!("cargo dst --seeds 32 --only {name}"),
                schedule: None,
            });
        }
        (distinct, failures)
    }
}

impl ScenarioDigests {
    /// A digest list with this scenario's verdict under `sensitivity`: the distinct set, padded
    /// with repeats to `SENSITIVITY_MIN_SEEDS` (or to the seed count, when fewer).
    pub fn digests_for_gate(&self) -> Vec<TraceDigest> {
        let mut digests: Vec<TraceDigest> = self.distinct.iter().copied().collect();
        let wanted = self.seeds.min(SENSITIVITY_MIN_SEEDS).max(digests.len());
        if let Some(first) = digests.first().copied() {
            digests.resize(wanted, first);
        }
        digests
    }
}

/// Generate a fresh seed from OS entropy. The `dst` binary is a
/// boundary crate per ADR-0003, so `rand::random` is permitted here —
/// the dst-lint gate only scans `crate_class = "core"` crates.
pub fn fresh_seed() -> RootSeed {
    RootSeed::new(rand::random())
}
