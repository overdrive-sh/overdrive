//! DST invariant catalogue.
//!
//! The [`Invariant`] enum is the canonical name source for `--only <NAME>`
//! on `cargo dst` and for every invariant entry in
//! `target/dst/summary.json`. `Display` emits kebab-case, lowercase;
//! [`FromStr`] accepts any ASCII-case spelling of a canonical name. A name
//! printed by the harness MUST round-trip losslessly through
//! `FromStr → Display`.
//!
//! The catalogue holds only the timeline scenarios (ADR-0393).

#![allow(clippy::missing_errors_doc)]

use std::fmt::{self, Display};
use std::str::FromStr;

pub(crate) mod serve_ports {
    use std::collections::BTreeMap;
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use overdrive_control_plane::guest_network::{GuestAddressPool, SharedGuestNetworkOwner as _};
    use overdrive_core::guest_network::{
        GuestNetworkExecGate, GuestNetworkExecSupervisor, GuestNetworkExecWiring,
    };
    use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
    use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};

    use crate::adapters::clock::SimClock;
    use crate::adapters::guest_network::SimSharedGuestNetworkOwner;
    use crate::adapters::mtls_enforcement::SimMtlsEnforcement;
    use crate::adapters::{SimIdentityRead, SimMtlsIntercept, SimMtlsResolve};

    pub fn worker(
        clock: Arc<SimClock>,
    ) -> Arc<overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker> {
        let enforcement: Arc<dyn MtlsEnforcement> = Arc::new(SimMtlsEnforcement::new(
            Arc::new(SimIdentityRead::new(BTreeMap::new(), None)),
            MtlsLimits::default(),
            Arc::new(crate::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        ));
        let resolve: Arc<dyn MtlsResolve> =
            Arc::new(SimMtlsResolve::new(BTreeMap::new(), MtlsResolution::NonMesh));
        let intercept: Arc<dyn overdrive_worker::mtls_intercept_port::MtlsIntercept> =
            Arc::new(SimMtlsIntercept::new());
        Arc::new(overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker::new(
            enforcement,
            resolve,
            clock,
            intercept,
        ))
    }

    pub fn owner() -> Arc<SimSharedGuestNetworkOwner> {
        Arc::new(SimSharedGuestNetworkOwner::default())
    }

    /// The VM-path composition a convergence-driven invariant boots over: the
    /// mTLS worker started over the sim, the shared guest-network owner
    /// converged (so `AppState::new` copies its bound flow ports), and the EXEC
    /// gate opened after boot. The owner is also the `GuestNetworkProvisioner`
    /// the guest-network convergence seam is driven with.
    pub struct VmComposition {
        pub worker: Arc<overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker>,
        pub owner: Arc<SimSharedGuestNetworkOwner>,
        pub gate: Arc<GuestNetworkExecGate>,
        pub pool: Arc<GuestAddressPool>,
        _supervisor: Arc<GuestNetworkExecSupervisor>,
    }

    impl VmComposition {
        pub async fn boot(clock: Arc<SimClock>) -> Result<Self, String> {
            let worker = worker(Arc::clone(&clock));
            worker
                .start_shared_owner()
                .await
                .map_err(|e| format!("shared mTLS owner start: {e:?}"))?;
            let owner = owner();
            owner.converge_shared().await.map_err(|e| format!("shared owner converge: {e:?}"))?;
            let wiring = GuestNetworkExecWiring::new(clock);
            let gate = wiring.gate();
            let supervisor = wiring.supervisor();
            if !supervisor.open_after_boot() {
                return Err("the EXEC gate did not leave BootClosed".to_owned());
            }
            Ok(Self { worker, owner, gate, pool: pool(), _supervisor: supervisor })
        }
    }

    #[allow(clippy::expect_used, reason = "the fixture parses one checked-in static guest prefix")]
    pub fn pool() -> Arc<GuestAddressPool> {
        Arc::new(GuestAddressPool::new(
            "100.95.0.0/16".parse().expect("static guest prefix"),
            Ipv4Addr::new(100, 95, 0, 1),
            Arc::new(crate::adapters::entropy::SimEntropy::new(0x295)),
        ))
    }
}

