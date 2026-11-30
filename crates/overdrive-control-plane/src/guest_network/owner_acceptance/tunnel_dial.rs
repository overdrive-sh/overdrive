//! Operator TCP tunnel — the owner's by-allocation dial and the split stream
//! (feature-delta C4), and the atomicity of the existing by-address dial
//! (DD-9).
//!
//! Stories: US-OTT-4 (a tunnel never reaches an instance that is not the
//! current Running instance of the named Service; only declared ports),
//! US-OTT-2 (independent directions), US-OTT-3 (an owner abort ends a
//! session; nothing is left held). Boundary scenarios 3 (an unrelated sibling
//! instance is untouched), 4 (a stale `Running` row for a retired allocation
//! never opens) and 5 (a dropped stream releases its slot). Quint run
//! `replaced_between_select_and_dial` is the model's form of the stale-row
//! scenario. Tier 1, default lane, in-process owner over the seam's sim.
//!
//! `dial_allocation` and `GuestStream::into_split` are scaffolds, so the
//! scenarios that drive them are pending: each keeps its full executable
//! body and is marked `#[should_panic]` with the scaffold's message, and a
//! panic inside a spawned dial is re-raised at the point the body first needs
//! the dial (so the pending marker matches the scaffold, not a downstream
//! assertion).

use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;

use overdrive_core::guest_transport::dial::{
    DialPurpose, GuestAllocationDial, GuestDialError, GuestStream, GuestStreamDial, GuestStreamEnd,
};
use overdrive_core::guest_transport::wire::{ControlMessage, FlowId};
use overdrive_core::id::AllocationId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::mtls_resolve::MtlsResolution;
use overdrive_sim::adapters::SimMtlsResolve;
use tokio::task::JoinHandle;

use super::support::{Composition, Lease, remote, sent_to, vip_range};
use crate::guest_network::flow_io::sim::{SimGuestStreamEnd, VsockShutdownOp};
use crate::guest_network::{
    DialObservation, DialPhase, ForwardingActivation, GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION,
    GuestConnKey, GuestNetworkProvisioner, GuestOwnerObservation, SharedGuestNetworkOwner,
};

use overdrive_testing::placement;

placement!(host_pure);

const PORT: u16 = 8080;
const OTHER_PORT: u16 = 9090;

type DialResult = Result<GuestStream, GuestDialError>;

fn port(raw: u16) -> ListenPort {
    ListenPort::new(raw).expect("non-zero port")
}

/// A booted owner with one Active lease declaring `PORT`, its control
/// session live.
async fn serving(seed: u64, name: &str) -> (Composition, Lease, GuestConnKey) {
    let c = Composition::booted(seed).await;
    let (lease, session) = c.active_lease(name, &[PORT]).await;
    (c, lease, session)
}

/// A booted owner whose pool has exactly one usable guest address/CID, so a
/// retired allocation's address is leased again at once.
async fn one_cid_composition(seed: u64) -> Composition {
    let prefix = "100.95.0.0/30".parse().expect("a valid one-CID prefix");
    let gateway = Ipv4Addr::new(100, 95, 0, 1);
    let resolve = SimMtlsResolve::new(std::collections::BTreeMap::new(), MtlsResolution::NonMesh);
    let c = Composition::with_prefix(resolve, vip_range(), prefix, gateway, seed);
    c.boot().await;
    c
}

fn spawn_alloc_dial(
    c: &Composition,
    alloc: &AllocationId,
    raw_port: u16,
) -> JoinHandle<DialResult> {
    let owner = Arc::clone(&c.owner);
    let alloc = alloc.clone();
    tokio::spawn(async move { owner.dial_allocation(&alloc, port(raw_port)).await })
}

/// Re-raises a panic of the spawned dial (a scaffold's RED message), else
/// returns the dial's result.
async fn joined(handle: JoinHandle<DialResult>) -> DialResult {
    match handle.await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("the dial task was cancelled: {error}"),
    }
}

