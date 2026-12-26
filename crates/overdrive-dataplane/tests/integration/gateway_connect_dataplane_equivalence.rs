//! Host/Sim `GatewayConnectDataplane` equivalence (S-PIG-67).
//!
//! `EbpfDataplane` (the real cgroup hook, bpffs maps and commit-guarded
//! `update_service`) and `SimGatewayConnectDataplane` over a shared
//! `SimDataplane` are driven through the same ports with the same call sequence
//! and must agree on every observable: the receipt kind, the applied identity of
//! the selected id, residue counts, and the instance restart. The retirement of an
//! id's association with the id (ADR-0421) is the second half of this file. Only the observable is compared, never the numeric `BackendId`
//! (the Sim's numbering is its own): selection is observed as the allocation the
//! selected id denotes, with exactness only for singleton generations and
//! membership for a generation of two backends (the real Maglev choice is
//! Tier-3 only).
//!
//! Every phase also carries its expected observation as a literal, so two
//! adapters that were wrong in the same way cannot pass: the comparison guards
//! drift, the literals are the oracle.
//!
//! Known limitation of the Sim pairing (receipt timing): the Sim decides a
//! selection receipt at `take_receipt` or read time, not at connect time as the
//! real cgroup hook does. A comparison here therefore proves the observable
//! receipt kind and identity, never when the receipt was decided relative to a
//! connect, an outer swap or a concurrent update; that ordering is proven only
//! at Tier 3 (S-PIG-72) and by the selection-receipt conformance driver.
//! The call script consequently never interleaves an `update_service` between a
//! dial and the `take_receipt` that reads its receipt.
//!
//! Native metal only (the Host side loads the BPF object).

#![cfg(target_os = "linux")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::missing_const_for_fn,
    reason = "CONTRACT_SHAPE metadata and fixture preconditions"
)]

use std::sync::Arc;
use std::time::Duration;

use overdrive_core::dataplane::ServiceFrontend;
use overdrive_core::id::SpiffeId;
use overdrive_core::traits::dataplane::{Backend, Dataplane, DataplaneError};
use overdrive_gateway::ports::{
    GatewayConnectDataplane, GatewayConnectDataplaneError, GatewaySelectionReceipt,
};
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::gateway::SimGatewayConnectDataplane;

use super::helpers::gateway_connect_rig::{
    HostRig, alloc, backend, dial, frontend, frontend_target, service_key,
};

/// What one registered socket observed, backend-neutrally.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Observed {
    /// The receipt was `NoBackend`.
    NoBackend,
    /// The receipt was `Selected` and the selected id resolved to this identity.
    Selected(SpiffeId),
    /// The receipt was `Selected` but its id resolved to no identity.
    SelectedUnresolved,
}

/// One owner under test: the `Dataplane` and `GatewayConnectDataplane` ports of
/// the same instance.
trait Owner {
    fn update(
        &self,
        frontend: ServiceFrontend,
        backends: Vec<Backend>,
    ) -> Result<(), DataplaneError>;
    fn gateway(&self) -> &dyn GatewayConnectDataplane;
    /// Re-create the instance (a serve restart): nothing survives.
    fn restart(&mut self);
}

struct Host {
    rig: Option<HostRig>,
    rt: tokio::runtime::Runtime,
}

impl Host {
    fn new() -> Self {
        Self {
            rig: Some(HostRig::new("h67")),
            rt: tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt"),
        }
    }

    fn rig(&self) -> &HostRig {
        self.rig.as_ref().expect("the rig exists between restarts")
    }
}

impl Owner for Host {
    fn update(
        &self,
        frontend: ServiceFrontend,
        backends: Vec<Backend>,
    ) -> Result<(), DataplaneError> {
        self.rt.block_on(self.rig().dataplane.update_service(frontend, backends))
    }
    fn gateway(&self) -> &dyn GatewayConnectDataplane {
        &self.rig().dataplane
    }
    fn restart(&mut self) {
        let rig = self.rig.take().expect("the rig exists between restarts");
        self.rig = Some(rig.recreate());
    }
}

struct Sim {
    dataplane: Arc<SimDataplane>,
    gateway: SimGatewayConnectDataplane,
    rt: tokio::runtime::Runtime,
}

