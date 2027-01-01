//! Overdrive core types.
//!
//! Single source of truth for Overdrive's domain identifiers, cross-cutting
//! error types, and the [`traits`] module that defines every injectable
//! boundary the rest of the platform depends on — `Clock`, `Transport`,
//! `Entropy`, `Dataplane`, `Driver`, `IntentStore`, `ObservationStore`,
//! `Llm`.
//!
//! # Design rules
//!
//! * Every domain identifier is a **newtype** — never a raw `String`, `u64`,
//!   or `[u8; 32]`. See [`id`] for the full catalogue.
//! * Newtypes are `Serialize` / `Deserialize` via canonical `Display` /
//!   `FromStr` round-trip. Construction is always fallible and returns
//!   [`IdParseError`] on invalid input.
//! * Library code returns [`Error`] (or a crate-local `thiserror` enum). No
//!   `anyhow::Error` / `eyre::Report` in library return types — those are
//!   binary-boundary concerns.
//! * The [`traits`] module is the DST seam (see `docs/whitepaper.md` §21).
//!   Wiring crates pick real impls; test crates pick `Sim*` impls. Core
//!   logic depends only on the trait surface.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::expect_used, clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]
// Phase 2.2 RED scaffolds in `dataplane/*` (DropClass, MaglevTableSize)
// and `id::BackendId` carry short docstrings on draft type definitions.
// Per `.claude/rules/testing.md` § "Production-side scaffolds", crates
// with many concurrent scaffolds gate the relevant lints crate-level
// via `expect` (NOT `allow`) so the gate self-removes the moment
// every scaffold goes GREEN. Slice 08-01 closed the
// `BackendSetFingerprint` `todo!()` — `clippy::todo` is therefore
// dropped from this expect block. Remove the rest once the remaining
// scaffolds go GREEN.
#![expect(
    clippy::doc_markdown,
    clippy::too_long_first_doc_paragraph,
    reason = "Phase 2.2 RED scaffolds; lints will self-trip when scaffolds go GREEN"
)]