/// Settles, re-raising a panic of the spawned dial if it already ended, and
/// returns the host-origin flow id of the `index`-th dial.
async fn pending_flow(c: &Composition, task: &mut JoinHandle<DialResult>, index: usize) -> FlowId {
    c.settle().await;
    if task.is_finished() {
        match task.await {
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            other => panic!(
                "the dial ended before the guest answered: {:?}",
                other.map(|r| r.map(|_| ()))
            ),
        }
    }
    c.dial_flow(index)
}

/// A by-allocation dial of `alloc`'s `PORT` paired by the guest on `session`.
async fn paired_alloc_dial(
    c: &Composition,
    session: GuestConnKey,
    alloc: &AllocationId,
    raw_port: u16,
    index: usize,
) -> (GuestStream, FlowId) {
    let mut task = spawn_alloc_dial(c, alloc, raw_port);
    let flow = pending_flow(c, &mut task, index).await;
    c.guest_sends(session, ControlMessage::Paired { flow });
    c.settle().await;
    (joined(task).await.expect("the dial pairs"), flow)
}

/// A by-address `Relay` dial that is paired (the existing driving port),
/// used where the subject is the stream and not the by-allocation dial.
async fn paired_address_dial(
    c: &Composition,
    lease: &Lease,
    session: GuestConnKey,
) -> (GuestStream, FlowId) {
    c.paired_dial(session, lease.target(PORT), DialPurpose::Relay, 0).await
}

fn dial_of(
    observed: &GuestOwnerObservation,
    lease: &Lease,
    flow: FlowId,
) -> Option<DialObservation> {
    observed.cids[&lease.cid].dials.get(&flow).copied()
}

async fn assert_refused_not_serving(c: &Composition, alloc: &AllocationId, raw_port: u16) {
    let before = c.observe().await;
    let outcome = c.owner.dial_allocation(alloc, port(raw_port)).await.map(|_| ());
    assert_eq!(outcome, Err(GuestDialError::NotServing), "{alloc} port {raw_port}");
    assert_eq!(c.observe().await, before, "a typed refusal changes nothing");
    assert!(c.io.dials().is_empty(), "no V_h was opened");
}

// ---------------------------------------------------------------------------
// dial_allocation (C4)
// ---------------------------------------------------------------------------

/// US-OTT-1 / C4 opening: a by-allocation dial of a declared port of an
/// Active lease writes a TcpAccept request for that port and the lease's
/// live token on the lease's own CID, registered as a `Relay` dial holding
/// one quota place; `Paired` yields a stream for that allocation's address.
///
/// Boundary scenario: 1. Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_dial_of_an_allocations_declared_port_pairs_as_a_relay_dial_on_its_own_lease() {
    let (c, lease, session) = serving(900, "tunnel-a").await;
    let mut task = spawn_alloc_dial(&c, &lease.alloc, PORT);
    let flow = pending_flow(&c, &mut task, 0).await;
    let dial = c.io.dials().first().copied().expect("one dial opened V_h");
    assert_eq!(dial.cid, lease.cid);
    let observed = c.observe().await;
    assert_eq!(
        dial_of(&observed, &lease, flow),
        Some(DialObservation { purpose: DialPurpose::Relay, phase: DialPhase::AwaitingReply })
    );
    assert_eq!(observed.cids[&lease.cid].held_flows, 1, "a tunnel dial holds a quota place");
    c.guest_sends(session, ControlMessage::Paired { flow });
    c.settle().await;
    let stream = joined(task).await.expect("the dial pairs");
    assert_eq!(stream.target(), lease.target(PORT));
}

/// US-OTT-4 / C4 step 1: an allocation that holds no lease is `NotServing`
/// with no state change (a name the owner never leased, or one already
/// released).
///
/// Boundary scenario: 4. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn an_allocation_with_no_lease_is_not_serving_with_no_state_change() {
    let (c, _lease, _session) = serving(901, "tunnel-b").await;
    let ghost = AllocationId::new("tunnel-ghost").expect("valid id");
    assert_refused_not_serving(&c, &ghost, PORT).await;
}

