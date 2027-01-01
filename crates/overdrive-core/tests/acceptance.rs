//! Acceptance test entrypoint.
//!
//! Each scenario from `docs/feature/{feature-id}/distill/test-scenarios.md`
//! is translated to a Rust integration-test module under
//! `tests/acceptance/*.rs` per ADR-0005. This entrypoint wires those
//! modules into Cargo's single integration-test binary.

// `expect` / `expect_err` are the standard idiom in test code — a panic
// with a message is exactly what you want when a precondition fails.
#![allow(clippy::expect_used)]
#![allow(clippy::expect_fun_call)]

use overdrive_testing_macros::overdrive_test_default;

overdrive_test_default!(host_pure);

mod acceptance {
    //! Phase-1-foundation + phase-1-control-plane-core acceptance
    //! scenarios.

    // random-allocation-identity (ADR-0411..0413): the ordinal newtype, the tick nonce and the minted id.
    mod allocation_identity;
    // restart-history-across-replacement (ADR-0427, 0428, 0430, 0437): the identity, the count, the text bound.
    mod termination_history_pure;
    // restart-history-across-replacement (ADR-0440, 0445, 0446): the stop intent's key, value and predicates.
    mod stop_intent_pure;
    // Phase-1-foundation acceptance scenarios.
    mod content_hash_cert_serial;
    mod core_newtype_roundtrip;
    mod core_newtype_validation;
    // transparent-mtls-host-socket (ADR-0069, GH #26) — the
    // `EnforcedConnectionId` correlation-key newtype completeness contract
    // (Display / FromStr / serde roundtrip), the mandatory proptest call site
    // for the newtype the `MtlsEnforcement` port returns. DELIVER step 01-01.
    mod enforced_connection_id_completeness;
    // nested-virtualization-for-vm-workloads (US-NV-1): the `[vm] nested_virtualization` spec field.
    mod extended_newtype_completeness;
    mod spiffe_region_validation;
    mod vm_nested_virtualization_spec_field;
    mod workload_intent_requests_nested_virtualization;
    // workload-spiffe-identity (ADR-0344) — the workload-grain SPIFFE identity constructor and its one inverse.
    mod workload_spiffe_identity;

    // Phase-1-control-plane-core acceptance scenarios.
    mod aggregate_constructors;
    mod aggregate_roundtrip;
    mod aggregate_validation;
    mod intent_key_canonical;
    mod observation_row_display;
    mod reconciler_trait_surface;
    mod vm_volume_size;
    // workload-resources-human-readable (GH #372) — the shared byte-size and CPU quantity
    // grammars and the workload `[resources]` spec / admission contract.
    mod byte_size_grammar;
    mod cpu_quantity_grammar;
    mod vm_volume_spec;
    mod volume_unavailable_reason;
    mod volume_value_types;
    mod workload_resources_examples;
    mod workload_resources_projections;
    mod workload_resources_spec;

    // reconciler-framework-improvements step 02-01 (ADR-0084 §2 / §5 step 3,
    // 2026-08-23 lean amendment, GH #266) — Piece B complete discriminant:
    // the total, no-wildcard `ObservationRow::kind() -> ObservationRowKind`
    // projection over every row family (S-266-11) + `ObservationRowKind`
    // label completeness. ServiceLifecycle declares `[AllocStatus,
    // ProbeResult]`; the other current allocation consumers retain
    // `[AllocStatus]`. The `interests(&self) -> &'static [ObservationRowKind]`
    // hook purity + `AnyReconciler` forwarding (S-266-17) live in
    // `reconciler_trait_surface` beside the trait guard.
    mod interest_row_kind;

    // Bug-fix `fix-observation-lww-merge` — function-level mutation-killing
    // surface for `LogicalTimestamp::dominates`. Trait-level conformance
    // is exercised from each adapter's test suite via
    // `overdrive_core::testing::observation_store::run_lww_conformance`.
    mod logical_timestamp_dominates;

