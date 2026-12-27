//! What a scenario records for Quint trace validation (ADR-0401, ADR-0422).
//!
//! The gateway world records these from effects observed at the owner and its driven ports and
//! from the owners' pinned accessors; the volume world's vocabulary lives beside it in
//! `invariants::volume_launch`.

use crate::spec::{NotValidated, SpecRun};

/// What a passing covered scenario records for Quint trace validation.
///
/// Transitional carrier: the volume variant carries the library-derived run (ADR-0422); the
/// gateway keeps its recorded steps until it is bound to its spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecTrace {
    /// `node_volume.qnt`: the derived run, or why the scenario is not validated.
    NodeVolume(Result<SpecRun, NotValidated>),
    /// `gateway_application.qnt`.
    GatewayApplication(Vec<GatewayStep>),
}

/// One gateway scenario step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayStep {
    /// Effects in observation order.
    pub effects: Vec<GatewayEffect>,
    /// `GatewayStatusReads::application_status()` read at the end of the step.
    pub status: ApplicationStatusRead,
}

/// `GatewayStatusReads::application_status()`, or the same fields of an accepted status row the
/// owner published, generation ids as the owner reports them, `draining` ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationStatusRead {
    /// The staged generation.
    pub staged: Option<u64>,
    /// The current generation.
    pub current: Option<u64>,
    /// Draining generations, ascending.
    pub draining: Vec<u64>,
}

/// Effects observed at the gateway owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayEffect {
    /// A Route was declared.
    RouteDeclared,
    /// A Route was withdrawn.
    RouteWithdrawn,
    /// An accepted `GatewayApplicationStatusRowV1` the owner published, seen through
    /// `ObservationStore::subscribe_all_events()`.
    StatusPublished(ApplicationStatusRead),
    /// A connection opened.
    ConnectionOpened,
    /// A connection closed.
    ConnectionClosed {
        /// The generation the connection was retained on.
        generation: u64,
    },
    /// The gateway restarted.
    GatewayRestarted,
}