/// US-OTT-4 / C4 step 1: a lease that is Provisioned, not yet Active, is
/// `NotServing` even with its control session open.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_lease_that_is_not_yet_active_is_not_serving() {
    let c = Composition::booted(902).await;
    let lease = c.lease("tunnel-prov", &[PORT]).await;
    let _session = c.open_session(&lease, 1024);
    assert_refused_not_serving(&c, &lease.alloc, PORT).await;
}

/// US-OTT-4 / C4 step 1: a lease whose teardown has run is `NotServing`.
///
/// Boundary scenario: 4. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_retired_lease_is_not_serving() {
    let (c, lease, _session) = serving(903, "tunnel-retired").await;
    assert!(c.pool.retire(&lease.alloc));
    c.owner.teardown(&lease.plan).await.expect("teardown");
    c.settle().await;
    assert_refused_not_serving(&c, &lease.alloc, PORT).await;
}

/// US-OTT-4 / C4 step 1: a port the allocation's lease does not declare is
/// `NotServing`, also when a sibling allocation declares it; the sibling
/// stays untouched by the refused dial and by a served one.
///
/// Boundary scenario: 3. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn an_undeclared_port_is_refused_and_a_sibling_instance_is_untouched() {
    let c = Composition::booted(904).await;
    let (a, a_session) = c.active_lease("tunnel-a1", &[PORT]).await;
    let (b, _b_session) = c.active_lease("tunnel-b1", &[PORT, OTHER_PORT]).await;
    assert_refused_not_serving(&c, &a.alloc, OTHER_PORT).await;

    let before_b = c.observe().await.cids[&b.cid].clone();
    let (stream, _flow) = paired_alloc_dial(&c, a_session, &a.alloc, PORT, 0).await;
    assert_eq!(stream.target(), a.target(PORT), "the dial reaches A's own address");
    let after = c.observe().await;
    assert_eq!(after.cids[&b.cid], before_b, "the sibling instance is untouched");
    assert!(sent_to(&c, b.cid).is_empty(), "nothing was sent to the sibling");
    assert_eq!(c.io.dials().first().map(|d| d.cid), Some(a.cid));
}

/// US-OTT-4 / boundary scenario 4 / Quint run `replaced_between_select_and_dial`:
/// a `Running` row can name an allocation whose address was leased again. With
/// one usable address, the retired allocation's address now belongs to its
/// replacement: dialling the retired name is `NotServing` with no state
/// change, never a connection to the replacement; the replacement's own name
/// reaches it.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_retired_allocations_name_never_reaches_the_instance_that_took_its_address() {
    let c = one_cid_composition(905).await;
    let old = c.lease("tunnel-old", &[PORT]).await;
    assert!(c.pool.retire(&old.alloc));
    c.owner.teardown(&old.plan).await.expect("teardown of the retired instance");
    c.pool.release(&old.alloc);

    let new = c.lease("tunnel-new", &[PORT]).await;
    assert_eq!(new.workload_addr, old.workload_addr, "the replacement took the address");
    let session = c.open_session(&new, 2048);
    c.settle().await;
    assert_eq!(
        c.owner.activate(&new.plan).await.expect("activation"),
        ForwardingActivation::Activated
    );
    c.settle().await;

    assert_refused_not_serving(&c, &old.alloc, PORT).await;
    let (stream, _flow) = paired_alloc_dial(&c, session, &new.alloc, PORT, 0).await;
    assert_eq!(stream.target(), new.target(PORT));
}

