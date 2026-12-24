//! `VmReclamation` ESR scenario (`brief.md` §105a.11) on the seeded timeline.
//!
//! `vm-reclamation-converges` carries two properties that fold into it (ADR-0393): a supervised,
//! non-terminal VM survives every sweep (a per-event safety check), and a sweep over the
//! converged, unchanged observation is a no-op (the post-convergence check).
//!
//! The plan is 1..=6 VM allocations, at least one not supervised, each landing at a seed-drawn
//! offset over a fault phase of four sweep intervals so some rows land after a sweep and need a
//! later one. A `vm-alloc` row seeds the host surfaces its category implies on the world's
//! [`SimVmHostState`] and the facts the reconciler reads:
//!
//! * `terminal` — scope and run directory present, `AllocState` terminal;
//! * `unknown` — run directory only, no allocation row at all (decision-table row 4);
//! * `live-unsupervised` — scope present, non-terminal, not in the supervision set;
//! * `supervised` — scope holding 1..=3 drawn pids, run directory, non-terminal, supervised.
//!
//! Per §105a.11 the owner is `plan_reclamation` (pure, driven directly — S-VM-88's driving port)
//! composed with the REAL `SimVmHostState` for the host half of `VmReclamationState` — the reason
//! `VmHostState::observe()` is a port. The supervision half has no Sim-side `Driver` counterpart
//! (`live_allocations` is implemented only by the real `VmDriver`, exercised at Tier 3), so the
//! `SupervisionSet` is built from the rows, as `overdrive-core`'s own `plan_reclamation` suite
//! does. One owner tick is one sweep, every `VM_RECLAMATION_SWEEP_INTERVAL`: observe, plan,
//! apply each action exactly as `execute_reclaim_allocation` / `execute_discard_stranded_artifacts`
//! touch the host half (`kill_scope`, then `discard_artifacts` only when the kill succeeded), observing
//! each result. The row
//! write and broker evaluations the executors also perform are outside `VmHostObservation`'s
//! universe and are Tier-3-covered (`vm_reclamation_tier3.rs`).
//!
//! Safety, after every row and sweep: no action names a supervised, non-terminal VM and its scope
//! and artifacts are intact (`brief.md` §105a.10 AC4). Liveness, from the `heal` row: the latest
//! sweep emitted no action and no host surface is attributable to a terminal, unknown or
//! live-unsupervised allocation. A sweep plans and applies every reclamation in one pass, so one
//! sweep reclaims what the last row seeded and a second observes the zero-action steady state;
//! `LIVENESS_BOUND_TICKS` leaves two more sweeps of headroom.
//!
//! # Fault class `vm-host-fault` (ADR-0394, ADR-0395)
//!
//! The rows `fault-vm-host-kill-scope-failure`, `fault-vm-host-discard-artifacts-failure` and
//! `fault-vm-host-observe-failure` queue `count` failures on the matching [`SimVmHostState`] call.
//! The sweep observes every apply result and every observe result instead of discarding them.
//! The owner contract (`overdrive_reconcilers::plan_reclamation`, a pure level-triggered plan
//! over the observed host, and the `VmHostState` port docs: a failing `kill_scope`,
//! `discard_artifacts` or `observe` changes nothing on the host) promises that a failed
//! reclamation is retried by a later sweep until the host is reclaimed, and that no sweep ever
//! names a supervised, non-terminal VM, whatever failed. An error is a violation only when no
//! scripted failure of its call is outstanding. The `heal` row empties the three queues
//! (`clear_scripted_failures`); the liveness bound then covers the sweep that reclaims what the
//! failures left and the sweep that observes the zero-action steady state.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::Action;
use overdrive_core::traits::vm_host_state::VmHostState;
use overdrive_reconcilers::vm_reclamation::VM_RECLAMATION_SWEEP_INTERVAL;
use overdrive_reconcilers::{SupervisionSet, VmAllocFacts, VmReclamationState, plan_reclamation};
use rand::{Rng as _, RngCore as _};

use serde::{Deserialize, Serialize};