pub mod evaluators;
// The production owner stack (reconciler runtime, action shim state, `SimObservationStore`,
// `SimDriver`) the convergence scenarios drive, over in-memory stores and the world's clock.
pub(crate) mod owner_stack;
// netns-density-295 S-ND295-13 — production-composed boot ordering over the
// same injected SimVmHostState and the actual shared-owner sweep port call.
pub mod netns_density_boot_order;
// guest-network-activation-bound (ADR-0380) — seeded progress, no-spin and
// no-lost-wake evidence over the production shim and the sim owner.
pub mod guest_activation_bound;
// phase-2-xdp-service-map Slice 08 (ADR-0042). Hosts the
// `HydratorEventuallyConverges` scenario, which also asserts the
// idempotent steady state after convergence.
pub mod service_map_hydrator;
// fix-exit-observer-running-gate step 01-05 (Solution 4). The
// `ExitEventObservableOutcome` invariant pins the post-condition
// that every `ExitEvent` consumed by the worker `exit_observer`
// produces at least one of (a) an obs row write with state ∈
// {Failed, Terminated}, (b) a degraded `LifecycleEvent` carrying
// `TransitionReason::DriverInternalError`, or (c) a structured
// `tracing::error!` naming the alloc. Closes the gap predecessor
// RCA `fix-exit-observer-write-retry/deliver/rca.md:107-109`
// named and `docs/evolution/2026-05-02-fix-exit-observer-write-
// retry.md:64` left open. Outcome (b) is reached through the scenario's
// observation-write-failure fault rows.
pub mod exit_event_observable_outcome;
// guest-stack-transparent-mtls-intercept BTR-1. The
// `TerminalContentionConverges` invariant drives the production
// `Action::StopAllocation` and real exit observer against a shared
// `SimDriver` + `SimObservationStore`, injects the exit between the Stop
// arm's first read and compound write, observes the actual equal-timestamp
// LWW loss, and pins the one-rebase terminal/cleanup convergence contract.
pub mod terminal_contention;
// workload-gc-absent-stale-allocs step 01-03. Two DST scenarios
// pinning the GC reconciler arm convergence + resubmit-after-GC
// race: (1) `WorkloadGcOrphanConverges` — Submit Job(X), drain to
// Running, IntentStore::delete("jobs/X"), drive ≤3 ticks, assert
// every alloc reaches a terminal state with `terminal == Some(
// Stopped { by: SystemGc })` AND no fresh alloc placed; (2)
// `WorkloadGcResubmitCreatesFresh` — continues from quiescent
// orphan state, resubmits Job(X), drives ≤5 ticks, asserts ≥1
// fresh alloc reaches Running with `alloc_id != original` AND
// the original alloc's `SystemGc` terminal stamp is durable.
// Closes #148 AC §1.3.
pub mod workload_gc_absent_intent;

// restart-history-across-replacement Gate G-1 (trajectory clauses). The
// `TeardownTrajectoryOrdered` invariant drives the production `WorkloadLifecycle` teardown through
// the `delete_workload` handler, the action shim and the exit observer, and pins the head phase
// order, that a deleting workload mints nothing, and that completion sits over terminal rows.
pub mod teardown_trajectory;

/// The workflow durability scenarios on the timeline driver.
pub mod workflow_timeline;

/// The view-store write-through ordering scenario on the timeline driver.
pub mod view_write_through;

// workload-identity-manager step 01-07 (Slice 01 CAPSTONE; ADR-0067 D9,
// O1 / K1). The North-Star held-SVID convergence invariant — drives the
// REAL svid-lifecycle convergence loop (the pure `SvidLifecycle` reconciler
// + the `issue_svid` / `drop_svid` action-shim executors over `SimCa` +
// `SimObservationStore` + `IdentityMgr`) through allocations churning
// Running↔Stopped, asserting eventually every Running alloc holds a valid
// SVID (K1/O1) and no Stopped alloc holds one (K2/O2). The evaluator (the
// healthy North-Star path) lives in
// `crate::invariants::svid_running_set::evaluate_running_set_holds_valid_svid`;
// its teeth (a deliberately-broken executor fails the relation) + twin-run
// determinism are exercised by the acceptance test at
// `crates/overdrive-sim/tests/acceptance/identity_read_equivalence.rs`.
pub mod svid_running_set;