/// US-OTT-1 / C4: a lease whose control session is gone is `NoSession`, and
/// node forwarding quiesced is `Quiesced`, each with no state change and in
/// the order `dial` answers them (quiesced first).
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn quiescence_and_session_loss_are_answered_in_the_orders_dial_uses() {
    let (c, lease, session) = serving(906, "tunnel-q").await;
    let (hold, _) = c.owner.quiesce().await;
    let before = c.observe().await;
    assert_eq!(
        c.owner.dial_allocation(&lease.alloc, port(PORT)).await.map(|_| ()),
        Err(GuestDialError::Quiesced)
    );
    assert_eq!(c.observe().await, before);
    c.owner.restore(hold).await.expect("restore");
    c.io.end_connection(session, crate::guest_network::flow_io::sim::SimPeerEnd::Eof);
    let lost = c.observe().await;
    assert_eq!(
        c.owner.dial_allocation(&lease.alloc, port(PORT)).await.map(|_| ()),
        Err(GuestDialError::NoSession)
    );
    assert_eq!(c.observe().await, lost);
}

/// US-OTT-2 / C4 admission identical to `dial`: with the allocation's quota
/// held by relay dials, a by-allocation dial is `Capacity` with no state
/// change, exactly as the by-address `Relay` dial is.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_dial_over_the_allocations_quota_is_capacity_exactly_as_a_relay_dial_is() {
    let (c, lease, _session) = serving(907, "tunnel-quota").await;
    let quota = usize::try_from(GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION).expect("fits usize");
    let mut held = Vec::with_capacity(quota);
    for _ in 0..quota {
        held.push(c.spawn_dial(lease.target(PORT), DialPurpose::Relay));
    }
    c.settle().await;
    let full = c.observe().await;
    assert_eq!(full.cids[&lease.cid].held_flows, GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION);
    assert_eq!(
        c.owner.dial(lease.target(PORT), DialPurpose::Relay).await.map(|_| ()),
        Err(GuestDialError::Capacity)
    );
    assert_eq!(
        c.owner.dial_allocation(&lease.alloc, port(PORT)).await.map(|_| ()),
        Err(GuestDialError::Capacity)
    );
    assert_eq!(c.observe().await, full, "the refusal changes nothing");
    for dial in held {
        dial.abort();
    }
}

/// US-OTT-3 / boundary scenario 5: a dial future dropped before the guest
/// answers releases its quota place, its node slot and its watch (the dialing
/// client vanished mid-dial); a late `Paired` yields nothing.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_dial_dropped_before_pairing_releases_its_place() {
    let (c, lease, session) = serving(909, "tunnel-drop").await;
    let mut task = spawn_alloc_dial(&c, &lease.alloc, PORT);
    let flow = pending_flow(&c, &mut task, 0).await;
    task.abort();
    c.settle().await;
    let ended = c.observe().await;
    assert!(ended.cids[&lease.cid].dials.is_empty());
    assert_eq!(ended.cids[&lease.cid].held_flows, 0);
    assert_eq!(c.io.forwarder_inventory().live_watches, 0);
    c.guest_sends(session, ControlMessage::Paired { flow });
    assert_eq!(c.observe().await, ended, "a late Paired changes nothing");
}

// ---------------------------------------------------------------------------
// GuestStream::into_split (C4 split contract)
// ---------------------------------------------------------------------------

/// US-OTT-2 / C4 split: after the split each half carries its own direction.
/// Guest bytes reach the read half while the write half writes toward the
/// guest, and neither call waits on the other.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn split_halves_carry_their_own_directions_independently() {
    let (c, lease, session) = serving(910, "tunnel-split").await;
    let (stream, flow) = paired_address_dial(&c, &lease, session).await;
    let (mut read, mut write) = stream.into_split();
    let reader = tokio::spawn(async move {
        let mut buf = [0_u8; 8];
        let n = read.read(&mut buf).await.expect("guest bytes");
        (read, buf[..n].to_vec())
    });
    c.settle().await;
    assert!(!reader.is_finished(), "the read is parked: the guest has sent nothing");
    assert_eq!(write.write(b"ping").await.expect("the write half is not blocked by the read"), 4);
    assert_eq!(c.io.stream_observation(flow).to_guest, b"ping".to_vec());
    c.io.stream_guest_write(flow, b"pong");
    let (_read, got) = reader.await.expect("no panic");
    assert_eq!(got, b"pong");
}

