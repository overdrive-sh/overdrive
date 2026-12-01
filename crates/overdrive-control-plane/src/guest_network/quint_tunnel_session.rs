//! Quint conformance driver — `tunnel_session` (operator-tcp-tunnel DD-3,
//! DD-4, DD-6, DD-8), conformance main `tunnel_conf`.
//!
//! Replays `specs/quint/operator-tunnel/tunnel_session.qnt` in place against
//! the production composition (feature-delta § "Formal protocol model",
//! "Conformance target", C7; user ruling 2026-11-29):
//!
//! - **The owner under test.** The production guest-flow owner
//!   (`HostSharedGuestNetworkOwner` over `SimGuestFlowIo`, with its address
//!   pool) is the by-allocation dial of the production `AppState`, and the
//!   real `GET /v1/workloads/{id}/tunnel` handler is served over a real
//!   HTTP/1.1 connection (in-memory transport) with the production
//!   `TunnelSupervisor`. The one test seam on the dial is [`GatedDial`], a
//!   `GuestAllocationDial` that holds a dial at the port boundary until the
//!   driver opens its gate, so the lease churn the model interleaves between
//!   a request's admission and its dial can be driven (production crosses
//!   that window in one poll).
//! - **The environment.** The driver plays the operator client itself: it
//!   writes the upgrade request and the `tunnel::wire` frames and reads what
//!   the server sends. Client-side variables project from that wire client.
//!   Rows, quota fill, client stall and vanish are driver inputs.
//!
//! # Action map (every action reaches a driving port or the production runtime)
//!
//! | Action | Driver |
//! |---|---|
//! | `Lease(a, addr)` | `Composition::active_lease`: `GuestAddressPool::assign`, owner `provision`, the guest's control session, owner `activate` |
//! | `Retire(a)` | `GuestAddressPool::retire`: the stop path's step 1 (C6, DD-11); the lease phase moves and the runtime runs to idle, so a reading client's session ends on the owner's lease fact in this step; the owner's teardown (abort) is `OwnerAbort` |
//! | `OwnerAbort(a)` | the owner's `teardown` of the retired lease (C6 step 3): the stream is aborted, slot and quota place released |
//! | `Release(a)` | the owner's `teardown`, then `GuestAddressPool::release` (C6 steps 3, 4) |
//! | `RowWrite(a)` / `RowClear(a)` | the observation store's `write_alloc_lifecycle` (a Running row with the lease's address / a Terminated row) |
//! | `QuotaSet(full)` | the guest opens (or closes) the allocation's maximum of flows through the owner's flow listener |
//! | `Select(a)` / `SelectRefused` | the production `select_tunnel_allocation` over the store's rows, pinned to `a` / unpinned |
//! | `Admit` | the operator opens the tunnel request (pinned to the selected allocation); the production handler admits the session and parks at the gated dial |
//! | `AdmitClosed` | the operator opens a tunnel request after serve began shutting down: refused `Unavailable` |
//! | `Dial` | the gate opens; the owner takes the quota place and slot; the guest's `Paired` on its control session; the handler answers `101`, whose head the wire holds (the upgrade has not resolved) |
//! | `Upgrade` | the held `101` is released: the client reads it, hyper's `upgrade::on` resolves, and the runtime runs the session's conductor |
//! | `DialRefused` / `DialFail` | the gate opens and the owner refuses (`NotServing`, `Capacity`) / the guest's `Refused`; the handler answers a typed refusal |
//! | `CliSend` / `CliHalfClose` | the wire client sends a `DATA` / `HALF_CLOSE` frame: it is on the client-to-server wire (the spec's `cSent` minus `srvRecv`) until the server's read of it |
//! | `SrvRelayClientData` / `SrvHalfCloseGuest` | the next frame on that wire reaches the production session, which the runtime runs to idle: it relays the `DATA` to the guest write half to completion / answers the `HALF_CLOSE` with `shutdown_write` |
//! | `CliRecv` / `ClientSeesEnd` / `ClientSeesLost` | the wire client reads a `DATA` frame / the `END` frame / the close of the connection with no `END` |
//! | `CliStall` / `ClientGone` | the operator stops reading (the connection's writes stall) / the connection closes (before `END`, or while the session lingers with `END` unread) |
//! | `GuestWrite` / `GuestClose` / `GuestStopClose` / `GuestReset` / `GuestStopReset` | the guest writes / half-closes / resets on the flow's vsock |
//! | `GuestRead` / `GuestStopReading` | the guest resumes / stops reading its vsock |
//! | `SrvReadGuest`, `SrvFlush`, `SrvSendHalfClose`, `Idle` | the session's two pumps are the production code under test; these actions move only model-only variables (DD-12), so the driver lets the runtime run to idle (`Composition::settle`) and the effect is compared through the projection |
//! | (conductor end) | no action: the session ends in the same runtime turn as its trigger (`GuestClose`, `GuestReset`, `BeginShutdown`, `Retire`, `SrvHalfCloseGuest`, `CliHalfClose`) when the client is reading; each trigger's handler (`Retire`, `GuestClose`, `GuestReset`, `BeginShutdown`, `SrvHalfCloseGuest`; `CliHalfClose` only queues the frame, so the end is observed at `SrvHalfCloseGuest`, the step that models the server reading it) runs the runtime to idle before the compare |
//! | `ConductorDeadline` | the injected clock advances past the conductor's one write deadline (1 s, C3 rule 5) and the runtime runs: with the client stalled no `END` is written; with the session lingering after `END` and the client's connection open, the permit drops |
//! | `CliCloseAfterEnd` | the wire client, having decoded `END`, closes its upgraded connection (C1) and the runtime runs: the server's lingering read meets EOF and the permit drops |
//! | `BeginShutdown` / `StageDone` / `OwnerStop` | `TunnelSupervisor::shutdown` is started (its cancel also drops a dial in flight, DD-12) / its return is awaited / the owner tears every lease down (the pool's lease phases are not the owner's to move) |
//!
//! # Projection (`State::from_driver`), C7
//!
//! `adm` ← `TunnelSupervisor::live_count()`. `ls` ← `GuestAddressPool::lease_observation()`
//! (`Admitted` ⇒ active, `Retiring` ⇒ retiring, absent ⇒ none; a released lease
//! is absent, so the model's `none` and `released` are one image). `slot`,
//! `dAlloc` ← the owner's `flow_observation()`: the host-opened flows (`dials`)
//! of each CID, mapped back to the model allocation that holds the CID.
//! `ph`, `cOut`, `cSent`, `cGot` ← what the wire client sent and received (the
//! model's `idle`, `selected` and `admitted` are one image until the client
//! sees a response). `gGot`, `gShut`, `evReset` ← the sim guest's vsock far
//! side (arbiter, below).
//!
//! **Not projected.** `la` (the address a lease holds): the production pool
//! never re-leases an address within the bound the pool's own cursor allows
//! (V4, floor 49,150 further assignments), so the model's re-lease at the
//! same address has no production image; the by-allocation dial that DD-6
//! pins never reads it, and `NoWrongInstance` is observed through `dAlloc`.
//! Model-only variables are the C7 list.
//!
//! **Arbiter.** The guest's received bytes, its received half-close and its
//! reset are facts the owner does not hold; the sim guest of the owner's own
//! effect seam (`SimGuestFlowIo`'s vsock far side) is their authentic arbiter.
//! Paired Tier-3 scenario: the same bytes-in/half-close/reset assertions
//! against a real guest process over a real vsock in the `cgroup-default`
//! group (CLI guest-lane tests `operator_tunnel_session`/`operator_tunnel_teardown`).
//!
//! # Replay status
//!
//! All thirteen named runs replay with no marker: `bulk_both_ways_completes`,
//! `client_half_close_first`, `guest_half_close_first`, `guest_reset_mid_transfer`,
//! `serve_shutdown_mid_transfer`, `serve_shutdown_client_stalled`, `service_stop_idle_session`,
//! `service_stop_mid_transfer`, `replaced_between_select_and_dial`, `early_responder_no_reader`,
//! `capacity_refused_before_101`, `client_vanishes_mid_dial` and `shutdown_cancels_dial_in_flight`.
//! With the conductor's end merged into its trigger's runtime turn (the spec's DD-12) and the
//! conductor selecting on the owner's lease fact (DD-10), production and model agree at every
//! compared step. `tunnel_session_conf_randomized` (`#[quint_run]`) replays under several seeds.
//!
//! Driver fidelity notes. `init` rebuilds the composition when a trace begins on a used driver
//! (a randomized run replays many traces through one driver). `CliStall` is the operator's
//! property: a connection opened afterwards starts stalled, and the response head the server wrote
//! to a stalled client (held on the wire, `WireClient::held_status`) is what the model's
//! `refused` and `est` mean. The guest's forwarded half-close frame precedes `END` and moves no
//! compared variable.
//!
//! Lane: `integration-tests`; `cargo xtask metal run --`.