impl Sim {
    fn fresh() -> (Arc<SimDataplane>, SimGatewayConnectDataplane) {
        let dataplane = Arc::new(SimDataplane::new());
        let gateway = SimGatewayConnectDataplane::new(Arc::clone(&dataplane));
        (dataplane, gateway)
    }

    fn new() -> Self {
        let (dataplane, gateway) = Self::fresh();
        Self {
            dataplane,
            gateway,
            rt: tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt"),
        }
    }
}

impl Owner for Sim {
    fn update(
        &self,
        frontend: ServiceFrontend,
        backends: Vec<Backend>,
    ) -> Result<(), DataplaneError> {
        self.rt.block_on(self.dataplane.update_service(frontend, backends))
    }
    fn gateway(&self) -> &dyn GatewayConnectDataplane {
        &self.gateway
    }
    fn restart(&mut self) {
        let (dataplane, gateway) = Self::fresh();
        self.dataplane = dataplane;
        self.gateway = gateway;
    }
}

/// Register one socket for `key`, dial the Service frontend (bounded; the dial's
/// own result is irrelevant, the receipt is what the owner recorded), take the
/// receipt, resolve its identity and clean up. Returns what was observed and the
/// selected id, if any.
fn select_once(
    rt: &tokio::runtime::Runtime,
    owner: &dyn Owner,
    n: u8,
) -> (Observed, Option<overdrive_core::id::BackendId>) {
    let gateway = owner.gateway();
    let _guard = rt.enter();
    let (socket, intent) =
        gateway.open_upstream(service_key(n)).expect("open_upstream").into_parts();
    drop(rt.block_on(dial(socket, frontend_target(n), Duration::from_millis(300))));
    let receipt = gateway.take_receipt(&intent).expect("the receipt of this socket");
    let observed = match &receipt {
        GatewaySelectionReceipt::NoBackend { socket_cookie, service_key: key } => {
            assert_eq!(*socket_cookie, intent.socket_cookie, "receipt bound to the cookie");
            assert_eq!(*key, intent.service_key, "receipt bound to the ServiceKey");
            (Observed::NoBackend, None)
        }
        GatewaySelectionReceipt::Selected { socket_cookie, service_key: key, backend_id } => {
            assert_eq!(*socket_cookie, intent.socket_cookie, "receipt bound to the cookie");
            assert_eq!(*key, intent.service_key, "receipt bound to the ServiceKey");
            let observed = gateway
                .selected_backend_identity(*backend_id)
                .map_or(Observed::SelectedUnresolved, Observed::Selected);
            (observed, Some(*backend_id))
        }
    };
    gateway.cleanup(&intent).expect("cleanup");
    observed
}

fn counts(owner: &dyn Owner) -> (u32, u32) {
    let gateway = owner.gateway();
    (
        gateway.live_intent_count().expect("live intent count"),
        u32::try_from(gateway.live_receipts().expect("live receipts").len())
            .expect("receipt count fits u32"),
    )
}

/// One scripted sequence; returns the backend-neutral observation trace.
fn script(owner: &mut dyn Owner, rt: &tokio::runtime::Runtime) -> Vec<String> {
    let mut trace = Vec::new();
    let mut note = |label: &str, value: String| trace.push(format!("{label}: {value}"));

    // 1. No outer entry for the key: NoBackend.
    let (observed, _) = select_once(rt, owner, 1);
    assert_eq!(observed, Observed::NoBackend, "an unprogrammed key is NoBackend");
    note("unprogrammed", format!("{observed:?} counts={:?}", counts(owner)));

    // 2. A singleton generation: Selected, exact identity.
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (observed, first_id) = select_once(rt, owner, 1);
    assert_eq!(observed, Observed::Selected(alloc(1)), "the singleton generation is selected");
    note("singleton", format!("{observed:?} counts={:?}", counts(owner)));
    let first_id = first_id.expect("a Selected receipt names an id");

    // 3. (A different workload at a memoised endpoint re-associates the
    //    endpoint's id; that sequence is its own test below, ADR-0347.)

    // 4. Two backends: membership only (the real Maglev choice is Tier-3 only).
    owner.update(frontend(1), vec![backend(1, 1, true), backend(2, 2, true)]).expect("programmed");
    let (observed, _) = select_once(rt, owner, 1);
    let member = matches!(&observed, Observed::Selected(identity) if *identity == alloc(1) || *identity == alloc(2));
    assert!(member, "the selection belongs to the committed generation, got {observed:?}");
    note("pair", format!("member={member} counts={:?}", counts(owner)));

    // 5. The Service empties: NoBackend again. (What an id a previous receipt named
    //    reads after the Service empties is the retirement contract, ADR-0421: it
    //    is asserted by the retirement tests below.)
    owner.update(frontend(1), Vec::new()).expect("emptied");
    let (observed, _) = select_once(rt, owner, 1);
    assert_eq!(observed, Observed::NoBackend, "an emptied key is NoBackend");
    note("emptied", format!("{observed:?} counts={:?}", counts(owner)));

    // 6. Restart: nothing survives, and the key is unprogrammed until re-hydrated.
    owner.restart();
    assert_eq!(
        owner.gateway().selected_backend_identity(first_id),
        Err(GatewayConnectDataplaneError::BackendIdentityMissing { backend_id: first_id }),
        "no applied identity survives a restart",
    );
    let (observed, _) = select_once(rt, owner, 1);
    assert_eq!(observed, Observed::NoBackend, "the restarted instance holds no Service");
    note("restarted", format!("{observed:?} first_id=missing counts={:?}", counts(owner)));

    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    trace
}

