//! The seeded `overdrive-sim` scenarios of restart-history-across-replacement (handoff item 4 and the
//! terminal-contention replacement of feature-delta section 3.4c "Validation").
//!
//! PENDING OWNER API. This directory is NOT declared in `invariants/mod.rs`: it names production the
//! design adds and HEAD lacks, and a registered invariant must pass on every seed of the DST gate.
//! Each scenario body is complete. The API each one names that does not exist yet:
//!
//! | File | Invariant | Names at activation |
//! |---|---|---|
//! | `completion_history.rs` | `completion-switches-history-visibility` (G-1, history) | `WorkloadHead.incarnation`; the history family in `SimObservationStore` (the scaffold answers empty) |
//! | `outstanding_launch.rs` | `outstanding-launch-ends` (G-2) | `Action::EndLaunch` (through the behaviour it drives), `TransitionReason::LaunchDispositionLost` |
//! | `cleanup_pacing.rs` | `cleanup-re-emission-paced` (G-3) | `overdrive_core::traits::stop_intent::TEARDOWN_BACKOFF_SCHEDULE` |
//! | `probe_kill_pacing.rs` | `probe-kill-re-emission-paced` (G-4) | `TEARDOWN_BACKOFF_SCHEDULE` |
//! | `stop_cause_contention.rs` | `terminal-contention-converges` (replaces `terminal_contention.rs`) | `AllocStatusRow.stop_intent`, `TransitionReason::{LaunchDispositionLost, ExecutionLost}`, `WorkloadHead.incarnation`, the history family |
//! | `stack.rs` | (shared) | `exit_observer::spawn_with_runtime`'s two stop-intent arguments (section 3.7.1) |
//! | `oracles.rs` | (shared, pure) | `TEARDOWN_BACKOFF_SCHEDULE` |
//!
//! `OwnerStack::build_with` (`invariants/owner_stack.rs`, in tree, with `build_over` delegating to it)
//! takes the driver and intent wrappers that only `stack.rs` of this tree passes.
//!
//! The fault ops this tree names beyond the pinned table of the fault vocabulary (dst-seed-exploration,
//! "Row `op` names"), all inside declared classes: `fault-observation-lose-running-write` and
//! `fault-observation-retire-failure` (class `observation-write-failure`: a scoped refusal of one
//! write, a refusal of the one reclamation), and the workload ops `probes-accept`, `probes-refuse` and
//! `supervision-lost`. They extend the pinned table: the user decides whether the table grows.

pub mod cleanup_pacing;
pub mod completion_history;
pub mod oracles;
pub mod outstanding_launch;
pub mod probe_kill_pacing;
pub mod stack;
pub mod stop_cause_contention;