#![allow(
    clippy::needless_pass_by_ref_mut,
    clippy::expect_used,
    clippy::panic,
    clippy::doc_markdown,
    clippy::unnecessary_wraps,
    clippy::too_many_lines,
    non_snake_case,
    reason = "a conformance driver asserts its own preconditions; protocol names are prose; \
              `switch!` binds each nondeterministic pick under the spec's own name; \
              handler signatures follow the action map"
)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use itf::Value;
use overdrive_core::guest_transport::dial::{DialPurpose, GuestAllocationDial};
use overdrive_core::guest_transport::wire::{ControlMessage, FlowId, FlowRefusal, KernelErrno};
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::GuestAttachmentLease;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_sim::adapters::flow_forwarder::SimShutdown;
use quint_connect::{Config, Driver, Result, State, Step, quint_run, quint_test, switch};
use serde::Deserialize;
use tokio::task::JoinHandle;

use super::GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION;
use super::GuestConnKey;
use super::GuestNetworkProvisioner;
use super::owner_acceptance::support::{Lease, remote};
use super::owner_acceptance::tunnel_harness::{Gate, GatedDial, Seen, WireClient};
use super::owner_acceptance::tunnel_route::{
    BOX, Fixture, PORT, fixture, seed_row, seed_running, seed_service,
};
use super::quint_itf::{self, ItfError, Qualified};
use crate::tunnel::select_tunnel_allocation;
use crate::tunnel::wire::{TunnelEnd, TunnelFrame};

use overdrive_testing::placement;

placement!(host_pure);

const MAIN: &str = "tunnel_conf";
const MODULE: &str = "tunnel_session";

