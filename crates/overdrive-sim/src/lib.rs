//! `overdrive-sim` — Sim adapters + DST invariant catalogue.
//!
//! Every injectable port trait in [`overdrive_core::traits`] has a
//! matching `Sim*` implementation under [`adapters`]. Phase 1 wires
//! those `Sim*` types end-to-end so control-plane logic can stand up
//! against a deterministic harness without ever touching the kernel,
//! the OS clock, or the network.
//!
//! Production (host-side) bindings for the same port traits live in
//! `overdrive-host` — classed `adapter-host` — so this crate stays
//! sim-only. The crate-level
//! `package.metadata.overdrive.crate_class` key is `adapter-sim`; the
//! dst-lint gate only scans `crate_class = "core"` crates, so neither
//! this crate nor `overdrive-host` is scanned for banned calls to
//! `tokio::net::*`, `Instant::now`, or `rand::thread_rng`.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc, dead_code)]
// Phase 2.2 RED scaffolds in `invariants/mod.rs` carry multi-line
// rustdoc paragraphs whose continuation form lacks blank-line
// separation; the canonical fixed shape lands when DELIVER ships
// the invariant evaluator bodies. Per `.claude/rules/testing.md` §
// "Production-side scaffolds", crates with concurrent scaffolds
// gate the lint via `expect` so the gate self-removes the moment
// every scaffold goes GREEN. Strip when Slice 08 closes the last
// scaffold.
#![expect(
    clippy::doc_lazy_continuation,
    reason = "Phase 2.2 RED scaffolds; lints will self-trip when scaffolds go GREEN"
)]

pub mod adapters;
mod fault_class;
pub mod harness;
pub mod invariants;
mod schedule;
mod seed;
mod spec_trace;
mod trace;

mod shrink;

pub use adapters::guest_network::{
    SimSharedGuestNetworkOwner, test_wiring as shared_guest_network_test_wiring,
};
pub use adapters::volume_backing::{ReclaimPhase, SimVolumeBacking, SimVolumePoolProbe};
pub use adapters::{
    SimCgroupAccounting, SimCgroupFs, SimEntry, SimOp, SimVmHostState, SimVmm, SimVmmProbeFault,
};
pub use fault_class::FaultClass;
pub use harness::{
    Failure, Harness, InvariantResult, InvariantStatus, RunReport, TwinMismatch, TwinnedReport,
};
pub use invariants::Invariant;
pub use schedule::{ScheduleFile, ScheduleFileError};
pub use seed::RootSeed;
pub use spec_trace::{
    ApplicationStatusRead, ClaimRead, GatewayEffect, GatewayStep, LaunchClaim, SpecTrace,
    StartOutcome, VolumeEffect, VolumeStep,
};
pub use trace::{
    SENSITIVITY_MIN_SEEDS, Sensitivity, TraceDigest, TraceDigestParseError, sensitivity,
};

#[cfg(test)]
use overdrive_testing::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);
