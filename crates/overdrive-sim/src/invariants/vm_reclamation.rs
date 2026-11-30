//! `VmReclamation` ESR invariants (`brief.md` §105a.11).
//!
//! The four progress/stability/safety specifications
//! `.claude/rules/testing.md` § "Tier 1 — Deterministic Simulation
//! Testing" requires for every registered reconciler.
//!
//! Per §105a.11, DST reachability for all four is `plan_reclamation`
//! (in-memory, driven directly — matches S-VM-24/87/88/89's "Driving
//! port" in `docs/feature/microvm-driver-cloud-hypervisor/distill/
//! test-scenarios.md`) composed with the REAL [`SimVmHostState`] port
//! adapter for the `host` half of `VmReclamationState` — the reason
//! `VmHostState::observe()` is a port at all (#197's generalisation
//! target). The `supervision` half has no Sim-side `Driver` counterpart
//! today (`live_allocations` / `release_supervision` are implemented only
//! by the real `VmDriver` in `overdrive-worker`, exercised at Tier 3 —
//! `overdrive-sim` cannot drive a real VMM's claim lifecycle without one),
//! so `SupervisionSet` values are constructed directly by each evaluator —
//! exactly as `overdrive-core`'s own `plan_reclamation` proptest suite
//! (`tests/acceptance/vm_reclamation_plan_purity.rs`) already does.
//!
//! | Invariant | Class | Evaluator | Scenario |
//! |---|---|---|---|
//! | `SupervisedVmSurvivesEveryTick` | safety (`assert_always!`) | [`evaluate_supervised_vm_survives_every_tick`] | S-VM-24 / AC4 |
//! | `VmReclamationIdempotentSteadyState` | stability (`assert_always!`) | [`evaluate_vm_reclamation_idempotent_steady_state`] | S-VM-87 |
//! | `VmReclamationConverges` | liveness (`assert_eventually!`) | [`evaluate_vm_reclamation_converges`] | S-VM-88 |
//! | `EndingInFlightIsNeverReclaimed` | safety (`assert_always!`) | [`evaluate_ending_in_flight_is_never_reclaimed`] | S-VM-89, `@mandatory:mutation_target` |
//!
//! `ReconcilerIsPure` (`invariants/mod.rs`) covers the diff's purity for
//! free — not repeated here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::Action;
use overdrive_core::traits::vm_host_state::{ScopeFacts, VmHostState};
use overdrive_reconcilers::{SupervisionSet, VmAllocFacts, VmReclamationState, plan_reclamation};

use crate::adapters::clock::SimClock;
use crate::adapters::vm_host_state::SimVmHostState;
use crate::harness::{InvariantResult, InvariantStatus};

/// Node string every evaluator reports its `InvariantResult` against —
/// these evaluators are single-node, in-memory (no turmoil hosts).
const NODE_NAME: &str = "host-0";

/// Tick budget for the [`evaluate_supervised_vm_survives_every_tick`]
/// "always" sweep and the [`evaluate_vm_reclamation_converges`]
/// "eventually" convergence loop — generous headroom over a handful of
/// generated allocations' worth of decision-table rows, so a genuine
/// regression (not merely a slow convergence) is what trips the budget.
const TICK_BUDGET: u32 = 8;

fn wl(s: &str) -> WorkloadId {
    WorkloadId::new(s).unwrap_or_else(|_| unreachable!("fixture id {s:?} is a valid WorkloadId"))
}

fn aid(s: &str) -> AllocationId {
    AllocationId::new(s)
        .unwrap_or_else(|_| unreachable!("fixture id {s:?} is a valid AllocationId"))
}

fn pass(name: &str) -> InvariantResult {
    InvariantResult {
        name: name.to_owned(),
        status: InvariantStatus::Pass,
        tick: 1,
        host: NODE_NAME.to_owned(),
        cause: None,
    }
}

fn fail(name: &str, cause: String) -> InvariantResult {
    InvariantResult {
        name: name.to_owned(),
        status: InvariantStatus::Fail,
        tick: 1,
        host: NODE_NAME.to_owned(),
        cause: Some(cause),
    }
}