use crate::adapters::clock::SimClock;
use crate::adapters::vm_host_state::SimVmHostState;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::HOST;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// The owner tick period: one reclamation sweep.
const SWEEP: Duration = VM_RECLAMATION_SWEEP_INTERVAL;
/// Sweeps the liveness check may consume after the `heal` row (see the module docs).
const LIVENESS_BOUND_TICKS: u64 = 4;
/// The fault phase: four sweep intervals, in whole milliseconds.
const FAULT_PHASE_MS: u64 = 120_000;
/// Allocations a plan holds.
const ALLOCATIONS: std::ops::RangeInclusive<usize> = 1..=6;
/// Pids a supervised VM's scope holds.
const PIDS: std::ops::RangeInclusive<usize> = 1..=3;
/// The fault classes the scenario declares: its world applies the reclamation plan through the
/// host port the class's hooks script.
const DECLARED: [FaultClass; 1] = [FaultClass::VmHostFault];
/// Most fault rows a plan holds for the class.
const FAULT_ROWS_MAX: usize = 4;
/// Most failures one fault row queues.
const MAX_QUEUED_FAILURES: u32 = 2;

/// What a `vm-alloc` row leaves on the host and in the reconciler's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Category {
    Terminal,
    Unknown,
    LiveUnsupervised,
    Supervised,
}

impl Category {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Unknown => "unknown",
            Self::LiveUnsupervised => "live-unsupervised",
            Self::Supervised => "supervised",
        }
    }
}

