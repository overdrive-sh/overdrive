//! Quint conformance driver — the shim's activation attempt, conformance main
//! `flows_att_a_conf` (feature `guest-network-activation-bound`, ADR-0380
//! contract C-7; `specs/quint/guest-flow-owner/owner_flows.qnt`, referenced in
//! place).
//!
//! Replays the ten named runs of the design, plus randomized traces, against
//! the production `activate_guest_network` over the production guest-flow owner
//! (`HostSharedGuestNetworkOwner::with_flow_io` through the shared
//! `Composition`), the production pool, the production EXEC gate wiring, a
//! `SimLaunchSupersession`, a `Driver` double whose VMM end the trace raises
//! and the composition's `SimClock`. The driver holds the production owner and
//! the production shim function as fields; it applies the model's stimuli
//! through their driving ports and reads state back through the pinned
//! accessors.
//!
//! | Action | Driving port the handler calls |
//! |---|---|
//! | `InitWith(o)` | a fresh composition boots (`probe_startup`, `sweep_stale`, `converge_shared`) |
//! | `Provision` | `pool.assign`, then `GuestNetworkProvisioner::provision` on the production owner |
//! | `VmStart` | the seam's guest comes up (`vm_start`) and the `Driver` double's VMM is up (its end level unresolved) |
//! | `VmStop` | the seam's VM dies (`vm_stop_before_callbacks`, the existing owner-flows mapping) and the `Driver` double raises its VMM end (`await_end_observed` resolves) |
//! | `Teardown` | `pool.retire`, then `GuestNetworkProvisioner::teardown` (the model enables it only while no attempt runs) |
//! | `Release` | `pool.release` |
//! | `Quiesce`, `Restore` | `SharedGuestNetworkOwner::quiesce`, `restore` (the driver keeps the hold) |
//! | `GuestOpenSession(c)`, `WorkloadOpenSession(c)`, `HostAcceptSession(c)`, `HostReadOpen(c)`, `HostSessionLoss(c)`, `HostDeadSessionLoss(c)` | the existing owner-flows seam mappings |
//! | `GuestSessionLossObserved(c)` | stimulus on the guest side; the owner is settled and the step compares |
//! | `HostClaimSession` | hazard-only: an error |
//! | `AttemptBegin` | spawn the production `activate_guest_network` future (owner behind the recording gate, EXEC gate, `SimLaunchSupersession`, `Driver` double, `SimClock`) and drive it to its first owner call |
//! | `Activate`, `ActivatePending`, `ActivateQuiesced`, `ActivateRetiring` | not stimuli: the owner's answers to the shim's own `activate` call. The handler admits that one call at the recording gate and drives the future to its next park or end |
//! | `AttemptWake` | no stimulus: the handler drives the future to its next park or end (the woken shim calls `activate` again and parks at the gate) |
//! | `Supersede` | raise the `SimLaunchSupersession` handed to the shim |
//! | `DeadlineFires` | advance the attempt's own `SimClock` by `VM_BOOT_DEADLINE` (the shim's deadline is read from that clock; the owner's clock is untouched); the future is not driven by this step |
//!
//! No action of `lifeStep` or `attStep` is left to a silent `_` arm.
//!
//! Projection (`State::from_driver`): `alloc` ← the pool's QPROJ-2
//! `lease_observation()` (Retiring, absent) and the owner's QPROJ-3
//! `flow_observation()` `cids[cid].phase`; `sessLive` ← the owner's QPROJ-5
//! `cids[cid].session`; `quiesced` ← the owner's `admission`; `attView` ← the
//! attempt future: pending is `running`; a resolved value is
//! `Ok(ActivationOutcome::Activated)`, `Err(ShimError::GuestNetwork)`,
//! `Err(ShimError::GuestActivation(..))` or `Ok(ActivationOutcome::Withdrawn)`.
//! `sup`, `vmUp` and `dlExp` are model-only: the driver applies `Supersede`
//! and the VMM end itself and does not project them back; `dlExp` is a timer
//! ghost. No `Sim*` internal and no driver bookkeeping is read.