    // ADR-0077 (cross-restart LWW counter regression) T1 — the
    // postcondition of `LogicalTimestamp::dominating`, the single
    // sanctioned constructor for a durable row's LWW stamp. Sibling of
    // `logical_timestamp_dominates` above: that file pins the COMPARATOR,
    // this one pins the CONSTRUCTOR that feeds it.
    mod logical_timestamp_dominating;

    // ADR-0078 (a crash-and-recover is durably observable) T-A + T-B —
    // the postconditions of `CrashFacts::advance`, the single sanctioned
    // producer of the `last_terminated` / `restart_count` pair, plus the
    // field-for-field fidelity of the `LastTerminated` snapshot it mints.
    // Sibling of the two `logical_timestamp_*` files above: those pin how
    // a row is STAMPED, this pins what a row REMEMBERS across the merge
    // that stamp resolves.
    mod crash_facts_advance;

    // phase-1-first-workload — branch-coverage tests pinning the
    // `WorkloadLifecycle::reconcile` decision points (Stop/Run/Restart).
    mod any_reconciler_dispatch;
    mod first_fit_place_branches;
    mod free_capacity_reserves_until_the_terminal_row;
    mod workload_lifecycle_reconcile_branches;

    // ADR-0074 — the pure placement scheduler consolidated into
    // `overdrive_core::scheduler` (superseding the deleted
    // `overdrive-scheduler` crate). Direct-port acceptance suite for
    // `schedule` / `free_capacity` / `PlacementError`, migrated from the
    // deleted crate and adapted to the kind-agnostic `&Resources`
    // signature. `scheduler_common` holds the shared fixtures /
    // proptest strategies; `scheduler_determinism` carries its migrated
    // `.proptest-regressions` seed file.
    mod scheduler_common;

    mod scheduler_capacity_accounting;
    mod scheduler_determinism;
    mod scheduler_empty_node_set;
    mod scheduler_first_fit_happy_path;
    mod scheduler_free_capacity_strict_inequality;

    // wire-exec-spec-end-to-end — operator-facing job spec carries
    // explicit `[vm]` block (command, args, kernel, rootfs) and the projection
    // flows end-to-end through Job::from_submit → Action::Start/Restart.
    // Per ADR-0031.

    // issue-141-persist-backoff-inputs — `UnixInstant` newtype for
    // portable wall-clock deadlines. Step 01-01 covers arithmetic +
    // constructor surface; step 01-02 covers Display/FromStr/Serde
    // completeness + proptest roundtrips; step 02-01 wires it through
    // `TickContext.now_unix` + introduces the `backoff_for_attempt`
    // const fn; subsequent steps wire it through `WorkloadLifecycleView`.
    mod unix_instant_arithmetic;
    mod unix_instant_completeness;

    // Step 02-01 — `TickContext.now_unix` field surface +
    // `backoff_for_attempt` const fn. The runtime construction-site
    // verification lives in the control-plane acceptance suite (the
    // core crate cannot build an `AppState` without circular deps).
    mod tick_context_now_unix;

    // Step 02-02 — `WorkloadLifecycleView` persists inputs
    // (`last_failure_seen_at: UnixInstant` is the canonical input;
    // a precomputed `Instant` deadline would have been a derived
    // value); deadline recomputed each tick from
    // `seen_at + backoff_for_attempt(restart_count)`. Restart-survival
    // idempotence is structural rather than coincidental — see
    // `.claude/rules/development.md` § "Persist inputs, not derived state".
    mod workload_lifecycle_recompute_deadline;

    // reconciler-memory-redb step 01-02 — `TerminalCondition` enum +
    // `AllocStatusRow.terminal` field (ADR-0037 prerequisite for the
    // Phase 02 action-shim wiring). Property: every variant + None
    // survives the rkyv roundtrip at the row level.
    mod terminal_condition_roundtrip;

    // reconciler-memory-redb step 01-05 — collapsed `Reconciler` trait
    // surface (single sync `reconcile`, typed `View` with
    // `Serialize + DeserializeOwned + Default + Clone + Send + Sync`
    // bounds, no `migrate` / `hydrate` / `persist`). Per ADR-0035 §1
    // and ADR-0036.
    mod collapsed_reconciler_trait;

