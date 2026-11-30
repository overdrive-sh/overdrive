//! Operator TCP tunnel — the refusal table (feature-delta C2).
//!
//! Stories: US-OTT-1 (three refusal causes are three distinguishable
//! messages), US-OTT-4 (undeclared port, non-VM workload, not-Running pin
//! each have their own refusal). KPI K5. Tier 1, default lane.
//!
//! The mapping exists in the scaffold, so these scenarios hold today; they
//! pin the status and `error` string of every `TunnelRefusal` variant through
//! `ControlPlaneError::to_response`, and the distinctness of the messages.
//! Message wording beyond what C2 pins (cause named, declared ports named,
//! observed states named) is not asserted.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::BTreeSet;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::error::{ControlPlaneError, to_response};
use overdrive_control_plane::tunnel::TunnelRefusal;
use overdrive_core::id::WorkloadId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::observation_store::AllocState;

use overdrive_testing::placement;

placement!(host_pure);

fn port(raw: u16) -> ListenPort {
    ListenPort::new(raw).expect("non-zero port")
}

fn every_refusal() -> Vec<(TunnelRefusal, StatusCode, &'static str)> {
    vec![
        (TunnelRefusal::NotVmService, StatusCode::CONFLICT, "tunnel_not_vm_service"),
        (
            TunnelRefusal::PortNotDeclared { declared: vec![port(22), port(8080)] },
            StatusCode::CONFLICT,
            "tunnel_port_not_declared",
        ),
        (
            TunnelRefusal::NoRunningInstance {
                workload: WorkloadId::new("herdr-box").expect("workload id"),
                observed: vec![AllocState::Terminated, AllocState::Failed],
            },
            StatusCode::CONFLICT,
            "tunnel_no_running_instance",
        ),
        (TunnelRefusal::AllocNotRunning, StatusCode::CONFLICT, "tunnel_alloc_not_running"),
        (TunnelRefusal::InstanceNotServing, StatusCode::CONFLICT, "tunnel_instance_not_serving"),
        (TunnelRefusal::GuestRefused, StatusCode::BAD_GATEWAY, "tunnel_guest_refused"),
        (TunnelRefusal::GuestTimedOut, StatusCode::GATEWAY_TIMEOUT, "tunnel_guest_timeout"),
        (TunnelRefusal::GuestUnreachable, StatusCode::BAD_GATEWAY, "tunnel_guest_unreachable"),
        (TunnelRefusal::Capacity, StatusCode::SERVICE_UNAVAILABLE, "tunnel_capacity"),
        (TunnelRefusal::Unavailable, StatusCode::SERVICE_UNAVAILABLE, "tunnel_unavailable"),
    ]
}

/// US-OTT-1 / US-OTT-4: each refusal answers its pinned status and `error`
/// string, with no `field` (the field is only for request validation).
///
/// Contract shape: pure-function. Tier 1.
#[test]
fn every_tunnel_refusal_maps_to_its_pinned_status_and_error_string() {
    for (refusal, status, error) in every_refusal() {
        let (got_status, body) = to_response(ControlPlaneError::Tunnel(refusal.clone()));
        assert_eq!(got_status, status, "{refusal:?}");
        assert_eq!(body.error, error, "{refusal:?}");
        assert!(body.field.is_none(), "{refusal:?}");
        assert!(!body.message.is_empty(), "{refusal:?} carries a message");
    }
}

/// US-OTT-1 (K5): the `error` strings and the messages are pairwise distinct,
/// so no two causes are reported alike (unknown service, no running
/// instance, guest refused are three different lines).
///
/// Contract shape: pure-function. Tier 1.
#[test]
fn every_refusal_has_a_distinct_error_kind_and_message() {
    let bodies: Vec<ErrorBody> = every_refusal()
        .into_iter()
        .map(|(r, _, _)| to_response(ControlPlaneError::Tunnel(r)).1)
        .collect();
    let kinds: BTreeSet<&str> = bodies.iter().map(|b| b.error.as_str()).collect();
    let messages: BTreeSet<&str> = bodies.iter().map(|b| b.message.as_str()).collect();
    assert_eq!(kinds.len(), bodies.len());
    assert_eq!(messages.len(), bodies.len());
}

/// US-OTT-4: an undeclared port is refused naming the ports the Service does
/// declare, so the operator can pick one.
///
/// Contract shape: pure-function. Tier 1.
#[test]
fn a_port_refusal_names_every_declared_port() {
    let (_, body) = to_response(ControlPlaneError::Tunnel(TunnelRefusal::PortNotDeclared {
        declared: vec![port(22), port(8080)],
    }));
    assert!(body.message.contains("22"), "{}", body.message);
    assert!(body.message.contains("8080"), "{}", body.message);
}

/// US-OTT-1: a no-running-instance refusal names the states seen, so a
/// stopped Service reads differently from a failing one.
///
/// Contract shape: pure-function. Tier 1.
#[test]
fn a_no_running_instance_refusal_names_the_observed_states() {
    let (_, body) = to_response(ControlPlaneError::Tunnel(TunnelRefusal::NoRunningInstance {
        workload: WorkloadId::new("herdr-box").expect("workload id"),
        observed: vec![AllocState::Terminated, AllocState::Failed],
    }));
    let message = body.message.to_lowercase();
    assert!(message.contains("terminated"), "{message}");
    assert!(message.contains("failed"), "{message}");
    assert!(
        message.contains("overdrive workload restart herdr-box"),
        "the next step names the verb and the refused workload: {message}"
    );
}

/// US-OTT-1 edge: the HTTP response built from the error carries the same
/// status (the path every handler refusal takes).
///
/// Contract shape: pure-function. Tier 1.
#[test]
fn the_http_response_of_a_refusal_carries_the_mapped_status() {
    for (refusal, status, _) in every_refusal() {
        let response = ControlPlaneError::from(refusal.clone()).into_response();
        assert_eq!(response.status(), status, "{refusal:?}");
    }
}