#![allow(
    clippy::assigning_clones,
    clippy::async_yields_async,
    clippy::needless_pass_by_ref_mut,
    clippy::semicolon_if_nothing_returned,
    clippy::expect_used,
    clippy::panic,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::print_stderr,
    reason = "a conformance driver asserts its own preconditions and prints its seed; protocol names are prose"
)]
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    clippy::unused_self,
    reason = "test support and conformance drivers: handler signatures follow the action map"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;

use itf::Value;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver as VmDriverPort, DriverError,
    DriverType, EndObservation, LaunchSupersession, Resources,
};
use overdrive_core::traits::vmm::VM_BOOT_DEADLINE;
use overdrive_sim::adapters::launch_supersession::SimLaunchSupersession;
use quint_connect::{Config, Driver, Result, State, Step, quint_run, quint_test, switch};
use serde::Deserialize;

use super::{ActivationOutcome, GuestActivationFailure, ShimError, activate_guest_network};
use crate::guest_network::flow_io::sim::SimPeerEnd;
use crate::guest_network::owner_acceptance::support::{
    Composition, Lease, paused_runtime, vip_range,
};
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::guest_network::{
    CidPhase, ForwardingActivation, GuestAdmission, GuestConnKey, GuestNetworkPlan,
    GuestNetworkProvisioner, HostSharedGuestNetworkOwner, QuiescenceHold, SharedGuestNetworkOwner,
};
use overdrive_testing::placement;

placement!(host_pure);

/// The conformance main and the module that declares the variables.
const MAIN: &str = "flows_att_a_conf";
const MODULE: &str = "owner_flows";
/// The declared listen port of every lease.
const PORT: u16 = 8080;
/// The seed of every composition this driver builds (printed on failure).
const SEED: u64 = 0x0380;

fn one_cid_prefix() -> ipnet::Ipv4Net {
    ipnet::Ipv4Net::new_assert(std::net::Ipv4Addr::new(100, 96, 0, 0), 30)
}

fn one_cid_gateway() -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::new(100, 96, 0, 1)
}

// ----- the Driver double --------------------------------------------------

/// The `Driver` port as the shim sees it for the attempt: it starts nothing
/// and stops nothing; its only behaviour is `await_end_observed`, which
/// resolves once the trace ended the VMM (`VmStop`). The level is reset at
/// every `VmStart`.
struct VmmDouble {
    ended: tokio::sync::watch::Sender<bool>,
}

impl VmmDouble {
    fn new() -> Self {
        Self { ended: tokio::sync::watch::channel(false).0 }
    }

    fn up(&self) {
        self.ended.send_replace(false);
    }

    fn end(&self) {
        self.ended.send_replace(true);
    }
}

#[async_trait::async_trait]
impl VmDriverPort for VmmDouble {
    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        _supersession: &dyn LaunchSupersession,
    ) -> std::result::Result<AllocationHandle, DriverError> {
        Ok(AllocationHandle { alloc: spec.alloc.clone(), pid: None })
    }

    async fn stop(&self, _handle: &AllocationHandle) -> std::result::Result<(), DriverError> {
        Ok(())
    }

    async fn status(
        &self,
        handle: &AllocationHandle,
    ) -> std::result::Result<AllocationState, DriverError> {
        Err(DriverError::NotFound { alloc: handle.alloc.clone() })
    }

    async fn resize(
        &self,
        _handle: &AllocationHandle,
        _resources: Resources,
    ) -> std::result::Result<(), DriverError> {
        Ok(())
    }

    async fn await_end_observed(&self, _handle: &AllocationHandle) -> EndObservation {
        let mut ended = self.ended.subscribe();
        // Level: resolves on its first poll when the end already holds.
        let _ = ended.wait_for(|ended| *ended).await;
        EndObservation::NotObserved
    }
}

// ----- the recording gate on the owner's `activate` ------------------------

/// The production owner as the shim's guest-network port. Every `activate`
/// call the shim makes waits here for the trace's `Activate*` step, so the
/// shim's own owner calls are the model's `AttemptTry` actions; the call
/// itself is the production owner's and its answer is the owner's own.
struct GatedOwner {
    inner: Arc<HostSharedGuestNetworkOwner>,
    admitted: tokio::sync::Semaphore,
    waiting: std::sync::atomic::AtomicUsize,
}