    // reconciler-memory-redb step 02-01 — `WorkloadLifecycle::reconcile`
    // stamps `TerminalCondition` on the lifecycle-concluding `Action`
    // variants (`StopAllocation`, `FinalizeFailed`). Per ADR-0037 §4.
    // Property test asserts the terminal-decision logic is a pure
    // function of `(view.restart_counts, view.last_failure_seen_at,
    // desired.desired_to_stop)` against the fixed WorkloadLifecycle-internal
    // ceiling.
    mod workload_lifecycle_terminal_decision;

    // phase-2-xdp-service-map step 08-02 (Slice 08; ASR-2.2-04) —
    // `ServiceMapHydrator::reconcile` decision tree. Pins the
    // four-arm dispatch logic (Pending / Completed / Failed-same /
    // Failed-different fingerprints) plus the per-service retry
    // memory invariants: increment-on-dispatch, reset-on-convergence,
    // GC-of-stale-services. Lives in `tests/` rather than `src/`
    // because dst-lint scans `src/**/*.rs` for banned APIs even
    // under `#[cfg(test)]`; `Instant::now()` for `TickContext.now`
    // is the legitimate test-fixture exception.
    mod service_map_hydrator_reconcile;

    // workload-kind-discriminator Slice 01 — `WorkloadSpec` tagged
    // enum at the parser boundary (§1) + migrated `examples/coinflip.toml`
    // (§7). Per ADR-0047 §1, §2.
    mod coinflip_migration;
    mod workload_spec_parser;
    // service-kind-vm-workloads (GH #257) — parser/admission/schema and
    // driver-roundtrip RED acceptance scaffolds. The bodies deliberately
    // import no not-yet-built V3 surface; DELIVER activates them against
    // ADR-0090/0091 one scenario at a time.
    mod service_kind_vm_workloads;

    // workload-kind-discriminator Slice 06 — Service `[[listener]]`
    // spec shape per ADR-0047 §1. S-08-01..S-08-06 (per-scenario
    // parser tests) + S-08-10 (round-trip property test).
    mod listener_parser;
    mod listener_roundtrip;

    // service-vip-allocator Slice 02 step 02-01 — parser-level
    // rejection of operator-supplied `vip` field on `[[listener]]`
    // blocks (S-VIP-13, S-VIP-14). Per ADR-0049 § 5 the `Listener`
    // struct has no `vip` field; the parser rejects with a typed
    // `ParseError::UnknownField` variant naming `vip`.
    mod listener_rejects_vip_field;

    // workload-kind-discriminator Slice 05 — parser-side cron
    // required-field scenario. S-05-04 in distill/test-scenarios.md §5.
    mod schedule_parser;

    // workload-kind-discriminator Slice 02a (step 02-03) — typed
    // `TerminalCondition::Completed { exit_code: i32 }` /
    // `Failed { exit_code: i32 }` variants per ADR-0037 Amendment
    // 2026-05-10. Property: rkyv + serde JSON roundtrip preserves
    // the new variants for every `i32` exit code (1024 cases including
    // boundary values + common Unix exit codes).
    mod transition_reason_roundtrip;

    // workload-kind-discriminator Slice 02b (step 02-04) — Job-vs-Service
    // branching in `WorkloadLifecycle::reconcile` for natural-exit terminals.
    // Job kind emits typed `TerminalCondition::Completed { exit_code }` /
    // `Failed { exit_code }`; Service kind preserves existing
    // restart-budget semantics. Per ADR-0037 Amendment 2026-05-10 +
    // ADR-0047 §1.
    mod workload_lifecycle_natural_exit;

    // `WorkloadLifecycle::reconcile` RETAINS the VIP across a transient stop
    // while the workload stays declared. Per-layer scope: reconciler
    // emission only. Per ADR-0049 (amendment 2026-06-28 —
    // withhold-not-release; #251).
    mod workload_lifecycle_release_service_vip;

    // WorkloadLifecycle allocation mutations wake ServiceLifecycle for Service
    // workloads and SvidLifecycle for every workload kind (ADR-0101 D5).
    mod workload_lifecycle_enqueues_bridge_on_alloc_transitions;