pub mod aggregate;
// `ca::cert_spec` — pure certificate-profile policy (`CertRole`, `CertSpec`,
// `CertSpecError`) for the built-in CA (GH #28, ADR-0063 D5). Class `core`,
// dst-lint-clean: speaks project newtypes / enums, never `rcgen`. The `Ca`
// port trait + host/sim adapters + root-key envelope land in later slices.
pub mod ca;
// `cgroup::{CgroupPath, CgroupPathError}` — RELOCATED verbatim from
// `overdrive_worker::cgroup_manager` per ADR-0082 §D2 (Amendment
// 2026-08-12, gap 1, GH #42): `vm::config::VmConfig` needs the type as
// a field, and `overdrive-core` cannot depend on `overdrive-worker`.
// `overdrive_worker::cgroup_manager` re-exports it for its existing
// call sites.
pub mod cgroup;
/// `ClaimSet<K>` — atomic claim primitive that makes the check-and-act
/// (TOCTOU) split unrepresentable. Reusable concurrency helper; peer of
/// [`race_once_cell`]. See `.claude/rules/development.md` § "Check-and-act
/// must be atomic (no TOCTOU)".
pub mod claim_set;
// `api::submit` — wire-shape `SubmitSpecInput` enum + per-kind payloads
// per ADR-0051 (Accepted 2026-05-15). The wire-side member of the
// three-layer Rust type universe (parser-side `WorkloadSpec` / wire-side
// `SubmitSpecInput` / persisted `WorkloadIntent`).
pub mod api;
// `codec::envelope::{VersionedEnvelope, EnvelopeError}` — shared
// envelope contract for every rkyv-persisted type that crosses a
// durable-storage boundary. Per-type envelopes (e.g.
// `AllocStatusRowEnvelope`, `JobEnvelope`) live co-located with
// their domain types and implement this trait. See ADR-0048 +
// `.claude/rules/development.md` § "rkyv schema evolution".
pub mod codec;
pub mod eval_broker;
// Phase 2.2 dataplane-internal types — `MaglevTableSize`, `DropClass`,
// `BackendSetFingerprint` + computation helpers. Workload-identifier
// newtypes (`ServiceVip`, `ServiceId`, `BackendId`) live in
// [`id`] alongside the existing identifier catalogue.
// RED scaffolds per `docs/feature/phase-2-xdp-service-map/distill/
// wave-decisions.md` DWD-4. Bodies panic until DELIVER fills them.
pub mod dataplane;
pub mod error;
/// Dedicated non-allocation public-ingress gateway identity values and the
/// one hydration read-port.
pub mod gateway_identity;
/// Paired shared guest-network EXEC admission capabilities (GH #295).
pub mod guest_network;
/// Guest transport vocabulary and wire codec (vsock attachment
/// replacement, GH #295). RED scaffold; see the module docs.
pub mod guest_transport;
pub mod id;
// `maglev::{permutation, table}` — pure userspace consistent-hashing
// primitives over `BackendId` + `MaglevTableSize`. Lives here (rather
// than in `overdrive-dataplane` where it originated) because it has
// two consumers — the production BPF map handle in `overdrive-dataplane`
// AND the `MaglevDistributionEven` / `MaglevDeterministic` DST
// invariants in `overdrive-sim` — and both already depend on
// `overdrive-core`. Hosting it here breaks the `overdrive-sim →
// overdrive-dataplane` edge that previously dragged dataplane's
// `build.rs` (and its missing-BPF-object hard-fail) into xtask's
// compile chain. See § "xtask is build / test / dev orchestration"
// in `.claude/rules/development.md` for the layering rule.
pub mod maglev;
/// Network newtypes (`InterfaceIndex`, `ListenPort`; GH #295 M-5).
pub mod net;
// SCAFFOLD: true — service-health-check-probes feature.
// `ProbeResultRow` observation row + envelope per ADR-0054 §5.
// Lands GREEN in slice 01.
/// Core workload-identity value types shared across the reconciler contract
/// and its adapters (ADR-0086 D6 — `HeldSvidFacts` relocated here because it
/// crosses the `HeldSvidView` core read-port signature).
pub mod identity;
pub mod observation;
/// Public-ingress Route, certified-key, generation and status contracts.
pub mod public_ingress;
/// `RaceOnceCell<T>` — write-once cell that surfaces the lost-race verdict
/// instead of discarding it. Reusable concurrency helper; peer of
/// [`claim_set`]. See `.claude/rules/development.md` § "Check-and-act must
/// be atomic (no TOCTOU)".
pub mod race_once_cell;
pub mod reconcilers;
/// Pure-function placement scheduler (first-fit, Phase 1). Consolidated
/// into `overdrive-core` per ADR-0074 (superseding ADR-0024's dedicated
/// `overdrive-scheduler` crate); consumed by the `WorkloadLifecycle`
/// reconciler. dst-lint scans this module as part of the `core`-class
/// crate.
pub mod scheduler;
// `service_lifecycle` (the `ServiceLifecycleReconciler` + its `State`/`View`
// and `ServiceAllocFact`/`ServiceDataplaneIdentity` projections) was extracted
// to the `overdrive-reconcilers` crate in step 02-02 (ADR-0086 D3). Its
// `ServiceFailureReason` / `ProbeWitness` value types STAY in core under
// `crate::transition_reason` (that module re-exports them for ergonomics).
pub mod traits;
// `Workflow` trait + `WorkflowCtx` + `WorkflowStatus` + `WorkflowStart` —
// the durable-async §18 peer primitive to `Reconciler`. Trait-only in
// core (no tokio); the async signature uses `async_trait`, all
// non-determinism flows through `WorkflowCtx`'s injected ports. The
// async engine lives in `overdrive-control-plane` (later slices). Per
// ADR-0064 §1.
pub mod workflow;
// `UnixInstant` — portable wall-clock instant for persistable
// deadlines. See `docs/research/control-plane/issue-139-followup-portable-deadline-representation-research.md`
// for the design rationale; subsequent steps under issue #141 wire it
// through `TickContext` and `WorkloadLifecycleView`.
pub mod wall_clock;
// `TransitionReason` is the SSOT enum carried on the streaming
// `LifecycleEvent` broadcast payload and snapshot
// `AllocStatusRow.reason`. Locked under ADR-0032 §3 (Amendment
// 2026-04-30, cause-class refactor): 5 progress markers + 9 Phase 1
// cause-class failure variants + 2 Phase 2 emit-deferred forward-compat
// variants (16 total). See
// `docs/feature/cli-submit-vs-deploy-and-alloc-status/distill/wave-decisions.md`
// DWD-03.
pub mod transition_reason;
// Termination history (restart-history-across-replacement): records, refusal tally, count.
pub mod termination_history;
// Workload resource value types (GH #372, ADR-0339 / ADR-0340): the shared
// binary byte-size grammar and the CPU quantity grammar.
pub mod byte_size;
pub mod cpu_quantity;
// Node-local persistent volume value types (GH #348).
pub mod volume;
// `vm::config` — `VmConfig`'s pure value family for the Cloud Hypervisor
// VM driver (`microvm-driver-cloud-hypervisor`, GH #42, ADR-0082 §§D2.1-
// D2.5): `DiskAttachment`, `MemoryPlan` + `reserve_bytes`, `KernelImage`,
// `VmConfinement`. Landed incrementally — step 01-01 PART 1 (this commit)
// closes two of the three original blockers: `CgroupPath` is now relocated
// into [`cgroup`]. `VmRunDir`, the outer `VmConfig`
// aggregate, and the `Vmm` port trait (which references `VmConfig`) remain
// deferred — the residual blocker is the still-under-specified
// `RootfsPlan` / `KernelCmdline` newtypes — see `vm::config`'s module doc
// for the full record.
pub mod vm;