/// The conductor's one end-write deadline (C3 rule 5).
const END_WRITE_DEADLINE: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
enum DriverError {
    #[error("action `{action}` is not enabled in the production state: {why}")]
    NotEnabled { action: &'static str, why: String },
}

fn not_enabled(action: &'static str, why: impl Into<String>) -> DriverError {
    DriverError::NotEnabled { action, why: why.into() }
}

/// The model's allocations 1 and 2 as production allocation ids.
fn alloc_id(a: i64) -> AllocationId {
    AllocationId::new(&format!("tunnel-conf-{a}")).expect("allocation id")
}

/// What the wire client has read and written so far.
#[derive(Default)]
struct Wire {
    client: Option<WireClient>,
    /// Frames the client has sent that the server has not yet read: the
    /// spec's client-to-server wire (`cSent` minus `srvRecv`). The driver
    /// delivers one at a time, at the step that models the server reading it
    /// (`SrvRelayClientData`, `SrvHalfCloseGuest`).
    outbox: VecDeque<TunnelFrame>,
    inbox: VecDeque<TunnelFrame>,
    eof: bool,
    c_sent: i64,
    c_got: i64,
    c_out: String,
    /// The operator's connection closed (`ClientGone`, or `CliCloseAfterEnd`
    /// once it read `END`, its outcome kept in `c_out`).
    gone: bool,
    /// The operator stopped reading (`CliStall`): the END write blocks.
    stalled: bool,
}

impl Wire {
    /// Moves everything the server has sent into the inbox (non-blocking).
    fn fill(&mut self) {
        let Some(client) = self.client.as_mut() else { return };
        loop {
            match client.try_frame() {
                Seen::Frame(frame) => self.inbox.push_back(frame),
                Seen::Eof => {
                    self.eof = true;
                    return;
                }
                Seen::Nothing => return,
            }
        }
    }
}

struct TunnelDriver {
    /// The model's `gReads` (an input, not projected): whether the guest
    /// application reads its vsock; applied to the flow once one exists.
    guest_reading: bool,
    rt: tokio::runtime::Runtime,
    f: Fixture,
    gate: Arc<Gate>,
    leases: BTreeMap<i64, (Lease, GuestConnKey)>,
    /// Flows the guest opened to fill an allocation's quota.
    fill: Vec<FlowId>,
    rows: u64,
    sel: Option<i64>,
    flow: Option<FlowId>,
    dial_index: usize,
    wire: RefCell<Wire>,
    /// The 101 head is held on the wire between `Dial` and `Upgrade`: the
    /// connection task cannot flush it, so hyper's upgrade has not resolved
    /// (the model's `ph: est, up: false` window, C5).
    upgrade_held: Cell<bool>,
    shutdown: Option<JoinHandle<()>>,
    /// Whether a trace has begun on this composition (`init` ran).
    started: bool,
}

fn process_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("current-thread runtime with paused time")
}

impl TunnelDriver {
    /// The model's `init`: allocation 1 holds an active lease with a Running
    /// row; the Service declares the tunnel port.
    fn fresh() -> Self {
        let rt = process_runtime();
        let mut f = rt.block_on(fixture(0x7011));
        let gate = Arc::new(Gate::default());
        let owner = Arc::clone(&f.c.owner) as Arc<dyn GuestAllocationDial>;
        f.state.guest_alloc_dial = Arc::new(GatedDial::new(owner, Arc::clone(&gate)));
        rt.block_on(seed_service(&f, BOX, &[PORT]));
        let mut driver = Self {
            rt,
            f,
            gate,
            leases: BTreeMap::new(),
            fill: Vec::new(),
            guest_reading: true,
            rows: 0,
            sel: None,
            flow: None,
            dial_index: 0,
            wire: RefCell::new(Wire::default()),
            upgrade_held: Cell::new(false),
            shutdown: None,
            started: false,
        };
        driver.lease(1);
        driver.row_write(1);
        driver
    }

    fn settle(&self) {
        self.rt.block_on(self.f.c.settle());
        // A session that ended before its upgrade resolved (C5 pre-upgrade
        // cancel) leaves no `Upgrade` step: the network then delivers the held
        // head, and the connection closes with no `END`.
        if self.upgrade_held.get() && self.f.state.tunnels.live_count() == 0 {
            self.release_upgrade_hold();
            self.rt.block_on(self.f.c.settle());
        }
    }

    /// Ends the hold on the 101 head; the operator's own stall (`CliStall`)
    /// still applies.
    fn release_upgrade_hold(&self) {
        self.upgrade_held.set(false);
        let mut wire = self.wire.borrow_mut();
        let stalled = wire.stalled;
        if let Some(client) = wire.client.as_mut() {
            client.stall(stalled);
        }
    }

    fn lease(&mut self, a: i64) {
        let name = format!("tunnel-conf-{a}");
        let (lease, session) = self.rt.block_on(self.f.c.active_lease(&name, &[PORT]));
        self.leases.insert(a, (lease, session));
    }

    fn lease_of(&self, a: i64, action: &'static str) -> std::result::Result<&Lease, DriverError> {
        self.leases
            .get(&a)
            .map(|(lease, _)| lease)
            .ok_or_else(|| not_enabled(action, format!("allocation {a} holds no lease")))
    }

    fn row_write(&mut self, a: i64) {
        self.rows += 1;
        let (lease, _) = &self.leases[&a];
        self.rt.block_on(seed_running(&self.f, lease, BOX, self.rows));
    }

    fn row_clear(&mut self, a: i64) {
        self.rows += 1;
        let alloc = alloc_id(a);
        self.rt.block_on(seed_row(&self.f, &alloc, BOX, AllocState::Terminated, self.rows, None));
    }

    /// C6 step 1 (DD-11): the stop path's lease retire. Only the lease phase
    /// moves (`GuestAddressPool::retire`, what the action shim's
    /// `retire_guest_network_lease` calls); nothing is aborted yet, and no
    /// production code runs until a later step lets it.
    fn retire(&mut self, a: i64) -> Result {
        let lease = self.lease_of(a, "Retire")?;
        let alloc = lease.alloc.clone();
        if !self.f.c.pool.retire(&alloc) {
            return Err(not_enabled("Retire", format!("{alloc} holds no admitted lease")).into());
        }
        // The conductor selects on the owner's lease fact: a reading client's
        // session ends in this same turn (DD-12 (e)), so the runtime runs now.
        self.settle();
        Ok(())
    }