/// US-OTT-2 / C4 split: `end()` is answered from the read half, `shutdown_write`
/// from the write half keeps its unsplit meaning (SHUTDOWN 0x2 to the guest,
/// the read direction still open), and a guest half-close is reported by the
/// read half after the guest's bytes.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn the_read_half_reports_the_guests_end_and_the_write_half_half_closes() {
    let (c, lease, session) = serving(911, "tunnel-ends").await;
    let (stream, flow) = paired_address_dial(&c, &lease, session).await;
    let (mut read, mut write) = stream.into_split();
    write.shutdown_write().await.expect("the host half-closes");
    assert!(c.io.sent_to_guest(flow).contains(&VsockShutdownOp::HalfClose));
    c.io.stream_guest_write(flow, b"tail");
    c.io.guest_ends_stream(flow, SimGuestStreamEnd::HalfClose);
    let mut buf = [0_u8; 8];
    let n = read.read(&mut buf).await.expect("guest bytes");
    assert_eq!(&buf[..n], b"tail");
    assert_eq!(read.read(&mut buf).await.expect("a clean end"), 0);
    assert_eq!(read.end(), Some(GuestStreamEnd::HalfClose));
}

/// US-OTT-3 / C4: an owner abort wakes a pending read on the read half with
/// `ConnectionAborted`, ends later reads and writes on both halves the same
/// way, reports `end() == Abort`, and releases the slot and quota place at
/// the abort while both halves are still alive.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn an_owner_abort_wakes_both_halves_and_releases_the_slot_at_once() {
    let (c, lease, session) = serving(912, "tunnel-abort").await;
    let (stream, _flow) = paired_address_dial(&c, &lease, session).await;
    let (mut read, mut write) = stream.into_split();
    let reader = tokio::spawn(async move {
        let mut buf = [0_u8; 8];
        let outcome = read.read(&mut buf).await;
        (read, outcome)
    });
    c.settle().await;
    assert!(!reader.is_finished(), "the read is parked");
    c.owner.teardown(&lease.plan).await.expect("teardown aborts the stream");
    c.settle().await;
    let (read, outcome) = reader.await.expect("no panic");
    assert!(matches!(outcome, Err(ref e) if e.kind() == io::ErrorKind::ConnectionAborted));
    let written = write.write(b"x").await;
    assert!(matches!(written, Err(ref e) if e.kind() == io::ErrorKind::ConnectionAborted));
    let shut = write.shutdown_write().await;
    assert!(matches!(shut, Err(ref e) if e.kind() == io::ErrorKind::ConnectionAborted));
    assert_eq!(read.end(), Some(GuestStreamEnd::Abort));
    let observed = c.observe().await;
    assert!(!observed.cids.contains_key(&lease.cid), "the lease's holds are gone at the abort");
    assert_eq!(c.io.forwarder_inventory().live_watches, 0);
}

/// US-OTT-3 / boundary scenario 5 / C4: dropping one half changes nothing on
/// the wire and releases nothing; dropping the last half closes `V_h` toward
/// the guest and releases the node slot, the quota place and the watch.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn the_slot_is_released_when_the_last_half_drops_not_the_first() {
    let (c, lease, session) = serving(913, "tunnel-drop-halves").await;
    let (stream, flow) = paired_address_dial(&c, &lease, session).await;
    let (read, write) = stream.into_split();
    drop(read);
    c.settle().await;
    let one_half = c.observe().await;
    assert_eq!(one_half.cids[&lease.cid].held_flows, 1, "the write half still holds the place");
    assert!(
        !c.io.sent_to_guest(flow).contains(&VsockShutdownOp::Close),
        "dropping one half closes nothing toward the guest"
    );
    drop(write);
    c.settle().await;
    let released = c.observe().await;
    assert!(released.cids[&lease.cid].dials.is_empty());
    assert_eq!(released.cids[&lease.cid].held_flows, 0);
    assert_eq!(c.io.forwarder_inventory().live_watches, 0);
    assert_eq!(c.io.sent_to_guest(flow).last(), Some(&VsockShutdownOp::Close));
}