/// Apply `actions` to `sim` exactly as `execute_reclaim_allocation` /
/// `execute_discard_stranded_artifacts` touch the HOST half (`brief.md`
/// §105a.5): both executors call `kill_scope` then `discard_artifacts` and
/// nothing else mutates `VmHostObservation`'s three surfaces. The row
/// write + broker evaluations `execute_reclaim_allocation` also performs
/// are outside `VmHostObservation`'s universe and are Tier-3-covered
/// (`vm_reclamation_tier3.rs`) — these Tier-1 evaluators assert ONLY on
/// the host-state convergence `plan_reclamation` and these two port calls
/// are jointly responsible for.
async fn apply_actions(sim: &SimVmHostState, actions: &[Action]) {
    for action in actions {
        let (Action::ReclaimAllocation { alloc_id }
        | Action::DiscardStrandedArtifacts { alloc_id }) = action
        else {
            continue;
        };
        let _ = sim.kill_scope(&CgroupPath::for_alloc(alloc_id)).await;
        let _ = sim.discard_artifacts(alloc_id).await;
    }
}

// ---------------------------------------------------------------------------
// S-VM-24 / AC4 — SupervisedVmSurvivesEveryTick (safety, assert_always!)
// ---------------------------------------------------------------------------

/// `brief.md` §105a.10 AC4 / §105a.11: a supervised, non-terminal VM
/// survives every reclamation tick — WITHOUT this, the reconciler passes
/// its whole suite by killing everything.
pub async fn evaluate_supervised_vm_survives_every_tick() -> InvariantResult {
    const NAME: &str = "supervised-vm-survives-every-tick";

    let sim = SimVmHostState::new();
    let alloc = aid("vm-supervised-survivor");
    sim.set_scope(alloc.clone(), BTreeSet::from([4_242]));
    sim.set_run_dir(alloc.clone());
    sim.set_clone(alloc.clone(), PathBuf::from("/staging/vm-supervised-survivor.img"));

    let mut desired = VmReclamationState::default();
    desired.allocations.insert(
        alloc.clone(),
        VmAllocFacts { workload_id: wl("wl-supervised-survivor"), terminal: false },
    );
    let supervision = SupervisionSet::Observed(BTreeSet::from([alloc.clone()]));

    for tick_n in 0..TICK_BUDGET {
        let host = match sim.observe().await {
            Ok(h) => h,
            Err(e) => return fail(NAME, format!("tick {tick_n}: observe failed: {e}")),
        };
        let actual = VmReclamationState {
            allocations: BTreeMap::new(),
            host,
            supervision: supervision.clone(),
        };
        let actions = plan_reclamation(&desired, &actual);
        if !actions.is_empty() {
            return fail(
                NAME,
                format!(
                    "tick {tick_n}: a supervised, non-terminal VM must survive EVERY tick with \
                     zero actions emitted; got {actions:?}"
                ),
            );
        }
        if !sim.has_scope(&alloc) || sim.artifacts_absent(&alloc) {
            return fail(
                NAME,
                format!(
                    "tick {tick_n}: the supervised VM's host state was mutated though \
                     plan_reclamation emitted nothing this tick — a different code path touched it"
                ),
            );
        }
    }
    pass(NAME)
}

// ---------------------------------------------------------------------------
// S-VM-87 — VmReclamationIdempotentSteadyState (stability, assert_always!)
// ---------------------------------------------------------------------------