row_enum! {
    /// One row of the scenario's timeline.
    pub(crate) enum VmRow {
        /// A VM allocation appears on the host.
        VmAlloc {
            alloc: AllocationId,
            workload: WorkloadId,
            category: Category,
            pids: BTreeSet<u32>,
        } = "vm-alloc",
        /// Queue `count` failures for `kill_scope`.
        FaultVmHostKillScopeFailure { count: u32 } = "fault-vm-host-kill-scope-failure",
        /// Queue `count` failures for `discard_artifacts`.
        FaultVmHostDiscardArtifactsFailure { count: u32 } = "fault-vm-host-discard-artifacts-failure",
        /// Queue `count` failures for `observe`.
        FaultVmHostObserveFailure { count: u32 } = "fault-vm-host-observe-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run: the schedule file.
pub(crate) type VmPlan = TimelineFile<RunDraws, VmRow>;

/// Plan the scenario: a pure function of the seed (ADR-0392). Offsets and the runtime seed come
/// from `schedule`; counts, categories and pids from `workload`; ids from `ids`.
fn plan_vm(seed: RootSeed) -> VmPlan {
    let invariant = Invariant::VmReclamationConverges;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let count = workload.gen_range(ALLOCATIONS);
    let mut categories: Vec<Category> = (0..count)
        .map(|_| match workload.gen_range(0..4) {
            0 => Category::Terminal,
            1 => Category::Unknown,
            2 => Category::LiveUnsupervised,
            _ => Category::Supervised,
        })
        .collect();
    // At least one allocation has something to reclaim.
    if categories.iter().all(|category| *category == Category::Supervised) {
        categories[0] = Category::Terminal;
    }

    let mut taken = BTreeSet::new();
    let mut rows: Vec<VmRow> = categories
        .into_iter()
        .map(|category| {
            let suffix = loop {
                let candidate = ids.next_u32();
                if taken.insert(candidate) {
                    break candidate;
                }
            };
            let pids = if category == Category::Supervised {
                let wanted = workload.gen_range(PIDS);
                let mut pids = BTreeSet::new();
                while pids.len() < wanted {
                    pids.insert(workload.gen_range(100..=65_000));
                }
                pids
            } else {
                BTreeSet::new()
            };
            VmRow::VmAlloc {
                at_ms: schedule.gen_range(0..FAULT_PHASE_MS),
                alloc: AllocationId::new(&format!("vm-{suffix:08x}"))
                    .unwrap_or_else(|_| unreachable!("a hex suffix is a valid allocation id")),
                workload: WorkloadId::new(&format!("wl-{suffix:08x}"))
                    .unwrap_or_else(|_| unreachable!("a hex suffix is a valid workload id")),
                category,
                pids,
            }
        })
        .collect();
    let first_alloc_ms = rows.iter().map(crate::schedule::Row::at_ms).min().unwrap_or(0);
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        match chosen.class {
            FaultClass::VmHostFault => {
                for _ in 0..chosen.rows {
                    let at_ms = faults.gen_range(first_alloc_ms..FAULT_PHASE_MS);
                    let count = faults.gen_range(1..=MAX_QUEUED_FAILURES);
                    rows.push(match faults.gen_range(0..3) {
                        0 => VmRow::FaultVmHostKillScopeFailure { at_ms, count },
                        1 => VmRow::FaultVmHostDiscardArtifactsFailure { at_ms, count },
                        _ => VmRow::FaultVmHostObserveFailure { at_ms, count },
                    });
                }
            }
            FaultClass::GossipPartition
            | FaultClass::GossipLoss
            | FaultClass::GossipReorder
            | FaultClass::GossipStall
            | FaultClass::ObservationWriteFailure
            | FaultClass::ObservationReadFailure
            | FaultClass::ClockWallStepBack
            | FaultClass::DriverStopFailure
            | FaultClass::DriverStartRejection
            | FaultClass::DriverExit
            | FaultClass::VmmFault
            | FaultClass::JournalFsyncFailure
            | FaultClass::ViewStoreFsyncFailure
            | FaultClass::DataplaneUpdateFailure
            | FaultClass::VolumeBackingFault
            | FaultClass::GatewayFault => {
                unreachable!(
                    "{} does not declare {}",
                    "vm-reclamation-converges",
                    chosen.class.as_str()
                )
            }
        }
    }
    rows.push(VmRow::Heal { at_ms: FAULT_PHASE_MS });
    TimelineFile::planned(invariant, seed, draws, rows)
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

fn result_text(result: &std::io::Result<()>) -> String {
    result.as_ref().map_or_else(|error| format!("err({})", error.kind()), |()| "ok".to_owned())
}

/// The world: the production host-state port (`SimVmHostState`) under the pure planner.
struct VmWorld {
    clock: SimClock,
    host: SimVmHostState,
    pacer: TickPacer,
    desired: VmReclamationState,
    supervised: BTreeSet<AllocationId>,
    categories: BTreeMap<AllocationId, Category>,
    sweeps: u64,
    last_sweep_actions: Option<usize>,
    /// Scripted failures not yet observed, per call: an error with none outstanding is a defect.
    outstanding: Outstanding,
}

/// Failures scripted on the host and not yet seen by a call.
#[derive(Default)]
struct Outstanding {
    kill_scope: u32,
    discard_artifacts: u32,
    observe: u32,
}

/// Consume one outstanding scripted failure; `false` when none was scripted.
const fn consume(outstanding: &mut u32) -> bool {
    if *outstanding == 0 {
        return false;
    }
    *outstanding -= 1;
    true
}

impl VmWorld {
    fn build() -> Self {
        Self {
            clock: SimClock::new(),
            host: SimVmHostState::new(),
            pacer: TickPacer::new(SWEEP),
            desired: VmReclamationState::default(),
            supervised: BTreeSet::new(),
            categories: BTreeMap::new(),
            sweeps: 0,
            last_sweep_actions: None,
            outstanding: Outstanding::default(),
        }
    }

    /// The per-event safety property of every supervised, non-terminal VM: its scope and
    /// artifacts are present on the host.
    fn supervised_violation(&self) -> Option<String> {
        self.supervised.iter().find_map(|alloc| {
            (!self.host.has_scope(alloc) || self.host.artifacts_absent(alloc))
                .then(|| format!("the supervised VM {alloc}'s host state was mutated"))
        })
    }

    /// One sweep: observe the host, plan, apply each action and record the observed results.
    async fn sweep(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let host = match self.host.observe().await {
            Ok(host) => host,
            Err(error) if consume(&mut self.outstanding.observe) => {
                let ordinal = self.sweeps;
                self.sweeps += 1;
                self.last_sweep_actions = None;
                trace.scenario("sweep", format!("n={ordinal} observe=err({})", error.kind()));
                settle().await;
                return Ok(());
            }
            Err(error) => {
                return Err(violation(format!("observe failed with no fault armed: {error}")));
            }
        };
        let actual = VmReclamationState {
            allocations: BTreeMap::new(),
            host,
            supervision: SupervisionSet::Observed(self.supervised.clone()),
        };
        let actions = plan_reclamation(&self.desired, &actual);
        let ordinal = self.sweeps;
        self.sweeps += 1;
        trace.scenario("sweep", format!("n={ordinal} actions={}", actions.len()));

        for action in &actions {
            let (label, alloc_id) = match action {
                Action::ReclaimAllocation { alloc_id } => ("reclaim", alloc_id),
                Action::DiscardStrandedArtifacts { alloc_id } => ("discard-artifacts", alloc_id),
                _ => continue,
            };
            if self.supervised.contains(alloc_id) {
                return Err(violation(format!(
                    "sweep {ordinal}: a supervised, non-terminal VM must survive EVERY sweep; \
                     an action names {alloc_id}: {actions:?}"
                )));
            }
            // Both production executors discard artifacts only after the scope was killed: a
            // failed kill ends the reclaim before the discard (`action_shim/reclamation.rs`).
            let killed = self.host.kill_scope(&CgroupPath::for_alloc(alloc_id)).await;
            let discarded = match &killed {
                Ok(()) => Some(self.host.discard_artifacts(alloc_id).await),
                Err(_) => None,
            };
            let discard_text = discarded.as_ref().map_or_else(|| "skipped".to_owned(), result_text);
            trace.scenario(
                label,
                format!(
                    "alloc={alloc_id} kill-scope={} discard-artifacts={discard_text}",
                    result_text(&killed),
                ),
            );
            let unexplained = (killed.is_err() && !consume(&mut self.outstanding.kill_scope))
                || (discarded.as_ref().is_some_and(std::io::Result::is_err)
                    && !consume(&mut self.outstanding.discard_artifacts));
            if unexplained {
                return Err(violation(format!(
                    "sweep {ordinal}: reclaiming {alloc_id} failed with no fault armed: \
                     kill-scope={killed:?} discard-artifacts={discarded:?}"
                )));
            }
        }
        self.last_sweep_actions = Some(actions.len());
        settle().await;
        Ok(())
    }
}

impl TimelineWorld for VmWorld {
    type Row = VmRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = SWEEP;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    fn op(row: &VmRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &VmRow) -> Option<FaultClass> {
        match row {
            VmRow::FaultVmHostKillScopeFailure { .. }
            | VmRow::FaultVmHostDiscardArtifactsFailure { .. }
            | VmRow::FaultVmHostObserveFailure { .. } => Some(FaultClass::VmHostFault),
            VmRow::VmAlloc { .. } | VmRow::Heal { .. } => None,
        }
    }

    /// `vm-host-fault` clears through `clear_scripted_failures`: the three queues empty and the
    /// sweep calls behave as before the scripting.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::VmHostFault) {
            self.host.clear_scripted_failures();
            self.outstanding = Outstanding::default();
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, sweep) in self.pacer.steps(delta) {
            self.clock.tick(step);
            trace.advance(step);
            if sweep {
                self.sweep(trace).await?;
            }
        }
        Ok(())
    }

    async fn apply(&mut self, row: &VmRow, trace: &mut Trace) -> Result<(), Violation> {
        let (alloc, workload, category, pids) = match row {
            VmRow::VmAlloc { alloc, workload, category, pids, .. } => {
                (alloc, workload, category, pids)
            }
            VmRow::FaultVmHostKillScopeFailure { count, .. } => {
                for _ in 0..*count {
                    self.host.script_kill_scope_failure(std::io::ErrorKind::PermissionDenied);
                }
                self.outstanding.kill_scope += count;
                return Ok(());
            }
            VmRow::FaultVmHostDiscardArtifactsFailure { count, .. } => {
                for _ in 0..*count {
                    self.host
                        .script_discard_artifacts_failure(std::io::ErrorKind::PermissionDenied);
                }
                self.outstanding.discard_artifacts += count;
                return Ok(());
            }
            VmRow::FaultVmHostObserveFailure { count, .. } => {
                for _ in 0..*count {
                    self.host.script_observe_failure(std::io::ErrorKind::PermissionDenied);
                }
                self.outstanding.observe += count;
                return Ok(());
            }
            VmRow::Heal { .. } => return Ok(()),
        };
        match category {
            Category::Terminal => {
                self.host.set_scope(alloc.clone(), BTreeSet::new());
                self.host.set_run_dir(alloc.clone());
            }
            Category::Unknown => self.host.set_run_dir(alloc.clone()),
            Category::LiveUnsupervised => self.host.set_scope(alloc.clone(), BTreeSet::new()),
            Category::Supervised => {
                self.host.set_scope(alloc.clone(), pids.clone());
                self.host.set_run_dir(alloc.clone());
                self.supervised.insert(alloc.clone());
            }
        }
        if *category != Category::Unknown {
            self.desired.allocations.insert(
                alloc.clone(),
                VmAllocFacts {
                    workload_id: workload.clone(),
                    terminal: *category == Category::Terminal,
                },
            );
        }
        self.categories.insert(alloc.clone(), *category);
        self.last_sweep_actions = None;
        trace.scenario(
            "vm-alloc",
            format!(
                "alloc={alloc} workload={workload} category={} pids=[{}]",
                category.as_str(),
                pids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")
            ),
        );
        Ok(())
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        self.supervised_violation().map_or(Ok(()), |cause| Err(violation(cause)))
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        if self.last_sweep_actions != Some(0) {
            return Err(violation(format!(
                "no sweep over the converged, unchanged observation emitted an EMPTY \
                 Vec<Action> yet; the latest sweep emitted {:?}",
                self.last_sweep_actions
            )));
        }
        for (alloc, category) in &self.categories {
            let reclaimed = !self.host.has_scope(alloc) && self.host.artifacts_absent(alloc);
            match category {
                Category::Supervised if !self.host.has_scope(alloc) => {
                    return Err(violation(format!(
                        "the supervised, non-terminal VM {alloc}'s scope was swept during \
                         convergence — selectivity violated"
                    )));
                }
                Category::Supervised => {}
                other if !reclaimed => {
                    return Err(violation(format!(
                        "{} allocation {alloc} is still attributable on a host surface after \
                         convergence",
                        other.as_str()
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        self.categories
            .keys()
            .map(|alloc| {
                format!(
                    "alloc={alloc} scope={} run-dir={}",
                    self.host.has_scope(alloc),
                    !self.host.artifacts_absent(alloc)
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `vm-reclamation-converges` on the timeline driver.
pub(crate) struct VmReclamationScenario;

impl TimelineScenario for VmReclamationScenario {
    type Plan = VmPlan;

    fn plan(seed: RootSeed) -> VmPlan {
        plan_vm(seed)
    }

    async fn execute(plan: &VmPlan) -> Execution {
        let name = Invariant::VmReclamationConverges.as_canonical();
        run_world(name, async { Ok(VmWorld::build()) }, &plan.row).await
    }
}

#[cfg(all(test, feature = "integration-tests"))]
mod service_vm_boot_redrive {
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use overdrive_control_plane::dataplane_config::DataplaneConfig;
    use overdrive_control_plane::{NodeAdapters, ServerConfig, run_server_with_obs_and_driver};
    use overdrive_core::aggregate::{
        DriverInput, ResourcesInput, Service, VmInput, WorkloadIntent, WorkloadKind,
    };
    use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
    use overdrive_core::guest_network::GuestNetworkExecWiring;
    use overdrive_core::guest_transport::NodeVsockPortConfig;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::testing::workload::declare_workload;
    use overdrive_core::traits::driver::{Driver, DriverType};
    use overdrive_core::traits::intent_store::IntentStore;
    use overdrive_core::traits::observation_store::{
        AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
    };
    use overdrive_core::traits::vm_host_state::VmHostState;
    use overdrive_core::wall_clock::UnixInstant;
    use overdrive_store_local::LocalIntentStore;

    use crate::adapters::clock::SimClock;
    use crate::adapters::dataplane::SimDataplane;
    use crate::adapters::driver::SimDriver;
    use crate::adapters::guest_network::SimSharedGuestNetworkOwner;
    use crate::adapters::observation_store::SimObservationStore;
    use crate::adapters::vm_host_state::SimVmHostState;
    use crate::adapters::{
        SimCgroupFs, SimDataplaneComposer, SimGuestDnsFactory, SimKek, SimMtlsIntercept,
    };

    const FIRST_GUEST_LEASE: std::net::Ipv4Addr = std::net::Ipv4Addr::new(100, 95, 0, 2);

    #[allow(
        clippy::too_many_lines,
        reason = "one seeded production-boot path keeps the persisted Service, VM host state, and replacement lease together"
    )]
    async fn run_service_vm_reclaim(seed: u64) -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|error| format!("seed={seed}: tempdir: {error}"))?;
        let data_dir = root.path().join("data");
        let operator_config_dir = root.path().join("config");
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| format!("seed={seed}: data dir: {error}"))?;
        std::fs::create_dir_all(&operator_config_dir)
            .map_err(|error| format!("seed={seed}: config dir: {error}"))?;

        let node_id =
            NodeId::new("local").map_err(|error| format!("seed={seed}: node: {error}"))?;
        let workload_id = WorkloadId::new(&format!("service-vm-{seed:016x}"))
            .map_err(|error| format!("seed={seed}: workload id: {error}"))?;
        let old_alloc = AllocationId::new(&format!("service-vm-old-{seed:016x}"))
            .map_err(|error| format!("seed={seed}: allocation id: {error}"))?;
        let old_guest = FIRST_GUEST_LEASE;
        let service = Service::from_submit(ServiceSpecInput {
            id: workload_id.to_string(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/bin/serve".to_owned(),
                args: Vec::new(),
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: Vec::new(),
            readiness_probes: Vec::new(),
            liveness_probes: Vec::new(),
        })
        .map_err(|error| format!("seed={seed}: Service spec: {error}"))?;
        let intent = WorkloadIntent::Service(service);
        let intent_redb_path = data_dir.join("intent.redb");
        {
            let store = Arc::new(
                LocalIntentStore::open(&intent_redb_path)
                    .map_err(|error| format!("seed={seed}: open intent store: {error}"))?,
            );
            declare_workload(&*store, &intent).await;
            let allocator = overdrive_control_plane::test_default_allocator(
                Arc::clone(&store) as Arc<dyn IntentStore>
            );
            let digest = intent
                .spec_digest()
                .map_err(|error| format!("seed={seed}: Service digest: {error}"))?;
            allocator
                .lock()
                .await
                .allocate(*digest.as_bytes())
                .await
                .map_err(|error| format!("seed={seed}: persist Service VIP: {error}"))?;
        }

        let observations = Arc::new(SimObservationStore::single_peer(node_id.clone()));
        let old_row = AllocStatusRow {
            alloc_id: old_alloc.clone(),
            workload_id: workload_id.clone(),
            node_id: node_id.clone(),
            state: AllocState::Running,
            updated_at: LogicalTimestamp { counter: 1, writer: node_id.clone() },
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1))),
            workload_addr: Some(old_guest),
            last_terminated: None,
            restart_count: 0,
        };
        observations
            .write_alloc_lifecycle(old_row, TransitionSource::Driver(DriverType::Vm))
            .await
            .map_err(|error| format!("seed={seed}: seed Running Service row: {error}"))?;

        let vm_host = Arc::new(SimVmHostState::new());
        vm_host.set_scope(old_alloc.clone(), BTreeSet::from([4242]));
        vm_host.set_run_dir(old_alloc.clone());
        vm_host.set_clone(
            old_alloc.clone(),
            PathBuf::from(format!("/var/lib/overdrive/vm-clones/{old_alloc}.img")),
        );

        // The fresh SimDriver has no live claim. This is the process-loss
        // state: the durable Service intent and Running row remain while the
        // previous process's VM-exclusive host surfaces are still present.
        let clock = Arc::new(SimClock::new());
        let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
        let shared_owner =
            Arc::new(SimSharedGuestNetworkOwner::with_sweep_host_state(vm_host.as_ref().clone()));
        let mut config = ServerConfig::new();
        config.bind = "127.0.0.1:0"
            .parse()
            .map_err(|error| format!("seed={seed}: loopback bind: {error}"))?;
        config.data_dir.clone_from(&data_dir);
        config.operator_config_dir.clone_from(&operator_config_dir);
        config.tick_cadence = Duration::from_millis(10);
        config.dataplane =
            Some(DataplaneConfig { client_iface: "lo".to_owned(), backend_iface: "lo".to_owned() });
        config.vsock_ports = NodeVsockPortConfig::kernel_assigned();
        // NO-OVERRIDE-SEAMS / STORES-IN (ADR-0219): the host bundle's boot
        // group over this data_dir (its stores reopen the intent file the
        // seeding block above closed), with every simulated edge replaced by
        // name: the clock, the observation store, the VM host state, the
        // dataplane, the intercept and the guest DNS.
        let mut boot = NodeAdapters::host(
            &config,
            Arc::new(SimCgroupFs::new()),
            Arc::new(SimKek::for_boot()),
            1_048_576,
        )
        .map_err(|error| format!("seed={seed}: host bundle: {error}"))?
        .boot;
        boot.clock = clock.clone();
        boot.observation = Arc::clone(&observations) as Arc<dyn ObservationStore>;
        boot.vm_host_state = vm_host.clone() as Arc<dyn VmHostState>;
        boot.dataplane = Arc::new(SimDataplaneComposer::new(
            Arc::new(SimDataplane::new()),
            std::net::Ipv4Addr::LOCALHOST,
        ));
        boot.mtls.intercept = Arc::new(SimMtlsIntercept::new());
        boot.guest_dns = Arc::new(SimGuestDnsFactory::default());
        let wiring = GuestNetworkExecWiring::new(clock.clone());
        let handle = run_server_with_obs_and_driver(
            config,
            boot,
            driver.clone() as Arc<dyn Driver>,
            shared_owner,
            wiring,
        )
        .await
        .map_err(|error| format!("seed={seed}: fresh production boot: {error}"))?;

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut replacement = None;
        while Instant::now() < deadline {
            let rows = observations
                .alloc_status_rows()
                .await
                .map_err(|error| format!("seed={seed}: observe allocation rows: {error}"))?;
            replacement = rows.into_iter().find(|row| {
                row.workload_id == workload_id
                    && row.alloc_id != old_alloc
                    && row.state == AllocState::Running
            });
            if replacement.is_some() {
                break;
            }
            clock.tick(Duration::from_millis(10));
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        let prior_after_boot = observations.latest_alloc_status(&old_alloc);
        let prior_reclaimed = prior_after_boot.as_ref().is_some_and(|row| {
            row.state == AllocState::Terminated
                && matches!(
                    &row.reason,
                    Some(overdrive_core::transition_reason::TransitionReason::Stopped {
                        by: overdrive_core::transition_reason::StoppedBy::PlatformReclaimed
                    })
                )
        });
        let replacement_admitted = replacement.as_ref().is_some_and(|row| {
            row.workload_addr == Some(FIRST_GUEST_LEASE)
                && row.kind == WorkloadKind::Service
                && row.state == AllocState::Running
        });
        let result = if prior_reclaimed
            && replacement_admitted
            && !vm_host.has_scope(&old_alloc)
            && vm_host.artifacts_absent(&old_alloc)
        {
            Ok(())
        } else {
            Err(format!(
                "seed={seed}: expected the fresh boot to write the Service predecessor's \
                 PlatformReclaimed ending, remove its VM host surfaces, and admit a new \
                 allocation at {FIRST_GUEST_LEASE}; prior={prior_after_boot:?}, \
                 replacement={replacement:?}, host={:?}",
                vm_host.observe().await
            ))
        };
        handle
            .shutdown(Duration::from_secs(5))
            .await
            .map_err(|error| format!("seed={seed}: clean simulated boot shutdown: {error}"))?;
        result
    }

    /// Outcome anchor: S-ND295-13C's first replacement lease after killed-mode boot.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    #[allow(
        clippy::doc_markdown,
        reason = "the required Contract Shape declaration uses an exact parser token"
    )]
    async fn a_service_vm_running_before_process_loss_is_reclaimed_and_replaced_after_boot() {
        const SEED: u64 = 0;
        let result = run_service_vm_reclaim(SEED).await;
        assert!(result.is_ok(), "seed={SEED}: {result:?}");
    }
}