    /// C6 step 3: the owner's teardown of a retired lease aborts the
    /// allocation's stream and releases its slot and quota place.
    fn owner_abort(&mut self, a: i64) -> Result {
        let lease = self.lease_of(a, "OwnerAbort")?;
        let (alloc, plan) = (lease.alloc.clone(), lease.plan.clone());
        let leases = self.f.c.pool.lease_observation().leases;
        if leases.get(&alloc).map(crate::guest_network::GuestLeaseView::state)
            != Some(GuestAttachmentLease::Retiring)
        {
            return Err(not_enabled("OwnerAbort", format!("{alloc} is not retiring")).into());
        }
        self.rt.block_on(self.f.c.owner.teardown(&plan)).expect("the owner tears the lease down");
        self.settle();
        Ok(())
    }

    /// The shim's teardown then release of a retired lease (C6 steps 3, 4).
    fn release(&mut self, a: i64) -> Result {
        let lease = self.lease_of(a, "Release")?;
        let (alloc, plan) = (lease.alloc.clone(), lease.plan.clone());
        self.rt.block_on(self.f.c.owner.teardown(&plan)).expect("the owner tears the lease down");
        self.f.c.pool.release(&alloc);
        self.leases.remove(&a);
        self.settle();
        Ok(())
    }

    fn quota_set(&mut self, full: bool) -> Result {
        if full {
            let leases: Vec<Lease> = self.leases.values().map(|(l, _)| l.clone()).collect();
            for lease in &leases {
                for seq in 1..=GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION {
                    let (_, flow) = self.f.c.open_tcp_flow(lease, seq, remote(443), 10_000 + seq);
                    self.fill.push(flow);
                }
            }
        } else {
            for flow in std::mem::take(&mut self.fill) {
                self.f.c.io.guest_closes(flow);
            }
        }
        self.settle();
        Ok(())
    }

    /// The production selection over the store's rows: pinned to `a`, or
    /// unpinned and required to refuse.
    fn select(&mut self, a: Option<i64>) -> Result {
        let rows = self.rt.block_on(self.f.state.obs.alloc_status_rows()).expect("rows");
        let workload = WorkloadId::new(BOX).expect("workload id");
        let pin = a.map(alloc_id);
        let chosen = select_tunnel_allocation(&rows, &workload, &self.f.node, pin.as_ref());
        match (a, chosen) {
            (Some(a), Ok(chosen)) if chosen == alloc_id(a) => {
                self.sel = Some(a);
                Ok(())
            }
            (None, Err(_)) => Ok(()),
            (_, other) => {
                Err(not_enabled("Select", format!("the production rule answered {other:?}")).into())
            }
        }
    }

    fn open_request(&mut self, pin: Option<i64>) -> Result {
        let alloc = pin.map(|a| alloc_id(a).to_string());
        let client =
            self.rt.block_on(WireClient::request(&self.f.state, BOX, PORT, alloc.as_deref()));
        // The operator's stall is a property of the operator, not of one
        // connection: a client that stopped reading before it connected is
        // stalled from its first byte.
        client.stall(self.wire.borrow().stalled);
        self.wire.borrow_mut().client = Some(client);
        self.settle();
        // A panic of the server's connection task (a scaffold the request
        // reached) is re-raised here, so a pending run fails for its reason.
        let mut client = self.wire.borrow_mut().client.take();
        if let Some(client) = client.as_mut() {
            self.rt.block_on(client.raise_server_panic());
        }
        self.wire.borrow_mut().client = client;
        Ok(())
    }

    fn status(&self) -> Option<u16> {
        self.wire
            .borrow_mut()
            .client
            .as_mut()
            .and_then(|client| client.status().or_else(|| client.held_status()))
    }

    fn require_refused(&self, action: &'static str) -> Result {
        match self.status() {
            Some(101) => Err(not_enabled(action, "the handler answered 101").into()),
            Some(_) => Ok(()),
            None => Err(not_enabled(action, "the handler gave no refusal").into()),
        }
    }

    fn admit(&mut self) -> Result {
        let sel = self.sel.ok_or_else(|| not_enabled("Admit", "no allocation was selected"))?;
        self.open_request(Some(sel))?;
        // An admitted session parks at its (gated) dial: no response yet.
        if self.status().is_none() && self.gate.waiting() != 1 {
            return Err(
                not_enabled("Admit", "the handler neither refused nor reached its dial").into()
            );
        }
        Ok(())
    }

    fn admit_closed(&mut self) -> Result {
        if self.wire.borrow().client.is_none() {
            self.open_request(None)?;
        } else {
            self.settle();
        }
        self.require_refused("AdmitClosed")
    }

    /// The model alloc whose CID the owner's last dial connected to.
    fn dialled(&self) -> Option<(i64, FlowId)> {
        let dials = self.f.c.io.dials();
        let record = dials.get(self.dial_index)?;
        let flow = record.request?.flow();
        let a =
            self.leases.iter().find(|(_, (lease, _))| lease.cid == record.cid).map(|(a, _)| *a)?;
        Some((a, flow))
    }

    fn dial(&mut self) -> Result {
        // The handler answers `101`, but the head stays unflushed (the
        // connection task cannot write it) until `Upgrade`: the pre-upgrade
        // window the model's `ph: est, up: false` names.
        if let Some(client) = self.wire.borrow().client.as_ref() {
            client.stall(true);
        }
        self.upgrade_held.set(true);
        self.gate.open();
        self.settle();
        let Some((a, flow)) = self.dialled() else {
            return Err(not_enabled("Dial", "the owner opened no dial").into());
        };
        let session = self.leases[&a].1;
        self.f.c.guest_sends(session, ControlMessage::Paired { flow });
        self.settle();
        self.flow = Some(flow);
        self.apply_guest_reading();
        self.dial_index += 1;
        if self.status() != Some(101) {
            return Err(
                not_enabled("Dial", format!("the handler answered {:?}", self.status())).into()
            );
        }
        Ok(())
    }