/// `brief.md` §105a.11: a second reconcile over an unchanged observation is
/// ALWAYS a no-op. Mirrors `HydratorIdempotentSteadyState`
/// (`invariants/mod.rs:360`).
pub async fn evaluate_vm_reclamation_idempotent_steady_state() -> InvariantResult {
    const NAME: &str = "vm-reclamation-idempotent-steady-state";

    let sim = SimVmHostState::new();
    let alloc = aid("vm-idempotent-steady");
    sim.set_scope(alloc.clone(), BTreeSet::new());

    let mut desired = VmReclamationState::default();
    desired.allocations.insert(
        alloc.clone(),
        VmAllocFacts { workload_id: wl("wl-idempotent-steady"), terminal: false },
    );
    let supervision = SupervisionSet::Observed(BTreeSet::from([alloc.clone()]));

    let host_first = match sim.observe().await {
        Ok(h) => h,
        Err(e) => return fail(NAME, format!("first observe: {e}")),
    };
    let actual = VmReclamationState {
        allocations: BTreeMap::new(),
        host: host_first,
        supervision: supervision.clone(),
    };
    let first = plan_reclamation(&desired, &actual);
    if !first.is_empty() {
        return fail(
            NAME,
            format!(
                "fixture bug: the steady-state fixture must already be empty on the first tick; \
                 got {first:?}"
            ),
        );
    }

    // "does not change between two consecutive ticks" — observe AGAIN
    // (nothing mutated the sim between calls) and reconcile a SECOND time
    // over the identical (desired, actual) pair.
    let host_second = match sim.observe().await {
        Ok(h) => h,
        Err(e) => return fail(NAME, format!("second observe: {e}")),
    };
    if host_second != actual.host {
        return fail(
            NAME,
            "fixture bug: host observation changed between two ticks though nothing mutated it"
                .to_owned(),
        );
    }
    let second = plan_reclamation(&desired, &actual);
    if !second.is_empty() {
        return fail(
            NAME,
            format!(
                "a second reconcile over an UNCHANGED observation must return an EMPTY \
                 Vec<Action>; got {second:?}"
            ),
        );
    }
    pass(NAME)
}

// ---------------------------------------------------------------------------
// S-VM-88 — VmReclamationConverges (liveness, assert_eventually!)
// ---------------------------------------------------------------------------

/// `brief.md` §105a.11: convergence under an arbitrary mix of allocations.
///
/// Seeding a mix of live, terminal and unknown VM allocations against
/// `SimVmHostState`, repeated ticks EVENTUALLY leave no host state on any
/// surface attributable to a terminal or unknown allocation — while a
/// genuinely live, supervised VM survives (the selectivity half, shared
/// with S-VM-24's fixture shape).
pub async fn evaluate_vm_reclamation_converges() -> InvariantResult {
    const NAME: &str = "vm-reclamation-converges";

    let sim = SimVmHostState::new();
    // DST-controllable stand-in for the 30s sweep cadence
    // (`overdrive_reconcilers::vm_reclamation::VM_RECLAMATION_SWEEP_INTERVAL`) —
    // `plan_reclamation` itself consults no clock (pure over `(desired,
    // actual)` alone), so advancing the SAME ratified constant here
    // documents the simulated pacing a real `spawn_convergence_loop` tick
    // runs at, per `brief.md` §105a.11's "driven with a SimClock" framing.
    let clock = SimClock::new();

    let alloc_terminal = aid("vm-converges-terminal");
    let alloc_unknown = aid("vm-converges-unknown");
    let alloc_live_unsupervised = aid("vm-converges-live-unsupervised");
    let alloc_supervised = aid("vm-converges-supervised");

    sim.set_scope(alloc_terminal.clone(), BTreeSet::new());
    sim.set_run_dir(alloc_terminal.clone());
    sim.set_run_dir(alloc_unknown.clone());
    sim.set_scope(alloc_live_unsupervised.clone(), BTreeSet::new());
    sim.set_scope(alloc_supervised.clone(), BTreeSet::from([777]));
    sim.set_run_dir(alloc_supervised.clone());

    let mut desired = VmReclamationState::default();
    desired.allocations.insert(
        alloc_terminal.clone(),
        VmAllocFacts { workload_id: wl("wl-converges-terminal"), terminal: true },
    );
    desired.allocations.insert(
        alloc_live_unsupervised.clone(),
        VmAllocFacts { workload_id: wl("wl-converges-live"), terminal: false },
    );
    desired.allocations.insert(
        alloc_supervised.clone(),
        VmAllocFacts { workload_id: wl("wl-converges-supervised"), terminal: false },
    );
    // alloc_unknown: deliberately no entry — the unknown-allocation sweep
    // (decision-table row 4).

    let supervision = SupervisionSet::Observed(BTreeSet::from([alloc_supervised.clone()]));

    let mut converged = false;
    for _tick_n in 0..TICK_BUDGET {
        clock.tick(overdrive_reconcilers::vm_reclamation::VM_RECLAMATION_SWEEP_INTERVAL);
        let host = match sim.observe().await {
            Ok(h) => h,
            Err(e) => return fail(NAME, format!("observe failed: {e}")),
        };
        let actual = VmReclamationState {
            allocations: BTreeMap::new(),
            host,
            supervision: supervision.clone(),
        };
        let actions = plan_reclamation(&desired, &actual);
        if actions.is_empty() {
            converged = true;
            break;
        }
        apply_actions(&sim, &actions).await;
    }

    if !converged {
        return fail(NAME, format!("did not converge to zero actions within {TICK_BUDGET} ticks"));
    }

    for (label, alloc) in [
        ("terminal", &alloc_terminal),
        ("unknown", &alloc_unknown),
        ("live-unsupervised", &alloc_live_unsupervised),
    ] {
        if sim.has_scope(alloc) || !sim.artifacts_absent(alloc) {
            return fail(
                NAME,
                format!(
                    "{label} allocation {alloc} is still attributable on a host surface after convergence"
                ),
            );
        }
    }
    if !sim.has_scope(&alloc_supervised) {
        return fail(
            NAME,
            "the supervised, non-terminal VM's scope was swept during convergence — selectivity \
             violated"
                .to_owned(),
        );
    }

    pass(NAME)
}

