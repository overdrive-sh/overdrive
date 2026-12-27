//! What a scenario records for Quint trace validation (ADR-0401, ADR-0422).
//!
//! Each spec-bound world derives its run in the library from the vocabulary it declared
//! (`invariants::volume_launch`, `invariants::gateway_application`).

use crate::spec::{NotValidated, SpecRun};

/// What a passing covered scenario records for Quint trace validation: the run its vocabulary
/// derived, or why the scenario is not validated (ADR-0422).
///
/// Transitional carrier: the spec-agnostic validation entry replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecTrace {
    /// `node_volume.qnt`: the derived run, or why the scenario is not validated.
    NodeVolume(Result<SpecRun, NotValidated>),
    /// `gateway_application.qnt`: the derived run, or why the scenario is not validated.
    GatewayApplication(Result<SpecRun, NotValidated>),
}