    /// `hyper::upgrade::on` resolves: the client completes the upgrade (the
    /// held `101` reaches it) and the runtime runs the session's conductor.
    /// A stalled operator's full pipe does not block the small head, so the
    /// head is let through whatever the operator's stall; the stall then
    /// applies again to every later write.
    fn upgrade(&mut self) -> Result {
        if !self.upgrade_held.get() {
            return Err(not_enabled("Upgrade", "no 101 is awaiting its upgrade").into());
        }
        self.upgrade_held.set(false);
        {
            let wire = self.wire.borrow();
            if let Some(client) = wire.client.as_ref() {
                // Only the held 101 head passes a stalled operator's stall; a
                // later write (the conductor's `END`) stays held, so the
                // session waits for `ConductorDeadline` as the model says.
                if wire.stalled {
                    client.pass_one_write();
                } else {
                    client.stall(false);
                }
            }
        }
        self.settle();
        let mut wire = self.wire.borrow_mut();
        let stalled = wire.stalled;
        let client = wire.client.as_mut().ok_or_else(|| not_enabled("Upgrade", "no connection"))?;
        client.stall(stalled);
        if client.status() != Some(101) {
            return Err(not_enabled("Upgrade", "the client did not read the 101").into());
        }
        Ok(())
    }

    fn dial_refused(&mut self) -> Result {
        self.gate.open();
        self.settle();
        self.require_refused("DialRefused")
    }

    fn dial_fail(&mut self) -> Result {
        self.gate.open();
        self.settle();
        let Some((a, flow)) = self.dialled() else {
            return Err(not_enabled("DialFail", "the owner opened no dial").into());
        };
        let session = self.leases[&a].1;
        self.f.c.guest_sends(
            session,
            ControlMessage::Refused {
                flow,
                refusal: FlowRefusal::ApplicationRefused { errno: KernelErrno::ECONNREFUSED },
            },
        );
        self.dial_index += 1;
        self.settle();
        self.require_refused("DialFail")
    }

    /// The client sends a `DATA` frame: it is on the wire until the server's
    /// read of it (`SrvRelayClientData`).
    fn cli_send(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        if wire.client.is_none() {
            return Err(not_enabled("CliSend", "no connection").into());
        }
        wire.outbox.push_back(TunnelFrame::Data(Bytes::from_static(b"x")));
        // `cSent` counts the frame the client wrote; the real check that the
        // bytes arrived is the guest-side `gGot` (the sim guest's far side).
        wire.c_sent += 1;
        Ok(())
    }

    /// The client's `HALF_CLOSE` is on the wire behind its `DATA`.
    fn cli_half_close(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        if wire.client.is_none() {
            return Err(not_enabled("CliHalfClose", "no connection").into());
        }
        wire.outbox.push_back(TunnelFrame::HalfClose);
        Ok(())
    }

    /// The server reads the next frame on the wire (`SrvRelayClientData`: a
    /// `DATA` frame it writes to the guest to completion; `SrvHalfCloseGuest`:
    /// the `HALF_CLOSE` it answers with `shutdown_write`): the frame reaches
    /// the production session, which the runtime then runs to idle.
    fn srv_reads_client(&mut self, action: &'static str, half_close: bool) -> Result {
        let mut wire = self.wire.borrow_mut();
        let next_is_expected = matches!(
            (wire.outbox.front(), half_close),
            (Some(TunnelFrame::Data(_)), false) | (Some(TunnelFrame::HalfClose), true)
        );
        if !next_is_expected {
            return Err(not_enabled(
                action,
                format!("the next frame on the client wire is {:?}", wire.outbox.front()),
            )
            .into());
        }
        let frame = wire.outbox.pop_front().expect("the front frame was just matched");
        let client = wire.client.as_mut().ok_or_else(|| not_enabled(action, "no connection"))?;
        self.rt.block_on(client.send(&frame));
        drop(wire);
        self.settle();
        Ok(())
    }

    fn cli_recv(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        wire.fill();
        while matches!(wire.inbox.front(), Some(TunnelFrame::HalfClose)) {
            wire.inbox.pop_front();
        }
        match wire.inbox.pop_front() {
            // `cGot` counts payload bytes of `DATA` frames actually decoded
            // off the wire by the client codec.
            Some(TunnelFrame::Data(bytes)) => {
                wire.c_got += i64::try_from(bytes.len())?;
                Ok(())
            }
            other => Err(not_enabled("CliRecv", format!("the next frame is {other:?}")).into()),
        }
    }

    fn client_sees_end(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        wire.fill();
        // The guest's forwarded half-close (`SrvSendHalfClose`) precedes the
        // `END` and moves no compared variable (model-only).
        while matches!(wire.inbox.front(), Some(TunnelFrame::HalfClose)) {
            wire.inbox.pop_front();
        }
        match wire.inbox.pop_front() {
            // `cOut` is the `END` cause decoded from the frame (or `lost`
            // below, when the connection closed with no `END`).
            Some(TunnelFrame::End(cause)) => {
                wire.c_out = String::from(match cause {
                    TunnelEnd::Completed => "completed",
                    TunnelEnd::GuestReset => "reset",
                    TunnelEnd::AllocationEnded => "alloc",
                    TunnelEnd::ServeShutdown => "shutdown",
                });
                Ok(())
            }
            other => {
                Err(not_enabled("ClientSeesEnd", format!("the next frame is {other:?}")).into())
            }
        }
    }