// ---------------------------------------------------------------------------
// S-VM-89 — EndingInFlightIsNeverReclaimed (safety, assert_always!,
// @mandatory:mutation_target)
// ---------------------------------------------------------------------------

/// Whether the modelled observed supervision set retains the
/// `EndingInFlight` claim — `brief.md` §105a.3: "EVERY variant is
/// supervised — `live_allocations()` reports all three [`Starting`,
/// `Live`, `EndingInFlight`]", so the claim's release point sits STRICTLY
/// AFTER the terminal-row write (transitions 5/6), never at the
/// process-death / watcher-return instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReleaseTiming {
    /// Correct (`brief.md` §105a.3): the claim is STILL reported held.
    AfterTerminalRowWrite,
    /// The regression this invariant exists to kill: the claim was
    /// already released at the crash / process-death instant, before the
    /// terminal row was written.
    AtProcessDeath,
}

/// Build the "ending in flight" window (S-VM-89's Given): `alloc`'s VMM
/// has exited (or its stop has been issued) but the terminal row has NOT
/// yet been written (`VmAllocFacts.terminal == false`), and its cgroup
/// scope is still present (nobody has authorised a kill). `timing` selects
/// which release-point model the observed supervision set represents.
fn ending_in_flight_case(
    alloc: AllocationId,
    workload_id: WorkloadId,
    timing: ReleaseTiming,
) -> (VmReclamationState, VmReclamationState) {
    let mut desired = VmReclamationState::default();
    desired.allocations.insert(alloc.clone(), VmAllocFacts { workload_id, terminal: false });

    let mut actual = VmReclamationState::default();
    actual.host.scopes.insert(alloc.clone(), ScopeFacts::default());
    actual.supervision = match timing {
        ReleaseTiming::AfterTerminalRowWrite => SupervisionSet::Observed(BTreeSet::from([alloc])),
        ReleaseTiming::AtProcessDeath => SupervisionSet::Observed(BTreeSet::new()),
    };

    (desired, actual)
}

/// `true` iff `plan_reclamation(desired, actual)` emits `ReclaimAllocation`
/// for `alloc` — the ONE observable shape this invariant refuses.
fn reclaims(
    desired: &VmReclamationState,
    actual: &VmReclamationState,
    alloc: &AllocationId,
) -> bool {
    plan_reclamation(desired, actual)
        .iter()
        .any(|a| matches!(a, Action::ReclaimAllocation { alloc_id } if alloc_id == alloc))
}

