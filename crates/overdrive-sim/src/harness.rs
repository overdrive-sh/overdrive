//! DST harness — composes a real `LocalIntentStore` with every `Sim*` adapter
//! on each of three simulated hosts, evaluates a catalogue of
//! invariants, and returns a structured [`RunReport`].
//!
//! # Phase 1 scope
//!
//! This step (06-01) ships the harness *composition* + CLI plumbing.
//! Each invariant evaluator returns a pass stub — step 06-02 fills in
//! the real bodies (e.g. the `SimObservationStore` LWW convergence check,
//! the entropy twin-run identity check). The contract surface — input
//! `seed`, output `RunReport` — is stable so that 06-02 can swap the
//! stubs for real evaluators without touching the xtask wiring or the
//! JSON summary schema.
//!
//! # What composition looks like
//!
//! Per the roadmap and `docs/product/architecture/brief.md` §7:
//!
//! * Three hosts, named `host-0`, `host-1`, `host-2` — the baseline
//!   three-peer DST cluster shape.
//! * Each host owns a `LocalIntentStore` (real redb) on a per-host tempdir,
//!   plus one instance of every `Sim*` adapter.
//! * `Harness::run(seed)` iterates the invariant catalogue (or a
//!   filtered subset) and collects one [`InvariantResult`] per entry.
//!
//! The harness is kept deliberately thin in Phase 1: invariants whose
//! evaluators need a scheduled tick loop get one when they land.
//! `Harness::run` here is synchronous so the xtask binary can call it
//! without imposing an async boundary on CI.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc, clippy::large_futures)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use overdrive_core::id::{IdParseError, NodeId};
use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::intent_store::IntentStoreError;

use crate::adapters::clock::SimClock;
use crate::adapters::dataplane::SimDataplane;
use crate::adapters::driver::SimDriver;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::llm::SimLlm;
use crate::adapters::observation_store::{SimObservationCluster, SimObservationStore};
use crate::adapters::transport::SimTransport;
use crate::adapters::vmm::SimVmm;
use crate::invariants::{Invariant, evaluators};

/// Default number of hosts the harness boots when constructed via
/// `Harness::default()`.
pub const DEFAULT_HOST_COUNT: usize = 3;

/// A single tick budget placeholder — 06-02 refines this once the
/// scheduled-tick evaluators land.
const DEFAULT_TICK_BUDGET: u64 = 1_000;

/// Outcome of a single invariant evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvariantStatus {
    /// The invariant held for the entire run.
    Pass,
    /// The invariant was violated.
    Fail,
}

impl InvariantStatus {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }
}

/// One invariant's result in a [`RunReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantResult {
    /// Canonical kebab-case name of the invariant (matches [`Invariant::as_canonical`]).
    pub name: String,
    /// Whether the invariant held.
    pub status: InvariantStatus,
    /// Simulated tick at which the evaluator concluded. Phase 1 stubs
    /// always report the end-of-run tick; 06-02 replaces this with the
    /// violating tick on failure.
    pub tick: u64,
    /// Host the evaluator ran against. Phase 1 stubs always report
    /// `host-0`; 06-02 refines per-invariant.
    pub host: String,
    /// Optional cause description on failure.
    pub cause: Option<String>,
    /// Full trace digest (ADR-0396). SCAFFOLD: every result carries the zero digest until
    /// DELIVER records traces; the pinned shape is in the feature-delta.
    pub trace_digest: crate::TraceDigest,
    /// Semantic digest — scenario events plus the final-state event only (ADR-0396).
    pub semantic_digest: crate::TraceDigest,
    /// Raw effects for Quint trace validation; `Some` only for validated scenarios (ADR-0401).
    pub spec_trace: Option<crate::SpecTrace>,
}

/// A single reported failure, suitable for the JSON summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Invariant name that failed.
    pub invariant: String,
    /// Tick at which the failure was observed.
    pub tick: u64,
    /// Host the failure occurred on.
    pub host: String,
    /// Human-readable cause.
    pub cause: String,
}

