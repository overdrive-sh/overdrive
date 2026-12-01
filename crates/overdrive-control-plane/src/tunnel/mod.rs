//! Operator TCP tunnel (feature `operator-tcp-tunnel`): the server side of
//! `overdrive tunnel`.
//!
//! Pinned contracts: `docs/feature/operator-tcp-tunnel/feature-delta.md`
//! § "Pinned interface contracts" C2, C3, C5.

pub mod select;
pub(crate) mod session;
pub mod supervisor;
mod upgraded;
pub mod wire;

use overdrive_core::guest_transport::dial::GuestDialError;
use overdrive_core::id::WorkloadId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::observation_store::AllocState;

pub use select::select_tunnel_allocation;
pub use supervisor::{SessionPermit, TunnelSupervisor};

/// The ports as plain decimal numbers in the order given, comma-separated.
fn join_ports(ports: &[ListenPort]) -> String {
    ports.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
}

/// A typed refusal of a tunnel request, before the `101` (C2). Carried by
/// `ControlPlaneError::Tunnel`; `to_response` maps each variant to its pinned
/// status and `error` string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelRefusal {
    /// The workload is not a VM Service.
    #[error("tunnels need a VM Service")]
    NotVmService,
    /// The port is not a declared TCP listener of the Service.
    #[error("port is not a declared TCP listener; declared ports: {}", join_ports(declared))]
    PortNotDeclared {
        /// The ports the Service declares.
        declared: Vec<ListenPort>,
    },
    /// No Running instance of the workload exists on this node.
    #[error(
        "no Running instance of `{workload}` on this node; states observed: {observed:?}; \
         run `overdrive workload restart {workload}`"
    )]
    NoRunningInstance {
        /// The workload the tunnel named (the next step names it).
        workload: WorkloadId,
        /// The distinct states of the workload's rows seen on this node.
        observed: Vec<AllocState>,
    },
    /// `--alloc` names a row that is not a Running instance of this workload.
    #[error(
        "the named allocation is not a Running instance of this workload; \
         run `overdrive workload describe` to list its allocations"
    )]
    AllocNotRunning,
    /// The owner answered `NotServing` or `NoSession`.
    #[error("the instance is not serving")]
    InstanceNotServing,
    /// The guest refused the connection (nothing listens).
    #[error("the guest refused the connection")]
    GuestRefused,
    /// The guest's connect timed out, or the pairing deadline passed.
    #[error("the guest did not answer in time")]
    GuestTimedOut,
    /// The VMM is gone.
    #[error("the guest is unreachable")]
    GuestUnreachable,
    /// The allocation's flow quota or the node's flow slots are exhausted.
    #[error("guest flow capacity exhausted")]
    Capacity,
    /// Node forwarding is quiesced, or serve is shutting down.
    #[error("tunnels are unavailable")]
    Unavailable,
}

/// The refusal a failed by-allocation dial answers (C2): each guest-side
/// outcome is its own refusal.
pub(crate) const fn refusal_of_dial(error: GuestDialError) -> TunnelRefusal {
    match error {
        GuestDialError::Refused { .. } => TunnelRefusal::GuestRefused,
        GuestDialError::TimedOut { .. } | GuestDialError::PairingDeadline => {
            TunnelRefusal::GuestTimedOut
        }
        GuestDialError::NotServing | GuestDialError::NoSession => TunnelRefusal::InstanceNotServing,
        GuestDialError::Quiesced => TunnelRefusal::Unavailable,
        GuestDialError::Unreachable { .. } => TunnelRefusal::GuestUnreachable,
        GuestDialError::Capacity => TunnelRefusal::Capacity,
    }
}