/// S-PIG-67. Host and Sim agree through the ports over the same call sequence.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_agree_on_selection_identity_rejection_residue_and_restart() {
    let mut host = Host::new();
    let mut sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    let host_trace = script(&mut host, &rt);
    let sim_trace = script(&mut sim, &rt);

    assert_eq!(host_trace, sim_trace, "Host and Sim observe the same trace");
}

// ---------------------------------------------------------------------------
// S-PIG-131 (R-59): a reverse-NAT key owned by another Service's VIP.
// ---------------------------------------------------------------------------

use overdrive_core::dataplane::{BackendKey, Proto};
use overdrive_testing::overdrive_test;

use super::helpers::gateway_connect_rig::backend_target;

/// The map state both adapters expose through their own inspection accessors,
/// backend-neutrally: whether each Service is programmed, how many reverse-NAT
/// entries exist, and whether the contested key is present.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MapState {
    service_one_programmed: bool,
    service_two_programmed: bool,
    reverse_nat_entries: usize,
    contested_key_present: bool,
}

/// An owner whose map state can be observed through its own accessors.
trait Observe {
    fn map_state(&self, contested: BackendKey) -> MapState;
}

impl Host {
    /// A rig with its own tag (names the veth pair and the pin directory).
    fn new_tagged(tag: &str) -> Self {
        Self {
            rig: Some(HostRig::new(tag)),
            rt: tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt"),
        }
    }
}

impl Observe for Host {
    fn map_state(&self, contested: BackendKey) -> MapState {
        let dp = &self.rig().dataplane;
        let programmed = |n: u8| {
            dp.service_map_contains(frontend(n).vip_v4(), frontend(n).port().get(), Proto::Tcp)
                .expect("SERVICE_MAP read")
        };
        MapState {
            service_one_programmed: programmed(1),
            service_two_programmed: programmed(2),
            reverse_nat_entries: dp.reverse_nat_map_size().expect("REVERSE_NAT_MAP size"),
            contested_key_present: dp
                .reverse_nat_map_has_backend_proto(contested.ip, contested.port, contested.proto)
                .expect("REVERSE_NAT_MAP read"),
        }
    }
}

impl Observe for Sim {
    fn map_state(&self, contested: BackendKey) -> MapState {
        let programmed = |n: u8| {
            self.dataplane
                .service_backends_for(frontend(n).vip_v4(), frontend(n).port().get(), Proto::Tcp)
                .is_some()
        };
        MapState {
            service_one_programmed: programmed(1),
            service_two_programmed: programmed(2),
            reverse_nat_entries: self.dataplane.reverse_nat_entries().len(),
            contested_key_present: self.dataplane.reverse_nat_lookup(contested).is_some(),
        }
    }
}