    fn client_sees_lost(&mut self) -> Result {
        // A stalled operator sees a session's loss by reading again: its
        // connection's pending head write (a session cancelled before its
        // upgrade resolved) then completes and the connection closes.
        if self.f.state.tunnels.live_count() == 0 {
            if let Some(client) = self.wire.borrow().client.as_ref() {
                client.stall(false);
            }
            self.settle();
        }
        let mut wire = self.wire.borrow_mut();
        wire.fill();
        if wire.eof && wire.inbox.iter().all(|f| !matches!(f, TunnelFrame::End(_))) {
            wire.c_out = String::from("lost");
            Ok(())
        } else {
            Err(not_enabled("ClientSeesLost", "the connection did not close without an END").into())
        }
    }

    fn cli_stall(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        if let Some(client) = wire.client.as_ref() {
            client.stall(true);
        }
        wire.stalled = true;
        Ok(())
    }

    fn client_gone(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        let client =
            wire.client.take().ok_or_else(|| not_enabled("ClientGone", "no connection"))?;
        // A closed connection fails the server's write whether or not the
        // operator had stopped reading: the stall is lifted so the writer the
        // stall holds meets the closed pipe.
        client.stall(false);
        client.vanish();
        wire.gone = true;
        drop(wire);
        self.settle();
        Ok(())
    }

    /// The CLI decoded `END` and closes its upgraded connection (C1: it exits
    /// on `END`); the server's lingering read meets EOF and the permit drops.
    fn cli_close_after_end(&mut self) -> Result {
        let mut wire = self.wire.borrow_mut();
        if matches!(wire.c_out.as_str(), "" | "lost") {
            return Err(not_enabled("CliCloseAfterEnd", "the client has not read an END").into());
        }
        let client = wire
            .client
            .take()
            .ok_or_else(|| not_enabled("CliCloseAfterEnd", "no connection"))?;
        client.stall(false);
        client.vanish();
        wire.gone = true;
        drop(wire);
        self.settle();
        Ok(())
    }

    fn guest_flow(&self, action: &'static str) -> std::result::Result<FlowId, DriverError> {
        self.flow.ok_or_else(|| not_enabled(action, "no flow is established"))
    }

    fn guest_write(&mut self) -> Result {
        let flow = self.guest_flow("GuestWrite")?;
        self.f.c.io.stream_guest_write(flow, b"r");
        self.settle();
        Ok(())
    }

    fn guest_end(
        &mut self,
        action: &'static str,
        end: crate::guest_network::flow_io::sim::SimGuestStreamEnd,
    ) -> Result {
        let flow = self.guest_flow(action)?;
        self.f.c.io.guest_ends_stream(flow, end);
        // The session ends in the same turn when the client is reading (DD-12 (e)).
        self.settle();
        Ok(())
    }

    fn guest_reads(&mut self, reads: bool) -> Result {
        self.guest_reading = reads;
        self.apply_guest_reading();
        self.settle();
        Ok(())
    }

    /// The guest application's reading, applied to the session's flow once the
    /// guest's vsock for it exists.
    fn apply_guest_reading(&self) {
        let Some(flow) = self.flow else { return };
        let vsock = self.f.c.io.vsock_of(flow);
        if self.guest_reading {
            vsock.peer_resume_reading();
        } else {
            vsock.peer_stop_reading();
        }
    }

    /// The one write deadline expires with the client stalled (the flush or the
    /// `END` write blocks), or with the session lingering after `END` and the
    /// client's connection still open (C3 rule 5); either way the clock moves.
    fn conductor_deadline(&mut self) -> Result {
        let (stalled, connected) = {
            let wire = self.wire.borrow();
            (wire.stalled, wire.client.is_some())
        };
        if !stalled && !connected {
            return Err(not_enabled("ConductorDeadline", "no connection is open").into());
        }
        self.rt.block_on(self.f.c.advance(END_WRITE_DEADLINE));
        self.settle();
        Ok(())
    }

    fn begin_shutdown(&mut self) -> Result {
        let tunnels = Arc::clone(&self.f.state.tunnels);
        self.shutdown = Some(self.rt.spawn(async move { tunnels.shutdown().await }));
        self.settle();
        Ok(())
    }

    fn stage_done(&mut self) -> Result {
        self.settle();
        let task =
            self.shutdown.take().ok_or_else(|| not_enabled("StageDone", "shutdown never began"))?;
        if !task.is_finished() {
            self.shutdown = Some(task);
            return Err(
                not_enabled("StageDone", "the supervisor's shutdown has not returned").into()
            );
        }
        if let Err(error) = self.rt.block_on(task)
            && error.is_panic()
        {
            std::panic::resume_unwind(error.into_panic());
        }
        Ok(())
    }

    /// `serve` shutdown's last stage: the guest-flow owner stops and tears
    /// every lease down; the pool's lease phases are not the owner's to move.
    fn owner_stop(&mut self) -> Result {
        let plans: Vec<_> = self.leases.values().map(|(l, _)| l.plan.clone()).collect();
        for plan in plans {
            self.rt
                .block_on(self.f.c.owner.teardown(&plan))
                .expect("the owner tears the lease down");
        }
        self.settle();
        Ok(())
    }
}

impl Driver for TunnelDriver {
    type State = TunnelState;

    fn config() -> Config {
        Config { state: &[], nondet: &["tunnel_conf::tunnel_session::conf_step"] }
    }