/// US-OTT-3 / C4 edge: a stream that already ended may be split; the halves
/// report that end (a guest reset reads as `ConnectionReset`, writes too).
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn splitting_an_already_ended_stream_reports_that_end_on_both_halves() {
    let (c, lease, session) = serving(914, "tunnel-ended").await;
    let (stream, flow) = paired_address_dial(&c, &lease, session).await;
    c.io.guest_ends_stream(flow, SimGuestStreamEnd::Abort);
    c.settle().await;
    let (mut read, mut write) = stream.into_split();
    let mut buf = [0_u8; 8];
    let got = read.read(&mut buf).await;
    assert!(matches!(got, Err(ref e) if e.kind() == io::ErrorKind::ConnectionReset));
    assert_eq!(read.end(), Some(GuestStreamEnd::Abort));
    let put = write.write(b"x").await;
    assert!(matches!(put, Err(ref e) if e.kind() == io::ErrorKind::ConnectionReset));
}

// ---------------------------------------------------------------------------
// DD-9: the by-address dial resolves and admits in one step
// ---------------------------------------------------------------------------

/// What the racing dialers saw, by outcome.
#[derive(Default)]
struct Tally {
    spins: std::sync::atomic::AtomicU64,
    capacity: std::sync::atomic::AtomicU64,
    not_serving: std::sync::atomic::AtomicU64,
    no_session: std::sync::atomic::AtomicU64,
    /// A dial admitted against the lease (impossible with the quota full).
    admitted: std::sync::atomic::AtomicU64,
    /// Legitimate outcomes of a dial racing a teardown (`Quiesced`, `Unreachable`, ...).
    legitimate: std::sync::atomic::AtomicU64,
}

/// An OS thread that dials `target` by address in a tight loop until `stop`.
/// Every dial it makes is refused before it spawns anything (the allocation's
/// quota is full), so it never needs the test's runtime.
fn spawn_hammer(
    owner: Arc<crate::guest_network::HostSharedGuestNetworkOwner>,
    target: std::net::SocketAddrV4,
    stop: Arc<std::sync::atomic::AtomicBool>,
    tally: Arc<Tally>,
) -> std::thread::JoinHandle<()> {
    use std::sync::atomic::Ordering::Relaxed;
    std::thread::spawn(move || {
        while !stop.load(Relaxed) {
            let counter = match futures::executor::block_on(owner.dial(target, DialPurpose::Relay))
            {
                Err(GuestDialError::Capacity) => &tally.capacity,
                Err(GuestDialError::NotServing) => &tally.not_serving,
                Err(GuestDialError::NoSession) => &tally.no_session,
                Ok(_) => &tally.admitted,
                Err(_) => &tally.legitimate,
            };
            counter.fetch_add(1, Relaxed);
            tally.spins.fetch_add(1, Relaxed);
        }
    })
}