/// Structured result of a harness run — the single value the xtask
/// binary renders to both the console and `dst-summary.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The seed this run was parameterised by.
    pub seed: u64,
    /// Per-invariant results, in the order they were evaluated.
    pub invariants: Vec<InvariantResult>,
    /// Total wall-clock time the harness consumed.
    pub wall_clock: Duration,
    /// Failures, in the order they were observed (also represented in
    /// `invariants` via `status == Fail`).
    pub failures: Vec<Failure>,
}

impl RunReport {
    /// `true` iff every invariant passed.
    #[must_use]
    pub const fn is_green(&self) -> bool {
        self.failures.is_empty()
    }
}

/// A single host in the harness cluster — owns one of each adapter and
/// one real `LocalIntentStore` on a per-host tempdir.
struct Host {
    /// Host name used in summaries (e.g. `host-0`).
    name: String,
    /// Backing tempdir; dropped when the harness drops.
    _tempdir: tempfile::TempDir,
    /// Path of the redb file — captured for error reporting.
    _store_path: PathBuf,
    /// Real `LocalIntentStore` this host writes intent through. Held on the
    /// host so evaluator calls can read from the same instance the
    /// harness initialised.
    intent: Arc<overdrive_store_local::LocalIntentStore>,
    /// Adapter bundle — constructed for composition; 06-02 consumes.
    #[allow(dead_code)]
    adapters: HostAdapters,
}

/// Every `Sim*` adapter composed on a single host. Phase 1 constructs
/// them to prove the harness wires every port; 06-02 consumes them in
/// the evaluator bodies.
///
/// `vmm` joined this bundle at step 01-10 (`microvm-driver-cloud-hypervisor`,
/// GH #42) — AC4: `SimVmm` must be reachable from a Tier-1 DST run
/// (`cargo dst`), so nothing feeding `overdrive-core::traits::vmm::Vmm`
/// stays a `core`-only compile-time contract with no sim binding proven
/// live. No evaluator consumes it yet (the `VmReclamation`-specific
/// invariants are a later slice per brief.md §113's ESR table); it is
/// constructed here for the same "prove every port is wired" reason
/// `driver` was in Phase 1.
#[allow(dead_code)]
struct HostAdapters {
    clock: Arc<SimClock>,
    transport: Arc<SimTransport>,
    entropy: Arc<SimEntropy>,
    dataplane: Arc<SimDataplane>,
    driver: Arc<SimDriver>,
    vmm: Arc<SimVmm>,
    llm: Arc<SimLlm>,
    observation: Arc<SimObservationStore>,
}

/// Harness composition errors.
///
/// Invariant *evaluation* failures land in [`RunReport::failures`].
/// [`HarnessError`] is exclusively for "we could not even stand the
/// harness up" failures — tempdir refused, redb refused to open,
/// `NodeId::new` rejected a synthesised host id.
#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    /// Per-host tempdir creation failed.
    #[error("tempdir for host-{index} failed: {source}")]
    TempDir {
        /// Host index that failed.
        index: usize,
        /// Underlying IO error.
        #[source]
        source: std::io::Error,
    },
    /// Building the tokio runtime used to drive the async invariant
    /// evaluators failed. This is not tied to any host and is surfaced
    /// separately so the error message names the runtime rather than a
    /// phantom `host-18446744073709551615`.
    #[error("tokio runtime build failed: {source}")]
    RuntimeBuild {
        /// Underlying IO error from `tokio::runtime::Builder::build`.
        #[source]
        source: std::io::Error,
    },
    /// Opening the real `LocalIntentStore` failed.
    #[error("LocalIntentStore open failed for host-{index}: {source}")]
    LocalIntentStoreOpen {
        /// Host index that failed.
        index: usize,
        /// Underlying intent-store error.
        #[source]
        source: IntentStoreError,
    },
    /// Constructing the per-host `NodeId` failed. This is effectively
    /// unreachable (the synthesised "host-<i>" form is always valid)
    /// but we surface the error rather than panic so the DST harness
    /// never crashes a CI run with an unexplained panic.
    #[error("NodeId for host-{index} rejected: {source}")]
    NodeId {
        /// Host index that failed.
        index: usize,
        /// Underlying id-parse error.
        #[source]
        source: IdParseError,
    },
}