    fn step(&mut self, step: &Step) -> Result {
        use crate::guest_network::flow_io::sim::SimGuestStreamEnd;
        switch!(step {
            // `init`: the composition `fresh()` booted (allocation 1 leased and
            // Running); the production runtime is run to idle before the first compare.
            init => {
                // A randomized run replays many traces through one driver:
                // each `init` starts from a freshly booted composition.
                if self.started {
                    *self = Self::fresh();
                }
                self.started = true;
                self.settle();
            },
            Lease(a: i64, addr: i64) => { let _ = addr; self.lease(a) },
            Retire(a: i64) => self.retire(a)?,
            OwnerAbort(a: i64) => self.owner_abort(a)?,
            Release(a: i64) => self.release(a)?,
            RowWrite(a: i64) => self.row_write(a),
            RowClear(a: i64) => self.row_clear(a),
            QuotaSet(full: bool) => self.quota_set(full)?,
            Select(a: i64) => self.select(Some(a))?,
            SelectRefused => { self.select(None)?; self.open_request(None)?; self.require_refused("SelectRefused")? },
            Admit => self.admit()?,
            AdmitClosed => self.admit_closed()?,
            Dial => self.dial()?,
            Upgrade => self.upgrade()?,
            DialRefused => self.dial_refused()?,
            DialFail => self.dial_fail()?,
            CliSend => self.cli_send()?,
            CliHalfClose => self.cli_half_close()?,
            SrvRelayClientData => self.srv_reads_client("SrvRelayClientData", false)?,
            SrvHalfCloseGuest => self.srv_reads_client("SrvHalfCloseGuest", true)?,
            GuestWrite => self.guest_write()?,
            GuestRead => self.guest_reads(true)?,
            GuestStopReading => self.guest_reads(false)?,
            GuestClose => self.guest_end("GuestClose", SimGuestStreamEnd::HalfClose)?,
            GuestStopClose => self.guest_end("GuestStopClose", SimGuestStreamEnd::HalfClose)?,
            GuestReset => self.guest_end("GuestReset", SimGuestStreamEnd::Reset)?,
            GuestStopReset => self.guest_end("GuestStopReset", SimGuestStreamEnd::Reset)?,
            SrvReadGuest => self.settle(),
            SrvFlush => self.settle(),
            SrvSendHalfClose => self.settle(),
            CliRecv => self.cli_recv()?,
            ConductorDeadline => self.conductor_deadline()?,
            ClientSeesEnd => self.client_sees_end()?,
            ClientSeesLost => self.client_sees_lost()?,
            CliStall => self.cli_stall()?,
            CliCloseAfterEnd => self.cli_close_after_end()?,
            ClientGone => self.client_gone()?,
            BeginShutdown => self.begin_shutdown()?,
            StageDone => self.stage_done()?,
            OwnerStop => self.owner_stop()?,
            Idle => self.settle(),
        })
    }
}

// ----- the compared state ------------------------------------------------------

/// The compared `tunnel_session` variables (module doc § Projection).
#[derive(Debug, Clone, PartialEq, Eq)]
struct TunnelState {
    ls: BTreeMap<i64, String>,
    ph: String,
    d_alloc: i64,
    slot: i64,
    adm: bool,
    c_sent: i64,
    c_got: i64,
    c_out: String,
    g_got: i64,
    g_shut: bool,
    ev_reset: bool,
}

#[derive(Debug, thiserror::Error)]
enum ProjectionError {
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
}

/// The model's `none` and `released` are one image (a released lease is absent
/// from the pool); `idle`, `selected` and `admitted` are one image until the
/// client sees a response.
fn lease_image(raw: &str) -> String {
    if raw == "released" { "none".to_owned() } else { raw.to_owned() }
}

fn phase_image(raw: &str) -> String {
    match raw {
        "idle" | "selected" | "admitted" => "pre".to_owned(),
        other => other.to_owned(),
    }
}

impl TunnelState {
    fn from_value(value: &Value) -> std::result::Result<Self, ProjectionError> {
        let vars = Qualified::of(value, MAIN, MODULE)?;
        let st = vars.var("st")?;
        let f = |name: &str| quint_itf::field(st, name);
        Ok(Self {
            ls: quint_itf::int_map(f("ls")?, |v| Ok(lease_image(&quint_itf::string(v)?)))?,
            ph: phase_image(&quint_itf::string(f("ph")?)?),
            d_alloc: quint_itf::int(f("dAlloc")?)?,
            slot: quint_itf::int(f("slot")?)?,
            adm: quint_itf::boolean(f("adm")?)?,
            c_sent: quint_itf::int(f("cSent")?)?,
            c_got: quint_itf::int(f("cGot")?)?,
            c_out: quint_itf::string(f("cOut")?)?,
            g_got: quint_itf::int(f("gGot")?)?,
            g_shut: quint_itf::boolean(f("gShut")?)?,
            ev_reset: quint_itf::boolean(f("evReset")?)?,
        })
    }
}

/// A guest reset is the SHUTDOWN-both the host's vsock for the flow received.
fn guest_reset_the_stream(vsock: &overdrive_sim::adapters::flow_forwarder::SimSocket) -> bool {
    vsock.received_shutdown() == Some(SimShutdown::Both)
}

impl<'de> Deserialize<'de> for TunnelState {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

impl State<TunnelDriver> for TunnelState {
    fn from_spec(value: Value) -> Result<Self> {
        Ok(Self::from_value(&value)?)
    }