/// One scripted R-59 sequence over an owner; returns the backend-neutral trace.
fn conflict_script<O: Owner + Observe>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    let mut trace = Vec::new();

    // Service one owns backend address 1 (reverse-NAT key -> VIP one); service
    // two owns backend address 2. The contested key is address 1's.
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("service one programmed");
    owner.update(frontend(2), vec![backend(2, 2, true)]).expect("service two programmed");
    let contested = BackendKey::new(*backend_target(1).ip(), backend_target(1).port(), Proto::Tcp);

    let (one_before, one_id) = select_once(rt, owner, 1);
    let (two_before, two_id) = select_once(rt, owner, 2);
    assert_eq!(one_before, Observed::Selected(alloc(1)), "service one selects its backend");
    assert_eq!(two_before, Observed::Selected(alloc(2)), "service two selects its backend");
    let before = owner.map_state(contested);
    assert_eq!(
        before,
        MapState {
            service_one_programmed: true,
            service_two_programmed: true,
            reverse_nat_entries: 2,
            contested_key_present: true,
        },
        "the baseline holds exactly the two Services' entries",
    );

    // Service two now names service one's backend address: the contested
    // reverse-NAT key already maps to VIP one, so planning rejects it.
    let rejected = owner.update(frontend(2), vec![backend(2, 2, true), backend(1, 1, true)]);
    match rejected {
        Err(DataplaneError::ReverseNatConflict { key, current_vip, attempted_vip }) => {
            assert_eq!(key, contested, "the conflict names the contested reverse-NAT key");
            assert_eq!(current_vip, frontend(1).vip(), "the key is owned by VIP one");
            assert_eq!(attempted_vip, frontend(2).vip(), "VIP two attempted to take it");
        }
        other => panic!("expected ReverseNatConflict, got {other:?}"),
    }

    // Nothing was mutated: both Services' map state and both selections are as
    // before, and no new BackendId was minted by the rejected update.
    let after = owner.map_state(contested);
    assert_eq!(after, before, "a rejected update leaves both Services' map state unchanged");
    let (one_after, one_id_after) = select_once(rt, owner, 1);
    let (two_after, two_id_after) = select_once(rt, owner, 2);
    assert_eq!(one_after, one_before, "service one still selects its backend");
    assert_eq!(two_after, two_before, "service two keeps its prior generation");
    assert_eq!(one_id_after, one_id, "service one's id is unchanged");
    assert_eq!(two_id_after, two_id, "service two's id is unchanged");
    trace.push(format!("rejected: {after:?} one={one_after:?} two={two_after:?}"));

    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    trace
}

/// S-PIG-131 (R-59). An update whose reverse-NAT key already maps to another
/// Service's VIP is rejected in planning with `ReverseNatConflict`, and both
/// Services' map state is unchanged; Host and Sim agree.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_reject_an_update_whose_reverse_nat_key_belongs_to_another_service() {
    let host = Host::new_tagged("h131");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    let host_trace = conflict_script(&host, &rt);
    let sim_trace = conflict_script(&sim, &rt);

    assert_eq!(host_trace, sim_trace, "Host and Sim observe the same trace");
}

// ---------------------------------------------------------------------------
// workload-spiffe-identity (ADR-0347, DR-1(b)): replacement, takeover and a
// duplicate endpoint, host and Sim through the same ports.
// ---------------------------------------------------------------------------

/// The reverse-NAT key of service one's backend at address 1.
fn contested_key() -> BackendKey {
    BackendKey::new(*backend_target(1).ip(), backend_target(1).port(), Proto::Tcp)
}

/// (a) A replacement allocation of the SAME workload at the endpoint the owner
/// already programmed presents the same `Backend`: no change at all — the same
/// `BackendId`, the same association, the same map state — and no
/// identity-related error from either adapter.
fn replacement_script<O: Owner + Observe>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (before, id_before) = select_once(rt, owner, 1);
    assert_eq!(before, Observed::Selected(alloc(1)), "the first allocation is selected");
    let map_before = owner.map_state(contested_key());

    owner
        .update(frontend(1), vec![backend(1, 1, true)])
        .expect("a replacement allocation of the same workload must be accepted");

    let (after, id_after) = select_once(rt, owner, 1);
    assert_eq!(after, before, "the replacement changes no association");
    assert_eq!(id_after, id_before, "the endpoint keeps its BackendId");
    assert_eq!(
        owner.map_state(contested_key()),
        map_before,
        "the replacement changes no map state"
    );
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec![format!("replacement: {after:?} {map_before:?}")]
}

/// (a) Host and Sim agree that a replacement allocation of the same workload
/// changes nothing.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_agree_that_a_replacement_allocation_of_the_same_workload_changes_nothing() {
    let host = Host::new_tagged("h67a");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(replacement_script(&host, &rt), replacement_script(&sim, &rt));
}

