# Upstream issues found in DISTILL — dst-seed-exploration

Open gaps only. None blocks the first DELIVER step except where stated. Severity: **G** = design gap (a test needs surface the delta does not pin), **C** = contradiction between the delta and the code, **P** = proposal that needs the user's acknowledgement ("agents propose, the user adds"), **N** = note. No GitHub issue was created.

## Needs a user or architect decision

- **New workspace dependency `rand_chacha 0.3` (P).** Added to the workspace `Cargo.toml` and `crates/overdrive-sim/Cargo.toml` so `SimJournalStore` landing draws use the pinned `ChaCha8Rng` (the lockfile already carried 0.3.1). It needs the user's acknowledgement under design.md § "No unrequested scope".

## Resolved by pin

- **P7 composition-root ordering (G), resolved by pin 2026-12-18 (user approval, option a).** The feature-delta (P7) pins a `workflow_engine` shutdown stage: `serve.shutdown.stage_begin` / `serve.shutdown.stage_complete` with `stage = "workflow_engine"`, between `convergence` stage_complete and `emit_drain` stage_begin, plus a composition-root test asserting the stage-event order. DISTILL authors that test (it can be pending with `#[should_panic]` until DELIVER emits the events); no engine accessor, no new API.

## Items for DELIVER

- **`conformance-lint` finding (C), DELIVER's first step.** `crates/overdrive-sim/src/bin/quint/render.rs` holds a path literal naming `specs/quint/node-local-volume/node_volume.qnt` as the input of a pure renderer test; the rule `spec-without-quint-connect` flags it. The narrow exception for the `dst` binary's own modules (ADR-0402, `.claude/rules/testing.md` § "Quint conformance") is not implemented in the lint, so `cargo xtask conformance-lint` stays red on this line until DELIVER lands it. It is the only finding.
- **Four quint-terminal runs share one RED substring (limitation).** `failed_terminal_append_then_restart_keeps_the_terminal`, `failed_terminal_append_retried_after_heal_publishes_the_same_status`, `step_append_failure_parks_the_body_and_retries_in_place` and `duplicate_start_while_the_claim_is_held_is_a_noop` fail today with the same divergence (engine row `Failed`, model `none`, same model state). The model state per run is what differs, so no run-specific substring can fail first. DELIVER distinguishes them once the engine stops publishing the infrastructure terminal.
- **`dst_cli` pending tests not re-verified.** The sweep, budget, walking-skeleton, unknown-scenario and replay tests keep their original `expected` strings; each has not been re-checked as the first failing assertion rather than a missing flag. Verify when DELIVER removes the markers.
- **`evaluate_workflow_journal_write_ordering` is unchanged by DISTILL.** The control-plane retry-in-place tests are its RED; the crafter rewrites the evaluator with the engine change, and the catalogue-wide harness and `reconciler_invariants_pass` tests stay as before until then.
- **Retry error event `entry_kind` of a `RunResult` append is not pinned.** The first-failure test asserts only `workflow_id`, `entry_kind`, `attempt` and `error`; the `Terminal` and reload cases assert `terminal` and `reload`.
- **Pure-internal shapes are the crafter's.** `trace.rs`, `shrink.rs` and `bin/quint/*` bodies pin behaviour, not signatures. The semantic digest's byte encoding is not pinned; tests assert its properties.
- **Final-state event and withheld/reordered delivery events are not observable (G).** `InvariantResult` exposes digests, not events: the final-state event is covered at the pure-function level only, and gossip loss and reorder are asserted by a proxy (removing the row changes the semantic digest). Pin an events accessor if the stronger assertions are wanted.
- **`start` on a faulty disk (N).** `WorkflowEngine::start` appends `Started` before it spawns, so on a faulty disk it returns `Err` and no drive runs. The Quint driver lifts the fault for the `start` call and re-arms it before the spawned drive runs. That `start` itself should survive a faulty journal is neither implied nor tested.
- **Recording volume double (rig defect).** `RecordingVmm::create` holds the claim before `inner.create` and never releases it on `Err`; fix before arming `fault-vmm-create-failure` for #44 to #46.
- **Held-load interleaving.** The sim cannot hold a journal load mid-flight; `workflow_start_claims_before_loading.rs` is the only place it is driven.

## Environment

- **Guest-kit lane not prepared.** Six existing guest-placed `overdrive-sim` tests (`gateway_application_lifecycle`, `gateway_relay_exchange`) and the guest-placed `workload_deletion` integration tests fail on the metal host for want of `cargo xtask guest-kit-prepare`; unrelated to this feature. `quint_workload_deletion::quint_wd_randomized` also failed with an intent-store lock conflict; unrelated.