    // backend-instance-replacement step 01-02 (ADR-0073 § 5) —
    // `WorkloadLifecycle::reconcile` generation gate + current-instance-
    // scoped veto + level-triggered coalescing + the R1-crash regression
    // net (a fresh-alloc crash after restart must crash-restart, not wedge
    // on a superseded operator-stop row). Drives the pure `reconcile()`
    // driving port; asserts only on the returned `(Vec<Action>, NextView)`.
    // S-BIR-RESTART-*, S-BIR-STOP-ONCE, S-BIR-COALESCE-*, S-BIR-SEQUENTIAL,
    // S-BIR-REGRESSION-*, S-BIR-BUG3-PRESERVED, S-BIR-CURRENT-ALLOC.
    mod workload_lifecycle_restart;

    // service-health-check-probes — Tier 1 acceptance for the
    // `[[health_check.*]]` TOML parser surface per ADR-0057 + ADR-
    // 0058 default-inference rule + the `ProbeResultRowEnvelope`
    // V1 roundtrip + discriminant pinning per ADR-0054 §5 QR1.
    // Slices 01 / 02 / 03 / 07. RED scaffolds.
    mod health_check_toml_parse;
    mod probe_descriptor_roundtrip;
    mod probe_result_row_envelope;

    // service-health-check-probes step 01-03b mutation-tightening —
    // branch + boundary coverage for `ServiceLifecycleReconciler::reconcile`
    // (Stable / EarlyExit / StartupProbeFailed). Pins every boolean
    // operator and comparison in the reconcile body so cargo-mutants
    // can kill flipped operators and dropped match arms.
    mod service_lifecycle_reconcile_branches;

    // service-allocation-readiness-and-ending (restart area): D5/D7/D8/D12 startup stop and
    // backend eligibility on `ServiceLifecycleReconciler::reconcile`; D6/D7/B3 ceiling
    // classification on `WorkloadLifecycle::reconcile`.
    mod service_lifecycle_startup_stop;
    mod workload_lifecycle_ceiling_classification;

    // service-health-check-probes — GAP-6 corrective patch.
    // Probe descriptors persist end-to-end through the parser →
    // wire (ServiceSpecInput) → intent (WorkloadIntent::Service /
    // Service) → IntentStore rkyv-archived bytes round-trip.
    // Pre-corrective state: Service::from_submit had zero
    // probe-related code and silently dropped operator-declared
    // probes between admission and IntentStore. Surfaced when the
    // GAP-1 corrective crafter found hydrate_desired had no probe
    // data to read. Five sub-scenarios pin the contract end-to-end.
    mod intent_persists_probe_descriptors;

    // service-health-check-probes — GAP-8 corrective patch.
    // `WorkloadLifecycle::reconcile` projects `desired.probe_descriptors`
    // into both `Action::StartAllocation` and `Action::RestartAllocation`
    // alloc specs. Closes the silent-drop between GAP-6 (admission)
    // and GAP-7 (per-descriptor probe-task spawn loop) — pre-patch the
    // reconciler hardcoded `probe_descriptors: Vec::new()` at both
    // action arms, defeating both prior gap closures for Service-kind
    // workloads. Per ADR-0054 §3 + Phase 01 structural audit close-out.
    mod workload_lifecycle_projects_service_probes_into_alloc_spec;