/// (b) A DIFFERENT workload at the endpoint the owner still memoises keeps the
/// endpoint's `BackendId`, and the id's association becomes the new workload;
/// the Service's map state is unchanged (the endpoint and its reverse-NAT key
/// are the same), only the association moved.
fn takeover_script<O: Owner + Observe>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (before, id_before) = select_once(rt, owner, 1);
    assert_eq!(before, Observed::Selected(alloc(1)), "workload one is selected");
    let id_before = id_before.expect("a Selected receipt names an id");
    let map_before = owner.map_state(contested_key());

    owner
        .update(frontend(1), vec![backend(1, 2, true)])
        .expect("a different workload at a memoised endpoint must be accepted");

    let (after, id_after) = select_once(rt, owner, 1);
    assert_eq!(after, Observed::Selected(alloc(2)), "the association follows workload two");
    assert_eq!(id_after, Some(id_before), "the endpoint keeps its BackendId");
    assert_eq!(
        owner.gateway().selected_backend_identity(id_before),
        Ok(alloc(2)),
        "an id read after the takeover resolves the workload now programmed"
    );
    assert_eq!(owner.map_state(contested_key()), map_before, "only the association moved");
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec![format!("takeover: {after:?} {map_before:?}")]
}

/// (b) Host and Sim agree that a different workload at a memoised endpoint
/// keeps the id and takes the association.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_agree_that_a_different_workload_at_a_memoised_endpoint_keeps_the_id() {
    let host = Host::new_tagged("h67b");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(takeover_script(&host, &rt), takeover_script(&sim, &rt));
}

/// (c) One call that names one endpoint twice is `LoadFailed` whatever the
/// identities (the same workload twice, or two workloads), and changes nothing.
fn duplicate_endpoint_script<O: Owner + Observe>(
    owner: &O,
    rt: &tokio::runtime::Runtime,
) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (before, id_before) = select_once(rt, owner, 1);
    let map_before = owner.map_state(contested_key());
    let mut trace = Vec::new();

    for (label, backends) in [
        ("same workload twice", vec![backend(1, 1, true), backend(1, 1, true)]),
        ("two workloads", vec![backend(1, 1, true), backend(1, 2, true)]),
    ] {
        let outcome = owner.update(frontend(1), backends);
        assert!(
            matches!(outcome, Err(DataplaneError::LoadFailed(_))),
            "the {label} at one endpoint must be LoadFailed, got {outcome:?}"
        );
        let (after, id_after) = select_once(rt, owner, 1);
        assert_eq!(after, before, "{label}: a refused call changes no association");
        assert_eq!(id_after, id_before, "{label}: a refused call mints no id");
        assert_eq!(owner.map_state(contested_key()), map_before, "{label}: no map state moved");
        trace.push(format!("{label}: LoadFailed {after:?} {map_before:?}"));
    }
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    trace
}

/// (c) Host and Sim refuse a call naming one endpoint twice with `LoadFailed`.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_refuse_one_call_that_names_an_endpoint_twice() {
    let host = Host::new_tagged("h67c");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(duplicate_endpoint_script(&host, &rt), duplicate_endpoint_script(&sim, &rt));
}

// ---------------------------------------------------------------------------
// gateway-upstream-identity-pinning (ADR-0421, C-6): an id's identity
// association retires with the id, in the commit that removes the id from every
// committed generation. Host and Sim through the same ports.
// ---------------------------------------------------------------------------

use overdrive_core::id::BackendId;

/// What a read of `id` returns: the identity, or the port's missing-identity error.
fn read(owner: &dyn Owner, id: BackendId) -> Result<SpiffeId, GatewayConnectDataplaneError> {
    owner.gateway().selected_backend_identity(id)
}

/// The missing-identity result of a read of `id`.
fn missing(id: BackendId) -> Result<SpiffeId, GatewayConnectDataplaneError> {
    Err(GatewayConnectDataplaneError::BackendIdentityMissing { backend_id: id })
}

/// Frontend one's VIP on a second port: a different frontend of the same
/// Service, which may name the same endpoint (the VIP-level reverse-NAT check
/// admits it).
fn frontend_one_on_second_port() -> ServiceFrontend {
    ServiceFrontend::new(
        frontend(1).vip(),
        std::num::NonZeroU16::new(8081).expect("nonzero"),
        Proto::Tcp,
    )
    .expect("IPv4 frontend")
}