impl GatedOwner {
    /// Owner `activate` calls parked at the gate: the shim's own calls the trace has not yet
    /// named an `Activate*` step for.
    fn waiting(&self) -> usize {
        self.waiting.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl GuestNetworkProvisioner for GatedOwner {
    async fn provision(&self, plan: &GuestNetworkPlan) -> crate::guest_network::Result<()> {
        self.inner.provision(plan).await
    }

    async fn activate(
        &self,
        plan: &GuestNetworkPlan,
    ) -> crate::guest_network::Result<ForwardingActivation> {
        self.waiting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.admitted.acquire().await.expect("the gate is never closed").forget();
        self.waiting.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.activate(plan).await
    }

    async fn teardown(&self, plan: &GuestNetworkPlan) -> crate::guest_network::Result<()> {
        self.inner.teardown(plan).await
    }

    async fn await_activation_ready(&self, plan: &GuestNetworkPlan) {
        self.inner.await_activation_ready(plan).await
    }
}

// ----- the state ----------------------------------------------------------

/// The compared projection: `(alloc, sessLive, quiesced, attView)`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AttemptState {
    alloc: String,
    sess_live: bool,
    quiesced: bool,
    att_view: String,
}

/// The model's `attView`: in-flight phases are `running`.
fn att_view(att: &str) -> String {
    match att {
        "ready" | "parkedP" | "parkedQ" => "running".to_owned(),
        other => other.to_owned(),
    }
}

impl AttemptState {
    fn from_value(value: &Value) -> std::result::Result<Self, ItfError> {
        let q = Qualified::of(value, MAIN, MODULE)?;
        let st = |v: &Value| quint_itf::string(quint_itf::field(v, "st")?);
        let sessions = quint_itf::int_map(q.var("sess")?, st)?;
        Ok(Self {
            alloc: quint_itf::string(q.var("alloc")?)?,
            // the spec's `sessLive` counts a `dead` session (peer gone, loss not yet
            // processed): the owner still holds it (`sessUp`).
            sess_live: sessions.values().any(|st| st == "live" || st == "dead"),
            quiesced: quint_itf::boolean(q.var("quiesced")?)?,
            att_view: att_view(&quint_itf::string(q.var("att")?)?),
        })
    }
}

impl<'de> Deserialize<'de> for AttemptState {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

impl State<AttemptDriver> for AttemptState {
    fn from_spec(value: Value) -> Result<Self> {
        Ok(Self::from_value(&value)?)
    }