/// DST harness entry point. Construct via [`Harness::new`], run via
/// [`Harness::run`].
pub struct Harness {
    /// Invariants this run will evaluate. `None` means "the default
    /// catalogue" — constructed lazily in `run` to avoid pinning the
    /// order at construction time.
    only: Option<Invariant>,
}

impl Harness {
    /// Construct a default harness — runs the full invariant
    /// catalogue against three hosts.
    #[must_use]
    pub const fn new() -> Self {
        Self { only: None }
    }

    /// Narrow this run to a single invariant. The xtask `--only <NAME>`
    /// flag calls this after resolving the name via
    /// [`Invariant::from_str`].
    #[must_use]
    pub const fn only(mut self, invariant: Invariant) -> Self {
        self.only = Some(invariant);
        self
    }

    /// Run the harness against `seed`. Returns the full [`RunReport`];
    /// callers decide whether to fail based on `report.is_green()`.
    ///
    /// Errors only on harness-composition failure (e.g. redb refuses to
    /// open). Invariant failures are reported through [`RunReport`] so
    /// that the xtask binary can still write a summary JSON that names
    /// the failure.
    pub fn run(self, seed: u64) -> Result<RunReport, HarnessError> {
        let started = Instant::now();

        // Compose three hosts. We build them up-front so that
        // composition failures (e.g. redb refuses to open) show up
        // before any invariant evaluator runs.
        let hosts = Self::build_hosts(seed)?;

        // Build a shared SimObservationCluster for the LWW convergence
        // evaluator. Each host retains its own single-peer observation
        // store for unrelated invariants; the cluster is constructed
        // anew here with its own gossip router.
        let observation_cluster = build_observation_cluster(&hosts);

        // Evaluate the invariant subset we were configured with.
        let catalogue = self.catalogue();

        // Evaluators are async (the intent-crossing and LWW evaluators
        // read through the `IntentStore` / `SimObservationStore` async
        // APIs). Spin a single-threaded tokio runtime inside the
        // synchronous `run` so the xtask binary's callsite remains
        // synchronous — xtask is a boundary crate and does not want an
        // async entry point per ADR-0003.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|source| HarnessError::RuntimeBuild { source })?;

        let mut invariants = Vec::with_capacity(catalogue.len());
        let mut failures = Vec::new();

        for invariant in catalogue {
            let result = rt.block_on(Self::evaluate(invariant, seed, &hosts, &observation_cluster));
            if result.status == InvariantStatus::Fail {
                failures.push(Failure {
                    invariant: result.name.clone(),
                    tick: result.tick,
                    host: result.host.clone(),
                    cause: result
                        .cause
                        .clone()
                        .unwrap_or_else(|| "invariant evaluator reported failure".to_owned()),
                });
            }
            invariants.push(result);
        }

        Ok(RunReport { seed, invariants, wall_clock: started.elapsed(), failures })
    }

    /// The schedule the seed plans for one scenario. Pure: no I/O, no clock (ADR-0390, ADR-0392).
    ///
    /// SCAFFOLD: true — DISTILL for `dst-seed-exploration`; the shape is pinned in the
    /// feature-delta § "Timeline driver and scenario semantics".
    #[must_use]
    pub fn plan(seed: crate::RootSeed, invariant: Invariant) -> crate::ScheduleFile {
        let _ = (seed, invariant);
        panic!("RED scaffold: Harness::plan is not implemented (ADR-0390, ADR-0392)")
    }

    /// Execute one stored schedule (no planning). Never spawns Quint.
    ///
    /// SCAFFOLD: true — DISTILL for `dst-seed-exploration`.
    pub fn replay(file: &crate::ScheduleFile) -> Result<RunReport, HarnessError> {
        let _ = file;
        panic!("RED scaffold: Harness::replay is not implemented (ADR-0390, ADR-0398)")
    }