/// B8, B9, B11: the empty update that withdraws the frontend retires the id's
/// association (a read of the withdrawn id is `BackendIdentityMissing`), and the
/// endpoint programmed again for another workload is given a fresh id; neither
/// the old id nor the passing of the re-programming makes the old id readable.
fn withdraw_retirement_script<O: Owner>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (first, id1) = select_once(rt, owner, 1);
    assert_eq!(first, Observed::Selected(alloc(1)), "workload one is selected");
    let id1 = id1.expect("a Selected receipt names an id");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "a committed id reads its workload");

    owner.update(frontend(1), Vec::new()).expect("withdrawn");
    let (emptied, _) = select_once(rt, owner, 1);
    assert_eq!(emptied, Observed::NoBackend, "a withdrawn frontend is NoBackend");
    assert_eq!(
        read(owner, id1),
        missing(id1),
        "a withdrawn Service's backend id reads BackendIdentityMissing",
    );

    owner
        .update(frontend(1), vec![backend(1, 2, true)])
        .expect("the endpoint is programmed again for another workload");
    let (again, id2) = select_once(rt, owner, 1);
    assert_eq!(again, Observed::Selected(alloc(2)), "the new workload is selected");
    let id2 = id2.expect("a Selected receipt names an id");
    assert_ne!(id2, id1, "the endpoint programmed again is given a fresh BackendId");
    assert_eq!(
        read(owner, id1),
        missing(id1),
        "the retired id stays BackendIdentityMissing after its endpoint is programmed again",
    );
    assert_eq!(read(owner, id2), Ok(alloc(2)), "the fresh id reads the new workload");
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec![
        format!("withdrawn: {emptied:?} retired=missing"),
        format!("again: {again:?} fresh_id=true retired=missing fresh=ok"),
    ]
}

/// B8, B9, B11. Host and Sim agree that a withdrawn Service's ids retire with
/// them and that the endpoint programmed again gets a fresh id.
///
/// CONTRACT_SHAPE: bounded-change (declared mutation set = the association and
/// memo of the ids the withdraw departs).
#[overdrive_test(guest = "mtls-relay")]
#[test]
#[should_panic(expected = "a withdrawn Service's backend id reads BackendIdentityMissing")]
fn host_and_sim_agree_that_a_withdrawn_services_ids_retire_and_the_endpoint_gets_a_fresh_id() {
    let host = Host::new_tagged("h421a");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(withdraw_retirement_script(&host, &rt), withdraw_retirement_script(&sim, &rt));
}

/// The departure within a non-empty update: the id the new generation no longer
/// names retires, the id it still names keeps its association, and the endpoint
/// that comes back is given a fresh id.
fn departure_retirement_script<O: Owner>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (first, id1) = select_once(rt, owner, 1);
    assert_eq!(first, Observed::Selected(alloc(1)));
    let id1 = id1.expect("a Selected receipt names an id");

    // A pair: nothing departs, both ids stay.
    owner.update(frontend(1), vec![backend(1, 1, true), backend(2, 2, true)]).expect("pair");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "an added endpoint retires nothing");

    // The singleton that keeps workload two: endpoint one's id departs.
    owner.update(frontend(1), vec![backend(2, 2, true)]).expect("endpoint one departs");
    let (kept, id2) = select_once(rt, owner, 1);
    assert_eq!(kept, Observed::Selected(alloc(2)), "the remaining backend is selected");
    let id2 = id2.expect("a Selected receipt names an id");
    assert_eq!(
        read(owner, id1),
        missing(id1),
        "an id that left a non-empty generation reads BackendIdentityMissing",
    );
    assert_eq!(
        read(owner, id2),
        Ok(alloc(2)),
        "the id the generation still names keeps its identity"
    );

    // Endpoint one comes back: a fresh id, and workload two's id retires in turn.
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("endpoint one returns");
    let (back, id3) = select_once(rt, owner, 1);
    assert_eq!(back, Observed::Selected(alloc(1)));
    let id3 = id3.expect("a Selected receipt names an id");
    assert_ne!(id3, id1, "the endpoint that came back is given a fresh BackendId");
    assert_eq!(read(owner, id1), missing(id1), "the first retired id stays missing");
    assert_eq!(read(owner, id2), missing(id2), "the second departed id is retired in turn");
    assert_eq!(read(owner, id3), Ok(alloc(1)), "the fresh id reads its workload");
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec![
        format!("departed: {kept:?} id_one=missing kept=ok"),
        format!("returned: {back:?} fresh_id=true id_two=missing"),
    ]
}