    fn from_driver(driver: &TunnelDriver) -> Result<Self> {
        // Leases: the pool's observation.
        let leases = driver.f.c.pool.lease_observation().leases;
        let ls = [1_i64, 2]
            .into_iter()
            .map(|a| {
                let image =
                    match leases.get(&alloc_id(a)).map(crate::guest_network::GuestLeaseView::state)
                    {
                        None => "none",
                        Some(GuestAttachmentLease::Admitted) => "active",
                        Some(GuestAttachmentLease::Retiring) => "retiring",
                    };
                (a, image.to_owned())
            })
            .collect();

        // `slot` and `dAlloc` (C7): the owner's `flow_observation()`. The model's
        // slot is the tunnel session's own host-opened flow, so it is the
        // `DialPurpose::Relay` entries of each CID's `dials` (a dial in flight,
        // then its paired stream), read by purpose. `held_flows` also counts
        // guest-opened flows and datagrams, which `QuotaSet` opens as the
        // model's quota fill (a driver input, not the session's slot), so it
        // cannot stand for the session. `slot` is the sum over the leased CIDs
        // and `dAlloc` the model allocation whose CID holds one.
        let observed = driver.rt.block_on(driver.f.c.observe());
        let mut slot = 0_i64;
        let mut d_alloc = 0_i64;
        for (a, (lease, _)) in &driver.leases {
            let held = observed.cids.get(&lease.cid).map_or(0, |cid| {
                cid.dials.values().filter(|dial| dial.purpose == DialPurpose::Relay).count()
            });
            if held > 0 {
                slot += i64::try_from(held).unwrap_or(i64::MAX);
                d_alloc = *a;
            }
        }

        // The operator's side: what the wire client sent and received.
        let mut wire = driver.wire.borrow_mut();
        wire.fill();
        // A client that stopped reading cannot read the response head the
        // server wrote; the head held on the stalled wire is the server's
        // decision.
        let status = wire
            .client
            .as_mut()
            .and_then(|client| client.status().or_else(|| client.held_status()));
        let ended =
            wire.gone || wire.eof || wire.inbox.iter().any(|f| matches!(f, TunnelFrame::End(_)));
        // A session cancelled between the 101 and the upgrade resolving writes
        // no `END`, and a stalled operator's connection (hyper's head write)
        // stays open: the session's end is the supervisor holding no permit.
        let live = driver.f.state.tunnels.live_count();
        let ph = match status {
            None if wire.gone => "ended",
            None => "pre",
            Some(101) if ended || live == 0 => "ended",
            Some(101) => "est",
            Some(_) => "refused",
        };

        // The guest's side: the sim guest at the owner's effect seam is the
        // arbiter. The session's flow is host-opened (a dial), so what the host
        // wrote toward the guest and its half-close are the dialer's side of the
        // flow's stream; a guest reset is the SHUTDOWN-both the guest's vsock
        // received.
        let (g_got, g_shut, ev_reset) = driver.flow.map_or((0, false, false), |flow| {
            // conformance-lint: sim-arbiter-ok the bytes and half-close the host sent toward the guest are facts the owner does not hold; the owner's effect-seam sim guest is their arbiter, paired Tier-3 scenario in the cgroup-default guest lane
            let stream = driver.f.c.io.stream_observation(flow);
            // conformance-lint: sim-arbiter-ok a guest reset is a fact the owner does not hold; the owner's effect-seam sim guest is its arbiter, paired Tier-3 scenario in the cgroup-default guest lane
            let reset =
                driver.f.c.io.vsock_half(flow).is_some_and(|vsock| guest_reset_the_stream(&vsock));
            (i64::try_from(stream.to_guest.len()).unwrap_or(i64::MAX), stream.host_shut, reset)
        });

        Ok(Self {
            ls,
            ph: ph.to_owned(),
            d_alloc,
            slot,
            adm: live > 0,
            c_sent: wire.c_sent,
            c_got: wire.c_got,
            c_out: wire.c_out.clone(),
            g_got,
            g_shut,
            ev_reset,
        })
    }
}

impl Drop for TunnelDriver {
    fn drop(&mut self) {
        // Release anything the production runtime still holds before the
        // composition drops.
        self.wire.get_mut().client = None;
    }
}

// ----- the runs ----------------------------------------------------------------
//
// One `#[quint_test]` per named run of `checks.toml` on the conformance main
// `tunnel_conf` (`max_samples = 1`), plus `#[quint_run]` randomized traces
// with the seed printed on failure. All replay against the production
// composition (module doc § Replay status).

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "bulk_both_ways_completes",
    max_samples = 1
)]
fn tunnel_bulk_both_ways_completes() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "client_half_close_first",
    max_samples = 1
)]
fn tunnel_client_half_close_first() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "guest_half_close_first",
    max_samples = 1
)]
fn tunnel_guest_half_close_first() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "guest_reset_mid_transfer",
    max_samples = 1
)]
fn tunnel_guest_reset_mid_transfer() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "service_stop_mid_transfer",
    max_samples = 1
)]
fn tunnel_service_stop_mid_transfer() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "service_stop_idle_session",
    max_samples = 1
)]
fn tunnel_service_stop_idle_session() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "serve_shutdown_mid_transfer",
    max_samples = 1
)]
fn tunnel_serve_shutdown_mid_transfer() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "serve_shutdown_client_stalled",
    max_samples = 1
)]
fn tunnel_serve_shutdown_client_stalled() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "replaced_between_select_and_dial",
    max_samples = 1
)]
fn tunnel_replaced_between_select_and_dial() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "early_responder_no_reader",
    max_samples = 1
)]
fn tunnel_early_responder_no_reader() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "capacity_refused_before_101",
    max_samples = 1
)]
fn tunnel_capacity_refused_before_101() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "client_vanishes_mid_dial",
    max_samples = 1
)]
fn tunnel_client_vanishes_mid_dial() -> impl Driver {
    TunnelDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    test = "shutdown_cancels_dial_in_flight",
    max_samples = 1
)]
fn tunnel_shutdown_cancels_dial_in_flight() -> impl Driver {
    TunnelDriver::fresh()
}

/// Randomized traces of the conformance main (seed printed on failure).
/// CONTRACT_SHAPE: bounded-change.
#[quint_run(
    spec = "../../specs/quint/operator-tunnel/tunnel_session.qnt",
    main = "tunnel_conf",
    max_samples = 30
)]
fn tunnel_session_conf_randomized() -> impl Driver {
    TunnelDriver::fresh()
}