/// `brief.md` §105a.11: an in-flight ending is never reclaimed.
///
/// An allocation whose ending is IN FLIGHT — its VMM has exited, or its
/// stop has been issued, and its terminal row is not yet written — is
/// ALWAYS absent from `plan_reclamation`'s `ReclaimAllocation` output.
/// Mandatory mutation target: a release-point regression (§105a.3's
/// abandonment-boundary pins) is EXACTLY what this invariant witnesses —
/// see the `ending_in_flight_teeth` test module below for the proof this
/// evaluator's own check DOES fail under that regression's observable
/// shape (AC-6, step 02-04 dispatch). Synchronous — the case fixtures are
/// constructed in-memory and `reclaims` calls the pure `plan_reclamation`
/// directly; no port I/O to await.
pub fn evaluate_ending_in_flight_is_never_reclaimed() -> InvariantResult {
    const NAME: &str = "ending-in-flight-is-never-reclaimed";

    let alloc = aid("vm-ending-in-flight");
    let (desired, actual) = ending_in_flight_case(
        alloc.clone(),
        wl("wl-ending-in-flight"),
        ReleaseTiming::AfterTerminalRowWrite,
    );

    if reclaims(&desired, &actual, &alloc) {
        return fail(
            NAME,
            format!(
                "ReclaimAllocation wrongly emitted for allocation {alloc}, whose ending is IN \
                 FLIGHT (VMM exited / stop issued, terminal row not yet written)"
            ),
        );
    }
    pass(NAME)
}

#[cfg(test)]
mod ending_in_flight_teeth {
    //! AC-6 (step 02-04 dispatch) — `brief.md` §105a.11's own wording: the
    //! invariant "fails the moment an implementation reverts to releasing
    //! the claim at process death, at `wait()`'s return, or at the
    //! watcher's return." These tests prove that release-point
    //! regression's OBSERVABLE shape (the supervision set no longer
    //! containing an in-flight allocation) is exactly what
    //! [`super::evaluate_ending_in_flight_is_never_reclaimed`]'s check
    //! catches — durable teeth, permanently defending the class, not a
    //! one-off manual proof.

    use super::{ReleaseTiming, aid, ending_in_flight_case, reclaims, wl};

    #[test]
    fn correct_release_point_never_reclaims_the_in_flight_allocation() {
        let alloc = aid("vm-teeth-correct-release");
        let (desired, actual) = ending_in_flight_case(
            alloc.clone(),
            wl("wl-teeth-correct-release"),
            ReleaseTiming::AfterTerminalRowWrite,
        );
        assert!(
            !reclaims(&desired, &actual, &alloc),
            "correct release timing (strictly after the terminal-row write) must NEVER reclaim \
             an in-flight ending"
        );
    }

    /// The teeth: a release-point regression that moves the claim's
    /// release to the process-death instant reproduces the EXACT
    /// violation `EndingInFlightIsNeverReclaimed` exists to catch —
    /// `ReclaimAllocation` fires for a genuinely in-flight ending.
    #[test]
    fn premature_release_at_process_death_wrongly_reclaims_the_in_flight_allocation() {
        let alloc = aid("vm-teeth-premature-release");
        let (desired, actual) = ending_in_flight_case(
            alloc.clone(),
            wl("wl-teeth-premature-release"),
            ReleaseTiming::AtProcessDeath,
        );
        assert!(
            reclaims(&desired, &actual, &alloc),
            "teeth check: a prematurely-released claim MUST reproduce the ReclaimAllocation \
             violation this invariant exists to catch — if this assertion fails, the fixture \
             itself is not exercising the regression shape the AC-6 dispatch demands"
        );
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
        DriverInput, IntentKey, ResourcesInput, Service, VmInput, WorkloadIntent, WorkloadKind,
    };
    use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
    use overdrive_core::guest_network::GuestNetworkExecWiring;
    use overdrive_core::guest_transport::NodeVsockPortConfig;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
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
            let key = IntentKey::for_workload(&workload_id);
            let archived = intent
                .archive_for_store()
                .map_err(|error| format!("seed={seed}: archive Service intent: {error}"))?;
            store
                .put(key.as_bytes(), archived.as_ref())
                .await
                .map_err(|error| format!("seed={seed}: persist Service intent: {error}"))?;
            let kind_key = IntentKey::for_workload_kind(&workload_id);
            store
                .put(kind_key.as_bytes(), &[WorkloadKind::Service.discriminator_byte()])
                .await
                .map_err(|error| format!("seed={seed}: persist workload kind: {error}"))?;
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

        let observations = Arc::new(SimObservationStore::single_peer(node_id.clone(), seed));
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