// microvm-driver-cloud-hypervisor step 02-04 (ADR-0083 §D7, brief.md
// §105a.11, GH #42). Four ESR invariants for the `VmReclamation`
// reconciler: `SupervisedVmSurvivesEveryTick` (S-VM-24 / AC4),
// `VmReclamationIdempotentSteadyState` (S-VM-87),
// `VmReclamationConverges` (S-VM-88), `EndingInFlightIsNeverReclaimed`
// (S-VM-89). All four drive `plan_reclamation` directly against a REAL
// `SimVmHostState`; the evaluator bodies live in
// `crate::invariants::vm_reclamation`.
pub mod vm_reclamation;

// public-ingress-gateway (ADR-0222) — the two Gateway Application lifecycle
// invariants. They drive the real `GatewayApplicationOwner` through
// `GatewayRouteCommands`, `GatewayStatusReads`, `GatewayBuilder::start` and
// `GatewayHandle::shutdown`;
// the scenarios live in `crate::invariants::gateway_application`.
pub mod gateway_application;

// node-local-persistent-volume (GH #348, ADR-0317, ADR-0318) — the three seeded
// volume launch invariants of the feature delta (`single_writer`,
// `data_survives_restart`, `no_drain_failure_charges_budget`). They drive the real
// `VmDriver::start` launch path over `SimVmm`, `SimClock` and `SimVolumeBacking`
// fault injection; the scenarios live in `crate::invariants::volume_launch`.
pub mod volume_launch;

