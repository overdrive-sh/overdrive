#![allow(clippy::expect_used, clippy::unwrap_used)]
//! Destination of two checks that leave the DST catalogue (ADR-0393): `service-backend-keys-are-
//! disjoint` and the shrink-and-restore step of `reverse-nat-lockstep`.
//!
//! Contract (`Dataplane` trait, R-59 and ADR-0060 D4): a backend endpoint belongs to exactly one
//! Service, so an install that names an endpoint another Service owns is refused with
//! `ReverseNatConflict` and changes nothing; and removing one backend from a Service purges
//! exactly that backend's reverse-NAT key, which returns, mapped to the same VIP, when the backend
//! is restored. Owner path: `Dataplane::update_service` on `SimDataplane`. The host adapter's side
//! of the first property stays at Tier 3 (`gateway_connect_dataplane_equivalence.rs ::
//! host_and_sim_reject_an_update_whose_reverse_nat_key_belongs_to_another_service`). Oracle: the
//! stored service entries and the reverse-NAT entries, read through the adapter's own readers.
//! Evidence tier: Tier 1, default lane. These tests pass on arrival: they move an existing,
//! working property out of the DST catalogue, so they have no RED phase.
//! `CONTRACT_SHAPE`: bounded-change.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;

use overdrive_core::SpiffeId;
use overdrive_core::dataplane::ServiceFrontend;
use overdrive_core::dataplane::backend_key::{BackendKey, Proto};
use overdrive_core::id::ServiceVip;
use overdrive_core::traits::dataplane::{Backend, Dataplane, DataplaneError};
use overdrive_sim::adapters::dataplane::SimDataplane;

use overdrive_testing::overdrive_test_default;

overdrive_test_default!(host_pure);

const PORT: u16 = 8080;

fn frontend(service: u8) -> ServiceFrontend {
    let vip = ServiceVip::new(IpAddr::V4(Ipv4Addr::new(10, 96, 0, service + 1)))
        .expect("valid IPv4 ServiceVip");
    ServiceFrontend::new(vip, NonZeroU16::new(PORT).expect("non-zero"), Proto::Tcp)
        .expect("IPv4 ServiceFrontend constructs")
}

fn backends(service: u8) -> Vec<Backend> {
    (0..3_u8)
        .map(|index| Backend {
            workload_identity: SpiffeId::new(&format!(
                "spiffe://overdrive.local/workload/svc-{service}"
            ))
            .expect("valid SPIFFE ID"),
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 95, service, index + 2)), PORT),
            weight: 1,
            healthy: true,
        })
        .collect()
}

fn stored(dp: &SimDataplane, service: u8) -> Option<Vec<Backend>> {
    let f = frontend(service);
    dp.service_backends_for(f.vip_v4(), f.port().get(), f.proto())
}

fn key_of(backend: &Backend) -> BackendKey {
    let SocketAddr::V4(addr) = backend.addr else { panic!("an IPv4 backend") };
    BackendKey::new(*addr.ip(), addr.port(), Proto::Tcp)
}

/// Fault: a fifth Service asks for an endpoint the first Service owns. Oracle: the refusal is
/// `ReverseNatConflict`; every installed Service's entry and the reverse-NAT table are unchanged;
/// across the accepted installs no endpoint is held by two Services.
#[tokio::test]
async fn a_service_naming_an_endpoint_another_service_owns_is_refused_and_changes_nothing() {
    let dp = SimDataplane::new();
    let mut seen = BTreeSet::new();
    for service in 0..4_u8 {
        dp.update_service(frontend(service), backends(service)).await.expect("a disjoint install");
        for backend in stored(&dp, service).expect("an installed service reads back") {
            assert!(seen.insert(key_of(&backend)), "no endpoint is held by two services");
        }
    }
    let before: Vec<_> = (0..4).map(|s| stored(&dp, s)).collect();
    let keys_before = dp.reverse_nat_entries();

    let mut stolen = backends(4);
    stolen.push(backends(0).remove(0));
    let refusal = dp.update_service(frontend(4), stolen).await;

    assert!(
        matches!(refusal, Err(DataplaneError::ReverseNatConflict { .. })),
        "a shared endpoint must be a reverse-NAT conflict, got {refusal:?}"
    );
    assert_eq!((0..4).map(|s| stored(&dp, s)).collect::<Vec<_>>(), before, "entries unchanged");
    assert_eq!(dp.reverse_nat_entries(), keys_before, "the reverse-NAT table is unchanged");
    assert_eq!(stored(&dp, 4), None, "the refused service was not installed");
}

/// Fault: one backend is removed from a Service and later restored. Oracle: after the shrink the
/// removed backend's reverse-NAT key is absent and the others stay; after the restore the key is
/// back, mapped to the Service's VIP.
#[tokio::test]
async fn shrinking_a_service_by_one_backend_purges_exactly_its_key_and_restoring_it_brings_it_back()
{
    let dp = SimDataplane::new();
    let vip = frontend(0).vip_v4();
    let full = backends(0);
    let removed = key_of(full.last().expect("three backends"));
    let kept: Vec<BackendKey> = full[..2].iter().map(key_of).collect();
    dp.update_service(frontend(0), full.clone()).await.expect("install");

    dp.update_service(frontend(0), full[..2].to_vec()).await.expect("shrink by one");

    assert_eq!(dp.reverse_nat_lookup(removed), None, "the removed backend's key is purged");
    for key in &kept {
        assert_eq!(dp.reverse_nat_lookup(*key), Some(vip), "{key} stays mapped to the vip");
    }

    dp.update_service(frontend(0), full).await.expect("restore");

    assert_eq!(dp.reverse_nat_lookup(removed), Some(vip), "the restored key maps to the vip again");
}