    fn catalogue(&self) -> Vec<Invariant> {
        self.only.map_or_else(|| Invariant::ALL.to_vec(), |only| vec![only])
    }

    fn build_hosts(seed: u64) -> Result<Vec<Host>, HarnessError> {
        (0..DEFAULT_HOST_COUNT).map(|i| Self::build_host(seed, i)).collect()
    }

    fn build_host(seed: u64, index: usize) -> Result<Host, HarnessError> {
        let tempdir = tempfile::Builder::new()
            .prefix(&format!("overdrive-dst-host-{index}-"))
            .tempdir()
            .map_err(|source| HarnessError::TempDir { index, source })?;

        let store_path = tempdir.path().join("intent.redb");

        // Real LocalIntentStore on a per-host tempdir — shared with evaluator
        // bodies via `Host::intent` so every invariant sees the same
        // backing redb instance the harness composed.
        let intent = Arc::new(
            overdrive_store_local::LocalIntentStore::open(&store_path)
                .map_err(|source| HarnessError::LocalIntentStoreOpen { index, source })?,
        );

        // Per-host entropy — each host gets a deterministically-derived
        // seed so that a single global seed parameterises the whole
        // run but hosts do not share an RNG stream.
        let host_seed = seed.wrapping_add(index as u64);

        let node_id = NodeId::new(&format!("host-{index}"))
            .map_err(|source| HarnessError::NodeId { index, source })?;

        let clock = Arc::new(SimClock::new());
        let adapters = HostAdapters {
            clock: clock.clone(),
            transport: Arc::new(SimTransport::new()),
            entropy: Arc::new(SimEntropy::new(host_seed)),
            dataplane: Arc::new(SimDataplane::new()),
            driver: Arc::new(SimDriver::new(DriverType::Vm)),
            vmm: Arc::new(SimVmm::new(clock)),
            llm: Arc::new(SimLlm::new(Vec::new())),
            observation: Arc::new(SimObservationStore::single_peer(node_id)),
        };

        Ok(Host {
            name: format!("host-{index}"),
            _tempdir: tempdir,
            _store_path: store_path,
            intent,
            adapters,
        })
    }