/// Trait-conformance harnesses exposed to adapter test suites.
///
/// Gated behind `cfg(any(test, feature = "test-utils"))` so the module
/// never enters production builds — adapter `dev-dependencies` opt in
/// via `overdrive-core = { ..., features = ["test-utils"] }`. See
/// `docs/feature/fix-observation-lww-merge/deliver/rca.md` for the
/// motivation: every adapter implementing a trait whose contract
/// constrains semantics (LWW domination on `ObservationStore::write`)
/// invokes the same harness so divergence between adapters is caught
/// at trait level rather than per-implementation.
#[cfg(any(test, feature = "test-utils"))]
pub mod testing;

pub use ca::cert_spec::{CertRole, CertSpec, CertSpecError, KeyUsage};
pub use error::{Error, Result};
pub use id::{
    AllocationId, CertSerial, ContentHash, CorrelationKey, IdParseError, InvestigationId, NodeId,
    PolicyId, Region, SchematicId, SpiffeId, WorkloadId,
};
pub use traits::{
    CgroupFs, Clock, Dataplane, Driver, DriverType, Entropy, IntentStore, Llm, ObservationStore,
    ProbeError, Transport,
};
pub use wall_clock::UnixInstant;
// Re-exported from `transition_reason` for convenience; the snapshot
// wire surface in `overdrive-control-plane::api` further re-exports
// with a `ToSchema` derive (locked in ADR-0032 §3 Amendment).
// `TerminalCondition` is the ADR-0037 reconciler-emitted classification
// of *why* an allocation reached a terminal state — the publication
// boundary between reconciler-private View state and downstream
// consumers.
pub use transition_reason::{TerminalCondition, TransitionReason};
// `workflow-result-error-model` (ADR-0065 §1/§2/§3) — the typed workflow
// terminal model. `TerminalError` (the body's terminal-failure channel) +
// `TerminalErrorKind` (its structured cause) + `WorkflowStatus` (the
// engine-owned control-plane projection of the body's `Result<Output,
// TerminalError>` plus the engine-authored cancel/timeout terminals). Step
// 01-03 reshaped `Workflow::run` to `-> Result<Output, TerminalError>`,
// added the object-safe `ErasedWorkflow` + `ErasedWorkflowAdapter` erasure,
// and DELETED the old contentless terminal enum (the contentless success
// is now `WorkflowStatus::Completed { output }` carrying the erased CBOR).
pub use workflow::{
    ErasedWorkflow, ErasedWorkflowAdapter, TerminalError, TerminalErrorKind, WorkflowStatus,
};

#[cfg(test)]
use overdrive_testing_macros::overdrive_test_default;

#[cfg(test)]
overdrive_test_default!(host_pure);