    // built-in-ca (GH #28) — DISTILL RED scaffolds for the pure `CertSpec`
    // policy (ADR-0063 D5, reconciliation B): the single-URI-SAN invariant
    // (KPI K2, `@property`) + role->extension mapping live in core so they
    // are DST-testable and dst-lint-clean. Layer 1, PBT-full per Mandate 9.
    mod ca_cert_spec_policy;
    // workload-identity-manager (GH #35) — DISTILL RED scaffolds for
    // `SvidLifecycle` pure reconciliation (ADR-0067): running-without-held
    // emits IssueSvid, stopped-with-held emits DropSvid, View is retry
    // memory only, rotation emit is gated, and lifecycle transitions enqueue
    // SvidLifecycle so the reconciler is reachable.
    // workload-spiffe-identity (ADR-0345): `ever_issued` is keyed on `AllocationId`.
    mod svid_lifecycle_allocation_keyed_recovery;
    mod svid_lifecycle_reconcile;
    // built-in-ca-operator-composition Slice ① (folds GH #40) — the
    // near-expiry rotation branch flips from a gated StartWorkflow to an
    // unconditional rotate-correlation IssueSvid; threshold = ½ ×
    // WORKLOAD_SVID_TTL (1800s); the <= boundary is a live mutation target.
    // RED scaffolds per docs/feature/built-in-ca-operator-composition/
    // distill/test-scenarios.md (S-OC-01..05).
    mod svid_lifecycle_rotation;
    // workflow-primitive DISTILL (GH #39, J-PLAT-005) — slice-01 author-
    // surface scenarios per
    // `docs/feature/workflow-primitive/distill/test-scenarios.md`
    // (S-WP-01-01/02/03). The `Workflow` trait + `WorkflowCtx` landed in
    // `overdrive-core::workflow` (ADR-0064 §1). These tests were MIGRATED in
    // `workflow-result-error-model` step 01-03 to the reshaped trait
    // (`run(ctx, input) -> Result<Output, TerminalError>`); the two
    // syn-scan tests carry an embedded example body in the new shape.
    mod workflow_body_has_no_step_machine;
    // node-local-persistent-volume (GH #348, ADR-0351) — a VM scope has one remover.
    mod vm_scope_has_one_remover;
    mod workflow_body_routes_nondeterminism_through_ctx;
    mod workflow_ctx_run_and_sleep;
    mod workflow_trait_drives_to_terminal;

    // workflow-result-error-model step 01-03 (ADR-0065 § 1; resolves #217) —
    // the genuinely-new author-edge behaviour the reshape introduces: a
    // NON-UNIT typed `Output` (and typed `Input`) crossing the
    // `ErasedWorkflowAdapter<W>` CBOR-erasure boundary and decoding back
    // equal (D1, object safety via typed-edge / CBOR-erased-interior). The
    // output side is a `proptest!` over a domain `Output` strategy; the
    // input side pins the decode half. ACTIVATED in step 01-03 (the DISTILL
    // `#[should_panic]` scaffolds replaced with the real adapter roundtrip).
    mod workflow_typed_output_roundtrip; // NEW-1 / D1

    // workflow-result-error-model DELIVER step 01-01 (ADR-0065 §2/§3) — the
    // typed terminal value types: `TerminalError { kind, detail }` (the
    // body's terminal-failure channel) + `WorkflowStatus` (the engine-owned
    // control-plane projection). Property: every publicly-constructible
    // `TerminalError` and every `WorkflowStatus` variant round-trips
    // byte-equal through CBOR serde (they ride the journal `Terminal`
    // command + terminal observation row as inputs). Step 01-03 reshaped the
    // `Workflow` trait and deleted the prior contentless terminal enum.
    mod terminal_error_and_workflow_status_roundtrip;

    // microvm-driver-cloud-hypervisor (GH #42) — DISTILL RED scaffolds.
    // Step 03-05 (DWD-24) — the closed typed driver-start failure envelope,
    // exact Exec parity, wording-independent cause selection, and the sole
    // unclassified fallback to the existing DriverInternalError.
    mod driver_start_failure;
    // Pure-function `@property` scenarios only; every Tier-3 real-VMM
    // scenario lives in `overdrive-cli`'s `tests/integration/` (see
    // `vm_walking_skeleton.rs`), and the JobEnvelope V1->V2 schema-
    // evolution fixture is deliberately NOT scaffolded here — it is a
    // precise six-step single-commit edit to the EXISTING
    // `tests/schema_evolution/workload_intent.rs` file (whose FIXTURE_V1
    // must never be touched), left to DELIVER's Slice 01 RED phase per
    // `.claude/rules/development.md` § "rkyv schema evolution" ·
    // `distill/wave-decisions.md` DWD-06.
    mod vm_config_pure_functions; // S-VM-08, S-VM-16, S-VM-17, S-VM-18, S-VM-20 — ADR-0082 §D2