    /// Dispatch to the matching per-invariant evaluator in
    /// [`crate::invariants::evaluators`]. Every invariant in the
    /// catalogue maps to exactly one evaluator; unknown variants cannot
    /// compile because the enum is exhaustive.
    ///
    /// `#[allow(clippy::too_many_lines)]`: the body is a pure
    /// `match` over `Invariant::ALL` — one arm per variant, with each
    /// arm's body being a single delegating call. Extracting the arms
    /// to a per-invariant helper would split the exhaustive match
    /// across two files without removing any logic. Documentation
    /// comments per arm push the line count over the 100-line lint
    /// threshold; the dispatch shape is the right one.
    #[allow(clippy::too_many_lines)]
    async fn evaluate(
        invariant: Invariant,
        seed: u64,
        hosts: &[Host],
        cluster: &SimObservationCluster,
    ) -> InvariantResult {
        // The harness guarantees `hosts` is non-empty via `DEFAULT_HOST_COUNT`;
        // the guard documents the invariant for the reader.
        if hosts.is_empty() {
            return InvariantResult {
                name: invariant.to_string(),
                status: InvariantStatus::Fail,
                tick: DEFAULT_TICK_BUDGET,
                host: "cluster".to_owned(),
                cause: Some("harness booted zero hosts — composition bug".to_owned()),
                trace_digest: crate::TraceDigest::default(),
                semantic_digest: crate::TraceDigest::default(),
                spec_trace: None,
            };
        }

        match invariant {
            Invariant::SimObservationLwwConverges => {
                evaluators::evaluate_sim_observation_lww(cluster).await
            }
            Invariant::ReplayEquivalenceProvisionRecord => {
                // workflow-primitive step 01-07 — graduates the slice-1
                // two-SimEntropy-transcripts placeholder into a real
                // journal replay driving the `WorkflowEngine` +
                // `SimJournalStore` through the three-run crash-resume
                // shape (ADR-0064 §3/§6). K4, on the `cargo dst` critical
                // path.
                evaluators::evaluate_replay_equivalence_provision_record(seed).await
            }
            Invariant::WorkflowJournalWriteOrdering => {
                evaluators::evaluate_workflow_journal_write_ordering(seed).await
            }
            Invariant::WorkflowExactlyOnceEffectOnResume => {
                evaluators::evaluate_workflow_exactly_once_effect_on_resume(seed).await
            }
            Invariant::WriteThroughOrdering => evaluators::evaluate_write_through_ordering().await,
            // phase-2-xdp-service-map Slice 08 (US-08; ASR-2.2-04). Drives the
            // typed `ServiceMapHydrator::reconcile` function directly via
            // `AnyReconciler::ServiceMapHydrator` dispatch; no I/O, no async.
            Invariant::HydratorEventuallyConverges => {
                crate::invariants::service_map_hydrator::evaluate_hydrator_eventually_converges()
            }
            // fix-exit-observer-running-gate step 01-05 (Solution 4).
            // Drives the live action_shim + exit_observer + SimDriver
            // + SimObservationStore wiring end-to-end across two
            // scenarios (happy path + May-2 degraded escalation) and
            // asserts the three-outcome disjunction for every
            // consumed `ExitEvent`. With Solution 1' (oneshot-gated
            // watcher emission) landed in steps 01-02 / 01-03, this
            // evaluator does NOT fire under the canonical flow — it
            // is the load-bearing structural defence against future
            // regressions.
            Invariant::ExitEventObservableOutcome => {
                crate::invariants::exit_event_observable_outcome::evaluate_exit_event_observable_outcome()
                    .await
            }
            // guest-stack-transparent-mtls-intercept BTR-1 — drive the real
            // StopAllocation + exit-observer contention schedule and require
            // one actual equal-timestamp LWW loss followed by one successful
            // fresh-read rebase, with terminal occurrence/event and cleanup
            // semantics pinned at the driven ports.
            Invariant::TerminalContentionConverges => {
                crate::invariants::terminal_contention::evaluate(seed).await
            }
            // workload-gc-absent-stale-allocs step 01-03. Two scenarios
            // drive end-to-end through SimIntentStore +
            // SimObservationStore + WorkloadLifecycle runtime stack;
            // assertions land at the
            // `ObservationStore::alloc_status_rows()` driven port
            // boundary. Closes #148 AC §1.3.
            Invariant::WorkloadGcOrphanConverges => {
                crate::invariants::workload_gc_absent_intent::evaluate_orphan_workload_converges_to_terminal_gc()
                    .await
            }
            Invariant::WorkloadGcResubmitCreatesFresh => {
                crate::invariants::workload_gc_absent_intent::evaluate_resubmit_after_gc_creates_fresh_alloc()
                    .await
            }
            // workflow-result-error-model step 04-02 (ADR-0065 §D4) — the DST
            // counterpart to NEW-5 (`workflow_budget_exhaustion_mints_terminal`).
            // Drives an always-transient workflow (a `ctx.run` step
            // returns `Err(StepError::Retryable)`) through the real
            // `WorkflowEngine` + `SimJournalStore`, advancing `SimClock` past
            // each backoff window via a concurrent ticker so the parked
            // re-drives fire, and asserts the engine re-drove up to
            // `WORKFLOW_RETRY_BUDGET` then MINTED `WorkflowStatus::Failed {
            // terminal: BudgetExhausted }` — the body authored no failure
            // (D4). Authored GREEN directly (the retry loop landed in 04-01).
            Invariant::WorkflowBudgetExhaustionMintsTerminal => {
                evaluators::evaluate_workflow_budget_exhaustion_mints_terminal(seed).await
            }
            // workflow-result-error-model ADR-0065 Amendment (2026-06-07)
            // Gap 2 — the DST counterpart to the per-step-policy acceptance.
            // Drives a workflow whose `ctx.run` step carries a non-default
            // `RunRetryPolicy` (max_attempts = N ≠ WORKFLOW_RETRY_BUDGET)
            // through the real `WorkflowEngine` + `SimJournalStore` and asserts
            // the engine re-drives exactly N times before minting
            // `BudgetExhausted` (the per-step policy governs), plus a companion
            // `max_duration` elapsed-window gate. Authored GREEN directly.
            Invariant::WorkflowPerStepRetryPolicyGovernsRedrive => {
                evaluators::evaluate_workflow_per_step_retry_policy_governs_redrive(seed).await
            }
            // workload-identity-manager step 01-07 (Slice 01 CAPSTONE;
            // ADR-0067 D9, O1 / K1) — the North-Star held-SVID convergence
            // invariant. Drives the REAL svid-lifecycle convergence loop (the
            // pure `SvidLifecycle` reconciler + the `issue_svid` / `drop_svid`
            // action-shim executors over `SimCa` + `SimObservationStore` +
            // `IdentityMgr`) through allocations churning Running↔Stopped and
            // asserts the held `BTreeMap` converges against the running set.
            // The evaluator body lives in
            // `crate::invariants::svid_running_set`; its teeth (a broken
            // executor fails the relation) + twin-run determinism are
            // exercised by the acceptance test at
            // `crates/overdrive-sim/tests/acceptance/identity_read_equivalence.rs`.
            Invariant::SvidRunningSetHoldsValidSvid => {
                crate::invariants::svid_running_set::evaluate_running_set_holds_valid_svid().await
            }
            Invariant::VmReclamationConverges => {
                crate::invariants::vm_reclamation::evaluate_vm_reclamation_converges().await
            }
            // public-ingress-gateway (ADR-0222).
            Invariant::GatewayApplicationGenerationLifecycleIsSafe => {
                crate::invariants::gateway_application::evaluate_generation_lifecycle_is_safe(seed)
                    .await
            }
            Invariant::GatewayApplicationShutdownConverges => {
                crate::invariants::gateway_application::evaluate_shutdown_converges(seed).await
            }
            // node-local-persistent-volume (GH #348).
            Invariant::VolumeSingleWriter => {
                crate::invariants::volume_launch::evaluate_single_writer(seed).await
            }
            Invariant::VolumeDataSurvivesRestart => {
                crate::invariants::volume_launch::evaluate_data_survives_restart(seed).await
            }
            Invariant::VolumeNoDrainFailureChargesBudget => {
                crate::invariants::volume_launch::evaluate_no_drain_failure_charges_budget(seed)
                    .await
            }
        }
    }
}

