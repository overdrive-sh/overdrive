//! Trait-conformance harnesses for `overdrive-core` injectable boundaries.
//!
//! Each submodule exposes a generic `run_*_conformance<T: Trait>(t: &T)`
//! function exercising the full contract of a trait against any
//! implementation. Adapter test suites invoke the matching harness so a
//! divergence between adapter implementations is caught at the trait
//! level — see
//! `docs/feature/fix-observation-lww-merge/deliver/rca.md` Cause B
//! (test coverage shape: invariant asserted at impl level, never at
//! trait level) for the motivation.

pub mod observation_store;

/// Shared workflow test fixtures (`ProvisionRecord`) promoted from the
/// slice-01 acceptance test so `overdrive-sim`'s journal test (step
/// 01-03) can construct the same reference workflow. See submodule docs.
pub mod workflow;

/// Fixtures for the node-local persistent volume value types (GH #348): a
/// `VolumeSize` built without its grammar, for tests that are not about it.
pub mod volume;

/// Fixture that declares a workload the way the submit handler does: body,
/// kind, `Declared` revision and head in one transaction, for tests that seed
/// an `IntentStore` below the handler boundary.
pub mod workload;