/// Catalogue of invariants the DST harness evaluates.
///
/// Each variant name IS the canonical name printed in both green
/// progress lines and red failure output. `--only <NAME>` resolves
/// against this enum via [`FromStr`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Invariant {
    /// LWW convergence across a `SimObservationStore` cluster under
    /// arbitrary seeded delivery orders reaches the same row set on
    /// every peer.
    SimObservationLwwConverges,
    /// workflow-primitive step 01-07 (graduates the slice-1
    /// `ReplayEquivalentEmptyWorkflow` placeholder; ADR-0064 §3/§6, K4 —
    /// the load-bearing KPI on the `cargo dst` critical path). A seeded
    /// timeline over the real `WorkflowEngine` + `SimJournalStore`: one
    /// instance of each provision-record shape (plain, sleeping, waiting for
    /// a signal) plus drawn extras, with engine restarts placed before a
    /// start, inside a sleep window, while blocked on the absent signal,
    /// after the signal and after the terminal. The same start and signal
    /// rows also run on a fault-free, restart-free reference execution; each
    /// instance's journal kind sequence, recorded step contents, sleep
    /// deadline, effects, emitted actions and terminal equal the
    /// reference's, and every journal is a prefix of its reference journal
    /// throughout. The scenario body lives in
    /// `crate::invariants::workflow_timeline`.
    ReplayEquivalenceProvisionRecord,
    /// reconciler-memory-redb step 01-07 — always invariant.
    /// Under `SimViewStore::inject_fsync_failure`, a failed `write_through`
    /// at the `ViewStore` port leaves the `bulk_load`ed view of its target
    /// exactly as the last successful write left it (nothing partial, nothing
    /// from the failed write). The seeded timeline opens one or two fsync
    /// failure windows with at least one write inside each; a window is closed
    /// by `heal` or by the next window, and the failed writes are then
    /// re-applied and become the loaded views. This is the port-level
    /// contract the runtime's fsync-then-memory ordering (ADR-0035 §5)
    /// depends on; the runtime-level ordering is covered by
    /// `reconciler_runtime_view_store::runtime_writes_through_before_in_memory_update`.
    /// The scenario body lives in `crate::invariants::view_write_through`.
    WriteThroughOrdering,

    /// phase-2-xdp-service-map per ADR-0042 and
    /// architecture.md § 8 *ESR pair*. Eventual: from a cold start
    /// (nothing programmed) for each of three fixed service shapes
    /// (remote-only, all-mesh, mixed mesh + remote), repeated reconcile
    /// ticks drive the programmed fingerprint (the hydrator's `actual`)
    /// to the desired survivor-set fingerprint. The invariant does not
    /// sweep arbitrary `service_backends` rows or starting BPF map
    /// state, and fabricates no `Completed` receipt.
    HydratorEventuallyConverges,

    /// fix-exit-observer-running-gate step 01-05 (Solution 4) —
    /// eventually invariant. For every `ExitEvent` consumed by the
    /// worker `exit_observer::run_with_retry → handle_exit_event`,
    /// at least one of:
    ///   (a) an obs row write of `AllocStatusRow{state ∈ {Failed,
    ///       Terminated}}` for the same `alloc_id`,
    ///   (b) a degraded `LifecycleEvent` broadcast carrying
    ///       `TransitionReason::DriverInternalError` (May-2
    ///       escalation path),
    ///   (c) a structured `tracing::error!` log naming the
    ///       `alloc_id` and the underlying error
    /// is produced. Closes the gap predecessor RCA
    /// `fix-exit-observer-write-retry/deliver/rca.md:107-109`
    /// named and `docs/evolution/2026-05-02-fix-exit-observer-
    /// write-retry.md:64` left open. With Solution 1' landed in
    /// steps 01-02 / 01-03, the invariant does NOT fire under the
    /// canonical flow — its load-bearing role is preventing
    /// future regressions through any emission path that bypasses
    /// the gate. The evaluator body lives in
    /// `crate::invariants::exit_event_observable_outcome`.
    ExitEventObservableOutcome,

    /// guest-stack-transparent-mtls-intercept BTR-1 — eventually + bounded
    /// safety invariant. A production-reachable intentional-stop exit wins
    /// between `Action::StopAllocation`'s first fresh read and compound
    /// write. The first Stop proposal loses the real equal-timestamp LWW
    /// comparison, the second proposal rebases exactly once and becomes the
    /// authoritative operator terminal, only accepted writes append
    /// occurrences/broadcast events, and driver supervision plus the local
    /// route are released within the fixed bound. The evaluator drives the
    /// real action shim and real exit observer over `SimDriver` and
    /// `SimObservationStore`; its ordering decorator never authors a row.
    TerminalContentionConverges,

    /// workload-gc-absent-stale-allocs step 01-03 — eventually
    /// invariant. After `IntentStore::delete("jobs/X")` removes
    /// the desired Job, every non-terminal `AllocStatusRow` for
    /// `workload_id == X` reaches a terminal state within 3 ticks
    /// AND carries `terminal == Some(TerminalCondition::Stopped {
    /// by: StoppedBy::SystemGc })` AND no fresh allocation is
    /// placed for X while intent stays absent. Drives end-to-end
    /// through `SimIntentStore` + `SimObservationStore` +
    /// `WorkloadLifecycle` runtime stack — entry through the
    /// `submit` / `tick` harness driving ports, assertions on
    /// `ObservationStore::alloc_status_rows()` (driven port
    /// boundary). The evaluator body lives in
    /// `crate::invariants::workload_gc_absent_intent`. Closes
    /// #148 AC §1.3.
    WorkloadGcOrphanConverges,

    /// workload-gc-absent-stale-allocs step 01-03 — eventually +
    /// always invariant. Continues from
    /// `WorkloadGcOrphanConverges`'s quiescent state: resubmits
    /// `Job(id=X)` to intent, drives ≤5 ticks, asserts (a) ≥1
    /// alloc reaches Running with a fresh `alloc_id` distinct
    /// from the original GC'd row's `alloc_id` (durable
    /// distinctness — the GC'd row is not resurrected) AND (b)
    /// the original alloc's `terminal` field stays
    /// `Some(Stopped { by: SystemGc })` for every tick after
    /// resubmit (the `SystemGc` stamp is durable through the
    /// resubmit cycle). The evaluator body lives in
    /// `crate::invariants::workload_gc_absent_intent`.
    /// Promoted into `ALL` by step 01-04 once the
    /// resurrection-protection helper (`is_intentionally_stopped`)
    /// was generalized to cover both `Operator` and `SystemGc`
    /// stops, the Run-branch's `active_allocs_vec` filter excluded
    /// SystemGc-stopped rows from placement-candidacy, and
    /// the identity minting issues a distinct `alloc_id` on a resubmit
    /// rather than reusing the GC'd row's id. Closes #148 AC §1.3.
    WorkloadGcResubmitCreatesFresh,
    /// workflow-primitive step 01-07 (ADR-0064 §6, mirroring ADR-0035's
    /// `WriteThroughOrdering`) — always invariant. A raw `WorkflowCtx` over the
    /// `SimJournalStore` (landing off) steps while the store's fsync failure
    /// is armed: the failed record leaves no phantom half-written entry and
    /// no entry past the failing step, and the step's effect fires once per
    /// call. After the heal the step is recorded. Before and after the fault
    /// the scenario checks a second instance's journal is unaffected.
    /// fsync-then-suspend is load-bearing (ADR-0066 §4). The scenario body
    /// lives in `crate::invariants::workflow_timeline`.
    WorkflowJournalWriteOrdering,

    /// workflow-primitive step 01-07 (ADR-0064 §6; US-WP-3 AC1 / K1) —
    /// always invariant. Engine restarts drawn strictly inside the parked
    /// window of a sleeping or signal-waiting instance: the instance resumes
    /// from the persisted `SimJournalStore` journal and a step recorded before
    /// the restart delivers no further datagram after it. Each instance's
    /// execution equals a fault-free, restart-free reference execution of the
    /// same rows. The scenario body lives in
    /// `crate::invariants::workflow_timeline`.
    WorkflowExactlyOnceEffectOnResume,

    /// workflow-result-error-model step 04-02 (ADR-0065 §D4) — always
    /// invariant. The DST counterpart to NEW-5 (the example-based
    /// acceptance at `crates/overdrive-control-plane/tests/acceptance/
    /// workflow_budget_exhaustion_mints_terminal.rs`) and the Slice-04
    /// sibling of `WorkflowTerminalStatusProjection`. Drives a workflow
    /// whose `ctx.run` step ALWAYS fails transiently
    /// (`Err(StepError::Retryable)`) through the real
    /// `WorkflowEngine` + `SimJournalStore`, advancing `SimClock` past
    /// each backoff window so the parked re-drives fire, and asserts the
    /// engine re-drives up to `WORKFLOW_RETRY_BUDGET` (observed as
    /// `attempts == budget + 1` AND `RetryAttempted` count == `budget`)
    /// then MINTS `WorkflowStatus::Failed { terminal }` with
    /// `terminal.kind() == BudgetExhausted`. The body authored NO failure
    /// of its own — the engine-minted `BudgetExhausted` kind (a kind only
    /// the engine produces) IS the observable proof of the
    /// engine-owns-retry / body-owns-only-terminal split (D4). Asserts the
    /// OUTCOME, not the step transient channel, so it stays green regardless
    /// of how the transient is signalled. Authored
    /// GREEN directly (the retry re-drive loop landed in step 04-01; no
    /// `todo!` scaffold phase needed). The evaluator body lives in
    /// `crate::invariants::evaluators`.
    WorkflowBudgetExhaustionMintsTerminal,

    /// workflow-result-error-model ADR-0065 Amendment (2026-06-07) Gap 2 —
    /// always invariant. The DST counterpart to the example-based acceptance at
    /// `crates/overdrive-control-plane/tests/acceptance/
    /// workflow_per_step_retry_policy_governs_redrive.rs`. Drives a workflow
    /// whose `ctx.run` step carries a non-default `RunRetryPolicy`
    /// (`max_attempts = N`, N ≠ `WORKFLOW_RETRY_BUDGET`) through the real
    /// `WorkflowEngine` + `SimJournalStore` and asserts the engine re-drives
    /// exactly `N` times (the journal holds `N` `RetryAttempted` commands)
    /// before minting `BudgetExhausted` — the PER-STEP policy, not the global
    /// constant, gates the re-drive count. A companion sub-drive carries a
    /// `max_duration`-bounded policy and asserts exhaustion on the elapsed-window
    /// gate (recomputed from the journaled first-attempt `started_at_unix`) even
    /// when `attempts < max_attempts`. Authored GREEN directly (the per-step
    /// policy + `RunStep` builder + journal `started_at_unix` landed in the same
    /// diff). The evaluator body lives in `crate::invariants::evaluators`.
    WorkflowPerStepRetryPolicyGovernsRedrive,

    /// workload-identity-manager step 01-07 (Slice 01 CAPSTONE; ADR-0067 D9,
    /// O1 / K1) — eventually invariant, the North-Star. Drives the REAL
    /// svid-lifecycle convergence loop (the pure `SvidLifecycle` reconciler +
    /// the `issue_svid` / `drop_svid` action-shim executors over `SimCa` +
    /// `SimObservationStore` + `IdentityMgr`) through allocations churning
    /// Running↔Stopped, and asserts the held `BTreeMap` converges against the
    /// running-allocation set: eventually every Running alloc holds a valid
    /// SVID (held `spiffe_id == SpiffeId::for_workload` AND an
    /// `issued_certificates` audit row exists — K1/O1) AND no Stopped alloc
    /// holds one (the drop executor removed the held leaf key — K2/O2). The
    /// held-vs-running relation is the steady-state target reached within a
    /// tick budget (the bounded convergence window is fail-CLOSED), so this is
    /// `assert_eventually!`, not `assert_always!`. A deliberately-broken
    /// executor (drops the hold, or fails to drop on stop) fails it — the
    /// teeth are exercised in the acceptance test. The evaluator body lives in
    /// `crate::invariants::svid_running_set`.
    SvidRunningSetHoldsValidSvid,

    /// microvm-driver-cloud-hypervisor step 02-04 (ADR-0083 §D7, brief.md
    /// §105a.11, GH #42) — eventually invariant (liveness,
    /// `assert_eventually!`). Seeding an arbitrary mix of live, terminal
    /// and unknown VM allocations against `SimVmHostState`, with a
    /// `SimClock` advancing the 30s sweep cadence, repeated reclamation
    /// ticks EVENTUALLY leave no host state on any surface (scope, run
    /// directory, clone) attributable to a terminal or unknown
    /// allocation. The evaluator body lives in
    /// `crate::invariants::vm_reclamation`. Closes S-VM-88.
    VmReclamationConverges,

    /// public-ingress-gateway (ADR-0222) — always invariant (safety). Staged
    /// precedes promotion, the displaced Current drains while a retained
    /// connection is open, a stale connect-probe completion never promotes or
    /// retires its successor, withdrawal converges, restart relists durable
    /// Route intent without resurrecting a withdrawn or superseded generation, and
    /// the closing shutdown leaves nothing behind.
    /// The scenario lives in `crate::invariants::gateway_application`.
    GatewayApplicationGenerationLifecycleIsSafe,

    /// public-ingress-gateway (ADR-0222) — convergence. After shutdown the
    /// listener is unbound, no Staged or Current application remains, retained
    /// leases are joined, the identity slot and ledger are empty and the
    /// dataplane holds no intent or receipt. The scenario lives in
    /// `crate::invariants::gateway_application`.
    GatewayApplicationShutdownConverges,

    /// node-local-persistent-volume (GH #348) — always invariant (safety). No launch
    /// reaches the VMM while the volume's claim is held and at most one VMM is alive, for
    /// any seeded schedule of launches, kills, delayed claim releases, reboots,
    /// control-plane restarts, a crash between the create and the attach, and a failing
    /// command. The evaluator body lives in `crate::invariants::volume_launch`.
    VolumeSingleWriter,

    /// node-local-persistent-volume (GH #348) — always invariant. One volume is ever
    /// created for the workload and every launch attaches that one volume's device, for
    /// any seeded schedule. The evaluator body lives in `crate::invariants::volume_launch`.
    VolumeDataSurvivesRestart,

    /// node-local-persistent-volume (GH #348) — safety plus convergence. A successor that
    /// finds the claim still held (drain delay inside the 30 s bound, chosen by the seed)
    /// neither fails nor creates a second VMM, and eventually attaches once the claim
    /// drains. The evaluator body lives in `crate::invariants::volume_launch`.
    VolumeNoDrainFailureChargesBudget,

    /// restart-history-across-replacement Gate G-1 (trajectory clauses) — safety plus
    /// convergence. A seeded timeline over the production `WorkloadLifecycle` teardown, the
    /// `delete_workload` handler, the action shim and the exit observer, with read failures, a
    /// failing stop and a crash of the running allocation placed before, at and after the delete:
    /// the head phase never goes back, a deleting workload acquires no allocation beyond the ones
    /// it held when the delete committed, a head that reads `Deleted` sits over terminal rows and
    /// an absent body, and every deleted workload's head reads `Deleted` after the heal. The
    /// scenario body lives in `crate::invariants::teardown_trajectory`.
    TeardownTrajectoryOrdered,
}