    fn from_driver(driver: &AttemptDriver) -> Result<Self> {
        driver.project()
    }
}

// ----- the driver ---------------------------------------------------------

type Attempt = Pin<Box<dyn Future<Output = std::result::Result<ActivationOutcome, ShimError>>>>;

/// Why a driver step cannot proceed.
#[derive(Debug, thiserror::Error)]
enum DriverFault {
    #[error("action `{0}` is hazard-only: it is never enabled in a design instance")]
    HazardOnly(&'static str),
    #[error("action `{action}` cannot be played: {why}")]
    NotPlayable { action: &'static str, why: String },
}

fn not_playable(action: &'static str, why: impl Into<String>) -> anyhow::Error {
    DriverFault::NotPlayable { action, why: why.into() }.into()
}

struct AttemptDriver {
    rt: tokio::runtime::Runtime,
    c: Composition,
    owner: Arc<GatedOwner>,
    pool: Arc<crate::guest_network::GuestAddressPool>,
    wiring: GuestNetworkExecWiring,
    vmm: Arc<VmmDouble>,
    supersession: Arc<SimLaunchSupersession>,
    /// The shim's own deadline timer (`dlExp`). Separate from the owner's clock: advancing the
    /// owner's would also fire its unmodelled 2 s first-record read deadline on every accepted
    /// unread connection, which the model keeps `reading` until `HostReadOpen`.
    attempt_clock: overdrive_sim::adapters::clock::SimClock,
    lease: Option<Lease>,
    sessions: BTreeMap<i64, GuestConnKey>,
    holds: Vec<QuiescenceHold>,
    next_port: u32,
    attempt: Option<Attempt>,
    ended: Option<std::result::Result<ActivationOutcome, ShimError>>,
}

impl AttemptDriver {
    fn new() -> Self {
        let rt = paused_runtime();
        let c = {
            let _runtime = rt.enter();
            let resolve = overdrive_sim::adapters::SimMtlsResolve::new(
                BTreeMap::new(),
                overdrive_core::traits::mtls_resolve::MtlsResolution::NonMesh,
            );
            Composition::with_prefix(
                resolve,
                vip_range(),
                one_cid_prefix(),
                one_cid_gateway(),
                SEED,
            )
        };
        let owner = Arc::new(GatedOwner {
            inner: Arc::clone(&c.owner),
            admitted: tokio::sync::Semaphore::new(0),
            waiting: std::sync::atomic::AtomicUsize::new(0),
        });
        let wiring = GuestNetworkExecWiring::new(Arc::new(c.clock.clone()));
        Self {
            rt,
            pool: Arc::clone(&c.pool),
            c,
            owner,
            wiring,
            vmm: Arc::new(VmmDouble::new()),
            supersession: Arc::new(SimLaunchSupersession::new()),
            attempt_clock: overdrive_sim::adapters::clock::SimClock::new(),
            lease: None,
            sessions: BTreeMap::new(),
            holds: Vec::new(),
            next_port: 4_000,
            attempt: None,
            ended: None,
        }
    }

    fn settle(&self) {
        self.rt.block_on(self.c.settle());
    }

    fn lease(&self, action: &'static str) -> Result<&Lease> {
        self.lease.as_ref().ok_or_else(|| not_playable(action, "no lease was provisioned"))
    }

    fn init_with(&mut self, _origin: &str) {
        *self = Self::new();
        self.rt.block_on(self.c.boot());
        self.c.io.set_auto_deliver(false);
        assert!(self.wiring.supervisor().open_after_boot(), "the EXEC gate opens after boot");
    }

    fn provision(&mut self) {
        let lease = self.rt.block_on(self.c.lease("attempt-conf", &[PORT]));
        self.lease = Some(lease);
        // a new lease is a new attempt on a new launch lane
        self.attempt = None;
        self.ended = None;
        self.supersession = Arc::new(SimLaunchSupersession::new());
        self.settle();
    }

    fn vm_start(&mut self) -> Result {
        let cid = self.lease("VmStart")?.cid;
        self.c.io.vm_start(cid);
        self.vmm.up();
        self.settle();
        Ok(())
    }

    fn vm_stop(&mut self) -> Result {
        let lease = self.lease("VmStop")?.clone();
        let observed = self.rt.block_on(self.c.owner.flow_observation());
        self.c.io.vm_stop_before_callbacks(lease.cid, lease.launch);
        if let Some(table) = observed.cids.get(&lease.cid) {
            let sockets = self.c.io.socket_observation();
            for key in table.unread.intersection(&sockets.peer_gone) {
                self.c.io.release_peer_gone(*key);
            }
        }
        self.vmm.end();
        self.settle();
        Ok(())
    }

    fn teardown(&mut self) -> Result {
        let lease = self.lease("Teardown")?.clone();
        self.pool.retire(&lease.alloc);
        self.rt.block_on(GuestNetworkProvisioner::teardown(self.c.owner.as_ref(), &lease.plan))?;
        self.settle();
        Ok(())
    }

    fn release(&mut self) -> Result {
        let lease = self.lease("Release")?.clone();
        self.pool.release(&lease.alloc);
        self.settle();
        Ok(())
    }

    fn quiesce(&mut self) {
        let (hold, _quiescence) = self.rt.block_on(self.c.owner.quiesce());
        self.holds.push(hold);
        self.settle();
    }

    fn restore(&mut self) -> Result {
        let hold = self.holds.pop().ok_or_else(|| not_playable("Restore", "no hold is held"))?;
        self.rt.block_on(self.c.owner.restore(hold)).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        self.settle();
        Ok(())
    }

    fn port(&mut self) -> u32 {
        self.next_port += 1;
        self.next_port
    }

    fn open_session(&mut self, conn: i64, action: &'static str) -> Result {
        let lease = self.lease(action)?.clone();
        let port = self.port();
        let key = self.c.open_session(&lease, port);
        self.sessions.insert(conn, key);
        self.settle();
        Ok(())
    }

    fn session_key(&self, conn: i64, action: &'static str) -> Result<GuestConnKey> {
        self.sessions
            .get(&conn)
            .copied()
            .ok_or_else(|| not_playable(action, format!("connection {conn} was never opened")))
    }

    fn host_accept_session(&mut self, conn: i64) -> Result {
        let key = self.session_key(conn, "HostAcceptSession")?;
        self.c.io.release_accept(key);
        self.settle();
        Ok(())
    }

    fn host_read_open(&mut self, conn: i64) -> Result {
        let key = self.session_key(conn, "HostReadOpen")?;
        self.c.io.release_read(key, None);
        self.settle();
        Ok(())
    }

    fn host_session_loss(&mut self, conn: i64) -> Result {
        let key = self.session_key(conn, "HostSessionLoss")?;
        self.c.io.end_connection(key, SimPeerEnd::Eof);
        self.settle();
        Ok(())
    }

    fn host_dead_session_loss(&mut self, conn: i64) -> Result {
        let key = self.session_key(conn, "HostDeadSessionLoss")?;
        self.c.io.release_peer_gone(key);
        self.settle();
        Ok(())
    }

    // ----- the attempt -----

    /// `AttemptBegin`: the production helper's future, driven to its first
    /// owner call (the recording gate holds it there).
    fn attempt_begin(&mut self) -> Result {
        let lease = self.lease("AttemptBegin")?.clone();
        let owner = Arc::clone(&self.owner);
        let gate = self.wiring.gate();
        let supersession = Arc::clone(&self.supersession);
        let vmm = Arc::clone(&self.vmm);
        let clock = Arc::new(self.attempt_clock.clone());
        let handle = AllocationHandle { alloc: lease.alloc.clone(), pid: None };
        let plan = lease.plan;
        let future: Attempt = Box::pin(async move {
            activate_guest_network(
                &plan,
                owner.as_ref(),
                Some(gate.as_ref()),
                supersession.as_ref(),
                vmm.as_ref(),
                &handle,
                clock.as_ref(),
            )
            .await
        });
        self.attempt = Some(future);
        self.drive()
    }

    /// An owner call of the shim: the one the trace's `Activate*` step names.
    fn attempt_try(&mut self, action: &'static str) -> Result {
        if self.attempt.is_none() {
            return Err(not_playable(action, "no attempt is running"));
        }
        // The model's `Activate*` step is the shim's own owner call, already parked at the gate
        // (`AttemptBegin` / `AttemptWake` drove it there). A trace that names an
        // owner call the shim is not making is a driver error, not a state to compare.
        let parked = self.owner.waiting();
        if parked != 1 {
            return Err(not_playable(
                action,
                format!("{parked} owner calls are parked at the gate; the step names exactly one"),
            ));
        }
        self.owner.admitted.add_permits(1);
        self.drive()?;
        // After a refusal or success the model leaves the shim parked in the select or ended,
        // never at the owner gate: an owner call parked here again is a spin the model does not
        // contain. (`AttemptWake`, which leaves one call parked here, does not pass through this.)
        let respun = self.owner.waiting();
        if respun != 0 {
            return Err(not_playable(
                action,
                format!("{respun} owner calls are parked at the gate after the owner answered"),
            ));
        }
        // The permit was consumed by that one call; one left over is a call that never came.
        let idle = self.owner.admitted.available_permits();
        if idle != 0 {
            return Err(not_playable(
                action,
                format!("{idle} gate permits were left unconsumed after the owner call"),
            ));
        }
        Ok(())
    }

    /// Polls the attempt future to its next park or end, settling the owner's
    /// own tasks between polls.
    fn drive(&mut self) -> Result {
        for _ in 0..16 {
            let Some(attempt) = self.attempt.as_mut() else { return Ok(()) };
            let polled =
                self.rt.block_on(std::future::poll_fn(|cx| Poll::Ready(attempt.as_mut().poll(cx))));
            if let Poll::Ready(end) = polled {
                self.attempt = None;
                self.ended = Some(end);
                return Ok(());
            }
            self.settle();
        }
        Ok(())
    }

    fn deadline_fires(&mut self) {
        self.attempt_clock.tick(VM_BOOT_DEADLINE);
        self.settle();
    }

    // ----- projection -----

    fn project(&self) -> Result<AttemptState> {
        // A call parked at the gate is the shim's owner call awaiting its `Activate*` step; it
        // exists only while an attempt runs, and never more than one at a time. Anything else is
        // an owner call the model does not contain (a spin), which would otherwise compare as a
        // vacuous `running`.
        let parked = self.owner.waiting();
        if parked > usize::from(self.attempt.is_some()) {
            return Err(not_playable(
                "projection",
                format!("{parked} unmodelled owner calls are parked at the gate"),
            ));
        }
        let observed = self.rt.block_on(self.c.owner.flow_observation());
        let leases = self.pool.lease_observation();
        let mut state = AttemptState {
            alloc: "Absent".to_owned(),
            sess_live: false,
            quiesced: observed.admission == GuestAdmission::Quiesced,
            att_view: self.view_of_attempt()?,
        };
        if let Some(lease) = &self.lease {
            match leases.leases.get(&lease.alloc) {
                None => {}
                Some(view)
                    if view.state() == overdrive_core::traits::GuestAttachmentLease::Retiring =>
                {
                    state.alloc = "Retiring".to_owned();
                }
                Some(view) => {
                    let cid = observed.cids.get(&view.cid()).ok_or_else(|| {
                        anyhow::anyhow!("an Admitted lease the owner does not report")
                    })?;
                    state.alloc = match cid.phase {
                        CidPhase::Provisioned => "Provisioned",
                        CidPhase::Active => "Active",
                        CidPhase::Retiring => {
                            anyhow::bail!("an Admitted lease has a Retiring owner row")
                        }
                    }
                    .to_owned();
                    state.sess_live = cid.session.is_some();
                }
            }
        }
        Ok(state)
    }

    fn view_of_attempt(&self) -> Result<String> {
        if self.attempt.is_some() {
            return Ok("running".to_owned());
        }
        Ok(match &self.ended {
            None => "none".to_owned(),
            Some(Ok(ActivationOutcome::Activated)) => "Activated".to_owned(),
            Some(Ok(ActivationOutcome::Withdrawn)) => "Withdrawn".to_owned(),
            Some(Ok(ActivationOutcome::FailStopped)) => {
                anyhow::bail!(
                    "FailStopped is the EXEC-claim wait's end, which the model does not represent"
                )
            }
            Some(Err(ShimError::GuestNetwork(_))) => "Failed:LeaseRetiring".to_owned(),
            Some(Err(ShimError::GuestActivation(
                GuestActivationFailure::DeadlineWhilePending { .. },
            ))) => "Failed:Deadline:Pending".to_owned(),
            Some(Err(ShimError::GuestActivation(
                GuestActivationFailure::DeadlineWhileQuiesced { .. },
            ))) => "Failed:Deadline:Quiesced".to_owned(),
            Some(Err(ShimError::GuestActivation(GuestActivationFailure::VmmExited { .. }))) => {
                "Failed:VmExit".to_owned()
            }
            Some(Err(other)) => {
                anyhow::bail!("the attempt ended with an unmodelled error: {other:?}")
            }
        })
    }
}

impl Driver for AttemptDriver {
    type State = AttemptState;

    fn config() -> Config {
        Config { state: &[], nondet: &["flows_att_a_conf::owner_flows::conf_step"] }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            InitWith(o: String) => self.init_with(&o),
            Provision => self.provision(),
            VmStart => self.vm_start()?,
            VmStop => self.vm_stop()?,
            Activate => self.attempt_try("Activate")?,
            ActivatePending => self.attempt_try("ActivatePending")?,
            ActivateQuiesced => self.attempt_try("ActivateQuiesced")?,
            ActivateRetiring => self.attempt_try("ActivateRetiring")?,
            Teardown => self.teardown()?,
            Release => self.release()?,
            Quiesce => self.quiesce(),
            Restore => self.restore()?,
            GuestOpenSession(c: i64) => self.open_session(c, "GuestOpenSession")?,
            WorkloadOpenSession(c: i64) => self.open_session(c, "WorkloadOpenSession")?,
            HostAcceptSession(c: i64) => self.host_accept_session(c)?,
            HostReadOpen(c: i64) => self.host_read_open(c)?,
            HostClaimSession => return Err(DriverFault::HazardOnly("HostClaimSession").into()),
            HostSessionLoss(c: i64) => self.host_session_loss(c)?,
            HostDeadSessionLoss(c: i64) => self.host_dead_session_loss(c)?,
            GuestSessionLossObserved(c: i64) => {
                let _ = c;
                self.settle()
            }
            AttemptBegin => self.attempt_begin()?,
            AttemptWake => self.drive()?,
            Supersede => self.supersession.raise(),
            DeadlineFires => self.deadline_fires(),
        })
    }
}

// ----- named runs (flows_att_a_conf, max_samples = 1) and randomized traces --

/// Named run `ActivationSucceedsWhenTheSessionIsAlreadyLive`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationSucceedsWhenTheSessionIsAlreadyLive"
)]
fn quint_activation_succeeds_when_the_session_is_already_live() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationActivatesWhenTheSessionOpensWithinTheBound`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationActivatesWhenTheSessionOpensWithinTheBound"
)]
fn quint_activation_activates_when_the_session_opens_within_the_bound() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationActivatesWhenQuiescenceLiftsWithinTheBound`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationActivatesWhenQuiescenceLiftsWithinTheBound"
)]
fn quint_activation_activates_when_quiescence_lifts_within_the_bound() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ParkedActivationEndsWhenTheVmmExits`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ParkedActivationEndsWhenTheVmmExits"
)]
fn quint_parked_activation_ends_when_the_vmm_exits() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationIsWithdrawnWhenTheLaunchIsSuperseded`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationIsWithdrawnWhenTheLaunchIsSuperseded"
)]
fn quint_activation_is_withdrawn_when_the_launch_is_superseded() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ParkedActivationIsWithdrawnWhenTheLaunchIsSuperseded`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ParkedActivationIsWithdrawnWhenTheLaunchIsSuperseded"
)]
fn quint_parked_activation_is_withdrawn_when_the_launch_is_superseded() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationEndsWhenTheGuestNeverOpensItsSession`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationEndsWhenTheGuestNeverOpensItsSession"
)]
fn quint_activation_ends_when_the_guest_never_opens_its_session() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationEndsWhenQuiescenceIsNeverLifted`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationEndsWhenQuiescenceIsNeverLifted"
)]
fn quint_activation_ends_when_quiescence_is_never_lifted() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `ActivationReparksWhenTheSessionIsLostBeforeActivate`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "ActivationReparksWhenTheSessionIsLostBeforeActivate"
)]
fn quint_activation_reparks_when_the_session_is_lost_before_activate() -> impl Driver {
    AttemptDriver::new()
}

/// Named run `LateReadinessAfterTheAttemptEndsIsIgnored`.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt",
    main = "flows_att_a_conf",
    max_samples = 1,
    test = "LateReadinessAfterTheAttemptEndsIsIgnored"
)]
fn quint_late_readiness_after_the_attempt_ends_is_ignored() -> impl Driver {
    AttemptDriver::new()
}

/// Randomized `flows_att_a_conf` traces; the seed is printed on failure.
#[quint_run(spec = "../../specs/quint/guest-flow-owner/owner_flows.qnt", main = "flows_att_a_conf")]
fn flows_att_a_conf_randomized_traces() -> impl Driver {
    AttemptDriver::new()
}