/// DD-9 / `.claude/rules/rust.md` § "Check-and-act must be atomic": the
/// existing by-address `dial` resolves the CID and checks Active and the
/// declared port under one acquisition of the owner's state lock, drops it,
/// and admits (quiescence, session, quota, node slot) under a second. A
/// retire that lands between the two acquisitions is answered by the
/// admission step's checks, so the dial reports a session or quota outcome of
/// a lease it had resolved as Active, not the `NotServing` the order of
/// decision gives a lease that is not Active.
///
/// The window has no `.await` in it, so no schedule of tasks on one thread
/// can land in it, and no existing driving port pauses the dialer inside it.
/// The strongest construction through the owner's existing ports is
/// therefore a race: OS threads dial by address in a tight loop against an
/// Active lease whose quota is full (so every dial before the retire is
/// `Capacity`, every dial after it is `NotServing`), while `teardown`, the
/// production retire, runs once. The only third outcome is a dial that
/// resolved the lease as Active and was admitted against it after the retire
/// had cleared its control session: `NoSession`. Each of ten cycles runs against a
/// fresh owner, so cost is flat per cycle (a shared owner slowed every cycle
/// as retired leases accumulated). The failure count excludes the legitimate
/// outcomes: `Capacity`, `NotServing`, `Quiesced`. With resolution and admission in one step the
/// third outcome is unreachable, so the scenario passes on the fixed owner.
///
/// Reproduction rate on the two-lock owner: 6 of 6 metal runs failed within the
/// first three cycles with 1 to 2 `NoSession` outcomes (a race, not a
/// deterministic seam).
/// Boundary scenario: 4. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_retire_between_resolution_and_admission_never_changes_the_dials_refusal() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering::Relaxed;

    const CYCLES: usize = 10;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let quota = usize::try_from(GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION).expect("fits usize");
    let mut racing_noses = 0_u64;

    for cycle in 0..CYCLES {
        // A fresh owner per cycle: nothing accumulates, so every cycle costs the same.
        let c = Composition::booted(990 + cycle as u64).await;
        let (lease, _session) = c.active_lease(&format!("race-{cycle}"), &[PORT]).await;
        for seq in 1..=u32::try_from(quota).expect("fits u32") {
            let _opened = c.open_tcp_flow(&lease, seq, remote(443), 10_000 + seq);
        }
        c.settle().await;
        assert_eq!(
            c.observe().await.cids[&lease.cid].held_flows,
            GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION
        );

        let stop = Arc::new(AtomicBool::new(false));
        let tally = Arc::new(Tally::default());
        let hammers: Vec<_> = (0..threads)
            .map(|_| {
                spawn_hammer(
                    Arc::clone(&c.owner),
                    lease.target(PORT),
                    Arc::clone(&stop),
                    Arc::clone(&tally),
                )
            })
            .collect();
        while tally.spins.load(Relaxed) < 1_000 * threads as u64 {
            std::thread::yield_now();
        }
        assert!(c.pool.retire(&lease.alloc));
        c.owner.teardown(&lease.plan).await.expect("teardown");
        stop.store(true, Relaxed);
        for hammer in hammers {
            hammer.join().expect("a dialer thread does not panic");
        }

        // Failures are only outcomes impossible on the fixed owner: a dial
        // admitted against the retired lease, or `NoSession` where
        // `NotServing` is the correct verdict. `Capacity` before the retire,
        // `NotServing` after it and the legitimate teardown outcomes
        // (`Quiesced`, `Unreachable`) are not failures.
        let (no_session, admitted) = (tally.no_session.load(Relaxed), tally.admitted.load(Relaxed));
        racing_noses += no_session + admitted;
        assert_eq!(
            no_session + admitted,
            0,
            "cycle {cycle}: a dial that resolved Active was admitted against the retired lease \
             ({no_session} NoSession, {admitted} admitted; {} Capacity before the retire, \
             {} NotServing after, {} other legitimate)",
            tally.capacity.load(Relaxed),
            tally.not_serving.load(Relaxed),
            tally.legitimate.load(Relaxed),
        );
        assert_eq!(
            c.owner.dial(lease.target(PORT), DialPurpose::Relay).await.map(|_| ()),
            Err(GuestDialError::NotServing),
            "after the retire completed the lease is not serving"
        );
        c.pool.release(&lease.alloc);
        c.settle().await;
    }
    assert_eq!(racing_noses, 0);
}