impl Invariant {
    /// Every variant in the catalogue, in the order the harness runs
    /// them by default. Keep this list synchronised with the enum —
    /// `ALL` is the default catalogue the harness iterates when
    /// `--only <NAME>` is absent.
    pub const ALL: &'static [Self] = &[
        Self::SimObservationLwwConverges,
        // workflow-primitive step 01-07 — graduates the slice-1
        // `ReplayEquivalentEmptyWorkflow` placeholder into a real journal
        // replay against the `WorkflowEngine` + `SimJournalStore`. K4 on
        // the `cargo dst` critical path (ADR-0064 §3/§6).
        Self::ReplayEquivalenceProvisionRecord,
        Self::WriteThroughOrdering,
        // The evaluator body lives in `crate::invariants::service_map_hydrator`.
        Self::HydratorEventuallyConverges,
        // fix-exit-observer-running-gate step 01-05 (Solution 4).
        // The evaluator body lives in
        // `crate::invariants::exit_event_observable_outcome`.
        Self::ExitEventObservableOutcome,
        // guest-stack-transparent-mtls-intercept BTR-1. The evaluator body
        // lives in `crate::invariants::terminal_contention` and includes a
        // report-only negative control that removes the observed LWW loser.
        Self::TerminalContentionConverges,
        // workload-gc-absent-stale-allocs steps 01-03 + 01-04.
        // Evaluator bodies live in
        // `crate::invariants::workload_gc_absent_intent`.
        Self::WorkloadGcOrphanConverges,
        Self::WorkloadGcResubmitCreatesFresh,
        // workflow-primitive step 01-07 — the two sibling workflow
        // durability invariants (ADR-0064 §6). Scenario bodies live in
        // `crate::invariants::workflow_timeline`.
        Self::WorkflowJournalWriteOrdering,
        Self::WorkflowExactlyOnceEffectOnResume,
        // workflow-result-error-model step 04-02 (ADR-0065 §D4). The scenario
        // body lives in `crate::invariants::workflow_timeline`.
        Self::WorkflowBudgetExhaustionMintsTerminal,
        // workflow-result-error-model ADR-0065 Amendment (2026-06-07) Gap 2.
        // The scenario body lives in `crate::invariants::workflow_timeline`.
        Self::WorkflowPerStepRetryPolicyGovernsRedrive,
        // workload-identity-manager step 01-07 (Slice 01 CAPSTONE; ADR-0067 D9,
        // O1 / K1). The evaluator body lives in
        // `crate::invariants::svid_running_set`.
        Self::SvidRunningSetHoldsValidSvid,
        // microvm-driver-cloud-hypervisor step 02-04 (ADR-0083 §D7). The
        // evaluator body lives in `crate::invariants::vm_reclamation`.
        Self::VmReclamationConverges,
        // public-ingress-gateway step 04-06 (ADR-0222). The evaluator
        // bodies live in `crate::invariants::gateway_application`.
        Self::GatewayApplicationGenerationLifecycleIsSafe,
        Self::GatewayApplicationShutdownConverges,
        // node-local-persistent-volume (GH #348, ADR-0317, ADR-0318). The
        // evaluator bodies live in `crate::invariants::volume_launch`.
        Self::VolumeSingleWriter,
        Self::VolumeDataSurvivesRestart,
        Self::VolumeNoDrainFailureChargesBudget,
        // restart-history-across-replacement Gate G-1 (trajectory clauses). The scenario body
        // lives in `crate::invariants::teardown_trajectory`.
        Self::TeardownTrajectoryOrdered,
    ];

    /// The canonical kebab-case spelling of this invariant, as a static
    /// string. `Display` renders the same text; having a `&'static str`
    /// view lets callers embed the name in logs without allocating.
    #[must_use]
    pub const fn as_canonical(self) -> &'static str {
        match self {
            Self::SimObservationLwwConverges => "sim-observation-lww-converges",
            Self::ReplayEquivalenceProvisionRecord => "replay-equivalence-provision-record",
            Self::WriteThroughOrdering => "write-through-ordering",
            Self::HydratorEventuallyConverges => "hydrator-eventually-converges",
            Self::ExitEventObservableOutcome => "exit-event-observable-outcome",
            Self::TerminalContentionConverges => "terminal-contention-converges",
            Self::WorkloadGcOrphanConverges => "workload-gc-orphan-converges",
            Self::WorkloadGcResubmitCreatesFresh => "workload-gc-resubmit-creates-fresh",
            Self::WorkflowJournalWriteOrdering => "workflow-journal-write-ordering",
            Self::WorkflowExactlyOnceEffectOnResume => "workflow-exactly-once-effect-on-resume",
            Self::WorkflowBudgetExhaustionMintsTerminal => {
                "workflow-budget-exhaustion-mints-terminal"
            }
            Self::WorkflowPerStepRetryPolicyGovernsRedrive => {
                "workflow-per-step-retry-policy-governs-redrive"
            }
            Self::SvidRunningSetHoldsValidSvid => "svid-running-set-holds-valid-svid",
            Self::VmReclamationConverges => "vm-reclamation-converges",
            Self::GatewayApplicationGenerationLifecycleIsSafe => {
                "gateway-application-generation-lifecycle-is-safe"
            }
            Self::GatewayApplicationShutdownConverges => "gateway-application-shutdown-converges",
            Self::VolumeSingleWriter => "volume-single-writer",
            Self::VolumeDataSurvivesRestart => "volume-data-survives-restart",
            Self::VolumeNoDrainFailureChargesBudget => "volume-no-drain-failure-charges-budget",
            Self::TeardownTrajectoryOrdered => "teardown-trajectory-ordered",
        }
    }
}

impl Display for Invariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_canonical())
    }
}

impl FromStr for Invariant {
    type Err = InvariantParseError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        // Case-insensitive match against the canonical forms. Hyphens
        // are preserved, only alphabetic characters are folded.
        let lowered = raw.to_ascii_lowercase();
        for candidate in Self::ALL {
            if candidate.as_canonical() == lowered {
                return Ok(*candidate);
            }
        }
        Err(InvariantParseError { raw: raw.to_owned() })
    }
}

/// Error returned when `--only <NAME>` cannot be resolved to an
/// [`Invariant`] variant.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown invariant name: {raw:?}")]
pub struct InvariantParseError {
    /// The caller-provided string that did not match any variant.
    pub raw: String,
}