/// Build a `SimObservationCluster` mirroring the harness's host set.
/// The cluster has its own gossip router, so writes issued through
/// `cluster.peer(&id).write(...)` converge as tested in step 04-03.
/// Each host's single-peer `SimObservationStore` in its adapter bundle
/// is separate from the cluster — the cluster is constructed here
/// specifically to drive the `SimObservationLwwConverges` evaluator.
fn build_observation_cluster(hosts: &[Host]) -> SimObservationCluster {
    let peers: Vec<NodeId> = hosts.iter().filter_map(|h| NodeId::new(&h.name).ok()).collect();
    SimObservationStore::cluster_builder()
        .peers(peers)
        .gossip_delay(std::time::Duration::from_millis(10))
        .build()
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    //! Library-level unit tests — these are what cargo-mutants uses to
    //! kill mutations in this file. Integration-test-style assertions
    //! (the xtask subprocess tests) are explicitly excluded by
    //! `.mutants.toml` so mutation coverage must come from here.

    use super::*;

    #[test]
    fn invariant_status_as_str_is_pass_or_fail() {
        assert_eq!(InvariantStatus::Pass.as_str(), "pass");
        assert_eq!(InvariantStatus::Fail.as_str(), "fail");
    }

    #[test]
    fn run_report_is_green_reflects_failures_vector() {
        let green = RunReport {
            seed: 0,
            invariants: Vec::new(),
            wall_clock: Duration::ZERO,
            failures: Vec::new(),
        };
        assert!(green.is_green());

        let red = RunReport {
            seed: 0,
            invariants: Vec::new(),
            wall_clock: Duration::ZERO,
            failures: vec![Failure {
                invariant: "sim-observation-lww-converges".to_owned(),
                tick: 1,
                host: "host-0".to_owned(),
                cause: "boom".to_owned(),
            }],
        };
        assert!(!red.is_green());
    }

    #[test]
    fn default_catalogue_is_the_full_invariant_set() {
        let h = Harness::new();
        let cat = h.catalogue();
        assert_eq!(cat.len(), Invariant::ALL.len());
        assert_eq!(cat, Invariant::ALL.to_vec());
    }

    #[test]
    fn only_catalogue_is_the_single_requested_invariant() {
        let h = Harness::new().only(Invariant::SimObservationLwwConverges);
        let cat = h.catalogue();
        assert_eq!(cat, vec![Invariant::SimObservationLwwConverges]);
    }

    // Phase 01-05 (closes #174) GREEN: the three
    // backend-discovery-bridge evaluators landed; the prior
    // `#[should_panic(expected = "RED scaffold")]` downstream-fallout
    // guard (documented in `.claude/rules/testing.md` § "Downstream
    // fallout on pre-existing tests") is removed per the same
    // section's "removing the underlying todo!() / panic!() will fire
    // a different panic message, trip #[should_panic], and flag the
    // test for review at the moment the scaffold goes GREEN" handoff.
    #[test]
    fn run_boots_the_default_number_of_hosts_and_reports_every_invariant() {
        let report = Harness::new().run(42).expect("harness must compose");
        // One result per invariant in the default catalogue.
        assert_eq!(report.invariants.len(), Invariant::ALL.len());
        // Phase 1 stubs all pass — failures array empty.
        assert!(report.is_green());
        assert!(report.failures.is_empty());
        // Every invariant result carries a canonical name and a host.
        for (result, canonical) in report.invariants.iter().zip(Invariant::ALL.iter()) {
            assert_eq!(result.name, canonical.to_string());
            assert_eq!(result.status, InvariantStatus::Pass);
            assert!(!result.host.is_empty());
        }
        // Seed is echoed back verbatim.
        assert_eq!(report.seed, 42);
    }

    #[test]
    fn run_with_only_produces_one_invariant_result() {
        let report = Harness::new()
            .only(Invariant::SimObservationLwwConverges)
            .run(7)
            .expect("harness must compose");
        assert_eq!(report.invariants.len(), 1);
        assert_eq!(report.invariants[0].name, "sim-observation-lww-converges");
        assert_eq!(report.invariants[0].status, InvariantStatus::Pass);
    }

    #[test]
    fn build_hosts_produces_default_host_count_with_distinct_names() {
        let hosts = Harness::build_hosts(0).expect("build_hosts must succeed");
        assert_eq!(hosts.len(), DEFAULT_HOST_COUNT);
        let names: Vec<&str> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["host-0", "host-1", "host-2"]);
    }

    #[test]
    fn evaluator_failure_produces_a_corresponding_failure_entry() {
        // Synthesise a hand-crafted failure via a custom evaluation path.
        // The real evaluator always returns Pass in Phase 1, so we test
        // the `if result.status == Fail` branch by constructing a
        // RunReport directly.
        let fail = Failure {
            invariant: "sim-observation-lww-converges".to_owned(),
            tick: 42,
            host: "host-1".to_owned(),
            cause: "synthetic".to_owned(),
        };
        let report = RunReport {
            seed: 1,
            invariants: vec![InvariantResult {
                name: "sim-observation-lww-converges".to_owned(),
                status: InvariantStatus::Fail,
                tick: 42,
                host: "host-1".to_owned(),
                cause: Some("synthetic".to_owned()),
                trace_digest: crate::TraceDigest::default(),
                semantic_digest: crate::TraceDigest::default(),
                spec_trace: None,
            }],
            wall_clock: Duration::ZERO,
            failures: vec![fail.clone()],
        };
        assert!(!report.is_green());
        assert_eq!(report.failures, vec![fail]);
    }
}