    // microvm-driver-cloud-hypervisor step 06-01 (US-VM-5, ADR-0082 §D2
    // "derived from cpu, floor 1", GH #42) — S-VM-73: the pure
    // vCPU-derivation `@property` `@tier1`. `vcpus_for` is
    // `max(1, round_up(cpu / 1000))` saturated into `NonZeroU8`, for
    // any u32 including 0 and non-multiples of 1000; never zero. The
    // Tier-3 guest-observed halves (S-VM-69/70) live in the conformance
    // suite's `tests/conformance/tests/vm_resources_sizing.rs`.
    mod vm_reclamation_plan_purity; // S-VM-31, S-VM-32, S-VM-92 — ADR-0083 §D7, brief §105a
    mod vm_resources_derivation; // S-VM-73 — ADR-0082 §D2 / US-VM-5

    // `CgroupPath` RELOCATED here from `overdrive-worker/tests/acceptance/`
    // (review remediation, step 01-01 F6) alongside the type itself
    // (ADR-0082 §D2, gap 1, GH #42) — a scoped `-p overdrive-core`
    // mutation run must see these `FromStr` rejection killers.
    mod cgroup_path_roundtrip;
    mod cgroup_path_validation;

    // microvm-driver-cloud-hypervisor step 01-03 (GH #42) — the
    // `vm::beacon` Published Language (ADR-0082 §D7): the host<->guest
    // vsock wire protocol round-trips bit-exact and rejects malformed
    // lines with a structured `BeaconParseError`. No DISTILL scenario
    // names this module directly (S-VM-01's guest-side prerequisite);
    // authored fresh per DWD-06a.
    mod vm_beacon_roundtrip;

    // netns-density-295 — paired BootClosed/Open/Recovering/FailStop EXEC
    // capability contract. DISTILL activates only the first RED-ready body;
    // DELIVER removes one reasoned pending marker per implementation step.
    mod netns_density_exec_gate;
    mod netns_density_placement_cap;
    // netns-density-295 S-ND295-58 (D-295-R20) — the cleanup-pending
    // projection over the lease × row-state table.
    mod netns_density_cleanup_pending;

    // netns-density-295 vsock attachment replacement (DISTILL, GH #295) —
    // the guest-transport vocabulary, the wire codec and the deploy-ingress
    // listener bounds (feature-delta § "[REF] Core vocabulary", § "[REF] Wire
    // contracts"). RED: the pinned surface is scaffolded and every body is
    // `#[ignore = "pending DELIVER step 2"]` (core codec and newtypes) or
    mod vsock_datagram_frame;
    mod vsock_deploy_validation;
    mod vsock_forwarder_vocabulary;
    mod vsock_guest_stream_dial_vocabulary;
    mod vsock_guest_transport_vocabulary;
    mod vsock_wire_codec;
    // netns-density-295 probe-run counting (R5-PROBE-V2) — ProbeRunSeq /
    // SameStatusRuns newtype completeness and the V1 -> V2 up-conversion.
    mod probe_run_seq;

    // service-allocation-readiness-and-ending D7 item 1 (S-25) — the `StoppedBy::StartupProbe`
    // initiator's serde and rkyv forms and its exhaustive-match arms.
    mod stopped_by_startup_probe_format;
    // service-allocation-readiness-and-ending D14 item 2 (S-55) — the TCP view is a
    // filter of the declared listener set.
    mod declared_listeners_tcp_view;
    mod guest_listeners_input_rejection;
    // D13 item 2 — the `LISTEN <tcp|udp> <port>` beacon line.
    mod beacon_listen_wire_form;
    // ADR-0355 — the abandoned-launch predicate and its two reasons.
    mod launch_abandoned_predicates;
    // workload-deletion (ADR-0381, ADR-0384) — revision-lineage keys, floor, envelopes.
    mod workload_lineage_contract;
    // restart-history-across-replacement (D18, ADR-0444) — the accepted domain of a reported signal.
    mod guest_signal_domain;
}