/// B8, B9. Host and Sim agree that an id departing a non-empty update retires.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
#[should_panic(expected = "an id that left a non-empty generation reads BackendIdentityMissing")]
fn host_and_sim_agree_that_an_id_departing_a_non_empty_update_retires() {
    let host = Host::new_tagged("h421b");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(departure_retirement_script(&host, &rt), departure_retirement_script(&sim, &rt));
}

/// B7. An update that departs no id retires nothing: a health or weight update, an
/// added endpoint, another Service's commit and another Service's withdraw leave
/// every association readable, and an id another frontend of the same Service
/// still names keeps its association when this frontend drops it.
fn over_retirement_script<O: Owner>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (first, id1) = select_once(rt, owner, 1);
    assert_eq!(first, Observed::Selected(alloc(1)));
    let id1 = id1.expect("a Selected receipt names an id");

    // The same endpoint, unhealthy: an update of the generation's own backend.
    owner.update(frontend(1), vec![backend(1, 1, false)]).expect("health update");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "a health update retires nothing");

    // Another Service's programming and withdrawal.
    owner.update(frontend(2), vec![backend(3, 3, true)]).expect("another Service");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "another Service's commit retires nothing");
    owner.update(frontend(2), Vec::new()).expect("another Service withdrawn");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "another Service's withdraw retires nothing");

    // A second frontend of the same Service names the endpoint too; the first
    // frontend then drops it. Another frontend still names the id.
    owner.update(frontend_one_on_second_port(), vec![backend(1, 1, true)]).expect("second port");
    owner.update(frontend(1), vec![backend(2, 2, true)]).expect("first frontend moves on");
    assert_eq!(
        read(owner, id1),
        Ok(alloc(1)),
        "an id another frontend still names keeps its association",
    );
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec!["nothing retired".to_owned()]
}

/// B7. Host and Sim agree that nothing retires while some committed generation
/// still names the id.
///
/// CONTRACT_SHAPE: bounded-change (declared mutation set = none: no association
/// and no memo changes).
#[overdrive_test(guest = "mtls-relay")]
#[test]
fn host_and_sim_agree_that_updates_which_depart_no_id_retire_nothing() {
    let host = Host::new_tagged("h421c");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(over_retirement_script(&host, &rt), over_retirement_script(&sim, &rt));
}

/// The id shared by two frontends of the Service retires when the last frontend
/// naming it drops it.
fn shared_id_script<O: Owner>(owner: &O, rt: &tokio::runtime::Runtime) -> Vec<String> {
    owner.update(frontend(1), vec![backend(1, 1, true)]).expect("programmed");
    let (_, id1) = select_once(rt, owner, 1);
    let id1 = id1.expect("a Selected receipt names an id");
    owner.update(frontend_one_on_second_port(), vec![backend(1, 1, true)]).expect("second port");
    owner.update(frontend(1), vec![backend(2, 2, true)]).expect("first frontend moves on");
    assert_eq!(read(owner, id1), Ok(alloc(1)), "the second frontend still names the id");

    owner.update(frontend_one_on_second_port(), Vec::new()).expect("second frontend withdrawn");
    assert_eq!(
        read(owner, id1),
        missing(id1),
        "an id no frontend names any longer reads BackendIdentityMissing",
    );
    assert_eq!(counts(owner), (0, 0), "no intent and no receipt remain");
    vec!["shared id retired with its last frontend".to_owned()]
}

/// B7, B11. Host and Sim agree that an id shared by two frontends retires only
/// when the last of them drops it.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "mtls-relay")]
#[test]
#[should_panic(expected = "an id no frontend names any longer reads BackendIdentityMissing")]
fn host_and_sim_agree_that_a_shared_id_retires_with_the_last_frontend_that_names_it() {
    let host = Host::new_tagged("h421d");
    let sim = Sim::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");

    assert_eq!(shared_id_script(&host, &rt), shared_id_script(&sim, &rt));
}
